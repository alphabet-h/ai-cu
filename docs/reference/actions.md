# 操作列 JSON (詳細)

README の「操作列 JSON」の詳細。[README に戻る](../../README.md#操作列-json)

文中の `D-xxx` は、[判断の記録](../decisions.md) の番号。

最上位は `{"version": 1, "actions": [...]}`。各操作は `"type"` で種類を表す。未知のフィールド、未知の種類、未知の版は拒否する (終了コード 3)。

| type | フィールド | 説明 |
|------|------------|------|
| `click` | `x`, `y`, `button` (`left` / `right` / `middle`、既定 `left`), `modifiers` (省略可。`ctrl` / `shift` / `alt` の配列) | 移動して押して離す (1 回の `SendInput`)。操作列で次が `type` か `key` なら、その前に 200 ミリ秒待つ (`double_click` も同じ)。`modifiers` があれば修飾キーを押したままクリックする: 修飾キーを正規の順 (ctrl、alt、shift) に押し、クリックし、逆順に離すまでを 1 回の `SendInput` で送る (書いた順に依らない)。修飾キーは前面の窓に届くので、座標の下の窓に加えて前面の窓も許可された窓であること (違えば 7)。操作の種類 `key` の許可にも通し、どの層かの `allow.keys` が空でない設定と、`ctrl` と `alt` の組は断る (4)。同じ値の重複は 3。修飾キーを離し始める前に抑えのキー (未割り当ての仮想キー 0xE8) を押して離す (前面の窓がメニューや入力言語の切り替えに入らないように。D-137) |
| `double_click` | `x`, `y`, `button`, `modifiers` | ダブルクリック。`modifiers` も `click` と同じ |
| `drag` | `from: {x, y}`, `to: {x, y}`, `button`, `steps` (1 から 1000、既定 20), `duration_ms` (既定 300、最大 60000) | 始点で押し、`steps` 回に補間して移動し、終点で離す。各点の下の窓を確かめるので、窓のタイトルバーの drag は、窓がカーソルの後から動く分を見て、1 歩を掴んだ点から進む向きの窓の端までの距離の半分以下にする (1 歩 50 ms ほど。D-132) |
| `move` | `x`, `y` | カーソルの移動 |
| `scroll` | `clicks` (0 以外。正で上または右), `horizontal` (既定 false), `x` と `y` (省略可。組で指定すると先に移動) | 1 クリック = 1 ノッチ (WHEEL_DELTA = 120)。本物のホイールと同じく 1 ノッチずつ、間を 20 ミリ秒空けて送る (100 ノッチで約 2 秒。D-063) |
| `type` | `text`, `interval_ms` (既定 20、最大 1000) | 文字入力。1 文字ずつ送り、文字の間を `interval_ms` だけ空ける。改行は Enter、タブは Tab、その他は `KEYEVENTF_UNICODE` (サロゲートペア対応)。文字は Unicode で送る。IME がオンだと受け手によっては順が乱れたり変換の窓が出たりするので、先に `key` の `imeoff` で切り、打った後に `text` か `shot` で確かめる (改行とタブはキーとして送る。D-133) |
| `key` | `keys` (例 `ctrl+s`, `alt+tab`, `f5`, `shift+left`), `repeat` (既定 1、1〜100), `interval_ms` (既定 50、0〜1000) | 修飾キーを押し、キーを押して離し、修飾キーを逆順に離す (1 回の `SendInput`)。これを `repeat` 回繰り返し、回の間に `interval_ms` 待つ (0 なら待たない)。束ごとに前面の確認などの守りを掛ける。最後の後に 50 ミリ秒待つ。repeat 2 以上の `key` で止まると、失敗の出力に送り終えた回数の `keys_sent` が付く (8 (OS の失敗) のときは keys_sent+1 回目が届いていることがある。画面で確かめてから残りを送る。D-168) |
| `wait` | `ms` (最大 600000) | 待つ。待っている間も緊急停止を確かめる |
| `screenshot` | `path`, `region: {x, y, w, h}` または `window: {process, title?}` (どちらも省略で仮想デスクトップ全体。既定の設定では拒否)、`scale` (0 より大きく 1 以下、または 2 以上 16 以下の整数。既定 1。2 以上は最近傍で各画素を整数倍に拡げる。D-170)、`max_edge` (1 以上。長辺の上限。縮尺は `scale` と `max_edge` / 長辺 の小さい方。省略で上限なし、MCP は既定 1568。拡大は長辺が `max_edge` (無ければ 4096。大きい値も 4096 まで) を超えない整数倍に落ち、元の長辺が既に超えるなら拡大しない。出力の `scale` は実際の値)、`settle` (省略可。`{stable_ms?, threshold?, timeout_ms?}`。既定 300 / 0 / 3000、`timeout_ms` は `stable_ms` 以上 600000 以下。`{}` で既定値) | png に保存する。`window` の矩形は撮る直前に `focus` と同じ探し方で解き、見つからない / 最小化 / 画面の外なら終了コード 12 (許可の外と起動した側の窓、TUI の端末は探さないので、見つからない 12。D-139)。`settle` があれば、撮る前に `wait_stable` と同じ判定で画面が落ち着くのを待ち、最後に撮った画像を保存する (撮り直さない)。`timeout_ms` のうちに落ち着かなくても失敗にせず、そのときの画像を保存する。出力の `screenshots[]` に `settled` (落ち着いたか) と `settle_ms` (待った時間) が入る。一手ずつの `--settle-ms auto` と MCP の `shot.settle_ms: "auto"` は、これを既定値で付ける (D-081) |
| `focus` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列) | 許可されたアプリのウィンドウを前面にする (`windows` に出る窓だけから前面に近い順に探す。許可の外と起動した側の窓は探さず、11 の `not_found`。D-139。ツールチップなどのポップアップらしい窓は、同じく一致する他の窓より後に回す。D-143。`windows` の一覧の最初の一致と違うことがあるので、狙いを確かにするには `title` で絞る。[「安全機能」](safety.md) の名指しの範囲)。`SetForegroundWindow` を 1 回呼ぶだけで、入力は送らず、最小化は復元しない (人が別のアプリを使っていても前面を奪えるため。D-050)。既に前面なら何もしない。人が操作中 (`capture.min_idle_ms`) なら終了コード 10、できなければ 11。前面にしたウィンドウは出力の `focused` に入る (D-050)。`title` の指定は撮影と同じ許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が要り、無ければ検証で 4。そのとき `title` を外して `process` だけで名指しすれば通り、`focused` の `title` は null (D-152) |
| `close` | `process` (実行ファイル名), `title` (必須。題名に含む文字列) | 許可されたアプリのウィンドウに `WM_CLOSE` を 1 回置く (`PostMessageW`。× ボタンと同じ)。入力は送らず、前面も変えないので、前面のガードは掛けない (端末が前面のままでも閉じられる)。対象がダイアログ (保存の確認など) を開いていて無効なら 7 (`reason: target_disabled`。閉じるボタンも押せない状態)、対象 (または対象に所有されたダイアログ) が前面で人が操作中なら終了コード 10 (同じ操作列の ai-cu の入力の後に人の入力が無ければ断らないので、入力の直後に置ける。別の呼び出しの ai-cu の入力は人の操作に数える。D-172)、見つからなければ 12 (許可の外と起動した側の窓は探さないので、これも 12。D-139)。探し方は `focus` と同じで、ポップアップらしい窓は後に回すので、`title` がポップアップ (例 PopupHost) と本体の両方に当たると本体に `WM_CLOSE` が届く (`title` は一意に当たるものにし、`closed` で確かめる。D-143)。閉じるか (保存の確認を出すか) はアプリが決める。出力の `closed` に、閉じようとしたウィンドウと `gone` (1 秒のうちに見える窓から消えたか。破棄とは限らない) と `hidden` (窓が破棄されず同じプロセスのまま隠れただけ。トレイに入るアプリで、プロセスは動いている。正確には 1 秒の間、隠れたまま壊れなかった。後始末に 1 秒より長くかけて壊すアプリも true になりうる) が入る。`hidden` が false でもプロセスが終わったとは限らない (exe の入れ替えや再起動の前に確かめるか人間に聞く) (D-062、D-096)。`title` が必須なので、撮影と同じ許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無ければ `close` は常に検証で 4 (題名を見ずに閉じる手は無い。D-152) |
| `resize` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `width`, `height` (1 以上 16384 以下), `logical` (既定 false = 物理ピクセル), `area` (`client` / `frame`、既定 `client`) | 許可されたアプリの窓の大きさだけを変える (`SetWindowPos` に大きさだけを渡し、左上、前面、Z 順は変えない。相手のスレッドには要求を置くだけで、応答しないアプリでも止まらない)。入力は送らず、前面も変えないので、前面のガードは掛けない (端末が前面のままでよい)。`area: "client"` は中身 (client area)、`"frame"` は見えている枠 (DWM の枠) の大きさで、今の外側との差を足して外側の大きさを逆算する。`logical: true` なら、窓が載っている画面の有効 DPI / 96 で物理に換算する (四捨五入。125% の画面で 1280x720 は 1600x900)。換算後が 16384 を超えれば 3、DPI を読めなければ 8 で、どちらも窓を見つけた後に分かるので `validate` と `--dry-run` では見えない。探し方は `focus` と同じで、`title` を省くとそのプロセスの最前の窓に効く (`resized` の `hwnd` と `title` で確かめる。撮影と同じ許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無ければ `title` の指定は検証で 4 で、`resized` の `title` は null なので `hwnd` で確かめる。D-152)。最小化・最大化の窓は 7 (`reason: minimized` / `maximized`。ai-cu は元に戻さない)、応答しない窓は 7 (`not_responding`。置いた要求が後から効いて重なるので送らない)、無効な窓は 7 (`target_disabled`)、対象 (または対象に所有されたダイアログ) が前面で人が操作中なら 10 (`close` と同じく、同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない。D-172)、見つからなければ 12 (許可の外と起動した側の窓も 12。D-139)、大きさの読みが壊れている (中身か枠が外側より大きい) なら 8 で、どれも何も送らない。送った後は 1 秒まで 50 ミリ秒ごとに読み直し、最後の読みを `resized` に返す。アプリの最小・最大の大きさなどで狙いに届かなくても成功のまま `exact: false` (D-150) |
| `clipboard` | `text` (1 以上 65536 以下の文字。UTF-16 の単位ではなく文字 (`char`) の数) | クリップボードに文字を置く (`CF_UNICODETEXT`)。単独の LF と CR は CRLF にそろえる (既にある CRLF はそのまま)。Win+V の履歴とクラウドの同期から外す印 (`ExcludeClipboardContentFromMonitorProcessing`、`CanIncludeInClipboardHistory`、`CanUploadToCloudClipboard`) を付ける。入力は送らず、前面も変えないので、前面のガードは掛けない。貼るのは続く `key` の `ctrl+v` (その `key` は前面のガードとパスワード欄の判定 (D-090) を通る)。空、上限超え、改行とタブ以外の制御文字は 3。文には `type` と同じ `limits.max_text_len` (CRLF にそろえる前の数) と、改行を含めば `enter`、タブを含めば `tab` のキーの規則も掛かる (4)。人が操作中 (`capture.min_idle_ms`) なら前面によらず 10 で何も置かない。ai-cu 自身の入力の直後も 10 なので、置く順は `[clipboard, click 欄, key ctrl+v]`。別のアプリがクリップボードを開いていれば 50 ミリ秒おきに 1 秒まで試し直し (その間も緊急停止を見る)、開けなければ 8 (`reason: clipboard_busy`。中身は変わらない)。空にした後に置けなければ 8 で `partial` が true (クリップボードは空)。元の中身は戻らない。置いた文は他のアプリから読め、履歴の印を守らない監視アプリもあるので、秘密を置かない。ロック中の扱いは `close` と `resize` と同じ (D-157) |
| `wait_for` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `element` (省略可。`{name?, type?}`。`name` は部分一致、`type` は `find` と同じ種類の名前。どちらかが要る), `text` (省略可。要素の文字列に含む文字列。改行は LF にそろえ、大文字小文字を区別), `absent` (既定 false。true なら無くなるまで), `foreground` (既定 false。true なら対象の窓が前面になるまで。`element` / `text` と一緒に使えない), `trace` (省略可。名前の部分一致の語の配列。1〜8 個、各 1〜100 文字で空白だけは不可。どれかを名前に含む要素 (大文字小文字を無視) の名前の移り変わりを記録する), `timeout_ms` (既定 10000、最大 600000) | 条件がそろうまで待つ (読むだけで何も送らない)。条件は一番細かい指定で決まる: `text` があれば「絞り込みに一致して最初に文字列を持つ要素の文字列が `text` を含む」、無くて `element` があれば「要素が 1 つ以上ある」、どちらも無ければ「ウィンドウが見えている (最小化は無い扱い)」。`absent` はその否定。最初の判定は待たずに行い、満たされなければ 250 ミリ秒の待ちを挟んで確かめ直す (読み取りの時間は待ちに含めない。その間も緊急停止と最大実行時間を見る)。`timeout_ms` のうちに満たされなければ終了コード 15 (`wait_timeout`)。満たされると出力の `waited` に窓と要素 (`center` はそのまま `click` に渡せる) が入る。`absent` が最初の確認で満たされると `note` も付く (D-070)。パスワードの要素 (UIA の IsPassword) は文字列を読まずに飛ばすので、`text` の条件はパスワードの要素の文字列とは一致しない。`absent` と `text` を組むと、パスワードの要素は最初から無いと数えられ、最初の判定で即時に満たされる (パスワード欄の文字列が消えるのは待てない。D-090)。`text` は値 (入力欄の値、文書の本文) を持つ要素だけを見て、値を持たない要素 (名前だけの `list_item` など) は読まない。一致した要素が全部値を持たなければ、時間切れの 15 の `unmet` は `text` で、message の末尾に値を持たない要素の数と次の手が付く (`absent` と組むと含まないと数えて満たされ、`note` は値を持たない要素の専用の文になる)。名前に状態を出すアプリで名前の変化を待つなら、`text` を外して待つ字を `element.name` に入れる (確かめるたびに部分一致で引き直す。D-154)。許可は、撮影の許可 (`capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) と対象のプロセスとクラスに加えて、`allow.actions` / `deny.actions` の `wait_for` も要る (`allow.actions` を書いた設定では `wait_for` と `screenshot` の両方を並べる。撮影の許可が無ければ検証で 4 で、`rule` は撮影を断った軸。D-153)。窓は `windows` に出る窓だけから探し、許可の外 (クラス) と起動した側の窓、TUI の端末は無いと数える (待つと 15、`absent` なら最初の判定で満たされる。実行ファイル名が許可の外なら検証で 4。D-139)。`timeout_ms` は時間の予算 (`max_duration_ms`) に全額数える (D-068)。`foreground: true` は窓の段の条件で、要素を読まずに「対象の窓が前面にある」を待つ (`absent` なら「前面でない」。窓が無い・最小化も前面でないと数える)。前面の窓が対象と同じプロセス (pid が 0 でない) で、対象そのものか、対象が所有するダイアログ (所有者のルートが対象) なら前面と数える (ダイアログが前面のとき、`windows` ではダイアログの方の `foreground` が true になるが、この待ちは満たされる)。`element` / `text` と一緒に付けると形の誤り (3)。満たされると `waited` には対象の窓だけが入り (`element` は無い。ダイアログの題名もプロセスも出さない)、時間切れの 15 の `unmet` は `foreground` (窓が見つからなければ今までどおり `window`) で、message は「最後の判定で対象の窓が前面でない」(`absent` なら「まだ前面」)。待つ間は人のマウスで止めない (人が対象の窓をクリックしに行くため。目印のファイル、MCP の取り消しと標準入力の EOF、最大実行時間は効く)。待ち終えたら (満たされても 15 でも停止でも) 人のマウスの見張りを今のカーソルから始め直し、満たされた後に同じ `run` に入力が続くなら、押されたままのキーとボタンを確かめ直す (押されたままなら 10 の `keys_held`)。focus が断られて人に前面にしてもらうのを待つときに使い、人の操作を待っている間は、時間切れの後に同じ条件で待ち直してよい (「同じ条件で繰り返し待たない」の例外。D-167)。`trace` を付けると、待つ間に名前がどれかの語を含む要素 (条件と同じ窓の中だけ。1 回の読みは 20 要素まで) の名前の移り変わりを、件 `{elapsed_ms, names}` の配列で返す (満たされたら `waited[].trace`、時間切れの 15 なら `error.detail.trace`。停止 (6) や 8 では返さない)。確かめるたびに条件の判定の後で 1 回読み、記録の周期は 250 ミリ秒の待ちに読みを足したもの (条件が要素か文字列なら読み 2 回、`foreground` か窓だけなら 1 回)。件は、名前の並び (木の順。順だけが変わっても数える) か窓の有無か読みの打ち切りが前の件と違うときだけ足す。最初の判定は必ず記録する (ただし同じ run の前の wait_for が予算を使い切っていれば、その件も捨てて `trace_dropped` に数え、trace は空になりうる)。窓が無い・最小化の回は `names: []` と `window_missing: true`、読みが 20 要素で切れたら `truncated: true` (どちらも偽なら出ない)。名前は `tree` と同じく 80 文字を超えたら 79 文字 + 「…」。窓の題名は入れない (窓の根は読みの結果に入れず、その回の題名と同じ名前の要素とタイトルバーも外す)。件は 1 つの wait_for につき 100、1 回の run 全体で 200 まで、名前の文字数の合計は 1 回の run 全体で 20000 までで、超えたら古い方を捨てて、捨てた件の数を `trace_dropped` に出す (捨てたときだけ。run 全体の上限は、同じ run の前の wait_for が残した分を引いた残りで決まる)。条件の読みとは別の読みなので、2 つの読みの間に名前が替わると、条件の判定と最後の件が食い違いうる。終わりの条件が途中の名前で満たされると記録はそこで切れるので、条件の語は完了の印 (途中の名前に含まれない語) にする。読みの失敗は条件の読みと同じ扱い (窓を探し直して無ければその回は窓なし、あれば 8)。`foreground`、`element`、`text`、`absent` のどれとも組める。何も送らない (D-169) |
| `wait_stable` | `region: {x, y, w, h}` または `window: {process, title?}` (`screenshot` と同じ形と検証。どちらも省略で全画面、既定の設定では拒否)、`stable_ms` (既定 300、100 以上 60000 以下)、`threshold` (既定 0。0 以上 1 未満)、`timeout_ms` (既定 10000、`stable_ms` 以上 600000 以下) | 画面が落ち着くまで待つ (何も送らない)。UI Automation に要素を出さないアプリや、描き終わるまでの時間が読めない画面に使う。最初の撮影は待たずに行い (`window` が隠れて見えたときは猶予だけ待つ。D-082)、100 ミリ秒の間を空けて撮り直す (撮影の時間は間に含めない。その間も緊急停止と最大実行時間を見る)。各フレームを長辺 256 以下に縮め、RGB のどれかの差が 16 を超える点の割合を直前のフレームと比べ、その差が `threshold` 以下の比較が `stable_ms` 以上続いたら満たす。`window` の矩形は撮るたびに解き、矩形が前と違えば (移動、大きさの変化) 変わったと数える。撮るたびに `screenshot` と同じ判定 (入力デスクトップ、`window` の解決、領域と全画面の規則、deny のウィンドウ) を通し、当たれば止める (`window` の隠れだけは 50 ms ごとに 500 ms まで解き直してから 7。D-082。ロックやセーバーは 14、`window` が見つからない / 最小化は 12 (許可の外と起動した側の窓も見つからない 12。D-139)、`window` が隠れている、または deny のウィンドウが見えていれば 7 (待つ間に現れても同じ)、領域の規則と全画面の禁止の外れは 4)。`timeout_ms` のうちに満たされなければ 15 (`unmet: stable`)。満たされると出力の `waited` に最後に撮った矩形の `rect` が入る。`waited[].elapsed_ms` は最初の撮影の前の隠れの猶予 (D-082) を含めず、途中の猶予の分だけ `timeout_ms` を超えうる。`timeout_ms` は時間の予算に全額数える (D-081)。許可は、撮影の許可 (`capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) に加えて、`allow.actions` / `deny.actions` の `wait_stable` も要る (`allow.actions` を書いた設定では `wait_stable` と `screenshot` の両方を並べる。撮影の許可が無ければ検証で 4 で、`rule` は撮影を断った軸。D-153) |
| `wait_change` | `region` または `window` (`wait_stable` と同じ)、`threshold` (既定 0.001。0 以上 1 未満)、`timeout_ms` (既定 10000、1 以上 600000 以下) | 画面が変わるまで待つ (何も送らない)。待ち始めの最初のフレームを基準にし、以後のフレームと基準との差が `threshold` を超えたら満たす (直前のフレームとは比べないので、少しずつ変わる画面でも積もれば満たす)。撮り方、間隔、判定、止まり方、許可は `wait_stable` と同じ (`allow.actions` を書いた設定では `wait_change` と `screenshot` の両方を並べる。D-153)。`timeout_ms` のうちに満たされなければ 15 (`unmet: change`)。満たされると `waited` に `rect` と、そのときの基準との差の `changed_ratio` (小数第 4 位まで) が入る。待ち始めに既に変わっていた画面は基準になるので満たされない。狭い `region` では、キャレットの点滅 1 回でも 0.001 を超えうる (`threshold` を上げるか、広く撮る。D-081) |

