import { useEffect, useState } from "react";
import {
  Body1,
  Caption1,
  Title2,
  Title3,
  Field,
  Input,
  InfoLabel,
  Button,
  Spinner,
  ProgressBar,
  Toaster,
  useToastController,
  Toast,
  ToastTitle,
  Checkbox,
  makeStyles,
  tokens,
} from "@fluentui/react-components";
import {
  SaveRegular,
  FolderOpenRegular,
  ArrowSyncRegular,
} from "@fluentui/react-icons";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { getVersion } from "@tauri-apps/api/app";
import { useAppUpdate } from "../AppUpdate";
import { ErrorToast, SendLogLink } from "../SendLogAction";

const TOASTER_ID = "settings-toaster";

interface AuthStatus {
  discord_display_name: string | null;
  microsoft_display_name: string | null;
}

interface SignInResult {
  display_name: string;
}

interface AppSettings {
  java_path: string | null;
  game_directory: string | null;
  permanently_delete_screenshots: boolean;
}

const useStyles = makeStyles({
  section: {
    marginTop: tokens.spacingVerticalXXL,
  },
  accountRow: {
    display: "flex",
    alignItems: "center",
    justifyContent: "space-between",
    gap: tokens.spacingHorizontalM,
    marginTop: tokens.spacingVerticalM,
    padding: tokens.spacingVerticalM,
    borderRadius: tokens.borderRadiusMedium,
    backgroundColor: tokens.colorNeutralBackground2,
  },
  accountInfo: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalXXS,
  },
  form: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalM,
    marginTop: tokens.spacingVerticalM,
    maxWidth: "480px",
  },
  pathRow: {
    display: "flex",
    alignItems: "center",
    gap: tokens.spacingHorizontalXS,
  },
  pathInput: {
    flexGrow: 1,
    minWidth: 0,
  },
  actions: {
    display: "flex",
    gap: tokens.spacingHorizontalS,
    marginTop: tokens.spacingVerticalS,
  },
  updateProgressArea: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalXXS,
    maxWidth: "480px",
    marginTop: tokens.spacingVerticalS,
  },
});

/**
 * 設定画面。
 *
 * - アカウント管理: Discord / Microsoftのサインイン状態表示・サインイン・サインアウト。
 * - 起動設定: 既定のJavaパス、ゲームディレクトリ(ダウンロード先)の上書き。
 *   いずれもプロファイル個別の設定が優先され、ここでの値は「未指定時の既定値」として使われる。
 */
