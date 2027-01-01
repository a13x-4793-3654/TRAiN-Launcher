//! TRAiN Launcher デスクトップアプリ(Tauri)本体。
//!
//! フロントエンド(React)から `@tauri-apps/api` の `invoke()` 経由で呼び出す
//! Tauri commandsをここに定義する。認証系commandは `train_launcher_auth` の実装を呼び出し、
//! 取得したトークンはOSの資格情報ストア(keyring)に保存する。
//! 実際にサインインを試すには Microsoft Entra ID / Discord Developer Portal でのアプリ登録が
//! 必要。公式配布版はクライアントIDをビルド時に埋め込み済みだが、ローカル開発ビルドでは
//! 対応する環境変数(`TRAIN_LAUNCHER_MS_CLIENT_ID` 等、詳細はREADME参照)の設定が必要。

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;
use train_launcher_auth::store::{self, Provider, TokenRecord};
use train_launcher_auth::{auth_log, config, discord, msa, xbox};

mod crash_reports;
mod error_report;
mod game_activity;
mod game_data;
mod auth_fallback;
mod screenshots;

use game_activity::GameActivity;

const DISCORD_REFRESH_MARGIN_SECS: i64 = 5 * 60;
const DISCORD_REFRESH_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// このビルドのリリースチャンネル(`production`/`dogfood`)。
///
/// ソースコードに直接ハードコードせず、**ビルド時**の環境変数
/// `TRAIN_LAUNCHER_CHANNEL` から [`option_env!`] で埋め込む
/// (`crates/train-api/src/lib.rs` の `DEFAULT_API_BASE_URL` と同じ方式)。
/// `.github/workflows/release.yml`(Production)は`production`を、
/// `.github/workflows/release-dogfood.yml`(Dogfood)は`dogfood`を設定する。
/// ローカル開発でこのビルド時環境変数を設定しなかった場合は`development`となる。
pub(crate) const LAUNCH_CHANNEL: &str = match option_env!("TRAIN_LAUNCHER_CHANNEL") {
    Some(value) => value,
    None => "development",
};

#[cfg(test)]
mod launch_channel_tests {
    /// ビルド時環境変数 `TRAIN_LAUNCHER_CHANNEL` が [`option_env!`] 経由で
    /// `LAUNCH_CHANNEL` へ正しく埋め込まれることを確認する回帰テスト。
    /// 未設定でビルドした場合は`development`になる(ローカル開発時の既定)ことも検証する。
    #[test]
    fn launch_channel_reflects_build_time_env_var() {
        match option_env!("TRAIN_LAUNCHER_CHANNEL") {
            Some(expected) => assert_eq!(super::LAUNCH_CHANNEL, expected),
            None => assert_eq!(super::LAUNCH_CHANNEL, "development"),
        }
    }
}

#[derive(Default)]
struct DiscordCredentials(tokio::sync::Mutex<DiscordSessionState>);

#[derive(Default)]
struct DiscordSessionState {
    restored: bool,
    retry_at: Option<std::time::Instant>,
    failures: u32,
    error: Option<String>,
}

impl DiscordSessionState {
    fn defer_retry(&mut self, message: String) {
        self.failures = self.failures.saturating_add(1);
        let seconds = (30_u64 << self.failures.min(4)).min(300);
        self.retry_at = Some(std::time::Instant::now() + Duration::from_secs(seconds));
        self.error = Some(message);
    }
}

fn discord_needs_refresh(expires_at: Option<i64>, now: i64) -> bool {
    expires_at.is_none_or(|expiry| expiry <= now.saturating_add(DISCORD_REFRESH_MARGIN_SECS))
}

fn discord_should_refresh(restored: bool, expires_at: Option<i64>, now: i64) -> bool {
    !restored || discord_needs_refresh(expires_at, now)
}

fn updated_discord_record(
    mut record: TokenRecord,
    refreshed: discord::DiscordRefreshToken,
) -> TokenRecord {
    record.access_token = refreshed.access_token;
    record.refresh_token = Some(refreshed.refresh_token);
    record.expires_at = refreshed.expires_at;
    record
}

/// バックオフ待機中に直前の失敗内容をそのまま再提示するためのエラーを組み立てる。
///
/// `state.error` は過去の失敗時に `err.to_string()`(= `AuthError` の `Display` 出力、
/// 既に "oauth2 error: ..." 等のプレフィックス付き)で保存された、既に整形済みの文字列。
/// これを `AuthError::Oauth(...)` 等で再度ラップすると `Display` が二重適用され
/// "oauth2 error: oauth2 error: ..." のような二重プレフィックスになってしまうため、
/// 恒等Displayの `AuthError::Retrying` でそのまま返す。
fn discord_retry_error(state: &DiscordSessionState) -> train_launcher_auth::AuthError {
    train_launcher_auth::AuthError::Retrying(
        state
            .error
            .clone()
            .unwrap_or_else(|| "Discordの認証更新を待機しています".to_string()),
    )
}

/// 期限が近い場合のみ更新し、ローテーション後のトークンをユーザー情報と共に保存する。
/// サインイン・サインアウトとも同じロックを使い、古い更新結果による上書きを防ぐ。
async fn current_discord_token(app_handle: &AppHandle) -> Result<Option<TokenRecord>, String> {
    restore_discord_session(app_handle).await.map_err(|err| err.to_string())
}

async fn restore_discord_session(
    app_handle: &AppHandle,
) -> Result<Option<TokenRecord>, train_launcher_auth::AuthError> {
    use train_launcher_auth::AuthError;
    let credentials = app_handle.state::<DiscordCredentials>();
    // 初回は期限に関係なく更新し、その後は期限直前に更新する。
    let mut state = credentials.0.lock().await;
    let Some(mut record) = store::load_token(Provider::Discord)?
    else {
        return Ok(None);
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| AuthError::Oauth(err.to_string()))?
        .as_secs() as i64;
    if !discord_should_refresh(state.restored, record.expires_at, now) {
        return Ok(Some(record));
    }
    if state.retry_at.is_some_and(|retry| std::time::Instant::now() < retry) {
        if record.expires_at.is_some_and(|expiry| expiry > now) {
            return Ok(Some(record));
        }
        return Err(discord_retry_error(&state));
    }
    let Some(refresh_token) = record.refresh_token.as_deref() else {
        if record.expires_at.is_none_or(|expiry| expiry <= now) {
            auth_log::append(
                "discord_reauthentication_required reason=no_refresh_token_and_expired",
            );
            return Err(AuthError::DiscordReauthenticationRequired);
        }
        state.restored = true;
        return Ok(Some(record));
    };
    let config = config::DiscordConfig::from_env()?;
    let refreshed = match discord::refresh_access_token(&config, refresh_token).await {
        Ok(refreshed) => refreshed,
        Err(AuthError::DiscordReauthenticationRequired) => {
            // 別プロセスが更新済みなら、ローテーション前の値での失敗を失効と誤認しない。
            if let Some(latest) = store::load_token(Provider::Discord)? {
                if latest.refresh_token != record.refresh_token
                    && latest.expires_at.is_some_and(|expiry| expiry > now)
                {
                    *state = DiscordSessionState::default();
                    return Ok(Some(latest));
                }
            }
            auth_log::append("discord_reauthentication_required reason=invalid_grant");
            return Err(AuthError::DiscordReauthenticationRequired);
        }
        Err(err) => {
            eprintln!("failed to refresh Discord credentials: {err}");
            state.defer_retry(err.to_string());
            auth_log::append(&format!(
                "discord_refresh_failed error={err} failures={}",
                state.failures
            ));
            if record.expires_at.is_some_and(|expiry| expiry > now) {
                return Ok(Some(record));
            }
            return Err(err);
        }
    };
    record = updated_discord_record(record, refreshed);
    store::save_token(Provider::Discord, &record)?;
    auth_log::append(&format!(
        "discord_refresh_succeeded expires_at={:?}",
        record.expires_at
    ));
    *state = DiscordSessionState { restored: true, ..Default::default() };
    Ok(Some(record))
}


#[cfg(test)]
mod discord_refresh_tests {
    use super::{
        discord_needs_refresh, discord_retry_error, discord_should_refresh,
        updated_discord_record, DiscordSessionState, DISCORD_REFRESH_MARGIN_SECS,
    };
    use train_launcher_auth::discord::DiscordRefreshToken;
    use train_launcher_auth::store::TokenRecord;
    use train_launcher_auth::AuthError;

    #[test]
    fn refreshes_before_expiry_and_when_expiry_is_unknown() {
        let now = 1_000_000;
        assert!(!discord_needs_refresh(
            Some(now + DISCORD_REFRESH_MARGIN_SECS + 1),
            now
        ));
        assert!(discord_needs_refresh(
            Some(now + DISCORD_REFRESH_MARGIN_SECS),
            now
        ));
        assert!(discord_needs_refresh(Some(now - 1), now));
        assert!(discord_needs_refresh(None, now));
    }

    #[test]
    fn restores_once_at_startup_even_when_access_token_is_not_expired() {
        let now = 1_000_000;
        let expiry = Some(now + 7 * 24 * 60 * 60);
        assert!(discord_should_refresh(false, expiry, now));
        assert!(!discord_should_refresh(true, expiry, now));
        assert!(discord_should_refresh(true, Some(now - 1), now));
    }

    #[test]
    fn temporary_failures_back_off_and_retain_the_error() {
        let mut state = DiscordSessionState::default();
        for _ in 0..10 {
            let before = std::time::Instant::now();
            state.defer_retry("offline".to_string());
            let delay = state.retry_at.unwrap().duration_since(before).as_secs();
            assert!((60..=300).contains(&delay));
            assert_eq!(state.error.as_deref(), Some("offline"));
        }
        assert_eq!(state.failures, 10);
    }

    #[test]
    fn rotated_token_preserves_user_identity() {
        let record = TokenRecord {
            access_token: "old-access".into(),
            refresh_token: Some("old-refresh".into()),
            expires_at: Some(100),
            display_name: Some("player".into()),
            uuid: None,
            user_id: Some("12345".into()),
        };
        let updated = updated_discord_record(
            record,
            DiscordRefreshToken {
                access_token: "new-access".into(),
                refresh_token: "new-refresh".into(),
                expires_at: Some(200),
            },
        );
        assert_eq!(updated.access_token, "new-access");
        assert_eq!(updated.refresh_token.as_deref(), Some("new-refresh"));
        assert_eq!(updated.expires_at, Some(200));
        assert_eq!(updated.display_name.as_deref(), Some("player"));
        assert_eq!(updated.user_id.as_deref(), Some("12345"));
    }

    /// 回帰テスト: バックオフ待機中に再提示されるエラーが、
    /// 元の `AuthError` の `Display` プレフィックス("oauth2 error: ")を
    /// 二重に付与しないことを確認する(過去に実際に発生した不具合の再現)。
    ///
    /// 実際の不具合は、本番コードが `state.defer_retry(err.to_string())` のように
    /// 既に整形済みの文字列を保存した後、それを再び `AuthError::Oauth(...)` で
    /// ラップして返していたために発生していた
    /// (結果: "oauth2 error: oauth2 error: <message>" という二重プレフィックス)。
    #[test]
    fn retry_error_does_not_double_wrap_oauth_prefix() {
        let mut state = DiscordSessionState::default();
        let original_err = AuthError::Oauth(
            "Discordの認証を更新できませんでした。通信状態を確認して再試行してください"
                .to_string(),
        );
        // 本番コードと同じく、保存するのは既に整形済みの文字列(= .to_string() の結果)。
        state.defer_retry(original_err.to_string());

        let retry_error = discord_retry_error(&state);

        assert_eq!(retry_error.to_string(), original_err.to_string());
        assert!(!retry_error.to_string().contains("oauth2 error: oauth2 error:"));
    }

