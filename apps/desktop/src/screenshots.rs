//! スクリーンショット画面(全プロファイル横断のギャラリー)向けのTauri commands。
//!
//! 各プロファイルの専用/共有ゲームディレクトリ配下の `screenshots` フォルダを
//! 列挙し、サムネイル表示・クリップボードコピー・エクスプローラーで表示・
//! 標準ビューアで開く・削除(ゴミ箱 or 完全削除)を提供する。
//!
//! `GameActivity`(起動中Minecraft検出)によるブロックは行わない。スクリーンショットの
//! 読み取り・削除はMinecraft実行中でも安全なファイル操作であり、`game_data.rs`の
//! バックアップ/設定取り込みのように実行中ファイルと競合する操作ではないため。

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat};
use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_opener::OpenerExt;
use train_launcher_core::profile;

use crate::game_data;

/// サムネイル生成時の最大一辺サイズ(px)。アスペクト比は維持される。
const THUMBNAIL_MAX_DIMENSION: u32 = 320;

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotProfileRef {
    id: String,
    name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotInfo {
    path: String,
    file_name: String,
    modified_at_ms: i64,
    size_bytes: u64,
    profiles: Vec<ScreenshotProfileRef>,
}

/// 既知の全スクリーンショットディレクトリと、それぞれを共有しているプロファイル一覧を返す。
///
/// 複数のプロファイルが同じゲームディレクトリ(専用フォルダ未割り当て/公式ランチャーとの
/// 共有フォルダなど)を指している場合は1つのディレクトリにまとめる。
fn screenshot_directories() -> Result<Vec<(PathBuf, Vec<ScreenshotProfileRef>)>, String> {
    let root = game_data::shared_root()?;
    let profiles = profile::list_profiles().map_err(|err| err.to_string())?;
    let dirs_with_profiles: Vec<(PathBuf, ScreenshotProfileRef)> = profiles
        .into_iter()
        .map(|profile| {
            let dir = profile.effective_game_dir(&root).join("screenshots");
            let profile_ref = ScreenshotProfileRef {
                id: profile.id,
                name: profile.name,
            };
            (dir, profile_ref)
        })
        .collect();
    Ok(dedup_screenshot_directories(dirs_with_profiles))
}

/// 未作成ディレクトリはcanonicalizeが失敗するため、その場合は素のパスのまま比較する。
fn canonical_or_self(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// 同じディレクトリ(正規化済みパスで比較)を指す複数のプロファイルを1エントリにまとめる。
fn dedup_screenshot_directories(
    entries: Vec<(PathBuf, ScreenshotProfileRef)>,
) -> Vec<(PathBuf, Vec<ScreenshotProfileRef>)> {
    let mut directories: Vec<(PathBuf, Vec<ScreenshotProfileRef>)> = Vec::new();
    for (dir, profile_ref) in entries {
        let key = canonical_or_self(&dir);
        let existing = directories
            .iter_mut()
            .find(|(existing_dir, _)| canonical_or_self(existing_dir) == key);
        match existing {
            Some(existing) => existing.1.push(profile_ref),
            None => directories.push((dir, vec![profile_ref])),
        }
    }
    directories
}

/// フロントエンドから渡されたパスを検証し、既知のスクリーンショットディレクトリ直下の
/// PNGファイルであることを確認したうえで、正規化済みの絶対パスを返す。
///
/// 任意のパスのファイル削除・開示・クリップボードへの読み込みを防ぐための共通ゲート。
fn resolve_screenshot_path(path: &str) -> Result<PathBuf, String> {
    let resolved = validate_png_file(path)?;
    let parent = resolved
        .parent()
        .ok_or_else(|| "指定されたファイルの親ディレクトリを特定できません".to_string())?;
    let directories = screenshot_directories()?;
    if !is_known_screenshot_directory(parent, &directories) {
        return Err("指定されたファイルはスクリーンショットフォルダーの外にあります".to_string());
    }
    Ok(resolved)
}

/// 指定されたパスが実在するPNGファイルであることを検証し、正規化済みの絶対パスを返す。
///
/// プロファイル一覧やディレクトリ一覧には依存しない、純粋なファイル検証のみを行う
/// (`resolve_screenshot_path`から切り出し、単体テストしやすくしたもの)。
fn validate_png_file(path: &str) -> Result<PathBuf, String> {
    let candidate = PathBuf::from(path);
    let resolved = std::fs::canonicalize(&candidate).map_err(|err| err.to_string())?;
    if !resolved.is_file() {
        return Err("指定されたファイルが見つかりません".to_string());
    }
    let is_png = resolved
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
    if !is_png {
        return Err("スクリーンショット(PNG)以外のファイルは指定できません".to_string());
    }
    Ok(resolved)
}

/// `parent`が既知のスクリーンショットディレクトリ一覧のいずれかと一致するかを判定する。
fn is_known_screenshot_directory(
    parent: &Path,
    directories: &[(PathBuf, Vec<ScreenshotProfileRef>)],
) -> bool {
    directories
        .iter()
        .any(|(dir, _)| canonical_or_self(dir) == parent)
}

/// 全プロファイルのスクリーンショットを、更新日時の降順で列挙する。
#[tauri::command]
pub async fn list_screenshots() -> Result<Vec<ScreenshotInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let directories = screenshot_directories()?;
        let mut screenshots = Vec::new();
        for (dir, profiles) in &directories {
            let entries = match std::fs::read_dir(dir) {
                Ok(entries) => entries,
                // プロファイルがまだ一度もスクリーンショットを撮っていない場合、
                // `screenshots` フォルダ自体が存在しないため正常系として読み飛ばす。
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.to_string()),
            };
            for entry in entries {
                let entry = entry.map_err(|err| err.to_string())?;
                let path = entry.path();
                let is_png = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
                if !is_png || !path.is_file() {
                    continue;
                }
                let metadata = entry.metadata().map_err(|err| err.to_string())?;
                let modified_at_ms = metadata
                    .modified()
                    .map_err(|err| err.to_string())?
                    .duration_since(UNIX_EPOCH)
                    .map_err(|err| err.to_string())?
                    .as_millis() as i64;
                screenshots.push(ScreenshotInfo {
                    path: path.to_string_lossy().into_owned(),
                    file_name: entry.file_name().to_string_lossy().into_owned(),
                    modified_at_ms,
                    size_bytes: metadata.len(),
                    profiles: profiles.clone(),
                });
            }
        }
        screenshots.sort_by(|a, b| b.modified_at_ms.cmp(&a.modified_at_ms));
        Ok(screenshots)
    })
    .await
    .map_err(|err| format!("スクリーンショットの一覧取得に失敗しました: {err}"))?
}

