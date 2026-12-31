//! テスト用の装置のモックと補助。実デスクトップには一切触れない (D-006)。
//! 結合テストからも使えるように公開している。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use crate::config::EnvLookup;
use crate::device::{
    BackendError, ClickReceiver, ClipboardSet, Clock, CoverTraits, Desktop, ExitState, ExitWatch,
    FrameState, HeldInputs, HelperOutcome, HiddenWindow, Image, Indicator, InputDesktop,
    InputEvent, InputLock, InputSink, PostedClick, ShowCmd, StackWindow, TopWindow, WindowGeometry,
    WindowInfo, WindowOwner, WindowPlacement, WindowPresence,
};
use crate::end_session::{Answer, EndResult, Reply, SessionEnding, SessionProgress, Told};
use crate::geometry::{Point, Rect};
use crate::response_watch::{ResponseWatch, WatchOutcome};
use crate::run::ImageWriter;
use crate::runner::DeviceFactory;

/// 差し替えの列 (`World::elements_seq`、`World::top_seq`、`World::tree_seq`) に 1 要素を、`n` の昇順を保って入れる (同じ `n` は後に)
fn insert_seq<T>(seq: &mut Vec<(usize, T)>, one: (usize, T)) {
    let at = seq.partition_point(|(n, _)| *n <= one.0);
    seq.insert(at, one);
}

/// 差し替えの列から、`calls` 回目 (0 始まり) の呼び出しまでに来た要素を取り出し、最後の一覧を返す (無ければ None)
fn take_due<T>(seq: &mut Vec<(usize, T)>, calls: usize) -> Option<T> {
    let due = seq.partition_point(|(n, _)| *n <= calls);
    seq.drain(..due).last().map(|(_, list)| list)
}

/// `World::tree` の一覧 (ウィンドウの hwnd, 深さ, 要素)
pub type TreeRows = Vec<(usize, usize, crate::elements::UiElement)>;

