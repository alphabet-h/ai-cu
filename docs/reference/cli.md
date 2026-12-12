# 使い方 (詳細)

README の「使い方」の詳細。[README に戻る](../../README.md#使い方)

文中の `D-xxx` は、[判断の記録](../decisions.md) の番号。

```
ai-cu run <FILE|->            操作列 JSON を実行する (- で標準入力)
ai-cu run <FILE|-> --dry-run  装置に触れず、検証と展開した手順だけを出す
ai-cu validate <FILE|->       操作列 JSON を検証する (装置に触れない)
ai-cu guide                   AI 向けの使い方の手引きの要点版 (Markdown) を出す (規則の節だけ。D-097)
ai-cu guide --full            手引きの全文 (基本の流れ、一手ずつの操作、find と text、操作列 JSON を含む)
ai-cu guide --setup           人間向けの導入の文例 (この実行ファイルのパスを埋める)
ai-cu windows [--include-hidden]
                              許可されたアプリのウィンドウの一覧 (矩形、前面か、前面にできるクリック点。撮影の許可が要る)。--include-hidden で許可済みのプロセスの隠れた窓 (hidden_windows) も返す (読むだけ。D-099)
ai-cu schema                  操作列 JSON の書式を JSON で出す
ai-cu shot --out <PNG> [--region X,Y,W,H] [--window PROCESS [--window-title TEXT] [--window-hwnd N]] [--scale F] [--max-edge N]
                              画面の矩形、または対象のウィンドウを png に撮る (どちらも省略 = 全画面は、既定の設定では拒否)。両方なら --region (画面の座標) は窓の中の撮る範囲で、窓に収まらなければ 12 (reason region_outside_window。D-178)
ai-cu pixel [オプション] X,Y [X,Y ...]
                              画面の点 (物理ピクセルの画面座標、1〜64 個) の色を読み、{"ok": true, "pixels": [{"x", "y", "color": "#RRGGBB"}]} を入力の順で出す (重複もそのまま)。撮影の許可が要り、shot と同じ守り (撮影の許可、ロック、deny.regions、無操作、機密の窓) を点ごとの 1x1 に掛け、どれか 1 点でも断れば何も読まない。オプション (--config=PATH など) は点の前に置く (点の後ろは点として読まれて 2。負の点 -5,7 を受けるため。D-146)
ai-cu find --window PROCESS [--window-title TEXT] [--window-hwnd N] [--name TEXT] [--type TYPE] [--automation-id ID] [--focused] [--limit N]
                              許可されたウィンドウの要素 (UI Automation) を名前・種類・automation_id・フォーカスで探し、矩形と中心点を出す。--automation-id は完全一致 (大文字小文字を区別)、--focused はキーボードのフォーカスを持つ要素だけ (窓の中のフォーカス。前面でない窓でも当たり、複数ありうる。0 件でも成功)。各要素に focused と password (パスワードの要素か。UIA の IsPassword。D-090) と、そのパターンを持つ要素だけ toggle (on / off / indeterminate)、selected (bool)、expanded (expanded / collapsed / partially_expanded / leaf_node) が出る。name は 500 字で切り、切った要素にだけ name_truncated: true が出る (「…」は付けないので、そのまま --name に渡せる。D-102)。要素の中心が祖先 (問い合わせの窓まで。スクロールの器など) か画面の矩形の外なら clipped: true が出る (器に切られて見えていない見込み。真のときだけ出る。押す前に scroll で送って引き直すか shot で確かめる)。親の矩形の外に描かれるが見えている要素 (引き出し、持ち主の窓の下に付け替えられたダイアログ) にも付きうる。矩形を出さない入れ物の下では付かない。offscreen はアプリが出す値で器の外でも false のことがある (D-176)。elements が空なら (--focused の問い合わせを除き)、note の頭に、今の木に無かっただけで無いとは限らないこと (起動や scroll の直後に空になった事例がある。原因は未確認) と、待つなら wait-for、何があるかは tree の文が付く (D-183) (読み取りだけ。撮影の許可が要る。D-089)
ai-cu tree --window PROCESS [--window-title TEXT] [--window-hwnd N] [--depth N] [--limit N] [--all]
                              要素の木を深さで切って、1 行 1 要素の字下げの文字列 (種類 "名前" @x,y。@x,y は center) で出す。center が祖先 (畳んだ祖先も含む) か画面の矩形の外の行は @x,y の後に clipped が付く (find の clipped と同じ意味。D-176)。名前の無い入れ物と画面外は畳む。skipped は読めなかった要素と取れなかった枝の数で、find の skipped と数え方が違う (読み取りだけ。撮影の許可が要る。D-084)
ai-cu text --window PROCESS [--window-title TEXT] [--window-hwnd N] [--name TEXT] [--type TYPE] [--max-chars N]
                              要素の文字列 (文書の本文、入力欄の値) を読む。本文は既定 20000 字で切り、出力の truncated と total_chars (切る前の字数) で分かる (--max-chars で 1〜1000000。D-102)。出力の element には focused と password が出る (状態は出ない。ほかの要素の欄は find の行と同じで、name_truncated を含む (clipped は出ない。D-176))。パスワードの要素 (UIA の IsPassword) は文字列を読まずに飛ばして次の要素へ進み、文字列を持つ要素が無ければ 13 で、飛ばした数を message の末尾に「(パスワードの要素 N 個は読まない)」と添える。値を持たない要素 (名前だけの list_item など) は読まず、一致したが値を持たない要素があれば 13 の message に「(一致した要素 N 個は文字列 (値) を持たない。名前は find で読む)」と添える (読み取りだけ。撮影の許可が要る。D-090、D-154)
ai-cu config show|path|validate            設定の層、場所、検証結果を出す (読み取り専用)
ai-cu mcp [--log PATH]        MCP サーバー (stdio) として待ち受ける。Claude Code や Codex の設定に登録して、道具として呼ぶ (「MCP サーバーモード」)。--log は拡張子 .log のファイルだけ (それ以外は書かずに続ける。D-140)
ai-cu                         引数なし: 設定を編集する TUI (端末のときだけ)。r で操作列 JSON を選んで検証・実行できる

一手ずつの操作 (D-052)。各サブコマンドは 1 操作の操作列として run と同じ経路 (検証、ポリシー、ガード、緊急停止) を通り、出力も run と同じ (`--shot` を付けると、操作、待ち、撮影の 3 操作になり、`executed` は 3。`--settle-ms 0` と `--settle-ms auto` なら 2):
ai-cu click X Y [--button right]           クリック          ai-cu double-click X Y     ダブルクリック
  click と double-click は [--modifiers ctrl,shift,alt] で修飾キーを押したままクリックする (カンマ区切り、繰り返しも可。前面の窓も許可された窓であること。D-137)
  click は [--hold-ms N] で押してから N ミリ秒保って離す (既定 0、最大 10000。超えれば 3。double-click には無い。D-181)
ai-cu drag X1 Y1 X2 Y2 [--steps N]         ドラッグ          ai-cu move X Y             マウスを動かす
ai-cu scroll CLICKS [--at X,Y]             スクロール        ai-cu type TEXT|-          文字を入れる (- で標準入力)
ai-cu key ctrl+s                           キーの組み合わせ  ai-cu focus notepad.exe    ウィンドウを前面にする
  key は [--repeat N] [--interval-ms MS] で同じ組み合わせを N 回 (既定 1、100 まで)、回の間を MS ミリ秒 (既定 50、1000 まで) 空けて送る (D-168)
ai-cu close notepad.exe --title TEXT       ウィンドウを閉じる (WM_CLOSE。前面は変えない)
  focus と close は [--title TEXT] [--hwnd N] で対象を絞る (close の --title は必須。--hwnd は windows の hwnd。D-180)
ai-cu resize PROCESS [--title TEXT] [--hwnd N] --width W --height H [--logical] [--frame]
                                           窓の大きさを変える (既定は物理ピクセルで中身。--logical で論理、--frame で見えている枠。左上と前面は変えない。D-150)
ai-cu minimize PROCESS [--title TEXT] [--hwnd N]
                                           窓を最小化する (入力は送らない。対象が前面なら人の最小化のボタンと同じく前面は次の窓に移り、前面でなければ前面は変えない。D-182)
ai-cu restore PROCESS [--title TEXT] [--hwnd N]
                                           最小化された窓を戻す (入力は送らず、前面は変えない。前面にするのは続く focus。端末か同じアプリが前面のときだけで、他なら 7 の front_elsewhere。D-182)
ai-cu clipboard TEXT|-                     クリップボードに文字を置く (- で標準入力を UTF-8 で読み切る。改行は CRLF にそろえ、Win+V の履歴と同期から外す。元の中身は戻らない。貼るのは key ctrl+v。D-157)
ai-cu wait-for PROCESS [--title TEXT] [--hwnd N] [--name TEXT] [--type TYPE] [--text TEXT] [--absent] [--foreground] [--trace NAME]... [--timeout-ms MS]
                                           条件がそろうまで待つ (ウィンドウ、要素、文字列が出る / 消えるまで。読むだけ。D-068)。--text はパスワードの要素を読まずに飛ばす (D-090)。--text は値を持たない要素を見ないので、名前の変化は --text でなく --name で待つ (確かめるたびに引き直す。D-154)。要素の条件 (--name / --type) で待ったときの waited[].element には、find と同じ clipped が出る (--text の条件では出ない。D-176)。--foreground は対象の窓が前面になるまで (--absent なら前面でなくなるまで) 待つ。--name / --type / --text と一緒に使えず (3)、待つ間は人のマウスで止めない (focus が断られて人に前面にしてもらうとき。D-167)。--trace NAME (繰り返し可。1〜8 個、各 1〜100 文字) は、待つ間に名前がどれかを含む要素の名前の移り変わりを時刻つきで waited[].trace (15 なら error.detail.trace) に返す。終わりの条件は完了の印にする ([「操作列」](actions.md) の wait_for。D-169)
  共通: --shot PATH [--window PROCESS [--window-title TEXT] [--window-hwnd N]] [--region X,Y,W,H] [--scale F] [--max-edge N] [--settle-ms 300|auto] [--shot-on-error] で操作の後に撮る (--window と --region を一緒に渡すと、窓の中の region を撮る。D-178)
        (操作列の screenshot と同じ扱い)。--dry-run で装置に触れない
        --settle-ms auto は固定の待ちの代わりに、画面が落ち着くまで (最長 3000 ミリ秒) 待ってから撮る (screenshot の settle。MCP は shot.settle_ms: "auto"。D-081)
        --shot-on-error は、操作に入った後に失敗したときも同じ指定で 1 枚撮る (MCP は shot.on_error: true。結果は下の失敗の最上位の段の error_shot。D-158)
```

- 共通のオプション `--config=PATH` で、追加の設定ファイルを重ねる。追加の層は deny を足せるが、allow は広げられない
- 窓の名指し (`--window`、`find`、`tree`、`text`、focus / close / resize / minimize / restore / wait-for の対象) は、`windows` に出る窓だけから前面に近い順に探し、ポップアップらしくない窓の中の最初の一致、無ければポップアップらしい窓の中の最初の一致を選ぶ。ポップアップらしい窓 (`WS_EX_NOACTIVATE` か、題名の帯の無いポップアップ。ツールチップなど) は、同じく一致する他の窓より後に回す (D-143)。`windows` の一覧の最初の一致と違うことがあるので、狙いを確かにするとき、ポップアップの中身を読むときは、`--window-title` (focus / close / resize / minimize / restore / wait-for では `--title`。例 PopupHost) で絞る (focus / close / resize / minimize / restore の `--title` は撮影の許可が要り、無ければ 4。そのとき close は使えず、focus / resize / minimize / restore は `--title` を外せば通り、結果の `title` は null。D-152)。同じ題名の窓が複数あれば、`windows` の `hwnd` を `--hwnd` (focus / close / resize / minimize / restore / wait-for) か `--window-hwnd` (`--window` と組む) で渡すと、その窓に限る (process と title にも合う窓だけ。合わなければ見つからないときと同じ。hwnd の指定そのものには撮影の許可は要らない。D-180)。許可の外と ai-cu を起動した側の窓は、あっても見つからないときと同じ結果になる (12、focus は 11 の `not_found`、wait-for は無いと数える)。実行ファイル名が許可の外なら、窓が無くても 4 (D-139。[「安全機能」](safety.md) の名指しの範囲)
- focus / close / resize / minimize / restore / wait-for の対象は位置引数 (`ai-cu close notepad.exe --title メモ`)。`--window` は撮る画像の対象で `--shot` と組む。対象の窓の hwnd は `--hwnd`、`--window-hwnd` は撮る画像の対象 (`--window` と組む。D-180)。対象を `--window` で渡して usage の誤り (2) になったときは、hint がそれを伝える (D-086)
- `windows` の結果の `hidden_allowed` は、`allow.processes` で許可済みのプロセスのうち、動いているが見えるウィンドウが無い (タスクトレイ、非表示、別の仮想デスクトップ) ものの実行ファイル名 (許可に無い名前は出さない)。一覧 (`windows`) が空のときだけ、`hint` が「隠れている」か「許可に無いか、まだ起動していない」かを分けて次の手を言う (D-074)。ただし `--include-hidden` で `hidden_windows` に窓が出て、`hidden_allowed` が空のときは `hint` を出さない (隠れた窓が結果にそのまま出ているため。D-099)。どちらの hint も、見えている窓の持ち主の実行ファイル名が `allow.processes` の名前と違う (exe を写して名前を変えた、など) とその窓は一覧に出ず `other_windows` に数えられることを言う (D-179)
- `windows --include-hidden` (MCP は `include_hidden: true`) のときだけ、結果に `hidden_windows` と `hidden_windows_truncated` が加わる (旗が無ければ、どちらのキーも出ない)。`hidden_windows` は許可済みのプロセスの隠れたトップレベルの窓を Z 順に並べたもので、1 件は `{"hwnd", "process", "class", "title", "state"}`。`state` は `hidden` (見えない) か `cloaked` (見えるが別の仮想デスクトップなどで cloaked)。許可は `windows` と同じ (設定の `allow` / `deny` のプロセスとクラスの規則と、ai-cu を起動した側の除外) で、許可されない窓は出さず数えもしない。最大 200 件で、超えた分は捨てて `hidden_windows_truncated` を true にする。矩形と座標は返さず、隠れた窓は操作 (focus、close、resize、minimize、restore、撮影) の対象にならない。見えているが題名の無い窓やツールウィンドウ、ai-cu 自身の窓 (枠など。別の ai-cu のプロセスの枠も)、OS がスレッドごとに作る IME の窓は出ない。読む間に見え方が変わった窓は、`windows` と `hidden_windows` の両方に出るか、どちらにも出ないことがある。プロセスの制限 (`allow.processes`) が無い設定では、どのアプリの隠れた窓も並び、上限で切られやすい (D-099)
- 標準出力には、結果を 1 つの JSON で出す。成功は `{"ok": true, ...}`、失敗は `{"ok": false, "error": {"code", "exit_code", "message", "hint", "action_index"}}`。`hint` は終了コードごとの次の手。同じ終了コードの中で理由を分けるときは、機械が読む `error.reason` (`focus` の 11 の `not_found` / `minimized` / `closed` / `refused_host_front` / `refused_other_app` / `refused_unknown`、MCP の 7 の `host_unknown`、`close`、`resize`、`minimize`、`restore` の 7 の `target_disabled`、`resize` の 7 の `minimized` / `maximized` (最小化・最大化の窓。`resize` は元に戻さない。最小化は `restore` で戻せる。D-150、D-182)、`resize`、`minimize`、`restore` の 7 の `not_responding` (応答しない窓。要求が後から効いて重なるので送らない。D-150、D-182)、`restore` の 7 の `front_elsewhere` (前面が ai-cu を起動した側でも対象と同じプロセスでもない (前面の窓が無いときも)。人が別のアプリを使っている間は戻さない。何も送っていない。D-182)、8 の `clipboard_busy` (別のアプリがクリップボードを開いたままで、1 秒試し直しても開けない。中身は変わらない。D-157)、10 の `keys_held` (キーかマウスのボタンが押されたまま)、10 の `lead_input` (予告の間に人の入力があった。D-093)、7 の `target_changed` (`type` か、repeat が 2 以上の `key` の途中で前面が別のプロセスに変わった。途中まで送ってある。`key` なら `keys_sent` が送り終えた回数。D-100、D-168)、7 の `off_monitor` (マウスの点がモニターの間の隙間。断った束は送っていない (drag の途中なら途中まで送ってある)。D-151)、7 と 6 の `cursor_clipped` (点がカーソルの動く範囲 (ClipCursor) の外。7 は送る前に断った、6 は送った後に範囲に寄せられて止まった。どちらも人の操作ではない。D-151)、14 の `screensaver` / `other_desktop` / `locked`、12 の `region_outside_window` (撮影の `window` と一緒に渡した `region` が、画面で切り詰めた窓の矩形に収まらない。何も撮っていない。D-178)) を足す。`error.detail` は理由の補足と、ガード・停止・無操作の状況 (D-065): 11 の断られた場合は `set_foreground` (0 か 1)、`foreground_process`、`foreground_is_host`、MCP の補助プロセスを使ったかの `helper` (true / false) とその結果の `helper_result` (`accepted` / `refused` / `timeout` / `failed`、使わなければ null。`failed` のときは理由が `helper_error` に入る。D-057)。7 (フォアグラウンドガード) は対象のウィンドウの `window` (`process`、`class`、`pid`、`hwnd`。入力のガードでは届く先、`focus` では前面にする対象 (前面化の後に対象が開いたダイアログが前面になって断ったときは、そのダイアログ)、`close` では閉じる対象、`resize` では大きさを変える対象、`minimize` では最小化する対象、`restore` では戻す対象 (`front_elsewhere` では前面の窓。題名は入れず、前面の窓が無ければ null。前面が ai-cu を起動した側かの `foreground_is_host` (`focus` の 11 と同じ意味) も入る。端末が前面なのに false なら、起動した側に数えられない端末 (D-056) なので、人間に頼む。D-182)。届く先が無ければ null。`resize` の `minimized` / `maximized` / `not_responding` / `target_disabled` の 7 と、`minimize` と `restore` の `not_responding` / `target_disabled` の 7 には付かない) と、入力のガードのマウスでは点の `point` (`x`、`y`。修飾キーつきのクリックを前面のガードで断ったときは、前面の窓の `window` で `point` は無い。D-137)。7 の `off_monitor` と `cursor_clipped` は `point` と `window: null` で、`cursor_clipped` には範囲の `clip` (`x`、`y`、`w`、`h`。物理ピクセル) を足す (D-151)。撮る矩形に deny のウィンドウが見えていて断ったときは、そのウィンドウの `window` と、見えている部分の外接矩形の `visible` (`x`、`y`、`w`、`h`)。応答しない deny のウィンドウの代わりに OS が出したゴーストで断ったときは、`window` はゴーストのウィンドウ (`class` が `Ghost`) で、`message` の末尾にその旨が付く (D-115)。`window` で撮る対象が別のウィンドウに隠れていて断ったとき (撮影の隠れ) は、覆っている窓の `window`、隠れを見つけた点の `point` (`x`、`y`)、その窓の見えている部分の外接矩形の `visible` (deny の窓と同じ定義。枠と撮る矩形の重なりから、手前の覆いの窓を引く)、`see_through` (その窓が deny の窓の判定 (D-077) で覆いに数えない窓か。真なら 7。同じアプリの付属の窓を数えない例外 (D-142) も、透ける窓には効かない)。`visible` は、窓の一覧が読めない、覆っている窓が一覧に無い、枠と撮る矩形が交わらない、見えている部分が残らないときに省き、`see_through` は前の 2 つのときに省く (どれでも 7 のまま。D-135)。対象と同じアプリが対象の窓と同じスレッドで出した、題名が無いかツールウィンドウの窓 (ツールチップ、メニューなど) は、透けなければ隠れに数えない (設定で拒否された窓は機密の判定で断る。D-142)。パスワード欄かを確かめる間に前面のウィンドウが変わった 7 は、変わった後の前面の窓の `window`。4 (パスワード欄への入力の拒否) は、最初のガードが読んだ前面の窓の `window` (7 と同じ形。D-090)。マウスの 4 (パスワード欄の上の右クリックとパスワード欄へのドロップ) は、読んだ点の `point` (`x`、`y`。右クリックは押す点、ドロップは `drag` の `to`) だけで、`window` は無い (D-149)。6 の利用者のマウスでの停止は `cursor` (読んだカーソル)、`from` と `expected` (直前の移動の線分)、`distance_px` (その線分からの距離)。6 の `cursor_clipped` は、同じ 4 つに範囲の `clip` (`x`、`y`、`w`、`h`) を足す (D-151)。10 (`focus`、`close`、`resize`、`minimize` (前面のとき)、`restore` (前面によらず)) は `idle_ms` と `min_idle_ms`、10 の `keys_held` は押されたままのキーの `keys` (`shift`、`ctrl`、`alt`、`win`) とボタンの `buttons` (`left`、`right`、`middle`、`x1`、`x2`)、10 の `lead_input` は予告の終わりに読んだ無操作の長さの `idle_ms` と、設定の予告の間の `lead_ms`。14 は入力デスクトップの名前の `input_desktop` (読めなければ null)。15 (`wait_for`、`wait_stable`、`wait_change` の時間切れ) は `timeout_ms`、`checks` (確かめた回数。画面の待ちでは撮った回数)、`unmet` (最後の判定で満たされなかった段。`wait_for` は `window` / `element` / `text` / `foreground` (`foreground` は窓はあるが前面でない (`absent` なら前面のまま)。D-167)、`wait_stable` は `stable`、`wait_change` は `change`)、`window` (最後の判定で見た対象のウィンドウ。7 と同じ `process`、`class`、`pid`、`hwnd`。その判定で無ければ null。画面の待ちでは `window` で待ったときだけ値が入る)。`trace` を付けた `wait_for` の 15 には、待つ間の名前の移り変わりの `trace` (件 `{elapsed_ms, names}` の配列。窓が無い回は `window_missing`、読みが切れた回は `truncated`。題名は入れない) と、古い方を捨てたときだけ捨てた件の数の `trace_dropped` も入る (D-169)。画面の待ちの 15 には、最後に撮った矩形の `rect` (`x`、`y`、`w`、`h`) と、最後の比較の差の `last_changed_ratio` (`stable` は直前のフレームとの差、`change` は待ち始めの基準との差。比べる前なら null) も入る (D-081)。16 (別の ai-cu の操作か、人が開いている TUI の終わりを待ちきれなかった。D-147) は待った長さの `waited_ms` (D-113)。12 (`window_not_found`) は、撮影の対象 (`screenshot`、`shot --window`、`wait_stable` と `wait_change` の `window`) のときだけ、最小化か画面の外の窓の `window` (7 と同じ形)。最小化は許可された窓のときだけで、見つからないときは無い (D-135)。許可の外と ai-cu を起動した側の窓は名指しで探さないので、見つからないときと同じく無い (D-139。以前は起動した側の窓を撮ろうとした 7 がその窓の `window` を持った)。題名は入れない。12 の `region_outside_window` では、`window` に画面で切り詰めた窓の矩形の `rect` (`x`、`y`、`w`、`h`) が足され、渡した region の `region` (`x`、`y`、`w`、`h`) も入る (D-178)。設定による拒否 (4 と、許可の外れで断る 7) には、当たった設定のキーの `error.rule` と、人間向けの直し方の `error.fix` を足す (D-079)。`rule` の値は設定のキーそのもの (`general.input_enabled`、`general.capture_enabled`、`general.password_input`、`allow.actions`、`deny.actions`、`allow.keys`、`deny.keys`、`allow.regions`、`deny.regions`、`allow.processes`、`deny.processes`、`allow.classes`、`deny.classes`、`limits.max_actions`、`limits.max_duration_ms`、`limits.max_text_len`、`capture.full_screen`、`capture.save_dirs`。TUI で項目を選んだとき、右の枠の先頭に灰色で出るキーと同じ) で、組み込みのキーの拒否は `builtin`、保存先の形と既存ファイルの規則は `save_path`。値は変えない (名前を変えるときは別名を足す)。`fix` は「許可してよければ、<どこで> の <キー> <変え方>」の形の 1 文で、<変え方> はキーで変わる (allow の一覧なら「に <値> を足す」(修飾キーつきのクリックを `allow.keys` で断ったときは「を空にする」。D-137)、deny の一覧なら「から <値> を外す」、上限 (`limits.*`) なら「を <n> 以上にする」、スイッチ (`general.input_enabled`、`general.capture_enabled`、`general.password_input`、`capture.full_screen`) なら「を true にする」)。<どこで> は断った層で変わる: 基本の層 (人間の設定ファイルの層。コードと過去の判断ログでは floor / 床と呼ぶ) なら TUI (引数なしの起動。左の一覧での場所「<節> > <項目>」を添える) か基本の層の設定ファイルのパス、追加の層ならその層の設定ファイル (`--config` か `AI_CU_CONFIG`)。基本の層の設定ファイルがまだ無いときは、どの層で断っても「設定ファイルがまだ無いので何も許可されていない。端末で ai-cu を引数なしで (--config も AI_CU_CONFIG も付けずに) 起動し、TUI で設定を作る (手順は ai-cu guide --setup)」の別の文になり、設定の場所を引けないときは `fix` を付けない。`builtin`、`save_path`、撮る矩形に deny のウィンドウが見えている 7 (D-077)、プロセス名を読めない窓の `deny.processes` (D-145。床なしの文も出さない) にも `fix` は付けない (設定では直せないか、緩めるよう頼ませない)。AI は `fix` をそのまま人に伝え、設定を書き換えない。`validate` と `--dry-run` の `issues[]` の各項目にも同じ `rule` と `fix` が付き、最上位の `error` の 2 つは最初の問題 (`action_index` と同じ) のもの。`reason`、`detail`、`rule`、`fix` は値があるときだけ出し、既存の項目は変えない (D-056、D-079)。
- 実行器が操作に入った後の失敗 (`run` と一手ずつの操作) では、成功と同じ `executed`、`screenshots`、`focused`、`closed`、`resized`、`minimized`、`restored`、`clipboard`、`elapsed_ms` と、失敗した操作の副作用 (入力、前面化の依頼、`WM_CLOSE`、大きさの要求、最小化と戻す要求、クリップボードを空にしたこと) を一部でも起こしたかの `partial` が、失敗の JSON の最上位に入る (D-065)。失敗した操作が repeat 2 以上の `key` のときだけ、その key で送り終えた回数の `keys_sent` も同じ所に入る (8 (OS の失敗) のときは keys_sent+1 回目が届いていることがある。画面で確かめてから残りを送る。D-168)。`executed` は済んだ操作の数で、失敗した操作の添字 (`action_index`) と等しい。`executed` が無い失敗は、実行器が操作に入る前のもの (引数、設定、検証、装置の用意、画面とカーソルの読み、入力の錠の待ち (6 と 16。D-113)、入力デスクトップと押されたままのキーの確認、予告の間 (6 と、10 の `lead_input`。D-093)) で、何も送っていない。`executed` が 1 以上か `partial` が true なら、`hint` の頭に「actions[0]〜actions[k-1] は実行済み (executed=k)。」(k が 1 なら「actions[0] は実行済み (executed=1)。」、k が 0 なら無し) と、`partial` なら「actions[i] も途中まで行った (partial=true)。」、`keys_sent` が出ていれば「actions[i] の key は keys_sent=n 回送った (打ち直すなら残りの回数だけ)。」(executed が 0 で partial でなければ頭の一文ごと付かない)、続けて「操作ごと打ち直さない。…以下は失敗した actions[i] について: 」(`partial` なら「…以下は actions[i] の止まった所から先について (それより前に起こしたことはそのまま): 」。続く次の手の「何も送っていない」は止まった所から先の話。OS の失敗 (8) では、止まった束も一部だけ届いていることがある) の一文が付き、元の次の手が続く。そのときは操作列を頭から打ち直さず、`windows` や `shot` で状態を見直してから残りを送る
- 操作列に `on_error` があれば、実行器が操作に入った後の失敗の最上位に `error_shot` も入る (D-158)。撮れたら `{"ok": true, ...}` (`screenshots[]` の 1 要素と同じ項目。`action_index` は失敗した操作の添字)、撮れなければ `{"ok": false, "code", "exit_code", "message"}` と、値があるときだけ `reason`、`rule`、`fix`。`screenshots` と `executed` には数えず、元の `error` は変えない。操作の前の失敗 (`executed` が無い失敗)、停止の 6、人が操作中の 10、ロック・セーバーの 14 では撮らず、キーごと無い。一手ずつの操作では `--shot-on-error` (`--shot` が要る) で、`--shot` の指定をそのまま `on_error` に入れる (成功なら今までどおり操作の後に撮り、失敗なら同じ指定で撮る。`--settle-ms auto` は on_error の撮影にも既定の settle を付け、数の待ちは入れない。後ろの撮影そのものが失敗したときは撮り直さない)。書式は [操作列 JSON](actions.md#失敗したとき撮る-1-枚-on_error)
- 人間向けの説明とログは標準エラーに出す。例外は `guide` (Markdown) と `--help`
- AI に使わせるときは、使う側のプロジェクトの CLAUDE.md などに、次のように書いておく:「デスクトップの操作は ai-cu だけで行う。最初に `ai-cu guide` を読む」。`ai-cu guide --setup` は、この実行ファイルのパスを埋めた人間向けの導入の文例 (設定ファイルの場所と、無ければ TUI で作る手順、MCP の登録、CLAUDE.md の文例の CLI 版と MCP 版、Claude Code の権限の例) を出す。設定ファイルは中身を読まず、有無だけを見る。何も書かない
- 座標はすべて物理ピクセルのスクリーン座標 (仮想デスクトップ。スクリーンショットと同じ)。起動時に Per-Monitor V2 の DPI 認識を宣言するので、表示スケーリングの影響を受けない

AI からの典型的な使い方:

```
ai-cu windows                                      # 対象のウィンドウの矩形を知る
ai-cu shot --out shot.png --window PROCESS         # そのウィンドウだけを見る (窓の一部なら --region も一緒に)
ai-cu validate steps.json                          # 実行前に検証する
ai-cu run steps.json                               # 実行する (先頭の focus で対象を前面にしてから送る)
```

画面を見ながら 1 手ずつ進めるとき (押して、撮る):

```
ai-cu focus notepad.exe --shot a.png --window notepad.exe   # 前面にして、そのウィンドウを撮る
ai-cu tree --window notepad.exe                           # 何があるか分からなければ、先に要素の木を見る (行の @x,y は center)
ai-cu find --window notepad.exe --type button              # 押す要素の位置 (center) を UI Automation で取る
ai-cu click 640 360 --shot a.png --window notepad.exe       # クリックして撮る
ai-cu type "こんにちは" --shot a.png --window notepad.exe   # 文字を入れて撮る
ai-cu text --window notepad.exe --type document            # 入った文字列を読んで確かめる
```

ビルドは `cargo build --release`。成果物は `target/release/ai-cu.exe`。対象は x86_64-pc-windows-msvc。
`ai-cu --version` は `ai-cu 0.2.0+g<コミットの先頭 12 桁>` を出す (`0.2.0` は Cargo.toml の `version`)。未コミットの変更がある木で作った release は `.dirty` が付き、git が読めなければ `+unknown`。MCP の serverInfo の `version` も同じ文字列 (D-069)。版の文字列の文法:

```
<version> = <CARGO_PKG_VERSION> "+" <meta>
<meta>    = "g" <hex>{12} [ ".dirty" ] | "unknown"
```

- `<CARGO_PKG_VERSION>`: Cargo.toml の `version` (semver。pre-release の `-rc1` などを付けてもよい。`+` は含めない)
- `g<hex>{12}`: ビルド時の `git rev-parse HEAD` の先頭 12 桁
- `.dirty`: ビルド時に `git status --porcelain --untracked-files=normal` が空でなかった (未コミットの変更か、無視されていない未追跡のファイルがある木で作った。`target/` と `.dev/` は無視されているので数えない)
- `unknown`: `rev-parse` か `status` が失敗した (git が無い、リポジトリでない)

使う側 (MCP の登録や PATH からの呼び出し) には、`~/.cargo/bin/ai-cu.exe` に入れたもの ([README の「導入」](../../README.md#導入) の `cargo install`。開発者は下の `python scripts/install.py`) を使う。`scripts/install.py` は、作業中の release を配置する開発者向けの道具で、動いている MCP サーバーがあっても配置でき (古い版は `ai-cu.old-<時刻>.exe` に改名して残り、次の配置で消える)、サーバーは再接続で新しい版になる。配置は、作業ツリーが clean で、release の印が HEAD と一致するときだけ通る (未コミットの変更、git が読めない、`--version` に印が無い (この変更より前の release)、`.dirty`、`+unknown`、HEAD と違うコミットは断り、条件ごとの次の手を出す)。順は /verify → コミット → `cargo build --release` の打ち直し → `python scripts/install.py` (D-064、D-069)。配置は「.dev/install-log.jsonl」に 1 行ずつ記録される