    /// `AuthError::Retrying` のDisplay契約そのものを直接検証する: 保持している文字列を
    /// 一切加工せず(プレフィックスを付与せず)そのまま返すこと。
    #[test]
    fn auth_error_retrying_has_identity_display() {
        let message = "既に整形済みのメッセージ".to_string();
        let error = AuthError::Retrying(message.clone());
        assert_eq!(error.to_string(), message);
    }
}

/// フロントエンドへ返すサインイン結果。
#[derive(Debug, Clone, Serialize)]
struct SignInResult {
    display_name: String,
}

/// Discordでサインインする。
///
/// 環境変数 `TRAIN_LAUNCHER_DISCORD_CLIENT_ID` (必須) / `TRAIN_LAUNCHER_DISCORD_CLIENT_SECRET`
/// (任意) / `TRAIN_LAUNCHER_DISCORD_CALLBACK_PORT` (任意) が必要。認可URLが用意できた時点で
/// システムブラウザを自動的に開く。取得したトークンはkeyringに保存する。
#[tauri::command]
async fn sign_in_with_discord(app_handle: AppHandle) -> Result<SignInResult, String> {
    let config = config::DiscordConfig::from_env().map_err(|err| err.to_string())?;

    let browser_handle = app_handle.clone();
    let token = discord::sign_in(&config, move |url| {
        if let Err(err) = browser_handle.opener().open_url(&url, None::<&str>) {
            // ブラウザを自動的に開けなくても致命的ではない(ユーザーがURLを手動で開ける可能性がある)
            // ため、ログ出力のみに留めてフロー自体は継続する。
            eprintln!("failed to open browser for Discord sign-in: {err}");
        }
    })
    .await
    .map_err(|err| err.to_string())?;

    let credentials = app_handle.state::<DiscordCredentials>();
    let mut state = credentials.0.lock().await;
    store::save_token(
        Provider::Discord,
        &TokenRecord {
            access_token: token.access_token.clone(),
            refresh_token: token.refresh_token.clone(),
            expires_at: token.expires_at,
            display_name: Some(token.username.clone()),
            uuid: None,
            user_id: Some(token.user_id.clone()),
        },
    )
    .map_err(|err| err.to_string())?;
    *state = DiscordSessionState { restored: true, ..Default::default() };

    Ok(SignInResult {
        display_name: token.username,
    })
}

/// 埋め込みWebViewのMSAサインインポップアップの結果。
enum MsaSignInOutcome {
    /// リダイレクトから認可コード/stateを取得できた。
    Code { code: String, state: String },
    /// ユーザーがポップアップを閉じた(またはタイムアウト前に破棄された)。
    Cancelled,
    /// Microsoft側がエラーを返した(例: ユーザーが同意画面でキャンセルした場合の `access_denied`)。
    Error(String),
}

/// MSAサインイン用の埋め込みWebViewポップアップ("msa-signin"というラベルのウィンドウ)を開き、
/// [`msa::MSA_NATIVE_CLIENT_REDIRECT_URI`] へのナビゲーションを監視して結果を待つ。
///
/// Minecraft公式ランチャーと同様の、システムブラウザを介さないポップアップ型サインインUXを
/// 実現するための実装。リダイレクト先への実際のHTTPリクエストは発生させず(`on_navigation`が
/// `false` を返してナビゲーションをブロックする)、URLに含まれる `code`/`state`/`error` クエリ
/// パラメータのみを横取りする。
async fn open_msa_signin_popup(
    app_handle: &AppHandle,
    authorize_url: &str,
) -> Result<MsaSignInOutcome, String> {
    let url = authorize_url
        .parse::<tauri::Url>()
        .map_err(|err| format!("invalid authorize url: {err}"))?;

    let (tx, rx) = tokio::sync::oneshot::channel::<MsaSignInOutcome>();
    let tx = Arc::new(Mutex::new(Some(tx)));

    let tx_navigation = tx.clone();
    let window = WebviewWindowBuilder::new(app_handle, "msa-signin", WebviewUrl::External(url))
        .title("Microsoftアカウントでサインイン")
        .inner_size(500.0, 650.0)
        .on_navigation(move |nav_url| {
            let nav_str = nav_url.as_str();
            if !nav_str.starts_with(msa::MSA_NATIVE_CLIENT_REDIRECT_URI) {
                return true;
            }
            if let Some(sender) = tx_navigation.lock().unwrap().take() {
                let mut code = None;
                let mut state = None;
                let mut error = None;
                for (key, value) in nav_url.query_pairs() {
                    match key.as_ref() {
                        "code" => code = Some(value.into_owned()),
                        "state" => state = Some(value.into_owned()),
                        "error_description" | "error" => error = Some(value.into_owned()),
                        _ => {}
                    }
                }
                let outcome = match (code, state, error) {
                    (Some(code), Some(state), _) => MsaSignInOutcome::Code { code, state },
                    (_, _, Some(error)) => MsaSignInOutcome::Error(error),
                    _ => MsaSignInOutcome::Error("認可コードを取得できませんでした".to_string()),
                };
                let _ = sender.send(outcome);
            }
            false
        })
        .build()
        .map_err(|err| err.to_string())?;

    let tx_close = tx.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Destroyed = event {
            if let Some(sender) = tx_close.lock().unwrap().take() {
                let _ = sender.send(MsaSignInOutcome::Cancelled);
            }
        }
    });

    let outcome = tokio::time::timeout(Duration::from_secs(300), rx)
        .await
        .map_err(|_| "サインインがタイムアウトしました".to_string())?
        .unwrap_or(MsaSignInOutcome::Cancelled);

    // 認可コード取得済みの場合、ポップアップはまだ開いたままなので明示的に閉じる
    // (すでに閉じられている場合は失敗しても無視して問題ない)。
    let _ = window.close();

    Ok(outcome)
}

/// Microsoftアカウント(MSA)でサインインする。
///
/// 環境変数 `TRAIN_LAUNCHER_MS_CLIENT_ID` が必要。Minecraft公式ランチャーと同様、埋め込み
/// WebViewのポップアップでMicrosoftのサインイン画面を表示する(認可コードフロー + PKCE)。
/// MSAトークン取得後、続けてXboxLive/XSTSを経由してMinecraftトークンへ変換し、
/// Minecraftプレイヤー名/UUIDを取得する。
#[tauri::command]
async fn sign_in_with_microsoft(app_handle: AppHandle) -> Result<SignInResult, String> {
    let config = config::MicrosoftConfig::from_env().map_err(|err| err.to_string())?;
    let request = msa::build_authorization_request(&config);

    let outcome = open_msa_signin_popup(&app_handle, &request.authorize_url).await?;
    let (code, state) = match outcome {
        MsaSignInOutcome::Code { code, state } => (code, state),
        MsaSignInOutcome::Cancelled => return Err("サインインがキャンセルされました".to_string()),
        MsaSignInOutcome::Error(message) => return Err(message),
    };

    let msa_token = msa::exchange_authorization_code(&config, request, code, state)
        .await
        .map_err(|err| err.to_string())?;

    let minecraft_token = xbox::exchange_microsoft_token(&msa_token.access_token)
        .await
        .map_err(|err| err.to_string())?;

    let display_name = minecraft_token
        .username
        .clone()
        .unwrap_or_else(|| "Minecraftプレイヤー(ユーザー名取得失敗)".to_string());

    store::save_token(
        Provider::Microsoft,
        &TokenRecord {
            access_token: minecraft_token.access_token,
            refresh_token: msa_token.refresh_token,
            expires_at: msa_token.expires_at,
            display_name: Some(display_name.clone()),
            uuid: minecraft_token.uuid,
            user_id: None,
        },
    )
    .map_err(|err| err.to_string())?;

    Ok(SignInResult { display_name })
}

/// Discordのサインアウト(保存済みトークンの削除)。
#[tauri::command]
async fn sign_out_discord(app_handle: AppHandle) -> Result<(), String> {
    let credentials = app_handle.state::<DiscordCredentials>();
    let mut state = credentials.0.lock().await;
    *state = DiscordSessionState::default();
    store::delete_token(Provider::Discord).map_err(|err| err.to_string())
}

/// Microsoftのサインアウト(保存済みトークンの削除)。
#[tauri::command]
fn sign_out_microsoft() -> Result<(), String> {
    store::delete_token(Provider::Microsoft).map_err(|err| err.to_string())
}

/// 現在のサインイン状態を取得する(アプリ起動時のセッション復元UX用)。
#[derive(Debug, Clone, Serialize)]
struct AuthStatus {
    discord_display_name: Option<String>,
    microsoft_display_name: Option<String>,
    discord_reauthentication_required: bool,
    discord_error: Option<String>,
}

#[tauri::command]
async fn get_auth_status(app_handle: AppHandle) -> Result<AuthStatus, String> {
    let (discord_display_name, discord_reauthentication_required, discord_error) =
        match restore_discord_session(&app_handle).await {
            Ok(record) => {
                let credentials = app_handle.state::<DiscordCredentials>();
                let error = credentials.0.lock().await.error.clone();
                (record.and_then(|record| record.display_name), false, error)
            }
            Err(train_launcher_auth::AuthError::DiscordReauthenticationRequired) => (None, true, None),
            Err(err) => {
                eprintln!("failed to restore Discord session: {err}");
                (None, false, Some(err.to_string()))
            }
        };
    let microsoft_display_name = store::load_token(Provider::Microsoft)
        .map_err(|err| err.to_string())?
        .and_then(|record| record.display_name);

    Ok(AuthStatus {
        discord_display_name,
        microsoft_display_name,
        discord_reauthentication_required,
        discord_error,
    })
}

/// このビルドのリリースチャンネル(`production`/`dogfood`/`development`)を返す。
/// Settings画面で現在のチャンネルを表示するために使う。
#[tauri::command]
fn get_launch_channel() -> &'static str {
    LAUNCH_CHANNEL
}

/// アプリ全体の設定(Javaパス/ゲームディレクトリの上書き)を取得する。
#[tauri::command]
fn get_app_settings() -> Result<train_launcher_core::settings::AppSettings, String> {
    train_launcher_core::settings::load_settings().map_err(|err| err.to_string())
}

/// アプリ全体の設定を保存する。
#[tauri::command]
fn save_app_settings(
    app_handle: AppHandle,
    settings: train_launcher_core::settings::AppSettings,
) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    train_launcher_core::settings::save_settings(&settings).map_err(|err| err.to_string())
}

/// 保存済みプロファイル一覧を取得する。
#[tauri::command]
fn list_profiles() -> Result<Vec<train_launcher_core::profile::Profile>, String> {
    train_launcher_core::profile::list_profiles().map_err(|err| err.to_string())
}

/// 新規プロファイルを作成する。同じIDが既に存在する場合はエラーを返す。
#[tauri::command]
fn create_profile(app_handle: AppHandle, profile: train_launcher_core::profile::Profile) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let id = profile.id.clone();
    train_launcher_core::profile::create_profile(profile).map_err(|err| err.to_string())?;
    // TRAiN管理プロファイルで `game_dir` が未指定の場合、専用の隔離フォルダを割り当てる
    // (Mod・リソースパックがプロファイル間で混在しないようにするため)。
    train_launcher_core::profile::ensure_isolated_game_dir(&id).map_err(|err| err.to_string())?;
    Ok(())
}

/// 既存プロファイルを更新する。存在しないIDの場合はエラーを返す。
#[tauri::command]
fn update_profile(app_handle: AppHandle, profile: train_launcher_core::profile::Profile) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let id = profile.id.clone();
    train_launcher_core::profile::update_profile(profile).map_err(|err| err.to_string())?;
    train_launcher_core::profile::ensure_isolated_game_dir(&id).map_err(|err| err.to_string())?;
    Ok(())
}

/// プロファイルを削除する。存在しないIDの場合はエラーを返す。
#[tauri::command]
fn delete_profile(app_handle: AppHandle, id: String) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    train_launcher_core::profile::delete_profile(&id).map_err(|err| err.to_string())
}