キーの名前: `a`-`z`、`0`-`9`、`f1`-`f24`、`enter`、`esc`、`tab`、`space`、`backspace`、`delete`、`insert`、`home`、`end`、`pageup`、`pagedown`、`up`、`down`、`left`、`right`、`pause`、`capslock`、`printscreen` (組み込みで拒否)、`kanji` (半角/全角)、`convert` (変換)、`nonconvert` (無変換)、`imeon`、`imeoff`、`plus`、`minus`、`comma`、`period`、`oem1`、`oem2`、`oem3`、`oem4`、`oem5`、`oem6`、`oem7`、`oem8`、`oem102`、テンキーの `add`、`subtract`、`multiply`、`divide`。
IME のキーの別名: `hankaku` と `zenkaku` は `kanji`、`henkan` は `convert`、`muhenkan` は `nonconvert`。IME のキーの反応は IME とアプリに依る (送った後に撮って確かめる。D-131)。IME がオンのとき、`key` で 1 字ずつ送った文字は未確定に入る (`type` の文字が入るかは受け手と文字に依る。D-133)。
修飾キー: `ctrl` (`control`)、`alt`、`shift`、`win` (`super`)。大文字小文字と修飾キーの順序は問わない。
未知のキーの失敗では、`issues[].message` に使える名前が出る (`error.message` は「N 件の問題」のまま。D-131)。

