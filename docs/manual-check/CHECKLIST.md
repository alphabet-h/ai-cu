# ai-cu 手動確認チェックリスト

自動テスト (`cargo test`、フィクスチャ限定の `cargo test -- --ignored`) では確かめられないことを、本物の端末と本物のアプリで確かめる手順。
TUI の手順 (5、13、32、35 の TUI の部分) は人が自分の Windows Terminal (PowerShell) で行う。それ以外の CLI の手順は、末尾の節のとおり AI のセッションに任せられる。
各コマンドの後に `$LASTEXITCODE` で終了コードを確かめる。実施したら、末尾の「実施の記録」に日付と結果を足す。

```powershell
$cu  = "<repo>\target\release\ai-cu.exe"
$dir = "<repo>\docs\manual-check"
```

出力の例は 2026-10-08 のもの (利用者名は `<user>` に置き換えてある)。

---

## 0. 設定を絞る (最初に必ず行う)

`allow.processes` を絞らないまま手順 6 以降を行うと、メモ帳へ切り替え損ねたときに、文字と Enter が端末に入る。
端末でコマンドとして実行されうるので、必ず先に絞る。

- [ ] `%APPDATA%\ai-cu\config.toml` を `$dir\example-config.toml` の内容に近づける (TUI でも、エディタでもよい)
  - `input_enabled = true`、`capture_enabled = true`
  - `allow.processes` に `"notepad.exe"` (確認用の `"pw-probe.exe"` や、利用者がふだん使うアプリが入っていてもよい。端末と端末を内蔵するエディタは入れない。手順 2)
  - `deny.processes` に端末 (`WindowsTerminal.exe`、`powershell.exe`、`pwsh.exe`、`cmd.exe`、`OpenConsole.exe`)
  - 端末を内蔵するエディタ (`Zed.exe`、`Code.exe` など) も deny に足す。AI のセッションから走らせると、前面はそのエディタになる

## 1. 設定の場所

```powershell
& $cu config path; $LASTEXITCODE
```
- [ ] 終了コード `0`
- [ ] `"floor":{"kind":"default","path":"C:\\Users\\...\\AppData\\Roaming\\ai-cu\\config.toml"}`
- [ ] `"dev_mode":false` (true なら、環境変数 `AI_CU_DEV_FORBID_REAL_INPUT` が残っている)

出力の例
```
{"ok":true,"paths":{"cli_overlay":null,"dev_mode":false,"edit_target":"C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml","env_overlay":null,"floor":{"kind":"default","path":"C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml"}}}
0
```

## 2. 設定の中身

```powershell
& $cu config show; $LASTEXITCODE
```
- [ ] 終了コード `0`
- [ ] `layers[0].general` が `input_enabled: true`、`capture_enabled: true`
- [ ] `layers[0].allow.processes` に `notepad` がある (`.exe` を外し、小文字にして表示する)。確認用の `pw-probe` (手順 28) や、利用者がふだん使うアプリが入っていてもよい。ただし、端末 (`windowsterminal`、`cmd`、`powershell`、`pwsh`、`openconsole` など) と端末を内蔵するエディタ (`zed`、`code` など) が allow に無い (下の出力の例は 2026-10-08 のもので、allow は notepad だけ)
- [ ] `layers[0].deny.processes` に端末 (`windowsterminal`、`cmd`、`powershell`、`pwsh`、`openconsole`) と、端末を内蔵するエディタ (`zed`、`code` など。使っているもの) が並ぶ

出力の例
```
{"layers":[{"allow":{"actions":[],"classes":[],"keys":[],"processes":["notepad"],"regions":[]},"deny":{"actions":[],"classes":[],"keys":[],"processes":["windowsterminal","cmd","powershell","pwsh","openconsole"],"regions":[]},"general":{"capture_enabled":true,"input_enabled":true},"limits":{"max_actions":1000,"max_duration_ms":600000,"max_text_len":10000},"source":"C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml","stop":{"mouse_threshold_px":50,"sentinel_file":""}}],"ok":true,"paths":{"cli_overlay":null,"dev_mode":false,"edit_target":"C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml","env_overlay":null,"floor":{"kind":"default","path":"C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml"}}}
0
```

## 3. 検証 (装置に触れない)

```powershell
& $cu validate "$dir\sample.json"; $LASTEXITCODE
```
- [ ] 終了コード `0`、出力 `{"issues":[],"ok":true}`

## 4. ドライラン (装置に触れない)

```powershell
& $cu run "$dir\sample.json" --dry-run; $LASTEXITCODE
```
- [ ] 終了コード `0`
- [ ] `"dry_run":true`、`"plan"` に 8 つの操作 (`index` 0 から 7)、`"batches"` が 1 以上
- [ ] 何も入力されない

出力の例 (`plan` は長いので途中を省略。`type` は 1 文字ごとに 1 バッチで、間に 20 ms の `sleep` が入る)
```
{"batches":61,"dry_run":true,"issues":[],"ok":true,"plan":[{"index":0,"steps":[{"ms":5000,"step":"sleep"}]},{"index":1,"steps":[{"events":[{"down":true,"event":"unicode","unit":97},{"down":false,"event":"unicode","unit":97}],"step":"batch","target":{"kind":"keyboard"}},{"ms":20,"step":"sleep"},…]},…,{"index":7,"steps":[…]}]}
0
```

## 5. TUI

Windows Terminal で、引数なしで起動する。画面は 2 ペイン (左: 見出しでまとめた項目の一覧、右: 選んだ項目の説明と編集)。

```powershell
& $cu
```
- [ ] 題名が「ai-cu 設定 — C:\...\config.toml [基本の層: 既定の場所]」。2 行目に要約 (実入力、撮影、アプリ、領域、操作、拒否)。手順 0 の値が見える
- [ ] 左で `↑↓` を 1 回押すと 1 行だけ動く (Release を無視している)。右に選んだ項目の説明と現在の値が出る
- [ ] 「アプリ (プロセス)」で `Enter` → 右が一覧の編集になる。`a` → 開いているウィンドウの候補が出て、文字を打つと絞り込まれる。`Esc` で取りやめ、`←` で左に戻る
- [ ] 「画面撮影」で `Enter` → 値が切り替わり、題名に `[未保存]`、左の項目に `●`。`u` で元に戻る
- [ ] 「実入力 (マウスとキー)」で `Enter` → 無効になる (即時)。もう一度 `Enter` → 有効にする確認が出て、`y` で戻る
- [ ] `?` → ヘルプの枠が崩れずに出る (左右の枠線が全部の行でそろっている)。何かキーで閉じる
- [ ] 変更を残したまま `q` → 「未保存の変更がある」の確認。`Esc` で戻る。`Ctrl+C` も同じ確認に回り、もう一度 `Ctrl+C` で強制終了する
- [ ] 端末の幅を 80 桁未満にする → 1 ペインになり、戻すと 2 ペインに戻る
- [ ] 終了後、端末の表示が元に戻っている (カーソルや入力の表示が崩れていない)。設定ファイルは変わっていない (保存していないので)

開いた後にファイルが外で変わったときの保存 (D-213)。実際の設定ではなく、一時ファイルで行う。

```powershell
New-Item -ItemType Directory -Force "<repo>\target\manual-check" | Out-Null
$tmpcfg = "<repo>\target\manual-check\s5-conflict.toml"
"version = 1" | Set-Content -Encoding ascii $tmpcfg
& $cu --config=$tmpcfg
```
- [ ] TUI を開いたまま、エディタで `$tmpcfg` の末尾に `[deny]` と `keys = ["ctrl+w"]` の 2 行を足して保存する。TUI で「最大の操作数」を 500 に下げて `s` → 「保存の確認: ファイルが変わっている」が出て、変わる項目に拒否リストのキーが、⚠ に `ctrl+w` の削除が並ぶ
- [ ] `y` 以外のキー → 取りやめになり、エディタで開き直しても `ctrl+w` が残っている。TUI は未保存のまま
- [ ] もう一度 `s` → また確認が出る。`y` → 「保存した」になり、`$tmpcfg` に 500 が入り、`$tmpcfg.bak` にエディタで保存した中身 (`ctrl+w`) がある

端末でない起動は、TUI にせずに usage を出す。

```powershell
"" | & $cu; $LASTEXITCODE
```
- [ ] 終了コード `2`。標準エラーに `Usage:` が出る

出力の例
```
ai-cu: TUI を起動しない: 標準入力と標準出力の両方が端末のときだけ TUI を起動する (stdin=端末でない, stdout=端末)
Usage: ai-cu [OPTIONS] [COMMAND]
詳しくは `ai-cu --help`。
{"error":{"action_index":null,"code":"usage","exit_code":2,"message":"TUI を起動しない: 標準入力と標準出力の両方が端末のときだけ TUI を起動する (stdin=端末でない, stdout=端末)\nUsage: ai-cu [OPTIONS] [COMMAND]\n詳しくは `ai-cu --help`。"},"ok":false}
2
```

## 6. フォアグラウンドガード (端末が前面のまま)

メモ帳には切り替えずに実行する。キーの送り先 (前面) が端末なので、拒否されるはず。

```powershell
& $cu run "$dir\sample.json"; $LASTEXITCODE
```
- [ ] 5 秒の待ちの後、終了コード `7`
- [ ] `"code":"foreground_guard"`。メッセージに、前面のプロセス (`WindowsTerminal.exe` など) と断った理由が出る。判定は、自分の端末 (D-045)、起動した側 (D-055)、設定 (`deny.processes` か `allow.processes`) の順なので、端末が起動した側の連鎖に入っていれば「は ai-cu を起動した側のウィンドウなので送らない」になる見込み (推定。下の「ホストの連鎖の目視」のとおり連鎖に入らない環境では設定の理由になる。実施したら実測で直す)
- [ ] 端末に文字が 1 つも入っていない
- [ ] 最上位に `"executed":1` (先頭の `wait` は済んだ) と `"partial":false` が出る (D-065)
- [ ] `error.detail.window` に前面のウィンドウの `process`、`class`、`pid`、`hwnd` が出て、題名 (`title`) は無い
- [ ] `hint` が `actions[0] は実行済み (executed=1)。操作ごと打ち直さない。` で始まり、`以下は失敗した actions[1] について: ` の後に、上で出た理由に応じた元の 7 の次の手が続く (起動した側なら「何も送っていない。届く先が ai-cu を起動した側…」、設定の理由ならキーのガードの次の手)

出力の例 (2026-10-15 に D-065 の形へ書き換えた。端末が起動した側の連鎖に入っている場合の推定で、`pid`、`hwnd`、`elapsed_ms` の値も推定。実施したら実測で置き換える)
```
ai-cu: [foreground_guard] actions[1]: 前面のウィンドウ (process="WindowsTerminal.exe", class="CASCADIA_HOSTING_WINDOW_CLASS", pid=92104) は ai-cu を起動した側のウィンドウなので送らない
{"elapsed_ms":5012,"error":{"action_index":1,"code":"foreground_guard","detail":{"window":{"class":"CASCADIA_HOSTING_WINDOW_CLASS","hwnd":132456,"pid":92104,"process":"WindowsTerminal.exe"}},"exit_code":7,"hint":"actions[0] は実行済み (executed=1)。操作ごと打ち直さない。残りは、以下の hint に従い、ai-cu windows や ai-cu shot で状態を見直してから送る。以下は失敗した actions[1] について: 何も送っていない。届く先が ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウなので、設定にかかわらず送らない。先に focus で対象のアプリを前面にしてから送る","message":"前面のウィンドウ (process=\"WindowsTerminal.exe\", class=\"CASCADIA_HOSTING_WINDOW_CLASS\", pid=92104) は ai-cu を起動した側のウィンドウなので送らない"},"executed":1,"focused":[],"ok":false,"partial":false,"screenshots":[]}
7
```

## 7. 本番: メモ帳への入力

1. メモ帳を開いて、空のタブを用意する
2. 端末に戻って次を実行し、5 秒以内に **Alt+Tab (キーボードで)** メモ帳へ切り替える。マウスには触れない (触れると手順 8 の緊急停止が働く)
   - 画面の縁に青い枠が出てから約 3 秒は予告の間 (D-093)。その間に Alt+Tab を押しても止まらず、人の入力が 3 秒 (`indicator.quiet_ms` と `capture.min_idle_ms` の長い方) 途切れるまで動き始めが延びる (D-184)。枠が出てから 10 秒 (`indicator.lead_max_ms`) まで触れ続けると、何も送らずに終了コード 10 (`reason: lead_input`) で止まる。枠が出て 3 秒ほど待ってから、続く 5 秒の待ちの間に Alt+Tab で切り替えるのが基本 (手順 8 も同じ)

```powershell
& $cu run "$dir\sample.json"; $LASTEXITCODE
```
- [ ] 終了コード `0`、`"ok":true`、`"executed":8`
- [ ] メモ帳に、次の内容が入る (1 文字でも欠けたり入れ替わったりしたら、そのまま記録する)

```
ai-cu の動作確認です。
Hello, notepad! 日本語と絵文字 😀 も入ります。
(3 行目) 
おわり
```

- [ ] 終わった後、Ctrl や Shift が押しっぱなしになっていない (普通に文字を打てる)

出力の例 (`elapsed_ms` は 5 秒の待ちに、文字ごとの 20 ms の間隔とキーの後の 50 ms が加わった値。予告の間は含めない。D-093)
```
{"elapsed_ms":6778,"executed":8,"ok":true,"screenshots":[]}
0
```

## 8. 緊急停止 (マウスを動かす)

1. 端末で次を実行し、5 秒以内に Alt+Tab でメモ帳へ切り替える (予告の間の扱いは手順 7 と同じ。予告の間に押しても止まらず、静かになるまで動き始めが延びる)
2. 「緊急停止の確認 1」が入ったら、マウスを大きく動かす

```powershell
& $cu run "$dir\sample-estop.json"; $LASTEXITCODE
```
- [ ] 終了コード `6`、`"code":"stopped"`、メッセージに「マウスが予定の位置から」
- [ ] 「ここまで来たら停止できていない」が入っていない
- [ ] キーが押しっぱなしになっていない
- [ ] 最上位の `executed` が `action_index` と等しい (下の例では、待ちの途中で止まって 2)。`partial` は、待ちの途中で止まれば false、`type` の途中で止まれば true (D-065)
- [ ] `error.detail` に `cursor` (読んだカーソル)、`from`、`expected` (この操作列はマウスを動かさないので、実行の初めのカーソルの位置で同じ値)、`distance_px` (メッセージの px と同じ値) が出る
- [ ] `hint` が `actions[0]〜actions[1] は実行済み (executed=2)。` で始まり、`以下は失敗した actions[2] について: ` の後に停止の次の手が続く

出力の例 (2026-10-15 に D-065 の形へ書き換えた。座標と `elapsed_ms` の値は推定。実施したら実測で置き換える)
```
ai-cu: [stopped] actions[2]: マウスが予定の位置から 100 px 動いた (人の操作か、別のプログラムの入力。ai-cu には見分けられない)
{"elapsed_ms":6120,"error":{"action_index":2,"code":"stopped","detail":{"cursor":{"x":1100,"y":800},"distance_px":100,"expected":{"x":1000,"y":800},"from":{"x":1000,"y":800}},"exit_code":6,"hint":"actions[0]〜actions[1] は実行済み (executed=2)。操作ごと打ち直さない。残りは、以下の hint に従い、ai-cu windows や ai-cu shot で状態を見直してから送る。以下は失敗した actions[2] について: 人間か停止の仕組みが実行を止めた (マウスの移動なら、別のプログラムの入力のこともある)。勝手に再実行せず、人間に確かめる","message":"マウスが予定の位置から 100 px 動いた (人の操作か、別のプログラムの入力。ai-cu には見分けられない)"},"executed":2,"focused":[],"ok":false,"partial":false,"screenshots":[]}
6
```

## 9. 緊急停止 (目印のファイル)

1. TUI か設定ファイルで、`stop.sentinel_file` に絶対パスを指定する (例 `C:\Users\<あなた>\ai-cu.STOP`)
2. そのファイルを作る

```powershell
New-Item -ItemType File "$env:USERPROFILE\ai-cu.STOP"
& $cu run "$dir\sample.json"; $LASTEXITCODE
```
- [ ] 終了コード `6`、メッセージに「停止の目印のファイルが現れた」。何も入力されない
- [ ] 枠は一瞬出てすぐ消える。予告の間 (D-093) で止まるので `error.action_index` は null で、`executed` のキーは無い (下の出力の例は D-093 より前のもので `action_index` が 0。枠が 3 秒以上前から出ていて予告を省いたときは、今も 0 になる)
- [ ] 後片付け: そのファイルを消す (消さないと、以後の実行がすべて止まる)

出力の例
```
{"error":{"action_index":0,"code":"stopped","exit_code":6,"message":"停止の目印のファイルが現れた: C:\\Users\\<user>\\ai-cu.STOP"},"ok":false}
6
```

相対パスは拒否されることも確かめる (任意)。

- [ ] `sentinel_file = "stop.txt"` にすると、`& $cu config validate` が終了コード `5` で「絶対パスで書く」と出る

出力の例
```
ai-cu: [config] C:\Users\<user>\AppData\Roaming\ai-cu\config.toml: stop.sentinel_file は絶対パスで書く (環境変数の展開はしない): "stop.txt"
{"error":{"action_index":null,"code":"config","exit_code":5,"message":"C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml: stop.sentinel_file は絶対パスで書く (環境変数の展開はしない): \"stop.txt\""},"ok":false}
5
```

## 10. deny の確認

TUI で `deny.keys` に `enter` を足して保存する。

```powershell
& $cu validate "$dir\sample.json"; $LASTEXITCODE
```
- [ ] 終了コード `4`、`deny.keys` に当たった旨が出る (文字の改行と `key: enter` の両方)
- [ ] 後片付け: `deny.keys` から `enter` を消す。設定のコメントが保存の後も残り、`config.toml.bak` ができている

出力の例
```
ai-cu: [policy_denied] actions[1]: キー enter は deny.keys に当たる: C:\Users\<user>\AppData\Roaming\ai-cu\config.toml
ai-cu: [policy_denied] actions[6]: キー enter は deny.keys に当たる: C:\Users\<user>\AppData\Roaming\ai-cu\config.toml
{"error":{"action_index":1,"code":"policy_denied","exit_code":4,"message":"2 件の問題"},"issues":[{"action_index":1,"code":"policy_denied","message":"キー enter は deny.keys に当たる: C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml"},{"action_index":6,"code":"policy_denied","message":"キー enter は deny.keys に当たる: C:\\Users\\<user>\\AppData\\Roaming\\ai-cu\\config.toml"}],"ok":false}
4
```

## 11. 組み込みの拒否 (設定では緩められない)

```powershell
'{"version":1,"actions":[{"type":"key","keys":"alt+f4"}]}' | & $cu validate -; $LASTEXITCODE
```
- [ ] 終了コード `4`、「Alt+F4 は組み込みで拒否する」

出力の例
```
ai-cu: [policy_denied] actions[0]: alt+f4: Alt+F4 は組み込みで拒否する
{"error":{"action_index":0,"code":"policy_denied","exit_code":4,"message":"1 件の問題"},"issues":[{"action_index":0,"code":"policy_denied","message":"alt+f4: Alt+F4 は組み込みで拒否する"}],"ok":false}
4
```

## 12. 撮影

Enter の打鍵が「最後の入力」になるので、既定の `capture.min_idle_ms` (3000) を超えるよう 4 秒待ってから撮る (手順 14 で、待たないと 10 になることを確かめる)。

```powershell
Start-Sleep -Seconds 4; & $cu shot --out "$env:TEMP\ai-cu-shot.png" --region 0,0,800,600; $LASTEXITCODE
```
- [ ] 終了コード `0`、`"width":800`、`"height":600`、`"scale":1`
- [ ] 画像を自分で開いて、画面の左上 800x600 (物理ピクセル) が写っている
- [ ] 後片付け: 画像には画面の内容が写るので、確かめたら消す

出力の例
```
{"height":600,"ok":true,"path":"C:\\Users\\<USER>~1\\AppData\\Local\\Temp\\ai-cu-shot.png","scale":1,"width":800,"x":0,"y":0}
0
```

## 13. TUI からの実行 (r キー)

事前に手順 0 の設定 (メモ帳を許可し、端末を deny) を保存しておく。未保存の変更があると `r` は断られる。
`sample.json` のある場所で、Windows Terminal から引数なしで起動する。

```powershell
Set-Location $dir
& $cu
```
- [ ] 最下行のキーの案内に `r 実行` が出る。`?` か `F1` のヘルプに「操作列の実行」の行がある
- [ ] `r` → 右ペインが「操作列を実行」になり、`sample.json` と `sample-estop.json` が一覧に出る。文字を打つと絞り込まれる
- [ ] `↓` で `sample.json` を選んで Enter → 「実行の確認」の画面。操作数、判定に使う設定 (config.toml のパス)、停止の手段、最初の操作の注意が出る。枠が崩れていない
- [ ] 同じ画面の「操作の中身」に、`sample.json` の操作が `[0]` から順に 1 件ずつ出る。`type` は文字数だけで、文は出ない (D-213)
- [ ] 操作が入りきらない高さまで端末を縮める → 見出しが「操作の中身 ([0]〜[…] / … 件。↑↓ で送る):」になる。`↓` と `End` で後ろの操作が、`Home` で先頭が見え、どれを押しても取りやめにならない。注意と停止の手段の行と `y 実行` は出たまま。端末を元の大きさに戻す
- [ ] `Esc` で取りやめ、`r` → 入力欄に前回のパスが入っていて、一覧も全件出る。行 0 で Enter すると同じファイルを再検査する
- [ ] 確認の画面で `y` → 「実行まで 5 秒」のカウントダウン。`x` などのキーでは取り消されず、`Esc` で取りやめられる (メッセージの行に「取りやめた (何も送っていない)」)
- [ ] 確認の画面で 6 秒以上待ってから `y` → カウントダウンが 5 秒から数え始める (すぐに「実行しない: 自分の端末のウィンドウを特定できない」にならない)。`Esc` で取りやめる (D-148)

端末を前面にしたまま走らせる (自分の端末への送信の拒否)。

- [ ] `r` → `sample.json` → Enter → `y` → 何もしないで 5 秒待つ
- [ ] 「実行に失敗」の画面に `[foreground_guard] (終了コード 7)` と「ai-cu を動かしている端末なので送らない」が出て、末尾に `Enter / Esc 閉じる` が見える
- [ ] 端末に文字が 1 つも入っていない。`q` や `s` を押しても画面は閉じない (Enter か Esc で閉じる)

本番: メモ帳へ入力する。

1. メモ帳を開いて、空のタブを用意する
2. TUI で `r` → `sample.json` → Enter → `y` → カウントダウンの間に **Alt+Tab でメモ帳へ切り替える**。マウスには触れない

- [ ] 「実行した」の画面に `✓ 成功 (終了コード 0): 8 操作` が出る。メモ帳に手順 7 と同じ内容が入る
- [ ] 画面を閉じた後も TUI は開いたまま (設定の編集に戻れる)。`q` で終了し、端末の表示が崩れていない

緊急停止: `sample-estop.json` で同じ流れを行い、「緊急停止の確認 1」が入ったらマウスを大きく動かす。

- [ ] 「実行に失敗」の画面に `[stopped] (終了コード 6)` と「マウスが予定の位置から」が出る

未保存の変更があるとき。

- [ ] 何かの項目を変えて (題名に `[未保存]`)、`r` → メッセージの行に「未保存の変更があるので実行しない」と出て、一覧は開かない。`u` で戻すと `r` が使える

端末でない起動からは到達しない (手順 5 と同じ)。

```powershell
"r`ny`n" | & $cu; $LASTEXITCODE
```
- [ ] 終了コード `2`。TUI も実行も始まらない

## 14. 撮影の制限 (全画面の禁止と、操作中の拒否)

手順 0 の設定 (`[capture]` の節が無い = 既定の `full_screen = false`、`min_idle_ms = 3000`) のまま行う。

```powershell
& $cu shot --out "$env:TEMP\ai-cu-shot.png"; $LASTEXITCODE
```
- [ ] 終了コード `4`、`"code":"policy_denied"`、メッセージに `capture.full_screen = false`。画像はできない

Enter を押した直後 (1 秒以内) に撮る (`;` で続けて実行するので、Enter の打鍵が「最後の入力」になる)。

```powershell
& $cu shot --out "$env:TEMP\ai-cu-shot.png" --region 0,0,800,600; $LASTEXITCODE
```
- [ ] 終了コード `10`、`"code":"user_active"`、メッセージに「最後の入力から N ms」(N は 3000 未満) と `capture.min_idle_ms`。`hint` に「数秒待って」
- [ ] 同じコマンドを、Enter の後に手を離して 4 秒以上待ってから走らせる (`Start-Sleep 4; & $cu shot ...` の形) → 終了コード `0`。後片付けで画像を消す

TUI で確かめる。

- [ ] 左の一覧の末尾に「撮影の制限」の節があり、「全画面の撮影」が無効、「撮影前の無操作 (ms)」が 3000
- [ ] 「全画面の撮影」で `Enter` → 有効にする確認が出る。`y` → 題名に `[未保存]`。`s` → 保存の確認に「⚠ 全画面の撮影を有効にする」が並ぶ。`Esc` で取りやめ、`u` で戻す

## 15. focus 操作 (隠れたメモ帳を前面にする)

手順 0 の設定のまま。`sample-focus.json` (先頭に `focus`、続けて 1 行の入力) を使う。
メモ帳を開いて空のタブを用意し、ブラウザなど別のアプリを最大化してメモ帳を隠す。端末 (Windows Terminal) を前面に戻してから走らせる。マウスには触れない。
`focus` は `shot` と同じ無操作の判定 (既定 3 秒) を通るので、Enter の後は 4 秒待ってから走る形にする。

```powershell
& $cu run (Join-Path $dir sample-focus.json); $LASTEXITCODE
```
- [ ] Enter の直後に走るので、終了コード `10`、`"code":"user_active"`、メッセージに「前面にしない」。メモ帳は前面にならず、何も入らない

```powershell
Start-Sleep -Seconds 4; & $cu run (Join-Path $dir sample-focus.json); $LASTEXITCODE
```
- [ ] 終了コード `0`、`"executed":2`、`"focused"` にメモ帳の `process` と `title`。メモ帳が前面になり、「focus で前面にした」の 1 行が入る (端末が前面のままでも効く)。11 になったらそのまま記録する (Windows Terminal からの起動で前面にできるかは、この手順で初めて測る。D-050 の根拠は Zed の端末で測ったもの)

別のアプリを前面にした状態で走らせる (Enter の直後に Alt+Tab でブラウザへ切り替え、4 秒待つ)。

```powershell
Start-Sleep -Seconds 4; & $cu run (Join-Path $dir sample-focus.json); $LASTEXITCODE
```
- [ ] 終了コード `11`、`"code":"focus_failed"`、メッセージに「前面にできなかった」と `SetForegroundWindow=0`、前面のプロセス名 (ブラウザ)、「一番手前に見えていても」。`error.detail` の `foreground_hwnd` と `foreground_pid` がどちらも null でない数で、`Get-Process -Id <foreground_pid>` がブラウザの名前になる (D-259)。`hint` に「人間に対象を前面に出してもらう」。メモ帳に何も入らない。ブラウザは前面のまま (タスクバーのメモ帳のボタンが点滅していたら、それも記録する)

メモ帳を最小化して、端末を前面のまま走らせる。

```powershell
Start-Sleep -Seconds 4; & $cu run (Join-Path $dir sample-focus.json); $LASTEXITCODE
```
- [ ] 終了コード `11`、メッセージに「最小化されている」。メモ帳は最小化のまま (復元されない)

事前検査: `--dry-run` で `focus` が手順に出る。

```powershell
& $cu run (Join-Path $dir sample-focus.json) --dry-run; $LASTEXITCODE
```
- [ ] 終了コード `0`、手順に `"step":"focus"`。装置には触れない (メモ帳は動かない)

---

## 16. 一手ずつの操作 (サブコマンドと --shot)

手順 0 の設定のまま。メモ帳を開いて空のタブを用意し、端末を前面に戻しておく。`$r` は `windows` の `rect` を `X,Y,W,H` にしたもの。