/// モックの世界の状態。sink と desktop で共有する。
#[derive(Debug)]
pub struct World {
    pub screen: Rect,
    pub cursor: Point,
    /// 送られたバッチ (1 回の send が 1 要素)
    pub sent: Vec<Vec<InputEvent>>,
    /// `sent` の各束を送った模擬の時計の時刻 (`sent` と同じ順。D-174)。`last_input_at_ms` は人の入力の模擬にも
    /// 書き換わるので、送った時刻はここで見る
    pub sent_at_ms: Vec<u64>,
    pub foreground: Option<WindowInfo>,
    /// 座標の下のウィンドウ。最初に一致した矩形のものを返す。どれにも一致しなければ `default_window`
    pub windows_at: Vec<(Rect, WindowInfo)>,
    /// window_at が windows_at を見る時刻の範囲 [from, until) (重なりが現れる・消える。D-082)。None は制限なし
    pub windows_at_from_ms: Option<u64>,
    /// `windows_at_from_ms` と組の、範囲の終わり (この時刻から重なりが消える。D-082)。None は制限なし
    pub windows_at_until_ms: Option<u64>,
    /// 窓の読み 1 回にかかる時間 (D-175)。`foreground_window` と `window_at` が呼ばれるたびに `now_ms` をこの分
    /// だけ進める (失敗を返す読みでも進む)。既定は 0 (時計は進まない)
    pub window_read_ms: u64,
    pub default_window: Option<WindowInfo>,
    pub self_elevated: bool,
    /// send がこのエラーを返す (送られた記録は残らない)
    pub refuse: Option<BackendError>,
    /// n 回目 (0 始まり) の send の後に、利用者がカーソルをこの位置へ動かしたことにする
    pub user_moves: Vec<(usize, Point)>,
    /// n 回目 (0 始まり) の send の後に、前面をこの窓に差し替える (type の途中で前面が変わるのを模す。D-100)
    pub foreground_after_sends: Vec<(usize, WindowInfo)>,
    /// 時計: 現在のミリ秒と、眠った合計
    pub now_ms: u64,
    /// トップレベルのウィンドウの一覧 (前面から奥へ)
    pub top: Vec<TopWindow>,
    /// 題名の帯 (WM_NCHITTEST で HTCAPTION になる範囲) をウィンドウごとに
    pub captions: Vec<(usize, Rect)>,
    /// 最後の入力からの経過 (ミリ秒)。既定は十分に長い (人は操作していない)
    pub idle_ms: u64,
    /// `set_foreground` を OS が受け付けるか (受け付けると、その `top` のウィンドウが前面になる)。D-050
    pub focus_accepts: bool,
    /// 受け付けたと返すが前面は変わらない (タスクバーの点滅だけの場合)
    pub focus_no_effect: bool,
    /// 受け付けると、対象の代わりにこのウィンドウが前面になる (同じプロセスのモーダルダイアログなど)
    pub focus_redirect: Option<WindowInfo>,
    /// 受け付けると同時に対象が閉じられる (一覧から消え、前面は変わらない)
    pub focus_closes: bool,
    /// `set_foreground` が呼ばれた後、前面のウィンドウはこの回数だけ読め、その次から失敗する (D-056 の `refused_unknown`)
    pub foreground_reads_after_focus: Option<usize>,
    /// `set_foreground` が呼ばれた後に前面のウィンドウを読んだ回数
    pub foreground_reads: usize,
    /// `foreground_window` が呼ばれた回数 (focus の有無によらず、失敗した読みも数える。D-167)
    pub foreground_calls: usize,
    /// `(n, fg)`: n 回の `foreground_window` の後 (0 始まりで n 番目の呼び出しの前) に `foreground` を fg に置き換える
    /// (待っている間に人が前面を移すのを模す。D-167)
    pub foreground_after_reads: Option<(usize, Option<WindowInfo>)>,
    /// 所有関係 (ウィンドウ, 所有者の根)。無ければ自分自身が根
    pub owners: Vec<(usize, usize)>,
    /// 覆う窓の性質 (ウィンドウ, 性質)。無ければ `cover_traits` は None (D-142)。既定は空
    pub cover_traits: Vec<(usize, CoverTraits)>,
    /// 窓を作ったスレッド (ウィンドウ, スレッドの id)。無ければ `window_thread` は None (D-142)。既定は空
    pub threads: Vec<(usize, u32)>,
    /// ポップアップらしい窓 (名指しで後に回す。D-143)。既定は空
    pub popup: Vec<usize>,
    /// `set_foreground` に渡されたハンドル (呼ばれた順)
    pub focus_calls: Vec<usize>,
    /// 前面化の補助プロセスの結果 (D-057)。`Accepted` なら、その `top` のウィンドウが前面になる。既定は `Refused`
    pub helper: HelperOutcome,
    /// 補助が `Accepted` を返しても前面は変わらない (タスクバーの点滅だけの場合)
    pub helper_no_effect: bool,
    /// 補助の間に対象が閉じられる (一覧から消え、前面は変わらない)
    pub helper_closes: bool,
    /// `set_foreground_by_helper` に渡されたハンドル (呼ばれた順)
    pub helper_calls: Vec<usize>,
    /// UI Automation の要素 (ウィンドウの hwnd, 要素)。木の順 (D-054)
    pub elements: Vec<(usize, crate::elements::UiElement)>,
    /// `post_close` に渡されたハンドル (呼ばれた順。D-062)
    pub close_calls: Vec<usize>,
    /// `WM_CLOSE` を置けたと返すが、ウィンドウは残る (保存の確認を出すアプリ)
    pub close_kept: bool,
    /// `post_close` が置けなかった (false) と返す
    pub close_fails: bool,
    /// `WM_CLOSE` を置くと窓は一覧 (`top`) から消えるが、ハンドルは残って隠れる (トレイに入るアプリ。D-096)
    pub close_hides: bool,
    /// 隠れた窓 (`top` から外した要素をそのまま持つ。また見えるときは `top` に戻す。D-096)
    pub hidden: Vec<TopWindow>,
    /// `post_close` が呼ばれた模擬の時計の時刻 (呼ばれた順。置けなかった呼びも記録する。D-174)
    pub close_at_ms: Vec<u64>,
    /// Some(t) なら、模擬の時計が t 以上のときの `post_close` は、対象を `top` に残したまま置けなかった (false) と
    /// 返す (置く前に対象が閉じられたことを模す。D-174)。`close_calls` と `close_at_ms` には積む。既定は None
    pub close_post_fails_from_ms: Option<u64>,
    /// 最後の `post_close` と `begin_end_session` の遅いほうから何ミリ秒で、窓の持ち主のプロセスが終わるか (D-249、
    /// D-252)。None は終わらない。既定は `Some(0)`
    pub close_exit_after_ms: Option<u64>,
    /// 終わったプロセスの終了コード。None は「終わったが読めなかった」。既定は `Some(0)`
    pub close_exit_code: Option<u32>,
    /// `watch_exit` がプロセスを開けない (`Ok(None)`)
    pub close_exit_unopened: bool,
    /// `watch_exit` の口が、終わったかを確かめられない (`ExitState::Unknown`)
    pub close_exit_unknown: bool,
    /// `watch_exit` に渡されたハンドルと pid と、そのときまでの `post_close` の回数 (呼ばれた順)
    pub exit_watches: Vec<(usize, u32, usize)>,
    /// `process_windows` が返す窓 (D-252)。空なら、`top` と `hidden` から、渡された窓と同じ pid の窓を集める
    /// (渡された窓が無ければ空)。既定は空
    pub process_windows: Vec<WindowInfo>,
    /// 送り始めてから何ミリ秒で、どの進み具合になるか (時刻の昇順。最初の時刻までは、まだ何も送っていない進み具合。
    /// D-252)。既定は空で、0 ミリ秒で全部の窓が同意して「終わる」の処理から返る (`cancel` なら「終わらない」を置く)
    pub end_session_plan: Vec<(u64, SessionProgress)>,
    /// `begin_end_session` が `Err(BackendError::Os(..))` を返す (スレッドを立てられない。D-252)
    pub end_session_fails: bool,
    /// `begin_end_session` が `Ok(None)` を返す (窓の持ち主が替わった。D-252)
    pub end_session_unowned: bool,
    /// `begin_end_session` で送り始めた (名指しの窓, pid, 送る窓, cancel, timeout_ms) (送り始めた順。`Err` と
    /// `Ok(None)` を返した呼びは積まない。D-252)
    pub end_session_calls: Vec<(usize, u32, Vec<usize>, bool, u64)>,
    /// `end_session_calls` の各呼びの、模擬の時計の時刻
    pub end_session_at_ms: Vec<u64>,
    /// 送り始めた知らせの `settle` が呼ばれた模擬の時計の時刻 (呼ばれた順。捨てられただけなら積まない。D-252)
    pub end_session_settled_at_ms: Vec<u64>,
    /// `close_hides` で最後に窓を隠した時刻 (モックの時計。`post_close` が書く)
    pub hidden_at_ms: Option<u64>,
    /// Some(d) なら、隠してから d ミリ秒を過ぎた後の `window_presence` の読みで `hidden` から外す (隠れた後に壊れる)
    pub hidden_then_destroyed_after_ms: Option<u64>,
    /// Some(d) なら、隠してから d ミリ秒を過ぎた後の `window_presence` の読みで `top` に戻す (隠れた後にまた見える)
    pub hidden_then_visible_after_ms: Option<u64>,
    /// `window_responding` が返すもの (D-234)。既定は `Some(true)`
    pub close_responding: Option<bool>,
    /// `window_responding` の間に、その窓が壊れる (`top` から外す)
    pub close_gone_during_probe: bool,
    /// `window_responding` の間に、その窓が隠れる (`top` から `hidden` へ移す。`hidden_at_ms` は書かない)
    pub close_hidden_during_probe: bool,
    /// `window_responding` に渡されたハンドル (呼ばれた順)
    pub responding_calls: Vec<usize>,
    /// 無効になっている (モーダルのダイアログを開いている) ウィンドウ
    pub disabled: Vec<usize>,
    /// `input_desktop` が返すもの (D-066)。既定は `Ok(Available)`
    pub input_desktop: Result<InputDesktop, BackendError>,
    /// `input_desktop` が呼ばれた回数
    pub input_desktop_reads: usize,
    /// `(n, r)`: 最初の n 回の読みは `input_desktop` を返し、それより後の読みは r を返す
    /// (途中のステップの前でロックやセーバーになったことを模す。D-067)
    pub input_desktop_after_reads: Option<(usize, Result<InputDesktop, BackendError>)>,
    /// `keys_held` が返すもの (D-066)。既定は空
    pub held: HeldInputs,
    /// `keys_held` が呼ばれた回数
    pub keys_held_calls: usize,
    /// `(n, held)`: n 回の `keys_held` の後 (0 始まりで n 番目の呼び出しの前) に `held` を置き換える
    /// (run の最初の判定の後で人がボタンを押したままにするのを模す。D-167)
    pub held_after_calls: Option<(usize, HeldInputs)>,
    /// `cursor_pos` が呼ばれた回数 (失敗した読みも数える)
    pub cursor_reads: usize,
    /// `(n, e)`: 最初の n 回の読みは成功し、それより後の読みは e を返す (`(0, e)` なら最初の読みから失敗)
    pub cursor_fail_after_reads: Option<(usize, BackendError)>,
    /// `(n, e)`: 最初の n 回の読みは e を返し、その後は読める (ロックの解除を模す)
    pub cursor_fail_until_reads: Option<(usize, BackendError)>,
    /// `(n, p)`: n 回の読みの後 (0 始まりで n 番目の読みの前) に、カーソルを p へ動かす
    /// (send の無い操作列で人の移動を起こす)
    pub cursor_moves_after_reads: Vec<(usize, Point)>,
    /// `find_window` が呼ばれた回数 (D-068)
    pub find_window_calls: usize,
    /// `(n, list)`: n 回の `find_window` の後 (0 始まりで n 番目の呼び出しの前) に `top` をこの一覧に置き換える
    /// (待っている間にウィンドウが現れる / 消えるのを模す。D-068)
    pub top_after_finds: Option<(usize, Vec<TopWindow>)>,
    /// `ui_elements` が呼ばれた回数 (失敗した読みも数える。D-068)
    pub ui_element_calls: usize,
    /// 各 `ui_elements` の呼び出しの時点の `now_ms` (呼ばれた順。失敗した読みも積む。D-185)。既定は空
    pub ui_element_read_at: Vec<u64>,
    /// `(n, list)`: n 回の `ui_elements` の後 (0 始まりで n 番目の呼び出しの前) に `elements` をこの一覧に置き換える
    /// (待っている間に要素が現れる / 消えるのを模す。D-068)
    pub elements_after_reads: Option<(usize, Vec<(usize, crate::elements::UiElement)>)>,
    /// `(n, list)` の昇順の列: n 回の `ui_elements` の後 (0 始まりで n 番目の呼び出しの前) に `elements` をその一覧に
    /// 置き換える (待つ間の名前の移り変わりを模す。D-169)。差し替えの判定はこの列の 1 か所だけで、
    /// `elements_after_reads` は読みの頭でこの列の 1 要素に移す
    pub elements_seq: Vec<(usize, Vec<(usize, crate::elements::UiElement)>)>,
    /// `(n, list)` の昇順の列: n 回の `find_window` の後に `top` をその一覧に置き換える (D-169)。
    /// `top_after_finds` は呼び出しの頭でこの列の 1 要素に移す
    pub top_seq: Vec<(usize, Vec<TopWindow>)>,
    /// `(n, e)`: n 回目 (0 始まり) の `ui_elements` だけ e で失敗する (読む直前にウィンドウが閉じられた競合を模す。D-068)
    pub ui_elements_fail_at: Option<(usize, BackendError)>,
    /// `(n, k)` の列: n 回目 (0 始まり。`ui_element_calls` の値) の `ui_elements` の結果の `skipped` を k にする
    /// (読めずに飛ばした要素があった回を模す。結果の要素は変えない。D-195)。既定は空
    pub ui_elements_skipped_at: Vec<(usize, usize)>,
    /// `(n, ms)` の列: n 回目 (0 始まり。`ui_element_calls` の値) の `ui_elements` に ms かかったことにして `now_ms` を
    /// 進める (失敗する読みも。`ui_element_read_at` は読みの始まりの時刻のまま。D-195)。既定は空
    pub ui_element_read_ms: Vec<(usize, u64)>,
    /// `idle_ms` がこのエラーを返す (ロック中の読み取りの失敗を模す。D-073)。既定は None
    pub idle_ms_err: Option<BackendError>,
    /// `keys_held` がこのエラーを返す (D-073)。既定は None
    pub keys_held_err: Option<BackendError>,
    /// `foreground_window` がこのエラーを返す (D-073)。既定は None
    pub foreground_err: Option<BackendError>,
    /// トップレベルのウィンドウ (見えないものを含む) の持ち主 (D-074)。既定は空
    pub window_owners: Vec<WindowOwner>,
    /// 見えないトップレベルの窓 (`hidden_windows` が返す。前面から奥へ。D-099)。既定は空。close の `hidden` とは別
    pub hidden_listing: Vec<HiddenWindow>,
    /// `capture` が呼ばれた回数 (撮る前に断ったことを確かめる。D-075)
    pub capture_calls: usize,
    /// 撮影の判定 (D-077) に使う Z 順の窓 (`stack_windows` がこのままの順で返す)。実の口に合わせて、`listed` が偽の
    /// 窓を先頭に、続けて `listed` が真の窓を前面から奥への順で入れる (D-251)。既定は空
    pub stack: Vec<StackWindow>,
    /// `stack_windows` が呼ばれた回数 (失敗した読みも数える)。撮れたときの deny の無い設定では列挙しない (D-077)。
    /// 隠れの 7 では deny によらず 1 回 (D-135)
    pub stack_calls: usize,
    /// 真なら `stack_windows` が `Err(BackendError::Os(..))` を返す (D-135。実の口では、最上位の窓をたどり切れない
    /// とき。D-251)。既定は偽。`stack_window` には効かない
    pub stack_err: bool,
    /// `stack_windows` には出ないが、`stack_window` で読める窓 (たどりでも見つからなかった窓を模す。D-250、D-251)。
    /// `EnumWindows` に出ないだけの窓 (IME の候補の窓など) は、`listed` を偽にして `stack` の先頭に入れる (D-251)。
    /// 入れた `listed` によらず、`stack_window` は偽にして返す (実の口と同じ。D-251)。既定は空
    pub unlisted: Vec<StackWindow>,
    /// 真なら `stack_window` が `Err(BackendError::Os(..))` を返す (D-250)。既定は偽
    pub stack_window_err: bool,
    /// `stack_window` が呼ばれた回数 (失敗した読みも数える。D-250)
    pub stack_window_calls: usize,
    /// n 回目 (0 始まり) の `capture` は、先頭から `frames[n]` 点 (4 バイト単位) を 0x00、残りを 0x7f にした画像
    /// (n が範囲外なら最後の値、空なら全点 0x7f。画面の待ちを模す。D-081)
    pub frames: Vec<usize>,
    /// `capture` に渡された矩形 (呼ばれた順。D-081)
    pub capture_rects: Vec<Rect>,
    /// 画面の点 (絶対座標) の色 (D-146)。`capture` は `frames` の塗りの後に、矩形の中に入る点をこの色
    /// (アルファ 0xFF) で上書きする。同じ点が重なれば後のものが勝つ。既定は空
    pub pixel_colors: Vec<(Point, [u8; 3])>,
    /// UI Automation の木 (ウィンドウの hwnd, 深さ, 要素)。hwnd ごとに前順で、根が深さ 0 (D-084)
    pub tree: TreeRows,
    /// `describe` が失敗する要素 (その hwnd の木の中の添字。D-084)
    pub tree_unreadable: Vec<usize>,
    /// `describe` が時間切れを返す要素 (その hwnd の木の中の添字。`ui_tree` は `BackendError::TimedOut` になる。D-110)
    pub tree_timed_out: Vec<usize>,
    /// `ui_tree` が呼ばれた回数 (失敗した読みも数える。D-084)
    pub ui_tree_calls: usize,
    /// Some なら `ui_tree` が毎回このエラーを返す (D-084)
    pub ui_tree_fail: Option<BackendError>,
    /// `(n, list)` の昇順の列: n 回の `ui_tree` の後 (0 始まりで n 番目の呼び出しの前) に `tree` をその一覧に
    /// 置き換える (起動の直後の木の移り変わりを模す。D-228)
    pub tree_seq: Vec<(usize, TreeRows)>,
    /// 各 `ui_tree` の呼び出しの時点の `now_ms` (呼ばれた順。失敗した読みも積む。D-228)。既定は空
    pub ui_tree_read_at: Vec<u64>,
    /// `(n, e)`: n 回目 (0 始まり) の `ui_tree` だけ e で失敗する (読み直しの間に窓が閉じた競合を模す。D-228)
    pub ui_tree_fail_at: Option<(usize, BackendError)>,
    /// `focused_element` の `password` か、読みの Err (D-090)。既定は `Ok(None)` (読めなかった)
    pub focused_password: Result<Option<bool>, BackendError>,
    /// `focused_element` が呼ばれた回数 (失敗した読みも数える。D-090)
    pub focused_password_calls: usize,
    /// `focused_element` の `element` (D-246)。`describe` が偽の読みでは返さない。既定は None (読めなかった)
    pub focused_element: Option<crate::elements::FocusedElement>,
    /// `focused_element` に渡された `describe` (呼ばれた順。失敗した読みも積む。D-246)
    pub focused_describe: Vec<bool>,
    /// Some なら `focused_element` を読んだときに前面をこの窓に差し替える (読む間に前面が変わるのを模す。D-090)。
    /// `point_is_password` を読んだときも同じく差し替える (D-149)
    pub foreground_after_password_read: Option<WindowInfo>,
    /// Some((n, r)) なら、n 回呼ばれた後の `focused_element` は `focused_password` の代わりに r を返す
    /// (途中でフォーカスがパスワード欄に移るのを模す。D-090)
    pub password_after_calls: Option<(usize, Result<Option<bool>, BackendError>)>,
    /// `point_is_password` が返すもの (D-149)。既定は `Ok(None)` (読めなかった)
    pub point_password: Result<Option<bool>, BackendError>,
    /// `point_is_password` が呼ばれた回数 (失敗した読みも数える。D-149)
    pub point_password_calls: usize,
    /// `point_is_password` に渡された点 (呼ばれた順。D-149)
    pub point_password_points: Vec<Point>,
    /// Some((n, r)) なら、n 回呼ばれた後の `point_is_password` は `point_password` の代わりに r を返す
    /// (右の drag で押す点と離す点の値を分けるのを模す。`password_after_calls` と同じ形。D-149)
    pub point_password_after_calls: Option<(usize, Result<Option<bool>, BackendError>)>,
    /// Some なら `point_is_password` を読んだときに `windows_at` をこれに置き換える (読む間に点の下の窓が
    /// 変わるのを模す。D-149)。読んだときには `foreground_after_password_read` も効く (前面の差し替え)
    pub windows_at_after_point_read: Option<Vec<(Rect, WindowInfo)>>,
    /// Some(t) なら、`idle_ms` は固定の `idle_ms` の代わりに `now_ms - t` を返す (最後の入力の時刻。D-093)
    pub last_input_at_ms: Option<u64>,
    /// 人の入力の時刻の列 (モックの時計の時刻。順は問わない)。`idle_ms` の読みで、今の時刻以前で最も新しい時刻が
    /// `last_input_at_ms` より新しければそれにする (予告の間に人が触れ続けることを模す。D-093、D-184)
    pub inputs_at_ms: Vec<u64>,
    /// `MockIndicator::shown_for_ms` が返すもの (D-093)。既定は `Some(u64::MAX)` (枠が十分前から出ている = 予告を省く)
    pub indicator_shown_for: Option<u64>,
    /// `shown_for_ms` が読まれた回数
    pub indicator_reads: u32,
    /// `show` に渡された期限 (呼ばれた順)
    pub shows: Vec<u64>,
    /// `release` に渡された残す時間 (呼ばれた順)
    pub releases: Vec<u64>,
    /// `extend` に渡された残す時間 (呼ばれた順。D-107)
    pub extends: Vec<u64>,
    /// 枠への呼び出しの順 (`"show"` / `"release"` / `"extend"`。D-107)
    pub indicator_calls: Vec<&'static str>,
    /// `beep` が呼ばれた回数
    pub beeps: u32,
    /// `MockIndicator::frame_state` が返すもの (D-103)。既定は None (枠の装置を持たない)
    pub frame_state: Option<FrameState>,
    /// `MockInputLock::try_acquire` が偽 (別の持ち主がいる) を返す残りの回数 (D-113)。試みのたびに 1 減り、0 なら取れる。
    /// `usize::MAX` ならずっと取れない。既定は 0
    pub lock_busy: usize,
    /// `try_acquire` が呼ばれた回数 (Err を返した呼び出しも数える。D-113)
    pub lock_try_calls: usize,
    /// Some なら `try_acquire` がこのエラーを返す (D-113)。既定は None
    pub lock_err: Option<BackendError>,
    /// 錠への呼び出しの記録 (呼ばれた順。D-113)。Err を返した `try_acquire` は記録しない
    pub lock_events: Vec<LockEvent>,
    /// 窓の大きさの読み (`window_geometry` が返す。D-150)。無い hwnd は `Ok(None)` (窓が無い)。既定は空。
    /// 値の `minimized` / `hung` を立てると、送る直前の最小化・応答しない窓を模擬できる
    pub geometry: HashMap<usize, WindowGeometry>,
    /// `set_window_size` に渡された (hwnd, 外側の幅, 外側の高さ) (呼ばれた順。D-150)
    pub resize_calls: Vec<(usize, u32, u32)>,
    /// `set_window_size` が要求を置けなかった (false。実装置では無効なハンドルの 1400) と返す (D-150)
    pub resize_fails: bool,
    /// アプリの最小の外側の大きさ (幅, 高さ) の模擬 (D-150)。要求がこれより小さければ、この大きさで止まる
    pub resize_clamp: Option<(u32, u32)>,
    /// 要求は置けた (true) と返すが、大きさは変わらない (D-150)
    pub resize_ignored: bool,
    /// 要求を置いた (true) ときに、その hwnd の `geometry` を消す (要求の後に窓が消えた模擬。D-150)
    pub resize_gone: bool,
    /// `window_geometry` が、窓はあるのに読めない (`Err(BackendError::Os)`、8) を返す (D-150)
    pub geometry_broken: bool,
    /// 窓の配置の読み (`window_placement` が返す。D-229)。無い hwnd は `Ok(None)` (窓が無いか読めない)。既定は空
    pub placements: HashMap<usize, WindowPlacement>,
    /// `window_placement` に渡された hwnd (呼ばれた順。失敗した読みも積む。D-229)
    pub placement_reads: Vec<usize>,
    /// 真なら `window_placement` が `Err(BackendError::Os(..))` を返す (D-229)。既定は偽
    pub placement_broken: bool,
    /// `show_window` に渡された (hwnd, 種類) (呼ばれた順。D-182)
    pub show_calls: Vec<(usize, ShowCmd)>,
    /// `show_window` が要求を置けなかった (false。窓が閉じられた) と返す (D-182)
    pub show_fails: bool,
    /// `show_window` は要求を置けた (true) と返すが、状態は変わらない (アプリが拒んだ模擬。D-182)
    pub show_ignored: bool,
    /// 要求を置いた (true) ときに、その hwnd の `geometry` と top window を消す (要求の後に窓が消えた模擬。D-182)
    pub show_gone: bool,
    /// Some なら、`ShowCmd::Minimize` が効いたときに `foreground` をこれにする (OS が次の窓を前面にする模擬。D-230)。
    /// 既定は None (前面は変えない)
    pub front_after_minimize: Option<WindowInfo>,
    /// Some なら、`ShowCmd::Minimize` が効いたときに `foreground_err` へ移す (最小化の後の前面の読みの失敗の模擬。
    /// D-230)。既定は None
    pub foreground_err_after_minimize: Option<BackendError>,
    /// 最大化のまま最小化された hwnd (D-182)。`ShowNoActivate` で戻すと `maximized` を真に戻す (実機の振る舞いは
    /// 実機テストで測る)
    pub was_maximized: std::collections::HashSet<usize>,
    /// 最小化した top window の元の `rect` (D-182)。最小化では top window の `rect` を None にして (実機の `describe`
    /// と同じく「最小化していれば None」)、ここに覚え、`ShowNoActivate` で戻すときに戻す
    pub minimized_rects: HashMap<usize, Rect>,
    /// Some なら `click_receiver` がこれを返す (D-260)。None なら、その窓自身を受け手にして `top` と、窓の中身の矩形
    /// (`geometry` の `client`。無ければ `top` の `rect`) から作る。`dpi` は `geometry` の値。既定は None
    pub click_receiver: Option<ClickReceiver>,
    /// `click_receiver` が `Ok(None)` (窓が無い) を返す (押す前に対象が閉じられた模擬。D-260)
    pub click_receiver_gone: bool,
    /// `post_click` に渡された (名指しの窓, 受け手) (呼ばれた順。置けなかった呼びも積む。D-260)
    pub posted_clicks: Vec<(usize, ClickReceiver)>,
    /// `posted_clicks` の各呼びの、模擬の時計の時刻
    pub post_click_at_ms: Vec<u64>,
    /// `post_click` が返すもの (D-260)。既定は `Both`
    pub post_click_result: PostedClick,
    /// `flash_window` に渡された (hwnd, pid, 回数, 速さのミリ秒) (呼ばれた順。送れなかった呼びも積む。D-264)
    pub flash_calls: Vec<(usize, u32, u32, u32)>,
    /// `flash_window` が送れなかった (false。窓が閉じられたか持ち主が替わった) と返す (D-264)
    pub flash_gone: bool,
    /// `set_clipboard_text` で置けた文 (呼ばれた順。D-157)。`Busy` と失敗の呼びは記録しない
    pub clipboard_sets: Vec<String>,
    /// この回数だけ `set_clipboard_text` が `Busy(MOCK_CLIPBOARD_BUSY_ERROR)` を返す (他のアプリが開いている模擬。
    /// 呼ぶたびに 1 減る。D-157)
    pub clipboard_busy: u32,
    /// Some なら `set_clipboard_text` が失敗する (D-157)。`Busy` の回数を使い切った後に効く。既定は None
    pub clipboard_fail: Option<ClipboardFail>,
    /// 真なら、入力の送信 (sink の send の成功) のたびに `last_input_at_ms` を模擬の時計の今にする
    /// (GetLastInputInfo が SendInput も数えるのを模す。D-157)。既定は偽 (既存のテストは変わらない)
    pub input_resets_idle: bool,
    /// モニターの矩形 (`on_monitor` が見る。D-151)。空なら `screen` を 1 つのモニターとみなす。既定は空
    pub monitors: Vec<Rect>,
    /// カーソルの動く範囲 (ClipCursor。D-151)。None なら絞りなしで `cursor_clip` は `Ok(None)`。
    /// Some なら sink の移動のカーソルをこの範囲に寄せる (OS の寄せを模す)。既定は None
    pub clip: Option<Rect>,
    /// `(n, e)`: 送った束が n 個以上 (`sent.len() >= n`) になってから `cursor_clip` が e を返す (n = 0 なら始めから。D-151)
    pub clip_fail: Option<(usize, BackendError)>,
    /// n 回目 (0 始まり) の send の後に `clip` をこの矩形にし、今のカーソルを範囲に寄せる (送った後に別のアプリが
    /// 範囲を掛けたことを模す。D-151)。既定は空
    pub clip_after_sends: Vec<(usize, Rect)>,
    /// `(n, r)`: n 回のカーソルの読みの後 (0 始まりで n 番目の読みの前) に `clip` を r にし、今のカーソルを範囲に寄せる
    /// (移動を送る前、待ちの途中に別のアプリが範囲を掛けたことを模す。D-151)。既定は空
    pub clip_after_reads: Vec<(usize, Rect)>,
    /// n 回目 (0 始まり) の send の後に、この関数を呼ぶ (送った後に外から何かが届くのを模す。
    /// 呼ぶときは World の借用を落としている。D-160)。既定は空
    pub hooks_after_sends: Vec<(usize, SendHook)>,
    /// 見張り (`watch_responding`。D-245) の `finish` が返す結果。既定は空の結果
    pub watch_outcome: WatchOutcome,
    /// `watch_responding` で始めた見張りの (hwnd, pid, しきい値) (始めた順。失敗を返した呼びは積まない。D-245)
    pub watch_started: Vec<(usize, u32, u64)>,
    /// `finish` された見張りの数 (D-245)
    pub watch_finished: usize,
    /// `finish` されずに捨てられた見張りの数 (D-245)
    pub watch_dropped: usize,
    /// Some なら `watch_responding` がこのエラーを返す (D-245)。既定は None
    pub watch_err: Option<BackendError>,
    /// `finish` に掛かる時間 (`now_ms` を進める。D-245)。既定は 0
    pub watch_finish_ms: u64,
    /// 見張りを始めた時と終えた時の記録 (起きた順。D-245)
    pub watch_events: Vec<WatchEvent>,
}

