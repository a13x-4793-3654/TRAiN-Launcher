import { Component } from "react";
import type { ErrorInfo, ReactNode } from "react";
import { Body1, Title2, Toaster, makeStyles, tokens } from "@fluentui/react-components";
import { APP_TOASTER_ID } from "./errorReport";
import { SendLogLink } from "./SendLogAction";

const useStyles = makeStyles({
  root: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalM,
    padding: tokens.spacingHorizontalXXL,
    maxWidth: "640px",
  },
});

function ErrorFallback({ error }: { error: Error }) {
  const styles = useStyles();
  return (
    <div className={styles.root}>
      <Title2 as="h2" block>
        予期しないエラーが発生しました
      </Title2>
      <Body1 as="p" block>
        {error.message}
      </Body1>
      <Body1 as="p" block>
        お手数ですが、アプリを再起動してください。問題が解決しない場合は、下のリンクから
        ログを送信していただけると原因調査に役立ちます。
      </Body1>
      <SendLogLink context="render_error" err={error} />
      {/* AppShell側の<Toaster>はクラッシュにより失われているため、フォールバック表示中も
          「ログを送信」の結果トーストが出せるよう、同じIDでこちらにも用意する。 */}
      <Toaster toasterId={APP_TOASTER_ID} />
    </div>
  );
}

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  error: Error | null;
}

/**
 * アプリ全体を囲むトップレベルのReact `ErrorBoundary`。
 *
 * レンダリング時例外を捕捉し、再起動を促す最低限のフォールバックUIと
 * 「ログを送信」導線を表示する。自動送信は行わない。
 */
export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("unhandled render error", error, info);
  }

  render() {
    if (this.state.error) {
      return <ErrorFallback error={this.state.error} />;
    }
    return this.props.children;
  }
}
