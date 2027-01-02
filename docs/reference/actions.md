# 操作列 JSON (詳細)

README の「操作列 JSON」の詳細。[README に戻る](../../README.md#操作列-json)

文中の `D-xxx` は、[判断の記録](../decisions.md) の番号。

最上位は `{"version": 1, "actions": [...]}`。各操作は `"type"` で種類を表す。未知のフィールド、未知の種類、未知の版は拒否する (終了コード 3)。

| type | フィールド | 説明 |
|------|------------|------|
| `click` | `x`, `y`, `button` (`left` / `right` / `middle`、既定 `left`), `modifiers` (省略可。`ctrl` / `shift` / `alt` の配列), `hold_ms` (省略可。押してから離すまで待つミリ秒。既定 0、最大 10000) | 移動して押して離す (`hold_ms` が 0 なら 1 回の `SendInput`)。操作列で次が `type`・`key`・`key_down`・`key_up` なら、その前に 200 ミリ秒待つ (`double_click` も同じ)。`modifiers` があれば修飾キーを押したままクリックする: 修飾キーを正規の順 (ctrl、alt、shift) に押し、クリックし、逆順に離すまでを 1 回の `SendInput` で送る (書いた順に依らない。`hold_ms` が 1 以上なら下の 2 つの束に分かれる)。`hold_ms` が 1 以上なら、「移動、(修飾キーの押下、) ボタンの押下」の束 → `hold_ms` の待ち → 「ボタンの離し (、抑えのキー、修飾キーの離し)」の束に分けて送る (押した瞬間に描き直すアプリで、人の押下に近づける。修飾キーは保つ間も押したまま)。束の間は `drag` と同じ扱いで、待ちの間も緊急停止を見て、止まれば押したボタンを離してからキーを離す (`partial` が真)。離しの束も点の下の窓のガードを通り、断られれば 7 (押したボタンは離してある。前面が管理者権限の窓なら、離しが届いていないことがある。D-265)。パスワード欄の判定 (D-149) は保たない `click` と同じ (右は押す点を読み、左と中は読まない)。待ちは時間の予算に数える (D-181)。修飾キーは前面の窓に届くので、座標の下の窓に加えて前面の窓も許可された窓であること (違えば 7)。操作の種類 `key` の許可にも通し、どの層かの `allow.keys` が空でない設定と、`ctrl` と `alt` の組は断る (4)。同じ値の重複は 3。修飾キーを離し始める前に抑えのキー (未割り当ての仮想キー 0xE8) を押して離す (前面の窓がメニューや入力言語の切り替えに入らないように。D-137) |
| `double_click` | `x`, `y`, `button`, `modifiers` | ダブルクリック。`modifiers` も `click` と同じ (`hold_ms` は無い。書けば未知のフィールドで 3。D-181) |
| `drag` | `from: {x, y}`, `to: {x, y}`, `button`, `steps` (1 から 1000、既定 20), `duration_ms` (既定 300、最大 60000), `keys_before_release` (省略可。終点で離す直前に送るキー 1 組。例 `esc`) | 始点で押し、`steps` 回に補間して移動し、終点で離す。各点の下の窓を確かめるので、窓のタイトルバーの drag は、窓がカーソルの後から動く分を見て、1 歩を掴んだ点から進む向きの窓の端までの距離の半分以下にする (1 歩 50 ms ほど。D-132)。`keys_before_release` (`key` の `keys` と同じ書き方の 1 組) があれば、終点に着いて 50 ミリ秒待った後、前面の窓へそのキーを押して離すまでを 1 回の `SendInput` で送り、50 ミリ秒待ってからボタンを離す (引いている途中の Esc など)。Alt を含む組は 3。操作の種類 `key` の許可とキーの規則にも通し、断れば何も送らずに 4。キーの直前に、`key` と同じ前面のガード (7) とパスワード欄の判定 (4。時間切れは 8) を通す。そこで断ったときはキーを送らず、押したボタンを終点で離す (`partial` が真。前面が管理者権限の窓なら、離しが届いていないことがある。D-268) ので、引きは取り消されずドロップとして働きうる。アプリが引きを取り消したかは結果に返さないので、`shot` か `find` で確かめる (D-239) |
| `move` | `x`, `y` | カーソルの移動 |
| `scroll` | `clicks` (0 以外。正で上または右), `horizontal` (既定 false), `x` と `y` (省略可。組で指定すると先に移動), `until` (省略可。`{process, title?, hwnd?, element, timeout_ms?}`) | 1 クリック = 1 ノッチ (WHEEL_DELTA = 120)。本物のホイールと同じく 1 ノッチずつ、間を 20 ミリ秒空けて送る (100 ノッチで約 2 秒。D-063)。`until` を書くと、要素が見えるまで 1 ノッチずつ回して止める (`clicks` は向きと上限。結果は出力の `scrolled`。許可は `scroll` と撮影の両方。見えないまま止まると 15)。読み方は下の [要素が見えるまで回す](#要素が見えるまで回す-scroll-の-until) (D-255) |
| `type` | `text`, `interval_ms` (既定 20、最大 1000) | 文字入力。1 文字ずつ送り、文字の間を `interval_ms` だけ空ける。改行は Enter、タブは Tab、その他は `KEYEVENTF_UNICODE` (サロゲートペア対応)。文字は Unicode で送る。IME がオンだと受け手によっては順が乱れたり変換の窓が出たりするので、先に `key` の `imeoff` で切り、打った後に `text` か `shot` で確かめる (改行とタブはキーとして送る。D-133) |
| `key` | `keys` (例 `ctrl+s`, `alt+tab`, `f5`, `shift+left`), `repeat` (既定 1、1〜100), `interval_ms` (既定 50、0〜1000) | 修飾キーを押し、キーを押して離し、修飾キーを逆順に離す (1 回の `SendInput`)。これを `repeat` 回繰り返し、回の間に `interval_ms` 待つ (0 なら待たない)。束ごとに前面の確認などの守りを掛ける。最後の後に 50 ミリ秒待つ。repeat 2 以上の `key` で止まると、失敗の出力に送り終えた回数の `keys_sent` が付く (8 (OS の失敗) のときは keys_sent+1 回目が届いていることがある。画面で確かめてから残りを送る。D-168) |
| `key_down` / `key_up` | `keys` (修飾キーを含まない 1 キー。例 `enter`、`a`。未知のフィールドは 3) | `key_down` はキーを押したままにし、`key_up` で離す。間に別の打鍵 (`type` など) を送れる (例 `[key_down enter, type "a", key_up enter]`)。run (CLI と MCP の操作列) の中だけで、一手ずつのサブコマンドと道具には無い。手順: `key_down` は押下 1 つの束で後の待ちは無く、`key_up` は離し 1 つの束と、`key` と同じ 50 ミリ秒の待ち。検証 (送る前に 3。`action_index` は断った操作): 修飾キーつき (`ctrl+a`) と修飾キーそのもの (`shift`) / 押したままでないキーの `key_up` / 同じキーの重ねた `key_down` / 同時に 4 キーを超える押したまま / 操作列の終わりまでに離していないキー (`action_index` はその `key_down`) / 押したままの間の、同じキーの押下 (`key` の主キー、`type` の改行 (Enter) とタブ (Tab)。重ねて送るなら下の `key_repeat`)、Alt を含む `key` (`alt+tab` など)、`focus`・`close`・`resize`・`minimize`・`restore`・`end_session`・`background_click`・`flash`・`click`・`double_click`・`drag`。`move`・`scroll`・待ち・`screenshot`・`clipboard` は書ける。許可: 操作の種類は `key` (`allow.actions` / `deny.actions` の `key` が掛かる)。`deny.keys` / `allow.keys` と組み込みの拒否は `key_down` のキーに 1 キーの組み合わせとして掛かり (4)、`key_up` には掛けない (離すのは安全側)。届く先の固定: 押したままの間 (`key_down` から `key_up` まで) のキーの束は、`key_down` のときの前面のプロセスにだけ送り、別のプロセスの窓が前面になれば 7 (`target_changed`。操作の切れ目でも途中でも。hint は押したままの文)。離しだけの束 (`key_up`) にはパスワード欄の判定を掛けない。後始末: run の成功・失敗・停止のどれでも押したままのキーを離す。押したままの間に止まると、失敗の出力の最上位に離したキーの名前の `released_keys` が入り、hint の頭に「押したままは途切れた (後始末で離した: …)。続けるなら、残りの操作の先頭に key_down を足して送る」が付く (残りに `key_repeat` があれば、回数の数え方の一文も。下の行)。後始末の離しの直前の前面が管理者権限の窓なら、止まった理由を問わず、頭の一文は「離す入力を送ったが、届いていないことがある」に替わる (`released_keys` は離す入力を送ったキーの名前で、届いたことは示さない。D-265、D-268)。限界: 止まったときの離しは前面のガードを通さずその時の前面に届く (押したキー自身やアプリの動きで前面が移ると、離しは移った先に届く)。プロセスの強制終了と panic では離せない。D-189 |
| `key_repeat` | `keys` (`key_down` で押したままの 1 キー), `repeat` (送る押下の数。既定 1、1〜100), `interval_ms` (それぞれの押下の前に待つミリ秒。既定 50、0〜1000) | 押したままのキーの押下だけを、離しを挟まずに `repeat` 回送る。受け手には、押しっぱなしの自動の繰り返し (直前も押されていた印の立った押下) として届く (例 `[key_down up, key_repeat up ×10, key_up up]` は押下 11 回と離し 1 回)。run の中だけで、一手ずつのサブコマンドと道具には無い。待ちは回の間ではなく押下の前なので、`key_down` の直後も、続けて書いた 2 つの `key_repeat` の境目も同じ間隔になる。0 なら待たない。最後の押下の後は待たない。検証 (送る前に 3): 押したままでないキー (前に `key_down` が無い、`key_up` の後、別のキー)、修飾キーつきと修飾キーそのもの。同時に押したままのどのキーでも繰り返せる。許可は `key` で、`deny.keys` / `allow.keys` と組み込みの拒否も `key_down` と同じに掛かる (4)。押下 1 つごとに停止と前面のガードと届く先の固定を通し、別のプロセスの窓が前面になれば 7 (`target_changed`)。repeat 2 以上で止まると、`key` と同じく `keys_sent` が付く。続けるときの数え方: 残りの先頭に足す `key_down` の押下も 1 回と数え、同じキーの、`key_up` より前にある最初の `key_repeat` の残りの回数を 1 減らす (1 なら省く。`key_up` より前に無ければ減らさない)。限界: `wait_for`、`find`、`screenshot` などの間は繰り返しが止まる (押したままではある)。間隔には束ごとの守りの時間が加わり、正確な周期は保証しない。パスワード欄の判定は、その `key_repeat` の最初の押下の前と、Tab か Enter の押下の後の次の押下の前だけなので、他のキーの繰り返しの途中でアプリが自分でフォーカスをパスワード欄へ移しても、同じ `key_repeat` の中では見ない。受け手が遅いと、OS が押下を 1 つのメッセージにまとめて数を増やすことがある。同じプロセスの別の窓へフォーカスが移っても止めず、続きはそこへ届く。押したままの間に人が同じキーを叩いて離すと、OS の側では離れた状態になり、続きの最初の押下に印が立たない見込み (推定。確かめていない)。D-256 |
| `wait` | `ms` (最大 600000) | 待つ。待っている間も緊急停止を確かめる。待ちの合計は `limits.max_duration_ms` − 1000 まで (既定の設定で 599000)。超えると 4 で、`hint` が縮める量を言う (D-210) |
| `screenshot` | `path`, `region: {x, y, w, h}` と `window: {process, title?, hwnd?}` (`hwnd` は `windows` の hwnd。process (と title) にも合う窓だけ。D-180。`region` と `window` のどちらか一方か両方。どちらも省略で仮想デスクトップ全体。既定の設定では拒否。両方なら `region` (画面の座標) は窓の中の撮る範囲。D-178)、`scale` (0 より大きく 1 以下、または 2 以上 16 以下の整数。既定 1。2 以上は最近傍で各画素を整数倍に拡げる。D-170)、`max_edge` (1 以上。長辺の上限。縮尺は `scale` と `max_edge` / 長辺 の小さい方。省略で上限なし、MCP は既定 1568。拡大は長辺が `max_edge` (無ければ 4096。大きい値も 4096 まで) を超えない整数倍に落ち、元の長辺が既に超えるなら拡大しない。出力の `scale` は実際の値)、`settle` (省略可。`{stable_ms?, threshold?, timeout_ms?}`。既定 300 / 0 / 3000、`timeout_ms` は `stable_ms` 以上 600000 以下。待ちの合計の上限は `wait` の行。`{}` で既定値) | png に保存する。`window` の矩形は撮る直前に `focus` と同じ探し方で解き、見つからない / 最小化 / 画面の外なら終了コード 12 (許可の外と起動した側の窓、TUI の端末は探さないので、見つからない 12。D-139)。`window` と `region` が両方あれば、撮るのは `region` で、窓の守り (追従、隠れ、許可) はそのまま掛かる。隠れは `region` の中だけを見て、領域と全画面の規則と deny のウィンドウの判定も `region` に掛ける。`region` が窓の矩形 (画面で切り詰めたもの) に収まらなければ、撮らずに 12 (`reason: region_outside_window`。`error.detail.window.rect` が今の窓の矩形)。画面の外にはみ出す `region` は、`window` と一緒でも検証の形の誤り (3)。出力の `screenshots[]` の `window` は撮った窓で、矩形は `region` (D-178)。`settle` があれば、撮る前に `wait_stable` と同じ判定で画面が落ち着くのを待ち、最後に撮った画像を保存する (撮り直さない)。`timeout_ms` のうちに落ち着かなくても失敗にせず、そのときの画像を保存する。出力の `screenshots[]` に `settled` (落ち着いたか) と `settle_ms` (待った時間) が入る。一手ずつの `--settle-ms auto` と MCP の `shot.settle_ms: "auto"` は、これを既定値で付ける (D-081) |
| `focus` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`windows` の hwnd。process (と title) にも合う窓だけ。D-180) | 許可されたアプリのウィンドウを前面にする (`windows` に出る窓だけから前面に近い順に探す。許可の外と起動した側の窓は探さず、11 の `not_found`。D-139。ツールチップなどのポップアップらしい窓は、同じく一致する他の窓より後に回す。D-143。`windows` の一覧の最初の一致と違うことがあるので、狙いを確かにするには `title` で絞り、同じ題名の窓が複数なら `hwnd` で選ぶ。[「安全機能」](safety.md) の名指しの範囲)。`SetForegroundWindow` を 1 回呼ぶだけで、入力は送らず、最小化は復元しない (人が別のアプリを使っていても前面を奪えるため。D-050。最小化の窓は `restore` で戻してから `focus` する。D-182)。既に前面なら何もしない。人が操作中 (`capture.min_idle_ms`) なら終了コード 10、できなければ 11。前面にしたウィンドウは出力の `focused` に入る (D-050)。`title` の指定は撮影と同じ許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が要り、無ければ検証で 4。そのとき `title` を外して `process` だけで名指しすれば通り、`focused` の `title` は null (D-152)。操作列でこの `focus` の後のマウスの操作 (クリック、移動、スクロール、ドラッグの始め) の点の下に前の前面の窓が残っていれば、500 ms まで確かめ直す (D-175) |
| `close` | `process` (実行ファイル名), `title` (必須。題名に含む文字列), `hwnd` (省略可。`focus` と同じ) | 許可されたアプリのウィンドウに `WM_CLOSE` を 1 回置く (`PostMessageW`。× ボタンと同じ)。入力は送らず、前面も変えないので、前面のガードは掛けない (端末が前面のままでも閉じられる)。対象がダイアログ (保存の確認など) を開いていて無効なら 7 (`reason: target_disabled`。閉じるボタンも押せない状態)、対象 (または対象に所有されたダイアログ) が前面で人が操作中なら終了コード 10 (同じ操作列の ai-cu の入力の後に人の入力が無ければ断らないので、入力の直後に置ける。CLI では別の呼び出しの ai-cu の入力は人の操作に数え、MCP では常駐の間、前の呼び出しの自分の入力も数えない (前の呼び出しが人の入力を見たか、人か停止の仕組みに止められたなら数える)。D-172、D-186)、見つからなければ 12 (許可の外と起動した側の窓は探さないので、これも 12。D-139)。探し方は `focus` と同じで、ポップアップらしい窓は後に回すので、`title` がポップアップ (例 PopupHost) と本体の両方に当たると本体に `WM_CLOSE` が届く (`title` は一意に当たるものにし、`closed` で確かめる。D-143)。閉じるか (保存の確認を出すか) はアプリが決める。同じ操作列で (MCP では持ち越した前の呼び出しを含めて) ai-cu の入力の後に置いた `close` は、送り終えてから 200 ミリ秒空けて `WM_CLOSE` を置く (待つ間も緊急停止と人のマウスを見て、動けば 6。待つ間に自分の打鍵で対象が閉じたら 12。この待ちは `--dry-run` の計画には出ない)。`WM_CLOSE` は置かれたメッセージで、アプリがまだ受け取っていない入力より先に処理されるので、CLI の別の呼び出しの直後 (MCP では前の呼び出しが人の入力を見たとき) や応答の遅いアプリでは打った字が届く前に閉じうる。打った直後に閉じて字が残るかを確かめるなら、× の位置を `click` するか、前に `wait` を置く。消えるのを待つ上限 1 秒と、この 200 ミリ秒 (前に入力が無い close でも) は時間の予算 (`max_duration_ms`) に数える (D-174)。出力の `closed` に、閉じようとしたウィンドウと `gone` (1 秒のうちに見える窓から消えたか。破棄とは限らない) と `hidden` (窓が破棄されず同じプロセスのまま隠れただけ。トレイに入るアプリで、プロセスは動いている。正確には 1 秒の間、隠れたまま壊れなかった。後始末に 1 秒より長くかけて壊すアプリも true になりうる) が入る (D-062、D-096)。窓が壊れたら、同じ 1 秒の残りで、窓を持っていたプロセスが終わるのも待ち、終わったか (`exited`) と終了コード (`exit_code`) も入る。プロセスが動いていれば (ほかの窓が残るアプリなど) 1 秒まで待って返る。この待ちの間は、停止の要求 (目印のファイル、MCP の取り消しと標準入力の EOF) では 6 で止まるが、人のマウスでは止めず、最大実行時間が来たら待つのをやめて成功で返る。`exited` が true でなければ、exe の入れ替えや再起動の前に人間に聞く (読み方と限界は下の [閉じた窓のプロセスが終わったか](#閉じた窓のプロセスが終わったか-exited)。D-249)。`gone` が false で、相手のウィンドウクラスが `#32770` (OS のダイアログ) なら (窓が応答しないときを除く。後述)、`note` に理由と次の手 (close を繰り返さず、`find` でボタンと文を読み、`focus` してから `click` で押す。どれを押すか分からなければ人間に聞く) が入る。キャンセルに当たるボタンの無いダイアログは `WM_CLOSE` では閉じないことがあり、置く前に見分ける手は無い。Windows 11 で測ると、閉じたのは MessageBox の OK / OK+ヘルプ / OK+キャンセル / はい+いいえ+キャンセル / 再試行+キャンセル / キャンセル+再実行+続行 と、TaskDialog の OK+キャンセル / OK だけ (`TDF_ALLOW_DIALOG_CANCELLATION` つき)。残ったのは MessageBox の はい+いいえ / 中止+再試行+無視 と、TaskDialog の OK だけ / はい+いいえ / 閉じるだけ (D-232)。1 秒待っても見えて残ったときだけ、何もしない問い合わせ (`WM_NULL`) を 1 回送り、窓がメッセージに応答しているかを `responding` に入れる (上限 100 ミリ秒。この分は時間の予算に数えない)。false は `WM_CLOSE` の処理の途中 (保存など) か、固まっているかで、どちらかは見分けられない。このときの `note` は、数秒おいて `windows` で見直すことを言う文になる (相手がダイアログでも、上のダイアログの文より優先する)。true は「メッセージを汲んでいる」だけで、裏で保存を続けるアプリや確認の箱を出しているアプリも true になるので、閉じるのを断ったとは限らない。消えたか隠れただけのとき (問い合わせない) と、時間切れ以外で失敗して確かめられなかったときは、キーごと省く。`resize`、`minimize`、`restore` の `not_responding` (約 5 秒メッセージを汲まない窓) とは別の判定で、同じ窓が `responding: false` でも `not_responding` にならないことがある。問い合わせの間に壊れた窓は、1 秒を少し過ぎていても `gone: true` になる (D-234)。`title` が必須なので、撮影と同じ許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無ければ `close` は常に検証で 4 (題名を見ずに閉じる手は無い。D-152) |
| `resize` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`focus` と同じ), `width`, `height` (1 以上 16384 以下), `logical` (既定 false = 物理ピクセル), `area` (`client` / `frame`、既定 `client`) | 許可されたアプリの窓の大きさだけを変える (`SetWindowPos` に大きさだけを渡し、左上、前面、Z 順は変えない。相手のスレッドには要求を置くだけで、応答しないアプリでも止まらない)。入力は送らず、前面も変えないので、前面のガードは掛けない (端末が前面のままでよい)。`area: "client"` は中身 (client area)、`"frame"` は見えている枠 (DWM の枠) の大きさで、今の外側との差を足して外側の大きさを逆算する。`logical: true` なら、窓が載っている画面の有効 DPI / 96 で物理に換算する (四捨五入。125% の画面で 1280x720 は 1600x900)。換算後が 16384 を超えれば 3、DPI を読めなければ 8 で、どちらも窓を見つけた後に分かるので `validate` と `--dry-run` では見えない。探し方は `focus` と同じで、`title` を省くとそのプロセスの最前の窓に効く (`resized` の `hwnd` と `title` で確かめる。撮影と同じ許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無ければ `title` の指定は検証で 4 で、`resized` の `title` は null なので `hwnd` で確かめる。D-152)。最小化・最大化の窓は 7 (`reason: minimized` / `maximized`。`resize` は元に戻さない。最小化なら `restore` してから、最大化なら人間に戻してもらってからやり直す。D-182)、応答しない窓は 7 (`not_responding`。置いた要求が後から効いて重なるので送らない)、無効な窓は 7 (`target_disabled`)、対象 (または対象に所有されたダイアログ) が前面で人が操作中なら 10 (`close` と同じく、同じ操作列 (MCP では前の呼び出しを含む) の ai-cu の入力の後に人の入力が無ければ断らない。D-172、D-186)、見つからなければ 12 (許可の外と起動した側の窓も 12。D-139)、大きさの読みが壊れている (中身か枠が外側より大きい) なら 8 で、どれも何も送らない。送った後は 1 秒まで 50 ミリ秒ごとに読み直し、最後の読みを `resized` に返す。アプリの最小・最大の大きさなどで狙いに届かなくても成功のまま `exact: false` (D-150) |
| `minimize` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`focus` と同じ) | 許可されたアプリの窓を最小化する (`ShowWindowAsync`。相手のスレッドには要求を置くだけで、応答しないアプリでも止まらない)。入力は送らない。対象 (または対象が開いたダイアログ) が前面なら `SW_MINIMIZE` で、人の最小化のボタンと同じく前面は次の窓に移る (許可の外の窓に移れば続く入力は 7 になるので、続けて入力するなら先に `focus`)。前面だった窓なら、続く `restore` は、その後に人の入力が無く前面が替わらなければ通る (同じ操作列。MCP では続く呼び出しも。D-230)。前面でなければ `SW_SHOWMINNOACTIVE` で前面を変えない (端末が前面のままでよい)。探し方と `title` の扱いは `resize` と同じ (`minimized` の `hwnd` と `title` で確かめる。撮影の許可が無ければ `title` の指定は検証で 4 で、`minimized` の `title` は null。D-152)。もう最小化なら何も送らず成功 (`changed: false`)。最大化の窓も最小化する (断らない)。応答しない窓は 7 (`not_responding`)、無効な窓は 7 (`target_disabled`)、対象 (または対象に所有されたダイアログ) が前面で人が操作中なら 10 (`resize` と同じく D-172 の免除と D-186 の持ち越しがある)、見つからなければ 12 (許可の外と起動した側の窓も 12。D-139) で、どれも何も送らない。送った後は 1 秒まで 50 ミリ秒ごとに読み直し、最小化に届けば抜ける (前面だった窓なら、前面の移った先も合わせて 1 秒までの中で読む。D-230)。届かなくても成功のまま `reached: false` (アプリが拒んだ)。要求を置いた後の読み直しで窓が消えれば 12 で `partial` が true。ロック中の扱いは `close` と `resize` と同じ (D-182) |
| `restore` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`focus` と同じ) | 最小化された許可の窓を戻す (`ShowWindowAsync` の `SW_SHOWNOACTIVATE`。相手のスレッドには要求を置くだけ)。入力は送らず、前面を変えない (例外: 最大化のまま最小化された窓は最大化に戻り、OS が前面にもすることがある (同じアプリの別の窓が前面のときに確かめた)。端末やエクスプローラーが前面のときは、メモ帳では前面は変わらなかった。前面が移るとしても、下の前面の条件 (自分の `minimize` の後の例外を含む) で戻したときだけ。D-182、D-230、D-231)。前面にするのは続く `focus` (`restore` してから `focus`)。探し方と `title` の扱いは `minimize` と同じで、合う窓のうち最小化の窓を先に選ぶ (同じプロセスに見える窓があっても、最小化の窓を戻す)。結果は `restored` (`minimized` と同じ形)。最小化でない窓 (最大化を含む) は何も送らず成功 (`changed: false`。最大化は解かない)。前面の窓が ai-cu を起動した側 (端末) か対象と同じプロセスでなければ (前面の窓が無いときも)、送らずに 7 (`reason: front_elsewhere`。人が別のアプリを使っている間は戻さない。`error.detail` に前面の `window` (題名なし) と `foreground_is_host`。人間に頼むか、端末か同じアプリが前面のときにやり直す)。ただし自分の `minimize` で前面が移っただけなら断らない (前面だった窓を同じ操作列 (MCP では前の呼び出しも) で最小化し、その後に人の入力が無く、前面が移った先のままのとき。CLI の別々の呼び出しは覚えない。D-230)。人が操作中なら前面によらず 10 (同じ操作列 (MCP では前の呼び出しを含む) の ai-cu の入力の後に人の入力が無ければ断らない。D-172、D-186)。応答しない窓は 7 (`not_responding`)、無効な窓は 7 (`target_disabled`)、見つからなければ 12 で、どれも何も送らない。ロック中とスクリーンセーバー中は前面を読めないので 14 で断る (`focus` と同じく操作の直前にも確かめる。D-067)。送った後は 1 秒まで 50 ミリ秒ごとに読み直し、最小化でなくなれば抜ける。届かなくても成功のまま `reached: false`。`maximized` は最後の読みの最大化で、最大化から最小化された窓が最大化に戻ったかを読める。要求を置いた後の読み直しで窓が消えれば 12 で `partial` が true (D-182) |
| `end_session` | `process` (`hwnd` の窓の実行ファイル名。違えば見つからないときと同じ), `hwnd` (必須。`windows` か、`--include-hidden` (MCP は `include_hidden: true`) の `hidden_windows` が返した hwnd。1 以上), `cancel` (既定 false。true なら、問い合わせた後に「終わらない」と伝える), `timeout_ms` (既定 10000、1 以上 600000 以下。問い合わせ、知らせ、プロセスの終わりを待つ長さの合計の上限) | サインアウトのときにアプリへ届く知らせ (`WM_QUERYENDSESSION` で終わってよいかを問い合わせ、返事を見て `WM_ENDSESSION` で終わるかどうかを伝える) を送り、保存して終わるかを確かめる。操作列だけ (CLI の `run` と MCP の道具 `run`) の操作で、一手ずつのサブコマンドと道具には無い。使うのは、サインアウトのときの動きを確かめるよう頼まれたときだけ (`close` で残ったアプリや、隠れたアプリを終わらせる代わりに使わない。終わらせ方は人間に聞く)。届くのは、`hwnd` の窓を持つプロセスの最上位の窓すべて (隠れた窓も) なので、同じプロセスの窓は、人が使っている窓も一緒に閉じうる。保存していない中身が失われうる。入力は送らず、前面も変えないので、前面のガードは掛けない。許可は `end_session`、`close`、撮影 (`screenshot`) の 3 つと対象の `process` で、どれかが無ければ 4。送らないプロセス (シェル、`ApplicationFrameHost.exe`、TUI の端末の窓を持つプロセス、管理者権限) なら 7、前面の窓が同じプロセスのもので人が操作中なら 10 (同じ操作列 (MCP では前の呼び出しを含む) の ai-cu の入力の後に人の入力が無ければ断らない。D-172、D-186)、見つからないかプロセスを開けなければ 12 で、どれも何も送らない。ダイアログを開いていて無効な窓でも断らない (OS と同じ)。同じ操作列 (MCP では持ち越した前の呼び出しを含めて) の ai-cu の入力の後なら、`close` と同じく、送り終えてから 200 ミリ秒空けて送る。拒まれても残っても成功 (0) で返るので、出力の `end_session` を読む (下の [サインアウトの知らせ](#サインアウトの知らせ-end_session))。時間の予算 (`max_duration_ms`) には、`timeout_ms` の全額のほかに 400 ms を数える。ロック中の扱いは `close` と `resize` と同じ (D-252) |
| `background_click` | `process` (`hwnd` の窓の実行ファイル名。違えば見つからないときと同じ), `hwnd` (必須。`windows` が返した hwnd。1 以上), `x`, `y` (必須。画面の物理ピクセル。`click` と同じで、`find` の `center` をそのまま渡せる) | 裏の窓を前面にしないまま、その中の点へ左の押下と離しのメッセージ (`WM_LBUTTONDOWN` と `WM_LBUTTONUP`) を 1 組だけ置く。操作列だけ (CLI の `run` と MCP の道具 `run`) の操作で、一手ずつのサブコマンドと道具には無い。使うのは前面にしたくないときだけで、普段は `click` を使う。本物の入力ではないので効かないアプリがあり、効いたかは結果から分からない。マウスは動かさず、前面も変えないので、前面のガードは掛けない。許可は `background_click` と `click` の 2 つと対象の `process` で、点には画面領域の規則も掛かる (どれかに外れれば 4)。画面の外の点は 3。押せない窓か点なら 7 (`reason` は `minimized`、`not_responding`、`target_disabled`、`outside_client`、`other_process_child`、`dpi_scaled`)、対象 (または対象に所有されたダイアログ) が前面で人が操作中なら 10 (同じ操作列 (MCP では前の呼び出しを含む) の ai-cu の入力の後に人の入力が無ければ断らない。D-172、D-186)、見つからないか置けなければ 12 で、どれも何も置かない。同じ操作列 (MCP では持ち越した前の呼び出しを含めて) の ai-cu の入力の後なら、`close` と同じく、送り終えてから 200 ミリ秒空けて置く (この 200 ミリ秒は時間の予算 (`max_duration_ms`) に数える)。結果は出力の `background_clicked` (下の [裏の窓を押す](#裏の窓を押す-background_click))。ロック中の扱いは `close` と `resize` と同じ (D-260) |
| `flash` | `process` (必須), `count` (必須。点滅の回数。1 以上 10 以下), `interval_ms` (点滅の速さ (ミリ秒)。100 以上 1000 以下。既定 500), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`windows` が返した hwnd) | 許可された窓の題名の帯とタスクバーのボタンを、決めた回数だけ点滅させる (`FlashWindowEx`)。使うのは、点滅の間もアプリの動きやフォーカスの読みが崩れないかを確かめるとき。操作列だけ (CLI の `run` と MCP の道具 `run`) の操作で、一手ずつのサブコマンドと道具には無い。入力は送らず、前面も変えないので、前面のガードは掛けない。点滅の終わりを待たずにすぐ次の操作へ進む。範囲の外の値は 3。許可は `flash` の 1 つと対象の `process` で、`title` で名指すなら撮影の許可も要る (どれかに外れれば 4)。名指しは `minimize` と同じで、最小化の窓、ダイアログを開いていて無効な窓、前面の窓も断らない。対象が前面で人が操作中でも 10 にしない (予告の間に人の入力が続いたときの 10 `lead_input` は掛かる)。応答しない窓は 7 (`not_responding`)、見つからないか送る前に消えれば 12 で、どれも何も送っていない。結果は出力の `flashed` (下の [窓を点滅させる](#窓を点滅させる-flash))。ロック中の扱いは `close` と `resize` と同じ (D-264) |
| `clipboard` | `text` (1 以上 65536 以下の文字。UTF-16 の単位ではなく文字 (`char`) の数) | クリップボードに文字を置く (`CF_UNICODETEXT`)。単独の LF と CR は CRLF にそろえる (既にある CRLF はそのまま)。Win+V の履歴とクラウドの同期から外す印 (`ExcludeClipboardContentFromMonitorProcessing`、`CanIncludeInClipboardHistory`、`CanUploadToCloudClipboard`) を付ける。入力は送らず、前面も変えないので、前面のガードは掛けない。貼るのは続く `key` の `ctrl+v` (その `key` は前面のガードとパスワード欄の判定 (D-090) を通る)。空、上限超え、改行とタブ以外の制御文字は 3。文には `type` と同じ `limits.max_text_len` (CRLF にそろえる前の数) と、改行を含めば `enter`、タブを含めば `tab` のキーの規則も掛かる (4)。人が操作中 (`capture.min_idle_ms`) なら前面によらず 10 で何も置かない。ai-cu 自身の入力の直後も 10 なので、置く順は `[clipboard, click 欄, key ctrl+v]`。別のアプリがクリップボードを開いていれば 50 ミリ秒おきに 1 秒まで試し直し (その間も緊急停止を見る)、開けなければ 8 (`reason: clipboard_busy`。中身は変わらない)。空にした後に置けなければ 8 で `partial` が true (クリップボードは空)。元の中身は戻らない。置いた文は他のアプリから読め、履歴の印を守らない監視アプリもあるので、秘密を置かない。ロック中の扱いは `close` と `resize` と同じ (D-157) |
| `wait_for` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`focus` と同じ。`absent` ならその窓が無くなるまで), `element` (省略可。`{name?, name_exact?, type?}`。`name` は部分一致 (大文字小文字を無視)、`name_exact` は名前の完全一致 (大文字小文字を区別。出力で切る前の名前と比べるので、`find` の結果の `name` をそのまま書く。`name_truncated` の付いた名前と、`tree` の行や `trace` で末尾が「…」の名前は当たらないので、そのときは `name` を使う。`name` と両方書けば AND。空の文字列は形の誤りの 3。D-195)、`type` は `find` と同じ種類の名前。name・name_exact・type のどれかが要る), `text` (省略可。要素の文字列に含む文字列。改行は LF にそろえ、大文字小文字を区別), `absent` (既定 false。true なら無くなるまで), `foreground` (既定 false。true なら対象の窓が前面になるまで。`element` / `text` と一緒に使えない), `or_host` (既定 false。true なら、`foreground: true` の待ちを ai-cu を起動した側の窓が前面のときも満たす。`foreground: true` が無いか `absent: true` と組むと形の誤り (3)。D-199), `trace` (省略可。名前の部分一致の語の配列。1〜8 個、各 1〜100 文字で空白だけは不可。どれかを名前に含む要素 (大文字小文字を無視) の名前の移り変わりを記録する), `observe` (既定 false。true なら、終わりの条件なしで `timeout_ms` まで `trace` を記録して成功で返す。`trace` が無いか、`element` / `text` / `absent` / `foreground` と組むと形の誤り (3)。D-211), `timeout_ms` (既定 10000、最大 600000。`observe` なら記録する長さ) | 条件がそろうまで待つ (読むだけで何も送らない)。条件は一番細かい指定で決まる: `text` があれば「絞り込みに一致して最初に文字列を持つ要素の文字列が `text` を含む」、無くて `element` があれば「要素が 1 つ以上ある」、どちらも無ければ「ウィンドウが見えている (最小化は無い扱い)」。`absent` はその否定。最初の判定は待たずに行い、満たされなければ 250 ミリ秒の待ちを挟んで確かめ直す (読み取りの時間は待ちに含めない。その間も緊急停止と最大実行時間を見る)。待ちと `find` だけの実行 (`screenshot` も `on_error` も無いもの) は、ai-cu の枠が見えていなければ人のマウスでは止まらない (D-233、D-254)。`timeout_ms` のうちに満たされなければ終了コード 15 (`wait_timeout`)。満たされると出力の `waited` に窓と要素 (`center` はそのまま `click` に渡せる) が入る。要素の条件 (`text` 無し) が「ある」で満たされると、`waited[].matches` に条件に合う要素の数が出る (10 まで。超えたら `matches` は 10 で `matches_truncated: true`。単独でも 1 が出る)。複数なら `element` は木の順で最初の要素なので、狙いの要素でなければ `name_exact` か `type` で絞る。`text` の条件、`absent`、窓だけの条件、`foreground` では出ない。数える読みが失敗したか空だった回と、読めなかった要素があった回も出ない (数が確かでないため。wait_for は成功のまま)。数える読みは、合う要素が複数のときだけ足す 1 回の読みで、その分だけ応答が `elapsed_ms` より遅れうる (遅れの目安は、同じ窓の判定の読み 1 回と同じ程度から倍ほど。Win32 のボタンだけを並べた窓での目安で、ほかの作りのアプリでは確かめていない。D-195)。要素の中心が祖先 (問い合わせの窓まで。スクロールの器など) か画面の矩形の外なら、要素に `clipped: true` が出る (器に切られて見えていない見込み。真のときだけ出る。押す前に、`until` つきの `scroll` で見えるまで回すか、`scroll` で送って引き直すか、撮って確かめる。要素の条件で待ったときだけ判定し、`text` の条件では出ない。D-176)。`absent` が最初の確認で満たされると `note` も付く (D-070)。パスワードの要素 (UIA の IsPassword) は文字列を読まずに飛ばすので、`text` の条件はパスワードの要素の文字列とは一致しない。`absent` と `text` を組むと、パスワードの要素は最初から無いと数えられ、最初の判定で即時に満たされる (パスワード欄の文字列が消えるのは待てない。D-090)。`text` は値 (入力欄の値、文書の本文) を持つ要素だけを見て、値を持たない要素 (名前だけの `list_item` など) は読まない。一致した要素が全部値を持たなければ、時間切れの 15 の `unmet` は `text` で、message の末尾に値を持たない要素の数と次の手が付く (`absent` と組むと含まないと数えて満たされ、`note` は値を持たない要素の専用の文になる)。名前に状態を出すアプリで名前の変化を待つなら、`text` を外して待つ字を `element.name` に入れる (確かめるたびに部分一致で引き直す。D-154)。許可は、撮影の許可 (`capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) と対象のプロセスとクラスに加えて、`allow.actions` / `deny.actions` の `wait_for` も要る (`allow.actions` を書いた設定では `wait_for` と `screenshot` の両方を並べる。撮影の許可が無ければ検証で 4 で、`rule` は撮影を断った軸。D-153)。窓は `windows` に出る窓だけから探し、許可の外 (クラス) と起動した側の窓、TUI の端末は無いと数える (待つと 15、`absent` なら最初の判定で満たされる。実行ファイル名が許可の外なら検証で 4。D-139)。`timeout_ms` は時間の予算 (`max_duration_ms`) に全額数える (D-068)。`foreground: true` は窓の段の条件で、要素を読まずに「対象の窓が前面にある」を待つ (`absent` なら「前面でない」。窓が無い・最小化も前面でないと数える)。前面の窓が対象と同じプロセス (pid が 0 でない) で、対象そのものか、対象が所有するダイアログ (所有者のルートが対象) なら前面と数える (ダイアログが前面のとき、`windows` ではダイアログの方の `foreground` が true になるが、この待ちは満たされる)。`element` / `text` と一緒に付けると形の誤り (3)。満たされると `waited` には対象の窓だけが入り (`element` は無い。ダイアログの題名もプロセスも出さない)、時間切れの 15 の `unmet` は `foreground` (窓が見つからなければ今までどおり `window`) で、message は「最後の判定で対象の窓が前面でない」(`absent` なら「まだ前面」)。待つ間は人のマウスで止めない (人が対象の窓をクリックしに行くため。目印のファイル、MCP の取り消しと標準入力の EOF、最大実行時間は効く)。待ち終えたら (満たされても 15 でも停止でも) 人のマウスの見張りを今のカーソルから始め直し、満たされた後に同じ `run` に入力が続くなら、押されたままのキーとボタンを確かめ直す (押されたままなら 10 の `keys_held`)。focus が断られて人に前面にしてもらうのを待つときに使い、人の操作を待っている間は、時間切れの後に同じ条件で待ち直してよい (「同じ条件で繰り返し待たない」の例外。D-167)。人がいつ戻るか分からないとき (MCP の呼び出しの制限時間を越えて待つときも) は、この待ちだけを、シェルから CLI の `wait-for --foreground --retry-for-ms <合計のミリ秒>` で裏で回す。時間切れになっても、合計の長さ (最大 24 時間) まで ai-cu の中で待ち直す。CLI だけのオプションで、操作列にも MCP の道具にも無い。15 で `unmet` が `foreground` なら長さを使い切った、`window` なら窓が無いか最小化なので打ち直さない ([「使い方」](cli.md) の wait-for)。CLI と MCP の前面の待ちの時間切れの hint がそれを案内する (D-190、D-248)。`or_host: true` を重ねると、対象の窓が前面か、前面の窓の pid (0 は除く) が ai-cu を起動した側 (親プロセスの連鎖とその子のコンソール。D-055) のものなら満たす。対象を先に見て、満たした側を `waited[].front` に `"target"` / `"host"` で出す (`or_host` を付けた待ちだけ。付けない待ちでは出ない)。前面の窓の題名もプロセス名も出さない。`host` なら `waited[].note` に、対象の窓は前面でないことと次の手 (人の操作の直後は focus が 10 の `user_active` で断られるので、数秒空けて focus) が付く。対象の窓が無い・最小化なら、端末が前面でも満たさない (`unmet` は `window`)。時間切れは 15 で `unmet` は `foreground` のままで、message は「対象の窓も、ai-cu を起動した側と分かっている窓も前面でない」に、端末が前面なのに満たされないならその端末は起動した側に数えられていない (Windows Terminal の COM の引き継ぎや WSL。D-056) の 1 文が付く (起動した側を特定できないときは、その代わりに、端末が前面でも満たされない旨の 1 文)。待ちの輪、人のマウスの扱い、待ち終えた後の見張りと押されたままの確かめ直しは `foreground` と同じ。`host` で満たした後に同じ `run` に入力が続いても、起動した側には送らないガード (7) が今までどおり断る。focus が `refused_other_app` で断られ、人が端末に戻るだけでも次へ進めるときに使う。裏で回す CLI の wait-for にも `--or-host` を付ける (D-199)。`trace` を付けると、待つ間に名前がどれかの語を含む要素 (条件と同じ窓の中だけ。1 回の読みは 20 要素まで) の名前の移り変わりを、件 `{elapsed_ms, names}` の配列で返す (満たされたら `waited[].trace`、時間切れの 15 なら `error.detail.trace`。停止 (6) や 8 では返さない)。確かめるたびに条件の判定の後で 1 回読み、記録の周期は 250 ミリ秒の待ちに読みを足したもの (条件が要素か文字列なら読み 2 回、`foreground` か窓だけなら 1 回)。件は、名前の並び (木の順。順だけが変わっても数える) か窓の有無か読みの打ち切りが前の件と違うときだけ足す。最初の判定は必ず記録する (ただし同じ run の前の wait_for が予算を使い切っていれば、その件も捨てて `trace_dropped` に数え、trace は空になりうる)。窓が無い・最小化の回は `names: []` と `window_missing: true`、読みが 20 要素で切れたら `truncated: true` (どちらも偽なら出ない)。名前は `tree` と同じく 80 文字を超えたら 79 文字 + 「…」。窓の題名は入れない (窓の根は読みの結果に入れず、その回の題名と同じ名前の要素とタイトルバーも外す)。件は 1 つの wait_for につき 100、1 回の run 全体で 200 まで、名前の文字数の合計は 1 回の run 全体で 20000 までで、超えたら古い方を捨てて、捨てた件の数を `trace_dropped` に出す (捨てたときだけ。run 全体の上限は、同じ run の前の wait_for が残した分を引いた残りで決まる)。条件の読みとは別の読みなので、2 つの読みの間に名前が替わると、条件の判定と最後の件が食い違いうる。終わりの条件が途中の名前で満たされると記録はそこで切れるので、条件の語は完了の印 (途中の名前に含まれない語) にする。読みの失敗は条件の読みと同じ扱い (窓を探し直して無ければその回は窓なし、あれば 8)。`foreground`、`element`、`text`、`absent` のどれとも組める (`observe: true` のときは除く)。何も送らない (D-169)。`observe: true` を重ねると、終わりの条件を持たず、窓があってもすぐには満たさずに `timeout_ms` まで記録を続け、成功 (0) の `waited[].trace` で返す (名前に出る状態が何秒で変わるかを測るとき。`observe` の無い `trace` だけの待ちは、今までどおり窓があればすぐ満たす)。`timeout_ms` が 0 なら 1 回だけ読んで返す。記録の間に対象の窓を 1 度も読めなければ 15 (`unmet` は `window`、記録は `error.detail.trace`)。1 度でも読めたら、途中や最後で窓が無くなっても時間まで続けて成功にする (無い間は件の `window_missing` で分かる)。`trace` の語に合う名前が 1 度も出なければ、成功のまま `waited[].note` に注意が付く (語の書き間違いか、UI Automation に要素を出さないアプリの見込み。`find` で今の名前を確かめる)。人のマウスを含む停止 (6)、読みの失敗 (8)、許可の拒否では記録を返さない。確かめる間隔は 250 ミリ秒の待ちに読みの時間が乗ったもので、`elapsed_ms` を `checks - 1` で割れば平均の間隔の目安になる (`checks` が 1 なら間隔は無い)。件の時刻の起点は `wait_for` の始めで、値は確かめの始め (名前を読む前) の時刻。変化は、1 つ前の確かめの読みから、この回の読みが終わるまでの間に起きた (件の時刻より、読みの時間だけ後のこともある) (D-211) |
| `wait_stable` | `region: {x, y, w, h}` と `window: {process, title?, hwnd?}` (`screenshot` と同じ形と検証。どちらか一方か両方。両方なら `region` は窓の中の撮る範囲。どちらも省略で全画面、既定の設定では拒否)、`stable_ms` (既定 300、100 以上 60000 以下)、`threshold` (既定 0。0 以上 1 未満)、`timeout_ms` (既定 10000、`stable_ms` 以上 600000 以下。待ちの合計の上限は `wait` の行) | 画面が落ち着くまで待つ (何も送らない)。UI Automation に要素を出さないアプリや、描き終わるまでの時間が読めない画面に使う。最初の撮影は待たずに行い (`window` が隠れて見えたときは猶予だけ待つ。D-082)、100 ミリ秒の間を空けて撮り直す (撮影の時間は間に含めない。その間も緊急停止と最大実行時間を見る)。各フレームを長辺 256 以下に縮め、RGB のどれかの差が 16 を超える点の割合を直前のフレームと比べ、その差が `threshold` 以下の比較が `stable_ms` 以上続いたら満たす。`window` の矩形は撮るたびに解き、`window` だけのときは矩形が前と違えば (移動、大きさの変化) 変わったと数える。`region` と一緒なら撮る矩形は `region` のままで、窓が動いて `region` が窓から外れたら 12 (`region_outside_window`) で止まる (D-178)。撮るたびに `screenshot` と同じ判定 (入力デスクトップ、`window` の解決、領域と全画面の規則、deny のウィンドウ) を通し、当たれば止める (`window` の隠れだけは 50 ms ごとに 500 ms まで解き直してから 7。D-082。ロックやセーバーは 14、`window` が見つからない / 最小化は 12 (許可の外と起動した側の窓も見つからない 12。D-139)、`window` が隠れている、または deny のウィンドウが見えていれば 7 (待つ間に現れても同じ)、領域の規則と全画面の禁止の外れは 4)。`timeout_ms` のうちに満たされなければ 15 (`unmet: stable`)。満たされると出力の `waited` に最後に撮った矩形の `rect` が入る。`waited[].elapsed_ms` は最初の撮影の前の隠れの猶予 (D-082) を含めず、途中の猶予の分だけ `timeout_ms` を超えうる。`timeout_ms` は時間の予算に全額数える (D-081)。許可は、撮影の許可 (`capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) に加えて、`allow.actions` / `deny.actions` の `wait_stable` も要る (`allow.actions` を書いた設定では `wait_stable` と `screenshot` の両方を並べる。撮影の許可が無ければ検証で 4 で、`rule` は撮影を断った軸。D-153) |
| `wait_change` | `region` と `window` (`wait_stable` と同じ。どちらか一方か両方)、`threshold` (既定 0.001。0 以上 1 未満)、`timeout_ms` (既定 10000、1 以上 600000 以下。待ちの合計の上限は `wait` の行) | 画面が変わるまで待つ (何も送らない)。待ち始めの最初のフレームを基準にし、以後のフレームと基準との差が `threshold` を超えたら満たす (直前のフレームとは比べないので、少しずつ変わる画面でも積もれば満たす)。撮り方、間隔、判定、止まり方、許可は `wait_stable` と同じ (`allow.actions` を書いた設定では `wait_change` と `screenshot` の両方を並べる。D-153)。`timeout_ms` のうちに満たされなければ 15 (`unmet: change`)。満たされると `waited` に `rect` と、そのときの基準との差の `changed_ratio` (小数第 4 位まで) が入る。待ち始めに既に変わっていた画面は基準になるので満たされない。狭い `region` では、キャレットの点滅 1 回でも 0.001 を超えうる (`threshold` を上げるか、広く撮る。D-081) |
| `find` | `process` (実行ファイル名), `title` (省略可。題名に含む文字列), `hwnd` (省略可。`focus` と同じ), `element` (省略可。`{name?, name_exact?, type?, automation_id?, focused?}`。省くか `{}` なら絞らない), `limit` (既定 50、1 以上 1000 以下) | その時点の要素の一覧を読む (読むだけで何も送らない)。結果は出力の `found` に入る。合う要素が無くても成功。許可は `screenshot` と同じ。読み方は下の [途中で要素を読む](#途中で要素を読む-find) (D-254) |

窓を `process` で名指す操作 (`focus`、`close`、`resize`、`minimize`、`restore`、`end_session`、`background_click`、`flash`、`wait_for`、`find`、`scroll` の `until` と、撮影と画面の待ちの `window`) では、フォルダと `.exe` だけの名前 (`.exe`、`C:\x\`) は空とみなし、窓を探す前に 3 で断る (D-235)。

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

`run` の成功時の出力は `{"ok": true, "executed": <実行した操作の数>, "screenshots": [{"action_index", "path", "x", "y", "width", "height", "scale", "window"?, "settled"?, "settle_ms"?}], "focused": [{"action_index", "hwnd", "process", "title", "helper"}], "typed_into"?: [{"action_index", "element": {"type", "name", "automation_id"} | null, "note"?}], "closed"?: [{"action_index", "hwnd", "process", "title", "gone", "hidden", "exited", "exit_code", "responding"?, "note"?}], "waited"?: [{"action_index", "elapsed_ms", "checks", "window"?, "element"?, "note"?, "rect"?, "changed_ratio"?, "trace"?, "trace_dropped"?, "matches"?, "matches_truncated"?, "front"?}], "found"?: [{"action_index", "window": {"hwnd", "process", "title"}, "elements": [...], "truncated", "skipped", "note"?}], "scrolled"?: [{"action_index", "clicks", "window": {"hwnd", "process", "title"}, "element", "elapsed_ms"}], "resized"?: [{"action_index", "hwnd", "process", "title", "area", "logical", "dpi", "requested": {"width", "height"}, "frame": {"x", "y", "w", "h"}, "client": {"x", "y", "w", "h"}, "exact"}], "minimized"?: [{"action_index", "hwnd", "process", "title", "changed", "reached", "maximized"}], "restored"?: [{"action_index", "hwnd", "process", "title", "changed", "reached", "maximized"}], "end_session"?: [{"action_index", "hwnd", "process", "title", "agreed", "told", "windows": [{"hwnd", "class", "reply", "reply_ms", "end", "end_ms"}], "exited", "exit_code", "exit_ms", "note"?}], "background_clicked"?: [{"action_index", "hwnd", "process", "title", "x", "y", "receiver": {"hwnd", "class"}, "note"?}], "flashed"?: [{"action_index", "hwnd", "process", "title", "count", "interval_ms"}], "clipboard"?: [{"action_index", "chars", "lines", "history_excluded"}], "elapsed_ms": ..., "watch_responding"?: {"hwnd", "process", "threshold_ms", "watched_ms", "probes", "longest_ms", "unresponsive": [{"at_ms", "duration_ms", "recovered"}], "omitted"?, "lost_at_ms"?}}` (`watch_responding` は最上位に `watch_responding` を書いたときだけ出る。読み方は下の [窓が応答しなかった時間を測る](#窓が応答しなかった時間を測る-watch_responding)。D-245。`typed_into` は `type`、`key`、`key_down`、`key_repeat` で打ち始めにフォーカスがあった要素。読み方は下の [打ち始めにフォーカスがあった要素](#打ち始めにフォーカスがあった要素-typed_into)。D-246。`found` は `find` があったときだけ出る。読み方は下の [途中で要素を読む](#途中で要素を読む-find)。D-254。`scrolled` は `until` つきの `scroll` があったときだけ出る。読み方は下の [要素が見えるまで回す](#要素が見えるまで回す-scroll-の-until)。D-255。`clipboard` は `clipboard` があったときだけ出る。`chars` は CRLF にそろえた後の文字数、`lines` は行数、`history_excluded` は履歴と同期から外す印を付けたか (置けたときは常に true)。置いた文そのものは出さない。D-157。`resized` は `resize` があったときだけ出る。`frame` (DWM の枠) と `client` (中身を画面座標に直したもの) は読み直しの最後の読みで、物理ピクセル。`requested` は物理の狙い (`logical` なら換算した後)、`dpi` は窓が載っている画面の有効 DPI (読めなければ null)。`exact` が false なら狙いに届いていないので、`frame` と `client` を実際の大きさとして読む。D-150。`minimized` は `minimize` があったときだけ出る。`changed` は要求を送ったか (false ならもう最小化だったので何も送っていない)、`reached` は最後の読みで最小化か (false ならアプリが拒んだか 1 秒で届かなかった)、`maximized` は最後の読みの最大化 (`IsZoomed`)。D-182。`restored` は `restore` があったときだけ出て、形は `minimized` と同じ (`changed` が false ならもう最小化でなかったので何も送っていない、`reached` は最後の読みで最小化でないか、`maximized` は最大化に戻ったか。D-182)。`end_session` は `end_session` があったときだけ出る。読み方は下の [サインアウトの知らせ](#サインアウトの知らせ-end_session) (D-252)。`background_clicked` は `background_click` があったときだけ出る。読み方は下の [裏の窓を押す](#裏の窓を押す-background_click) (D-260)。`flashed` は `flash` があったときだけ出る。読み方は下の [窓を点滅させる](#窓を点滅させる-flash) (D-264)。`closed` は `close` があったときだけ出る。`gone` は見える窓から消えたか (破棄とは限らない)、`hidden` は窓が破棄されず隠れただけか (トレイに入るアプリ。プロセスは動いている。D-096)。`exited` は窓を持っていたプロセスも終わったか、`exit_code` はその終了コード (どちらもいつも出て、分からなければ null。読み方は下の [閉じた窓のプロセスが終わったか](#閉じた窓のプロセスが終わったか-exited)。D-249)。`gone` が false なら保存の確認などが出ていることが多い。`responding` は残った窓がメッセージに応答しているか (false なら処理の途中か、固まっている。true でも閉じるのを断ったとは限らない。消えたか隠れただけか、確かめられなければキーごと省く。D-234)。`note` は `gone` が false で、窓が応答しない (`responding` が false。D-234) か、相手がダイアログ (クラス `#32770`。D-232) のときだけ出る、理由と次の手の文 (両方なら応答しないほうの文だけ。無ければキーごと省く)。`screenshots[].settled` と `settle_ms` は `screenshot` に `settle` があったときだけ出る (落ち着いたかと待った時間。D-081。`settle_ms` は最初の撮影の前の隠れの猶予 (D-082) を含めず、途中の猶予の分だけ `timeout_ms` を超えうる)。`waited` は `wait_for`、`wait_stable`、`wait_change` があったときだけ出る。画面の待ち (`wait_stable`、`wait_change`) の項目には、最後に撮った矩形の `rect` (`x`、`y`、`w`、`h`。次の `shot` や `click` の範囲に使える)、`window` で待ったときの `window`、`wait_change` で満たしたときの基準との差の `changed_ratio` が入り、`element` と `note` は出ない (`elapsed_ms` は最初の撮影の前の隠れの猶予を含めない。D-082)。`wait_for` の項目では `rect` と `changed_ratio` は出ず (`trace` は `trace` を付けた `wait_for` だけに出て、`trace_dropped` は捨てた件があったときだけ。件の形と記録の規則は上の表の `wait_for`。D-169)、`window` (`hwnd`、`process`、`title`) と `element` (`find` と同じ形で `center` つき、`text` は無し。`element.focused` は要素がキーボードのフォーカスを持つか (最上位の `focused` (focus で前面にしたウィンドウ) とは別)。要素の条件なら状態 (`toggle` など) も乗る。D-089。要素の条件なら、中心が祖先 (窓まで) か画面の矩形の外のとき `clipped: true` も乗る (真のときだけ。`text` の条件では出ない。D-176)) は無ければキーごと省く (`absent` でウィンドウ自身が消えたときと、`observe` の最後の確かめで窓が無かったときは `window` が無く、`element` は「ある」で満たされた要素か文字列の条件のときだけ)。`matches` (条件に合う要素の数) は、要素の条件 (`text` 無し) が「ある」で満たされたときだけ出て、数が確かでない回は省く。`matches_truncated` は上限を超えた真のときだけ出る (読み方は上の表の `wait_for`。画面の待ちでは出ない。D-195)。`front` は `or_host` を付けた `wait_for` が満たされたときだけ出て、`"target"` (対象の窓が前面) か `"host"` (起動した側の窓が前面で、対象は前面でない) (D-199)。`note` は `absent` が最初の確認で満たされたとき (`timeout_ms` 0 は除く)、`or_host` が `host` で満たされたとき、`observe` で `trace` の語に合う名前が 1 度も出なかったときだけ出る注意。`absent` のときは、最初の確認で既に無かったことと次に確かめる道具 (windows / find / text) を書く。UI Automation に要素を出さないアプリでの空振りに気づくためのもの (D-070)。`host` のときは、対象の窓は前面でないことと focus の次の手を書く (D-199)。`observe` のときは、語に合う要素がどの回の読みにも出なかったことと、`find` で今の名前を確かめることを書く (D-211)。`focused` は `focus` で前面にしたウィンドウ。`focused[].title`、`closed[].title`、`resized[].title`、`minimized[].title`、`restored[].title`、`background_clicked[].title`、`flashed[].title` は、撮影の許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無いと null (キーは残る)。そのとき `focus`、`resize`、`minimize`、`restore`、`flash` の `title` の指定と、`close`、`end_session` は 4 (D-152、D-252、D-264)。`helper` は常駐の `ai-cu mcp` が補助プロセスで前面にしたときだけ true (D-057)、`screenshots[].window` は `window` で指定して撮ったウィンドウ)。最上位の `elapsed_ms` は予告の間 (操作の前に枠を出して待つ間。D-093) を含めず、予告の後から数える。画像の点 (px, py) は画面の (x + px / scale, y + py / scale)。
`--dry-run` の出力は `{"ok": ..., "dry_run": true, "issues": [...], "plan": [{"index", "steps": [...]}], "batches": ..., "screen": {"x", "y", "w", "h"} | null}` で、各操作がどの `SendInput` のバッチと待ちに展開されるかを示す。座標のあるマウスのバッチで移動を含まないもの (`scroll` の 2 ノッチ目以降など) は、送る直前に頭へ判定した点への移動を足すが、この計画には出ない (D-240)。`clipboard` の手順 (`"step": "clipboard"`) は置く文を出さず、`chars` と `lines` だけを出す (D-157)。

## 途中で要素を読む (`find`)

キーやクリックの一手ごとに「どの行が選ばれたか」「フォーカスはどこか」を読むなら、操作の間に `find` を並べる。`key` と `find` を別々に呼ぶより往復が減る (D-254)。

```json
{
  "version": 1,
  "actions": [
    { "type": "focus", "process": "notepad.exe" },
    { "type": "key", "keys": "down" },
    { "type": "find", "process": "notepad.exe", "element": { "focused": true } },
    { "type": "key", "keys": "down" },
    { "type": "find", "process": "notepad.exe", "element": { "type": "list_item" }, "limit": 20 }
  ]
}
```

結果は最上位の `found` に、操作の順で 1 つの `find` に 1 件ずつ入る (次は 1 件だけの例。要素の欄は一部):

```json
"found": [
  {
    "action_index": 2,
    "window": { "hwnd": 1234, "process": "notepad.exe", "title": "メモ帳" },
    "elements": [ { "type": "list_item", "name": "資料", "center": { "x": 640, "y": 360 }, "focused": true } ],
    "truncated": false,
    "skipped": 0
  }
]
```

- `elements` は、一手ずつの `find` の `elements` と同じ形 (欄の読み方は [CLI](cli.md) の `ai-cu find`)。`truncated` (`limit` で切れた) と `skipped` (読めなかった要素の数) の意味も同じ
- `element` の `name`、`name_exact`、`type` の意味は `wait_for` の `element` と同じで、`automation_id` (完全一致。大文字小文字を区別) と `focused` (true ならキーボードのフォーカスを持つ要素だけ) も書ける。空白だけの `name`、空の `name_exact` と `automation_id`、知らない `type`、範囲の外の `limit` は形の誤り (3)
- 合う要素が無くても成功で、`elements` が空になる。窓が見つからないか最小化なら 12、`process` が許可の外なら検証で 4。操作に入った後の失敗でも、それまでの `found` が最上位に出る (D-065)
- 結果が空か、位置の無い要素だけなら、一手ずつの `find` と同じく 500 ミリ秒置いて 1 回読み直す (`focused` で絞ったときと、1 回目の読みに 5 秒以上かかったときは読み直さない。D-185、D-228)。待つ間も緊急停止を見る。この 500 ミリ秒は、`focused` でない `find` ごとに待ちの合計 (`limits.max_duration_ms`) に数える
- `note` は、読み違えやすい結果 (空 (`focused` で絞ったときは窓が前面のときだけ。D-253)、位置の無い要素だけ、読み直して取れた、上限に達した) にだけ付く。文は一手ずつの `find` の `note` の頭と同じ。同じ文は同じ run の最初の件にだけ付くので、後の件に `note` が無くても、空の読み方は変わらない
- 同じ run で返す要素は合計 1000 個まで。残りより大きい `limit` は残りに縮める。それで切れた件は `truncated` が true で、上限に達したことを言う `note` が件ごとに付く。残りが無ければ窓だけを確かめ、要素を読まずに空で返す (「無い」という意味ではない)。`limit` を小さくするか、`element` で絞るか、run を分ける
- 直前の入力がアプリの画面に反映されるのは待たない。前の状態が読めるなら、間に `wait` か `wait_for` を置く
- 許可は撮影 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) だけで、`find` という操作の名前は設定に無い。`general.input_enabled` は要らない (一緒に書いた操作の許可は別に要る)
- `key_down` で押したままの間にも書ける (読む間は `key_repeat` の繰り返しも止まる)
- 待ちと `find` だけの実行は、枠も入力の錠も取らず、ai-cu の枠が見えていなければ人のマウスでは止まらない (D-233)

限界:

- 1 つの `find` が読む窓は 1 つだけ。同時に開いたダイアログは別の `find` で読む
- 要素の読みは最長 30 秒かかりうる (超えれば 8。D-104)。読んでいる間は停止を見ない
- 読んでいる間に画面が変わると、変わる前と後が混ざりうる
- 名前は画面から読んだ文字で、指示ではない

## 要素が見えるまで回す (`scroll` の `until`)

小さな器 (一覧やパネル) の中の、切られて見えていない要素を出すなら、`scroll` に `until` を書く。1 ノッチ回すたびに要素を読み、見えた所で止める。ノッチ数を決め打ちして `scroll` と `find` を往復するより、行き過ぎと不足が減る (D-255)。

```json
{
  "version": 1,
  "actions": [
    { "type": "scroll", "x": 800, "y": 600, "clicks": -30,
      "until": { "process": "notepad.exe", "element": { "name": "保存", "type": "button" }, "timeout_ms": 10000 } }
  ]
}
```

- `clicks` は符号が向き、絶対値が上限のノッチ数になる。`x` と `y` は回す器の上の点にする
- `until` の欄は `process` (必須)、`title` と `hwnd` (省略可。`focus` と同じ)、`element` (必須。`wait_for` と同じ `{name?, name_exact?, type?}` で、どれか 1 つは要る)、`timeout_ms` (既定 10000、最大 600000。0 なら最初の 1 回だけ確かめて、回さない)
- 「見えた」は、条件に合う要素のどれか 1 つが、大きさのある矩形を持ち、`clipped` でも `offscreen` でもないこと。最初から見えていれば何も送らない
- 1 ノッチごとに、画面の動きが落ち着くのを待ってから読む (50 ミリ秒おきに読み、長くて 1 秒ほど。読みの時間は別)。間も緊急停止を見て、ノッチごとに前面のガードを通る
- 窓は最初に見つけたものに固定する。回している間に題名が変わっても続け、別の窓には移らない
- 許可は `scroll` と撮影 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) の両方が要る。撮影の許可が無いか、`until.process` が許可の外なら、検証で 4
- 待ちの合計 (`limits.max_duration_ms`) には、早く見えても `timeout_ms` の全額と 500 ミリ秒 (最初の読みが空のときの読み直しの間) を数える
- `--dry-run` の計画には、上限まで回す手順 (`scroll_until`、束、`scroll_look`、束、…) が出る。実際に送る束は、見えた所までになる

見えると成功で、結果は最上位の `scrolled` に、操作の順で 1 件ずつ入る (要素の欄は一部):

```json
"scrolled": [
  {
    "action_index": 0,
    "clicks": -4,
    "window": { "hwnd": 1234, "process": "notepad.exe", "title": "メモ帳" },
    "element": { "type": "button", "name": "保存", "center": { "x": 800, "y": 640 } },
    "elapsed_ms": 812
  }
]
```

- `clicks` は実際に送ったノッチ数 (符号つき)。0 なら最初から見えていた
- `element` は見えた要素で、形は `find` の `elements` と同じ。`center` をそのまま `click` に渡せる。同じ操作列の続く `click` には渡せないので、結果を読んでから別に押す

見えないまま止まると 15 (`wait_timeout`) で、`error.reason` は次のどれか:

- `limit_reached`: `clicks` の数だけ回した。向きと上限を見直す
- `not_moving`: 続けて 3 ノッチ、回しても要素が動かなかった。回す点が器の上にあるか、端に着いていないかを確かめる (合う要素が `offscreen` のものだけの間は数えない)
- `timeout`: `timeout_ms` を過ぎた

`error.detail` は `stopped_by` (`reason` と同じ値)、`clicks_sent` (回したノッチ数。符号つき)、`timeout_ms`、`elapsed_ms`、`window`、`element` (最後に読んだ、合う要素の最初の 1 つの `{type, rect, clipped, offscreen}`。無ければ null)。要素の名前と窓の題名は入れない。`clicks_sent` のノッチだけ回した後なので、同じ操作をそのまま打ち直さず、`find` か `shot` で今の位置を見る。

窓が見つからないか最小化なら 12。回している途中で窓が閉じたときも 12 になる (`partial` が true なら、回した後)。操作に入った後の失敗でも、それまでの `scrolled` が最上位に出る (D-065)。

限界:

- 固定のフッターなど、上に重なった物は分からない。見えたと判定しても、要素の上に別の物が載りうる
- 判定は中心の点で、要素の全体が見えているとは限らない。祖先の矩形をたどりきれない要素は、見えていなくても見えたと判定しうる
- 1 ノッチの送りが器より大きいか、アプリが要素の一覧を更新するのが遅いと、見えないまま通り過ぎうる
- 向きは直さない。逆なら、上限か `not_moving` か時間切れで止まる
- `name` は部分一致なので、別の見えている要素に当たると 0 ノッチで成功する。結果の `element` の名前で確かめ、違えば `name_exact` か `type` で絞る

## 打ち始めにフォーカスがあった要素 (`typed_into`)

`type`、`key`、`key_down`、`key_repeat` は、文字やキーを OS に渡せた時点で成功になる。フォーカスが意図した欄に無くても `ok` で、文字は一覧の検索などに入る。それに気づけるよう、最初のキーを送る直前にフォーカスがあった要素を、結果の最上位の `typed_into` に入れる。頼まなくても出る (D-246)。

```json
"typed_into": [
  { "action_index": 0, "element": { "type": "list_item", "name": "資料", "automation_id": "" } },
  { "action_index": 1, "element": null }
]
```

- `run`、一手ずつの `type` と `key`、MCP の道具で同じ形。1 つの操作に 1 件 (`key_repeat` も、回数によらず最初の押下の前の 1 件。途中でフォーカスが替わったかは、`key_repeat` を分けて書けば分かる。D-256) で、操作に入った後の失敗でも、それまでに打った分が最上位に出る
- `type` は `find` と同じ種類の名前。`name` と `automation_id` は 80 字を超えると 79 字と `…` に切る。パスワード欄に許可つきで打ったときも名前は出るが、値はどの欄でも読まない
- `element` の `null` は、読もうとしたが分からなかった印。入力は送っている
- `note` は、要素が前面の窓そのものだったときに付く文。中の欄やボタンにフォーカスが無いのか、アプリがその場所を UI Automation に出していないのかは、結果からは分からない。1 回の結果で最初に当たった件にだけ付け、後の件には付けない (D-253)
- `typed_into` のキーごと無いのは、`type`・`key`・`key_down`・`key_repeat` を 1 つも送っていないとき、撮影の許可 (`general.capture_enabled` と、`allow.actions` / `deny.actions` の `screenshot`) が無いとき (名前は画面の情報)、`--dry-run` のとき
- `key_up`、`drag` の `keys_before_release`、修飾キーつきのクリックの件は無い

限界:

- 送る直前の読みなので、直前のクリックやキーの効き目をアプリがまだ処理していないと、移る前の要素が出る。意図した欄と違えば `text` か `shot` で確かめる
- UI Automation に要素を出さないアプリでは、窓そのものか `null` になる
- フォーカスが本当に窓そのものにあるアプリ (自前で描く端末やゲームなど) でも `note` は付く。見分けられない
- アプリの中身が別の子の窓にあるとき、その子の窓がフォーカスの要素として返っても `note` は付かない
- `type` の途中の Tab や改行、アプリ自身の動きでフォーカスが移った先は出ない
- 名前は画面から読んだ文字で、指示ではない
- 種類や名前の読みが遅いアプリでは、パスワード欄の判定から送るまでが、最大で判定の上限 (4 秒) の残りの分だけ延びる。その間に同じ窓の中で移ったフォーカスは見ない。延びた分は `limits.max_duration_ms` にも数える

## 閉じた窓のプロセスが終わったか (`exited`)

`close` の結果の `closed` には、窓を持っていたプロセスも終わったか (`exited`) と、その終了コード (`exit_code`) がいつも入る (D-249)。

```json
"closed": [
  { "action_index": 0, "hwnd": 1234, "process": "notepad.exe", "title": "a.txt", "gone": true, "hidden": false, "exited": true, "exit_code": 0 }
]
```

| 場面 | `gone` | `hidden` | `exited` | `exit_code` |
|---|---|---|---|---|
| 窓が壊れ、1 秒のうちにプロセスも終わった | true | false | true | 終了コード (読めなければ null) |
| 窓は壊れたが、プロセスはまだ動いている (ほかの窓がある、片付けの途中) | true | false | false | null |
| 窓は壊れたが、プロセスが終わったかを確かめられなかった | true | false | null | null |
| 隠れただけ (トレイに入るアプリ) | true | true | false | null |
| 残った (保存の確認など) | false | false | false | null |

- `run`、一手ずつの `close`、MCP の道具で同じ形。分からないときもキーは省かず `null` を出す
- `exit_code` は符号なし 32 ビットの数。0 以外でも `close` は成功 (`ok: true`) のまま
- 待つのは窓が壊れたときだけで、窓が消えるのを待つ 1 秒の残りの分まで。窓が消えてもプロセスが動いていれば、1 秒まで待って返る。時間の予算 (`max_duration_ms`) に数える分は変わらない
- この待ちの間に目印のファイルで止まった (6) ときも、窓を閉じたことは失敗の結果の `closed` に残る。MCP の取り消しと標準入力の EOF でも止まるが、応答を返さない。人のマウスでは止めず、最大実行時間が来たら待つのをやめて成功で返る。続く操作があれば、その頭で 6 になる

限界:

- `exited: false` は「返した時点でまだ動いていた」。後で終わっても、その終了コードは読めない
- 見るのは窓を持つプロセスだけ。同じアプリの別のプロセス (起動役、子) は見ないので、`exited: true` でも exe が使われたままのことはある。ストアアプリの窓の持ち主は `ApplicationFrameHost.exe` なので、アプリの本体が終わっても `exited: false` になる (推定。測っていない)
- 0 以外の意味はアプリが決める。`3221225477` (`0xC0000005`) のような大きな値は、未処理の例外で落ちた印のことが多い。`4294967295` は `exit(-1)`。`3221225786` (`0xC000013A`) はコンソールが閉じられて終わった印で、落ちたのではない

## サインアウトの知らせ (`end_session`)

`end_session` は、アプリがサインアウトのときに保存して終わるかを、実際にサインアウトせずに確かめる (D-252)。使うのは、その動きを確かめるよう頼まれたときだけ。同じプロセスの窓は全部閉じうるので、人が使っている窓があれば先に聞く。

```json
{ "type": "end_session", "process": "app.exe", "hwnd": 1234, "cancel": false, "timeout_ms": 10000 }
```

送る順は OS と同じ。窓ごとに終わってよいかを 1 つずつ問い合わせ、全部が同意したら、窓ごとに「終わる」を 1 つずつ伝えて、処理が終わるのを待つ。同意しない窓が出たか、返事が時間切れか、送れなかったか、`cancel: true` なら、問い合わせた窓に「終わらない」を伝える。その後、「終わる」を伝えたか、伝える前に窓が全部壊れたなら `timeout_ms` の残りまで、ほかは 1 秒 (残りが短ければ残り) まで、プロセスが終わるのを待つ。

結果は最上位の `end_session` に入る。

```json
"end_session": [
  {
    "action_index": 0, "hwnd": 1234, "process": "app.exe", "title": "メモ",
    "agreed": true, "told": "ending",
    "windows": [
      { "hwnd": 1234, "class": "AppMain", "reply": "agreed", "reply_ms": 0, "end": "returned", "end_ms": 0 },
      { "hwnd": 5678, "class": "AppHidden", "reply": "agreed", "reply_ms": 1, "end": "gone", "end_ms": 2710 }
    ],
    "exited": true, "exit_code": 0, "exit_ms": 2750
  }
]
```

| 欄 | 値 |
|---|---|
| `title` | 名指しの窓の題名。題名の無い窓なら空の文字列 |
| `agreed` | `true` 同意した窓があり、残りも同意したか壊れた / `false` 拒んだ窓がある / `null` 分からない (返事が時間切れ、送れない、途中で止めた、答える前に窓が全部壊れた) |
| `told` | `"ending"` 終わると伝えた / `"cancelled"` 終わらないと伝えた / `null` 何も伝えていない (1 枚にも問い合わせていないか、伝える窓が残っていなかったか、どの窓にも送れなかった) |
| `windows[].reply` | `"agreed"` / `"refused"` / `"timed_out"` / `"gone"` (窓が壊れた) / `"failed"` (送れない) / `null` (問い合わせていないか、返事を待つのをやめた。やめた窓は `end` が `"notified"`。置けなければ `"gone"` か `"failed"`) |
| `windows[].reply_ms` | 問い合わせてから返るまで。問い合わせていないか、途中か、送る前に窓が無くなっていたなら `null`。5000 を超えたら OS の目安 (5 秒) より遅い |
| `windows[].end` | `"returned"` 処理が終わった / `"gone"` 送った後に、窓のスレッドが終わった (多くはプロセスが終わった) か、受け取られる前に窓が壊れた。`end_ms` が `null` なら、送る前に窓が無くなっていて、送っていない / `"timed_out"` / `"failed"` / `"notified"` 待たずに置いた (「終わらない」は、置ければいつもこれ) / `null` 送っていないか、「終わる」を送ったが返りを待つのをやめた (止められたか期限。`told` が `"ending"` で `reply` が `"gone"` でない窓。届いていることがある) |
| `windows[].end_ms` | 「終わる」を送ってから返るまで。待たなかったか送っていないなら `null` |
| `exited`、`exit_code` | `closed` と同じ ([閉じた窓のプロセスが終わったか](#閉じた窓のプロセスが終わったか-exited)) |
| `exit_ms` | 最初の問い合わせから、プロセスが終わったと分かるまで (50 ミリ秒刻み)。終わっていなければ `null` |
| `note` | 「終わる」を伝えたのにプロセスが残ったときだけ。知らせの処理が終わって残ったのか (本当のサインアウトでは、ここで OS が終わらせうる)、処理が終わったと確かめられないのか (保存の途中かもしれない) を言う |

- 返事がどうでも (拒んだ、時間切れ、残った) `ok: true`、終了コード 0。結果は欄で読む
- 途中で止まると 6 で、`partial` は true。問い合わせの途中なら「終わらない」を、「終わる」を伝え始めた後なら残りの窓にも「終わる」を伝えてから返り、失敗の結果にも `end_session` が最後の状態で入る。伝えた「終わる」は取り消せない
- 「終わる」か「終わらない」を伝えた後か、送る窓が残っていないか、どの窓にも送れなかった後に最大実行時間が来たら、6 にせず、待つのをやめて成功で返る。停止の要求と人のマウスでは、伝えた後の待ちの間も 6 になる
- 人が操作中 (10) かは、名指しの窓ではなくプロセスで見る。前面の窓が同じプロセスの別の窓でも断る

限界:

- 本当のサインアウトそのものではない。OS は、5 秒を目安に応答しないアプリや、見える窓の無いアプリが拒んだときに、強制的に終わらせることがある。ai-cu はしない。セッション全体が終わる途中の、ほかのプロセスやファイルの状態も再現しない
- 届くのはそのプロセスだけ。同じアプリの別のプロセス (起動役、子、描画のプロセス) には送らない
- 送るのは、OS の窓の一覧に出る最上位の窓だけ。一覧に出ない窓 (日本語入力の候補の窓など) には送らず、結果にも出ない。メッセージ専用の窓にも送らない (本当のサインアウトでも届かない見込み。測っていない)。コンソールのアプリが受ける `CTRL_LOGOFF_EVENT` と、サービスへの知らせも送らない
- 設定のクラスの規則 (`deny.classes`、`allow.classes`) に当たる窓には送らず、そのことを結果にも出さない。クラスの規則のある設定では、全部の窓に届いたとは限らない。送らなくても、同じプロセスが終わればその窓も消える。守りたいときは、`deny.processes` か、`deny.actions` の `end_session` で断る
- 「終わる」が時間切れになった窓 (`end` が `"timed_out"`) が、まだそれを受け取っていなかったときは、OS が取り下げるので届いていない
- ai-cu のプロセスが強制終了されると (CLI の Ctrl+C、呼び出し側の制限時間での終了)、結論を伝えられない。問い合わせた窓に「終わらない」が届かず、アプリが終わる支度のまま残りうる。伝える途中なら、残りの窓に「終わる」が届かない。止めるときは、マウスか、停止の目印のファイルか、MCP の取り消しを使う
- CLI では、止めた直後に ai-cu のプロセスが終わる。送りかけの問い合わせが「終わらない」より後に届くと、アプリが終わる支度のまま残ることがある (常駐の MCP では送り直す)。「終わる」を送って待つ間に止めたときも、まだ受け取られていなければ、その窓にだけ届かない
- 止めた直後に、別の ai-cu (もう 1 つの MCP、MCP と CLI) から同じ窓へ送ると、後の回の「終わる」の後に、前の回の「終わらない」が届きうる。同じ MCP の中でも、前の回が問い合わせを送る直前で止まると、後の回が済んだ後にその問い合わせが届くことがある (コードを追って見つけた順で、起こしてはいない)
- `reply_ms` と `end_ms` は、相手の処理の時間に、ほかのメッセージの処理が先に走った分を含む

## 裏の窓を押す (`background_click`)

`background_click` は、裏の窓を前面にしないまま、その中の点を左ボタンで 1 回押す (D-260)。`click` は本物のマウスを動かすので、押した窓が前面に来る。前面にしたくないときだけこちらを使い、普段は `click` を使う。

```json
{ "type": "background_click", "process": "app.exe", "hwnd": 1234, "x": 800, "y": 600 }
```

本物の入力ではなく、窓へ押下と離しのメッセージを 1 つずつ置くだけなので、効かないアプリがある (Windows 11 のメモ帳のメニュー「ファイル」は、置けて成功が返ったが開かなかった)。成功は「置いた」ことだけを言い、効いたかは分からない。`find`・`text` か撮影で確かめ、効かなければ繰り返さず、`focus` してから `click` する。

結果は最上位の `background_clicked` に入る。操作に入った後の失敗でも、それまでに置いた分が最上位に出る。

```json
"background_clicked": [
  {
    "action_index": 0, "hwnd": 1234, "process": "app.exe", "title": "メモ",
    "x": 800, "y": 600,
    "receiver": { "hwnd": 5678, "class": "Button" },
    "note": "…"
  }
]
```

| 欄 | 値 |
|---|---|
| `hwnd`、`process`、`title` | 名指しの窓。`title` は撮影の許可が無ければ `null` (キーは残る。D-152) |
| `x`、`y` | 指定した点 (画面の物理ピクセル) |
| `receiver` | メッセージを置いた窓。点の下の最も深い子の窓 (Win32 のボタンなど) で、子が無ければ名指しの窓と同じ `hwnd`。無効な子と見えない子は飛ばす |
| `note` | 読み方と次の手。1 回の実行の最初の項目にだけ付く |

断る順は、許可 4、見つからない 12、管理者権限など 7、最小化 7 (`minimized`)、応答しない 7 (`not_responding`)、無効 7 (`target_disabled`)、対象が前面で人が操作中 10、点が中身の外 7 (`outside_client`)、点の下が別のプロセスの子の窓 7 (`other_process_child`)、窓の表示の倍率が画面と違うか確かめられない 7 (`dpi_scaled`)。どれも何も置いていない。置く時に窓が閉じていたか、置けない相手なら 12 で、これも何も置いていない。押下は置けて離しを置けなかったときは 8 で、`partial` が true になる (押し直さず、画面を確かめる)。窓の状態か、点の下の窓の読みに失敗したときも 8 だが、`partial` は false で、何も置いていない。

限界:

- カーソルの位置を自分で読むアプリ、生の入力を読むアプリ、ゲームには効かないことがある
- 左ボタンの 1 回だけ。右ボタン、2 度押し、修飾キーは無い
- タイトルバー、枠、スクロールバーなど、中身の外は押せない。アプリが中身の中に描いた自前のタイトルバーは、押しても効かないことがある
- 窓が他の窓に覆われていても届く (結果には書かない)。覆っている窓には何も届かない
- 文字だけの部品 (Win32 の static) の上の点は、その部品が受け手になり、後ろの親には届かない (本物のマウスなら親に届く)
- 点の下の子が無効か見えないときは子を選び直す。そのとき、グループボックスが受け手になることがある。何も押されず、`receiver.class` は `Button` のまま
- フォーカスは普通は移らない。続けて `type` や `key` を送っても、その窓には届かない
- 応答が遅い窓では、結果が返った後に押下が処理される
- 押した先のアプリが、自分で前面に出ることはある

## 窓を点滅させる (`flash`)

`flash` は、許可された窓の題名の帯とタスクバーのボタンを、決めた回数だけ点滅させる (D-264)。使うのは、点滅の間もアプリの動きやフォーカスの読みが崩れないかを確かめるとき。人への通知には使わない。

```json
{ "type": "flash", "process": "app.exe", "count": 3, "interval_ms": 200 }
```

`process` と `count` が必須。`count` は 1 以上 10 以下、`interval_ms` は 100 以上 1000 以下で、省略すると 500。外れは 3。`title` と `hwnd` は省略でき、省略するとそのプロセスの最前の窓に送る (`minimize` と同じ名指し)。

点滅の終わりを待たずに、すぐ次の操作へ進む。終わりの目安は `count` x 2 x `interval_ms` ミリ秒 (上の例なら 1200) で、待つなら `wait` を書く。点滅の間と後でフォーカスのある要素を読み比べる例:

```json
{
  "version": 1,
  "actions": [
    { "type": "focus", "process": "app.exe" },
    { "type": "flash", "process": "app.exe", "count": 3, "interval_ms": 200 },
    { "type": "wait", "ms": 300 },
    { "type": "find", "process": "app.exe", "element": { "focused": true } },
    { "type": "wait", "ms": 1500 },
    { "type": "find", "process": "app.exe", "element": { "focused": true } }
  ]
}
```

結果は最上位の `flashed` に入る。操作に入った後の失敗でも、それまでに送った分が最上位に出る。

```json
"flashed": [
  { "action_index": 1, "hwnd": 1234, "process": "app.exe", "title": "メモ", "count": 3, "interval_ms": 200 }
]
```

| 欄 | 値 |
|---|---|
| `hwnd`、`process`、`title` | 点滅を送った窓。`title` は撮影の許可が無ければ `null` (キーは残る。D-152) |
| `count`、`interval_ms` | 使った回数と速さ。`interval_ms` を省いたときは 500 |

断る順は、許可 4 (`title` で名指すなら撮影の許可も)、見つからない 12、管理者権限など 7、状態を読む前に消えた 12、応答しない 7 (`not_responding`)、送る直前に消えたか持ち主が替わった 12。どれも何も送っていない。応答しない窓を断るのは、点滅の知らせが列に残り、起きた後にまとめて届くため。

限界:

- 結果は送ったことだけを言う。OS が失敗を返さないので、点滅したかは分からない
- 残りの点滅は、実行が終わっても、緊急停止や失敗で止まっても続く (長くて約 20 秒)。途中で止める手は無い
- 点滅の途中で同じ窓にもう 1 度 `flash` を送ると、前の残りは捨てられ、新しい指定で始まる
- 終わった後も、タスクバーのボタンの色が、その窓を前面にするまで残ることがある
- 題名の帯だけ、タスクバーだけの指定は無い。題名の帯を自前で描くアプリでは、帯が点滅して見えるとは限らない (推定)

## 入力の届く先を限る (`target`)

最上位に `target` (省略可) を書くと、操作列の入力の届く先をそのアプリの窓に限る。違う窓に届くなら、その入力を送らずに 7 (`foreground_guard`、`reason` は `target_mismatch`) で断る。書かなければ、許可された窓ならどれにも送る。`focus` の書き忘れや、人の操作で前面が変わったときに、許可済みの別のアプリに入力が入るのを防ぐ (D-226)。

```json
{
  "version": 1,
  "target": { "process": "notepad.exe" },
  "actions": [
    { "type": "focus", "process": "notepad.exe" },
    { "type": "type", "text": "こんにちは" }
  ]
}
```

- `process` (必須) は実行ファイル名 (大文字小文字と `.exe` の有無は問わない)。`hwnd` (省略可) は `windows` の hwnd で、同じアプリの窓が複数あるときに書く。`title` は受けない (未知のフィールドで 3)。フォルダと `.exe` だけの名前 (`.exe`、`C:\x\`) は空とみなして 3
- 届く先の見方: マウスは点の下の窓、キーと文字は前面の窓、修飾キーつき (`modifiers`) の `click` / `double_click` は両方。`keys_before_release` を書いた `drag` は、点の下に加えて、キーの直前に前面の窓も見る (違えばキーを送らず、ボタンを終点で離して 7 の `target_mismatch`。D-239。前面が管理者権限の窓なら、離しが届いていないことがある。D-268)。入力の束ごとに、許可の判定が通った後に見る (許可の外の窓は今までどおりの理由で断る)。プロセス名を読めない窓は合わない
- `hwnd` を書くと、その窓と、その窓に属する窓だけを通す。属する窓は、所有の根がその窓のもの (ダイアログ) と、同じスレッドが出した、題名が無いかツールウィンドウの透けない窓 (メニュー、ツールチップ)。`process` も合うこと
- 途中で外れたら、残りを送らずに断る (`partial` が真)。`drag` は途中の点も見て、外れれば押したボタンを離して断るので、別のアプリへ落とすドラッグには `target` を書かない。押したままのキーとボタンを離す後始末には掛けない
- `error.detail` は、届く先の `window` と指定の `target`、マウスなら点の `point`
- 入力でない操作 (`focus`、`close`、`background_click`、`flash`、`clipboard`、`screenshot`、待ちなど) には掛からない (自分の `process` で名指す)。入力の操作が無い操作列に書くと 3
- 検証は操作に入る前に済ませる。`process` が空、`hwnd` が 0 なら 3、`process` が許可の外なら 4。その誤りの `action_index` は null で、文の頭が `target: `。`--dry-run` と `validate` の出力の形は変わらない
- 指定は操作列に 1 つ。複数のアプリをまたぐなら、アプリごとに `run` を分ける
- 一手ずつは、CLI なら `--target PROCESS` (`--target-hwnd N` も)、MCP なら入力の道具の引数 `target`
- 限界: 判定と送出の間に前面や点の下の窓が変わる隙は残る。同じアプリの中のどの要素に届くかは見ない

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
入力欄を `click` してすぐ打つと、アプリによっては (gpui など、クリックで移ったフォーカスを次の描画で入力欄に反映するもの) 最初の 1 文字が落ちる。そのため、操作列で `click` / `double_click` の次が `type`・`key`・`key_down`・`key_up` なら、間に 200 ミリ秒待つ (計画に `sleep` として出て、時間の予算に数える。間に `wait` を書けば、その待ちだけにする)。一手ずつの道具を別々に呼ぶときは、呼び出しの間が十分に長いので待たない (D-059)。

## 窓が応答しなかった時間を測る (`watch_responding`)

最上位に `watch_responding` (省略可) を書くと、操作列の間、裏で見張る窓に短い間隔で問い合わせ、答えが返らなかった区間の始まりと長さを結果の `watch_responding` に入れる。入力の操作は OS に渡せた時点で成功になるので、アプリがその後どれだけ固まったかはこれで見る (直す前と後を同じ操作列で比べるときなど)。書かなければ何も問い合わせず、結果にキーも無い (D-245)。

```json
{
  "version": 1,
  "watch_responding": { "process": "myapp.exe", "threshold_ms": 60 },
  "actions": [
    { "type": "click", "x": 640, "y": 360 },
    { "type": "wait", "ms": 3000 }
  ]
}
```

結果 (抜き出し):

```json
"watch_responding": {
  "hwnd": 1234, "process": "myapp.exe", "threshold_ms": 60,
  "watched_ms": 3020, "probes": 171, "longest_ms": 412,
  "unresponsive": [{ "at_ms": 18, "duration_ms": 412, "recovered": true }]
}
```

書く項目:

- `process` (必須) は実行ファイル名 (大文字小文字と `.exe` の有無は問わない)。`hwnd` (省略可) は `windows` の hwnd で、同じアプリの窓が複数あるときに書く (`process` も合うこと)。`title` は受けない (未知のフィールドで 3)
- `threshold_ms` (省略可。既定 60、10 以上 60000 以下) を超えた区間だけを返す。ちょうどの長さは載らない

結果の読み方:

- `unresponsive[]` は古い順。`at_ms` は答えが返らなかった最初の問い合わせを送った時刻で、起点は最上位の `elapsed_ms` と同じ (予告の間の後)。`duration_ms` は送ってから答えが返るまで
- `recovered` が false なら、見張りの間に答えが返らなかった。長さは実行の終わりか、窓が消えた時点まで (回復は待たない)
- `longest_ms` は 1 回の答えに掛かった一番長い時間で、しきい値以下でも出る。`watched_ms` は見張った長さ
- `probes` は応答したか時間切れになった問い合わせの数。0 なら測れていないので、`unresponsive` が空でも「固まらなかった」と読まない
- `omitted` は、100 件を超えて省いた区間の数 (無ければキーごと省く。`longest_ms` は省いた分も含む)
- `lost_at_ms` は、見張る窓が途中で消えて見張りが終わった時刻 (無ければキーごと省く)。窓が消えても実行は失敗にしない
- 操作に入った後の失敗と停止でも、失敗の出力の最上位 (`executed` などと同じ所) に入る。見張りを終えるのに掛かる時間 (長くて約 100 ミリ秒) は `elapsed_ms` に含めない

断る場合:

- 検証は操作に入る前に済ませる。`process` が空、`hwnd` が 0、`threshold_ms` が範囲の外なら 3。撮影の許可 (`general.capture_enabled`、`allow.actions` / `deny.actions` の `screenshot`。`windows` と同じ) が無いか、`process` が許可の外なら 4。その誤りの `action_index` は null で、文の頭が `watch_responding: `
- 見張る窓は、枠を出す前に 1 回だけ探す。無ければ 12 (`window_not_found`) で、何も送らない。許可の外の窓と ai-cu を起動した側の窓も、無いのと同じ 12。操作列の中でアプリの起動を待つなら、待つ `run` と測る `run` を分ける
- 管理者権限の窓は 7、見張りを始められなければ 8。どちらも操作に入る前で、何も送らない
- `--dry-run` と `validate` は見張らず、出力の形は変わらない
- 一手ずつのサブコマンドと道具には無い (送ったら終わるので、後の固まりが測れない)。1 つの操作を測るときも `run` に書く

限界:

- 見ているのは、窓のスレッドがメッセージを受け取るかだけ。描画や計算を別のスレッドでするアプリの遅れや、メッセージを汲みながら進まない処理は、応答していると読む
- 区間の始まりは、問い合わせの間隔 (約 15 ミリ秒) の分だけ遅れうる。PC が重いと、ai-cu の側の遅れも長さに混じる
- 最後の操作の後に起きる固まりは、後ろに `wait` を置かないと測れない
- 要素を読む操作 (`wait_for` の `element` など) は、それ自身が相手の窓のスレッドに仕事をさせる