/// `World::hooks_after_sends` の関数 (D-160)。`World` の `Debug` が通るように包む
#[derive(Clone)]
pub struct SendHook(pub Rc<dyn Fn()>);

impl std::fmt::Debug for SendHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SendHook(..)")
    }
}

/// `MockDesktop::set_clipboard_text` が `Busy` に載せる `GetLastError` の値 (`ERROR_ACCESS_DENIED`。D-157)
pub const MOCK_CLIPBOARD_BUSY_ERROR: u32 = 5;

/// `MockDesktop::set_clipboard_text` の失敗の模擬 (D-157)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardFail {
    /// 開く前の失敗 (登録・確保・窓)。`Err(BackendError::Os)` を返す (中身は変わらない)。
    /// 開いた後の `EmptyClipboard` 自身の失敗 (同じく `Err` で、中身は変わっていない扱い) の模擬も兼ねる
    BeforeOpen,
    /// `EmptyClipboard` の後の失敗。`Ok(ClipboardSet::Emptied(..))` を返す (元の中身は失われた)
    AfterEmpty,
}

/// `MockInputLock` への呼び出しの記録 (D-113)。呼ばれた時点のモックの時計の `now_ms`、送ったバッチの数 (`sent.len()`)、
/// `keys_held_calls`、枠への呼び出しの数 (`indicator_calls.len()`) を写す
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockEvent {
    Acquire {
        got: bool,
        now_ms: u64,
        sent: usize,
        keys_held_calls: usize,
        indicator_calls: usize,
    },
    Release {
        now_ms: u64,
        sent: usize,
        keys_held_calls: usize,
        indicator_calls: usize,
    },
}

/// 見張りを始めた (`Start`) か終えた (`Finish`) 時点の、送った束の数 (`sent.len()`) と枠への呼び出しの数
/// (`indicator_calls.len()`)。入力と枠との順を見る (D-245)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEvent {
    Start {
        sent: usize,
        indicator_calls: usize,
    },
    /// `captures` はそれまでに撮った数 (on_error の 1 枚との前後を見る)
    Finish {
        sent: usize,
        indicator_calls: usize,
        captures: usize,
    },
}

impl World {
    pub fn new() -> Self {
        World {
            screen: Rect::new(0, 0, 3840, 2160),
            cursor: Point::new(100, 100),
            sent: Vec::new(),
            sent_at_ms: Vec::new(),
            foreground: Some(window("target.exe", "TargetClass")),
            windows_at: Vec::new(),
            windows_at_from_ms: None,
            windows_at_until_ms: None,
            window_read_ms: 0,
            default_window: Some(window("target.exe", "TargetClass")),
            self_elevated: false,
            refuse: None,
            user_moves: Vec::new(),
            foreground_after_sends: Vec::new(),
            now_ms: 0,
            top: Vec::new(),
            captions: Vec::new(),
            idle_ms: 60_000,
            focus_accepts: true,
            focus_no_effect: false,
            focus_redirect: None,
            focus_closes: false,
            foreground_reads_after_focus: None,
            foreground_reads: 0,
            foreground_calls: 0,
            foreground_after_reads: None,
            owners: Vec::new(),
            cover_traits: Vec::new(),
            threads: Vec::new(),
            popup: Vec::new(),
            focus_calls: Vec::new(),
            helper: HelperOutcome::Refused,
            helper_no_effect: false,
            helper_closes: false,
            helper_calls: Vec::new(),
            elements: Vec::new(),
            close_calls: Vec::new(),
            close_kept: false,
            close_fails: false,
            close_hides: false,
            close_at_ms: Vec::new(),
            close_post_fails_from_ms: None,
            close_exit_after_ms: Some(0),
            close_exit_code: Some(0),
            close_exit_unopened: false,
            close_exit_unknown: false,
            exit_watches: Vec::new(),
            process_windows: Vec::new(),
            end_session_plan: Vec::new(),
            end_session_fails: false,
            end_session_unowned: false,
            end_session_calls: Vec::new(),
            end_session_at_ms: Vec::new(),
            end_session_settled_at_ms: Vec::new(),
            hidden: Vec::new(),
            hidden_at_ms: None,
            hidden_then_destroyed_after_ms: None,
            hidden_then_visible_after_ms: None,
            close_responding: Some(true),
            close_gone_during_probe: false,
            close_hidden_during_probe: false,
            responding_calls: Vec::new(),
            disabled: Vec::new(),
            input_desktop: Ok(InputDesktop::Available),
            input_desktop_reads: 0,
            input_desktop_after_reads: None,
            held: HeldInputs::default(),
            keys_held_calls: 0,
            held_after_calls: None,
            cursor_reads: 0,
            cursor_fail_after_reads: None,
            cursor_fail_until_reads: None,
            cursor_moves_after_reads: Vec::new(),
            find_window_calls: 0,
            top_after_finds: None,
            ui_element_calls: 0,
            ui_element_read_at: Vec::new(),
            elements_after_reads: None,
            elements_seq: Vec::new(),
            top_seq: Vec::new(),
            ui_elements_fail_at: None,
            ui_elements_skipped_at: Vec::new(),
            ui_element_read_ms: Vec::new(),
            idle_ms_err: None,
            keys_held_err: None,
            foreground_err: None,
            window_owners: Vec::new(),
            hidden_listing: Vec::new(),
            capture_calls: 0,
            stack: Vec::new(),
            stack_calls: 0,
            stack_err: false,
            unlisted: Vec::new(),
            stack_window_err: false,
            stack_window_calls: 0,
            frames: Vec::new(),
            capture_rects: Vec::new(),
            pixel_colors: Vec::new(),
            tree: Vec::new(),
            tree_unreadable: Vec::new(),
            tree_timed_out: Vec::new(),
            ui_tree_calls: 0,
            ui_tree_fail: None,
            tree_seq: Vec::new(),
            ui_tree_read_at: Vec::new(),
            ui_tree_fail_at: None,
            focused_password: Ok(None),
            focused_password_calls: 0,
            focused_element: None,
            focused_describe: Vec::new(),
            password_after_calls: None,
            foreground_after_password_read: None,
            point_password: Ok(None),
            point_password_calls: 0,
            point_password_points: Vec::new(),
            point_password_after_calls: None,
            windows_at_after_point_read: None,
            last_input_at_ms: None,
            inputs_at_ms: Vec::new(),
            indicator_shown_for: Some(u64::MAX),
            indicator_reads: 0,
            shows: Vec::new(),
            releases: Vec::new(),
            extends: Vec::new(),
            indicator_calls: Vec::new(),
            beeps: 0,
            frame_state: None,
            lock_busy: 0,
            lock_try_calls: 0,
            lock_err: None,
            lock_events: Vec::new(),
            geometry: HashMap::new(),
            resize_calls: Vec::new(),
            resize_fails: false,
            resize_clamp: None,
            resize_ignored: false,
            resize_gone: false,
            geometry_broken: false,
            placements: HashMap::new(),
            placement_reads: Vec::new(),
            placement_broken: false,
            show_calls: Vec::new(),
            show_fails: false,
            show_ignored: false,
            show_gone: false,
            front_after_minimize: None,
            foreground_err_after_minimize: None,
            was_maximized: std::collections::HashSet::new(),
            minimized_rects: HashMap::new(),
            click_receiver: None,
            click_receiver_gone: false,
            posted_clicks: Vec::new(),
            post_click_at_ms: Vec::new(),
            post_click_result: PostedClick::Both,
            flash_calls: Vec::new(),
            flash_gone: false,
            clipboard_sets: Vec::new(),
            clipboard_busy: 0,
            clipboard_fail: None,
            input_resets_idle: false,
            monitors: Vec::new(),
            clip: None,
            clip_fail: None,
            clip_after_sends: Vec::new(),
            clip_after_reads: Vec::new(),
            hooks_after_sends: Vec::new(),
            watch_outcome: WatchOutcome::default(),
            watch_started: Vec::new(),
            watch_finished: 0,
            watch_dropped: 0,
            watch_err: None,
            watch_finish_ms: 0,
            watch_events: Vec::new(),
        }
    }

    pub fn shared(self) -> Rc<RefCell<World>> {
        Rc::new(RefCell::new(self))
    }

    /// 送られたイベントを平らにしたもの
    pub fn all_events(&self) -> Vec<InputEvent> {
        self.sent.concat()
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

pub fn window(process: &str, class: &str) -> WindowInfo {
    WindowInfo {
        hwnd: 0x1000,
        pid: 4242,
        process: process.to_string(),
        class: class.to_string(),
        title: "mock".to_string(),
        elevated: Some(false),
    }
}

/// 点を矩形の中へ丸める (x は [x, x+w-1]、y は [y, y+h-1]。ClipCursor の範囲への OS の寄せを模す。D-151)
fn clamp_to(r: Rect, p: Point) -> Point {
    r.clamp_point(p)
}

pub struct MockSink(pub Rc<RefCell<World>>);

impl InputSink for MockSink {
    fn send(&mut self, events: &[InputEvent]) -> Result<(), BackendError> {
        let mut w = self.0.borrow_mut();
        if let Some(e) = w.refuse.clone() {
            return Err(e);
        }
        for e in events {
            if let InputEvent::MoveTo { x, y } = e {
                let p = Point::new(*x, *y);
                w.cursor = match w.clip {
                    Some(r) => clamp_to(r, p),
                    None => p,
                };
            }
        }
        w.sent.push(events.to_vec());
        let now = w.now_ms;
        w.sent_at_ms.push(now);
        if w.input_resets_idle {
            w.last_input_at_ms = Some(w.now_ms);
        }
        let n = w.sent.len() - 1;
        let clip = w
            .clip_after_sends
            .iter()
            .rfind(|(k, _)| *k == n)
            .map(|(_, r)| *r);
        if let Some(r) = clip {
            w.clip = Some(r);
            w.cursor = clamp_to(r, w.cursor);
        }
        let moves: Vec<Point> = w
            .user_moves
            .iter()
            .filter(|(k, _)| *k == n)
            .map(|(_, p)| *p)
            .collect();
        if let Some(p) = moves.last() {
            w.cursor = *p;
        }
        let fg = w
            .foreground_after_sends
            .iter()
            .rfind(|(k, _)| *k == n)
            .map(|(_, info)| info.clone());
        if let Some(fg) = fg {
            w.foreground = Some(fg);
        }
        let hooks: Vec<Rc<dyn Fn()>> = w
            .hooks_after_sends
            .iter()
            .filter(|(k, _)| *k == n)
            .map(|(_, h)| h.0.clone())
            .collect();
        // 呼ばれた関数が World を借りても panic しないよう、借用を落としてから呼ぶ (D-160)
        drop(w);
        for h in hooks {
            h();
        }
        Ok(())
    }
}

pub struct MockDesktop(pub Rc<RefCell<World>>);

impl Desktop for MockDesktop {
    fn virtual_screen(&self) -> Result<Rect, BackendError> {
        Ok(self.0.borrow().screen)
    }

    fn cursor_pos(&self) -> Result<Point, BackendError> {
        let mut w = self.0.borrow_mut();
        let n = w.cursor_reads;
        w.cursor_reads += 1;
        let moved = w
            .cursor_moves_after_reads
            .iter()
            .rev()
            .find(|(k, _)| *k == n)
            .map(|(_, p)| *p);
        if let Some(p) = moved {
            w.cursor = p;
        }
        let clip = w
            .clip_after_reads
            .iter()
            .rfind(|(k, _)| *k == n)
            .map(|(_, r)| *r);
        if let Some(r) = clip {
            w.clip = Some(r);
            w.cursor = clamp_to(r, w.cursor);
        }
        if let Some((until, e)) = &w.cursor_fail_until_reads
            && n < *until
        {
            return Err(e.clone());
        }
        if let Some((after, e)) = &w.cursor_fail_after_reads
            && n >= *after
        {
            return Err(e.clone());
        }
        Ok(w.cursor)
    }

    fn on_monitor(&self, p: Point) -> Result<bool, BackendError> {
        let w = self.0.borrow();
        if w.monitors.is_empty() {
            return Ok(w.screen.contains(p));
        }
        Ok(w.monitors.iter().any(|m| m.contains(p)))
    }

    fn cursor_clip(&self) -> Result<Option<Rect>, BackendError> {
        let w = self.0.borrow();
        if let Some((n, e)) = &w.clip_fail
            && w.sent.len() >= *n
        {
            return Err(e.clone());
        }
        Ok(w.clip)
    }

    fn foreground_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        let mut w = self.0.borrow_mut();
        w.now_ms += w.window_read_ms;
        let n = w.foreground_calls;
        w.foreground_calls += 1;
        if w.foreground_after_reads
            .as_ref()
            .is_some_and(|(after, _)| n >= *after)
            && let Some((_, fg)) = w.foreground_after_reads.take()
        {
            w.foreground = fg;
        }
        if let Some(e) = &w.foreground_err {
            return Err(e.clone());
        }
        if let Some(limit) = w.foreground_reads_after_focus
            && !w.focus_calls.is_empty()
        {
            w.foreground_reads += 1;
            if w.foreground_reads > limit {
                return Err(BackendError::Os("GetForegroundWindow".into()));
            }
        }
        Ok(w.foreground.clone())
    }

    fn window_at(&self, p: Point) -> Result<Option<WindowInfo>, BackendError> {
        let mut w = self.0.borrow_mut();
        // 時刻の範囲 [from, until) の外では重なりが無い (D-082)。読みの始まりの時刻で見る
        let active = w.windows_at_from_ms.is_none_or(|from| w.now_ms >= from)
            && w.windows_at_until_ms.is_none_or(|until| w.now_ms < until);
        w.now_ms += w.window_read_ms;
        Ok(w.windows_at
            .iter()
            .filter(|_| active)
            .find(|(r, _)| r.contains(p))
            .map(|(_, info)| info.clone())
            .or_else(|| w.default_window.clone()))
    }

    fn capture(&self, rect: Rect) -> Result<Image, BackendError> {
        let mut w = self.0.borrow_mut();
        let call = w.capture_calls;
        w.capture_calls += 1;
        w.capture_rects.push(rect);
        let dark = w.frames.get(call).or(w.frames.last()).copied().unwrap_or(0);
        let n = (rect.w as usize) * (rect.h as usize) * 4;
        let mut rgba = vec![0x7f; n];
        let k = dark.saturating_mul(4).min(n);
        rgba[..k].fill(0x00);
        // 設定した点の色 (D-146)。矩形の中の点だけを、矩形の左上からの位置に塗る
        for (p, [r, g, b]) in &w.pixel_colors {
            if rect.contains(*p) {
                let i =
                    (((p.y - rect.y) as usize) * (rect.w as usize) + ((p.x - rect.x) as usize)) * 4;
                rgba[i..i + 4].copy_from_slice(&[*r, *g, *b, 0xFF]);
            }
        }
        Ok(Image {
            width: rect.w,
            height: rect.h,
            rgba,
        })
    }

    fn self_elevated(&self) -> bool {
        self.0.borrow().self_elevated
    }

    fn top_windows(&self) -> Result<Vec<TopWindow>, BackendError> {
        Ok(self.0.borrow().top.clone())
    }

    fn window_owners(&self) -> Result<Vec<WindowOwner>, BackendError> {
        Ok(self.0.borrow().window_owners.clone())
    }

    fn hidden_windows(&self) -> Result<Vec<HiddenWindow>, BackendError> {
        Ok(self.0.borrow().hidden_listing.clone())
    }

    fn stack_windows(&self) -> Result<Vec<StackWindow>, BackendError> {
        let mut w = self.0.borrow_mut();
        w.stack_calls += 1;
        if w.stack_err {
            return Err(BackendError::Os("EnumWindows".into()));
        }
        Ok(w.stack.clone())
    }

    fn stack_window(&self, hwnd: usize) -> Result<Option<StackWindow>, BackendError> {
        let mut w = self.0.borrow_mut();
        w.stack_window_calls += 1;
        if w.stack_window_err {
            return Err(BackendError::Os("stack_window".into()));
        }
        Ok(w.stack
            .iter()
            .chain(&w.unlisted)
            .find(|s| s.info.hwnd == hwnd)
            .map(|s| StackWindow {
                listed: false,
                ..s.clone()
            }))
    }

    fn is_caption(&self, hwnd: usize, p: Point) -> bool {
        self.0
            .borrow()
            .captions
            .iter()
            .any(|(h, r)| *h == hwnd && r.contains(p))
    }

    fn idle_ms(&self) -> Result<u64, BackendError> {
        let mut w = self.0.borrow_mut();
        if let Some(e) = &w.idle_ms_err {
            return Err(e.clone());
        }
        // 人の入力の列 (D-093、D-184): 今の時刻以前で最も新しい時刻を最後の入力にする (古くは戻さない)
        let now = w.now_ms;
        if let Some(t) = w.inputs_at_ms.iter().copied().filter(|&t| t <= now).max()
            && w.last_input_at_ms.is_none_or(|last| last < t)
        {
            w.last_input_at_ms = Some(t);
        }
        Ok(match w.last_input_at_ms {
            Some(last) => w.now_ms.saturating_sub(last),
            None => w.idle_ms,
        })
    }

    fn input_desktop(&self) -> Result<InputDesktop, BackendError> {
        let mut w = self.0.borrow_mut();
        let n = w.input_desktop_reads;
        w.input_desktop_reads += 1;
        if let Some((after, r)) = &w.input_desktop_after_reads
            && n >= *after
        {
            return r.clone();
        }
        w.input_desktop.clone()
    }

    fn keys_held(&self) -> Result<HeldInputs, BackendError> {
        let mut w = self.0.borrow_mut();
        let n = w.keys_held_calls;
        w.keys_held_calls += 1;
        if w.held_after_calls
            .as_ref()
            .is_some_and(|(after, _)| n >= *after)
            && let Some((_, held)) = w.held_after_calls.take()
        {
            w.held = held;
        }
        match &w.keys_held_err {
            Some(e) => Err(e.clone()),
            None => Ok(w.held.clone()),
        }
    }

    fn find_window(
        &self,
        process: &str,
        title: Option<&str>,
        admit: &dyn Fn(&WindowInfo) -> bool,
        prefer_minimized: bool,
    ) -> Result<Option<TopWindow>, BackendError> {
        let mut w = self.0.borrow_mut();
        let n = w.find_window_calls;
        w.find_window_calls += 1;
        if let Some(one) = w.top_after_finds.take() {
            insert_seq(&mut w.top_seq, one);
        }
        if let Some(list) = take_due(&mut w.top_seq, n) {
            w.top = list;
        }
        let popup = &w.popup;
        Ok(crate::device::match_window(
            &w.top,
            process,
            title,
            admit,
            &|t| popup.contains(&t.info.hwnd),
            prefer_minimized,
        ))
    }

    fn set_foreground(&self, hwnd: usize) -> Result<bool, BackendError> {
        let mut w = self.0.borrow_mut();
        w.focus_calls.push(hwnd);
        if !w.focus_accepts {
            return Ok(false);
        }
        if w.focus_no_effect {
            return Ok(true);
        }
        if w.focus_closes {
            w.top.retain(|t| t.info.hwnd != hwnd);
            return Ok(true);
        }
        if let Some(r) = w.focus_redirect.clone() {
            w.foreground = Some(r);
            return Ok(true);
        }
        let info = w
            .top
            .iter()
            .find(|t| t.info.hwnd == hwnd)
            .map(|t| t.info.clone());
        if let Some(info) = info {
            w.foreground = Some(info);
        }
        Ok(true)
    }

    fn set_foreground_by_helper(&self, hwnd: usize) -> Result<HelperOutcome, BackendError> {
        let mut w = self.0.borrow_mut();
        w.helper_calls.push(hwnd);
        let outcome = w.helper.clone();
        if w.helper_closes {
            w.top.retain(|t| t.info.hwnd != hwnd);
            return Ok(outcome);
        }
        if outcome == HelperOutcome::Accepted && !w.helper_no_effect {
            let info = w
                .top
                .iter()
                .find(|t| t.info.hwnd == hwnd)
                .map(|t| t.info.clone());
            if let Some(info) = info {
                w.foreground = Some(info);
            }
        }
        Ok(outcome)
    }

    fn watch_exit(
        &self,
        hwnd: usize,
        pid: u32,
    ) -> Result<Option<Box<dyn ExitWatch>>, BackendError> {
        let mut w = self.0.borrow_mut();
        let posted = w.close_calls.len();
        w.exit_watches.push((hwnd, pid, posted));
        if w.close_exit_unopened {
            return Ok(None);
        }
        Ok(Some(Box::new(MockExitWatch(self.0.clone()))))
    }

    fn post_close(&self, hwnd: usize) -> Result<bool, BackendError> {
        let mut w = self.0.borrow_mut();
        w.close_calls.push(hwnd);
        let now = w.now_ms;
        w.close_at_ms.push(now);
        if w.close_fails || w.close_post_fails_from_ms.is_some_and(|t| now >= t) {
            return Ok(false);
        }
        if !w.close_kept {
            if w.close_hides {
                let now = w.now_ms;
                let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut w.top)
                    .into_iter()
                    .partition(|t| t.info.hwnd == hwnd);
                w.top = kept;
                w.hidden.extend(gone);
                w.hidden_at_ms = Some(now);
            } else {
                w.top.retain(|t| t.info.hwnd != hwnd);
            }
            if w.foreground.as_ref().is_some_and(|f| f.hwnd == hwnd) {
                w.foreground = None;
            }
        }
        Ok(true)
    }