/// 指定されたスクリーンショットの縮小JPEGサムネイルを、data URI形式で返す。
#[tauri::command]
pub async fn get_screenshot_preview(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_screenshot_path(&path)?;
        let image = image::open(&resolved).map_err(|err| err.to_string())?;
        let thumbnail =
            DynamicImage::ImageRgb8(image.thumbnail(THUMBNAIL_MAX_DIMENSION, THUMBNAIL_MAX_DIMENSION).to_rgb8());
        let mut bytes: Vec<u8> = Vec::new();
        thumbnail
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .map_err(|err| err.to_string())?;
        Ok(format!("data:image/jpeg;base64,{}", STANDARD.encode(&bytes)))
    })
    .await
    .map_err(|err| format!("サムネイルの生成に失敗しました: {err}"))?
}

/// エクスプローラー(Finder等)でこのファイルを選択した状態で表示する。
#[tauri::command]
pub fn reveal_screenshot_in_explorer(app_handle: AppHandle, path: String) -> Result<(), String> {
    let resolved = resolve_screenshot_path(&path)?;
    app_handle
        .opener()
        .reveal_item_in_dir(resolved)
        .map_err(|err| err.to_string())
}

/// OS標準の画像ビューアでこのファイルを開く。
#[tauri::command]
pub fn open_screenshot_in_app(app_handle: AppHandle, path: String) -> Result<(), String> {
    let resolved = resolve_screenshot_path(&path)?;
    app_handle
        .opener()
        .open_path(resolved.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|err| err.to_string())
}