```powershell
& $cu windows; $LASTEXITCODE
& $cu focus notepad.exe --shot "$env:TEMP\step.png" --region $r; $LASTEXITCODE
```
- [ ] 終了コード `0`、`"executed":3` (focus、待ち、撮影)、`focused` にメモ帳、`screenshots[0]` に png の情報。メモ帳が前面になり、png にメモ帳が写る (直後でも 10 にならない)

```powershell
& $cu type "一手ずつ" --shot "$env:TEMP\step.png" --region $r; $LASTEXITCODE
& $cu key enter --shot "$env:TEMP\step.png" --region $r --settle-ms 0; $LASTEXITCODE
```
- [ ] どちらも終了コード `0`。`executed` は type が `3` (既定の待ち 300 ms を挟む)、key が `2` (`--settle-ms 0` なので待ちが無い)。`focused` は空。メモ帳に「一手ずつ」と改行が入り、png にそれが写る

```powershell
& $cu click 10 10 --dry-run; $LASTEXITCODE
& $cu key enter --region 0,0,1,1; $LASTEXITCODE
```
- [ ] dry-run は終了コード `0`、`"dry_run":true`、`"plan"` に 1 操作。`--shot` の無い `--region` は使い方の誤り (終了コード `2`)

```powershell
& $cu key enter; $LASTEXITCODE
```
- [ ] 端末が前面のときは終了コード `7` (`foreground_guard`)。端末に改行が入らない (端末が deny に入っている前提)

## 17. 撮影の対象をウィンドウで指定 (--window) と縮尺 (--scale)

手順 0 の設定のまま。メモ帳を開いておく (前面でなくてよい)。

```powershell
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe; $LASTEXITCODE
```
- [ ] 終了コード `0`。`x` `y` `width` `height` が `windows` の `rect` と一致、`scale` が `1.0`、`window` にメモ帳の `process` と `title`。png にメモ帳だけが写る

対象と同じアプリのツールチップを隠れに数えない (D-142): 手順 0 の設定 (基本の層) のまま、設定ファイルを作らない。`move` と `wait` で実入力 (カーソルの移動) を送るので GO の後に行う。クリックはしない。
先にツールチップを持つボタン (例: タブの新規ボタン) の `center` を取る:

```powershell
& $cu find --window notepad.exe --type button; $LASTEXITCODE
```

操作列 `target/manual-check/s17-tip.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe"}, {"type": "move", "x": X, "y": Y}, {"type": "wait", "ms": 1000}, {"type": "screenshot", "path": "target/manual-check/s17-tip.png", "window": {"process": "notepad.exe"}}]}` (X Y はそのボタンの `center`。ツールチップが出るまでの時間は測っていないので、`wait` の 1000 は見込み):

```powershell
& $cu run target/manual-check/s17-tip.json; $LASTEXITCODE
```
- [ ] 終了コード `0` で、png にツールチップが写る (出なかったら `wait` を延ばして 1 回だけ打ち直す)。0 だけでは D-142 の例外が効いたことは確かめられない (所有の例外でも、間引きの点に掛からなくても 0 になる)。写り込みが無いこと (ツールチップ以外の窓が写らない) を見る確認で、ツールチップの縁や影の下に別の窓が写っていないかも見る
- [ ] 出力の `screenshots[0].window` の `title` がメモ帳の本体の題名で、`PopupHost` (ツールチップの窓) ではない。`screenshots[0]` の `width` と `height` がツールチップの小さな矩形ではなく、本体の矩形 (`windows` に出るメモ帳の `rect` の `w` と `h`) と合う (process だけの名指しでポップアップらしい窓を後に回す。D-143)
- [ ] 7 なら `error.detail.window` の `class` と `pid` (対象と同じか)、`see_through`、`point` と、覆う窓のスレッドが対象と同じか (分からなければ未確認) を記録する。覆う窓が端末なら `focus` が効いていない (D-142 とは無関係)。同じ pid で D-142 の判定 (同じ pid・同じスレッド・題名が無いかツールウィンドウ・透けない) に当たらない窓 (別のスレッド、題名がありツールウィンドウでない、透ける) なら、D-142 の覆る条件として記録する
- [ ] 基本の層の `allow.actions` に `move` か `wait` が無く 4 になったら、設定を変えずに記録して止める

```powershell
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe --scale 0.5; $LASTEXITCODE
```
- [ ] 終了コード `0`。`width` と `height` が半分 (四捨五入)、`scale` が `0.5`。png が縮んでいて文字は読める

```powershell
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe --window-title zzz; $LASTEXITCODE
```
- [ ] 題名が一致しなければ終了コード `12`、`"code":"window_not_found"`、メッセージに process と title。png は更新されない

`--window` と `--region` の併用 (D-178)。`windows` のメモ帳の `rect` を `x y w h` として、メモ帳の右端が画面の右端から 100 ピクセル以上離れた置き場で行う。1 つ目の region は窓の中 (`x+10,y+10,200,100`)、2 つ目は窓の右端をまたぐ (画面の内側。`x+w-50,y+10,100,100`):

```powershell
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe --region <x+10>,<y+10>,200,100; $LASTEXITCODE
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe --region <x+w-50>,<y+10>,100,100; $LASTEXITCODE
```
- [ ] 1 つ目: 終了コード `0`。`window` にメモ帳の `process` と `title`、`x` `y` `width` `height` が渡した region と一致。png にメモ帳の左上の一部だけが写る
- [ ] 2 つ目: 終了コード `12`、`"code":"window_not_found"`、`"reason":"region_outside_window"`。`error.detail.window.rect` がメモ帳の `rect`、`error.detail.region` が渡した region。png は更新されない

端末 (Windows Terminal か Zed) をメモ帳の上に重ねて、端末を前面のまま:

```powershell
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe; $LASTEXITCODE
```
- [ ] 終了コード `7`、`"code":"foreground_guard"`、メッセージに「隠れている」と端末のプロセス名。`hint` に「先に focus」。png は更新されない (端末の中身が写り込まない)

メモ帳を最小化してから (終わったら復元する):

```powershell
& $cu shot --out "$env:TEMP\win.png" --window notepad.exe; $LASTEXITCODE
```
- [ ] 終了コード `12`、メッセージに「最小化」。メモ帳は復元されない

端末を前面にして (メモ帳は復元済み):

```powershell
& $cu focus notepad.exe --shot "$env:TEMP\win.png" --window notepad.exe; $LASTEXITCODE
```
- [ ] 終了コード `0`、`"executed":3`、`focused` にメモ帳、`screenshots[0].window` にメモ帳。メモ帳が前面になり、png にメモ帳が写る

## 18. 要素を探す (find) と文字列を読む (text)

手順 0 の設定のまま。メモ帳を開いて何か (例「一手ずつ」と改行) を入れておく。前面でなくてよい。

```powershell
& $cu find --window notepad.exe --type button; $LASTEXITCODE
```
- [ ] 終了コード `0`。`window` にメモ帳、`elements` にボタン (名前は表示言語に依る。例「閉じる」「最大化」「ファイル」)。各要素に `rect` と `center` (物理ピクセル。`windows` の `rect` の中に収まる)、`enabled`、`offscreen`。`truncated` は false

```powershell
& $cu find --window notepad.exe --name "テキスト"; $LASTEXITCODE
& $cu text --window notepad.exe --type document; $LASTEXITCODE
```
- [ ] `find` は終了コード `0` で、本文の要素 (`type` が `document`) が出る
- [ ] `text` は終了コード `0`、`text` にメモ帳の本文 (改行は LF)、`element.type` が `document`

```powershell
& $cu text --window notepad.exe --type button --name "zzz"; $LASTEXITCODE
& $cu find --window notepad.exe --type bogus; $LASTEXITCODE
& $cu find --window chrome.exe; $LASTEXITCODE
```
- [ ] 一致する要素が無ければ終了コード `13`、`"code":"element_not_found"`
- [ ] 未知の種類は使い方の誤り (終了コード `2`、メッセージに使える種類の一覧)
- [ ] 許可されていないプロセスは終了コード `4` (`chrome.exe` が allow に無いとき)

端末をメモ帳の上に重ねたまま:
```powershell
& $cu find --window notepad.exe --type document; $LASTEXITCODE
```
- [ ] 隠れていても終了コード `0` で要素が出る (読むだけなので撮影の重なりの確認は無い)

automation_id、フォーカス、状態 (D-089)。(a) はメモ帳が前面でないまま (端末を重ねたまま) 打つ:
```powershell
& $cu find --window notepad.exe --limit 200; $LASTEXITCODE
& $cu find --window notepad.exe --focused; $LASTEXITCODE
```
- [ ] (a) 1 つ目は終了コード `0`。各要素に `focused` (bool) があり、少なくとも 1 要素に `toggle` / `selected` / `expanded` のどれかが出る (メモ帳のどの要素がどのパターンを持つかは未確認)。どの要素にも出なければ、実装置の状態の経路を確かめられていないので、出た JSON を記録して D-089 に追記し、この項目を未完として残す
- [ ] (a) 2 つ目は終了コード `0` で `elements` が空 (`ok: true`)。空でなければ出た要素を記録し、「ふつう前面の窓だけ」の文面を見直して D-089 に追記する
- [ ] (a) 1 つ目の読みの時間 (打ってから出力が返るまで) を記録する (D-176 で、結果の要素ごとに祖先の矩形を根までたどるようになった。前の版との比べは要らない)。目に見えて遅ければ記録して、D-176 の覆る条件 (RuntimeId で祖先の矩形を覚える案) へ進める
- [ ] (a) 1 つ目で、メモ帳の見えている要素に `clipped` が付かない (付いたら出た JSON を記録して D-176 に追記する)
- [ ] (a) 1 つ目で `automation_id` が空でない要素を 1 つ選び、`& $cu find --window notepad.exe --automation-id <その値>; $LASTEXITCODE` がその要素だけを返す。`--automation-id ""` は終了コード `2`

(b) はメモ帳を前面にしてから (前面化を含むので GO の範囲で行う。11 になったときの扱いは手順 23 のとおり):
```powershell
& $cu focus notepad.exe; $LASTEXITCODE
& $cu windows; $LASTEXITCODE
& $cu find --window notepad.exe --focused; $LASTEXITCODE
```
- [ ] `windows` でメモ帳の `foreground` が true。`find --focused` は終了コード `0` で、本文の要素 (`document`、`focused: true`) を 1 件返すかを見る (フォーカスを持つ要素がどれかは未確認。別の要素が返れば出た JSON を記録して D-089 に追記する。前面の窓で 0 件なら記録し、文面を見直して D-089 に追記する。空なら `note` の頭の文も記録する。D-253)

## 19. MCP サーバーモード (ai-cu mcp)

手順 0 の設定のまま。メモ帳を開いて何か (例「一手ずつ」と改行) を入れておく。2 つの経路がある。

**A. MCP の客として (Claude Code に登録する。人が行う)**: 別の作業用のプロジェクトで
`claude mcp add ai-cu -- <repo>\target\release\ai-cu.exe mcp --log <repo>\target\manual-check\mcp.log` を実行し (利用者の設定ファイルが変わるので人が行う。登録済みなら `claude mcp remove ai-cu` してから。`--log` は取り消しの受信を見るため。D-061)、
そのプロジェクトで Claude Code を起動して `/mcp` で ai-cu が接続済みと出ることを見る。そのセッションに次を頼む (GO をもらってから):
- [ ] `guide` → 手引きが返る。`section: "wait_for"` で 1 節だけが返る。`windows` → メモ帳が出て、端末 (Claude Code を動かしている WindowsTerminal.exe など) は出ない
- [ ] `focus` (notepad.exe、`shot` に window) → `focused` にメモ帳、画像が会話に出る (端末が前面でも隠れたメモ帳が前面になる = 孫プロセスからの SetForegroundWindow)
- [ ] `type`「MCP から」+ 改行 → `text` でその文字列が読める
- [ ] `run` に `wait` 20000 ミリ秒、`focus` (notepad.exe)、`type` の順で呼び、「Called ai-cu」が出てから 10 秒ほど後に Esc → `target/manual-check/mcp.log` に「tools/call run は取り消された」(時刻が Esc を押した頃)、メモ帳は前面にならず何も入らない。`focus` を待ちより前に置かない (メモ帳が前面になり、Esc が Claude Code に届かない)。早く押しすぎると、送る前の段階 (権限の判定と推定) ごと取りやめになり、ログに 1 行も出ない
- [ ] 端末 (Claude Code の端末) が前面のまま `key` → 7 (`hint` が「起動した側」)
- [ ] Claude Code を終了して `tasklist /FI "IMAGENAME eq ai-cu.exe"` に残っていない (数秒以内)
- [ ] 補助プロセス (D-057): サーバーの起動の後に人が端末で何か打ってから (頼みごとを打てば足りる。サーバーが前面化の権利を失う)、端末が前面のまま `focus` (notepad.exe) → 成功して `focused` にメモ帳、その `helper` が true (補助を通った。直接で足りたなら false)。窓が一瞬出ないこと、`tasklist` に `ai-cu.exe` の補助が残らないことも見る。失敗なら 11 の `error.detail` の `helper`、`helper_result`、`helper_error` を記録する
- [ ] 補助が抜け道にならない: 人が Chrome などを前面にしてから `focus` → 11 (`refused_other_app`、`detail.helper` が false)、前面は Chrome のまま
- [ ] 補助の直接起動にも判定が掛かる (D-138。GO の後、AI のセッションから release のパスで打つ): allow の外の窓の hwnd (`windows` の出力か、7 の `error.detail.window.hwnd`) を `target/release/ai-cu.exe __focus-helper <hwnd>` に渡す → 終了コード 4、標準エラーに「前面にしない」の固定の文 (窓の名前は出ない)、前面は変わらない。allow の窓 (メモ帳) の hwnd なら 0 で前面になる
- [ ] Esc の取り消しは、マウスに触らずキーボードだけで押す (マウスを動かすと先に停止 (6) が効く)
- [ ] close (D-062): 人がメモ帳で Ctrl+Shift+N を押して新しい**ウィンドウ** (タブではない) を開き、何も入れずに置く (この PC の題名は「タイトルなし - メモ帳」。入力すると 1 行目が題名になる。他に同じ題名のウィンドウが無いこと)。端末が前面のまま `close` (notepad.exe、title「タイトルなし」) → `closed[0].gone` が true、そのウィンドウだけが消え、元のメモ帳は残る。前面は端末のまま、文字は何も入らない。`title` を省くと道具の引数の誤りで、何も閉じない
- [ ] close の保存の確認: 同じように新しいウィンドウを開いて「消してよい」と打ち、端末に戻って `close` (title「消してよい」。題名は 1 行目になる) → `gone` が false (保存の確認は Zed などの後ろで出て、前面は変わらない)。確認は人が「キャンセル」で閉じ、そのウィンドウは人が片付ける (AI は確認のボタンを押さない)
- [ ] close の前の呼び出しの持ち越し (D-186): 人がメモ帳で Ctrl+Shift+N を押して新しいウィンドウを開き、何も入れずに置く (題名は「タイトルなし - メモ帳」)。`focus` (notepad.exe、title「タイトルなし」) で前面にし、`key` (`end`。文字は入らない) を呼び、その直後 (3 秒待たずに) 別の呼び出しで `close` (title「タイトルなし」) → 10 にならず `closed[0].gone` が true。比べ: もう一度新しいウィンドウを開いて `focus` と `key` (`end`) を呼んだ後、人がマウスを少し動かしてから 3 秒の内に `close` → 10 (`user_active`)、何も閉じない。3 秒以上手を離してから `close` を打ち直して片付ける

**B. プロトコルの確認 (AI のセッションから、release のパスを引数に渡す)**: 読み取りの流れは GO 無しでよい。
hook は python の客の引数にある ai-cu のパスを起動として見るので、`$cu` のような変数ではなく release のパスを文字どおり書く
(変数だと起動先が分からないとして止まる。debug のパスは opt-in しても止まる)。Bash ツールから送るときはパスをスラッシュ区切りで書く
(`\\` を含む文字列は照合に合わず止まる)。
```powershell
python <repo>\docs\manual-check\mcp_client.py <repo>\target\release\ai-cu.exe mcp -- <repo>\docs\manual-check\mcp-requests.jsonl --save-images <repo>\target\manual-check --save-replies <repo>\target\manual-check\replies
```
表示は応答を切ることがあり、切った行の末尾には `…(全 N 字のうち L 字)` が付く。
切らない全文は、その回の下位フォルダ (出力の最初の `replies:` の行のパス) の reply-<id>.json で読める (id 2 なら reply-2.json)。
その回のフォルダにファイルが無い id は、応答が届かなかった。
- [ ] 標準エラーの最初の行に `host: [...]` (python.exe、シェル、端末が並ぶ)
- [ ] id 1 (`server/discover`): `supportedVersions` が `["2026-07-28"]`、`resultType` が `complete`、`ttlMs` と `cacheScope` がある
- [ ] id 2 (`tools/list`): 要約の行 (`--- tools: N 個 / readOnlyHint: …`) の N が `src/config.rs` の `MCP_TOOL_NAMES` の `[&str; N]` と同じ (`grep -n "MCP_TOOL_NAMES: " src/config.rs`)、readOnlyHint に `pixel` が入る (道具の数はここに写さない)。この流れでは `pixel` を呼ばない (固定の要求にはメモ帳の座標を書けず、撮って読んでよいのはメモ帳の矩形の中だけのため)。MCP で点の色を読む確かめは手順 34 の (a) で行う (D-146)
- [ ] id 3 (`config`): 基本の層 (`paths.floor.kind`) が `default` で `input_enabled` が true。id 4 (`windows`): メモ帳が出て端末は出ない (`other_windows` に数えられる)
- [ ] id 5、6 (`find`、`text`): 本文の要素と文字列。id 7 (`shot`): `isError` が false で `image` が 1 つ (保存した png にメモ帳だけが写る。隠れていれば 7)
- [ ] id 8 (`click` の dry_run): `dry_run` true、`plan` がある。id 9 (`alt+f4`): `isError` true で `exit_code` 4。id 10 (`ping`): `{}`
- [ ] `server exit=0`

実入力の流れ (GO の後。メモ帳を開き、端末が前面のままでよい):
```powershell
python <repo>\docs\manual-check\mcp_client.py <repo>\target\release\ai-cu.exe mcp -- <repo>\docs\manual-check\mcp-requests-input.jsonl --timeout 30
```
- [ ] id 2 (`focus` + shot): `focused` にメモ帳、`screenshots` に 1 枚。id 4 (`type`): `executed` 3、id 5 (`text`): 本文に「MCP から」
- [ ] id 6 (`run` の 8 秒の `wait` の後に `key`): 待ちの間に人がマウスを大きく動かす → `exit_code` 6 (`stopped`)。直後の id 7 (`key`): 人がまだ動いていれば 10 (cooldown)、3 秒静止していれば 0
- [ ] `server exit=0`。メモ帳の「MCP から」は ctrl+z か手で消す

debug ビルド (`target/debug/ai-cu.exe mcp`) では、実入力の道具が `exit_code` 9 (`debug ビルド`) になり、読み取りと dry_run は通る。

ホストの連鎖の目視 (win32 レビューの中-2): 標準エラーの `host: [...]` に、ai-cu を動かしている端末 (WindowsTerminal.exe、Zed.exe など) が入っているかを見る。
既定の端末が Windows Terminal の環境で cmd.exe をスタートから起動した場合 (WT が COM のハンドオフで起動され、親が svchost になる) と、WSL から起動した場合は、端末が連鎖に入らない。そのときは設定の `deny.processes` の端末が最後の守りになる (`windows` の `foreground.allowed` が false になることで確かめる)。

## 20. ロック中の run と close (D-066、D-067)

前提: `AI_CU_MANUAL_CHECK=1` のセッションで、利用者の GO を受けてから、release の `target/release/ai-cu.exe` で行う
(opt-in の無いセッションでは、ガード hook が止める)。入力デスクトップの判定は実行の最初に掛かるので、操作列の先頭の `wait` では遅らせられない。
ロックの後に起動するため、AI は Bash ツールの `run_in_background` で、**コマンド文字列そのものに** 各起動を直接書く
(ガード hook が各起動を release の起動として照合できるように。中身の見えないスクリプトから起動しない。process は位置引数):

```
sleep 60; target/release/ai-cu.exe run target/manual-check/lock_click.json > target/manual-check/lock_run.json; echo $? > target/manual-check/lock_run.code; target/release/ai-cu.exe close notepad.exe --title タイトルなし > target/manual-check/lock_close.json; echo $? > target/manual-check/lock_close.code
```

準備:
- (a) 手順 0 の設定になっていることを確かめる (allow に notepad があり、端末と端末を内蔵するエディタが allow に無く deny にある。pw-probe や利用者がふだん使うアプリが allow にあってもよい。手順 2)
- (b) 人が Ctrl+Shift+N で空の新しいメモ帳のウィンドウを開く。題名「タイトルなし」のウィンドウが他に無いことを `windows` で確かめる (手順 19 の close と同じ。中身があると保存の確認が出て `gone: false` になる。D-062)
- (c) `target/manual-check/lock_click.json` は、先頭に `focus` (notepad.exe、title「タイトルなし」) を置き、`windows` で取ったそのウィンドウの rect の中の本文の点を 1 回クリックするだけの操作列にする
- (d) ロックが 60 秒に間に合わなかったら、結果を捨てて最初からやり直す (その間も人は手を離す)