/// Mojangのバージョンマニフェストから、選択可能なMinecraftバージョン一覧を取得する。
///
/// プロファイル作成/編集画面でのバージョン選択(Combobox)用。
#[tauri::command]
async fn list_minecraft_versions(
) -> Result<Vec<train_launcher_core::version_manifest::VersionEntry>, String> {
    train_launcher_core::version_manifest::fetch_version_manifest()
        .await
        .map(|manifest| manifest.versions)
        .map_err(|err| err.to_string())
}

/// 指定Minecraftバージョン向けに選択可能なModローダーの一覧
/// (`"fabric"`, `"quilt"`, `"forge"`, `"neoforge"`)。
///
/// 実際にそのバージョンにローダーが提供されているかまでは確認しない
/// (フロントエンドの選択肢を固定するための静的な一覧)。
#[tauri::command]
fn list_supported_mod_loaders() -> Vec<&'static str> {
    vec!["fabric", "quilt", "forge", "neoforge"]
}

/// 指定Modローダー・Minecraftバージョンの組み合わせで選択可能なローダーバージョン一覧を、
/// 新しい順で取得する(プロファイル作成/編集画面のCombobox用)。
#[tauri::command]
async fn list_mod_loader_versions(
    loader: String,
    game_version: String,
) -> Result<Vec<train_launcher_core::mod_loader::LoaderVersionInfo>, String> {
    let kind = train_launcher_core::mod_loader::ModLoaderKind::parse(&loader)
        .ok_or_else(|| format!("未対応のModローダーです: {loader}"))?;
    train_launcher_core::mod_loader::list_loader_versions(kind, &game_version)
        .await
        .map_err(|err| err.to_string())
}

/// Discordサインイン後の所属サーバー一覧を取得する。
///
/// 既定では本番TRAiN APIへ接続する。環境変数 `TRAIN_LAUNCHER_API_BASE_URL` で接続先を
/// 上書きでき、`mock` を指定するとモック実装(`MockTrainApiClient`)を強制できる
/// (`train_launcher_server_api::create_client`)。
#[tauri::command]
async fn list_member_servers(
    app_handle: AppHandle,
) -> Result<Vec<train_launcher_server_api::MemberServer>, String> {
    let discord_token = current_discord_token(&app_handle)
        .await?
        .ok_or_else(|| "Discordアカウントでサインインしてください".to_string())?;
    // Discordの実ユーザーID(スノーフレークID)を使う。本フィールド追加前にサインインして
    // 保存されたトークンには`user_id`が無いため、その場合のみ表示名にフォールバックする
    // (再サインインすれば`user_id`が保存され、以降はこちらが使われる)。
    let discord_user_id = discord_token
        .user_id
        .clone()
        .or_else(|| discord_token.display_name.clone())
        .unwrap_or_default();

    let client = train_launcher_server_api::create_client(Some(discord_token.access_token));
    client
        .get_member_servers(&discord_user_id)
        .await
        .map_err(|err| err.to_string())
}

/// 指定サーバーの設定(接続先・Minecraftバージョン・Modローダー・Mod/リソースパックURL一覧)
/// を取得する(「所属サーバー詳細」画面用。参加前にMod構成を確認できるようにする)。
#[tauri::command]
async fn get_server_config(
    app_handle: AppHandle,
    server_id: String,
) -> Result<train_launcher_server_api::ServerConfig, String> {
    let discord_access_token = current_discord_token(&app_handle)
        .await?
        .map(|record| record.access_token);
    let client = train_launcher_server_api::create_client(discord_access_token);
    client
        .get_server_config(&server_id)
        .await
        .map_err(|err| err.to_string())
}

/// ランチャーが既に確認済みのアカウント情報を使い、Discord↔Minecraftアカウントの紐づけを
/// 直接完了させる(初回参加時の注意事項モーダルで同意した後に呼び出される)。
///
/// 通常はMinecraft参加時にゲーム内へ表示される認証コードをDiscordの `/link` コマンドへ
/// 入力する手順だが、ランチャーは既に (1) Discordサインインで確認済みのDiscordアカウント、
/// (2) Microsoft/Xbox認証済みのMinecraftアカウント(UUID・プレイヤー名)の両方を保持して
/// いるため、それらをそのままTRAiN側へ渡して紐づけを完結させる。
#[tauri::command]
async fn link_train_account(app_handle: AppHandle, server_id: String) -> Result<(), String> {
    let discord_access_token = current_discord_token(&app_handle)
        .await?
        .ok_or_else(|| "Discordアカウントでサインインしてください".to_string())?
        .access_token;

    let microsoft_token = store::load_token(Provider::Microsoft)
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "Microsoftアカウントでサインインしてください".to_string())?;
    let mc_uuid = microsoft_token.uuid.ok_or_else(|| {
        "MinecraftのUUIDが取得できていません。サインアウトして再度サインインしてください"
            .to_string()
    })?;
    let mc_name = microsoft_token
        .display_name
        .ok_or_else(|| "Minecraftのプレイヤー名が取得できていません".to_string())?;

    let client = train_launcher_server_api::create_client(Some(discord_access_token));
    client
        .link_account(
            &server_id,
            &train_launcher_server_api::LinkAccountRequest { mc_uuid, mc_name },
        )
        .await
        .map_err(|err| err.to_string())
}

/// 全ランチャー共通のグローバルお知らせを新しい順に取得する(ホーム画面用)。
/// 認証不要(未サインインでも呼べる)。
#[tauri::command]
async fn get_global_announcements(
) -> Result<Vec<train_launcher_server_api::Announcement>, String> {
    let client = train_launcher_server_api::create_client(None);
    client
        .get_global_announcements()
        .await
        .map_err(|err| err.to_string())
}

/// 指定サーバーのお知らせを新しい順に取得する(サーバー詳細画面用)。
/// 認証・非開示ポリシーは `get_server_config` と同じ(所属メンバーのみ閲覧可能)。
#[tauri::command]
async fn get_server_announcements(
    app_handle: AppHandle,
    server_id: String,
) -> Result<Vec<train_launcher_server_api::Announcement>, String> {
    let discord_access_token = current_discord_token(&app_handle)
        .await?
        .map(|record| record.access_token);
    let client = train_launcher_server_api::create_client(discord_access_token);
    client
        .get_server_announcements(&server_id)
        .await
        .map_err(|err| err.to_string())
}


/// フロントエンドへ返す、解決済みMod/リソースパックファイルの情報。
#[derive(Debug, Clone, Serialize)]
struct ResolvedModPayload {
    provider: String,
    project_name: String,
    filename: String,
    /// リクエストされたURL自体が解決された結果は `false`、依存関係として解決された
    /// 結果は `true`。
    is_dependency: bool,
}

impl From<(bool, train_launcher_mods::resolver::ResolvedFile)> for ResolvedModPayload {
    fn from((is_dependency, resolved): (bool, train_launcher_mods::resolver::ResolvedFile)) -> Self {
        let provider = match resolved.provider {
            train_launcher_mods::resolver::ModProvider::Modrinth => "modrinth",
            train_launcher_mods::resolver::ModProvider::CurseForge => "curseforge",
            train_launcher_mods::resolver::ModProvider::Direct => "direct",
        };
        ResolvedModPayload {
            provider: provider.to_string(),
            project_name: resolved.project_name,
            filename: resolved.filename,
            is_dependency,
        }
    }
}

/// 現在設定されているCurseForge APIキー(環境変数から読み込み、未設定なら `None`)。
///
/// CurseForgeのURLを解決する場合にのみ必要。Modrinthのみで完結する場合は不要。
fn optional_curseforge_api_key() -> Option<String> {
    train_launcher_mods::config::curseforge_api_key_from_env().ok()
}

/// 実際に使用するゲームディレクトリを返す。設定画面で上書きされていればそちらを、
/// なければ公式Minecraft Launcherと共有する既定の `.minecraft` 相当ディレクトリを返す。
fn minecraft_root() -> std::path::PathBuf {
    let settings = train_launcher_core::settings::load_settings().unwrap_or_default();
    train_launcher_core::paths::effective_minecraft_root(settings.game_directory.as_deref())
}

/// Mod・リソースパックのインストール先ディレクトリを解決する。
///
/// `profile_id` が指定されている場合はそのプロファイルの
/// [`train_launcher_core::profile::Profile::effective_game_dir`] を、未指定の場合は
/// 全プロファイル共通の `.minecraft` 相当ディレクトリ([`minecraft_root`])を返す。
/// `profile_id` 指定時は [`train_launcher_core::profile::ensure_isolated_game_dir`] を
/// 経由するため、TRAiN管理プロファイルで `game_dir` が未指定であれば、この時点で専用の
/// 隔離フォルダが割り当てられる(既に割り当て済みの場合は何もしない)。
fn resolve_game_dir(profile_id: Option<&str>) -> Result<std::path::PathBuf, String> {
    let root = game_data::shared_root()?;
    let current = read_game_dir(profile_id)?;
    train_launcher_core::backup::ensure_restore_complete(&current).map_err(|err| err.to_string())?;
    let directory = match profile_id {
        Some(id) => {
            let profile = train_launcher_core::profile::ensure_isolated_game_dir(id)
                .map_err(|err| err.to_string())?;
            profile.effective_game_dir(&root)
        }
        None => root,
    };
    train_launcher_core::backup::ensure_restore_complete(&directory).map_err(|err| err.to_string())?;
    Ok(directory)
}

fn read_game_dir(profile_id: Option<&str>) -> Result<std::path::PathBuf, String> {
    let root = game_data::shared_root()?;
    let directory = match profile_id {
        Some(id) => train_launcher_core::profile::get_profile(id)
            .map_err(|err| err.to_string())?.effective_game_dir(&root),
        None => root,
    };
    train_launcher_core::backup::ensure_restore_complete(&directory).map_err(|err| err.to_string())?;
    Ok(directory)
}

/// 指定ディレクトリ内のファイル名一覧を返す(ディレクトリが存在しない場合は空リスト)。
async fn list_directory_files(dir: &std::path::Path) -> Result<Vec<String>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries = tokio::fs::read_dir(dir).await.map_err(|err| err.to_string())?;
    let mut filenames = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|err| err.to_string())? {
        if entry.file_type().await.map(|ft| ft.is_file()).unwrap_or(false) {
            if let Some(name) = entry.file_name().to_str() {
                filenames.push(name.to_string());
            }
        }
    }
    filenames.sort();
    Ok(filenames)
}

/// 指定ディレクトリ内のファイルを削除する。パストラバーサル対策として、`filename` に
/// 区切り文字(`/`、`\`)や `..` が含まれる場合はエラーを返す。
async fn remove_installed_file(dir: &std::path::Path, filename: &str) -> Result<(), String> {
    if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
        return Err("不正なファイル名です".to_string());
    }
    tokio::fs::remove_file(dir.join(filename))
        .await
        .map_err(|err| err.to_string())
}

/// URL指定でModを解決する(プレビューのみ、ダウンロードは行わない)。
///
/// 依存関係(`Required`)も再帰的に解決し、リクエストしたMod自身を先頭とした一覧を返す。
#[tauri::command]
async fn resolve_mod_url(
    url: String,
    minecraft_version: Option<String>,
) -> Result<Vec<ResolvedModPayload>, String> {
    use train_launcher_mods::resolver::{resolve_dependencies, ModReference, ResolveFilter};

    let filter = ResolveFilter {
        minecraft_version,
        mod_loader: None,
    };
    let resolved = resolve_dependencies(
        vec![ModReference { url }],
        &filter,
        optional_curseforge_api_key().as_deref(),
    )
    .await
    .map_err(|err| err.to_string())?;

    Ok(resolved
        .into_iter()
        .enumerate()
        .map(|(index, file)| ResolvedModPayload::from((index > 0, file)))
        .collect())
}

