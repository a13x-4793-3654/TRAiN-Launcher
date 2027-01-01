# TRAiN Launcher

TRAiN が管理する Minecraft サーバーへ簡単にアクセスするためのランチャーです。

## 概要

TRAiN Launcher は、TRAiN 管理下のサーバーに参加しているユーザーが、複雑な設定(Mod / 前提Mod / リソースパック / 接続情報など)を意識せずにワンクリックでプレイを開始できることを目的としたランチャーです。TRAiN に所属していないユーザーでも、一般的な Minecraft Launcher と同様の使い方ができます。

## 主な機能

### サインインと自動設定取得

- **Discord** と **Microsoft アカウント (MSA)** にそれぞれサインイン
- Discord でサインイン後、TRAiN が導入されているサーバー(所属サーバー)を選択すると、そのサーバー向けの設定情報(接続先・Mod構成・リソースパックなど)を自動取得して反映
- 所属サーバーがない(TRAiNに参加していない)ユーザーでも、通常の Minecraft Launcher と同様に単体で利用可能
- Workspace はサーバー一覧と詳細の見出しに「検証」バッジを表示し、TRAiN API の `style.palette` の背景・文字・枠色を反映します。色は `#RRGGBB` 形式の3色が揃う場合のみ使用し、不正な色は警告ログを出して使用しません。Workspace 情報のない旧 API の通常サーバーは従来の外観を維持します。表示情報は起動先や試験モードの判定には使用しません

### プロファイル / Mod 管理

- 起動時に Minecraft のバージョン情報から必要な Java を判定し、自動選択する。必要条件(メジャーバージョンの下限・CPUアーキテクチャ)を満たすプロファイル個別設定、既定設定の順に優先し、未指定・非対応の場合は `JAVA_HOME`、`PATH`、OSごとの標準インストール先、公式 Minecraft Launcher のランタイム、TRAiN Launcher が取得済みのランタイムから検索する。自動選択では古い Minecraft と新しすぎる Java の非互換を避けるため、要求メジャーバージョンに一致するものを使う
- 対応する Java が見つからない場合は Eclipse Adoptium の Temurin JRE を自動ダウンロードし、SHA-256・サイズ・実際のバージョンとアーキテクチャを検証してから使用する。保存先はランチャー設定ディレクトリ配下の `runtimes/installed` (Windows: `%APPDATA%\train-launcher\runtimes\installed`)で、次回以降は再利用する。システムの Java、`PATH`、保存済みの Java パス設定は変更しない。初回取得にはインターネット接続が必要で、取得失敗や対象環境向けの配布がない場合は理由を表示して起動を中止する
- **Fabric / Quilt / Forge / NeoForge** の前提Modローダーをプロファイルの設定だけで自動導入(未導入の場合のみ実行され、既に導入済みなら再導入はしない)
  - Fabric / Quilt は公式Meta APIから完全なバージョン情報を取得して導入
  - Forge / NeoForge は公式インストーラjarをダウンロードし、ヘッドレスモードで実行して導入(GUIは表示されない)
  - ローダーバージョンを指定しない場合は安定版の最新(Forge/NeoForgeは推奨版)を自動選択
- プロファイルごとに Mod の取得元 URL (Modrinth / CurseForge など) を入力するだけで、自動的に取得・設置
- 前提Mod(依存Mod)を自動的に解決し、依存関係も含めて自動インストールすることで、ユーザーが個別に依存関係を調べて導入する手間をなくす
- リソースパックについても Mod と同様の仕組みで URL 指定による自動導入に対応
- プロファイルごとに専用のゲームディレクトリ(`gameDir`)を保持し、Mod / リソースパック / セーブデータ / `options.txt` は他のプロファイルと混ざらないよう分離して管理する(バージョン本体・ライブラリ・アセットは引き続き共有し、二重ダウンロードを避ける)。作成/更新時に `gameDir` を明示的に指定していない場合は、TRAiN Launcherがプロファイル専用のフォルダを自動的に割り当てる(異なるMinecraftバージョン/Modローダーのプロファイル間でMod・リソースパックが混在して起動できなくなることを防ぐため)。公式 Minecraft Launcher と共有する `.minecraft` フォルダを明示的に使いたい場合のみ、そのパスを `gameDir` に指定する。この `gameDir` は公式 Minecraft Launcher の `launcher_profiles.json` の `gameDir` と双方向に同期される
- TRAiN サーバーへの参加時に自動作成/更新されるプロファイルも同様にサーバーごとに専用のゲームディレクトリを自動的に割り当てるため、複数のTRAiNサーバー間でMod構成が競合しない
- TRAiN サーバー用プロファイルは、サーバー画面・ホーム・プロファイル画面のどこから起動しても、起動の直前に最新のサーバー設定を取得して Mod / リソースパック構成を同期する(ランチャーを起動したままサーバー側の構成が更新された場合でも、古い構成のまま接続しない)。サーバー設定を取得できない場合は起動を中止する
- API の `fabric_loader_version` が指定されている場合は、その Fabric Loader 版をプロファイルへ保存し、通常起動・障害時起動とも指定版を使います。旧 API で省略された場合は従来の選択を維持します。Workspace は自身のサーバー ID で設定を取得し、未反映(`not_configured`)の場合は反映待ちの案内を出して停止します。本番の設定へ置き換えません