順序:
- [ ] (1) AI が上のコマンドを背景で起動し、「60 秒以内にロックし、2 分たつまで解除しない。その間は手を離す」と伝える
- [ ] (2) 人が Win+L でロックする。(3) 2 分たってから人が解除する
- [ ] (4) AI が出力のファイルを読む: `lock_run.code` が 14、`lock_run.json` の `error.code` が `desktop_unavailable`、`error.reason` が `locked`、`executed` が無い (何も送っていない)。`lock_close.code` が 0 で、`closed[0].gone` が true
- [ ] (4') AI が `lock_run.json` の `error.detail.input_desktop` の値を記録する。`Default` なら、ロックの幕 (LockApp.exe) の間は入力デスクトップが Default のままという推定のとおり。結果が出たら docs/design-notes.md の Windows の入力の節の「推定」を実測に直す
- [ ] (5) ロックの無い画面で: (4) の close で閉じたので、新しい空のメモ帳を開き直し、`windows` で lock_click.json の点を取り直してから `run` → 0 で、今までどおりクリックが届く

押されたままのキーの確認 (10 `keys_held`) は、この手順に入れない (人がキーを押したまま実入力を送ると、「手を離す」と食い違う)。
実機テスト `fixture_real_injected_shift_is_seen_by_keys_held_and_run_refuses` (注入した Shift の押下) で代える。

## 21. 条件がそろうまで待つ (wait-for、D-068)

手順 0 の設定のまま。基本の層の `allow.actions` を書いているなら、`wait_for` と `screenshot` が並んでいることを `config show` で確かめる (`wait_for` は画面を読むので撮影の許可も要り、無ければ 4 になる。D-153。AI は設定を書き換えず、そのまま記録して止まる)。メモ帳を開いて「一手ずつ」を入れておく (人が入力を送らずに済ませるなら、「一手ずつ」を書いたファイルを `notepad <パス>` で開けばよい。題名はファイル名になる)。前面でなくてよい。
allow に別のアプリが余分に入っていても、端末とエディタが deny にあり、条件に使う実行ファイルが notepad.exe だけなら続けてよい (手順 20 と 21 はそれで実施した)。
`wait-for` は読むだけで入力を送らないが、(6) の `close` と同じ実機の一連の手順なので、手順 20 と同じく `AI_CU_MANUAL_CHECK=1` のセッションで
release のパスを文字どおり書き、GO をもらってから行う (この形なら、ガード hook の READ_ONLY に `wait-for` が入っているかに依らず通る)。

```powershell
& $cu wait-for notepad.exe --name "テキスト" --timeout-ms 3000; $LASTEXITCODE
& $cu wait-for notepad.exe --text "一手ずつ" --type document --timeout-ms 3000; $LASTEXITCODE
```
- [ ] (1) 終了コード `0`、`"executed":1`、`waited[0].window` にメモ帳 (`process`、`title`)、`waited[0].element` に本文の要素 (`type` が `document` か `text`) と `center`、`checks` が 1、`elapsed_ms` が小さい (待たずに最初の判定で満たされる)
- [ ] (2) 終了コード `0`、`waited[0].element.type` が `document`。`element` に `text` のキーは無い (本文そのものは結果に入れない)

```powershell
& $cu wait-for notepad.exe --title zzz --timeout-ms 1000; $LASTEXITCODE
& $cu wait-for notepad.exe --name zzz --timeout-ms 1000; $LASTEXITCODE
& $cu wait-for chrome.exe --timeout-ms 1000; $LASTEXITCODE
```
- [ ] (3) 終了コード `15`、`"code":"wait_timeout"`、`elapsed_ms` が 1000 以上、`error.detail.unmet` が `window`、`error.detail.window` が null。`error.detail.checks` は 5 (250 ms ごとに t = 0、250、500、750 と、期限の 1000 の時点で最後に 1 回)。`hint` に「同じ条件で繰り返し待たない」
- [ ] (4) 終了コード `15`、`unmet` が `element`、`error.detail.window` にメモ帳の `process`、`class`、`pid`、`hwnd` (題名は無い)。`checks` は 4 か 5 (判定は「読み取り → 250 ms の待ち」の繰り返しで、読み取りの時間は待ちから引かない。4 回の読み取りの合計が 250 ms を超えると、期限までに 5 回目が入らず 4 になる。この PC のメモ帳では 1 回の読み取りが 89〜176 ms で 4 だった)
  (via: 2026-10-16 に `target/release/ai-cu.exe wait-for notepad.exe --title zzz --timeout-ms 1000` が `checks` 5 で `elapsed_ms` 1004、`--name zzz --timeout-ms 1000` が `checks` 4 で `elapsed_ms` 1093、`--name テキスト --timeout-ms 3000` と `--text 一手ずつ --type document --timeout-ms 3000` が `checks` 1 で `elapsed_ms` 176 と 89 を返した)
- [ ] (5) 終了コード `4` (`policy_denied`) で即時 (`chrome.exe` が allow に無いとき。出力に `issues` があり、`elapsed_ms` と `executed` が無い = validate の段で止まり、待ちの輪に入らない)

`--absent` (ウィンドウが消えるまで待つ)。準備は手順 20 の (b) と同じ文: GO の前に人が Ctrl+Shift+N で空の新しいメモ帳の**ウィンドウ** (タブではない) を開き、
題名「タイトルなし」のウィンドウが他に無いことを `windows` で確かめる。以後は手を離す。`windows` にメモ帳が 1 つも無ければ、AI が `Start-Process notepad` で開いてよい (手順 20 の (b) も同じ。2026-10-15 と 10-16 はそれで実施した)
(メモ帳が開いている状態で `Start-Process notepad` すると、既存のウィンドウにタブが足される / 前回のタブを復元する挙動があり、`close` が「一手ずつ」の入ったウィンドウに当たって保存の確認で `gone: false` になる)。
AI は Bash ツールの `run_in_background` で次を始め、別の呼び出しで `close` を打つ (どちらも入力を送らない。手順 20 と同じく、コマンド文字列そのものに release の起動を直接書く):

```
target/release/ai-cu.exe wait-for notepad.exe --title タイトルなし --absent --timeout-ms 20000 > target/manual-check/wait_absent.json; echo $? > target/manual-check/wait_absent.code
```
```
target/release/ai-cu.exe close notepad.exe --title タイトルなし
```
- [ ] (6) `close` は終了コード `0` で `closed[0].gone` が true。`wait_absent.code` が 0、`wait_absent.json` の `waited[0]` に `window` キーが無い (ウィンドウ自身が消えた)、`elapsed_ms` が `close` までの時間 (20000 未満)

## 22. 隠れた許可済みのアプリ (windows の hidden_allowed と cloaked_allowed、D-074、D-257)

手順 0 の設定のまま。役の分け方: AI は読むだけのコマンド (`config show`、`windows`) とメモ帳の起動 (`Start-Process notepad`) だけを行い、入力は送らない。
仮想デスクトップの作成、メモ帳の送り出し、片付け (タスクビュー) と、窓をトレイから出す・隠す操作は人が行う (Win+ は ai-cu の組み込みの拒否で AI は送れない)。
人は端末のあるデスクトップから移らない (移ると AI の合図も返事もできない)。別のデスクトップへ送るのはメモ帳だけにする。
GO は最初に 1 回もらい、人の操作は AI の合図で行い、AI が `windows` を打つ間は人が手を離す。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書く。

```powershell
& $cu config show
```
- [ ] (0) 基本の層の `allow.processes` に notepad がある (他の名前があってよい)。無ければ以下を行わずに止まる

```powershell
& $cu windows; $LASTEXITCODE
```
- [ ] (1) メモ帳を開いた状態 (無ければ AI が `Start-Process notepad`) で: 終了コード `0`、`windows` にメモ帳が出て、`hidden_allowed` にも `cloaked_allowed` にも `notepad.exe` が無い
- [ ] (2) 人が Win+Tab のタスクビューで「新しいデスクトップ」を作り、メモ帳を右クリック →「移動先」→ 新しいデスクトップへ送り (端末のあるデスクトップは選んだまま)、Esc で閉じた後、同じコマンドで: `windows` にメモ帳が無く、`hidden_allowed` と `cloaked_allowed` の両方に `notepad.exe` がある。`windows` が空なら `hint` が隠れている側の文 (「hidden_allowed のプロセスは動いているが、ウィンドウが隠れている」)。空でなければ `hint` が cloaked の文 (「cloaked_allowed のプロセスは動いているが、一覧に出ない窓がある」)
- [ ] (3) 人が Win+Tab で新しいデスクトップを × で閉じる (中の窓は残ったデスクトップに戻る)。同じコマンドで (1) と同じ結果に戻る
- [ ] (3b) メモ帳の窓を 2 つ開き (AI が `Start-Process notepad` をもう 1 回。タブで開いて窓が増えなければ、人がタブを引き出して窓に分ける)、人が (2) と同じやり方で片方だけを新しいデスクトップへ送った後、同じコマンドで: `windows` に残りの 1 つが出て、`hidden_allowed` に `notepad.exe` が無く、`cloaked_allowed` に `notepad.exe` があり、`hint` が cloaked の文 (D-257 の場面)。片付けは (3) と同じ
- [ ] (4) トレイに隠れるアプリ (利用者のアプリなど) が動いていて基本の層の allow にあれば必ず: 人がトレイから主ウィンドウを出した後 (アイコンのメニューやホバーは閉じる) は一覧に出て `hidden_allowed` に無く、窓をトレイに隠した後は同じコマンドで `hidden_allowed` にその実行ファイル名がある (D-074 の推定「トレイのアプリは隠し窓を持つ」をここで確かめる。無ければ D-074 の覆る条件として記録する)
- [ ] (5) 任意: 基本の層の allow に CalculatorApp.exe があれば (足すのも電卓を開くのも人が行う。AI は設定を書き換えない)、電卓が見えている間に `windows` を呼び、`hidden_allowed` に CalculatorApp.exe が出るかを記録する (出れば D-074 の覆る条件。ストアのアプリは見える枠の持ち主が ApplicationFrameHost.exe。win32-reviewer の指摘)
- [ ] どの段でも、`hidden_allowed` と `cloaked_allowed` に基本の層の allow に無い名前が出ない。読み取りだけで入力は送らない

## 23. deny のウィンドウを撮影から外す (D-077)

手順 0 の設定 (基本の層) のまま、`--config=` の上書き層で文字コード表 (charmap.exe) だけを deny に足す。基本の層の allow に無い文字コード表は `windows` に出ず、撮ってよい範囲はメモ帳の矩形の中に限る (下の「AI のセッションから CLI の手順を確かめるとき」の規則)。全画面は撮らない。
上書き層 `target/manual-check/s23.toml` は次の内容だけにする (allow を広げない。`[capture]` を書かないので、この層の全画面は既定の拒否のまま):

```toml
version = 1
[general]
capture_enabled = true
[deny]
processes = ["charmap.exe"]
```

役の分け方: GO のときに人が文字コード表 (`charmap.exe`) とメモ帳を開き、文字コード表をメモ帳の一部 (例: 右半分) に重ねて置く (Z 順でメモ帳の上)。重ね終えたら端末に GO を打って端末を前面に戻し、人の手はこの 1 回だけで、以後は手を離す。端末の窓はメモ帳と文字コード表の重なりにかけない (かかると端末が覆いとして引かれ、(1) が 7 にならない)。文字コード表は Z 順でメモ帳の上にあるが、前面のウィンドウではない。
AI は `target/release/ai-cu.exe windows` でメモ帳の `rect` を読み、region はメモ帳の `rect` の中で文字コード表が重なっている部分に取る (文字コード表は一覧に出ないので、重なっている位置は人に聞く)。region はメモ帳の角から数十ピクセル離す (前面の窓の角の丸みの分は判定が覆いとみなすため)。
`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書く。撮った PNG は `Read` で開かず、終了コードと出力の JSON だけを記録する。終了コード 10 (人が操作中) なら 3 秒待って 1 回だけ打ち直す。

```powershell
& $cu shot --config=target/manual-check/s23.toml --out target/manual-check/s23-a.png --region <重なりの矩形>; $LASTEXITCODE
& $cu focus notepad.exe; $LASTEXITCODE
& $cu shot --config=target/manual-check/s23.toml --out target/manual-check/s23-b.png --region <同じ矩形>; $LASTEXITCODE
```
- [ ] (1) 文字コード表がメモ帳の上に重なったまま 1 つ目の `shot`: 終了コード `7`、`error.code` が `foreground_guard`、`error.detail.window.process` が `charmap.exe` (題名のキーは無い)、`error.detail.visible` (`x`、`y`、`w`、`h`) が region の中にある、`hint` に「設定を緩めるよう頼まない」。`s23-a.png` は作られていない
- [ ] (2) `focus notepad.exe` (`--config` なし、基本の層だけ。上書き層は `input_enabled` を持たないため) で終了コード `0`、`focused` にメモ帳。`11` (`focus_failed`) になったらそのまま記録し、人にメモ帳を前面にしてもらってから続ける (手順 15 と同じ扱い)。続く同じ region の `shot` (同じ `--config`): 終了コード `0` (メモ帳に覆われた文字コード表は数えない)
- [ ] 起動した側の端末を数えないこと、`--window` と全画面の経路は、ここでは確かめない (モックのテストに任せる。端末は `windows` に出ず rect を読めず、`--window` は隠れの確認が先に 7 で断るため)。片付け (文字コード表とメモ帳を閉じる) は人が行う

## 24. 毎回の承認 (D-078)

手順 0 の設定 (基本の層) のまま、`--config=` の上書き層で `windows` だけを `mcp.require_approval` に足す。上書き層 `target/manual-check/s24.toml` は次の内容だけにする (`windows` は撮影と同じ許可が要り、上書き層も 1 つの層として判定に加わるので `capture_enabled` を書く。層は締める向きにしか動かないので、許可は広がらない):

```toml
version = 1
[general]
capture_enabled = true
[mcp]
require_approval = ["windows"]
```

手順 19 の A と同じく、別の作業用のプロジェクトで、人が Claude Code に絶対パスで登録し直す (登録済みなら `claude mcp remove ai-cu` してから):
`claude mcp add ai-cu -- <repo>\target\release\ai-cu.exe --config=<repo>\target\manual-check\s24.toml mcp`
(Claude Code はサーバーを別の作業ディレクトリで起動するので、相対の `--config=` は見つからず、設定が読めないとして `guide` 以外のすべての道具に印が付く)。
そのプロジェクトの Claude Code の権限で `mcp__ai-cu__windows` と `mcp__ai-cu__status` を allow にしておき、Claude Code を起動して `/mcp` で接続済みと出ることを見る。そのセッションに次を頼む。確認の画面は人が目で見て操作する (AI は確認の画面を操作しない):

- [ ] `status` → 確認なしで結果が返る。`status` にまで確認が出たら、設定が読めていない (`--config=` のパスを見直して `/mcp` で再接続する)
- [ ] `windows` → allow にしてあっても確認が出て、「次から聞かない」の選択肢が出ない。承認すると一覧が返る
- [ ] もう一度 `windows` → また確認が出る (呼ぶたびに出る)
- [ ] 片付け: 人が `claude mcp remove ai-cu` で登録を外すか、手順 19 の登録に戻す

## 25. 拒否の直し方と導入の文例 (D-079、D-080)

装置に触れない (入力も撮影もしない)。手順 0 の設定 (基本の層) のまま行い、設定ファイルは書かない。

(1) 導入の文例: `target/release/ai-cu.exe guide --setup > target/manual-check/s25-setup.md` を打ち、出力を目で見る:

- [ ] 終了コード 0。`## 1. この実行ファイル` に `target\release\ai-cu.exe` の完全なパスと、「~/.cargo/bin/ai-cu.exe に入れたもの (cargo install か、開発者は python scripts/install.py) を登録する」の注意が出る
- [ ] `## 2. 設定ファイル` の場所が `ai-cu config path` の `floor` (基本の層) のパスと同じで、「ファイルはある」と出る (設定の中身は出ない)
- [ ] `## 3. MCP の登録` の `claude mcp add ai-cu -- "<パス>" mcp` の行が、パスを二重引用符で囲み、そのまま端末に貼れる形 (貼って登録はしない)
- [ ] `## 4.` の CLAUDE.md の文例が CLI 版と MCP 版の 2 つで、CLI 版にも同じパスが入る
- [ ] `## 5.` の権限の JSON で、allow が読み取りの道具 (`mcp__ai-cu__guide` など)、ask が実入力の道具で、基本の層が既定の場所なら deny が `Edit(~/AppData/Roaming/ai-cu/**)`

(2) 拒否の直し方: 許可に無いプロセスへの `focus` を 1 つだけ書いた操作列 `target/manual-check/s25-focus.json` (`{"version": 1, "actions": [{"type": "focus", "process": "calc.exe"}]}`。手順 0 の基本の層の allow に `calc.exe` が無いことを先に `config show` で確かめる) を `target/release/ai-cu.exe validate target/manual-check/s25-focus.json` に通す (装置に触れない):

- [ ] 終了コード 4、`error.rule` と `issues[0].rule` が `allow.processes`
- [ ] `error.fix` が「許可してよければ、端末で ai-cu を引数なしで (--config も AI_CU_CONFIG も付けずに) 起動した TUI の「許可リスト (allow) > アプリ (プロセス)」か、設定ファイル <基本の層のパス> の allow.processes に "calc.exe" を足す」で、基本の層のパスが (1) の場所と同じ
- [ ] 人が TUI (引数なしの起動。端末で人が行う) で、fix の「許可リスト (allow) > アプリ (プロセス)」を TUI の左の一覧で見つけられる (変更は保存しない)

## 26. 画面が落ち着くまで待つ、変わるまで待つ (wait_stable、wait_change、--settle-ms auto、D-081)

手順 0 の設定 (基本の層) のまま。基本の層の `allow.actions` を書いているなら、`wait_stable` と `wait_change` (と `click`、`focus`、`close`、`screenshot`) が並んでいることを `config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
準備と GO と背景での起動の書き方は手順 21 と同じ: `AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。人は GO の後は手を離す。
`wait_stable` と `wait_change` は入力を送らないが、(d) の `click` は入力を送る (メモ帳の本文の中の 1 点だけ)。撮った PNG は `Read` で開かず、終了コードと出力の JSON だけを記録する。終了コード 10 (人が操作中) なら 3 秒待って 1 回だけ打ち直す。

準備:
- 人が Ctrl+Shift+N で空の新しいメモ帳のウィンドウを開く (`windows` にメモ帳が 1 つも無ければ、AI が `Start-Process notepad` で開いてよい)。題名「タイトルなし」のウィンドウが他に無いことを `windows` で確かめる (手順 21 の (6) と同じ。(b) と (c) で閉じるので中身を入れない)
- AI が `windows` でメモ帳の `rect` と `content_point` を読む。(b) の region はメモ帳の `rect` の内側 (角から数十ピクセル離した矩形) に取る
- (b) の region のメモ帳の奥 (メモ帳を閉じた後に見える所) に、ai-cu を起動した側の端末以外の deny の窓 (手順 0 の deny のエディタなど) が無いことを確かめる。deny の窓は `windows` に出ないので、`windows` の `other_windows` の数と人の目で確かめる。あれば、閉じた後の撮影が 7 で止まる (下の (b) の期待)
- 順は (a)、(d)、(b)、(c) にする ((b) と (c) でメモ帳を閉じるため)

(a) キャレットが点滅する中で `wait_stable` が落ち着く: 操作列 `target/manual-check/s26-a.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "タイトルなし"}, {"type": "wait_stable", "window": {"process": "notepad.exe", "title": "タイトルなし"}}]}`

```
target/release/ai-cu.exe run target/manual-check/s26-a.json
```
- [ ] (a) 終了コード `0`、`executed` が 2、`waited[0]` に `rect` (メモ帳の `rect` と同じ)、`window` (`process` が notepad.exe)、`checks` が 3 以上 (大きな窓では撮影 1 回が約 110 ms で 3 回になる。2026-10-27)、`elapsed_ms` が 300 以上 10000 未満。`elapsed_ms` と `checks` を記録し、release での撮影 1 回の時間 c を、おおよそ「`elapsed_ms` / (`checks` − 1) − 100」で逆算する (比較の間隔は 100 ms の待ちと撮影 1 回の和) (D-081 の自分で決めたことの、キャレットの見立ての覆る条件はこの値で判定する。c が 30 ms を超えるか、15 (`unmet: stable`) で落ち着かなかったら、D-081 の覆る条件として記録する)

(d) 一手ずつの `--settle-ms auto`: X Y はメモ帳の `content_point`

```
target/release/ai-cu.exe click X Y --shot target/manual-check/s26-d.png --window notepad.exe --window-title タイトルなし --settle-ms auto
```
- [ ] (d) 終了コード `0`、`executed` が 2 (固定の `wait` が挟まらない)、`screenshots[0].settled` が true、`settled` が true なら `screenshots[0].settle_ms` が 300 以上 3000 未満。`settled` が false (3000 ms で落ち着かなかった) なら `settle_ms` は 3000 を撮影 1 回分ほど超える (途中で隠れの猶予 (D-082) が効けば最大 500 ms さらに)。それも成功の形なのでそのまま記録し、(a) の c と並べて D-081 の覆る条件として記録する

(b) `region` で `wait_change` を待ち、メモ帳を閉じて満たす: 操作列 `target/manual-check/s26-b.json` は `{"version": 1, "actions": [{"type": "wait_change", "region": {"x": .., "y": .., "w": .., "h": ..}, "timeout_ms": 20000}]}` (region は準備で取った矩形)。
前提: (a) と (d) の後で、メモ帳が前面にあり region を覆っている (前面でなければ、先に `focus notepad.exe --title タイトルなし` を打つ)。
AI は Bash ツールの `run_in_background` で次を始め、`checks` が 2 回以上入るよう 1 秒ほど置いてから、別の呼び出しで `close` を打つ (手順 21 の (6) と同じく、コマンド文字列そのものに release の起動を直接書く):

```
target/release/ai-cu.exe run target/manual-check/s26-b.json > target/manual-check/s26-b.out; echo $? > target/manual-check/s26-b.code
```
```
target/release/ai-cu.exe close notepad.exe --title タイトルなし
```
- [ ] (b) `close` は終了コード `0` で `closed[0].gone` が true。`s26-b.code` が 0、`s26-b.out` の `waited[0]` に `rect` (region と同じ) と `changed_ratio` (0.001 を超える) があり、`window` のキーが無い。`elapsed_ms` が `close` までの時間 (20000 未満)。準備で region の奥に deny の窓があった場合は、代わりに `s26-b.code` が 7 で、`error.detail.window.process` がその deny のアプリ (題名のキーは無い)

(c) `window` で `wait_change` を待つと、閉じた時点で 12: 準備と同じく空のメモ帳を開き直し (`windows` にメモ帳が 1 つも無いときだけ AI が `Start-Process notepad` で開く。メモ帳が開いているときに打つと既存のウィンドウにタブが足されるので (手順 21)、それ以外は人が GO の前に Ctrl+Shift+N で新しいウィンドウを開く)、題名「タイトルなし」が 1 つだけであることを `windows` で確かめる。操作列 `target/manual-check/s26-c.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "タイトルなし"}, {"type": "wait_change", "window": {"process": "notepad.exe", "title": "タイトルなし"}, "timeout_ms": 20000}]}`。(b) と同じく背景で起動し、1 秒ほど置いてから `close` を打つ:

```
target/release/ai-cu.exe run target/manual-check/s26-c.json > target/manual-check/s26-c.out; echo $? > target/manual-check/s26-c.code
```
```
target/release/ai-cu.exe close notepad.exe --title タイトルなし
```
- [ ] (c) `close` は終了コード `0`。`s26-c.code` が 12 (`window_not_found`。閉じた後の撮影で対象が見つからない)、`s26-c.out` の `executed` が 1 (先頭の `focus` は済み)。15 (`wait_timeout`) ではない (閉じる前にメモ帳の見た目が変わって満たされたなら 0 になる。そのときは `changed_ratio` を記録する)。7 になったら D-082 を見直す

## 27. 要素の木 (tree、D-084)

手順 0 の設定 (基本の層) のまま。撮影の許可 (capture_enabled) が要る。実入力は送らない。
手順 18 と同じく、メモ帳を開いて何か (例「一手ずつ」と改行) を入れておく。前面でなくてよい。

```powershell
& $cu tree --window notepad.exe; $LASTEXITCODE
```
- [ ] (a) 終了コード `0`。`window` にメモ帳、`tree` の 1 行目が根の `window "<題名>" @x,y` (字下げ無し)。メニュー (`menu_bar` や `menu_item`、例「ファイル」) と本文 (`document`) の行が字下げつきで出る。各行の `@x,y` が見た目の位置 (メニューの文字や本文の中) に合う (`windows` の `rect` の中に収まる)。`lines` が行の数と同じ、`truncated` は false、`depth_cut` と `skipped` は 0 (0 でなければ値を記録する)。`folded` を記録する (名前の無い pane や画面外の要素があれば 1 以上)

```powershell
& $cu tree --window notepad.exe --all; $LASTEXITCODE
```
- [ ] (b) 終了コード `0`、`folded` が 0。(a) の `folded` が 1 以上なら、その分 `lines` が増える (名前の無い `pane` などの行が出る。`limit` の 200 行で切れたら `truncated` が true)

```powershell
Measure-Command { & $cu tree --window notepad.exe } | Select-Object TotalMilliseconds
```
- [ ] (c) 時間を記録する (Bash ツールで打つなら `time target/release/ai-cu.exe tree --window notepad.exe`)。数秒を超えて遅ければ、D-084 の覆る条件 (1 要素ずつのプロセス間の呼び出しが遅い) として記録する

## 28. パスワード欄 (D-090、D-092)

確認専用のアプリ pw-probe (`tools/pw-probe`、D-092) で行う。窓の題は `ai-cu pw-probe` で、上から ふつうの欄 (TextBox、automation_id `plain`、初期値 `plain-text`)、パスワード欄 (PasswordBox、`secret`、初期値 `probe-secret` の 12 文字)、長さの表示 (TextBlock、`length`、名前「パスワードの長さ: N」) が並ぶ。Tab の順は ふつうの欄 → パスワード欄で、起動時のフォーカスはふつうの欄。

前提:
- 人が `tools/pw-probe/README.md` の手順で pw-probe をビルド済み (`dotnet build <repo>/tools/pw-probe/pw-probe.csproj -c Release`)
- `pw-probe.exe` は基本の層の `allow.processes` に入れたままでよい (2026-10-28 に利用者が決めた)。入っていなければ人が TUI で足す。AI は実際の設定ファイルを書かない。`general.password_input` は false のまま (書かない)。他は手順 0 のまま (`input_enabled` と `capture_enabled` が true)
- パスワード欄の中身は試し用の固定の文字列 `probe-secret` で、本物のパスワードは入れない。送る文字は無害な 1 文字 (`x`、`a`、`b`、`y`)
- 中身が出ていないかは、出力 (標準出力の JSON) に `probe-secret` が無いことで確かめる。入ったかは長さの表示 (`length` の名前) で確かめる (中身は見ない)

```powershell
$probe = "<repo>\tools\pw-probe\bin\Release\net9.0-windows\pw-probe.exe"
Start-Process $probe; Start-Sleep -Seconds 2
```

(a) 読み取り (実入力は送らない。GO 無しでよい):
```powershell
& $cu find --window pw-probe.exe; $LASTEXITCODE
& $cu text --window pw-probe.exe --name "パスワード欄"; $LASTEXITCODE
& $cu text --window pw-probe.exe; $LASTEXITCODE
& $cu text --window pw-probe.exe --type edit; $LASTEXITCODE
```
- [ ] 1 つ目 (`find`) は終了コード `0`。`automation_id` が `plain` の要素 (種類 `edit`、名前「ふつうの欄」) は `password: false`、`secret` の要素 (種類 `edit`、名前「パスワード欄」) は `password: true`、`length` の要素の名前が「パスワードの長さ: 12」。`plain` と `secret` の `center` を控える ((b) 以降で使う)。`secret` が `password: false` なら、WPF の PasswordBox が IsPassword を出していない (D-092 の覆る条件として記録し、(b) 以降を行わない。読めないアプリでは 4 にならず文字が入る)
- [ ] 2 つ目は終了コード `13` (`"code":"element_not_found"`) で、message の末尾に「(パスワードの要素 1 個は読まない)」。出力のどこにも `probe-secret` が無い
- [ ] 3 つ目 (名前で絞らない) は終了コード `0`。text は木の順で文字列を持つ最初の要素を返すので、見出しの TextBlock「ふつう (plain)」(種類 `text`) が返る見込み (WPF の TextBlock は TextPattern を出す。推定)。`plain-text` (ふつうの欄) が返ってもよい。どちらが返ったかを記録する。出力のどこにも `probe-secret` が無い
- [ ] 4 つ目 (種類 `edit` で絞る) は終了コード `0`、`text` が `plain-text`、`element` の名前が「ふつうの欄」。出力のどこにも `probe-secret` が無い

(b) 入力の拒否 (実入力。GO の範囲で行う)。`<SX> <SY>` は (a) の `secret` の `center`:
```powershell
& $cu focus pw-probe.exe; $LASTEXITCODE
& $cu click <SX> <SY>; $LASTEXITCODE
& $cu type x; $LASTEXITCODE
& $cu find --window pw-probe.exe --automation-id length; $LASTEXITCODE
```
- [ ] `focus` と `click` は終了コード `0` (パスワード欄にフォーカスが移る)
- [ ] `type` は終了コード `4`、`"code":"policy_denied"`、`error.rule` が `general.password_input`、`error.fix` が「を true にする」の形、hint が「何も送っていない。キーと文字の届く先 (フォーカス) がパスワード欄なので断った。パスワードは AI が打たず、人間に打ってもらう」で始まる文 (allow.processes の 4 や、フォアグラウンドガードの 7 とは `rule` と hint で区別する)。`error.detail.window` の `process` が `pw-probe.exe`
- [ ] 最後の `find` は終了コード `0` で、`length` の名前が「パスワードの長さ: 12」のまま (`x` は入っていない)

(c) Tab の後の判定のやり直し (D-090 の追記。実入力)。`<PX> <PY>` は (a) の `plain` の `center`。
Tab を含む文字列は、一手ずつの `type` の引数ではなく、`run` の JSON を標準入力で渡す (PowerShell 5.1 は引数の Tab を引用せずに渡しうるので、ai-cu の側で 2 つの引数に割れうる。推定)。
JSON の `\t` が Tab で、`type` は Tab を Tab キーとして送る。PowerShell が末尾に足す改行は JSON の空白なので、文字としては送られない:
```powershell
& $cu focus pw-probe.exe; $LASTEXITCODE
& $cu click <PX> <PY>; $LASTEXITCODE
& $cu key end; $LASTEXITCODE
'{"version":1,"actions":[{"type":"type","text":"a\tb","interval_ms":200}]}' | & $cu run -; $LASTEXITCODE
& $cu text --window pw-probe.exe --name "ふつうの欄"; $LASTEXITCODE
& $cu find --window pw-probe.exe --automation-id length; $LASTEXITCODE
```
- [ ] `focus`、`click`、`key end` は終了コード `0` (`key end` で、ふつうの欄の文字の末尾に移る)
- [ ] `run` は終了コード `4`、`error.rule` が `general.password_input`、`error.action_index` が `0`。`a` と Tab は送り、Tab でパスワード欄に移った後の `b` は送らない
- [ ] `text` は終了コード `0` で `text` が `plain-texta` (`a` は入った)
- [ ] 最後の `find` で `length` の名前が「パスワードの長さ: 12」のまま (`b` は入っていない)。`interval_ms` を 200 にしているのは、Tab の後にアプリがフォーカスを移し終えてから次の束の前で判定するため (既定の 20 では、移る前のふつうの欄を読んで通しうる)。13 になっていたら、`interval_ms` を 1000 にしてもう 1 回撃つ (その前にパスワード欄の長さを戻すため pw-probe を閉じて起動し直す)。1000 で 12 なら時間の競合として、1000 でも 13 なら Tab の後の判定のやり直しが効いていない (D-090 の追記の失敗) として記録する

(d) 許可を足さずに、ふつうの欄への入力は通る (実入力):
```powershell
& $cu focus pw-probe.exe; $LASTEXITCODE
& $cu click <PX> <PY>; $LASTEXITCODE
& $cu key end; $LASTEXITCODE
& $cu type y; $LASTEXITCODE
& $cu text --window pw-probe.exe --name "ふつうの欄"; $LASTEXITCODE
```
- [ ] `focus`、`click`、`key end`、`type` はどれも終了コード `0` (フォーカスがパスワード欄でなければ、`general.password_input` が false でも断らない)
- [ ] `text` は終了コード `0` で `text` が `plain-textay`

後片付け:
```powershell
Stop-Process -Name pw-probe
```
- [ ] pw-probe が閉じている (`allow.processes` の `pw-probe.exe` は外さない)

AI のセッションの Bash ツールで打つときは、`$cu` の代わりに `target/release/ai-cu.exe` を書き、(c) の `run` は `echo '{"version":1,"actions":[{"type":"type","text":"a\tb","interval_ms":200}]}' | target/release/ai-cu.exe run -` の形にする (単引用符の中の `\t` はそのまま JSON に渡る)。pw-probe の起動と後片付けは `powershell.exe -NoProfile -Command "Start-Process '<exe の絶対パス>'"` などで行ってよい (pw-probe は確認専用のアプリで、起動は実入力ではない)

## 29. 操作の前の枠と予告の間 (D-093)

手順 0 の設定 (基本の層) のまま。基本の層の `allow.actions` を書いているなら、`focus`、`type`、`key`、`wait_for`、`wait_change`、`screenshot` が並んでいることを `config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。基本の層に `[indicator]` を書いていなければ既定 (`enabled = true`、`lead_ms = 3000`、`quiet_ms = 3000`、`lead_max_ms = 10000`、`sound = false`) になる。
準備と GO と背景での起動の書き方は手順 21 と同じ: `AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。
枠は撮影に写らない作りなので、枠と札が出たか、いつ消えたかは人が目で見て AI に伝える (AI は画像で確かめられない)。人は GO の後、マウスとキーに触れない ((e) でメモ帳を前面にする動きを除く。予告の間に触れたときの扱い (静かになるまで延び、上限まで触れ続けると止まる) は (b) のとおり実機テストが確かめる)。
送る入力はメモ帳の中だけ (`focus`、`type`「枠」と改行、`key end`)。撮った PNG は `Read` で開かず、終了コードと出力の JSON だけを記録する。

準備:
- 人が空の新しいメモ帳のウィンドウを開く (`windows` にメモ帳が 1 つも無ければ、AI が `Start-Process notepad` で開いてよい)。題名「タイトルなし」のウィンドウが 1 つだけであることを `windows` で確かめる。メモ帳は前回のタブを復元して起動することがあるので、そのときは人がタブの並びの「＋」で空のタブを作って選ぶ (Ctrl+N では新しいタブにならず、復元したタブの題名に `*` が付いたことがある。2026-10-29)
- 以下の `focus` は題名を「メモ帳」で探す (メモ帳のウィンドウが 1 つだけなので、これで同じ窓に当たる)。今のメモ帳は「枠」を入れた後に題名が `*枠 - メモ帳` に変わり、`タイトルなし - メモ帳` に戻ることもあるので、「タイトルなし」で探すと 12 になる
- AI が `target/release/ai-cu.exe config show` を打つ。終了コード `0` で、各層の `indicator` が `{"enabled": true, "lead_ms": 3000, "quiet_ms": 3000, "lead_max_ms": 10000, "sound": false}` (基本の層に `[indicator]` を書いてあれば、その値と層の合成 ([設定ファイルの詳細](../reference/config.md) の `[indicator]` の行) を記録し、以下の 3000 をその `lead_ms` に読み替える)
- 操作列 `target/manual-check/s29-a.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "type", "text": "枠\n"}]}`

(a) CLI の `run` で、枠と札が出て約 3 秒後に動き、終わるとすぐ消える:

```
s=$(date +%s%N); target/release/ai-cu.exe run target/manual-check/s29-a.json; echo "exit=$? wall_ms=$(( ($(date +%s%N) - s) / 1000000 ))"
```
- [ ] 終了コード `0`、`executed` が 2、`focused` にメモ帳。`wall_ms` から `elapsed_ms` を引いた差が 3000 以上 (予告の間は `elapsed_ms` に含めない)
- [ ] (人の目) 起動の直後に、モニターの縁の四辺に青い枠 (内側に向けて薄くなる) と、上の中央に札「ai-cu が操作中 — マウスを動かすと止まる」が出た。複数のモニターがあれば、すべてのモニターに出た。約 3 秒たってからメモ帳が前面になって「枠」が入り、終わるとすぐ (1 秒もかからずに) 枠と札が消えた
- [ ] (人の目) 枠が出ている間、端末のフォーカスは奪われなかった (メモ帳が前面になるのは `focus` の後)

(b) 予告の間に人が触れても止まらず、静かになってから動くこと (b1) と、上限 (`lead_max_ms`) まで触れ続けると何も送らずに止まり、枠がすぐ消えること (b2) は、実機テスト `fixture_real_lead_mouse_move_delays_then_runs` (マウスを 1 回動かす。0 でクリックが届く) と `fixture_real_lead_gives_up_with_lead_input_while_keys_continue` (Shift を打ち続ける。10 `lead_input`) が `python scripts/verify.py --ignored` で確かめる (フィクスチャの上に別のスレッドから入力を送り、枠が残るか消えたかも機械で見る。D-095、D-184)。手順 29 では行わない (人がマウスやキーに触れる項目は無い)

(c) 常駐の MCP は枠を最後の呼び出しから 30 秒残し、出ている枠は読み取りの呼び出しでも延びる。その間の次の呼び出しは予告なしで続く (D-107): `mcp-requests-indicator.jsonl` は `status`、`focus`、`key end`、読むだけの `wait_for` (無い題名を 20 秒待つ) を 2 本、`key end`、読むだけの `wait_for` (40 秒)、`key end` の順 (id 1〜9)。`--log` の行の「(… ms)」で呼び出しごとの時間 (予告の間を含む) を見る。`mcp_client.py` の `--timeout` は要求ごとの応答の待ち (秒) なので、40 秒の `wait_for` に足りる 60 にする:

```
python <repo>/docs/manual-check/mcp_client.py <repo>/target/release/ai-cu.exe mcp --log <repo>/target/manual-check/mcp-indicator.log -- <repo>/docs/manual-check/mcp-requests-indicator.jsonl --timeout 60
```
- [ ] id 2 (`status`): `indicator` が `{"enabled": true, "lead_ms": 3000, "quiet_ms": 3000, "lead_max_ms": 10000, "sound": <基本の層の値>, "frame": {"state": "not_started", "error": null, "retry_in_ms": null}}` (`sound` は基本の層の `[indicator] sound` の値。利用者は意図して true にしている (2026-11-04)。このプロセスはまだ画面を変える道具を呼んでいないので `not_started`。D-103)
- [ ] id 3 (`focus`): `isError` が false。ログの `tools/call focus → ok` の時間が 3000 ms 以上 (予告の間)
- [ ] id 4 (`key`): `isError` が false。ログの時間が 1000 ms 未満 (枠が 3 秒以上前から出ているので予告を省いた)
- [ ] id 5・6 (`wait_for`): どちらも `exit_code` 15 (読むだけなので枠を新しくは出さない)。(人の目) 2 本の待ち (合わせて約 40 秒。id 4 の終わりから 30 秒を超える) の間、枠が出続けた (読み取りの呼び出しの始めと終わりで延びた)
- [ ] id 7 (`key`): `isError` が false。ログの時間が 1000 ms 未満 (延長で枠が出続けたので予告を省いた。延長が無ければ id 4 の終わりから 30 秒で枠が切れ、3000 ms 以上になる)
- [ ] id 8 (`wait_for`): `exit_code` 15。(人の目) 待ちの終わりまで枠が出続けた (30 秒を超える 1 回の待ちの間も延びる。D-263)。枠が最後の延長の後に切れることは、実機テスト `fixture_real_long_wait_keeps_frame` が見る
- [ ] id 9 (`key`): `isError` が false。ログの時間が 1000 ms 未満 (枠が出続けたので予告を省いた)。`server exit=0` の後に枠が消えている (プロセスの終わりで消える)

(d) `sound = true` で予告の間に入るときに通知音が鳴る: 上書き層 `target/manual-check/s29-sound.toml` を AI が書く (`version = 1`、`[general]` に `input_enabled = true` と `capture_enabled = true`、`[indicator]` に `sound = true` だけ。基本の層は変えない。`capture_enabled` が無いと、題名での名指し (`--title`) が撮影の許可を求めて 4 になる):

```
target/release/ai-cu.exe focus notepad.exe --title メモ帳 --config=target/manual-check/s29-sound.toml; echo "exit=$?"
```
- [ ] 終了コード `0`。(人の耳) 枠が出たときに Windows の通知音 (サウンドの設定の Asterisk に当てた音。`MessageBeep(MB_ICONASTERISK)`) が 1 回鳴った (音を消している PC では鳴らない。そのときはそう記録する)
- [ ] 同じコマンドを `--config` なしで打つと、枠は出て、音は基本の層の `[indicator] sound` のとおりになる (false なら鳴らない。利用者が意図して true にしている (2026-11-04) なら鳴る)

(e) 枠が出ている間の撮影に枠が写らない: 前提として、人が (d) のメモ帳を最大化して前面に置く (画面の上の端の帯がメモ帳の題名の帯になる。端末や deny の窓が上の端に見えていれば 7 になる)。
AI は、画面の上の端の帯を待ち始めの基準にして変わるのを待つ `run` を背景で始め、1 秒ほど置いてから、別の呼び出しで `key end` を打つ (`key` の予告の間に枠と札が上の端に出る。`key end` は本文の中のキャレットだけを動かし、上の端の帯は変えない)。
2 本目にカーソルを動かす `move` を使わないのは、背景の `run` もマウスを見張っていて、別のプロセスの `move` を利用者のマウスと見て 6 で止まるため。実装のステップ 7 の「`shot` に写らない」を `wait_change` で確かめるのは、撮った PNG を AI が開かずに、写ったかどうかを終了コードと `last_changed_ratio` で読めるようにするため。
操作列 `target/manual-check/s29-e.json` は `{"version": 1, "actions": [{"type": "wait_change", "region": {"x": 0, "y": 0, "w": <主モニターの幅>, "h": 60}, "timeout_ms": 10000}]}`:

人は返事 (GO) を端末に打つので、GO の時点では端末が前面になる。AI は 2 本を 1 つのスクリプト (`target/manual-check/s29-e.sh`) にまとめ、先頭で 12 秒待ってから `windows` で前面を読み、`Notepad.exe` でなければ何も送らずに止まる。人は GO を打った後の 12 秒のうちに、タスクバーか Alt+Tab で最大化したメモ帳を前面にして手を離す (2026-10-29 の実施で、GO を出せないと分かって足した):

```
target/release/ai-cu.exe run target/manual-check/s29-e.json > target/manual-check/s29-e.out; echo $? > target/manual-check/s29-e.code
```
```
target/release/ai-cu.exe key end; echo "exit=$?"
```
- [ ] `key` は終了コード `0`。(人の目) `key` の前の約 3 秒、上の端に枠と札が出ていた
- [ ] `s29-e.code` が 15 (`wait_timeout`)、`s29-e.out` の `error.detail.unmet` が `change`、`last_changed_ratio` が 0.001 以下 (枠と札が撮影に写っていない)。`s29-e.code` が 0 になったら (枠が写って満たした) D-093 の覆る条件として記録し、`changed_ratio` を控える

後片付け: メモ帳の「枠」の行は人が消すか、保存せずに閉じる。`target/manual-check/s29-*` は残してよい (git 管理外)

## 30. 重い検査の枠 (D-111)

`python scripts/verify.py --ignored` が、最初の段 (fmt) の前から最後の段の後まで、画面の縁に別の枠 (`scripts/verify_frame.py` の子プロセス。クラス `ai_cu_verify_frame`) を出すことを人の目で確かめる。
基本の層のまま行い、設定ファイルを作らない。実入力を送るのは ignored の段のテストだけで、送り先は自前のフィクスチャの上 ([開発者向けの詳細](../reference/development.md) の実機のテストの行)。それでも実機に触れるので、GO を 1 回もらってから行い、人は検査の間マウスとキーに触れない (触れると ignored の段のテストが落ちうる。検査は止まらない)。
枠は撮影に写らない作りなので、枠と札が出たか、いつ消えたかは人が目で見て AI に伝える (AI は画像で確かめられない)。cargo を走らせるので、開発セッション (このリポジトリ) の主エージェントが行う。

AI は GO の後、Bash ツールの `run_in_background` で次を打ち、打ったことを人に伝える:

```
python scripts/verify.py --ignored > target/manual-check/s30-verify.log 2>&1; echo "exit=$?"
```
- [ ] `s30-verify.log` の頭 (`== fmt ==` より前) に `枠: 画面の縁に枠を出した。3000 ms 後に始める (D-111)` の行がある (`枠: 出せない (<理由>)。枠なしで続ける` なら、その理由と `target/verify/frame.log` を記録して止まる)
- [ ] (人の目) 打った直後に、モニターの縁の四辺に一様な青い枠と、下の中央 (タスクバーの上) に札「ai-cu の重い検査中 — 実入力のテストの間はマウスとキーに触れない」が出た。複数のモニターがあれば、すべてのモニターに出た
- [ ] (人の目) 最後の段 (ignored) が終わるまで枠と札が出続けた。ignored の段では ai-cu の枠と札 (上の中央) も出るが、下の札と重ならずに両方読めた
- [ ] (人の目) 検査が終わると (`exit=` の行が出た頃に) 枠と札が消えた
- [ ] `exit=0` で、ログの各段の判定が ok (枠が出たまま ignored の段の撮影・入力・予告の間のテストが通る)。落ちた段があれば、その段の `target/verify/<名前>.log` の該当行を記録する

## 31. 入力の排他 (D-113)

release の ai-cu を 2 本 (A と B)、同じメモ帳に対して同時に走らせ、後から打った B が A の終わりまで入力の錠を待ち、文字が交ざらないことと、30 秒を超えて待たされると 16 (`input_busy`) になることを確かめる。
手順 0 の設定 (基本の層。allow に notepad) のまま行い、設定ファイルを作らない。基本の層の `allow.actions` を書いているなら、`focus` と `type` が並んでいることを `config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
同じ `target/release/ai-cu.exe config show` で、基本の層と合成の `indicator` の `enabled` と `lead_ms` を記録する。`enabled` が true であることを確かめ (false なら予告の間を通らず (a) の差が出ないので、そのまま記録して止まる)、`lead_ms` が 3000 以外なら、(a) の差の下限 9000 の内の 3000、(人の目) の約 3 秒、(b) の上限の 3000 をその `lead_ms` に読み替える (手順 29 と同じ)。`sound` が true なら、B の予告の間に通知音が 1 回鳴るのが正しい。
メモ帳に実入力を送るので、準備と GO と背景での起動の書き方は手順 21 と同じ: `AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。人は GO の後、マウスとキーに触れない (A の入力の途中にマウスを動かすと A が 6 で止まる)。
送る入力はメモ帳の中だけ (`focus` と `type`)。撮影はしない。本文は `text` で読む。

準備:
- 人が空の新しいメモ帳のウィンドウを開く (手順 29 の準備と同じ。題名「タイトルなし」のウィンドウが 1 つだけであることを `windows` で確かめる)。`focus` は題名を「メモ帳」で探す
- 操作列 (AI が `target/manual-check/` に書く):
  - `s31-long.json` (A。予告の間 3000 ms の後に約 8 秒打つ): `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "type", "text": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n", "interval_ms": 200}]}` (A は 40 文字と改行)
  - `s31-short.json` (B): `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "type", "text": "bbbbb\n"}]}`
  - `s31-long36.json` (A'。(b) 用に約 36 秒打つ): `s31-long.json` の `interval_ms` を 900 にしたもの
- 人は返事 (GO) を端末に打つので、GO の時点では端末が前面になる。A の先頭の `focus` がメモ帳を前面にするので、人が前面を切り替える必要は無い

(a) B は A の終わりまで待ってから動き、文字が交ざらない: AI は 2 本を 1 つのスクリプト `target/manual-check/s31-a.sh` にまとめ、Bash ツールの `run_in_background` で打つ。A を背景で起動し、1 秒置いて (A が錠を取って予告の間に入った後) B を起動する:

```
target/release/ai-cu.exe run target/manual-check/s31-long.json > target/manual-check/s31-a-A.out & pa=$!
sleep 1; s=$(date +%s%N)
target/release/ai-cu.exe run target/manual-check/s31-short.json > target/manual-check/s31-a-B.out; echo "B exit=$? wall_ms=$(( ($(date +%s%N) - s) / 1000000 ))"
wait $pa; echo "A exit=$?"
```
- [ ] A と B の終了コードがどちらも `0`
- [ ] B の `wall_ms` から `s31-a-B.out` の `elapsed_ms` を引いた差が 9000 以上 (A の残りの約 10 秒を錠で待ち、その後に予告の間 3000 ms をまるごと待った。A の枠が出ていても省かない。待った時間は `elapsed_ms` に数えない)
- [ ] 終わった後の `target/release/ai-cu.exe text --window notepad.exe --type document` の本文が、A の 40 文字の行の後に `bbbbb` の行で、`b` が A の行の途中に入っていない
- [ ] (人の目) A が打ち終わって A の枠が消えた後も、メモ帳に何も入らない間 (約 3 秒。B の予告の間) があり、その後に `bbbbb` が入った

(b) 30 秒を超えて待たされると、B は何も送らずに 16 で返る: (a) と同じ形のスクリプト `target/manual-check/s31-b.sh` で、A を `s31-long36.json` に替えて打つ (出力は `s31-b-A.out` と `s31-b-B.out`)。A は予告の間の後に約 36 秒打つので、1 秒後に起動した B は 30 秒の上限に先に当たる
- [ ] B の終了コードが `16`。`s31-b-B.out` の `error.code` が `input_busy`、`error.detail.waited_ms` が 30000 以上、`executed` が無い。`hint` は「何も送っていない」旨と 1 回だけのやり直しを言う。B の `wall_ms` は 30000 以上で、30000 + 3000 (予告の間) より短い (錠を取れなかったので予告に入らない)
- [ ] A の終了コードが `0`。終わった後の `text` の本文に、(a) の 2 行の後に A' の 40 文字の行だけが増え、`bbbbb` の行は増えていない

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、(a) と (b) の終了コード、B の `wall_ms` と `elapsed_ms`、(b) の `waited_ms`、`text` の本文。「実施の記録」の節に日付つきで書く。
後片付け: メモ帳の文字は人が消すか、保存せずに閉じる。`target/manual-check/s31-*` は残してよい (git 管理外)

## 32. TUI の配色とキーの案内 (D-129、D-130)

TUI の見た目の確かめで、人が自分の端末で行う。AI は TUI を起動しない (端末が無く、実入力にも関わらない手順だが、見た目は人の目でしか確かめられない)。
本物の設定ファイルは使わない。`--config=` で、手順の間だけ使う設定のコピーを指す (題名に「[追加の層: …]」が付く。配色は TUI が編集しているファイルの `[tui]` から読む)。基本の層は触れない。
`example-config.toml` に `[tui]` は無いので、`theme` は `auto` で始まる。

```powershell
New-Item -ItemType Directory -Force "<repo>\target\manual-check" | Out-Null
$cfg = "<repo>\target\manual-check\s32-config.toml"
Copy-Item "$dir\example-config.toml" $cfg -Force
```

(a) Windows Terminal の暗い背景で、`auto` が `calm` を選び、キーの案内が最下行に常に出る:

```powershell
& $cu --config=$cfg
```
- [ ] 左の一覧の末尾の節「表示」に「テーマ」があり、値が `(auto: calm)`。右に説明が出て、`左の一覧で Enter: 切り替え` の案内がある
- [ ] 全体が落ち着いた青灰色の配色で、原色のべた塗りが無い。補足の灰色の文字、枠、キー名のどれも暗い背景から読める。許可リスト (allow) の値は青系で、緑で塗られていない。拒否リスト (deny) の値は赤系
- [ ] 最下行に `↑↓ 選ぶ  Enter 開く・切替  s 保存  u 元に戻す  r 実行  F1 ヘルプ  Esc 終了` が出る (`s` と `u` は他の札より控えめ)。その上の行は空か、操作の結果のメッセージ
- [ ] 「画面撮影」で `Enter` → 値が切り替わり、題名が `[未保存 1 件] — s で保存` になる。最下行の先頭が `s 保存  u 元に戻す` に替わり、琥珀色で目立つ。メッセージの行に結果が出ても、最下行の案内は消えない
- [ ] `Ctrl+Z` → 元に戻る。題名の `[未保存 …]` と `— s で保存` が消え、`s` と `u` が元の控えめな位置と色に戻る
- [ ] 「アプリ (プロセス)」で `Enter` → 最下行が一覧のキー (`↑↓ 選ぶ  Enter 編集/追加  a 追加  d 削除  u 元に戻す  ← 戻る`) に替わる。`Esc` → 左の一覧に戻るだけで、終了しない。もう一度 `Enter` で右に入り、`a` で候補の一覧を開く → 最下行が候補のキー (`↑↓ 選ぶ  Enter 追加  F5 再読み込み  Esc 取消`) に替わり、`Esc` で取りやめても TUI は終わらない。`←` で左に戻る
- [ ] `F1` → ヘルプの枠が崩れずに出る。「どこでも」の行に `s・Ctrl+S`、`u・Ctrl+Z`、`?・F1`、`q 終了 (主画面では Esc も)` がある。最下行は `何かキー 閉じる` だけ。何かキーで閉じる。`?` でも同じヘルプが出る
- [ ] 変更が無いまま左の一覧で `Esc` → 確認なしで終了し、端末の表示が元に戻る。もう一度起動し、何かの項目を変えてから `Esc` → 「未保存の変更がある」の確認が出る (最下行は `s 保存して終了  y 破棄して終了  Esc 戻る  Ctrl+C 強制終了`)。確認の中の `Esc` は戻るだけ。`q` でも同じ確認が出る。`y` で破棄して終了する
- [ ] 端末の幅を 80 桁未満にして 1 ペインにしても、最下行の案内が崩れず、`F1 ヘルプ` と `Esc 終了` が最後まで残る (幅が足りなければ右の札から省かれる)

(b) 「テーマ」の切り替え: 起動し直して (`& $cu --config=$cfg`)、左の一覧の「テーマ」を選ぶ:
- [ ] `Enter` で `auto → calm → calm-light → ansi → mono → auto` の順に切り替わり (`Space` でも同じ)、確認の画面が出ずに、その場で配色が変わる。値の表示は `calm`、`calm-light`、`ansi`、`mono`、`(auto: calm)`。変更のたびに題名に `[未保存 1 件]` と、項目に `●` が付く (`auto` に戻れば消える)
- [ ] `calm-light`: 明るい背景用なので、暗い背景では文字が読みにくくなる (正しい)。そのまま `Enter` で次に進む
- [ ] `ansi`: 端末の 16 色で、枠と強調がシアン系、注意が黄色、成功が緑、危険が赤。背景は塗られない
- [ ] `mono`: 色が付かない。選んでいる行は反転し、前面のペインの枠が太く、✓ ✗ ⚠ ● ▶ の記号で区別できる
- [ ] `Ctrl+Z` で 1 つ前のテーマに戻る。配色もすぐ戻る
- [ ] `calm-light` にして `s` → 確認が出ずに保存される (テーマは許可を広げる変更ではない)。別の端末で `Get-Content $cfg` に `[tui]` と `theme = "calm-light"` がある。続けて `Enter` を 3 回で `auto` に戻して `s` → `Get-Content $cfg` が `theme = "auto"` になり、設定ファイルのほかの行は、直前の保存 (`calm-light` で保存した直後) のファイルと変わっていない (例の設定からの最初の保存では、足りなかった既定の表 (`password_input`、`[capture]`、`[mcp]`、`[indicator]` など) が増える。それは正しいので、比べるのは最初の保存の後から)。元のファイルは `.bak` に残る
- [ ] `& $cu config show --config=$cfg; $LASTEXITCODE` が終了コード `0` で、出力に `tui` も `theme` も出ない (許可の層だけを出す道具。D-129)
- [ ] `Copy-Item "$dir\example-config.toml" $cfg -Force` で戻して起動し、「画面撮影」だけを変えて `s` → `Get-Content $cfg` に `[tui]` の行が無い (既定の `auto` のときは `[tui]` を書き出さない)。確認が出たら内容を見て保存してよい

(c) 明るい背景: Windows Terminal の別のタブで明るい背景の配色 (設定 > 配色。例 One Half Light) にする。`Copy-Item "$dir\example-config.toml" $cfg -Force` で設定を戻してから、`& $cu --config=$cfg` で起動する:
- [ ] `auto` は背景の明暗を判定せず、`calm` を選ぶ。明るい背景では文字が読みにくい (正しい。覆る条件は D-129)
- [ ] 「テーマ」で `Enter` を 2 回 → `calm-light`。補足の灰色の文字、枠、キー名、allow の青、deny の赤が、明るい背景から読める。未保存のときの琥珀 (`s 保存  u 元に戻す`) も読める

(d) VT を使えないコンソール: レガシコンソールを使う設定の conhost (conhost のタイトルバーのメニュー > プロパティ > オプション >「レガシ コンソールを使う」を有効にして、開き直す) で、`cmd.exe` から起動する。この PC でレガシコンソールにできない、または起動した画面で VT が使えてしまうなら、そう記録して飛ばす (VT が無いときのテーマの選び方は `cargo test` が値で確かめているが、実際のコンソールでの色は人の目でしか確かめられない)。`Copy-Item "$dir\example-config.toml" $cfg -Force` で設定を戻してから:

```
"<repo>\target\release\ai-cu.exe" --config=<repo>\target\manual-check\s32-config.toml
```
- [ ] `theme` が `auto` のとき、色は 16 色 (`ansi`) で、黒地に黒のような読めない画面にならない。「テーマ」の値は `(auto: ansi)`。起動時のメッセージの行に警告は出ない (`auto` が選んだので)
- [ ] 「テーマ」で `Enter` → `calm`: 値が `calm→ansi`、配色は `ansi` のまま。メッセージの行に端末の黄色 (配色が `ansi` のため。琥珀色ではない) で「VT が使えないので ansi の配色で表示している」が出る。`Enter` で `calm-light` に進めても同じ (値は `calm-light→ansi`)。`ansi` に進めると警告が消え、値は `ansi`
- [ ] `calm` にして `s` で保存して終了し、同じ conhost で起動し直す → 起動時のメッセージの行に同じ警告が出て、配色は `ansi`。`Get-Content` で設定の値が `calm` のまま (書き換えられていない)

(e) `NO_COLOR`: 手順 (a) と同じ Windows Terminal で、設定を戻してから起動する:

```powershell
Copy-Item "$dir\example-config.toml" $cfg -Force
$env:NO_COLOR = "1"; & $cu --config=$cfg; Remove-Item Env:NO_COLOR
```
- [ ] `theme` が `auto` のとき、色が付かない (`mono`)。「テーマ」の値は `(auto: mono)`。選んでいる行の反転、枠の太さ、記号で区別できる
- [ ] 「テーマ」で `Enter` → `calm`: `NO_COLOR` があっても、明示した `calm` の色が付く (明示は `NO_COLOR` より優先)。`Enter` を続けて `auto` に戻すと、また色が消える

後片付け: `$env:NO_COLOR` が残っていないこと (`$env:NO_COLOR` が空)。`target/manual-check/s32-*` は残してよい (git 管理外)。実施の記録には、見た端末 (Windows Terminal か conhost、背景の明暗)、各テーマの見え方で読みにくかった箇所、(d) をレガシコンソールで再現できたかを書く

## 33. IME のキー (D-131)

MS-IME が有効なメモ帳で、`key` の IME のキー (`kanji`、`imeon`、`imeoff`、`convert`、`nonconvert`) に MS-IME が反応することと、`type` の文字が未確定に入らないことを確かめる。ai-cu に IME の状態を読む機能は無いので、IME の表示は人が目で見て AI に伝える。
手順 0 の設定 (基本の層。allow に notepad) のまま行い、設定ファイルを作らない。
メモ帳に実入力を送るので、準備と GO の書き方は手順 31 と同じ: `AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。操作は一手ずつの `focus`、`key`、`type` だけ (`run` は使わない)。送る入力はメモ帳の中だけで、撮影はしない。本文は `text` で読む。

GO の前に `target/release/ai-cu.exe config show` で確かめる (読むだけ):
- `allow.actions` を書いているなら、`focus`、`key`、`type` がある
- `allow.keys` を書いているなら、`kanji`、`imeon`、`imeoff`、`convert`、`nonconvert`、`a`、`i`、`space`、`esc` がある
- 無ければ 4 になるので、AI は設定を書き換えず、そのまま記録して止まる

準備:
- 人が空の新しいメモ帳のウィンドウを開く (手順 31 と同じ。題名「タイトルなし」のウィンドウが 1 つだけであることを `windows` で確かめる)。`focus` は題名を「メモ帳」で探す
- 人がそのメモ帳を前面にして、タスクバーの IME の表示 (「あ」か「A」) を読み、確認の前の状態として AI に伝える (AI は記録する。後片付けで戻す)
- 人は GO と区切りごとの返事のほかは、マウスとキーに触れない (動き始めた後にマウスを動かすと 6 で止まる。予告の間に触れると静かになるまで動き始めが延び、上限まで触れ続けると 10 で止まる)。返事を打つと前面が端末に戻り、最後の入力も更新されるので、各区切りの先頭で `focus` を打つ。`focus` が 10 (`user_active`) なら何も送っていないので、数秒待って打ち直す
- 各コマンドの終了コードは、期待の書いていないものも `0` のはず。違えばそのまま記録して止まる

(a) `kanji` で IME のオンとオフが切り替わる。次の 2 行を打ち、人にタスクバーの IME の表示を聞く:

```
target/release/ai-cu.exe focus notepad.exe --title メモ帳
target/release/ai-cu.exe key kanji
```
- [ ] 表示が押す前と逆になった (「あ」と「A」が入れ替わった)
- [ ] 同じ 2 行をもう一度打つと、表示が元に戻った

(b) `imeoff` と `imeon` で状態を決め打ちできる。次の `<キー>` を `imeoff`、`imeon`、`imeon` の順に替えて 3 回打ち、1 回ごとに人に表示を聞く:

```
target/release/ai-cu.exe focus notepad.exe --title メモ帳
target/release/ai-cu.exe key <キー>
```
- [ ] 1 回目 (`imeoff`) の後は「A」
- [ ] 2 回目 (`imeon`) の後は「あ」
- [ ] 3 回目 (もう一度 `imeon`) の後も「あ」のまま

(c) IME がオンのとき、`key` で未確定の文字と変換に入る ((b) の続きで IME はオン)。未確定の間に端末へ返事を打つと、前面が移って IME が未確定を確定か破棄しうる (推定) ので、AI は次を `target/manual-check/s33-c.sh` にまとめ、Bash ツールで `sh target/manual-check/s33-c.sh; echo "exit=$?"` として 1 回で打つ。人はメモ帳を見たまま、終わるまで返事を打たない:

```
set -e
target/release/ai-cu.exe focus notepad.exe --title メモ帳
target/release/ai-cu.exe key a
target/release/ai-cu.exe key i
target/release/ai-cu.exe key space
target/release/ai-cu.exe key convert
target/release/ai-cu.exe key nonconvert
target/release/ai-cu.exe key esc
target/release/ai-cu.exe key esc
target/release/ai-cu.exe key esc
```
- [ ] `exit=0`
- [ ] `key a` と `key i` で、下線つきの未確定の文字 (「あい」) が出た
- [ ] `key space` で変換に入り、`key convert` と `key nonconvert` のそれぞれで IME が反応した (候補や読みの種類の変化。見えたものをそのまま記録する)
- [ ] `key esc` の後、人が未確定の文字の無いことを確かめた。残っていれば `focus` の後に `key esc` を足し、未確定が消えるまで打つ

(d) 未確定の無い状態で、IME がオンでも `type` の文字は未確定にならない。人に IME の表示が「あ」のままであることを確かめてから打つ:

```
target/release/ai-cu.exe focus notepad.exe --title メモ帳
target/release/ai-cu.exe type aiueo
target/release/ai-cu.exe text --window notepad.exe --type document
```
- [ ] (人の目) `aiueo` が下線なしでそのまま入った (「あいうえお」にも未確定にもならない)
- [ ] `text` の本文が `aiueo`。(c) の未確定が確定して残っていれば、その前に文字が付くので、そのまま記録する

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、(a) から (d) の人の目の結果、各コマンドの終了コード、(d) の `text` の本文。「実施の記録」の節のとおり、手元に日付つきで書く。
後片付け: 人が IME を確認の前の状態に戻し、メモ帳を保存せずに閉じる。`target/manual-check/s33-*` は残してよい (git 管理外)

結果が違ったときは、D-131 の覆る条件に戻る: (a) で `kanji` に反応しなければ VK_OEM_AUTO / VK_OEM_ENLW を試す、(b) で `imeon` / `imeoff` に反応しなければ表から外す、どのキーも届かなければスキャンコードの指定を考える、(d) で文字が未確定に入ったら手引き、参照、説明の文を直す。(c) で未確定に入ると確かめられたら、手引きに足す。

## 34. 点の色 (pixel、D-146)

`pixel` は読むだけ (入力を送らない) で、撮影と同じ許可と守りを点ごとの 1x1 に掛ける。手順 0 の設定 (基本の層。allow に notepad、`capture_enabled` が true) のまま行い、断る側の確かめは `--config=` の上書き層 (deny を足すだけ。allow を広げない) を `target/manual-check/` に作って行う。
release のパスを文字どおり書く (ガード hook は CLI の `pixel` を `shot` と同じ読み取りとして通すので、CLI の項は `AI_CU_MANUAL_CHECK=1` が無くてもよい。(a) の MCP の項は release の `mcp` を起動するので、今までどおり `AI_CU_MANUAL_CHECK=1` のセッションで行う。D-162)。入力を送らないので GO は要らないが、(c) の窓の配置は人に頼む。終了コード 10 (人が操作中) なら 3 秒待って 1 回だけ打ち直す。点はメモ帳の `rect` の内側に取り、角と縁から数十ピクセル離す。全画面は撮らない。

準備: 人がメモ帳を開き、何も入れずに置く。AI は `target/release/ai-cu.exe windows` でメモ帳の `rect` を読み、本文の内側の 2 点 P1、P2 (例: 本文の左寄りと右寄り。`find --window notepad.exe --type document` の `center` も使える) を決める。

(a) 色を読む (CLI と MCP):

```
target/release/ai-cu.exe pixel <P1.x>,<P1.y> <P2.x>,<P2.y>
target/release/ai-cu.exe pixel <P1.x>,<P1.y> <P1.x>,<P1.y>
target/release/ai-cu.exe pixel <P1.x>,<P1.y> --config=x.toml
```
- [ ] 1 つ目: 終了コード `0`、`pixels` が入力の順に 2 つで、`color` が `#RRGGBB` (大文字の 16 進 6 桁)。本文の背景の色 (ライトのテーマなら白に近い) を記録する
- [ ] 2 つ目: 同じ点の重複も 2 つのまま返る
- [ ] 3 つ目: 点の後ろのオプションは点として読まれ、終了コード `2` (`X,Y` の形の誤り)。設定は黙って落ちない
- [ ] MCP: AI は `target/manual-check/s34-mcp.jsonl` に、手順 19 の B の `mcp-requests.jsonl` の id 1 と同じ `server/discover` と、`pixel` の `tools/call` (`points` に P1 と P2 の `{x, y}`) を書き、`mcp_client.py` で送る (手順 19 の B と同じ書き方)。`isError` が false で、`pixels` が CLI の 1 つ目と同じ色

(b) `deny.regions` に当たる点は 4。上書き層 `target/manual-check/s34.toml` は次の内容だけにする (P1 を中心に 20x20 の矩形を deny に足す):

```toml
version = 1
[general]
capture_enabled = true
[deny]
regions = ["<P1.x - 10>,<P1.y - 10>,20,20"]
```

```
target/release/ai-cu.exe pixel --config=target/manual-check/s34.toml <P2.x>,<P2.y> <P1.x>,<P1.y>
target/release/ai-cu.exe pixel --config=target/manual-check/s34.toml <P2.x>,<P2.y>
```
- [ ] 1 つ目: 終了コード `4`、`error.rule` が `deny.regions`、`pixels` は無い (P2 も返さない。全か無か)
- [ ] 2 つ目: 終了コード `0` (deny の矩形に重ならない点は読める)

(c) deny の窓が見えている点は 7、点の間にあるだけなら読める。手順 23 と同じく、上書き層 `target/manual-check/s34-deny.toml` で文字コード表 (charmap.exe) だけを deny に足す (`version = 1`、`[general] capture_enabled = true`、`[deny] processes = ["charmap.exe"]` だけ)。人が文字コード表をメモ帳の中ほどに重ねて置き (Z 順でメモ帳の上)、端末に返事を打つ。端末の窓はメモ帳にかけない。人が窓を置く間にメモ帳が動くことがあるので、AI は `windows` でメモ帳の `rect` を読み直してから、文字コード表の位置を人に聞き (1 点ずつの `pixel` が 7 になる範囲でも分かる)、文字コード表の上の点 Q (メモ帳の rect の中) と、文字コード表を挟んで左右にあるメモ帳の本文の 2 点 L、R を決める。

```
target/release/ai-cu.exe pixel --config=target/manual-check/s34-deny.toml <L.x>,<L.y> <Q.x>,<Q.y>
target/release/ai-cu.exe pixel --config=target/manual-check/s34-deny.toml <L.x>,<L.y> <R.x>,<R.y>
```
- [ ] 1 つ目: 終了コード `7`、`error.detail.window.process` が `charmap.exe` (題名のキーは無い)、`error.detail.visible` がある、`hint` に「何も読んでいない」と「設定を緩めるよう頼まない」があり、`--region` と `--window` を勧めない。`pixels` は無い
- [ ] 2 つ目: 終了コード `0`、`pixels` が 2 つ (L と R の間に deny の窓があっても断らない)

(d) 撮影を切った設定で 4。上書き層 `target/manual-check/s34-nocap.toml` は `version = 1` と `[general] capture_enabled = false` だけにする (上の層は狭めるだけ):

```
target/release/ai-cu.exe pixel --config=target/manual-check/s34-nocap.toml <P2.x>,<P2.y>
```
- [ ] 終了コード `4`、`error.rule` が `general.capture_enabled`、`pixels` は無い

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、点の座標、(a) の色、各コマンドの終了コードと出力の JSON。「実施の記録」の節のとおり、手元に日付つきで書く。
後片付け: 文字コード表とメモ帳は人が閉じる。`target/manual-check/s34*` は残してよい (git 管理外)

## 35. TUI が開いている間の入力の錠 (D-147)

人が開いた TUI が入力の錠 (D-113) を開いている間ずっと持ち、その間の別の ai-cu の画面を変える操作が 16 になること、TUI が錠を待つ間はキーを受け付けないこと、TUI の中の実行は自分の錠で 16 にならないこと、閉じた後に錠が残らないことを確かめる。
TUI は人が別の端末の窓で起動する (AI は TUI を起動しない)。利用者の実際の設定は開かない: AI が `target/manual-check/s35-config.toml` を書き (`version = 1` と、`[general]` に `input_enabled = true` だけ。allow を広げない追加の層)、人は `--config=` でそれを指して起動する (題名に「[追加の層: …]」が付く)。(b) で保存されるのはこの一時のファイルだけ。基本の層は触れない。
基本の層は手順 0 の設定 (allow に notepad) のまま。メモ帳は手順 31 と同じく基本の層で許可済み。手順 31 と同じく、基本の層の `allow.actions` を書いているなら `focus` と `type` が並んでいることを `config show` で確かめ (無ければ (a) と (d) が 4 になる。AI は設定を書き換えず、そのまま記録して止まる)、合成の `indicator` の `lead_ms` を記録する (3000 以外なら (d) の上限の 10000 の内の 3000 をその `lead_ms` に読み替える)。TUI の端末あての `focus` は、追加の層で許可を広げられず検証で断られて錠を取らないので、この節では確かめない。
メモ帳に実入力を送るので、準備と GO と背景での起動の書き方は手順 31 と同じ: `AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。AI の送る入力はメモ帳の中だけ (`focus` と `type`)。撮影はしない。本文は `text` で読む。

準備:
- 人が空の新しいメモ帳のウィンドウを開く (手順 31 と同じ。題名「タイトルなし」のウィンドウが 1 つだけであることを `windows` で確かめる)
- 操作列 (AI が `target/manual-check/` に書く):
  - `s35-type.json`: `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "type", "text": "aaaaa\n"}]}`
  - `s35-hold.json` ((b) 用に錠を約 20 秒持つ): `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "wait", "ms": 20000}]}`
  - `s35-tui.json` ((c) で TUI から実行する): `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "type", "text": "ccccc\n"}]}`
- 人は TUI を起動する端末の窓 (Windows Terminal) を別に開き、リポジトリの直下で `$cu = "<repo>\target\release\ai-cu.exe"; $cfg = "<repo>\target\manual-check\s35-config.toml"` を打っておく

(a) TUI を開いたまま、別の ai-cu の画面を変える操作は 16 になり、メモ帳に何も入らない: 人が `& $cu --config=$cfg` で TUI を開き、メッセージの行に待ちの知らせが出ていないことを確かめてから手を離す。AI は Bash ツールの `run_in_background` で次を打つ:

```
s=$(date +%s%N); target/release/ai-cu.exe run target/manual-check/s35-type.json > target/manual-check/s35-a.out; echo "exit=$? wall_ms=$(( ($(date +%s%N) - s) / 1000000 ))"
```
- [ ] 終了コードが `16`。`s35-a.out` の `error.code` が `input_busy`、`error.detail.waited_ms` が 30000 以上、`executed` が無い。`hint` が設定の画面 (TUI) を開いたままにしていないかを人に確かめるよう言う
- [ ] `target/release/ai-cu.exe text --window notepad.exe --type document` の本文が空 (`aaaaa` が入っていない)
- [ ] (人の目) TUI の画面は変わらず、キーが効く (錠を持っているので待ちの知らせは出ない)

(b) TUI が錠を待つ間はキーを受け付けず、錠が解けると効く: 人は (a) の TUI を `q` で閉じ、同じ端末の窓に `& $cu --config=$cfg` を打っておく (Enter はまだ押さない)。AI が `target/release/ai-cu.exe run target/manual-check/s35-hold.json` を背景で打ち、メモ帳が前面になった後 (予告の間の約 3 秒の後)、人はマウスに触れずにキーボードだけで端末の窓へ切り替え (`Alt+Tab`)、Enter で TUI を起動する (マウスを動かすと AI の実行が 6 で止まる。`wait` の間は入力を送らないので、前面が端末に移っても実行は止まらない)
- [ ] (人の目) TUI のメッセージの行に「別の ai-cu が画面を操作中か、別の TUI が開いている。終わるまでキーを受け付けない (Ctrl+C で終了)」が出る
- [ ] (人の目) 待ちの知らせが出ている間、`s`、`q`、`Esc`、`↓`、`Enter` を押しても何も起きない (保存の確認も終了の確認も出ず、選択も動かない)
- [ ] AI の実行の終了コードが `0`。その直後に待ちの知らせが消え、`↓` などのキーが効く。許可に関わらない項目 (「表示 > テーマ」など。総スイッチの「実入力」は変えない。変えると (c) が 4 になる) を 1 つ変えて `s` で保存できる (保存先は `s35-config.toml`)

(c) TUI の中の実行は自分の錠で 16 にならない: (b) の TUI で未保存の変更が無いことを確かめ、`r` → パスに `target/manual-check/s35-tui.json` を入れて `Enter` → 確認の画面で `y` → カウントダウンの間にマウスから手を離す
- [ ] TUI の結果の画面が成功 (終了コード 0) で、`input_busy` にならない。カウントダウンの後、30 秒も待たずに動いた
- [ ] `text` の本文に `ccccc` の行が入った

(d) TUI を閉じた直後に、錠が残っていない: 人が TUI を `q` で閉じて手を離す。AI はすぐに次を打つ:

```
s=$(date +%s%N); target/release/ai-cu.exe run target/manual-check/s35-type.json > target/manual-check/s35-d.out; echo "exit=$? wall_ms=$(( ($(date +%s%N) - s) / 1000000 ))"
```
- [ ] 終了コードが `0`、`wall_ms` が 10000 より短い (錠を待っていない。予告の間 3000 ms と入力の分)
- [ ] `text` の本文に `aaaaa` の行が増えた

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、(a) と (d) の終了コードと `wall_ms`、(a) の `waited_ms`、(b) と (c) の人の目の結果、`text` の本文。「実施の記録」の節のとおり、手元に日付つきで書く。
後片付け: メモ帳を保存せずに閉じる。`target/manual-check/s35-*` は残してよい (git 管理外)

結果が違ったときは、D-147 の実装を疑う: (a) で 16 にならずに入力が届いたら TUI が錠を持てていない、(b) でキーが効いたら待ちの間の読み捨てが効いていない、(c) で 16 になったら同じスレッドの再帰が成り立っていない、(d) で 16 になるか待ったら錠が残っている。

## 36. パスワード欄の右クリックとドロップ (D-149)

パスワード欄の上の右クリック (貼り付けのメニューの入口) と、パスワード欄へのドロップが、何も押さずに 4 で断られ、左クリックは断られないことを確かめる。
確認専用のアプリ pw-probe (`tools/pw-probe`、D-092) で行い、前提 (ビルド済み、基本の層の `allow.processes` に `pw-probe.exe`、`general.password_input` は false のまま書かない、`input_enabled` と `capture_enabled` が true) は手順 28 と同じ。設定ファイルは作らない。
パスワード欄の中身は試し用の固定の文字列 `probe-secret` で、入ったかは長さの表示 (`length` の名前) で確かめる (中身は見ない)。出力のどこにも `probe-secret` が無いことも見る。

```powershell
$probe = "<repo>\tools\pw-probe\bin\Release\net9.0-windows\pw-probe.exe"
Start-Process $probe; Start-Sleep -Seconds 2
& $cu find --window pw-probe.exe; $LASTEXITCODE
```
- [ ] (前提の確認。実入力は送らない。GO 無しでよい) 終了コード `0`。`secret` の要素が `password: true`、`plain` の要素が `password: false`、`length` の名前が「パスワードの長さ: 12」。`secret` と `plain` の `center` を控える (`<SX> <SY>` と `<PX> <PY>`)。`secret` が `password: false` なら、点の下の要素も読めないので 4 にならない。(a) 以降を行わず、手順 28 (a) と同じく D-092 の覆る条件として記録する

(a) 右クリックの拒否と (b) 同じ点の左クリック (実入力。GO の範囲で行う):
```powershell
& $cu focus pw-probe.exe; $LASTEXITCODE
& $cu click <SX> <SY> --button right; $LASTEXITCODE
& $cu click <SX> <SY>; $LASTEXITCODE
& $cu find --window pw-probe.exe --automation-id length; $LASTEXITCODE
```
- [ ] `focus` は終了コード `0`
- [ ] 右の `click` は終了コード `4`、`"code":"policy_denied"`、`error.rule` が `general.password_input`、`error.detail.point` が `<SX> <SY>` (`detail.window` は無い)、`executed` が `0`。hint が「何も押していない」で始まり、左クリックは断らないことと、error.fix の文をそのまま人間に伝えることを言う
- [ ] (人の目) 右クリックのメニュー (コンテキストメニュー) が出ていない
- [ ] (b) 同じ点の左の `click` (3 つ目のコマンド) は終了コード `0` (左クリックは断らない)。`10` (`keys_held`) にならない (断った右クリックでボタンが押されたままになっていない)
- [ ] 最後の `find` で `length` の名前が「パスワードの長さ: 12」のまま

(c) ドロップの拒否 (実入力)。ふつうの欄の文字を選び、パスワード欄へ運ぶ:
```powershell
& $cu focus pw-probe.exe; $LASTEXITCODE
& $cu double-click <PX> <PY>; $LASTEXITCODE
& $cu drag <PX> <PY> <SX> <SY>; $LASTEXITCODE
& $cu click <PX> <PY>; $LASTEXITCODE
& $cu find --window pw-probe.exe --automation-id length; $LASTEXITCODE
& $cu text --window pw-probe.exe --name "ふつうの欄"; $LASTEXITCODE
```
- [ ] `focus` と `double-click` は終了コード `0`
- [ ] `drag` は終了コード `4`、`error.rule` が `general.password_input`、`error.detail.point` が `<SX> <SY>` (離す点)、`executed` が `0` で `partial` が true (始点 `<PX> <PY>` への移動は送ってあるが、ボタンは何も押していない。`hint` は「actions[0] も途中まで行った (partial=true)。」で始まる)。押す前の判定なので、選んだ範囲が押す点に掛かっているかに依らない
- [ ] 断った直後の左の `click` は終了コード `0` で、`10` (`keys_held`) にならない (左ボタンが押されたままでない)
- [ ] `find` で `length` の名前が「パスワードの長さ: 12」のまま (何も落ちていない)
- [ ] `text` は終了コード `0` で `text` が `plain-text` (ふつうの欄の文字は動いていない)

後片付け:
```powershell
Stop-Process -Name pw-probe
```
- [ ] pw-probe が閉じている (`allow.processes` の `pw-probe.exe` は外さない)

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コード、(a) と (c) の `error.detail.point` と `executed`、(a) の人の目の結果、`length` の名前と `text` の結果。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-149 の実装を疑う: (a) の右の `click` が `0` で通ったら右クリックの判定が掛かっていない、(c) の `drag` が `0` で通ったか、断った後に `length` が変わったら押す前のドロップの判定が掛かっていない (`partial` が true なのは始点への移動のためで、失敗の印ではない)、断った後の左の `click` が `10` ならボタンが押されたまま残っている。`length` が 12 でなくなったら、何かがパスワード欄に入った (pw-probe を閉じて起動し直してから記録する)。

## 37. 窓の大きさを変える (resize、D-150)

`resize` が、許可された窓の大きさだけを変え (左上と前面は変えない)、論理の大きさを画面の倍率で物理に換算し、最大化の窓を 7 で断ることを確かめる。題名の帯と DPI の倍率は実機のフィクスチャ (縁なし) では出ないので、メモ帳で見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら、`resize` が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
入力は送らないが窓の大きさを変えるので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。端末は前面のままでよく、カウントダウンも Alt+Tab も要らない。撮影はしない。主画面の倍率は 125% (有効 DPI 120) の前提で期待の値を書く (倍率が違えば、論理の値 × 倍率に読み替える)。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、最大化していない状態で、画面の中ほど (右と下に 1700 px 以上の余白。足りなければ左上に寄せる) に置き、端末を前面に戻す。AI は `target/release/ai-cu.exe windows` で、題名に「タイトルなし」を含むメモ帳の窓が 1 つだけであることと、その `rect` (左上 `<X0> <Y0>`) と `foreground` (端末) を控える。以下の `<題>` は「タイトルなし」。

(a) 論理の大きさで中身を変える:

```
target/release/ai-cu.exe resize notepad.exe --title <題> --width 1280 --height 720 --logical
target/release/ai-cu.exe windows
```
- [ ] 終了コード `0`。`resized[0]` の `area` が `client`、`logical` が true、`dpi` が `120`、`requested` が `{"width": 1600, "height": 900}`、`exact` が true
- [ ] `resized[0].client` の `w` と `h` が `1600` と `900` (物理)。`frame` と `client` の差を記録する (Windows 11 のメモ帳は題名の帯を自前で描き、中身が窓全体に広がるので、差は縁の数 px だけ。題名の帯のある古い形の窓なら帯とメニューの分だけ大きい)
- [ ] `windows` のメモ帳の `rect` の左上が `<X0> <Y0>` のまま (左上が動いていない)
- [ ] `windows` の `foreground` が準備で控えた端末のまま (前面を変えていない)

(b) 見えている枠の大きさで変える (物理):

```
target/release/ai-cu.exe resize notepad.exe --title <題> --width 1000 --height 700 --frame
```
- [ ] 終了コード `0`。`resized[0]` の `area` が `frame`、`logical` が false、`requested` が `{"width": 1000, "height": 700}`、`exact` が true
- [ ] `resized[0].frame` の `w` と `h` が `1000` と `700`、左上が `<X0> <Y0>` のまま
- [ ] `client` は `frame` より、(a) で記録した差の分だけ小さい

(c) 最大化の窓は 7 で断り、大きさを変えない: 人がメモ帳を最大化し、端末を前面に戻して手を離す。AI は次を打つ:

```
target/release/ai-cu.exe windows
target/release/ai-cu.exe resize notepad.exe --title <題> --width 800 --height 600
target/release/ai-cu.exe windows
```
- [ ] `resize` は終了コード `7`、`"code":"foreground_guard"`、`error.reason` が `maximized`、`error.detail` が無い、`hint` が「人に元に戻してもらう (ai-cu は元に戻さない)」旨を言う。`resized` は無い
- [ ] 前後の `windows` のメモ帳の `rect` が同じ (大きさが変わっていない)。人の目でもメモ帳が最大化のまま

(d) 前面を変えない: (a) から (c) を通して、`windows` の `foreground` が端末のままだったことを確かめる (メモ帳が前面に出ていない)。
- [ ] (人の目) (a) と (b) の間、メモ帳が前面に出ず、タスクバーのボタンも点滅しなかった

後片付け: 人がメモ帳の最大化を解き、保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON (`resized[0]` の全部)、(a) の `frame` と `client` の差、左上の値。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-150 の実装を疑う: (a) で `exact` が true なのに、直後の `windows` のメモ帳の `rect` (DWM の枠。中身の読みとは別の読み) が `resized[0].frame` と食い違うか、`frame` と `client` の差が縁の数 px でなく倍率の分 (1600x900 なら 400x225 前後) あれば、中身の読みが物理になっていない (`client` と `exact` は同じ読みから出るので、片方だけを見ても見分けられない)、`dpi` が `null` か `96` なら画面の DPI の読みを疑う。左上が動いたら `SWP_NOMOVE` が効いていない、前面が変わったら `SWP_NOACTIVATE` が効いていない。(c) で大きさが変わったら最大化の判定が掛かっていない。

## 38. クリップボードに文字を置く (clipboard、D-157)

`clipboard` が、改行を CRLF にそろえて文字を置き (続く `key` の `ctrl+v` でメモ帳の本文が 2 行になる)、前面を変えず、人が操作中なら置かず、Win+V の履歴に出ないことを確かめる。履歴の印は撮影でもフィクスチャでも確かめられないので、人の目で見る (ai-cu からは Win を含むキーを送れない)。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら `clipboard`、`focus`、`key` が、`allow.keys` を書いているなら `ctrl+v` と `enter` (改行を含む文に掛かる) が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
人のクリップボードを書き換えるので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。**GO の前に「今のクリップボードの中身は失われ、戻らない (文字以外の形式も)」と人に伝える。** 撮影はしない。

準備: 人が Windows の設定 (システム > クリップボード) で「クリップボードの履歴」がオンかを確かめる (オフなら (d) は行わず、記録に書く)。対照として、人がメモ帳以外の所で別の短い文 (例 `対照の文`) をふつうにコピーし、Win+V を押して履歴の一覧に出ることを見てから閉じる。人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、題名に「タイトルなし」を含むメモ帳の窓が 1 つだけであることと `foreground` (端末) を控える。以下の `<題>` は「タイトルなし」。

(a) 一手ずつの clipboard は前面を変えない:

```
printf '一行目\n二行目' | target/release/ai-cu.exe clipboard -
target/release/ai-cu.exe windows
```
- [ ] 終了コード `0`。`clipboard[0]` が `{"action_index": 0, "chars": 8, "lines": 2, "history_excluded": true}` で、出力のどこにも「一行目」が無い (置いた文を出さない)
- [ ] `windows` の `foreground` が準備で控えた端末のまま (前面を変えていない)

(b) 置いて貼る: AI は次の操作列を `target/manual-check/s38-paste.json` に書いて打つ。

```json
{"version": 1, "actions": [
  {"type": "focus", "process": "notepad.exe", "title": "<題>"},
  {"type": "clipboard", "text": "一行目\n二行目"},
  {"type": "key", "keys": "ctrl+v"}
]}
```
```
target/release/ai-cu.exe run target/manual-check/s38-paste.json
target/release/ai-cu.exe text --window notepad.exe --window-title <題>
```
- [ ] `run` は終了コード `0`、`executed` が `3`、`clipboard[0]` の `chars` が `8` と `lines` が `2`
- [ ] `text` の本文が `一行目\n二行目` (2 行。LF にそろえて返る)。人の目でもメモ帳の本文が 2 行

(c) 人が操作中なら置かない: 人がマウスを小さく動かし続けている間に、AI が次を打つ (人は打ち終わりを聞いてから止める)。

```
target/release/ai-cu.exe clipboard ai-cu-busy-check
```
- [ ] 終了コード `10`、`"code":"user_active"`。`clipboard` が無い。`hint` が置く順 (`[clipboard, click 欄, key ctrl+v]`) を言う
- [ ] 人がメモ帳で Ctrl+V を押すと、(b) の 2 行がもう一度貼られる (`ai-cu-busy-check` が置かれていない)

(d) 履歴に出ない (人の目): 人が Win+V を押して履歴の一覧を見る。
- [ ] (人の目) 準備の `対照の文` は一覧にあり、(a) と (b) で ai-cu が置いた `一行目` の文は一覧に無い

後片付け: 人が Win+V の一覧を閉じ、メモ帳を保存せずに閉じる。クリップボードの中身は (b) の文のまま残る (戻さない)。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON、履歴の設定がオンだったか、(d) の人の目の結果。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-157 の実装を疑う: (b) で本文が 1 行 (改行が見えない) なら CRLF にそろえていない、(a) で `foreground` が変わったら置く窓 (message-only) の作り方を疑う、(c) で 0 なら無操作の判定が前面によって外れている、(d) で ai-cu の文が一覧に出たら履歴の印 (`CanIncludeInClipboardHistory` など) の登録か置き方を疑う。

## 39. 前面の切り替わりの履歴 (status の foreground_history、D-166)

常駐の MCP が前面の切り替わりを記録し、`status` の `foreground.since_ms` と `foreground_history` で返すこと、ロックを挟むと「前面なし」の件が入って `since_ms` が数え直されることを確かめる。入力は送らず、撮影もしない。読むのは MCP の `status` だけなので GO は要らないが、ロックを挟む (d) は人が行う。
配置した release (`python scripts/install.py` の後) を、ai-cu を MCP として登録したセッションで `/mcp` から繋ぎ直してから行う (繋ぎ直す前の常駐の MCP は旧版のまま)。基本の層は手順 0 の設定 (allow に notepad) のまま。開発シェル (`AI_CU_DEV_FORBID_REAL_INPUT`) で起動した MCP は履歴を取らない (`foreground_history` が null) ので、その変数の無い端末から Claude Code を起動しておく。

準備: 人が空の新しいメモ帳の窓を 1 つ開いておく。

(a) 繋ぎ直した直後: AI が MCP の `status` を呼ぶ。
- [ ] `foreground_history` が null でなく、`entries` の 1 件目の `initial` が true。`unreadable` に `foreground_history` が無い
- [ ] `foreground` (端末) の `since_start` が true で、`since_ms` が数 (繋ぎ直してからの経過)
- [ ] 結果のどこにも窓の題名が無い。許可の外の窓 (端末) の件は `process` が null で `is_host` が true

(b) 前面を移して戻す: 人がメモ帳をクリックして前面にし、数秒置いてから端末をクリックして前面に戻す。AI が `status` を呼ぶ。
- [ ] `entries` の末尾の 2 件が、メモ帳 (`process` が `notepad.exe`、`allowed` が true、`initial` が false) と端末の順。`ago_ms` がメモ帳の件のほうが大きい
- [ ] `foreground.since_ms` が端末の件の `ago_ms` と同じで、`since_start` が false (前面に戻った時点から数え直している)

(c) 読み直しで止まらない: AI が続けて `status` をもう 1 回呼ぶ。
- [ ] `entries` の件数が (b) と同じ (前面が動いていなければ件が増えない)

(d) 前面が無くなる移り (人): 人が Win+L で画面をロックし、10 秒ほど置いてから解除して端末を前面にする。AI が `status` を呼ぶ。
- [ ] ロックの間の件が入っている (`none: true` の件か、ロックの画面のプロセスの件。どちらかを記録する)。その後に端末の件があり、`foreground.since_ms` は解除の後からの経過 (ロックの前から数えていない)

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各回の `status` の `foreground` と `foreground_history` の JSON、(d) でロックの間に入った件の形。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-166 の実装を疑う: (a) で `foreground_history` が null なら、MCP が開発シェルから立ったか (標準エラーと `--log` に「前面の見張りを立てられない」の行がある)、見張りの配線を疑う。(b) でメモ帳の件が無ければフックかタイマーが記録していない。(b) で `since_ms` が数え直されていなければ、重複を落とす判定 (同じルートの窓) を疑う。(d) でロックの間の件が無く `since_ms` がロックの前から続いていれば、500 ms のタイマーの読み直しが効いていない (ロックの間も前面が null にならない環境なら、その旨を記録する)。

## 40. wait_for の foreground (D-167)

`wait-for --foreground` が、人がマウスを動かして対象の窓をクリックしに行く間も 6 で止まらず、対象が前面になったところで満たされること、前面にならなければ 15 で `unmet` が `foreground` になり、hint が待ち直しの文になることを確かめる。ai-cu は何も送らない (読むだけ) が、人がマウスを動かす。
基本の層は手順 0 の設定 (allow に notepad) のまま。基本の層の `allow.actions` を書いているなら `wait_for` と `screenshot` の両方が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることと、その `hwnd`、`foreground` (端末) を控える。

(a) 人がクリックして前面にすると満たされる: AI は GO の後、Bash ツールの `run_in_background` で次を打ち (手順 20 と同じく、コマンド文字列そのものに release の起動を直接書く)、打ったことを人に伝える。人はマウスを大きく動かしてから、メモ帳の窓を 1 回クリックする。終わったら AI が出力と終了コードのファイルを読む。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --timeout-ms 20000 > target/manual-check/s40-a.out; echo $? > target/manual-check/s40-a.code
```
- [ ] 終了コード `0`。`waited[0].window` がメモ帳の窓 (`process` が `notepad.exe`、準備で控えた `hwnd`) で、`waited[0].element` が無い
- [ ] 人がマウスを動かしていた間に 6 (`stopped`) にならなかった。`waited[0].elapsed_ms` が人のクリックまでの長さ (数秒) で、`checks` が 1 より大きい