記号のキーの名前は仮想キーを指す (字ではない)。`plus`・`minus`・`comma`・`period` はどの配列でもその記号の刻印のあるキー、`oemN` は配列で字が変わる (下の表)。`plus` は Shift なしでは US で `=`、JIS で `;` を打つので、字の `+` は `shift+plus` か `type` で入れる。組み合わせの中の + のキーは `plus` と書く (`ctrl++` とは書けない)。D-171

| 名前 | 仮想キー | US の字 | JIS (106/109) の字 |
|---|---|---|---|
| `oem1` | VK_OEM_1 0xBA | `;` | `:` |
| `plus` | VK_OEM_PLUS 0xBB | `=` | `;` |
| `comma` | VK_OEM_COMMA 0xBC | `,` | `,` |
| `minus` | VK_OEM_MINUS 0xBD | `-` | `-` |
| `period` | VK_OEM_PERIOD 0xBE | `.` | `.` |
| `oem2` | VK_OEM_2 0xBF | `/` | `/` |
| `oem3` | VK_OEM_3 0xC0 | `` ` `` | `@` |
| `oem4` | VK_OEM_4 0xDB | `[` | `[` |
| `oem5` | VK_OEM_5 0xDC | `\` | `\` (刻印は ¥) |
| `oem6` | VK_OEM_6 0xDD | `]` | `]` |
| `oem7` | VK_OEM_7 0xDE | `'` | `^` |
| `oem8` | VK_OEM_8 0xDF | (無い) | (無い) |
| `oem102` | VK_OEM_102 0xE2 | (無い。ISO の `\`) | `\` (刻印は ろ) |
| `multiply` `add` `subtract` `divide` | テンキー 0x6A 0x6B 0x6D 0x6F | `*` `+` `-` `/` | 同じ |

表の字は Shift なしで打つ字。US は Microsoft の表、JIS は日本語の配列で読んだ文字コード (キートップの刻印が違うものは括弧に添えた)

例:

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

`run` の成功時の出力は `{"ok": true, "executed": <実行した操作の数>, "screenshots": [{"action_index", "path", "x", "y", "width", "height", "scale", "window"?, "settled"?, "settle_ms"?}], "focused": [{"action_index", "hwnd", "process", "title", "helper"}], "closed"?: [{"action_index", "hwnd", "process", "title", "gone", "hidden"}], "waited"?: [{"action_index", "elapsed_ms", "checks", "window"?, "element"?, "note"?, "rect"?, "changed_ratio"?, "trace"?, "trace_dropped"?}], "resized"?: [{"action_index", "hwnd", "process", "title", "area", "logical", "dpi", "requested": {"width", "height"}, "frame": {"x", "y", "w", "h"}, "client": {"x", "y", "w", "h"}, "exact"}], "clipboard"?: [{"action_index", "chars", "lines", "history_excluded"}], "elapsed_ms": ...}` (`clipboard` は `clipboard` があったときだけ出る。`chars` は CRLF にそろえた後の文字数、`lines` は行数、`history_excluded` は履歴と同期から外す印を付けたか (置けたときは常に true)。置いた文そのものは出さない。D-157。`resized` は `resize` があったときだけ出る。`frame` (DWM の枠) と `client` (中身を画面座標に直したもの) は読み直しの最後の読みで、物理ピクセル。`requested` は物理の狙い (`logical` なら換算した後)、`dpi` は窓が載っている画面の有効 DPI (読めなければ null)。`exact` が false なら狙いに届いていないので、`frame` と `client` を実際の大きさとして読む。D-150。`closed` は `close` があったときだけ出る。`gone` は見える窓から消えたか (破棄とは限らない)、`hidden` は窓が破棄されず隠れただけか (トレイに入るアプリ。プロセスは動いている。false でもプロセスが終わったとは限らない。D-096)。`gone` が false なら保存の確認などが出ていることが多い。`screenshots[].settled` と `settle_ms` は `screenshot` に `settle` があったときだけ出る (落ち着いたかと待った時間。D-081。`settle_ms` は最初の撮影の前の隠れの猶予 (D-082) を含めず、途中の猶予の分だけ `timeout_ms` を超えうる)。`waited` は `wait_for`、`wait_stable`、`wait_change` があったときだけ出る。画面の待ち (`wait_stable`、`wait_change`) の項目には、最後に撮った矩形の `rect` (`x`、`y`、`w`、`h`。次の `shot` や `click` の範囲に使える)、`window` で待ったときの `window`、`wait_change` で満たしたときの基準との差の `changed_ratio` が入り、`element` と `note` は出ない (`elapsed_ms` は最初の撮影の前の隠れの猶予を含めない。D-082)。`wait_for` の項目では `rect` と `changed_ratio` は出ず (`trace` は `trace` を付けた `wait_for` だけに出て、`trace_dropped` は捨てた件があったときだけ。件の形と記録の規則は上の表の `wait_for`。D-169)、`window` (`hwnd`、`process`、`title`) と `element` (`find` と同じ形で `center` つき、`text` は無し。`element.focused` は要素がキーボードのフォーカスを持つか (最上位の `focused` (focus で前面にしたウィンドウ) とは別)。要素の条件なら状態 (`toggle` など) も乗る。D-089) は無ければキーごと省く (`absent` でウィンドウ自身が消えたときは `window` が無く、`element` は「ある」で満たされた要素か文字列の条件のときだけ)。`note` は `absent` が最初の確認で満たされたとき (`timeout_ms` 0 は除く) だけ出る注意で、最初の確認で既に無かったことと次に確かめる道具 (windows / find / text) を書く。UI Automation に要素を出さないアプリでの空振りに気づくためのもの (D-070)。`focused` は `focus` で前面にしたウィンドウ。`focused[].title`、`closed[].title`、`resized[].title` は、撮影の許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無いと null (キーは残る)。そのとき `focus` と `resize` の `title` の指定と `close` は 4 (D-152)。`helper` は常駐の `ai-cu mcp` が補助プロセスで前面にしたときだけ true (D-057)、`screenshots[].window` は `window` で指定して撮ったウィンドウ)。最上位の `elapsed_ms` は予告の間 (操作の前に枠を出して待つ間。D-093) を含めず、予告の後から数える。画像の点 (px, py) は画面の (x + px / scale, y + py / scale)。
`--dry-run` の出力は `{"ok": ..., "dry_run": true, "issues": [...], "plan": [{"index", "steps": [...]}], "batches": ..., "screen": {"x", "y", "w", "h"} | null}` で、各操作がどの `SendInput` のバッチと待ちに展開されるかを示す。`clipboard` の手順 (`"step": "clipboard"`) は置く文を出さず、`chars` と `lines` だけを出す (D-157)。

## 失敗したとき撮る 1 枚 (`on_error`)

最上位に `on_error` (省略可) を書くと、操作に入った後の失敗 (失敗の出力の最上位に `executed` が付く失敗) で 1 枚撮り、失敗の出力の最上位の `error_shot` に入れる (D-158)。

```json
{
  "version": 1,
  "actions": [
    { "type": "click", "x": 640, "y": 360 },
    { "type": "key", "keys": "ctrl+s" }
  ],
  "on_error": {
    "screenshot": { "path": "C:\\work\\on-error.png", "window": { "process": "notepad.exe" } }
  }
}
```

- `on_error.screenshot` の項目 (`path`、`region`、`window`、`scale`、`max_edge`、`settle`) と既定、検証は `screenshot` の操作と同じ。撮る窓は呼ぶ側が決める。未知のフィールドは 3
- 検証は操作に入る前に済ませる。撮影の許可 (`general.capture_enabled`、`allow.actions` / `deny.actions` の `screenshot`)、全画面の禁止、保存先 (`capture.save_dirs`。D-075) に当たれば、何も送らずに断る (形の誤りは 3、設定による拒否は 4)。その誤りの `action_index` は null で、文の頭が `on_error.screenshot: `。`settle` の `timeout_ms` は時間の予算 (`max_duration_ms`) に数える
- 撮らない失敗: 操作の前の失敗 (検証、錠、操作の前の判定)、停止の 6 (理由によらない。`cursor_clipped` も)、人が操作中の 10、ロック・セーバーの 14。失敗した操作が region と window の同じ `screenshot` なら撮らない (同じ理由で断られる撮影を繰り返さない)。撮らないときは `error_shot` のキーごと無い。成功でも無い
- 撮る時点は、押したままのキーとボタンを離した後、予告の枠を解く前 (錠は持ったまま)。撮る前に停止の判定 (目印、取り消し、時間の上限、人のマウス) と撮影の守り (入力デスクトップ、窓の解決と隠れの待ち、領域、deny の窓) を通す
- `error_shot` は、撮れたら `{"ok": true, "action_index", "path", "x", "y", "width", "height", "scale", "window"?, "settled"?, "settle_ms"?}` (`screenshots[]` の 1 要素と同じ項目。`action_index` は失敗した操作の添字)、撮れなければ `{"ok": false, "code", "exit_code", "message", "reason"?, "rule"?, "fix"?}`。`screenshots` と `executed` には数えない。元の失敗の `error` は変えない
- `--dry-run` と `validate` の出力は変わらない (on_error の誤りは `issues` に出る)。一手ずつの `--shot-on-error` (CLI) と `shot.on_error: true` (MCP) は、`shot` の指定をそのまま `on_error` に入れる

文字入力の速さについて: アプリ (Windows 11 のメモ帳など) は入力を非同期に処理するので、速く送りすぎると文字を落としたり順序を入れ替えたりする。`type` は既定で 1 文字ずつ 20 ミリ秒の間隔で送る (1 秒あたり約 50 文字)。`interval_ms` を小さくすると速くなるが、受け手によっては文字が欠ける。`ok: true` は、ai-cu がすべての入力を OS に渡せたという意味で、アプリが処理し終えたことまでは保証しない。結果は `screenshot` で確かめる。
入力欄を `click` してすぐ打つと、アプリによっては (gpui など、クリックで移ったフォーカスを次の描画で入力欄に反映するもの) 最初の 1 文字が落ちる。そのため、操作列で `click` / `double_click` の次が `type` か `key` なら、間に 200 ミリ秒待つ (計画に `sleep` として出て、時間の予算に数える。間に `wait` を書けば、その待ちだけにする)。一手ずつの道具を別々に呼ぶときは、呼び出しの間が十分に長いので待たない (D-059)。
