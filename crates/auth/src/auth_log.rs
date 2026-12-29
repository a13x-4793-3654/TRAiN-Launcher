//! Discordトークン更新処理向けの最小限のファイルベースログ。
//!
//! リリースビルドでは `windows_subsystem = "windows"` によりコンソールが表示されないため、
//! `eprintln!` の出力はユーザーから一切見えない。「なぜ毎日Discordの再認証が必要になるのか」を
//! 次回発生時に調査できるよう、認証更新の成否と(機微情報を含まない)エラー詳細を
//! テキストファイルに追記する。
//!
//! 保存先は `dirs::data_dir()/train-launcher/logs/auth.log`
//! (Windowsでは `%APPDATA%\train-launcher\logs\auth.log`)。
//!
//! **書き込んではいけない情報**: アクセストークン・リフレッシュトークン・client_secret等の
//! 機微情報。書き込んでよいのはイベント種別・OAuthエラーコード・タイムスタンプ・
//! リトライ回数等、診断に必要な情報のみ。

use std::path::PathBuf;

/// ログファイルの保存先。`dirs::data_dir()` が利用できない環境では `None`。
pub fn log_file_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("train-launcher").join("logs").join("auth.log"))
}

/// 1行追記する。ログ書き込みはあくまで補助的な診断目的であり、失敗しても
/// (ディスク書き込み不可・ディレクトリ作成不可等)認証フロー自体は継続させるため、
/// エラーは握りつぶす。
#[cfg(not(test))]
pub fn append(message: &str) {
    use std::io::Write as _;

    let Some(path) = log_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };
    let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let _ = writeln!(file, "[{timestamp}] {message}");
}

/// テスト実行時は実ユーザーの `%APPDATA%` を汚染しないよう何もしない
/// (`crates/auth` 自身のテストが `refresh_access_token_at` 経由でこの関数を呼び出すため)。
#[cfg(test)]
pub fn append(_message: &str) {}

/// 直近 `max_lines` 行を取得する(「ログを送信」操作でDiscord認証エラーに添付する
/// 抜粋用)。ログファイルが存在しない、または読み取れない場合は `None`。
///
/// 読み取り専用のため、実ユーザーの `%APPDATA%` を汚染する心配はなく、
/// [`append`] と異なりテスト時も実装を切り替えない
/// (通常は存在しないファイルへのアクセスとなり `None` を返すだけ)。
pub fn tail(max_lines: usize) -> Option<String> {
    let path = log_file_path()?;
    let content = std::fs::read_to_string(path).ok()?;
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let excerpt = lines[start..].join("\n");
    (!excerpt.is_empty()).then_some(excerpt)
}