(b) 前面にならなければ 15: 人が端末を前面に戻して手を離す。AI が次を打ち、人は何もしない。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --timeout-ms 3000
```
- [ ] 終了コード `15`、`"code":"wait_timeout"`。`error.detail.unmet` が `foreground`、`error.detail.window` がメモ帳の窓
- [ ] message が「前面でない」を含み、`hint` が待ち直しの文 (人に頼んだかと `windows` の `foreground` を確かめて同じ条件で待ち直してよい、前面にしようとして click や Alt+Tab を使わない)

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON、(a) で人がマウスを動かしてからクリックするまでのおおよその長さ。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-167 の実装を疑う: (a) で 6 なら foreground の待ちが人のマウスを見ている (`sleep_unwatched` を通っていない)、(a) で 15 の `unmet` が `foreground` のままなら前面の判定 (`front_is`) を疑う (クリックの後に `windows` の `foreground` がメモ帳かを確かめる)、(b) で 0 なら前面の読みが対象を前面と見誤っている。なお、枠が出ていなければ D-233 (待ちだけの実行) でも人のマウスで止まらないので、(a) の「6 にならなかった」だけでは D-167 の経路を通ったことは分からない (経路はモックのテストが見る)。

## 41. key の repeat (D-168)

`key` の `repeat` と `interval_ms` で同じ組み合わせが回数分届くこと、途中で止めると 6 で `keys_sent` に送り終えた回数が出て、hint の頭に回数の一文が付くことを確かめる。
基本の層は手順 0 の設定 (allow に notepad) のまま。基本の層の `allow.actions` を書いているなら `focus` と `key` が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。
シェルから一手ずつの `key` を打つと前面が端末のままで 7 になるので、先頭に `focus` を置いた操作列のファイルを `run` で送る (手順 29 の操作列の書き方と同じ)。送る入力はメモ帳の中のカーソルの移動だけ。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、50 行ほどの文 (1 行に 1 語でよい) を入れてカーソルを先頭に置き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめる。操作列は AI が書く:
- `target/manual-check/s41-a.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "key", "keys": "down", "repeat": 5, "interval_ms": 60}]}`
- `target/manual-check/s41-b.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "key", "keys": "down", "repeat": 40, "interval_ms": 500}]}` (待ちの合計は約 20 秒)

(a) 回数分届く: AI が次を打ち、人は手を離したまま見ている。

```
target/release/ai-cu.exe validate target/manual-check/s41-a.json; echo "exit=$?"
target/release/ai-cu.exe run target/manual-check/s41-a.json; echo "exit=$?"
```
- [ ] `validate` が終了コード `0`
- [ ] `run` が終了コード `0`、`executed` が 2、`focused` にメモ帳
- [ ] (人の目) メモ帳のカーソルが先頭から下へ 5 行動いた (6 行目にある)

(b) 途中で止めると `keys_sent` が出る: AI は先に `validate` で、待ちの合計が既定の `limits.max_duration_ms` に収まることを確かめる (4 の `limits.max_duration_ms` なら、そのまま記録して止まる)。人がカーソルを先頭に戻して端末を前面に戻し、手を離す。AI は GO の後、Bash ツールの `run_in_background` で `run` を打ち (手順 20 と同じく、コマンド文字列そのものに release の起動を直接書く)、打ったことを人に伝える。人は予告の間 (枠が出てから約 3 秒) の後、カーソルが動き出してからマウスを大きく動かす (予告の間に動かすと、操作に入る前の停止で進み具合が付かず `keys_sent` は出ない)。

```
target/release/ai-cu.exe validate target/manual-check/s41-b.json; echo "exit=$?"
```
```
target/release/ai-cu.exe run target/manual-check/s41-b.json > target/manual-check/s41-b.out; echo $? > target/manual-check/s41-b.code
```
- [ ] `validate` が終了コード `0`
- [ ] `run` が終了コード `6`、`"code":"stopped"`。最上位に `executed` が 1、`partial` が true、`keys_sent` が 1 以上 40 未満
- [ ] `hint` の頭に「actions[1] の key は keys_sent=<n> 回送った (打ち直すなら残りの回数だけ)。」の一文があり、`keys_sent` と同じ数
- [ ] (人の目) カーソルが動いた行の数が `keys_sent` と合う (先頭から `keys_sent` 行下にある)

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON、(b) の `keys_sent` と目で数えたカーソルの行。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-168 の実装を疑う: (a) でカーソルの動いた数が 5 でなければ展開 (`plan::plan` の `Action::Key`) か、束の間の待ちが短すぎてアプリが落としている (`interval_ms` を上げて比べる)、(b) で `keys_sent` が無ければ実行器の `batches_sent` と `with_progress` の `key_repeats` の引き当て、数が目で数えた行と食い違えば `batches_sent` の加算の位置を疑う。

## 42. wait_for の trace と observe (D-169、D-211)

`wait-for --trace` が、待つ間に変わる要素の名前 (メモ帳の状態バーの行と列) の移り変わりを時刻つきで `waited[0].trace` に返すこと、時間切れの 15 でも `error.detail.trace` に件が入ること、`--observe` を付けると終わりの条件なしで時間まで記録して成功で返ること (D-211) を確かめる。wait-for は読むだけで、入力はメモ帳への `type` だけ (AI の操作列が送る)。
基本の層は手順 0 の設定 (allow に notepad) のまま。基本の層の `allow.actions` を書いているなら `wait_for`、`screenshot` (wait_for の撮影の許可。D-153)、`focus`、`type` が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。
シェルから一手ずつの `type` を打つと前面が端末のままで 7 になるので、先頭に `focus` を置いた操作列のファイルを `run` で送る (手順 41 と同じ形)。

準備: 人が空の新しいメモ帳の窓を 1 つ開き (状態バーを表示にしておく)、端末を前面に戻して手を離す。前に出すのは AI の操作列の `focus` で、人は GO の後もマウスとキーボードに触れない (枠が出ている間は、人のマウスで wait-for が 6 に止まる)。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめ、`target/release/ai-cu.exe find --window notepad.exe --name 列` で状態バーの行と列の要素の名前 (例「行 1,\n 列 1」(改行を含む。版や表示の言語で書き方が違う)) を控える。状態バーの名前が UIA に出なければ、その旨を記録して、名前の変わる別の要素に替える。操作列は AI が書く:
- `target/manual-check/s42-a.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "type", "text": "abc", "interval_ms": 600}]}` (記録の周期より長い間隔にして、途中の列を拾えるようにする)

(a) 打つ間の列の移り変わり: AI は先に `validate` を打つ。次に GO の後、Bash ツールの `run_in_background` で wait-for を起動し (手順 20 と同じく、コマンド文字列そのものに release の起動を直接書く。`--name` は準備で控えた名前のうち、3 文字打った後の列の部分だけ (部分一致。例「列 4」。名前の全体は改行を含み、書き方が版で違うので全体は渡さない))、続けて `run` を打つ。

```
target/release/ai-cu.exe validate target/manual-check/s42-a.json; echo "exit=$?"
```
```
target/release/ai-cu.exe wait-for notepad.exe --name "列 4" --trace 列 --timeout-ms 20000 > target/manual-check/s42-a.out; echo $? > target/manual-check/s42-a.code
```
```
target/release/ai-cu.exe run target/manual-check/s42-a.json; echo "exit=$?"
```
- [ ] `validate` が終了コード `0`、`run` が終了コード `0` で `executed` が 2
- [ ] wait-for が終了コード `0`。`waited[0].trace` の件が 3 以上 (最初の列、途中の列、打ち終えた列) で、`elapsed_ms` が件ごとに増えていく。最後の件の `names` に、終わりの条件の語 (例「列 4」) を含む名前がある
- [ ] どの件の `names` にもメモ帳の窓の題名が無く、`window_missing` と `truncated` が無い
- [ ] wait-for と `run` が入力の錠 (D-113) で互いを待っていない (wait_for は錠を取らない): wait-for が 0 で終わり、`run` の `elapsed_ms` が数秒 (予告の間と打つ間) で、wait-for の `trace` の途中の件の `elapsed_ms` が打つ間に並ぶ (錠を待っていれば、`run` は wait-for の時間切れの 20 秒まで打てず、wait-for は 15 になる)

(b) 時間切れでも記録が返る: AI が次を打ち、人は何もしない (終わりの条件には、メモ帳に無い名前を書く)。

```
target/release/ai-cu.exe wait-for notepad.exe --name ai-cu-no-such-name --trace 列 --timeout-ms 2000
```
- [ ] 終了コード `15`、`"code":"wait_timeout"`、`error.detail.unmet` が `element`
- [ ] `error.detail.trace` に最初の件 (`elapsed_ms` が小さく (最初の判定の読みの時間だけで、0 とは限らない)、`names` に今の列の名前) が入っていて、`trace_dropped` が無い

(c) 時間まで記録して成功で返る (observe): AI が次を打ち、人は何もしない。

```
target/release/ai-cu.exe wait-for notepad.exe --trace 列 --observe --timeout-ms 2000
```
- [ ] 終了コード `0`、`waited[0].elapsed_ms` が 2000 以上
- [ ] `waited[0].trace` に今の列の名前の件があり、`waited[0].note` が無い

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、準備の `find` で見た状態バーの名前、各コマンドの終了コードと出力の JSON、(a) の `trace` の件の数と `elapsed_ms` の並び、(c) の `waited[0]` の `elapsed_ms` と `checks`。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、(a) で wait-for が 15 になり、`error.detail.trace` の最後の件の `names` に打ち終えた列が見えていて `run` が数秒で終わっていれば、まず渡した `--name` の語がその名前に含まれているかを見る。含まれていなければ語の書き方が今のメモ帳と違う (準備の `find` の名前から語を取り直して打ち直す)。含まれているのに 15 なら終わりの条件の照合 (`ElementQuery` の `name` の部分一致、`matches_except_focus`) を疑う。それ以外は D-169 の実装を疑う: (a) で件が 1 つだけなら記録の判定 (`NameTrace::push` の前の件との比較) か、読みの名前の照合 (`ElementQuery` の `name_any`)、題名が入っていれば窓の根の除外 (`names_only`) と `trace_read` の題名・タイトルバーの除外、(a) で wait-for が 15 になり `run` が約 20 秒待っていれば wait_for が入力の錠を取っていないかを疑い、(b) で `error.detail.trace` が無ければ 15 の detail に記録を足す所 (`finish_trace`) を疑う。(c) は D-211 の実装を疑う: 15 なら窓を読めた印 (`NameTrace` の `read_once`) か `wait_for_loop` の observe の判定、2000 ms より早く返れば同じ判定の時間の条件、`note` が付けば名前が出た印 (`named_once`) か語の照合 (`ElementQuery` の `name_any`)。

## 43. 窓の最小化 (minimize、D-182)

`minimize` が、許可された窓を最小化し、前面でない窓では前面を変えず、もう最小化の窓には何も送らず、最大化の窓も断らずに最小化することを確かめる。タスクバーのボタンと前面の移りは実機のフィクスチャ (縁なしのポップアップ) では見えにくいので、メモ帳で見る。前面の窓の最小化 (前面が次の窓に移る) は実機のフィクスチャのテスト (`fixture_real_minimize_front_minimizes`) が見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら、`minimize` と `restore` ((c) の準備と後片付けで使う) が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
入力は送らないが窓を最小化するので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。端末は前面のままでよく、カウントダウンも Alt+Tab も要らない。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、最大化も最小化もしていない状態で置き、端末を前面に戻す。AI は `target/release/ai-cu.exe windows` で、題名に「タイトルなし」を含むメモ帳の窓が 1 つだけであること、その `minimized` が false であること、`foreground` (端末) を控える。以下の `<題>` は「タイトルなし」。

(a) 前面でない窓を最小化する:

```
target/release/ai-cu.exe minimize notepad.exe --title <題>
target/release/ai-cu.exe windows
```
- [ ] 終了コード `0`。`minimized[0]` の `changed` と `reached` が true、`maximized` が false
- [ ] `windows` のメモ帳の `minimized` が true
- [ ] `windows` の `foreground` が準備で控えた端末のまま (前面を変えていない)
- [ ] (人の目) メモ帳がタスクバーに下がり、端末が前面のまま。メモ帳のボタンが点滅しなかった

(b) もう最小化の窓には何も送らない:

```
target/release/ai-cu.exe minimize notepad.exe --title <題>
```
- [ ] 終了コード `0`。`minimized[0]` の `changed` が false、`reached` が true

(c) 最大化の窓も最小化する: AI が `target/release/ai-cu.exe restore notepad.exe --title <題>` でメモ帳を戻す (手順 44 の (a) と同じ形。終了コード `0` を確かめる)。人がメモ帳を最大化し、端末を前面に戻して手を離す。AI は次を打つ:

```
target/release/ai-cu.exe windows
target/release/ai-cu.exe minimize notepad.exe --title <題>
target/release/ai-cu.exe windows
```
- [ ] `minimize` は終了コード `0` (7 で断らない)。`minimized[0]` の `changed` と `reached` が true
- [ ] 後の `windows` のメモ帳の `minimized` が true、`foreground` が端末のまま

後片付け: AI が `target/release/ai-cu.exe restore notepad.exe --title <題>` で戻す。続けて手順 44 を行うなら、人がメモ帳の最大化を解いてから最小化し、端末を前面に戻す (最大化から最小化した窓は 44 の準備の条件に合わない)。行わないなら、人が保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON (`minimized[0]` の全部)、(c) の `maximized` の値 (最大化から最小化した窓の `IsZoomed` の読み)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-182 の実装を疑う: (a) で前面が変わったら、前面でない窓に `SW_SHOWMINNOACTIVE` を渡していない (前面の判定 `front_is` か送る種類の選び方)。`reached` が false なのに直後の `windows` で最小化されていれば、読み直しの上限 (`SHOW_SETTLE_MS`) が短い。(b) で `changed` が true なら、送る前の最小化の判定 (`window_geometry` の `minimized`) を疑う。(c) で 7 になれば、最大化を断る判定が紛れ込んでいる。

## 44. 最小化から戻す (restore、D-182)

`restore` が、最小化された許可の窓を前面を変えずに戻し、続く `focus` で前面にでき、最小化でない窓には何も送らず、人が別のアプリを使っている間は 7 (`front_elsewhere`) で断り、自分の `minimize` で前面が移っただけなら断らない (D-230) ことを確かめる。前面を変えないことと、最大化から最小化した窓が最大化に戻るかは、実機のフィクスチャのテスト (`fixture_real_restore_restores_without_changing_foreground`、`fixture_real_restore_from_maximized`) も見る (最大化のまま最小化された窓は最大化に戻り、OS が前面にもすることがある (同じアプリの別の窓が前面のときに確かめた)。D-182、D-231)。ここではメモ帳とタスクバーで見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら、`restore`、`minimize` ((c)、(d)、(e))、`focus` ((a) と (d) の後)、`wait_for` ((d) と (e) の `wait-for`)、`screenshot` (`--title` の指定と `wait-for` に要る。D-152、D-153) が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
入力は送らないが窓を画面に戻す (続く `focus` は前面を変える) ので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開いて (手順 43 の続きなら、43 の後片付けで最大化を解いて最小化したメモ帳を使う)、最大化しない状態で最小化し、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、題名に「タイトルなし」を含むメモ帳の窓が 1 つだけであること、その `minimized` が true であること、`foreground` (端末) を控える。以下の `<題>` は「タイトルなし」。

(a) 端末が前面のまま戻し、続けて前面にする:

```
target/release/ai-cu.exe restore notepad.exe --title <題>
target/release/ai-cu.exe windows
target/release/ai-cu.exe focus notepad.exe --title <題>
```
- [ ] `restore` は終了コード `0`。`restored[0]` の `changed` と `reached` が true、`maximized` が false
- [ ] `windows` のメモ帳の `minimized` が false、`foreground` が準備で控えた端末のまま (前面を変えていない)
- [ ] (人の目) メモ帳が画面に戻り、端末が前面のまま。メモ帳のボタンが点滅しなかった
- [ ] `focus` は終了コード `0` で、メモ帳が前面になった

(b) 最小化でない窓には何も送らない: 人が端末を前面に戻して手を離す。AI は次を打つ:

```
target/release/ai-cu.exe restore notepad.exe --title <題>
```
- [ ] 終了コード `0`。`restored[0]` の `changed` が false、`reached` が true

(c) 人が別のアプリを使っている間は戻さない: AI が `target/release/ai-cu.exe minimize notepad.exe --title <題>` でメモ帳を最小化する (終了コード `0`)。人がメモ帳でも端末でもない窓 (エクスプローラーの窓など) をクリックして前面にし、手を離す。AI は次を打つ (端末から打っても前面は変わらない):

```
target/release/ai-cu.exe restore notepad.exe --title <題>
target/release/ai-cu.exe windows
```
- [ ] `restore` は終了コード `7`、`error.reason` が `front_elsewhere`。`error.detail.window` が人が前面にした窓 (題名なし)、`error.detail.foreground_is_host` が false
- [ ] `windows` のメモ帳の `minimized` が true のまま (何も送っていない)

(d) 自分の `minimize` で前面が移っただけなら戻す (D-230): 操作列は AI が `target/manual-check/s44-d.json` に書く。

```
{"version": 1, "actions": [{"type": "wait", "ms": 5000}, {"type": "minimize", "process": "notepad.exe", "title": "タイトルなし"}, {"type": "restore", "process": "notepad.exe", "title": "タイトルなし"}]}
```

AI は Bash ツールの `run_in_background` で次の 1 本目を打ち (手順 20 と同じく、コマンド文字列そのものに release の起動を直接書く)、打ったことを人に伝える。人はエクスプローラーの窓をクリックして前面にしてから、タスクバーでメモ帳をクリックして戻して前面にし、マウスとキーボードから手を離す (重なりは手前からメモ帳、エクスプローラーで、端末は一番後ろ)。1 本目が終わったら、AI は残りを順に打つ (人は (d) が終わるまで触らない)。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --timeout-ms 300000 > target/manual-check/s44-d-wait.out; echo $? > target/manual-check/s44-d-wait.code
target/release/ai-cu.exe run target/manual-check/s44-d.json
target/release/ai-cu.exe windows
target/release/ai-cu.exe focus notepad.exe --title <題>
```
- [ ] `wait-for` の終了コードが `0` (メモ帳が前面になった)
- [ ] `run` は終了コード `0` (7 の `front_elsewhere` で断らない)。`minimized[0]` と `restored[0]` の `reached` が true
- [ ] `windows` のメモ帳の `minimized` が false、最上位の `foreground` がエクスプローラー (`explorer.exe`) のまま (端末なら準備の重なりが違う。端末が前面なら例外を通らずに戻るので、この手順では何も確かめていない)
- `focus` は 1 回だけ打ち、終了コードが `0` か `11` (`error.reason` が `refused_other_app`) かを記録する (合否にしない。端末でも対象でもない別のアプリ (許可の外。エクスプローラーではない) が前面だった 2026-12-26 の 1 回の測りでは `11` だった。`0` なら D-230 と D-231 の限界を見直す)

