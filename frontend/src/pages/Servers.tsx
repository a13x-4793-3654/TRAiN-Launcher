import { useEffect, useState } from "react";
import {
  Body1,
  Title2,
  Button,
  Spinner,
  ProgressBar,
  Caption1,
  Text,
  Card,
  CardHeader,
  Badge,
  Toaster,
  useToastController,
  Toast,
  ToastTitle,
  ToastBody,
  makeStyles,
  tokens,
} from "@fluentui/react-components";
import { PlayRegular, InfoRegular } from "@fluentui/react-icons";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ServerDetailPage } from "./ServerDetail";
import { AccountLinkNoticeModal } from "./AccountLinkNoticeModal";
import { TestModeNoticeModal } from "./TestModeNoticeModal";
import { useLaunchStatus } from "../LaunchStatus";
import { type MemberServer, useWorkspaceStyles, workspaceBadge, workspaceSurfaceStyle } from "../memberServer";
import { ErrorToast, SendLogLink } from "../SendLogAction";

const TOASTER_ID = "servers-toaster";
const GAME_EXITED_EVENT = "game://exited";
const LAUNCH_PROGRESS_EVENT = "launch://progress";

interface AuthStatus {
  discord_display_name: string | null;
  microsoft_display_name: string | null;
}

interface ServerConfig {
  linked: boolean | null;
  test_mode: boolean | null;
}

interface GameExitedPayload {
  exit_code: number | null;
}

interface LaunchProgressPayload {
  phase: string;
  phase_label: string;
  completed: number;
  total: number;
}

const useStyles = makeStyles({
  list: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalS,
    marginTop: tokens.spacingVerticalM,
  },
  cardActions: {
    display: "flex",
    gap: tokens.spacingHorizontalXS,
    flexShrink: 0,
    whiteSpace: "nowrap",
  },
  progressArea: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalXS,
    marginTop: tokens.spacingVerticalS,
  },
});

/**
 * サーバー画面。
 *
 * Discordでサインイン済みの場合、所属しているTRAiN管理サーバーの一覧を
 * `list_member_servers` から取得して表示する。各サーバーの「起動」ボタンを押すと
 * `join_train_server` を呼び出し、サーバー専用プロファイルの自動作成/更新、
 * Mod・リソースパックの自動導入、Minecraftの起動までを一括で行う。
 * 「詳細」ボタンを押すと、参加前に接続先・Mod構成などを確認できる
 * 「所属サーバー詳細」画面(`ServerDetailPage`)に切り替わる(参加/起動処理自体は
 * 引き続きこのコンポーネントが一元管理し、詳細画面へは `onJoin` として渡す)。
 * 進行状況は `launch://progress` イベントを購読して進捗バーで表示する
 * (`Profiles.tsx` の起動フローと同じパターン)。
 *
 * 「起動」を押した際、`get_server_config` の `linked` フィールドが `false`
 * (=このDiscordアカウントが当該サーバーのDiscordギルドで未紐づけ、初回参加相当)
 * の場合は、実際の起動前に `AccountLinkNoticeModal` で注意事項への同意を求め、
 * 同意後に `link_train_account` でDiscord↔Minecraftアカウントの紐づけを完了して
 * から起動処理(`proceedJoin`)へ進む。既に紐づけ済み、またはTRAiN側が未対応で
 * 判定不能(`linked` が `true`/`null`)の場合は、従来どおり即座に起動する。
 *
 * 同様に `test_mode` が `true`(=サーバーが試験モード中で、かつこのDiscordアカウントが
 * Administrator権限を持っているため、TRAiN側が本番ではなく試験用のMod/リソースパック
 * 構成を返している)の場合は、`TestModeNoticeModal` で試験モードである旨を通知し、
 * 「起動する」を押してから `proceedJoin` へ進む(未紐づけかつ試験モードの場合は、
 * 紐づけ完了後に試験モード通知を表示する)。`test_mode` が `false`/`null` の場合は
 * 通常どおり通知なしで起動する。試験用Mod/リソースパックの取得自体は
 * `join_train_server` が改めて `get_server_config` を呼ぶため、ここで取得した内容が
 * そのまま使われる(ランチャー側で構成を切り替えるロジックは不要)。
 */