export function SettingsPage() {
  const styles = useStyles();
  const { dispatchToast } = useToastController(TOASTER_ID);
  const {
    status: updateStatus,
    updateInfo,
    progress: updateProgress,
    error: updateError,
    checkForUpdates,
    installUpdate,
  } = useAppUpdate();

  const [authStatus, setAuthStatus] = useState<AuthStatus>({
    discord_display_name: null,
    microsoft_display_name: null,
  });
  const [discordSigningIn, setDiscordSigningIn] = useState(false);
  const [microsoftSigningIn, setMicrosoftSigningIn] = useState(false);

  const [javaPath, setJavaPath] = useState("");
  const [gameDirectory, setGameDirectory] = useState("");
  const [permanentlyDeleteScreenshots, setPermanentlyDeleteScreenshots] = useState(false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [launchChannel, setLaunchChannel] = useState<string | null>(null);

  useEffect(() => {
    getVersion()
      .then(setAppVersion)
      .catch((err) => console.error("failed to read app version", err));
    invoke<string>("get_launch_channel")
      .then(setLaunchChannel)
      .catch((err) => console.error("failed to read launch channel", err));
  }, []);

  const refreshAuthStatus = () => {
    invoke<AuthStatus>("get_auth_status")
      .then(setAuthStatus)
      .catch((err) => console.error("failed to load auth status", err));
  };

  useEffect(() => {
    refreshAuthStatus();
    invoke<AppSettings>("get_app_settings")
      .then((settings) => {
        setJavaPath(settings.java_path ?? "");
        setGameDirectory(settings.game_directory ?? "");
        setPermanentlyDeleteScreenshots(settings.permanently_delete_screenshots === true);
      })
      .catch((err) =>
        dispatchToast(
          <ErrorToast title="設定の読み込みに失敗しました" err={err} context="get_app_settings" />,
          { intent: "error" },
        ),
      )
      .finally(() => setLoading(false));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const notifyError = (title: string, err: unknown, context: string) =>
    dispatchToast(
      <ErrorToast title={title} err={err} context={context} />,
      { intent: "error" },
    );

  const handleDiscordSignIn = () => {
    setDiscordSigningIn(true);
    invoke<SignInResult>("sign_in_with_discord")
      .then(() => refreshAuthStatus())
      .catch((err) => notifyError("Discordサインインに失敗しました", err, "discord_sign_in"))
      .finally(() => setDiscordSigningIn(false));
  };

  const handleMicrosoftSignIn = () => {
    setMicrosoftSigningIn(true);
    invoke<SignInResult>("sign_in_with_microsoft")
      .then(() => refreshAuthStatus())
      .catch((err) => notifyError("Microsoftサインインに失敗しました", err, "microsoft_sign_in"))
      .finally(() => setMicrosoftSigningIn(false));
  };

  const handleDiscordSignOut = () => {
    invoke("sign_out_discord")
      .then(() => refreshAuthStatus())
      .catch((err) => notifyError("Discordサインアウトに失敗しました", err, "discord_sign_out"));
  };

  const handleMicrosoftSignOut = () => {
    invoke("sign_out_microsoft")
      .then(() => refreshAuthStatus())
      .catch((err) => notifyError("Microsoftサインアウトに失敗しました", err, "microsoft_sign_out"));
  };

  const handleBrowseJavaPath = () => {
    open({
      multiple: false,
      directory: false,
      title: "Javaの実行ファイルを選択",
      filters:
        navigator.platform.toLowerCase().includes("win")
          ? [{ name: "Java実行ファイル", extensions: ["exe"] }]
          : undefined,
    })
      .then((selected) => {
        if (typeof selected === "string") {
          setJavaPath(selected);
        }
      })
      .catch((err) => notifyError("ファイルの選択に失敗しました", err, "browse_java_path"));
  };

  const handleBrowseGameDirectory = () => {
    open({
      multiple: false,
      directory: true,
      title: "ゲームディレクトリを選択",
    })
      .then((selected) => {
        if (typeof selected === "string") {
          setGameDirectory(selected);
        }
      })
      .catch((err) => notifyError("フォルダーの選択に失敗しました", err, "browse_game_directory"));
  };

  const handleSave = () => {
    setSaving(true);
    invoke("save_app_settings", {
      settings: {
        java_path: javaPath.trim() || null,
        game_directory: gameDirectory.trim() || null,
        permanently_delete_screenshots: permanentlyDeleteScreenshots,
      },
    })
      .then(() =>
        dispatchToast(
          <Toast>
            <ToastTitle>設定を保存しました</ToastTitle>
          </Toast>,
          { intent: "success" },
        ),
      )
      .catch((err) => notifyError("設定の保存に失敗しました", err, "save_app_settings"))
      .finally(() => setSaving(false));
  };

  return (
    <div>
      <Title2 as="h2" block>
        設定
      </Title2>
      <Body1 as="p" block>
        アカウント管理、Javaランタイム、ダウンロード先を設定します。
      </Body1>

      <div className={styles.section}>
        <Title3 as="h3" block>
          アカウント
        </Title3>
        <Body1 as="p" block>
          サーバーへの参加にはDiscord、Minecraftの起動にはMicrosoftのサインインが必要です。
        </Body1>

        <div className={styles.accountRow}>
          <div className={styles.accountInfo}>
            <Body1 block>Discord</Body1>
            <Caption1 block>
              {authStatus.discord_display_name ?? "未サインイン"}
            </Caption1>
          </div>
          {authStatus.discord_display_name ? (
            <Button appearance="secondary" onClick={handleDiscordSignOut}>
              サインアウト
            </Button>
          ) : (
            <Button
              appearance="secondary"
              onClick={handleDiscordSignIn}
              disabled={discordSigningIn}
              icon={discordSigningIn ? <Spinner size="tiny" /> : undefined}
            >
              サインイン
            </Button>
          )}
        </div>

        <div className={styles.accountRow}>
          <div className={styles.accountInfo}>
            <Body1 block>Microsoft</Body1>
            <Caption1 block>
              {authStatus.microsoft_display_name ?? "未サインイン"}
            </Caption1>
          </div>
          {authStatus.microsoft_display_name ? (
            <Button appearance="secondary" onClick={handleMicrosoftSignOut}>
              サインアウト
            </Button>
          ) : (
            <Button
              appearance="primary"
              onClick={handleMicrosoftSignIn}
              disabled={microsoftSigningIn}
              icon={microsoftSigningIn ? <Spinner size="tiny" /> : undefined}
            >
              サインイン
            </Button>
          )}
        </div>
      </div>

      <div className={styles.section}>
        <Title3 as="h3" block>
          起動設定
        </Title3>
        <Body1 as="p" block>
          プロファイル個別に対応するJavaの指定がない場合の既定値です。未指定・非対応の場合は必要なJavaを自動検索し、見つからなければ自動ダウンロードします。
        </Body1>

        <div className={styles.form}>
          <Field
            label={
              <InfoLabel info="Minecraftが必要とするバージョン・アーキテクチャに対応する場合に優先します。未指定・非対応の場合はインストール済みJavaを自動検索し、見つからなければランチャー専用フォルダーへ取得します">
                既定のJavaパス(任意)
              </InfoLabel>
            }
          >
            <div className={styles.pathRow}>
              <Input
                className={styles.pathInput}
                value={javaPath}
                onChange={(_event, data) => setJavaPath(data.value)}
                placeholder="自動選択 (例: C:\Program Files\Java\jdk-21\bin\java.exe)"
                disabled={loading}
              />
              <Button
                appearance="secondary"
                icon={<FolderOpenRegular />}
                disabled={loading}
                onClick={handleBrowseJavaPath}
              >
                参照...
              </Button>
            </div>
          </Field>
          <Field
            label={
              <InfoLabel info="未指定の場合は公式Minecraft Launcherと共有する.minecraftフォルダを使用します(推奨)">
                ゲームディレクトリ(任意)
              </InfoLabel>
            }
          >
            <div className={styles.pathRow}>
              <Input
                className={styles.pathInput}
                value={gameDirectory}
                onChange={(_event, data) => setGameDirectory(data.value)}
                placeholder="例: D:\Games\minecraft"
                disabled={loading}
              />
              <Button
                appearance="secondary"
                icon={<FolderOpenRegular />}
                disabled={loading}
                onClick={handleBrowseGameDirectory}
              >
                参照...
              </Button>
            </div>
          </Field>
          <Field
            label={
              <InfoLabel info="オフの場合は既定でOS標準のごみ箱へ送ります(元に戻せます)。オンにすると、スクリーンショット画面からの削除はごみ箱を経由せず即座に完全削除されます">
                スクリーンショットを完全に削除する
              </InfoLabel>
            }
          >
            <Checkbox
              checked={permanentlyDeleteScreenshots}
              disabled={loading}
              onChange={(_event, data) =>
                setPermanentlyDeleteScreenshots(data.checked === true)
              }
              label="ごみ箱を使わず完全に削除する"
            />
          </Field>
          <div className={styles.actions}>
            <Button
              appearance="primary"
              icon={saving ? <Spinner size="tiny" /> : <SaveRegular />}
              disabled={loading || saving}
              onClick={handleSave}
            >
              保存
            </Button>
          </div>
        </div>
      </div>

      <div className={styles.section}>
        <Title3 as="h3" block>
          ランチャー本体
        </Title3>
        <Body1 as="p" block>
          現在のバージョン: {appVersion ?? "取得中..."}
          {launchChannel && launchChannel !== "production" && (
            <> (チャンネル: {launchChannel})</>
          )}
        </Body1>

        <div className={styles.actions}>
          <Button
            appearance="secondary"
            icon={
              updateStatus === "checking" ? (
                <Spinner size="tiny" />
              ) : (
                <ArrowSyncRegular />
              )
            }
            disabled={updateStatus === "checking" || updateStatus === "downloading"}
            onClick={() => checkForUpdates()}
          >
            アップデートを確認
          </Button>
          {updateStatus === "available" && (
            <Button appearance="primary" onClick={() => installUpdate()}>
              今すぐアップデート(v{updateInfo?.version})
            </Button>
          )}
        </div>

        {updateStatus === "up-to-date" && (
          <Caption1 as="p" block>
            最新版です。
          </Caption1>
        )}
        {updateStatus === "error" && (
          <Caption1 as="p" block>
            アップデートの確認に失敗しました: {updateError}{" "}
            <SendLogLink context="check_for_updates" err={updateError} />
          </Caption1>
        )}
        {(updateStatus === "downloading" || updateStatus === "installed") && (
          <div className={styles.updateProgressArea}>
            <ProgressBar
              value={
                updateProgress && updateProgress.contentLength
                  ? updateProgress.downloaded / updateProgress.contentLength
                  : undefined
              }
            />
            <Caption1>
              {updateStatus === "installed"
                ? "インストールが完了しました。再起動しています..."
                : "ダウンロード中..."}
            </Caption1>
          </div>
        )}
      </div>
      <Toaster toasterId={TOASTER_ID} />
    </div>
  );
}
