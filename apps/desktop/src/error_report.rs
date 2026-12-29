//! 汎用エラー報告機能。
//!
//! Discordの認証エラーに限らず、ランチャーの主要なエラーハンドリング箇所で、
//! ユーザーが画面上の「ログを送信」ボタンを明示的に押した場合にのみ、
//! エラーの概要をWebhook URL(Power Automateの「HTTPリクエストの受信時」
//! トリガー等を想定)へJSONでPOSTする。
//!
//! - 送信は常にユーザー操作がトリガーであり、自動送信は行わない(プライバシー配慮)。
//! - 送信先は環境変数 [`LOG_WEBHOOK_URL_ENV_VAR`] で指定する(詳細はREADME参照)。
//!   未設定の場合は明確なエラーを返し、送信は行わない。
//! - **アクセストークン・リフレッシュトークン・client_secret等の機微情報を
//!   絶対に含めないこと**。`message`/`details` はフロントエンドの表示用エラー文言
//!   (既にユーザーへ表示されている内容)をそのまま使うことを前提とする。

use serde::Serialize;

/// Webhook送信先を指定する環境変数名。実際のURLはリポジトリに含めず、
/// ビルド/実行環境側で設定する(`TRAIN_LAUNCHER_API_BASE_URL` 等と同じ方式)。
pub const LOG_WEBHOOK_URL_ENV_VAR: &str = "TRAIN_LAUNCHER_LOG_WEBHOOK_URL";

const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Webhookへ送信するJSONペイロード。
///
/// フィールド名はそのままJSONのキー名になる(Power Automate側で
/// 「HTTPリクエストの受信時」トリガーのJSONスキーマを生成する際の参考用に
/// READMEへサンプルを掲載している)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorReportPayload {
    /// 送信時刻(ISO 8601、UTC)。
    pub timestamp: String,
    /// ランチャーのバージョン(`Cargo.toml` の `version`)。
    pub launcher_version: String,
    /// 実行環境のOS(`windows`/`macos`/`linux`等、`std::env::consts::OS`)。
    pub os: String,
    /// このビルドのリリースチャンネル(`production`/`dogfood`/`development`)。
    /// Dogfood限定の不具合かどうかの切り分けに使う。
    pub channel: String,
    /// どの操作で発生したエラーか(例: "discord_auth"/"launch_profile"/"save_profile")。
    pub context: String,
    /// エラーメッセージ本文(既にユーザーへ表示されている文言を想定)。
    pub message: String,
    /// 任意の追加情報(例: Discord認証エラーの場合はauth.logの直近抜粋)。
    pub details: Option<String>,
}

/// 送信するペイロードを組み立てる(HTTP通信を伴わない純粋関数。テスト容易性のため分離)。
pub fn build_error_report_payload(
    timestamp: String,
    context: &str,
    message: &str,
    details: Option<&str>,
) -> ErrorReportPayload {
    ErrorReportPayload {
        timestamp,
        launcher_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        channel: crate::LAUNCH_CHANNEL.to_string(),
        context: context.to_string(),
        message: message.to_string(),
        details: details
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
    }
}

/// [`LOG_WEBHOOK_URL_ENV_VAR`] へペイロードをPOSTする。
///
/// 送信先が未設定の場合は通信を試みず、分かりやすいエラーメッセージを返す
/// (フロントエンド側で「送信先が設定されていません」等の表示に使える)。
pub async fn send_error_report(payload: &ErrorReportPayload) -> Result<(), String> {
    let url = webhook_url()?;

    let client = reqwest::Client::builder()
        .timeout(SEND_TIMEOUT)
        .build()
        .map_err(|err| format!("送信クライアントの初期化に失敗しました: {err}"))?;

    let response = client
        .post(url)
        .json(payload)
        .send()
        .await
        .map_err(|err| format!("ログの送信に失敗しました。通信状態を確認してください: {err}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "ログの送信に失敗しました(送信先が {} を返しました)",
            response.status()
        ));
    }
    Ok(())
}