### ゲーム設定の取り込み / バックアップ

- プロファイルの「設定を取り込む」から、同じ Minecraft バージョンの別プロファイルを選び、キー割り当て・音量・描画・言語などの `options.txt` の標準設定を取り込めます。公式ランチャー由来のプロファイルも対象です。移行先のリソースパック選択・互換性確認・直近の接続先は維持し、Mod の設定ファイル、ワールド、Mod / リソースパック本体はコピーしません
- バージョン比較はローカルの `inheritsFrom` をたどり、Fabric / Forge 等のローダーバージョンではなく基になる Minecraft バージョンで行います。`latest-release` / `latest-snapshot` のようにバージョンが確定しない指定は、具体的なバージョンへ変更してください。両方の `options.txt` に形式バージョンがあり異なる場合も、誤った移行を避けるため取り込みを停止します
- 専用ゲームフォルダーが未割り当ての古いTRAiNプロファイルを移行先にする場合は、先にプロファイル画面で一度編集・保存してください。設定の取り込みやバックアップ作成では、元のゲームフォルダーやModファイルを移動しません
- 独立した「バックアップ」画面で、保存元・復元先のプロファイルと「標準設定のみ」「ゲームデータ全体」を選べます。バックアップはランチャー設定ディレクトリ配下の `backups` (Windows: `%APPDATA%\train-launcher\backups`) に保存します。「フォルダーを開く」から外部ストレージへのコピーも可能です
- 全体バックアップは設定・ワールド・Mod・リソースパック・シェーダー・Mod固有データを保存します。公式ランチャーの認証情報・プロファイル、共有の `assets` / `libraries` / `versions` / `runtime`、ログ類は対象外で、全体復元時もこれらを変更しません。復元は同じ Minecraft バージョンに限定し、全体復元では Mod ローダーも一致する必要があります
- 設定の取り込み・復元の前に、既存の対象データがあれば自動退避バックアップを作成します。標準設定がまだなく、リソースパック選択など保持対象の項目しかない場合は、自動退避せずにそれらを維持して取り込み・復元します。全体復元ではバックアップ時点に戻すため、その後追加したゲームデータも置き換わります。ファイル操作または管理情報の保存に失敗した場合は元のデータへ戻し、復旧できなかった場合は復旧用データを保持してエラーを表示します。中断された全体復元があるフォルダーでは起動を停止するので、「バックアップ」から全体復元を完了してください
- ランチャーから起動・準備中の Minecraft がある間は、取り込み・バックアップ・復元やゲームファイルの変更を停止します。公式ランチャー等から起動した Minecraft は検出できないため、それらも終了してから操作してください。同じゲームフォルダーを共有するプロファイルには変更が共通で反映されます
- サーバーから起動しても、標準設定、Java パス、最大メモリ、専用ゲームフォルダーは保持します。サーバーが管理する Minecraft バージョン、Mod / リソースパック構成は引き続き起動時に同期します。全体復元後も次回起動でサーバーの配布構成へ同期されます

### スクリーンショット管理

- 「スクリーンショット」画面で、全プロファイルのスクリーンショット(各プロファイルの専用/共有ゲームディレクトリ配下の `screenshots` フォルダ)を横断したギャラリー表示ができます。同じゲームディレクトリを共有する複数のプロファイルがある場合は1つにまとめて表示し、それぞれのファイルがどのプロファイルに属するかをバッジで示します
- プロファイルで絞り込み表示ができるほか、各画像ごとに「コピー」(クリップボードへ画像をコピー)・「表示」(エクスプローラー等でファイルの場所を開く)・「開く」(OS標準のビューアで開く)・「削除」の操作を行えます
- 削除は既定では OS のごみ箱へ送ります。設定画面の「起動時にスクリーンショットを完全に削除する」をオンにすると、ごみ箱を経由せず完全に削除するようになります(元に戻せません)。削除確認ダイアログの文言もこの設定に応じて変わります
- Minecraft 実行中でも、起動済みゲームのファイルロックとは競合しない単純なファイル操作(読み取り・削除)のため、ほかの画面(バックアップ・設定取り込み等)と異なり起動中でも操作をブロックしません

### クラッシュレポートの送信

- TRAiN サーバー用プロファイルで起動した Minecraft が、マルチプレイのサーバーへ接続中にクラッシュした場合、終了後に同意画面を表示します。「同意して送信する」を押した場合に限り、クラッシュレポート(`crash-reports/crash-*-client.txt` または JVM の `hs_err_pid*.log`)と `logs/latest.log` の末尾、各バージョン情報を TRAiN へ送信します。送信前に画面上で内容を確認できます
- アクセストークン、ユーザー名を含むパス、環境変数などは送信前に伏せ字にします。TRAiN 側はそのサーバーの参加記録があるアカウントからのみ受け付け、サーバー管理者が管理画面で閲覧できます(90日で自動削除)
- シングルプレイ中のクラッシュ、正常終了、サーバー用ではないプロファイルでは表示しません。未送信のレポートはランチャーを終了すると破棄されます

### ログの送信(不具合調査用)

