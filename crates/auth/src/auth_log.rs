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

/// `read_all` が1回の送信に含める最大バイト数。このログは認証更新の成否のみを
/// 1行ずつ追記する想定(通常運用では1日あたり数行程度)だが、障害が長期化して
/// 想定より大きく育った場合でも、送信先(Webhookの後続処理やチャット通知等)に
/// 過大な負荷をかけないための安全策として上限を設ける。
const MAX_FULL_LOG_BYTES: usize = 2 * 1024 * 1024;

/// ログファイルの全内容を取得する(「ログを送信」操作でDiscord認証エラーに添付し、
/// 不具合発生までの経緯を最初から追跡できるようにするため)。ログファイルが
/// 存在しない、または読み取れない場合は `None`。
///
/// [`MAX_FULL_LOG_BYTES`] を超える場合は、直近の記録を優先して先頭側を切り詰める
/// (診断上は直近の事象の方が重要なため)。
pub fn read_all() -> Option<String> {
    let path = log_file_path()?;
    let content = std::fs::read_to_string(path).ok()?;
    if content.is_empty() {
        return None;
    }
    Some(truncate_for_report(content))
}

/// [`read_all`] の切り詰めロジック本体(ファイルI/Oを伴わない純粋関数。テスト容易性のため分離)。
fn truncate_for_report(content: String) -> String {
    if content.len() <= MAX_FULL_LOG_BYTES {
        return content;
    }
    let min_start = content.len() - MAX_FULL_LOG_BYTES;
    let boundary = (min_start..=content.len())
        .find(|&i| content.is_char_boundary(i))
        .unwrap_or(content.len());
    format!(
        "(先頭 {boundary} バイトを省略。直近の記録のみ表示しています)\n{}",
        &content[boundary..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_for_report_keeps_short_content_unchanged() {
        let content = "[2026-01-01T00:00:00Z] discord_refresh_succeeded\n".to_string();
        assert_eq!(truncate_for_report(content.clone()), content);
    }

    #[test]
    fn truncate_for_report_keeps_the_most_recent_bytes_when_too_large() {
        let line = "x".repeat(1024);
        let content = std::iter::repeat(line).take(4096).collect::<Vec<_>>().join("\n");
        assert!(content.len() > MAX_FULL_LOG_BYTES);

        let truncated = truncate_for_report(content.clone());

        assert!(truncated.len() <= MAX_FULL_LOG_BYTES + 128);
        assert!(content.ends_with(
            &truncated[truncated.find('\n').map(|i| i + 1).unwrap_or(0)..]
        ));
    }
}