/// 複数URLをまとめて解決する(「Mod導入ウィザード」用)。URLごとに依存関係を解決した上で、
/// 提供元+プロジェクトIDが重複するファイル(同じMod・共通の依存Modなど)は1件にまとめる。
///
/// 戻り値は、いずれかのURLに対して直接指定されたファイルは `is_dependency: false`、
/// 依存関係としてのみ解決されたファイルは `is_dependency: true` となる。
async fn resolve_mod_urls_merged(
    urls: &[String],
    minecraft_version: Option<&str>,
) -> Result<Vec<(bool, train_launcher_mods::resolver::ResolvedFile)>, String> {
    use std::collections::HashSet;
    use train_launcher_mods::resolver::{resolve_dependencies, ModReference, ResolveFilter};

    let filter = ResolveFilter {
        minecraft_version: minecraft_version.map(|value| value.to_string()),
        mod_loader: None,
    };
    let curseforge_api_key = optional_curseforge_api_key();

    let mut merged = Vec::new();
    let mut seen = HashSet::new();
    for url in urls {
        let resolved = resolve_dependencies(
            vec![ModReference { url: url.clone() }],
            &filter,
            curseforge_api_key.as_deref(),
        )
        .await
        .map_err(|err| err.to_string())?;

        for (index, file) in resolved.into_iter().enumerate() {
            let key = (file.provider, file.project_id.clone());
            if !seen.insert(key) {
                continue;
            }
            merged.push((index > 0, file));
        }
    }
    Ok(merged)
}

/// 複数URLをまとめて解決する(プレビューのみ、ダウンロードは行わない)。
/// 「Mod導入ウィザード」で、複数のModを一括で導入内容の確認をする際に使用する。
#[tauri::command]
async fn resolve_mod_urls(
    urls: Vec<String>,
    minecraft_version: Option<String>,
) -> Result<Vec<ResolvedModPayload>, String> {
    let merged = resolve_mod_urls_merged(&urls, minecraft_version.as_deref()).await?;
    Ok(merged.into_iter().map(ResolvedModPayload::from).collect())
}

/// 複数URLをまとめてインストールする(「Mod導入ウィザード」用)。依存関係も含めて
/// ダウンロードし、重複するファイルは1回だけダウンロードする。
///
/// `profile_id` が指定されている場合はそのプロファイル専用のゲームディレクトリへ、
/// 未指定の場合は全プロファイル共通の `.minecraft/mods` ディレクトリへインストールする
/// ([`resolve_game_dir`])。
#[tauri::command]
async fn install_mods(
    app_handle: AppHandle,
    urls: Vec<String>,
    minecraft_version: Option<String>,
    profile_id: Option<String>,
) -> Result<Vec<String>, String> {
    use train_launcher_mods::resolver::download_resolved_file;

    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let merged = resolve_mod_urls_merged(&urls, minecraft_version.as_deref()).await?;
    let dest_dir = resolve_game_dir(profile_id.as_deref())?.join("mods");
    let mut installed = Vec::new();
    for (_, file) in &merged {
        download_resolved_file(file, &dest_dir)
            .await
            .map_err(|err| err.to_string())?;
        installed.push(file.filename.clone());
    }
    Ok(installed)
}

/// URL指定でModをインストールする(依存Modも含めてダウンロードする)。
///
/// `profile_id` が指定されている場合はそのプロファイル専用のゲームディレクトリへ、
/// 未指定の場合は全プロファイル共通の `.minecraft/mods` ディレクトリへインストールする
/// ([`resolve_game_dir`])。
#[tauri::command]
async fn install_mod(
    app_handle: AppHandle,
    url: String,
    minecraft_version: Option<String>,
    profile_id: Option<String>,
) -> Result<Vec<String>, String> {
    use train_launcher_mods::resolver::{
        download_resolved_file, resolve_dependencies, ModReference, ResolveFilter,
    };

    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let filter = ResolveFilter {
        minecraft_version,
        mod_loader: None,
    };
    let resolved = resolve_dependencies(
        vec![ModReference { url }],
        &filter,
        optional_curseforge_api_key().as_deref(),
    )
    .await
    .map_err(|err| err.to_string())?;

    let dest_dir = resolve_game_dir(profile_id.as_deref())?.join("mods");
    let mut installed = Vec::new();
    for file in &resolved {
        download_resolved_file(file, &dest_dir)
            .await
            .map_err(|err| err.to_string())?;
        installed.push(file.filename.clone());
    }
    Ok(installed)
}

/// インストール済みMod(`mods` 直下のファイル)一覧を返す。
/// `profile_id` 省略時は全プロファイル共通のディレクトリを参照する。
#[tauri::command]
async fn list_installed_mods(profile_id: Option<String>) -> Result<Vec<String>, String> {
    let dir = read_game_dir(profile_id.as_deref())?.join("mods");
    list_directory_files(&dir).await
}

/// インストール済みModを削除する。`profile_id` 省略時は全プロファイル共通のディレクトリを
/// 参照する。
#[tauri::command]
async fn remove_installed_mod(
    app_handle: AppHandle,
    filename: String,
    profile_id: Option<String>,
) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let dir = resolve_game_dir(profile_id.as_deref())?.join("mods");
    remove_installed_file(&dir, &filename).await
}

/// URL指定でリソースパックをインストールする。
///
/// `profile_id` が指定されている場合はそのプロファイル専用のゲームディレクトリへ、
/// 未指定の場合は全プロファイル共通の `.minecraft/resourcepacks` ディレクトリへ
/// インストールする([`resolve_game_dir`])。
#[tauri::command]
async fn install_resource_pack(
    app_handle: AppHandle,
    url: String,
    minecraft_version: Option<String>,
    profile_id: Option<String>,
) -> Result<String, String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let dest_dir = resolve_game_dir(profile_id.as_deref())?.join("resourcepacks");
    let path = train_launcher_mods::resource_pack::install_from_url(
        &url,
        minecraft_version.as_deref(),
        optional_curseforge_api_key().as_deref(),
        &dest_dir,
    )
    .await
    .map_err(|err| err.to_string())?;

    Ok(path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string())
}

/// インストール済みリソースパック(`resourcepacks` 直下のファイル)一覧を返す。
/// `profile_id` 省略時は全プロファイル共通のディレクトリを参照する。
#[tauri::command]
async fn list_installed_resource_packs(
    profile_id: Option<String>,
) -> Result<Vec<String>, String> {
    let dir = read_game_dir(profile_id.as_deref())?.join("resourcepacks");
    list_directory_files(&dir).await
}

/// インストール済みリソースパックを削除する。`profile_id` 省略時は全プロファイル共通の
/// ディレクトリを参照する。
#[tauri::command]
async fn remove_installed_resource_pack(
    app_handle: AppHandle,
    filename: String,
    profile_id: Option<String>,
) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let dir = resolve_game_dir(profile_id.as_deref())?.join("resourcepacks");
    remove_installed_file(&dir, &filename).await
}

/// ゲーム終了時にフロントエンドへemitするイベント名。
const GAME_EXITED_EVENT: &str = "game://exited";

/// フロントエンドへemitするゲーム終了情報。
#[derive(Debug, Clone, Serialize)]
struct GameExitedPayload {
    /// プロセスの終了コード。強制終了などで取得できない場合は `None`。
    exit_code: Option<i32>,
}

/// ダウンロード/起動の進行状況をフロントエンドへemitするイベント名。
const LAUNCH_PROGRESS_EVENT: &str = "launch://progress";

/// フロントエンドへemitする進行状況情報。
///
/// `phase` はフロントエンド側での分岐用の機械可読な識別子、`phase_label` は
/// そのまま画面に表示できる日本語ラベル。`total` が0の場合は件数未確定を表す。
#[derive(Debug, Clone, Serialize)]
struct LaunchProgressPayload {
    phase: &'static str,
    phase_label: String,
    completed: usize,
    total: usize,
}

impl From<train_launcher_core::download::DownloadProgress> for LaunchProgressPayload {
    fn from(progress: train_launcher_core::download::DownloadProgress) -> Self {
        use train_launcher_core::download::DownloadPhase;
        let (phase, base_label) = match progress.phase {
            DownloadPhase::FetchingManifest => ("fetching_manifest", "バージョン情報を確認中"),
            DownloadPhase::ClientJar => ("client_jar", "クライアント本体をダウンロード中"),
            DownloadPhase::Libraries => ("libraries", "ライブラリをダウンロード中"),
            DownloadPhase::Assets => ("assets", "アセットをダウンロード中"),
        };
        let phase_label = if progress.total > 0 {
            format!("{base_label} ({}/{})", progress.completed, progress.total)
        } else {
            base_label.to_string()
        };
        LaunchProgressPayload {
            phase,
            phase_label,
            completed: progress.completed,
            total: progress.total,
        }
    }
}

/// 保存済みのMicrosoftトークンを、起動に使えることが確実な状態にして返す。
///
/// MSAのアクセストークンは短命(数十分〜1時間程度)であり、そこから交換したMinecraft
/// アクセストークンも無期限ではない。サインイン時に取得したトークンをそのまま使い続けると、
/// 数時間〜数日後には「起動したMinecraft自体で認証エラーになり再起動を求められる」形で
/// 失敗する(ゲームプロセス自体はエラーの詳細をTRAiN Launcher側へ返さないため、事前に
/// 検知できない)。これを避けるため、起動のたびに保存済み `refresh_token` を使って
/// MSAアクセストークン→Minecraftアクセストークンの交換をやり直し、常に新しいトークンで
/// 起動する(公式ランチャーと同様の挙動)。
///
/// 明確なinvalid_grantだけ資格情報を削除する。一時障害では確認済み本人情報を
/// 明示的な障害時接続用に維持するが、通常起動は必ずエラーで停止する。
async fn ensure_valid_microsoft_token() -> Result<TokenRecord, String> {
    let token = store::load_token(Provider::Microsoft)
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "Microsoftアカウントでサインインしてください".to_string())?;

    let Some(refresh_token) = token.refresh_token.clone() else {
        // リフレッシュトークンが無い(本機能追加前にサインインした等)場合は、
        // 保存済みのアクセストークンをそのまま使う以外に手段が無い。
        return Ok(token);
    };

    let config = config::MicrosoftConfig::from_env().map_err(|err| err.to_string())?;
    let refresh_result = async {
        let msa_token = msa::refresh_access_token(&config, &refresh_token)
            .await?;
        // Preserve refresh-token rotation even if downstream Xbox/Minecraft is unavailable.
        let mut rotated = token.clone();
        rotated.refresh_token = msa_token.refresh_token.clone();
        store::save_token(Provider::Microsoft, &rotated)?;
        let minecraft_token = xbox::exchange_microsoft_token(&msa_token.access_token)
            .await?;
        Ok::<_, train_launcher_auth::AuthError>((msa_token, minecraft_token))
    }
    .await;

    let (msa_token, minecraft_token) = match refresh_result {
        Ok(result) => result,
        Err(err) => {
            return microsoft_refresh_failure(&err, || store::delete_token(Provider::Microsoft));
        }
    };

    let display_name = minecraft_token
        .username
        .clone()
        .or_else(|| token.display_name.clone())
        .unwrap_or_else(|| "Minecraftプレイヤー(ユーザー名取得失敗)".to_string());
    let uuid = minecraft_token.uuid.clone().or_else(|| token.uuid.clone());

    let refreshed = TokenRecord {
        access_token: minecraft_token.access_token,
        refresh_token: msa_token.refresh_token,
        expires_at: msa_token.expires_at,
        display_name: Some(display_name),
        uuid,
        user_id: token.user_id.clone(),
    };
    store::save_token(Provider::Microsoft, &refreshed).map_err(|err| err.to_string())?;
    Ok(refreshed)
}

fn microsoft_refresh_failure<T>(
    error: &train_launcher_auth::AuthError,
    delete: impl FnOnce() -> Result<(), train_launcher_auth::AuthError>,
) -> Result<T, String> {
    if matches!(error, train_launcher_auth::AuthError::InvalidMicrosoftCredential) {
        delete().map_err(|err| format!("失効したMicrosoft資格情報を削除できませんでした: {err}"))?;
        Err("Microsoftアカウントの認証が失効しました。再度サインインしてください".into())
    } else {
        Err("Microsoft / Xbox / Minecraftの認証を更新できないため、通常起動を中止しました。通信・サービス状態を確認してください。保存済み本人情報は維持しています。事前登録済みで管理者が許可中の場合は、サーバー詳細の「障害時接続で起動」を明示的に選べます".into())
    }
}