    fn process_windows(&self, hwnd: usize) -> Result<Vec<WindowInfo>, BackendError> {
        let w = self.0.borrow();
        if !w.process_windows.is_empty() {
            return Ok(w.process_windows.clone());
        }
        let all = || w.top.iter().chain(&w.hidden).map(|t| &t.info);
        let pid = all().find(|i| i.hwnd == hwnd).map(|i| i.pid);
        Ok(all().filter(|i| Some(i.pid) == pid).cloned().collect())
    }

    fn begin_end_session(
        &self,
        named: usize,
        pid: u32,
        windows: &[usize],
        cancel: bool,
        timeout_ms: u64,
    ) -> Result<Option<Box<dyn SessionEnding>>, BackendError> {
        let mut w = self.0.borrow_mut();
        if w.end_session_fails {
            return Err(BackendError::Os("模擬: スレッドを立てられない".into()));
        }
        if w.end_session_unowned {
            return Ok(None);
        }
        w.end_session_calls
            .push((named, pid, windows.to_vec(), cancel, timeout_ms));
        let now = w.now_ms;
        w.end_session_at_ms.push(now);
        let mut plan = w.end_session_plan.clone();
        if plan.is_empty() {
            let (told, end, end_ms) = if cancel {
                (Told::Cancelled, EndResult::Notified, None)
            } else {
                (Told::Ending, EndResult::Returned, Some(0))
            };
            let answer = Answer {
                reply: Some(Reply::Agreed),
                reply_ms: Some(0),
                end: Some(end),
                end_ms,
            };
            let progress = SessionProgress {
                done: true,
                told: Some(told),
                answers: vec![answer; windows.len()],
            };
            plan.push((0, progress));
        }
        Ok(Some(Box::new(MockSessionEnding {
            world: self.0.clone(),
            started_ms: now,
            windows: windows.len(),
            plan,
            settled: None,
        })))
    }

    fn window_geometry(&self, hwnd: usize) -> Result<Option<WindowGeometry>, BackendError> {
        let w = self.0.borrow();
        if w.geometry_broken {
            return Err(BackendError::Os("模擬: 窓の大きさを読めない".to_string()));
        }
        Ok(w.geometry.get(&hwnd).copied())
    }

    fn window_placement(&self, hwnd: usize) -> Result<Option<WindowPlacement>, BackendError> {
        let mut w = self.0.borrow_mut();
        w.placement_reads.push(hwnd);
        if w.placement_broken {
            return Err(BackendError::Os("模擬: 窓の配置を読めない".to_string()));
        }
        Ok(w.placements.get(&hwnd).copied())
    }

    /// 呼びを記録し、`geometry` の外側を新しい大きさ (`resize_clamp` を当てた後) にする。枠と中身は、外側との差
    /// (outer − frame、outer − client) を保って書き換える。左上はどれも動かさない (D-150)
    fn set_window_size(
        &self,
        hwnd: usize,
        outer_w: u32,
        outer_h: u32,
    ) -> Result<bool, BackendError> {
        let mut w = self.0.borrow_mut();
        w.resize_calls.push((hwnd, outer_w, outer_h));
        if w.resize_fails {
            return Ok(false);
        }
        if w.resize_gone {
            w.geometry.remove(&hwnd);
            return Ok(true);
        }
        if w.resize_ignored {
            return Ok(true);
        }
        let (nw, nh) = match w.resize_clamp {
            Some((mw, mh)) => (outer_w.max(mw), outer_h.max(mh)),
            None => (outer_w, outer_h),
        };
        if let Some(g) = w.geometry.get_mut(&hwnd) {
            let keep = |r: Rect| {
                let dw = g.outer.w.saturating_sub(r.w);
                let dh = g.outer.h.saturating_sub(r.h);
                Rect::new(r.x, r.y, nw.saturating_sub(dw), nh.saturating_sub(dh))
            };
            let (frame, client) = (keep(g.frame), keep(g.client));
            g.outer = Rect::new(g.outer.x, g.outer.y, nw, nh);
            g.frame = frame;
            g.client = client;
        }
        Ok(true)
    }

    /// 呼びを記録し、`geometry` と top window の `minimized` と `rect` を変える (D-182。top window の `rect` は
    /// 最小化で None にして `minimized_rects` に覚え、戻すときに戻す)。`Minimize` と `MinimizeNoActivate` は
    /// 最小化 (`maximized` は偽にし、元が最大化なら `was_maximized` に覚える)、`ShowNoActivate` は最小化を解く (覚えて
    /// いれば `maximized` を真に戻し、前面もその窓にする。同じプロセスのフィクスチャの測りに合わせた厳しい側の模擬で、
    /// メモ帳では移らなかった。D-231)。`Minimize` は `front_after_minimize` があれば前面をそれにし、
    /// `foreground_err_after_minimize` があれば以後の前面の読みを失敗させる (D-230)。それ以外では前面は変えない
    fn show_window(&self, hwnd: usize, cmd: ShowCmd) -> Result<bool, BackendError> {
        let mut w = self.0.borrow_mut();
        w.show_calls.push((hwnd, cmd));
        if w.show_fails {
            return Ok(false);
        }
        if w.show_gone {
            w.geometry.remove(&hwnd);
            w.top.retain(|t| t.info.hwnd != hwnd);
            return Ok(true);
        }
        if w.show_ignored {
            return Ok(true);
        }
        let minimize = !matches!(cmd, ShowCmd::ShowNoActivate);
        let was_max = w.geometry.get(&hwnd).is_some_and(|g| g.maximized);
        if minimize && was_max {
            w.was_maximized.insert(hwnd);
        }
        let restore_max = !minimize && w.was_maximized.remove(&hwnd);
        if let Some(g) = w.geometry.get_mut(&hwnd) {
            g.minimized = minimize;
            if minimize {
                g.maximized = false;
            } else if restore_max {
                g.maximized = true;
            }
        }
        let w = &mut *w;
        for t in w.top.iter_mut().filter(|t| t.info.hwnd == hwnd) {
            t.minimized = minimize;
            if minimize {
                if let Some(r) = t.rect.take() {
                    w.minimized_rects.insert(hwnd, r);
                }
            } else if let Some(r) = w.minimized_rects.remove(&hwnd) {
                t.rect = Some(r);
            }
        }
        if cmd == ShowCmd::Minimize {
            if let Some(front) = &w.front_after_minimize {
                w.foreground = Some(front.clone());
            }
            if let Some(e) = w.foreground_err_after_minimize.take() {
                w.foreground_err = Some(e);
            }
        }
        // 最大化のまま最小化された窓は、SW_SHOWNOACTIVATE でも最大化に戻り、前面にもする (同じプロセスのフィクスチャの
        // 測り。D-182。メモ帳では移らなかった。D-231。厳しい側の模擬)
        if restore_max && let Some(t) = w.top.iter().find(|t| t.info.hwnd == hwnd) {
            w.foreground = Some(t.info.clone());
        }
        Ok(true)
    }

    fn click_receiver(&self, hwnd: usize, p: Point) -> Result<Option<ClickReceiver>, BackendError> {
        let w = self.0.borrow();
        if w.click_receiver_gone {
            return Ok(None);
        }
        if let Some(r) = &w.click_receiver {
            return Ok(Some(r.clone()));
        }
        let Some(t) = w.top.iter().find(|t| t.info.hwnd == hwnd) else {
            return Ok(None);
        };
        let geometry = w.geometry.get(&hwnd);
        let area = geometry.map(|g| g.client).or(t.rect);
        Ok(Some(ClickReceiver {
            hwnd,
            class: t.info.class.clone(),
            pid: t.info.pid,
            client: area.map_or(p, |r| Point::new(p.x - r.x, p.y - r.y)),
            in_client: area.is_some_and(|r| r.contains(p)),
            dpi: geometry.and_then(|g| g.dpi),
        }))
    }

    fn post_click(
        &self,
        named: usize,
        receiver: &ClickReceiver,
    ) -> Result<PostedClick, BackendError> {
        let mut w = self.0.borrow_mut();
        w.posted_clicks.push((named, receiver.clone()));
        let now = w.now_ms;
        w.post_click_at_ms.push(now);
        Ok(w.post_click_result)
    }

    fn flash_window(
        &self,
        hwnd: usize,
        pid: u32,
        count: u32,
        interval_ms: u32,
    ) -> Result<bool, BackendError> {
        let mut w = self.0.borrow_mut();
        w.flash_calls.push((hwnd, pid, count, interval_ms));
        Ok(!w.flash_gone)
    }

    /// `clipboard_busy` が残っていれば 1 減らして `Busy`、次に `clipboard_fail` の失敗、どれでもなければ記録して `Set`
    /// (D-157)
    fn set_clipboard_text(&self, text: &str) -> Result<ClipboardSet, BackendError> {
        let mut w = self.0.borrow_mut();
        if w.clipboard_busy > 0 {
            w.clipboard_busy -= 1;
            return Ok(ClipboardSet::Busy(MOCK_CLIPBOARD_BUSY_ERROR));
        }
        match w.clipboard_fail {
            Some(ClipboardFail::BeforeOpen) => Err(BackendError::Os(
                "模擬: クリップボードの置き場を確保できない".to_string(),
            )),
            Some(ClipboardFail::AfterEmpty) => Ok(ClipboardSet::Emptied(
                "模擬: 文 (CF_UNICODETEXT) を置けない".to_string(),
            )),
            None => {
                w.clipboard_sets.push(text.to_string());
                Ok(ClipboardSet::Set)
            }
        }
    }

    fn window_presence(&self, hwnd: usize, pid: u32) -> Result<WindowPresence, BackendError> {
        let mut w = self.0.borrow_mut();
        if let Some(at) = w.hidden_at_ms {
            let since = w.now_ms.saturating_sub(at);
            if w.hidden_then_destroyed_after_ms.is_some_and(|d| since >= d) {
                w.hidden.clear();
            } else if w.hidden_then_visible_after_ms.is_some_and(|d| since >= d) {
                let back = std::mem::take(&mut w.hidden);
                w.top.extend(back);
            }
        }
        let matches = |t: &TopWindow| t.info.hwnd == hwnd && t.info.pid == pid;
        Ok(if w.top.iter().any(matches) {
            WindowPresence::Visible
        } else if w.hidden.iter().any(matches) {
            WindowPresence::Hidden
        } else {
            WindowPresence::Destroyed
        })
    }

    fn window_responding(&self, hwnd: usize) -> Result<Option<bool>, BackendError> {
        let mut w = self.0.borrow_mut();
        w.responding_calls.push(hwnd);
        if w.close_gone_during_probe || w.close_hidden_during_probe {
            let (out, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut w.top)
                .into_iter()
                .partition(|t| t.info.hwnd == hwnd);
            w.top = kept;
            if w.close_hidden_during_probe {
                w.hidden.extend(out);
            }
        }
        Ok(w.close_responding)
    }