- Discordの認証エラーに限らず、ランチャー内のエラー表示(トースト/`MessageBar`/描画エラー時のフォールバック画面)には「ログを送信」リンクが付いています。押した場合に限り、エラーの概要を環境変数 `TRAIN_LAUNCHER_LOG_WEBHOOK_URL`(未設定時はビルド時に埋め込まれた既定URL、後述)で指定したWebhook URL(Power Automateの「HTTPリクエストの受信時」トリガー等を想定)へJSONでPOSTします。**自動送信は行わず、常にユーザー操作がトリガーです**
- 公式配布版(GitHub Releasesのビルド)は、リリースCI(`.github/workflows/release.yml` / `release-dogfood.yml`)がGitHub Actions **Secrets** の `TRAIN_LAUNCHER_LOG_WEBHOOK_URL` からWebhook URLをビルド時に埋め込む([`DEFAULT_LOG_WEBHOOK_URL`](apps/desktop/src/error_report.rs))ため、一般ユーザーは環境変数を何も設定しなくても「ログを送信」が使えます。この既定値が埋め込まれていない場合(ローカル開発ビルドなど)、実行時環境変数 `TRAIN_LAUNCHER_LOG_WEBHOOK_URL` も未設定なら「ログ送信先が設定されていません」という明確なエラーを表示します(詳細は下記「ログ送信機能を試すための環境変数」を参照)
- 送信するJSONペイロードの例(Power Automate側で「HTTPリクエストの受信時」トリガーのJSONスキーマを生成する際の参考用):
  ```json
  {
    "timestamp": "2026-12-29T04:51:00Z",
    "launcher_version": "0.1.14",
    "os": "windows",
    "channel": "production",
    "context": "discord_auth",
    "message": "Discordの認証を更新できませんでした。通信状態を確認して再試行してください",
    "details": null,
    "diagnostics": {
      "install_dir": "C:\\Program Files\\TRAiN Launcher",
      "launcher_data_dir": "C:\\Users\\example\\AppData\\Roaming\\train-launcher",
      "minecraft_root": "C:\\Users\\example\\AppData\\Roaming\\.minecraft",
      "game_directory_override": null,
      "java_path_override": null
    }
  }
  ```
  - `context`: どの操作で発生したエラーかを示す識別子(例: `discord_auth`/`launch_profile`/`save_profile` など、対応するTauri commandに由来)
  - `message`: 画面に表示済みのエラーメッセージ本文
  - `channel`: このビルドのリリースチャンネル(`production`/`dogfood`。ローカル開発ビルドでは `development`)。Dogfood版とProduction版を分けて調査したい場合に使う。詳細は後述「Dogfood版とProduction版(リリースチャンネル)」を参照
  - `details`: 任意の追加情報。Discordの認証エラーの場合は `auth.log` の全文を含むことがあります(極端に大きい場合のみ安全のため直近側を残して先頭を切り詰めます)
  - `diagnostics`: インストール先・ゲームディレクトリ・設定状況(ユーザー操作を待たず常に自動収集・添付されます)。環境固有の不具合(インストール先がOneDrive同期フォルダ配下で書き込みが不安定、外部ドライブへゲームディレクトリを上書きしている等)の切り分けに使います
    - `install_dir`: ランチャー実行ファイルが配置されているディレクトリ(取得に失敗した場合は `null`)
    - `launcher_data_dir`: TRAiN Launcher自身の設定・プロファイル・`auth.log`等の保存先(`%APPDATA%\train-launcher` 等)
    - `minecraft_root`: 実際に使用されるMinecraftゲームディレクトリ(設定で上書きされていればそちら、なければ公式Launcherと共有する既定の `.minecraft` 相当)
    - `game_directory_override` / `java_path_override`: 設定画面でゲームディレクトリ・Javaパスが明示的に上書きされている場合のみその設定値、既定値を使用している場合は `null`
  - アクセストークン・リフレッシュトークン・client_secret等の機微情報は送信しません(`diagnostics`に含まれるのもローカルファイルパス・設定値のみです)
- React全体を囲む`ErrorBoundary`もレンダリング時の例外をキャッチし、同じ「ログを送信」導線を提供します

### 認証

- Microsoft アカウントでのサインインには Microsoft Entra ID (Azure AD) アプリ登録 + Minecraft API 利用申請 (`XboxLive.signin` スコープ) が必要
- Discord サインインには Discord OAuth2 を利用
- 認証フロー自体は `crates/auth` に実装済み(MSAはデバイスコードフロー、DiscordはPKCE付き認可コードフロー+ローカルループバックサーバでのリダイレクト受信)。取得したトークンはOSの資格情報ストア(Windows Credential Manager / macOS Keychain / Linux Secret Service)に保存される
- Discord の認証は、ランチャー起動後の最初の確認で、有効期限が残っていても保存済みリフレッシュトークンで自動更新する。更新後は起動中の定期確認(1分ごと)とサーバー API 利用前に期限を確認し、期限の5分前から自動更新する。更新されたリフレッシュトークンもOSの資格情報ストアに保存する
- 長期間未使用・連携解除などでDiscordがリフレッシュトークンを無効と判定した場合や、期限切れで更新手段がない場合は「Discordの再認証が必要です」ダイアログを表示する。通信障害やDiscord側の一時的な障害は再認証要求と区別して通知し、認証情報を削除せずに再試行する。起動していなかった日数だけで再認証を強制することはない
- リリースビルドはコンソールを表示しないため、Discordトークン更新の成否・エラー詳細(機微情報を除く)を `dirs::data_dir()/train-launcher/logs/auth.log` (Windowsでは `%APPDATA%\train-launcher\logs\auth.log`) にプレーンテキストで追記する。認証不具合が再発した場合は、このファイルの内容、または後述の「ログの送信」機能で送信した内容を共有してください

