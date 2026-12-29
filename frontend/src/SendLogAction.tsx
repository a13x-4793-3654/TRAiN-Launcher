import { useState } from "react";
import {
  Link,
  Toast,
  ToastBody,
  ToastFooter,
  ToastTitle,
  useToastController,
} from "@fluentui/react-components";
import type { ReactNode } from "react";
import { APP_TOASTER_ID, errorMessage, reportError } from "./errorReport";

type SendState = "idle" | "sending" | "sent" | "failed";

export interface SendLogLinkProps {
  /** どの操作で発生したエラーか(例: "discord_auth"/"launch_profile")。診断用の識別子。 */
  context: string;
  /** 送信するエラー内容。 */
  err: unknown;
  /**
   * 任意の追加情報(例: auth.logの直近抜粋)。関数を渡すと、実際にクリックされた
   * 時点でのみ遅延評価する(常時取得するコストを避けるため)。機微情報を含めないこと。
   */
  details?: string | null | (() => Promise<string | null>);
}

/**
 * 「ログを送信」リンク。トースト(`ToastFooter`内)・`MessageBar`の本文・ダイアログ内の
 * いずれでも使える自己完結コンポーネント。送信は常にこのリンクのクリックがトリガーで、
 * 自動送信は行わない(プライバシー配慮)。
 *
 * 送信結果はリンク自体の表示切替に加え、アプリ共通のトースター(`APP_TOASTER_ID`)へも
 * 簡潔なフォローアップトーストを表示する(`APP_TOASTER_ID`のトースターが未マウントの
 * 状況では単に表示されないだけで、エラーにはならない)。
 */
export function SendLogLink({ context, err, details }: SendLogLinkProps) {
  const [state, setState] = useState<SendState>("idle");
  const { dispatchToast } = useToastController(APP_TOASTER_ID);

  const handleClick = async () => {
    setState("sending");
    try {
      const resolvedDetails =
        typeof details === "function" ? await details() : (details ?? null);
      await reportError(context, err, resolvedDetails);
      setState("sent");
      dispatchToast(
        <Toast>
          <ToastTitle>ログを送信しました</ToastTitle>
        </Toast>,
        { intent: "success" },
      );
    } catch (sendError) {
      setState("failed");
      dispatchToast(
        <Toast>
          <ToastTitle>ログの送信に失敗しました</ToastTitle>
          <ToastBody>{errorMessage(sendError)}</ToastBody>
        </Toast>,
        { intent: "error" },
      );
    }
  };

  if (state === "sent") {
    return <>ログを送信しました</>;
  }

  return (
    <Link onClick={() => void handleClick()} disabled={state === "sending"}>
      {state === "sending"
        ? "送信中..."
        : state === "failed"
          ? "ログを送信(再試行)"
          : "ログを送信"}
    </Link>
  );
}

/**
 * 既存の`dispatchToast(<Toast>...</Toast>, { intent: "error" })`呼び出しを、
 * 「ログを送信」導線付きで置き換えるための共通エラートースト。
 * `App.tsx`・`Home.tsx`・`Mods.tsx`等、トーストでエラーを表示する画面向け。
 */
export function ErrorToast({
  title,
  err,
  context,
  details,
}: {
  title: ReactNode;
  err: unknown;
  context: string;
  details?: SendLogLinkProps["details"];
}) {
  return (
    <Toast>
      <ToastTitle>{title}</ToastTitle>
      <ToastBody>{errorMessage(err)}</ToastBody>
      <ToastFooter>
        <SendLogLink context={context} err={err} details={details} />
      </ToastFooter>
    </Toast>
  );
}