(e) 最大化のまま最小化した窓を戻す (D-231): 操作列は (d) の `target/manual-check/s44-d.json` をそのまま使う。人がメモ帳を最大化し、端末を前面に戻す (先に最大化しておかないと、最大化の操作でメモ帳が前面になり `wait-for` が満たされる)。

AI は (d) と同じ形で次の 1 本目を `run_in_background` で打ち、打ったことを人に伝える。人はエクスプローラーの窓をクリックして前面にしてから、タスクバーでメモ帳をクリックして前面にし、マウスとキーボードから手を離す。1 本目が終わったら、AI は残りを順に打つ。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --timeout-ms 300000 > target/manual-check/s44-e-wait.out; echo $? > target/manual-check/s44-e-wait.code
target/release/ai-cu.exe run target/manual-check/s44-d.json
target/release/ai-cu.exe windows
```

続けて人が端末を前面に戻して手を離す。AI は次を打つ:

```
target/release/ai-cu.exe minimize notepad.exe --title <題>
target/release/ai-cu.exe restore notepad.exe --title <題>
target/release/ai-cu.exe windows
```
- [ ] どのコマンドも終了コード `0` (`wait-for` は `s44-e-wait.code`)
- [ ] `run` と一手ずつの `restore` のどちらも、`restored[0]` の `reached` と `maximized` が true
- 2 回の `windows` の最上位の `foreground` を記録する (合否にしない。2026-12-26 は、前半がエクスプローラー、後半が端末のままだった。戻したメモ帳なら前面が移った)。前半の `foreground` が端末なら準備の重なりが違うので、数えずにやり直す

後片付け: 人が端末を前面に戻す。メモ帳が最小化のままなら ((d) と (e) を行わなかったか、途中で止まったとき) AI が `target/release/ai-cu.exe restore notepad.exe --title <題>` で戻す。人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON (`restored[0]` の全部と、(c) の `error` の全部、(d) の `run` の出力と `focus` の終了コードと `error.reason`、(e) の `run`、`minimize`、`restore` の出力と 2 回の `windows` の `foreground`)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-182 の実装を疑う: (a) で前面が変わったら、`SW_SHOWNOACTIVATE` 以外を渡している (実装置の `show_window` の対応)。(a) で 7 の `front_elsewhere` なら、前面の端末が起動した側に数えられていない (`error.detail.foreground_is_host` が false なら D-056 の穴の端末。記録して止まる)。(b) で `changed` が true なら、送る前の最小化の判定を疑う。(c) で 0 になり窓が戻れば、前面の判定 (`host_pids` と対象の pid の比較) を疑う。(d) で 7 の `front_elsewhere` なら、D-230 の記録 (前面の移った先の読みと、最小化の後の入力の有無の比べ) を疑う (人が触っていないかも確かめる)。(e) の前半が 7 の `front_elsewhere` なら (d) と同じ所を疑う。(e) の `maximized` が false なら、準備でメモ帳を最大化していたか (`windows` の `maximized`) を先に確かめる。(e) で前面が移ったかは合否にしない。

## 45. wait_for の or_host (D-199)

`wait-for --foreground --or-host` が、対象の窓か、ai-cu を起動した側の端末のどちらかが前面になったところで満たされ、満たした側を `waited[0].front` (`target` / `host`) で返し、どちらでもない窓が前面のままなら 15 で `unmet` が `foreground` になることを確かめる。手順 40 と違い、端末が前面のまま打つと最初の判定で `host` で満たされる。ai-cu は何も送らない (読むだけ) が、人が前面を移す。
基本の層は手順 0 の設定 (allow に notepad) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら `wait_for` と `screenshot` の両方が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることと、その `hwnd`、`foreground` (端末) を控える。

(d) を最初に打つ (前提の確かめ。端末が前面のまま): AI が次を打つ。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --or-host --timeout-ms 3000
```
- [ ] 終了コード `0`。`waited[0].checks` が 1、`waited[0].front` が `host`、`waited[0].window` がメモ帳の窓 (準備で控えた `hwnd`)
- [ ] `waited[0].note` が、対象の窓は前面でないことと、数秒空けて focus を使う次の手を言う。出力に端末の題名もプロセス名も無い
- [ ] ここで 15 なら、この端末は起動した側に数えられない環境 (Windows Terminal の COM の引き継ぎ、WSL。D-056) か、ai-cu を起動した側を特定できなかった (`host_pids` が空)。message が「起動した側と分かっている窓も前面でない」と、「起動した側に数えられていない」か (特定できなかったとき)「起動した側を特定できない」のどちらかを含むことを記録して止まる ((a) から (c) は行わない)