### Mojang障害時接続（任意・事前登録が必要）

- Workspace ではサーバー詳細の障害時接続設定（事前登録・障害時起動・状態更新）を表示せず、状態取得APIも呼びません。本番サーバーおよびWorkspace情報のない旧APIでは従来どおり表示します。Workspaceの通常起動は引き続きMicrosoft認証を使用し、オフライン認証や代替認証へ切り替えません
- サーバー詳細の「事前登録・再登録」で説明に同意すると、現在のMinecraftアクセストークンをTRAiN Botへ送り、BotがMinecraft APIで所有権と紐づけ済みUUIDを確認します。Ed25519秘密鍵と資格情報はOS資格情報ストアに保存します。平文の代替保存はありません。有効期限は7日間で、同じサーバー・Discordで再登録すると他の端末を含む古い登録とチケットは無効になります。登録失敗時は復旧後に再登録してください
- 端末とBotの時刻を同期してください。事前登録の応答では最大60秒の時計差を許容しますが、端末に保存する有効期限は受信時点から最大7日間に制限します。接続チケットの60秒上限・期限切れ判定は緩和しません
- 「障害時接続で起動」は管理者が一時的に有効化したサーバーだけで使用できます。通常起動は引き続きMicrosoft認証を更新し、自動オフライン切替はしません。この経路だけは保存済みの確認済みMinecraft UUID・名前を使用し、Microsoft/Xbox/Minecraft認証更新を省略します。サインアウト済み、事前登録なし、別アカウントの場合は起動できません。資格情報の期限・参加資格はBotが障害時接続の有効化時に判定し、ランチャーは保存済みの期限を理由に接続を拒否しません。Botが期限切れと判定した場合はMinecraft認証の復旧後に再登録してください
- 通常起動の認証更新が通信・サービス障害で失敗した場合は、通常起動をエラーで停止し、確認済み本人情報と保存済み資格情報は維持します。その後に明示的な障害時接続を選べます。Microsoftがリフレッシュ資格情報の失効（`invalid_grant`）を返した場合は従来どおり資格情報を削除し、再サインインが必要です。Xbox/Minecraft交換ライブラリは失敗理由を構造化して返さないため、その段階の拒否は削除対象と断定せず本人情報を維持しますが、通常起動は停止し、障害時接続でもBot側の参加資格・期限検証は省略しません
- DiscordとTRAiN Bot APIがオンラインであること、最新のサーバー配布設定を取得できることが必要です。サーバー・クライアントともMinecraft 1.21.1 / Fabric用`train-auth-fallback` 1.0.0が必要です。クライアントjarは管理者が通常の配布manifestに登録してください。ランチャーは配布されたjarの`fabric.mod.json`のID・版を確認し、未知のURLから独自に取得しません。Fabric Loaderは対応Modが要求する0.19.5以上が必要です
- Mod、Java、ゲームファイルの準備完了後に最大60秒の一回限りチケットを取得します。所有者限定の一時ディレクトリ／ファイル（Windowsの保護DACL、Unixの0700／0600）に4096バイト以下で保存し、JVMには`-Dtrain.authFallback.ticket=<絶対パス>`だけを渡します。秘密鍵やチケット内容は引数・ログへ出しません。配布設定のアドレスを変更せずQuickPlayで対象サーバーへ接続します。対応Modは接続開始時にファイルを削除し、期限・本人・接続先を検証します。未消費ファイルも起動失敗・終了・期限切れ時にランチャーが削除します。OSによる強制終了・電源断では削除処理が実行できないため、一時ディレクトリに失効済みファイルが残る場合があります
- 暗号化は維持され、サーバーが署名と本人・参加資格を確認してチケットを一回だけ消費します。起動に60秒以上かかる環境ではチケットが期限切れになります。事前に通常起動でJava・ゲームファイルを準備してください。障害時は保存済みバージョン情報・Fabric Loader（0.19.5以上の最新の準備済み1.21.1版）・アセット一覧を使用し、Mojangへの必須問い合わせを避けます。不足・破損したゲームファイルは通常の検証付きダウンロードが必要です。新規インストールや初回サインインまで完全なMojang障害下で動作するものではありません。Bot／Modの配布・有効化が済むまでは利用できません

### 自動アップデート