#[cfg(test)]
mod microsoft_refresh_failure_tests {
    use super::*;
    use train_launcher_auth::AuthError;

    #[test]
    fn transient_normal_failure_preserves_explicit_fallback_capability() {
        let uuid = uuid::Uuid::new_v4().to_string();
        let (mut credential, _) = auth_fallback::generate(uuid.clone(), "Player".into()).unwrap();
        credential.credential_id = uuid::Uuid::new_v4().to_string();
        credential.expires_at = auth_fallback::now_ms().unwrap() + 60_000;
        for error in [
            AuthError::Oauth("network/service failure".into()),
            AuthError::Minecraft("503".into()),
            AuthError::LoopbackIo(std::io::Error::from(std::io::ErrorKind::TimedOut)),
        ] {
            let mut cached = Some(TokenRecord {
                access_token: "old-token".into(), refresh_token: Some("refresh".into()),
                expires_at: Some(0), uuid: Some(uuid.clone()),
                display_name: Some("Player".into()), user_id: None,
            });
            let normal_result: Result<(), String> = microsoft_refresh_failure(&error, || {
                cached.take();
                Ok(())
            });
            assert!(normal_result.is_err());
            auth_fallback::check_credential(&credential, cached.as_ref().unwrap()).unwrap();
        }
    }

    #[test]
    fn definitive_revocation_deletes_and_cleanup_failures_are_reported() {
        let mut deleted = false;
        let result: Result<(), String> = microsoft_refresh_failure(&AuthError::InvalidMicrosoftCredential, || {
            deleted = true;
            Ok(())
        });
        assert!(deleted);
        assert!(result.is_err());
        let result: Result<(), String> = microsoft_refresh_failure(&AuthError::InvalidMicrosoftCredential, || {
            Err(AuthError::Keyring(keyring::Error::NoEntry))
        });
        assert!(result.unwrap_err().contains("削除できません"));
    }
}

/// プロファイルを指定してMinecraftをダウンロード(未取得分のみ)した上で起動する
/// (`launch_minecraft`/`join_train_server` 共通の実装)。
///
/// Minecraft自体の起動にはMicrosoftアカウントでのサインインが必須(Discordサインインのみ
/// では起動できない)。ダウンロードは初回のみ発生し、2回目以降はSHA1が一致するファイルは
/// スキップされる。ダウンロード・起動の進行状況は `launch://progress` イベントで随時
/// フロントエンドへ通知する。起動後はプロセスの終了を待たずに即座に制御を返し、終了時に
/// `game://exited` イベントをフロントエンドへemitする。
///
/// ゲームデータは公式Minecraft Launcherと共有するディレクトリ
/// (`train_launcher_core::paths::default_minecraft_root`、`.minecraft` 相当)に保存する。
async fn launch_profile(
    app_handle: AppHandle,
    profile: train_launcher_core::profile::Profile,
    activity: game_activity::ActivityLease,
) -> Result<(), String> {
    launch_profile_with_fallback(app_handle, profile, activity, None).await
}