    fn watch_responding(
        &self,
        hwnd: usize,
        pid: u32,
        threshold_ms: u64,
    ) -> Result<Box<dyn ResponseWatch>, BackendError> {
        let mut w = self.0.borrow_mut();
        if let Some(e) = &w.watch_err {
            return Err(e.clone());
        }
        w.watch_started.push((hwnd, pid, threshold_ms));
        let event = WatchEvent::Start {
            sent: w.sent.len(),
            indicator_calls: w.indicator_calls.len(),
        };
        w.watch_events.push(event);
        Ok(Box::new(MockWatch {
            world: self.0.clone(),
            finished: false,
        }))
    }

    fn window_enabled(&self, hwnd: usize) -> Result<bool, BackendError> {
        Ok(!self.0.borrow().disabled.contains(&hwnd))
    }

    fn owner_root(&self, hwnd: usize) -> usize {
        self.0
            .borrow()
            .owners
            .iter()
            .find(|(h, _)| *h == hwnd)
            .map_or(hwnd, |(_, root)| *root)
    }

    fn cover_traits(&self, hwnd: usize) -> Option<CoverTraits> {
        self.0
            .borrow()
            .cover_traits
            .iter()
            .find(|(h, _)| *h == hwnd)
            .map(|(_, t)| *t)
    }

    fn window_thread(&self, hwnd: usize) -> Option<u32> {
        self.0
            .borrow()
            .threads
            .iter()
            .find(|(h, _)| *h == hwnd)
            .map(|(_, t)| *t)
    }

    fn ui_elements(
        &self,
        hwnd: usize,
        query: &crate::elements::ElementQuery,
    ) -> Result<crate::elements::Elements, BackendError> {
        let mut w = self.0.borrow_mut();
        let now = w.now_ms;
        w.ui_element_read_at.push(now);
        let n = w.ui_element_calls;
        w.ui_element_calls += 1;
        // この番の読みにかかった時間 (失敗する読みにもかかるので、失敗を返すより前に進める。D-195)
        if let Some((_, ms)) = w.ui_element_read_ms.iter().find(|(at, _)| *at == n) {
            w.now_ms = now + *ms;
        }
        if let Some(one) = w.elements_after_reads.take() {
            insert_seq(&mut w.elements_seq, one);
        }
        if let Some(list) = take_due(&mut w.elements_seq, n) {
            w.elements = list;
        }
        if let Some((at, e)) = &w.ui_elements_fail_at
            && n == *at
        {
            return Err(e.clone());
        }
        let mut out = crate::elements::Elements::default();
        // この番の読みに、読めずに飛ばした要素があったことにする (D-195)
        if let Some((_, k)) = w.ui_elements_skipped_at.iter().find(|(at, _)| *at == n) {
            out.skipped = *k;
        }
        for (h, e) in &w.elements {
            if *h != hwnd || !query.matches_element(e) {
                continue;
            }
            if query.skips_text_of_password(e.password) {
                // 実装置と同じ: パスワードの要素は文字列を持っていても読まずに飛ばして数える (D-090)
                out.password_skipped += 1;
                continue;
            }
            if query.with_text {
                // 実装置と同じ: 文字列を持つ最初の要素で打ち切る
                if e.text.is_some() {
                    let mut e = e.clone();
                    // 実装置と同じ: 文字列を読む問い合わせでは状態を読まない (D-089)
                    if !query.reads_states() {
                        e.toggle = None;
                        e.selected = None;
                        e.expanded = None;
                    }
                    // 実装置と同じ。D-176
                    if !query.reads_clipped() {
                        e.clipped = false;
                    }
                    out.elements.push(e);
                    break;
                }
                // 実装置と同じ: 一致したが文字列を持たない要素を数える (D-154)。
                // モックは窓の根を持たないので、根を数えない扱いは無い
                out.textless += 1;
                continue;
            }
            if out.elements.len() >= query.limit {
                out.truncated = true;
                break;
            }
            let mut e = e.clone();
            e.text = None;
            // 実装置と同じ: names_only の読み (wait_for の trace) ではフォーカスとパスワードを読まず、状態も読まない。
            // 判定は問い合わせの 2 つのメソッド (`reads_focus_and_password`、`reads_states`) で、生のフィールドで分けない (D-169)
            if !query.reads_focus_and_password() {
                e.focused = false;
                e.password = false;
            }
            if !query.reads_states() {
                e.toggle = None;
                e.selected = None;
                e.expanded = None;
            }
            // 実装置と同じ。D-176
            if !query.reads_clipped() {
                e.clipped = false;
            }
            out.elements.push(e);
        }
        Ok(out)
    }

    fn ui_tree(
        &self,
        hwnd: usize,
        max_depth: usize,
        max_nodes: usize,
    ) -> Result<crate::elements::UiTree, BackendError> {
        let mut w = self.0.borrow_mut();
        let now = w.now_ms;
        w.ui_tree_read_at.push(now);
        let n = w.ui_tree_calls;
        w.ui_tree_calls += 1;
        if let Some(list) = take_due(&mut w.tree_seq, n) {
            w.tree = list;
        }
        if let Some((at, e)) = &w.ui_tree_fail_at
            && n == *at
        {
            return Err(e.clone());
        }
        if let Some(e) = &w.ui_tree_fail {
            return Err(e.clone());
        }
        // 実装置と同じ判定 (`walk_tree`) を、その hwnd の木の配列の上で通す
        let mut src = VecTreeSource::new(
            w.tree
                .iter()
                .filter(|(h, _, _)| *h == hwnd)
                .map(|(_, d, e)| (*d, e.clone()))
                .collect(),
        );
        if src.items.is_empty() {
            return Err(BackendError::Os(format!(
                "ウィンドウ {hwnd:#x} の要素の木が無い (モック)"
            )));
        }
        src.unreadable = w.tree_unreadable.clone();
        src.timed_out = w.tree_timed_out.clone();
        // 実装置と同じ写し (D-110): 時間切れは TimedOut、他の失敗は Os
        crate::elements::walk_tree(&src, 0, max_depth, max_nodes).map_err(|e| match e {
            crate::elements::ReadError::Failed(m) => BackendError::Os(m),
            crate::elements::ReadError::TimedOut(m) => BackendError::TimedOut(m),
        })
    }

    fn focused_element(
        &self,
        describe: bool,
    ) -> Result<crate::elements::FocusedRead, BackendError> {
        let mut w = self.0.borrow_mut();
        let n = w.focused_password_calls;
        w.focused_password_calls += 1;
        w.focused_describe.push(describe);
        // 読む間に前面が変わったことを模す (D-090)
        if let Some(fg) = w.foreground_after_password_read.clone() {
            w.foreground = Some(fg);
        }
        let password = match &w.password_after_calls {
            Some((after, r)) if n >= *after => r.clone(),
            _ => w.focused_password.clone(),
        }?;
        Ok(crate::elements::FocusedRead {
            password,
            element: w.focused_element.clone().filter(|_| describe),
        })
    }

    fn point_is_password(&self, p: Point) -> Result<Option<bool>, BackendError> {
        let mut w = self.0.borrow_mut();
        let n = w.point_password_calls;
        w.point_password_calls += 1;
        w.point_password_points.push(p);
        // 読む間に前面や点の下の窓が変わったことを模す (D-149。前面はキーの側と同じ欄)
        if let Some(fg) = w.foreground_after_password_read.clone() {
            w.foreground = Some(fg);
        }
        if let Some(list) = w.windows_at_after_point_read.clone() {
            w.windows_at = list;
        }
        match &w.point_password_after_calls {
            Some((after, r)) if n >= *after => r.clone(),
            _ => w.point_password.clone(),
        }
    }

    fn pause_ms(&self, ms: u64) {
        // 眠らずに時計だけを進める (D-185)
        self.0.borrow_mut().now_ms += ms;
    }
}

/// `watch_exit` が返す口。終わったかは、最後の `post_close` と `begin_end_session` の遅いほうの時刻と、模擬の時計から
/// 決める (D-249、D-252)
struct MockExitWatch(Rc<RefCell<World>>);

impl ExitWatch for MockExitWatch {
    fn poll(&self) -> ExitState {
        let w = self.0.borrow();
        if w.close_exit_unknown {
            return ExitState::Unknown;
        }
        let started = w.close_at_ms.last().max(w.end_session_at_ms.last());
        let ended = w
            .close_exit_after_ms
            .zip(started)
            .is_some_and(|(after, at)| w.now_ms >= at + after);
        if ended {
            ExitState::Exited(w.close_exit_code)
        } else {
            ExitState::Running
        }
    }
}

/// 送り始めた知らせのモック (D-252)。進み具合は `World::end_session_plan` と模擬の時計から決める
struct MockSessionEnding {
    world: Rc<RefCell<World>>,
    started_ms: u64,
    windows: usize,
    plan: Vec<(u64, SessionProgress)>,
    /// 締めた後は、時計が進んでも変わらない
    settled: Option<SessionProgress>,
}

impl SessionEnding for MockSessionEnding {
    fn poll(&self) -> SessionProgress {
        if let Some(p) = &self.settled {
            return p.clone();
        }
        let elapsed = self.world.borrow().now_ms - self.started_ms;
        let due = self.plan.iter().rev().find(|(at, _)| *at <= elapsed);
        due.map_or_else(|| SessionProgress::new(self.windows), |(_, p)| p.clone())
    }

    /// 終わっていなければ、「終わる」を伝え始めていないかぎり取り消したことにする。窓ごとの答えは変えない
    fn settle(&mut self) -> SessionProgress {
        let mut p = self.poll();
        if !p.done {
            p.told.get_or_insert(Told::Cancelled);
            p.done = true;
        }
        let mut w = self.world.borrow_mut();
        let now = w.now_ms;
        w.end_session_settled_at_ms.push(now);
        self.settled = Some(p.clone());
        p
    }
}

/// モックの見張り (D-245)。`finish` は `World::watch_outcome` を返し、終えたか捨てられたかを World に残す
struct MockWatch {
    world: Rc<RefCell<World>>,
    finished: bool,
}

impl ResponseWatch for MockWatch {
    fn finish(mut self: Box<Self>) -> WatchOutcome {
        self.finished = true;
        let mut w = self.world.borrow_mut();
        w.watch_finished += 1;
        w.now_ms += w.watch_finish_ms;
        let event = WatchEvent::Finish {
            sent: w.sent.len(),
            indicator_calls: w.indicator_calls.len(),
            captures: w.capture_calls,
        };
        w.watch_events.push(event);
        w.watch_outcome.clone()
    }
}

impl Drop for MockWatch {
    fn drop(&mut self) {
        if !self.finished {
            self.world.borrow_mut().watch_dropped += 1;
        }
    }
}

pub struct MockClock(pub Rc<RefCell<World>>);

impl Clock for MockClock {
    fn now_ms(&self) -> u64 {
        self.0.borrow().now_ms
    }

    fn sleep_ms(&mut self, ms: u64) {
        self.0.borrow_mut().now_ms += ms;
    }
}

/// モックの枠 (D-093)。読んだ回数、show の期限、release の残す時間、extend の残す時間、
/// 枠への呼び出しの順 (D-107)、音の回数を World に残す
pub struct MockIndicator(pub Rc<RefCell<World>>);

impl Indicator for MockIndicator {
    fn shown_for_ms(&self) -> Option<u64> {
        let mut w = self.0.borrow_mut();
        w.indicator_reads += 1;
        w.indicator_shown_for
    }

    fn show(&mut self, deadline_ms: u64) {
        let mut w = self.0.borrow_mut();
        w.shows.push(deadline_ms);
        w.indicator_calls.push("show");
    }

    fn release(&mut self, linger_ms: u64) {
        let mut w = self.0.borrow_mut();
        w.releases.push(linger_ms);
        w.indicator_calls.push("release");
    }

    fn extend(&mut self, linger_ms: u64) {
        let mut w = self.0.borrow_mut();
        w.extends.push(linger_ms);
        w.indicator_calls.push("extend");
    }

    fn beep(&mut self) {
        self.0.borrow_mut().beeps += 1;
    }

    fn frame_state(&self) -> Option<FrameState> {
        self.0.borrow().frame_state.clone()
    }
}

/// モックの入力の錠 (D-113)。`World::lock_busy` の回数だけ取れず、呼び出しを `World::lock_events` に残す。
/// 持っているかは数えない (実行器は取れたときだけ `release` を呼ぶ。呼ばれた事実をそのまま記録する)
pub struct MockInputLock(pub Rc<RefCell<World>>);

impl InputLock for MockInputLock {
    fn try_acquire(&mut self) -> Result<bool, BackendError> {
        let mut w = self.0.borrow_mut();
        w.lock_try_calls += 1;
        if let Some(e) = w.lock_err.clone() {
            return Err(e);
        }
        let got = w.lock_busy == 0;
        if !got && w.lock_busy != usize::MAX {
            w.lock_busy -= 1;
        }
        let ev = LockEvent::Acquire {
            got,
            now_ms: w.now_ms,
            sent: w.sent.len(),
            keys_held_calls: w.keys_held_calls,
            indicator_calls: w.indicator_calls.len(),
        };
        w.lock_events.push(ev);
        Ok(got)
    }

    fn release(&mut self) {
        let mut w = self.0.borrow_mut();
        let ev = LockEvent::Release {
            now_ms: w.now_ms,
            sent: w.sent.len(),
            keys_held_calls: w.keys_held_calls,
            indicator_calls: w.indicator_calls.len(),
        };
        w.lock_events.push(ev);
    }
}

/// モックの装置の工場。実入力の工場の代わりに、開発シェルの判定だけ本物と同じにする。
pub struct MockDevices(pub Rc<RefCell<World>>);

impl DeviceFactory for MockDevices {
    fn input(&mut self, env: &dyn EnvLookup) -> Result<Box<dyn InputSink>, BackendError> {
        crate::backend::general_allowed(env)?;
        Ok(Box::new(MockSink(self.0.clone())))
    }

    fn desktop(&mut self) -> Box<dyn Desktop> {
        Box::new(MockDesktop(self.0.clone()))
    }

    fn screen(&mut self) -> Option<Rect> {
        Some(self.0.borrow().screen)
    }

    fn indicator(&mut self) -> Box<dyn Indicator + '_> {
        Box::new(MockIndicator(self.0.clone()))
    }

    fn indicator_and_lock(&mut self) -> (Box<dyn Indicator + '_>, Box<dyn InputLock + '_>) {
        (
            Box::new(MockIndicator(self.0.clone())),
            Box::new(MockInputLock(self.0.clone())),
        )
    }
}

/// 呼ばれたら失敗させる装置の工場 (装置に一切触れないことの確認に使う)。
/// 画面の大きさ (読み取りだけ。D-058) は「読めない」として返す
pub struct NoDevices;

impl DeviceFactory for NoDevices {
    fn input(&mut self, _: &dyn EnvLookup) -> Result<Box<dyn InputSink>, BackendError> {
        panic!("このテストでは装置を作らない");
    }

    fn desktop(&mut self) -> Box<dyn Desktop> {
        panic!("このテストでは装置を作らない");
    }

    fn screen(&mut self) -> Option<Rect> {
        None
    }

    fn indicator(&mut self) -> Box<dyn Indicator + '_> {
        panic!("このテストでは装置を作らない");
    }

    fn indicator_and_lock(&mut self) -> (Box<dyn Indicator + '_>, Box<dyn InputLock + '_>) {
        panic!("このテストでは装置を作らない");
    }
}

/// 画面の観測だけを許し、入力の装置を作ろうとしたら失敗させる工場。
pub struct DesktopOnly(pub Rc<RefCell<World>>);

impl DeviceFactory for DesktopOnly {
    fn input(&mut self, _: &dyn EnvLookup) -> Result<Box<dyn InputSink>, BackendError> {
        panic!("このテストでは入力の装置を作らない");
    }

    fn desktop(&mut self) -> Box<dyn Desktop> {
        Box::new(MockDesktop(self.0.clone()))
    }

    fn screen(&mut self) -> Option<Rect> {
        Some(self.0.borrow().screen)
    }