- `tauri-plugin-updater` を使用し、ランチャー起動直後に一度サイレントでアップデートの有無を確認する(見つからない場合・確認に失敗した場合もユーザーには通知しない)
- アップデートが見つかった場合、画面上部(全タブ共通)にバナーを表示し、「今すぐアップデート」でダウンロード・インストール・再起動まで行う。「後で」を押すと、次回起動時まで再表示しない
- 設定画面にも「ランチャー本体」セクションがあり、現在のバージョン表示・手動でのアップデート確認・適用が行える
- 更新情報の配布元は GitHub Releases (`https://github.com/a13x-4793-3654/TRAiN-Launcher/releases/latest/download/latest.json`)。配布物の署名検証用の公開鍵は `apps/desktop/tauri.conf.json` の `plugins.updater.pubkey` に埋め込み済み。リリースの作成・署名は `.github/workflows/release.yml` が自動で行う(詳細は本README末尾の「リリース手順」を参照)
- **Production版とDogfood版でアップデート通知は完全に分離される**。Dogfood版(後述)はビルド時に別のアップデーターエンドポイント(`releases/download/dogfood-latest/latest.json`)を埋め込んでいるため、Dogfood版はDogfoodの新しいビルドのみを、Production版はProductionの新しい公開リリースのみを検知する。詳細は「Dogfood版とProduction版(リリースチャンネル)」を参照

## 開発環境セットアップ

### 前提条件