async fn launch_profile_with_fallback(
    app_handle: AppHandle,
    profile: train_launcher_core::profile::Profile,
    activity: game_activity::ActivityLease,
    fallback: Option<auth_fallback::LaunchContext>,
) -> Result<(), String> {
    let mut profile = profile;
    let settings = train_launcher_core::settings::load_settings()
        .map_err(|err| format!("Javaの起動設定を読み込めませんでした: {err}"))?;
    let launcher_root = train_launcher_core::paths::effective_minecraft_root(settings.game_directory.as_deref());
    train_launcher_core::backup::ensure_restore_complete(&profile.effective_game_dir(&launcher_root))
        .map_err(|err| err.to_string())?;
    let preferred_java_paths: Vec<String> = profile
        .java_path
        .iter()
        .chain(settings.java_path.iter())
        .cloned()
        .collect();

    let token = if let Some(context) = &fallback {
        let token = store::load_token(Provider::Microsoft).map_err(|err| err.to_string())?
            .ok_or("確認済みのMinecraftアカウントがありません。復旧後にサインインしてください")?;
        auth_fallback::check_credential(&context.credential, &token)?;
        token
    } else {
        ensure_valid_microsoft_token().await?
    };
    let uuid = token.uuid.clone().ok_or_else(|| {
        "MinecraftのUUIDが取得できていません。サインアウトして再度サインインしてください"
            .to_string()
    })?;
    let username = token
        .display_name
        .clone()
        .unwrap_or_else(|| "Player".to_string());

    // 公式Minecraft Launcherと同じ `.minecraft` 相当のディレクトリを共有する
    // (二重ダウンロードを避け、どちらのランチャーからでも同じファイルを再利用できるようにする)。
    let paths = train_launcher_core::paths::LauncherPaths::new(&launcher_root);
    let java_progress = |message: &str| {
        if let Err(err) = app_handle.emit(
            LAUNCH_PROGRESS_EVENT,
            LaunchProgressPayload {
                phase: "preparing_java",
                phase_label: message.to_string(),
                completed: 0,
                total: 0,
            },
        ) {
            eprintln!("failed to emit Java progress event: {err}");
        }
    };
    java_progress("必要なJavaバージョンを確認中...");
    let base_version = if fallback.is_some() {
        train_launcher_core::version_manifest::resolve_cached_version(&profile.minecraft_version, &paths).await
            .map_err(|err| format!("ゲームの事前準備を確認してください（復旧後に通常起動）: {err}"))?
    } else {
        train_launcher_core::version_manifest::resolve_version(&profile.minecraft_version, &paths).await
            .map_err(|err| err.to_string())?
    };
    let required_java = train_launcher_core::java::required_major_version(&base_version.details)
        .map_err(|err| err.to_string())?;
    let mut java = train_launcher_core::java::ensure_runtime(
        required_java,
        &preferred_java_paths,
        &launcher_root,
        &java_progress,
    )
    .await
    .map_err(|err| err.to_string())?;

    // Modローダーが指定されている場合、`minecraft_version`(バニラ)を基準にローダーを
    // 自動導入し、以降のダウンロード/起動には導入後のバージョンID(例:
    // `fabric-loader-0.19.5-1.20.4`)を使う。未導入の場合のみ実際のインストールが走る。
    let resolved_version = if fallback.is_some() {
        let game_version = auth_fallback::cached_fabric_id(
            &launcher_root, profile.mod_loader_version.as_deref(),
        )?;
        train_launcher_core::version_manifest::resolve_cached_version(&game_version, &paths).await
            .map_err(|err| format!("Fabricの事前準備を確認してください: {err}"))?
    } else if let Some(loader_name) = profile.mod_loader.clone() {
        let loader_kind = train_launcher_core::mod_loader::ModLoaderKind::parse(&loader_name)
            .ok_or_else(|| format!("未対応のModローダーです: {loader_name}"))?;

        let _ = app_handle.emit(
            LAUNCH_PROGRESS_EVENT,
            LaunchProgressPayload {
                phase: "installing_mod_loader",
                phase_label: "Modローダーを導入中...".to_string(),
                completed: 0,
                total: 0,
            },
        );

        let game_version = train_launcher_core::mod_loader::ensure_mod_loader_installed(
            loader_kind,
            &base_version.id,
            profile.mod_loader_version.as_deref(),
            &launcher_root,
            &java.executable.to_string_lossy(),
        )
        .await
        .map_err(|err| err.to_string())?;
        train_launcher_core::version_manifest::resolve_version(&game_version, &paths)
            .await
            .map_err(|err| err.to_string())?
    } else {
        base_version
    };

    let final_required_java =
        train_launcher_core::java::required_major_version(&resolved_version.details)
            .map_err(|err| err.to_string())?;
    if final_required_java != required_java {
        java = train_launcher_core::java::ensure_runtime(
            final_required_java,
            &preferred_java_paths,
            &launcher_root,
            &java_progress,
        )
        .await
        .map_err(|err| err.to_string())?;
    }
    // 自動選択結果はこの起動だけに適用し、保存済みのユーザー設定は上書きしない。
    profile.java_path = Some(java.executable.to_string_lossy().into_owned());

    let progress_handle = app_handle.clone();
    let on_progress: train_launcher_core::download::ProgressCallback =
        std::sync::Arc::new(move |progress| {
            let payload = LaunchProgressPayload::from(progress);
            if let Err(err) = progress_handle.emit(LAUNCH_PROGRESS_EVENT, payload) {
                eprintln!("failed to emit launch progress event: {err}");
            }
        });

    let resolved_version = train_launcher_core::download::prepare_resolved_version_files(
        resolved_version,
        &launcher_root,
        on_progress,
        fallback.is_some(),
    )
    .await
    .map_err(|err| err.to_string())?;

    let _ = app_handle.emit(
        LAUNCH_PROGRESS_EVENT,
        LaunchProgressPayload {
            phase: "launching",
            phase_label: format!(
                "Java {} で起動中... ({})",
                java.major_version,
                java.executable.display()
            ),
            completed: 0,
            total: 0,
        },
    );

    let auth = train_launcher_core::launch::LaunchAuth {
        username,
        uuid,
        // Do not expose a cached (possibly expired) Minecraft token to an outage launch.
        access_token: if fallback.is_some() { "0".into() } else { token.access_token },
    };

    let game_dir = profile.effective_game_dir(&launcher_root);
    let private_ticket = if let Some(context) = &fallback {
        auth_fallback::check_companion(&game_dir, &profile.managed_mod_filenames)?;
        let discord = current_discord_token(&app_handle).await?
            .ok_or("Discordでサインインしてください")?;
        if discord.user_id.as_deref() != Some(context.discord_id.as_str()) {
            return Err("Discordアカウントが変更されました。障害時接続をやり直してください".into());
        }
        let client = train_launcher_server_api::create_client(Some(discord.access_token));
        let status = client.fallback_status(&context.server_id).await.map_err(|err| err.to_string())?;
        auth_fallback::check_status(&status, auth_fallback::now_ms()?, true)?;
        let ticket = client.fallback_ticket(&context.server_id, &context.credential.credential_id)
            .await.map_err(|err| err.to_string())?;
        Some(auth_fallback::PrivateTicket::create(&ticket, context, app_handle.state::<auth_fallback::TicketRegistry>().inner().clone())?)
    } else { None };
    // クラッシュレポートのファイル時刻と比較するため、起動直前の時刻を少し余裕を持って記録する
    let launched_at = SystemTime::now()
        .checked_sub(Duration::from_secs(5))
        .unwrap_or(UNIX_EPOCH);
    let mut child = train_launcher_core::launch::launch_with_fallback(
        &profile,
        &resolved_version,
        &launcher_root,
        &game_dir,
        &auth,
        private_ticket.as_ref().zip(fallback.as_ref()).map(|(ticket, context)| (ticket.path.as_path(), context.address.as_str())),
    )
    .await
    .map_err(|err| err.to_string())?;
    let crash_watch = crash_reports::CrashWatch {
        server_id: profile.server_id.clone(),
        profile_name: profile.name.clone(),
        minecraft_version: profile.minecraft_version.clone(),
        mod_loader: profile.mod_loader.as_ref().map(|loader| match &profile.mod_loader_version {
            Some(version) => format!("{loader} {version}"),
            None => loader.clone(),
        }),
        game_dir: game_dir.clone(),
        launched_at,
        access_token: auth.access_token.clone(),
    };

    // ホーム画面の「最近使ったプロファイル」表示用に最終起動日時を記録する。
    // 記録に失敗してもゲーム自体の起動は継続させたいため、エラーはログ出力のみに留める。
    if let Err(err) = train_launcher_core::profile::mark_launched(&profile.id) {
        eprintln!("failed to record last launched profile: {err}");
    }

    let _ = app_handle.emit(
        LAUNCH_PROGRESS_EVENT,
        LaunchProgressPayload {
            phase: "launched",
            phase_label: "起動しました".to_string(),
            completed: 1,
            total: 1,
        },
    );

    tauri::async_runtime::spawn(async move {
        // Keep the file until consumed, process exit, or expiration, whichever comes first.
        let mut private_ticket = private_ticket;
        let expiry_wait = async {
            if let Some(ticket) = &private_ticket {
                let now = match auth_fallback::now_ms() {
                    Ok(now) => now,
                    Err(err) => { eprintln!("failed to check auth fallback ticket expiry: {err}"); u64::MAX },
                };
                let delay = ticket.expires_at.saturating_sub(now);
                tokio::time::sleep(Duration::from_millis(delay)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let first_exit = tokio::select! {
            status = child.wait() => Some(status),
            _ = expiry_wait => None,
        };
        private_ticket.take();
        let exit_code = match match first_exit { Some(status) => status, None => child.wait().await } {
            Ok(status) => status.code(),
            Err(err) => {
                eprintln!("failed to wait for Minecraft: {err}");
                None
            }
        };
        drop(activity);
        if let Err(err) = app_handle.emit(GAME_EXITED_EVENT, GameExitedPayload { exit_code }) {
            eprintln!("failed to emit game exited event: {err}");
        }
        crash_watch.check_after_exit(&app_handle, exit_code).await;
    });

    Ok(())
}

/// 指定プロファイルのMinecraftをダウンロード(未取得分のみ)した上で起動する。
///
/// TRAiNサーバー用プロファイルの場合は、起動前に [`sync_train_server_profile`] で最新の
/// サーバー設定へ同期する(ランチャー起動中にサーバー側が更新された場合でも、古い
/// Mod構成のまま接続してしまわないようにするため)。戻り値は同期時のダウンロード警告一覧
/// (TRAiN以外のプロファイルでは常に空)。
#[tauri::command]
async fn launch_minecraft(app_handle: AppHandle, profile_id: String) -> Result<Vec<String>, String> {
    let activity = app_handle.state::<GameActivity>().begin_launch()?;
    let current = train_launcher_core::profile::get_profile(&profile_id).map_err(|err| err.to_string())?;
    train_launcher_core::backup::ensure_restore_complete(&current.effective_game_dir(&game_data::shared_root()?))
        .map_err(|err| err.to_string())?;
    if let Some(server_id) = train_server_id(&current) {
        let (profile, download_warnings) =
            sync_train_server_profile(&app_handle, server_id, current.name.clone()).await?;
        launch_profile(app_handle, profile, activity).await?;
        return Ok(download_warnings);
    }
    // TRAiN管理プロファイルで `game_dir` が未指定であれば、専用の隔離フォルダを割り当てる
    // (既存のMod・リソースパック管理ファイルがあれば併せて移行する)。
    let profile = train_launcher_core::profile::ensure_isolated_game_dir(&profile_id)
        .map_err(|err| err.to_string())?;
    launch_profile(app_handle, profile, activity).await?;
    Ok(Vec::new())
}

/// 起動前にTRAiN APIと同期すべきプロファイルであれば、そのサーバーIDを返す。
fn train_server_id(profile: &train_launcher_core::profile::Profile) -> Option<String> {
    if profile.source != train_launcher_core::profile::ProfileSource::Train {
        return None;
    }
    profile
        .server_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod train_server_id_tests {
    use super::train_server_id;
    use train_launcher_core::profile::Profile;

    fn profile(value: serde_json::Value) -> Profile {
        let mut base = serde_json::json!({
            "id": "p",
            "name": "p",
            "minecraft_version": "1.21",
        });
        base.as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn train_profile_with_server_id_is_synced() {
        let p = profile(serde_json::json!({ "server_id": "abc", "source": "train" }));
        assert_eq!(train_server_id(&p).as_deref(), Some("abc"));
    }

    #[test]
    fn profiles_without_server_are_not_synced() {
        assert_eq!(train_server_id(&profile(serde_json::json!({}))), None);
        assert_eq!(
            train_server_id(&profile(serde_json::json!({ "server_id": "  " }))),
            None
        );
        assert_eq!(
            train_server_id(&profile(
                serde_json::json!({ "server_id": "abc", "source": "official" })
            )),
            None
        );
    }
}

/// `filenames` の中から `keep` に含まれないものを `dir` から削除し、削除後(=`keep`との
/// 共通部分のみを残した)一覧を返す。`join_train_server` が、共有フォルダを使う各TRAiN
/// プロファイルの管理ファイルを整理するために使う。個別のファイル削除に失敗しても処理は
/// 継続する(ログ出力のみ)。
async fn prune_stale_managed_files(
    filenames: &[String],
    keep: &std::collections::HashSet<String>,
    dir: &std::path::Path,
) -> Vec<String> {
    let mut remaining = Vec::new();
    for filename in filenames {
        if keep.contains(filename) {
            remaining.push(filename.clone());
            continue;
        }
        let path = dir.join(filename);
        if path.exists() {
            if let Err(err) = tokio::fs::remove_file(&path).await {
                eprintln!("failed to remove stale managed file {path:?}: {err}");
            }
        }
    }
    remaining
}

#[cfg(test)]
mod prune_stale_managed_files_tests {
    use super::prune_stale_managed_files;
    use std::collections::HashSet;

    #[tokio::test]
    async fn removes_files_not_in_keep_set_and_returns_remaining() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old-mod.jar"), b"old").unwrap();
        std::fs::write(dir.path().join("kept-mod.jar"), b"kept").unwrap();

        let filenames = vec!["old-mod.jar".to_string(), "kept-mod.jar".to_string()];
        let keep: HashSet<String> = ["kept-mod.jar".to_string()].into_iter().collect();

        let remaining = prune_stale_managed_files(&filenames, &keep, dir.path()).await;

        assert_eq!(remaining, vec!["kept-mod.jar".to_string()]);
        assert!(!dir.path().join("old-mod.jar").exists());
        assert!(dir.path().join("kept-mod.jar").exists());
    }

    #[tokio::test]
    async fn does_not_touch_files_outside_the_managed_list() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("user-added.jar"), b"user").unwrap();

        // 「user-added.jar」は呼び出し側(このプロファイルの管理ファイル一覧)に
        // 含まれていないため、keepが空でも削除対象にならないことを確認する。
        let filenames: Vec<String> = Vec::new();
        let keep: HashSet<String> = HashSet::new();

        let remaining = prune_stale_managed_files(&filenames, &keep, dir.path()).await;

        assert!(remaining.is_empty());
        assert!(dir.path().join("user-added.jar").exists());
    }

    #[tokio::test]
    async fn missing_file_in_managed_list_is_silently_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let filenames = vec!["already-deleted.jar".to_string()];
        let keep: HashSet<String> = HashSet::new();

        let remaining = prune_stale_managed_files(&filenames, &keep, dir.path()).await;

        assert!(remaining.is_empty());
    }
}

/// TRAiN管理サーバーへ参加する。
///
/// サーバー設定(`ServerConfig`、接続先/Minecraftバージョン/Modローダー/Mod・リソースパック
/// URL一覧)をTRAiN APIから取得し、そのサーバー専用のプロファイルを自動作成/更新した上で、
/// 指定されたMod・リソースパックを依存関係含めて解決・インストールし、最後に起動する。
/// 同じサーバーに再度参加した場合は、既存の同名プロファイルを更新する(サーバー側の
/// バージョン/Mod構成の変更を追従させるため)。
///
/// 個々のMod・リソースパックのダウンロードが失敗しても(TRAiN側のmanifestが古いファイルを
/// 参照している等)、全体を中断せず該当ファイルのみスキップして続行する。失敗したファイル名
/// と理由の一覧を戻り値で返し、呼び出し側(フロントエンド)で警告として表示できるようにする。
#[tauri::command]
async fn join_train_server(
    app_handle: AppHandle,
    server_id: String,
    server_name: String,
) -> Result<Vec<String>, String> {
    let activity = app_handle.state::<GameActivity>().begin_launch()?;
    let (profile, download_warnings) =
        sync_train_server_profile(&app_handle, server_id, server_name).await?;
    launch_profile(app_handle, profile, activity).await?;
    Ok(download_warnings)
}

#[tauri::command]
async fn get_auth_fallback_status(app_handle: AppHandle, server_id: String)
    -> Result<train_launcher_server_api::fallback::FallbackStatus, String> {
    uuid::Uuid::parse_str(&server_id).map_err(|_| "サーバーIDが不正です")?;
    let discord = current_discord_token(&app_handle).await?.ok_or("Discordでサインインしてください")?;
    train_launcher_server_api::create_client(Some(discord.access_token))
        .fallback_status(&server_id).await.map_err(|err| err.to_string())
}

#[tauri::command]
async fn enroll_auth_fallback(app_handle: AppHandle, server_id: String, consent: bool) -> Result<u64, String> {
    if !consent {
        return Err("事前登録には説明を確認した上での同意が必要です".into());
    }
    let credentials = app_handle.state::<auth_fallback::Credentials>();
    let _guard = credentials.0.lock().await;
    uuid::Uuid::parse_str(&server_id).map_err(|_| "サーバーIDが不正です")?;
    let discord = current_discord_token(&app_handle).await?.ok_or("Discordでサインインしてください")?;
    let discord_id = discord.user_id.ok_or("Discordで再サインインしてください")?;
    let client = train_launcher_server_api::create_client(Some(discord.access_token));
    let status = client.fallback_status(&server_id).await.map_err(|err| err.to_string())?;
    auth_fallback::check_status(&status, auth_fallback::now_ms()?, false)?;
    let token = ensure_valid_microsoft_token().await?;
    if token.access_token.len() > 3072 {
        return Err("Minecraft認証トークンが登録APIの上限を超えています。管理者に確認してください".into());
    }
    let (uuid, name) = auth_fallback::identity(&token)?;
    let (mut credential, public_key) = auth_fallback::generate(uuid, name)?;
    // Fail before remote registration if the OS store cannot persist the private key.
    auth_fallback::save(&server_id, &discord_id, &credential)?;
    let receipt = client.enroll_fallback(&server_id, &train_launcher_server_api::fallback::CredentialRequest {
        public_key, minecraft_access_token: token.access_token,
    }).await.map_err(|err| err.to_string())?;
    let now = auth_fallback::now_ms()?;
    let expires_at = auth_fallback::credential_expiry(&receipt, now)?;
    credential.credential_id = receipt.credential_id;
    credential.expires_at = expires_at;
    auth_fallback::save(&server_id, &discord_id, &credential)?;
    Ok(credential.expires_at)
}

#[tauri::command]
async fn join_train_server_fallback(app_handle: AppHandle, server_id: String, server_name: String) -> Result<Vec<String>, String> {
    let credentials = app_handle.state::<auth_fallback::Credentials>();
    let _guard = credentials.0.lock().await;
    let activity = app_handle.state::<GameActivity>().begin_launch()?;
    let discord = current_discord_token(&app_handle).await?.ok_or("Discordでサインインしてください")?;
    let discord_id = discord.user_id.ok_or("Discordで再サインインしてください")?;
    let credential = auth_fallback::load(&server_id, &discord_id)?
        .ok_or("事前登録がありません。Minecraft認証サービスの復旧後に登録してください")?;
    let token = store::load_token(Provider::Microsoft).map_err(|err| err.to_string())?
        .ok_or("確認済みのMinecraftアカウントがありません。復旧後にサインインしてください")?;
    auth_fallback::check_credential(&credential, &token)?;
    let client = train_launcher_server_api::create_client(Some(discord.access_token));
    let status = client.fallback_status(&server_id).await.map_err(|err| err.to_string())?;
    auth_fallback::check_status(&status, auth_fallback::now_ms()?, true)?;
    let (profile, warnings) = sync_train_server_profile(&app_handle, server_id.clone(), server_name).await?;
    if profile.minecraft_version != "1.21.1" || profile.mod_loader.as_deref() != Some("fabric") {
        return Err("障害時接続はMinecraft 1.21.1 / Fabric専用です。管理者に配布設定を確認してください".into());
    }
    if !warnings.is_empty() {
        return Err(format!("障害時接続の準備を完了できませんでした: {}", warnings.join("\n")));
    }
    let address = profile.last_server_address.clone().ok_or("接続先を登録できませんでした")?;
    let context = auth_fallback::LaunchContext { server_id, discord_id, address, credential };
    launch_profile_with_fallback(app_handle.clone(), profile, activity, Some(context)).await?;
    Ok(warnings)
}

fn configured_loader_version(
    config: &train_launcher_server_api::ServerConfig,
) -> Result<Option<String>, String> {
    if config.mod_loader.as_deref() != Some("fabric") {
        return Ok(None);
    }
    let Some(version) = config.fabric_loader_version.as_deref() else {
        return Ok(None);
    };
    if version.is_empty() || version.len() > 64
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || !version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err("配布設定のFabric Loaderバージョンが不正です。管理者に確認してください".into());
    }
    Ok(Some(version.to_string()))
}