(a)(b)(c) はどれも、GO の後に人が無関係なアプリ (端末でもメモ帳でもない窓。エクスプローラーの窓など) をクリックして前面にし、AI が `target/release/ai-cu.exe windows` の最上位の `foreground` で端末でもメモ帳でもないことを確かめてから打つ。

(a) 人が端末に戻すと `host` で満たされる: AI は Bash ツールの `run_in_background` で次を打ち (手順 20 と同じく、コマンド文字列そのものに release の起動を直接書く)、打ったことを人に伝える。人は数秒待ってから端末の窓を 1 回クリックする。終わったら AI が出力と終了コードのファイルを読む。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --or-host --timeout-ms 20000 > target/manual-check/s45-a.out; echo $? > target/manual-check/s45-a.code
```
- [ ] 終了コード `0`。`waited[0].front` が `host`、`checks` が 1 より大きい、`waited[0].note` がある
- [ ] 人がマウスを動かしていた間に 6 (`stopped`) にならなかった

(b) 人がメモ帳をクリックすると `target` で満たされる: (a) と同じく `run_in_background` で次を打ち、人は数秒待ってからメモ帳の窓を 1 回クリックする。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --or-host --timeout-ms 20000 > target/manual-check/s45-b.out; echo $? > target/manual-check/s45-b.code
```
- [ ] 終了コード `0`。`waited[0].front` が `target`、`checks` が 1 より大きい、`waited[0].note` が無い