    fn indicator(&mut self) -> Box<dyn Indicator + '_> {
        Box::new(MockIndicator(self.0.clone()))
    }

    fn indicator_and_lock(&mut self) -> (Box<dyn Indicator + '_>, Box<dyn InputLock + '_>) {
        (
            Box::new(MockIndicator(self.0.clone())),
            Box::new(MockInputLock(self.0.clone())),
        )
    }
}

/// 画像をメモリに溜める。
#[derive(Default)]
pub struct MemoryImages {
    pub written: Vec<(String, Image)>,
}

impl ImageWriter for MemoryImages {
    fn write_png(&mut self, path: &str, image: &Image) -> Result<String, String> {
        self.written.push((path.to_string(), image.clone()));
        Ok(path.to_string())
    }
}

/// テスト用の木 (`elements::TreeSource`。D-084)。前順の `(深さ, 要素)` の配列で、要素は添字で指す (根は添字 0)。
/// 子は「すぐ次の添字の深さが 1 深い」なら取れ、兄弟は「後ろで最初に深さが同じか浅い添字」が同じ深さなら取れる。
/// 失敗を差し込む添字の表: `unreadable` は `describe` が `ReadError::Failed`、`child_fail` は `first_child` が `Failed`、
/// `sibling_fail` は `next_sibling` が `Failed`。時間切れを差し込む添字の表 (D-110): `timed_out` は `describe` が
/// `ReadError::TimedOut`、`child_timeout` は `first_child` が `WalkStep::TimedOut`、`sibling_timeout` は `next_sibling` が
/// `WalkStep::TimedOut`。`describes` は `describe` を呼んだ回数 (試した要素の数)
#[derive(Debug, Default)]
pub struct VecTreeSource {
    pub items: Vec<(usize, crate::elements::UiElement)>,
    pub unreadable: Vec<usize>,
    pub child_fail: Vec<usize>,
    pub sibling_fail: Vec<usize>,
    pub timed_out: Vec<usize>,
    pub child_timeout: Vec<usize>,
    pub sibling_timeout: Vec<usize>,
    pub describes: std::cell::Cell<usize>,
}

impl VecTreeSource {
    pub fn new(items: Vec<(usize, crate::elements::UiElement)>) -> VecTreeSource {
        VecTreeSource {
            items,
            ..Default::default()
        }
    }
}

impl crate::elements::TreeSource for VecTreeSource {
    type Node = usize;

    fn describe(
        &self,
        n: &usize,
    ) -> Result<crate::elements::UiElement, crate::elements::ReadError> {
        use crate::elements::ReadError;
        self.describes.set(self.describes.get() + 1);
        if self.timed_out.contains(n) {
            return Err(ReadError::TimedOut(format!(
                "要素 {n} の読みが時間切れ (テスト)"
            )));
        }
        if self.unreadable.contains(n) {
            return Err(ReadError::Failed(format!("要素 {n} は読めない (テスト)")));
        }
        self.items
            .get(*n)
            .map(|(_, e)| e.clone())
            .ok_or_else(|| ReadError::Failed(format!("要素 {n} は無い (テスト)")))
    }

    fn first_child(&self, n: &usize) -> crate::elements::WalkStep<usize> {
        use crate::elements::WalkStep;
        if self.child_timeout.contains(n) {
            return WalkStep::TimedOut(format!("要素 {n} の子の取得が時間切れ (テスト)"));
        }
        if self.child_fail.contains(n) {
            return WalkStep::Failed;
        }
        match (self.items.get(*n), self.items.get(n + 1)) {
            (Some((d, _)), Some((c, _))) if *c == d + 1 => WalkStep::Next(n + 1),
            _ => WalkStep::End,
        }
    }

    fn next_sibling(&self, n: &usize) -> crate::elements::WalkStep<usize> {
        use crate::elements::WalkStep;
        if self.sibling_timeout.contains(n) {
            return WalkStep::TimedOut(format!("要素 {n} の兄弟の取得が時間切れ (テスト)"));
        }
        if self.sibling_fail.contains(n) {
            return WalkStep::Failed;
        }
        let Some((d, _)) = self.items.get(*n) else {
            return WalkStep::End;
        };
        match self
            .items
            .iter()
            .enumerate()
            .skip(n + 1)
            .find(|(_, (e, _))| e <= d)
        {
            Some((j, (e, _))) if e == d => WalkStep::Next(j),
            _ => WalkStep::End,
        }
    }
}

/// target/test-tmp の項目は、最後の更新からこの長さを過ぎたら古いとみなす (D-087)。
/// 失敗の印も無く終わった実行のフォルダには掛からない (次の実行がすぐ消す。D-258)
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// 1 プロセスの掃除にかける時間の予算 (D-087)
const SWEEP_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// 1 回の実行 (1 プロセス) の場所をまとめるフォルダの名前の頭 (D-258)
const RUN_PREFIX: &str = "run-";

/// 実行のフォルダの直下に置く錠。持ち主のプロセスが共有なしで開いたまま持つ (D-258)
const ALIVE_LOCK: &str = "alive.lock";

/// 実行のフォルダの直下に置く失敗の印 (D-258)
const PANICKED_MARK: &str = "panicked";

/// テストの一時の場所の根 `<CARGO_MANIFEST_DIR>/target/test-tmp`
fn test_tmp_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp")
}

/// この実行 (プロセス) のフォルダ `target/test-tmp/run-<プロセス ID>-<時刻>` (D-258)
struct RunDir {
    path: PathBuf,
    /// 共有なしで開いた錠。プロセスが終わるまで閉じない (終われば、異常終了でも OS が閉じる)
    _alive: Option<std::fs::File>,
}

static RUN: std::sync::OnceLock<RunDir> = std::sync::OnceLock::new();

thread_local! {
    /// このスレッドが `unique_temp_dir` を呼んだか。失敗の印を置くかの判定に使う (D-258)
    static USED_TEMP_DIR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl RunDir {
    /// 前の実行の分を掃除してから、この実行のフォルダと錠を作り、失敗の印を置く hook をつなぐ
    fn start() -> Self {
        use std::os::windows::fs::OpenOptionsExt;

        let root = test_tmp_root();
        let now = std::time::SystemTime::now();
        if let Some(cutoff) = now.checked_sub(STALE_AFTER) {
            let _ = sweep_stale_entries(&root, cutoff, SWEEP_BUDGET);
        }
        let nanos = now
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = root.join(format!("{RUN_PREFIX}{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("target/test-tmp を作れない");
        // 作れなくてもテストは落とさない (掃除からは錠が無い実行に見え、24 時間残る)
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(path.join(ALIVE_LOCK))
            .ok();
        let mark = path.join(PANICKED_MARK);
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            mark_if_used(&mark);
            prev(info);
        }));
        Self {
            path,
            _alive: alive,
        }
    }
}

/// 一時の場所を使ったスレッドの panic なら、失敗の印を置く。わざと panic させるだけのテスト (`should_panic`) で
/// 毎回印が付くのを避けるために、使っていないスレッドでは置かない。置けなくても黙って続ける (D-258)
fn mark_if_used(mark: &std::path::Path) {
    if USED_TEMP_DIR
        .try_with(std::cell::Cell::get)
        .unwrap_or(false)
    {
        let _ = std::fs::File::create(mark);
    }
}

/// `target/test-tmp/run-<プロセス ID>-<時刻>/<名前>-<通し番号>` を作って返す。テストは毎回新しい場所を使う。
/// 通し番号は、同じ名前で同時に始まったテストが同じ場所になり、設定ファイルを書き潰し合うのを防ぐ (D-257)。
/// プロセスの最初の呼び出しで、終わった実行の分と 24 時間より古いものを 2 秒まで消す。つまりこの実行の分は、
/// 成功すれば次の実行で消え、一時の場所を使ったスレッドが panic すれば印が付いて 1 日残る (D-087、D-258)。
pub fn unique_temp_dir(name: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let run = RUN.get_or_init(RunDir::start);
    USED_TEMP_DIR.set(true);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = run.path.join(format!("{name}-{seq}"));
    std::fs::create_dir_all(&dir).expect("target/test-tmp を作れない");
    dir
}

/// 実行のフォルダ (`run-…`) の持ち主の様子 (D-258)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunState {
    /// 持ち主が錠を開いたまま持っている。読めない理由が分からないときも、消さない側に倒してこれにする
    Alive,
    /// 錠はあるが、誰も持っていない
    Ended,
    /// 錠が無い (作りかけか、錠を作れなかった実行)
    NoLock,
}

/// 錠を読みで開けるかだけで見分ける。持ち主が死ねば OS が錠を閉じるので、異常終了でも `Ended` になる
fn run_state(run: &std::path::Path) -> RunState {
    match std::fs::File::open(run.join(ALIVE_LOCK)) {
        Ok(_) => RunState::Ended,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RunState::NoLock,
        Err(_) => RunState::Alive,
    }
}

/// ファイルを消す。初めから無いのも成功とみなす
fn remove_file_if_exists(path: &std::path::Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// 実行のフォルダを、失敗の印、中の項目、錠、フォルダの順に消す。フォルダまで消せたら true。
/// 印を先に消すのは、中を消すとフォルダの更新時刻が今に進み、途中で止まったときに印が残っていると、
/// 続きがさらに 24 時間後になるため。印を消せなければ何も消さない。
/// 中の項目は 1 つごとに予算を見る。予算が尽きるか、消せない項目があれば、錠とフォルダを残す (次の掃除が続きを消す)。
/// リンクはリンクだけを消し、先はたどらない (D-258)
fn remove_run(
    run: &std::path::Path,
    start: std::time::Instant,
    budget: std::time::Duration,
) -> bool {
    use std::os::windows::fs::FileTypeExt;

    if !remove_file_if_exists(&run.join(PANICKED_MARK)) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(run) else {
        return false;
    };
    let mut all_removed = true;
    for entry in entries {
        let Ok(entry) = entry else {
            all_removed = false;
            continue;
        };
        if entry.file_name() == ALIVE_LOCK {
            continue;
        }
        if start.elapsed() >= budget {
            return false;
        }
        let path = entry.path();
        let result = entry.file_type().and_then(|t| {
            if t.is_symlink_dir() {
                std::fs::remove_dir(&path)
            } else if t.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            }
        });
        all_removed &= result.is_ok();
    }
    all_removed && remove_file_if_exists(&run.join(ALIVE_LOCK)) && std::fs::remove_dir(run).is_ok()
}

fn is_run_name(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(RUN_PREFIX.as_bytes())
}

/// 掃除で見る順: `run-` で始まるものを先に、ほかを後に。それぞれの中の順は保つ。
/// 一覧は名前順なので、そのままだと、溜まった昔の形の項目だけで予算を使い切り、終わった実行に届かない (D-258)
fn sweep_order<T>(mut entries: Vec<(std::ffi::OsString, T)>) -> Vec<(std::ffi::OsString, T)> {
    entries.sort_by_key(|(name, _)| !is_run_name(name));
    entries
}

/// target/test-tmp の掃除用。`dir` の直下だけを見て、更新時刻が `cutoff` より前の項目を消す (D-087)。
/// 実行のフォルダ (`run-…`) は、終わっていて失敗の印が無ければ時刻によらず消し、生きていれば古くても消さない。
/// 印があるか、錠が無いものは、ほかの項目と同じく `cutoff` で決める (D-258)。
/// リンク (ジャンクションを含む) はたどらず消さない。読めない項目と消せなかった項目は黙って飛ばす。
/// 始めてから `budget` を過ぎたら次の項目に進まずに止める。返り値は消せた直下の項目の数
fn sweep_stale_entries(
    dir: &std::path::Path,
    cutoff: std::time::SystemTime,
    budget: std::time::Duration,
) -> usize {
    let start = std::time::Instant::now();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    // `DirEntry::metadata` は一覧の結果をそのまま使い (項目ごとに開かない)、リンクをたどらない
    let entries = entries
        .flatten()
        .filter_map(|entry| Some((entry.file_name(), entry.metadata().ok()?)))
        .collect();
    let mut removed = 0;
    for (name, meta) in sweep_order(entries) {
        if start.elapsed() >= budget {
            break;
        }
        let path = dir.join(&name);
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            continue;
        }
        let stale = meta.modified().is_ok_and(|modified| modified < cutoff);
        let gone = if file_type.is_dir() && is_run_name(&name) {
            let removable = match run_state(&path) {
                RunState::Alive => false,
                // 印の有無を読めないときは、あるとみなす
                RunState::Ended => {
                    stale || matches!(path.join(PANICKED_MARK).try_exists(), Ok(false))
                }
                RunState::NoLock => stale,
            };
            removable && remove_run(&path, start, budget)
        } else if !stale {
            false
        } else if file_type.is_dir() {
            std::fs::remove_dir_all(&path).is_ok()
        } else {
            std::fs::remove_file(&path).is_ok()
        };
        if gone {
            removed += 1;
        }
    }
    removed
}