#[cfg(test)]
mod configured_loader_tests {
    use super::configured_loader_version;
    use train_launcher_server_api::ServerConfig;

    fn config(version: Option<&str>, loader: &str) -> ServerConfig {
        serde_json::from_value(serde_json::json!({
            "server_id": "workspace", "address": "workspace.example.com:25565",
            "minecraft_version": "1.21.1", "mod_loader": loader,
            "fabric_loader_version": version, "mod_urls": [], "resource_pack_urls": []
        })).unwrap()
    }

    #[test]
    fn api_pin_survives_serialization_and_legacy_configs_keep_default_selection() {
        let config = config(Some("0.19.5"), "fabric");
        let restored: ServerConfig = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(configured_loader_version(&restored).unwrap().as_deref(), Some("0.19.5"));
        let mut profile: train_launcher_core::profile::Profile =
            serde_json::from_value(serde_json::json!({
                "id": "train-workspace", "name": "Workspace",
                "minecraft_version": restored.minecraft_version,
                "mod_loader": restored.mod_loader, "server_id": restored.server_id,
            })).unwrap();
        profile.mod_loader_version = configured_loader_version(&config).unwrap();
        let saved: train_launcher_core::profile::Profile =
            serde_json::from_str(&serde_json::to_string(&profile).unwrap()).unwrap();
        assert_eq!(saved.mod_loader_version.as_deref(), Some("0.19.5"));
        assert_eq!(saved.server_id.as_deref(), Some("workspace"));
        assert_eq!(configured_loader_version(&self::config(None, "fabric")).unwrap(), None);
        assert_eq!(configured_loader_version(&self::config(Some("0.19.5"), "forge")).unwrap(), None);
    }

    #[test]
    fn invalid_api_pin_stops_launch_instead_of_selecting_latest() {
        for version in ["", "../0.19.5", "0.19.5/extra", "0.19.5?extra", " 0.19.5", "0.19.5\n"] {
            assert!(configured_loader_version(&config(Some(version), "fabric")).is_err());
        }
    }
}

/// TRAiN APIから最新のサーバー設定を取得し、サーバー専用プロファイルとMod・リソース
/// パック・servers.dat・options.txtを同期する(起動はしない)。
///
/// [`join_train_server`] と、ホーム/プロファイル画面からTRAiNプロファイルを起動する
/// [`launch_minecraft`] の両方から呼ばれる。ランチャー起動中にサーバー側の構成が
/// 更新されても、どの画面から起動しても必ず最新の構成で接続できるようにするため。
async fn sync_train_server_profile(
    app_handle: &AppHandle,
    server_id: String,
    server_name: String,
) -> Result<(train_launcher_core::profile::Profile, Vec<String>), String> {
    use train_launcher_core::profile::{Profile, ProfileSource};
    use train_launcher_mods::resolver::{download_resolved_file, resolved_file_from_direct_url};

    let _ = app_handle.emit(
        LAUNCH_PROGRESS_EVENT,
        LaunchProgressPayload {
            phase: "fetching_server_config",
            phase_label: "サーバー設定を取得中...".to_string(),
            completed: 0,
            total: 0,
        },
    );

    let discord_access_token = current_discord_token(&app_handle)
        .await?
        .map(|record| record.access_token);
    let client = train_launcher_server_api::create_client(discord_access_token);
    let server_config = client
        .get_server_config(&server_id)
        .await
        .map_err(|err| err.to_string())?;

    // サーバーごとに固定のプロファイルIDを使う(再度参加した場合は同じプロファイルを更新し、
    // サーバー側の設定変更をそのまま反映する)。
    // Mod・リソースパックはサーバーごとに専用の隔離フォルダ(`game_dir`)で管理する
    // ([`train_launcher_core::profile::ensure_isolated_game_dir`]が下記の
    // create_profile/update_profile呼び出し後に割り当てる)。以前はサーバーごとの隔離
    // フォルダが公式ランチャー側からプロファイルごと見えなくなる問題があり一度廃止したが、
    // 原因は「`launcher_profiles.json`への同期時点でフォルダの実体がまだ存在しない」
    // ことだったと判明したため、`ensure_isolated_game_dir`側で同期前に必ずフォルダを
    // 作成するよう修正した上で再度有効化した。
    let profile_id = format!("train-{server_id}");
    // 既存プロファイルがあれば、servers.dat上の同一エントリを判別するために前回登録した
    // アドレス・options.txt上で既に自動有効化済みのリソースパック一覧・前回インストールした
    // 管理ファイル一覧・割り当て済みの隔離フォルダを引き継ぐ(新規プロファイル作成時は
    // いずれも空)。
    let previous_profile = match train_launcher_core::profile::get_profile(&profile_id) {
        Ok(previous) => {
            train_launcher_core::backup::ensure_restore_complete(
                &previous.effective_game_dir(&game_data::shared_root()?),
            ).map_err(|err| err.to_string())?;
            Some(previous)
        }
        Err(train_launcher_core::CoreError::ProfileNotFound(_)) => None,
        Err(err) => return Err(err.to_string()),
    };
    let profile = Profile {
        id: profile_id.clone(),
        name: server_name,
        minecraft_version: server_config.minecraft_version.clone(),
        mod_loader: server_config.mod_loader.clone(),
        mod_loader_version: configured_loader_version(&server_config)?,
        server_id: Some(server_id),
        game_dir: previous_profile
            .as_ref()
            .and_then(|profile| profile.game_dir.clone()),
        java_path: previous_profile
            .as_ref()
            .and_then(|profile| profile.java_path.clone()),
        max_memory_mb: previous_profile.as_ref().and_then(|profile| profile.max_memory_mb),
        source: ProfileSource::Train,
        last_launched_at: previous_profile.as_ref().and_then(|profile| profile.last_launched_at.clone()),
        last_server_address: previous_profile
            .as_ref()
            .and_then(|profile| profile.last_server_address.clone()),
        enabled_resource_packs: previous_profile
            .as_ref()
            .map(|profile| profile.enabled_resource_packs.clone())
            .unwrap_or_default(),
        managed_mod_filenames: previous_profile
            .as_ref()
            .map(|profile| profile.managed_mod_filenames.clone())
            .unwrap_or_default(),
        managed_resource_pack_filenames: previous_profile
            .map(|profile| profile.managed_resource_pack_filenames)
            .unwrap_or_default(),
    };
    match train_launcher_core::profile::create_profile(profile.clone()) {
        Ok(()) => {}
        Err(train_launcher_core::CoreError::ProfileAlreadyExists(_)) => {
            train_launcher_core::profile::update_profile(profile.clone())
                .map_err(|err| err.to_string())?;
        }
        Err(err) => return Err(err.to_string()),
    }
    // `game_dir` が未指定であれば専用の隔離フォルダを割り当てる(既存の管理ファイルが
    // あれば移行する)。以降はこの呼び出しが返す(隔離フォルダ割り当て済みの)プロファイルを
    // 使う。
    let mut profile = train_launcher_core::profile::ensure_isolated_game_dir(&profile_id)
        .map_err(|err| err.to_string())?;

    let profile_game_dir = profile.effective_game_dir(&minecraft_root());
    train_launcher_core::backup::ensure_restore_complete(&profile_game_dir)
        .map_err(|err| err.to_string())?;

    // このプロファイル自身について、サーバー側でMod構成が変更され今回のURL一覧に
    // 含まれなくなったファイルがあれば、専用フォルダから削除する。判定は「管理ファイル
    // 一覧(`managed_mod_filenames`/`managed_resource_pack_filenames`)に記録されているか」
    // のみで行うため、ユーザーが手動で追加したMod・独自の`game_dir`を指定している
    // プロファイルのファイルには一切触れない。
    let keep_mod_filenames: std::collections::HashSet<String> = server_config
        .mod_urls
        .iter()
        .map(|url| resolved_file_from_direct_url(url).filename)
        .collect();
    let keep_resource_pack_filenames: std::collections::HashSet<String> = server_config
        .resource_pack_urls
        .iter()
        .map(|url| resolved_file_from_direct_url(url).filename)
        .collect();
    profile.managed_mod_filenames = prune_stale_managed_files(
        &profile.managed_mod_filenames,
        &keep_mod_filenames,
        &profile_game_dir.join("mods"),
    )
    .await;
    profile.managed_resource_pack_filenames = prune_stale_managed_files(
        &profile.managed_resource_pack_filenames,
        &keep_resource_pack_filenames,
        &profile_game_dir.join("resourcepacks"),
    )
    .await;

    // まだ専用フォルダへ移行していない(`game_dir`が未指定のままの)他のTRAiNプロファイルが、
    // 公式Minecraft Launcherと共有する `.minecraft` フォルダに配置したまま残している
    // Mod・リソースパックを掃除する(そのプロファイル自身が次回参加/起動時に専用フォルダへ
    // 移行されるまでの経過的な処理。このプロファイル自身は既に専用フォルダへ移行済みのため
    // 対象外)。
    {
        let shared_root = minecraft_root();
        let shared_mods_dir = shared_root.join("mods");
        let shared_resourcepacks_dir = shared_root.join("resourcepacks");
        let empty_keep_set: std::collections::HashSet<String> = std::collections::HashSet::new();

        match train_launcher_core::profile::list_profiles() {
            Ok(all_profiles) => {
                for mut other in all_profiles {
                    if other.source != ProfileSource::Train || other.id == profile.id {
                        continue;
                    }
                    let uses_shared_dir = other
                        .game_dir
                        .as_deref()
                        .map(str::trim)
                        .map(str::is_empty)
                        .unwrap_or(true);
                    if !uses_shared_dir {
                        continue;
                    }
                    let pruned_mods = prune_stale_managed_files(
                        &other.managed_mod_filenames,
                        &empty_keep_set,
                        &shared_mods_dir,
                    )
                    .await;
                    let pruned_packs = prune_stale_managed_files(
                        &other.managed_resource_pack_filenames,
                        &empty_keep_set,
                        &shared_resourcepacks_dir,
                    )
                    .await;
                    if pruned_mods.len() != other.managed_mod_filenames.len()
                        || pruned_packs.len() != other.managed_resource_pack_filenames.len()
                    {
                        other.managed_mod_filenames = pruned_mods;
                        other.managed_resource_pack_filenames = pruned_packs;
                        if let Err(err) = train_launcher_core::profile::update_profile(other) {
                            eprintln!("failed to persist pruned managed files: {err}");
                        }
                    }
                }
            }
            Err(err) => {
                eprintln!("failed to list profiles for shared folder cleanup: {err}");
            }
        }
    }

    // TRAiNサーバー設定のmod_urls/resource_pack_urlsは、TRAiN側で既にバージョン適合・
    // 再配布可否の確認を終えた直接ダウンロードURL(Modrinth/CurseForgeのプロジェクトページ
    // URLではない)。resolve_dependencies()/resource_pack::install_from_url()へ渡すと
    // プロジェクトID・スラッグとして誤認識され404になるため、解決を経由せず直接ダウンロード
    // する(詳細はTRAiNリポジトリの docs/LAUNCHER-API.md 参照)。
    // 1件のダウンロード失敗(サーバー側manifestが古いファイルを参照している等)で全体を
    // 中断すると、他のMod/リソースパックが正常でも一切起動できなくなってしまう。ここでは
    // 失敗したファイルのみスキップして続行し、失敗一覧を戻り値として呼び出し側へ返す。
    let mut download_warnings: Vec<String> = Vec::new();
    let mut installed_resource_pack_filenames: Vec<String> = Vec::new();
    // 実際にディスク上へ配置できた(=このプロファイルが引き続き「管理している」と
    // 見なせる)ファイル名一覧。ダウンロードに失敗しても、以前のダウンロードで既に
    // ファイルが存在していれば管理対象として引き続き扱う(次回参加時に誤って
    // 「他プロファイルのファイル」として削除されないようにするため)。
    let mut managed_mod_filenames: Vec<String> = Vec::new();
    let mut managed_resource_pack_filenames: Vec<String> = Vec::new();

    if !server_config.mod_urls.is_empty() {
        let dest_dir = profile_game_dir.join("mods");
        let total = server_config.mod_urls.len();
        for (index, url) in server_config.mod_urls.iter().enumerate() {
            let resolved = resolved_file_from_direct_url(url);
            let _ = app_handle.emit(
                LAUNCH_PROGRESS_EVENT,
                LaunchProgressPayload {
                    phase: "installing_mods",
                    phase_label: format!(
                        "Modを導入中({}/{total}): {}",
                        index + 1,
                        resolved.filename
                    ),
                    completed: index,
                    total,
                },
            );
            if let Err(err) = download_resolved_file(&resolved, &dest_dir).await {
                download_warnings.push(format!("Mod「{}」: {err}", resolved.filename));
            }
            if dest_dir.join(&resolved.filename).exists() {
                managed_mod_filenames.push(resolved.filename);
            }
        }
    }

    if !server_config.resource_pack_urls.is_empty() {
        let dest_dir = profile_game_dir.join("resourcepacks");
        let total = server_config.resource_pack_urls.len();
        for (index, url) in server_config.resource_pack_urls.iter().enumerate() {
            let resolved = resolved_file_from_direct_url(url);
            let _ = app_handle.emit(
                LAUNCH_PROGRESS_EVENT,
                LaunchProgressPayload {
                    phase: "installing_resource_packs",
                    phase_label: format!(
                        "リソースパックを導入中({}/{total}): {}",
                        index + 1,
                        resolved.filename
                    ),
                    completed: index,
                    total,
                },
            );
            match download_resolved_file(&resolved, &dest_dir).await {
                Ok(_) => installed_resource_pack_filenames.push(resolved.filename.clone()),
                Err(err) => download_warnings
                    .push(format!("リソースパック「{}」: {err}", resolved.filename)),
            }
            if dest_dir.join(&resolved.filename).exists() {
                managed_resource_pack_filenames.push(resolved.filename);
            }
        }
    }

    // ここまででMod・リソースパック本体のダウンロードは終わっているが、それだけでは
    // 「候補として並ぶ」だけで実際の接続先・見た目には反映されない。TRAiN-Setup
    // (旧クライアントセットアップツール)が行っていた、マルチプレイ一覧への登録・
    // options.txtでのリソースパック有効化を、このランチャーでも行う。
    let _ = app_handle.emit(
        LAUNCH_PROGRESS_EVENT,
        LaunchProgressPayload {
            phase: "registering_server",
            phase_label: "サーバーをマルチプレイ一覧に登録中...".to_string(),
            completed: 0,
            total: 0,
        },
    );
    match train_launcher_core::server_list::upsert(
        &profile_game_dir,
        &profile.name,
        &server_config.address,
        profile.last_server_address.as_deref(),
    ) {
        Ok(_) => profile.last_server_address = Some(server_config.address.clone()),
        Err(err) => download_warnings.push(format!("サーバー一覧への登録に失敗しました: {err}")),
    }

    if !installed_resource_pack_filenames.is_empty() {
        let _ = app_handle.emit(
            LAUNCH_PROGRESS_EVENT,
            LaunchProgressPayload {
                phase: "activating_resource_packs",
                phase_label: "リソースパックを有効化中...".to_string(),
                completed: 0,
                total: 0,
            },
        );
        if let Err(err) = train_launcher_core::resource_pack_options::apply(
            &profile_game_dir,
            &installed_resource_pack_filenames,
            &mut profile.enabled_resource_packs,
        ) {
            download_warnings.push(format!("リソースパックの有効化に失敗しました: {err}"));
        }
    }

    // 次回このサーバーへ再参加する際に、他プロファイルとの整理(上記の「共有フォルダの
    // 整理」処理)や「初期化」機能([`reset_server_profile_mods`])で使う管理ファイル
    // 一覧を更新する。
    profile.managed_mod_filenames = managed_mod_filenames;
    profile.managed_resource_pack_filenames = managed_resource_pack_filenames;

    // servers.dat/options.txtへ反映した内容(last_server_address/enabled_resource_packs)を
    // 次回起動時にも引き継げるよう保存する。失敗しても起動自体は継続する。
    if let Err(err) = train_launcher_core::profile::update_profile(profile.clone()) {
        eprintln!("failed to persist server registration state: {err}");
    }

    Ok((profile, download_warnings))
}

