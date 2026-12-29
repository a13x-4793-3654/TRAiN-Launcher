import { invoke } from "@tauri-apps/api/core";

/**
 * アプリ全体のメイントースターID。「ログを送信」操作の成功/失敗トーストも
 * ここへ表示する(`App.tsx`の`<Toaster toasterId={APP_TOASTER_ID} />`が常に
 * マウントされている前提)。
 */
export const APP_TOASTER_ID = "train-launcher-toaster";

/** エラー値を人が読める文字列に変換する(`String(err)`と異なり`Error#message`を優先する)。 */
export function errorMessage(err: unknown): string {
  if (err instanceof Error) {
    return err.message;
  }
  return String(err);
}

/**
 * エラー内容をWebhook(Power Automateの「HTTPリクエストの受信時」トリガー等を想定)へ
 * 送信する。送信は常にこの関数を呼び出す側(ユーザーの「ログを送信」操作)がトリガーで、
 * 自動送信は行わない。
 *
 * @param context どの操作で発生したエラーか(例: "discord_auth"/"launch_profile")。
 * @param err 発生したエラー。
 * @param details 任意の追加情報(例: auth.logの直近抜粋)。機微情報を含めないこと。
 */
export async function reportError(
  context: string,
  err: unknown,
  details?: string | null,
): Promise<void> {
  await invoke("report_error", {
    context,
    message: errorMessage(err),
    details: details ?? null,
  });
}

/**
 * Discordの認証ログ(auth.log)の直近抜粋を取得する。
 * 取得できない場合(ログファイルが無い場合を含む)は`null`を返す。
 */
export async function getAuthLogExcerpt(): Promise<string | null> {
  try {
    return await invoke<string | null>("get_auth_log_excerpt");
  } catch (err) {
    console.error("failed to read auth log excerpt", err);
    return null;
  }
}
