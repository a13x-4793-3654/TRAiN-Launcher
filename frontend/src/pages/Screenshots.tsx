import { useEffect, useMemo, useState } from "react";
import {
  Body1,
  Button,
  Caption1,
  Card,
  CardPreview,
  Dialog,
  DialogActions,
  DialogBody,
  DialogContent,
  DialogSurface,
  DialogTitle,
  Dropdown,
  Field,
  MessageBar,
  MessageBarBody,
  Option,
  Spinner,
  Text,
  Title2,
  Toast,
  ToastBody,
  ToastTitle,
  Toaster,
  useToastController,
  makeStyles,
  tokens,
} from "@fluentui/react-components";
import {
  ClipboardRegular,
  DeleteRegular,
  FolderOpenRegular,
  OpenRegular,
} from "@fluentui/react-icons";
import { invoke } from "@tauri-apps/api/core";
import { ErrorToast, SendLogLink } from "../SendLogAction";

const TOASTER_ID = "screenshots-toaster";

interface ScreenshotProfileRef {
  id: string;
  name: string;
}

interface ScreenshotInfo {
  path: string;
  file_name: string;
  modified_at_ms: number;
  size_bytes: number;
  profiles: ScreenshotProfileRef[];
}

const useStyles = makeStyles({
  page: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalM,
    minWidth: 0,
    overflowWrap: "anywhere",
  },
  row: {
    display: "flex",
    justifyContent: "space-between",
    alignItems: "center",
    flexWrap: "wrap",
    gap: tokens.spacingHorizontalM,
    minWidth: 0,
  },
  actions: {
    display: "flex",
    flexWrap: "wrap",
    gap: tokens.spacingHorizontalS,
  },
  dropdown: {
    minWidth: "260px",
  },
  grid: {
    display: "grid",
    gridTemplateColumns: "repeat(auto-fill, minmax(220px, 1fr))",
    gap: tokens.spacingHorizontalM,
  },
  thumbnailWrap: {
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    height: "160px",
    backgroundColor: tokens.colorNeutralBackground3,
    overflow: "hidden",
  },
  thumbnail: {
    width: "100%",
    height: "100%",
    objectFit: "contain",
  },
  cardBody: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalXS,
    padding: tokens.spacingHorizontalS,
    minWidth: 0,
    overflowWrap: "anywhere",
  },
});