export function ServersPage() {
  const styles = useStyles();
  const workspaceStyles = useWorkspaceStyles();
  const { dispatchToast } = useToastController(TOASTER_ID);
  const { beginLaunch, endLaunch } = useLaunchStatus();

  const [authLoading, setAuthLoading] = useState(true);
  const [discordSignedIn, setDiscordSignedIn] = useState(false);

  const [servers, setServers] = useState<MemberServer[]>([]);
  const [serversLoading, setServersLoading] = useState(false);
  const [serversError, setServersError] = useState<string | null>(null);

  const [launchingId, setLaunchingId] = useState<string | null>(null);
  const [progress, setProgress] = useState<LaunchProgressPayload | null>(
    null,
  );
  const [selectedServer, setSelectedServer] = useState<MemberServer | null>(
    null,
  );

  // 初回参加(未紐づけ)を検出した場合に表示する、注意事項モーダルの対象サーバー。
  // `null` の間はモーダルを表示しない。
  const [linkNoticeServer, setLinkNoticeServer] = useState<MemberServer | null>(
    null,
  );
  const [linking, setLinking] = useState(false);
  const [linkError, setLinkError] = useState<string | null>(null);
  // 紐づけ確認後に試験モード通知も必要かどうか(紐づけ完了時に参照する)。
  const [pendingTestMode, setPendingTestMode] = useState(false);

  // 試験モード(`test_mode: true`)を検出した場合に表示する通知モーダルの対象サーバー。
  // `null` の間はモーダルを表示しない。
  const [testModeNoticeServer, setTestModeNoticeServer] =
    useState<MemberServer | null>(null);

  useEffect(() => {
    setAuthLoading(true);
    invoke<AuthStatus>("get_auth_status")
      .then((status) => setDiscordSignedIn(status.discord_display_name !== null))
      .catch((err) => console.error("failed to get auth status", err))
      .finally(() => setAuthLoading(false));
  }, []);

  useEffect(() => {
    if (!discordSignedIn) {
      return;
    }
    setServersLoading(true);
    setServersError(null);
    invoke<MemberServer[]>("list_member_servers")
      .then(setServers)
      .catch((err) => setServersError(String(err)))
      .finally(() => setServersLoading(false));
  }, [discordSignedIn]);

  useEffect(() => {
    const unlisten = listen<GameExitedPayload>(GAME_EXITED_EVENT, (event) => {
      dispatchToast(
        <Toast>
          <ToastTitle>Minecraftが終了しました</ToastTitle>
          <ToastBody>
            終了コード: {event.payload.exit_code ?? "不明"}
          </ToastBody>
        </Toast>,
        { intent: "info" },
      );
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [dispatchToast]);

  useEffect(() => {
    const unlisten = listen<LaunchProgressPayload>(
      LAUNCH_PROGRESS_EVENT,
      (event) => setProgress(event.payload),
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  /**
   * 実際の参加・起動処理(サーバー設定取得〜Mod導入〜Minecraft起動)。
   * 紐づけ確認(`handleJoin`)を経た後に呼び出される。
   */
  const proceedJoin = (server: MemberServer, fallback = false) => {
    setProgress(null);
    beginLaunch();
    invoke<string[]>(fallback ? "join_train_server_fallback" : "join_train_server", {
      serverId: server.id,
      serverName: server.name,
    })
      .then((downloadWarnings) => {
        if (downloadWarnings.length > 0) {
          dispatchToast(
            <Toast>
              <ToastTitle>
                起動しました(一部のMod/リソースパックを導入できませんでした)
              </ToastTitle>
              <ToastBody>
                {downloadWarnings.map((warning) => (
                  <div key={warning}>{warning}</div>
                ))}
              </ToastBody>
            </Toast>,
            { intent: "warning" },
          );
        } else {
          dispatchToast(
            <Toast>
              <ToastTitle>起動しました</ToastTitle>
              <ToastBody>
                {server.name} 用の設定を適用し、Minecraftを起動しました
              </ToastBody>
            </Toast>,
            { intent: "success" },
          );
        }
      })
      .catch((err) =>
        dispatchToast(
          <ErrorToast title="起動に失敗しました" err={err} context="join_server" />,
          { intent: "error" },
        ),
      )
      .finally(() => {
        setLaunchingId(null);
        setProgress(null);
        endLaunch();
      });
  };

  /**
   * 「起動」ボタンの起点。まずサーバー設定を取得し、このDiscordアカウントが
   * このサーバーで未紐づけ(初回参加)と判定できた場合は、注意事項モーダルを表示して
   * 同意・紐づけ完了を待ってから実際の参加処理(`proceedJoin`)へ進む。
   * 既に紐づけ済み、またはTRAiN側が未対応で判定できない場合は、従来どおり
   * 即座に参加処理を開始する(判定不能な場合に誤って毎回モーダルを出さないため)。
   *
   * さらに `test_mode` が `true` の場合は、紐づけ確認(必要な場合)の後、実際の起動前に
   * 試験モード通知モーダルを表示する。
   */
  const handleJoin = (server: MemberServer) => {
    setLaunchingId(server.id);
    invoke<ServerConfig>("get_server_config", { serverId: server.id })
      .then((config) => {
        if (config.linked === false) {
          setLinkError(null);
          setPendingTestMode(config.test_mode === true);
          setLinkNoticeServer(server);
          return;
        }
        if (config.test_mode === true) {
          setTestModeNoticeServer(server);
          return;
        }
        proceedJoin(server);
      })
      .catch((err) => {
        setLaunchingId(null);
        dispatchToast(
          <ErrorToast title="起動に失敗しました" err={err} context="join_server" />,
          { intent: "error" },
        );
      });
  };

  const handleLinkAgree = () => {
    if (!linkNoticeServer) {
      return;
    }
    const server = linkNoticeServer;
    setLinking(true);
    setLinkError(null);
    invoke("link_train_account", { serverId: server.id })
      .then(() => {
        setLinking(false);
        setLinkNoticeServer(null);
        if (pendingTestMode) {
          setTestModeNoticeServer(server);
        } else {
          proceedJoin(server);
        }
      })
      .catch((err) => {
        setLinking(false);
        setLinkError(String(err));
      });
  };

  const handleLinkCancel = () => {
    setLinkNoticeServer(null);
    setLinkError(null);
    setPendingTestMode(false);
    setLaunchingId(null);
  };

  const handleTestModeConfirm = () => {
    if (!testModeNoticeServer) {
      return;
    }
    const server = testModeNoticeServer;
    setTestModeNoticeServer(null);
    proceedJoin(server);
  };

  const handleTestModeCancel = () => {
    setTestModeNoticeServer(null);
    setLaunchingId(null);
  };

  return (
    <div>
      {selectedServer ? (
        <ServerDetailPage
          server={selectedServer}
          onBack={() => setSelectedServer(null)}
          onJoin={() => handleJoin(selectedServer)}
          onFallbackJoin={() => {
            setLaunchingId(selectedServer.id);
            proceedJoin(selectedServer, true);
          }}
          joining={launchingId === selectedServer.id}
          progress={progress}
        />
      ) : (
        <>
          <Title2 as="h2" block>
            サーバー
          </Title2>
          <Body1 as="p" block>
            Discordでサインインすると、所属しているTRAiNサーバーの設定を自動取得します。
          </Body1>

          {authLoading ? (
            <Spinner size="small" label="読み込み中..." />
          ) : !discordSignedIn ? (
            <Body1 as="p" block>
              Discordでサインインしてください。サインインすると、所属しているTRAiN
              サーバーの一覧が表示されます。
            </Body1>
          ) : serversLoading ? (
            <Spinner size="small" label="サーバー一覧を取得中..." />
          ) : serversError ? (
            <Body1 as="p" block>
              サーバー一覧の取得に失敗しました: {serversError}{" "}
              <SendLogLink context="list_member_servers" err={serversError} />
            </Body1>
          ) : servers.length === 0 ? (
            <Body1 as="p" block>
              所属しているTRAiNサーバーが見つかりませんでした。
            </Body1>
          ) : (
            <div className={styles.list}>
              {servers.map((server) => (
                <Card
                  key={server.id}
                  className={server.environment === "workspace" ? workspaceStyles.surface : undefined}
                  style={workspaceSurfaceStyle(server)}
                >
                  <CardHeader
                    header={
                      <Text weight="semibold">
                        {server.name}{" "}
                        {server.environment === "workspace" && (
                          <Badge appearance="outline" style={{ color: "inherit", borderColor: "currentColor", whiteSpace: "nowrap" }}>
                            {workspaceBadge(server)}
                          </Badge>
                        )}
                      </Text>
                    }
                    description={
                      <Caption1 style={server.environment === "workspace" ? { color: "inherit" } : undefined}>
                        {server.id}
                      </Caption1>
                    }
                    action={
                      <div className={styles.cardActions}>
                        <Button
                          appearance="secondary"
                          size="small"
                          icon={<InfoRegular />}
                          disabled={launchingId !== null}
                          onClick={() => setSelectedServer(server)}
                        >
                          詳細
                        </Button>
                        <Button
                          appearance="primary"
                          size="small"
                          icon={
                            launchingId === server.id ? (
                              <Spinner size="tiny" />
                            ) : (
                              <PlayRegular />
                            )
                          }
                          disabled={launchingId !== null}
                          onClick={() => handleJoin(server)}
                        >
                          起動
                        </Button>
                      </div>
                    }
                  />
                  {launchingId === server.id && (
                    <div className={styles.progressArea}>
                      <ProgressBar
                        value={
                          progress && progress.total > 0
                            ? progress.completed / progress.total
                            : undefined
                        }
                      />
                      <Caption1>{progress?.phase_label ?? "準備中..."}</Caption1>
                    </div>
                  )}
                </Card>
              ))}
            </div>
          )}
        </>
      )}

      <AccountLinkNoticeModal
        open={linkNoticeServer !== null}
        serverName={linkNoticeServer?.name ?? ""}
        linking={linking}
        error={linkError}
        onAgree={handleLinkAgree}
        onCancel={handleLinkCancel}
      />

      <TestModeNoticeModal
        open={testModeNoticeServer !== null}
        serverName={testModeNoticeServer?.name ?? ""}
        onConfirm={handleTestModeConfirm}
        onCancel={handleTestModeCancel}
      />

      <Toaster toasterId={TOASTER_ID} />
    </div>
  );
}