/// このファイルの画像データ(フル解像度)をシステムクリップボードへコピーする。
#[tauri::command]
pub async fn copy_screenshot_to_clipboard(
    app_handle: AppHandle,
    path: String,
) -> Result<(), String> {
    let image = tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_screenshot_path(&path)?;
        let rgba = image::open(&resolved).map_err(|err| err.to_string())?.to_rgba8();
        let (width, height) = rgba.dimensions();
        Ok::<_, String>(tauri::image::Image::new_owned(rgba.into_raw(), width, height))
    })
    .await
    .map_err(|err| format!("画像の読み込みに失敗しました: {err}"))??;
    app_handle
        .clipboard()
        .write_image(&image)
        .map_err(|err| err.to_string())
}

/// このスクリーンショットを削除する。設定の「完全に削除する」が有効な場合は直接
/// 削除し、そうでない場合(既定)はOS標準のごみ箱へ送る。
#[tauri::command]
pub async fn delete_screenshot(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_screenshot_path(&path)?;
        let settings =
            train_launcher_core::settings::load_settings().map_err(|err| err.to_string())?;
        if settings.permanently_delete_screenshots {
            std::fs::remove_file(&resolved).map_err(|err| err.to_string())
        } else {
            trash::delete(&resolved).map_err(|err| err.to_string())
        }
    })
    .await
    .map_err(|err| format!("スクリーンショットの削除に失敗しました: {err}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_ref(id: &str) -> ScreenshotProfileRef {
        ScreenshotProfileRef {
            id: id.to_string(),
            name: id.to_string(),
        }
    }

    /// `screenshot_directories`が使うディレクトリ重複排除ロジックを、実ファイルシステムの
    /// 一時ディレクトリで単体検証する(プロファイル一覧・ルート解決を経由しない、
    /// 重複排除部分だけを切り出した回帰テスト)。
    #[test]
    fn dedups_identical_canonicalized_directories() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let dir = temp.path().join("screenshots");
        std::fs::create_dir_all(&dir).expect("create screenshots dir");

        let entries = vec![
            (dir.clone(), profile_ref("profile-a")),
            (dir.clone(), profile_ref("profile-b")),
        ];
        let directories = dedup_screenshot_directories(entries);

        assert_eq!(directories.len(), 1);
        assert_eq!(directories[0].1.len(), 2);
    }

    #[test]
    fn keeps_distinct_directories_separate() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let dir_a = temp.path().join("a").join("screenshots");
        let dir_b = temp.path().join("b").join("screenshots");
        std::fs::create_dir_all(&dir_a).expect("create dir a");
        std::fs::create_dir_all(&dir_b).expect("create dir b");

        let entries = vec![
            (dir_a.clone(), profile_ref("profile-a")),
            (dir_b.clone(), profile_ref("profile-b")),
        ];
        let directories = dedup_screenshot_directories(entries);

        assert_eq!(directories.len(), 2);
        assert!(directories.iter().all(|(_, profiles)| profiles.len() == 1));
    }

    #[test]
    fn rejects_path_outside_known_screenshot_directories() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let known_dir = temp.path().join("known").join("screenshots");
        let outside_dir = temp.path().join("outside");
        std::fs::create_dir_all(&known_dir).expect("create known dir");
        std::fs::create_dir_all(&outside_dir).expect("create outside dir");
        let outside_file = outside_dir.join("not-a-screenshot.png");
        std::fs::write(&outside_file, b"not really a png").expect("write file");

        let directories = vec![(known_dir, vec![profile_ref("profile-a")])];
        let resolved = validate_png_file(&outside_file.to_string_lossy()).expect("valid png path");
        let parent = resolved.parent().expect("has parent");
        assert!(!is_known_screenshot_directory(parent, &directories));
    }

    #[test]
    fn accepts_path_inside_known_screenshot_directory() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let known_dir = temp.path().join("known").join("screenshots");
        std::fs::create_dir_all(&known_dir).expect("create known dir");
        let inside_file = known_dir.join("screenshot.png");
        std::fs::write(&inside_file, b"not really a png").expect("write file");

        let directories = vec![(known_dir, vec![profile_ref("profile-a")])];
        let resolved = validate_png_file(&inside_file.to_string_lossy()).expect("valid png path");
        let parent = resolved.parent().expect("has parent");
        assert!(is_known_screenshot_directory(parent, &directories));
    }

    #[test]
    fn rejects_non_png_extension() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let jpg_file = temp.path().join("screenshot.jpg");
        std::fs::write(&jpg_file, b"not really a jpg").expect("write file");

        let result = validate_png_file(&jpg_file.to_string_lossy());
        assert!(result.is_err());
    }
}