/// TRAiNサーバー専用プロファイルの導入済みMod・リソースパックを削除する(「初期化」用)。
///
/// ダウンロード済みファイルが壊れている/中途半端な更新で不整合が起きた場合の復旧手段。
/// ワールドデータ・設定ファイル(`saves`/`options.txt`等)には触れない。まだ一度も参加して
/// いないサーバー(プロファイル未作成)の場合は何もせず正常終了する。次回「起動」を押すと
/// `join_train_server` が全ファイルを再ダウンロードする。
///
/// 公式Minecraft Launcherと共有するフォルダ(既定)の場合は、他プロファイルのMod・
/// ユーザーが手動で追加したMod・リソースパックには一切触れないよう、このプロファイルの
/// 管理ファイル一覧([`train_launcher_core::profile::Profile::managed_mod_filenames`]/
/// `managed_resource_pack_filenames`)に記録済みのファイルのみを削除する。旧バージョンで
/// 作成された、このプロファイル専用の隔離フォルダ(`game_dir` が明示的に設定されている
/// 場合)であれば、従来通り `mods`/`resourcepacks` の中身を丸ごと削除する。
#[tauri::command]
async fn reset_server_profile_mods(app_handle: AppHandle, server_id: String) -> Result<(), String> {
    let _activity = app_handle.state::<GameActivity>().begin_file_operation()?;
    let profile_id = format!("train-{server_id}");
    let mut profile = match train_launcher_core::profile::get_profile(&profile_id) {
        Ok(profile) => profile,
        Err(train_launcher_core::CoreError::ProfileNotFound(_)) => return Ok(()),
        Err(err) => return Err(err.to_string()),
    };
    let game_dir = profile.effective_game_dir(&minecraft_root());
    train_launcher_core::backup::ensure_restore_complete(&game_dir)
        .map_err(|err| err.to_string())?;
    let uses_shared_dir = profile
        .game_dir
        .as_deref()
        .map(str::trim)
        .map(str::is_empty)
        .unwrap_or(true);

    if uses_shared_dir {
        // `managed_mod_filenames`/`managed_resource_pack_filenames`は本来
        // `train_launcher_mods::resolver::sanitize_filename`で正規化済みのはずだが、
        // 本フィックス以前に保存されたプロファイルには未正規化の値が残っている可能性が
        // あるため、削除直前にも念のため検証する(`remove_installed_file`と同じ基準)。
        // パス区切り文字や`..`を含む場合は`dest_dir`の外側を指し得るため削除をスキップする。
        for filename in profile.managed_mod_filenames.drain(..) {
            if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
                eprintln!("skipping unsafe managed mod filename during reset: {filename:?}");
                continue;
            }
            let path = game_dir.join("mods").join(&filename);
            if path.exists() {
                tokio::fs::remove_file(&path)
                    .await
                    .map_err(|err| err.to_string())?;
            }
        }
        for filename in profile.managed_resource_pack_filenames.drain(..) {
            if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
                eprintln!(
                    "skipping unsafe managed resource pack filename during reset: {filename:?}"
                );
                continue;
            }
            let path = game_dir.join("resourcepacks").join(&filename);
            if path.exists() {
                tokio::fs::remove_file(&path)
                    .await
                    .map_err(|err| err.to_string())?;
            }
        }
        if let Err(err) = train_launcher_core::profile::update_profile(profile) {
            eprintln!("failed to persist cleared managed files: {err}");
        }
        return Ok(());
    }

    for sub_dir in ["mods", "resourcepacks"] {
        let dir = game_dir.join(sub_dir);
        if !dir.exists() {
            continue;
        }
        let mut entries = tokio::fs::read_dir(&dir).await.map_err(|err| err.to_string())?;
        while let Some(entry) = entries.next_entry().await.map_err(|err| err.to_string())? {
            if entry.file_type().await.map(|ft| ft.is_file()).unwrap_or(false) {
                tokio::fs::remove_file(entry.path())
                    .await
                    .map_err(|err| err.to_string())?;
            }
        }
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            app.manage(DiscordCredentials::default());
            app.manage(auth_fallback::Credentials::default());
            app.manage(auth_fallback::TicketRegistry::default());
            app.manage(crash_reports::PendingCrashReports::default());
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(DISCORD_REFRESH_CHECK_INTERVAL);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    if let Err(err) = current_discord_token(&handle).await {
                        eprintln!("failed to refresh Discord credentials: {err}");
                    }
                }
            });
            let handle = app.handle().clone();
            app.manage(GameActivity::new(move |status| {
                if let Err(err) = handle.emit("game://activity", status) {
                    eprintln!("failed to emit game activity: {err}");
                }
            }));
            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .invoke_handler(tauri::generate_handler![
            sign_in_with_discord,
            sign_in_with_microsoft,
            sign_out_discord,
            sign_out_microsoft,
            get_auth_status,
            list_profiles,
            create_profile,
            update_profile,
            delete_profile,
            game_data::get_game_activity,
            game_data::list_settings_sources,
            game_data::import_profile_settings,
            game_data::list_profile_backups,
            game_data::create_profile_backup,
            game_data::restore_profile_backup,
            game_data::open_backup_directory,
            list_minecraft_versions,
            list_supported_mod_loaders,
            list_mod_loader_versions,
            list_member_servers,
            get_server_config,
            link_train_account,
            get_global_announcements,
            get_server_announcements,
            resolve_mod_url,
            resolve_mod_urls,
            install_mod,
            install_mods,
            list_installed_mods,
            remove_installed_mod,
            install_resource_pack,
            list_installed_resource_packs,
            remove_installed_resource_pack,
            launch_minecraft,
            join_train_server,
            get_auth_fallback_status,
            enroll_auth_fallback,
            join_train_server_fallback,
            reset_server_profile_mods,
            get_app_settings,
            save_app_settings,
            get_launch_channel,
            crash_reports::list_pending_crash_reports,
            crash_reports::submit_crash_report,
            crash_reports::dismiss_crash_report,
            error_report::report_error,
            error_report::get_auth_log_full,
            screenshots::list_screenshots,
            screenshots::get_screenshot_preview,
            screenshots::reveal_screenshot_in_explorer,
            screenshots::open_screenshot_in_app,
            screenshots::copy_screenshot_to_clipboard,
            screenshots::delete_screenshot,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application");
    app.run(|handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            handle.state::<auth_fallback::TicketRegistry>().cleanup();
        }
    });
}