function formatDate(ms: number) {
  const date = new Date(ms);
  return Number.isNaN(date.getTime())
    ? "-"
    : new Intl.DateTimeFormat("ja-JP", {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(date);
}

function formatSize(bytes: number) {
  if (!Number.isFinite(bytes) || bytes < 0) {
    return "サイズ不明";
  }
  const units = ["B", "KB", "MB", "GB", "TB"];
  const index = bytes > 0
    ? Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1)
    : 0;
  return `${(bytes / 1024 ** index).toLocaleString("ja-JP", {
    maximumFractionDigits: index === 0 ? 0 : 1,
  })} ${units[index]}`;
}

function profileNames(profiles: ScreenshotProfileRef[]) {
  return profiles.map((profile) => profile.name).join(" / ");
}

function ScreenshotThumbnail({ path, className }: { path: string; className: string }) {
  const [preview, setPreview] = useState<string | null>(null);
  const [error, setError] = useState(false);

  useEffect(() => {
    let disposed = false;
    setPreview(null);
    setError(false);
    invoke<string>("get_screenshot_preview", { path })
      .then((result) => {
        if (!disposed) {
          setPreview(result);
        }
      })
      .catch(() => {
        if (!disposed) {
          setError(true);
        }
      });
    return () => {
      disposed = true;
    };
  }, [path]);

  if (error) {
    return <Caption1>プレビューを読み込めませんでした</Caption1>;
  }
  if (!preview) {
    return <Spinner size="tiny" />;
  }
  return <img src={preview} alt="" className={className} />;
}

export function ScreenshotsPage() {
  const styles = useStyles();
  const { dispatchToast } = useToastController(TOASTER_ID);
  const [screenshots, setScreenshots] = useState<ScreenshotInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [profileFilter, setProfileFilter] = useState("");
  const [permanentlyDelete, setPermanentlyDelete] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<ScreenshotInfo | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let disposed = false;
    setLoading(true);
    setError(null);
    invoke<ScreenshotInfo[]>("list_screenshots", {})
      .then((result) => {
        if (!disposed) {
          setScreenshots(result);
        }
      })
      .catch((err: unknown) => {
        if (!disposed) {
          setError(String(err));
        }
      })
      .finally(() => {
        if (!disposed) {
          setLoading(false);
        }
      });
    return () => {
      disposed = true;
    };
  }, [reload]);

  useEffect(() => {
    let disposed = false;
    invoke<{ permanently_delete_screenshots: boolean }>("get_app_settings", {})
      .then((settings) => {
        if (!disposed) {
          setPermanentlyDelete(settings.permanently_delete_screenshots === true);
        }
      })
      .catch(() => {
        // 設定の取得に失敗しても削除文言が既定(ゴミ箱)のままになるだけなので、
        // ここではエラー表示しない。
      });
    return () => {
      disposed = true;
    };
  }, [reload]);

  const profileOptions = useMemo(() => {
    const byId = new Map<string, string>();
    for (const screenshot of screenshots) {
      for (const profile of screenshot.profiles) {
        byId.set(profile.id, profile.name);
      }
    }
    return Array.from(byId.entries()).map(([id, name]) => ({ id, name }));
  }, [screenshots]);

  const selectedProfileName = profileOptions.find((profile) => profile.id === profileFilter)?.name;

  const filteredScreenshots = useMemo(
    () =>
      profileFilter
        ? screenshots.filter((screenshot) =>
            screenshot.profiles.some((profile) => profile.id === profileFilter),
          )
        : screenshots,
    [screenshots, profileFilter],
  );

  function refresh() {
    setReload((value) => value + 1);
  }

  async function copyToClipboard(screenshot: ScreenshotInfo) {
    setBusyPath(screenshot.path);
    try {
      await invoke("copy_screenshot_to_clipboard", { path: screenshot.path });
      dispatchToast(
        <Toast>
          <ToastTitle>クリップボードにコピーしました</ToastTitle>
          <ToastBody>{screenshot.file_name}</ToastBody>
        </Toast>,
        { intent: "success" },
      );
    } catch (err) {
      dispatchToast(
        <ErrorToast title="コピーに失敗しました" err={err} context="copy_screenshot_to_clipboard" />,
        { intent: "error" },
      );
    } finally {
      setBusyPath(null);
    }
  }

  async function revealInExplorer(screenshot: ScreenshotInfo) {
    setBusyPath(screenshot.path);
    try {
      await invoke("reveal_screenshot_in_explorer", { path: screenshot.path });
    } catch (err) {
      dispatchToast(
        <ErrorToast title="エクスプローラーで表示できませんでした" err={err} context="reveal_screenshot_in_explorer" />,
        { intent: "error" },
      );
    } finally {
      setBusyPath(null);
    }
  }

  async function openInViewer(screenshot: ScreenshotInfo) {
    setBusyPath(screenshot.path);
    try {
      await invoke("open_screenshot_in_app", { path: screenshot.path });
    } catch (err) {
      dispatchToast(
        <ErrorToast title="開けませんでした" err={err} context="open_screenshot_in_app" />,
        { intent: "error" },
      );
    } finally {
      setBusyPath(null);
    }
  }

  function confirmDelete() {
    if (!deleteTarget) {
      return;
    }
    setDeleting(true);
    invoke("delete_screenshot", { path: deleteTarget.path })
      .then(() => {
        setDeleteTarget(null);
        refresh();
      })
      .catch((err: unknown) => {
        dispatchToast(
          <ErrorToast title="削除に失敗しました" err={err} context="delete_screenshot" />,
          { intent: "error" },
        );
      })
      .finally(() => setDeleting(false));
  }

  return (
    <div className={styles.page}>
      <div className={styles.row}>
        <Title2>スクリーンショット</Title2>
        <div className={styles.actions}>
          <Button disabled={loading} onClick={refresh}>
            再読み込み
          </Button>
        </div>
      </div>
      <Body1>
        すべてのプロファイルのスクリーンショット(screenshotsフォルダー内のPNG)を、
        更新日時の新しい順にまとめて表示します。
      </Body1>
      {error && (
        <MessageBar intent="error">
          <MessageBarBody>
            スクリーンショットを取得できませんでした。{error}{" "}
            <SendLogLink context="list_screenshots" err={error} />
          </MessageBarBody>
        </MessageBar>
      )}
      <Field label="プロファイルで絞り込み">
        <Dropdown
          className={styles.dropdown}
          placeholder="すべてのプロファイル"
          value={profileFilter ? (selectedProfileName ?? "") : "すべてのプロファイル"}
          selectedOptions={profileFilter ? [profileFilter] : [""]}
          disabled={loading || profileOptions.length === 0}
          onOptionSelect={(_event, data) => setProfileFilter(data.optionValue ?? "")}
        >
          <Option key="all" value="">
            すべてのプロファイル
          </Option>
          {profileOptions.map((profile) => (
            <Option key={profile.id} value={profile.id}>
              {profile.name}
            </Option>
          ))}
        </Dropdown>
      </Field>
      {loading && <Spinner size="small" label="読み込み中..." />}
      {!loading && !error && filteredScreenshots.length === 0 && (
        <MessageBar intent="info">
          <MessageBarBody>
            スクリーンショットが見つかりませんでした。Minecraft内でF2キーを押すと撮影できます。
          </MessageBarBody>
        </MessageBar>
      )}
      <div className={styles.grid}>
        {filteredScreenshots.map((screenshot) => (
          <Card key={screenshot.path}>
            <CardPreview>
              <div className={styles.thumbnailWrap}>
                <ScreenshotThumbnail path={screenshot.path} className={styles.thumbnail} />
              </div>
            </CardPreview>
            <div className={styles.cardBody}>
              <Text weight="semibold" title={screenshot.file_name}>
                {screenshot.file_name}
              </Text>
              <Caption1>
                <time dateTime={new Date(screenshot.modified_at_ms).toISOString()}>
                  {formatDate(screenshot.modified_at_ms)}
                </time>
                {" / "}{formatSize(screenshot.size_bytes)}
              </Caption1>
              {screenshot.profiles.length > 0 && (
                <Caption1>{profileNames(screenshot.profiles)}</Caption1>
              )}
              <div className={styles.actions}>
                <Button
                  size="small"
                  icon={<ClipboardRegular />}
                  disabled={busyPath === screenshot.path}
                  aria-label={`${screenshot.file_name}をクリップボードにコピー`}
                  onClick={() => void copyToClipboard(screenshot)}
                >
                  コピー
                </Button>
                <Button
                  size="small"
                  icon={<FolderOpenRegular />}
                  disabled={busyPath === screenshot.path}
                  aria-label={`${screenshot.file_name}をエクスプローラーで表示`}
                  onClick={() => void revealInExplorer(screenshot)}
                >
                  表示
                </Button>
                <Button
                  size="small"
                  icon={<OpenRegular />}
                  disabled={busyPath === screenshot.path}
                  aria-label={`${screenshot.file_name}を開く`}
                  onClick={() => void openInViewer(screenshot)}
                >
                  開く
                </Button>
                <Button
                  size="small"
                  icon={<DeleteRegular />}
                  disabled={busyPath === screenshot.path}
                  aria-label={`${screenshot.file_name}を削除`}
                  onClick={() => setDeleteTarget(screenshot)}
                >
                  削除
                </Button>
              </div>
            </div>
          </Card>
        ))}
      </div>
      <Dialog
        open={deleteTarget !== null}
        onOpenChange={(_event, data) => {
          if (!data.open && !deleting) {
            setDeleteTarget(null);
          }
        }}
      >
        <DialogSurface>
          <DialogBody>
            <DialogTitle>スクリーンショットの削除</DialogTitle>
            <DialogContent>
              <Body1>
                「{deleteTarget?.file_name}」を削除しますか?
                {permanentlyDelete
                  ? " この設定では完全に削除され、元に戻せません。"
                  : " OS標準のごみ箱へ送られます(設定画面から完全削除に変更できます)。"}
              </Body1>
            </DialogContent>
            <DialogActions>
              <Button
                appearance="secondary"
                onClick={() => setDeleteTarget(null)}
                disabled={deleting}
              >
                キャンセル
              </Button>
              <Button
                appearance="primary"
                onClick={confirmDelete}
                disabled={deleting}
                icon={deleting ? <Spinner size="tiny" /> : undefined}
              >
                削除
              </Button>
            </DialogActions>
          </DialogBody>
        </DialogSurface>
      </Dialog>
      <Toaster toasterId={TOASTER_ID} />
    </div>
  );
}