/// 実の時計 (`runner::execute` の `SystemClock`) で走る `wait_for` の時間切れ (`timeout_ms` 300) の判定の回数を断言する。
/// 最初の 250 ms の眠りが 300 ms を超えると、判定は 2 回で期限に届く (D-085)。
/// 回数の完全一致は src/run.rs のモックの時計のテストが見る。
#[track_caller]
pub fn assert_real_clock_timeout_checks(detail: &serde_json::Value) {
    let checks = detail["checks"].as_u64();
    assert!(
        checks.is_some_and(|c| (2..=3).contains(&c)),
        "実の時計の時間切れの checks は 2 以上 3 以下: {detail}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 既定は「使える」「押されたままのものは無い」(D-066)。keys_held は呼ばれた回数を数える
    #[test]
    fn mock_input_desktop_and_keys_held_defaults() {
        let w = World::new().shared();
        let d = MockDesktop(w.clone());
        assert_eq!(d.input_desktop(), Ok(InputDesktop::Available));
        assert_eq!(d.keys_held(), Ok(HeldInputs::default()));
        assert_eq!(d.keys_held().map(|h| h.is_empty()), Ok(true));
        assert_eq!(w.borrow().keys_held_calls, 2);
        assert_eq!(w.borrow().input_desktop_reads, 1);
    }

    /// `input_desktop_after_reads = (n, r)` は n 回目までは `input_desktop` を返し、その後は r を返す
    #[test]
    fn mock_input_desktop_after_reads_changes_after_n_reads() {
        let w = World::new().shared();
        let locked = Ok(InputDesktop::Locked {
            name: Some("Default".into()),
        });
        w.borrow_mut().input_desktop_after_reads = Some((1, locked.clone()));
        let d = MockDesktop(w.clone());
        assert_eq!(d.input_desktop(), Ok(InputDesktop::Available));
        assert_eq!(d.input_desktop(), locked);
        assert_eq!(d.input_desktop(), locked);
        assert_eq!(w.borrow().input_desktop_reads, 3);
    }

    /// `frames` (D-081): n 回目の capture は先頭 frames[n] 点が 0x00 で残りが 0x7f。範囲外は最後の値。
    /// 空なら全点 0x7f。撮った矩形は capture_rects に残る
    #[test]
    fn mock_capture_frames_and_rects() {
        let r = Rect::new(10, 20, 3, 2);
        let empty = MockDesktop(World::new().shared());
        assert_eq!(
            empty.capture(r).unwrap().rgba,
            vec![0x7f; 24],
            "frames が空"
        );

        let w = World::new().shared();
        w.borrow_mut().frames = vec![0, 2];
        let d = MockDesktop(w.clone());
        let mut want = vec![0x00; 8];
        want.extend(vec![0x7f; 16]);
        assert_eq!(d.capture(r).unwrap().rgba, vec![0x7f; 24], "1 回目は 0 点");
        assert_eq!(d.capture(r).unwrap().rgba, want, "2 回目は先頭 2 点");
        let third = d.capture(r).unwrap();
        assert_eq!((third.width, third.height), (3, 2));
        assert_eq!(third.rgba, want, "範囲外は最後の値");
        assert_eq!(w.borrow().capture_rects, vec![r, r, r]);
        assert_eq!(w.borrow().capture_calls, 3);
    }

    /// `monitors` が空なら画面全体が 1 つのモニター、あればその矩形のどれかの上だけが真 (D-151)
    #[test]
    fn mock_on_monitor_defaults_to_screen_and_honors_monitors() {
        let w = World::new().shared();
        let d = MockDesktop(w.clone());
        assert_eq!(d.on_monitor(Point::new(100, 100)), Ok(true));
        assert_eq!(d.on_monitor(Point::new(-1, 0)), Ok(false), "画面の外");
        w.borrow_mut().monitors = vec![Rect::new(0, 0, 1920, 1080), Rect::new(2000, 0, 1920, 1080)];
        assert_eq!(d.on_monitor(Point::new(1950, 500)), Ok(false), "隙間");
        assert_eq!(d.on_monitor(Point::new(2100, 500)), Ok(true), "2 枚目");
    }

    /// `cursor_clip` は既定で絞りなし (`Ok(None)`)、`clip` があればそれ、`clip_fail = (n, e)` は
    /// 送った束が n 個以上になってから e (D-151)
    #[test]
    fn mock_cursor_clip_defaults_to_none_and_fails_when_set() {
        let w = World::new().shared();
        let d = MockDesktop(w.clone());
        assert_eq!(d.cursor_clip(), Ok(None));
        let r = Rect::new(0, 0, 500, 500);
        w.borrow_mut().clip = Some(r);
        assert_eq!(d.cursor_clip(), Ok(Some(r)));

        let e = BackendError::Os("GetClipCursor".into());
        w.borrow_mut().clip_fail = Some((0, e.clone()));
        assert_eq!(d.cursor_clip(), Err(e.clone()), "(0, e) は始めから");

        let w1 = World::new().shared();
        w1.borrow_mut().clip_fail = Some((1, e.clone()));
        let d1 = MockDesktop(w1.clone());
        assert_eq!(d1.cursor_clip(), Ok(None), "送る前は読める");
        MockSink(w1.clone())
            .send(&[InputEvent::MoveTo { x: 10, y: 10 }])
            .unwrap();
        assert_eq!(d1.cursor_clip(), Err(e), "1 回送った後は失敗");
    }

    /// 範囲があれば移動のカーソルを範囲に寄せ、`clip_after_sends` は n 回目の send の後に範囲を掛けて
    /// 今のカーソルを寄せる (D-151)
    #[test]
    fn mock_sink_clamps_moves_into_clip() {
        let w = World::new().shared();
        w.borrow_mut().clip = Some(Rect::new(0, 0, 100, 100));
        MockSink(w.clone())
            .send(&[InputEvent::MoveTo { x: 500, y: 50 }])
            .unwrap();
        assert_eq!(w.borrow().cursor, Point::new(99, 50));
        assert_eq!(
            w.borrow().sent,
            vec![vec![InputEvent::MoveTo { x: 500, y: 50 }]],
            "送った記録は寄せる前の点"
        );

        let w = World::new().shared();
        let r = Rect::new(0, 200, 500, 500);
        w.borrow_mut().clip_after_sends = vec![(0, r)];
        let mut sink = MockSink(w.clone());
        sink.send(&[InputEvent::MoveTo { x: 800, y: 100 }]).unwrap();
        assert_eq!(w.borrow().cursor, Point::new(499, 200), "0 回目の後に寄る");
        assert_eq!(w.borrow().clip, Some(r));
        sink.send(&[InputEvent::MoveTo { x: -5, y: 900 }]).unwrap();
        assert_eq!(
            w.borrow().cursor,
            Point::new(0, 699),
            "掛けた後の移動も寄る"
        );
    }

    /// `hooks_after_sends` は添字が合う send の後にだけ呼ばれ、呼ばれた中で World を借りられる。
    /// `refuse` で失敗した send では呼ばない (D-160)
    #[test]
    fn mock_sink_calls_hooks_after_matching_send_without_holding_world() {
        use std::cell::Cell;
        let ev = [InputEvent::MoveTo { x: 1, y: 1 }];

        let w = World::new().shared();
        let calls = Rc::new(Cell::new(0usize));
        let (c, w2) = (calls.clone(), w.clone());
        let hook = SendHook(Rc::new(move || {
            c.set(c.get() + 1);
            // 借用を持ったまま呼ばれれば already borrowed で panic する
            w2.borrow_mut().idle_ms = 7;
        }));
        w.borrow_mut().hooks_after_sends.push((1, hook));
        let mut sink = MockSink(w.clone());
        sink.send(&ev).unwrap();
        assert_eq!(calls.get(), 0, "0 回目の後は呼ばない");
        sink.send(&ev).unwrap();
        assert_eq!(calls.get(), 1, "1 回目の後に呼ぶ");
        assert_eq!(w.borrow().idle_ms, 7, "呼ばれた中で World を書ける");
        sink.send(&ev).unwrap();
        assert_eq!(calls.get(), 1, "2 回目の後は呼ばない");

        let w = World::new().shared();
        let calls = Rc::new(Cell::new(0usize));
        let c = calls.clone();
        w.borrow_mut().refuse = Some(BackendError::DesktopUnavailable("x".into()));
        w.borrow_mut()
            .hooks_after_sends
            .push((0, SendHook(Rc::new(move || c.set(c.get() + 1)))));
        assert!(MockSink(w.clone()).send(&ev).is_err());
        assert_eq!(calls.get(), 0, "失敗した send では呼ばない");
    }

    /// `cursor_fail_after_reads = (n, e)` は n 回目までは読め、その後は e を返す
    #[test]
    fn mock_cursor_fail_after_reads_succeeds_n_times() {
        let w = World::new().shared();
        let e = BackendError::DesktopUnavailable("lock".into());
        w.borrow_mut().cursor_fail_after_reads = Some((2, e.clone()));
        let d = MockDesktop(w.clone());
        assert_eq!(d.cursor_pos(), Ok(Point::new(100, 100)));
        assert_eq!(d.cursor_pos(), Ok(Point::new(100, 100)));
        assert_eq!(d.cursor_pos(), Err(e.clone()));
        assert_eq!(d.cursor_pos(), Err(e.clone()));
        assert_eq!(w.borrow().cursor_reads, 4);

        let w0 = World::new().shared();
        w0.borrow_mut().cursor_fail_after_reads = Some((0, e.clone()));
        assert_eq!(
            MockDesktop(w0).cursor_pos(),
            Err(e),
            "(0, e) は最初から失敗"
        );
    }

    /// `cursor_fail_until_reads = (n, e)` は最初の n 回だけ失敗し (ロックの解除)、
    /// `cursor_moves_after_reads = (n, p)` は n 回の読みの後に p へ動かす
    #[test]
    fn mock_cursor_fail_until_reads_and_moves_after_reads() {
        let w = World::new().shared();
        let e = BackendError::DesktopUnavailable("lock".into());
        w.borrow_mut().cursor_fail_until_reads = Some((2, e.clone()));
        w.borrow_mut().cursor_moves_after_reads = vec![(3, Point::new(900, 900))];
        let d = MockDesktop(w);
        assert_eq!(d.cursor_pos(), Err(e.clone()));
        assert_eq!(d.cursor_pos(), Err(e));
        assert_eq!(d.cursor_pos(), Ok(Point::new(100, 100)), "解除された");
        assert_eq!(
            d.cursor_pos(),
            Ok(Point::new(900, 900)),
            "3 回の読みの後に動いた"
        );
    }

    /// `clip_after_reads = (n, r)` は n 回の読みの後に範囲を掛け、今のカーソルを寄せる (D-151)
    #[test]
    fn mock_clip_after_reads_sets_clip_and_clamps_cursor() {
        let w = World::new().shared();
        let r = Rect::new(0, 200, 500, 500);
        w.borrow_mut().clip_after_reads = vec![(1, r)];
        let d = MockDesktop(w.clone());
        assert_eq!(d.cursor_pos(), Ok(Point::new(100, 100)));
        assert_eq!(d.cursor_clip(), Ok(None), "読む前は範囲なし");
        assert_eq!(
            d.cursor_pos(),
            Ok(Point::new(100, 200)),
            "1 回の読みの後に寄る"
        );
        assert_eq!(d.cursor_clip(), Ok(Some(r)));
    }

    /// 文字列を読む問い合わせで、文字列を持つ最初の要素より前の、一致したが文字列を持たない要素を `textless` に
    /// 数える。パスワードの要素は `password_skipped` に数え、`textless` に入れない。最初の要素の後は数えない。
    /// 文字列を読まない問い合わせでは数えない (実装置と同じ。D-154)
    #[test]
    fn mock_text_query_counts_textless_elements_before_first_text() {
        use crate::elements::ElementQuery;
        let typed =
            |name: &str, ty: &str, text: Option<&str>, password: bool| crate::elements::UiElement {
                control_type: ty.into(),
                text: text.map(Into::into),
                password,
                ..tree_el(name)
            };
        let w = World::new().shared();
        w.borrow_mut().elements = vec![
            (1, typed("保存", "button", None, false)),
            (1, typed("合言葉", "edit", Some("秘密"), true)),
            (1, typed("行A", "list_item", None, false)),
            (1, typed("本文", "document", Some("一行目"), false)),
            (1, typed("閉じる", "button", None, false)),
        ];
        let d = MockDesktop(w);
        let read = d
            .ui_elements(1, &ElementQuery::for_text(None, None))
            .unwrap();
        assert_eq!(read.elements.len(), 1, "{read:?}");
        assert_eq!(read.elements[0].name, "本文", "{read:?}");
        assert_eq!(read.textless, 2, "{read:?}");
        assert_eq!(read.password_skipped, 1, "{read:?}");

        let all = ElementQuery {
            limit: 20,
            ..Default::default()
        };
        let read = d.ui_elements(1, &all).unwrap();
        assert_eq!(read.elements.len(), 5, "{read:?}");
        assert_eq!(
            read.textless, 0,
            "文字列を読まない問い合わせでは数えない: {read:?}"
        );
    }

    /// text (`with_text`) と trace (`names_only`) の読みでは clipped を偽に戻し、状態を読む問い合わせでは置いた値の
    /// まま返す (実装置と同じ。D-176)
    #[test]
    fn mock_text_and_trace_queries_drop_clipped() {
        use crate::elements::ElementQuery;
        let w = World::new().shared();
        w.borrow_mut().elements = vec![(
            1,
            crate::elements::UiElement {
                clipped: true,
                text: Some("本文".into()),
                ..tree_el("下のボタン")
            },
        )];
        let d = MockDesktop(w);
        let read = d
            .ui_elements(1, &ElementQuery::for_text(None, None))
            .unwrap();
        assert_eq!(read.elements.len(), 1, "{read:?}");
        assert!(!read.elements[0].clipped, "text の読み: {read:?}");

        let trace = ElementQuery {
            names_only: true,
            limit: 20,
            ..Default::default()
        };
        let read = d.ui_elements(1, &trace).unwrap();
        assert_eq!(read.elements.len(), 1, "{read:?}");
        assert!(!read.elements[0].clipped, "trace の読み: {read:?}");

        let states = ElementQuery {
            limit: 20,
            ..Default::default()
        };
        let read = d.ui_elements(1, &states).unwrap();
        assert_eq!(read.elements.len(), 1, "{read:?}");
        assert!(read.elements[0].clipped, "状態を読む問い合わせ: {read:?}");
    }

    fn tree_el(name: &str) -> crate::elements::UiElement {
        crate::elements::UiElement {
            name: name.into(),
            control_type: "button".into(),
            automation_id: String::new(),
            class: String::new(),
            rect: None,
            enabled: true,
            offscreen: false,
            clipped: false,
            focused: false,
            password: false,
            toggle: None,
            selected: None,
            expanded: None,
            text: None,
        }
    }

    /// `ui_tree` はその hwnd の木だけを `walk_tree` でたどり、深さで切る。`tree_unreadable` は skipped に、
    /// `ui_tree_fail` はそのまま Err に、木の無い hwnd は Os の Err になる。呼んだ回数を数える (D-084)
    #[test]
    fn mock_ui_tree_filters_by_hwnd_and_cuts_depth() {
        let w = World::new().shared();
        // 別の窓の木を先に置く (絞らなければ、こちらの根から読んでしまう)
        w.borrow_mut().tree = vec![
            (0x20, 0, tree_el("B")),
            (0x20, 1, tree_el("B1")),
            (0x10, 0, tree_el("A")),
            (0x10, 1, tree_el("A1")),
            (0x10, 2, tree_el("A11")),
            (0x10, 1, tree_el("A2")),
        ];
        let d = MockDesktop(w.clone());
        let t = d.ui_tree(0x10, 1, 100).unwrap();
        let got: Vec<(usize, String)> = t
            .nodes
            .iter()
            .map(|n| (n.depth, n.element.name.clone()))
            .collect();
        assert_eq!(
            got,
            vec![(0, "A".into()), (1, "A1".into()), (1, "A2".into())]
        );
        assert_eq!((t.depth_cut, t.skipped, t.node_cap_hit), (1, 0, false));
        assert_eq!(w.borrow().ui_tree_calls, 1);

        // 0x10 の木の添字 3 (A2) が読めない
        w.borrow_mut().tree_unreadable = vec![3];
        let t = d.ui_tree(0x10, 5, 100).unwrap();
        assert_eq!(t.nodes.len(), 3, "{t:?}");
        assert_eq!(t.skipped, 1);

        assert!(matches!(d.ui_tree(0x30, 5, 100), Err(BackendError::Os(_))));
        let e = BackendError::Os("gone".into());
        w.borrow_mut().ui_tree_fail = Some(e.clone());
        assert_eq!(d.ui_tree(0x10, 5, 100), Err(e));
        assert_eq!(w.borrow().ui_tree_calls, 4);
    }

    /// `tree_seq` は n 回の読みの後に木を置き換え、`ui_tree_fail_at` はその回だけ失敗する。
    /// 読んだ時刻は失敗した読みも積む (D-228)
    #[test]
    fn mock_ui_tree_seq_and_fail_at() {
        let w = World::new().shared();
        w.borrow_mut().tree = vec![(0x10, 0, tree_el("A"))];
        w.borrow_mut().tree_seq = vec![(2, vec![(0x10, 0, tree_el("B"))])];
        w.borrow_mut().ui_tree_fail_at = Some((1, BackendError::Os("gone".into())));
        let d = MockDesktop(w.clone());
        let root = |t: crate::elements::UiTree| t.nodes[0].element.name.clone();
        assert_eq!(d.ui_tree(0x10, 5, 100).map(root), Ok("A".into()));
        d.pause_ms(30);
        assert_eq!(
            d.ui_tree(0x10, 5, 100),
            Err(BackendError::Os("gone".into()))
        );
        assert_eq!(d.ui_tree(0x10, 5, 100).map(root), Ok("B".into()));
        assert_eq!(w.borrow().ui_tree_read_at, [0, 30, 30]);
    }

    /// `tree_timed_out` の要素の時間切れは、`ui_tree` で `BackendError::TimedOut` に写る (D-110)
    #[test]
    fn mock_ui_tree_maps_timeout_to_timed_out() {
        let w = World::new().shared();
        w.borrow_mut().tree = vec![
            (0x10, 0, tree_el("A")),
            (0x10, 1, tree_el("A1")),
            (0x10, 1, tree_el("A2")),
        ];
        let d = MockDesktop(w.clone());
        assert!(d.ui_tree(0x10, 5, 100).is_ok());
        w.borrow_mut().tree_timed_out = vec![1];
        assert!(
            matches!(d.ui_tree(0x10, 5, 100), Err(BackendError::TimedOut(_))),
            "時間切れが TimedOut に写らない"
        );
        // 根の時間切れも同じ
        w.borrow_mut().tree_timed_out = vec![0];
        assert!(matches!(
            d.ui_tree(0x10, 5, 100),
            Err(BackendError::TimedOut(_))
        ));
    }

    use std::time::{Duration, SystemTime};

    /// 同じ名前で同時に呼んでも、別の場所になる (D-257)。1 回ごとにスレッドをそろえてから呼ぶ (そろえないと、
    /// フォルダを作る時間で呼び出しがばらけ、時刻だけの名前でも重ならない)
    #[test]
    fn unique_temp_dir_is_unique_across_threads() {
        const THREADS: usize = 8;
        const ROUNDS: usize = 20;
        let gate = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                let gate = gate.clone();
                std::thread::spawn(move || {
                    let one = |_| {
                        gate.wait();
                        unique_temp_dir("unique-dir")
                    };
                    (0..ROUNDS).map(one).collect::<Vec<_>>()
                })
            })
            .collect();
        let dirs: std::collections::HashSet<PathBuf> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(dirs.len(), THREADS * ROUNDS);
        // 1 回の実行で溜まる数を増やさない (D-087)。中身は空
        for dir in dirs {
            let _ = std::fs::remove_dir(dir);
        }
    }

    /// root の兄弟 (`<root の名前>-<suffix>`) のパス。この実行のフォルダの直下に置き、フォルダごと本番の掃除で消える
    fn sibling(root: &std::path::Path, suffix: &str) -> PathBuf {
        let name = root.file_name().unwrap().to_string_lossy();
        root.parent().unwrap().join(format!("{name}-{suffix}"))
    }

    /// 掃除の場所を作る: root の下にフォルダ 2 つ (中にファイル 1 つずつ) とファイル 1 つ、root の兄弟に目印のファイル
    fn sweep_fixture(name: &str) -> (PathBuf, PathBuf) {
        let root = unique_temp_dir(name);
        for d in ["a", "b"] {
            std::fs::create_dir(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("f.txt"), "x").unwrap();
        }
        std::fs::write(root.join("c.txt"), "x").unwrap();
        let marker = sibling(&root, "sibling.txt");
        std::fs::write(&marker, "x").unwrap();
        (root, marker)
    }

    fn entry_count(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    /// 境より古い項目 (フォルダもファイルも) を消し、root 自体と root の兄弟は残す (D-087)
    #[test]
    fn sweep_stale_entries_removes_old_dirs_and_files_only_under_dir() {
        let (root, marker) = sweep_fixture("sweep-removes");
        let cutoff = SystemTime::now() + Duration::from_secs(3600);
        assert_eq!(
            sweep_stale_entries(&root, cutoff, Duration::from_secs(10)),
            3
        );
        assert_eq!(entry_count(&root), 0, "root の直下が空");
        assert!(root.is_dir(), "root 自体は残る");
        assert!(marker.is_file(), "root の兄弟は残る");
    }

    /// 境より新しい項目は消さない
    #[test]
    fn sweep_stale_entries_keeps_entries_newer_than_cutoff() {
        let (root, _) = sweep_fixture("sweep-keeps");
        let cutoff = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(
            sweep_stale_entries(&root, cutoff, Duration::from_secs(10)),
            0
        );
        assert_eq!(entry_count(&root), 3);
    }

    /// 予算が 0 なら、全部が古くても 1 つも消さずに止まる
    #[test]
    fn sweep_stale_entries_stops_at_zero_budget() {
        let (root, _) = sweep_fixture("sweep-budget");
        let cutoff = SystemTime::now() + Duration::from_secs(3600);
        assert_eq!(sweep_stale_entries(&root, cutoff, Duration::ZERO), 0);
        assert_eq!(entry_count(&root), 3);
    }

    /// 無い場所は 0
    #[test]
    fn sweep_stale_entries_returns_zero_for_missing_dir() {
        let root = unique_temp_dir("sweep-missing");
        let cutoff = SystemTime::now() + Duration::from_secs(3600);
        assert_eq!(
            sweep_stale_entries(&root.join("none"), cutoff, Duration::from_secs(10)),
            0
        );
    }

    /// 直下のジャンクションは数えず消さず、先の中身も残す (std の `symlink_metadata` はジャンクションを
    /// リンクと見る)
    #[test]
    fn sweep_stale_entries_skips_junction_and_keeps_its_target() {
        let root = unique_temp_dir("sweep-junction");
        let target = sibling(&root, "target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "x").unwrap();
        let link = root.join("link");
        let status = std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&target)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("cmd を起動できない");
        assert!(status.success(), "ジャンクションを作れない: {status}");
        std::fs::create_dir(root.join("old")).unwrap();

        let cutoff = SystemTime::now() + Duration::from_secs(3600);
        assert_eq!(
            sweep_stale_entries(&root, cutoff, Duration::from_secs(10)),
            1,
            "ジャンクションは数えない"
        );
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "ジャンクションそのものが残る"
        );
        assert!(!root.join("old").exists(), "古いフォルダは消える");
        assert!(target.join("keep.txt").is_file(), "先の中身が残る");
    }

    const HOUR: Duration = Duration::from_secs(3600);
    const ENOUGH: Duration = Duration::from_secs(10);

    /// 偽の実行のフォルダ `dir/run-1` を作る: 中の項目 2 つ (`a/f.txt` と `b.txt`) と、閉じてある錠 (= 終わった実行)
    fn ended_run(dir: &std::path::Path) -> PathBuf {
        let run = dir.join("run-1");
        std::fs::create_dir_all(run.join("a")).unwrap();
        std::fs::write(run.join("a").join("f.txt"), "x").unwrap();
        std::fs::write(run.join("b.txt"), "x").unwrap();
        std::fs::write(run.join(ALIVE_LOCK), "").unwrap();
        run
    }

    /// あるファイルを共有なしで開いたまま持つ (その間は、ほかから開けず、消せない)
    fn hold(path: &std::path::Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    }

    /// 終わった実行は、境より新しくても消す (D-258)
    #[test]
    fn sweep_run_removes_ended_run_newer_than_cutoff() {
        let dir = unique_temp_dir("sweep-run-ended");
        let run = ended_run(&dir);
        assert_eq!(run_state(&run), RunState::Ended);
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() - HOUR, ENOUGH),
            1
        );
        assert!(!run.exists());
    }

    /// 失敗の印がある実行は、境より古くなるまで残す (D-258)
    #[test]
    fn sweep_run_keeps_run_with_failure_mark_until_cutoff() {
        let dir = unique_temp_dir("sweep-run-mark");
        let run = ended_run(&dir);
        std::fs::write(run.join(PANICKED_MARK), "").unwrap();
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() - HOUR, ENOUGH),
            0
        );
        assert_eq!(entry_count(&run), 4, "中身も印も錠も残る");
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() + HOUR, ENOUGH),
            1
        );
        assert!(!run.exists());
    }

    /// 生きている実行は、境より古くても中身ごと残す。持ち主が錠を閉じたら消す (D-258)
    #[test]
    fn sweep_run_keeps_alive_run_even_when_old() {
        let dir = unique_temp_dir("sweep-run-alive");
        let run = ended_run(&dir);
        let lock = hold(&run.join(ALIVE_LOCK));
        assert_eq!(run_state(&run), RunState::Alive);
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() + HOUR, ENOUGH),
            0
        );
        assert!(run.join("a").join("f.txt").is_file() && run.join("b.txt").is_file());
        drop(lock);
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() + HOUR, ENOUGH),
            1
        );
        assert!(!run.exists());
    }

    /// 錠が無い実行のフォルダは、ほかの項目と同じく境で決める (作りかけを消さない。D-258)
    #[test]
    fn sweep_run_without_lock_follows_cutoff() {
        let dir = unique_temp_dir("sweep-run-no-lock");
        let run = ended_run(&dir);
        std::fs::remove_file(run.join(ALIVE_LOCK)).unwrap();
        assert_eq!(run_state(&run), RunState::NoLock);
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() - HOUR, ENOUGH),
            0
        );
        assert_eq!(entry_count(&run), 2);
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() + HOUR, ENOUGH),
            1
        );
        assert!(!run.exists());
    }

    /// 終わった実行の中のジャンクションは、リンクだけを消して先の中身を残す
    #[test]
    fn sweep_run_removes_inner_junction_and_keeps_its_target() {
        let dir = unique_temp_dir("sweep-run-junction");
        let run = ended_run(&dir);
        let target = dir.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "x").unwrap();
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(run.join("link"))
            .arg(&target)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("cmd を起動できない");
        assert!(status.success(), "ジャンクションを作れない: {status}");
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() - HOUR, ENOUGH),
            1
        );
        assert!(!run.exists(), "リンクごと実行のフォルダが消える");
        assert!(target.join("keep.txt").is_file(), "先の中身が残る");
    }

    /// 予算が尽きたら錠とフォルダを残し、次の呼び出しが続きを消す (D-258)
    #[test]
    fn remove_run_resumes_after_budget_runs_out() {
        let dir = unique_temp_dir("remove-run-budget");
        let run = ended_run(&dir);
        assert!(!remove_run(&run, std::time::Instant::now(), Duration::ZERO));
        assert_eq!(entry_count(&run), 3, "中身も錠も残る");
        assert_eq!(run_state(&run), RunState::Ended);
        assert!(remove_run(&run, std::time::Instant::now(), ENOUGH));
        assert!(!run.exists());
    }

    /// 消せない項目があっても残りは消し、錠とフォルダを残す (D-258)
    #[test]
    fn remove_run_keeps_lock_when_an_item_cannot_be_removed() {
        let dir = unique_temp_dir("remove-run-held-item");
        let run = ended_run(&dir);
        // 一覧で `a` の後に来る `b.txt` も消えること (途中で止めない) を見る
        let held = hold(&run.join("a").join("f.txt"));
        assert!(!remove_run(&run, std::time::Instant::now(), ENOUGH));
        assert!(!run.join("b.txt").exists(), "ほかの項目は消える");
        assert!(run.join("a").join("f.txt").exists());
        assert_eq!(run_state(&run), RunState::Ended, "錠が残る");
        drop(held);
        assert!(remove_run(&run, std::time::Instant::now(), ENOUGH));
        assert!(!run.exists());
    }

    /// 失敗の印を消せなければ、何も消さない (D-258)
    #[test]
    fn remove_run_removes_nothing_when_failure_mark_is_held() {
        let dir = unique_temp_dir("remove-run-held-mark");
        let run = ended_run(&dir);
        std::fs::write(run.join(PANICKED_MARK), "").unwrap();
        let held = hold(&run.join(PANICKED_MARK));
        assert!(!remove_run(&run, std::time::Instant::now(), ENOUGH));
        assert_eq!(entry_count(&run), 4, "中身も印も錠も残る");
        assert!(run.join("a").join("f.txt").is_file());
        drop(held);
        assert!(remove_run(&run, std::time::Instant::now(), ENOUGH));
        assert!(!run.exists());
    }

    /// 印のある古い実行を消す途中で止まっても、続きは次の掃除が時刻によらず消す
    /// (中を消すとフォルダの更新時刻が今に進むので、印が残ると、さらに 24 時間残る。D-258)
    #[test]
    fn sweep_run_finishes_partly_removed_run_with_failure_mark() {
        let dir = unique_temp_dir("sweep-run-mark-resume");
        let run = ended_run(&dir);
        std::fs::write(run.join(PANICKED_MARK), "").unwrap();
        let held = hold(&run.join("b.txt"));
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() + HOUR, ENOUGH),
            0
        );
        assert!(run.join("b.txt").exists());
        drop(held);
        assert_eq!(
            sweep_stale_entries(&dir, SystemTime::now() - HOUR, ENOUGH),
            1
        );
        assert!(!run.exists());
    }

    /// 場所は、この実行のフォルダの直下に作り、錠を開いたまま持つ (D-258)
    #[test]
    fn unique_temp_dir_is_under_run_dir_held_alive() {
        let dir = unique_temp_dir("under-run");
        assert!(dir.is_dir());
        let run = dir.parent().unwrap();
        assert_eq!(run.parent(), Some(test_tmp_root().as_path()));
        let name = run.file_name().unwrap().to_str().unwrap();
        let prefix = format!("{RUN_PREFIX}{}-", std::process::id());
        assert!(name.starts_with(&prefix), "{name}");
        assert!(run.join(ALIVE_LOCK).exists());
        assert_eq!(run_state(run), RunState::Alive);
    }

    const PROBE_ENV: &str = "AI_CU_TEST_TEMP_DIR_PROBE";
    const PROBE_MESSAGE: &str = "probe の失敗";

    /// `failure_mark_is_left_only_by_thread_using_temp_dir` が子プロセスで起こす本体。環境変数が無ければ何もしない
    /// (同じプロセスで panic させると、本物の実行に印が付いて毎回 1 日残る)
    #[test]
    fn temp_dir_child_probe() {
        let Ok(mode) = std::env::var(PROBE_ENV) else {
            return;
        };
        println!("PROBE {}", unique_temp_dir("probe").display());
        match mode.as_str() {
            "ok" => {}
            "panic" => panic!("{PROBE_MESSAGE}"),
            "other-thread" => {
                let joined = std::thread::spawn(|| panic!("{PROBE_MESSAGE}")).join();
                assert!(joined.is_err());
            }
            other => panic!("知らない {PROBE_ENV}: {other}"),
        }
    }

    /// 失敗の印は、一時の場所を使ったスレッドが panic したときだけ付き、前の hook も呼ばれる。終わった子の錠は
    /// 閉じている (D-258)。3 回を 1 本の中で順に起こす (並べると、ある子の掃除が別の回の確認と重なる)
    #[test]
    fn failure_mark_is_left_only_by_thread_using_temp_dir() {
        for (mode, fails) in [("panic", true), ("ok", false), ("other-thread", false)] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "testing::tests::temp_dir_child_probe"])
                .args(["--nocapture", "--test-threads=1"])
                .env(PROBE_ENV, mode)
                .stdin(std::process::Stdio::null())
                .output()
                .expect("子プロセスを起動できない");
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            // libtest が `test <名前> ... ` を改行なしで先に出すので、行の頭とは限らない
            let dir = stdout
                .split_once("PROBE ")
                .and_then(|(_, rest)| rest.lines().next())
                .map(PathBuf::from)
                .unwrap_or_else(|| panic!("{mode}: 場所が出ていない: {stdout}{stderr}"));
            let run = dir.parent().unwrap();

            assert_eq!(out.status.success(), !fails, "{mode}: {stdout}{stderr}");
            assert_eq!(run.join(PANICKED_MARK).exists(), fails, "{mode}: 失敗の印");
            let state = run_state(run);
            if fails {
                assert!(
                    stderr.contains(PROBE_MESSAGE),
                    "前の hook が呼ばれない: {stderr}"
                );
                assert_eq!(state, RunState::Ended, "{mode}");
            } else {
                // 印の無い終わった実行は、ほかの実行の掃除が先に消しうる (消えた後と途中は NoLock に見える)
                assert_ne!(state, RunState::Alive, "{mode}");
            }
            // 失敗の印つきの場所を、走らせるたびに残さない
            let _ = remove_run(run, std::time::Instant::now(), ENOUGH);
        }
    }

    /// `run-` を先に、それぞれの中の順は保つ (D-258)
    #[test]
    fn sweep_order_puts_runs_first_and_keeps_inner_order() {
        let names = ["a-old", "run-2", "mcp-x", "run-1"];
        let sorted: Vec<_> = sweep_order(names.map(|n| (n.into(), ())).into())
            .into_iter()
            .map(|(name, ())| name)
            .collect();
        assert_eq!(sorted, ["run-2", "run-1", "a-old", "mcp-x"]);
    }

    /// 最小化で top window の `rect` は None (実機の `describe` と同じ)、geometry は最大化を解いて覚え、
    /// `ShowNoActivate` で `rect` と最大化を戻す (D-182)
    #[test]
    fn mock_show_window_minimize_hides_rect_and_restore_brings_it_back() {
        let hwnd = 0x1000;
        let rect = Rect::new(100, 50, 800, 600);
        let w = World::new().shared();
        {
            let mut m = w.borrow_mut();
            m.top.push(TopWindow {
                info: window("notepad.exe", "Notepad"),
                rect: Some(rect),
                minimized: false,
            });
            m.geometry.insert(
                hwnd,
                WindowGeometry {
                    outer: rect,
                    frame: rect,
                    client: rect,
                    maximized: true,
                    dpi: None,
                    minimized: false,
                    hung: false,
                },
            );
        }
        let d = MockDesktop(w.clone());
        assert_eq!(d.show_window(hwnd, ShowCmd::MinimizeNoActivate), Ok(true));
        {
            let m = w.borrow();
            assert_eq!((m.top[0].minimized, m.top[0].rect), (true, None));
            let g = &m.geometry[&hwnd];
            assert_eq!((g.minimized, g.maximized), (true, false));
        }
        assert_eq!(d.show_window(hwnd, ShowCmd::ShowNoActivate), Ok(true));
        let m = w.borrow();
        assert_eq!((m.top[0].minimized, m.top[0].rect), (false, Some(rect)));
        let g = &m.geometry[&hwnd];
        assert_eq!((g.minimized, g.maximized), (false, true));
        assert!(m.minimized_rects.is_empty() && m.was_maximized.is_empty());
        assert_eq!(
            m.show_calls,
            vec![
                (hwnd, ShowCmd::MinimizeNoActivate),
                (hwnd, ShowCmd::ShowNoActivate)
            ]
        );
    }
}
