# ai-cu

<img src="assets/icon/ai-cu.svg" width="96" alt="ai-cu のアイコン">

**AI がコンピュータ (Windows のデスクトップ) を操作するための CLI。**

[![CI](https://github.com/alphabet-h/ai-cu/actions/workflows/ci.yml/badge.svg)](https://github.com/alphabet-h/ai-cu/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: Windows](https://img.shields.io/badge/platform-Windows-0078D6)

クリック、ドラッグ、キー入力、スクロール、待機、スクリーンショットといった一連の操作を JSON に書いて渡すと、その順に実行する。
Codex の computer use のような「スクリーンショットを見て次の操作を決めるループ」は、呼び出し側の AI (Claude Code など) が担当する。
このツールが担当するのは、そのループの「手」(操作の実行) と「目」(画面の取得) だけ。

本物のマウスとキーボードを動かすので、既定ではすべての実入力と撮影を拒否する。人間が設定ファイルで許可した範囲でだけ動く ([安全機能](#安全機能))。

[導入](#導入) · [はじめかた](#はじめかた) · [使い方](#使い方) · [MCP](#mcp-サーバーモード) · [操作列 JSON](#操作列-json) · [設定ファイル](#設定ファイル) · [終了コード](#終了コード) · [安全機能](#安全機能)

> **English summary.** ai-cu is a Windows CLI and MCP server that lets an AI agent operate the desktop:
> click, double-click, drag, move, scroll, type, press keys, wait, and take screenshots, either one step at a time
> or as a JSON action list. The agent decides what to do by looking at screenshots; ai-cu only acts ("hands")
> and observes ("eyes"). Real input and capture are denied by default. A human-owned config file declares what the
> AI may touch (actions, processes, window classes, screen regions, keys); deny always wins, and layers added by the
> caller can only narrow it. The documentation is in Japanese.

## 注意

> [!WARNING]
> - 本物のマウスとキーボードを動かす。AI に任せた操作で、誤った送信、データの消失、意図しないアプリの操作が起こりうる
> - 無保証 (MIT ライセンスの「AS IS」。[LICENSE](LICENSE) を参照)。自分の責任で使う。最初は、許可するアプリ (`allow.processes`) と画面の領域 (`allow.regions`) を狭くして試す
> - 人と AI の境界は、人が持つ設定ファイル。AI がシェルから設定ファイルを書き換えられる環境では、境界にならない ([安全機能](#安全機能) の「設定ファイルの守り」)
>
> 各安全機能の限界は [docs/reference/safety.md](docs/reference/safety.md)。

## 導入

Windows 10 / 11 (x64) で動く。管理者権限は要らない (管理者権限で動くウィンドウには入力を送らない)。

### ビルド済みの exe (Rust は要らない)

[Releases](https://github.com/alphabet-h/ai-cu/releases) から `ai-cu-v<版>-x86_64-pc-windows-msvc.zip` を落として展開し、中の `ai-cu.exe` を PATH の通ったフォルダに置く。

- **exe はコード署名していない。** 初めて起動するとき、Windows の SmartScreen の警告 (「Windows によって PC が保護されました」) が出ることがある。展開する前に zip のプロパティで「許可する」(ブロックの解除) に印を付けるか、PowerShell で `Unblock-File <zip>` を打つと出にくい
- スマート アプリ コントロールが「オン」の PC では、署名の無い exe は止められる。ブロックの解除では避けられず、手元でソースからビルドした exe も同じく署名が無いので止められる。使うにはスマート アプリ コントロールを「オフ」にする必要がある (設定からはオンに戻せない。「評価」のあいだは止められない)
- 配っている zip が、このリポジトリのそのタグから `release.yml` で (GitHub Actions で) ビルドされたことは、[GitHub CLI](https://cli.github.com/) で確かめられる。リリースに添えた `SHA256SUMS.txt` と `Get-FileHash <zip>` の値を比べることもできる

  ```sh
  gh attestation verify <zip> --repo alphabet-h/ai-cu --signer-workflow alphabet-h/ai-cu/.github/workflows/release.yml --source-ref refs/tags/v<版>
  ```

  v0.2.0 より後の版では、展開した `ai-cu.exe` も、`<zip>` の所にそのパスを書けば確かめられる。v0.2.0 までの exe には証明が無く、改ざんが無くても「見つからない」(HTTP 404) で失敗するので、zip で確かめる

- 新しい版にするときは、同じ場所の `ai-cu.exe` を置き換える。MCP に登録して常駐していると置き換えられないので、先にクライアントの側で MCP を切断する

### ソースからビルドする

Rust 1.95 以上 (stable、`x86_64-pc-windows-msvc`) と、Visual Studio の C++ ビルドツールが要る。

```sh
cargo install --git https://github.com/alphabet-h/ai-cu --locked
```

`~/.cargo/bin/ai-cu.exe` に入る。版を固定するなら `--tag v<版>` を足す。手元に clone したなら `cargo install --path . --locked`。

## はじめかた

1. 端末で `ai-cu` を引数なしで起動すると、TUI で設定ファイル (既定は `%APPDATA%\ai-cu\config.toml`) を作って編集できる
   - 新しく作った設定は、入力も撮影も無効で、端末とシェル、管理ツール、パスワード管理ソフトを deny に並べてある
   - 使うアプリを `allow.processes` に足し、`input_enabled` と `capture_enabled` を有効にする
   - 保存したら TUI を閉じる (開いている間は AI の画面を変える操作が終了コード 16 で断られる。D-147)
2. `ai-cu guide --setup` が、MCP の登録 (Claude Code、Codex) と、Claude Code の権限の文例を、この実行ファイルのパスと設定の場所から組んで出す
3. AI には、最初に `ai-cu guide` (MCP なら道具の `guide`) を読ませる

## 使い方

| コマンド | 何をするか |
|---|---|
| `ai-cu guide [--section NAME \| --full \| --setup]` | AI 向けの手引き (既定は要点版、`--section` で 1 節、`--full` で全文) か、人間向けの導入の文例を出す |
| `ai-cu windows` | 許可されたアプリのウィンドウの一覧 (矩形、最大化か、元に戻したときの矩形、前面か、前面にできるクリック点) を出す |
| `ai-cu shot --out <PNG> [--region X,Y,W,H] [--window PROCESS]` | 画面の矩形か、対象のウィンドウを png に撮る (両方なら窓の中の矩形) |
| `ai-cu pixel [オプション] X,Y [X,Y ...]` | 画面の点 (1〜64 個) の色を `#RRGGBB` で読む。撮影と同じ許可と守りを点ごとに掛け、1 点でも断れば何も返さない |
| `ai-cu find` / `tree` / `text` `--window PROCESS` | 許可されたウィンドウの要素 (UI Automation) を探す、木で見る、文字列を読む |
| `ai-cu validate <FILE\|->` | 操作列 JSON を検証する (装置に触れない) |
| `ai-cu run <FILE\|-> [--dry-run]` | 操作列 JSON を実行する。`--dry-run` は装置に触れず、検証と展開した手順だけを出す |
| `ai-cu schema` | 操作列 JSON の書式を JSON で出す |
| `ai-cu click X Y` など | 一手ずつの操作 (`click`、`double-click`、`drag`、`move`、`scroll`、`type`、`key`、`focus`、`close`、`resize`、`minimize`、`restore`、`clipboard`、`wait-for`)。`--shot` で操作の後に撮る |
| `ai-cu config show\|path\|validate` | 設定の層、場所、検証結果を出す (読み取り専用) |
| `ai-cu mcp [--log PATH]` | MCP サーバー (stdio) として待ち受ける ([MCP サーバーモード](#mcp-サーバーモード)) |
| `ai-cu` (引数なし) | 設定を編集する TUI (端末のときだけ)。`r` で操作列 JSON を選んで検証・実行できる |

AI からの典型的な使い方:

```sh
ai-cu windows                                      # 対象のウィンドウの矩形を知る
ai-cu shot --out shot.png --window PROCESS         # そのウィンドウだけを見る (窓の一部なら --region も一緒に)
ai-cu validate steps.json                          # 実行前に検証する
ai-cu run steps.json                               # 実行する (先頭の focus で対象を前面にしてから送る)
```

画面を見ながら 1 手ずつ進めるとき (押して、撮る):

```sh
ai-cu focus notepad.exe --shot a.png --window notepad.exe   # 前面にして、そのウィンドウを撮る
ai-cu tree --window notepad.exe                           # 何があるか分からなければ、先に要素の木を見る (行の @x,y は center)
ai-cu find --window notepad.exe --type button              # 押す要素の位置 (center) を UI Automation で取る
ai-cu click 640 360 --shot a.png --window notepad.exe       # クリックして撮る
ai-cu type "こんにちは" --shot a.png --window notepad.exe   # 文字を入れて撮る
ai-cu text --window notepad.exe --type document            # 入った文字列を読んで確かめる
```

- 標準出力には、結果を 1 つの JSON で出す。成功は `{"ok": true, ...}`、失敗は `{"ok": false, "error": {...}}`
- 失敗の `hint` は、終了コードごとの次の手。設定で断られたときの `error.fix` は人間向けの直し方で、AI はそれを人に伝え、設定を書き換えない
- 共通のオプション `--config=PATH` で、追加の設定ファイルを重ねる。追加の層は deny を足せるが、allow は広げられない
- 座標はすべて物理ピクセルのスクリーン座標 (スクリーンショットと同じ)。表示スケーリングの影響を受けない

全部のオプション、出力の形、エラーの理由と `detail`、版の文字列は [docs/reference/cli.md](docs/reference/cli.md)。

## MCP サーバーモード

`ai-cu mcp` は、標準入出力で待ち受ける MCP サーバー。Claude Code や Codex に登録すると、CLI と同じ操作を道具として呼べる。

```sh
claude mcp add ai-cu -- C:\Users\<名前>\.cargo\bin\ai-cu.exe mcp   # Claude Code (--scope project なら .mcp.json)
codex mcp add ai-cu -- C:\Users\<名前>\.cargo\bin\ai-cu.exe mcp    # Codex CLI (~/.codex/config.toml の [mcp_servers.ai-cu])
```

- 登録するのは、置いた `ai-cu.exe` の絶対パス (上の例は `cargo install` の置き場。ビルド済みの exe なら置いたフォルダ。`ai-cu guide --setup` が、その実行ファイルのパスを埋めた文例を出す)。`target/release` を直に登録すると、常駐の間 `cargo build --release` が失敗する
- 道具は 24 個: 読み取りの `guide`、`config`、`windows`、`shot`、`pixel`、`find`、`tree`、`text`、`wait_for`、`status`、一手ずつの操作、操作列の `run`
- 設定は CLI と同じ解決で、呼び出しごとに読み直す
- 撮った画像は結果に `image` (png、base64) として入り、既定で長辺を 1568 に縮める
- クライアントの取り消し (Claude Code の Esc) と標準入力の EOF で、実行を止める
- Claude Code の権限は、読み取りの道具を allow、実入力の道具を ask にするのを推奨する。毎回の人の承認は `mcp.require_approval` で求められる

対応する MCP の版、`status` の読み方、権限と auto モードの注意は [docs/reference/mcp.md](docs/reference/mcp.md)。

## 操作列 JSON

最上位は `{"version": 1, "actions": [...]}`。各操作は `"type"` で種類を表し、未知のフィールド、種類、版は拒否する (終了コード 3)。最上位に省略可の `target` (`{"process": "notepad.exe"}`) を書くと、入力の届く先をそのアプリの窓に限り、違う窓に届くなら送らずに 7 で断る (一手ずつは `--target`。詳しくは [操作列 JSON](docs/reference/actions.md#入力の届く先を限る-target))。最上位に省略可の `on_error` (`{"screenshot": {...}}`) を書くと、操作に入った後に失敗したとき 1 枚撮り、失敗の結果の `error_shot` に入れる (詳しくは [操作列 JSON](docs/reference/actions.md#失敗したとき撮る-1-枚-on_error))。最上位に省略可の `watch_responding` (`{"process": "notepad.exe"}`) を書くと、操作列の間にその窓が応答しなかった区間の始まりと長さを測り、結果の `watch_responding` に入れる (詳しくは [操作列 JSON](docs/reference/actions.md#窓が応答しなかった時間を測る-watch_responding))。

| type | 何をするか |
|---|---|
| `click` / `double_click` | 座標へ移動してクリック / ダブルクリックする (`modifiers` で Ctrl / Shift / Alt を押したまま。`click` は `hold_ms` で押してから離すまで保つ) |
| `drag` | 始点で押し、補間して移動し、終点で離す (`keys_before_release` で、離す直前に前面の窓へ `esc` などのキー 1 組を送る) |
| `move` | カーソルを動かす |
| `scroll` | ホイールを 1 ノッチずつ回す (縦か横)。`until` を書くと、要素が見えるまで回して止める (結果の `scrolled`。許可は `scroll` と撮影の両方) |
| `type` | 文字を 1 文字ずつ入れる (既定で文字の間を 20 ミリ秒空ける) |
| `key` | キーの組み合わせ (`ctrl+s` など) を送る (`repeat` で回数分、`interval_ms` の間を空けて続けて送る) |
| `key_down` / `key_up` | 修飾キーを含まない 1 キー (`enter` など) を押したままにし、間に別の打鍵 (`type` など) を送ってから離す。対と閉じ忘れ、押したままの間の `focus` や `click` は送る前に断る (3)。押したままの間のキーは押した窓のプロセスにだけ送り (違えば 7)、run の終わり・失敗・停止では必ず離す。許可は `key` と同じで、run の中だけ (D-189) |
| `key_repeat` | `key_down` で押したままのキーの押下だけを、離さずに `repeat` 回重ねて送る (アプリには押しっぱなしの自動の繰り返しに見える)。それぞれの押下の前に `interval_ms` 待つ。`key_down` と `key_up` の間にだけ書ける (違えば 3)。許可は `key` と同じ (D-256) |
| `wait` | 決まった時間だけ待つ |
| `screenshot` | 画面の矩形か対象のウィンドウを png に保存する |
| `focus` | 許可されたアプリのウィンドウを前面にする |
| `close` | 許可されたアプリのウィンドウに `WM_CLOSE` を置く (× ボタンと同じ) |
| `resize` | 許可されたアプリの窓の大きさを変える (中身か枠、物理か論理。左上と前面は変えない) |
| `minimize` | 許可されたアプリの窓を最小化する (前面でない窓なら前面は変えない。前面の窓なら人の最小化のボタンと同じく次の窓が前面になる) |
| `restore` | 最小化された許可の窓を戻す (前面は変えない。前面にするのは続く `focus`。端末か同じアプリが前面のときと、自分の `minimize` で前面が移っただけのときだけ) |
| `end_session` | 許可されたアプリにサインアウトの知らせを送り、保存して終わるかを確かめる (`cancel` なら、問い合わせた後に「終わらない」と伝える)。隠れた窓も含めて、名指しの窓と同じプロセスの窓すべてに届くので、一緒に閉じうる。操作列だけで、許可は `end_session`、`close`、撮影の 3 つが要る |
| `background_click` | 裏の窓を前面にしないまま、その中の点へ左の押下と離しのメッセージを 1 組置く (`hwnd` で名指す)。本物の入力ではないので効かないアプリがあり、効いたかは結果から分からない。普段は `click` を使う。操作列だけで、許可は `background_click` と `click` の 2 つが要る |
| `flash` | 許可されたアプリの窓の題名の帯とタスクバーのボタンを、決めた回数だけ点滅させる (点滅の間もアプリの動きやフォーカスの読みが崩れないかを確かめるため)。前面も入力も動かさず、点滅の終わりを待たずに次の操作へ進む。点滅したかは結果から分からない。操作列だけで、許可は `flash` の 1 つ |
| `clipboard` | クリップボードに文字を置く (Win+V の履歴とクラウドの同期から外す。元の中身は戻らない。貼るのは続く `key` の `ctrl+v`) |
| `wait_for` | ウィンドウ、要素、文字列が出る (消える) まで、または窓が前面になるまで待つ (待つ間の要素の名前の移り変わりの記録も) |
| `wait_stable` | 画面が落ち着くまで待つ |
| `wait_change` | 画面が変わるまで待つ |
| `find` | 要素の一覧を操作の間で読む (結果の `found`。何も送らない。許可は撮影と同じ) |

```json
{
  "version": 1,
  "actions": [
    { "type": "click", "x": 640, "y": 360 },
    { "type": "type", "text": "こんにちは\n" },
    { "type": "key", "keys": "ctrl+s" },
    { "type": "wait", "ms": 500 },
    { "type": "screenshot", "path": "after.png", "region": { "x": 0, "y": 0, "w": 1280, "h": 720 } }
  ]
}
```

各 type のフィールドと既定値、キーの名前、`run` と `--dry-run` の出力、文字入力の速さは [docs/reference/actions.md](docs/reference/actions.md)。

## 設定ファイル

TOML。allow と deny を、操作の種類、プロセス、ウィンドウクラス、画面領域、キーの 5 つの次元で宣言する。

```toml
version = 1

[general]
input_enabled = false    # マウスとキーの実入力を許すか (既定 false)
capture_enabled = false  # 画面撮影を許すか (既定 false)
password_input = false   # パスワード欄 (UIA の IsPassword) にフォーカスがあるときの type / key と、パスワード欄の上の右クリックとドロップを許すか (既定 false)

# allow のリストは、空ならその次元を制限しない。1 件でもあれば一致が必須。
[allow]
actions = ["click", "type", "key", "screenshot"]
processes = ["notepad.exe"]          # 大文字小文字と .exe の有無は無視
classes = []                         # ウィンドウクラス名 (大文字小文字は無視)
regions = ["0,0,1920,1080"]          # "x,y,w,h" (物理ピクセル)
keys = ["ctrl+s", "enter"]           # 別名と修飾キーの順序はそろえて比べる

# deny は allow より強い
[deny]
actions = []
processes = ["cmd.exe", "powershell.exe", "WindowsTerminal.exe"]
classes = []
regions = []
keys = ["ctrl+w"]

[limits]
max_actions = 1000        # 1 回の操作列の最大の操作数
max_duration_ms = 600000  # 1 回の実行の最大時間 (操作の前の予告の間は数えず、予告の後から数える)
max_text_len = 10000      # type と clipboard の最大の文字数

[stop]
sentinel_file = ""        # このファイルが存在したら停止する (絶対パス。空なら使わない)
mouse_threshold_px = 50   # 利用者がマウスをこれ以上動かしたら停止する

[capture]
full_screen = false       # 全画面 (region の省略、画面全体を覆う矩形) の撮影を許すか (既定 false)
min_idle_ms = 3000        # shot、pixel、focus、前面にある対象への close、resize、minimize、background_click、前面の窓が同じプロセスのときの end_session、前面によらず restore と clipboard の前に求める、人の最後の入力からの無操作 (ミリ秒。0 なら求めない)
save_dirs = []            # 撮影の保存先として許すフォルダ (絶対パス)。空なら制限なし。書いた層はすべてが許すときだけ通す

[mcp]
require_approval = []     # 呼ぶたびにクライアント (Claude Code) に人の承認を求めさせる MCP の道具の名前 (例 ["click", "type", "run"])

[indicator]
enabled = true            # 画面を変える操作の前に、画面の縁に青い枠と案内の札を出すか (既定 true)
lead_ms = 3000            # 枠を出してから最初の操作までの予告の間 (ミリ秒。0 なら待たない。上限 30000)
quiet_ms = 3000           # 動き始める直前に要る、人の入力の無い長さ (ミリ秒。0 なら求めない。上限 30000。capture.min_idle_ms より短くても実効はその長さ)
lead_max_ms = 10000       # 予告の間に静かになるのを待つ上限 (ミリ秒。上限 30000。lead_ms 未満なら lead_ms に寄せる)。それまでに静かにならなければ何も送らずに 10
sound = false             # 予告の間に入るときに通知音を 1 回鳴らすか (既定 false)

# TUI の配色。表示だけの設定で、許可には関わらない。既定 (auto) のときは、TUI は保存でこの節を書き出さない
# [tui]
# theme = "auto"          # auto | calm | calm-light | ansi | mono (auto は環境で選ぶ。calm は暗い背景用、calm-light は明るい背景用)
```

- 優先順位は、組み込みの拒否 > `deny` > `allow`。組み込みの拒否は設定では緩められない
- 人間の設定ファイルが基本の層。追加の層 (`AI_CU_CONFIG`、`--config=PATH`) は deny を足せるが、allow を広げられない
- `[indicator]` は知らせる側に合成する: `lead_ms` と `quiet_ms` は層の最大、`lead_max_ms` (人が触れていても待つ上限) は層の最小。書いていない層も既定値で加わるので、基本の層で `lead_max_ms` を既定 (10000) より延ばしても、追加の層を使う実行では既定に戻る
- 未知のキー、未知の版、解析できない値は、既定値に落とさず設定エラー (終了コード 5) にする
- 全画面の撮影は `capture.full_screen = true` のときだけ通す。撮影の保存先は `.png` に限り、`capture.save_dirs` で絞れる
- TUI の配色は `[tui] theme` で選ぶ。`auto` (既定) は、空でない環境変数 `NO_COLOR` があれば色なし (`mono`)、VT が使えない端末なら 16 色 (`ansi`)、それ以外は落ち着いた暗い背景用の `calm`。明るい背景なら `calm-light`。TUI の項目「テーマ」(節「表示」) でもその場で切り替えられる。`[tui]` を書いた設定は、この項目を知らない古い ai-cu が読めない

基本の層は `%APPDATA%\ai-cu\config.toml` で、無ければ何も許可しない。
解決した場所は `ai-cu config path`、各層の中身は `ai-cu config show` で確かめられる。
引数なしで起動する TUI (端末のときだけ) で、この設定を項目ごとに編集し、保存の前に許可を広げる変更を確かめられる。
画面の最下行に、いま使えるキーが常に出る (保存は `s`、元に戻すは `u`、ヘルプは `F1`、終了は主画面の `Esc`、入力欄の外ならどこでも `q`。未保存の変更があるときは、`s` と `u` を先頭に出す)。

判定の規則の全部、場所と層、TUI のキー操作は [docs/reference/config.md](docs/reference/config.md)。

## 終了コード

| コード | 名前 | 意味 |
|--------|------|------|
| 0 | - | 成功 |
| 1 | `internal` | 内部エラー |
| 2 | `usage` | 使い方の誤り (引数、端末なしでの引数なし起動) |
| 3 | `invalid_script` | 操作列の誤り (JSON、未知のフィールド、形、画面の外の座標、`resize` の論理の大きさを換算すると上限を超える、`clipboard` の文が空か 65536 文字を超えるか制御文字を含む) |
| 4 | `policy_denied` | 設定による拒否 (総スイッチ、allow / deny、組み込みの拒否、上限、保存先、パスワード欄) |
| 5 | `config` | 設定ファイルの誤り (構文、未知のキー、未知の版、指定したファイルが無い) |
| 6 | `stopped` | 緊急停止 (目印のファイル、最大実行時間、マウスの移動 (判定はカーソルの位置のずれだけで、人の操作と別のプログラムの入力を見分けない。D-243)、カーソルの動く範囲 (ClipCursor) への寄せ) |
| 7 | `foreground_guard` | フォアグラウンドガード (届く先のウィンドウが不許可、管理者権限、ウィンドウが無い、ai-cu を起動した側のウィンドウなど) |
| 8 | `os_error` | OS の呼び出しの失敗 (`SendInput`、撮影、保存、UI Automation の時間切れ、`resize` で DPI か窓の大きさを読めない、`clipboard` で別のアプリがクリップボードを開いたまま) |
| 9 | `forbidden_dev_env` | 開発シェル (`AI_CU_DEV_FORBID_REAL_INPUT`) での実入力と実画面の撮影の拒否 |
| 10 | `user_active` | 人が操作中なので、撮らなかった、前面にしなかった、閉じなかった、大きさを変えなかった、クリップボードに置かなかった、送らなかった |
| 11 | `focus_failed` | `focus` の対象を前面にできなかった |
| 12 | `window_not_found` | 対象のウィンドウが見つからない (許可の外と ai-cu を起動した側の窓は探さない)、最小化されている、画面の外、または撮影の `window` と一緒の `region` が窓に収まらない (`reason: region_outside_window`) |
| 13 | `element_not_found` | `text` の条件で、文字列を持つ要素が無い |
| 14 | `desktop_unavailable` | 画面のロック、スクリーンセーバー、UAC などの別の画面が前面にある |
| 15 | `wait_timeout` | `wait_for`、`wait_stable`、`wait_change` の条件が時間内に満たされなかった。または `until` つきの `scroll` が、要素の見えないまま止まった (途中まで回した後でもこのコード) |
| 16 | `input_busy` | 別の ai-cu が画面を変える操作の最中か、人が TUI を開いていて、30 秒待っても終わらなかった |

コードごとの理由、何を送ったか、次の手は [docs/reference/exit-codes.md](docs/reference/exit-codes.md)。

## 安全機能

- **既定で拒否 (fail-closed)**: 設定が無い、または `input_enabled` / `capture_enabled` が false なら、実入力と撮影を拒否する
- **設定の allow / deny**: 人間の設定が基本の層で、`--config` や環境変数は deny を足せるが allow を広げられない
- **事前検証 (`validate`)**: 操作列の形、ポリシー、上限、画面の範囲を、装置に触れずに確かめる
- **`--dry-run`**: 入力を送らず、検証の結果と、各操作がどの入力のバッチに展開されるかを出す
- **フォアグラウンドガード**: `SendInput` の各バッチの直前に、入力が届く先のウィンドウを取り直してポリシーに通す。`target` を書いた入力は、届く先がそのアプリの窓かも見る。管理者権限のウィンドウが前面の間は、どの窓へのマウスの入力も OS が捨てるので、マウスも送らない
- **起動した側の除外**: ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウには、設定にかかわらず送らない。窓の名指し (`focus`、`close`、`resize`、`minimize`、`restore`、`background_click`、`flash`、`find`、`shot --window` など) も、許可の外と起動した側の窓を探さず、`windows` に出る窓だけから選ぶ (`end_session` だけは、許可済みのプロセスの隠れた窓も名指せる)
- **緊急停止**: 目印のファイル、最大実行時間 (CLI の `wait-for --retry-for-ms` は 1 回分ごとに数えて待ち直す。D-248)、マウスの移動 (判定はカーソルの位置のずれだけで、人の操作と別のプログラムの入力を見分けない。D-243。待ちと `find` だけの実行は、ai-cu の枠が見えているときだけ)、カーソルの動く範囲 (ClipCursor) への寄せ (MCP では取り消しも) で止め、押したままのキーとボタンを離す
- **操作の前の枠と予告の間**: 画面を変える操作の前に、画面の縁に青い枠を出し、枠が出ていなければ予告の間を待つ。予告の間に人が触れても即座には止めず、人の入力が静かになる (`indicator.quiet_ms` と `capture.min_idle_ms` の長い方) まで待ってから動く。上限 (`indicator.lead_max_ms`) まで静かにならなければ、何も送らずに 10 (`lead_input`) で止める
- **入力の排他**: 画面を変える操作を含む実行は、別の ai-cu と交ざらないよう、入力の錠を取ってから動く。TUI は開いている間ずっと錠を持つので、その間の別の ai-cu の画面を変える操作は TUI の編集に届かず 16 になる (ai-cu の錠を見ない道具の打鍵は防げない)
- **入力の前の画面とキーの確認**: 画面のロックや、キーとボタンの押されたままを見つけたら、何も送らずに断る
- **パスワード欄への入力の拒否**: フォーカスがパスワードの要素にあれば、既定で `type` と `key` を断る。パスワード欄の上の右クリック (貼り付けのメニュー) と、パスワード欄へのドロップも、何も押さずに断る (左クリックは断らない)
- **組み込みの拒否**: `Win` を含む組み合わせ、`Alt+F4`、`Ctrl+Alt+` 系、`Ctrl+Shift+Esc`、`Ctrl+Esc`、`PrintScreen` (修飾キーにかかわらず) は送らない (修飾キーつきのクリックの Ctrl+Alt も)
- **撮影の制限**: 全画面の撮影は設定で許したときだけ。人が操作中なら `shot` は撮らず、`pixel` は色を読まない (`pixel` は撮影と同じ許可と守りを点ごとの 1x1 に掛ける)
- **機密のウィンドウを撮らない**: `deny` に当たるウィンドウが撮る矩形に見えていれば、撮らずに断る
- **保存先の制限**: 撮影の保存先は `.png` に限り、`capture.save_dirs` で保存のフォルダを絞れる
- **設定ファイルの守り**: 設定ファイルが人と AI の境界なので、AI に書き換えさせない
- **毎回の承認 (MCP)**: `mcp.require_approval` に書いた道具は、Claude Code が呼ぶたびに人の確認を出す
- **前面化の制限**: `focus` は `SetForegroundWindow` を 1 回呼ぶだけで、前面ロックの回避策は使わない
- **閉じる操作の制限**: `close` は題名を必須にして `WM_CLOSE` を 1 回置くだけで、強制終了はしない
- **終了の知らせの制限**: `end_session` は、`end_session`、`close`、撮影の 3 つの許可がそろい、人が前面で同じプロセスの窓を使っていないときだけ送る。シェルなどには設定にかかわらず送らず、強制終了はしない。設定のクラスの規則で断られる窓には送らないが、プロセスが終わればその窓も消える
- **裏の窓への押下の制限**: `background_click` は、`background_click` と `click` の 2 つの許可がそろい、点が画面領域の規則を通るときだけ、名指しの窓の中へ押下と離しのメッセージを 1 組置く。マウスは動かさず、覆っている別の窓には届かない。点の下が別のプロセスの子の窓なら断る
- **窓の点滅の制限**: `flash` は許可された窓だけを、10 回までの決めた回数、`FlashWindowEx` で点滅させる。入力は送らず、前面も変えず、応答しない窓には送らない。止めても残りの回数は続く (長くて約 20 秒)
- **大きさの変更の制限**: `resize` は `close` と同じ守り (許可、名指しの範囲、無効な窓、人の操作中、入力の排他、枠) を通し、大きさだけを変える。左上、前面、Z 順は変えず、最小化・最大化の窓は元に戻さずに断る (最小化は `restore` で戻せる)
- **最小化**: `minimize` は `resize` と同じ守りを通し、窓を最小化するだけ (入力は送らない)。前面でない窓では前面を変えず、応答しない窓には送らない
- **最小化から戻す**: `restore` は `minimize` と同じ守りを通し、最小化された窓を前面を変えずに戻すだけ (最大化のまま最小化された窓は最大化に戻り、OS が前面にもすることがある (同じアプリの別の窓が前面のときに確かめた))。端末か対象と同じアプリが前面のときだけ戻し (人が別のアプリを使っている間は 7 `front_elsewhere`。同じ操作列か MCP の前の呼び出しの自分の `minimize` で前面が移っただけなら断らない)、人が操作中なら前面によらず戻さない。前面にするのは続く `focus` (D-182、D-230)
- **クリップボードの上書き**: `clipboard` は `resize` と同じ許可 (`input_enabled` と `allow.actions`)、入力の排他、枠を通し、人が操作中なら前面によらず置かない。置く文には `type` と同じ文字数の上限とキーの規則 (改行は `enter`、タブは `tab`) を掛け、Win+V の履歴とクラウドの同期から外す印を付ける。置いた文は出力に出さない。元の中身は戻らず、置いた文は他のアプリから読める (秘密を置かない)
- **実行時ガード (開発用)**: 環境変数 `AI_CU_DEV_FORBID_REAL_INPUT` があると、入力、撮影、前面化、閉じる操作、大きさの変更、最小化と戻し、サインアウトの知らせ、裏の窓への押下、窓の点滅、クリップボードの書き込みの最下層が拒否する
- **DPI の確認**: Per-Monitor V2 の DPI 認識を宣言できなければ、座標を扱う `run`、`shot`、`pixel` を拒否する
- **後始末**: 停止や失敗のときも、押したかもしれないキーとボタンを離す
- **TUI からの実行**: CLI の `run` と同じ経路を通り、判定は保存済みの設定ファイルで行う
- **原子的な送信**: 修飾キーを含む組み合わせとクリック (修飾キーつきのクリックも) は、1 回の `SendInput` で送る。ただし `hold_ms` が 1 以上の `click` は、押下の束と離しの束の 2 回に分けて送る (間は押したまま。`drag` と同じく緊急停止と後始末が掛かる)

どの仕組みにも限界がある (読めないアプリでのパスワード欄の判定、撮影の判定の競合など)。
各項目の細部と限界は [docs/reference/safety.md](docs/reference/safety.md)。

## 名前の由来

<details>
<summary>cu と ai-cu の由来</summary>

`cu` は computer use の略。本当は `cu` だけにしたかったが、Linux に同じ名前のコマンド (`cu`、シリアル回線の接続) があるので、ぶつからないよう `ai-cu` にした。

偶然、「アイ・シー・ユー」(I see you、あなたを見ている) とも読める。ちょっと怖いが、画面を見て (`shot`) 手を出す (`run`) このツールをよく表している。ICU (集中治療室) にも少しかかる。常に見張っていて、いざとなれば止める (緊急停止とガード) という意味で、そう遠くない。

アイコンはこの「cu」の字を描いたもの。c はカーソルを強調する輪 (中にカーソル)、u はキーを押す指先 (下にキー) で、青は操作の前に画面の縁に出す枠の色 (小さい大きさでは、カーソルとキーを省いた字だけの版になる)。

</details>

## 開発者向け

- 参加のしかた (安全の約束、検査のコマンド、PR): [CONTRIBUTING.md](CONTRIBUTING.md)
- 脆弱性の報告: [SECURITY.md](SECURITY.md)
- 作業ルールと安全ルール (AI のエージェント向け): [CLAUDE.md](CLAUDE.md)
- 設計判断の記録: [docs/decisions.md](docs/decisions.md)
- 調べて分かった落とし穴 (Windows の入力、端末、設定のパス): [docs/design-notes.md](docs/design-notes.md)
- 構成、版の印、検証の手順、実機のテスト、手動確認、アイコンの作り直し: [docs/reference/development.md](docs/reference/development.md)

## ライセンス

MIT ([LICENSE](LICENSE))。不具合や要望は GitHub の Issues へ。守り (allow / deny、ガード、緊急停止など) を越えられる不具合は、公開の Issue ではなく [SECURITY.md](SECURITY.md) の非公開の報告へ。