- **Rust** (stable) — [rustup](https://rustup.rs/) 経由でインストールしてください
  - Windows の場合は Visual Studio Build Tools の「C++ によるデスクトップ開発」ワークロード(MSVC ツールセット・Windows SDK)が必要です
- **Node.js** 20.x 以上 と npm
- **Tauri CLI の前提条件**(WebView2 ランタイムなど): [Tauri Prerequisites](https://tauri.app/start/prerequisites/) を参照してください
  - Windows 10/11 には標準で WebView2 Runtime が含まれていることが多いですが、ない場合は別途インストールが必要です
  - Tauri CLI 自体は `npm install` で `apps/desktop` の devDependency (`@tauri-apps/cli`) として導入されるため、別途グローバルインストールは不要です

### セットアップ手順

1. 依存関係のインストール(ルートで npm workspaces を使用し、`frontend/` と `apps/desktop/` の依存も併せて解決されます)
   ```powershell
   npm install
   ```
2. 開発モードで起動(Tauri アプリがフロントエンドの dev server を自動起動し、ウィンドウが開きます)
   ```powershell
   npm run dev
   ```
   内部的には `apps/desktop` で Tauri CLI (`tauri dev`) が実行され、`frontend` の Vite dev server (`http://localhost:1420`) と連携します。
3. ビルド
   ```powershell
   npm run build         # フロントエンドのみビルド (tsc && vite build)
   npm run tauri build   # Tauri アプリ全体をビルド(実行ファイル・インストーラ一式を生成)
   ```
4. Rust ワークスペース単体のビルド・確認(フロントエンドを介さない場合)
   ```powershell
   cargo build --workspace
   ```

Workspace 表示の回帰テストは `npm run test --workspace=frontend`、API のメタデータ保持・互換性テストは `cargo test -p train-launcher-server-api` で実行できます。

### サインイン機能を試すための環境変数(OAuth2アプリ登録)

公式配布版(GitHub Releasesのビルド)は、リリースCI(`.github/workflows/release.yml`)がGitHub Actionsのリポジトリ変数からMS/DiscordのクライアントIDをビルド時に埋め込むため、一般ユーザーは環境変数を何も設定しなくてもサインインできます([`DEFAULT_MS_CLIENT_ID`] / [`DEFAULT_DISCORD_CLIENT_ID`](crates/auth/src/config.rs))。ローカル開発ビルド(この変数を設定せずに`cargo build`/`npm run dev`した場合)はこの既定値が空になるため、以下の**実行時**環境変数を設定しない限り、サインインボタンを押すと日本語のエラーメッセージ(どの環境変数が不足しているか)が表示されます。

| 環境変数 | 必須 | 説明 |
| --- | --- | --- |
| `TRAIN_LAUNCHER_MS_CLIENT_ID` | Microsoftサインインに必須(公式配布版は既定値を使用、ローカル開発ビルドのみ設定が必要) | [Microsoft Entra ID](https://portal.azure.com/) で登録したアプリの クライアントID。個人用Microsoftアカウント (`consumers` テナント) 向けに、パブリッククライアントとしてデバイスコードフローを許可する必要があります |
| `TRAIN_LAUNCHER_DISCORD_CLIENT_ID` | Discordサインインに必須(公式配布版は既定値を使用、ローカル開発ビルドのみ設定が必要) | [Discord Developer Portal](https://discord.com/developers/applications) で登録したアプリのクライアントID |
| `TRAIN_LAUNCHER_DISCORD_CLIENT_SECRET` | 任意 | Discordアプリのクライアントシークレット(Developer Portal側の設定によっては不要。**デスクトップアプリのビルドに埋め込んでも実質的に秘匿できないため、この環境変数はビルド時埋め込みの対象にしていない**。本プロジェクトのDiscordアプリはclient_secret無しで動作することを確認済み) |
| `TRAIN_LAUNCHER_DISCORD_CALLBACK_PORT` | 任意(デフォルト `38271`) | ローカルループバックリダイレクトサーバのポート番号。Discord Developer Portal の "Redirects" に `http://127.0.0.1:{ポート番号}/callback` を同じ値で事前登録しておく必要があります(Discordはワイルドカードポートを許可しないため) |

例(PowerShellで、ローカル開発用に別のアプリ登録を試したい場合):
```powershell
$env:TRAIN_LAUNCHER_MS_CLIENT_ID = "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"
$env:TRAIN_LAUNCHER_DISCORD_CLIENT_ID = "123456789012345678"
npm run dev
```

### Mod / リソースパック導入機能を試すための環境変数

Modrinth のURLはAPIキー不要で解決できますが、CurseForgeのURLを解決・導入するにはAPIキーが必要です。

| 環境変数 | 必須 | 説明 |
| --- | --- | --- |
| `TRAIN_LAUNCHER_CURSEFORGE_API_KEY` | CurseForgeのURLを使う場合のみ必須(Modrinthのみなら不要) | [CurseForge Console](https://console.curseforge.com/#/api-keys) で発行するAPIキー |

例(PowerShellで `cargo tauri dev` の前に設定):
```powershell
$env:TRAIN_LAUNCHER_CURSEFORGE_API_KEY = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
npm run dev
```

### TRAiN 独自バックエンドAPIを試すための環境変数

TRAiN側のAPI仕様は確定済みです(TRAiNリポジトリの `docs/LAUNCHER-API.md` 参照)。公式配布版(GitHub Releasesのビルド)は、リリースCI(`.github/workflows/release.yml`)がGitHub Actionsのリポジトリ変数 `TRAIN_LAUNCHER_API_BASE_URL` からビルド時に本番TRAiN APIのURLを埋め込むため、一般ユーザーは環境変数を何も設定しなくても実データに接続できます([`DEFAULT_API_BASE_URL`](crates/train-api/src/lib.rs)、詳細は下記「リリース手順」参照)。ローカル開発ビルド(この変数を設定せずに`cargo build`/`npm run dev`した場合)はこの既定値が空になるため、以下の**実行時**環境変数を設定しない限りモック実装(`MockTrainApiClient`)にフォールバックします。

| 環境変数 | 必須 | 説明 |
| --- | --- | --- |
| `TRAIN_LAUNCHER_API_BASE_URL` | 任意(公式配布版は未設定時も本番TRAiN APIを使用。ローカル開発ビルドは未設定時はモック実装を使用) | TRAiN APIのベースURL(例: `https://train.example.com`)を指定/上書きする。値として `mock`(大文字小文字は区別しない)を指定すると、常にダミーデータを返すモック実装(`MockTrainApiClient`)を強制的に使用する。認証はDiscordアクセストークンをBearerとして送るだけでよく(TRAiN側がDiscord APIへ問い合わせて本人確認する)、追加設定は不要 |

お知らせ機能(`GET {base}/api/announcements` / `GET {base}/api/servers/{server_id}/announcements`)も同じ `TRAIN_LAUNCHER_API_BASE_URL` を使うため、新しい環境変数は不要です。

例(PowerShellで、ローカルの開発用TRAiNバックエンドへ向けたい場合):
```powershell
$env:TRAIN_LAUNCHER_API_BASE_URL = "http://localhost:8787"
npm run dev
```

例(モック実装を強制したい場合):
```powershell
$env:TRAIN_LAUNCHER_API_BASE_URL = "mock"
npm run dev
```

### ログ送信機能を試すための環境変数

公式配布版(GitHub Releasesのビルド)は、リリースCI(`.github/workflows/release.yml` / `release-dogfood.yml`)がGitHub Actionsの **Secrets** からWebhook URLをビルド時に埋め込むため、一般ユーザーは環境変数を何も設定しなくても「ログを送信」が使えます([`DEFAULT_LOG_WEBHOOK_URL`](apps/desktop/src/error_report.rs))。ローカル開発ビルド(この値を設定せずに`cargo build`/`npm run dev`した場合)はこの既定値が空になるため、以下の**実行時**環境変数を設定しない限り「ログ送信先が設定されていません」というエラーになります。

| 環境変数 | 必須 | 説明 |
| --- | --- | --- |
| `TRAIN_LAUNCHER_LOG_WEBHOOK_URL` | 任意(公式配布版は既定値を使用。「ログを送信」機能をローカル開発ビルドで試す場合のみ設定が必要) | エラーログの送信先Webhook URL(例: Power Automateの「HTTPリクエストの受信時」トリガーのURL)。送信するJSONペイロードの形式は前述「ログの送信(不具合調査用)」を参照。実際のURL値はリポジトリに含めず、ビルド/実行環境側で設定する(`TRAIN_LAUNCHER_API_BASE_URL` 等と同じ方式) |

例(PowerShellで `cargo tauri dev` の前に設定):
```powershell
$env:TRAIN_LAUNCHER_LOG_WEBHOOK_URL = "https://prod-00.region.logic.azure.com:443/workflows/..."
npm run dev
```

### ワークスペース構成

```
Cargo.toml         # Cargo workspace ルート
crates/
  core/            # train-launcher-core: プロファイル管理、MCバージョンマニフェスト/ライブラリ/アセットのダウンロード、起動コマンド構築
  auth/            # train-launcher-auth: MSA/XboxLive/Minecraft 認証チェーン、Discord OAuth2
  mods/            # train-launcher-mods: Modrinth/CurseForge からの Mod 解決・依存関係自動解決・インストール
  train-api/       # train-launcher-server-api: TRAiN 独自バックエンドAPIクライアント(トレイト+モック実装+HTTPクライアント。エンドポイント形式はTRAiN側 docs/LAUNCHER-API.md で確定済み)
apps/
  desktop/         # Tauri アプリ本体(上記 crate を呼び出す Tauri commands を定義)
frontend/          # React + Vite + TypeScript + Fluent UI React v9 (`@fluentui/react-components`) 製フロントエンド
```

### 補足

- MSA/Discord 認証フロー(`crates/auth`)、Minecraft本体の起動処理(`crates/core`、Fabric/Quilt/Forge/NeoForgeの自動導入込み)、Mod 依存解決・ダウンロード(`crates/mods`)は実装済みです。TRAiN 独自APIもエンドポイント形式・認証方式が確定済みで実装済みです(`TRAIN_LAUNCHER_API_BASE_URL` 参照)。ただし、サーバー管理者が `minecraft-mods manifest`(または `apply`)を一度もTRAiN Link経由で送っていないサーバーは設定未登録として扱われ、参加はできません
- Forge/NeoForge のインストーラjarにも、Minecraftの必要バージョンに基づいて自動選択・取得した Java を使用します。所属サーバーから再度起動しても、プロファイル個別の Java パス設定は保持されます
- 起動中はJavaの検索・取得状況と選択した実行ファイルを表示し、実際に使用したJavaのバージョン・アーキテクチャ・パスを各プロファイルの `train-launcher-process.log` の先頭に記録します
- Windows で `cargo build` 時に MSVC ヘッダ(`vcruntime.h` 等)が見つからないエラーが出る場合は、Visual Studio Installer で「C++ によるデスクトップ開発」ワークロードが正しくインストールされているか確認してください
- スクリーンショットのごみ箱送り削除には `trash` クレートを使用しています。crates.io上では "Unmaintained" 扱いですが、他に代替できる安定したクレートがないため採用しています。将来的にメンテナンス状況に問題が生じた場合は差し替えを検討してください

## リリース手順(メンテナー向け)

ランチャー自体の自動アップデート機能(`tauri-plugin-updater`)は GitHub Releases を配布元としています。新バージョンを配布するには以下の手順を行ってください。

1. **バージョン番号を更新する**: `apps/desktop/tauri.conf.json` の `version` と、`Cargo.toml` の `[workspace.package] version` を新しいバージョン(例: `0.2.0`)へ揃えて更新し、`main`(または開発ブランチ経由で)へマージする
2. **タグを作成してpushする**:
   ```powershell
   git tag v0.2.0
   git push origin v0.2.0
   ```
3. `.github/workflows/release.yml` が自動的にWindows/macOS(Intel・Apple Silicon)/Linux向けにビルド・署名を行い、**下書き(draft)状態のGitHub Release** を作成する(誤って未検証のビルドが配布されないよう、意図的に下書きにしている)
4. GitHubの「Releases」画面で成果物とリリースノートを確認し、問題なければ **「Publish release」を押して公開する**。公開して初めて `https://github.com/a13x-4793-3654/TRAiN-Launcher/releases/latest/download/latest.json` が更新され、既存ユーザーのランチャーがアップデートを検知できるようになる

### 事前準備(初回のみ・設定済み)

- アップデート成果物の署名用キーペアを生成済み(`npm run tauri -- signer generate`)。公開鍵は `apps/desktop/tauri.conf.json` の `plugins.updater.pubkey` に埋め込み済み
- 秘密鍵とパスワードは、このリポジトリの GitHub Actions Secrets (`TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) に設定済み。**秘密鍵はリポジトリのどこにもコミットしておらず、ローテーションする場合は鍵を再生成のうえSecretsと`pubkey`を両方更新する必要がある**
- 本番TRAiN APIのベースURLは、このリポジトリの GitHub Actions Variables (`TRAIN_LAUNCHER_API_BASE_URL`、Settings > Secrets and variables > Actions > Variables タブ)に設定済み。リリースビルド時にこの値が `crates/train-api/src/lib.rs` の `DEFAULT_API_BASE_URL` へ埋め込まれ、一般ユーザーが環境変数を何も設定しなくても実データに接続できるようになる(値自体は秘匿情報ではないが、ソースコードへ直接ハードコードせず変更可能にするため変数化している)。この変数を変更した場合、既存のリリース済みバイナリには反映されないため、変更後に新しいバージョンをリリースし直す必要がある
- MS/DiscordのクライアントIDも同様に GitHub Actions Variables (`TRAIN_LAUNCHER_MS_CLIENT_ID` / `TRAIN_LAUNCHER_DISCORD_CLIENT_ID`)に設定済み。リリースビルド時に `crates/auth/src/config.rs` の `DEFAULT_MS_CLIENT_ID` / `DEFAULT_DISCORD_CLIENT_ID` へ埋め込まれ、一般ユーザーが環境変数を何も設定しなくてもサインインできるようになる。いずれも公開クライアント向けのクライアントIDであり秘匿情報ではないためVariablesを使っている。**Discordのclient_secretはビルドに埋め込んでいない**(デスクトップアプリへ埋め込んでも実質的に秘匿できないため。本プロジェクトのDiscordアプリはclient_secret無しで動作することを確認済み)
- 「ログを送信」機能のWebhook URLは、このリポジトリの GitHub Actions **Secrets**(`TRAIN_LAUNCHER_LOG_WEBHOOK_URL`、Settings > Secrets and variables > Actions > **Secrets** タブ。知られるとPower Automateフローへ任意のデータを送信できてしまうため、クライアントIDとは異なりVariablesではなくSecretsを使う)に設定する。リリースビルド時にこの値が `apps/desktop/src/error_report.rs` の `DEFAULT_LOG_WEBHOOK_URL` へ埋め込まれ、一般ユーザーが環境変数を何も設定しなくても「ログを送信」が使えるようになる。Production版・Dogfood版の両方のビルドワークフローが同じSecretを参照するため、既定では両チャンネルのエラーが同じWebhookへ届く(JSONペイロードの `channel` フィールドで送信元を区別できる)。この値を変更した場合、既存のリリース済みバイナリには反映されないため、変更後に新しいバージョンをリリースし直す必要がある

## Dogfood版とProduction版(リリースチャンネル)

TRAiN Launcherは **Production版**(TRAiN本体から配布する正式版)と **Dogfood版**(GitHubから直接ダウンロードできる先行検証版)の、2つの独立したリリースチャンネルを持ちます。両者は同一ソース・同一バージョン番号から、異なる製品設定でビルドされた**別々のアプリケーション**として共存でき、同じPCに両方インストールすることも可能です。

| | Production版 | Dogfood版 |
| --- | --- | --- |
| 製品名/ウィンドウタイトル | `TRAiN Launcher` | `TRAiN Launcher (Dogfood)` |
| アプリID(`identifier`) | `com.train.launcher` | `com.train.launcher.dogfood` |
| アイコン | 通常アイコン | 左下に「DF」の帯バッジ付きアイコン(タスクバーで一目で区別できる) |
| 配布経路 | TRAiN本体(TRAiN Link等)経由、または GitHub Releases の公開(non-prerelease)リリース | GitHub Releases から直接ダウンロード(常にprereleaseとして公開される `dogfood-latest` タグの成果物) |
| Gitタグ | `v*` (例: `v0.2.0`) | `df-v*` (例: `df-v0.2.0`) |
| ビルドワークフロー | `.github/workflows/release.yml` | `.github/workflows/release-dogfood.yml` |
| リリース種別 | 下書き(draft)として作成、手動でPublishするまで非公開・アップデーターからも非参照 | `prerelease: true` で即座に自動公開(手動Publish不要) |
| GitHub Release / タグ名 | トリガーとなったタグと同名(例: `v0.2.0`) | 常に固定タグ `dogfood-latest`(新しいDogfoodビルドをpushするたびに前回の `dogfood-latest` リリース・タグを削除して上書き。実際にトリガーとなった `df-v*` タグ名はリリースタイトルに残る) |
| アップデーター確認先 | `releases/latest/download/latest.json`(GitHubの「最新の公開リリース」エイリアス。prereleaseは対象外) | `releases/download/dogfood-latest/latest.json`(固定タグを直接指すため、prereleaseでも検知できる) |
| ビルド時の `TRAIN_LAUNCHER_CHANNEL` | `production` | `dogfood` (`get_launch_channel` コマンド、および「ログを送信」機能のJSONペイロードの `channel` フィールドから確認可能。ローカル開発ビルドでは未設定のため `development` になる) |

バージョン番号(`tauri.conf.json`の`version`・`Cargo.toml`の`workspace.package.version`)自体はProduction版・Dogfood版で共通です。タグのプレフィックス(`v*` / `df-v*`)だけがチャンネルを決定します。

### 想定している運用フロー(段階的リリース)

1. 新バージョンの変更をマージしたら、まず **Dogfoodタグ** (`df-v0.2.0`) をpushし、Dogfood版を先行公開する
   ```powershell
   git tag df-v0.2.0
   git push origin df-v0.2.0
   ```
   `release-dogfood.yml` がビルド・署名を行い、`dogfood-latest` へ即座に自動公開する。既存のDogfoodユーザーは次回起動時(または手動確認時)にアップデート通知を受け取る。Production版ユーザーには一切通知されない
2. Dogfood版で問題がないことを確認できたら、**同じ内容をProductionとして公開**するため、通常どおり **Production用タグ** (`v0.2.0`) をpushする(既存の「リリース手順」の手順1〜4を参照)
   ```powershell
   git tag v0.2.0
   git push origin v0.2.0
   ```
   Production版ユーザーにのみ、新バージョンのアップデート通知が届くようになる
3. もしDogfood検証で問題が見つかった場合は、修正をマージしたうえで新しいDogfoodタグ(例: `df-v0.2.1`)を再度pushして検証し直す。Production版へは、問題のあったバージョンのタグをpushしない限り何も変化しない

### 事前準備(Dogfood固有、初回のみ・設定済み)

- Dogfood版は、Production版と同じ本番TRAiN API・MS/DiscordクライアントID・署名鍵(Secrets/Variables)を共用する(配布チャンネルが異なるだけで、接続先バックエンドは同じアプリのため)。Dogfood固有のSecrets/Variablesを追加で用意する必要はない
- Dogfood用アイコン一式は `apps/desktop/icons-dogfood/` に、Dogfood用のTauri設定上書きファイルは `apps/desktop/tauri.dogfood.conf.json` にそれぞれ配置済み。アイコンや製品名を変更したい場合はこれらを編集する

## ステータス

現在、初期スキャフォールディング段階です。仕様は今後変更される可能性があります。

## ライセンス

未定