/// 環境変数からWebhook URLを読み取る。未設定・空文字の場合は分かりやすいエラーを返す。
fn webhook_url() -> Result<String, String> {
    std::env::var(LOG_WEBHOOK_URL_ENV_VAR)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "ログ送信先が設定されていません(環境変数 {LOG_WEBHOOK_URL_ENV_VAR} を設定してください)"
            )
        })
}

/// フロントエンドの「ログを送信」ボタンから呼び出すTauri command。
///
/// `context` はどの操作で発生したエラーかを示す短い識別子(例: "discord_auth")、
/// `message` は画面に表示済みのエラーメッセージ、`details` は任意の追加情報
/// (Discordの認証エラーの場合はauth.logの全文等)。
#[tauri::command]
pub async fn report_error(
    context: String,
    message: String,
    details: Option<String>,
) -> Result<(), String> {
    let timestamp = train_launcher_core::crash_report::to_iso8601(std::time::SystemTime::now());
    let payload = build_error_report_payload(timestamp, &context, &message, details.as_deref());
    send_error_report(&payload).await
}

/// Discordの認証エラーを報告する際に添付する、auth.logの全文を取得する。
/// 不具合発生までの経緯を最初から追跡できるよう、直近の抜粋ではなく全文を返す
/// (ただし極端に大きい場合は `auth_log::read_all` 内で安全のため末尾側のみに切り詰められる)。
///
/// `auth_log::read_all` はログファイルが存在しない・読み取れない場合は `None` を返すだけで
/// エラーにはしない(「ログを送信」操作自体はログなしでも継続できるようにするため)。
#[tauri::command]
pub fn get_auth_log_full() -> Option<String> {
    train_launcher_auth::auth_log::read_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_payload_with_version_and_os_and_preserves_inputs() {
        let payload = build_error_report_payload(
            "2024-01-01T00:00:00Z".to_string(),
            "discord_auth",
            "Discordの認証を更新できませんでした",
            Some("auth.log excerpt"),
        );
        assert_eq!(payload.timestamp, "2024-01-01T00:00:00Z");
        assert_eq!(payload.context, "discord_auth");
        assert_eq!(payload.message, "Discordの認証を更新できませんでした");
        assert_eq!(payload.details.as_deref(), Some("auth.log excerpt"));
        assert_eq!(payload.launcher_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(payload.os, std::env::consts::OS);
        assert_eq!(payload.channel, crate::LAUNCH_CHANNEL);
    }

    #[test]
    fn details_is_none_when_not_provided_or_blank() {
        let without_details =
            build_error_report_payload("2024-01-01T00:00:00Z".to_string(), "ctx", "msg", None);
        assert!(without_details.details.is_none());

        let blank_details =
            build_error_report_payload("2024-01-01T00:00:00Z".to_string(), "ctx", "msg", Some("   "));
        assert!(blank_details.details.is_none());
    }

    #[test]
    fn serializes_to_the_documented_json_shape() {
        let payload = build_error_report_payload(
            "2024-01-01T00:00:00Z".to_string(),
            "save_profile",
            "failed to save",
            None,
        );
        let value = serde_json::to_value(&payload).expect("payload should serialize");
        assert_eq!(value["timestamp"], "2024-01-01T00:00:00Z");
        assert_eq!(value["context"], "save_profile");
        assert_eq!(value["message"], "failed to save");
        assert!(value["details"].is_null());
        assert_eq!(value["os"], std::env::consts::OS);
        assert_eq!(value["launcher_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(value["channel"], crate::LAUNCH_CHANNEL);
    }

    #[test]
    fn missing_webhook_url_is_reported_clearly() {
        // 他のテストと並行実行されても安全なよう、テスト専用の変数名で検証する代わりに
        // webhook_url() 単体の契約だけを確認する(実際の環境変数は変更しない)。
        // CI/ローカル双方で TRAIN_LAUNCHER_LOG_WEBHOOK_URL は通常未設定のため、
        // 未設定時の挙動のみ確認する。既に設定されている環境では意味のある
        // 追加検証ができないためスキップする。
        if std::env::var(LOG_WEBHOOK_URL_ENV_VAR).is_ok() {
            return;
        }
        let err = webhook_url().expect_err("should fail without a configured webhook URL");
        assert!(err.contains(LOG_WEBHOOK_URL_ENV_VAR));
    }
}