(c) どちらも前面にならなければ 15: 無関係なアプリを前面にしたまま、AI が次を打ち、人は何もしない。

```
target/release/ai-cu.exe wait-for notepad.exe --foreground --or-host --timeout-ms 3000
```
- [ ] 終了コード `15`、`"code":"wait_timeout"`。`error.detail.unmet` が `foreground`、`error.detail.window` がメモ帳の窓
- [ ] message が「起動した側と分かっている窓も前面でない」と `or_host=true` を含み、`hint` が手順 40 の (b) と同じ待ち直しの文

後片付け: 人が端末を前面に戻し、メモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON、(a)(b) の前に `windows` で見た最上位の `foreground` の `process`。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-199 の実装を疑う: (d) で 15 なら上のとおり端末が起動した側に数えられない環境 (または起動した側を特定できなかった) として記録して止まる (実装の誤りではない)。(a) で 15 なら、前面の窓の pid と `host_pids` の照合 (`front_is_host`) を疑う ((d) が通っていれば、人が戻した窓が (d) の端末と同じかを確かめる)。(b) で `front` が `host` なら、対象を先に見る順を疑う。(c) で 0 なら、無関係なアプリが起動した側に数えられている (`windows` の最上位の `foreground` の `process` を記録する)。(a) か (b) で 6 なら、待ちが人のマウスを見ている (D-167 の `sleep_unwatched` を通っていない)。なお、枠が出ていなければ D-233 (待ちだけの実行) でも人のマウスで止まらないので、「6 にならなかった」だけでは D-167 の経路を通ったことは分からない (経路はモックのテストが見る)。

## 46. 入力の届く先の指定 (target、D-226)

操作列の最上位の `target` が、許可済みでも違うアプリの窓には送らずに 7 (`target_mismatch`) で断り、合うアプリの窓には今までどおり届くことを、メモ帳で確かめる。同じアプリの別の窓を hwnd で分けることは、実機のフィクスチャのテスト (`fixture_real_target_blocks_other_window_and_reaches_target`) が見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら `focus` と `type` が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。(a) には、メモ帳でないアプリの名前が `allow.processes` に要る (例 `pw-probe.exe`。起動していなくてよい。`allow.processes` が空ならどの名前でもよい)。無ければ送る前に 4 になるので、設定は書き換えず、(a) を飛ばして記録する。
シェルから一手ずつの `type` を打つと前面が端末のままで、許可の側の 7 (`target_mismatch` ではない) になるので、先頭に `focus` を置いた操作列のファイルを `run` で送る (手順 41、42 と同じ形)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめる。操作列は AI が書く (`<別のアプリ>` は上で確かめた名前):
- `target/manual-check/s46-a.json` は `{"version": 1, "target": {"process": "<別のアプリ>"}, "actions": [{"type": "focus", "process": "notepad.exe"}, {"type": "type", "text": "abc"}]}`
- `target/manual-check/s46-b.json` は同じ操作で、`target` の `process` を `notepad.exe` にしたもの

(a) 許可済みでも違うアプリには送らない:

```
target/release/ai-cu.exe run target/manual-check/s46-a.json; echo "exit=$?"
target/release/ai-cu.exe text --window notepad.exe --type document; echo "exit=$?"
```
- [ ] `run` は終了コード `7`、`error.reason` が `target_mismatch`。`executed` が 1 (`focus` だけ)、`partial` が false
- [ ] `error.detail.window.process` がメモ帳、`error.detail.target.process` が `<別のアプリ>`。`point` と題名は無い
- [ ] メモ帳の本文は変わらない (`text` の結果に `abc` が無い。空の本文で 13 になってもよい)

(b) 合うアプリには届く:

```
target/release/ai-cu.exe run target/manual-check/s46-b.json; echo "exit=$?"
target/release/ai-cu.exe text --window notepad.exe --type document; echo "exit=$?"
```
- [ ] `run` は終了コード `0` で `executed` が 2
- [ ] `text` の結果に `abc` が入っている

(c) 一手ずつの口 (何も送らない):

```
target/release/ai-cu.exe type abc --target notepad.exe --dry-run; echo "exit=$?"
```
- [ ] 終了コード `0`、`dry_run` が true

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、`<別のアプリ>` に使った名前 ((a) を飛ばしたならその旨)、各コマンドの終了コードと出力の JSON ((a) の `error` の全部)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-226 の実装を疑う: (a) が 4 なら `<別のアプリ>` が許可に無い (実装の誤りではない)。(a) が 7 で `reason` が `target_mismatch` でなければ、許可の判定が先に断っている (`message` の `process=` を見る。人の操作で前面が端末に戻った、など)。(a) が 0 でメモ帳に入ったら、キーの枝の届く先の判定 (`Executor::check_target`) が呼ばれていないか、`target` が実行器に渡っていない。(b) が 7 の `target_mismatch` なら、メモ帳の実行ファイル名 (`error.detail.window.process`) と指定の比較 (`target_admits`) を疑う。

## 47. 窓が応答しなかった時間を測る (watch_responding、D-245)

操作列の最上位の `watch_responding` が、本物のアプリの窓を見張って結果を返すこと、見張る窓が無ければ何も送らずに 12 で断ること、範囲の外のしきい値を検証で断ることを、メモ帳で確かめる。固まった長さを正しく測ることは、実機のフィクスチャのテスト (`fixture_real_watch_responding_measures_stall`、`fixture_real_watch_responding_open_gap_and_quiet_window`) が見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。見張りには撮影の許可が要る: `target/release/ai-cu.exe config show` で、`general.capture_enabled` が true で、基本の層の `allow.actions` を書いているなら `screenshot`、`wait`、`focus`、`type` が並んでいることを確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。(c) には、起動していない、メモ帳でないアプリの名前が `allow.processes` に要る (例 `pw-probe.exe`。`allow.processes` が空ならどの名前でもよい)。無ければ 12 の前に 4 になるので、設定は書き換えず、(c) を飛ばして記録する。
(a) は待つだけ、(c) と (d) は何も送らず、メモ帳へ打つのは (b) だけ。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることと、(c) に使うアプリの窓が無いことを確かめる。操作列は AI が書く (`<起動していないアプリ>` は上で確かめた名前):
- `target/manual-check/s47-a.json` は `{"version": 1, "watch_responding": {"process": "notepad.exe"}, "actions": [{"type": "wait", "ms": 1000}]}`
- `target/manual-check/s47-b.json` は `{"version": 1, "watch_responding": {"process": "notepad.exe"}, "actions": [{"type": "focus", "process": "notepad.exe"}, {"type": "type", "text": "abc"}, {"type": "wait", "ms": 1000}]}`
- `target/manual-check/s47-c.json` は `s47-b.json` と同じ操作で、`watch_responding` の `process` を `<起動していないアプリ>` にしたもの
- `target/manual-check/s47-d.json` は `s47-a.json` の `watch_responding` に `"threshold_ms": 9` を足したもの

(a) 待つだけの操作列で測る (入力は送らない):

```
target/release/ai-cu.exe run target/manual-check/s47-a.json; echo "exit=$?"
```
- [ ] 終了コード `0` で `executed` が 1。最上位の `watch_responding` に、メモ帳の `hwnd` と `process`、`threshold_ms` 60 が出る
- [ ] `watch_responding.probes` が 0 でなく、`watched_ms` が 1000 以上。`lost_at_ms` は無い
- [ ] メモ帳は前面にならず、画面の縁の枠も出ない (枠は人に聞く)

(b) 打つ操作の間を測る:

```
target/release/ai-cu.exe run target/manual-check/s47-b.json; echo "exit=$?"
```
- [ ] 終了コード `0` で `executed` が 3。`watch_responding.probes` が 0 でなく、`lost_at_ms` は無い (`unresponsive` の数と長さはアプリと PC の負荷で変わるので、値を記録するだけにする)
- [ ] メモ帳に `abc` が入る (人に聞くか、`target/release/ai-cu.exe text --window notepad.exe --type document` で読む)

(c) 見張る窓が無ければ、何も送らない: (b) の `focus` でメモ帳が前面に残っているので、人が端末を前面に戻して手を離す。AI は次を打つ:

```
target/release/ai-cu.exe run target/manual-check/s47-c.json; echo "exit=$?"
```
- [ ] 終了コード `12`、`error.code` が `window_not_found`。最上位に `executed` と `watch_responding` が無い
- [ ] メモ帳は前面にならず (`target/release/ai-cu.exe windows` の `foreground` が端末のまま)、本文も (b) の後から変わらない (`abc` が 1 つだけ。(b) と同じく読む)

(d) 範囲の外のしきい値 (何も送らない):

```
target/release/ai-cu.exe validate target/manual-check/s47-d.json; echo "exit=$?"
```
- [ ] 終了コード `3`、`issues[0].message` が `watch_responding: ` で始まり、`issues[0].action_index` が null

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、`<起動していないアプリ>` に使った名前 ((c) を飛ばしたならその旨)、各コマンドの終了コードと出力の JSON ((a) と (b) の `watch_responding` の全部)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-245 の実装を疑う: (a) が 4 なら撮影の許可か `allow.processes` が足りない (`error.rule` を見る。実装の誤りではない)。(a) が 7 ならメモ帳が管理者権限で動いている。(a) の `probes` が 0 なら、問い合わせ (`win32::window::responding`) がどれも「確かめられない」になっている。(c) が 4 なら `<起動していないアプリ>` が許可に無い (実装の誤りではない)。(c) が 0 なら、見張る窓が無くても続けている (`Executor::resolve_watched_window`)。

## 48. 打ち始めにフォーカスがあった要素 (typed_into、D-246)

`type` の結果の `typed_into` に、本物のアプリで文字の入った欄が出ること、撮影の許可を切った設定では欄ごと出ないことを、メモ帳で確かめる。要素の取り違えが無いことと、パスワード欄の中身が出ないことは、実機のフィクスチャのテスト (`fixture_real_typed_into_reports_focused_child`) が見る。
(a) は基本の層を手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま使う。撮影の許可が要る: `target/release/ai-cu.exe config show` で、`general.capture_enabled` が true で、基本の層の `allow.actions` を書いているなら `screenshot`、`focus`、`type` が並んでいることを確かめる (撮影の許可が無ければ `typed_into` が出ない。AI は設定を書き換えず、そのまま記録して止まる)。(b) は上書き層を使い、基本の層は書き換えない。
どちらもメモ帳へ打つ実入力なので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめ、次の 2 つを書く:
- `target/manual-check/s48.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe"}, {"type": "type", "text": "abc"}]}`
- `target/manual-check/s48-nocapture.toml` は `version = 1` と、`[general]` の `input_enabled = true` と `capture_enabled = false` だけ

(a) 本文の欄が出る:

```
target/release/ai-cu.exe run target/manual-check/s48.json; echo "exit=$?"
```
- [ ] 終了コード `0` で `executed` が 2。最上位の `typed_into` が 1 件で、`action_index` が 1。`typed_into[0]` に `note` が無い (D-253)
- [ ] `typed_into[0].element.type` が本文の欄の種類 (Windows 11 のメモ帳では `document`)。`name` と `automation_id` は値を記録するだけにする
- [ ] メモ帳に `abc` が入る (人に聞くか、`target/release/ai-cu.exe text --window notepad.exe --type document` で読む)

(b) 撮影の許可を切ると出ない: 人が端末を前面に戻して手を離す。AI は次を打つ:

```
target/release/ai-cu.exe run target/manual-check/s48.json --config=target/manual-check/s48-nocapture.toml; echo "exit=$?"
```
- [ ] 終了コード `0` で `executed` が 2。最上位に `typed_into` のキーが無い
- [ ] メモ帳に `abc` がもう 1 回入る ((a) と同じく読む)

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON ((a) の `typed_into` の全部)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-246 の実装を疑う: (a) で `typed_into` が無いなら撮影の許可が足りない (`Policy::titles_readable`。実装の誤りではない)。`config show` で許可があるのに無いなら、`Executor::run_plans` の記録を疑う。(a) の `element` が null なら、種類や名前の読み (`win32::uia::focused_element`) が失敗している。(a) の種類が本文の欄でなければ、前面化の直後で移る前の要素を読んだ可能性がある (限界。`focus` の後に `wait` を置いて打ち直し、変わるかを記録する)。(b) で `typed_into` が出たら、撮影の許可を見ていない (`Executor::run_plans`)。

## 49. 前面の待ちを長く待つ (retry-for-ms、D-248)

`wait-for --foreground --retry-for-ms` が、1 回分の上限を越えて合計の長さまで待ち直すこと、目印のファイルで途中でも止まること、後の回で人が対象の窓を前面にすると満たされることを確かめる。ai-cu は何も送らない (読むだけ)。
基本の層は書き換えず、上書き層 `target/manual-check/s49.toml` を AI が書く。内容は次だけにする (1 回分が 500 ミリ秒になり、短い時間で何回も区切れる):

```
version = 1

[general]
capture_enabled = true

[limits]
max_duration_ms = 1500
```

基本の層の `allow.actions` を書いているなら `wait_for` と `screenshot` の両方が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。撮影はしない。PC のスリープを挟む待ちは、この手順では確かめない (時計を飛ばすモックのテストが見る)。
(a) と (b) は読むだけで人の操作も要らないので、GO は要らない。(c) は人が前面を移すので、`AI_CU_MANUAL_CHECK=1` のセッションで GO を 1 回もらってから行う。どれも release のパスを文字どおり書く。

準備: AI は `target/release/ai-cu.exe windows` で、前面でなく最小化でもない窓を 1 つ選び (無ければ、人に空の新しいメモ帳を開いて端末を前面に戻してもらう)、その `process` を `<exe>`、`hwnd` を `<n>` として控える。

(a) 合計の長さまで待ち直して 15:

```
target/release/ai-cu.exe wait-for <exe> --hwnd <n> --foreground --retry-for-ms 3000 --config=target/manual-check/s49.toml; echo "exit=$?"
```
- [ ] 終了コード `15`、`"code":"wait_timeout"`。`error.detail.unmet` が `foreground`、`error.detail.window` が選んだ窓
- [ ] `error.detail.timeout_ms` が 3000 以上、`error.detail.checks` が 7 以上 (1 回分だけなら 3 まで)
- [ ] `hint` が手順 40 の (b) と同じ待ち直しの文で、後ろに `--retry-for-ms` で裏で待つ 1 文が付く

(b) 目印のファイルで止まる: AI は、まだ無い名前を `<目印>` に決め (例 `target/manual-check/s49-stop-1`)、Bash ツールの `run_in_background` で次を打つ (コマンド文字列そのものに release の起動を直接書く)。2 秒ほど後に、別の呼び出しで `<目印>` のファイルを作る (中身は空でよい)。終わったら出力と終了コードのファイルを読む。

```
AI_CU_STOP_FILE=<目印> target/release/ai-cu.exe wait-for <exe> --hwnd <n> --foreground --retry-for-ms 20000 --config=target/manual-check/s49.toml > target/manual-check/s49-b.out; echo $? > target/manual-check/s49-b.code
```
- [ ] 終了コード `6`、`"code":"stopped"`。message が目印のファイルを言い、「最大実行時間」を含まない
- [ ] 最上位の `elapsed_ms` が 500 より大きく (後の回で止まった)、20000 より十分小さい (止まった後に待ち直していない)

(c) 後の回で人が前面にすると満たされる: AI は GO の後、`run_in_background` で次を打ち、打ったことを人に伝える。人は数秒おいてから、選んだ窓を 1 回クリックする。終わったら AI が出力と終了コードのファイルを読む。

```
target/release/ai-cu.exe wait-for <exe> --hwnd <n> --foreground --retry-for-ms 60000 --config=target/manual-check/s49.toml > target/manual-check/s49-c.out; echo $? > target/manual-check/s49-c.code
```
- [ ] 終了コード `0`。`waited[0].window` が選んだ窓で、`waited` は 1 件だけ
- [ ] `waited[0].elapsed_ms` が 500 より大きく、打ってから人のクリックまでの長さとおおよそ合う。`waited[0].checks` が 3 より大きい (1 回分だけなら 3 まで)

後片付け: 準備でメモ帳を開いたなら、人が保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON、(b) でファイルを作るまでと (c) でクリックするまでのおおよその長さ。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-248 の実装を疑う: (a) が 4 なら、`error.rule` が `limits.max_duration_ms` のときは上書き層の値が 1250 より小さい (1 回分が確かめる間隔に足りない)、ほかの `rule` なら許可が足りない (どちらも実装の誤りではない)。(a) の `timeout_ms` が 500 前後で `checks` が 3 までなら、打ち直していない (`Executor::execute_foreground_wait` を通っていない)。`timeout_ms` は 3000 以上なのに `checks` が 3 までなら、前の回までの分を足していない (`WaitBefore`)。(a) の `unmet` が `window` なら、窓が閉じたか最小化された (選び直す)。(b) が 15 なら、`<目印>` を作るのが遅かったか、見ている場所が違う (起動したときの作業ディレクトリから解く)。(b) の message が「最大実行時間」なら、時間の上限を停止の要求より先に見ている。(c) が 15 なら前面の判定 (`front_is`) を疑う (クリックの後に `windows` の `foreground` が選んだ窓かを確かめる)。(c) の `elapsed_ms` が 500 までなら、最後の回だけの長さを返している。

## 50. サインアウトの知らせ (end_session、D-252)

`end_session` が、本物のアプリに、サインアウトの問い合わせと知らせを届け、返事と、プロセスが終わったかを返すことを確かめる。隠れた窓に届くことと、拒む・落ちるなどの返事の読みは、実機のフィクスチャのテスト (`fixture_real_end_session_reaches_hidden_window_and_reports_exit`) が見るので、ここでは保存済みの文書だけを開いたメモ帳で見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` と `capture_enabled` が true) のまま行い、(d) だけ上書き層を使う。基本の層の `allow.actions` を書いているなら、`end_session`、`close`、`screenshot` の 3 つが並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
入力は送らないが、(c) はメモ帳のプロセスを終わらせる。メモ帳の窓は同じプロセスのものなので、開いている窓が一緒に閉じる。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、そのことを人に伝えて GO を 1 回もらってから行う。端末は前面のままでよい。撮影はしない。

準備: AI は `target/manual-check/s50.txt` を書く (中身は `abc` だけ)。人は、開いているメモ帳を (保存していない中身を片付けて) 閉じてから、`target/manual-check/s50.txt` をメモ帳で開き、何も打たずに端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が題名に `s50` を含む 1 つだけであることを確かめ (ほかにあれば、人に閉じてもらう)、その `hwnd` を `<n>` として控え、次のファイルを書く:

- `target/manual-check/s50.json` は `{"version":1,"actions":[{"type":"end_session","process":"notepad.exe","hwnd":<n>}]}`
- `target/manual-check/s50-cancel.json` は、同じ操作に `"cancel":true` を足したもの
- `target/manual-check/s50-deny.toml` は `version = 1` と、`[general]` の `input_enabled = true` と `capture_enabled = true`、`[deny]` の `actions = ["close"]` だけ

(a) `--dry-run` は何も送らない:

```
target/release/ai-cu.exe run target/manual-check/s50.json --dry-run; echo "exit=$?"
```
- [ ] 終了コード `0`。`plan[0].steps` に `"step":"end_session"` があり、最上位に `end_session` が無い
- [ ] メモ帳が残っている

(b) `cancel` なら、問い合わせた後に「終わらない」と伝え、メモ帳は残る (GO の後):

```
target/release/ai-cu.exe run target/manual-check/s50-cancel.json; echo "exit=$?"
target/release/ai-cu.exe windows
```
- [ ] 終了コード `0`。`end_session[0]` の `told` が `"cancelled"`、`exited` が false で、`note` が無い
- [ ] `agreed` が true (保存済みの文書だけなので)。違えば、`windows[]` の `reply` ごと記録する
- [ ] `windows` にメモ帳の窓が残っている
- [ ] (人の目) 画面の縁に青い枠が出て、端末が前面のまま

(c) 終わらせる:

```
target/release/ai-cu.exe run target/manual-check/s50.json; echo "exit=$?"
target/release/ai-cu.exe windows
```
- [ ] 終了コード `0`。`end_session[0]` の `agreed` が true、`told` が `"ending"`
- [ ] `exited` が true で `exit_ms` が数。`windows` にメモ帳の窓が無い。残ったら (`exited` が false)、`note` の文と、`windows` にメモ帳が出るかを記録する (アプリの作りによる。実装の誤りとは限らない)

(d) `close` を断った設定では使えない:

```
target/release/ai-cu.exe run target/manual-check/s50.json --config=target/manual-check/s50-deny.toml; echo "exit=$?"
```
- [ ] 終了コード `4`、`"code":"policy_denied"`。`error.rule` が `deny.actions` で、message が `close` と同じ許可が要ると言う。`executed` が無い

後片付け: (c) でメモ帳が残ったら、人が閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON ((b) と (c) の `end_session` の全部)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-252 の実装を疑う: (b) か (c) が 4 なら許可が足りない (`error.rule` を見る。実装の誤りではない)。(b) か (c) が 12 なら `<n>` が古い (`windows` で取り直す)。(b) か (c) が 10 なら、メモ帳が前面で人が触っていた (端末を前面に戻して手を離す)。(b) でメモ帳が終わったら、`cancel` を見ていない (`end_session::run_session`)。(b) の `agreed` が null なら、返事が時間切れか送れていない (`windows[].reply`)。(c) で `told` が null なら、「終わる」を 1 枚にも送れていない (`windows[].end`)。(d) が 12 (メモ帳が (c) で終わっているとき) か 0 (残っているとき) なら、`close` の許可を重ねていない (`Policy::check_action_kind`)。

## 51. 操作列の find (D-254)

`run` の操作列に並べた `find` が、本物のアプリで、その時点の要素を操作の順に `found` へ返すことを、メモ帳で確かめる。要素の矩形と絞り込みが合っていることは、実機のフィクスチャのテスト (`fixture_real_run_find_lists_children_twice`) が見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。`find` には撮影の許可が要る: `target/release/ai-cu.exe config show` で、`general.capture_enabled` が true で、基本の層の `allow.actions` を書いているなら `focus`、`type`、`key`、`screenshot` が、`allow.keys` を書いているなら `ctrl+home`、`end`、`enter` (改行を含む文に掛かる) が並んでいることを確かめる (無ければ 4 になる。`find` という値は無い。AI は設定を書き換えず、そのまま記録して止まる)。
メモ帳へ打つ実入力なので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめ、次の 2 つを書く:
- `target/manual-check/s51-text.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe"}, {"type": "type", "text": "abc\ndef\nghi"}]}`
- `target/manual-check/s51.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe"}, {"type": "key", "keys": "ctrl+home"}, {"type": "find", "process": "notepad.exe", "element": {"focused": true}}, {"type": "key", "keys": "end"}, {"type": "find", "process": "notepad.exe", "element": {"type": "document"}}]}`

(a) 数行を打つ:

```
target/release/ai-cu.exe run target/manual-check/s51-text.json; echo "exit=$?"
```
- [ ] 終了コード `0` で `executed` が 2。最上位に `found` のキーが無い

(b) キーの間で要素を読む: 続けて次を打つ。

```
target/release/ai-cu.exe validate target/manual-check/s51.json; echo "exit=$?"
target/release/ai-cu.exe run target/manual-check/s51.json; echo "exit=$?"
```
- [ ] `validate` が終了コード `0`
- [ ] `run` が終了コード `0` で `executed` が 5。`found` が 2 件で、`action_index` が 2 と 4
- [ ] `found[0].elements` に本文の欄が 1 つ以上あり、`focused` が true。`found[1].elements` の `type` がどれも `document` (Windows 11 のメモ帳の本文の欄の種類)
- [ ] どちらの件も `window.process` がメモ帳で、`truncated` が false、`note` が無い

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON ((b) の `found` の全部)。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-254 の実装を疑う: (b) が 4 なら許可が足りない (`error.rule` を見る。実装の誤りではない)。`found` の件数か `action_index` が違えば、`Executor::find` の記録を疑う。`found[0].elements` が空なら `note` を読む (前面化の直後で、アプリがフォーカスの場所をまだ出していない可能性がある。`focus` の後に `wait` を置いて打ち直し、変わるかを記録する)。`found[1].elements` が空なら、本文の欄の種類が違う (`target/release/ai-cu.exe find --window notepad.exe` で種類を見て記録する)。

## 52. 要素が見えるまで回す scroll (until、D-255)

`until` つきの `scroll` が、本物のアプリで、切られて見えていない要素が見えた所で止まることを、メモ帳の設定の画面で確かめる。止まるノッチ数と矩形が合っていることは、実機のフィクスチャのテスト (`fixture_real_scroll_until_stops_when_button_is_visible`) が見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` が true) のまま行い、設定ファイルは作らない。`until` には撮影の許可も要る: `target/release/ai-cu.exe config show` で、`general.capture_enabled` が true で、基本の層の `allow.actions` を書いているなら `scroll` と `screenshot` が並んでいることを確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
メモ帳の上でホイールを回す実入力なので、`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。クリックと撮影はしない。

準備: 人がメモ帳を 1 つ開いて設定の画面 (歯車のボタン) を出し、下の項目が隠れるまで窓の高さを縮める。端末と重ならない所に置き、端末を前面に戻して手を離す。AI は次で要素を見る:

```
target/release/ai-cu.exe windows; echo "exit=$?"
target/release/ai-cu.exe find --window notepad.exe --limit 200; echo "exit=$?"
```
- [ ] メモ帳の窓が 1 つだけで、`find` に、名前があり、`clipped` か `offscreen` が true で、見えている項目より下にある要素が 1 つ以上ある。その 1 つの名前を `<名前>` とする (同じ名前の要素がほかに無いもの。無ければ、人に窓をさらに縮めてもらう)

回す点 `X,Y` は、設定の項目の並びの上で、選択肢やスライダーの上でない点にする (見えている `text` の要素の `center` など)。`target/manual-check/s52.json` に `{"version": 1, "actions": [{"type": "scroll", "x": X, "y": Y, "clicks": -30, "until": {"process": "notepad.exe", "element": {"name_exact": "<名前>"}, "timeout_ms": 30000}}]}` を書く (X、Y、`<名前>` は実際の値。要素が `offscreen` の間は矩形が動かず、1 ノッチごとに長く待つことがあるので、`timeout_ms` を既定の 10000 より延ばす)。

(a) 見えるまで回す:

```
target/release/ai-cu.exe validate target/manual-check/s52.json; echo "exit=$?"
target/release/ai-cu.exe run target/manual-check/s52.json; echo "exit=$?"
```
- [ ] `validate` が終了コード `0`
- [ ] `run` が終了コード `0` で `executed` が 1。`scrolled` が 1 件で、`action_index` が 0、`clicks` が -1 から -30 の間
- [ ] `scrolled[0].element.name` が `<名前>` で、`clipped` が無く、`offscreen` が true でない。`window.process` がメモ帳
- [ ] 人が見て、`<名前>` の項目が画面に見えていて、通り過ぎていない

(b) もう見えているとき: 続けて同じ `run` をもう 1 回打つ。
- [ ] 終了コード `0` で、`scrolled[0].clicks` が 0。設定の画面が動かない

(c) 向きが逆のとき: 一手ずつで、上の端まで戻してから、さらに上へ回す。

