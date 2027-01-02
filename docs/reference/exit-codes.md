# 終了コード (詳細)

README の「終了コード」の詳細。[README に戻る](../../README.md#終了コード)

文中の `D-xxx` は、[判断の記録](../decisions.md) の番号。

コードと名前の並びの正は [README の表](../../README.md#終了コード) (`cargo test` が `ErrorKind` と突き合わせる)。`ErrorKind` を変えたら、このファイルの名前の節も直す (テストはこのファイルを見ない)。

## コードごとの意味

### `internal`

内部エラー

### `usage`

使い方の誤り (引数、端末なしでの引数なし起動)

### `invalid_script`

操作列の誤り (JSON、未知のフィールド、形、画面の外の座標)

`resize` の `logical: true` で、窓の画面の DPI で物理に換算した大きさが 16384 を超えたときも 3 で、何も送っていない。倍率は窓を見つけた後に分かるので、実行時に出る (`validate` と `--dry-run` では見えない)。論理の値を下げるか、物理で指定する (D-150)

`clipboard` の文が空のとき、65536 文字 (`char` の数) を超えるとき、改行 (LF・CR) とタブ以外の制御文字を含むときも 3 で、何も置いていない (D-157)

### `policy_denied`

設定による拒否 (総スイッチ、allow / deny、組み込みの拒否、上限、撮影の保存先の規則、パスワード欄への入力。保存先の形と既存ファイルの規則は設定では緩められないので path を直す)。窓の名指し (`find`、`tree`、`text`、`shot --window`、操作列の検証) で実行ファイル名が許可の外なら、窓が無くても 4 (名前だけの判定で、窓を探す前に断る。D-139)。パスワード欄の上の右クリックとパスワード欄へのドロップの 4 (`rule` が `general.password_input`) は、何も押していない。`detail.point` が読んだ点 (右クリックは押す点、ドロップは `drag` の `to`) で、`detail.window` は無い (D-149)。`drag` の `keys_before_release` のキーの直前に、前面のフォーカスがパスワード欄で断った 4 (`rule` は同じ) は、途中まで送ってあり (`partial` が真)、キーは送らず、押したボタンは終点で離してある (ドロップとして働きうる。前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)。`detail.window` は前面の窓で、`detail.point` は無い (D-239)。撮影の許可が無いときの `focus` / `resize` / `minimize` / `restore` / `flash` の `title` の指定と `close` も 4 (`rule` は撮影を断った軸。`general.capture_enabled`、`allow.actions`、`deny.actions` のどれか。D-152)。`end_session` は、自分の名前、`close`、撮影の 3 つの許可のどれが無くても 4 で (この順に見て、最初に断った軸を `rule` で言う)、`close` か撮影で断ったときは message の頭がそう言う (D-252)。`background_click` は、自分の名前と `click` の 2 つの許可のどちらが無くても 4 で (この順に見て、断った軸を `rule` で言う)、`click` で断ったときは message の頭がそう言う。点が `deny.regions` の中か `allow.regions` の外でも 4 (D-260)。画面を読む待ち (`wait_for` / `wait_stable` / `wait_change`) も、撮影の許可が無ければ検証で 4 (自分の名前の許可に加えて撮影の許可が要る。`rule` は撮影を断った軸。D-153)。操作列の `find` も撮影の許可が無ければ検証で 4 で、message の頭が撮影と同じ許可が要ることを言う (`rule` は撮影を断った軸。D-254)。`until` つきの `scroll` も、`scroll` の許可に加えて撮影の許可が要り、無ければ検証で 4 (`rule` は撮影を断った軸)、`until.process` が許可の外でも 4 (D-255)。操作列の `watch_responding` も、撮影の許可が無ければ検証で 4 (`rule` は撮影を断った軸)、`process` が許可の外でも 4 で、`action_index` は null、文の頭が `watch_responding: ` (D-245)。`clipboard` の文にも `type` と同じ `limits.max_text_len` と、改行を含めば `enter`、タブを含めば `tab` のキーの規則が掛かり、断れば 4 で何も置いていない (D-157)。待ちの合計の上限の 4 (`rule` が `limits.max_duration_ms`) は、縮められる待ちを `hint` の量だけ縮めれば設定を変えずに通る (focus や close などの決まった待ちは縮められない。D-210)

### `config`

設定ファイルの誤り (構文、未知のキー、未知の版、指定したファイルが無い)

### `stopped`

緊急停止 (目印のファイル、最大実行時間、マウスの移動 (判定はカーソルの位置のずれだけで、人の操作と別のプログラムの入力を見分けない。D-243))。操作の前の予告の間 (D-093) に目印のファイルで止まったときも 6 で、何も送っていない (`executed` が無い。MCP の取り消しは応答を返さない)。予告の間の利用者のマウスでは 6 にせず、静かになるのを待つ (上限まで静かにならなければ 10 の `lead_input`。D-184)。別の ai-cu の入力の錠を待つ間 (D-113) に目印のファイルか MCP の取り消しで止まったときも、錠の待ちの 6 で何も送っていない。`foreground` の `wait_for` が待つ間は利用者のマウスを見ない (人が対象の窓をクリックしに行くため。目印のファイル、MCP の取り消しと標準入力の EOF、最大実行時間は見る。待ち終えたら今のカーソルから見張りを始め直し、続く操作の間は今どおり 6 になる。D-167)。CLI の `wait-for --retry-for-ms` の待ちは、PC のスリープなどで 1 回分の最大実行時間を超えただけなら、6 にせず待ち続ける (目印のファイルでは 6 で止まり、待ち直さない。D-248)。`close` で窓が壊れた後、プロセスの終わりを待つ間 (窓の待ちと合わせて 1 秒まで) は利用者のマウスを見ない (目印のファイルでは 6 で、窓を閉じたことは `closed` に残る。MCP の取り消しと標準入力の EOF でも止まるが、応答を返さない。最大実行時間が来たら、6 にせず待つのをやめて成功で返る。続く操作があればその頭で 6 になる。D-249)。待ちと `find` だけの実行 (`screenshot` も `on_error` も無いもの) は、ai-cu の枠が見えていなければ利用者のマウスでは 6 にならない (D-233、D-254)

送ったマウスの移動が、別のアプリ (ゲーム、リモートデスクトップなど) が絞ったカーソルの動く範囲 (`ClipCursor`) に寄せられ、予定の位置から `mouse_threshold_px` を超えて離れたときも 6 で、`reason` が `cursor_clipped` (人の操作ではない)。`error.detail` はマウスの移動での停止と同じ 4 つに、範囲の `clip` (`x`、`y`、`w`、`h`) を足す。それより前の束は送ってある。人を待つ理由が無いので、MCP の止められた後の待ち (10) を立てず、枠も止められた扱いで消さない。範囲を読めないとき、予定の位置が範囲の中のとき、読んだカーソルが予定の位置を範囲の中へ丸めた点 (OS が寄せる先) から `mouse_threshold_px` を超えて離れているとき (範囲が掛かったのと同じ頃に人が動かした) は、今どおり `reason` の無い 6 (D-151)

操作列の `end_session` の途中で止まったときも 6 で、`partial` は true。問い合わせの途中なら「終わらない」を、「終わる」を伝え始めた後なら残りの窓にも「終わる」を伝えてから返り、失敗の結果の `end_session` に最後の状態が入る。伝えた「終わる」は取り消せないので、打ち直さずに `windows` で確かめる。結論を伝えた後の、プロセスの終わりを待つ間も、停止の要求と利用者のマウスでは 6 になる。最大実行時間だけは、結論を伝えた後か、送る窓が残っていないか、どの窓にも送れなかった後なら、6 にせず、待つのをやめて成功で返る (続く操作があればその頭で 6 になる。D-252)

### `foreground_guard`

フォアグラウンドガード (届く先のウィンドウが不許可、管理者権限、ウィンドウが無い、ai-cu を起動した側のウィンドウ。`focus`、`close`、`resize`、`minimize`、`restore`、`end_session`、`background_click`、`flash` の対象の権限 (管理者) での拒否 (許可の外と起動した側の窓は名指しで探さないので 7 にならず、見つからない扱い。D-139)、`window` で撮る対象が別のウィンドウに隠れているとき、撮る矩形に deny のウィンドウが見えているとき (`pixel` では点のどれかの 1x1 に見えているとき。何も読んでいないので、`detail.visible` にかからない点を選ぶ。D-146)、キーを送る前にフォーカスの要素を確かめる間に前面のウィンドウが変わったときも同じ。修飾キーつき (`modifiers`) の `click` / `double_click` で、前面の窓が許可されていないときも同じで、`detail.window` は前面の窓で、`point` は無い。D-137)。`reason` が `target_changed` なら、1 つの操作 (`type` か、repeat が 2 以上の `key` か `key_repeat`) の途中で前面が別のプロセスの窓に変わったので残りを送らずに止めた。それより前の文字や回は送ってある (`partial` が真。`key` と `key_repeat` なら `keys_sent` が送り終えた回数 (D-168、D-256)。`detail` に変わった後の `window` と最初の `pinned_pid`。D-100)。押したままの間 (`key_down` から `key_up` まで) の操作をまたぐ場合も `target_changed` で、`key_down` のときの前面のプロセスと違えば止める (操作の切れ目なら `partial` は偽。`pinned_pid` は押した窓の pid。押したキーは後始末で離してあり (前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)、`released_keys` に出る。hint は残りだけを送れと言わず、残りの操作の先頭に `key_down` を足して送るよう言う (残りに `key_repeat` があれば、足す押下の数え方も。D-256)。D-189)。drag の途中で断られたときも途中まで送ってあり (`partial` が真、`detail.point` が断った点)、押したボタンは離してある (D-132。前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)。`drag` の `keys_before_release` のキーの直前に前面の窓で断られたときも途中まで送ってあり (`partial` が真)、キーは送らず、押したボタンは終点で離してある (ドロップとして働きうる。前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)。`detail.window` は前面の窓で、`detail.point` は無い (`target` と違う `target_mismatch` も同じ。D-239)。押して保つ `click` (`hold_ms` が 1 以上) の離しの束で断られたときも同じく、押下の束は送ってあり (`partial` が真)、押したボタンは離してある。hint は drag の途中の文 (歩幅の組み直し) ではなく 7 の元の文 (D-181。どちらも、前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)

`target` を書いた入力で、届く先 (マウスは点の下、キーは前面、修飾キーつきのクリックは両方) が指定したアプリの窓でなければ、許可された窓でも `reason` が `target_mismatch` の 7 で、断った束は送っていない (`type` や `drag` の途中なら途中まで送ってあり (`partial` が真)、押したボタンは離してある。前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)。`error.detail` は届く先の `window`、マウスなら `point`、指定した `target` (`process` と、書いたときだけ `hwnd`)。最初の束から見るので、`target` に合わない前面への移りは `target_changed` より先にこの理由になる (同じ名前の別のプロセスへの移りは `target_changed` のまま)。キーなら `focus` で対象を前面にし、マウスなら点を取り直してから送る。通すために `target` を外さない (D-226)

マウスの点がどのモニターの上にも無い (仮想画面の外接矩形の中の、モニターの間の隙間) なら `reason` が `off_monitor` の 7、カーソルの動く範囲 (`ClipCursor`) の外なら `cursor_clipped` の 7 で、断った束は送っていない (OS がカーソルを近いモニターか範囲の中へ寄せ、判定していない窓にボタンが届くため。drag の途中なら途中まで送ってあり、押したボタンは離してある。前面が管理者権限の窓のときの例外は下の `elevated_front` の段落)。`error.detail` は `point` と `window: null` で、`cursor_clipped` には範囲の `clip` (`x`、`y`、`w`、`h`) も付く。判定は送る時のガードで行い、`validate` と `--dry-run` では見ない。範囲 (`GetClipCursor`) を読めなければ、送らずに 8 (5 なら 14 の `other_desktop`) (D-151)

マウスの入力の直前に、前面が管理者権限の窓なら `reason` が `elevated_front` の 7 で、断った束は送っていない。前面がその窓の間は、座標の下がどの窓でもマウスの入力を OS が捨て、失敗も検出できない (UIPI) ため。`error.detail` は前面の `window` だけで、`point` は無い。`focus` や座標の選び直しでは変わらないので、人間に別の窓を前面にしてもらう。点の判定 (許可の外の窓、`target_mismatch`、`off_monitor`、`cursor_clipped`、設定の 4) と、修飾キーつきのクリックの前面の判定 (この場合は `reason` の無い 7) が先で、それらが断ればその結果になる。ai-cu 自身が管理者権限のとき、前面が無いか読めないとき、前面の権限を読めないときは断らない。判定は束ごとに送る時に行い、`validate` と `--dry-run` では見ない。ボタンを押したまま (drag の途中、`hold_ms` の `click` の離し) のマウスの束が断られ、その時点の前面が管理者権限の窓なら、`reason` を問わず、押したボタン (修飾キーつきならそのキーも) を離す入力も届いていないことがあり、hint は途中の専用の文 (人間に別の窓を前面にして、同じボタンを 1 回押して離してもらう) になる。`drag` の `keys_before_release` の直前に断られ、その時点の前面が管理者権限の窓のときも、離しが届いていないことがある。7 の hint は同じ途中の専用の文に替わり、4 (パスワード欄) と 8 (判定の時間切れ) の hint は元の次の手のまま、「終点で離した」の句だけが、届いていないことがあると言う形に替わる (D-268)。`key_down` で押したままの間に止まったときは、止まった理由を問わず (停止の 6 なども)、後始末の離しの直前の前面が管理者権限の窓なら、hint の頭の一文が「離す入力を送ったが、届いていないことがある」に替わる (D-265、D-268)

`close` と `resize` の対象が無効 (モーダルのダイアログを開いている) なら、`reason` が `target_disabled` の 7 で、何もしていない。`resize` の対象が最小化か最大化なら、`reason` が `minimized` / `maximized` の 7 で、大きさの要求を置いていない。`resize` は窓を元に戻さないので、`minimized` なら `restore` で前面を変えずに戻してから、`maximized` なら人間に元に戻してもらってからやり直す (`minimized` は `focus` の 11 の reason と同じ値。D-150、D-182)。`resize` の対象が応答していない (`IsHungAppWindow`) なら、`reason` が `not_responding` の 7 で、大きさの要求を置いていない (置いた要求は列に残って後から効き、送り直しと重なるため)。数秒待って `windows` と撮影で確かめてから 1 回だけやり直し、だめなら人間に確かめる (D-150)。この 4 つの 7 には `error.detail` が無い。`minimize` の対象が無効か応答していなければ、`resize` と同じく `target_disabled` / `not_responding` の 7 で、最小化の要求を置いていない (`error.detail` は無い。次の手も同じ。D-182)。`restore` も同じで、無効か応答していなければ `target_disabled` / `not_responding` の 7 で、戻す要求を置いていない (`error.detail` は無い。D-182)

`restore` で、前面の窓が ai-cu を起動した側 (端末) でも対象と同じプロセスでもない (前面の窓が無いときも) なら、`reason` が `front_elsewhere` の 7 で、戻す要求を置いていない (人が別のアプリを使っている間に窓を画面に出さない)。`error.detail` は前面の窓の `window` (題名なし。無ければ null) と、前面が起動した側かの `foreground_is_host` (`focus` の 11 と同じ意味)。自分の `minimize` で前面が移っただけなら断らない (前面だった窓を同じ操作列 (MCP では前の呼び出しも) で最小化し、その後に人の入力が無く、前面が移った先のままのとき。CLI で最小化してから戻すなら、`minimize` と `restore` を 1 つの操作列に入れる。D-230)。人間に戻してもらうか、端末か同じアプリが前面のときにやり直す。端末が前面なのに `foreground_is_host` が false なら、起動した側に数えられない端末 (D-056) なので、人間に頼む (D-182)

`window` で撮る対象が別のウィンドウに隠れていて断った 7 (撮影の隠れ) の `error.detail` は、覆っている窓の `window`、隠れを見つけた点の `point`、その窓の見えている部分の外接矩形の `visible`、`see_through` (その窓が deny の窓の判定 (D-077) で覆いに数えない窓か。透けうる窓などで、条件は [「安全機能」](safety.md) の機密のウィンドウを撮らない項。真なら 7。同じアプリの付属の窓を数えない例外 (D-142) も、透ける窓には効かない)。`visible` と `see_through` は読めなければ省く (省く条件は [「使い方」](cli.md) の `error.detail` の一覧)。覆っている窓が OS の窓の一覧 (`EnumWindows`) に出ない窓 (日本語入力の候補の窓など) なら、重なりの順を使わず手前の窓を引かないので、`visible` は枠と撮る矩形の重なりになり、広めに出ることがある (D-250、D-251)。この窓は、`see_through` が偽でも、deny の窓の判定では覆いに数えない (D-251)。対象と同じアプリが対象の窓と同じスレッドで出した、題名が無いかツールウィンドウの窓 (ツールチップ、メニューなど) は、透けなければ隠れに数えない (設定で拒否された窓は機密の判定で断る。D-142)。ai-cu を起動した側の窓は撮る対象として探さないので、名指しすると見つからない 12 で `error.detail` は無い (D-139。以前は 7)。`focus` が通っても同じ 7 が続くなら、`focus` を繰り返さず `find` と `text` で読み、画像が要るならその窓 (`error.detail.window`) を片付けてもらうよう人間に頼む。`region` だけで撮り直さない (`region` だけの撮影には隠れの確認が無く、写り込みの守りの迂回になる。D-135)。`window` と一緒に渡した `region` は、その region の中だけで隠れを見る (D-178)。覆う窓が region の外にあれば撮れるので、窓の見えている部分だけが要るなら `window` と `region` を一緒に渡して撮る

撮影の隠れで、覆っている窓の `process` が `explorer.exe`、`class` が `ApplicationFrameWindow` なら、日本語入力 (IME) の予測や変換の候補の窓とみられる。対象が前面なら `focus` では消えない。変換を続けたまま撮るなら、同じ `window` の指定に、`visible` にかからない `region` を足す (候補の窓は打つたびに大きさが変わるので、`visible` はその失敗の時点のもの)。窓の全体が要るなら、自分が対象に打った変換に限り、`key` の `enter` で確定するか `esc` で取り消し、候補が消えてから撮る (入力欄の中身が変わる)。自分が打った変換でなければ、どちらも送らない (人の打ちかけの文字を確定するか消してしまう)。対象が前面でなければ `focus` を 1 回試し、それでも続くなら、その窓を片付けてもらうよう人間に頼む。MCP ではこの回だけ専用の `hint` が出て、CLI の `hint` は普通の隠れと同じ。見分けは名前とクラスだけの推定 (D-250)

操作列で `focus` した窓が前面なのに、マウスの点の下の窓 (`error.detail` に `point` と `window` がある 7。`target` と違う窓の 7 も含む。D-226) で断るときは、前面の切り替わりの直後の過渡とみなし、500 ms まで 50 ms ごとに確かめ直してから 7 になる。待つ間は何も送らず、通れば 1 回だけ送る。待ったなら message の末尾に待った時間が付く (hint と `error.detail` は変わらない)。押している最中 (drag の途中)、点そのものの判定 (`off_monitor`、`cursor_clipped`、点の下に窓が無い)、一手ずつの呼び出しどうしの間では待たない (D-175)

操作列の `watch_responding` で見張る窓が、応答を問い合わせてよい相手でない (管理者権限か権限を確かめられない窓、応答しないアプリの代わりに OS が出すゴーストの窓) ときも 7 で、操作に入る前なので何も送っていない (`executed` が無い)。`error.detail.window` は見張る対象。見張らずに操作するなら `watch_responding` を外す (D-245)

操作列の `end_session` では、設定にかかわらず送らないプロセスを名指ししたときも 7 で、何も送っていない (`reason` は付かない。理由は message)。対象は、シェル (`Progman` か `Shell_TrayWnd` の窓を持つプロセス)、`ApplicationFrameHost.exe`、TUI の端末の窓を持つプロセス (名指したのは、その端末と別の窓) と、管理者権限か権限を確かめられない窓。`error.detail.window` は名指しの窓。別の手で終わらせようとせず、何をしたいかを人間に伝える。ダイアログを開いていて無効な窓でも、`end_session` は断らない (`target_disabled` は出ない。D-252)

操作列の `background_click` で、窓か点が押せないときも 7 で、何も置いていない。`reason` は、対象の状態なら `minimized` (`restore` で前面を変えずに戻せる)、`not_responding`、`target_disabled`、点なら次の 3 つ (D-260)。どれにも `error.detail` は無い

- `outside_client`: 点が窓の中身の外 (タイトルバー、枠、スクロールバーなど)。窓が動いたか大きさが変わったかもしれないので、`find` で `center` を取り直す
- `other_process_child`: 点の下が、別のプロセスの子の窓。許可は名指しの窓のプロセスで見ているので、許可を見ていない窓には置かない。繰り返さず、`focus` してから `click` する
- `dpi_scaled`: 窓の表示の倍率 (DPI) が画面と違うか、確かめられない。押す点がずれうるので置かない。繰り返さず、`focus` してから `click` する

操作列の `flash` の対象が応答していないときも `not_responding` の 7 で、点滅を送っていない (知らせが列に残り、後からまとめて届くため)。数秒待って `windows` と撮影で確かめてから 1 回だけやり直し、だめなら人間に確かめる。`error.detail` は無い。最小化の窓、ダイアログを開いていて無効な窓、前面の窓は断らない (D-264)

### `os_error`

OS の呼び出しの失敗 (`SendInput`、撮影、保存)。UIA の読み取り (find、text、tree、wait_for の要素) が 30 秒で返らなければ 8。返らない読み取りが 4 本残っている間は読まずにすぐ 8 で、ai-cu を起動し直すまで続きうる (D-104)。読みの途中で UIA が時間切れを返したら (対象のアプリが固まったとき)、残りを読まずに 8 (既定の待ちでは UIA の処理の時間切れ 20 秒の 1 回分。20 秒は Microsoft Learn の既定値からの推定で、測っていない。D-110)。時間切れで読めなかった要素を `skipped` に数えたり、属性を空にして入れたりはしない。`drag` の `keys_before_release` のキーの直前のパスワード欄の判定が時間切れになった 8 は、途中まで送ってあり (`partial` が真)、キーは送らず、押したボタンは終点で離してある (ドロップとして働きうる。前面が管理者権限の窓のときの例外は上の `elevated_front` の段落。D-239)。入力の錠 (D-113) を作れない・開けない・試せないときも 8 で、何も送っていない (`executed` が無い)。message が権限の違うプロセスの錠か、同じ名前のミューテックスでない物を言うときは、やり直しても直らないので人間に伝える

`resize` では、`logical: true` で窓の画面の DPI を読めないとき、窓の大きさの読みが物理と見なせない (中身か枠が外側より大きい) とき、読みそのものに失敗したときも 8 で、大きさの要求を置いていない。窓を見つけた後に分かるので、`validate` と `--dry-run` では見えない (D-150)

`clipboard` では、別のアプリがクリップボードを開いていて、50 ミリ秒おきに 1 秒試し直しても開けなければ 8 (`reason` が `clipboard_busy`。message の末尾に最後の `GetLastError` が付く) で、中身は変わらない。少し待って `clipboard` の手だけを 1 回置き直す。印の登録や置き場の確保に失敗したときも、開く前なので中身は変わらない 8。中身を空にした後に置けなかったときは 8 で `partial` が true になり、クリップボードは空 (元の中身は失われている。D-157)

撮影 (`pixel` も) の機密の判定 (設定の `deny.processes` か `deny.classes` があるとき) で、最上位の窓の一覧を読み切れなかったときも 8 (message に「最上位の窓の一覧を読み切れない」が入る) で、その撮影はしていない (`pixel` は 1 点も読んでいない)。deny の窓を見落としたまま撮らないため。たどる間に窓が閉じたり順が変わったりする競合が、5 回たどっても収まらなかったとみられる (D-251)。少し待って、その撮影だけを 1 回やり直す。続くなら人間に伝える

操作列の `watch_responding` で、見張りのスレッドを始められなかったときも 8 で、操作に入る前なので何も送っていない (`executed` が無く、`on_error` の 1 枚も撮らない。D-245)

操作列の `end_session` で、知らせを送るスレッドを始められなかったときも 8 で、何も送っていない (`partial` は false。D-252)

操作列の `background_click` で、押下は置けたが離しを置けなかったときも 8 で、`partial` は true (窓が閉じたか、メッセージの列が一杯)。押下は届いているので押し直さず、`find`・`text` か撮影で確かめる。窓の状態か、点の下の窓の読みに失敗したときも 8 だが、そのときは何も置いておらず、`partial` は false (D-260)

### `forbidden_dev_env`

開発シェル (`AI_CU_DEV_FORBID_REAL_INPUT`) での実入力と実画面の撮影の拒否

### `user_active`

人が操作中 (最後の入力から `capture.min_idle_ms` 未満) なので、`shot` を撮らなかった、`pixel` で色を読まなかった (D-146)、`focus` で前面にしなかった、または前面にある対象を `close` で閉じなかった、`resize` で大きさを変えなかった、`minimize` で最小化しなかった (対象かその所有するダイアログが前面のときだけ判定する。D-150、D-182)、`restore` で戻さなかった (前面によらず判定する。D-182) (`close`、`resize`、`minimize`、`restore`、`end_session`、`background_click` は、同じ操作列 (MCP では前の呼び出しを含む) の ai-cu の入力の後に人の入力が無ければ断らない (D-172、D-186))。`reason` が `keys_held` なら、キーかマウスのボタンが押されたままなので、操作列の入力を何も送らなかった (押されたままのキーを人に確かめる。D-066)。`reason` が `lead_input` なら、操作の前の予告の間 (画面の縁に枠を出してから動かすまで) に人のマウスかキーボードの入力が続き、上限 (`indicator.lead_max_ms`) まで静かにならなかったので、何も送らずに止めた (`detail` に `idle_ms`、`lead_ms`、`quiet_ms`、`min_idle_ms`、`lead_max_ms`、`waited_ms`。意味は [CLI](cli.md)。人が離れるのを待って 1 回だけやり直す。MCP では `status` の `retry_after_ms`。D-093、D-184)

`clipboard` は前面によらず判定し、人が操作中ならクリップボードに置かずに 10 で止まる。ai-cu 自身の入力の直後も操作中に数えるので、置く順は `[clipboard, click 欄, key ctrl+v]` にする (入力の後に置くなら 3 秒以上の `wait` を挟むか、呼び出しを分ける。D-157)

操作列の `end_session` は、前面の窓が対象と同じプロセスのもの (名指しの窓でなくても) で、人が操作中なら、何も送らずに 10 で止まる (`error.detail` は `idle_ms` と `min_idle_ms`)。そのプロセスの窓は一緒に終わりうるため。ai-cu の入力の後の扱いは `close` と同じ (D-172、D-186、D-252)

操作列の `background_click` は `close` と同じく、対象 (または対象に所有されたダイアログ) が前面で、人が操作中のときだけ、何も置かずに 10 で止まる (`error.detail` は `idle_ms` と `min_idle_ms`)。別の窓が前面なら、この判定では断らない (予告の間の `lead_input` の 10 は、前面によらず掛かる。D-260)

操作列の `flash` には、対象が前面かどうかによるこの判定を掛けない。前面の窓を人が操作していても点滅させる (前面も入力も動かさないため)。予告の間に人の入力が続いたときの `lead_input` の 10 は、画面を変える他の操作と同じく掛かり、何も送っていない (D-264)

### `focus_failed`

`focus` の対象を前面にできなかった (見つからない、最小化、閉じられた、Windows が断った。`error.reason` で分かる)。最小化 (`minimized`) なら、`focus` は復元しないので、`restore` で前面を変えずに戻してから `focus` し直す (`restore` が 7 の `front_elsewhere` なら人間に戻してもらう。D-182)。断られたときは前面のプロセスで分ける: 前面 (キーの届く窓) が別のアプリ (`refused_other_app`。人が使っている、または前面のまま置かれている。対象の窓が一番手前に見えていても前面とは限らない。人に頼むときは対象の窓を 1 回クリックしてもらう)、前面は ai-cu を起動した側なのに断られた (`refused_host_front`。常駐の `ai-cu mcp` では、補助プロセスを試しても前面にならなかったときなど。試したかは `error.detail` の `helper`)、前面を確かめられない (`refused_unknown`)。`refused_other_app` で前面が端末のアプリ (`WindowsTerminal.exe` など) なら、コンソールのアプリのために既定のターミナルが開いた対象自身のコンソールの窓のことがある (起動し直すなら新しいコンソールを作らせない。PowerShell なら `Start-Process -NoNewWindow`。message と MCP の hint も言う。D-159)。対象も同じ端末のアプリなら、同じアプリの別の窓の文が先になる (D-259)。`refused_other_app` には、前面が対象と同じアプリの別の窓の場合も入る (message がそう言う)。そのときに `wait_for` の `foreground` で待つなら、`hwnd` で対象を名指す (実行ファイル名だけだと、今の前面の窓ですぐ満たされることがある)。どの窓が前面かは `error.detail` の `foreground_hwnd` と `foreground_pid` で分かる (`windows` の `hwnd`・`pid` と比べる。読めなければ null。題名は出さない。前面が許可の外の窓なら `windows` の一覧には無い。D-259)。入力は送っていない (タスクバーのボタンは点滅しうる)。人に前面にしてもらうよう頼んだ後は、`wait_for` の `foreground` (CLI は `ai-cu wait-for <exe> --foreground`、MCP は道具 `wait_for` の `foreground: true`) で対象が前面になるのを待ってから続ける (D-167)。`refused_other_app` で、人が端末に戻るだけでもよければ `or_host: true` (CLI は `--or-host`) も付け、`waited[].front` が `host` なら数秒空けて `focus` を 1 回やり直す (D-199。`refused_host_front` では付けない。すぐ満たされて同じ断りになる)

### `window_not_found`

対象のウィンドウ (`screenshot` の `window`、`shot --window`、`find`、`tree`、`text`、`wait_stable` と `wait_change` の `window`) が見つからない、最小化されている、または画面の外。撮影の `window` と一緒に渡した `region` が、窓の矩形 (画面で切り詰めたもの) に収まらないときも 12 (`error.reason` が `region_outside_window`。窓が動いたか大きさが変わった。D-178)。撮影も読み取りもしていない (操作の後の `--shot` や、操作列の `screenshot` か `find` なら、どこまで済んだかは最上位の `executed` で分かる)。`close` の対象が見つからない、または `WM_CLOSE` を置けなかったときも 12 で、何も閉じていない。`resize` の対象が見つからない、窓の大きさを読む前に消えた、または大きさの要求を置けなかったときも 12 で、大きさは変えていない。ただし `partial` が true の 12 は、大きさの要求を置いた後の読み直しで窓が消えたもので、打ち直さず `windows` で確かめる (D-150)。`minimize` も同じで、対象が見つからない、状態を読む前に消えた、要求を置けなかったときは 12 で何もしておらず、`partial` が true の 12 は最小化の要求を置いた後に窓が消えた (D-182)。`restore` も同じで、`partial` が true の 12 は戻す要求を置いた後に窓が消えた (D-182)。操作列の `watch_responding` で見張る窓が始めに無いときも 12 で、操作に入る前なので何も送っていない (`executed` が無い。起動を待つなら、待つ run と測る run に分ける。見張りの途中で消えたときは失敗にせず、結果の `lost_at_ms` に出る。D-245)。対象が最小化されていて 12 なら、`restore` で前面を変えずに戻してからやり直す (`restore` が 7 の `front_elsewhere` なら人間に戻してもらう。D-182)

`until` つきの `scroll` では、`until` の窓が始めに無いか最小化のときのほかに、回している途中で窓が閉じたか最小化されたときも 12 になる。`partial` が true なら途中まで回した後なので、そのまま打ち直さず、`windows` で窓を確かめる。それより前の操作がどこまで済んだかは `executed` で分かる (D-255)

名指しは `windows` に出る窓 (設定のプロセスとクラスの判定を通り、ai-cu を起動した側でない。操作列ではさらに TUI の端末でない) だけから探す。許可の外と起動した側の窓は、あっても見つからないときと同じ 12 で、message も同じ (末尾に「許可の外と ai-cu を起動した側の窓は探さない (windows に出る窓だけを名指しできる)」が付く)。`focus` の 11 の `not_found` も同じ (D-139)。`hwnd` を渡したなら、process と title にも合う窓が無いときも同じ 12 (`focus` は 11) で、message の対象の表示に `hwnd=0x..` (16 進) が付く。`windows` で hwnd が今もあるかを確かめる (D-180)。別の仮想デスクトップにあるなどで画面に出ていない窓 (cloaked) も `windows` の一覧に出ないので、アプリが動いていても 12 になる。`windows --include-hidden` の `hidden_windows` に、`state` が `cloaked` で出るかで確かめられる。`allow.processes` に名前のあるプロセスなら、既定の結果の `cloaked_allowed` にも名前が出る (題名の無い窓とツールウィンドウは数えない。D-257)。`windows` に出ていない窓を名指ししていないかを確かめ、出ていなければ、まず `windows --include-hidden` の `hidden_windows` を見る。`cloaked` で出ていれば許可は足りているので、人間に窓を今のデスクトップへ出してもらう。そこにも無ければ、起動しているかを確かめ、人間に許可を頼む

操作列の `end_session` は、`hwnd` と実行ファイル名に合う窓が無いときに 12 で、何も送っていない。見える窓のほかに、許可済みのプロセスの隠れた窓 (`windows --include-hidden` の `hidden_windows` に出る窓) も名指せるので、message の末尾は「許可の外と ai-cu を起動した側の窓は探さない (windows か、include_hidden の hidden_windows に出る窓を名指しできる)」になる。許可の外、起動した側、TUI の端末の窓そのものは、あっても同じ 12 で、message も同じ。対象のプロセスを開けなかったときと、送る前に窓の持ち主が替わったときも 12 で、何も送っていない (message がそう言う。D-252)

操作列の `background_click` は、`hwnd` と実行ファイル名に合う窓が無いとき、押す前に窓が消えたとき、メッセージを置けなかったときに 12 で、何も置いていない。隠れた窓は名指せない (D-260)

操作列の `flash` は、名指しに合う窓が無いとき、状態を読む前に窓が消えたとき、送る直前に窓が消えたか持ち主が替わったときに 12 で、点滅を送っていない (どれかは message)。最小化の窓は 12 にならず、点滅させる (D-264)

`error.detail.window` (7 と同じ形) は、撮影の対象 (`screenshot`、`shot --window`、`wait_stable` と `wait_change` の `window`) のときだけ入る。最小化は許可された窓のときだけで、画面の外はいつも入り、見つからないときは無い (D-135)。`region_outside_window` の 12 では、`error.detail.window` に画面で切り詰めた窓の矩形の `rect` (`x`、`y`、`w`、`h`) が足され、渡した region が `error.detail.region` (`x`、`y`、`w`、`h`) に入る。region は画面の座標のまま、`error.detail.window.rect` の中に作り直す (要素の位置は `find` で取り直す)。画面の外にはみ出す region は、`window` と一緒でも 12 ではなく、実行の前に断る (操作列と一手ずつの `--shot` は検証の形の誤り、`shot` と MCP の `shot` 道具は 2。D-178)

### `element_not_found`

`text` の条件で、文字列を持つ要素が無い (パスワードの要素は読まずに飛ばし、飛ばしたときは message の末尾に「(パスワードの要素 N 個は読まない)」が付く。D-090)。一致したが値を持たない要素があれば、その数を「(一致した要素 N 個は文字列 (値) を持たない。名前は find で読む)」と添える (D-154)。何もしていない

### `desktop_unavailable`

画面がロックされているか、スクリーンセーバー、UAC などの別の画面が前面にある (`error.reason` は `screensaver`、`other_desktop`、`locked` (セッションのロック) のどれか)。待っても再試行しても直らないので、人間に解除を頼む。`executed` が無ければ何も送っていない (D-066、D-067)。`restore` は前面を読めないので、ロック中とスクリーンセーバー中は操作の直前にも確かめて 14 で断り、戻す要求を置いていない (D-182)

### `wait_timeout`

`wait_for`、`wait_stable`、`wait_change` の条件が時間内に満たされなかったか、`until` つきの `scroll` が、要素の見えないまま止まった。

`until` つきの `scroll` は、途中まで回した後でも 15 になる。回したノッチ数は `error.detail.clicks_sent` (符号つき。0 なら何も送っていない) で、止まった理由は `error.reason` と `error.detail.stopped_by` (同じ値) の `limit_reached` (`clicks` の数だけ回した)、`not_moving` (続けて 3 ノッチ、回しても要素が動かなかった)、`timeout` (`timeout_ms` を過ぎた) のどれか。`error.detail` にはほかに `timeout_ms`、`elapsed_ms`、`window` (題名なし)、`element` (最後に読んだ、合う要素の最初の 1 つの `{type, rect, clipped, offscreen}`。無ければ null) が入る。同じ操作をそのまま打ち直さず、`find` か `shot` で今の位置を見てから、向きと上限、回す点、要素の名前と種類、`timeout_ms` のうち理由に合うものを見直す ([操作列 JSON](actions.md#要素が見えるまで回す-scroll-の-until)。D-255)

待ち (`wait_for`、`wait_stable`、`wait_change`) の 15 は、何も送っていない (操作列なら、それより前の操作は済んでいて `executed` で分かる)。`error.detail` に `timeout_ms`、`checks` (確かめた回数)、`unmet` (`wait_for` は `window` / `element` / `text` / `foreground`。`foreground` は窓はあるが前面でない (`absent` なら前面のまま。`or_host` なら、ai-cu を起動した側と分かっている窓も前面でない。端末が前面なのにこれなら、その端末は起動した側に数えられていない。D-199)。`text` は要素はあるが文字列の条件がそろわない (一致した要素が値を持たないときも。そのときは message の末尾に値を持たない要素の数と、名前の変化は `element.name` で待つことが付く。D-154)、`wait_stable` は `stable`、`wait_change` は `change`)、`window` (最後の判定で見た対象。題名なし。無ければ null)。CLI の `wait-for --retry-for-ms` では、`timeout_ms` と `checks` は始めからの合計で、途中で返る `window` の `timeout_ms` はそこまでに待った長さ (PC のスリープなどで 1 回分の最大実行時間を超えた回の `checks` は入らない。D-248)。`trace` を付けた `wait_for` では、待つ間の名前の移り変わりの `trace` (件 `{elapsed_ms, names}` の配列。窓が無い回は `window_missing`、読みが切れた回は `truncated`。題名は入れない) と、古い方を捨てたときだけ捨てた件の数の `trace_dropped` も入る (D-169)。`observe: true` の `wait_for` が 15 になるのは、対象の窓を 1 度も読めなかったときだけ (`unmet` は `window`。読めていれば、時間が来たら成功。D-211)。画面の待ちでは、最後に撮った矩形の `rect` と最後の比較の差の `last_changed_ratio` も入る。同じ条件で繰り返し待たない。ただし `unmet` が `foreground` で、人に対象の窓を前面にしてもらうのを待っているなら、人に頼んだかと `windows` の `foreground` で今の前面を確かめてから、同じ条件で待ち直してよい (人の操作の待ちの例外。前面にしようとして click や Alt+Tab を使わない。D-167)。MCP では、この 15 の hint が、呼び出しの制限時間を越えて待つ書き方 (guide の節 `wait_for` にある、シェルから CLI の wait-for を裏で回す書き方) を指す (D-190)。CLI の hint は、この待ちだけを `wait-for --foreground --retry-for-ms` に替えてシェルの裏で待つ書き方を言う (D-248)。`wait_for` なら `windows`、`find`、`text`、`shot` で状態と条件を見直す (D-068)。`wait_for` は許可の外と起動した側の窓を無いと数えるので、そうした窓を待つと時間切れの 15 になる (`unmet` が `window` の 15 は、message の末尾に 12 と同じ名指しの範囲の 1 文が付く。D-139)。画面の待ちなら `shot` で今の画面を見て、動き続ける部分 (動画、スピナー、点滅) があれば `region` を狭めるか `threshold` を上げ、変わるのを待っていたなら待つ前に既に変わっていなかったか (待ち始めの画像が基準になる) を確かめる (D-081)

### `input_busy`

別の ai-cu (別の AI か、人が動かしている ai-cu) が画面を変える操作の最中か、人が設定の画面 (TUI) を開いていて (TUI は開いている間ずっと入力の錠を持つ。D-147)、30 秒待っても終わらなかった。ai-cu の開発の実機テスト (`cargo test -- --ignored`) が走っている間も同じ (D-244)。何も送っていない。`error.detail.waited_ms` に待った長さ。数十秒待って 1 回だけやり直し、続けて断られるなら人間に別の AI の動きと、設定の画面を開いたままにしていないかを確かめてもらう (D-113)

## 設定による拒否の rule と fix

4 と、許可の外れで断る 7 (入力の届く先。`focus`、`close`、`resize`、`minimize`、`restore`、`end_session`、`background_click`、`flash` の対象は許可の外なら名指しで探さないので 7 にならない。D-139) には、当たった設定のキーの `error.rule` と人間向けの直し方の `error.fix` が付く ([「使い方」](cli.md) の出力の形。D-079)。撮る矩形に deny のウィンドウが見えている 7 と、プロセス名を読めない窓の `deny.processes` (D-145。床なしの文も出さない) は `rule` だけで、`fix` は付かない。