```
target/release/ai-cu.exe scroll 30 --at X,Y; echo "exit=$?"
target/release/ai-cu.exe scroll 5 --at X,Y --until-process notepad.exe --until-name-exact "<名前>"; echo "exit=$?"
```
- [ ] 1 本目が終了コード `0` で、最上位に `scrolled` のキーが無い
- [ ] 2 本目が終了コード `15` で、`error.reason` と `error.detail.stopped_by` が `not_moving`、`error.detail.clicks_sent` が 3 (要素が `offscreen` なら動かない数に数えないので、`limit_reached` と 5)。`partial` が true
- [ ] `error.detail` に `<名前>` とメモ帳の題名が無い

後片付け: 人が設定の画面を閉じ、メモ帳を閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON ((a) と (b) の `scrolled`、(c) の `error` の全部)、(a) で行き過ぎたか。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-255 の実装を疑う: (a) が 4 なら許可が足りない (`error.rule` を見る。実装の誤りではない)。(a) が `not_moving` なら、回す点が項目の並びの上に無い (点を選び直して 1 回だけ打ち直す)。(a) が `timeout` なら、`error.detail` の `clicks_sent` と `elapsed_ms` を記録する (待ちが長いだけで、止まり方の誤りとは限らない)。(a) で見えた所を通り過ぎたなら、落ち着きの待ち (`SCROLL_SETTLE_MAX_MS` など) がこのアプリの滑らかな動きに足りないので、`clicks` と `elapsed_ms` を記録する。(a) が 0 ノッチで成功したなら、別の見えている要素に当たっている (`scrolled[0].element` を見る)。

## 53. 押したままのキーの押下の繰り返し (key_repeat、D-256)

`key_down` と `key_up` の間の `key_repeat` が、本物のアプリで、押しっぱなしの自動の繰り返しとして回数分効くことを確かめる。直前も押されていた印が立つことは、実機のフィクスチャのテスト (`fixture_real_key_repeat_sets_previous_state_bit`) が見る。
基本の層は手順 0 の設定 (allow に notepad) のまま。基本の層の `allow.actions` を書いているなら `focus` と `key` が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。撮影はしない。
送る入力はメモ帳の中のカーソルの移動だけ (手順 41 と同じ形)。

準備: 人が空の新しいメモ帳の窓を 1 つ開き、20 行ほどの文 (1 行に 1 語でよい) を入れてカーソルを先頭に置き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめる。操作列は AI が書く:
- `target/manual-check/s53.json` は `{"version": 1, "actions": [{"type": "focus", "process": "notepad.exe", "title": "メモ帳"}, {"type": "key_down", "keys": "down"}, {"type": "key_repeat", "keys": "down", "repeat": 5, "interval_ms": 60}, {"type": "key_up", "keys": "down"}]}`

AI が次を打ち、人は手を離したまま見ている。

```
target/release/ai-cu.exe validate target/manual-check/s53.json; echo "exit=$?"
target/release/ai-cu.exe run target/manual-check/s53.json; echo "exit=$?"
```
- [ ] `validate` が終了コード `0`
- [ ] `run` が終了コード `0`、`executed` が 4、`focused` にメモ帳。撮影の許可があれば、`typed_into` に `action_index` が 1 と 2 の件が 1 つずつ
- [ ] (人の目) メモ帳のカーソルが先頭から下へ 6 行動いた (7 行目にある。`key_down` の 1 回と `key_repeat` の 5 回)
- [ ] (人の目) 終わった後、カーソルが動き続けない (キーが押されたままになっていない)

後片付け: 人がメモ帳を保存せずに閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON、目で数えたカーソルの行。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-256 の実装を疑う: 動いた数が 6 より少なければ、展開 (`plan::plan` の `Action::KeyRepeat`) か、受け手が遅くてまとめられた押下の数をアプリが見ていない (`interval_ms` を上げて比べる)。動き続けるなら、離し (`key_up` か後始末) が届いていない (人が ↓ を 1 回叩いて離すと止まる)。

## 54. 裏の窓への押下 (background_click、D-260)

`background_click` が、本物のアプリの裏の窓に、前面を変えずに押下を置くことを確かめる。押下と離しが 1 組、正しい座標で届くこと、覆われていても届くこと、子のボタンが押されることは、実機のフィクスチャのテスト (`fixture_real_background_click_` で始まるもの) が見るので、ここでは保存済みの文書だけを開いたメモ帳で、前面が変わらないことと結果の形を見る。押下がメモ帳に効くかは分からない (効かないことも正しい結果)。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` と `capture_enabled` が true) のまま行い、(c) だけ上書き層を使う。基本の層の `allow.actions` を書いているなら、`background_click`、`click`、`screenshot` の 3 つが並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
入力は送らないが、メモ帳の「ファイル」のメニューが開きうる。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。端末は前面のままでよい。

準備: AI は `target/manual-check/s54.txt` を書く (中身は `abc` だけ)。人は、開いているメモ帳を (保存していない中身を片付けて) 閉じてから、`target/manual-check/s54.txt` をメモ帳で開き、何も打たずに、端末と重ならない所に置き、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が題名に `s54` を含む 1 つだけであることを確かめ (ほかにあれば、人に閉じてもらう)、その `hwnd` を `<n>` として控える。`target/release/ai-cu.exe find --window notepad.exe --name ファイル` で、メニューの「ファイル」の `center` を `<x>` と `<y>` として控え (`center` は左上の原点からの画面の座標)、次のファイルを書く:

- `target/manual-check/s54.json` は `{"version":1,"actions":[{"type":"background_click","process":"notepad.exe","hwnd":<n>,"x":<x>,"y":<y>}]}`
- `target/manual-check/s54-deny.toml` は `version = 1` と、`[general]` の `input_enabled = true` と `capture_enabled = true`、`[deny]` の `actions = ["click"]` だけ

(a) `--dry-run` は何も置かない:

```
target/release/ai-cu.exe run target/manual-check/s54.json --dry-run; echo "exit=$?"
```
- [ ] 終了コード `0`。`plan[0].steps` に `"step":"background_click"` があり、最上位に `background_clicked` が無い
- [ ] (人の目) メモ帳のメニューが開かない

(b) 前面を変えずに置く (GO の後):

```
target/release/ai-cu.exe run target/manual-check/s54.json; echo "exit=$?"
target/release/ai-cu.exe windows
target/release/ai-cu.exe shot --out target/manual-check/s54.png --window notepad.exe; echo "exit=$?"
```
- [ ] `run` が終了コード `0`。`background_clicked[0]` の `hwnd` が `<n>`、`x` と `y` が指定どおりで、`receiver` に `hwnd` と `class`、`note` がある
- [ ] `run` が 7 なら `error.reason` を記録する。`other_process_child` か `dpi_scaled` は、このメモ帳には置けないという正しい断りで、何も置いていない
- [ ] (人の目) 画面の縁に青い枠が出て、端末が前面のままで、マウスのカーソルが動かない。`windows` の `foreground` がメモ帳でない (メモ帳が前に出たら、アプリが自分で出たものとして記録する)
- [ ] 撮った画像で、メニューが開いたかを見て記録する (開いても開かなくてもよい)。撮影が 7 (隠れ) なら、メニューか別の窓が重なっているので、人の目で見て記録する

(c) `click` を断った設定では使えない:

```
target/release/ai-cu.exe run target/manual-check/s54.json --config=target/manual-check/s54-deny.toml; echo "exit=$?"
```
- [ ] 終了コード `4`、`"code":"policy_denied"`。`error.rule` が `deny.actions` で、message が `click` と同じ許可が要ると言う。`executed` が無い

後片付け: 人がメニューを閉じ、メモ帳を閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON ((b) の `background_clicked` の全部)、メニューが開いたか。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-260 の実装を疑う: (b) が 4 なら許可が足りない (`error.rule` を見る。実装の誤りではない)。(b) が 12 なら `<n>` が古い (`windows` で取り直す)。(b) が 10 なら、メモ帳が前面で人が触っていた (端末を前面に戻して手を離す)。(b) が 7 の `outside_client` なら、点を取った後に窓が動いた (`find` で取り直す)。(b) でカーソルが動いたら、本物の入力を送っている (`window::post_click` だけのはず)。(c) が 0 なら、`click` の許可を重ねていない (`Policy::check_action_kind`)。

## 55. 窓の点滅 (flash、D-264)

`flash` が、本物のアプリの裏の窓とタスクバーのボタンを点滅させ、前面を変えないこと、点滅の後にタスクバーのボタンの色が残り、窓を前面にすると消えることを、人の目で見る。窓に届く知らせの数と順、前面の窓の点滅、応答しない窓を断ることは、実機のフィクスチャのテスト (`fixture_real_flash_` で始まるもの) が見る。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` と `capture_enabled` が true) のまま行い、設定ファイルは作らない。基本の層の `allow.actions` を書いているなら、`flash` と `screenshot` (`windows` に要る) が並んでいることを `target/release/ai-cu.exe config show` で確かめる (無ければ 4 になる。AI は設定を書き換えず、そのまま記録して止まる)。
入力は送らないが、画面が変わる。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。

準備: 人はメモ帳を 1 つ開き、題名の帯が見えるように端末と重ならない所に置き、タスクバーを見えるようにして、端末を前面に戻して手を離す。AI は `target/release/ai-cu.exe windows` で、メモ帳の窓が 1 つだけであることを確かめ (ほかにあれば、人に閉じてもらう)、その `hwnd` を `<n>`、`foreground` (端末) を控え、次のファイルを書く:

- `target/manual-check/s55.json` は `{"version":1,"actions":[{"type":"flash","process":"notepad.exe","hwnd":<n>,"count":5,"interval_ms":500}]}`

(a) `--dry-run` は何も送らない:

```
target/release/ai-cu.exe run target/manual-check/s55.json --dry-run; echo "exit=$?"
```
- [ ] 終了コード `0`。`plan[0].steps` に `"step":"flash"` があり、最上位に `flashed` が無い
- [ ] (人の目) メモ帳もタスクバーのボタンも点滅しない

(b) 前面を変えずに点滅させる (GO の後):

```
target/release/ai-cu.exe run target/manual-check/s55.json; echo "exit=$?"
target/release/ai-cu.exe windows
```
- [ ] `run` が終了コード `0`。`flashed[0]` の `hwnd` が `<n>`、`count` が 5、`interval_ms` が 500 で、点滅が終わる前に戻る
- [ ] (人の目) 画面の縁に青い枠が出た後、タスクバーのメモ帳のボタンが点滅し、約 5 秒で止まる。題名の帯が点滅して見えたかも記録する (見えなくてもよい)
- [ ] `windows` の `foreground` が、準備で控えた端末のまま

(c) 点滅の後の色 (人の目):

- [ ] 点滅が止まった後、タスクバーのメモ帳のボタンに色が残っているかを記録する
- [ ] 人がメモ帳をクリックして前面にすると、その色が消える

後片付け: 人がメモ帳を閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、各コマンドの終了コードと出力の JSON ((b) の `flashed` の全部)、題名の帯が点滅して見えたか、色が残ったか、前面にして消えたか。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-264 の実装を疑う: (b) が 4 なら許可が足りない (`error.rule` を見る。実装の誤りではない)。(b) が 12 なら `<n>` が古い (`windows` で取り直す)。(b) が 10 の `lead_input` なら、予告の間に人の入力が続いた (手を離してやり直す)。(b) が 0 なのに点滅しなければ、`window::flash` の旗 (`FLASHW_ALL`) と回数を疑う。Windows の設定でタスクバーの点滅を切っていても、ボタンは点滅しない (推定)。点滅が止まらなければ、前面になるまで続ける旗が紛れ込んでいる。

## 56. 管理者権限の窓が前面のときのマウス (D-265)

本物の管理者権限の窓が前面の間、許可された窓の中の点へのマウスの入力を送る前に断り、MCP の `status` でも前もって分かることを確かめる。フィクスチャは通常権限なので、実機のテストでは見られない。
基本の層は手順 0 の設定 (allow に notepad、`input_enabled` と `capture_enabled` が true) のまま行い、設定ファイルは作らない。
一手ずつの `move` が実入力 (カーソルの移動だけで、クリックはしない)。`AI_CU_MANUAL_CHECK=1` のセッションで、release のパスを文字どおり書き、GO を 1 回もらってから行う。

準備: 人はメモ帳を 1 つ開き、端末とも、これから出すタスクマネージャーとも重ならない所に置く。AI は `target/release/ai-cu.exe windows` でメモ帳の `rect` を読み、その中の点を `<x>` と `<y>` に控える。

(a) 管理者権限の窓が前面なら断る (GO の後): 人はタスクマネージャーなど、管理者権限で動く窓を開いてクリックで前面にし、手を離す。AI は次を打つ:

```
target/release/ai-cu.exe move <x> <y>; echo "exit=$?"
```
- [ ] `move` が終了コード `7`、`error.reason` が `elevated_front`、`executed` が 0、`partial` が false。`error.detail.window` が前面の窓で、`point` が無い
- [ ] (人の目) カーソルが動かない

(b) 前もって分かる: (a) の窓を前面にしたまま、AI が MCP の `status` を呼ぶ。

- [ ] `foreground.elevated` が true

(c) 前面を戻すと通る: 人が端末をクリックして前面に戻し、手を離す。AI が MCP の `status` を呼び、(a) と同じ `move` を打つ。

- [ ] `foreground.elevated` が false
- [ ] `move` が終了コード `0`。(人の目) カーソルがメモ帳の中の点へ動く

後片付け: 人がタスクマネージャーとメモ帳を閉じる。

記録する値: 使った release の版 (`target/release/ai-cu.exe --version`)、前面にした窓の種類、各 `move` の終了コードと出力の JSON、`status` の `foreground`。「実施の記録」の節のとおり、手元に日付つきで書く。

結果が違ったときは、D-265 の実装を疑う: (a) が 0 でカーソルが動かないなら、前面の権限を読めていない (`status` の `foreground.elevated` が null なら、読めない前面は断らない決まり。false なら、その窓は管理者権限でない)。(a) が 0 でカーソルが動いたなら、管理者権限の窓が前面でも入力が届いている (D-265 の覆る条件なので記録する)。(a) の 7 に `error.detail.point` があれば、点の下に別の窓が重なっている (窓を離して置き直す)。端末が管理者権限で動いていると ai-cu も管理者権限になり、断らない。

## 結果が違ったとき

- 手順 1 で `dev_mode: true`: この端末に `AI_CU_DEV_FORBID_REAL_INPUT` がある。`Remove-Item Env:AI_CU_DEV_FORBID_REAL_INPUT` で外す
- 手順 7 で終了コード `7`: メッセージの `process=` を見る。メモ帳のプロセス名が `notepad.exe` 以外 (Microsoft Store 版など) なら、その名前を `allow.processes` に足す
- 手順 7 で終了コード `6`: 待ちの間にマウスが動いた。Alt+Tab だけで切り替える
- 手順 7 で文字化けや欠け: 出力の JSON と、入らなかった文字を控えて知らせる
- 手順 45 の (d) で終了コード `15`: message で原因を分ける。「起動した側に数えられていない」なら、この端末は ai-cu を起動した側に数えられない (Windows Terminal の COM の引き継ぎ、WSL。D-056)。「起動した側を特定できない」なら、ai-cu を起動した側のプロセスを特定できなかった (`host_pids` が空)。どちらも `or_host` では端末の前面を待てない環境として記録し、(a) から (c) を行わずに止まる

## AI のセッションから CLI の手順を確かめるとき

TUI の手順 (5 と 13 の本体、14 の TUI の部分、32、35 の TUI の部分) は端末が要るので人が行う。それ以外は、AI のセッションから release の
ai-cu.exe を呼んで確かめられる。開発セッション (このリポジトリ) からは、`/verify` の全手順を通した `target/release/ai-cu.exe` を
パスで呼ぶときだけ hook が通す (D-051)。それも、人が Claude Code を起動したシェルに `AI_CU_MANUAL_CHECK=1` を付けた
セッションに限る (PowerShell なら `$env:AI_CU_MANUAL_CHECK = "1"` の後に `claude`)。通るのはリポジトリの根の release だけなので、根から相対のパスか根の絶対パスを字面で書く。サブエージェントからは通らない (D-219)。実機に触れる一連の手順の前に、人の GO を 1 回もらい、その間は人がマウスとキーボードから
手を離す。別のディレクトリで開いたセッション (hook 無し) に頼む形も使える (2026-10-08 に実施)。そのときの依頼文に書くこと:

- 使うのは release の ai-cu.exe だけ。リポジトリを編集しない、cargo を走らせない
- 実際の設定ファイルは読むだけ。手順 9 と 10 は `--config=` の上書き層 (deny と stop だけを足す。`version = 1` と `[general] input_enabled = true` が要る) で行い、allow を広げる設定は作らない。手順 23 も上書き層で行う (`version = 1`、`[general] capture_enabled = true`、deny だけ)。手順 24 も上書き層で行う (`version = 1`、`[general] capture_enabled = true`、`[mcp] require_approval = ["windows"]` だけ。登録と確認の画面は人が行う)。手順 25 は `guide --setup` と `validate` だけで、設定ファイルを作らない (TUI の左の一覧で fix の場所を探すのは人)。手順 26 は基本の層のまま行い、設定ファイルを作らない (基本の層の `allow.actions` を書いた設定では `wait_stable` / `wait_change` と `screenshot` の両方を並べないと 4 になる。D-153。そのときは記録して止まる)。手順 27 は基本の層のまま行い、設定ファイルを作らない (撮影の許可が要る。実入力は送らない)。手順 28 は確認専用のアプリ pw-probe (`tools/pw-probe`、D-092) で行う。人がビルドし、基本の層の `allow.processes` に `pw-probe.exe` がある (入れたままでよい。無ければ人が TUI で足す) ことを確かめてから、(a) の読み取りは GO 無しで、(b) から (d) は GO をもらって行い、設定ファイルを作らない (`general.password_input` は書かない)。送る文字は無害な 1 文字 (`x`、`a`、`b`、`y`)。読めないアプリでは 4 にならず文字が入るので、先に (a) の `find` で `secret` の `password` が true になることを確かめてから (b) を行う。pw-probe は AI が起動してよい (起動は実入力ではない)。手順 29 は基本の層のまま行い、(d) だけ上書き層 (`version = 1`、`[general] input_enabled = true` と `capture_enabled = true`、`[indicator] sound = true` だけ) を `target/manual-check/` に作る。枠は撮影に写らないので、枠と札の見え方と音は人に聞いて記録する。手順 30 は基本の層のまま行い、設定ファイルを作らない。ignored の段がフィクスチャへ実入力を送るので GO の後に行う。枠と札は撮影に写らないので、人に聞いて記録する。cargo を走らせるので、別のディレクトリのセッションへの依頼には入れず、開発セッションの主エージェントが行う (D-111)。手順 33 は基本の層のまま行い、設定ファイルを作らない。一手ずつの `focus`、`key`、`type` は実入力なので GO の後に行う。IME の表示は撮影では確かめず、人に聞いて記録する (D-131)。17 の新しい項 (ツールチップ。D-142) は基本の層のまま、設定ファイルを作らず、GO の後に行う。手順 35 は TUI を人が開くための上書き層 (`version = 1` と `[general] input_enabled = true` だけ。`target/manual-check/s35-config.toml`) を作り、TUI の部分は人が行う。AI の `run` はメモ帳への実入力なので GO の後に行う。手順 34 は基本の層のまま (a) を行い、(b) から (d) は上書き層 (`version = 1`、`[general] capture_enabled = true` (d は false)、deny だけ) を `target/manual-check/` に作る。入力を送らないので GO は要らない。(c) の窓の配置は人に頼む (D-146)。手順 36 は手順 28 と同じく pw-probe で、基本の層のまま設定ファイルを作らずに行う (`general.password_input` は書かない)。最初の `find` は GO 無しで、(a) から (c) は GO をもらって行う。先に `find` で `secret` の `password` が true になることを確かめてから (a) を行う (読めないアプリでは 4 にならず押してしまう)。pw-probe は AI が起動してよい (D-149)。手順 37 は基本の層のまま、設定ファイルを作らずに行う。入力は送らないが窓の大きさを変えるので GO の後に行い、メモ帳の配置と最大化は人に頼む (D-150)。手順 43 は基本の層のまま、設定ファイルを作らずに行う。入力は送らないが窓を最小化するので GO の後に行い、メモ帳を開くことと最大化は人に頼む (最小化から戻すのは `restore`。D-182)。手順 44 も基本の層のまま、設定ファイルを作らずに行う。窓を戻し `focus` で前面にするので GO の後に行い、メモ帳を開くこと、最小化の準備、(c) で別の窓を前面にすること、(d) でエクスプローラー、メモ帳の順に前面にして手を離すこと、(e) でメモ帳を最大化し、エクスプローラー、メモ帳の順にクリックして前面にし、後半の前に端末を前面に戻すことは人に頼む ((d) と (e) で使う操作列は `target/manual-check/` に書く。D-182、D-230、D-231)。手順 45 も基本の層のまま、設定ファイルを作らずに行う。wait-for は読むだけだが、人が前面を移すので GO の後に行い、メモ帳を開くこと、無関係なアプリを前面にすること、端末かメモ帳をクリックすることは人に頼む (D-199)。手順 38 は基本の層のまま、設定ファイルを作らずに行う (操作列は `target/manual-check/` に書く)。人のクリップボードを書き換えるので、元の中身が失われることを伝えてから GO をもらって行い、履歴の設定の確認、対照のコピー、(c) のマウス、(d) の Win+V の目視は人に頼む (D-157)。手順 48 は基本の層のまま行い、`capture_enabled = false` の確認 (b) だけは `target/manual-check/` の上書き層 (`version = 1`、`[general] input_enabled = true` と `capture_enabled = false` だけ) で行う。どちらもメモ帳への実入力なので GO の後に行い、メモ帳を開くことと、(b) の前に端末を前面に戻すことは人に頼む (D-246)。手順 49 は上書き層 (`target/manual-check/s49.toml`。`version = 1`、`[general] capture_enabled = true`、`[limits] max_duration_ms = 1500` だけ) で行う。(a) と (b) は読むだけなので GO は要らない。(c) は人が前面を移すので GO の後に行い、対象の窓のクリックを人に頼む (D-248)。手順 50 は基本の層のまま行い、(d) だけは `target/manual-check/` の上書き層 (`version = 1`、`[general] input_enabled = true` と `capture_enabled = true`、`[deny] actions = ["close"]` だけ) で行う。入力は送らないが、メモ帳のプロセスが終わり、開いているメモ帳の窓が一緒に閉じるので、GO の後に行い、ほかのメモ帳を閉じることと、用意した文書を開くことは人に頼む (D-252)。手順 51 は基本の層のまま、設定ファイルを作らずに行う (操作列は `target/manual-check/` に書く)。メモ帳への実入力なので GO の後に行い、メモ帳を開くことは人に頼む (D-254)。手順 52 も基本の層のまま、設定ファイルを作らずに行う (操作列は `target/manual-check/` に書く)。メモ帳の上でホイールを回す実入力なので GO の後に行い、メモ帳の設定の画面を出すことと窓を縮めることは人に頼む (D-255)。手順 53 も基本の層のまま、設定ファイルを作らずに行う (操作列は `target/manual-check/` に書く)。メモ帳への実入力なので GO の後に行い、メモ帳を開いて複数行を入れることは人に頼む (D-256)。手順 54 は基本の層のまま行い、(c) だけは `target/manual-check/` の上書き層 (`version = 1`、`[general] input_enabled = true` と `capture_enabled = true`、`[deny] actions = ["click"]` だけ) で行う。入力は送らないが、メモ帳の中へ押下のメッセージを置くので GO の後に行い、用意した文書を開くことと、メモ帳を裏に置くことは人に頼む (D-260)。手順 55 は基本の層のまま、設定ファイルを作らずに行う (操作列は `target/manual-check/` に書く)。入力は送らないが、メモ帳の窓とタスクバーのボタンが点滅するので GO の後に行い、メモ帳を開くこと、点滅と色を見ること、最後にメモ帳をクリックすることは人に頼む (D-264)。手順 56 は基本の層のまま、設定ファイルを作らずに行う。一手ずつの `move` が実入力なので GO の後に行い、管理者権限の窓を前面に出すことと、端末を前面に戻すことは人に頼む (D-265)
- `--dry-run` の無い `run` は手順 6、7、8、9、17、20、26、28 (c)、29、31、35、38、41、42、44 (d) と (e)、46、47、48、50、51、52、53、54、55 だけ (55 は入力を送らないが、`flash` でメモ帳の窓とタスクバーのボタンを点滅させる。54 は入力を送らないが、`background_click` でメモ帳の中へ押下のメッセージを置く。53 は `focus` と、`key_down`・`key_repeat`・`key_up` の `down` でメモ帳のカーソルを動かす実入力。52 は `scroll` でメモ帳の設定の画面を回す実入力で、(c) は `run` を使わないが、一手ずつの `scroll` が実入力。51 は `focus` と `type` でメモ帳へ打ち、`focus` と `key` でメモ帳のカーソルを動かす実入力。50 は入力を送らないが、`end_session` でメモ帳を終わらせる。48 は `focus` と `type` でメモ帳へ打つ実入力。47 は `focus` と `type` でメモ帳へ打つ実入力が (b) だけで、(a) は待つだけ、(c) は送る前に断られる。46 は `focus` と `type` でメモ帳へ打つ実入力で、(a) の `type` は送る前に断られる。41 は `focus` と repeat の `key` でメモ帳のカーソルを動かす実入力。42 は `focus` と `type` でメモ帳へ打つ実入力で、裏で起動する wait-for は読むだけ。38 は `focus`、`clipboard`、`key ctrl+v` でメモ帳へ貼る実入力。35 は TUI を開いたままメモ帳へ送る `run` と、錠を持つための `focus` と `wait` の `run`。17 はメモ帳のボタンの上へ `move` するだけで、クリックしない。26 の `run` は `focus` と画面の待ちだけで、入力は送らない。28 (c) は pw-probe のふつうの欄に Tab を含む `type` を送る標準入力の `run -`。28 の (b) と (d) は `run` ではなく一手ずつの `focus`、`click`、`key`、`type` で、これも実入力。31 は基本の層のまま (allow に notepad) で、設定ファイルを作らずに 2 本の `run` を同時にメモ帳へ送る実入力なので、GO をもらってから行う。33 は `run` を使わないが、28 の (b) と (d) と同じく一手ずつの `focus`、`key`、`type` が実入力。36 も `run` を使わないが、一手ずつの `focus`、`click` (右と左)、`double-click`、`drag` が実入力。37 も `run` を使わないが、一手ずつの `resize` が窓の大きさを変える。43 も `run` を使わないが、一手ずつの `minimize` が窓を最小化する。44 の (a) から (c) も `run` を使わないが、一手ずつの `restore`、`minimize`、`focus` が窓を戻し、最小化し、前面にする。44 (d) と (e) の `run` はメモ帳を最小化して戻すだけで、入力は送らない。(e) の後半は一手ずつの `minimize` と `restore` で、これも入力は送らない。56 も `run` を使わないが、一手ずつの `move` が実入力)。7 と 8 は実行の直前にターンを終え、人の GO を待つ (GO の後、人は枠が出てから約 3 秒 (予告の間) 待って Alt+Tab でメモ帳を前面にし、マウスに触れない)。7 は `sample-with-focus.json` (sample.json の先頭に `focus` を足したもの) を使えば、端末が前面のままで済み、Alt+Tab の合図が要らない (2026-10-09 に実施)
- 手順 2 の前提 (allow に notepad があり、端末と端末を内蔵するエディタが allow に無く deny にある、input_enabled が true、dev_mode が false) が崩れていたら、run 系を走らせずに止まる。allow に `pw-probe` や利用者がふだん使うアプリがあるのは崩れではない
- 画像は全画面を撮らない。手順 12 の画像は寸法だけ調べて消す。メモ帳の内容は `windows` で矩形を取り、その範囲だけ撮って読んでよい
- コマンド、終了コード、出力をそのまま記録し、期待と違っても直さず報告する
- コマンドは Bash ツールで走らせる (PowerShell 5.1 は標準エラーの扱いで終了コードの表示が壊れる)

## 実施の記録

実施の記録 (日時、版、結果、写した値) は、実施した環境が分かるので公開しない。実施した人の手元 (git で管理しない場所) に残す。
