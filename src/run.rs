//! 操作列の実行器。検証、停止要因の確認、フォアグラウンドガード、送信、押下の後始末を担う。
//! 装置には `InputSink` と `Desktop` の trait 越しにだけ触れる (テストはモック)。

use serde::Serialize;

use crate::config::normalize_process;
use crate::device::{
    BackendError, ClipboardSet, Clock, CoverTraits, Desktop, ExitState, ExitWatch, HelperOutcome,
    Image, Indicator, InputDesktop, InputEvent, InputLock, InputSink, ShowCmd, StackWindow,
    TopWindow, WindowInfo, WindowPresence,
};
use crate::elements::{
    ElementQuery, Elements, FocusedElement, UiElement, WAIT_MATCHES_CAP, element_json, first_text,
    normalize_newlines, parse_control_type, short_name, textless_note,
};
use crate::end_session::{EndResult, Reply, SessionEnding, SessionProgress, Told};
use crate::error::{AppError, ErrorKind, reason};
use crate::estop::{StopReason, StopSet};
use crate::geometry::{Point, Rect, bounding, offset_length, visible_parts};
use crate::hint::{Hint, Surface, hint};
use crate::plan::{
    CLIPBOARD_OPEN_MS, CLOSE_AFTER_OWN_INPUT_MS, CLOSE_SETTLE_MS, END_SESSION_GRACE_MS,
    FOCUS_SETTLE_MS, OCCLUDED_GRACE_MS, RESIZE_SETTLE_MS, SHOW_SETTLE_MS, Step, Target, Until,
    WAIT_FOR_POLL_MS, WAIT_SCREEN_POLL_MS,
};
use crate::policy::Policy;
use crate::response_watch::WatchOutcome;
use crate::script::{
    Action, ActionKind, Button, ElementFilter, InputTarget, MAX_SINGLE_WAIT_MS, RESIZE_MAX,
    ResizeArea, Script, Settle, WatchResponding, WindowTarget,
};
use crate::validate::{validate, wait_cap_ms};

/// フォアグラウンドガードの次の手 (マウス): 何も送っていない
pub const MOUSE_GUARD_HINT: &str = "何も送っていない。クリックする点の下に、許可されていないウィンドウ (タスクバーや別のアプリ) がある。先に focus で対象を前面にし (一手ずつなら `ai-cu focus`、操作列なら先頭に focus)、`ai-cu windows` の rect の中の点を使う。focus が 11 なら、人間に前面に出してもらう";
/// フォアグラウンドガードの次の手 (キー): 何も送っていない
pub const KEYBOARD_GUARD_HINT: &str = "何も送っていない。キーと文字は前面のウィンドウに届くが、前面が許可されたウィンドウではない。先に focus で対象を前面にしてから送る (一手ずつなら `ai-cu focus`、操作列なら先頭に focus)。focus が 11 なら、人間に前面に出してもらう";
/// 管理者権限のウィンドウ
pub const ELEVATED_HINT: &str = "何も送っていない。管理者権限のウィンドウ (またはそう判定できないウィンドウ) には送れない。人間に操作してもらう";
/// ai-cu 自身を動かしている端末のウィンドウ (TUI からの実行で除外する。D-045)
pub const SELF_WINDOW_HINT: &str = "何も送っていない。届く先が ai-cu を動かしている端末のウィンドウなので送らない。カウントダウンの間に対象のウィンドウを前面にするか、操作列の先頭に対象への focus を入れる";
/// focus: 対象が見つからない (D-050)
pub const FOCUS_NOT_FOUND_HINT: &str = "何も送っていない。その実行ファイル名 (と題名) の見えているウィンドウが無い。`ai-cu windows` で名前と題名を確かめる。起動した直後なら数秒待って `windows` を見直す";
/// focus: 対象が最小化されている (focus は復元しない。次の手は restore してから focus。D-182)
pub const FOCUS_MINIMIZED_HINT: &str = "何も送っていない。対象は最小化されている。focus は復元しない (人が別のアプリを使っていても前面を奪えてしまうため)。restore で前面を変えずに戻してから focus し直す。restore が front_elsewhere で断られたら、人間に戻してもらい、windows で確かめてから focus し直す";
/// focus: Windows が前面の切り替えを断った
pub const FOCUS_REFUSED_HINT: &str = "何も送っていない。Windows が前面の切り替えを断った (人が別のアプリを使っている)。繰り返さず、人間に対象を前面に出してもらう。タスクバーや Alt+Tab、他のツールで前面にしようとしない";
/// focus: 対象が許可されていない
pub const FOCUS_DENIED_HINT: &str = "何も送っていない。前面にしようとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// focus: 人が操作中
pub const FOCUS_USER_ACTIVE_HINT: &str = "何も送っていない。人がマウスやキーボードを使っている最中なので、対象を前面にしなかった (ai-cu 自身の run の直後も含む)。数秒待って 1 回だけ再試行し、だめなら人間に確かめる";
/// close: 対象が見つからない、WM_CLOSE を置けなかった (D-062)
pub const CLOSE_NOT_FOUND_HINT: &str = "何も閉じていない。その実行ファイル名と題名の見えているウィンドウが無い (もう閉じている場合を含む)。`ai-cu windows` で名前と題名を確かめる";
/// close: 対象が許可されていない (D-062)
pub const CLOSE_DENIED_HINT: &str = "何も閉じていない。閉じようとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// close: 対象がモーダルのダイアログを開いていて無効 (D-062)
pub const CLOSE_DISABLED_HINT: &str = "何も閉じていない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、閉じるボタンが押せない状態なので閉じなかった。`ai-cu windows` と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// close: 対象が前面で、人が操作中 (D-062。同じ操作列の自分の入力の後は断らない。D-172)
pub const CLOSE_USER_ACTIVE_HINT: &str = "何も閉じていない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので閉じなかった。同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない (別の呼び出しの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず close だけを別の呼び出しで再試行する。直前の呼び出しから capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は数秒待って 1 回だけにし、だめなら人間に確かめる";
/// OS のダイアログのウィンドウクラス。`close` で残った相手がダイアログかを、この完全一致で見る (D-232)
const DIALOG_CLASS: &str = "#32770";
/// close: ダイアログが残ったときの `closed[].note` (理由と次の手。D-232)
pub(crate) const CLOSE_DIALOG_NOTE: &str = "対象はダイアログで、WM_CLOSE を置いても残った。キャンセルに当たるボタンの無いダイアログ (はい/いいえ だけ、OK だけの TaskDialog など) は close では閉じない。close を繰り返さず、find でボタンと文を読み、focus で前面にしてから click で押す。どのボタンを押すか分からなければ人間に聞く";
/// close: 残った窓がメッセージに応答しないときの `closed[].note`。`CLOSE_DIALOG_NOTE` より先に見る (D-234)
pub(crate) const CLOSE_NOT_RESPONDING_NOTE: &str = "対象は WM_CLOSE を置いた後も残り、メッセージに応答していない。アプリがまだ WM_CLOSE を処理している途中 (保存など) か、固まっている。閉じるのを断ったとも、アプリの不具合とも決めず、close を繰り返さずに、数秒おいて windows で見直す";
/// end_session: 知らせの処理は終わったのにプロセスが残ったときの `end_session[].note` (D-252)
pub(crate) const END_SESSION_LEFT_NOTE: &str = "知らせの処理は終わったが、プロセスは動いている。本当のサインアウトでは、ここで OS がプロセスを終わらせうる (裏で保存を続けていれば失われる)";
/// end_session: 知らせの処理が終わったと確かめられないままプロセスが残ったときの `end_session[].note` (D-252)
pub(crate) const END_SESSION_BUSY_NOTE: &str = "知らせの処理が終わったと確かめられない。保存の途中かもしれないので、数秒おいて windows で見直す";
/// ai-cu を起動した側 (エージェント、シェル、端末。親プロセスの連鎖) のウィンドウ (D-055)
pub const HOST_WINDOW_HINT: &str = "何も送っていない。届く先が ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウなので、設定にかかわらず送らない。先に focus で対象のアプリを前面にしてから送る";
/// 撮影と要素の読み取りの対象が、ai-cu を起動した側のウィンドウ (D-055)
pub const HOST_CAPTURE_HINT: &str = "何もしていない。対象が ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウなので、設定にかかわらず撮らず、読まない。別のアプリを対象にする";
/// screenshot の window: 対象が他のウィンドウに隠れている (D-053 の追記)
pub const CAPTURE_OCCLUDED_HINT: &str = "何も撮っていない。対象のウィンドウの一部が別のウィンドウに隠れていて、矩形で撮るとそのウィンドウの中身が写り込む。先に focus で対象を前面にしてから撮る (一手ずつなら `ai-cu focus PROCESS --shot PATH --window PROCESS`)";
/// 撮る矩形に、設定で拒否されたウィンドウが見えている (D-077)
pub const CAPTURE_SENSITIVE_HINT: &str = "何も撮っていない。撮る矩形に、設定で拒否されたウィンドウ (error.detail の window。見えている部分は visible) が見えている。`--region` (と全画面) なら、そのウィンドウにかからないよう `--region` を狭めるか、`--window PROCESS` で対象のウィンドウだけを撮る。`--window` で撮っていて対象の手前に重なっているなら、先に focus で対象を前面にしてから撮る (一手ずつなら `ai-cu focus PROCESS --shot PATH --window PROCESS`。focus は 1 回だけ)。そのウィンドウを閉じる・動かすのは人間に頼む。設定を緩めるよう頼まない";
/// 画面の待ち (`wait_stable` / `wait_change`) の時間切れ (15。D-081)。CLI と MCP で同じ文 (コマンド名を含めない)。
/// 15 の既定の文 (`wait_for` 向け。ウィンドウや要素の条件を見直す) とは次の手が違う
pub const SCREEN_WAIT_HINT: &str = "画面が時間内に落ち着かなかった (変わらなかった)。何も送っていない (操作列なら、それより前の操作は済んでいる。executed を見る)。同じ条件で繰り返し待たない。shot で今の画面を見る。動き続ける部分 (動画、スピナー、点滅) があるなら region を狭めるか threshold を上げる。変わるのを待っていたなら、待つ前に既に変わっていなかったか (待ち始めの画像が基準になる) を確かめる";

/// 矩形の中を間引いて見て、対象 (と対象に所有されたウィンドウ) 以外のウィンドウが上にあれば、それを返す (D-053 の追記)。
/// 画面の矩形の撮影は、そこに見えているものを撮る (ウィンドウ自身の中身ではない) ので、隠れている部分には
/// 別のアプリ (deny の端末など) の中身が写り込む。`sample` は間引く矩形で、その中を `STEP` ごとと両端の点で見る
/// (角の丸み (Windows 11) を避けて内側に縮めるのは呼び手。`occlusion_sample`。D-178)。
/// 見つけた点も返す (隠れの 7 の `error.detail.point`。D-135)。
/// 対象と同じアプリが対象の窓と同じスレッドで出した付属の窓 (`same_app_popup`。ツールチップ、メニューなど) も
/// 数えず、その点を飛ばして次の点を見る (D-142)
fn occluding_window(
    desktop: &dyn Desktop,
    sample: &Rect,
    target: &WindowInfo,
) -> Result<Option<(WindowInfo, Point)>, BackendError> {
    const STEP: usize = 64;
    if sample.is_empty() {
        return Ok(None);
    }
    let (x0, y0) = (i64::from(sample.x), i64::from(sample.y));
    let x1 = i64::from(sample.x) + i64::from(sample.w) - 1;
    let y1 = i64::from(sample.y) + i64::from(sample.h) - 1;
    let axis = |a: i64, b: i64| -> Vec<i64> {
        let mut v: Vec<i64> = (a..=b).step_by(STEP).collect();
        if v.last() != Some(&b) {
            v.push(b);
        }
        v
    };
    for y in axis(y0, y1) {
        for x in axis(x0, x1) {
            let p = Point::new(x as i32, y as i32);
            if let Some(w) = desktop.window_at(p)?
                && !same_or_owned(desktop, w.hwnd, target.hwnd)
                && !same_app_popup(desktop, &w, target)
            {
                return Ok(Some((w, p)));
            }
        }
    }
    Ok(None)
}

/// 窓の角の丸み (Windows 11) の外は後ろの窓が見えるので、隠れの間引きは窓の矩形をこの幅だけ内側に縮めて見る (D-053 の追記)
const OCCLUSION_INSET: u32 = 8;

/// 隠れの間引きに使う矩形 (D-178)。`rect` は画面で切り詰めた窓の矩形、`region` は窓の中の撮る範囲。
/// region が無ければ、窓の矩形を `OCCLUSION_INSET` だけ内側に縮めたもの (空なら None で、見ない)。
/// region があれば、region とその縮めた矩形の重なり。重なりが空 (region が縁の帯の中だけ) なら region 自身
/// (小さい region でも最低 1 点は見る。帯の中は後ろが見えて断る向きに倒れる)
fn occlusion_sample(rect: &Rect, region: Option<&Rect>) -> Option<Rect> {
    let inset = 2 * OCCLUSION_INSET;
    let inner = (rect.w > inset && rect.h > inset).then(|| {
        Rect::new(
            rect.x.saturating_add(OCCLUSION_INSET as i32),
            rect.y.saturating_add(OCCLUSION_INSET as i32),
            rect.w - inset,
            rect.h - inset,
        )
    });
    match region {
        None => inner,
        Some(r) => Some(inner.and_then(|i| i.intersection(r)).unwrap_or(*r)),
    }
}

/// 点の下の窓 `w` が、対象 `target` と同じ pid で、対象の窓と同じスレッドが作った、題名が無いかツールウィンドウの
/// 透けない窓か (D-142)。同じ UI スレッドが作った付属の表示 (ツールチップ、メニュー) は対象のアプリ自身の中身なので、
/// 撮影の隠れに数えない。同じプロセスの別スレッドの窓 (explorer のタスクバーのサムネイルなど)、題名がありツール
/// ウィンドウでない主窓、透ける窓 (下の別の窓が写りうる) は数える。スレッドか性質が読めなければ数える (断る向き)。
/// 設定 (deny) は見ない: deny の窓は、この後に必ず通る機密の判定 (D-077) が断る
fn same_app_popup(desktop: &dyn Desktop, w: &WindowInfo, target: &WindowInfo) -> bool {
    w.pid == target.pid && same_thread_popup(desktop, w.hwnd, target.hwnd)
}

/// 窓 `w_hwnd` が、窓 `target_hwnd` と同じスレッドが作った、題名が無いかツールウィンドウの透けない窓 (メニュー、
/// ツールチップ) か。スレッドか性質が読めなければ偽 (断る向き)。撮影の隠れ (`same_app_popup`。D-142) と
/// 入力の届く先 (`target_admits`。D-226) が共有する
fn same_thread_popup(desktop: &dyn Desktop, w_hwnd: usize, target_hwnd: usize) -> bool {
    let same_thread = match (
        desktop.window_thread(w_hwnd),
        desktop.window_thread(target_hwnd),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    same_thread
        && matches!(
            desktop.cover_traits(w_hwnd),
            Some(CoverTraits {
                plain_top: false,
                see_through: false
            })
        )
}

/// 窓 `w_hwnd` が、窓 `target_hwnd` 自身か、所有の根がその窓 (ダイアログなど) か。撮影の隠れ (D-053 の追記) と
/// 入力の届く先 (D-226) が共有する
fn same_or_owned(desktop: &dyn Desktop, w_hwnd: usize, target_hwnd: usize) -> bool {
    w_hwnd == target_hwnd || desktop.owner_root(w_hwnd) == target_hwnd
}

/// 入力の届く先の窓 `w` が、操作列の `target` に合うか (D-226)。実行ファイル名が合い (読めない窓 (空) は合わない)、
/// hwnd の指定があれば、その窓か、その窓に属する窓 (所有の根がその窓、または同じスレッドのメニューの類) であること
fn target_admits(desktop: &dyn Desktop, t: &InputTarget, w: &WindowInfo) -> bool {
    normalize_process(&w.process) == normalize_process(&t.process)
        && t.hwnd.is_none_or(|h| {
            usize::try_from(h).is_ok_and(|h| {
                same_or_owned(desktop, w.hwnd, h) || same_thread_popup(desktop, w.hwnd, h)
            })
        })
}

/// 待ちの途中で停止要因を確かめる間隔
pub const STOP_POLL_MS: u64 = 50;

/// 前面の窓を最小化した後、OS が次の窓を前面にするのを読み直して待つ上限 (D-230)。最小化に届くのを待った分と
/// 合わせて `SHOW_SETTLE_MS` までなので、時間の予算は増えない
const FRONT_MOVE_WAIT_MS: u64 = 500;

/// 人のマウスの動きを見たときの扱い (`Executor::check_user_mouse`。D-184)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MouseMove {
    /// 止める (6)。停止の確認 (`check_stop`)。待ちだけの実行 (`wait_only`) は、ai-cu の枠が見えているときだけ (D-233)
    Stop,
    /// 止めずに基準を読んだ点に置き直し、動いたことを返す。予告の間
    Rebase,
}

/// 枠を見せる期限の余裕 (D-093)。期限は 予告の間を諦める時刻 (`wait_ms` + 延び。延び = 寄せた後の
/// `indicator.lead_max_ms` − `indicator.lead_ms`。D-184) + `limits.max_duration_ms` + 残す時間 + これ
pub const OVERLAY_DEADLINE_MARGIN_MS: u64 = 2000;

/// 入力の錠 (別の ai-cu との排他) を待つ上限 (ミリ秒。D-113)。これを過ぎても取れなければ、何も送らずに 16 (`input_busy`)。
/// MCP の呼び出しがクライアントの制限時間に収まるよう固定にし、設定のキーは足さない
pub const INPUT_LOCK_WAIT_MS: u64 = 30_000;

/// 前面の待ちを打ち直す合計の長さの上限 (ミリ秒。24 時間。D-248)。桁の打ち間違いで何日も残るプロセスを作らない
pub const MAX_RETRY_FOR_MS: u64 = 86_400_000;

/// 撮影した画像の保存先。テストではメモリに溜める。
pub trait ImageWriter {
    /// 保存して、保存先の表示用のパスを返す
    fn write_png(&mut self, path: &str, image: &Image) -> Result<String, String>;
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShotInfo {
    pub action_index: usize,
    pub path: String,
    /// 原点 (物理ピクセルのスクリーン座標)
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// 画像の縮尺 (D-053。実際に掛けた値)。1 以下なら縮小、2 以上の整数なら最近傍の拡大 (D-170)。
    /// 画像の点 (px, py) は画面の (x + px / scale, y + py / scale)
    pub scale: f64,
    /// `window` で指定して撮ったウィンドウ (D-053)。取り違えに気づけるよう結果に出す
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<ShotWindow>,
    /// screenshot の settle (D-081) で、時間内に落ち着いたか (false なら時間切れの最後のフレーム)。settle が無ければ省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled: Option<bool>,
    /// screenshot の settle (D-081) で待った時間 (ミリ秒)。settle が無ければ省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settle_ms: Option<u64>,
}

/// 撮った (D-053)、または `wait_for` で待った (D-068) ウィンドウ
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShotWindow {
    pub hwnd: usize,
    pub process: String,
    pub title: String,
}

impl ShotWindow {
    fn of(w: &WindowInfo) -> Self {
        ShotWindow {
            hwnd: w.hwnd,
            process: w.process.clone(),
            title: w.title.clone(),
        }
    }
}

/// `wait_for` が満たされた記録 (D-068)。`window` と `element` は無ければキーごと省く (null は出さない)。
/// `window` は満たされたときに見ていたウィンドウ (`absent` でウィンドウ自身が消えたなら無し)、`element` は
/// 要素か文字列の条件が「ある」で満たされたときの要素 (`center` つき。文字列は入れない)。
/// `observe` (D-211) では、`window` は最後の確かめで見たウィンドウ (そのとき無ければ無し) で、`element` は無い
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WaitInfo {
    pub action_index: usize,
    /// 待ち始めてから満たされるまで (ミリ秒)。`observe` では記録した長さ (`timeout_ms` 以上。D-211)
    pub elapsed_ms: u64,
    /// 確かめた回数 (最初の判定を含む)
    pub checks: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<ShotWindow>,
    /// 画面の待ち (D-081) で最後に撮った矩形 (`{x, y, w, h}`)。`wait_for` では省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    /// `wait_change` で満たしたときの基準との差 (変わった点の割合。小数第 4 位で丸める。D-081)。ほかでは省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<serde_json::Value>,
    /// `absent` が最初の判定で満たされたときの注意 (`timeout_ms` 0 は除く。D-070)。最初の確認で既に無かったことと、
    /// 次に確かめる道具 (windows / find / text) を書く。`or_host` が起動した側の前面で満たされたとき (D-199) と、
    /// `observe` で語に合う名前が 1 度も出なかったとき (D-211) にも付く。無ければキーごと省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
    /// `wait_for` の `trace` の記録 (待つ間の名前の移り変わり。D-169)。trace の無い待ちと画面の待ちでは省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace: Option<Vec<TraceEntry>>,
    /// 上限で捨てた古い件の数 (D-169)。捨てていなければ省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_dropped: Option<usize>,
    /// 要素の条件 (text 無し) が「ある」で満たされたときの、条件に合う要素の数 (D-195)。上限は
    /// `WAIT_MATCHES_CAP`。数が確かでない回 (読めずに飛ばした要素があった、数える読みが失敗したか空だった) と、
    /// ほかの条件 (text、absent、窓だけ、foreground) と画面の待ちでは省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<usize>,
    /// 合う要素が `WAIT_MATCHES_CAP` を超えた (`matches` は上限の値。D-195)。真のときだけ出す
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub matches_truncated: bool,
    /// `or_host` の前面の待ちが満たされたときの、前面になった側 (D-199)。`or_host` の無い待ちと画面の待ちでは省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub front: Option<WaitFront>,
}

/// `wait_for` の `or_host` で満たした側 (D-199)。対象の窓 (所有のダイアログを含む) か、ai-cu を起動した側の窓か
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaitFront {
    Target,
    Host,
}

/// `or_host` の待ちが起動した側の前面で満たされたときの `waited[].note` (D-199)。`ok: true` を「対象が前面になった」と
/// 読み違えないように、対象は前面でないことと次の手 (focus は人の操作の直後を断る) を書く
pub(crate) const HOST_FRONT_NOTE: &str = "前面は ai-cu を起動した側の端末で、対象の窓は前面でない。対象を前面にするには focus を使う (人の操作の直後は user_active で断られるので、数秒空ける)";

/// `observe` の待ちで、`trace` の語に合う名前が 1 度も出なかったときの `waited[].note` (D-211)。成功のまま返すので、
/// 語の書き間違いや UI Automation に要素を出さないアプリを「出なかった」と読み違えないように、確かめ方を書く
pub(crate) const OBSERVE_NO_NAMES_NOTE: &str = "trace の語を名前に含む要素は、どの回の読みにも出なかった (窓の題名と同じ名前とタイトルバーは数えない)。find で今の名前を確かめる。UI Automation に要素を出さないアプリでは、画面に見えていても出ない";

/// 前面の窓 `fg` が ai-cu を起動した側 (`host_pids`。D-055) の窓か。pid が 0 (前面が読めない、システムの窓) は数えない。
/// wait_for の `or_host` の判定 (D-199)、focus の補助の起動と断りの分類、restore の前面の条件と `foreground_is_host`、
/// MCP の `status` の `is_host` (前面と履歴) が共有する
pub(crate) fn front_is_host(fg: &WindowInfo, host_pids: &[u32]) -> bool {
    fg.pid != 0 && host_pids.contains(&fg.pid)
}

/// `waited[].matches` と `matches_truncated` を決める (D-195)。`judge_skipped` と `more` は判定の読み (`limit: 1`) の
/// `skipped` と `truncated`、`count` は数える読みの結果 (打っていないか失敗なら None)。
/// 判定の読みが読めずに飛ばした要素を持てば、数を言い切らない (None)。合う要素が単独 (`more` が偽) なら
/// 読み直さずに 1。複数なら数える読みの数で、失敗・空 (満たした直後に消えた)・飛ばした要素ありは None、
/// 上限で切れたら上限の値と打ち切りの印
fn matches_of(judge_skipped: usize, more: bool, count: Option<&Elements>) -> (Option<usize>, bool) {
    if judge_skipped != 0 {
        return (None, false);
    }
    if !more {
        return (Some(1), false);
    }
    match count {
        Some(c) if c.skipped == 0 && !c.elements.is_empty() => {
            if c.truncated {
                (Some(WAIT_MATCHES_CAP), true)
            } else {
                (Some(c.elements.len()), false)
            }
        }
        _ => (None, false),
    }
}

/// `wait_for` の要素だけの条件 (element あり・text 無し・foreground でない) の問い合わせ (D-195)。ほかの条件では
/// None。判定の読み (`limit` 1) と、満たした回の数える読み (`limit` は `WAIT_MATCHES_CAP`) が同じ問い合わせを
/// 使い、「要素だけの条件か」もこの Some / None の 1 か所で決める
fn element_query(spec: &WaitSpec<'_>, limit: usize) -> Option<ElementQuery> {
    let f = spec.element?;
    if spec.text.is_some() || spec.foreground {
        return None;
    }
    Some(ElementQuery {
        name: f.name.clone(),
        name_exact: f.name_exact.clone(),
        control_type: f
            .control_type
            .as_deref()
            .and_then(parse_control_type)
            .map(str::to_string),
        limit,
        automation_id: None,
        focused: false,
        with_text: false,
        name_any: Vec::new(),
        names_only: false,
    })
}

/// `wait_for` の `trace` の 1 回の読みの要素の上限 (D-169)。超えたら件に `truncated: true`
pub const TRACE_READ_LIMIT: usize = 20;
/// 1 つの `wait_for` の `trace` に残す件の上限 (D-169)。超えたら古い方を捨てて `trace_dropped` に数える
pub const MAX_TRACE_ENTRIES: usize = 100;
/// 1 回の run 全体で `trace` に残す件の上限 (D-169。`names: []` の件は文字の予算を使わないので件にも置く)
pub const MAX_TRACE_ENTRIES_PER_RUN: usize = 200;
/// 1 回の run 全体で `trace` に残す名前の文字数 (char) の合計の上限 (D-169)
pub const MAX_TRACE_CHARS: usize = 20000;

/// `wait_for` の `trace` の 1 件 (D-169)。名前の並び (木の順。`elements::short_name` で切ったもの) か、窓の有無か、
/// 読みの打ち切りが前の件と違う回だけ立つ
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TraceEntry {
    /// 待ち始めてからその回の判定まで (ミリ秒)
    pub elapsed_ms: u64,
    pub names: Vec<String>,
    /// 窓が無い・最小化の回 (`names` は空)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub window_missing: bool,
    /// 1 回の読みが `TRACE_READ_LIMIT` で切れた (それより先にも当たる要素がありうる)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl TraceEntry {
    /// 名前の文字数 (char) の合計 (run の予算に数える分)
    fn chars(&self) -> usize {
        self.names.iter().map(|n| n.chars().count()).sum()
    }

    /// 時刻を除いて同じ読みか (変わったときだけ件を足す判定)
    fn same_reading(&self, other: &TraceEntry) -> bool {
        self.names == other.names
            && self.window_missing == other.window_missing
            && self.truncated == other.truncated
    }
}

/// 1 つの `wait_for` の `trace` の記録 (D-169)。件の数が `entry_cap` を超えるか、名前の文字数の合計が `char_cap` を
/// 超える間、古い方から捨てて `dropped` に数える (足したばかりの件も、収まらなければ捨てる)。「前の件と同じか」は
/// 捨てた後も最後に読んだ件 (`last`) と比べる。`read_once` と `named_once` は、足さなかった読みと捨てた件も含む
/// すべての読みから決まる (observe の成否と note が予算に依らないように。D-211)
struct NameTrace {
    /// 窓を読めた (`window_missing` でない) 読みが 1 度でもあったか (D-211。件が捨てられても残る)
    read_once: bool,
    /// 名前が 1 つでもあった読みが 1 度でもあったか (D-211。件が捨てられても残る)
    named_once: bool,
    entries: std::collections::VecDeque<TraceEntry>,
    chars: usize,
    char_cap: usize,
    entry_cap: usize,
    dropped: usize,
    last: Option<TraceEntry>,
}

impl NameTrace {
    fn new(char_cap: usize, entry_cap: usize) -> NameTrace {
        NameTrace {
            read_once: false,
            named_once: false,
            entries: std::collections::VecDeque::new(),
            chars: 0,
            char_cap,
            entry_cap,
            dropped: 0,
            last: None,
        }
    }

    fn push(&mut self, e: TraceEntry) {
        self.read_once |= !e.window_missing;
        self.named_once |= !e.names.is_empty();
        if self.last.as_ref().is_some_and(|l| l.same_reading(&e)) {
            return;
        }
        self.last = Some(e.clone());
        self.chars += e.chars();
        self.entries.push_back(e);
        while self.entries.len() > self.entry_cap || self.chars > self.char_cap {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.chars -= old.chars();
            self.dropped += 1;
        }
    }
}

/// `wait_for` を終えるとき (満たされたか 15) の記録の取り出し (D-169)。残した件の名前の文字数と件の数を run の残りから
/// 引き、件の列 (trace の無い待ちは None) と、捨てた件の数 (0 なら None) を返す
fn finish_trace(
    trace: Option<NameTrace>,
    ctx: &mut Ctx<'_>,
) -> (Option<Vec<TraceEntry>>, Option<usize>) {
    let Some(t) = trace else {
        return (None, None);
    };
    ctx.trace_chars_left = ctx.trace_chars_left.saturating_sub(t.chars);
    ctx.trace_entries_left = ctx.trace_entries_left.saturating_sub(t.entries.len());
    (
        Some(t.entries.into_iter().collect()),
        (t.dropped > 0).then_some(t.dropped),
    )
}

/// フォーカスを動かしうるキー (Tab と Enter) を押す束か。type の `\t` と改行、key の `tab` / `enter` がこれに当たり、
/// 送った後の次のキーの束でパスワード欄の判定をやり直す (D-090)
fn moves_focus(events: &[InputEvent]) -> bool {
    const VK_TAB: u16 = 0x09;
    const VK_RETURN: u16 = 0x0D;
    events.iter().any(|e| {
        matches!(e, InputEvent::Key { vk, down: true, .. } if *vk == VK_TAB || *vk == VK_RETURN)
    })
}

/// 入力 (バッチ) を含むか。押されたままのキーとボタン (keys_held) を掛けるかの判定で、run の最初と、
/// 前面の待ちの後の掛け直し (D-167) が共有する
fn has_input<'a>(mut steps: impl Iterator<Item = &'a Step>) -> bool {
    steps.any(|s| matches!(s, Step::Batch { .. }))
}

/// `absent` が最初の判定で満たされたときの `WaitInfo::note` の文 (D-070)。`unmet` は最初の判定で無かった段
/// (`"window"` / `"foreground"` / `"element"` / それ以外は `"text"`)。UI Automation に要素を出さないアプリ (gpui など) では、
/// 見えている要素も無いと判定されて空振りする (D-070)。コマンドの書き方は CLI と MCP で違うので、道具の名前だけを書く。
/// `textless` は文字列の条件で一致したが値を持たなかった要素の数 (`WaitObservation::textless`)。1 以上なら、
/// 名前の変化は element.name で待つことを書いた専用の文 (text で確かめると 13 になり次の手が外れる。D-154)
fn absent_note(unmet: &str, textless: usize) -> &'static str {
    if textless > 0 {
        return "最初の確認で既に無かった。一致した要素は文字列 (値) を持たないので、text を含まないと数えた。名前の変化を待つなら text を外して待つ字を要素の名前の条件 (操作列と MCP は element.name、CLI は --name) に入れる。find で今の名前を確かめる";
    }
    match unmet {
        "window" => {
            "最初の確認で既に無かった。待つ前から無かったか、実行ファイル名か題名が表示と合っていないか、最小化されている (最小化と、許可の外と ai-cu を起動した側の窓は無いと数える)。windows で対象のウィンドウを確かめる"
        }
        // 窓はあって前面でなかった (D-167)。所有のダイアログが前面なら前面と数えるので、windows の foreground と食い違いうる
        "foreground" => {
            "最初の確認で既に前面でなかった (対象が開いたダイアログが前面でも前面と数える)。windows で対象と今の前面 (foreground) を確かめる"
        }
        "element" => {
            "最初の確認で既に無かった。UI Automation に要素を出さないアプリ (gpui など) では、画面に見えていても無いと判定される。find で条件の要素 (text だけの条件なら文字列を持つ要素) が出るか確かめる"
        }
        _ => {
            "最初の確認で既に無かった。要素の文字列が最初から text を含んでいなかった。text で今の文字列を確かめる"
        }
    }
}

/// 名指しで探さない窓を言う文 (D-139)。`concat!` は定数を受け取れないので、文字列に開くマクロにして 2 つの文で共有する
macro_rules! not_searched {
    () => {
        "許可の外と ai-cu を起動した側の窓は探さない"
    };
}

/// 名指しで見つからないときの message の末尾に足す文 (D-139)。hint は変えず (D-056、D-134)、名指しの範囲は
/// この 1 文で伝える
pub const NAMED_WINDOW_SCOPE_NOTE: &str =
    concat!(not_searched!(), " (windows に出る窓だけを名指しできる)");

/// `end_session` の `NAMED_WINDOW_SCOPE_NOTE`。隠れた窓も名指しできる (D-252)
pub(crate) const END_SESSION_SCOPE_NOTE: &str = concat!(
    not_searched!(),
    " (windows か、include_hidden の hidden_windows に出る窓を名指しできる)"
);

/// 名指し (`find_window`) の候補に入れてよい窓か (D-139)。`windows` の一覧に出る窓と同じ (設定の `check_window`
/// (プロセス、クラス) を通り、ai-cu を起動した側 (`host_pids`。D-055) でない) で、実行器ではさらに TUI の端末
/// (`self_hwnd`。D-045) を除く。通らない窓は無いものとして扱うので、名指しの結果が `windows` に出ない窓の有無と
/// 題名に依らない。`cli::window_allowed` はこれを `self_hwnd` なしで呼ぶ (一覧と名指しの述語を 1 か所に)
pub fn named_window_admitted(
    policy: &Policy,
    w: &WindowInfo,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
) -> bool {
    policy.check_window(w).is_ok() && !host_pids.contains(&w.pid) && self_hwnd != Some(w.hwnd)
}

/// 名指しの hwnd (`windows` の hwnd。D-180) に窓が合うか。指定が無ければ真
pub fn hwnd_matches(want: Option<u64>, w: &WindowInfo) -> bool {
    want.is_none_or(|h| w.hwnd as u64 == h)
}

/// 名指し (`find_window`) の述語 (D-139、D-180): `named_window_admitted` を通り、hwnd の指定があればそれにも合う窓。
/// 通らない窓は無いものとして扱う (hwnd が許可の外の窓を指しても、窓が無いのと同じ)。`windows` の一覧の述語は
/// `named_window_admitted` のまま。`end_session` は、隠れた窓も名指しできるよう `find_window` の代わりに
/// `process_windows` の窓に掛ける (D-252)
pub fn named_target_admitted(
    policy: &Policy,
    w: &WindowInfo,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
    want_hwnd: Option<u64>,
) -> bool {
    named_window_admitted(policy, w, host_pids, self_hwnd) && hwnd_matches(want_hwnd, w)
}

/// 名指しの対象の表示に添える hwnd (D-180)。指定があれば `, hwnd=0x..` (16 進。`target_label` と同じ書き方)、
/// 無ければ空
pub(crate) fn hwnd_shown(hwnd: Option<u64>) -> String {
    hwnd.map(|h| format!(", hwnd={h:#x}")).unwrap_or_default()
}

/// 名指しの前の、名前だけの判定 (D-139)。窓の有無に依らないので何も漏らさない。許可の外の名前は 4 で、
/// 設定のキー (`rule`) と直し方 (`fix`) が付く (操作列の検証 (validate) の `check_process` と同じ扱い)
pub fn check_named_process(policy: &Policy, process: &str) -> Result<(), AppError> {
    policy
        .check_process(process)
        .map_err(|d| d.into_error(ErrorKind::PolicyDenied))
}

/// focus / close / resize / minimize / end_session の結果に出す窓の題名 (D-152)。撮影の許可 (`windows` と同じ) が
/// 無ければ None (JSON の null) にし、許可された窓の題名を読ませない。5 つの結果 (`FocusInfo`、`CloseInfo`、
/// `ResizeInfo`、`ShowInfo`、`EndSessionInfo`) が通る
fn shown_title(policy: &Policy, w: &WindowInfo) -> Option<String> {
    policy.titles_readable().then(|| w.title.clone())
}

/// focus / close / resize / minimize / end_session の失敗の message に書く対象の表示 (D-152)。撮影の許可が無ければ題名を外し、
/// process と hwnd だけにする
fn target_label(policy: &Policy, w: &WindowInfo) -> String {
    if policy.titles_readable() {
        format!(
            "process={:?}, title={:?}, hwnd={:#x}",
            w.process, w.title, w.hwnd
        )
    } else {
        format!("process={:?}, hwnd={:#x}", w.process, w.hwnd)
    }
}

/// 題名での名指し (focus / resize の title、close) の守りの重ね (D-152)。検証 (validate) が先に同じ判定で 4 にするが、
/// 検証を通らない経路が将来できても題名の部分一致の成否を漏らさないよう、実行器の入口 (探す前) でも掛ける。
/// `named_by_title` が真で撮影の許可が無ければ、検証の拒否と同じ形の 4 (`rule` と `fix` は撮影を断った軸、
/// hint は面によらない `TITLE_NAMING_HINT`)
fn refuse_title_naming(policy: &Policy, named_by_title: bool) -> Result<(), AppError> {
    if !named_by_title {
        return Ok(());
    }
    policy.check_title_naming().map_err(|d| {
        d.into_error(ErrorKind::PolicyDenied)
            .with_hint(crate::hint::TITLE_NAMING_HINT)
    })
}

/// `find` / `text` と `wait_for` で共有する、読み取りの対象のウィンドウの判定 (D-054、D-068)。
/// 自分の端末 (`self_hwnd`。TUI からの実行) と ai-cu を起動した側 (`host_pids`) のウィンドウは、設定にかかわらず
/// 読まない (7)。設定 (プロセス、クラス) に通らなければ 4。撮影の `resolve_capture_window` は撮らない旨の文なので別
pub fn check_ui_window(
    policy: &Policy,
    w: &TopWindow,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
    shown: &str,
) -> Result<(), AppError> {
    if self_hwnd == Some(w.info.hwnd) {
        return Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "対象のウィンドウ ({shown}, process={:?}, pid={}) は ai-cu を動かしている端末なので読まない",
                w.info.process, w.info.pid
            ),
        )
        .with_hint(HOST_CAPTURE_HINT));
    }
    // ai-cu を起動した側のウィンドウは、設定にかかわらず読まない (D-055)
    if host_pids.contains(&w.info.pid) {
        return Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "対象のウィンドウ ({shown}, process={:?}, pid={}) は ai-cu を起動した側のものなので読まない",
                w.info.process, w.info.pid
            ),
        )
        .with_hint(HOST_CAPTURE_HINT));
    }
    policy
        .check_window(&w.info)
        .map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
    Ok(())
}

/// 撮る対象のウィンドウの矩形を解く (D-053)。述語 (`named_target_admitted`。D-180) を通る窓だけから探す (許可の外、
/// ai-cu を起動した側 (`host_pids`。D-055)、TUI の端末 (`self_hwnd`) の窓は無いものとして 12。D-139)。
/// 見つけた窓をフォアグラウンドガードと同じ判定 (権限など) と撮影の規則 (領域、全画面) に通し、画面からはみ出す
/// 分は切り詰める。見つからない、最小化、画面の外は 12 (何もしていない)。CLI の `shot --window` も使う
/// (`self_hwnd` は None)。次の手の文は `surface` (CLI か MCP か) で選ぶ (D-056)。
/// `region` (画面の座標) があれば窓の中の撮る範囲で、返す矩形は region。窓に収まらなければ 12 (D-178)。
/// 隠れは即 7。猶予は操作列の `grab` の側 (D-082)
#[allow(clippy::too_many_arguments)]
pub fn resolve_capture_window(
    desktop: &dyn Desktop,
    policy: &Policy,
    screen: Rect,
    target: &WindowTarget,
    region: Option<Rect>,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
    surface: Surface,
) -> Result<(Rect, ShotWindow), AppError> {
    match resolve_capture_window_parts(
        desktop, policy, screen, target, region, host_pids, self_hwnd, surface,
    )? {
        Resolved::Clear(rect, w) => Ok((rect, ShotWindow::of(&w))),
        Resolved::Occluded { cover, point, rect } => Err(occluded_error(
            desktop, target, &cover, point, &rect, surface, None,
        )),
    }
}

/// `resolve_capture_window_parts` の結果 (D-082)。隠れを、待っても変わらない他の 7 (ホストの窓) や 4 と区別して返す
enum Resolved {
    /// 隠れていない。撮影の矩形の規則 (領域、全画面) も通った。見つけたウィンドウは `WindowInfo` のまま
    /// (画面の待ちの 15 の `error.detail.window` は `window_detail` で作るので、プロセス、クラス、pid が要る。D-081)
    Clear(Rect, WindowInfo),
    /// 対象の矩形の中に別のウィンドウ (`cover`) が上にある。矩形の規則はまだ通していない
    /// (隠れの 7 を矩形の規則より先に出す)。`point` は隠れを見つけた点、`rect` は画面で切り詰めた撮る矩形
    /// (どちらも隠れの 7 の `error.detail` に使う。D-135)
    Occluded {
        cover: WindowInfo,
        point: Point,
        rect: Rect,
    },
}

/// 名指しの対象の表示 (`process=..., title=..., hwnd=0x..`。title と hwnd は指定があるときだけ)。撮影の message と、
/// cli の `find` / `tree` / `text` の message が共有する (D-180)
pub(crate) fn capture_target_shown(target: &WindowTarget) -> String {
    target_shown(&target.process, target.title.as_deref(), target.hwnd)
}

/// 名指しの対象の表示の組み立て (`capture_target_shown` と `WaitSpec::shown` が共有する。D-180)
fn target_shown(process: &str, title: Option<&str>, hwnd: Option<u64>) -> String {
    let base = match title {
        Some(t) => format!("process={process:?}, title={t:?}"),
        None => format!("process={process:?}"),
    };
    format!("{base}{}", hwnd_shown(hwnd))
}

/// 対象が別のウィンドウ `cover` に隠れているときの 7 (D-053 の追記)。`waited` は操作列の `grab` が猶予を使い切った
/// ときの待った時間 (D-082)。message の末尾に添えるだけで、kind と hint は同じ。
/// `error.detail` に、覆う窓の `window` (題名なし) と隠れを見つけた `point` を入れる。重なりの一覧
/// (`stack_windows`) をこの失敗のときだけ 1 回読み (deny の有無によらない)、覆う窓が一覧にあれば `see_through`
/// (deny の窓の判定で覆いに数えない窓か。隠れの判定は、真なら 7 のまま。同じアプリの付属の窓を数えない
/// 例外 (D-142) は偽のときだけ) を、見えている部分が残れば
/// その外接矩形の `visible` (機密の 7 と同じ定義) を足す。読めなければ省き、7 のまま (D-135)。
/// `see_through` は窓から読んだ値のまま入れる。`listed` が偽の窓は、`see_through` が偽でも覆いに数えない (D-251)。
/// 一覧は読めたが覆う窓が無いときだけ、その窓を `stack_window` で 1 回直接読んで同じ 2 つを足す。`EnumWindows` に
/// 出ない窓 (IME の候補の窓など) も一覧に入る (D-251) ので、直接の読みは、たどりにも出ない窓、たどる間に窓が動いて
/// 落とした窓 (どちらも D-251 の限界) と、一覧がフィクスチャだけのフィクスチャ専用の装置のために残す。Z 順が分からず
/// 手前の窓を引けないので、`visible` は枠と撮る矩形の重なりになり、広めに出ることがある。一覧が読めない (門で断られた、
/// たどり切れない) ときは直接も読まない (D-250)。
/// 覆う窓が IME の候補の窓とみられる (`is_ime_candidate_window`) なら、hint だけを専用の種類にする (D-250)
fn occluded_error(
    desktop: &dyn Desktop,
    target: &WindowTarget,
    cover: &WindowInfo,
    point: Point,
    rect: &Rect,
    surface: Surface,
    waited: Option<u64>,
) -> AppError {
    let waited = waited
        .map(|ms| format!(" ({ms} ms 待っても隠れたまま)"))
        .unwrap_or_default();
    let mut detail = serde_json::json!({ "window": window_detail(cover), "point": point });
    if let Ok(stack) = desktop.stack_windows() {
        let read = match stack.iter().position(|s| s.info.hwnd == cover.hwnd) {
            Some(i) => Some((stack[i].see_through, visible_in_stack(&stack, i, rect))),
            // 一覧に無い窓は、その窓だけの一覧にして同じ計算に渡す (D-250)
            None => desktop.stack_window(cover.hwnd).ok().flatten().map(|w| {
                (
                    w.see_through,
                    visible_in_stack(std::slice::from_ref(&w), 0, rect),
                )
            }),
        };
        if let Some((see_through, visible)) = read {
            detail["see_through"] = serde_json::json!(see_through);
            if let Some(visible) = visible {
                detail["visible"] = serde_json::json!(visible);
            }
        }
    }
    let kind = if is_ime_candidate_window(cover) {
        Hint::CaptureOccludedIme
    } else {
        Hint::CaptureOccluded
    };
    AppError::new(
        ErrorKind::ForegroundGuard,
        format!(
            "撮る対象のウィンドウ ({}) の一部が別のウィンドウ (process={:?}) に隠れている{waited}",
            capture_target_shown(target),
            cover.process
        ),
    )
    .with_hint(hint(kind, surface))
    .with_detail(detail)
}

/// `resolve_capture_window` の本体。隠れの判定までを行い、隠れていれば `Resolved::Occluded` を返す (D-082)。
/// 撮影の矩形の規則 (`check_capture_rect` と `check_full_screen`) は、隠れていないときだけ通す。
/// `region` があれば、画面で切り詰めた窓の矩形に収まるかを見て (収まらなければ 12、`reason: region_outside_window`)、
/// 隠れの間引き (`occlusion_sample`) と撮る矩形と矩形の規則を region に掛ける (D-178)
#[allow(clippy::too_many_arguments)]
fn resolve_capture_window_parts(
    desktop: &dyn Desktop,
    policy: &Policy,
    screen: Rect,
    target: &WindowTarget,
    region: Option<Rect>,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
    surface: Surface,
) -> Result<Resolved, AppError> {
    let shown = capture_target_shown(target);
    // 述語を通る窓だけから探す (D-139)。通らない窓の有無と題名は、結果に表れない
    let w = desktop
        .find_window(
            &target.process,
            target.title.as_deref(),
            &|w| named_target_admitted(policy, w, host_pids, self_hwnd, target.hwnd),
            false,
        )
        .map_err(backend_error)?
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::WindowNotFound,
                format!("撮る対象のウィンドウが見つからない ({shown})。{NAMED_WINDOW_SCOPE_NOTE}"),
            )
        })?;
    // 以下の起動した側と許可の判定は、述語を通った窓には当たらない守りの重ね (D-139)。
    // 許可の判定は 1 回だけ評価する。最小化の 12 の detail は許可された窓のときだけ足し、返すエラーの順は
    // 従来のまま (最小化、起動した側、許可) にする (D-135)
    let allowed = policy.check_window(&w.info);
    let found = || serde_json::json!({ "window": window_detail(&w.info) });
    let rect = match (w.minimized, w.rect) {
        (false, Some(r)) => r,
        _ => {
            let err = AppError::new(
                ErrorKind::WindowNotFound,
                format!(
                    "撮る対象のウィンドウは最小化されている ({shown})。撮影は復元しない (restore で戻せる)"
                ),
            );
            return Err(if allowed.is_ok() {
                err.with_detail(found())
            } else {
                err
            });
        }
    };
    if host_pids.contains(&w.info.pid) {
        return Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "撮る対象のウィンドウ ({shown}, process={:?}, pid={}) は ai-cu を起動した側のものなので撮らない",
                w.info.process, w.info.pid
            ),
        )
        .with_hint(hint(Hint::HostCapture, surface))
        .with_detail(found()));
    }
    allowed.map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
    let rect = rect.intersection(&screen).ok_or_else(|| {
        AppError::new(
            ErrorKind::WindowNotFound,
            format!("撮る対象のウィンドウ {rect} が画面 {screen} の外にある ({shown})"),
        )
        .with_detail(found())
    })?;
    // region は窓の中の撮る範囲。窓が動いたか縮んで外れたなら、切り詰めて別の場所を撮らずに 12 (D-178)
    if let Some(region) = region
        && !rect.contains_rect(&region)
    {
        let mut window = window_detail(&w.info);
        window["rect"] = serde_json::json!(rect);
        return Err(AppError::new(
            ErrorKind::WindowNotFound,
            format!(
                "撮る範囲 region {region} が対象のウィンドウ {rect} の中に収まらない ({shown})"
            ),
        )
        .with_reason(reason::REGION_OUTSIDE_WINDOW)
        .with_detail(serde_json::json!({ "window": window, "region": region }))
        .with_hint(hint(Hint::RegionOutsideWindow, surface)));
    }
    let shot_rect = region.unwrap_or(rect);
    // 隠れている部分には別のウィンドウの中身が写り込むので、撮らない (前面にしてから撮る)。
    // region があれば、写りうるのは region の中だけなので、そこだけを見る (D-178)
    if let Some(sample) = occlusion_sample(&rect, region.as_ref())
        && let Some((cover, point)) =
            occluding_window(desktop, &sample, &w.info).map_err(backend_error)?
    {
        return Ok(Resolved::Occluded {
            cover,
            point,
            rect: shot_rect,
        });
    }
    policy
        .check_capture_rect(&shot_rect)
        .map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
    policy
        .check_full_screen(Some(&shot_rect), Some(&screen))
        .map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
    Ok(Resolved::Clear(shot_rect, w.info))
}

/// 撮る矩形 `rect` に見えている、設定で拒否されたウィンドウ (D-077)。`stack` は `stack_windows` の順 (`listed` が偽の
/// 窓が先頭、続けて前面から奥への Z 順。D-251)。
/// 先頭から順に、deny のプロセスかクラス (`check_window_deny`。allow は見ない) に当たり `rect` と重なる窓について、
/// それより前面の窓のうち覆いとみなすもの (`listed` で `see_through` でない。OS の窓の一覧に出ない窓 (D-251)、
/// 透けうる、撮影から外れる、枠が不確かな窓と、リージョンが枠をまるごと覆わない窓 (D-112) は除く) の
/// 矩形を覆いとして重なりから引き、残りがあれば
/// (その窓, 残りの外接矩形) を返す。`host_pids` (ai-cu を起動した側) と `self_hwnd` (TUI の端末) の窓は
/// deny に当たっても数えないが、覆いとしては引く。奥の窓と deny の窓自身は覆いにしない。
/// `listed` が偽の窓も deny の相手にする。いちばん手前にあるとみなすので、手前の窓に覆われていても数える (断る向き。
/// D-251)。
/// 応答しない (`hung`) deny の窓が数える窓のうちに 1 つでもあれば、ゴーストの窓 (`is_ghost_window`) をすべて
/// その窓の rule の deny の窓として数える (ゴーストは覆いのまま。元の窓とは結ばない。D-115)
pub fn sensitive_window(
    stack: &[StackWindow],
    policy: &Policy,
    rect: &Rect,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
) -> Option<(WindowInfo, Rect)> {
    sensitive_window_hit(stack, policy, rect, host_pids, self_hwnd).map(|h| (h.window, h.visible))
}

/// OS が応答しない窓の代わりに出すゴーストの窓か (D-115)。クラス名が `Ghost` (大文字小文字を区別しない)。
/// この PC の下調べでは、持ち主は dwm.exe、題名は元の題名に「(応答なし)」、矩形は元の窓と同じで、元の窓は
/// 見えたまま (cloaked でもなく) Z 順でその真後ろに残った。持ち主のプロセスは版で違いうるので条件にしない
pub fn is_ghost_window(info: &WindowInfo) -> bool {
    info.class.eq_ignore_ascii_case("Ghost")
}

/// 日本語入力 (IME) の予測や変換の候補の窓とみられるか (D-250)。実行ファイル名が `explorer.exe` で、クラス名が
/// `ApplicationFrameWindow` (大文字小文字を区別しない)。測った候補の窓 (Windows 11、MS-IME) は題名が無く、
/// `EnumWindows` に出ず、変換していない間は見えなかった。ストアアプリの枠は同じクラスだが、持ち主が
/// `ApplicationFrameHost.exe` なので当たらない。名前とクラスだけの推定なので、隠れの判定 (7 にするか) には使わず、
/// hint の文を選ぶだけにする
pub fn is_ime_candidate_window(info: &WindowInfo) -> bool {
    normalize_process(&info.process) == "explorer"
        && info.class.eq_ignore_ascii_case("ApplicationFrameWindow")
}

/// `sensitive_window_hit` が当てた窓
struct SensitiveHit {
    window: WindowInfo,
    visible: Rect,
    /// 当たった `Denied` の `rule` (`deny.processes` か `deny.classes`。D-079)。ゴーストなら応答しない deny の窓のもの
    rule: Option<&'static str>,
    /// 応答しない deny の窓のゴーストとして当たったか (D-115)
    ghost: bool,
}

/// `sensitive_window` の本体。当たった `Denied` の `rule` (`deny.processes` か `deny.classes`。D-079) と、
/// ゴーストで当たったか (D-115) も持ち帰る (判定を 2 回しない)
fn sensitive_window_hit(
    stack: &[StackWindow],
    policy: &Policy,
    rect: &Rect,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
) -> Option<SensitiveHit> {
    let counted =
        |w: &StackWindow| self_hwnd != Some(w.info.hwnd) && !host_pids.contains(&w.info.pid);
    // 応答しない deny の窓の rule (D-115)。外側の Some は「そういう窓がある」
    let ghost_rule: Option<Option<&'static str>> = stack
        .iter()
        .filter(|w| counted(w) && w.hung)
        .find_map(|w| policy.check_window_deny(&w.info).err().map(|d| d.rule));
    for (i, w) in stack.iter().enumerate() {
        if !counted(w) {
            continue;
        }
        let (rule, ghost) = match policy.check_window_deny(&w.info) {
            Err(denied) => (denied.rule, false),
            Ok(()) => match ghost_rule {
                Some(rule) if is_ghost_window(&w.info) => (rule, true),
                _ => continue,
            },
        };
        if let Some(visible) = visible_in_stack(stack, i, rect) {
            return Some(SensitiveHit {
                window: w.info.clone(),
                visible,
                rule,
                ghost,
            });
        }
    }
    None
}

/// `stack[index]` の窓の、撮る矩形 `rect` に見えている部分の外接矩形 (D-077、D-135)。枠と `rect` の重なりから、
/// それより前面の窓のうち覆いとみなすもの (`listed` で `see_through` でない) の矩形を引く。`listed` が偽の窓は、枠が
/// 塗る範囲を表さないとみられるものがあるので引かない (D-251)。重ならない、または残らなければ None。
/// 機密の 7 (`sensitive_window_hit`) と隠れの 7 (`occluded_error`) の `visible` が共有する。隠れの 7 で覆う窓が
/// 重なりの一覧に無いときは、その窓だけの一覧を渡す。手前の窓を引かないので、枠と `rect` の重なりになる (D-250)
fn visible_in_stack(stack: &[StackWindow], index: usize, rect: &Rect) -> Option<Rect> {
    let overlap = stack.get(index)?.rect.intersection(rect)?;
    let covers: Vec<Rect> = stack[..index]
        .iter()
        .filter(|c| c.listed && !c.see_through)
        .map(|c| c.rect)
        .collect();
    bounding(&visible_parts(overlap, &covers))
}

/// 撮る直前の、機密のウィンドウの判定 (D-077)。どの層にも deny のプロセスかクラスが無ければ窓を列挙しない。
/// 見えていれば 7 で断り、`error.detail` に `window` (題名なし) と `visible` (見えている部分の外接矩形) を入れる
pub fn check_sensitive_capture(
    desktop: &dyn Desktop,
    policy: &Policy,
    rect: &Rect,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
    surface: Surface,
) -> Result<(), AppError> {
    check_sensitive_capture_rects(
        desktop,
        policy,
        std::slice::from_ref(rect),
        host_pids,
        self_hwnd,
        surface,
        Hint::CaptureSensitive,
    )
}

/// 撮る矩形がいくつもあるときの、機密のウィンドウの判定 (D-077、D-146)。窓の重なり (`stack_windows`) は 1 回だけ読み、
/// 矩形ごとに当て、最初に当たった矩形で `check_sensitive_capture` と同じ 7 (文、`error.detail`、`rule`) を返す。
/// 次の手は `on_hit` の文。どの層にも deny のプロセスかクラスが無ければ窓を列挙しない。一覧を読めなければ、見落とした
/// まま撮らないよう、その失敗を返す (最上位の窓をたどり切れないなら 8 `os_error`。D-251)
pub fn check_sensitive_capture_rects(
    desktop: &dyn Desktop,
    policy: &Policy,
    rects: &[Rect],
    host_pids: &[u32],
    self_hwnd: Option<usize>,
    surface: Surface,
    on_hit: Hint,
) -> Result<(), AppError> {
    if !policy.has_window_deny() {
        return Ok(());
    }
    let stack = desktop.stack_windows().map_err(backend_error)?;
    let hit = rects.iter().find_map(|rect| {
        sensitive_window_hit(&stack, policy, rect, host_pids, self_hwnd).map(|h| (rect, h))
    });
    match hit {
        None => Ok(()),
        // rule だけを写し、fix は付けない (設定を緩めるよう頼ませない。D-077、D-079)
        Some((
            rect,
            SensitiveHit {
                window: w,
                visible,
                rule,
                ghost,
            },
        )) => Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "撮る矩形 {rect} に、設定で拒否されたウィンドウ (process={:?}, class={:?}) が見えている{}",
                w.process,
                w.class,
                if ghost {
                    " (応答しない deny のウィンドウの代わりに OS が出したゴースト)"
                } else {
                    ""
                }
            ),
        )
        .with_hint(hint(on_hit, surface))
        .with_detail(serde_json::json!({ "window": window_detail(&w), "visible": visible }))
        .with_deny(rule, None)),
    }
}

/// `focus` で前面にしたウィンドウ (D-050)。対象に所有されたダイアログが前面になったときは、そのダイアログ
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FocusInfo {
    pub action_index: usize,
    pub hwnd: usize,
    pub process: String,
    /// 窓の題名。撮影の許可が無ければ null (キーは残す。D-152)
    pub title: Option<String>,
    /// 補助プロセス (D-057) で前面にしたか。CLI と、直接の呼び出しで足りたときは false
    pub helper: bool,
}

impl FocusInfo {
    /// `title` は `shown_title` で作る (撮影の許可が無ければ None。D-152)
    fn new(action_index: usize, w: &WindowInfo, title: Option<String>, helper: bool) -> Self {
        FocusInfo {
            action_index,
            hwnd: w.hwnd,
            process: w.process.clone(),
            title,
            helper,
        }
    }
}

/// `close` で `WM_CLOSE` を置いたウィンドウ (D-062)
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloseInfo {
    pub action_index: usize,
    pub hwnd: usize,
    pub process: String,
    /// 窓の題名。撮影の許可が無ければ null (D-152。そのときは close そのものが 4 なので、今は None の経路は無い)
    pub title: Option<String>,
    /// 待つ上限 (`CLOSE_SETTLE_MS`) のうちに見える窓から消えたか (破棄とは限らない。`hidden` を見る)。
    /// 応答の問い合わせ (`responding`) の間に壊れた窓も真 (D-234)。
    /// false なら保存の確認などが出ていることが多い
    pub gone: bool,
    /// `gone` が真で、窓が破棄されず同じプロセスのまま隠れただけ (トレイに入るアプリ。プロセスは動いている)。D-096
    pub hidden: bool,
    /// 窓を持っていたプロセスも終わったか (D-249)。偽は「返した時点でまだ動いていた」で、後で終わっても、その終了
    /// コードは読めない。残った窓と隠れただけの窓は、待たずに偽。確かめられなければ None で、キーは省かず `null` を
    /// 出す。見るのは窓の持ち主だけで、同じ exe の別のプロセス (起動役、子) は残りうる
    pub exited: Option<bool>,
    /// 終わったプロセスの終了コード (D-249)。終わっていないか読めなければ None で、キーは省かず `null` を出す。0 以外の
    /// 意味はアプリが決める (`3221225477` (`0xC0000005`) のような大きな値は、未処理の例外で落ちた印のことが多い。
    /// `3221225786` (`0xC000013A`) はコンソールが閉じられて終わった印で、落ちたのではない)
    pub exit_code: Option<u32>,
    /// `gone` が偽のとき、窓がメッセージに応答しているか (D-234)。偽なら WM_CLOSE の処理の途中か、固まっている。
    /// 真は「メッセージを汲んでいる」だけで、閉じるのを断ったとは限らない。消えたか、確かめられなければキーごと省く。
    /// resize・minimize・restore の `not_responding` (`IsHungAppWindow`。約 5 秒) とは別の、100 ミリ秒の問い合わせ
    #[serde(skip_serializing_if = "Option::is_none")]
    pub responding: Option<bool>,
    /// `gone` が偽のときの、理由と次の手。応答しなければ `CLOSE_NOT_RESPONDING_NOTE` (D-234)、そうでなく相手が
    /// ダイアログ (`DIALOG_CLASS`) なら `CLOSE_DIALOG_NOTE` (D-232)。無ければキーごと省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// `end_session` でサインアウトの知らせを送ったプロセスの記録 (D-252)。`note` のほかは、値が無くてもキーを省かず
/// `null` を出す
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EndSessionInfo {
    pub action_index: usize,
    /// 名指しの窓
    pub hwnd: usize,
    pub process: String,
    /// 名指しの窓の題名 (題名の無い窓は空の文字列)。`CloseInfo::title` と同じく、今は None の経路は無い
    pub title: Option<String>,
    /// 同意した窓があり、残りも同意したか壊れたなら真、拒んだ窓があれば偽。ほか (時間切れなど) は分からないので None
    pub agreed: Option<bool>,
    /// 伝えた結論。何も伝えていなければ None (1 枚にも問い合わせていないか、伝える窓が残っていなかったか、どの窓にも
    /// 送れなかった)
    pub told: Option<Told>,
    /// 知らせを送る相手にした窓ごとの答え。設定のクラスの規則で外した窓は、在ったことも書かない (D-139)
    pub windows: Vec<EndSessionWindow>,
    /// プロセスが終わったか (`CloseInfo::exited` と同じ読み方)
    pub exited: Option<bool>,
    /// 終わったプロセスの終了コード (`CloseInfo::exit_code` と同じ読み方)
    pub exit_code: Option<u32>,
    /// 送り始めてから、プロセスが終わったと分かるまで (`STOP_POLL_MS` 刻み)。終わっていなければ None
    pub exit_ms: Option<u64>,
    /// 「終わる」を伝えたのにプロセスが残ったときの、読み方と次の手。ほかはキーごと省く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// `end_session` の窓 1 つの答え (D-252)。値の意味は `end_session::Answer`
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EndSessionWindow {
    pub hwnd: usize,
    pub class: String,
    pub reply: Option<Reply>,
    pub reply_ms: Option<u64>,
    pub end: Option<EndResult>,
    pub end_ms: Option<u64>,
}

impl EndSessionInfo {
    /// 送り始めた時点の記録。まだ何も分かっていない
    fn new(
        action_index: usize,
        named: &WindowInfo,
        title: Option<String>,
        targets: &[&WindowInfo],
    ) -> Self {
        EndSessionInfo {
            action_index,
            hwnd: named.hwnd,
            process: named.process.clone(),
            title,
            agreed: None,
            told: None,
            windows: targets
                .iter()
                .map(|w| EndSessionWindow {
                    hwnd: w.hwnd,
                    class: w.class.clone(),
                    reply: None,
                    reply_ms: None,
                    end: None,
                    end_ms: None,
                })
                .collect(),
            exited: Some(false),
            exit_code: None,
            exit_ms: None,
            note: None,
        }
    }

    /// 今の進み具合とプロセスの状態に書き直す。`elapsed_ms` は送り始めてからの長さ
    fn update(&mut self, p: &SessionProgress, exit: ExitState, elapsed_ms: u64) {
        self.agreed = p.agreed();
        self.told = p.told;
        for (w, a) in self.windows.iter_mut().zip(&p.answers) {
            (w.reply, w.reply_ms) = (a.reply, a.reply_ms);
            (w.end, w.end_ms) = (a.end, a.end_ms);
        }
        (self.exited, self.exit_code) = exit_fields(exit);
        if self.exited == Some(true) {
            self.exit_ms.get_or_insert(elapsed_ms);
        }
        let left = self.told == Some(Told::Ending) && self.exited == Some(false);
        // 問い合わせで壊れた窓には伝えていないので見ない
        let handled = self
            .windows
            .iter()
            .filter(|w| w.reply != Some(Reply::Gone))
            .all(|w| matches!(w.end, Some(EndResult::Returned | EndResult::Gone)));
        self.note = left.then_some(if handled {
            END_SESSION_LEFT_NOTE
        } else {
            END_SESSION_BUSY_NOTE
        });
    }
}

/// プロセスの終わりの読みを、結果の `exited` と `exit_code` に写す (D-249、D-252)
fn exit_fields(seen: ExitState) -> (Option<bool>, Option<u32>) {
    match seen {
        ExitState::Running => (Some(false), None),
        ExitState::Exited(code) => (Some(true), code),
        ExitState::Unknown => (None, None),
    }
}

/// `type`、`key`、`key_down` の最初の押下の束を送る直前に、フォーカスがあった要素 (D-246)。束を OS に渡せた操作
/// だけ、1 つの操作に 1 件。`type` の途中の Tab や改行の後の要素は入れない
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TypedInto {
    pub action_index: usize,
    /// 読めなければ None。「読もうとしたが分からなかった」と分かるよう、キーは省かず `null` を出す
    pub element: Option<FocusedElement>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunReport {
    pub executed: usize,
    pub screenshots: Vec<ShotInfo>,
    /// `focus` で前面にしたウィンドウ (操作の順)
    pub focused: Vec<FocusInfo>,
    /// キーと文字の打ち始めにフォーカスがあった要素 (操作の順。D-246)。無ければ出力に出さない (撮影の許可が無い
    /// 設定では読まないので、いつも無い)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub typed_into: Vec<TypedInto>,
    /// `close` で閉じようとしたウィンドウ (操作の順)。無ければ出力に出さない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<CloseInfo>,
    /// `wait_for` が満たされた記録 (操作の順。D-068)。無ければ出力に出さない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waited: Vec<WaitInfo>,
    /// `resize` で大きさを変えたウィンドウ (操作の順。D-150)。無ければ出力に出さない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resized: Vec<ResizeInfo>,
    /// `minimize` で最小化したウィンドウ (操作の順。D-182)。無ければ出力に出さない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub minimized: Vec<ShowInfo>,
    /// `restore` で最小化から戻したウィンドウ (操作の順。D-182)。無ければ出力に出さない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub restored: Vec<ShowInfo>,
    /// `end_session` でサインアウトの知らせを送ったプロセス (操作の順。D-252)。無ければ出力に出さない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub end_session: Vec<EndSessionInfo>,
    /// `clipboard` で文字を置いた記録 (操作の順。D-157)。無ければ出力に出さない。置いた文は入れない
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clipboard: Vec<ClipboardInfo>,
    pub elapsed_ms: u64,
    /// 操作に入った後の失敗で、操作列の `on_error` の 1 枚を撮ろうとした結果 (D-158)。成功と、撮らない失敗
    /// (6、10、14、同じ対象の撮影の失敗) ではキーごと無い。失敗の JSON では最上位に出る (D-065 の進み具合と同じ)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_shot: Option<ErrorShotOutcome>,
    /// 操作列の `watch_responding` の結果 (D-245)。操作に入った後の失敗でも最上位に出る。欄が無ければキーごと無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch_responding: Option<WatchReport>,
}

/// 操作列のあいだ、窓が応答しなかった区間 (D-245)。時刻の起点は `elapsed_ms` と同じ (予告の間の後、最初の操作の直前)
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WatchReport {
    /// 見張った窓
    pub hwnd: usize,
    pub process: String,
    pub threshold_ms: u64,
    #[serde(flatten)]
    pub outcome: WatchOutcome,
}

/// `on_error` の 1 枚の結果 (D-158)。撮れたら `ok: true` と成功の `screenshots` の 1 要素と同じ項目、撮れなければ
/// `ok: false` と撮影の誤りの code、exit_code、message と、値があるときだけ reason、rule、fix (元の失敗の
/// error と同じ規則。D-079)。hint は付けない (元の失敗の hint が次の手)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ErrorShotOutcome {
    Taken {
        /// 常に真
        ok: bool,
        #[serde(flatten)]
        shot: ShotInfo,
    },
    Refused {
        /// 常に偽
        ok: bool,
        code: &'static str,
        exit_code: i32,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rule: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fix: Option<String>,
    },
}

impl ErrorShotOutcome {
    fn taken(shot: ShotInfo) -> Self {
        ErrorShotOutcome::Taken { ok: true, shot }
    }

    fn refused(e: &AppError) -> Self {
        ErrorShotOutcome::Refused {
            ok: false,
            code: e.kind.code(),
            exit_code: e.kind.exit_code(),
            message: e.message.clone(),
            reason: e.reason,
            rule: e.deny.as_ref().map(|d| d.rule),
            fix: e.fix().map(str::to_string),
        }
    }
}

/// `clipboard` で文字を置いた記録 (D-157)。置いた文そのものは入れない (秘密や長い文を出力に写さない)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClipboardInfo {
    pub action_index: usize,
    /// 置いた文字数 (改行を CRLF にそろえた後の `char` の数)
    pub chars: usize,
    /// 行数 (`"\r\n"` の数 + 1)
    pub lines: usize,
    /// Win+V の履歴とクラウドの同期から外す印を付けたか (置けたときは常に真)
    pub history_excluded: bool,
}

/// 幅と高さ (物理ピクセル)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// `resize` で大きさを変えたウィンドウ (D-150)。`frame` と `client` は読み直しの最後の読み (物理ピクセル)
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResizeInfo {
    pub action_index: usize,
    pub hwnd: usize,
    pub process: String,
    /// 窓の題名。撮影の許可が無ければ null (キーは残す。D-152)
    pub title: Option<String>,
    /// 大きさの基準 (`client` か `frame`)
    pub area: &'static str,
    /// 論理の大きさで指定したか
    pub logical: bool,
    /// 窓が載っている画面の有効 DPI。読めなければ null (物理の指定はそれでも通す)
    pub dpi: Option<u32>,
    /// 狙いの大きさ (物理。論理の指定は換算した後)
    pub requested: Size,
    /// DWM の見えている枠
    pub frame: Rect,
    /// 中身 (client area) を画面座標に直したもの
    pub client: Rect,
    /// 基準の大きさが狙いと一致したか。偽なら `frame` / `client` が実際の大きさ (アプリの最小の大きさなど)
    pub exact: bool,
}

/// `minimize` (と `restore`) で表示の状態を変えたウィンドウ (D-182)。`reached` と `maximized` は読み直しの最後の読み
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShowInfo {
    pub action_index: usize,
    pub hwnd: usize,
    pub process: String,
    /// 窓の題名。撮影の許可が無ければ null (キーは残す。D-152)
    pub title: Option<String>,
    /// 要求を送ったか。偽なら、もう目的の状態だったので何も送っていない
    pub changed: bool,
    /// 最後の読みで目的の状態 (minimize なら最小化、restore なら最小化でない) か。偽ならアプリが拒んだか、上限 (1000 ms) までに届かなかった
    pub reached: bool,
    /// 最後の読みで最大化されているか (`IsZoomed`)
    pub maximized: bool,
}

/// 検証の問題を 1 つのエラーにまとめる (問題が無ければ None)。種類は形の誤りを優先し、添字と次の手は最初の問題のもの。
pub fn validation_error(v: &crate::validate::Validation) -> Option<AppError> {
    let all: Vec<String> = v
        .issues
        .iter()
        .map(|i| match i.action_index {
            Some(n) => format!("actions[{n}]: {}", i.message),
            None => i.message.clone(),
        })
        .collect();
    first_issue_error(v, all.join(" / "))
}

/// 検証の問題を、文 `message` の 1 つのエラーにする (問題が無ければ None)。種類は形の誤りを優先し、
/// 添字、次の手、rule と fix (D-079) は最初の問題 (その種類の最初) から写す。`validation_error` と
/// CLI の `validate` / `--dry-run` / `run` の検証の失敗が共有する (写すコードを 1 つにする)
pub fn first_issue_error(v: &crate::validate::Validation, message: String) -> Option<AppError> {
    let kind = v.error_kind()?;
    let first = v.first_issue()?;
    let mut e = AppError::new(kind, message).with_deny(first.rule, first.fix.clone());
    e.action_index = first.action_index;
    e.hint = first.hint.clone();
    Some(e)
}

/// focus の失敗の `error.detail` のうち、補助プロセス (D-057) の部分。使ったか、結果、失敗の理由
/// (`failed` のときだけ。exe が起動できないなど、人が直せる原因を隠さない)
fn helper_detail(helper: Option<&HelperOutcome>) -> serde_json::Value {
    serde_json::json!({
        "helper": helper.is_some(),
        "helper_result": helper.map(HelperOutcome::label),
        "helper_error": match helper {
            Some(HelperOutcome::Failed(why)) => Some(why.as_str()),
            _ => None,
        },
    })
}

/// focus が refused_other_app で断られたときの、前面が端末のアプリかの判定 (D-159)。プロセス名だけを見る
/// (大文字小文字を問わない完全一致)。既定のターミナルがコンソールのアプリのために開いた、対象自身のコンソールの
/// 窓のことがあると診断の文で言うためだけに使う。`src/win32/process.rs` の `CONSOLE_EXES` とは意味が違う
/// (あちらは祖先をたどってホストを決める一覧で WindowsTerminal.exe を含まない) ので共有しない
fn is_console_host(process: &str) -> bool {
    ["WindowsTerminal.exe", "OpenConsole.exe", "conhost.exe"]
        .iter()
        .any(|exe| process.eq_ignore_ascii_case(exe))
}

/// ガードが断ったウィンドウの `error.detail.window` (D-065)。ガードが既に読んだ値だけで、題名は入れない
fn window_detail(w: &WindowInfo) -> serde_json::Value {
    serde_json::json!({
        "process": w.process,
        "class": w.class,
        "pid": w.pid,
        "hwnd": w.hwnd,
    })
}

/// キーの束の届く先の前面が、控えた pid と別のプロセスの窓に変わった (7、`target_changed`。D-100)。控えるのは
/// 1 つの操作の最初の束か、key_down で押したままの間 (`held`) なら押した束 (操作をまたぐ。D-189)。
/// `now` は変わった後の前面 (ガードは通っている)、`pinned_pid` は控えた pid。押したままの間は文と次の手を
/// 押したままの形にする (送り直しは key_down から。`partial` は呼び手が実際に送ったかで決める)
fn target_changed(now: &WindowInfo, pinned_pid: u32, held: bool, surface: Surface) -> AppError {
    let (what, kind) = if held {
        ("キーを押したままの間に", Hint::TargetChangedHeld)
    } else {
        ("入力の途中で", Hint::TargetChanged)
    };
    AppError::new(
        ErrorKind::ForegroundGuard,
        format!(
            "{what}前面が別のプロセスの窓に変わった (process={:?}, pid={}。最初は pid={pinned_pid})。残りは送らない",
            now.process, now.pid
        ),
    )
    .with_reason(reason::TARGET_CHANGED)
    .with_hint(hint(kind, surface))
    .with_detail(serde_json::json!({ "window": window_detail(now), "pinned_pid": pinned_pid }))
}

/// ボタンを押したままのマウスの束がガードの 7 で断られたら、次の手をドラッグの途中の文に置き換える (D-132)。
/// 個々の hint の次の手 (focus して rect の中の点を使う、など) は途中の drag に合わない。判定と `reason`、`detail` は変えない。
/// `target` と違う窓 (`target_mismatch`) は許可済みなので、許可の話をしない target 用の途中の文にする (D-226)。
/// 離す直前のキーの束 (キーの側) の次の手は `drag_keys_hint` だけが替える (D-239)
fn mid_drag_hint(e: AppError, mid_drag: bool, target: &Target, surface: Surface) -> AppError {
    if mid_drag && matches!(target, Target::Mouse { .. }) && e.kind == ErrorKind::ForegroundGuard {
        let kind = if e.reason == Some(reason::TARGET_MISMATCH) {
            Hint::DragTargetMidway
        } else {
            Hint::DragGuardMidway
        };
        e.with_hint(hint(kind, surface))
    } else {
        e
    }
}

/// drag の離す直前のキー (`keys_before_release`) を送る前の確かめ (前面のガードとパスワード欄の判定) の失敗なら、
/// 次の手を drag のキー用の文に置き換える (D-239)。個々の hint は「何も送っていない」で始まり、押下と移動を送った後の
/// 事実と違う。替えるのは確かめで断った 7・4・8 だけで、停止 (6) などは替えない。kind、`reason`、`detail`、`rule`、`fix`
/// も変えない。ボタンを押したまま (`mid_drag`) キーボードの束が出るのは drag のこの項目だけ (validate が key_down で
/// 押したままの間の drag を断り、押して保つ click は 1 操作の中にキーボードの束を持たない) なので、操作の種類は見ない
fn drag_keys_hint(e: AppError, mid_drag: bool, target: &Target, surface: Surface) -> AppError {
    if mid_drag
        && matches!(target, Target::Keyboard)
        && matches!(
            e.kind,
            ErrorKind::ForegroundGuard | ErrorKind::PolicyDenied | ErrorKind::OsError
        )
    {
        e.with_hint(hint(Hint::DragKeysMidway, surface))
    } else {
        e
    }
}

/// マウスの束のガードの失敗 `e` が、同じ実行の focus の直後の過渡か (D-175)。過渡なら、実行器は
/// `OCCLUDED_GRACE_MS` まで解き直してから断る (`Executor::batch_guard_after_focus`)。
/// なぜ待つか: focus は前面 (`GetForegroundWindow`) が対象になった時点で成功にするが、前面の切り替わりと
/// Z 順の入れ替え (前面のスレッドが活性化を処理して窓を上げる) の間に隙があり、その間の点の下の窓
/// (`WindowFromPoint`) はまだ前の前面を返す (推定。撮影では D-082 の事例 1 が同じ過渡を見た)。
/// 真になるのは次のすべてがそろうとき: 押している最中 (`mid_drag`) でない、kind が `ForegroundGuard`、
/// `error.detail` に `point` があり `window.hwnd` が数で読める、前面 `fg` がこの実行の focus の窓
/// (`focused` のどれかの hwnd。既に前面だった focus も含む)、断られた窓が前面と違う。
/// 「点の下の窓の 7 か」は `error.detail` の形 (point があり window.hwnd が数) で読む。これは `Executor::guard` の
/// 点の下の窓の判定 (`check_window` と、その後の `check_target`。D-226) の枝だけが出す形で、
/// 他の枝 (画面の外・モニターの隙間・ClipCursor の外・点の下に窓が無い) は window が null、設定の点 (`check_point`) は 4 で detail が無く、修飾キーつきのクリックの
/// 前面のガードは point が無い。この形を判定の約束にする (D-175。ガードの全部の枝の出力をテストで固定する)
fn focus_transient(
    e: &AppError,
    fg: Option<&WindowInfo>,
    focused: &[FocusInfo],
    mid_drag: bool,
) -> bool {
    if mid_drag || e.kind != ErrorKind::ForegroundGuard {
        return false;
    }
    let Some(d) = e.detail.as_deref() else {
        return false;
    };
    if d.get("point").is_none_or(serde_json::Value::is_null) {
        return false;
    }
    let Some(refused) = d
        .get("window")
        .and_then(|w| w.get("hwnd"))
        .and_then(serde_json::Value::as_u64)
    else {
        return false;
    };
    let Some(fg) = fg else {
        return false;
    };
    focused.iter().any(|f| f.hwnd == fg.hwnd) && refused != fg.hwnd as u64
}

/// 無操作の不足 (10) の `error.detail` (D-065)
fn idle_detail(idle_ms: u64, min_idle_ms: u64) -> serde_json::Value {
    serde_json::json!({ "idle_ms": idle_ms, "min_idle_ms": min_idle_ms })
}

/// 人が操作中か (D-049): 無操作の下限 `min_idle_ms` が 0 より大きく、最後の入力からの経過 `idle_ms` がそれ未満。
/// `min_idle_ms` が 0 なら無操作を見ない。実入力と撮影の門 (`shot`、`focus`、前面の `close`、MCP の cooldown)、
/// MCP の `status` の `user_active` (D-073)、実行器の予告の間の静かさの判定 (D-093、D-184)、
/// 入力の束の前の人の入力の記録 (実行の最初の束の前。D-172) がこの 1 つの述語を共有する
pub fn user_active(idle_ms: u64, min_idle_ms: u64) -> bool {
    min_idle_ms > 0 && idle_ms < min_idle_ms
}

/// 自分の入力の束を送り終えた時刻からの経過 `since_own_ms` に対して、最後の入力からの経過 `idle_ms` の余裕 (D-172)。
/// `GetTickCount` の刻み (約 15.6 ms) で、`idle_ms` は今と最後の入力の両方で最大 1 刻みずつずれうる (推定。2 刻みで約 31 ms)
const OWN_INPUT_SLACK_MS: u64 = 32;

/// 最後の入力が、実行器が送り終えた自分の入力の束か (D-172)。`GetLastInputInfo` は自分の `SendInput` も入力に数え、
/// その時刻は束を送り終える前 (以下) なので、送り終えた後に人の入力が無ければ `idle_ms` は `since_own_ms` 以上になる。
/// 刻みのずれの分 `OWN_INPUT_SLACK_MS` を足して比べる (足し算は飽和)。送り終えてから余裕の内の人の入力は見落とす
fn own_input_is_last(idle_ms: u64, since_own_ms: u64) -> bool {
    idle_ms.saturating_add(OWN_INPUT_SLACK_MS) >= since_own_ms
}

/// 自分の入力の後に人の入力があったか (D-172、D-186): `capture.min_idle_ms` の内に入力があり (`user_active`)、
/// その最後の入力が自分の入力の束ではない (`own_input_is_last` が偽)。`since_own_ms` は自分の入力の束を送り終えた
/// 時刻からの経過で、None (自分の入力が無い、または免除しない) なら `user_active` と同じ。close・resize・minimize・
/// restore・end_session の無操作の判定と、実行の最初の束の前の人の入力の読みが共有する
fn human_input_after_own(idle_ms: u64, min_idle_ms: u64, since_own_ms: Option<u64>) -> bool {
    user_active(idle_ms, min_idle_ms)
        && !since_own_ms.is_some_and(|since| own_input_is_last(idle_ms, since))
}

/// 起点 `quiet_since_ms` の後に入力があったか (D-230)。`idle` は無操作の読みで、読めなければ真 (安全側)。
/// `capture.min_idle_ms` は見ない (それより古い人の入力も数える)。余裕は `own_input_is_last` と同じ
fn input_since(idle: &Result<u64, BackendError>, now_ms: u64, quiet_since_ms: u64) -> bool {
    !idle
        .as_ref()
        .is_ok_and(|&idle| own_input_is_last(idle, now_ms.saturating_sub(quiet_since_ms)))
}

/// 自分の minimize で前面が移った記録 (D-230)。続く restore の前面の条件で、人が触っていないことを確かめる材料。
/// 覚えるのは最後の 1 件だけ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnMinimize {
    /// 最小化した窓
    pub hwnd: usize,
    pub pid: u32,
    /// 前面が移った先の窓
    pub front_hwnd: usize,
    pub front_pid: u32,
    /// この時刻の後の入力を人の入力とみなす起点。はじめは最小化の要求を置く直前で、自分の入力の束を送り終える
    /// たびに進める
    pub quiet_since_ms: u64,
}

/// 実行をまたいで持ち越す、自分の入力の束の記録 (D-186) と、自分の minimize で前面が移った記録 (D-230)。
/// MCP の常駐の間だけ持ち (`runner::InputSession`)、CLI と TUI は持たない (`Executor::carry` が None)。
/// 時刻は実行器の `Clock` の基準のミリ秒で、持ち越す実行どうしは同じ基準の時計を使う (MCP はセッションの開始時刻から
/// 数える)
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OwnInputCarry {
    /// 最後に自分の入力の束を送り終えた時刻
    pub end_ms: Option<u64>,
    /// その時刻を記録した実行で人の入力を見たか (人か停止の仕組みに止められた実行も含む)。真なら次の実行は
    /// `end_ms` を取り込まない
    pub human_input_seen: bool,
    /// 自分の minimize で前面が移った記録 (D-230)。`human_input_seen` によらず取り込む (入力の有無は使うときに見る)
    pub own_minimize: Option<OwnMinimize>,
}

/// 実行の終わり (成功も失敗も) に持ち越しを書き戻す (D-186)。`stopped` は人か停止の仕組みに止められた実行
/// (`execute_after` の判定)。止められた実行は、送ったかによらず人の入力を見たとして書く (送っていれば時刻も今の
/// 実行の値にする)。止められず束を送った実行は、時刻と人の入力を見たかを書く。どちらでもなければこの 2 つは変えない
/// (入力の無い実行が持ち越しを消さない)。自分の minimize の記録 (D-230) は、送ったかによらず毎回今の値を書き、
/// 止められた実行なら消す
fn write_back_carry(carry: &mut OwnInputCarry, state: &State, stopped: bool) {
    if state.sent_own_batch {
        carry.end_ms = state.own_input_end_ms;
        carry.human_input_seen = state.human_input_seen || stopped;
    } else if stopped {
        carry.human_input_seen = true;
    }
    carry.own_minimize = if stopped { None } else { state.own_minimize };
}

pub fn backend_error(e: BackendError) -> AppError {
    let kind = match &e {
        BackendError::Forbidden(_) => ErrorKind::ForbiddenDevEnv,
        BackendError::OutOfScope(_) => ErrorKind::ForegroundGuard,
        BackendError::Os(_) => ErrorKind::OsError,
        // UIA の読み取りの時間切れも 8。終了コードと出力の形は変えない (D-104)
        BackendError::TimedOut(_) => ErrorKind::OsError,
        // GetCursorPos と GetClipCursor (D-151) の 5 (画面のロックか別のデスクトップ)。名前は読んでいないので null (D-066)
        BackendError::DesktopUnavailable(_) => {
            return AppError::new(ErrorKind::DesktopUnavailable, e.to_string())
                .with_reason(reason::OTHER_DESKTOP)
                .with_detail(serde_json::json!({ "input_desktop": null }));
        }
    };
    AppError::new(kind, e.to_string())
}

/// 入力デスクトップの状態を、14 `desktop_unavailable` の失敗に写す (D-066、D-067)。使えるなら None。
/// 実行器と撮影 (`shot`) が共有する。`error.detail` は `{"input_desktop": 名前 か null}`。
/// ここでは進み具合 (D-065) を付けない。操作に入る前 (開始時) の失敗は何も送る前なので進み具合が無く、
/// 途中の撮影と focus のステップの直前の失敗には、実行器が他の途中の失敗と同じく進み具合を付ける
pub(crate) fn input_desktop_error(state: &InputDesktop) -> Option<AppError> {
    let (why, name, message) = match state {
        InputDesktop::Available => return None,
        InputDesktop::ScreenSaver { name } => (
            reason::SCREENSAVER,
            name,
            "スクリーンセーバーが動いているので何も送らない".to_string(),
        ),
        InputDesktop::Locked { name } => (
            reason::LOCKED,
            name,
            "画面がロックされているので何も送らない".to_string(),
        ),
        InputDesktop::Other { name } => (
            reason::OTHER_DESKTOP,
            name,
            format!(
                "入力デスクトップが自分のもの (Default) ではない (名前: {}) ので何も送らない。画面のロックか UAC など",
                name.as_deref().unwrap_or("読めない")
            ),
        ),
    };
    Some(
        AppError::new(ErrorKind::DesktopUnavailable, message)
            .with_reason(why)
            .with_detail(serde_json::json!({ "input_desktop": name })),
    )
}

/// 窓の判定 (`judge_window`) が設定の他に見るもの。実行器は `Ctx` から作り、`__focus-helper` の子は
/// 自分で集めて作る (D-138)
#[derive(Debug, Clone, Copy)]
pub struct WindowGuard<'a> {
    /// 届く先がこのハンドルのウィンドウなら送らない (ai-cu 自身の端末。D-045)
    pub self_hwnd: Option<usize>,
    /// 届く先がこの pid のウィンドウなら送らない (ai-cu を起動した側。D-055)
    pub host_pids: &'a [u32],
    /// ai-cu 自身が管理者権限で動いているか (UIPI の判定)
    pub self_elevated: bool,
    /// 次の手の文を選ぶ呼ばれ方 (D-056)
    pub surface: Surface,
}

/// 届く先 (または前面にする対象) が許可されたウィンドウか。`situation` は設定で拒否されたときの次の手。
/// 順は、自分の端末 (D-045)、起動した側 (D-055)、ゴースト (D-119)、設定の deny / allow、管理者権限。
/// 実行器のフォアグラウンドガードと `__focus-helper` の子が共有する (D-138)。`error.detail.window` は付けない
/// (付けるのは実行器の `check_window`)
pub fn judge_window(
    policy: &Policy,
    w: &WindowInfo,
    guard: &WindowGuard<'_>,
    place: &str,
    situation: Hint,
) -> Result<(), AppError> {
    let describe = || {
        format!(
            "{place}のウィンドウ (process={:?}, class={:?}, pid={})",
            w.process, w.class, w.pid
        )
    };
    // 自分の端末には、設定にかかわらず送らない (D-045)。設定の判定より先に見る
    if guard.self_hwnd == Some(w.hwnd) {
        return Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!("{} は ai-cu を動かしている端末なので送らない", describe()),
        )
        .with_hint(hint(Hint::SelfWindow, guard.surface)));
    }
    // ai-cu を起動した側 (親プロセスの連鎖) にも送らない (D-055)
    if guard.host_pids.contains(&w.pid) {
        return Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "{} は ai-cu を起動した側のウィンドウなので送らない",
                describe()
            ),
        )
        .with_hint(hint(Hint::HostWindow, guard.surface)));
    }
    // 応答しないアプリの代わりに OS が出すゴーストの窓には、設定にかかわらず送らない (D-119)。
    // 持ち主は OS のプロセスなので deny の設定に当たるとは限らず (名前が読めなければ deny.processes の層で
    // 断られる。D-145)、元のアプリは応答しないので届いても意味が無い
    // (ゴーストの閉じるボタンはアプリを強制終了する確認を出す)
    if is_ghost_window(w) {
        return Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "{} は、応答しないアプリの代わりに OS が出したゴーストの窓なので送らない",
                describe()
            ),
        )
        .with_hint(hint(situation, guard.surface)));
    }
    // rule と fix は Denied から写し、message の頭にウィンドウを足す (D-079)
    policy.check_window(w).map_err(|d| {
        let mut e = d.into_error(ErrorKind::ForegroundGuard);
        e.message = format!("{}: {}", describe(), e.message);
        e.with_hint(hint(situation, guard.surface))
    })?;
    match w.elevated {
        Some(true) if !guard.self_elevated => Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "{} は管理者権限で動いている。入力が届かず失敗も検出できない (UIPI) ので送らない",
                describe()
            ),
        )
        .with_hint(hint(Hint::Elevated, guard.surface))),
        None => Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!("{} の権限を確かめられないので送らない", describe()),
        )
        .with_hint(hint(Hint::Elevated, guard.surface))),
        _ => Ok(()),
    }
}

/// `focus` の前面化の直前の無操作の確認 (D-049 の判定を focus にも掛ける)。`capture.min_idle_ms` が 0 なら
/// 無操作を読まずに通す。読み取りの失敗は `backend_error`、足りなければ 10 `user_active`。
/// 実行器の `focus` と `__focus-helper` の子が共有する (D-138)
pub fn focus_idle_check(
    policy: &Policy,
    idle_ms: &dyn Fn() -> Result<u64, BackendError>,
    surface: Surface,
) -> Result<(), AppError> {
    match idle_refusal(policy, idle_ms, "前面にしない")? {
        Some((e, idle, min_idle)) => Err(e
            .with_detail(idle_detail(idle, min_idle))
            .with_hint(hint(Hint::FocusUserActive, surface))),
        None => Ok(()),
    }
}

/// 無操作の判定の核 (D-049、D-146)。`capture.min_idle_ms` が 0 なら無操作を読まずに `None`。読み取りの失敗は
/// `backend_error`。人が操作中なら、kind `UserActive` で「人が操作中なので{verb}」の文の誤りと、読んだ無操作と
/// 下限を返す。`error.detail` と hint は付けない (呼び手が付ける: focus は detail と hint、shot は何も、pixel は hint だけ)
pub(crate) fn idle_refusal(
    policy: &Policy,
    idle_ms: &dyn Fn() -> Result<u64, BackendError>,
    verb: &str,
) -> Result<Option<(AppError, u64, u64)>, AppError> {
    let min_idle = policy.capture_min_idle_ms();
    if min_idle == 0 {
        return Ok(None);
    }
    let idle = idle_ms().map_err(backend_error)?;
    if !user_active(idle, min_idle) {
        return Ok(None);
    }
    let e = AppError::new(
        ErrorKind::UserActive,
        format!(
            "人が操作中なので{verb} (最後の入力から {idle} ms。{min_idle} ms 以上の無操作が要る: capture.min_idle_ms)"
        ),
    );
    Ok(Some((e, idle, min_idle)))
}

/// 実行器が操作に入った後の失敗に、その時点の進み具合 (`RunReport` と `partial`) を付け、何か済んでいれば
/// hint の頭に実行済みの一文を足す (D-065)。元の hint は状況の hint か、呼ばれ方の既定の文
/// (`AppError::hint()` は CLI の既定を返すので使わない。MCP の結果に `ai-cu ...` が混ざる)。
/// 失敗した操作が repeat 2 以上の key のときだけ、送り終えた回数 (`batches_sent`) を `keys_sent` として
/// 進み具合と hint の頭に出す (D-168)。失敗した操作の番号はここで 1 回だけ求め、`keys_sent` の判定と hint の頭の両方に使う。
/// `released_keys` は key_down で押したままの間に止まったときだけ Some (後始末で離したキーの名前。D-189)。
/// そのとき進み具合に `released_keys` を足し、hint の頭 (実行済みの一文の前) に押したままが途切れた一文を置く
/// (理由を問わずこの 1 箇所で判定する)
fn with_progress(
    mut e: AppError,
    report: RunReport,
    partial: bool,
    key_repeats: &[u32],
    batches_sent: usize,
    released_keys: Option<&[String]>,
    surface: Surface,
) -> AppError {
    let executed = report.executed;
    let i = e.action_index.unwrap_or(executed);
    let keys_sent = (key_repeats.get(i).copied().unwrap_or(0) >= 2).then_some(batches_sent);
    let mut progress = serde_json::to_value(&report).expect("RunReport は JSON にできる");
    progress["partial"] = serde_json::json!(partial);
    if let Some(n) = keys_sent {
        progress["keys_sent"] = serde_json::json!(n);
    }
    let mut prefix = crate::hint::done_prefix(executed, partial, i, surface, keys_sent);
    if let Some(names) = released_keys {
        progress["released_keys"] = serde_json::json!(names);
        prefix = format!("{}{prefix}", crate::hint::held_keys_released_note(names));
    }
    if !prefix.is_empty() {
        let original = e
            .hint
            .clone()
            .unwrap_or_else(|| crate::hint::default_hint(e.kind, surface).to_string());
        e.hint = Some(format!("{prefix}{original}"));
    }
    e.with_progress(progress)
}

/// 押下中のキーとボタン、カーソルの予定位置。
#[derive(Debug, Default)]
struct State {
    held_buttons: Vec<Button>,
    held_keys: Vec<(u16, bool)>,
    held_units: Vec<u16>,
    /// 直前に自分が送った移動の始点と終点 (この線分から離れたら、利用者が動かしたとみなす)
    prev: Option<Point>,
    expected: Option<Point>,
    /// 束の頭でカーソルを戻して打ち消した、人の動きの足し込み (向きつき。D-240)。人のマウスの見張りは
    /// 「読んだカーソル + これ」で距離を測る。計画にある移動を送るか、見張りの基準を置き直すと 0 に戻る
    nudge: (i32, i32),
    /// `check_user_mouse` が最後に求めた、線分からの向きつきのずれ (px に丸めた値。`nudge` を含む。D-240)
    stray: (i32, i32),
    /// この実行で移動 (MoveTo) を含む束を送ったか。送った後のずれだけをカーソルの動く範囲への寄せと読む (D-151)
    sent_move: bool,
    /// この実行で最後に入力の束を送り終えた (`send` が Ok の直後の) 時計の時刻 (D-172)。後始末の束では更新しない。
    /// 同じ実行か、MCP では持ち越した前の呼び出しの時刻 (実行の始めに `OwnInputCarry` から取り込む。D-186)
    own_input_end_ms: Option<u64>,
    /// この実行で人の入力を見たか (D-172)。入力の束を送る直前の読みで、実行の前の `capture.min_idle_ms` の内
    /// (取り込んだ時刻があれば、その後の入力に限る。D-186) か、前の束の後に入力があった (または読めなかった) なら
    /// 立てる。立てば close・resize・minimize・restore・end_session の免除をしない
    human_input_seen: bool,
    /// この実行で入力の束を送ったか (D-186)。持ち越しの書き戻しと、最初の束の前の読みの判定に使う (時刻の比較では
    /// 同じミリ秒に送ったときに見落とすので、真偽で持つ)。後始末の束では立てない
    sent_own_batch: bool,
    /// 自分の minimize で前面が移った記録 (D-230)。MCP では前の呼び出しの記録も (実行の始めに `OwnInputCarry` から
    /// 取り込む)。その窓を戻したとき、起点の後に人の入力を見たときに消す
    own_minimize: Option<OwnMinimize>,
    /// `key_down` で押したままのキーがある間の、キーの束の届く先の pid (D-189)。押下を送ったキーの束のガードで
    /// 得た前面の pid で、押したままが無くなれば None。操作の中の固定 (D-100) の初期値にして、押している間は
    /// 操作をまたいで固定を延ばす。マウスの束 (押して保つ修飾クリック。D-181) では入れない
    hold_pid: Option<u32>,
    /// 人のマウスで止めるのは、ai-cu の枠が見えているときだけ (D-233)。待ちだけの実行 (`wait_only`) で、
    /// TUI からの実行 (`skip_lead`) でないとき真。`execute_checked` の頭で決める
    mouse_stop_needs_frame: bool,
}

/// 待ちだけの実行か (D-233): `on_error` が無く、手順が `wait`、`wait_for`、`wait_stable`、`wait_change` のものだけ。
/// 許可リストで書くので、新しい種類の手順は人のマウスで止める側に倒れる
fn wait_only(v: &crate::validate::Validation) -> bool {
    v.on_error.is_none()
        && v.plans.iter().flatten().all(|s| {
            matches!(
                s,
                Step::Sleep { .. } | Step::WaitFor { .. } | Step::WaitScreen { .. }
            )
        })
}

/// 束 `events` を送った後に押されたままのボタン。`held` は送る前に押されたままのボタン。
/// 実行器の数え (`State::apply`) と、パスワード欄の判定の点を決める純関数 (`password_mouse_checks`。D-149) が共有する
fn held_after(held: &[Button], events: &[InputEvent]) -> Vec<Button> {
    let mut out = held.to_vec();
    for e in events {
        match *e {
            InputEvent::Button { button, down: true } => out.push(button),
            InputEvent::Button {
                button,
                down: false,
            } => remove_one(&mut out, &button),
            _ => {}
        }
    }
    out
}

/// 手順の添字 `step` の束を送る前に、点 `point` の下の要素がパスワードの要素かを読む (D-149)。
/// `guard_first` は、読む前にその点のマウスのガードを別に試すか (束のガードがその点を見ないとき。ドロップの点)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MouseCheck {
    step: usize,
    point: Point,
    guard_first: bool,
}

/// 1 つの操作の手順から、パスワード欄の判定 (D-149) で読む束と点を決める。
/// - 右ボタンの押下を含むマウスの束 (右の click、double_click、修飾つき、右の drag の押下): その束の点 (押す点)。
///   束のガードが同じ点を見るので `guard_first` は偽
/// - 束の後に新しく押されたままになるボタン (drag の押下) があれば、それより後で最初にそのボタンを離すマウスの束の
///   点 (離す点 = ドロップの点) を、押下の束の前に読む。押下の束のガードはこの点を見ないので `guard_first` は真
/// - 同じ束に両方当たれば、右クリックの方を先に並べる。点の無い束 (今のカーソル位置) は読まない
/// - 押して保つ click の形 (`hold_click_shape`) では離す点を読まない (D-181)。押下と離しが別の束になっても、
///   保たない click と同じ判定 (右は押す点を読み、左と中は読まず断らない。D-149) にする。drag は `from` と `to`
///   が同じでも補間の移動の束が間に入るので、今までどおり離す点を読む
fn password_mouse_checks(steps: &[Step]) -> Vec<MouseCheck> {
    fn mouse_batch(s: &Step) -> Option<(Option<Point>, &[InputEvent])> {
        match s {
            Step::Batch {
                target: Target::Mouse { points },
                events,
            } => Some((points.first().copied(), events)),
            _ => None,
        }
    }
    let hold_click = hold_click_shape(steps);
    let mut out = Vec::new();
    let mut held: Vec<Button> = Vec::new();
    for (j, s) in steps.iter().enumerate() {
        let Some((first, events)) = mouse_batch(s) else {
            continue;
        };
        let after = held_after(&held, events);
        let right_down = events.iter().any(|e| {
            matches!(
                e,
                InputEvent::Button {
                    button: Button::Right,
                    down: true
                }
            )
        });
        if right_down && let Some(point) = first {
            out.push(MouseCheck {
                step: j,
                point,
                guard_first: false,
            });
        }
        // 新しく押されたままになったボタン (多重集合の差: after から held を 1 つずつ除く)
        let mut new = after.clone();
        for b in &held {
            remove_one(&mut new, b);
        }
        if hold_click {
            new.clear();
        }
        for b in new {
            let drop = steps[j + 1..].iter().find_map(|s| {
                let (first, events) = mouse_batch(s)?;
                events
                    .iter()
                    .any(
                        |e| matches!(*e, InputEvent::Button { button, down: false } if button == b),
                    )
                    .then_some(first)
            });
            if let Some(Some(point)) = drop {
                out.push(MouseCheck {
                    step: j,
                    point,
                    guard_first: true,
                });
            }
        }
        held = after;
    }
    out
}

/// 1 つの操作の手順が押して保つ click の形か (D-181)。形は「押下の束 → 待ち → 離しの束」で、
/// どちらもマウスの束で点が同じ、押下の束が新しくボタンを押したままにし、離しの束が移動を含まずにそのボタンを
/// 離す (押下と離しの間に移動の束が無い)。計画 (`plan::plan` の `Action::Click` の `hold_ms` が 1 以上) が作る形で、
/// パスワード欄の判定 (`password_mouse_checks`) と、押している最中の 7 の次の手 (`Ctx::hold_click`) が共有する。
/// drag は `from` と `to` が同じでも補間の移動の束が間に入るので、この形にならない。
/// 離しの束の後には待ちだけを許す: 実行器が受け取る手順には、次の操作が type・key・key_down・key_up なら
/// `plan::settle_before_next` の待ち (`CLICK_SETTLE_MS`) が末尾に足されている (validate が足す。D-059)
fn hold_click_shape(steps: &[Step]) -> bool {
    let [
        Step::Batch {
            target: Target::Mouse { points: press_at },
            events: press,
        },
        Step::Sleep { .. },
        Step::Batch {
            target: Target::Mouse { points: release_at },
            events: release,
        },
        rest @ ..,
    ] = steps
    else {
        return false;
    };
    let held = held_after(&[], press);
    rest.iter().all(|s| matches!(s, Step::Sleep { .. }))
        && !press_at.is_empty()
        && press_at == release_at
        && !held.is_empty()
        && !release
            .iter()
            .any(|e| matches!(e, InputEvent::MoveTo { .. }))
        && held_after(&held, release).is_empty()
}

/// 移動を含まないマウスの束を送る前に、カーソルを戻す点 (D-240)。ボタンとホイールは実際のカーソルの位置に
/// 届くので、ガードが判定した点 (束の最初の点) へ戻してから送る。点の無い束 (座標を省いた `scroll`) と、
/// 移動を含む束、キーの束は None
fn anchor_point(target: &Target, events: &[InputEvent]) -> Option<Point> {
    let Target::Mouse { points } = target else {
        return None;
    };
    if events
        .iter()
        .any(|e| matches!(e, InputEvent::MoveTo { .. }))
    {
        return None;
    }
    points.first().copied()
}

impl State {
    /// 人のマウスの見張りの基準を `at` に置き直す (None なら外す)。戻しの足し込みも 0 に戻す (D-240)
    fn watch_from(&mut self, at: Option<Point>) {
        self.prev = at;
        self.expected = at;
        self.nudge = (0, 0);
        self.stray = (0, 0);
    }

    /// close・resize・minimize・restore・end_session の無操作の判定で、自分の入力の後とみなす起点 (D-172)。同じ実行か、
    /// MCP では持ち越した前の呼び出しの時刻 (D-186)。人の入力を見た実行では None
    fn own_input_exemption(&self) -> Option<u64> {
        if self.human_input_seen {
            None
        } else {
            self.own_input_end_ms
        }
    }

    fn apply(&mut self, events: &[InputEvent]) {
        self.held_buttons = held_after(&self.held_buttons, events);
        for e in events {
            match *e {
                InputEvent::MoveTo { x, y } => {
                    self.prev = self.expected;
                    self.expected = Some(Point::new(x, y));
                    self.nudge = (0, 0);
                    self.sent_move = true;
                }
                InputEvent::Button { .. } => {}
                InputEvent::Key {
                    vk,
                    down: true,
                    extended,
                } => self.held_keys.push((vk, extended)),
                InputEvent::Key {
                    vk,
                    down: false,
                    extended,
                } => remove_one(&mut self.held_keys, &(vk, extended)),
                InputEvent::Unicode { unit, down: true } => self.held_units.push(unit),
                InputEvent::Unicode { unit, down: false } => {
                    remove_one(&mut self.held_units, &unit)
                }
                InputEvent::Wheel { .. } => {}
            }
        }
    }

    /// 送信が失敗したバッチの押下を、押したままかもしれないものとして記録する。
    /// `SendInput` は途中までしか挿入しないことがあり、何個入ったかは分からない。余計に離すのは無害。
    fn record_downs(&mut self, events: &[InputEvent]) {
        for e in events {
            match *e {
                InputEvent::Button { button, down: true }
                    if !self.held_buttons.contains(&button) =>
                {
                    self.held_buttons.push(button)
                }
                InputEvent::Key {
                    vk,
                    down: true,
                    extended,
                } if !self.held_keys.contains(&(vk, extended)) => {
                    self.held_keys.push((vk, extended))
                }
                InputEvent::Unicode { unit, down: true } if !self.held_units.contains(&unit) => {
                    self.held_units.push(unit)
                }
                _ => {}
            }
        }
    }

    /// 送信に失敗したバッチを記録する。押下は押したままかもしれないものとして、移動は届いたかもしれない
    /// ものとして扱う。バッチの点はすべてガードを通っているので、離す位置はバッチの最後の移動先にする
    /// (古い点へ戻ってから離すと、頼んでいないドラッグになる)。
    fn record_failed(&mut self, events: &[InputEvent]) {
        if let Some(p) = events.iter().rev().find_map(|e| match *e {
            InputEvent::MoveTo { x, y } => Some(Point::new(x, y)),
            _ => None,
        }) {
            self.prev = self.expected;
            self.expected = Some(p);
        }
        self.record_downs(events);
    }

    /// 押したままを解くためのバッチの列: 最後に確かめた点へ戻る / ボタンを離す / キーを離す。
    /// ボタンを押したまま止まった (ドラッグの途中など) ときは、利用者がカーソルを動かした先で離すと、
    /// 確かめていない場所にドロップしうる。最後にガードを通った点へ戻してから離す。
    /// ボタンを先に離すのは、押して保つ修飾キーつきの click (D-181) が保つ間に止められたとき、押下と同じ修飾の
    /// まま離しを届けるため (キーを先に離すと、修飾つきのクリックがただのクリックとして決まりうる)。
    /// 離す方向だけを送り、抑えのキー (0xE8) は送らない (D-137)。だから保つ Alt クリックの停止では Alt が抑え
    /// なしで離れる (限界。D-181)。
    /// 各バッチは別々に送り、1 つが拒否されても残りは送る。
    fn release_batches(&self) -> Vec<Vec<InputEvent>> {
        let mut out = Vec::new();
        if !self.held_buttons.is_empty() {
            if let Some(p) = self.expected {
                out.push(vec![InputEvent::move_to(p)]);
            }
            out.push(
                self.held_buttons
                    .iter()
                    .rev()
                    .map(|&button| InputEvent::Button {
                        button,
                        down: false,
                    })
                    .collect(),
            );
        }
        let mut keys = Vec::new();
        for &(vk, extended) in self.held_keys.iter().rev() {
            keys.push(InputEvent::Key {
                vk,
                down: false,
                extended,
            });
        }
        for &unit in self.held_units.iter().rev() {
            keys.push(InputEvent::Unicode { unit, down: false });
        }
        if !keys.is_empty() {
            out.push(keys);
        }
        out
    }
}

fn remove_one<T: PartialEq>(v: &mut Vec<T>, x: &T) {
    if let Some(pos) = v.iter().rposition(|y| y == x) {
        v.remove(pos);
    }
}

pub struct Executor<'a> {
    pub policy: &'a Policy,
    pub sink: &'a mut dyn InputSink,
    pub desktop: &'a dyn Desktop,
    pub clock: &'a mut dyn Clock,
    pub stops: &'a mut StopSet,
    pub images: &'a mut dyn ImageWriter,
    /// 画面の縁の枠と予告の音 (D-093)。枠の装置を持たない経路は `NoIndicator`
    pub indicator: &'a mut dyn Indicator,
    /// プロセスをまたいだ入力の排他 (D-113)。錠の装置を持たない経路は `NoInputLock`
    pub input_lock: &'a mut dyn InputLock,
    /// 実行をまたいで持ち越す自分の入力の記録 (D-186) と自分の minimize で前面が移った記録 (D-230)。
    /// MCP の常駐だけが Some を渡す。CLI と TUI は None
    /// (同じ実行の中だけで見る。D-172)。実行の始めに取り込み、終わりに書き戻す (`execute_after`)
    pub carry: Option<&'a mut OwnInputCarry>,
}

/// 1 回の実行の呼ばれ方 (`execute_on` の引数。D-093 でまとめた)
#[derive(Debug, Clone, Copy)]
pub struct ExecOptions<'w> {
    /// 届く先がこのウィンドウなら送らない (TUI の自分の端末。D-045)
    pub self_window: Option<&'w WindowInfo>,
    /// ai-cu を起動した側のプロセス (D-055)
    pub host_pids: &'w [u32],
    /// 失敗の次の手 (hint) の文を選ぶ呼ばれ方 (D-056)
    pub surface: Surface,
    /// 実行の後に枠を残す時間 (ミリ秒)。止められた実行の後は 0 にする (D-093)
    pub linger_ms: u64,
    /// 予告の間を省く (TUI。枠は出す。D-093)。待ちだけの実行でも、枠の見え方によらず人のマウスで止める (D-233)
    pub skip_lead: bool,
}

/// `execute_checked` から `execute_after` へ返す枠の後始末の印 (D-093、D-158)
#[derive(Debug, Default)]
struct Cleanup {
    /// 枠を出して自分で解いた (外で解き直さない)
    frame_released: bool,
    /// 操作に入った後の経路が、人か停止要因に止められて終わった (元の失敗か、on_error の 1 枚の撮影の停止)
    stopped_after: bool,
}

/// 前面の待ちの打ち直し (`Executor::execute_foreground_wait`。D-248) で、前の回までに待った長さと、確かめた回数。
/// 打ち直しでない実行では 0
#[derive(Debug, Clone, Copy, Default)]
struct WaitBefore {
    elapsed_ms: u64,
    checks: usize,
}

struct Ctx<'h> {
    screen: Rect,
    /// 入力の届く先の指定 (操作列の `target`。D-226)。None なら見ない
    target: Option<&'h InputTarget>,
    start_ms: u64,
    /// 打ち直しの前の回までの分 (D-248)。結果の長さと回数に足す (時間の上限には足さない)
    before: WaitBefore,
    self_elevated: bool,
    /// 届く先がこのハンドルのウィンドウなら送らない (ai-cu 自身の端末。D-045)
    self_hwnd: Option<usize>,
    /// 届く先がこの pid のウィンドウなら送らない (ai-cu を起動した側。D-055)
    host_pids: &'h [u32],
    /// 次の手の文を選ぶ呼ばれ方 (D-056)
    surface: Surface,
    executed: usize,
    /// 今の操作 (plans の 1 要素) の副作用 (入力のバッチ、前面化の依頼、WM_CLOSE、サインアウトの知らせ) を一部でも起こしたか (D-065)。
    /// 各操作の頭で false にする
    partial: bool,
    /// 今の操作で送り終えた入力の束の数 (D-168)。各操作の頭で 0 にする。repeat の key の `keys_sent` に使う
    batches_sent: usize,
    /// 今の操作が押して保つ click の形か (`hold_click_shape`。D-181)。各操作の頭で決める。真なら、押している最中の
    /// 7 の次の手を drag の途中の文 (`DragGuardMidway`) に置き換えない (押している最中の判定そのものは変えない)
    hold_click: bool,
    shots: Vec<ShotInfo>,
    focused: Vec<FocusInfo>,
    typed_into: Vec<TypedInto>,
    closed: Vec<CloseInfo>,
    waited: Vec<WaitInfo>,
    resized: Vec<ResizeInfo>,
    minimized: Vec<ShowInfo>,
    restored: Vec<ShowInfo>,
    end_session: Vec<EndSessionInfo>,
    clipboard: Vec<ClipboardInfo>,
    /// run の残りの `trace` の名前の文字数 (始めは `MAX_TRACE_CHARS`)。trace つきの wait_for が記録を返すたびに、
    /// 残した件の名前の文字数を引く (D-169)
    trace_chars_left: usize,
    /// run の残りの `trace` の件の数 (始めは `MAX_TRACE_ENTRIES_PER_RUN`。引き方は `trace_chars_left` と同じ。D-169)
    trace_entries_left: usize,
}

impl Ctx<'_> {
    /// その時点の進み具合 (成功の結果と同じ形)
    fn report(&mut self, now_ms: u64) -> RunReport {
        RunReport {
            executed: self.executed,
            screenshots: std::mem::take(&mut self.shots),
            focused: std::mem::take(&mut self.focused),
            typed_into: std::mem::take(&mut self.typed_into),
            closed: std::mem::take(&mut self.closed),
            waited: std::mem::take(&mut self.waited),
            resized: std::mem::take(&mut self.resized),
            minimized: std::mem::take(&mut self.minimized),
            restored: std::mem::take(&mut self.restored),
            end_session: std::mem::take(&mut self.end_session),
            clipboard: std::mem::take(&mut self.clipboard),
            elapsed_ms: self.before.elapsed_ms + now_ms.saturating_sub(self.start_ms),
            error_shot: None,
            watch_responding: None,
        }
    }
}

/// キーの束を送る前のフォーカスの確かめ (`recheck_after_password_read`) が、要素の種類・名前・automation_id を
/// 読んだか (D-246)
enum FocusCheck {
    /// 頼まなかった (結果に件を作らない)
    NotAsked,
    /// 読んだ。None は分からなかった (件の `element` を `null` にする)
    Read(Option<FocusedElement>),
}

/// パスワード欄で断るときの次の手と補足、時間切れで断るときの文の差し込み (`check_password`)
struct PasswordRefusal<'a> {
    hint: Hint,
    detail: serde_json::Value,
    /// 時間切れの文の「…断った」の前 (キーは「ここから先を送らずに」、マウスは「押さずに」)
    refused: &'a str,
}

/// `resize` の指定 (`Step::Resize` のフィールドの借用。D-150)
struct ResizeSpec<'a> {
    process: &'a str,
    title: Option<&'a str>,
    /// `windows` の hwnd での名指し (D-180)
    hwnd: Option<u64>,
    width: u32,
    height: u32,
    logical: bool,
    area: ResizeArea,
}

/// `minimize` と `restore` の名指し (`Step::Minimize` / `Step::Restore` のフィールドの借用。D-182)
struct NamedTarget<'a> {
    process: &'a str,
    title: Option<&'a str>,
    /// `windows` の hwnd での名指し (D-180)
    hwnd: Option<u64>,
}

/// `end_session` の指定 (`Step::EndSession` のフィールドの借用。D-252)
struct EndSessionSpec<'a> {
    process: &'a str,
    hwnd: u64,
    cancel: bool,
    timeout_ms: u64,
}

/// 設定にかかわらず、サインアウトの知らせを送らないプロセスか (D-252)。`windows` は同じプロセスの最上位の窓すべて。
/// 送らないなら、断る文に入れる理由を返す
fn refused_process(windows: &[WindowInfo], self_hwnd: Option<usize>) -> Option<&'static str> {
    if windows.iter().any(|w| self_hwnd == Some(w.hwnd)) {
        return Some("ai-cu を動かしている端末の窓を持つプロセス");
    }
    // 終わると、デスクトップとタスクバーが消える
    if windows.iter().any(|w| {
        ["progman", "shell_traywnd"].contains(&crate::config::normalize_class(&w.class).as_str())
    }) {
        return Some("Windows のシェル (デスクトップとタスクバー)");
    }
    // いくつものストアアプリの枠を持つので、名指しと違うアプリに及ぶ
    if windows
        .iter()
        .any(|w| normalize_process(&w.process) == "applicationframehost")
    {
        return Some("いくつものストアアプリの窓の枠を持つプロセス (ApplicationFrameHost)");
    }
    None
}

/// 論理の大きさを物理に換算する (D-150)。四捨五入 `(v * dpi + 48) / 96`。u64 で計算するので溢れない
fn logical_to_physical(v: u32, dpi: u32) -> u64 {
    (u64::from(v) * u64::from(dpi) + 48) / 96
}

/// `resize` の基準の矩形 (`client` は中身、`frame` は DWM の枠。D-150)
fn resize_basis(g: &crate::device::WindowGeometry, area: ResizeArea) -> Rect {
    match area {
        ResizeArea::Client => g.client,
        ResizeArea::Frame => g.frame,
    }
}

/// `wait_for` の条件 (`Step::WaitFor` のフィールドの借用。D-068)
struct WaitSpec<'a> {
    process: &'a str,
    title: Option<&'a str>,
    /// `windows` の hwnd での名指し (D-180)。absent ならその窓が無くなるまで
    hwnd: Option<u64>,
    element: Option<&'a ElementFilter>,
    text: Option<&'a str>,
    absent: bool,
    /// 対象の窓が前面になるまで (absent なら前面でなくなるまで) 待つ。待つ間は人のマウスで止めない (D-167)
    foreground: bool,
    /// `foreground` に重ねて、ai-cu を起動した側の窓が前面でも満たす (D-199)
    or_host: bool,
    /// 待つ間、名前がどれかを含む要素の名前の移り変わりを記録する (D-169)
    trace: Option<&'a [String]>,
    /// 終わりの条件なしで `timeout_ms` まで `trace` を記録し、成功で返す (D-211)
    observe: bool,
    timeout_ms: u64,
}

impl WaitSpec<'_> {
    /// 失敗の message に書く条件 (None の項目は省く)
    fn describe(&self) -> String {
        let mut s = format!("process={:?}", self.process);
        if let Some(t) = self.title {
            s.push_str(&format!(", title={t:?}"));
        }
        s.push_str(&hwnd_shown(self.hwnd));
        if let Some(f) = self.element {
            let mut parts = Vec::new();
            if let Some(n) = &f.name {
                parts.push(format!("name={n:?}"));
            }
            if let Some(x) = &f.name_exact {
                parts.push(format!("name_exact={x:?}"));
            }
            if let Some(t) = &f.control_type {
                parts.push(format!("type={t:?}"));
            }
            s.push_str(&format!(", element={{{}}}", parts.join(", ")));
        }
        if let Some(t) = self.text {
            s.push_str(&format!(", text={t:?}"));
        }
        if self.foreground {
            s.push_str(", foreground=true");
        }
        if self.or_host {
            s.push_str(", or_host=true");
        }
        if let Some(t) = self.trace {
            s.push_str(&format!(", trace={t:?}"));
        }
        if self.observe {
            s.push_str(", observe=true");
        }
        s.push_str(&format!(", absent={}", self.absent));
        s
    }

    /// 対象のウィンドウの表示 (`find` / `text` と同じ形)
    fn shown(&self) -> String {
        target_shown(self.process, self.title, self.hwnd)
    }
}

/// 画面の待ちの条件 (`Step::WaitScreen` のフィールドの借用。D-081)。screenshot の settle も同じ形で使う
struct ScreenSpec<'a> {
    rect: Option<Rect>,
    window: Option<&'a WindowTarget>,
    until: Until,
    threshold: f64,
    timeout_ms: u64,
}

/// `watch_screen` の結果 (D-081)。満たされたか時間切れかと、最後に撮ったもの
struct ScreenWatch {
    met: bool,
    /// 撮った回数 (最初の撮影を含む)
    checks: usize,
    elapsed_ms: u64,
    /// 最後に撮った矩形と、そのときのウィンドウ (`window` で待ったとき)
    rect: Rect,
    window: Option<WindowInfo>,
    /// 最後の比較の差 (stable は直前との差、change は基準との差)。比べる前に終わったなら None
    last_diff: Option<f64>,
    /// 最後に撮った縮尺を掛ける前の画像 (screenshot の settle はこれを保存する。撮り直さない)
    frame: Image,
}

/// screenshot の 1 回分 (`Step::Capture` のフィールドの借用。D-053、D-072、D-081)
struct CaptureSpec<'a> {
    rect: Option<Rect>,
    window: Option<&'a WindowTarget>,
    scale: f64,
    max_edge: Option<u32>,
    path: &'a str,
    settle: Option<Settle>,
}

/// 差の割合を小数第 4 位で丸める (D-081。結果の `changed_ratio` と `last_changed_ratio`)
fn round_ratio(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// `wait_for` の 1 回の判定の結果 (D-068)。`unmet` は、満たされていなければ無かった (absent ならまだあった) 段
struct WaitObservation {
    present: bool,
    /// `"window"` | `"foreground"` | `"element"` | `"text"`
    unmet: &'static str,
    /// この判定で見たウィンドウ (無ければ None)
    window: Option<TopWindow>,
    /// 「ある」で満たされたときの要素 (要素か文字列の条件のときだけ)
    element: Option<UiElement>,
    /// 文字列の条件で、文字列を持つ要素が無かったときに、一致したが値を持たなかった要素の数
    /// (`Elements::textless` の写し。文字列を持つ要素があったときと他の条件では 0。D-154)
    textless: usize,
    /// 要素だけの条件の判定の読み (`limit: 1`) の `truncated` の写し: 合う要素がほかにもある (D-195)。
    /// ほかの条件と、読んでいない回では false
    more: bool,
    /// 要素だけの条件の判定の読みの `skipped` の写し (読めずに飛ばした要素の数。D-195)。ほかの条件では 0
    skipped: usize,
    /// 前面の段で満たした側 (対象なら Target、`or_host` で起動した側なら Host。D-199)。前面の段でない回と、
    /// 満たされなかった回は None
    front: Option<WaitFront>,
}

/// 前面の待ちの 1 回分の操作列を作る (D-248)。返す操作列は `timeout_ms` だけが `script` と違い、値は
/// `foreground_round_ms`。`script` は、操作が `foreground: true` の `wait_for` 1 つだけで、`trace` と `observe` と
/// 最上位の `on_error`・`target`・`watch_responding` を使わないもの。違えば `Internal` (1 回分ごとに切れる記録や、
/// 時間切れのたびの撮影を持つ操作列は打ち直せない)
pub fn foreground_wait_round(
    script: &Script,
    policy: &Policy,
    left_ms: u64,
) -> Result<Script, AppError> {
    let mut round = script.clone();
    if let Script {
        version: _,
        actions,
        on_error: None,
        target: None,
        watch_responding: None,
    } = &mut round
        && let [
            Action::WaitFor {
                foreground: true,
                trace: None,
                observe: false,
                timeout_ms,
                ..
            },
        ] = actions.as_mut_slice()
    {
        *timeout_ms = foreground_round_ms(policy, left_ms);
        return Ok(round);
    }
    Err(AppError::new(
        ErrorKind::Internal,
        "打ち直せるのは、foreground の wait_for 1 つだけの操作列 (trace、observe、on_error、target、watch_responding は無し)",
    ))
}

/// 前面の待ちの 1 回分の長さ (D-248): 1 つの待ちの上限と、設定の上限から実行の余裕を引いた値の小さい方で、
/// 残り `left_ms` を超えない。設定の上限が確かめる間隔 (`WAIT_FOR_POLL_MS`) より短いときは間隔まで上げる。
/// 休まずに打ち直す輪にせず、検証に 4 で断らせるため
fn foreground_round_ms(policy: &Policy, left_ms: u64) -> u64 {
    MAX_SINGLE_WAIT_MS
        .min(wait_cap_ms(policy.max_duration_ms()))
        .max(WAIT_FOR_POLL_MS)
        .min(left_ms)
}

/// 前面の段の時間切れ (15 で `unmet` が `foreground`) なら、確かめた回数 (`detail.checks`)。ほかの失敗は None (D-248)
fn foreground_timeout_checks(e: &AppError) -> Option<usize> {
    let detail = e.detail.as_deref()?;
    if e.kind != ErrorKind::WaitTimeout || detail["unmet"] != "foreground" {
        return None;
    }
    usize::try_from(detail["checks"].as_u64()?).ok()
}

impl Executor<'_> {
    pub fn execute(&mut self, script: &Script) -> Result<RunReport, AppError> {
        self.execute_excluding(script, None)
    }

    /// `self_window` を渡すと、入力が届く先 (キーは前面、マウスは座標の下) がそのウィンドウのときは、
    /// 設定にかかわらずフォアグラウンドガードで拒否する。TUI からの実行で、自分の端末に送らないために使う (D-045)。
    pub fn execute_excluding(
        &mut self,
        script: &Script,
        self_window: Option<&WindowInfo>,
    ) -> Result<RunReport, AppError> {
        self.execute_with(script, self_window, &[])
    }

    /// `execute_excluding` に加えて、`host_pids` (ai-cu を起動した側のプロセス。D-055) のウィンドウも、
    /// 入力の届く先、`focus` の対象、`screenshot` の `window` の対象から除外する。
    pub fn execute_with(
        &mut self,
        script: &Script,
        self_window: Option<&WindowInfo>,
        host_pids: &[u32],
    ) -> Result<RunReport, AppError> {
        self.execute_on(
            script,
            &ExecOptions {
                self_window,
                host_pids,
                surface: Surface::Cli,
                linger_ms: 0,
                skip_lead: false,
            },
        )
    }

    /// `execute_with` に加えて、失敗の次の手 (hint) の文を `opts.surface` (CLI か MCP か) で選び (D-056)、
    /// 画面を変える操作の前に枠と予告の間を入れる (D-093。残す時間と予告の省略は `opts`)。
    /// 判定と送るものは `surface` に依らない。
    /// 画面を変える操作 (入力のバッチ、focus、close、resize、minimize、restore、clipboard、end_session) を含む実行は、検証の後で入力の錠 (別の ai-cu との排他) を取ってから
    /// 操作の前の判定に進み、成否によらず終わりに解く (D-113)
    pub fn execute_on(
        &mut self,
        script: &Script,
        opts: &ExecOptions<'_>,
    ) -> Result<RunReport, AppError> {
        self.execute_after(script, opts, WaitBefore::default())
    }

    /// 前面の待ちだけの操作列を、時間切れになっても合計 `total_ms` まで打ち直し、1 つの長い待ちとして返す (D-248)。
    /// 受ける `script` は `foreground_wait_round` と同じで、その `timeout_ms` は使わない。
    /// 1 回分は `execute_on` と同じ検証と時間の上限 (`limits.max_duration_ms`) を通る。打ち直すのは前面の段の
    /// 時間切れだけで、窓が無い・最小化の 15、拒否、読みの失敗、停止の要求はその場で返す。
    /// 例外は、1 回分の時間の上限を超えただけの 6 (`AppError::past_deadline`)。時計は PC のスリープの間も進むので、
    /// スリープを挟むと起きた直後に超える。上限は 1 回分を区切るためのもので、読むだけの待ちでは人が止めたという
    /// 意味を持たないので、合計まで続きを待つ (利用者の決定)。その回に確かめた回数は残らず、`checks` に入らない。
    /// 停止の要求 (目印のファイルなど) はここでは見ない。次の回の頭の `check_stop` が時間の上限より先に見て 6 にする。
    /// 区切った回の終わりが遅れて合計を過ぎていたら、待たずに 1 回だけ確かめて返す
    pub fn execute_foreground_wait(
        &mut self,
        script: &Script,
        opts: &ExecOptions<'_>,
        total_ms: u64,
    ) -> Result<RunReport, AppError> {
        let start = self.clock.now_ms();
        let mut before = WaitBefore::default();
        loop {
            let left = total_ms.saturating_sub(before.elapsed_ms);
            let round_ms = foreground_round_ms(self.policy, left);
            let round = foreground_wait_round(script, self.policy, left)?;
            let e = match self.execute_after(&round, opts, before) {
                Ok(report) => return Ok(report),
                Err(e) => e,
            };
            // 残りをまるごと待つ回の時間切れだけが、合計の時間切れ。設定の上限で区切った回の終わりが遅れて合計を
            // 越えたときは、残り 0 の回で 1 回だけ確かめて返す (指定より短い長さを報告しない)
            let checks = match foreground_timeout_checks(&e) {
                Some(n) if round_ms < left => n,
                // 1 回分の時間の上限を超えただけ (PC のスリープ)。その回の回数は残らない
                None if e.past_deadline && left > 0 => before.checks,
                _ => return Err(e),
            };
            before = WaitBefore {
                elapsed_ms: self.clock.now_ms().saturating_sub(start),
                checks,
            };
        }
    }

    /// `execute_on` の本体。`before` は前面の待ちの打ち直しで前の回までに待った分 (D-248。ほかの実行では 0) で、
    /// 結果の長さと回数に足す
    fn execute_after(
        &mut self,
        script: &Script,
        opts: &ExecOptions<'_>,
        before: WaitBefore,
    ) -> Result<RunReport, AppError> {
        let screen = self.desktop.virtual_screen().map_err(backend_error)?;
        let v = validate(script, self.policy, Some(screen));
        if let Some(e) = validation_error(&v) {
            return Err(e);
        }
        // clipboard は画面を変えないが、人の環境 (クリップボード) を変えるので仲間に入れる: 錠で別の ai-cu の
        // [clipboard, key ctrl+v] の間に割り込まず、枠で予告する (D-157)
        let changes_screen = v.plans.iter().flatten().any(|s| {
            matches!(
                s,
                Step::Batch { .. }
                    | Step::Focus { .. }
                    | Step::Close { .. }
                    | Step::Resize { .. }
                    | Step::Minimize { .. }
                    | Step::Restore { .. }
                    | Step::Clipboard { .. }
                    | Step::EndSession { .. }
            )
        });
        // 内側が枠を自分で解いたか、操作の後に止められたか (枠の後始末を 1 回にする)
        let mut cleanup = Cleanup::default();
        // 実行の状態は、持ち越しの取り込みと書き戻しをどの出口でも通すようにここで持つ (D-186)
        let mut state = State::default();
        // 持ち越し (前の呼び出しの自分の入力の時刻) は、その実行が人の入力を見ていないときだけ取り込む。
        // 見ていれば取り込まず、D-172 のとおり最初の束の前に `user_active` で見る (D-186)。
        // 自分の minimize の記録は人の入力を見たかによらず取り込む (起点の後の入力の有無は使うときに見る。D-230)
        if let Some(carry) = self.carry.as_deref() {
            state.own_minimize = carry.own_minimize;
            if !carry.human_input_seen {
                state.own_input_end_ms = carry.end_ms;
            }
        }
        let result = if changes_screen {
            match self.acquire_input_lock(opts.surface) {
                Ok(waited) => {
                    let r = self.execute_checked(
                        screen,
                        &v,
                        script,
                        opts,
                        before,
                        true,
                        waited,
                        &mut state,
                        &mut cleanup,
                    );
                    // 押したままのキーとボタンを離し、枠を解いた後に解く (成否によらず)
                    self.input_lock.release();
                    r
                }
                // 錠の待ちの 6、16、8。枠は出していない
                Err(e) => Err(e),
            }
        } else {
            self.execute_checked(
                screen,
                &v,
                script,
                opts,
                before,
                false,
                false,
                &mut state,
                &mut cleanup,
            )
        };
        // 止められた実行の後は枠を残さない。枠を出していない実行 (読み取りの wait_for、画面を変えない run、錠の待ちの 6) でも、
        // 前の呼び出しが残した自分の枠を消す (次の入力が予告と人の入力の判定を省かないように。D-093、D-107、D-113)。
        // 操作の後の止められ方 (on_error の 1 枚の撮影の停止を含む。D-158) は `cleanup.stopped_after` が持ち、
        // 操作に入る前の失敗 (錠の待ち、予告の間など) は result で見る
        let stopped =
            cleanup.stopped_after || result.as_ref().is_err_and(AppError::stopped_by_user);
        if !cleanup.frame_released && stopped {
            self.indicator.release(0);
        }
        if let Some(carry) = self.carry.as_deref_mut() {
            write_back_carry(carry, &state, stopped);
        }
        result
    }

    /// 入力の錠を取る (D-113)。待たずに試し、取れなければ `STOP_POLL_MS` 眠って停止要因 (目印、取り消し) を見て
    /// 試し直す (止まれば 6)。マウスの移動は見ない (待つ間に動かしているのは前の ai-cu)。始めから
    /// `INPUT_LOCK_WAIT_MS` 以上たっても取れなければ、何も送らずに 16 (`input_busy`)。試みの失敗は `backend_error` (8)。
    /// 戻り値は待ったか (最初の試みで取れなかったか)
    fn acquire_input_lock(&mut self, surface: Surface) -> Result<bool, AppError> {
        let start = self.clock.now_ms();
        let mut waited = false;
        loop {
            if self.input_lock.try_acquire().map_err(backend_error)? {
                return Ok(waited);
            }
            waited = true;
            let elapsed = self.clock.now_ms().saturating_sub(start);
            if elapsed >= INPUT_LOCK_WAIT_MS {
                return Err(AppError::new(
                    ErrorKind::InputBusy,
                    format!(
                        "別の ai-cu の画面の操作か、人が開いている TUI が {} 秒たっても錠を解かないので、何も送らずに止めた",
                        INPUT_LOCK_WAIT_MS / 1000
                    ),
                )
                .with_detail(serde_json::json!({ "waited_ms": elapsed }))
                .with_hint(crate::hint::default_hint(ErrorKind::InputBusy, surface)));
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            if let Some(r) = self.stops.poll() {
                return Err(Self::stopped(r));
            }
        }
    }

    /// `execute_after` の本体 (検証の後、錠を取った後): 操作の前の判定、枠と予告の間、操作の実行、押したままを離す、
    /// 枠を解く。`script` から読むのは届く先の指定 (`target`。D-226) と見張る窓 (`watch_responding`。D-245) だけで、
    /// 操作は検証の結果 `v` の計画から実行する。`changes_screen` は画面を変える操作を含むか
    /// (`execute_after` が検証の直後に決める)、`waited` は錠を待ったか (待った実行は予告の間を縮めない。D-113)。枠を出して自分で解いたら `cleanup.frame_released` を、
    /// 操作に入った後に止められて終わったら (on_error の 1 枚の撮影の停止を含む。D-158) `cleanup.stopped_after` を真にする。
    /// `state` は `execute_after` が持ち越しを取り込んで渡し、終わりに書き戻す (どの出口でも通すため。D-186)。
    /// `before` は打ち直しの前の回までの分 (`Ctx::before`。D-248)
    #[allow(clippy::too_many_arguments)]
    fn execute_checked(
        &mut self,
        screen: Rect,
        v: &crate::validate::Validation,
        script: &Script,
        opts: &ExecOptions<'_>,
        before: WaitBefore,
        changes_screen: bool,
        waited: bool,
        state: &mut State,
        cleanup: &mut Cleanup,
    ) -> Result<RunReport, AppError> {
        let ExecOptions {
            self_window,
            host_pids,
            surface,
            linger_ms,
            skip_lead,
        } = *opts;
        // 待ちだけの実行は、枠が見えているときだけ人のマウスで止める。TUI は「止めるにはマウスを大きく動かす」と
        // 人に約束しているので、枠が無くても止める (D-233)
        state.mouse_stop_needs_frame = wait_only(v) && !skip_lead;
        // 操作に入る前の読み取りの判定 (D-066)。順は ロック・セーバー (14) → 押されたままのキー (10) → カーソル。
        // ここの失敗は何も送る前なので、進み具合 (D-065) は付けない。入力デスクトップの判定は、途中の撮影と
        // focus と restore のステップの直前にも同じ関数で通す (run_plans。D-067、D-182)
        let steps = || v.plans.iter().flatten();
        // 画面の待ち (D-081) は撮影の仲間: ロック中に走らせるとロック画面を撮り続けて落ち着いたと返る。
        // restore は前面を読んで判定するので、ロック中は待てる 14 にする (前面が読めず front_elsewhere の誤った理由にしない。D-182)
        let needs_desktop = steps().any(|s| {
            matches!(
                s,
                Step::Batch { .. }
                    | Step::Focus { .. }
                    | Step::Restore { .. }
                    | Step::Capture { .. }
                    | Step::WaitScreen { .. }
            )
        });
        if needs_desktop {
            self.check_input_desktop()?;
        }
        if has_input(steps()) {
            // 実行の最初に 1 回だけ (バッチごとに見ると、drag や key の組み合わせで自分の押下に引っかかる)
            self.check_keys_held(surface)?;
        }
        match self.desktop.cursor_pos() {
            Ok(cursor) => {
                state.watch_from(Some(cursor));
            }
            // close、resize、minimize、clipboard、end_session、wait、wait_for だけの操作列は、入力デスクトップが使えない (ロック中) ときもマウスの監視なしで進む。
            // 読めるようになったら check_stop が監視を始める (D-066、D-068)
            Err(BackendError::DesktopUnavailable(_)) if !needs_desktop => {}
            Err(e) => return Err(backend_error(e)),
        }
        // 応答を見張る窓 (D-245) は、枠を出す前に 1 回だけ探す。無ければ何も送らずに断る
        let watched = match &script.watch_responding {
            Some(spec) => Some((spec, self.resolve_watched_window(spec, opts)?)),
            None => None,
        };
        // 枠と予告の間 (D-093)。画面を変える操作 (入力のバッチ、focus、close、resize、minimize、restore、clipboard、end_session) があり、始めのカーソルが読めた
        // (マウスの監視がある) ときだけ。ロック中に監視なしで始まる close や resize や minimize や clipboard や end_session だけの操作列では出さない
        let shown = changes_screen && self.policy.indicator_enabled() && state.prev.is_some();
        if shown {
            let lead_ms = self.policy.indicator_lead_ms();
            // 錠を待った実行は、枠の経過でも TUI (skip_lead。カウントダウンは待ちより前に終わっている) でも縮めず、
            // lead_ms をまるごと待つ (D-113)。待っていなければ、TUI は待たず、ほかは枠 (自分のも他の ai-cu のも) が
            // 出てからの経過の分だけ縮める。lead_ms が 0 なら枠を読まない。TUI は開いている間錠を持つので、
            // TUI の中の実行が錠を待つ (waited かつ skip_lead) ことは D-147 の後は起きない。守りとして残す
            let wait_ms = if waited {
                lead_ms
            } else if skip_lead || lead_ms == 0 {
                0
            } else {
                let shown_for = self.indicator.shown_for_ms().unwrap_or(0);
                lead_ms - lead_ms.min(shown_for)
            };
            // 静かにならなければ諦める時刻 (予告に入ってからの経過。D-184): wait_ms + 延び。延びは寄せた後の
            // lead_max_ms と lead_ms の差で、縮んだ予告にも同じ延びを与える。ここで 1 回だけ計算し、枠の期限と
            // 予告の間の両方に使う (待たないなら 0)
            let give_up_ms = if wait_ms == 0 {
                0
            } else {
                let extra = self.policy.indicator_lead_max_ms().saturating_sub(lead_ms);
                wait_ms.saturating_add(extra)
            };
            let deadline = give_up_ms
                .saturating_add(self.policy.max_duration_ms())
                .saturating_add(linger_ms)
                .saturating_add(OVERLAY_DEADLINE_MARGIN_MS);
            self.indicator.show(deadline);
            if wait_ms > 0 {
                if self.policy.indicator_sound() {
                    self.indicator.beep();
                }
                // 予告の間の失敗 (6、10。keys_held の 10 を含む) は何も送る前なので、進み具合 (D-065) を付けない。
                // 枠は種類によらず残さない (残すと次の呼び出しが予告と静かさの判定を省き、人が離した直後に動ける。D-184)
                let input = has_input(steps());
                if let Err(e) = self.lead(wait_ms, give_up_ms, lead_ms, input, state, surface) {
                    self.indicator.release(0);
                    cleanup.frame_released = true;
                    return Err(e);
                }
            }
        }
        // 時間の上限 (`limits.max_duration_ms`) と結果の `elapsed_ms` は予告の間の後から数える (D-093)
        let mut ctx = Ctx {
            screen,
            target: script.target.as_ref(),
            start_ms: self.clock.now_ms(),
            before,
            self_elevated: self.desktop.self_elevated(),
            self_hwnd: self_window.map(|w| w.hwnd),
            host_pids,
            surface,
            executed: 0,
            partial: false,
            batches_sent: 0,
            hold_click: false,
            shots: Vec::new(),
            focused: Vec::new(),
            typed_into: Vec::new(),
            closed: Vec::new(),
            waited: Vec::new(),
            resized: Vec::new(),
            minimized: Vec::new(),
            restored: Vec::new(),
            end_session: Vec::new(),
            clipboard: Vec::new(),
            trace_chars_left: MAX_TRACE_CHARS,
            trace_entries_left: MAX_TRACE_ENTRIES_PER_RUN,
        };
        // 窓の応答の見張りを始める (D-245)。起点は ctx の start_ms とそろえる。始められなければ操作に入る前の失敗なので、
        // 予告の間の失敗と同じく、枠を残さず、進み具合 (D-065) も on_error の 1 枚 (D-158) も付けない
        let watching = match watched {
            Some((spec, w)) => {
                match self
                    .desktop
                    .watch_responding(w.hwnd, w.pid, spec.threshold_ms)
                {
                    Ok(watch) => Some((spec, w, watch)),
                    Err(e) => {
                        if shown {
                            self.indicator.release(0);
                            cleanup.frame_released = true;
                        }
                        return Err(backend_error(e));
                    }
                }
            }
            None => None,
        };
        let result = self.run_plans(&v.plans, state, &mut ctx);
        // key_down で押したままの間に止まったら、後始末で離すキーの名前を控える (D-189)。押して保つ修飾クリック
        // (D-181) の修飾キーは hold_pid が None なので入らない
        let released_keys: Option<Vec<String>> = state.hold_pid.map(|_| {
            state
                .held_keys
                .iter()
                .map(|&(vk, _)| crate::keys::Key { vk }.name())
                .collect()
        });
        // 失敗や停止の後でも、押したままのキーとボタンを必ず離す
        for batch in state.release_batches() {
            let _ = self.sink.send(&batch);
        }
        // 失敗のとき撮る 1 枚 (D-158)。押したままを離した後、枠を解く前 (錠は持ったまま)
        let error_shot = match &result {
            Err(e) => self.error_shot(e, v, state, &ctx),
            Ok(()) => None,
        };
        let stopped = result.as_ref().is_err_and(AppError::stopped_by_user)
            || error_shot
                .as_ref()
                .is_some_and(|&(_, shot_stopped)| shot_stopped);
        let mut report = ctx.report(self.clock.now_ms());
        report.error_shot = error_shot.map(|(outcome, _)| outcome);
        // 見張りを終える (D-245)。押したままを離した後 (離すのを遅らせない)、on_error の 1 枚の後 (失敗の直後の画面を
        // 撮るのを遅らせない)、枠を解く前。終わりを待つ時間は、上で時刻を読んだ後なので `elapsed_ms` に入らない
        report.watch_responding = watching.map(|(spec, w, watch)| WatchReport {
            hwnd: w.hwnd,
            process: w.process,
            threshold_ms: spec.threshold_ms,
            outcome: watch.finish(),
        });
        // 枠は成否にかかわらず解く。人か停止要因に止められた実行の後は残さない (D-093)。on_error の 1 枚の撮影で
        // 止められたときも同じ (元の失敗が別のコードでも人の止める意思を尊重する。D-158)。
        // 枠を出していない実行の止められた後の後始末は `execute_after` が 1 か所で行う (`cleanup.stopped_after` を見る)
        cleanup.stopped_after = stopped;
        if shown {
            self.indicator.release(if stopped { 0 } else { linger_ms });
            cleanup.frame_released = true;
        }
        match result {
            Ok(()) => Ok(report),
            Err(e) => Err(with_progress(
                e,
                report,
                ctx.partial,
                &v.key_repeats,
                ctx.batches_sent,
                released_keys.as_deref(),
                surface,
            )),
        }
    }

    /// `watch_responding` の窓を 1 回だけ探す (D-245)。候補は他の名指しと同じ (`named_target_admitted`) で、無ければ 12。
    /// 応答の問い合わせ (`WM_NULL`) を送ってよい相手かは `close` の対象と同じ `judge_window` で見る (権限とゴーストの
    /// ほかは述語を通った窓には当たらない)。操作に入る前なので、進み具合 (D-065) は付けない
    fn resolve_watched_window(
        &self,
        spec: &WatchResponding,
        opts: &ExecOptions<'_>,
    ) -> Result<WindowInfo, AppError> {
        let guard = WindowGuard {
            self_hwnd: opts.self_window.map(|w| w.hwnd),
            host_pids: opts.host_pids,
            self_elevated: self.desktop.self_elevated(),
            surface: opts.surface,
        };
        let policy = self.policy;
        let found = self
            .desktop
            .find_window(
                &spec.process,
                None,
                &|w| named_target_admitted(policy, w, guard.host_pids, guard.self_hwnd, spec.hwnd),
                false,
            )
            .map_err(backend_error)?;
        let Some(w) = found.map(|t| t.info) else {
            return Err(AppError::new(
                ErrorKind::WindowNotFound,
                format!(
                    "応答を見張る対象が見つからない (process={:?}{})。{NAMED_WINDOW_SCOPE_NOTE}",
                    spec.process,
                    hwnd_shown(spec.hwnd)
                ),
            )
            .with_hint(hint(Hint::WatchNotFound, opts.surface)));
        };
        judge_window(policy, &w, &guard, "応答を見張る対象", Hint::WatchDenied)
            .map_err(|e| e.with_detail(serde_json::json!({ "window": window_detail(&w) })))?;
        Ok(w)
    }

    /// 予告の間 (D-093、D-184)。`STOP_POLL_MS` ごとに、停止要因 (目印、取り消し。6) を見て、マウスの動きを
    /// 止めずに読む (動いたら基準をその点に置き直し、最後の動きの時刻を控える)。予告に入ってからの経過が `wait_ms`
    /// 以上になったら、静かな長さが実効の静かさ (`indicator.quiet_ms` と `capture.min_idle_ms` の長い方。
    /// `quiet_ms` が 0 なら求めない) 以上かを `user_active` で判定し、そろえば (入力を含む操作列 `has_input` なら
    /// 押されたままのキーとボタンを読み直して) 始める。経過が `give_up_ms` (wait_ms + 延び) に達しても
    /// 静かにならなければ 10 (`lead_input`)。時間の上限は見ない。
    /// 静かな長さは、無操作の長さ (`idle_ms`) と、予告の間に見たカーソルの最後の動きからの経過の小さい方
    /// (動きを見ていなければ `idle_ms` だけ)。`idle_ms` が読めなければカーソルの側だけで、動きが無ければ予告の始めから数える
    fn lead(
        &mut self,
        wait_ms: u64,
        give_up_ms: u64,
        lead_ms: u64,
        has_input: bool,
        state: &mut State,
        surface: Surface,
    ) -> Result<(), AppError> {
        let quiet_ms = self.policy.indicator_quiet_ms();
        let min_idle_ms = self.policy.capture_min_idle_ms();
        let need = if quiet_ms == 0 {
            0
        } else {
            quiet_ms.max(min_idle_ms)
        };
        let start = self.clock.now_ms();
        let mut last_move: Option<u64> = None;
        loop {
            let elapsed = self.clock.now_ms().saturating_sub(start);
            // 次の区切り (wait_ms と give_up_ms) をまたがない長さで眠る
            let next = if elapsed < wait_ms {
                wait_ms
            } else {
                give_up_ms
            };
            let chunk = next.saturating_sub(elapsed).clamp(1, STOP_POLL_MS);
            self.clock.sleep_ms(chunk);
            if let Some(r) = self.stops.poll() {
                return Err(Self::stopped(r));
            }
            let elapsed = self.clock.now_ms().saturating_sub(start);
            if self.check_user_mouse(state, surface, MouseMove::Rebase)? {
                last_move = Some(elapsed);
            }
            if elapsed < wait_ms {
                continue;
            }
            // 実効の静かさが 0 なら述語が偽なので、無操作を読まずに始める
            let idle = if need == 0 {
                None
            } else {
                self.desktop.idle_ms().ok()
            };
            let since_move = last_move.map(|m| elapsed.saturating_sub(m));
            let quiet_len = match (idle, since_move) {
                (Some(i), Some(m)) => i.min(m),
                (Some(i), None) => i,
                (None, Some(m)) => m,
                (None, None) => elapsed,
            };
            if !user_active(quiet_len, need) {
                if has_input {
                    // ボタンを押したまま動かさない人は入力の出来事を出さず静かに見える (D-184)
                    self.check_keys_held(surface)?;
                }
                return Ok(());
            }
            if elapsed >= give_up_ms {
                let mut detail = serde_json::json!({
                    "lead_ms": lead_ms,
                    "quiet_ms": quiet_ms,
                    "min_idle_ms": min_idle_ms,
                    "lead_max_ms": self.policy.indicator_lead_max_ms(),
                    "waited_ms": elapsed,
                });
                if let Some(i) = idle {
                    detail["idle_ms"] = serde_json::json!(i);
                }
                return Err(AppError::new(
                    ErrorKind::UserActive,
                    "予告の間 (枠を出してから動かすまで) に人の入力が続き、静かにならなかったので、何も送らずに止めた",
                )
                .with_reason(reason::LEAD_INPUT)
                .with_detail(detail)
                .with_hint(hint(Hint::LeadUserActive, surface)));
            }
        }
    }

    /// 操作に入った後の失敗 `e` の後に、操作列の `on_error` の 1 枚を撮る (D-158)。撮らないなら None: on_error が無い、
    /// 撮らない失敗 (`AppError::skips_error_shot`。6、10、14)、失敗した操作が region と window の同じ撮影
    /// (同じ理由で断られる撮影と隠れの待ちを繰り返さない)。撮る前に停止の判定 (目印、取り消し、時間の上限、人の
    /// マウス) を通し、続けて操作列の撮影と同じ経路 (`capture`) で撮る。返すのは結果と、撮る前の判定か撮影の
    /// 途中で人か停止要因に止められたか (後始末を停止と同じにする)。`executed` と `screenshots` には数えない
    fn error_shot(
        &mut self,
        e: &AppError,
        v: &crate::validate::Validation,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Option<(ErrorShotOutcome, bool)> {
        let Some(Step::Capture {
            rect,
            window,
            scale,
            max_edge,
            path,
            settle,
        }) = &v.on_error
        else {
            return None;
        };
        if e.skips_error_shot() {
            return None;
        }
        // 失敗した操作の添字 (操作の誤りには添字が付く。無ければ途中の操作)
        let i = e.action_index.unwrap_or(ctx.executed);
        let same_shot_failed = v.plans.get(i).is_some_and(|steps| {
            steps.iter().any(|s| {
                matches!(s, Step::Capture { rect: r, window: w, .. } if r == rect && w == window)
            })
        });
        if same_shot_failed {
            return None;
        }
        let spec = CaptureSpec {
            rect: *rect,
            window: window.as_ref(),
            scale: *scale,
            max_edge: *max_edge,
            path,
            settle: *settle,
        };
        let taken = self
            .check_stop(state, ctx)
            .and_then(|()| self.capture(i, &spec, state, ctx));
        Some(match taken {
            Ok(shot) => (ErrorShotOutcome::taken(shot), false),
            Err(se) => (ErrorShotOutcome::refused(&se), se.stopped_by_user()),
        })
    }

    fn run_plans(
        &mut self,
        plans: &[Vec<Step>],
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        for (i, steps) in plans.iter().enumerate() {
            ctx.partial = false;
            ctx.batches_sent = 0;
            ctx.hold_click = hold_click_shape(steps);
            // パスワード欄の判定は、操作ごとに最初のキーの束と、フォーカスを動かしうるキー (Tab と Enter) を
            // 送った後の次のキーの束で行う (D-090)
            let mut password_checked = false;
            // 結果に出す要素 (`typed_into`) は、操作の最初の判定でだけ読む。Tab や Enter の後の読み直しでは読まない
            // (D-246)。読んだ要素は、その束を OS に渡せるまで持つ
            let mut focus_described = false;
            // キーの束の届く先は、操作の中では最初の束の前面のプロセスに固定する (D-100)。key_down で押したままの
            // 間は、押した束の前面のプロセスから始める (操作をまたいで固定を延ばす。D-189)
            let mut pinned_pid: Option<u32> = state.hold_pid;
            // 右クリックとドロップの点のパスワード欄の判定 (D-149)。手順の添字で引く
            let mouse_checks = password_mouse_checks(steps);
            for (j, step) in steps.iter().enumerate() {
                self.check_stop(state, ctx).map_err(|e| e.at(i))?;
                match step {
                    Step::Batch { target, events } => {
                        let mid_drag = !state.held_buttons.is_empty();
                        let fg = self
                            .batch_guard_after_focus(target, events, mid_drag, state, ctx)
                            .map_err(|e| drag_keys_hint(e, mid_drag, target, ctx.surface).at(i))?;
                        let fg_pid = fg.as_ref().map(|w| w.pid);
                        if let Some(fg) = &fg {
                            match pinned_pid {
                                None => pinned_pid = Some(fg.pid),
                                Some(pid) if pid != fg.pid => {
                                    let held = state.hold_pid.is_some();
                                    return Err(target_changed(fg, pid, held, ctx.surface).at(i));
                                }
                                Some(_) => {}
                            }
                        }
                        // 押下を含まないキーボードの束 (key_up の離しだけ) は字を入れないので、パスワード欄の
                        // 判定を掛けない (D-189)。判定は次の押下を含む束に回す
                        let presses = events.iter().any(|e| !e.is_release());
                        let mut focus = FocusCheck::NotAsked;
                        if let Some(fg) = fg
                            && presses
                            && !password_checked
                        {
                            password_checked = true;
                            // drag の離す直前のキーの行き先はマウスの点で決まるので、要素は出さない。名前は
                            // 画面の情報なので、撮影の許可が無ければ読まない (D-246)
                            let describe =
                                !focus_described && !mid_drag && self.policy.titles_readable();
                            focus_described = true;
                            focus = self
                                .recheck_after_password_read(&fg, target, describe, state, ctx)
                                .map_err(|e| {
                                    drag_keys_hint(e, mid_drag, target, ctx.surface).at(i)
                                })?;
                        }
                        for c in mouse_checks.iter().filter(|c| c.step == j) {
                            self.check_password_point(c, target, events, mid_drag, state, ctx)
                                .map_err(|e| e.at(i))?;
                        }
                        // 移動を含まないマウスの束は、判定した点へ戻す移動を頭に足して 1 回で送る (D-240)。
                        // ガードと UIA の読みの間の大きな動きを打ち消さないよう、戻す前に人のマウスをもう一度見る
                        let anchor = anchor_point(target, events);
                        let anchored: Vec<InputEvent>;
                        let sending: &[InputEvent] = match anchor {
                            Some(p) => {
                                self.check_user_mouse(state, ctx.surface, MouseMove::Stop)
                                    .map_err(|e| e.at(i))?;
                                anchored = std::iter::once(InputEvent::move_to(p))
                                    .chain(events.iter().copied())
                                    .collect();
                                &anchored
                            }
                            None => events,
                        };
                        // 送る直前 (UIA の読みの後) に、前の束 (か実行の始まり) からの人の入力を見る (D-172)
                        self.note_human_input_before_batch(state);
                        if let Err(e) = self.sink.send(sending) {
                            if matches!(e, BackendError::Os(_)) {
                                // OS の呼び出しで失敗したときは、一部が挿入された可能性がある
                                state.record_failed(sending);
                                ctx.partial = true;
                            }
                            return Err(backend_error(e).at(i));
                        }
                        // 送り終えた時刻 (close や end_session などの無操作の判定で、自分の入力の後を見分ける。D-172)。
                        // 送ったことは真偽でも持つ (持ち越しの書き戻し。D-186)。自分の minimize の記録の起点も
                        // 進める (自分の束を人の入力に数えない。D-230)
                        let sent_ms = self.clock.now_ms();
                        state.own_input_end_ms = Some(sent_ms);
                        if let Some(own) = &mut state.own_minimize {
                            own.quiet_since_ms = sent_ms;
                        }
                        state.sent_own_batch = true;
                        ctx.partial = true;
                        ctx.batches_sent += 1;
                        // 名前が「打った先」なので、渡せなかった束の件は作らない (D-246)
                        if let FocusCheck::Read(element) = focus {
                            ctx.typed_into.push(TypedInto {
                                action_index: i,
                                element,
                            });
                        }
                        state.apply(sending);
                        if anchor.is_some() {
                            // 戻す前のずれを足し込む (前の足し込みを含む値なので、足さずに置き換える。D-240)
                            state.nudge = state.stray;
                        }
                        // 押したままの間の届く先 (D-189): キーの束 (前面を確かめた束) で押したままが残れば、その
                        // 前面の pid を控える。押したままが無くなれば外す
                        if state.held_keys.is_empty() {
                            state.hold_pid = None;
                        } else if state.hold_pid.is_none()
                            && let Some(pid) = fg_pid
                        {
                            state.hold_pid = Some(pid);
                        }
                        if moves_focus(events) {
                            password_checked = false;
                        }
                    }
                    Step::Sleep { ms } => self.sleep(*ms, state, ctx).map_err(|e| e.at(i))?,
                    Step::Capture {
                        rect,
                        window,
                        scale,
                        max_edge,
                        path,
                        settle,
                    } => {
                        let spec = CaptureSpec {
                            rect: *rect,
                            window: window.as_ref(),
                            scale: *scale,
                            max_edge: *max_edge,
                            path,
                            settle: *settle,
                        };
                        let shot = self.capture(i, &spec, state, ctx).map_err(|e| e.at(i))?;
                        ctx.shots.push(shot);
                    }
                    // hwnd は窓の名指しの述語に渡す (D-180)
                    Step::Focus {
                        process,
                        title,
                        hwnd,
                    } => {
                        // ロックの幕の間の focus が 11 (前面化の失敗) にならないよう、直前にも判定を通す (D-067)
                        self.check_input_desktop().map_err(|e| e.at(i))?;
                        self.focus(i, process, title.as_deref(), *hwnd, state, ctx)
                            .map_err(|e| e.at(i))?
                    }
                    Step::Close {
                        process,
                        title,
                        hwnd,
                    } => self
                        .close(i, process, title, *hwnd, state, ctx)
                        .map_err(|e| e.at(i))?,
                    // close と同じく入力を送らないので、入力デスクトップの判定は通さない (D-150)
                    Step::Resize {
                        process,
                        title,
                        hwnd,
                        width,
                        height,
                        logical,
                        area,
                    } => {
                        let spec = ResizeSpec {
                            process,
                            title: title.as_deref(),
                            hwnd: *hwnd,
                            width: *width,
                            height: *height,
                            logical: *logical,
                            area: *area,
                        };
                        self.resize(i, &spec, state, ctx).map_err(|e| e.at(i))?
                    }
                    // resize と同じく入力を送らないので、入力デスクトップの判定は通さない (D-182)
                    Step::Minimize {
                        process,
                        title,
                        hwnd,
                    } => {
                        let target = NamedTarget {
                            process,
                            title: title.as_deref(),
                            hwnd: *hwnd,
                        };
                        self.minimize(i, &target, state, ctx).map_err(|e| e.at(i))?
                    }
                    Step::Restore {
                        process,
                        title,
                        hwnd,
                    } => {
                        // ロックの幕の間の restore が前面の読みで 7 (front_elsewhere) にならないよう、focus と同じく
                        // 直前にも判定を通す (D-067、D-182)
                        self.check_input_desktop().map_err(|e| e.at(i))?;
                        let target = NamedTarget {
                            process,
                            title: title.as_deref(),
                            hwnd: *hwnd,
                        };
                        self.restore(i, &target, state, ctx).map_err(|e| e.at(i))?
                    }
                    // close と同じく入力を送らないので、入力デスクトップの判定は通さない (D-157)
                    Step::Clipboard { text, chars, lines } => self
                        .clipboard(i, text, (*chars, *lines), state, ctx)
                        .map_err(|e| e.at(i))?,
                    // close と同じく入力を送らないので、入力デスクトップの判定は通さない (D-252)
                    Step::EndSession {
                        process,
                        hwnd,
                        cancel,
                        timeout_ms,
                    } => {
                        let spec = EndSessionSpec {
                            process,
                            hwnd: *hwnd,
                            cancel: *cancel,
                            timeout_ms: *timeout_ms,
                        };
                        self.end_session(i, &spec, state, ctx)
                            .map_err(|e| e.at(i))?
                    }
                    // 読むだけなので、入力デスクトップの判定は通さない (ロック中も読める。D-068)
                    Step::WaitFor {
                        process,
                        title,
                        hwnd,
                        element,
                        text,
                        absent,
                        foreground,
                        or_host,
                        trace,
                        observe,
                        timeout_ms,
                    } => {
                        let spec = WaitSpec {
                            process,
                            title: title.as_deref(),
                            hwnd: *hwnd,
                            element: element.as_ref(),
                            text: text.as_deref(),
                            absent: *absent,
                            foreground: *foreground,
                            or_host: *or_host,
                            trace: trace.as_deref(),
                            observe: *observe,
                            timeout_ms: *timeout_ms,
                        };
                        self.wait_for(i, &spec, state, ctx).map_err(|e| e.at(i))?;
                        // 前面の待ちはマウスを見ずに待った (D-167)。Windows はボタンを押した瞬間に前面を移すので、
                        // 人がまだ押している間に満たされうる。後ろに入力が残っていれば、押されたままを掛け直す
                        // (run の最初の 1 回の判定を、マウスを見なかった待ちの後にもう 1 回)
                        if *foreground && has_input(plans[i + 1..].iter().flatten()) {
                            self.check_keys_held(ctx.surface).map_err(|e| e.at(i))?;
                        }
                    }
                    // 撮るたびに grab が撮影と同じ判定 (入力デスクトップを含む) を通す (D-081)
                    Step::WaitScreen {
                        rect,
                        window,
                        until,
                        threshold,
                        timeout_ms,
                    } => {
                        let spec = ScreenSpec {
                            rect: *rect,
                            window: window.as_ref(),
                            until: *until,
                            threshold: *threshold,
                            timeout_ms: *timeout_ms,
                        };
                        self.wait_screen(i, &spec, state, ctx)
                            .map_err(|e| e.at(i))?
                    }
                }
            }
            ctx.executed += 1;
        }
        Ok(())
    }

    fn stopped(reason: StopReason) -> AppError {
        let mut e = AppError::new(ErrorKind::Stopped, reason.to_string());
        // 前面の待ちの打ち直し (D-248) と、`end_session` の待ち (D-252) だけが見る印
        e.past_deadline = matches!(reason, StopReason::Deadline { .. });
        e
    }

    /// 入力デスクトップが使えなければ 14 (D-066、D-067)。読み取りの失敗は `backend_error` (多くは 8)。
    /// 操作に入る前の 1 回と、途中の撮影と focus と restore のステップの直前に呼ぶ (入力のバッチと停止の確認では呼ばない)
    fn check_input_desktop(&self) -> Result<(), AppError> {
        let state = self.desktop.input_desktop().map_err(backend_error)?;
        match input_desktop_error(&state) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 押されたままの修飾キーかマウスボタンがあれば 10 `keys_held` (D-066)。離すことはしない
    fn check_keys_held(&self, surface: Surface) -> Result<(), AppError> {
        let held = self.desktop.keys_held().map_err(backend_error)?;
        if held.is_empty() {
            return Ok(());
        }
        let names: Vec<&str> = held.keys.iter().chain(&held.buttons).copied().collect();
        Err(AppError::new(
            ErrorKind::UserActive,
            format!(
                "キーかマウスのボタンが押されたまま ({}) なので、入力に混ざらないよう何も送らない",
                names.join(", ")
            ),
        )
        .with_reason(reason::KEYS_HELD)
        .with_detail(serde_json::json!({ "keys": held.keys, "buttons": held.buttons }))
        .with_hint(hint(Hint::KeysHeld, surface)))
    }

    /// 停止の確認: 停止の要求と期限 (`check_stop_without_mouse`)、続けて人のマウス (`check_user_mouse`。
    /// 待ちだけの実行では、ai-cu の枠が見えているときだけ止める。D-233)
    fn check_stop(&mut self, state: &mut State, ctx: &Ctx<'_>) -> Result<(), AppError> {
        self.check_stop_without_mouse(ctx)?;
        self.check_user_mouse(state, ctx.surface, MouseMove::Stop)
            .map(|_| ())
    }

    /// 停止の要求 (目印のファイル、MCP の取り消しと EOF) と実行の期限。人のマウスは見ない。
    /// `check_stop` の前半で、前面の待ち (D-167) の間はこれだけを見る
    fn check_stop_without_mouse(&mut self, ctx: &Ctx<'_>) -> Result<(), AppError> {
        if let Some(r) = self.stops.poll() {
            return Err(Self::stopped(r));
        }
        if self.past_deadline(ctx) {
            return Err(Self::stopped(StopReason::Deadline {
                limit_ms: self.policy.max_duration_ms(),
            }));
        }
        Ok(())
    }

    /// 実行の期限 (`max_duration_ms`) を過ぎたか。判定はここだけ。停止の確認は 6 にし、`close` の後にプロセスの
    /// 終わりを待つ間 (`wait_exit`。D-249) と、`end_session` で結論を伝えた後 (`watch_ending`。D-252) は、待つのを
    /// やめるだけにする
    fn past_deadline(&self, ctx: &Ctx<'_>) -> bool {
        self.clock.now_ms().saturating_sub(ctx.start_ms) > self.policy.max_duration_ms()
    }

    /// 利用者のマウスの移動 (6)。直前に自分が送った移動の線分から閾値より離れていれば止める。
    /// 停止の確認 (`check_stop`) と予告の間 (D-093、D-184) が共有する (判定はここだけ)。停止の確認は
    /// `MouseMove::Stop` で呼び、動いたら 6 (下の D-233 の例外を除く)。予告の間は `MouseMove::Rebase` で呼び、
    /// 動いても止めずに基準 (`prev`・`expected`) を読んだ点に置き直して `Ok(true)` を返す (置き直さないと動き始めた最初の確認で 6 になる)。
    /// 動いていなければ (監視を始めただけのときも) `Ok(false)`。
    /// 待ちだけの実行 (`State::mouse_stop_needs_frame`) は `Stop` でも、動きを見た時点で ai-cu の枠 (自分のも他の
    /// プロセスのも) が見えていなければ、予告の間と同じく基準を置き直して続ける (D-233。枠が見えない人には止める
    /// 自覚が無い)。枠を読むのは閾値を超えたときだけ。
    /// `Stop` で閾値を超え、この実行で移動を送った後なら、カーソルの動く範囲 (ClipCursor) を読み、予定の点が範囲の外なら
    /// 人の操作ではなく範囲への寄せとして 6 `cursor_clipped` にする (D-151)。ただし読んだカーソルが、予定の点を
    /// 範囲の中へ丸めた点 (OS が寄せる先) から閾値以内にあるときに限る (範囲が掛かったのと同じ頃に人が範囲の中の
    /// 別の所へ動かしたなら人の操作)。範囲が読めないか絞られていなければ今どおり人の操作の 6。
    /// 閾値の内のずれと、移動を送る前 (予告の間、待ちだけの経路) は範囲を読まない。
    /// 移動を含まないマウスの束の頭でカーソルを戻した分 (`State::nudge`) は、読んだ点に足して測る (D-240。戻すたびに
    /// 人の動きが 0 に戻らないように)。`distance_px` もその合計。求めたずれは `State::stray` に残し、送れた束が次の
    /// 足し込みにする。到着と範囲への寄せの判定は、読んだ点のまま
    fn check_user_mouse(
        &mut self,
        state: &mut State,
        surface: Surface,
        on_move: MouseMove,
    ) -> Result<bool, AppError> {
        // 監視なしで始めた (ロック中の close、resize、minimize、clipboard、end_session、wait、wait_for だけの操作列。
        // D-066、D-068、D-150、D-157、D-182、D-252) か、前面の待ちの後の置き直し (D-167): 読めるようになった時点の点から監視を始める
        if state.prev.is_none() && state.expected.is_none() {
            match self.desktop.cursor_pos() {
                Ok(p) => {
                    state.watch_from(Some(p));
                }
                Err(BackendError::DesktopUnavailable(_)) => {}
                Err(e) => return Err(backend_error(e)),
            }
            return Ok(false);
        }
        if let (Some(prev), Some(expected)) = (state.prev, state.expected) {
            let actual = self.desktop.cursor_pos().map_err(backend_error)?;
            // 束の頭で戻した分を足した点で測る (D-240)。足し込みが無ければ読んだ点のまま
            let watched = Point::new(
                actual.x.saturating_add(state.nudge.0),
                actual.y.saturating_add(state.nudge.1),
            );
            // ずれは 1 回だけ求め、足し込む量と判定の距離の両方に使う
            let offset = watched.offset_from_segment(prev, expected);
            state.stray = (offset.0.round() as i32, offset.1.round() as i32);
            let d = offset_length(offset);
            let threshold = f64::from(self.policy.mouse_threshold_px());
            if d > threshold {
                if on_move == MouseMove::Rebase
                    || (state.mouse_stop_needs_frame && self.indicator.shown_for_ms().is_none())
                {
                    // 予告の間 (D-184) と、枠の見えていない待ちだけの実行 (D-233): 止めずに、読んだ点から監視し直す
                    state.watch_from(Some(actual));
                    return Ok(true);
                }
                // 停止の状況: 読んだカーソルと、直前の移動の線分 (D-065)。cursor_clipped の 6 も同じ形に clip を足す
                let mut detail = serde_json::json!({
                    "cursor": { "x": actual.x, "y": actual.y },
                    "from": { "x": prev.x, "y": prev.y },
                    "expected": { "x": expected.x, "y": expected.y },
                    "distance_px": d.round() as i64,
                });
                if state.sent_move
                    && let Ok(Some(clip)) = self.desktop.cursor_clip()
                    && !clip.contains(expected)
                    && {
                        let clamped = clip.clamp_point(expected);
                        actual.distance_to_segment(clamped, clamped) <= threshold
                    }
                {
                    detail["clip"] = serde_json::json!(clip);
                    return Err(AppError::new(
                        ErrorKind::Stopped,
                        format!(
                            "カーソルがカーソルの動く範囲 (ClipCursor) {clip} に寄せられ、予定の位置 ({}, {}) に届かず ({}, {}) で止まった (人の操作ではない)。残りは送らない",
                            expected.x, expected.y, actual.x, actual.y
                        ),
                    )
                    .with_reason(reason::CURSOR_CLIPPED)
                    .with_detail(detail)
                    .with_hint(hint(Hint::CursorClipped, surface)));
                }
                return Err(Self::stopped(StopReason::UserMouse {
                    distance_px: d,
                    anchored: state.nudge != (0, 0),
                })
                .with_detail(detail));
            }
            // 到着したら線分を終点に縮める。以後は終点からの距離で見る (長い移動を戻る操作を見逃さない)
            if actual.distance_to_segment(expected, expected) <= 2.0 {
                state.prev = Some(expected);
            }
        }
        Ok(false)
    }

    fn sleep(&mut self, ms: u64, state: &mut State, ctx: &Ctx<'_>) -> Result<(), AppError> {
        let mut left = ms;
        while left > 0 {
            let chunk = left.min(STOP_POLL_MS);
            self.clock.sleep_ms(chunk);
            left -= chunk;
            self.check_stop(state, ctx)?;
        }
        Ok(())
    }

    /// `sleep` と同じ刻みで待つが、人のマウスは見ない (停止の要求と期限だけ。D-167)。前面の待ちは人のクリックを
    /// 待つので、その間のマウスの移動で 6 にしない。待ち終えたら呼び手がマウスの見張りの基準を置き直す
    fn sleep_unwatched(&mut self, ms: u64, ctx: &Ctx<'_>) -> Result<(), AppError> {
        let mut left = ms;
        while left > 0 {
            let chunk = left.min(STOP_POLL_MS);
            self.clock.sleep_ms(chunk);
            left -= chunk;
            self.check_stop_without_mouse(ctx)?;
        }
        Ok(())
    }

    /// パスワード欄への入力の判定 (D-090)。最初のガードが通った後に呼ぶ。読んで通すときは、読む間に止まりうるので
    /// 停止の確認とガードを取り直し、前面の窓が変わっていれば読み直さずに 7 で断る (新しい前面は許可された窓でも
    /// ありうるので、古い判定で送らない)。`describe` なら、同じ 1 回の読みで要素の種類・名前・automation_id も取って
    /// 返す (D-246)。そのときは `general.password_input` を許す設定でも読む (読みの結果では断らない)
    fn recheck_after_password_read(
        &mut self,
        fg: &WindowInfo,
        target: &Target,
        describe: bool,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<FocusCheck, AppError> {
        let mut element = None;
        let read = self.check_password(
            |me| {
                Some(me.desktop.focused_element(describe).map(|r| {
                    element = r.element;
                    r.password
                }))
            },
            describe,
            PasswordRefusal {
                hint: Hint::PasswordField,
                detail: serde_json::json!({ "window": window_detail(fg) }),
                refused: "ここから先を送らずに",
            },
            state,
            ctx,
        )?;
        if !read {
            return Ok(FocusCheck::NotAsked);
        }
        if let Some(now) = self.guard(target, ctx)?
            && now.hwnd != fg.hwnd
        {
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!(
                    "フォーカスの要素を確かめる間に前面のウィンドウが変わった (process={:?}, class={:?}, pid={})。古い判定では送らない",
                    now.process, now.class, now.pid
                ),
            )
            .with_hint(hint(Hint::ForegroundChanged, ctx.surface))
            .with_detail(serde_json::json!({ "window": window_detail(&now) })));
        }
        Ok(if describe {
            FocusCheck::Read(element)
        } else {
            FocusCheck::NotAsked
        })
    }

    /// 入力の束を送る直前に、人の入力を見たかを記録する (D-172)。`GetLastInputInfo` は最新の入力だけを返し、
    /// 後に続く自分の束が人の入力を上書きするので、束ごとに読む。実行の最初の束の前は `capture.min_idle_ms` の内の
    /// 入力 (`user_active`。MCP で前の呼び出しの自分の入力の時刻を取り込んだなら、その後の入力に限る:
    /// `human_input_after_own`。D-186)、2 つ目以降は前の束を送り終えた後の入力 (`own_input_is_last` が偽) を
    /// 人の入力とみなす。読みの失敗 (Err) でも立てる (安全側。入力の経路は止めない)。
    /// 自分の minimize の記録 (D-230) があれば、既に立っていても同じ読みで見て、起点の後に入力があったか読めなければ
    /// 記録を消す。既に立っていて記録も無ければ読まない
    fn note_human_input_before_batch(&self, state: &mut State) {
        if state.human_input_seen && state.own_minimize.is_none() {
            return;
        }
        // 無操作を先に読み、時計を後に読む (読みの間の分は経過を長く見る側 = 人の入力とみなす側に倒れる)
        let idle = self.desktop.idle_ms();
        let now = self.clock.now_ms();
        if state
            .own_minimize
            .is_some_and(|own| input_since(&idle, now, own.quiet_since_ms))
        {
            state.own_minimize = None;
        }
        if state.human_input_seen {
            return;
        }
        state.human_input_seen = match idle {
            Ok(idle) => {
                let since_own = state.own_input_end_ms.map(|end| now.saturating_sub(end));
                if state.sent_own_batch {
                    // 同じ実行の前の束の後に入力があったか (min_idle によらない。D-172)
                    !since_own.is_some_and(|since| own_input_is_last(idle, since))
                } else {
                    human_input_after_own(idle, self.policy.capture_min_idle_ms(), since_own)
                }
            }
            Err(_) => true,
        };
    }

    /// 右クリックとドロップの点のパスワード欄の判定 (D-149)。束のガード (`batch_guard`) が通った後・送る前に呼ぶ。
    /// ドロップの点 (`guard_first`) は、読む前にその点だけのマウスのガードを (送らずに) 試し、断られたら読まずに
    /// 飛ばす (許可の外の窓の要素を読まない。断りは今どおり離す束のガードが返す。D-132)。読んで通すときは、共有の
    /// 判定が停止を確かめ直した後に、この束のガードの組を取り直す (修飾キーの前面のガードを含む。drag なら押す点)。
    /// ドロップの点のガードは取り直さない (通すなら離す束のガードが離す前に見る)
    fn check_password_point(
        &mut self,
        c: &MouseCheck,
        target: &Target,
        events: &[InputEvent],
        mid_drag: bool,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<(), AppError> {
        let point = c.point;
        let read = self.check_password(
            |me| {
                if c.guard_first
                    && me
                        .guard(
                            &Target::Mouse {
                                points: vec![point],
                            },
                            ctx,
                        )
                        .is_err()
                {
                    return None;
                }
                Some(me.desktop.point_is_password(point))
            },
            false,
            PasswordRefusal {
                hint: Hint::PasswordFieldMouse,
                detail: serde_json::json!({ "point": { "x": point.x, "y": point.y } }),
                refused: "押さずに",
            },
            state,
            ctx,
        )?;
        if read {
            self.batch_guard(target, events, mid_drag, ctx)?;
        }
        Ok(())
    }

    /// パスワード欄の判定が時間切れで断るときの文の末尾 (D-163)。起きやすい場面と次の手を言う。3 つの時間切れ
    /// (UIA 自身、上限の待ち、返らない判定の上限) に共通の 1 文で、どれかは前の内側の文が言う。送り済みの扱いは
    /// hint の頭 (D-065) が言うので、ここには書かない
    const PASSWORD_CHECK_TIMEOUT_NEXT: &'static str = "UIA の時間切れ (HRESULT つき) なら、開いた直後のダイアログなど前面のアプリが忙しいと起きる。1 秒ほど待ってから、hint のとおり 1 回だけ再試行する (上の文が ai-cu の起動し直しを言っていれば、再試行せずにそれに従う)。続けて同じ文なら再試行を重ねない";

    /// パスワード欄の判定の振り分け (D-090、D-149。キーの経路とマウスの経路が共有する)。戻り値は UIA を読んだか。
    /// 全層が `general.password_input` を許していれば読まない (`read` も呼ばない)。ただし `read_when_allowed` なら、
    /// 結果に出す要素のために読み、読みの結果 (パスワードの要素、時間切れ、失敗) では断らない (D-246)。`read` が
    /// `None` を返せば読まずに飛ばす (ドロップの点が許可の外。D-149)。許していなければ次のとおり。
    /// パスワードの要素なら 4 (`refusal` の `hint` と `detail`)。時間切れ
    /// (`TimedOut`。UIA 自身の時間切れ、上限の待ち、返らない判定の上限) は送らずに 8 で断る (D-104、本人の決定)。
    /// 他の読めないとき (`Ok(None)` と他の `Err`) は通す (fail-open)。読んで通すときは、読む間に止まりうるので
    /// 停止を確かめ直す。ガードの取り直しは呼び手が行う (キーは前面の窓の比較、マウスは束のガードの組)
    fn check_password(
        &mut self,
        read: impl FnOnce(&Self) -> Option<Result<Option<bool>, BackendError>>,
        read_when_allowed: bool,
        refusal: PasswordRefusal<'_>,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<bool, AppError> {
        let denied = self.policy.password_input_allowed().err();
        if denied.is_none() && !read_when_allowed {
            return Ok(false);
        }
        let Some(result) = read(self) else {
            return Ok(false);
        };
        match (denied, result) {
            (Some(denied), Ok(Some(true))) => {
                return Err(denied
                    .into_error(ErrorKind::PolicyDenied)
                    .with_hint(hint(refusal.hint, ctx.surface))
                    .with_detail(refusal.detail));
            }
            // 読み取りを頼んでいない呼び手にも、入力を断った理由が分かる文にする。Tab や Enter の後の 2 回目の
            // 判定では前の束を送り済みなので、「何も送らずに」とは書かない (進み具合は error の partial で分かる)
            (Some(_), Err(e @ BackendError::TimedOut(_))) => {
                return Err(AppError::new(
                    ErrorKind::OsError,
                    format!(
                        "パスワード欄かの判定 (UIA) が時間切れのため、{}断った: {e}。{}",
                        refusal.refused,
                        Self::PASSWORD_CHECK_TIMEOUT_NEXT
                    ),
                ));
            }
            _ => {}
        }
        self.check_stop(state, ctx)?;
        Ok(true)
    }

    /// 1 つの束のガードの組 (D-033、D-137)。キーのイベントを含むマウスの束 (修飾キーつきのクリック) なら、先に
    /// 前面の窓を確かめ (修飾キーは前面の窓に届く。前面の窓は捨てる)、続いて束の `guard`。ドラッグの途中の 7 は
    /// 次の手を置き換える (D-132。押して保つ click の離しの束では置き換えない。D-181)。束の最初のガードと、パスワード欄の判定 (D-149) で読んだ後の取り直しが共有する
    fn batch_guard(
        &self,
        target: &Target,
        events: &[InputEvent],
        mid_drag: bool,
        ctx: &Ctx<'_>,
    ) -> Result<Option<WindowInfo>, AppError> {
        // 修飾キーつきのクリック (D-137): マウスの束でもキーのイベントを含めば、修飾キーは前面の
        // 窓に届くため、座標の下の窓より先に前面の窓も確かめる (D-033 の届く先の判定を広げる)。
        // 前面の窓は捨てる (文字を送らないので、pinned_pid とパスワード欄の判定には使わない)
        if matches!(target, Target::Mouse { .. }) && crate::plan::has_key_events(events) {
            self.guard(&Target::Keyboard, ctx).map_err(|mut e| {
                e.message = format!(
                    "修飾キーつきのクリックは前面の窓にも修飾キーが届くので前面も確かめる: {}",
                    e.message
                );
                mid_drag_hint(e, mid_drag && !ctx.hold_click, target, ctx.surface)
            })?;
        }
        self.guard(target, ctx)
            .map_err(|e| mid_drag_hint(e, mid_drag && !ctx.hold_click, target, ctx.surface))
    }

    /// 束の最初のガード。`batch_guard` が断り、それが同じ実行の focus の直後の過渡 (`focus_transient`) なら、
    /// `OCCLUDED_GRACE_MS` まで `STOP_POLL_MS` ごとに解き直す (D-175)。撮影の隠れの猶予 (D-082) と同じ形で、
    /// 上限も同じ定数。待つ間は何も送らず、待ちは `sleep` (停止要因と期限を見る。時間の予算には数えない)。
    /// 解き直しが断るたびに前面を読み直して判定し直し、過渡でなくなる (前面が focus の窓でなくなった、別の枝の
    /// 7 になった) か使い切ったら、最後の失敗を返す。待ったなら message の末尾に待った時間を足す (hint・kind・
    /// detail・reason は変えない)。待った時間は最初に断られた時刻から数え、判定にかかった時間だけでは待ちに
    /// 数えない (1 度も待たずに返す失敗には文を足さない)。前面が読めなければ待たずに返す。D-082 は撮影で「ホストの窓の 7」を待たないが、
    /// ここでは点の下の窓の 7 の種類を分けない (前の前面が AI の端末である形がいちばん多い。D-175)
    fn batch_guard_after_focus(
        &mut self,
        target: &Target,
        events: &[InputEvent],
        mid_drag: bool,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<Option<WindowInfo>, AppError> {
        // 最初に断られた時刻 (猶予の起点。D-175)
        let mut refused_since: Option<u64> = None;
        loop {
            let e = match self.batch_guard(target, events, mid_drag, ctx) {
                Ok(fg) => return Ok(fg),
                Err(e) => e,
            };
            let now = self.clock.now_ms();
            let waited = now.saturating_sub(*refused_since.get_or_insert(now));
            let transient = waited < OCCLUDED_GRACE_MS
                && self
                    .desktop
                    .foreground_window()
                    .is_ok_and(|fg| focus_transient(&e, fg.as_ref(), &ctx.focused, mid_drag));
            if !transient {
                return Err(if waited > 0 {
                    let mut e = e;
                    e.message = format!(
                        "{}。前面にした直後 (この実行の focus の後) のため {waited} ms 待って点の下の窓を確かめ直した",
                        e.message
                    );
                    e
                } else {
                    e
                });
            }
            self.sleep(STOP_POLL_MS.min(OCCLUDED_GRACE_MS - waited), state, ctx)?;
        }
    }

    /// フォアグラウンドガード (D-020、D-033)。送る直前に、届く先のウィンドウを取り直して確かめる。
    /// キーの束なら、確かめた前面の窓を返す (パスワード欄の判定の detail と、前面が変わったかの比較に使う。D-090)。
    /// マウスは `None`。マウスの点ごとの順は、仮想画面の外 → モニターの隙間 (`off_monitor`) → カーソルの動く範囲
    /// (ClipCursor) の外 (`cursor_clipped`) → 設定の点 → 点の下の窓 (D-151)。窓の判定は、マウスもキーも、
    /// 許可の判定 (`check_window`) → 操作列の `target` との一致 (`check_target`。D-226) の順
    fn guard(&self, target: &Target, ctx: &Ctx<'_>) -> Result<Option<WindowInfo>, AppError> {
        match target {
            Target::Mouse { points } => {
                let pts = if points.is_empty() {
                    vec![self.desktop.cursor_pos().map_err(backend_error)?]
                } else {
                    points.clone()
                };
                for p in pts {
                    let point = serde_json::json!({ "x": p.x, "y": p.y });
                    // 届く先が無い 7 の状況 (D-065)
                    let no_window = serde_json::json!({ "point": point, "window": null });
                    if !ctx.screen.contains(p) {
                        return Err(AppError::new(
                            ErrorKind::ForegroundGuard,
                            format!("座標 ({}, {}) が画面 {} の外", p.x, p.y, ctx.screen),
                        )
                        .with_detail(no_window));
                    }
                    // OS が寄せる点は、窓の判定の前に断る (窓の判定は寄せる前の点で行われ、意味を持たない。D-151)。
                    // SendInput の絶対移動はカーソルを近いモニターへ寄せ、ClipCursor の範囲の中へ寄せる
                    if !self.desktop.on_monitor(p).map_err(backend_error)? {
                        return Err(AppError::new(
                            ErrorKind::ForegroundGuard,
                            format!(
                                "座標 ({}, {}) はどのモニターの上にも無い (モニターの間の隙間)。OS がカーソルを近いモニターへ寄せ、判定していない窓に届くので送らない",
                                p.x, p.y
                            ),
                        )
                        .with_reason(reason::OFF_MONITOR)
                        .with_detail(no_window)
                        .with_hint(hint(Hint::OffMonitor, ctx.surface)));
                    }
                    if let Some(clip) = self.desktop.cursor_clip().map_err(backend_error)?
                        && !clip.contains(p)
                    {
                        return Err(AppError::new(
                            ErrorKind::ForegroundGuard,
                            format!(
                                "座標 ({}, {}) がカーソルの動く範囲 (ClipCursor) {clip} の外。OS がカーソルを範囲の中へ寄せ、判定していない窓に届くので送らない",
                                p.x, p.y
                            ),
                        )
                        .with_reason(reason::CURSOR_CLIPPED)
                        .with_detail(serde_json::json!({
                            "point": point,
                            "window": null,
                            "clip": clip,
                        }))
                        .with_hint(hint(Hint::CursorClipped, ctx.surface)));
                    }
                    self.policy
                        .check_point(p)
                        .map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
                    let w = self
                        .desktop
                        .window_at(p)
                        .map_err(backend_error)?
                        .ok_or_else(|| {
                            AppError::new(
                                ErrorKind::ForegroundGuard,
                                format!("座標 ({}, {}) の下にウィンドウが無い", p.x, p.y),
                            )
                            .with_detail(no_window)
                        })?;
                    // 断ったウィンドウの detail に、届く先を決めた点を足す
                    self.check_window(&w, ctx, "座標の下", Hint::MouseGuard)
                        .and_then(|()| self.check_target(&w, ctx, "座標の下"))
                        .map_err(|mut e| {
                            if let Some(d) = e.detail.as_deref_mut() {
                                d["point"] = point;
                            }
                            e
                        })?;
                }
            }
            Target::Keyboard => {
                let w = self
                    .desktop
                    .foreground_window()
                    .map_err(backend_error)?
                    .ok_or_else(|| {
                        AppError::new(ErrorKind::ForegroundGuard, "前面のウィンドウが無い")
                            .with_detail(serde_json::json!({ "window": null }))
                    })?;
                self.check_window(&w, ctx, "前面", Hint::KeyboardGuard)
                    .and_then(|()| self.check_target(&w, ctx, "前面"))?;
                return Ok(Some(w));
            }
        }
        Ok(None)
    }

    /// 許可されたウィンドウを前面にする (D-050)。`SetForegroundWindow` を 1 回呼ぶだけで、入力は送らず、
    /// 最小化は復元しない。前面が別のアプリなら OS が断るので、それをそのまま終了コード 11 にする (理由は
    /// 前面のプロセスで分けて `reason` に入れる。D-056)。
    /// CLI として呼ぶたびに起動されたときは、AI の端末が前面なら OS は断らない (常駐の MCP サーバーは端末が前面でも
    /// 断られうる。D-056) ので、人の最後の入力からの無操作 (`capture.min_idle_ms`) も求める。
    fn focus(
        &mut self,
        i: usize,
        process: &str,
        title: Option<&str>,
        hwnd: Option<u64>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        // 題名での名指しは撮影の許可が要る (検証の守りの重ね。探す前に断る。D-152)
        refuse_title_naming(self.policy, title.is_some())?;
        // 名指しの候補は `windows` に出る窓と TUI の端末を除いた窓で、hwnd の指定があればそれに合う窓だけ
        // (D-139、D-180)。探しと取り直し (`still_there`) が同じ `admit` を共有する。`check_stop` / `settle` が
        // `&mut self` を取るので、述語が使う値は先に写す (借用を重ねない)
        let (policy, host_pids, self_hwnd) = (self.policy, ctx.host_pids, ctx.self_hwnd);
        let admit = |w: &WindowInfo| named_target_admitted(policy, w, host_pids, self_hwnd, hwnd);
        let Some(w) = self
            .desktop
            .find_window(process, title, &admit, false)
            .map_err(backend_error)?
        else {
            return Err(AppError::new(
                ErrorKind::FocusFailed,
                format!(
                    "前面にする対象が見つからない (process={process:?}, title={title:?}{})。{NAMED_WINDOW_SCOPE_NOTE}",
                    hwnd_shown(hwnd)
                ),
            )
            .with_reason(reason::NOT_FOUND)
            .with_hint(hint(Hint::FocusNotFound, ctx.surface)));
        };
        // 前面にしてよい相手か。フォアグラウンドガードと同じ判定 (設定、自分の端末、管理者権限)。設定と自分の端末は
        // 述語を通った窓には当たらない (守りの重ね。D-139)。権限の 7 は残る
        self.check_window(&w.info, ctx, "前面にする対象", Hint::FocusDenied)?;
        // 撮影の許可が無ければ題名を外す (D-152)
        let describe = target_label(policy, &w.info);
        if w.minimized {
            return Err(AppError::new(
                ErrorKind::FocusFailed,
                format!(
                    "対象 ({describe}) は最小化されている。focus は復元しない (restore で戻せる)"
                ),
            )
            .with_reason(reason::MINIMIZED)
            .with_hint(hint(Hint::FocusMinimized, ctx.surface)));
        }
        // 既に前面 (対象そのもの、または対象に所有されたダイアログ) なら何もしない。まだ呼んでいないので拒否は 7 にしない
        // 呼ぶ前の前面の hwnd を控える。呼んだ後に前面が変わったか (partial) をこれと比べる (D-065)
        let mut before: Option<usize> = None;
        if let Some(fg) = self.reached(&w, ctx, false, &mut before)? {
            ctx.focused
                .push(FocusInfo::new(i, &fg, shown_title(policy, &fg), false));
            return Ok(());
        }
        // 人が操作中なら前面を奪わない (D-049 の無操作の判定を focus にも掛ける。CLI の都度起動では、端末が前面なら
        // OS は断らないので、OS の拒否には頼れない)。判定は `__focus-helper` の子と共有する (D-138)
        focus_idle_check(self.policy, &|| self.desktop.idle_ms(), ctx.surface)?;
        let accepted = self
            .desktop
            .set_foreground(w.info.hwnd)
            .map_err(backend_error)?;
        if let Some(fg) = self.settle(&w, accepted, before, state, ctx)? {
            ctx.focused
                .push(FocusInfo::new(i, &fg, shown_title(policy, &fg), false));
            return Ok(());
        }
        // 失敗の理由を分ける: 対象が閉じられた (同じウィンドウを取り直せない) / 断られた (前面で 3 つに分ける)。
        // 補助プロセスを使ったときは、その後にもう一度確かめる (補助の間に閉じられることがある)
        // 取り直しも同じ述語で探す (前に出てきた許可の外の窓を「対象が閉じられた」の根拠にしない。D-139)
        let still_there = |d: &dyn Desktop| -> Result<bool, AppError> {
            Ok(d.find_window(process, title, &admit, false)
                .map_err(backend_error)?
                .is_some_and(|again| {
                    again.info.hwnd == w.info.hwnd && again.info.pid == w.info.pid
                }))
        };
        let surface = ctx.surface;
        let closed = |helper: Option<&HelperOutcome>| {
            let e = AppError::new(
                ErrorKind::FocusFailed,
                format!(
                    "対象 ({describe}) が閉じられたか、題名が変わった (SetForegroundWindow={})",
                    u8::from(accepted)
                ),
            )
            .with_reason(reason::CLOSED)
            .with_hint(hint(Hint::FocusNotFound, surface));
            match helper {
                Some(h) => e.with_detail(helper_detail(Some(h))),
                None => e,
            }
        };
        if !still_there(self.desktop)? {
            return Err(closed(None));
        }
        // 前面のプロセスで理由を分ける (D-056)。「前面が別のアプリ」と言うのは、前面がホスト以外のアプリのときだけ
        // (人が使っているとは言い切らない。前面のまま置かれていても同じく断られ、対象が一番手前に見えていても
        // 前面とは限らない。D-156)。前面がホスト (AI の端末など) なのに断られたのは、この ai-cu に前面化の権利が無いため
        // (常駐の MCP サーバー、起動の後の人の入力)。前面が無いか読めなければ断定しない。既に失敗の経路なので、
        // 前面を読めないこと自体は 8 にしない
        let read_fg = |d: &dyn Desktop| d.foreground_window().ok().flatten().filter(|f| f.pid != 0);
        let mut fg = read_fg(self.desktop);
        // 常駐の MCP サーバーは、起動の後の人の入力で前面化の権利を失う。断られ (0)、前面がホストなら、使い捨ての
        // 補助プロセスに 1 回だけ頼む (D-057)。前面が別のアプリなら補助も断られる (前面ロックの抜け道にしない) ので
        // 起動しない。CLI (TUI を含む) は都度起動なので、直接の呼び出しで足りる
        let mut helper: Option<HelperOutcome> = None;
        if ctx.surface == Surface::Mcp
            && !accepted
            && fg.as_ref().is_some_and(|f| front_is_host(f, ctx.host_pids))
        {
            self.check_stop(state, ctx)?;
            let outcome = self
                .desktop
                .set_foreground_by_helper(w.info.hwnd)
                .map_err(backend_error)?;
            let helper_accepted = outcome == HelperOutcome::Accepted;
            helper = Some(outcome);
            if let Some(reached) = self.settle(&w, helper_accepted, before, state, ctx)? {
                ctx.focused.push(FocusInfo::new(
                    i,
                    &reached,
                    shown_title(policy, &reached),
                    true,
                ));
                return Ok(());
            }
            if !still_there(self.desktop)? {
                return Err(closed(helper.as_ref()));
            }
            fg = read_fg(self.desktop);
        }
        let set_foreground = u8::from(accepted);
        let fg_process = fg
            .as_ref()
            .map(|f| f.process.clone())
            .filter(|p| !p.is_empty());
        let is_host = fg.as_ref().is_some_and(|f| front_is_host(f, ctx.host_pids));
        let mut detail = helper_detail(helper.as_ref());
        detail["set_foreground"] = serde_json::json!(set_foreground);
        detail["foreground_process"] = serde_json::json!(fg_process);
        detail["foreground_is_host"] = serde_json::json!(is_host);
        let now = fg_process.unwrap_or_else(|| "(不明)".into());
        let (mut message, why, situation) = match fg {
            Some(_) if is_host => (
                format!(
                    "対象 ({describe}) を前面にできなかった (SetForegroundWindow={set_foreground}。前面は ai-cu を起動した側 ({now}))。この ai-cu には前面化の権利が無い (常駐している、または起動の後に人が操作した)"
                ),
                reason::REFUSED_HOST_FRONT,
                Hint::FocusHostFront,
            ),
            Some(_) => {
                let mut message = format!(
                    "対象 ({describe}) を前面にできなかった (SetForegroundWindow={set_foreground}。前面 (キーの届く窓) は {now})。前面が別のアプリにある (人が使っている、または前面のまま置かれている)。対象の窓が一番手前に見えていても、前面とは限らない"
                );
                // 前面が端末のアプリなら、既定のターミナルが開いた対象自身のコンソールの窓のことがある (D-159)。
                // reason と detail は変えず、message と MCP の hint だけを替える
                let situation = if is_console_host(&now) {
                    message.push_str("。前面が端末なら、対象がコンソールのアプリのとき、Windows の既定のターミナルが対象自身のコンソールの窓を開いて前面を取ったことがある (起動し直すなら新しいコンソールを作らせない。PowerShell なら Start-Process -NoNewWindow)");
                    Hint::FocusRefusedConsole
                } else {
                    Hint::FocusRefused
                };
                (message, reason::REFUSED_OTHER_APP, situation)
            }
            None => (
                format!(
                    "対象 ({describe}) を前面にできなかった (SetForegroundWindow={set_foreground}。前面のウィンドウを確かめられない)"
                ),
                reason::REFUSED_UNKNOWN,
                Hint::FocusRefusedUnknown,
            ),
        };
        if let Some(h) = &helper {
            let what = match h {
                HelperOutcome::Failed(why) => format!("failed: {why}"),
                other => other.label().to_string(),
            };
            message.push_str(&format!(
                "。前面化の補助プロセスでも前面にできなかった ({what})"
            ));
        }
        Err(AppError::new(ErrorKind::FocusFailed, message)
            .with_reason(why)
            .with_detail(detail)
            .with_hint(hint(situation, ctx.surface)))
    }

    /// クリップボードに文字を置く (D-157)。入力は送らず、前面も変えないので、前面のガードは掛けない。
    /// 人が操作中なら、どのアプリが前面でも 10 で何も置かない (クリップボードは窓口で 1 つ)。他のアプリが開いていれば
    /// `STOP_POLL_MS` ごとに停止要因を見ながら `CLIPBOARD_OPEN_MS` まで試し直し、尽きたら 8 (`clipboard_busy`。
    /// 中身は変わらない)。空にした後に置けなければ 8 と partial (元の中身は失われた)。`counts` は Step の
    /// (chars, lines)
    fn clipboard(
        &mut self,
        i: usize,
        text: &str,
        counts: (usize, usize),
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let surface = ctx.surface;
        if let Some((e, idle, min_idle)) = idle_refusal(
            self.policy,
            &|| self.desktop.idle_ms(),
            "クリップボードを書き換えない",
        )? {
            return Err(e
                .with_detail(idle_detail(idle, min_idle))
                .with_hint(hint(Hint::ClipboardUserActive, surface)));
        }
        let start = self.clock.now_ms();
        loop {
            match self
                .desktop
                .set_clipboard_text(text)
                .map_err(backend_error)?
            {
                ClipboardSet::Set => break,
                ClipboardSet::Busy(code) => {
                    let waited = self.clock.now_ms().saturating_sub(start);
                    if waited >= CLIPBOARD_OPEN_MS {
                        return Err(AppError::new(
                            ErrorKind::OsError,
                            format!(
                                "クリップボードは書き換えていない。別のアプリがクリップボードを開いていて、{waited} ms 試し直しても開けなかった (最後の OpenClipboard の GetLastError={code})"
                            ),
                        )
                        .with_reason(reason::CLIPBOARD_BUSY)
                        .with_hint(hint(Hint::ClipboardBusy, surface)));
                    }
                    self.clock.sleep_ms(STOP_POLL_MS);
                    self.check_stop(state, ctx)?;
                }
                ClipboardSet::Emptied(why) => {
                    // 人の元の中身を消した後の失敗なので、書き換えていないとは言わない (D-065 の partial)
                    ctx.partial = true;
                    return Err(AppError::new(
                        ErrorKind::OsError,
                        format!("元の中身は失われ、クリップボードは空 ({why})"),
                    )
                    .with_hint(hint(Hint::ClipboardEmptied, surface)));
                }
            }
        }
        ctx.partial = true;
        let (chars, lines) = counts;
        ctx.clipboard.push(ClipboardInfo {
            action_index: i,
            chars,
            lines,
            history_excluded: true,
        });
        Ok(())
    }

    /// 許可されたウィンドウに `WM_CLOSE` を 1 回置く (D-062)。入力は送らず、前面も変えないので、前面のガードは
    /// 掛けない。対象 (または対象に所有されたダイアログ) が前面で人が操作中なら、人が使っているウィンドウを
    /// 取り上げないよう 10 で断る。置いた後は消えるのを短く (`CLOSE_SETTLE_MS`) 待ち、見える窓から消えたか (`gone`) と、
    /// 破棄されず同じプロセスのまま隠れただけか (`hidden`。トレイに入るアプリ) を `closed` に残す (消えなくても成功。
    /// 保存の確認が出ていることが多い。残った相手がダイアログなら `note` に理由と次の手も入れる。D-232)。
    /// 壊れたら待たずに抜け、隠れている間は上限まで待ってから決める (D-096)。
    /// 上限まで見えて残ったときだけ、応答しているかを 1 回問い合わせて (`responding`。応答しなければ `note` も)、状態を
    /// 1 回読み直す。その間に壊れていれば `gone` は真、隠れただけなら残ったとする (D-234)。
    /// 窓が壊れたら、同じ上限の残りでプロセスが終わるのも待ち、終わったか (`exited`) と終了コード (`exit_code`) を残す
    /// (`wait_exit`。D-249)。この待ちは結果を読むだけで窓はもう閉じているので、人のマウスでは止めず、実行の期限が
    /// 来ても待つのをやめて成功で返る (停止の要求では止まる)。見張りの基準は置き直さないので、続く操作があれば、
    /// その頭の確認が待つ間の動きと期限を拾って止まる。
    /// 同じ実行 (MCP では持ち越した前の呼び出しも。D-186) で自分の入力を送った後なら、置く前に間を空ける
    /// (`wait_after_own_input`。D-174)。
    fn close(
        &mut self,
        i: usize,
        process: &str,
        title: &str,
        hwnd: Option<u64>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let not_found = |message: String| {
            AppError::new(ErrorKind::WindowNotFound, message)
                .with_hint(hint(Hint::CloseNotFound, ctx.surface))
        };
        // close は title が必須なので、撮影の許可が無ければ常に断る (検証の守りの重ね。探す前に。D-152)
        refuse_title_naming(self.policy, true)?;
        // 名指しの候補は `windows` に出る窓と TUI の端末を除いた窓で、hwnd の指定があればそれに合う窓だけ
        // (D-139、D-180)
        let (policy, host_pids, self_hwnd) = (self.policy, ctx.host_pids, ctx.self_hwnd);
        let Some(w) = self
            .desktop
            .find_window(
                process,
                Some(title),
                &|w| named_target_admitted(policy, w, host_pids, self_hwnd, hwnd),
                false,
            )
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "閉じる対象が見つからない (process={process:?}, title={title:?}{})。{NAMED_WINDOW_SCOPE_NOTE}",
                hwnd_shown(hwnd)
            )));
        };
        // 閉じてよい相手か。フォアグラウンドガードと同じ判定 (設定、自分の端末、起動した側、管理者権限)。権限の
        // ほかは述語を通った窓には当たらない (守りの重ね。D-139)
        self.check_window(&w.info, ctx, "閉じる対象", Hint::CloseDenied)?;
        // 撮影の許可が無ければ題名を外す (D-152。今は入口で断るので、守りの重ね)
        let describe = target_label(policy, &w.info);
        self.wait_after_own_input(state, ctx)?;
        // モーダルのダイアログを開いている (無効な) ウィンドウは、閉じるボタンも押せない。click と同じ範囲に留める。
        // 対象 (か所有されたダイアログ) が前面で人が操作中なら取り上げない
        self.refuse_if_disabled_or_active(
            &w.info,
            &describe,
            "閉じない",
            (Hint::CloseDisabled, Hint::CloseUserActive),
            ctx.surface,
            state.own_input_exemption(),
        )?;
        // 終わった後のプロセスは開けるとは限らないので、置く前に開いておく。開けなくても閉じる (D-249)
        let exit_watch = self
            .desktop
            .watch_exit(w.info.hwnd, w.info.pid)
            .map_err(backend_error)?;
        if !self
            .desktop
            .post_close(w.info.hwnd)
            .map_err(backend_error)?
        {
            return Err(not_found(format!(
                "対象 ({describe}) に WM_CLOSE を置けなかった (閉じられたか、置けない相手)"
            )));
        }
        // WM_CLOSE を置いた (この後の待ちで止まっても、閉じる依頼は届いている。D-065)
        ctx.partial = true;
        // 壊れたらすぐ抜ける。見える間と隠れた間は上限まで読み直す (壊す途中で一瞬隠れた窓を「隠れただけ」と
        // 取り違えない。D-096)。抜けた時の最後の状態で決める
        let mut waited = 0;
        let last = loop {
            let presence = self
                .desktop
                .window_presence(w.info.hwnd, w.info.pid)
                .map_err(backend_error)?;
            if presence == WindowPresence::Destroyed || waited >= CLOSE_SETTLE_MS {
                break presence;
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            waited += STOP_POLL_MS;
            self.check_stop(state, ctx)?;
        };
        let (gone, hidden, responding) = match last {
            WindowPresence::Destroyed => (true, false, None),
            WindowPresence::Hidden => (true, true, None),
            WindowPresence::Visible => {
                let responding = self
                    .desktop
                    .window_responding(w.info.hwnd)
                    .map_err(backend_error)?;
                // 問い合わせの間に処理が終わって閉じた窓を「残った」と返さない。隠れた瞬間では決めない (D-096、D-234)
                match self
                    .desktop
                    .window_presence(w.info.hwnd, w.info.pid)
                    .map_err(backend_error)?
                {
                    WindowPresence::Destroyed => (true, false, None),
                    WindowPresence::Visible | WindowPresence::Hidden => (false, false, responding),
                }
            }
        };
        // 応答しないダイアログは、まだ WM_CLOSE を処理していない。「close では閉じない」とは言わない (D-234)
        let note = if gone {
            None
        } else if responding == Some(false) {
            Some(CLOSE_NOT_RESPONDING_NOTE)
        } else if w.info.class == DIALOG_CLASS {
            Some(CLOSE_DIALOG_NOTE)
        } else {
            None
        };
        // 窓が残っているか隠れただけなら、プロセスは動いている (同じ pid の窓が在る)。壊れたときは次の待ちで決める。
        // 待つ間に止められても窓を閉じたことが結果に残るよう、先に積む (D-249)
        let destroyed = gone && !hidden;
        ctx.closed.push(CloseInfo {
            action_index: i,
            hwnd: w.info.hwnd,
            process: w.info.process.clone(),
            title: shown_title(self.policy, &w.info),
            gone,
            hidden,
            exited: if destroyed { None } else { Some(false) },
            exit_code: None,
            responding,
            note,
        });
        if destroyed && let Some(watch) = exit_watch {
            self.wait_exit(watch.as_ref(), waited, ctx)?;
        }
        Ok(())
    }

    /// 窓を閉じるメッセージ (`close` の WM_CLOSE、`end_session` の知らせ) を送る前の間 (D-174、D-252)。同じ実行 (MCP では
    /// 取り込んだ前の呼び出しも。D-186) で自分の入力を送ったなら、送り終えてから `CLOSE_AFTER_OWN_INPUT_MS` 経つまで
    /// 待つ。送ったメッセージは、入力の列に残る打鍵より先に取り出される (GetMessage の順)。人の入力を見たかによらず
    /// 生の時刻を見る。wait と同じく停止と人のマウスを見て、止まれば何も送らない。待つ間の人のキー入力は、この後の
    /// 操作中の判定が拾う
    fn wait_after_own_input(&mut self, state: &mut State, ctx: &Ctx<'_>) -> Result<(), AppError> {
        if let Some(end) = state.own_input_end_ms {
            let elapsed = self.clock.now_ms().saturating_sub(end);
            if elapsed < CLOSE_AFTER_OWN_INPUT_MS {
                self.sleep(CLOSE_AFTER_OWN_INPUT_MS - elapsed, state, ctx)?;
            }
        }
        Ok(())
    }

    /// `close` で窓が壊れた後、持ち主のプロセスが終わるのを待つ (D-249)。`waited` は窓が消えるのを待った長さで、
    /// 合わせて `CLOSE_SETTLE_MS` まで (窓が消えてから数え直さない)。見るたびに `closed` の最後の項目を書き直すので、
    /// 待つ間に止められても (6) 最後に見た状態が残る。待つ間に見るのは停止の要求と実行の期限で、人のマウスは見ない
    /// (`close` の説明)。期限が来たら 6 にせず、最後に見た状態のまま成功で返る: 頼まれた `close` は済んでいる。時間の
    /// 予算は撮影や要素の読みの時間を数えないので、期限のすぐ手前の `close` は起きうる
    fn wait_exit(
        &mut self,
        watch: &dyn ExitWatch,
        mut waited: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        loop {
            let seen = watch.poll();
            if let Some(info) = ctx.closed.last_mut() {
                (info.exited, info.exit_code) = exit_fields(seen);
            }
            if seen != ExitState::Running || waited >= CLOSE_SETTLE_MS || self.past_deadline(ctx) {
                return Ok(());
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            waited += STOP_POLL_MS;
            if let Some(r) = self.stops.poll() {
                return Err(Self::stopped(r));
            }
        }
    }

    /// 名指しの窓を持つプロセスの最上位の窓すべて (隠れた窓も) に、サインアウトの知らせを送る (D-252)。入力は送らず、
    /// 前面も変えない。送るのは裏のスレッド (`Desktop::begin_end_session`) で、ここは進み具合と停止を見て、待つ。
    /// 同意しない、終わらない、時間切れでも成功で、どうなったかは `end_session` の項目に残す。
    /// 「終わる」は取り消せないので、送る前にすべて確かめ、どの断りでも何も送っていない。送り始めた後は、どの出口でも
    /// 締めて (`SessionEnding::settle`)、一部の窓だけが終わると思った状態や、終わる支度のままの窓を残さない
    fn end_session(
        &mut self,
        i: usize,
        spec: &EndSessionSpec<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let surface = ctx.surface;
        let not_found = |message: String| {
            AppError::new(ErrorKind::WindowNotFound, message)
                .with_hint(hint(Hint::EndSessionNotFound, surface))
        };
        let policy = self.policy;
        // 検証の守りの重ね (close の `refuse_title_naming` と同じ)。窓を探す前に断る
        policy
            .check_action_kind(ActionKind::EndSession)
            .map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
        // 窓を数えるより先に待つ。自分の入力で閉じた窓や開いた窓を、数え違えない
        self.wait_after_own_input(state, ctx)?;
        // 桁が落ちても、下の述語が元の値で比べるので、別の窓を名指さない
        let windows = self
            .desktop
            .process_windows(spec.hwnd as usize)
            .map_err(backend_error)?;
        // 名指しの述語は close と同じもの (D-139、D-180)。違うのは、見えない窓も候補に入ること
        let want = normalize_process(spec.process);
        let Some(named) = windows.iter().find(|w| {
            normalize_process(&w.process) == want
                && named_target_admitted(policy, w, ctx.host_pids, ctx.self_hwnd, Some(spec.hwnd))
        }) else {
            return Err(not_found(format!(
                "終了を知らせる対象が見つからない (process={:?}{})。{END_SESSION_SCOPE_NOTE}",
                spec.process,
                hwnd_shown(Some(spec.hwnd))
            )));
        };
        self.check_window(named, ctx, "終了を知らせる対象", Hint::EndSessionDenied)?;
        let describe = target_label(policy, named);
        if let Some(why) = refused_process(&windows, ctx.self_hwnd) {
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!("対象 ({describe}) は{why}なので、設定にかかわらず終了を知らせない"),
            )
            .with_hint(hint(Hint::EndSessionDenied, surface))
            .with_detail(serde_json::json!({ "window": window_detail(named) })));
        }
        // 同じプロセスの窓は全部終わりうるので、前面かは窓 (`front_is`) ではなくプロセスで見る。ダイアログを開いた
        // 無効な窓は断らない: OS は無効な窓にも送り、そのままのサインアウトは確かめたい場面の 1 つ。
        // 無操作を求めない設定では前面を読まない
        if policy.capture_min_idle_ms() != 0
            && self
                .desktop
                .foreground_window()
                .map_err(backend_error)?
                .is_some_and(|fg| fg.pid == named.pid)
        {
            self.refuse_if_user_active(
                &describe,
                &format!("、前面の窓と同じプロセスの対象 ({describe}) に終了を知らせない"),
                Hint::EndSessionUserActive,
                surface,
                state.own_input_exemption(),
                false,
            )?;
        }
        // 許可の外の窓には送らない。外した窓が在ったことも、その数も、どこにも出さない (D-139)
        let targets: Vec<&WindowInfo> = windows
            .iter()
            .filter(|w| policy.check_window(w).is_ok())
            .collect();
        let hwnds: Vec<usize> = targets.iter().map(|w| w.hwnd).collect();
        let nothing_sent = || {
            not_found(format!(
                "対象のプロセスを開けないか、窓の持ち主が替わったので、何も送っていない ({describe})"
            ))
        };
        // 開いておく間は pid が使い回されないので、送る直前の「まだ同じプロセスの窓か」の確かめが確かになる。
        // 締めの知らせまで効かせるため、`settle` の後まで持つ
        let Some(watch) = self
            .desktop
            .watch_exit(named.hwnd, named.pid)
            .map_err(backend_error)?
        else {
            return Err(nothing_sent());
        };
        let Some(mut ending) = self
            .desktop
            .begin_end_session(named.hwnd, named.pid, &hwnds, spec.cancel, spec.timeout_ms)
            .map_err(backend_error)?
        else {
            return Err(nothing_sent());
        };
        // 送り始めた (この後の待ちで止まっても、知らせは届いている。D-065)
        ctx.partial = true;
        let started = self.clock.now_ms();
        ctx.end_session.push(EndSessionInfo::new(
            i,
            named,
            shown_title(policy, named),
            &targets,
        ));
        let watched = self.watch_ending(
            spec.timeout_ms,
            started,
            ending.as_ref(),
            watch.as_ref(),
            state,
            ctx,
        );
        let settled = ending.settle();
        self.note_ending(&settled, watch.as_ref(), started, ctx);
        watched
    }

    /// `end_session` の待ち (D-252)。`STOP_POLL_MS` ごとに進み具合を項目に書き、待ち終わりか、止まるところで返る。
    /// 待ち終わりは停止の確かめより先に見る (終わったのと同時に動いたマウスで 6 にしない)。
    /// 結論 (`told`) を伝えた後も、停止の要求と人のマウスでは 6 になる (枠の札は、動かすと止まると約束している)。
    /// 実行の期限だけは、伝えた後か、もう送るものが無ければ、待つのをやめて成功で返る: 頼まれた知らせは済んでいる
    /// (`wait_exit` と同じ)。
    /// 期限を見るのは停止の確かめの 1 か所だけにし、伝えたかはその後で読む。2 か所で見るとその間に期限が来たとき、
    /// 先に読むとその後に伝え終えたときに、伝えたのに 6 になる
    fn watch_ending(
        &mut self,
        timeout_ms: u64,
        started: u64,
        ending: &dyn SessionEnding,
        watch: &dyn ExitWatch,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let mut done_at = None;
        loop {
            let progress = ending.poll();
            let exit = self.note_ending(&progress, watch, started, ctx);
            let elapsed = self.clock.now_ms().saturating_sub(started);
            let over = if progress.done {
                let since_done = elapsed - *done_at.get_or_insert(elapsed);
                exit != ExitState::Running
                    || elapsed >= timeout_ms
                    // 終わるはずでなければ (取り消した、送れなかった) 残るのが普通なので、終わってしまわないかを短く
                    // 見るだけにする
                    || (!progress.exit_expected() && since_done >= CLOSE_SETTLE_MS)
            } else {
                elapsed >= timeout_ms + END_SESSION_GRACE_MS
            };
            if over {
                return Ok(());
            }
            if let Err(e) = self.check_stop(state, ctx) {
                let now = ending.poll();
                let sent_all = now.done || now.told.is_some();
                return if e.past_deadline && sent_all {
                    Ok(())
                } else {
                    Err(e)
                };
            }
            self.clock.sleep_ms(STOP_POLL_MS);
        }
    }

    /// 進み具合と、プロセスの今の状態を、`end_session` の最後の項目に書く。読んだ状態を返す
    fn note_ending(
        &self,
        progress: &SessionProgress,
        watch: &dyn ExitWatch,
        started: u64,
        ctx: &mut Ctx<'_>,
    ) -> ExitState {
        let exit = watch.poll();
        let elapsed = self.clock.now_ms().saturating_sub(started);
        if let Some(info) = ctx.end_session.last_mut() {
            info.update(progress, exit, elapsed);
        }
        exit
    }

    /// 窓に触れる操作 (close、resize) の前の 2 つの判定 (D-062、D-150)。無効な窓 (モーダルのダイアログを開いている。
    /// 人も閉じるボタンや縁を押せない) は 7 (`target_disabled`)。対象か、対象に所有されたダイアログが前面で、人が
    /// 操作中 (`capture.min_idle_ms`) なら 10。`refusal` は文の結び (「閉じない」など)、`hints` は (無効, 操作中) の次の手。
    /// `own_input_end_ms` は同じ実行か、MCP では持ち越した前の呼び出しで自分の入力の束を送り終えた時刻 (人の入力を
    /// 見た実行では None。`State::own_input_exemption`)。その後に入力が無ければ (`own_input_is_last`) 操作中に数えない
    /// (D-172、D-186)。
    /// 2 つの判定は `refuse_if_disabled` と `refuse_if_user_active` で、minimize は前面の読みを自分で持ち、restore は無操作を
    /// 前面によらず掛けるので、それらを直に呼ぶ (D-182)。end_session は無効な窓を断らず、前面をプロセスで見るので、
    /// `refuse_if_user_active` だけを直に呼ぶ (D-252)
    fn refuse_if_disabled_or_active(
        &self,
        w: &WindowInfo,
        describe: &str,
        refusal: &str,
        hints: (Hint, Hint),
        surface: Surface,
        own_input_end_ms: Option<u64>,
    ) -> Result<(), AppError> {
        let (disabled, active) = hints;
        self.refuse_if_disabled(w, describe, refusal, disabled, surface)?;
        // 無操作を求めない設定では前面を読まない
        if self.policy.capture_min_idle_ms() == 0 {
            return Ok(());
        }
        let in_front = self
            .desktop
            .foreground_window()
            .map_err(backend_error)?
            .is_some_and(|fg| self.front_is(&fg, w));
        if in_front {
            self.refuse_if_user_active(describe, refusal, active, surface, own_input_end_ms, true)?;
        }
        Ok(())
    }

    /// 無効な窓 (モーダルのダイアログを開いている) は 7 (`target_disabled`。D-062、D-150、D-182)。
    /// `refusal` は文の結び、`disabled` は次の手
    fn refuse_if_disabled(
        &self,
        w: &WindowInfo,
        describe: &str,
        refusal: &str,
        disabled: Hint,
        surface: Surface,
    ) -> Result<(), AppError> {
        if !self.desktop.window_enabled(w.hwnd).map_err(backend_error)? {
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!("対象 ({describe}) は無効 (多くはダイアログを開いている) なので{refusal}"),
            )
            .with_reason(reason::TARGET_DISABLED)
            .with_hint(hint(disabled, surface)));
        }
        Ok(())
    }

    /// 人が操作中 (`capture.min_idle_ms`) なら 10 (D-062、D-150、D-182)。前面かどうかは見ない (掛けるかは呼ぶ側が
    /// 決める)。`in_front` が真なら文に「対象 (…) が前面にあり、」と書く (close と resize の今の文)。前面にあるのが
    /// 対象とは限らない end_session (D-252) は偽にし、`refusal` で言う。
    /// `own_input_end_ms` の免除は `refuse_if_disabled_or_active` と同じ (D-172)
    fn refuse_if_user_active(
        &self,
        describe: &str,
        refusal: &str,
        active: Hint,
        surface: Surface,
        own_input_end_ms: Option<u64>,
        in_front: bool,
    ) -> Result<(), AppError> {
        let min_idle = self.policy.capture_min_idle_ms();
        if min_idle == 0 {
            return Ok(());
        }
        let idle = self.desktop.idle_ms().map_err(backend_error)?;
        // 最後の入力が同じ実行 (MCP では持ち越した前の呼び出しも) の自分の入力の束なら、人の操作に数えない
        // (D-172、D-186)
        let since_own = own_input_end_ms.map(|end| self.clock.now_ms().saturating_sub(end));
        if human_input_after_own(idle, min_idle, since_own) {
            let front = if in_front {
                format!("対象 ({describe}) が前面にあり、")
            } else {
                String::new()
            };
            return Err(AppError::new(
                ErrorKind::UserActive,
                format!(
                    "{front}人が操作中なので{refusal} (最後の入力から {idle} ms。{min_idle} ms 以上の無操作が要る: capture.min_idle_ms)"
                ),
            )
            .with_detail(idle_detail(idle, min_idle))
            .with_hint(hint(active, surface)));
        }
        Ok(())
    }

    /// 許可されたウィンドウの大きさを変える (D-150)。入力は送らず、前面も Z 順も変えないので、前面のガードは掛けない。
    /// close と同じ順で探して判定し (名指しの候補、`check_window`、無効、無操作)、最小化・最大化の窓は 7 で断る
    /// (resize は元に戻さない。最小化は restore で戻せる。D-182)。大きさの読みが壊れている (中身か枠が外側より大きい) か、論理の指定で画面の DPI が
    /// 読めなければ 8、換算後が上限を超えれば 3 で、どれも何も送らない。外側の大きさは今の実測の差
    /// (外側 − 基準) を狙いに足して逆算する。要求を置いた後は `RESIZE_SETTLE_MS` まで `STOP_POLL_MS` ごとに読み直し、
    /// 基準が狙いに届けば抜ける。届かなくても成功のまま `exact: false` で、最後の読みを `resized` に残す
    fn resize(
        &mut self,
        i: usize,
        spec: &ResizeSpec<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let surface = ctx.surface;
        let not_found = |message: String| {
            AppError::new(ErrorKind::WindowNotFound, message)
                .with_hint(hint(Hint::ResizeNotFound, surface))
        };
        let (process, title, hwnd) = (spec.process, spec.title, spec.hwnd);
        // 題名での名指しは撮影の許可が要る (検証の守りの重ね。探す前に断る。D-152)
        refuse_title_naming(self.policy, title.is_some())?;
        // 名指しの候補は `windows` に出る窓と TUI の端末を除いた窓で、hwnd の指定があればそれに合う窓だけ
        // (D-139、D-180)
        let (policy, host_pids, self_hwnd) = (self.policy, ctx.host_pids, ctx.self_hwnd);
        let Some(w) = self
            .desktop
            .find_window(
                process,
                title,
                &|w| named_target_admitted(policy, w, host_pids, self_hwnd, hwnd),
                false,
            )
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "大きさを変える対象が見つからない (process={process:?}, title={title:?}{})。{NAMED_WINDOW_SCOPE_NOTE}",
                hwnd_shown(hwnd)
            )));
        };
        // 大きさを変えてよい相手か。close と同じ判定 (設定、自分の端末、起動した側、管理者権限)
        self.check_window(&w.info, ctx, "大きさを変える対象", Hint::ResizeDenied)?;
        // 撮影の許可が無ければ題名を外す (D-152)
        let describe = target_label(policy, &w.info);
        let window_state = |message: String, why: &'static str| {
            AppError::new(ErrorKind::ForegroundGuard, message)
                .with_reason(why)
                .with_hint(hint(Hint::ResizeWindowState, surface))
        };
        // 最小化の判定は focus と同じ場所 (`TopWindow::minimized`)
        if w.minimized {
            return Err(window_state(
                format!(
                    "対象 ({describe}) は最小化されている。resize は元に戻さない (restore で戻せる)"
                ),
                reason::MINIMIZED,
            ));
        }
        let Some(g) = self
            .desktop
            .window_geometry(w.info.hwnd)
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "対象 ({describe}) の大きさを読む前に窓が消えた"
            )));
        };
        // 探した後に最小化された窓へは送らない (上の `TopWindow::minimized` と 2 重の確認)
        if g.minimized {
            return Err(window_state(
                format!(
                    "対象 ({describe}) は最小化されている。resize は元に戻さない (restore で戻せる)"
                ),
                reason::MINIMIZED,
            ));
        }
        // 最大化の窓に送ると、最大化の印のまま大きさだけ変わる。人も縁を掴めないので断る
        if g.maximized {
            return Err(window_state(
                format!("対象 ({describe}) は最大化されている。ai-cu は元に戻さない"),
                reason::MAXIMIZED,
            ));
        }
        // 応答しない窓へ置いた要求は列に残り、`exact: false` で戻った後に効く。送り直しと重なるので送らない
        if g.hung {
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!("対象 ({describe}) は応答していない。大きさの要求を送っていない"),
            )
            .with_reason(reason::NOT_RESPONDING)
            .with_hint(hint(Hint::ResizeNotResponding, surface)));
        }
        // 読みの正気の検査: 中身と枠は外側に収まる。収まらない読みは壊れているので、逆算に使わない
        // (差の割合では判定しない。D-150)
        let fits = |r: Rect| r.w <= g.outer.w && r.h <= g.outer.h;
        if !fits(g.client) || !fits(g.frame) {
            return Err(AppError::new(
                ErrorKind::OsError,
                format!(
                    "対象 ({describe}) の大きさの読みが壊れている (外側 {}x{}、枠 {}x{}、中身 {}x{})。何も送っていない",
                    g.outer.w, g.outer.h, g.frame.w, g.frame.h, g.client.w, g.client.h
                ),
            ));
        }
        self.refuse_if_disabled_or_active(
            &w.info,
            &describe,
            "大きさを変えない",
            (Hint::ResizeDisabled, Hint::ResizeUserActive),
            surface,
            state.own_input_exemption(),
        )?;
        // 狙いを物理にする。論理なら画面の有効 DPI で換算する (読めなければ 96 に倒さず 8)
        let (want_w, want_h) = if spec.logical {
            let Some(dpi) = g.dpi else {
                return Err(AppError::new(
                    ErrorKind::OsError,
                    format!(
                        "対象 ({describe}) の画面の DPI を読めないので、論理の大きさを物理に換算できない。何も送っていない"
                    ),
                ));
            };
            let (pw, ph) = (
                logical_to_physical(spec.width, dpi),
                logical_to_physical(spec.height, dpi),
            );
            let max = u64::from(RESIZE_MAX);
            if pw > max || ph > max {
                return Err(AppError::new(
                    ErrorKind::InvalidScript,
                    format!(
                        "resize の論理の大きさ {}x{} は、画面の DPI {dpi} で物理に換算すると {pw}x{ph} になり、上限 {RESIZE_MAX} を超える",
                        spec.width, spec.height
                    ),
                )
                .with_hint(hint(Hint::ResizeTooLarge, surface)));
            }
            // 上の検査で RESIZE_MAX 以下なので u32 に収まる
            (pw as u32, ph as u32)
        } else {
            (spec.width, spec.height)
        };
        // 外側の大きさを逆算する: 狙い + (今の外側 − 今の基準)
        let basis = resize_basis(&g, spec.area);
        let outer_w = want_w.saturating_add(g.outer.w.saturating_sub(basis.w));
        let outer_h = want_h.saturating_add(g.outer.h.saturating_sub(basis.h));
        if !self
            .desktop
            .set_window_size(w.info.hwnd, outer_w, outer_h)
            .map_err(backend_error)?
        {
            return Err(not_found(format!(
                "対象 ({describe}) に大きさの要求を置けなかった (窓が閉じられた)"
            )));
        }
        // 要求を置いた (この後の待ちで止まっても、大きさの要求は届いている。D-065)
        ctx.partial = true;
        let mut waited = 0;
        let last = loop {
            let Some(now) = self
                .desktop
                .window_geometry(w.info.hwnd)
                .map_err(backend_error)?
            else {
                // 要求は置いてあるので、「変えていない」で始まる ResizeNotFound の文は使わない
                return Err(AppError::new(
                    ErrorKind::WindowNotFound,
                    format!("対象 ({describe}) は、大きさの要求を置いた後に窓が消えた"),
                )
                .with_hint(hint(Hint::ResizeGoneAfterRequest, surface)));
            };
            let b = resize_basis(&now, spec.area);
            if (b.w == want_w && b.h == want_h) || waited >= RESIZE_SETTLE_MS {
                break now;
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            waited += STOP_POLL_MS;
            self.check_stop(state, ctx)?;
        };
        let b = resize_basis(&last, spec.area);
        ctx.resized.push(ResizeInfo {
            action_index: i,
            hwnd: w.info.hwnd,
            process: w.info.process.clone(),
            title: shown_title(self.policy, &w.info),
            area: spec.area.as_str(),
            logical: spec.logical,
            dpi: g.dpi,
            requested: Size {
                width: want_w,
                height: want_h,
            },
            frame: last.frame,
            client: last.client,
            exact: b.w == want_w && b.h == want_h,
        });
        Ok(())
    }

    /// 許可されたウィンドウを最小化する (D-182)。入力は送らない。resize と同じ順で探して判定し (名指しの候補、
    /// `check_window`)、状態を読む。もう最小化なら何も送らず成功 (`changed: false`)。最大化の窓も最小化する。
    /// 応答しない窓は 7 (`not_responding`)、無効な窓は 7 (`target_disabled`)。送る前に前面を 1 回だけ読み、対象 (か対象が
    /// 開いたダイアログ) が前面なら、人が操作中は 10 で断り、送るのは `SW_MINIMIZE` (人の最小化のボタンと同じく次の窓が
    /// 前面になる)。前面でなければ無操作の判定は掛けず、`SW_SHOWMINNOACTIVE` (前面を動かさない)。要求を置いた後は
    /// `SHOW_SETTLE_MS` まで `STOP_POLL_MS` ごとに読み直し、最小化に届けば抜ける。届かなくても成功のまま `reached: false`。
    /// 前面の窓を最小化したときは、前面が移った先を読んで覚える (続く restore の前面の条件で使う。D-230)。読めないか
    /// 決まらなければ覚えず、成功のまま
    fn minimize(
        &mut self,
        i: usize,
        target: &NamedTarget<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let surface = ctx.surface;
        let not_found = |message: String| {
            AppError::new(ErrorKind::WindowNotFound, message)
                .with_hint(hint(Hint::MinimizeNotFound, surface))
        };
        let (process, title, hwnd) = (target.process, target.title, target.hwnd);
        // 題名での名指しは撮影の許可が要る (検証の守りの重ね。探す前に断る。D-152)
        refuse_title_naming(self.policy, title.is_some())?;
        // 名指しの候補は resize と同じ (D-139、D-180)
        let (policy, host_pids, self_hwnd) = (self.policy, ctx.host_pids, ctx.self_hwnd);
        let Some(w) = self
            .desktop
            .find_window(
                process,
                title,
                &|w| named_target_admitted(policy, w, host_pids, self_hwnd, hwnd),
                false,
            )
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "最小化する対象が見つからない (process={process:?}, title={title:?}{})。{NAMED_WINDOW_SCOPE_NOTE}",
                hwnd_shown(hwnd)
            )));
        };
        // 最小化してよい相手か。resize と同じ判定 (設定、自分の端末、起動した側、管理者権限)
        self.check_window(&w.info, ctx, "最小化する対象", Hint::MinimizeDenied)?;
        // 撮影の許可が無ければ題名を外す (D-152)
        let describe = target_label(policy, &w.info);
        let Some(g) = self
            .desktop
            .window_geometry(w.info.hwnd)
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "対象 ({describe}) の状態を読む前に窓が消えた"
            )));
        };
        let info = |changed: bool, reached: bool, maximized: bool| ShowInfo {
            action_index: i,
            hwnd: w.info.hwnd,
            process: w.info.process.clone(),
            title: shown_title(policy, &w.info),
            changed,
            reached,
            maximized,
        };
        // もう最小化なら何も送らない (べき等)
        if g.minimized {
            ctx.minimized.push(info(false, true, g.maximized));
            return Ok(());
        }
        // 応答しない窓へ置いた要求は列に残り、後から効いて送り直しと重なるので送らない (resize と同じ)
        if g.hung {
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!("対象 ({describe}) は応答していない。最小化の要求を送っていない"),
            )
            .with_reason(reason::NOT_RESPONDING)
            .with_hint(hint(Hint::MinimizeNotResponding, surface)));
        }
        // モーダルのダイアログを開いている窓は、人も最小化のボタンを押せない
        self.refuse_if_disabled(
            &w.info,
            &describe,
            "最小化しない",
            Hint::MinimizeDisabled,
            surface,
        )?;
        // 送る前の前面は 1 回だけ読み、無操作の判定、送る種類、移った先を覚えるかに使う
        let in_front = self
            .desktop
            .foreground_window()
            .map_err(backend_error)?
            .is_some_and(|fg| self.front_is(&fg, &w.info));
        if in_front {
            self.refuse_if_user_active(
                &describe,
                "最小化しない",
                Hint::MinimizeUserActive,
                surface,
                state.own_input_exemption(),
                true,
            )?;
        }
        // Microsoft Learn の ShowWindow: SW_MINIMIZE は「activates the next top-level window in the Z order」、
        // SW_SHOWMINNOACTIVE は「the window is not activated」。前面でない窓の最小化で前面を動かさない
        let cmd = if in_front {
            ShowCmd::Minimize
        } else {
            ShowCmd::MinimizeNoActivate
        };
        // この後の入力を人の入力とみなす起点 (D-230)。要求を置く前に読む (待つ間の入力も数える)
        let quiet_since_ms = self.clock.now_ms();
        if !self
            .desktop
            .show_window(w.info.hwnd, cmd)
            .map_err(backend_error)?
        {
            return Err(not_found(format!(
                "対象 ({describe}) に最小化の要求を置けなかった (窓が閉じられた)"
            )));
        }
        // 要求を置いた (この後の待ちで止まっても、最小化の要求は届いている。D-065)
        ctx.partial = true;
        // 前面が移るので、前の記録の「移った先」はもう当てはまらない (D-230)
        if in_front {
            state.own_minimize = None;
        }
        let mut waited = 0;
        let last = loop {
            let Some(now) = self
                .desktop
                .window_geometry(w.info.hwnd)
                .map_err(backend_error)?
            else {
                // 要求は置いてあるので、「最小化していない」で始まる MinimizeNotFound の文は使わない
                return Err(AppError::new(
                    ErrorKind::WindowNotFound,
                    format!("対象 ({describe}) は、最小化の要求を置いた後に窓が消えた"),
                )
                .with_hint(hint(Hint::MinimizeGoneAfterRequest, surface)));
            };
            if now.minimized || waited >= SHOW_SETTLE_MS {
                break now;
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            waited += STOP_POLL_MS;
            self.check_stop(state, ctx)?;
        };
        ctx.minimized
            .push(info(true, last.minimized, last.maximized));
        if in_front
            && last.minimized
            && let Some(front) = self.front_after_minimize(&w.info, waited, state, ctx)?
        {
            state.own_minimize = Some(OwnMinimize {
                hwnd: w.info.hwnd,
                pid: w.info.pid,
                front_hwnd: front.hwnd,
                front_pid: front.pid,
                quiet_since_ms,
            });
        }
        Ok(())
    }

    /// 前面だった `target` を最小化した後、前面が移った先を読む (D-230)。前面の移りは非同期なので、対象 (か対象が
    /// 開いたダイアログ) でない同じ窓 (hwnd と pid) が続けて 2 回読めるまで `STOP_POLL_MS` ごとに読み直す。待つのは
    /// `FRONT_MOVE_WAIT_MS` まで、かつ最小化に届くのを待った `waited` と合わせて `SHOW_SETTLE_MS` まで。決まらないか
    /// 前面が読めなければ None (minimize は成功のまま)。Err は停止だけ
    fn front_after_minimize(
        &mut self,
        target: &WindowInfo,
        waited: u64,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<Option<WindowInfo>, AppError> {
        let mut slept = 0;
        let mut prev: Option<WindowInfo> = None;
        loop {
            let Ok(fg) = self.desktop.foreground_window() else {
                return Ok(None);
            };
            // pid の読めない窓 (0) は対象かどうかも見分けられないので、移った先に数えない
            let fg = fg.filter(|f| f.pid != 0 && !self.front_is(f, target));
            if let (Some(p), Some(f)) = (&prev, &fg)
                && (p.hwnd, p.pid) == (f.hwnd, f.pid)
            {
                return Ok(fg);
            }
            if slept >= FRONT_MOVE_WAIT_MS || waited + slept >= SHOW_SETTLE_MS {
                return Ok(None);
            }
            prev = fg;
            self.clock.sleep_ms(STOP_POLL_MS);
            slept += STOP_POLL_MS;
            self.check_stop(state, ctx)?;
        }
    }

    /// 前面が今の `fg` にあるのは自分の minimize のためだけか (D-230)。記録の窓が `target` と同じ、`fg` が移った先と
    /// 同じ (どちらも hwnd と pid)、起点の後に入力が無い、のすべてなら真。無操作が読めなければ偽
    fn front_moved_by_own_minimize(
        &self,
        target: &WindowInfo,
        fg: Option<&WindowInfo>,
        state: &State,
    ) -> bool {
        let (Some(own), Some(fg)) = (state.own_minimize, fg) else {
            return false;
        };
        if (own.hwnd, own.pid) != (target.hwnd, target.pid)
            || (own.front_hwnd, own.front_pid) != (fg.hwnd, fg.pid)
        {
            return false;
        }
        // 無操作を先に読み、時計を後に読む (`note_human_input_before_batch` と同じ)
        let idle = self.desktop.idle_ms();
        !input_since(&idle, self.clock.now_ms(), own.quiet_since_ms)
    }

    /// 最小化された許可のウィンドウを、前面を変えずに戻す (`SW_SHOWNOACTIVATE`。D-182)。入力は送らない。minimize と
    /// 同じ順で探して判定する (名指しの候補は最小化の窓を先に選ぶ)。最小化でなければ何も送らず成功 (`changed: false`。
    /// 最大化は解かない)。前面が ai-cu を起動した側 (`host_pids`) か対象と同じプロセスの窓でなければ (前面が無いときも)
    /// 7 (`front_elsewhere`)。ただし、前面だったこの窓を自分が minimize して前面が移っただけ (その後に人の入力が無く、
    /// 前面も移った先のまま) なら断らない (`front_moved_by_own_minimize`。D-230)。
    /// 応答しない窓は 7 (`not_responding`)、無効な窓は 7 (`target_disabled`)、人が操作中なら
    /// 前面によらず 10。要求を置いた後は `SHOW_SETTLE_MS` まで `STOP_POLL_MS` ごとに読み直し、最小化でなくなれば抜ける。
    /// 届かなくても成功のまま `reached: false`
    fn restore(
        &mut self,
        i: usize,
        target: &NamedTarget<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let surface = ctx.surface;
        let not_found = |message: String| {
            AppError::new(ErrorKind::WindowNotFound, message)
                .with_hint(hint(Hint::RestoreNotFound, surface))
        };
        let (process, title, hwnd) = (target.process, target.title, target.hwnd);
        // 題名での名指しは撮影の許可が要る (検証の守りの重ね。探す前に断る。D-152)
        refuse_title_naming(self.policy, title.is_some())?;
        // 名指しの候補は minimize と同じ (D-139、D-180)。同じプロセスに見える窓と最小化の窓があれば最小化の窓を選ぶ
        let (policy, host_pids, self_hwnd) = (self.policy, ctx.host_pids, ctx.self_hwnd);
        let Some(w) = self
            .desktop
            .find_window(
                process,
                title,
                &|w| named_target_admitted(policy, w, host_pids, self_hwnd, hwnd),
                true,
            )
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "戻す対象が見つからない (process={process:?}, title={title:?}{})。{NAMED_WINDOW_SCOPE_NOTE}",
                hwnd_shown(hwnd)
            )));
        };
        // 戻してよい相手か。minimize と同じ判定 (設定、自分の端末、起動した側、管理者権限)
        self.check_window(&w.info, ctx, "戻す対象", Hint::RestoreDenied)?;
        // 撮影の許可が無ければ題名を外す (D-152)
        let describe = target_label(policy, &w.info);
        let Some(g) = self
            .desktop
            .window_geometry(w.info.hwnd)
            .map_err(backend_error)?
        else {
            return Err(not_found(format!(
                "対象 ({describe}) の状態を読む前に窓が消えた"
            )));
        };
        let info = |changed: bool, reached: bool, maximized: bool| ShowInfo {
            action_index: i,
            hwnd: w.info.hwnd,
            process: w.info.process.clone(),
            title: shown_title(policy, &w.info),
            changed,
            reached,
            maximized,
        };
        // 最小化でなければ何も送らない (べき等。最大化は解かない)
        if !g.minimized {
            ctx.restored.push(info(false, true, g.maximized));
            return Ok(());
        }
        // 人が別のアプリを使っている間は窓を出さない。前面が起動した側 (端末) か、対象と同じプロセスの窓のときだけ
        // 戻す (どちらも前面ロックの境界を越えない。D-050、D-182)。前面が無いときも断る。自分の minimize で前面が
        // 移っただけなら、人が選んだ前面ではないので戻す (D-230)
        let fg = self.desktop.foreground_window().map_err(backend_error)?;
        let front_ok = fg
            .as_ref()
            .is_some_and(|f| front_is_host(f, host_pids) || (f.pid != 0 && f.pid == w.info.pid));
        if !front_ok && !self.front_moved_by_own_minimize(&w.info, fg.as_ref(), state) {
            let is_host = fg.as_ref().is_some_and(|f| front_is_host(f, host_pids));
            let now = fg
                .as_ref()
                .map(|f| f.process.clone())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "(無し)".into());
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!(
                    "前面 ({now}) が ai-cu を起動した側でも対象と同じプロセスでもないので、対象 ({describe}) を戻さない (人が別のアプリを使っている間に窓を出さない)"
                ),
            )
            .with_reason(reason::FRONT_ELSEWHERE)
            .with_detail(serde_json::json!({
                "window": fg.as_ref().map(window_detail),
                "foreground_is_host": is_host,
            }))
            .with_hint(hint(Hint::RestoreFrontElsewhere, surface)));
        }
        // 応答しない窓へ置いた要求は列に残り、後から効いて送り直しと重なるので送らない (minimize と同じ)
        if g.hung {
            return Err(AppError::new(
                ErrorKind::ForegroundGuard,
                format!("対象 ({describe}) は応答していない。戻す要求を送っていない"),
            )
            .with_reason(reason::NOT_RESPONDING)
            .with_hint(hint(Hint::RestoreNotResponding, surface)));
        }
        // モーダルのダイアログを開いている窓は戻さない
        self.refuse_if_disabled(
            &w.info,
            &describe,
            "戻さない",
            Hint::RestoreDisabled,
            surface,
        )?;
        // 前面に無い窓を画面に出すので、無操作の判定は前面によらず常に掛ける (文は前面のことを言わない)
        self.refuse_if_user_active(
            &describe,
            "戻さない",
            Hint::RestoreUserActive,
            surface,
            state.own_input_exemption(),
            false,
        )?;
        if !self
            .desktop
            .show_window(w.info.hwnd, ShowCmd::ShowNoActivate)
            .map_err(backend_error)?
        {
            return Err(not_found(format!(
                "対象 ({describe}) に戻す要求を置けなかった (窓が閉じられた)"
            )));
        }
        // 要求を置いた (この後の待ちで止まっても、戻す要求は届いている。D-065)
        ctx.partial = true;
        // 戻した窓の記録は使い終わり (どの条件で通ったかによらない。D-230)
        if state
            .own_minimize
            .is_some_and(|own| (own.hwnd, own.pid) == (w.info.hwnd, w.info.pid))
        {
            state.own_minimize = None;
        }
        let mut waited = 0;
        let last = loop {
            let Some(now) = self
                .desktop
                .window_geometry(w.info.hwnd)
                .map_err(backend_error)?
            else {
                // 要求は置いてあるので、「戻していない」で始まる RestoreNotFound の文は使わない
                return Err(AppError::new(
                    ErrorKind::WindowNotFound,
                    format!("対象 ({describe}) は、戻す要求を置いた後に窓が消えた"),
                )
                .with_hint(hint(Hint::RestoreGoneAfterRequest, surface)));
            };
            if !now.minimized || waited >= SHOW_SETTLE_MS {
                break now;
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            waited += STOP_POLL_MS;
            self.check_stop(state, ctx)?;
        };
        ctx.restored
            .push(info(true, !last.minimized, last.maximized));
        Ok(())
    }

    /// 前面の窓 `fg` が対象 `target` か、対象に所有された窓 (対象が開いたダイアログ) か (D-062、D-167)。
    /// pid が 0 でなく対象と同じで、hwnd が同じか、所有者の根が対象。close / resize の無操作の判定、
    /// minimize の無操作の判定と送る種類 (SW_MINIMIZE か SW_SHOWMINNOACTIVE か) の選択と移った先の読み、
    /// wait_for の前面の段が共有する (focus の `reached` は副作用があるので寄せない)
    fn front_is(&self, fg: &WindowInfo, target: &WindowInfo) -> bool {
        fg.pid != 0
            && fg.pid == target.pid
            && (fg.hwnd == target.hwnd || self.desktop.owner_root(fg.hwnd) == target.hwnd)
    }

    /// 条件がそろうまで待つ (D-068)。読むだけで何も送らない。最初の判定は待たずに行い、満たされなければ
    /// `WAIT_FOR_POLL_MS` (残りが短ければ残り) だけ `sleep` (50 ms ごとに停止要因と期限) して確かめ直す。
    /// 経過が `timeout_ms` 以上なら 15 (期限の時点で最後に 1 回確かめる)。打ち直しの回 (D-248) は、経過、回数、期限を
    /// 始めの回から数える。窓の名指しは `windows` に出る窓 (TUI の
    /// 端末も除く) だけから探すので、許可の外と起動した側の窓は「無い」と数える (`present: true` なら時間切れまで
    /// 待って 15、`absent` なら満たされる。D-139)。名前だけの判定 (4) は検証 (validate) が先に掛ける。
    /// `foreground` の待ちは人のマウスを見ずに待ち (`sleep_unwatched`)、どの出口 (満たされた、15、判定の失敗、停止) でも
    /// 返る前にマウスの見張りの基準を外す。次の `check_user_mouse` (続く操作、失敗の撮影) が今のカーソルから見張りを
    /// 始め直す (監視なしで始めた枝。D-167)。ほかの待ちは人のマウスも見るが、待ちだけの実行では ai-cu の枠が
    /// 見えているときだけ止まる (`check_user_mouse`。D-233)。
    /// `trace` があれば、各回の判定の後に名前だけを 1 回読み (`trace_read`)、変わった回だけ件を足して、満たされたら
    /// `waited[].trace`、15 なら `error.detail.trace` に返す (他の失敗では返さない。D-169)。
    /// `observe` なら終わりの条件を持たず、`timeout_ms` まで記録を続けて成功で返す。途中や最後で窓が無くなっても
    /// 続け、窓を 1 度も読めなかったときだけ 15 (D-211)
    fn wait_for(
        &mut self,
        i: usize,
        spec: &WaitSpec<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let r = self.wait_for_loop(i, spec, state, ctx);
        if spec.foreground {
            state.watch_from(None);
        }
        r
    }

    fn wait_for_loop(
        &mut self,
        i: usize,
        spec: &WaitSpec<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let start = self.clock.now_ms();
        // 打ち直しの回 (D-248) では、長さも回数も前の回までの分から数える。期限も始めからの長さ
        let WaitBefore {
            elapsed_ms: waited_before,
            mut checks,
        } = ctx.before;
        let deadline_ms = waited_before.saturating_add(spec.timeout_ms);
        // trace の記録 (D-169)。上限は run の残り (前の wait_for が使った分を引いた残り) を超えない
        let mut trace = spec.trace.map(|_| {
            NameTrace::new(
                ctx.trace_chars_left,
                MAX_TRACE_ENTRIES.min(ctx.trace_entries_left),
            )
        });
        loop {
            let obs = self.observe_wait(spec, ctx)?;
            checks += 1;
            let now = self.clock.now_ms();
            let elapsed = waited_before + now.saturating_sub(start);
            // 条件の判定の後に、同じ窓を名前だけ 1 回読む (条件の読みとは別の読み。D-169)
            if let (Some(names), Some(t)) = (spec.trace, trace.as_mut()) {
                let mut e = self.trace_read(names, spec, &obs, ctx)?;
                e.elapsed_ms = elapsed;
                t.push(e);
            }
            // observe は終わりの条件を持たず、時間が来たときに窓を 1 度でも読めていれば満たす。1 度も読めなければ
            // 下の 15 に落ちる (実行ファイル名の書き間違いを「変化なしの成功」にしない。D-211)
            let met = if spec.observe {
                elapsed >= deadline_ms && trace.as_ref().is_some_and(|t| t.read_once)
            } else {
                obs.present != spec.absent
            };
            if met {
                let nameless = spec.observe && trace.as_ref().is_some_and(|t| !t.named_once);
                let (trace, trace_dropped) = finish_trace(trace.take(), ctx);
                // 要素だけの条件が「ある」で満たされた回だけ、合う要素を数える (D-195)。数える読みを打つのは、
                // 判定の読みが飛ばした要素を持たず、ほかにも合う要素があるとき (`more`) だけ。判定で
                // `check_ui_window` を通した同じ窓に、同じ問い合わせを上限だけ変えて 1 回掛ける。失敗しても
                // 待ちは成功のまま (`read_elements_or_vanished` を通さない)。`elapsed_ms` は判定の時点の値
                let (matches, matches_truncated) =
                    match (element_query(spec, WAIT_MATCHES_CAP), obs.window.as_ref()) {
                        (Some(q), Some(w)) if !spec.absent => {
                            let count = (obs.skipped == 0 && obs.more)
                                .then(|| self.desktop.ui_elements(w.info.hwnd, &q).ok())
                                .flatten();
                            matches_of(obs.skipped, obs.more, count.as_ref())
                        }
                        _ => (None, false),
                    };
                ctx.waited.push(WaitInfo {
                    action_index: i,
                    elapsed_ms: elapsed,
                    checks,
                    window: obs.window.as_ref().map(|w| ShotWindow::of(&w.info)),
                    rect: None,
                    changed_ratio: None,
                    // 要素は「ある」で満たされたときだけ (absent + text が「要素はあるが含まない」で満たされたときは入れない)
                    element: if obs.present {
                        obs.element.as_ref().map(element_json)
                    } else {
                        None
                    },
                    // 「最初から無い」は待つ意味が無かったか、条件がアプリに見えていない合図 (D-070)。
                    // timeout_ms 0 は「1 回だけ確かめる」と明示した使い方なので付けない。打ち直しの後の回の確認も
                    // 最初ではない (時間の上限を超えた回は回数が残らないので、checks だけでは分からない。D-248)。
                    // or_host が起動した側の前面で満たされたら、対象は前面でないことと次の手 (D-199。absent とは組めない)
                    note: if obs.front == Some(WaitFront::Host) {
                        Some(HOST_FRONT_NOTE)
                    } else if nameless {
                        Some(OBSERVE_NO_NAMES_NOTE)
                    } else {
                        (spec.absent && checks == 1 && waited_before == 0 && spec.timeout_ms > 0)
                            .then(|| absent_note(obs.unmet, obs.textless))
                    },
                    trace,
                    trace_dropped,
                    matches,
                    matches_truncated,
                    // 満たした側は or_host を付けた待ちだけに出す (付けない呼び出しの出力を変えない。D-199)
                    front: if spec.or_host { obs.front } else { None },
                });
                return Ok(());
            }
            if elapsed >= deadline_ms {
                let last = if obs.unmet == "foreground" {
                    // 窓はあって前面の段で満たされなかった (D-167)
                    if spec.absent {
                        "対象の窓がまだ前面".to_string()
                    } else if spec.or_host {
                        // 端末が前面でも起動した側に数えられないことがある (D-056) ので、「端末も」とは言い切らない (D-199)
                        "対象の窓も、ai-cu を起動した側と分かっている窓も前面でない".to_string()
                    } else {
                        "対象の窓が前面でない".to_string()
                    }
                } else {
                    let state_word = if spec.absent {
                        "まだある"
                    } else {
                        "無い"
                    };
                    format!("{} が{state_word}", obs.unmet)
                };
                let mut message = format!(
                    "条件 ({}) が {deadline_ms} ms のうちに満たされなかった (確かめた回数 {checks}。最後の判定で {last})",
                    spec.describe(),
                );
                // 窓の段で満たされなかったときだけ、名指しの範囲を足す (15 の hint は画面の待ちと共有なので変えない。D-139)
                if obs.unmet == "window" {
                    message.push_str(&format!("。{NAMED_WINDOW_SCOPE_NOTE}"));
                }
                // or_host の前面の段で切れたら、端末が満たさなかったわけを足す (D-199)
                if obs.unmet == "foreground" && spec.or_host {
                    message.push_str(if ctx.host_pids.is_empty() {
                        "。ai-cu を起動した側を特定できないので、端末が前面でも満たされない"
                    } else {
                        "。端末が前面なのに満たされないなら、その端末は起動した側に数えられていないので、or_host では待てない"
                    });
                }
                // 一致した要素が値を持たないだけなら、その数と名前の変化の待ち方を足す (unmet は text。D-154)
                if obs.textless > 0 {
                    message.push_str(&format!(
                        "。{}。名前の変化を待つなら text を外し、待つ字を要素の名前の条件に入れる (操作列と MCP は element.name、CLI は --name。名前は確かめるたびに部分一致で引き直す)",
                        textless_note(obs.textless)
                    ));
                }
                let mut detail = serde_json::json!({
                    "timeout_ms": deadline_ms,
                    "checks": checks,
                    "unmet": obs.unmet,
                    "window": obs.window.as_ref().map(|w| window_detail(&w.info)),
                });
                // 時間切れでも途中の記録を返す (D-169。題名と同じ名前は trace_read で外してある)
                let (trace, trace_dropped) = finish_trace(trace.take(), ctx);
                if let Some(t) = trace {
                    detail["trace"] = serde_json::to_value(t).unwrap_or_default();
                }
                if let Some(d) = trace_dropped {
                    detail["trace_dropped"] = serde_json::Value::from(d);
                }
                let err = AppError::new(ErrorKind::WaitTimeout, message).with_detail(detail);
                // 前面の段で切れたときだけ、待ち直しを許す専用の次の手 (窓の段は今までの既定の hint。D-167)
                return Err(if obs.unmet == "foreground" {
                    err.with_hint(hint(Hint::ForegroundWait, ctx.surface))
                } else {
                    err
                });
            }
            let ms = WAIT_FOR_POLL_MS.min(deadline_ms - elapsed);
            if spec.foreground {
                self.sleep_unwatched(ms, ctx)?;
            } else {
                self.sleep(ms, state, ctx)?;
            }
        }
    }

    /// `wait_for` の 1 回の判定 (D-068)。ウィンドウを毎回引き直す (待っている間に作り直されることがある)。
    /// 窓は `named_target_admitted` を通る窓 (`windows` に出る窓から TUI の端末を除いたもので、hwnd の指定があれば
    /// それに合う窓。D-180) だけから探す (D-139)。
    /// 無い、許可の外か起動した側の窓しか無い、または最小化なら「ウィンドウが無い」。あれば、読んでよい相手か
    /// (`check_ui_window`。述語を通った窓には当たらない守りの重ね)。
    /// 条件が要素なら 1 つ以上あるか、文字列なら最初に文字列を持つ要素の文字列が含むか (要素の文字列と条件の
    /// 文字列の両方を LF にそろえてから比べる)。文字列を持つ要素が無く、一致したが値を持たない要素があれば
    /// unmet は text (その数を `textless` に写す)、それも無ければ element (D-154)。
    /// `foreground` なら要素を読まず、前面の窓が対象か対象に所有された窓かで決める (unmet は foreground。D-167)。
    /// 要素の読み取りが失敗したら、ウィンドウを探し直して無ければその回は「無い」(閉じられた直後の競合)、
    /// まだあれば失敗 (多くは 8)
    fn observe_wait(
        &self,
        spec: &WaitSpec<'_>,
        ctx: &Ctx<'_>,
    ) -> Result<WaitObservation, AppError> {
        let no_window = || WaitObservation {
            present: false,
            unmet: "window",
            window: None,
            element: None,
            textless: 0,
            more: false,
            skipped: 0,
            front: None,
        };
        let Some(w) = self.find_wait_window(spec, ctx)? else {
            return Ok(no_window());
        };
        check_ui_window(self.policy, &w, ctx.host_pids, ctx.self_hwnd, &spec.shown())?;
        // 前面の段 (D-167)。要素は読まない。所有のダイアログが前面でも前面と数える (ダイアログ自身の許可は掛けず、
        // 結果に出すのは対象の窓だけ)
        if spec.foreground {
            // 対象を先に見る。対象でなく or_host なら、起動した側の窓が前面かを見る (D-199)。
            // 対象の窓が無い・最小化の回は上で「無い」に落ちるので、端末が前面でも満たさない
            let front = self
                .desktop
                .foreground_window()
                .map_err(backend_error)?
                .and_then(|fg| {
                    if self.front_is(&fg, &w.info) {
                        Some(WaitFront::Target)
                    } else if spec.or_host && front_is_host(&fg, ctx.host_pids) {
                        Some(WaitFront::Host)
                    } else {
                        None
                    }
                });
            return Ok(WaitObservation {
                present: front.is_some(),
                unmet: "foreground",
                window: Some(w),
                element: None,
                textless: 0,
                more: false,
                skipped: 0,
                front,
            });
        }
        // 要素だけの条件か (満たした回に合う要素を数えるか) は `element_query` の Some / None で決める (D-195)
        let only_element = element_query(spec, 1);
        let counts = only_element.is_some();
        let query = if let Some(q) = only_element {
            q
        } else if spec.text.is_some() {
            let (name, name_exact, control_type) = match spec.element {
                Some(f) => (
                    f.name.clone(),
                    f.name_exact.clone(),
                    f.control_type
                        .as_deref()
                        .and_then(parse_control_type)
                        .map(str::to_string),
                ),
                None => (None, None, None),
            };
            // 文字列の条件でも、名前の完全一致で絞った要素の文字列だけを見る (D-195)
            ElementQuery {
                name_exact,
                ..ElementQuery::for_text(name, control_type)
            }
        } else {
            return Ok(WaitObservation {
                present: true,
                unmet: "window",
                window: Some(w),
                element: None,
                textless: 0,
                more: false,
                skipped: 0,
                front: None,
            });
        };
        // 読む直前に閉じられた (absent でダイアログが消えるのを待つときの競合) なら、その回は「無い」
        let Some(found) = self.read_elements_or_vanished(spec, w.info.hwnd, &query, ctx)? else {
            return Ok(no_window());
        };
        let (present, unmet, element, textless) = match spec.text {
            // 条件の文字列も LF にそろえる (CRLF で書かれた text が決して一致せずに 15 になるのを防ぐ)
            Some(needle) => match first_text(&found.elements) {
                // 一致した要素はあるが値を持たないだけなら、要素が無いのではなく文字列の条件がそろわない (D-154)
                None if found.textless > 0 => (false, "text", None, found.textless),
                None => (false, "element", None, 0),
                Some((el, s)) => (
                    s.contains(&normalize_newlines(needle)),
                    "text",
                    Some(el.clone()),
                    0,
                ),
            },
            None => match found.elements.first() {
                Some(el) => (true, "element", Some(el.clone()), 0),
                None => (false, "element", None, 0),
            },
        };
        Ok(WaitObservation {
            present,
            unmet,
            window: Some(w),
            element,
            textless,
            more: counts && found.truncated,
            skipped: if counts { found.skipped } else { 0 },
            front: None,
        })
    }

    /// `wait_for` の対象の窓を探す (D-068、D-139)。`named_target_admitted` を通る窓 (hwnd の指定があればそれに
    /// 合う窓。D-180) だけから探し、最小化は無いと数える
    fn find_wait_window(
        &self,
        spec: &WaitSpec<'_>,
        ctx: &Ctx<'_>,
    ) -> Result<Option<TopWindow>, AppError> {
        let (policy, host_pids, self_hwnd) = (self.policy, ctx.host_pids, ctx.self_hwnd);
        Ok(self
            .desktop
            .find_window(
                spec.process,
                spec.title,
                &|w| named_target_admitted(policy, w, host_pids, self_hwnd, spec.hwnd),
                false,
            )
            .map_err(backend_error)?
            .filter(|w| !w.minimized))
    }

    /// `wait_for` の要素の読み (条件の読みと trace の読みが共有する。D-068、D-169)。読みが失敗したら窓を探し直し、
    /// 無ければ None (その回は窓なし。閉じられた直後の競合)、まだあれば失敗 (多くは 8)
    fn read_elements_or_vanished(
        &self,
        spec: &WaitSpec<'_>,
        hwnd: usize,
        query: &ElementQuery,
        ctx: &Ctx<'_>,
    ) -> Result<Option<Elements>, AppError> {
        match self.desktop.ui_elements(hwnd, query) {
            Ok(f) => Ok(Some(f)),
            Err(e) => {
                if self.find_wait_window(spec, ctx)?.is_none() {
                    Ok(None)
                } else {
                    Err(backend_error(e))
                }
            }
        }
    }

    /// `wait_for` の trace の 1 回の読み (D-169)。条件と同じ窓 (`obs.window`。`observe_wait` が見つけて
    /// `check_ui_window` を通した窓) だけを、名前のどれかの部分一致 (`name_any`) で名前だけ読む (`names_only`。窓の根は
    /// 結果に入らない)。窓が無い回と、読みの後に窓が消えた回は `window_missing`。重ねの守りとして、その回の窓の題名と
    /// 同じ名前の要素と、種類が `title_bar` の要素 (題名が読みの間に変わると新しい題名を名前に持つ) を外す
    /// (`error.detail` に題名を入れない作法)。名前は `tree` と同じ切り方。`elapsed_ms` は呼び手が入れる (0 で返す)
    fn trace_read(
        &self,
        names: &[String],
        spec: &WaitSpec<'_>,
        obs: &WaitObservation,
        ctx: &Ctx<'_>,
    ) -> Result<TraceEntry, AppError> {
        let missing = TraceEntry {
            elapsed_ms: 0,
            names: Vec::new(),
            window_missing: true,
            truncated: false,
        };
        let Some(w) = obs.window.as_ref() else {
            return Ok(missing);
        };
        let query = ElementQuery {
            name: None,
            name_exact: None,
            control_type: None,
            automation_id: None,
            focused: false,
            limit: TRACE_READ_LIMIT,
            with_text: false,
            name_any: names.to_vec(),
            names_only: true,
        };
        let Some(found) = self.read_elements_or_vanished(spec, w.info.hwnd, &query, ctx)? else {
            return Ok(missing);
        };
        let title = &w.info.title;
        Ok(TraceEntry {
            elapsed_ms: 0,
            names: found
                .elements
                .iter()
                .filter(|e| e.name != *title && e.control_type != "title_bar")
                .map(|e| short_name(&e.name))
                .collect(),
            window_missing: false,
            truncated: found.truncated,
        })
    }

    /// 前面化を頼んだ後の待ち。受け付けられたら、前面になるのを短く (`FOCUS_SETTLE_MS`) 待つ (その間も停止要因は
    /// 見る)。断られたら 1 回だけ確かめて終わり。前面になれば、その前面のウィンドウ。`before` は呼ぶ前の前面の hwnd
    fn settle(
        &mut self,
        w: &TopWindow,
        accepted: bool,
        before: Option<usize>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<Option<WindowInfo>, AppError> {
        let mut waited = 0;
        let mut before = before;
        loop {
            if let Some(fg) = self.reached(w, ctx, true, &mut before)? {
                return Ok(Some(fg));
            }
            if !accepted || waited >= FOCUS_SETTLE_MS {
                return Ok(None);
            }
            self.clock.sleep_ms(STOP_POLL_MS);
            waited += STOP_POLL_MS;
            self.check_stop(state, ctx)?;
        }
    }

    /// 対象が前面になったか (なっていれば、その前面のウィンドウ)。前面のウィンドウの hwnd と pid の両方が対象と
    /// 同じなら成功 (hwnd だけの一致は、閉じられて再利用されたハンドルを誤って成功にしうる)。別の hwnd なら、
    /// 対象に所有されたウィンドウ (モーダルダイアログなど。`GA_ROOTOWNER` が対象) のときだけ、続くキーがそこに
    /// 届くので、それをフォアグラウンドガードと同じ判定に通し、通れば成功、通らなければ 7 (`strict`。呼ぶ前の
    /// 判定では「まだ前面にしていない」ので、拒否は不成立として呼びに進む)。同じプロセスでも所有関係の無い
    /// 別のウィンドウ (Chrome の別のウィンドウなど) は成功にしない (断られて何も変わらなかった場合を含む)。
    /// `before` は呼ぶ前の前面の hwnd。呼ぶ前の判定 (`strict` でない) で読んだ値を書き、呼んだ後の判定では
    /// 前面がそれと違うときだけ partial を立てる (前面が実際に変わった。D-065)
    fn reached(
        &self,
        w: &TopWindow,
        ctx: &mut Ctx<'_>,
        strict: bool,
        before: &mut Option<usize>,
    ) -> Result<Option<WindowInfo>, AppError> {
        let fg = self.desktop.foreground_window().map_err(backend_error)?;
        if !strict {
            *before = fg.as_ref().map(|f| f.hwnd);
        }
        let Some(fg) = fg else {
            return Ok(None);
        };
        if fg.pid == 0 || fg.pid != w.info.pid {
            return Ok(None);
        }
        // 呼んだ後に前面が対象 (かそのダイアログ) に変わった: 前面化の副作用は起きている (この後の判定で 7 に
        // なっても)。拒否されたダイアログが呼ぶ前から前面だったなら、何も変わっていないので立てない
        let switched = strict && Some(fg.hwnd) != *before;
        if fg.hwnd == w.info.hwnd {
            if switched {
                ctx.partial = true;
            }
            return Ok(Some(fg));
        }
        if self.desktop.owner_root(fg.hwnd) != w.info.hwnd {
            return Ok(None);
        }
        if switched {
            ctx.partial = true;
        }
        match self.check_window(&fg, ctx, "前面", Hint::FocusDenied) {
            Ok(()) => Ok(Some(fg)),
            Err(e) if strict => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// 届く先 (または前面にする対象) が許可されたウィンドウか。`situation` は設定で拒否されたときの次の手。
    /// 断ったときは、判定に使ったウィンドウを `error.detail.window` に入れる (題名は入れない。D-065)
    fn check_window(
        &self,
        w: &WindowInfo,
        ctx: &Ctx<'_>,
        place: &str,
        situation: Hint,
    ) -> Result<(), AppError> {
        self.judge_window(w, ctx, place, situation)
            .map_err(|e| e.with_detail(serde_json::json!({ "window": window_detail(w) })))
    }

    /// 届く先の窓が操作列の `target` に合うか (D-226)。許可の判定 (`check_window`) の後に呼ぶ。target が無ければ通す。
    /// 合わなければ 7 (`target_mismatch`)。`detail` は `check_window` と同じ形に target を足す (題名は入れない。D-065)
    fn check_target(&self, w: &WindowInfo, ctx: &Ctx<'_>, place: &str) -> Result<(), AppError> {
        let Some(t) = ctx.target else {
            return Ok(());
        };
        if target_admits(self.desktop, t, w) {
            return Ok(());
        }
        Err(AppError::new(
            ErrorKind::ForegroundGuard,
            format!(
                "{place}のウィンドウ (process={:?}, class={:?}, pid={}) が target (process={:?}{}) と違うので送らない",
                w.process,
                w.class,
                w.pid,
                t.process,
                hwnd_shown(t.hwnd)
            ),
        )
        .with_reason(reason::TARGET_MISMATCH)
        .with_hint(hint(Hint::TargetMismatch, ctx.surface))
        .with_detail(serde_json::json!({ "window": window_detail(w), "target": t })))
    }

    /// 窓の判定 (自由関数の `judge_window`) に、この実行の `Ctx` から作った材料を渡す
    fn judge_window(
        &self,
        w: &WindowInfo,
        ctx: &Ctx<'_>,
        place: &str,
        situation: Hint,
    ) -> Result<(), AppError> {
        let guard = WindowGuard {
            self_hwnd: ctx.self_hwnd,
            host_pids: ctx.host_pids,
            self_elevated: ctx.self_elevated,
            surface: ctx.surface,
        };
        judge_window(self.policy, w, &guard, place, situation)
    }

    /// screenshot。`settle` があれば、撮る前に `wait_stable` と同じ判定 (`watch_screen`) で落ち着くのを待ち、
    /// 落ち着いたときか時間切れのときの最後のフレームに縮尺 (`rescale`) を掛けて保存する (撮り直さない。時間切れも成功。D-081)。
    /// 撮った 1 枚を返す (操作列の撮影は呼び手が `ctx.shots` に積む。on_error の 1 枚は積まない。D-158)
    fn capture(
        &mut self,
        i: usize,
        spec: &CaptureSpec<'_>,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<ShotInfo, AppError> {
        let (rect, window, img, settled, settle_ms) = match spec.settle {
            Some(s) => {
                let watch = ScreenSpec {
                    rect: spec.rect,
                    window: spec.window,
                    until: Until::Stable {
                        stable_ms: s.stable_ms,
                    },
                    threshold: s.threshold,
                    timeout_ms: s.timeout_ms,
                };
                let w = self.watch_screen(&watch, state, ctx)?;
                (w.rect, w.window, w.frame, Some(w.met), Some(w.elapsed_ms))
            }
            None => {
                let (rect, window, img, _grace) = self.grab(spec.rect, spec.window, state, ctx)?;
                (rect, window, img, None, None)
            }
        };
        let window = window.as_ref().map(ShotWindow::of);
        // 実際の縮尺は矩形が決まってから `effective_scale` で決める (縮小は D-072、拡大は D-170)。結果の scale もこの値
        let scale = crate::image::effective_scale(spec.scale, spec.max_edge, rect.w, rect.h);
        let img = crate::image::rescale(&img, scale);
        let saved = self
            .images
            .write_png(spec.path, &img)
            .map_err(|m| AppError::new(ErrorKind::OsError, format!("画像を保存できない: {m}")))?;
        Ok(ShotInfo {
            action_index: i,
            path: saved,
            x: rect.x,
            y: rect.y,
            width: img.width,
            height: img.height,
            scale,
            window,
            settled,
            settle_ms,
        })
    }

    /// 1 回の撮影 (D-081。screenshot と画面の待ちが共有する)。撮影と同じ判定を順に通す: 入力デスクトップ
    /// (撮影は前面のガードを通らないので、途中でロックやセーバーになった画面を成功として返さない。D-067) →
    /// `window` なら撮る直前に矩形を解く (D-053。`rect` (region) も一緒なら窓の中の撮る範囲。D-178。
    /// 撮影の矩形の規則もその中で通す。`window` が隠れていれば
    /// `OCCLUDED_GRACE_MS` まで 50 ms ごとに入力デスクトップの判定から解き直す。D-082)、region と全画面なら撮影の
    /// 矩形の規則 → deny の窓が見えていないか (D-077。window の経路も通す。隠れの確認の間引きが見ない所を拾う) →
    /// 撮る。返すのは撮った矩形、ウィンドウ、縮尺を掛ける前の画像と、使った隠れの猶予の長さ (ms。使わなければ 0)
    fn grab(
        &mut self,
        rect: Option<Rect>,
        window: Option<&WindowTarget>,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<(Rect, Option<WindowInfo>, Image, u64), AppError> {
        // 最初に隠れが見えた時刻 (猶予の起点。D-082)
        let mut occluded_since: Option<u64> = None;
        let (rect, window) = loop {
            self.check_input_desktop()?;
            let Some(t) = window else {
                let r = rect.unwrap_or(ctx.screen);
                self.policy
                    .check_capture_rect(&r)
                    .map_err(|d| d.into_error(ErrorKind::PolicyDenied))?;
                break (r, None);
            };
            // window と一緒の region は窓の中の撮る範囲 (捨てずに渡す。D-178)
            match resolve_capture_window_parts(
                self.desktop,
                self.policy,
                ctx.screen,
                t,
                rect,
                ctx.host_pids,
                ctx.self_hwnd,
                ctx.surface,
            )? {
                Resolved::Clear(r, w) => break (r, Some(w)),
                Resolved::Occluded { cover, point, rect } => {
                    let now = self.clock.now_ms();
                    let waited = now.saturating_sub(*occluded_since.get_or_insert(now));
                    if waited >= OCCLUDED_GRACE_MS {
                        // 重なりの一覧は猶予を使い切ったこの 1 回だけ読む (周回ごとには読まない。D-135)
                        return Err(occluded_error(
                            self.desktop,
                            t,
                            &cover,
                            point,
                            &rect,
                            ctx.surface,
                            Some(waited),
                        ));
                    }
                    self.sleep(STOP_POLL_MS.min(OCCLUDED_GRACE_MS - waited), state, ctx)?;
                }
            }
        };
        let grace = occluded_since.map_or(0, |since| self.clock.now_ms().saturating_sub(since));
        check_sensitive_capture(
            self.desktop,
            self.policy,
            &rect,
            ctx.host_pids,
            ctx.self_hwnd,
            ctx.surface,
        )?;
        let img = self.desktop.capture(rect).map_err(backend_error)?;
        Ok((rect, window, img, grace))
    }

    /// 画面が落ち着く (`Until::Stable`) か変わる (`Until::Change`) まで撮って比べる (D-081)。何も送らない。
    /// 最初の撮影は待たずに行い (`window` が隠れて見えたときは猶予だけ待つ。D-082)、以後は `WAIT_SCREEN_POLL_MS`
    /// (残りが短ければ残り) だけ `sleep` (50 ms ごとに
    /// 停止要因と期限) してから撮る。比べるのは縮めた画像 (`thumb`) どうしで、矩形が違えば (窓が動いた、大きさが
    /// 変わった) 差は 1.0。stable は直前のフレームと比べ、差が閾値を超えるたびに静けさの始まりをその時刻へ進め、
    /// 静けさが `stable_ms` 続けば満たす。change は最初のフレーム (基準) と比べ、差が閾値を超えれば満たす。
    /// 満たされたか、経過が `timeout_ms` 以上になったら、最後の矩形と差を返す (時間切れの扱いは呼ぶ側)。
    /// 撮るたびに `grab` の判定を通し、当たれば止める (隠れだけは `grab` が猶予の間解き直す。最初のフレームの
    /// 猶予は起点をずらし、`timeout_ms` を食わない。2 枚目以降の猶予は経過に入り、stable では静けさに数えない。D-082)
    fn watch_screen(
        &mut self,
        spec: &ScreenSpec<'_>,
        state: &mut State,
        ctx: &Ctx<'_>,
    ) -> Result<ScreenWatch, AppError> {
        let mut start = self.clock.now_ms();
        let mut checks = 0usize;
        // stable は直前、change は基準の (矩形, 縮めた画像)
        let mut reference: Option<(Rect, Image)> = None;
        let mut quiet_since = start;
        let mut last_diff = None;
        loop {
            let (rect, window, frame, grace) = self.grab(spec.rect, spec.window, state, ctx)?;
            checks += 1;
            let now = self.clock.now_ms();
            let small = crate::image::thumb(&frame);
            let mut met = false;
            match &reference {
                // 最初のフレーム: 静けさはここから数える。隠れの猶予の分だけ起点を後ろへずらす (D-082)
                None => {
                    start += grace;
                    quiet_since = now;
                }
                Some((prev_rect, prev)) => {
                    // 途中の隠れの猶予の間は見ていないので、静けさに数えない (D-082)
                    if grace > 0 && matches!(spec.until, Until::Stable { .. }) {
                        quiet_since = now;
                    }
                    let diff = if *prev_rect == rect {
                        crate::image::frame_diff(prev, &small)
                    } else {
                        1.0
                    };
                    last_diff = Some(diff);
                    match spec.until {
                        Until::Stable { stable_ms } => {
                            if !crate::image::is_quiet(diff, spec.threshold) {
                                quiet_since = now;
                            } else if now.saturating_sub(quiet_since) >= stable_ms {
                                met = true;
                            }
                        }
                        Until::Change => met = crate::image::is_changed(diff, spec.threshold),
                    }
                }
            }
            if matches!(spec.until, Until::Stable { .. }) || reference.is_none() {
                reference = Some((rect, small));
            }
            let elapsed = now.saturating_sub(start);
            if met || elapsed >= spec.timeout_ms {
                return Ok(ScreenWatch {
                    met,
                    checks,
                    elapsed_ms: elapsed,
                    rect,
                    window,
                    last_diff,
                    frame,
                });
            }
            self.sleep(
                WAIT_SCREEN_POLL_MS.min(spec.timeout_ms - elapsed),
                state,
                ctx,
            )?;
        }
    }

    /// `wait_stable` / `wait_change` (D-081)。満たされたら `waited` に積み、時間切れなら 15 (`unmet` は
    /// `"stable"` / `"change"`、`detail` に最後の矩形と差。窓は題名なし)。hint は画面の待ちの文
    fn wait_screen(
        &mut self,
        i: usize,
        spec: &ScreenSpec<'_>,
        state: &mut State,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), AppError> {
        let w = self.watch_screen(spec, state, ctx)?;
        let change = spec.until == Until::Change;
        if w.met {
            ctx.waited.push(WaitInfo {
                action_index: i,
                elapsed_ms: w.elapsed_ms,
                checks: w.checks,
                window: w.window.as_ref().map(ShotWindow::of),
                rect: Some(w.rect),
                changed_ratio: if change {
                    w.last_diff.map(round_ratio)
                } else {
                    None
                },
                element: None,
                note: None,
                trace: None,
                trace_dropped: None,
                matches: None,
                matches_truncated: false,
                front: None,
            });
            return Ok(());
        }
        let (unmet, what) = if change {
            ("change", "変わらなかった")
        } else {
            ("stable", "落ち着かなかった")
        };
        Err(AppError::new(
            ErrorKind::WaitTimeout,
            format!(
                "画面 (矩形 {}) が {} ms のうちに{what} (撮った回数 {}。最後の差 {})",
                w.rect,
                spec.timeout_ms,
                w.checks,
                w.last_diff
                    .map_or("なし".to_string(), |d| round_ratio(d).to_string())
            ),
        )
        .with_hint(hint(Hint::ScreenWait, ctx.surface))
        .with_detail(serde_json::json!({
            "timeout_ms": spec.timeout_ms,
            "checks": w.checks,
            "unmet": unmet,
            "window": w.window.as_ref().map(window_detail),
            "rect": w.rect,
            "last_changed_ratio": w.last_diff.map(round_ratio),
        })))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::config::{Config, Layer};
    use crate::estop::StopSource;
    use crate::hint::REGION_OUTSIDE_WINDOW_HINT;

    use crate::testing::{
        LockEvent, MemoryImages, MockClock, MockDesktop, MockIndicator, MockInputLock, MockSink,
        SendHook, WatchEvent, World, window,
    };

    const ENABLED: &str = "[general]\ninput_enabled = true\ncapture_enabled = true\n";

    /// focus の候補 (一覧のウィンドウ)
    fn top(hwnd: usize, process: &str, title: &str) -> TopWindow {
        let mut info = window(process, "TargetClass");
        info.hwnd = hwnd;
        info.title = title.into();
        TopWindow {
            info,
            rect: Some(Rect::new(100, 100, 800, 600)),
            minimized: false,
        }
    }

    /// 別のプロセスのウィンドウ (モックの `window` は pid が同じなので、別にする)
    fn other(process: &str, hwnd: usize, pid: u32) -> WindowInfo {
        let mut t = window(process, "Chrome_WidgetWin_1");
        t.hwnd = hwnd;
        t.pid = pid;
        t
    }

    fn terminal() -> WindowInfo {
        other("Zed.exe", 0x10, 1)
    }

    fn chrome() -> WindowInfo {
        other("chrome.exe", 0x11, 2)
    }

    fn policy(toml: &str) -> Policy {
        let cfg = Config::parse(&format!("version = 1\n{toml}")).unwrap();
        Policy::new(vec![Layer::from_config(&cfg, "t").unwrap()])
    }

    fn script(actions: &str) -> Script {
        Script::from_json(&format!("{{\"version\":1,\"actions\":[{actions}]}}")).unwrap()
    }

    fn exec(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        stops: &mut StopSet,
        s: &Script,
    ) -> (Result<RunReport, AppError>, MemoryImages) {
        exec_excluding(world, policy, stops, s, None)
    }

    fn exec_excluding(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        stops: &mut StopSet,
        s: &Script,
        self_window: Option<&WindowInfo>,
    ) -> (Result<RunReport, AppError>, MemoryImages) {
        exec_with(world, policy, stops, s, self_window, &[])
    }

    fn exec_with(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        stops: &mut StopSet,
        s: &Script,
        self_window: Option<&WindowInfo>,
        host_pids: &[u32],
    ) -> (Result<RunReport, AppError>, MemoryImages) {
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let r = Executor {
            policy,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops,
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute_with(s, self_window, host_pids);
        (r, images)
    }

    /// 呼ばれ方 (残す時間 0、予告あり)
    fn opts<'w>(
        self_window: Option<&'w WindowInfo>,
        host_pids: &'w [u32],
        surface: Surface,
    ) -> ExecOptions<'w> {
        ExecOptions {
            self_window,
            host_pids,
            surface,
            linger_ms: 0,
            skip_lead: false,
        }
    }

    /// `opts` で呼ぶ (枠と予告の間のテスト。D-093)。時計と枠はモック
    fn exec_opts(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        stops: &mut StopSet,
        s: &Script,
        opts: &ExecOptions<'_>,
    ) -> Result<RunReport, AppError> {
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        Executor {
            policy,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops,
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute_on(s, opts)
    }

    struct StopAfterPolls(u32);

    impl StopSource for StopAfterPolls {
        fn poll(&mut self) -> Option<StopReason> {
            if self.0 == 0 {
                return Some(StopReason::External {
                    message: "test".into(),
                });
            }
            self.0 -= 1;
            None
        }
    }

    fn downs_and_ups(world: &World) -> (usize, usize) {
        let ev = world.all_events();
        let downs = ev
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    InputEvent::Button { down: true, .. } | InputEvent::Key { down: true, .. }
                )
            })
            .count();
        let ups = ev
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    InputEvent::Button { down: false, .. } | InputEvent::Key { down: false, .. }
                )
            })
            .count();
        (downs, ups)
    }

    #[test]
    fn run_executes_all_actions_and_captures() {
        let world = World::new().shared();
        let s = script(
            r#"{"type":"click","x":10,"y":10},{"type":"key","keys":"ctrl+s"},{"type":"wait","ms":120},{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":4,"h":3}}"#,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.executed, 4);
        assert_eq!(report.screenshots[0].width, 4);
        assert_eq!(images.written.len(), 1);
        assert_eq!(world.borrow().sent.len(), 2);
        // click の直後の key の前に待つ (D-059)
        assert_eq!(
            world.borrow().now_ms,
            crate::plan::CLICK_SETTLE_MS + crate::plan::KEY_SETTLE_MS + 120
        );
    }

    #[test]
    fn run_policy_denied_sends_nothing() {
        let world = World::new().shared();
        let s = script(r#"{"type":"click","x":10,"y":10}"#);
        let (r, _) = exec(&world, &Policy::closed(), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::PolicyDenied);
        assert!(world.borrow().sent.is_empty());
    }

    #[test]
    fn estop_stop_source_halts_before_next_batch_and_releases_buttons() {
        let world = World::new().shared();
        // drag の途中で止める。押したボタンは離されていること
        let s = script(
            r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":10,"duration_ms":100}"#,
        );
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(6)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_eq!(e.action_index, Some(0));
        let w = world.borrow();
        assert_eq!(
            downs_and_ups(&w),
            (1, 1),
            "停止後にボタンを離す: {:?}",
            w.sent
        );
        assert!(matches!(
            w.sent.last().unwrap()[..],
            [InputEvent::Button { down: false, .. }]
        ));
    }

    #[test]
    fn estop_user_mouse_movement_stops_run() {
        let mut w = World::new();
        // 最初のバッチの後、利用者がカーソルを大きく動かした
        w.user_moves.push((0, Point::new(1500, 900)));
        let world = w.shared();
        let s = script(r#"{"type":"move","x":10,"y":10},{"type":"move","x":20,"y":20}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert!(e.message.contains("マウス"), "{}", e.message);
        assert_eq!(world.borrow().sent.len(), 1);
    }

    #[test]
    fn estop_small_cursor_jitter_does_not_stop() {
        let mut w = World::new();
        w.user_moves.push((0, Point::new(12, 13)));
        let world = w.shared();
        let s = script(r#"{"type":"move","x":10,"y":10},{"type":"move","x":20,"y":20}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert!(r.is_ok(), "{r:?}");
    }

    /// n 回目の poll で、利用者がカーソルを動かしたことにする
    struct UserMovesAtPoll {
        world: Rc<RefCell<World>>,
        at: u32,
        to: Point,
        polls: u32,
    }

    impl StopSource for UserMovesAtPoll {
        fn poll(&mut self) -> Option<StopReason> {
            self.polls += 1;
            if self.polls == self.at {
                self.world.borrow_mut().cursor = self.to;
            }
            None
        }
    }

    #[test]
    fn estop_user_moving_back_along_long_move_is_detected() {
        let world = World::new().shared();
        // 長い移動 (100,100)->(1000,100) の到着を観測した後、利用者が線分の上を始点側へ戻した
        let s = script(
            r#"{"type":"move","x":1000,"y":100},{"type":"wait","ms":100},{"type":"move","x":1000,"y":110}"#,
        );
        let mut stops = StopSet::new();
        stops.push(Box::new(UserMovesAtPoll {
            world: world.clone(),
            at: 3,
            to: Point::new(300, 100),
            polls: 0,
        }));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e:?}");
        assert_eq!(world.borrow().sent.len(), 1);
    }

    #[test]
    fn estop_user_mouse_mid_drag_returns_to_last_checked_point_before_release() {
        let mut w = World::new();
        // ボタンを押した直後 (2 回目の send の後) に利用者が別の場所へ動かした
        w.user_moves.push((1, Point::new(2000, 1500)));
        let world = w.shared();
        let s = script(
            r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40}"#,
        );
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::Stopped);
        let w = world.borrow();
        let n = w.sent.len();
        assert_eq!(
            w.sent[n - 2],
            vec![InputEvent::MoveTo { x: 10, y: 10 }],
            "{:?}",
            w.sent
        );
        assert!(matches!(
            w.sent[n - 1][..],
            [InputEvent::Button { down: false, .. }]
        ));
    }

    struct FailOnce {
        world: Rc<RefCell<World>>,
        fail_at: usize,
        calls: usize,
    }

    impl InputSink for FailOnce {
        fn send(&mut self, events: &[InputEvent]) -> Result<(), BackendError> {
            self.calls += 1;
            if self.calls == self.fail_at {
                return Err(BackendError::Os("partial".into()));
            }
            MockSink(self.world.clone()).send(events)
        }
    }

    #[test]
    fn estop_partial_sendinput_failure_still_releases_keys() {
        let world = World::new().shared();
        let p = policy(ENABLED);
        let mut sink = FailOnce {
            world: world.clone(),
            fail_at: 1,
            calls: 0,
        };
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let r = Executor {
            policy: &p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut StopSet::new(),
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute(&script(r#"{"type":"key","keys":"ctrl+a"}"#));
        assert_eq!(r.unwrap_err().kind, ErrorKind::OsError);
        let ev = world.borrow().all_events();
        assert!(
            ev.contains(&InputEvent::Key {
                vk: 0x11,
                down: false,
                extended: false
            }),
            "{ev:?}"
        );
        assert!(
            ev.iter().all(|e| e.is_release()),
            "後始末は離す方向だけ: {ev:?}"
        );
    }

    #[test]
    fn estop_failed_click_releases_at_its_own_point_not_the_previous_one() {
        let world = World::new().shared();
        let p = policy(ENABLED);
        // 1 回目 (A のクリック) は成功、2 回目 (B のクリック) が OS の失敗
        let mut sink = FailOnce {
            world: world.clone(),
            fail_at: 2,
            calls: 0,
        };
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let r = Executor {
            policy: &p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut StopSet::new(),
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute(&script(
            r#"{"type":"click","x":10,"y":10},{"type":"click","x":500,"y":400}"#,
        ));
        assert_eq!(r.unwrap_err().kind, ErrorKind::OsError);
        let w = world.borrow();
        let after_failure: Vec<InputEvent> = w.sent[1..].concat();
        assert!(
            !after_failure.contains(&InputEvent::MoveTo { x: 10, y: 10 }),
            "A へ戻らない: {:?}",
            w.sent
        );
        assert!(
            after_failure
                .iter()
                .any(|e| matches!(e, InputEvent::Button { down: false, .. }))
        );
    }

    struct Jump(Rc<RefCell<World>>);

    impl StopSource for Jump {
        fn poll(&mut self) -> Option<StopReason> {
            self.0.borrow_mut().now_ms += 400;
            None
        }
    }

    #[test]
    fn estop_deadline_stops_long_run() {
        let world = World::new().shared();
        let s = script(r#"{"type":"wait","ms":300},{"type":"click","x":1,"y":1}"#);
        // 検証は待ちの合計 300 ms + 余裕 1000 ms <= 2000 で通るが、実行中に時計を進めて期限を超えさせる
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        let mut stops = StopSet::new();
        stops.push(Box::new(Jump(world.clone())));
        let (r, _) = exec(&world, &p, &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
        assert!(world.borrow().sent.is_empty());
    }

    #[test]
    fn estop_sentinel_present_before_start_sends_nothing() {
        let f = crate::testing::unique_temp_dir("estop-run").join("STOP");
        std::fs::write(&f, b"").unwrap();
        let world = World::new().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(crate::estop::SentinelStop::new(vec![f])));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(r#"{"type":"click","x":1,"y":1}"#),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::Stopped);
        assert!(world.borrow().sent.is_empty());
    }

    #[test]
    fn foreground_guard_rejects_keys_when_foreground_not_allowed() {
        let mut w = World::new();
        w.foreground = Some(window("cmd.exe", "ConsoleWindowClass"));
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"target\"]\n"));
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::ForegroundGuard);
        assert!(
            world.borrow().sent.is_empty(),
            "前面が対象でなければキーを 1 つも送らない"
        );
    }

    /// 修飾キーつきのクリックの場: 座標の下は許可の窓 (target)、前面は許可の外の窓 (cmd) (D-137)
    fn modifier_click_world(foreground_allowed: bool) -> (Rc<RefCell<World>>, Policy) {
        let mut w = World::new();
        if !foreground_allowed {
            w.foreground = Some(other("cmd.exe", 0x20, 99));
        }
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"target\"]\n"));
        (w.shared(), p)
    }

    /// 前面が許可の外なら、修飾キーつきのクリックは何も送らずに 7。文に修飾キーの理由、detail は前面の窓 (D-137)
    #[test]
    fn modifier_click_refuses_when_foreground_is_not_allowed() {
        for json in [
            r#"{"type":"click","x":10,"y":10,"modifiers":["ctrl"]}"#,
            r#"{"type":"double_click","x":10,"y":10,"modifiers":["shift"]}"#,
        ] {
            let (world, p) = modifier_click_world(false);
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(json));
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
            assert!(e.message.contains("修飾キー"), "{}", e.message);
            assert_eq!(e.action_index, Some(0));
            let detail = e.detail.as_deref().expect("detail");
            assert_eq!(detail["window"]["process"], "cmd.exe", "{detail}");
            assert!(detail.get("point").is_none(), "{detail}");
            assert!(world.borrow().sent.is_empty(), "{:?}", world.borrow().sent);
        }
    }

    /// 同じ場で修飾なしのクリックは前面を見ずに通る (マウスは座標の下の窓に届く。D-033)
    #[test]
    fn plain_click_does_not_check_foreground() {
        let (world, p) = modifier_click_world(false);
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10}"#),
        );
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 前面も許可の窓なら、修飾キーつきのクリックは計画のイベント列をそのまま 1 つの束で送る (D-137)
    #[test]
    fn modifier_click_passes_with_allowed_foreground() {
        let json = r#"{"type":"click","x":10,"y":10,"modifiers":["shift","ctrl"]}"#;
        let (world, p) = modifier_click_world(true);
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(json));
        assert!(r.is_ok(), "{r:?}");
        let s = script(json);
        let planned: Vec<Vec<InputEvent>> = crate::plan::plan(&s.actions[0])
            .unwrap()
            .into_iter()
            .filter_map(|st| match st {
                Step::Batch { events, .. } => Some(events),
                _ => None,
            })
            .collect();
        assert_eq!(planned.len(), 1);
        assert!(crate::plan::has_key_events(&planned[0]));
        assert_eq!(world.borrow().sent, planned);
    }

    /// 修飾キーつきのクリックの束の送信が OS の誤りで失敗しても、後始末は修飾キーを離す。後始末は離す方向だけで、
    /// 押下 (抑えの 0xE8 も) を送らない (D-019、D-137)。順はボタン → キー (D-181 で後始末の順を変えた)
    #[test]
    fn modifier_click_releases_modifiers_after_send_failure() {
        let world = World::new().shared();
        let p = policy(ENABLED);
        let mut sink = FailOnce {
            world: world.clone(),
            fail_at: 1,
            calls: 0,
        };
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let r = Executor {
            policy: &p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut StopSet::new(),
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute(&script(
            r#"{"type":"click","x":30,"y":40,"modifiers":["alt","shift"]}"#,
        ));
        assert_eq!(r.unwrap_err().kind, ErrorKind::OsError);
        let w = world.borrow();
        let key_up = |vk: u16| InputEvent::Key {
            vk,
            down: false,
            extended: false,
        };
        assert_eq!(w.sent.len(), 3, "{:?}", w.sent);
        // (1) クリックの点への移動 (2) ボタンを離す
        assert_eq!(w.sent[0], vec![InputEvent::MoveTo { x: 30, y: 40 }]);
        assert!(
            matches!(w.sent[1][..], [InputEvent::Button { down: false, .. }]),
            "{:?}",
            w.sent[1]
        );
        // (3) キーを離す束 (離す方向だけ。抑えの 0xE8 の離しが入るのは許す)
        assert!(w.sent[2].iter().all(|e| e.is_release()), "{:?}", w.sent[2]);
        assert!(w.sent[2].contains(&key_up(0x12)), "{:?}", w.sent[2]);
        assert!(w.sent[2].contains(&key_up(0x10)), "{:?}", w.sent[2]);
        assert!(
            !w.all_events()
                .iter()
                .any(|e| matches!(e, InputEvent::Key { down: true, .. })),
            "後始末に押下は無い: {:?}",
            w.sent
        );
    }

    #[test]
    fn foreground_guard_checks_window_under_each_mouse_point() {
        let mut w = World::new();
        w.windows_at.push((
            Rect::new(500, 0, 100, 100),
            window("explorer.exe", "Shell_TrayWnd"),
        ));
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[deny]\nprocesses=[\"explorer\"]\n"));
        let s = script(r#"{"type":"click","x":10,"y":10},{"type":"click","x":550,"y":50}"#);
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.action_index, Some(1));
        assert_eq!(world.borrow().sent.len(), 1);
    }

    #[test]
    fn foreground_guard_rejects_elevated_or_unknown_targets() {
        for elevated in [Some(true), None] {
            let mut w = World::new();
            let mut win = window("taskmgr.exe", "TaskManagerWindow");
            win.elevated = elevated;
            w.foreground = Some(win);
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(r#"{"type":"type","text":"x"}"#),
            );
            assert_eq!(
                r.unwrap_err().kind,
                ErrorKind::ForegroundGuard,
                "{elevated:?}"
            );
            assert!(world.borrow().sent.is_empty());
        }
    }

    #[test]
    fn foreground_guard_rejects_when_no_foreground_window() {
        let mut w = World::new();
        w.foreground = None;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::ForegroundGuard);
    }

    #[test]
    fn foreground_guard_rejects_self_window_for_keys_and_mouse_without_sending() {
        // 自分の端末が前面 (キー) でも座標の下 (マウス) でも、組み込みで拒否して何も送らない (D-045)
        let mut w = World::new();
        let me = window("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS");
        w.foreground = Some(me.clone());
        w.default_window = Some(me.clone());
        let world = w.shared();
        let p = policy(ENABLED);
        for s in [
            r#"{"type":"key","keys":"a"}"#,
            r#"{"type":"click","x":10,"y":10}"#,
        ] {
            let (r, _) = exec_excluding(&world, &p, &mut StopSet::new(), &script(s), Some(&me));
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{s}");
            assert_eq!(e.hint.as_deref(), Some(SELF_WINDOW_HINT), "{s}");
            assert!(world.borrow().sent.is_empty(), "{s}");
        }
        // 除外が無ければ、許可リストが空なので従来どおり通る (CLI の動作は変わらない)
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        assert!(r.is_ok(), "{r:?}");
        // 別のウィンドウを除外しても、対象には届く
        let mut other = me.clone();
        other.hwnd = 0x2000;
        let (r, _) = exec_excluding(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10}"#),
            Some(&other),
        );
        assert!(r.is_ok(), "{r:?}");
    }

    /// ホストの除外 (D-055): ai-cu を起動した側のプロセスのウィンドウには、キーも、座標の下でも、focus でも、
    /// screenshot の window でも、設定にかかわらず触れない。同じ実行ファイル名でも pid が違えば届く。
    /// focus と screenshot の window の名指しでは、起動した側の窓は無いものとして 11 の not_found / 12 (D-139)
    #[test]
    fn foreground_guard_host_pid_rejects_keys_mouse_focus_and_capture_target_without_sending() {
        let mut w = World::new();
        let host = other("WindowsTerminal.exe", 0x30, 77);
        w.foreground = Some(host.clone());
        w.default_window = Some(host.clone());
        w.top = vec![TopWindow {
            info: host.clone(),
            rect: Some(Rect::new(0, 0, 800, 600)),
            minimized: false,
        }];
        let world = w.shared();
        let p = policy(ENABLED);
        // focus の名指しでは、起動した側の窓は候補に入らない (11 の not_found。D-139)
        let s = r#"{"type":"focus","process":"WindowsTerminal.exe"}"#;
        let (r, _) = exec_with(&world, &p, &mut StopSet::new(), &script(s), None, &[77]);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_eq!(e.reason, Some(reason::NOT_FOUND));
        assert!(
            e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
            "{}",
            e.message
        );
        assert!(world.borrow().focus_calls.is_empty());
        for (s, hint) in [
            (r#"{"type":"key","keys":"a"}"#, HOST_WINDOW_HINT),
            (r#"{"type":"click","x":10,"y":10}"#, HOST_WINDOW_HINT),
        ] {
            let (r, images) = exec_with(&world, &p, &mut StopSet::new(), &script(s), None, &[77]);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{s}");
            assert_eq!(e.hint.as_deref(), Some(hint), "{s}");
            assert!(e.message.contains("起動した側"), "{s}: {}", e.message);
            assert!(world.borrow().sent.is_empty(), "{s}");
            assert!(world.borrow().focus_calls.is_empty(), "{s}");
            assert!(images.written.is_empty(), "{s}");
        }
        // screenshot の window の名指しでは、起動した側の窓は無いものとして 12 (D-139)
        let s =
            r#"{"type":"screenshot","path":"a.png","window":{"process":"WindowsTerminal.exe"}}"#;
        let (r, images) = exec_with(&world, &p, &mut StopSet::new(), &script(s), None, &[77]);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(
            e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
            "{}",
            e.message
        );
        assert!(e.detail.is_none(), "{:?}", e.detail);
        assert!(world.borrow().sent.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
        assert!(images.written.is_empty());
        // 同じ実行ファイル名でも pid が違えば届く (除外は pid で見る)
        let (r, _) = exec_with(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
            None,
            &[78],
        );
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 自分の端末 (hwnd) とホスト (pid) の両方に当たるウィンドウでは、TUI 向けの次の手 (SELF_WINDOW_HINT) が勝つ
    #[test]
    fn foreground_guard_self_window_hint_wins_when_window_is_also_host_pid() {
        let mut w = World::new();
        let me = window("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS");
        w.foreground = Some(me.clone());
        let world = w.shared();
        let (r, _) = exec_with(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
            Some(&me),
            &[me.pid],
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.hint.as_deref(), Some(SELF_WINDOW_HINT));
        assert!(world.borrow().sent.is_empty());
    }

    /// focus (D-050): 端末が前面でも、隠れた許可ウィンドウを前面にしてからキーを送れる。focus 自体は何も送らない
    #[test]
    fn focus_brings_hidden_allowed_window_to_front_then_keys_reach_it() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "Notepad.exe", "a.txt - メモ帳")];
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        // focus 無しなら、前面が端末なのでキーは 7 で止まる
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::ForegroundGuard);
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"a"}"#),
        );
        let report = r.unwrap();
        assert_eq!(report.executed, 2);
        assert_eq!(
            report.focused,
            vec![FocusInfo {
                action_index: 0,
                hwnd: 0x20,
                process: "Notepad.exe".into(),
                title: Some("a.txt - メモ帳".into()),
                helper: false,
            }],
            "前面にしたウィンドウを結果に出す"
        );
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x20]);
        assert_eq!(w.foreground.as_ref().unwrap().hwnd, 0x20);
        assert_eq!(w.sent.len(), 1, "focus 自体は何も送らない: {:?}", w.sent);
    }

    /// 門と MCP の status が共有する述語 (D-049、D-073): min_idle_ms が 0 なら見ない。境界 (idle_ms == min_idle_ms) は操作中でない
    #[test]
    fn user_active_needs_positive_min_idle_and_short_idle() {
        assert!(!user_active(0, 0));
        assert!(!user_active(100, 0));
        assert!(user_active(100, 3000));
        assert!(!user_active(3000, 3000));
        assert!(!user_active(5000, 3000));
    }

    /// focus の無操作の確認 (実行器と `__focus-helper` の子が共有。D-138): min_idle_ms が 0 なら無操作を読まない
    #[test]
    fn focus_idle_check_skips_read_when_min_idle_is_zero() {
        let off = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 0\n"));
        let r = focus_idle_check(
            &off,
            &|| panic!("min_idle_ms = 0 なら無操作を読まない"),
            Surface::Cli,
        );
        assert!(r.is_ok(), "{r:?}");
    }

    /// 足りなければ 10 `user_active` (状況と次の手つき)、読み取りの失敗は `backend_error` の 8 (`os_error`)。足りれば通る
    #[test]
    fn focus_idle_check_reports_user_active_and_read_error() {
        let p = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 1000\n"));
        let e = focus_idle_check(&p, &|| Ok(10), Surface::Cli).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 10, "min_idle_ms": 1000}))
        );
        assert_eq!(e.hint.as_deref(), Some(FOCUS_USER_ACTIVE_HINT));
        let e = focus_idle_check(
            &p,
            &|| Err(BackendError::Os("読めない".into())),
            Surface::Cli,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e:?}");
        assert!(focus_idle_check(&p, &|| Ok(1000), Surface::Cli).is_ok());
    }

    /// 無操作の判定の核 (D-146): min_idle_ms が 0 なら読まない。操作中なら動詞を差し込んだ 10 の文と、読んだ値と下限を
    /// 返し、detail と hint は付けない (呼び手が付ける)。足りれば None、読み取りの失敗は 8
    #[test]
    fn idle_refusal_returns_bare_error_with_verb() {
        let off = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 0\n"));
        assert!(
            idle_refusal(&off, &|| panic!("読まない"), "読まない")
                .unwrap()
                .is_none()
        );
        let p = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 1000\n"));
        let (e, idle, min_idle) = idle_refusal(&p, &|| Ok(10), "読まない").unwrap().unwrap();
        assert_eq!((idle, min_idle), (10, 1000));
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert!(
            e.message.starts_with("人が操作中なので読まない ("),
            "{}",
            e.message
        );
        assert!(e.detail.is_none() && e.hint.is_none(), "{e:?}");
        assert!(
            idle_refusal(&p, &|| Ok(1000), "読まない")
                .unwrap()
                .is_none()
        );
        let e = idle_refusal(&p, &|| Err(BackendError::Os("x".into())), "読まない").unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError);
    }

    /// 人が操作中 (最後の入力から capture.min_idle_ms 未満) なら前面にせず 10 (D-049 の判定を focus にも掛ける)。
    /// 既に前面なら判定しない。min_idle_ms が 0 なら見ない
    #[test]
    fn focus_refuses_while_user_is_active_unless_already_foreground() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"a"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.idle_ms = 1000;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert_eq!(e.kind.exit_code(), 10);
        assert!(
            e.message.contains("1000 ms") && e.message.contains("3000 ms"),
            "{}",
            e.message
        );
        assert_eq!(e.hint.as_deref(), Some(FOCUS_USER_ACTIVE_HINT));
        // 状況 (D-065)
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 1000, "min_idle_ms": 3000}))
        );
        assert!(world.borrow().focus_calls.is_empty(), "呼ばない");
        assert!(world.borrow().sent.is_empty());
        // 閾値ちょうどは通る。0 なら見ない
        world.borrow_mut().idle_ms = 3000;
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert!(r.is_ok(), "{r:?}");
        world.borrow_mut().foreground = Some(terminal());
        world.borrow_mut().idle_ms = 0;
        let off = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 0\n"));
        let (r, _) = exec(&world, &off, &mut StopSet::new(), &s);
        assert!(r.is_ok(), "{r:?}");
        // 既に前面なら、操作中でも何もせずに通る
        world.borrow_mut().idle_ms = 0;
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(
            world.borrow().focus_calls.len(),
            2,
            "最初の成功と min_idle_ms = 0 の 2 回だけ"
        );
    }

    /// 前面になるのを待つ間も停止要因を見る (マウス、目印、期限)。待ちの上限は FOCUS_SETTLE_MS
    #[test]
    fn focus_wait_is_bounded_and_honors_stop_sources() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let mut w = World::new();
        w.foreground = Some(chrome());
        w.top = vec![top(0x20, "notepad.exe", "a")];
        w.focus_no_effect = true;
        let world = w.shared();
        // 1 回目の poll (操作の前) は通し、待ちの中の 2 回目で止める
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x20]);
        assert_eq!(w.now_ms, STOP_POLL_MS, "最初の 50 ms の待ちの直後に止まる");
    }

    #[test]
    fn focus_does_nothing_when_target_is_already_foreground() {
        let mut w = World::new();
        let np = top(0x20, "notepad.exe", "x");
        w.foreground = Some(np.info.clone());
        w.top = vec![np];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad"}"#),
        );
        assert_eq!(r.unwrap().executed, 1);
        assert!(
            world.borrow().focus_calls.is_empty(),
            "既に前面なら呼ばない"
        );
    }

    /// 見つからない / 最小化 / Windows が断った、のどれも終了コード 11 で、何も送らず、繰り返さない
    #[test]
    fn focus_fails_with_11_and_sends_nothing_when_missing_minimized_or_refused() {
        let p = policy(ENABLED);
        let s = script(
            r#"{"type":"focus","process":"notepad.exe","title":"a.txt"},{"type":"key","keys":"a"}"#,
        );
        // 見つからない (題名が違う)
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "b.txt")];
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert_eq!(e.kind.exit_code(), 11);
        assert_eq!(e.action_index, Some(0));
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        assert!(world.borrow().focus_calls.is_empty());
        assert!(world.borrow().sent.is_empty());
        // 最小化: 復元せず、SetForegroundWindow も呼ばない
        let mut w = World::new();
        w.foreground = Some(terminal());
        let mut np = top(0x20, "notepad.exe", "a.txt");
        np.minimized = true;
        np.rect = None;
        w.top = vec![np];
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert!(e.message.contains("最小化"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(FOCUS_MINIMIZED_HINT));
        assert!(world.borrow().focus_calls.is_empty());
        assert!(world.borrow().sent.is_empty());
        // Windows が断る (前面が別のアプリ): 1 回だけ呼び、前面は変わらない
        let mut w = World::new();
        w.foreground = Some(chrome());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.focus_accepts = false;
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert!(e.message.contains("chrome.exe"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(FOCUS_REFUSED_HINT));
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x20], "繰り返さない");
        assert_eq!(w.foreground.as_ref().unwrap().process, "chrome.exe");
        assert!(w.sent.is_empty());
        drop(w);
        // 呼んだ直後に対象が閉じられた: 「閉じられた」と分かる文で 11
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.focus_closes = true;
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert!(e.message.contains("閉じられた"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        assert!(world.borrow().sent.is_empty());
    }

    /// 対象のアプリがモーダルダイアログを出していると、前面になるのは対象に所有された別の hwnd。それが許可された
    /// ウィンドウなら成功 (続くキーはそこに届く)、許可されていなければ 7 で何も送らない。所有関係の無い同じ
    /// プロセスのウィンドウや、pid の違う同じ hwnd の値 (再利用) は成功にしない
    #[test]
    fn focus_accepts_allowed_dialog_of_target_process_as_foreground() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        let mut dialog = window("notepad.exe", "#32770");
        dialog.hwnd = 0x21;
        dialog.title = "名前を付けて保存".into();
        w.focus_redirect = Some(dialog);
        w.owners = vec![(0x21, 0x20)];
        let world = w.shared();
        let s = script(r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"esc"}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.executed, 2);
        assert_eq!(
            report.focused[0].hwnd, 0x21,
            "前面になったのはダイアログ: {:?}",
            report.focused
        );
        assert_eq!(world.borrow().foreground.as_ref().unwrap().hwnd, 0x21);
        assert_eq!(world.borrow().sent.len(), 1);
        // ダイアログのクラスが拒否されていれば 7 (何も送らない)
        world.borrow_mut().foreground = Some(terminal());
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"#32770\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        // 呼んだ後に前面が変わっているので、頭に実行済みの一文 (partial) が付き、元の hint で終わる (D-065)
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with("actions[0] も途中まで行った (partial=true)。"),
            "{h}"
        );
        assert!(h.ends_with(FOCUS_DENIED_HINT), "{h}");
        assert_eq!(world.borrow().sent.len(), 1, "2 回目は何も送らない");
        // 拒否されたダイアログが既に前面でも、呼ぶ前の判定では 7 にせず、呼んでから 7 にする
        let dialog = world.borrow().focus_redirect.clone().unwrap();
        world.borrow_mut().foreground = Some(dialog);
        world.borrow_mut().focus_calls.clear();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(world.borrow().focus_calls, vec![0x20], "呼んでから判定する");
        // 前面は呼ぶ前と同じダイアログのまま (変わっていない) なので partial ではなく、hint も元のまま (D-065)
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(e.hint.as_deref(), Some(FOCUS_DENIED_HINT));
        // 許可されていれば、既に前面のダイアログで成功 (呼ばない)
        world.borrow_mut().focus_calls.clear();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().focused[0].hwnd, 0x21);
        assert!(world.borrow().focus_calls.is_empty());
        // 別のプロセスが同じ hwnd の値を持っても (ハンドルの再利用)、pid が違えば成功にしない
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        let mut reused = chrome();
        reused.hwnd = 0x20;
        w.focus_redirect = Some(reused);
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::FocusFailed);
        assert!(world.borrow().sent.is_empty());
        // 同じプロセスでも、対象に所有されていないウィンドウが前面になっただけなら成功にしない
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.focus_redirect = Some(top(0x22, "notepad.exe", "b.txt").info);
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::FocusFailed);
        assert!(world.borrow().sent.is_empty());
    }

    /// 複数ウィンドウのアプリ: 同じプロセスの別のウィンドウが既に前面でも、title で指した対象を前面にしようとする。
    /// 断られれば 11 (前面のままの別ウィンドウを成功とみなさない)、受け付けられれば対象が前面になる
    #[test]
    fn focus_targets_titled_window_even_when_sibling_of_same_process_is_foreground() {
        let s = script(r#"{"type":"focus","process":"chrome.exe","title":"B"}"#);
        let mut w = World::new();
        let a = top(0x30, "chrome.exe", "A - Google Chrome");
        let b = top(0x31, "chrome.exe", "B - Google Chrome");
        w.foreground = Some(a.info.clone());
        w.top = vec![a, b];
        w.focus_accepts = false;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_eq!(e.hint.as_deref(), Some(FOCUS_REFUSED_HINT));
        assert_eq!(world.borrow().focus_calls, vec![0x31]);
        world.borrow_mut().focus_accepts = true;
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().executed, 1);
        assert_eq!(world.borrow().foreground.as_ref().unwrap().hwnd, 0x31);
    }

    /// 受け付けたと返っても前面にならなければ、短く待ってから 11 (呼ぶのは 1 回)
    #[test]
    fn focus_waits_briefly_then_fails_when_os_accepts_but_window_stays_behind() {
        let mut w = World::new();
        w.foreground = Some(chrome());
        w.top = vec![top(0x20, "notepad.exe", "a")];
        w.focus_no_effect = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert!(e.message.contains("SetForegroundWindow=1"), "{}", e.message);
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x20]);
        assert!(w.now_ms >= FOCUS_SETTLE_MS, "{}", w.now_ms);
        assert!(
            w.now_ms <= FOCUS_SETTLE_MS + STOP_POLL_MS,
            "上限を超えて待たない: {}",
            w.now_ms
        );
    }

    /// 前面にしてよい相手かは、呼ぶ前に見る。名前の拒否は検証で 4。deny のクラスと自分の端末の窓は名指しの候補に
    /// 入らず、無いときと同じ 11 の `not_found` (D-139。以前は 7)。管理者権限は見つけた窓の判定で 7
    #[test]
    fn focus_rejects_denied_self_and_elevated_targets_before_calling() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a")];
        let world = w.shared();
        // deny.processes は検証で止まる (4)
        let p = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::PolicyDenied);
        // deny.classes の窓は探す候補に入らない (11 の not_found)
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_eq!(e.reason, Some(reason::NOT_FOUND));
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        // 自分の端末 (D-045) も候補に入らない
        let me = world.borrow().top[0].info.clone();
        let (r, _) = exec_excluding(&world, &policy(ENABLED), &mut StopSet::new(), &s, Some(&me));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_eq!(e.reason, Some(reason::NOT_FOUND));
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        // 管理者権限
        world.borrow_mut().top[0].info.elevated = Some(true);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.hint.as_deref(), Some(ELEVATED_HINT));
        assert!(
            world.borrow().focus_calls.is_empty(),
            "どの拒否でも SetForegroundWindow は呼ばない"
        );
    }

    /// close (D-062): 端末が前面のままでも、題名で選んだ許可ウィンドウに WM_CLOSE を置く。前面は変えず、
    /// 入力も送らない。結果の closed に、閉じようとしたウィンドウと消えたかが入る (無ければ出力に出ない)
    #[test]
    fn close_posts_to_titled_window_without_focus_or_input_while_terminal_is_front() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![
            top(0x20, "Notepad.exe", "a.txt - メモ帳"),
            top(0x21, "Notepad.exe", "b.txt - メモ帳"),
        ];
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"close","process":"notepad.exe","title":"B.TXT"}"#),
        );
        let report = r.unwrap();
        assert_eq!(
            report.closed,
            vec![CloseInfo {
                action_index: 0,
                hwnd: 0x21,
                process: "Notepad.exe".into(),
                title: Some("b.txt - メモ帳".into()),
                gone: true,
                hidden: false,
                exited: Some(true),
                exit_code: Some(0),
                responding: None,
                note: None,
            }]
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["closed"][0]["gone"], true);
        // hidden は false でも省かずに出す (D-096)
        assert_eq!(
            json["closed"][0].get("hidden"),
            Some(&serde_json::json!(false))
        );
        let w = world.borrow();
        assert_eq!(
            w.close_calls,
            vec![0x21],
            "題名で選ぶ (前面から見て最初の 0x20 ではない)"
        );
        assert!(w.focus_calls.is_empty(), "前面にしない");
        assert!(w.sent.is_empty(), "入力を送らない: {:?}", w.sent);
        assert_eq!(
            w.foreground.as_ref().unwrap().hwnd,
            0x10,
            "前面は端末のまま"
        );
        drop(w);
        // close の無い操作列の出力には closed を出さない (今までの出力を変えない)
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"wait","ms":1}"#),
        );
        assert!(
            serde_json::to_value(r.unwrap())
                .unwrap()
                .get("closed")
                .is_none()
        );
    }

    /// close: 見つからない・許可されていない (deny のクラス)・自分の端末・起動した側なら 12 (後の 3 つは名指しの
    /// 候補に入らない。D-139。以前は 7)、無効と管理者権限なら 7。どれも WM_CLOSE を置かない
    #[test]
    fn close_refuses_missing_denied_self_host_and_elevated_targets_without_posting() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"close","process":"notepad.exe","title":"b.txt"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.kind.exit_code(), 12);
        assert_eq!(e.hint.as_deref(), Some(CLOSE_NOT_FOUND_HINT));
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CLOSE_NOT_FOUND_HINT));
        let me = world.borrow().top[0].info.clone();
        let (r, _) = exec_excluding(&world, &policy(ENABLED), &mut StopSet::new(), &s, Some(&me));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CLOSE_NOT_FOUND_HINT));
        let (r, _) = exec_with(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            None,
            &[me.pid],
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CLOSE_NOT_FOUND_HINT));
        // ダイアログを開いていて無効なウィンドウは、閉じるボタンも押せないので閉じない
        world.borrow_mut().disabled = vec![0x20];
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.reason, Some(reason::TARGET_DISABLED));
        assert_eq!(e.hint.as_deref(), Some(CLOSE_DISABLED_HINT));
        world.borrow_mut().disabled.clear();
        world.borrow_mut().top[0].info.elevated = Some(true);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().hint.as_deref(), Some(ELEVATED_HINT));
        assert!(
            world.borrow().close_calls.is_empty(),
            "どの拒否でも置かない"
        );
    }

    /// close: 対象 (または対象に所有されたダイアログ) が前面で人が操作中なら 10。前面でなければ操作中でも閉じる
    #[test]
    fn close_refuses_front_target_while_user_is_active_but_closes_background_one() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.foreground = Some(w.top[0].info.clone());
        w.idle_ms = 1000;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert_eq!(e.hint.as_deref(), Some(CLOSE_USER_ACTIVE_HINT));
        // 状況 (D-065)
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 1000, "min_idle_ms": 3000}))
        );
        // 対象に所有されたダイアログが前面でも同じ
        let mut dialog = world.borrow().top[0].info.clone();
        dialog.hwnd = 0x30;
        world.borrow_mut().owners = vec![(0x30, 0x20)];
        world.borrow_mut().foreground = Some(dialog);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::UserActive);
        assert!(world.borrow().close_calls.is_empty());
        // 前面が端末なら、人が打った直後でも閉じる (この操作の目的)
        world.borrow_mut().foreground = Some(terminal());
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let closed = &r.unwrap().closed[0];
        assert!(closed.gone);
        assert!(!closed.hidden, "破棄なら hidden: false");
    }

    /// D-172 の場: 対象 (notepad.exe の a.txt) が前面で、SendInput も最後の入力に数える (`input_resets_idle`)。
    /// 既定の `capture.min_idle_ms` は 3000
    fn own_input_world() -> World {
        let mut w = World::new();
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.foreground = Some(w.top[0].info.clone());
        w.input_resets_idle = true;
        w
    }

    /// n 回目 (0 始まり) の send の後、模擬の時計で `after_ms` 経った時刻に人が入力する (D-172)
    fn human_input_after_send(world: &Rc<RefCell<World>>, n: usize, after_ms: u64) {
        let weak = Rc::downgrade(world);
        let hook = SendHook(Rc::new(move || {
            if let Some(w) = weak.upgrade() {
                let mut w = w.borrow_mut();
                let t = w.now_ms + after_ms;
                w.inputs_at_ms.push(t);
            }
        }));
        world.borrow_mut().hooks_after_sends.push((n, hook));
    }

    /// D-172: 送り終えた後の経過 (since) が、無操作 + 刻みの余裕 (32 ms) 以内なら自分の入力が最後。飽和する
    #[test]
    fn own_input_is_last_allows_tick_slack() {
        assert!(own_input_is_last(0, 32));
        assert!(!own_input_is_last(0, 33));
        assert!(own_input_is_last(500, 500));
        assert!(!own_input_is_last(100, 500));
        assert!(own_input_is_last(u64::MAX, u64::MAX));
    }

    /// D-172: 同じ操作列の type の直後の close は、送り終えた後に人の入力が無ければ 10 で断らずに閉じる
    #[test]
    fn close_right_after_own_input_in_same_run_closes() {
        let world = own_input_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        let report = r.unwrap();
        assert_eq!(report.closed.len(), 1);
        assert!(report.closed[0].gone);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "1 文字ずつの束: {:?}", w.sent);
        assert_eq!(w.close_calls, vec![0x20], "WM_CLOSE を置いた");
    }

    /// D-172: 自分の入力の後に間 (wait) があっても、人の入力が無ければ閉じる (since が正)
    #[test]
    fn close_after_own_input_and_quiet_wait_closes() {
        let world = own_input_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{{"type":"type","text":"ab"}},{{"type":"wait","ms":500}},{CLOSE_A}"#
            )),
        );
        assert_eq!(r.unwrap().closed.len(), 1);
        assert_eq!(world.borrow().close_calls, vec![0x20]);
    }

    /// D-172: 自分の入力の後の wait の間に人が触れたら、今までどおり 10 (detail も今と同じ形)。WM_CLOSE は置かない
    #[test]
    fn close_after_own_input_then_human_input_is_10() {
        let world = own_input_world().shared();
        // 最後の束 (send 1) を送り終えて 200 ms 後に人の入力
        human_input_after_send(&world, 1, 200);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{{"type":"type","text":"ab"}},{{"type":"wait","ms":500}},{CLOSE_A}"#
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(2));
        // 途中の失敗なので hint の頭に進み具合が付く
        assert!(
            e.hint.as_deref().unwrap().ends_with(CLOSE_USER_ACTIVE_HINT),
            "{:?}",
            e.hint
        );
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 300, "min_idle_ms": 3000}))
        );
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-172 (本人の決定): 最初の入力の前 capture.min_idle_ms の内に人の入力があった実行は、自分の入力の後でも免除しない
    #[test]
    fn close_after_human_input_before_run_is_10() {
        let mut w = own_input_world();
        w.now_ms = 10_000;
        w.last_input_at_ms = Some(9_000);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(1));
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "入力は送る");
        assert!(w.close_calls.is_empty());
    }

    /// D-172: 束と束の間 (1 つ目の key の後の wait) の人の入力は、後に続く自分の束に上書きされても見落とさない。
    /// 2 つ目の key は送り、close は 10
    #[test]
    fn close_after_human_input_between_own_batches_is_10() {
        let world = own_input_world().shared();
        human_input_after_send(&world, 0, 200);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{{"type":"key","keys":"a"}},{{"type":"wait","ms":500}},{{"type":"key","keys":"a"}},{CLOSE_A}"#
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(3));
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "2 つ目の key も送る");
        assert!(w.close_calls.is_empty());
    }

    /// D-172: 束の前の無操作の読みが失敗したら、入力は止めずに送り、close の免除はしない (安全側)
    #[test]
    fn own_batch_idle_read_failure_disables_exemption() {
        let world = own_input_world().shared();
        for (n, err) in [(0, Some(BackendError::Os("x".into()))), (1, None)] {
            let weak = Rc::downgrade(&world);
            let hook = SendHook(Rc::new(move || {
                if let Some(w) = weak.upgrade() {
                    w.borrow_mut().idle_ms_err = err.clone();
                }
            }));
            world.borrow_mut().hooks_after_sends.push((n, hook));
        }
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{{"type":"key","keys":"a"}},{{"type":"key","keys":"a"}},{CLOSE_A}"#
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(2));
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "読みの失敗で入力を止めない");
        assert!(w.close_calls.is_empty());
    }

    // --- 実行をまたいだ自分の入力の持ち越し (D-186) ---

    /// D-186: 持ち越し `carry` を渡して実行する。時計と装置は `world` を共有するので、2 回以上の実行で同じ基準の
    /// 時刻を持ち越せる (MCP のセッションの時計の代わり)。方針は `policy` (枠なし)
    fn exec_carry(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        actions: &str,
        carry: Option<&mut OwnInputCarry>,
    ) -> Result<RunReport, AppError> {
        exec_carry_stops(world, policy, actions, carry, &mut StopSet::new())
    }

    /// D-186: `exec_carry` に停止の仕組み `stops` を渡す形
    fn exec_carry_stops(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        actions: &str,
        carry: Option<&mut OwnInputCarry>,
        stops: &mut StopSet,
    ) -> Result<RunReport, AppError> {
        exec_carry_hosts(world, policy, actions, carry, stops, &[])
    }

    /// D-230: `exec_carry_stops` に起動した側の pid `host_pids` を渡す形
    fn exec_carry_hosts(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        actions: &str,
        carry: Option<&mut OwnInputCarry>,
        stops: &mut StopSet,
        host_pids: &[u32],
    ) -> Result<RunReport, AppError> {
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        Executor {
            policy,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops,
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry,
        }
        .execute_with(&script(actions), None, host_pids)
    }

    const TYPE_AB: &str = r#"{"type":"type","text":"ab"}"#;

    /// D-186: 持ち越しのある実行で前面の対象へ `type` し、持ち越しを返す (人の入力は見ていない)
    fn carry_after_type(world: &Rc<RefCell<World>>) -> OwnInputCarry {
        let mut carry = OwnInputCarry::default();
        exec_carry(world, &policy(ENABLED), TYPE_AB, Some(&mut carry)).unwrap();
        assert!(carry.end_ms.is_some(), "{carry:?}");
        assert!(!carry.human_input_seen, "{carry:?}");
        carry
    }

    /// D-186: 自分の入力の後に人の入力があったか。since が None なら user_active と同じ。自分の入力が最後、
    /// min_idle の外、min_idle が 0 なら偽
    #[test]
    fn human_input_after_own_cases() {
        assert!(human_input_after_own(100, 3000, None));
        assert!(!human_input_after_own(5000, 3000, None));
        assert!(!human_input_after_own(500, 3000, Some(500)));
        assert!(human_input_after_own(100, 3000, Some(500)));
        assert!(!human_input_after_own(5000, 3000, Some(10_000)));
        assert!(!human_input_after_own(0, 0, Some(1000)));
    }

    /// D-186: 前の実行の type の後、人の入力が無ければ、次の実行の close だけの操作列は 10 で断らずに閉じる。
    /// 入力を送らない close の実行は持ち越しを変えない
    #[test]
    fn carried_own_input_lets_close_in_next_run() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        let after_first = carry;
        world.borrow_mut().now_ms += 500;
        let report = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap();
        assert!(report.closed[0].gone);
        assert_eq!(world.borrow().close_calls, vec![0x20]);
        assert_eq!(carry, after_first);
    }

    /// D-186: 前の実行の後、次の close の前 (min_idle の内) に人の入力があれば、今までどおり 10 (detail も同じ形)
    #[test]
    fn carried_own_input_then_human_input_refuses_close() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        {
            let mut w = world.borrow_mut();
            w.now_ms += 500;
            let t = w.now_ms;
            w.inputs_at_ms.push(t);
            w.now_ms += 200;
        }
        let e = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 200, "min_idle_ms": 3000}))
        );
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-186: 最初の束の前 min_idle の内に人の入力を見た実行の持ち越しは取り込まない。次の close は 10
    #[test]
    fn carry_not_imported_after_human_input_seen() {
        let mut w = own_input_world();
        w.now_ms = 10_000;
        w.last_input_at_ms = Some(9_000);
        let world = w.shared();
        let mut carry = OwnInputCarry::default();
        exec_carry(&world, &policy(ENABLED), TYPE_AB, Some(&mut carry)).unwrap();
        assert!(carry.end_ms.is_some(), "{carry:?}");
        assert!(carry.human_input_seen, "{carry:?}");
        world.borrow_mut().now_ms += 500;
        let e = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-186: 束を 1 つ送った後に人がカーソルを動かして止められた (6) 実行は、人の入力を見たとして書き戻す。
    /// 次の close (前の束から min_idle の内) は 10
    #[test]
    fn carry_marked_after_stopped_run() {
        let world = own_input_world().shared();
        // 最初の束 (send 0) を送り終えた後に人がカーソルを遠くへ動かす
        world
            .borrow_mut()
            .user_moves
            .push((0, Point::new(3000, 2000)));
        let mut carry = OwnInputCarry::default();
        let e = exec_carry(&world, &policy(ENABLED), TYPE_AB, Some(&mut carry)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(
            world.borrow().sent.len(),
            1,
            "束を 1 つ送ってから止められた"
        );
        assert!(carry.end_ms.is_some(), "{carry:?}");
        assert!(carry.human_input_seen, "{carry:?}");
        world.borrow_mut().now_ms += 500;
        let e = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-186: 束を送る前に停止の仕組み (人のマウスではない) で止められた実行も、人の入力を見たとして書き戻す。
    /// 時刻は前の実行の値のまま。次の close は 10
    #[test]
    fn carry_marked_after_stopped_run_without_sending() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        let after_first = carry;
        let sent_before = world.borrow().sent.len();
        world.borrow_mut().now_ms += 500;
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(0)));
        let e = exec_carry_stops(
            &world,
            &policy(ENABLED),
            TYPE_AB,
            Some(&mut carry),
            &mut stops,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(
            world.borrow().sent.len(),
            sent_before,
            "束を送る前に止められた"
        );
        assert_eq!(carry.end_ms, after_first.end_ms);
        assert!(carry.human_input_seen, "{carry:?}");
        let e = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-186: 入力を送らない実行 (wait だけ) を挟んでも、持ち越しは消えず変わらない。その後の close は閉じる
    #[test]
    fn run_without_input_keeps_carry() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        let after_first = carry;
        exec_carry(
            &world,
            &policy(ENABLED),
            r#"{"type":"wait","ms":300}"#,
            Some(&mut carry),
        )
        .unwrap();
        assert_eq!(carry, after_first);
        let report = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap();
        assert!(report.closed[0].gone);
        assert_eq!(world.borrow().close_calls, vec![0x20]);
    }

    /// D-186: 次の実行の最初の束の前の読みは、取り込んだ時刻の後の人の入力を見る。[type, close] の close は 10、
    /// 書き戻した持ち越しは人の入力を見た
    #[test]
    fn carried_end_used_for_first_batch_check() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        {
            let mut w = world.borrow_mut();
            w.now_ms += 500;
            let t = w.now_ms;
            w.inputs_at_ms.push(t);
        }
        let e = exec_carry(
            &world,
            &policy(ENABLED),
            &format!("{TYPE_AB},{CLOSE_A}"),
            Some(&mut carry),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(world.borrow().close_calls.is_empty());
        assert!(carry.human_input_seen, "{carry:?}");
    }

    /// D-186: 前の実行の後、人の入力なしで次の実行の [type, close] は閉じ、書き戻した持ち越しは人の入力を見ていない
    #[test]
    fn carried_own_input_lets_type_then_close_in_next_run() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        world.borrow_mut().now_ms += 500;
        let report = exec_carry(
            &world,
            &policy(ENABLED),
            &format!("{TYPE_AB},{CLOSE_A}"),
            Some(&mut carry),
        )
        .unwrap();
        assert!(report.closed[0].gone);
        assert_eq!(world.borrow().close_calls, vec![0x20]);
        assert!(!carry.human_input_seen, "{carry:?}");
        assert_eq!(carry.end_ms, world.borrow().sent_at_ms.last().copied());
    }

    /// D-186 (D-172 から狭めない): 前の実行の後の、min_idle より古い人の入力は、次の実行の [type, close] の免除を外さない
    #[test]
    fn old_human_input_after_carry_keeps_same_run_exemption() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        {
            let mut w = world.borrow_mut();
            w.now_ms += 30_000;
            let t = w.now_ms;
            w.inputs_at_ms.push(t);
            w.now_ms += 30_000;
        }
        let report = exec_carry(
            &world,
            &policy(ENABLED),
            &format!("{TYPE_AB},{CLOSE_A}"),
            Some(&mut carry),
        )
        .unwrap();
        assert!(report.closed[0].gone);
        assert_eq!(world.borrow().close_calls, vec![0x20]);
        assert!(!carry.human_input_seen, "{carry:?}");
    }

    /// D-186: 書き戻しは送ったかの真偽で決める。前の実行と同じミリ秒に送った束 (最初の束の前の無操作の読みが失敗して
    /// 人の入力を見た) でも書き戻す
    #[test]
    fn carry_written_back_by_sent_flag_not_time() {
        let world = own_input_world().shared();
        let mut carry = OwnInputCarry::default();
        exec_carry(
            &world,
            &policy(ENABLED),
            r#"{"type":"type","text":"a"}"#,
            Some(&mut carry),
        )
        .unwrap();
        let after_first = carry;
        assert!(!after_first.human_input_seen);
        // 次の実行の最初の束の前の読みを失敗させる。時計は進めない (同じミリ秒に送る)
        world.borrow_mut().idle_ms_err = Some(BackendError::Os("x".into()));
        exec_carry(
            &world,
            &policy(ENABLED),
            r#"{"type":"type","text":"a"}"#,
            Some(&mut carry),
        )
        .unwrap();
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "読みの失敗で入力を止めない");
        assert_eq!(w.sent_at_ms[0], w.sent_at_ms[1], "同じミリ秒に送った");
        assert_eq!(carry.end_ms, after_first.end_ms);
        assert!(carry.human_input_seen, "{carry:?}");
    }

    /// D-186 (D-174): 取り込んだ時刻にも、close の前の CLOSE_AFTER_OWN_INPUT_MS の間が効く
    #[test]
    fn close_waits_after_carried_own_input() {
        let world = own_input_world().shared();
        let mut carry = carry_after_type(&world);
        let report = exec_carry(&world, &policy(ENABLED), CLOSE_A, Some(&mut carry)).unwrap();
        assert!(report.closed[0].gone);
        let w = world.borrow();
        assert_eq!(w.close_calls, vec![0x20]);
        let gap = close_gap_after_last_send(&w);
        assert!(gap >= CLOSE_AFTER_OWN_INPUT_MS, "{gap}");
    }

    /// D-186: 持ち越しの無い実行器 (CLI と TUI) は今どおり。前の実行の type の後の close は 10
    #[test]
    fn no_carry_still_refuses_close_after_previous_run() {
        let world = own_input_world().shared();
        exec_carry(&world, &policy(ENABLED), TYPE_AB, None).unwrap();
        world.borrow_mut().now_ms += 500;
        let e = exec_carry(&world, &policy(ENABLED), CLOSE_A, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-172: resize も同じ。type の直後は大きさを変え、自分の入力の後の人の入力を挟むと 10 で要求を置かない
    #[test]
    fn resize_right_after_own_input_in_same_run_resizes() {
        let mut w = resize_world(Some(96));
        w.foreground = Some(w.top[0].info.clone());
        w.input_resets_idle = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"resize","process":"notepad.exe","title":"a.txt","width":800,"height":600}"#,
            ),
        );
        r.unwrap();
        assert_eq!(world.borrow().resize_calls.len(), 1);
    }

    /// D-172: resize で、自分の入力の後の wait の間に人が触れたら 10 (今と同じ hint と detail)。要求を置かない
    #[test]
    fn resize_after_own_input_then_human_input_is_10() {
        let mut w = resize_world(Some(96));
        w.foreground = Some(w.top[0].info.clone());
        w.input_resets_idle = true;
        let world = w.shared();
        human_input_after_send(&world, 1, 200);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"wait","ms":500},{"type":"resize","process":"notepad.exe","title":"a.txt","width":800,"height":600}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(2));
        // 途中の失敗なので hint の頭に進み具合が付く
        assert!(
            e.hint
                .as_deref()
                .unwrap()
                .ends_with(resize_hint(Hint::ResizeUserActive).unwrap()),
            "{:?}",
            e.hint
        );
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 300, "min_idle_ms": 3000}))
        );
        assert!(world.borrow().resize_calls.is_empty());
    }

    // --- close が同じ実行の自分の入力を追い越さない (D-174) ---

    /// `sends` 個の束を送り終え、最後の束から模擬の時計で `after_ms` 経った後の確認で止める
    /// (close の置く前の間の途中を撃つ。D-174)
    struct StopAfterLastSend {
        world: Rc<RefCell<World>>,
        sends: usize,
        after_ms: u64,
    }

    impl StopSource for StopAfterLastSend {
        fn poll(&mut self) -> Option<StopReason> {
            let w = self.world.borrow();
            let reached = w.sent_at_ms.len() >= self.sends
                && w.sent_at_ms
                    .last()
                    .is_some_and(|last| w.now_ms >= last + self.after_ms);
            reached.then(|| StopReason::External {
                message: "test".into(),
            })
        }
    }

    /// `sends` 個の束を送り終え、最後の束から模擬の時計で `after_ms` 経った後の確認で、利用者がカーソルを
    /// `to` へ動かしたことにする (close の置く前の間の途中を撃つ。D-174)
    struct UserMovesAfterLastSend {
        world: Rc<RefCell<World>>,
        sends: usize,
        after_ms: u64,
        to: Point,
    }

    impl StopSource for UserMovesAfterLastSend {
        fn poll(&mut self) -> Option<StopReason> {
            let mut w = self.world.borrow_mut();
            let reached = w.sent_at_ms.len() >= self.sends
                && w.sent_at_ms
                    .last()
                    .is_some_and(|last| w.now_ms >= last + self.after_ms);
            if reached {
                w.cursor = self.to;
            }
            None
        }
    }

    /// 最後に送った束の時刻から、最初に WM_CLOSE を置こうとした時刻までの間 (模擬の時計)
    fn close_gap_after_last_send(w: &World) -> u64 {
        w.close_at_ms[0] - *w.sent_at_ms.last().expect("送った束がある")
    }

    /// D-174: 同じ実行の type の直後の close は、送り終えてから CLOSE_AFTER_OWN_INPUT_MS 経つまで待ってから置く
    #[test]
    fn close_waits_after_own_input_before_posting() {
        let world = own_input_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        assert!(r.unwrap().closed[0].gone);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2);
        assert_eq!(w.close_calls, vec![0x20]);
        let gap = close_gap_after_last_send(&w);
        assert!(gap >= CLOSE_AFTER_OWN_INPUT_MS, "{gap}");
    }

    /// D-174: 送り終えてから既に CLOSE_AFTER_OWN_INPUT_MS 以上経っていれば (間に wait 500)、余計に待たない
    #[test]
    fn close_after_long_wait_does_not_wait_more() {
        let world = own_input_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{{"type":"type","text":"ab"}},{{"type":"wait","ms":500}},{CLOSE_A}"#
            )),
        );
        r.unwrap();
        let gap = close_gap_after_last_send(&world.borrow());
        assert!((500..500 + STOP_POLL_MS).contains(&gap), "{gap}");
    }

    /// D-174: 入力の無い実行の close (close だけ) は待たない
    #[test]
    fn close_without_own_input_does_not_wait() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        let world = w.shared();
        let start = world.borrow().now_ms;
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLOSE_A),
        );
        r.unwrap();
        let w = world.borrow();
        assert!(w.sent.is_empty());
        let at = w.close_at_ms[0] - start;
        assert!(at < STOP_POLL_MS, "{at}");
    }

    /// D-174: 置く前の間に人がキーを打ったら、間の後の操作中の判定で 10。WM_CLOSE は置かない
    #[test]
    fn close_settle_then_human_input_is_10() {
        let world = own_input_world().shared();
        // 最後の束 (send 1) を送り終えて 100 ms 後 (置く前の間の途中) に人の入力
        human_input_after_send(&world, 1, 100);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(world.borrow().close_calls.is_empty());
    }

    /// D-174: 置く前の間も停止を見る。止まれば WM_CLOSE を置かない (type は全部送った)
    #[test]
    fn close_settle_stop_does_not_post() {
        let world = own_input_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterLastSend {
            world: world.clone(),
            sends: 2,
            after_ms: 50,
        }));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(1), "close の置く前の間で止まった");
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "type は全部送った");
        assert!(w.close_calls.is_empty());
        assert!(w.close_at_ms.is_empty());
    }

    /// D-174: 置く前の間の人のマウスの移動は、wait と同じく 6 (stopped)。WM_CLOSE は置かない
    #[test]
    fn close_settle_human_mouse_is_stopped() {
        let world = own_input_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(UserMovesAfterLastSend {
            world: world.clone(),
            sends: 2,
            after_ms: 50,
            to: Point::new(900, 900),
        }));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(1));
        let w = world.borrow();
        assert!(w.close_calls.is_empty());
        let last = *w.sent_at_ms.last().unwrap();
        assert!(
            w.now_ms >= last + STOP_POLL_MS,
            "止まったのは間の途中: {}",
            w.now_ms
        );
    }

    /// D-174 (代償): 置く前の間に対象が閉じられたら (自分の Esc や Enter で閉じた場合など)、WM_CLOSE を
    /// 置けずに 12。置こうとしたのは間の後
    #[test]
    fn close_target_gone_during_settle_is_12() {
        let world = own_input_world().shared();
        let weak = Rc::downgrade(&world);
        let hook = SendHook(Rc::new(move || {
            if let Some(w) = weak.upgrade() {
                let mut w = w.borrow_mut();
                w.close_post_fails_from_ms = Some(w.now_ms + 100);
            }
        }));
        world.borrow_mut().hooks_after_sends.push((1, hook));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(
            e.message.contains("WM_CLOSE を置けなかった"),
            "{}",
            e.message
        );
        assert_eq!(progress(&e)["partial"], false);
        let w = world.borrow();
        assert_eq!(w.close_calls.len(), 1);
        let gap = close_gap_after_last_send(&w);
        assert!(gap >= CLOSE_AFTER_OWN_INPUT_MS, "{gap}");
    }

    /// D-174: 待つ条件は免除 (`own_input_exemption`) ではなく生の送り終えた時刻。人の入力を見た実行でも待つ
    /// (前面は対象の外なので 10 にはならない)
    #[test]
    fn close_waits_even_after_human_input_seen() {
        let mut w = own_input_world();
        w.top.push(top(0x40, "notepad.exe", "b.txt"));
        w.foreground = Some(w.top[1].info.clone());
        // 最初の入力の前 capture.min_idle_ms の内に人の入力 (human_input_seen が立つ)
        w.now_ms = 10_000;
        w.last_input_at_ms = Some(9_000);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"type","text":"ab"}},{CLOSE_A}"#)),
        );
        assert!(r.unwrap().closed[0].gone);
        let w = world.borrow();
        assert_eq!(w.close_calls, vec![0x20]);
        let gap = close_gap_after_last_send(&w);
        assert!(gap >= CLOSE_AFTER_OWN_INPUT_MS, "{gap}");
    }

    /// close: 置けても消えなければ (保存の確認など) 上限まで待って成功のまま gone: false。置けなければ 12
    #[test]
    fn close_reports_not_gone_after_bounded_wait_and_fails_when_post_fails() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.close_kept = true;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert!(!report.closed[0].gone);
        assert!(!report.closed[0].hidden, "残れば hidden: false");
        assert_eq!(
            serde_json::to_value(&report).unwrap()["closed"][0].get("hidden"),
            Some(&serde_json::json!(false))
        );
        let waited = world.borrow().now_ms;
        assert!(
            (CLOSE_SETTLE_MS..CLOSE_SETTLE_MS + 200).contains(&waited),
            "{waited}"
        );
        world.borrow_mut().close_fails = true;
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.hint.as_deref(), Some(CLOSE_NOT_FOUND_HINT));
    }

    /// close: 消えるのを待つ間も停止要因を見る。残る相手でも、隠れただけの相手 (D-096) でも同じ
    #[test]
    fn close_wait_honors_stop_sources() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        for hides in [false, true] {
            let mut w = World::new();
            w.foreground = Some(terminal());
            w.top = vec![top(0x20, "notepad.exe", "a.txt")];
            w.close_kept = !hides;
            w.close_hides = hides;
            let world = w.shared();
            let mut stops = StopSet::new();
            stops.push(Box::new(StopAfterPolls(3)));
            let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &s);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::Stopped, "hides={hides}");
            assert_eq!(
                world.borrow().close_calls,
                vec![0x20],
                "置いた後の待ちで止まった (hides={hides})"
            );
            // 閉じる依頼は届いているので partial (D-065)
            assert_eq!(progress(&e)["partial"], true);
        }
    }

    /// close (D-096): 窓が壊れず同じ pid のまま隠れただけ (トレイに入るアプリ) なら、上限まで待ってから
    /// gone: true, hidden: true
    #[test]
    fn close_reports_hidden_when_window_is_only_hidden() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.close_hides = true;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert!(report.closed[0].gone);
        assert!(report.closed[0].hidden);
        assert_eq!(
            serde_json::to_value(&report).unwrap()["closed"][0]["hidden"],
            true
        );
        let waited = world.borrow().now_ms;
        assert!(
            (CLOSE_SETTLE_MS..CLOSE_SETTLE_MS + 200).contains(&waited),
            "隠れた瞬間では決めず上限まで待つ: {waited}"
        );
    }

    /// close (D-096): 隠れた後に壊れる相手 (壊す途中で一瞬隠れる窓) は、壊れた時に抜けて hidden: false
    #[test]
    fn close_hidden_then_destroyed_reports_not_hidden() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.close_hides = true;
        w.hidden_then_destroyed_after_ms = Some(200);
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert!(report.closed[0].gone);
        assert!(!report.closed[0].hidden);
        let waited = world.borrow().now_ms;
        assert!(
            (200..CLOSE_SETTLE_MS).contains(&waited),
            "壊れたら上限を待たずに抜ける: {waited}"
        );
    }

    /// close (D-096): 隠れた後にまた見えた相手は、最後の状態 (見える) で gone: false, hidden: false
    #[test]
    fn close_hidden_then_visible_reports_not_gone() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.close_hides = true;
        w.hidden_then_visible_after_ms = Some(200);
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert!(!report.closed[0].gone);
        assert!(!report.closed[0].hidden);
    }

    /// close (D-232): 対象がダイアログ (`#32770`) で、WM_CLOSE を置いても残ったら、`note` に理由と次の手を出す
    #[test]
    fn close_dialog_left_open_reports_note() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.top[0].info.class = "#32770".into();
        w.close_kept = true;
        let (r, _) = exec(&w.shared(), &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert!(!report.closed[0].gone);
        assert_eq!(report.closed[0].note, Some(CLOSE_DIALOG_NOTE));
        let json = serde_json::to_value(&report).unwrap();
        let note = json["closed"][0]["note"].as_str().unwrap();
        for word in ["find", "focus", "click", "人間に聞く"] {
            assert!(note.contains(word), "{word}: {note}");
        }
    }

    /// close (D-232): 普通の窓が残った、ダイアログが閉じた、ダイアログが隠れただけ、のどれでも `note` はキーごと出ない
    #[test]
    fn close_note_absent_unless_dialog_stays() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        for (class, kept, hides) in [
            ("Notepad", true, false),
            ("#32770", false, false),
            ("#32770", false, true),
        ] {
            let mut w = World::new();
            w.foreground = Some(terminal());
            w.top = vec![top(0x20, "notepad.exe", "a.txt")];
            w.top[0].info.class = class.into();
            w.close_kept = kept;
            w.close_hides = hides;
            let (r, _) = exec(&w.shared(), &policy(ENABLED), &mut StopSet::new(), &s);
            let report = r.unwrap();
            let case = format!("class={class} kept={kept} hides={hides}");
            assert_eq!(report.closed[0].gone, !kept, "{case}");
            assert_eq!(report.closed[0].hidden, hides, "{case}");
            assert_eq!(report.closed[0].note, None, "{case}");
            let json = serde_json::to_value(&report).unwrap();
            assert_eq!(json["closed"][0].get("note"), None, "{case}");
        }
    }

    /// close (D-232): 隠れた後にまた見えたダイアログは、最後の状態 (見える) で決めるので `note` が出る
    #[test]
    fn close_dialog_hidden_then_visible_reports_note() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.top[0].info.class = "#32770".into();
        w.close_hides = true;
        w.hidden_then_visible_after_ms = Some(200);
        let (r, _) = exec(&w.shared(), &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert!(!report.closed[0].gone);
        assert_eq!(report.closed[0].note, Some(CLOSE_DIALOG_NOTE));
    }

    /// `a.txt` の窓 (0x20) に close を打って、WM_CLOSE を置いても残る world (D-234 のテスト)
    fn close_kept_world(class: &str, responding: Option<bool>) -> World {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.top[0].info.class = class.into();
        w.close_kept = true;
        w.close_responding = responding;
        w
    }

    /// `a.txt` に close を打った結果と、その JSON
    fn close_a_txt(world: &Rc<RefCell<World>>) -> (CloseInfo, serde_json::Value) {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let (r, _) = exec(world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let json = serde_json::to_value(&report).unwrap()["closed"][0].clone();
        (report.closed[0].clone(), json)
    }

    /// close (D-234): 残った窓は、応答しているかを 1 回だけ問い合わせて `responding` に出す。応答しなければ `note` も出し、
    /// 確かめられなければどちらもキーごと省く
    #[test]
    fn close_left_open_reports_responding() {
        for responding in [Some(true), Some(false), None] {
            let world = close_kept_world("Notepad", responding).shared();
            let (c, json) = close_a_txt(&world);
            assert!(!c.gone, "{responding:?}");
            assert_eq!(c.responding, responding);
            assert_eq!(world.borrow().responding_calls, vec![0x20]);
            match responding {
                Some(true) => {
                    assert_eq!(c.note, None);
                    assert_eq!(json["responding"], true);
                    assert_eq!(json.get("note"), None);
                }
                Some(false) => {
                    assert_eq!(c.note, Some(CLOSE_NOT_RESPONDING_NOTE));
                    assert_eq!(json["responding"], false);
                    let note = json["note"].as_str().unwrap();
                    for word in ["処理している途中", "windows"] {
                        assert!(note.contains(word), "{word}: {note}");
                    }
                }
                None => {
                    assert_eq!(json.get("responding"), None);
                    assert_eq!(json.get("note"), None);
                }
            }
        }
    }

    /// close (D-234): 応答しないダイアログは、ダイアログの文 (D-232) ではなく応答しないほうの文だけを出す
    #[test]
    fn close_not_responding_dialog_prefers_not_responding_note() {
        for (responding, note) in [
            (Some(false), CLOSE_NOT_RESPONDING_NOTE),
            (Some(true), CLOSE_DIALOG_NOTE),
            (None, CLOSE_DIALOG_NOTE),
        ] {
            let (c, _) = close_a_txt(&close_kept_world("#32770", responding).shared());
            assert_eq!(c.note, Some(note), "{responding:?}");
        }
    }

    /// close (D-234): 問い合わせの間に壊れた窓は「残った」と返さない
    #[test]
    fn close_gone_during_probe_reports_gone() {
        let mut w = close_kept_world("Notepad", Some(false));
        w.close_gone_during_probe = true;
        let world = w.shared();
        let (c, json) = close_a_txt(&world);
        assert_eq!(world.borrow().responding_calls, vec![0x20]);
        assert!(c.gone);
        assert!(!c.hidden);
        assert_eq!(json.get("responding"), None);
        assert_eq!(json.get("note"), None);
    }

    /// close (D-234): 問い合わせの間に隠れただけの窓は、隠れた瞬間では決めない (D-096) ので、残ったままとする
    #[test]
    fn close_hidden_during_probe_stays_not_gone() {
        for (responding, note) in [(true, None), (false, Some(CLOSE_NOT_RESPONDING_NOTE))] {
            let mut w = close_kept_world("Notepad", Some(responding));
            w.close_hidden_during_probe = true;
            let (c, _) = close_a_txt(&w.shared());
            assert!(!c.gone, "{responding}");
            assert!(!c.hidden, "{responding}");
            assert_eq!(c.responding, Some(responding));
            assert_eq!(c.note, note);
        }
    }

    /// close (D-234): 消えた窓と隠れただけの窓には問い合わせを送らず、`responding` はキーごと省く
    #[test]
    fn close_does_not_probe_when_gone_or_hidden() {
        for hides in [false, true] {
            let mut w = close_kept_world("Notepad", Some(true));
            w.close_kept = false;
            w.close_hides = hides;
            let world = w.shared();
            let (c, json) = close_a_txt(&world);
            assert!(c.gone, "hides={hides}");
            assert_eq!(c.hidden, hides);
            assert!(world.borrow().responding_calls.is_empty(), "hides={hides}");
            assert_eq!(json.get("responding"), None, "hides={hides}");
        }
    }

    // --- close の後の、プロセスの終わり (D-249) ---

    /// `a.txt` の窓 (0x20) が WM_CLOSE ですぐ壊れ、持ち主のプロセスは `after_ms` 後に終わる (None は終わらない) world。
    /// 前面は端末
    fn close_exit_world(after_ms: Option<u64>) -> World {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.close_exit_after_ms = after_ms;
        w
    }

    /// WM_CLOSE を置いてから今まで (模擬の時計)
    fn since_close(w: &World) -> u64 {
        w.now_ms - w.close_at_ms.last().expect("WM_CLOSE を置いた")
    }

    /// 2 つの欄のキーが、値が無くても JSON にある (`null` を出す)
    fn assert_exit_json(json: &serde_json::Value, exited: Option<bool>, exit_code: Option<u32>) {
        assert_eq!(json.get("exited"), Some(&serde_json::json!(exited)));
        assert_eq!(json.get("exit_code"), Some(&serde_json::json!(exit_code)));
    }

    /// close (D-249): 窓が壊れてプロセスも終わったら `exited: true` と終了コード。大きな値は符号なしのまま、読めなければ null
    #[test]
    fn close_reports_exit_code_of_ended_process() {
        for code in [Some(0), Some(3_221_225_477), None] {
            let mut w = close_exit_world(Some(0));
            w.close_exit_code = code;
            let (c, json) = close_a_txt(&w.shared());
            assert!(c.gone && !c.hidden, "{code:?}");
            assert_eq!((c.exited, c.exit_code), (Some(true), code));
            assert_exit_json(&json, Some(true), code);
        }
    }

    /// close (D-249): プロセスは WM_CLOSE を置く前に 1 回だけ開く (終わった後では開けないことがある)。置けなければ
    /// 今までどおり 12 で、`closed` には何も入らない
    #[test]
    fn close_opens_exit_watch_before_posting() {
        let mut w = close_exit_world(Some(0));
        w.top[0].info.pid = 77;
        let world = w.shared();
        close_a_txt(&world);
        assert_eq!(world.borrow().exit_watches, vec![(0x20, 77, 0)]);

        let mut w = close_exit_world(Some(0));
        w.close_fails = true;
        let (r, _) = exec(
            &w.shared(),
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLOSE_A),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(progress(&e).get("closed"), None);
    }

    /// close (D-249): 窓が消えた後、プロセスが終わるのを上限の残りで待つ。終われば上限を待たずに返る
    #[test]
    fn close_waits_for_exit_after_window_is_gone() {
        let world = close_exit_world(Some(300)).shared();
        let (c, _) = close_a_txt(&world);
        assert_eq!((c.exited, c.exit_code), (Some(true), Some(0)));
        let waited = since_close(&world.borrow());
        assert!((300..CLOSE_SETTLE_MS).contains(&waited), "{waited}");
    }

    /// close (D-249): 終わらないプロセス (ほかの窓が残るアプリ) は、窓の待ちと合わせて上限まで待って `exited: false`。
    /// 窓が遅れて消えても、消えてから数え直さない
    #[test]
    fn close_reports_still_running_after_shared_limit() {
        for gone_after in [None, Some(600)] {
            let mut w = close_exit_world(None);
            w.close_hides = gone_after.is_some();
            w.hidden_then_destroyed_after_ms = gone_after;
            let world = w.shared();
            let (c, json) = close_a_txt(&world);
            assert!(c.gone && !c.hidden, "{gone_after:?}");
            assert_exit_json(&json, Some(false), None);
            let waited = since_close(&world.borrow());
            assert!(
                (CLOSE_SETTLE_MS..CLOSE_SETTLE_MS + 200).contains(&waited),
                "{gone_after:?}: {waited}"
            );
        }
    }

    /// close (D-249): プロセスを開けないか、終わったかを確かめられなくても閉じる。2 つの欄は null (キーはある) で、待たない
    #[test]
    fn close_without_exit_handle_reports_null() {
        for unopened in [true, false] {
            let mut w = close_exit_world(None);
            w.close_exit_unopened = unopened;
            w.close_exit_unknown = !unopened;
            let world = w.shared();
            let (c, json) = close_a_txt(&world);
            assert!(c.gone && !c.hidden, "unopened={unopened}");
            assert_exit_json(&json, None, None);
            let w = world.borrow();
            assert_eq!(w.close_calls, vec![0x20], "unopened={unopened}");
            assert_eq!(since_close(&w), 0, "unopened={unopened}");
        }
    }

    /// close (D-249): 残った窓と隠れただけの窓は、同じ pid の窓が在るのでプロセスは動いている。開けたかによらず
    /// `exited: false` にし、今の上限より長く待たない
    #[test]
    fn close_left_open_or_hidden_reports_running_without_waiting_more() {
        for (hides, unopened) in [(false, false), (false, true), (true, false), (true, true)] {
            let case = format!("hides={hides} unopened={unopened}");
            // 口を見ていれば `exited: true` になる world
            let mut w = close_exit_world(Some(0));
            w.close_kept = !hides;
            w.close_hides = hides;
            w.close_exit_unopened = unopened;
            let world = w.shared();
            let (c, json) = close_a_txt(&world);
            assert_eq!((c.gone, c.hidden), (hides, hides), "{case}");
            assert_exit_json(&json, Some(false), None);
            let waited = since_close(&world.borrow());
            assert!(
                (CLOSE_SETTLE_MS..CLOSE_SETTLE_MS + 200).contains(&waited),
                "{case}: {waited}"
            );
        }
    }

    /// WM_CLOSE を置いてから (`end_session` なら知らせを送り始めてから) 模擬の時計で `after_ms` 経った後の、最初の
    /// 停止の確認で、止めるか (`to` が None)、利用者がカーソルを `to` へ動かしたことにする。その時刻 (置いてからの
    /// 長さ) を `fired` に残す (プロセスの終わりを待つ途中を撃つ。D-249、D-252)
    struct DuringExitWait {
        world: Rc<RefCell<World>>,
        after_ms: u64,
        to: Option<Point>,
        fired: Rc<RefCell<Option<u64>>>,
    }

    impl StopSource for DuringExitWait {
        fn poll(&mut self) -> Option<StopReason> {
            let mut w = self.world.borrow_mut();
            let since = w.now_ms - w.close_at_ms.last().max(w.end_session_at_ms.last())?;
            if since < self.after_ms || self.fired.borrow().is_some() {
                return None;
            }
            *self.fired.borrow_mut() = Some(since);
            match self.to {
                Some(p) => {
                    w.cursor = p;
                    None
                }
                None => Some(StopReason::External {
                    message: "test".into(),
                }),
            }
        }
    }

    /// 終わらないプロセスの窓を閉じる操作列を打ち、終わりを待つ途中 (300 ミリ秒後) に `DuringExitWait` を起こした結果
    fn run_with_event_during_exit_wait(
        actions: &str,
        to: Option<Point>,
    ) -> Result<RunReport, AppError> {
        let world = close_exit_world(None).shared();
        let fired = Rc::new(RefCell::new(None));
        let mut stops = StopSet::new();
        stops.push(Box::new(DuringExitWait {
            world: world.clone(),
            after_ms: 300,
            to,
            fired: fired.clone(),
        }));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(actions));
        let at = fired.borrow().expect("待つ途中で起きた");
        assert!((300..CLOSE_SETTLE_MS).contains(&at), "{at}");
        r
    }

    /// close (D-249): プロセスの終わりを待つ間の停止の要求は 6。窓を閉じたことは失敗の結果に残る
    #[test]
    fn close_stopped_while_waiting_for_exit_keeps_closed_entry() {
        let e = run_with_event_during_exit_wait(CLOSE_A, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let p = progress(&e);
        assert_eq!(p["partial"], true);
        assert_eq!(p["closed"][0]["gone"], true, "{p}");
        assert_exit_json(&p["closed"][0], Some(false), None);
    }

    /// close (D-249): プロセスの終わりを待つ間の人のマウスでは `close` を止めない。基準は置き直さないので、続く操作が
    /// あれば、その頭の確認で 6 になる
    #[test]
    fn close_exit_wait_leaves_user_mouse_to_next_action() {
        let far = Some(Point::new(900, 900));
        let report = run_with_event_during_exit_wait(CLOSE_A, far).unwrap();
        assert_eq!(report.executed, 1);
        assert_eq!(report.closed[0].exited, Some(false));

        let actions = format!(r#"{CLOSE_A},{{"type":"wait","ms":100}}"#);
        let e = run_with_event_during_exit_wait(&actions, far).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let p = progress(&e);
        assert_eq!(p["executed"], 1, "{p}");
        assert_eq!(p["closed"][0]["gone"], true, "{p}");
    }

    /// close (D-249): プロセスの終わりを待つ途中で実行の期限が来たら、待つのをやめて成功で返る (最後に見た状態のまま)。
    /// 続く操作があれば、その頭の確認が期限を拾って 6 になる
    #[test]
    fn close_exit_wait_ends_at_deadline_without_failing() {
        // 検証は予算 (close 1200 と wait 100) + 余裕 1000 <= 5000 で通る。最初の停止の確認 (close の頭) で時計を
        // 期限の 300 ミリ秒前まで進め、待つ途中で期限を越えさせる
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 5000\n"));
        let run = |actions: &str| {
            let world = close_exit_world(None).shared();
            let mut stops = StopSet::new();
            stops.push(Box::new(JumpAt(world.clone(), 1, 4700)));
            let (r, _) = exec(&world, &p, &mut stops, &script(actions));
            let waited = since_close(&world.borrow());
            assert!((300..CLOSE_SETTLE_MS).contains(&waited), "{waited}");
            r
        };

        let report = run(CLOSE_A).unwrap();
        assert_eq!(report.executed, 1);
        let json = serde_json::to_value(&report).unwrap()["closed"][0].clone();
        assert_eq!(json["gone"], true, "{json}");
        assert_exit_json(&json, Some(false), None);

        let e = run(&format!(r#"{CLOSE_A},{{"type":"wait","ms":100}}"#)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
        let p = progress(&e);
        assert_eq!(p["executed"], 1, "{p}");
        assert_eq!(p["closed"][0]["gone"], true, "{p}");
        assert_exit_json(&p["closed"][0], Some(false), None);
    }

    // ---- end_session (D-252) ----

    /// メモ帳の窓 0x20 を名指す `end_session`
    const END_A: &str = r#"{"type":"end_session","process":"notepad.exe","hwnd":32}"#;

    /// メモ帳のプロセス (見える a.txt 0x20 と、題名の無い隠れた窓 0x21) がある world。前面は端末。既定では、全部の窓が
    /// すぐ同意して処理から返り、プロセスもすぐ終わる
    fn end_session_world() -> World {
        let mut tray = top(0x21, "notepad.exe", "");
        tray.info.class = "TrayClass".into();
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.hidden = vec![tray];
        w
    }

    /// 終わらないプロセスと、送り始めてからの進み具合の計画
    fn end_session_plan_world(plan: Vec<(u64, SessionProgress)>) -> World {
        let mut w = end_session_world();
        w.close_exit_after_ms = None;
        w.end_session_plan = plan;
        w
    }

    /// 窓ごとの (返事, 伝えた結果) から進み具合を作る
    fn session_progress(
        done: bool,
        told: Option<Told>,
        answers: [(Option<Reply>, Option<EndResult>); 2],
    ) -> SessionProgress {
        SessionProgress {
            done,
            told,
            answers: answers
                .map(|(reply, end)| crate::end_session::Answer {
                    reply,
                    end,
                    ..Default::default()
                })
                .to_vec(),
        }
    }

    /// 同意した直後に、「終わる」を送る前に窓が全部壊れた
    fn vanished_after_agreeing() -> SessionProgress {
        let gone = (Some(Reply::Agreed), Some(EndResult::Gone));
        session_progress(true, None, [gone; 2])
    }

    /// 1 枚目に「終わる」を伝えて、処理が終わるのを待っている
    fn telling_ending() -> SessionProgress {
        let agreed = (Some(Reply::Agreed), None);
        session_progress(false, Some(Told::Ending), [agreed; 2])
    }

    fn run_end_session(world: &Rc<RefCell<World>>, actions: &str) -> Result<RunReport, AppError> {
        let p = policy(ENABLED);
        exec(world, &p, &mut StopSet::new(), &script(actions)).0
    }

    /// 送り始めてから今まで (模擬の時計)
    fn since_end_session(w: &World) -> u64 {
        w.now_ms - w.end_session_at_ms.last().expect("送り始めた")
    }

    /// 何も送っていない: 送る口にも、送る前に開くプロセスにも触れていない
    fn assert_never_started(world: &Rc<RefCell<World>>, case: &str) {
        let w = world.borrow();
        assert!(w.end_session_calls.is_empty(), "{case}");
        assert!(w.exit_watches.is_empty(), "{case}");
    }

    /// 送り始めた後の失敗の結果に残った項目
    fn failed_end_session(e: &AppError) -> &serde_json::Value {
        let p = progress(e);
        assert_eq!(p["partial"], true, "{p}");
        assert_eq!(p["end_session"].as_array().map(Vec::len), Some(1), "{p}");
        &p["end_session"][0]
    }

    /// D-252: 隠れた窓を名指しても、同じプロセスの最上位の窓すべてに送る。同じ名前の別のプロセスの窓には送らない
    #[test]
    fn end_session_reaches_hidden_and_visible_windows_of_the_process() {
        let mut w = end_session_world();
        let mut twin = top(0x30, "notepad.exe", "b.txt");
        twin.info.pid = 77;
        w.top.push(twin);
        let world = w.shared();
        let r = run_end_session(
            &world,
            r#"{"type":"end_session","process":"notepad","hwnd":33},{"type":"end_session","process":"notepad.exe","hwnd":32,"cancel":true,"timeout_ms":500}"#,
        )
        .unwrap();
        let w = world.borrow();
        assert_eq!(
            w.end_session_calls,
            vec![
                (0x21, 4242, vec![0x20, 0x21], false, 10_000),
                (0x20, 4242, vec![0x20, 0x21], true, 500),
            ]
        );
        assert_eq!(w.exit_watches.len(), 2, "送る前にプロセスを開く");
        assert_eq!(w.end_session_settled_at_ms.len(), 2, "どちらも締める");
        assert!(w.sent.is_empty() && w.close_calls.is_empty() && w.focus_calls.is_empty());
        assert_eq!(r.executed, 2);
        let hwnds: Vec<usize> = r.end_session[0].windows.iter().map(|w| w.hwnd).collect();
        assert_eq!(hwnds, vec![0x20, 0x21]);
        assert_eq!(r.end_session[0].hwnd, 0x21);
        assert_eq!(r.end_session[0].title.as_deref(), Some(""));
    }

    /// D-252: 結果の JSON の全部の欄。値が無い欄は、キーを省かず null を出す (`note` だけは省く)。end_session の無い
    /// 操作列には `end_session` のキーが無い
    #[test]
    fn end_session_reports_replies_and_exit() {
        let json = |w: World, actions: &str| {
            serde_json::to_value(run_end_session(&w.shared(), actions).unwrap()).unwrap()
        };
        let mut w = end_session_world();
        w.close_exit_after_ms = Some(300);
        assert_eq!(
            json(w, END_A)["end_session"],
            serde_json::json!([{
                "action_index": 0, "hwnd": 32, "process": "notepad.exe", "title": "a.txt",
                "agreed": true, "told": "ending",
                "windows": [
                    { "hwnd": 32, "class": "TargetClass", "reply": "agreed", "reply_ms": 0, "end": "returned", "end_ms": 0 },
                    { "hwnd": 33, "class": "TrayClass", "reply": "agreed", "reply_ms": 0, "end": "returned", "end_ms": 0 }
                ],
                "exited": true, "exit_code": 0, "exit_ms": 300
            }])
        );

        // 問い合わせの返事も無いまま時間切れ。プロセスが終わったかも確かめられない
        let mut w = end_session_plan_world(vec![(0, SessionProgress::new(2))]);
        w.close_exit_unknown = true;
        let none = |hwnd: usize, class: &str| serde_json::json!({ "hwnd": hwnd, "class": class, "reply": null, "reply_ms": null, "end": null, "end_ms": null });
        assert_eq!(
            json(
                w,
                r#"{"type":"end_session","process":"notepad.exe","hwnd":32,"timeout_ms":100}"#
            )["end_session"],
            serde_json::json!([{
                "action_index": 0, "hwnd": 32, "process": "notepad.exe", "title": "a.txt",
                "agreed": null, "told": "cancelled",
                "windows": [none(32, "TargetClass"), none(33, "TrayClass")],
                "exited": null, "exit_code": null, "exit_ms": null
            }])
        );

        let wait = json(end_session_world(), r#"{"type":"wait","ms":10}"#);
        assert_eq!(wait.get("end_session"), None);
    }

    /// D-252: 無い hwnd、プロセスの名前の違い、クラスの拒否、起動した側の窓、TUI の端末の窓そのものは、どれも窓が
    /// 無いのと同じ 12 で、文も同じ。末尾で名指しの範囲を言い、何も送らない
    #[test]
    fn end_session_not_found() {
        let open = policy(ENABLED);
        let me = top(0x20, "notepad.exe", "a.txt").info;
        let other_name = r#"{"type":"end_session","process":"other.exe","hwnd":32}"#;
        let other_hwnd = r#"{"type":"end_session","process":"notepad.exe","hwnd":153}"#;
        for (case, json, p, self_window, hosts) in [
            ("無い hwnd", other_hwnd, &open, None, &[][..]),
            ("名前が違う", other_name, &open, None, &[]),
            ("クラスの拒否", END_A, &class_denied_policy(), None, &[]),
            ("起動した側", END_A, &open, None, &[4242]),
            ("TUI の端末", END_A, &open, Some(&me), &[]),
        ] {
            let world = end_session_world().shared();
            let s = script(json);
            let (r, _) = exec_with(&world, p, &mut StopSet::new(), &s, self_window, hosts);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{case}: {e}");
            assert_eq!(e.kind.exit_code(), 12);
            assert_like_absent_in(&e, &absent_err(p, &s), END_SESSION_SCOPE_NOTE);
            assert!(e.message.contains("hidden_windows"), "{}", e.message);
            assert_eq!(
                e.hint.as_deref(),
                Some(crate::hint::END_SESSION_NOT_FOUND_HINT)
            );
            assert_eq!(progress(&e)["partial"], false, "{case}");
            assert_never_started(&world, case);
        }
    }

    /// D-252 の守りの重ね: 検証を通さずに実行器へ渡しても、3 つの許可のどれかが無ければ、窓を探す前に 4
    #[test]
    fn end_session_refuses_without_permission_at_entry() {
        let allow = |list: &str| policy(&format!("{ENABLED}[allow]\nactions=[{list}]\n"));
        for (p, rule) in [
            (policy(NO_CAPTURE), "general.capture_enabled"),
            (allow(r#""end_session","screenshot""#), "allow.actions"),
            (allow(r#""end_session","close""#), "allow.actions"),
            (allow(r#""close","screenshot""#), "allow.actions"),
        ] {
            // 無い窓でも 4 のまま (12 にしない)
            for world in [end_session_world().shared(), World::new().shared()] {
                let e = exec_unvalidated(&world, &p, &script(END_A)).unwrap_err();
                assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
                assert_eq!(e.action_index, Some(0));
                assert_eq!(deny_rule(&e), Some(rule));
                assert_never_started(&world, rule);
            }
        }
    }

    /// D-252: 設定が許していても、シェル、`ApplicationFrameHost.exe`、TUI の端末の窓を持つプロセス、管理者権限の
    /// プロセスには送らない (7)。シェルの窓を持たない `explorer.exe` (フォルダーの窓だけ) には送る
    #[test]
    fn end_session_never_starts_on_refused_process() {
        let me = top(0x21, "WindowsTerminal.exe", "端末").info;
        for (process, class, self_window, word) in [
            ("explorer.exe", "Progman", None, "シェル"),
            ("explorer.exe", "Shell_TrayWnd", None, "シェル"),
            ("explorer.exe", "shell_traywnd", None, "シェル"),
            (
                "ApplicationFrameHost.exe",
                "Any",
                None,
                "ApplicationFrameHost",
            ),
            ("WindowsTerminal.exe", "Any", Some(&me), "端末の窓を持つ"),
            ("elevated.exe", "Any", None, "管理者権限"),
            ("explorer.exe", "CabinetWClass", None, ""),
        ] {
            let case = format!("{process} {class}");
            let mut second = top(0x21, process, "");
            second.info.class = class.into();
            let mut w = end_session_world();
            w.top = vec![top(0x20, process, "名指しの窓")];
            w.top[0].info.elevated = Some(word == "管理者権限");
            w.hidden = vec![second];
            let world = w.shared();
            let s = script(&format!(
                r#"{{"type":"end_session","process":"{process}","hwnd":32}}"#
            ));
            let p = policy(ENABLED);
            let (r, _) = exec_excluding(&world, &p, &mut StopSet::new(), &s, self_window);
            if word.is_empty() {
                r.unwrap();
                assert_eq!(world.borrow().end_session_calls.len(), 1, "{case}");
                continue;
            }
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{case}: {e}");
            assert!(e.message.contains(word), "{case}: {}", e.message);
            assert_eq!(detail(&e)["window"]["hwnd"], 0x20, "{case}");
            assert_eq!(progress(&e)["partial"], false, "{case}");
            if word != "管理者権限" {
                assert_eq!(
                    e.hint.as_deref(),
                    Some(crate::hint::END_SESSION_DENIED_HINT),
                    "{case}"
                );
            }
            assert_never_started(&world, &case);
        }
    }

    /// D-252: 設定のクラスの規則に当たる窓には送らない。結果は、その窓が初めから無いときと同じで、在ったことを出さない
    #[test]
    fn end_session_skips_windows_refused_by_class() {
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"TrayClass\"]\n"));
        let run = |w: World| {
            let world = w.shared();
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(END_A));
            let json = serde_json::to_value(r.unwrap()).unwrap();
            let calls = world.borrow().end_session_calls.clone();
            (json, calls)
        };
        let (json, calls) = run(end_session_world());
        assert_eq!(calls, vec![(0x20, 4242, vec![0x20], false, 10_000)]);
        let mut without = end_session_world();
        without.hidden.clear();
        assert_eq!((json, calls), run(without));
    }

    /// D-252: 前面が対象と同じプロセスの別の窓でも、人が操作中なら 10。前面が別のプロセスか、無操作を求めない設定なら送る
    #[test]
    fn end_session_user_active_looks_at_whole_process() {
        let world = |fg: WindowInfo| {
            let mut w = end_session_world();
            w.top.insert(0, top(0x22, "notepad.exe", "b.txt"));
            w.foreground = Some(fg);
            w.idle_ms = 100;
            w.shared()
        };
        let same_process = top(0x22, "notepad.exe", "b.txt").info;
        let w = world(same_process.clone());
        let e = run_end_session(&w, END_A).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.kind.exit_code(), 10);
        assert!(
            e.message.contains("前面の窓と同じプロセスの対象"),
            "{}",
            e.message
        );
        assert!(!e.message.contains("が前面にあり"), "{}", e.message);
        assert_eq!(
            e.hint.as_deref(),
            Some(crate::hint::END_SESSION_USER_ACTIVE_HINT)
        );
        assert_eq!(progress(&e)["partial"], false);
        assert_never_started(&w, "同じプロセスが前面");

        let w = world(terminal());
        run_end_session(&w, END_A).unwrap();
        assert_eq!(w.borrow().end_session_calls.len(), 1);

        let w = world(same_process);
        let off = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 0\n"));
        let (r, _) = exec(&w, &off, &mut StopSet::new(), &script(END_A));
        r.unwrap();
        assert_eq!(w.borrow().end_session_calls.len(), 1);
    }

    /// D-252: 自分の入力の直後は、close と同じ間 (`CLOSE_AFTER_OWN_INPUT_MS`) を空けてから送る。間の途中で止まれば
    /// 何も送らない
    #[test]
    fn end_session_waits_after_own_input() {
        let s = script(&format!(r#"{{"type":"type","text":"ab"}},{END_A}"#));
        let world = own_input_world().shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        r.unwrap();
        let gap = {
            let w = world.borrow();
            w.end_session_at_ms[0] - w.sent_at_ms.last().unwrap()
        };
        assert!(
            (CLOSE_AFTER_OWN_INPUT_MS..CLOSE_AFTER_OWN_INPUT_MS + STOP_POLL_MS).contains(&gap),
            "{gap}"
        );

        let world = own_input_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterLastSend {
            world: world.clone(),
            sends: 2,
            after_ms: 100,
        }));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(progress(&e)["partial"], false);
        assert_never_started(&world, "間の途中で止めた");
    }

    /// D-252: 対象のプロセスが前面でも、同じ操作列の自分の入力は人の操作に数えない (D-172 と同じ)
    #[test]
    fn end_session_right_after_own_input_in_same_run_sends() {
        let world = own_input_world().shared();
        let r = run_end_session(&world, &format!(r#"{{"type":"type","text":"ab"}},{END_A}"#));
        assert_eq!(r.unwrap().end_session.len(), 1);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2);
        assert_eq!(w.end_session_calls.len(), 1);
    }

    /// D-252: 自分の入力の後に人の入力があれば 10
    #[test]
    fn end_session_after_own_input_then_human_input_is_10() {
        let world = own_input_world().shared();
        human_input_after_send(&world, 1, 200);
        let e = run_end_session(
            &world,
            &format!(r#"{{"type":"type","text":"ab"}},{{"type":"wait","ms":500}},{END_A}"#),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(2));
        assert_never_started(&world, "人の入力");
    }

    /// D-252: プロセスを開けないか、送る直前に窓の持ち主が替わっていれば、何も送らずに 12
    #[test]
    fn end_session_without_exit_handle_sends_nothing() {
        for unopened in [true, false] {
            let mut w = end_session_world();
            w.close_exit_unopened = unopened;
            w.end_session_unowned = !unopened;
            let world = w.shared();
            let e = run_end_session(&world, END_A).unwrap_err();
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
            assert!(e.message.contains("何も送っていない"), "{}", e.message);
            assert_eq!(
                e.hint.as_deref(),
                Some(crate::hint::END_SESSION_NOT_FOUND_HINT)
            );
            let p = progress(&e);
            assert_eq!(p["partial"], false, "{p}");
            assert_eq!(p.get("end_session"), None, "{p}");
            let w = world.borrow();
            assert_eq!(w.exit_watches.len(), 1);
            assert!(w.end_session_calls.is_empty());
        }
    }

    /// 送り始めて 30 ミリ秒の後の、最初の停止の確認で、止めるか (`to` が None) 人がカーソルを動かした結果。
    /// 締めは 1 回で、その後に返っている
    fn stop_during_end_session(plan: SessionProgress, to: Option<Point>) -> AppError {
        let world = end_session_plan_world(vec![(20, plan)]).shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(DuringExitWait {
            world: world.clone(),
            after_ms: 30,
            to,
            fired: Rc::default(),
        }));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(END_A));
        let w = world.borrow();
        assert_eq!(since_end_session(&w), STOP_POLL_MS, "次の確認で止まる");
        assert_eq!(w.end_session_settled_at_ms, vec![w.now_ms]);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        e
    }

    /// D-252: 問い合わせの途中で人がマウスを動かせば 6。問い合わせた窓に「終わらない」を伝えてから返る
    #[test]
    fn end_session_user_mouse_cancels_while_asking() {
        let asking = session_progress(false, None, [(Some(Reply::Agreed), None), (None, None)]);
        let e = stop_during_end_session(asking, Some(Point::new(900, 900)));
        let info = failed_end_session(&e);
        assert_eq!(info["told"], "cancelled", "{info}");
        assert_eq!(info["windows"][0]["reply"], "agreed", "{info}");
        assert_eq!(info["exited"], false, "{info}");
    }

    /// D-252: 「終わる」を伝えた後の待ちでも、人のマウスで 6 になる (枠の札は、動かすと止まると約束している)。
    /// 伝えたことは結果に残る
    #[test]
    fn end_session_user_mouse_after_told_ending_is_6() {
        for done in [false, true] {
            let mut plan = telling_ending();
            plan.done = done;
            let e = stop_during_end_session(plan, Some(Point::new(900, 900)));
            let info = failed_end_session(&e);
            assert_eq!(info["told"], "ending", "{info}");
            assert_eq!(info["exited"], false, "{info}");
        }
    }

    /// D-252: 「終わる」を伝えた後の待ちでも、停止の要求で 6 になる
    #[test]
    fn end_session_stop_request_after_told_ending_is_6() {
        let e = stop_during_end_session(telling_ending(), None);
        let info = failed_end_session(&e);
        assert_eq!(info["told"], "ending", "{info}");
        assert_eq!(info["exited"], false, "{info}");
    }

    /// D-252: プロセスが終わったと分かるのと同じ回に人がカーソルを動かしても、end_session は成功。続く操作があれば、
    /// その頭の確認で 6
    #[test]
    fn end_session_finished_wins_over_mouse() {
        let run = |actions: &str| {
            let mut w = end_session_world();
            w.close_exit_after_ms = Some(STOP_POLL_MS);
            let world = w.shared();
            let mut stops = StopSet::new();
            stops.push(Box::new(DuringExitWait {
                world: world.clone(),
                after_ms: 30,
                to: Some(Point::new(900, 900)),
                fired: Rc::default(),
            }));
            exec(&world, &policy(ENABLED), &mut stops, &script(actions)).0
        };
        let info = run(END_A).unwrap().end_session.remove(0);
        assert_eq!((info.exited, info.exit_ms), (Some(true), Some(50)));

        let e = run(&format!(r#"{END_A},{{"type":"wait","ms":100}}"#)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let p = progress(&e);
        assert_eq!(p["executed"], 1, "{p}");
        assert_eq!(p["end_session"][0]["exited"], true, "{p}");
    }

    /// D-252: 「終わる」を伝えた後に実行の期限が来たら、待つのをやめて成功で返る。伝えたのと期限が同じ 50 ミリ秒の内に
    /// 来ても同じ。伝える前に来たら、「終わらない」を伝えて 6
    #[test]
    fn end_session_deadline_after_told_ending_succeeds() {
        // 検証は予算 (1000 + 400) + 余裕 1000 <= 5000 で通る
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 5000\n"));
        let json = r#"{"type":"end_session","process":"notepad.exe","hwnd":32,"timeout_ms":1000}"#;
        // 最初の停止の確認 (操作の頭) で時計を `at` まで進めてから送り始め、20 ミリ秒で `plan` になる
        let run = |plan: SessionProgress, at: u64| {
            let world = end_session_plan_world(vec![(20, plan)]).shared();
            let mut stops = StopSet::new();
            stops.push(Box::new(JumpAt(world.clone(), 1, at)));
            let (r, _) = exec(&world, &p, &mut stops, &script(json));
            let w = world.borrow();
            assert_eq!(w.end_session_settled_at_ms, vec![w.now_ms]);
            (r, since_end_session(&w))
        };
        for (at, waited) in [(4700, 350), (4970, 50)] {
            let (r, since) = run(telling_ending(), at);
            let info = r.unwrap().end_session.remove(0);
            assert_eq!(since, waited, "期限で待つのをやめる");
            assert_eq!((info.told, info.exited), (Some(Told::Ending), Some(false)));
        }
        let (r, _) = run(SessionProgress::new(2), 4700);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
        assert_eq!(failed_end_session(&e)["told"], "cancelled");
    }

    /// D-252: 停止の確かめの最中 (目印のファイルを見る間など) に期限が来ても、伝えた後なら成功で返る。進み具合を
    /// 読んだ後に伝え終えていたときも同じ
    #[test]
    fn end_session_deadline_during_stop_check_succeeds_once_told() {
        let cancelled = session_progress(
            true,
            Some(Told::Cancelled),
            [
                (Some(Reply::Refused), Some(EndResult::Notified)),
                (None, None),
            ],
        );
        for (plan, told) in [
            (telling_ending(), Some(Told::Ending)),
            (cancelled, Some(Told::Cancelled)),
            (vanished_after_agreeing(), None),
        ] {
            // 停止の確認は、1 回目が操作の頭、2 回目が送り始めた直後 (まだ伝えていない)、3 回目が 50 ミリ秒後
            for (nth, before) in [(2, 0), (3, STOP_POLL_MS)] {
                let world = end_session_plan_world(vec![(20, plan.clone())]).shared();
                let limit = policy(ENABLED).max_duration_ms();
                let mut stops = StopSet::new();
                stops.push(Box::new(JumpAt(world.clone(), nth, limit + 1)));
                let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(END_A));
                let info = r.unwrap().end_session.remove(0);
                assert_eq!((info.told, info.exited), (told, Some(false)));
                let w = world.borrow();
                assert_eq!(since_end_session(&w), before + limit + 1);
                assert_eq!(w.end_session_settled_at_ms, vec![w.now_ms]);
            }
        }
    }

    /// D-252: 「終わる」を送る前に窓が全部壊れたら、伝えていなくても、終わるのを `timeout_ms` まで待つ。どの窓にも
    /// 送れなかっただけなら、終わる理由が無いので 1 秒だけ見る
    #[test]
    fn end_session_waits_for_exit_after_windows_vanish() {
        let gone_while_asking = session_progress(true, None, [(Some(Reply::Gone), None); 2]);
        for plan in [vanished_after_agreeing(), gone_while_asking] {
            let run = |exit_after: Option<u64>| {
                let mut w = end_session_plan_world(vec![(0, plan.clone())]);
                w.close_exit_after_ms = exit_after;
                let world = w.shared();
                let info = run_end_session(&world, END_A)
                    .unwrap()
                    .end_session
                    .remove(0);
                let since = since_end_session(&world.borrow());
                assert_eq!((info.told, info.note), (None, None));
                (info.exited, info.exit_ms, since)
            };
            assert_eq!(run(Some(3000)), (Some(true), Some(3000), 3000));
            assert_eq!(run(None), (Some(false), None, 10_000));
        }

        let failed = (Some(Reply::Agreed), Some(EndResult::Failed));
        let plan = session_progress(true, None, [failed; 2]);
        let world = end_session_plan_world(vec![(0, plan)]).shared();
        run_end_session(&world, END_A).unwrap();
        assert_eq!(since_end_session(&world.borrow()), CLOSE_SETTLE_MS);
    }

    /// D-252: 「終わらない」を伝えた後 (拒まれた、cancel) は、終わってしまわないかを 1 秒だけ見て成功で返る。終わったら
    /// すぐ返る
    #[test]
    fn end_session_cancelled_returns_after_settle() {
        let refused = session_progress(
            true,
            Some(Told::Cancelled),
            [
                (Some(Reply::Refused), Some(EndResult::Notified)),
                (None, None),
            ],
        );
        let cancel = r#"{"type":"end_session","process":"notepad.exe","hwnd":32,"cancel":true}"#;
        for (plan, json, agreed) in [
            (vec![(0, refused)], END_A, Some(false)),
            (vec![], cancel, Some(true)),
        ] {
            let world = end_session_plan_world(plan.clone()).shared();
            let info = run_end_session(&world, json).unwrap().end_session.remove(0);
            assert_eq!(info.told, Some(Told::Cancelled));
            assert_eq!(info.agreed, agreed);
            assert_eq!((info.exited, info.exit_ms), (Some(false), None));
            assert_eq!(info.note, None);
            assert_eq!(since_end_session(&world.borrow()), CLOSE_SETTLE_MS);

            let mut w = end_session_plan_world(plan);
            w.close_exit_after_ms = Some(300);
            let info = run_end_session(&w.shared(), json)
                .unwrap()
                .end_session
                .remove(0);
            assert_eq!((info.exited, info.exit_ms), (Some(true), Some(300)));
        }
    }

    /// D-252: 「終わる」を伝えたのにプロセスが残ったときの `note`。伝えた窓が全部処理を終えたか (問い合わせで壊れた窓は
    /// 見ない) で言い分ける。終わったときと取り消したときは付けない
    #[test]
    fn end_session_notes_left_and_busy_process() {
        let agreed = |end| (Some(Reply::Agreed), end);
        let returned = agreed(Some(EndResult::Returned));
        let gone_while_asking = (Some(Reply::Gone), None);
        let left = Some(END_SESSION_LEFT_NOTE);
        let busy = Some(END_SESSION_BUSY_NOTE);
        for (first, told, after_ms, note) in [
            (returned, Told::Ending, None, left),
            (agreed(Some(EndResult::Gone)), Told::Ending, None, left),
            (gone_while_asking, Told::Ending, None, left),
            (agreed(Some(EndResult::TimedOut)), Told::Ending, None, busy),
            (agreed(Some(EndResult::Failed)), Told::Ending, None, busy),
            (agreed(Some(EndResult::Notified)), Told::Ending, None, busy),
            (agreed(None), Told::Ending, None, busy),
            (returned, Told::Ending, Some(100), None),
            (
                agreed(Some(EndResult::Notified)),
                Told::Cancelled,
                None,
                None,
            ),
        ] {
            let case = format!("{first:?} {told:?} {after_ms:?}");
            let plan = session_progress(true, Some(told), [first, returned]);
            let mut w = end_session_plan_world(vec![(0, plan)]);
            w.close_exit_after_ms = after_ms;
            let world = w.shared();
            let r = run_end_session(
                &world,
                r#"{"type":"end_session","process":"notepad.exe","hwnd":32,"timeout_ms":300}"#,
            )
            .unwrap();
            assert_eq!(r.end_session[0].note, note, "{case}");
            assert_eq!(
                since_end_session(&world.borrow()),
                after_ms.unwrap_or(300),
                "{case}: 上限か、終わるまで待つ"
            );
        }
    }

    /// D-252: ダイアログを開いている (無効な) 窓を名指しても送る。close は断る
    #[test]
    fn end_session_sends_to_disabled_window() {
        let mut w = end_session_world();
        w.disabled = vec![0x20];
        let world = w.shared();
        let e = run_end_session(&world, CLOSE_A).unwrap_err();
        assert_eq!(e.reason, Some(reason::TARGET_DISABLED), "{e}");
        run_end_session(&world, END_A).unwrap();
        assert_eq!(world.borrow().end_session_calls.len(), 1);
    }

    /// D-252: 裏のスレッドを立てられなければ 8。何も送っていないので `partial` は偽で、項目も無い
    #[test]
    fn end_session_worker_failure_is_8_and_not_partial() {
        let mut w = end_session_world();
        w.end_session_fails = true;
        let world = w.shared();
        let e = run_end_session(&world, END_A).unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert_eq!(e.kind.exit_code(), 8);
        let p = progress(&e);
        assert_eq!(p["partial"], false, "{p}");
        assert_eq!(p.get("end_session"), None, "{p}");
    }

    /// D-252: 裏のスレッドが上限を過ぎても終わらなければ、余裕 (`END_SESSION_GRACE_MS`) まで待って締め、成功で返る
    #[test]
    fn end_session_gives_up_when_worker_is_stuck() {
        for (stuck, told) in [
            (SessionProgress::new(2), Told::Cancelled),
            (telling_ending(), Told::Ending),
        ] {
            let world = end_session_plan_world(vec![(0, stuck)]).shared();
            let r = run_end_session(
                &world,
                r#"{"type":"end_session","process":"notepad.exe","hwnd":32,"timeout_ms":1000}"#,
            )
            .unwrap();
            assert_eq!(r.end_session[0].told, Some(told));
            let w = world.borrow();
            assert_eq!(since_end_session(&w), 1000 + END_SESSION_GRACE_MS);
            assert_eq!(w.end_session_settled_at_ms, vec![w.now_ms]);
        }
    }

    /// D-252: 入力のバッチが無くても画面を変えるので、枠を出し、入力の錠を取る
    #[test]
    fn end_session_only_shows_overlay_and_takes_input_lock() {
        let world = end_session_world().shared();
        assert_eq!(run_end_session(&world, END_A).unwrap().end_session.len(), 1);
        let w = world.borrow();
        assert_eq!(w.shows.len(), 1);
        assert_eq!(w.releases, vec![0]);
        assert_eq!(w.lock_try_calls, 1);
        assert_eq!(lock_releases(&w), 1);
        assert!(w.sent.is_empty());
    }

    /// D-252: ロック中 (カーソルが 5 で読めず、前面が無い) でも、end_session だけの操作列は監視なしで送る
    #[test]
    fn preflight_end_session_only_runs_unmonitored_while_locked() {
        for actions in [
            END_A.to_string(),
            format!(r#"{{"type":"wait","ms":200}},{END_A}"#),
        ] {
            let mut w = end_session_world();
            w.foreground = None;
            w.input_desktop = Ok(winlogon());
            w.cursor_fail_after_reads = Some((0, cursor_locked()));
            let world = w.shared();
            let report =
                run_end_session(&world, &actions).unwrap_or_else(|e| panic!("{actions}: {e}"));
            assert_eq!(report.end_session[0].exited, Some(true), "{actions}");
            let w = world.borrow();
            assert_eq!(w.end_session_calls.len(), 1);
            assert_eq!(w.keys_held_calls, 0, "入力が無いので keys_held を見ない");
        }
    }

    // ---- resize (D-150) ----

    /// 外側 `outer` の窓の大きさの読み。枠は外側から左右と下に 7 px 内側 (差 14x7)、中身は左右 8 px、上 31 px、
    /// 下 8 px 内側 (差 16x39)
    fn geometry(outer: Rect, dpi: Option<u32>) -> crate::device::WindowGeometry {
        crate::device::WindowGeometry {
            outer,
            frame: Rect::new(outer.x + 7, outer.y, outer.w - 14, outer.h - 7),
            client: Rect::new(outer.x + 8, outer.y + 31, outer.w - 16, outer.h - 39),
            maximized: false,
            dpi,
            minimized: false,
            hung: false,
        }
    }

    /// 大きさを変える対象のメモ帳 (0x20、外側 1000x700、画面の DPI 120) がある world。前面は端末
    fn resize_world(dpi: Option<u32>) -> World {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt - メモ帳")];
        w.geometry
            .insert(0x20, geometry(Rect::new(100, 100, 1000, 700), dpi));
        w
    }

    fn resize_json(extra: &str) -> Script {
        script(&format!(
            r#"{{"type":"resize","process":"notepad.exe","title":"a.txt"{extra}}}"#
        ))
    }

    fn resize_hint(h: Hint) -> Option<&'static str> {
        Some(hint(h, Surface::Cli))
    }

    /// resize (D-150): 中身の大きさの指定は、今の外側との差 (16x39) を足した外側の大きさで送る。前面は変えず、
    /// 入力も送らない。左上は動かない。結果の resized に実際の矩形と exact が入る (無ければ出力に出ない)
    #[test]
    fn resize_sets_client_size_without_focus_or_input() {
        let world = resize_world(Some(120)).shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":1600,"height":900"#),
        );
        let report = r.unwrap();
        let info = &report.resized[0];
        assert_eq!(info.action_index, 0);
        assert_eq!(info.hwnd, 0x20);
        assert_eq!(info.process, "notepad.exe");
        assert_eq!(info.area, "client");
        assert!(!info.logical);
        assert_eq!(info.dpi, Some(120));
        assert_eq!(
            info.requested,
            Size {
                width: 1600,
                height: 900
            }
        );
        assert!(info.exact);
        assert_eq!(
            info.client,
            Rect::new(108, 131, 1600, 900),
            "左上は動かない"
        );
        assert_eq!(info.frame, Rect::new(107, 100, 1602, 932));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["resized"][0]["requested"]["width"], 1600);
        assert_eq!(json["resized"][0]["client"]["w"], 1600);
        assert_eq!(json["resized"][0]["exact"], true);
        let w = world.borrow();
        assert_eq!(w.resize_calls, vec![(0x20, 1616, 939)]);
        assert!(w.focus_calls.is_empty(), "前面にしない");
        assert!(w.sent.is_empty(), "入力を送らない: {:?}", w.sent);
        assert_eq!(
            w.foreground.as_ref().unwrap().hwnd,
            0x10,
            "前面は端末のまま"
        );
        assert_eq!(w.now_ms, 0, "届いていれば待たない");
        drop(w);
        // resize の無い操作列の出力には resized を出さない (今までの出力を変えない)
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"wait","ms":1}"#),
        );
        assert!(
            serde_json::to_value(r.unwrap())
                .unwrap()
                .get("resized")
                .is_none()
        );
    }

    /// resize (D-150): area frame は、外側と枠の差 (14x7) を足して送る
    #[test]
    fn resize_frame_area_uses_frame_difference() {
        let world = resize_world(Some(120)).shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":1280,"height":720,"area":"frame""#),
        );
        let report = r.unwrap();
        assert_eq!(world.borrow().resize_calls, vec![(0x20, 1294, 727)]);
        let info = &report.resized[0];
        assert_eq!(info.area, "frame");
        assert!(info.exact);
        assert_eq!((info.frame.w, info.frame.h), (1280, 720));
    }

    /// resize (D-150): logical は画面の有効 DPI (120 = 125%) で物理に換算する。1280x720 → 1600x900
    #[test]
    fn resize_logical_scales_by_monitor_dpi() {
        let world = resize_world(Some(120)).shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":1280,"height":720,"logical":true"#),
        );
        let report = r.unwrap();
        let info = &report.resized[0];
        assert!(info.logical);
        assert_eq!(info.dpi, Some(120));
        assert_eq!(
            info.requested,
            Size {
                width: 1600,
                height: 900
            }
        );
        assert!(info.exact);
        assert_eq!(world.borrow().resize_calls, vec![(0x20, 1616, 939)]);
        // 四捨五入: 101 * 120 / 96 = 126.25 → 126、103 * 120 / 96 = 128.75 → 129
        assert_eq!(logical_to_physical(101, 120), 126);
        assert_eq!(logical_to_physical(103, 120), 129);
        // ちょうど .5 は切り上げる: 2 * 120 / 96 = 2.5 → 3、1 * 144 / 96 = 1.5 → 2。下側: 1 * 120 / 96 = 1.25 → 1
        assert_eq!(logical_to_physical(2, 120), 3);
        assert_eq!(logical_to_physical(1, 144), 2);
        assert_eq!(logical_to_physical(1, 120), 1);
        assert_eq!(logical_to_physical(RESIZE_MAX, 96), u64::from(RESIZE_MAX));
    }

    /// resize (D-150): 換算後が上限 16384 を超えれば 3 (専用の hint) で何も送らない。形の検査 (validate) は通る
    #[test]
    fn resize_logical_over_max_refused_without_sending() {
        let world = resize_world(Some(120)).shared();
        let s = resize_json(r#","width":16000,"height":100,"logical":true"#);
        assert!(
            validate(&s, &policy(ENABLED), None).ok(),
            "倍率は窓を見つけるまで分からない"
        );
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidScript);
        assert_eq!(e.kind.exit_code(), 3);
        assert_eq!(e.action_index, Some(0));
        assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeTooLarge));
        assert!(e.message.contains("20000"), "{}", e.message);
        assert!(world.borrow().resize_calls.is_empty());
    }

    /// resize (D-150): logical で画面の DPI が読めなければ 8 で何も送らない (96 に倒さない)。
    /// 同じ窓でも物理の指定なら DPI を使わずに通り、結果の dpi は null
    #[test]
    fn resize_logical_without_dpi_refused_without_sending() {
        let world = resize_world(None).shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":1280,"height":720,"logical":true"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError);
        assert_eq!(e.kind.exit_code(), 8);
        assert!(world.borrow().resize_calls.is_empty());
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":1280,"height":720"#),
        );
        let report = r.unwrap();
        assert_eq!(report.resized[0].dpi, None);
        assert!(report.resized[0].exact);
        assert_eq!(
            serde_json::to_value(&report).unwrap()["resized"][0]["dpi"],
            serde_json::Value::Null
        );
        assert_eq!(world.borrow().resize_calls, vec![(0x20, 1296, 759)]);
    }

    /// resize (D-150): 大きさの読みが壊れている (中身か枠が外側より大きい)、または読めない (8) なら、何も送らない
    #[test]
    fn resize_refuses_implausible_geometry_without_sending() {
        let s = resize_json(r#","width":800,"height":600"#);
        let bad = |f: &dyn Fn(&mut crate::device::WindowGeometry)| {
            let mut w = resize_world(Some(96));
            f(w.geometry.get_mut(&0x20).unwrap());
            w.shared()
        };
        for (why, world) in [
            ("中身が広い", bad(&|g| g.client.w = g.outer.w + 1)),
            ("中身が高い", bad(&|g| g.client.h = g.outer.h + 1)),
            ("枠が広い", bad(&|g| g.frame.w = g.outer.w + 1)),
        ] {
            let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::OsError, "{why}");
            assert!(world.borrow().resize_calls.is_empty(), "{why}");
        }
        let mut w = resize_world(Some(96));
        w.geometry_broken = true;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::OsError);
        assert!(world.borrow().resize_calls.is_empty());
    }

    /// resize (D-150): 題名の帯のある小さな窓 (外側の高さ 69、中身の高さ 30) の正しい読みを、正気の検査が断らない
    #[test]
    fn resize_small_captioned_window_is_not_refused() {
        let mut w = resize_world(Some(96));
        w.geometry
            .insert(0x20, geometry(Rect::new(100, 100, 200, 69), Some(96)));
        assert_eq!(w.geometry[&0x20].client.h, 30);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":300,"height":40"#),
        );
        assert!(r.unwrap().resized[0].exact);
        assert_eq!(world.borrow().resize_calls, vec![(0x20, 316, 79)]);
    }

    /// resize (D-150): 最小化 (focus と同じ判定の場所) と最大化の窓は 7 で断り、元に戻さず何も送らない
    #[test]
    fn resize_refuses_minimized_and_maximized_without_sending() {
        let s = resize_json(r#","width":800,"height":600"#);
        let mut minimized = resize_world(Some(96));
        minimized.top[0].minimized = true;
        let mut maximized = resize_world(Some(96));
        maximized.geometry.get_mut(&0x20).unwrap().maximized = true;
        for (want, w) in [
            (reason::MINIMIZED, minimized),
            (reason::MAXIMIZED, maximized),
        ] {
            let world = w.shared();
            let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{want}");
            assert_eq!(e.kind.exit_code(), 7);
            assert_eq!(e.reason, Some(want));
            assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeWindowState));
            assert_eq!(progress(&e)["executed"], 0, "{want}");
            assert_eq!(progress(&e)["partial"], false, "{want}");
            let w = world.borrow();
            assert!(w.resize_calls.is_empty(), "{want}");
            assert!(
                w.focus_calls.is_empty(),
                "元に戻すために前面にしない: {want}"
            );
        }
        assert_eq!(reason::MAXIMIZED, "maximized");
        assert_eq!(reason::MINIMIZED, "minimized");
    }

    /// resize (D-150、win32-reviewer の指摘): 応答しない窓 (geometry の hung) には要求を置かず 7 (`not_responding`)。
    /// 置いた要求は列に残って後から効き、送り直しと重なるため
    #[test]
    fn resize_refuses_hung_window_without_sending() {
        let s = resize_json(r#","width":800,"height":600"#);
        let mut w = resize_world(Some(96));
        w.geometry.get_mut(&0x20).unwrap().hung = true;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.reason, Some(reason::NOT_RESPONDING));
        assert_eq!(reason::NOT_RESPONDING, "not_responding");
        assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeNotResponding));
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert!(world.borrow().resize_calls.is_empty());
    }

    /// resize (D-150、win32-reviewer の指摘): 探した時点 (`TopWindow`) では最小化でなくても、送る直前の geometry の
    /// 読みで最小化なら 7 (`minimized`) で断り、何も送らない (2 重の確認)
    #[test]
    fn resize_refuses_window_minimized_after_lookup_without_sending() {
        let s = resize_json(r#","width":800,"height":600"#);
        let mut w = resize_world(Some(96));
        assert!(!w.top[0].minimized);
        w.geometry.get_mut(&0x20).unwrap().minimized = true;
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.reason, Some(reason::MINIMIZED));
        assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeWindowState));
        assert_eq!(progress(&e)["executed"], 0);
        assert!(world.borrow().resize_calls.is_empty());
    }

    /// resize (D-150): close と同じ守り。見つからない・設定の deny (クラス)・自分の端末・起動した側は 12
    /// (名指しの候補に入らない。D-139)、管理者権限は 7、無効な窓は 7 (target_disabled)、前面で人が操作中は 10。
    /// どれも大きさの要求を置かない
    #[test]
    fn resize_refuses_missing_denied_disabled_and_active_targets() {
        let s = resize_json(r#","width":800,"height":600"#);
        let world = resize_world(Some(96)).shared();
        let not_found = |e: AppError| {
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
            assert_eq!(e.kind.exit_code(), 12);
            assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeNotFound));
            assert!(
                e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
                "{}",
                e.message
            );
        };
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"resize","process":"notepad.exe","title":"b.txt","width":800,"height":600}"#,
            ),
        );
        not_found(r.unwrap_err());
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        not_found(r.unwrap_err());
        let me = world.borrow().top[0].info.clone();
        let (r, _) = exec_excluding(&world, &policy(ENABLED), &mut StopSet::new(), &s, Some(&me));
        not_found(r.unwrap_err());
        let (r, _) = exec_with(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            None,
            &[me.pid],
        );
        not_found(r.unwrap_err());
        // ダイアログを開いていて無効なウィンドウは、人も縁を掴めないので変えない
        world.borrow_mut().disabled = vec![0x20];
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.reason, Some(reason::TARGET_DISABLED));
        assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeDisabled));
        assert!(
            e.message.ends_with("なので大きさを変えない"),
            "{}",
            e.message
        );
        world.borrow_mut().disabled.clear();
        // 対象が前面で人が操作中なら 10 (close と同じ判定)
        world.borrow_mut().foreground = Some(me.clone());
        world.borrow_mut().idle_ms = 1000;
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeUserActive));
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 1000, "min_idle_ms": 3000}))
        );
        world.borrow_mut().foreground = Some(terminal());
        world.borrow_mut().top[0].info.elevated = Some(true);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.hint.as_deref(), Some(ELEVATED_HINT));
        assert!(
            world.borrow().resize_calls.is_empty(),
            "どの拒否でも要求を置かない"
        );
    }

    /// resize (D-150): 要求を置いた後の読み直しで窓が消えたら、partial を立てたまま 12
    #[test]
    fn resize_window_gone_after_request_is_12_with_partial() {
        let mut w = resize_world(Some(96));
        w.resize_gone = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":800,"height":600"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(
            e.hint
                .as_deref()
                .map(|h| h.ends_with(hint(Hint::ResizeGoneAfterRequest, Surface::Cli))),
            Some(true)
        );
        // partial の前置きと食い違う「変えていない」を含まない
        let h = e.hint.as_deref().unwrap_or_default();
        assert!(!h.contains("変えていない"), "{h}");
        assert!(
            e.message.contains("要求を置いた後に窓が消えた"),
            "{}",
            e.message
        );
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(world.borrow().resize_calls.len(), 1);
    }

    /// resize (D-150): アプリが最小の大きさで止めたら、上限まで読み直して成功のまま exact: false で実際の大きさを返す
    #[test]
    fn resize_reports_not_exact_when_app_clamps() {
        let mut w = resize_world(Some(96));
        w.resize_clamp = Some((1200, 800));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":500,"height":300"#),
        );
        let report = r.unwrap();
        let info = &report.resized[0];
        assert!(!info.exact);
        assert_eq!(
            info.requested,
            Size {
                width: 500,
                height: 300
            }
        );
        assert_eq!((info.client.w, info.client.h), (1184, 761), "実際の大きさ");
        assert_eq!(
            serde_json::to_value(&report).unwrap()["resized"][0]["exact"],
            false
        );
        assert_eq!(world.borrow().resize_calls, vec![(0x20, 516, 339)]);
        let waited = world.borrow().now_ms;
        assert!(
            (RESIZE_SETTLE_MS..RESIZE_SETTLE_MS + 200).contains(&waited),
            "上限まで読み直す: {waited}"
        );
    }

    /// resize (D-150): 届くのを待つ間も停止要因を見る。要求は置いてあるので partial
    #[test]
    fn resize_wait_honors_stop_sources() {
        let mut w = resize_world(Some(96));
        w.resize_ignored = true;
        let world = w.shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(3)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &resize_json(r#","width":800,"height":600"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_eq!(
            world.borrow().resize_calls.len(),
            1,
            "置いた後の待ちで止まった"
        );
        assert_eq!(progress(&e)["partial"], true);
        assert!(
            world.borrow().now_ms < RESIZE_SETTLE_MS,
            "上限より前に止まる"
        );
    }

    /// resize (D-150): 要求を置けなければ 12 (何も変えていない)
    #[test]
    fn resize_fails_with_12_when_request_not_posted() {
        let mut w = resize_world(Some(96));
        w.resize_fails = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &resize_json(r#","width":800,"height":600"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.hint.as_deref(), resize_hint(Hint::ResizeNotFound));
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(world.borrow().resize_calls.len(), 1);
    }

    // --- minimize (D-182) ---

    /// 最小化する対象のメモ帳 (0x20) がある world。前面は端末 (resize_world と同じ)
    fn minimize_world() -> World {
        resize_world(Some(96))
    }

    fn minimize_json(extra: &str) -> Script {
        script(&format!(
            r#"{{"type":"minimize","process":"notepad.exe","title":"a.txt"{extra}}}"#
        ))
    }

    fn minimize_hint(h: Hint) -> Option<&'static str> {
        Some(hint(h, Surface::Cli))
    }

    /// 前面が対象でなければ (端末)、前面を動かさない SW_SHOWMINNOACTIVE を送り、無操作の判定は掛けない
    #[test]
    fn minimize_uses_no_activate_when_target_not_front() {
        let mut w = minimize_world();
        w.idle_ms = 0;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let report = r.unwrap();
        assert!(report.minimized[0].changed && report.minimized[0].reached);
        let w = world.borrow();
        assert_eq!(w.show_calls, vec![(0x20, ShowCmd::MinimizeNoActivate)]);
        assert_eq!(
            w.foreground.as_ref().unwrap().hwnd,
            0x10,
            "前面は端末のまま"
        );
    }

    /// 対象が前面なら、人が操作中は 10 で何も送らない。無操作が足りれば SW_MINIMIZE (人の最小化のボタンと同じ)。
    /// 送る前の前面は 1 回だけ読む (もう最小化で読まずに終わる実行との差。最小化に届かない窓では移った先を読まないので
    /// 差が 1、届けば移った先の 2 回が加わる。D-230)
    #[test]
    fn minimize_front_target_requires_idle_and_uses_minimize() {
        let front_world = |idle_ms: u64| {
            let mut w = minimize_world();
            w.foreground = Some(w.top[0].info.clone());
            w.front_after_minimize = Some(chrome());
            w.idle_ms = idle_ms;
            w.shared()
        };
        let world = front_world(1000);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert_eq!(e.hint.as_deref(), minimize_hint(Hint::MinimizeUserActive));
        assert!(
            e.message
                .contains("が前面にあり、人が操作中なので最小化しない"),
            "{}",
            e.message
        );
        assert!(world.borrow().show_calls.is_empty());
        let world = front_world(60_000);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        assert!(r.unwrap().minimized[0].reached);
        let reads = world.borrow().foreground_calls;
        assert_eq!(world.borrow().show_calls, vec![(0x20, ShowCmd::Minimize)]);
        // 届かない窓では、送る前の読みだけになる
        let world = front_world(60_000);
        world.borrow_mut().show_ignored = true;
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        assert!(!r.unwrap().minimized[0].reached);
        let reads_before_send = world.borrow().foreground_calls;
        // もう最小化の窓では前面を読まずに終わる。その差が minimize の前面の読みの回数
        let world = front_world(60_000);
        world
            .borrow_mut()
            .geometry
            .get_mut(&0x20)
            .unwrap()
            .minimized = true;
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        assert!(!r.unwrap().minimized[0].changed);
        let base = world.borrow().foreground_calls;
        assert_eq!(reads_before_send, base + 1, "送る前の前面は 1 回だけ読む");
        assert_eq!(reads, base + 1 + 2, "移った先は続けて 2 回同じなら終わる");
    }

    /// D-172: minimize も resize と同じ。前面の対象へ type した直後は最小化する
    #[test]
    fn minimize_right_after_own_input_in_same_run_minimizes() {
        let mut w = minimize_world();
        w.foreground = Some(w.top[0].info.clone());
        w.input_resets_idle = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"minimize","process":"notepad.exe","title":"a.txt"}"#,
            ),
        );
        assert!(r.unwrap().minimized[0].reached);
        assert_eq!(world.borrow().show_calls, vec![(0x20, ShowCmd::Minimize)]);
    }

    /// D-172: minimize で、自分の入力の後の wait の間に人が触れたら 10。要求を置かない
    #[test]
    fn minimize_after_own_input_then_human_input_is_10() {
        let mut w = minimize_world();
        w.foreground = Some(w.top[0].info.clone());
        w.input_resets_idle = true;
        let world = w.shared();
        human_input_after_send(&world, 1, 200);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"wait","ms":500},{"type":"minimize","process":"notepad.exe","title":"a.txt"}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(2));
        assert!(
            e.hint
                .as_deref()
                .unwrap()
                .ends_with(minimize_hint(Hint::MinimizeUserActive).unwrap()),
            "{:?}",
            e.hint
        );
        assert!(world.borrow().show_calls.is_empty());
    }

    /// 対象が前面: 呼びは (hwnd, Minimize) の 1 つ。入力は送らず、届いて前面が移れば待たない。結果に changed と reached
    #[test]
    fn minimize_minimizes_allowed_window_without_input() {
        let mut w = minimize_world();
        w.foreground = Some(w.top[0].info.clone());
        w.front_after_minimize = Some(chrome());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let report = r.unwrap();
        assert_eq!(
            report.minimized,
            vec![ShowInfo {
                action_index: 0,
                hwnd: 0x20,
                process: "notepad.exe".into(),
                title: Some("a.txt - メモ帳".into()),
                changed: true,
                reached: true,
                maximized: false,
            }]
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["minimized"][0]["changed"], true);
        assert_eq!(json["minimized"][0]["reached"], true);
        let w = world.borrow();
        assert_eq!(w.show_calls, vec![(0x20, ShowCmd::Minimize)]);
        assert!(w.sent.is_empty(), "入力を送らない: {:?}", w.sent);
        assert!(w.focus_calls.is_empty());
        assert_eq!(
            w.now_ms, STOP_POLL_MS,
            "待つのは移った先を読み直す 1 回だけ"
        );
        drop(w);
        // minimize の無い操作列の出力には minimized を出さない
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"wait","ms":1}"#),
        );
        assert!(
            serde_json::to_value(r.unwrap())
                .unwrap()
                .get("minimized")
                .is_none()
        );
    }

    /// もう最小化の窓には何も送らず成功 (changed: false、reached: true)
    #[test]
    fn minimize_already_minimized_sends_nothing() {
        let mut w = minimize_world();
        w.geometry.get_mut(&0x20).unwrap().minimized = true;
        w.top[0].minimized = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let report = r.unwrap();
        let info = &report.minimized[0];
        assert!(!info.changed);
        assert!(info.reached);
        assert!(world.borrow().show_calls.is_empty(), "送った呼びが 0 回");
        assert_eq!(world.borrow().now_ms, 0);
    }

    /// 最大化の窓も断らずに最小化する。最後の読みの maximized は偽
    #[test]
    fn minimize_maximized_window_is_allowed() {
        let mut w = minimize_world();
        w.geometry.get_mut(&0x20).unwrap().maximized = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let report = r.unwrap();
        assert!(report.minimized[0].changed && report.minimized[0].reached);
        assert!(!report.minimized[0].maximized);
        assert_eq!(world.borrow().show_calls.len(), 1);
    }

    /// 応答しない窓には要求を置かず 7 (`not_responding`)
    #[test]
    fn minimize_refuses_hung_window_without_sending() {
        let mut w = minimize_world();
        w.geometry.get_mut(&0x20).unwrap().hung = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.reason, Some(reason::NOT_RESPONDING));
        assert_eq!(
            e.hint.as_deref(),
            minimize_hint(Hint::MinimizeNotResponding)
        );
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert!(world.borrow().show_calls.is_empty());
    }

    /// resize と同じ守り: 見つからない・設定の deny・自分の端末・起動した側は 12、管理者権限は 7、無効な窓は 7
    /// (target_disabled)、前面で人が操作中は 10。どれも要求を置かない
    #[test]
    fn minimize_refuses_missing_denied_disabled_and_active_targets() {
        let s = minimize_json("");
        let world = minimize_world().shared();
        let not_found = |e: AppError| {
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
            assert_eq!(e.hint.as_deref(), minimize_hint(Hint::MinimizeNotFound));
            assert!(
                e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
                "{}",
                e.message
            );
        };
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"minimize","process":"notepad.exe","title":"b.txt"}"#),
        );
        not_found(r.unwrap_err());
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        not_found(r.unwrap_err());
        let me = world.borrow().top[0].info.clone();
        let (r, _) = exec_excluding(&world, &policy(ENABLED), &mut StopSet::new(), &s, Some(&me));
        not_found(r.unwrap_err());
        let (r, _) = exec_with(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            None,
            &[me.pid],
        );
        not_found(r.unwrap_err());
        world.borrow_mut().disabled = vec![0x20];
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.reason, Some(reason::TARGET_DISABLED));
        assert_eq!(e.hint.as_deref(), minimize_hint(Hint::MinimizeDisabled));
        assert!(e.message.ends_with("なので最小化しない"), "{}", e.message);
        world.borrow_mut().disabled.clear();
        world.borrow_mut().foreground = Some(me.clone());
        world.borrow_mut().idle_ms = 1000;
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive);
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 1000, "min_idle_ms": 3000}))
        );
        world.borrow_mut().foreground = Some(terminal());
        world.borrow_mut().top[0].info.elevated = Some(true);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.hint.as_deref(), Some(ELEVATED_HINT));
        assert!(
            world.borrow().show_calls.is_empty(),
            "どの拒否でも要求を置かない"
        );
    }

    /// 要求を置いた後の読み直しで窓が消えたら、partial を立てたまま 12。要求を置けなければ partial なしの 12
    #[test]
    fn minimize_window_gone_after_request_is_12_with_partial() {
        let mut w = minimize_world();
        w.show_gone = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(
            e.hint
                .as_deref()
                .map(|h| h.ends_with(hint(Hint::MinimizeGoneAfterRequest, Surface::Cli))),
            Some(true)
        );
        let h = e.hint.as_deref().unwrap_or_default();
        assert!(!h.contains("最小化していない"), "{h}");
        assert!(
            e.message.contains("要求を置いた後に窓が消えた"),
            "{}",
            e.message
        );
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(world.borrow().show_calls.len(), 1);
        let mut w = minimize_world();
        w.show_fails = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.hint.as_deref(), minimize_hint(Hint::MinimizeNotFound));
        assert_eq!(progress(&e)["partial"], false);
    }

    /// アプリが拒んだら、上限まで読み直して成功のまま reached: false
    #[test]
    fn minimize_reports_not_reached_when_app_ignores() {
        let mut w = minimize_world();
        w.show_ignored = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        let report = r.unwrap();
        assert!(report.minimized[0].changed);
        assert!(!report.minimized[0].reached);
        assert_eq!(
            serde_json::to_value(&report).unwrap()["minimized"][0]["reached"],
            false
        );
        let waited = world.borrow().now_ms;
        assert!(
            (SHOW_SETTLE_MS..SHOW_SETTLE_MS + 200).contains(&waited),
            "上限まで読み直す: {waited}"
        );
    }

    /// 届くのを待つ間も停止要因を見る。要求は置いてあるので partial
    #[test]
    fn minimize_wait_honors_stop_sources() {
        let mut w = minimize_world();
        w.show_ignored = true;
        let world = w.shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(3)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &minimize_json(""));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_eq!(world.borrow().show_calls.len(), 1);
        assert_eq!(progress(&e)["partial"], true);
        assert!(world.borrow().now_ms < SHOW_SETTLE_MS, "上限より前に止まる");
    }

    /// D-152: 撮影の許可が無ければ、process だけの minimize は成功し、結果の title は null
    #[test]
    fn minimize_hides_title_without_capture() {
        let s = script(r#"{"type":"minimize","process":"notepad.exe"}"#);
        let world = minimize_world().shared();
        let (r, _) = exec(&world, &policy(NO_CAPTURE), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.minimized[0].hwnd, 0x20);
        assert_eq!(report.minimized[0].title, None);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["minimized"][0].get("title"),
            Some(&serde_json::Value::Null),
            "{json}"
        );
        assert!(!json.to_string().contains("メモ帳"), "{json}");
        let world = minimize_world().shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(
            r.unwrap().minimized[0].title.as_deref(),
            Some("a.txt - メモ帳")
        );
    }

    /// minimize だけの操作列でも入力の錠と予告の枠を取る (D-093、D-113。`changes_screen`)
    #[test]
    fn input_lock_and_overlay_taken_for_minimize_only() {
        let world = minimize_world().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &minimize_json(""),
        );
        assert_eq!(r.unwrap().minimized.len(), 1);
        let w = world.borrow();
        assert_eq!(w.lock_try_calls, 1, "minimize だけ");
        assert_eq!(lock_releases(&w), 1);
        assert_eq!(w.shows.len(), 1, "枠を出す");
        assert_eq!(w.releases, vec![0]);
        assert!(w.sent.is_empty());
    }

    // --- restore (D-182) ---

    /// 戻す対象の最小化したメモ帳 (0x20) がある world。前面は端末 (Zed.exe、pid 1。起動した側にするのは `restore_exec`)
    fn restore_world() -> World {
        let mut w = resize_world(Some(96));
        w.geometry.get_mut(&0x20).unwrap().minimized = true;
        w.top[0].minimized = true;
        w.top[0].rect = None;
        w
    }

    fn restore_json(extra: &str) -> Script {
        script(&format!(
            r#"{{"type":"restore","process":"notepad.exe","title":"a.txt"{extra}}}"#
        ))
    }

    fn restore_hint(h: Hint) -> Option<&'static str> {
        Some(hint(h, Surface::Cli))
    }

    /// 端末 (pid 1) を起動した側として実行する
    fn restore_exec(
        world: &Rc<RefCell<World>>,
        p: &Policy,
        s: &Script,
    ) -> Result<RunReport, AppError> {
        exec_with(world, p, &mut StopSet::new(), s, None, &[TERMINAL_PID]).0
    }

    const TERMINAL_PID: u32 = 1;

    /// 前面が起動した側 (端末) なら、SW_SHOWNOACTIVATE を 1 つ送って戻す。前面は変えず、入力も focus も送らない。
    /// 届けば待たない。結果の restored に changed と reached (無ければ出力に出ない)
    #[test]
    fn restore_restores_minimized_window_without_focus_or_input() {
        let world = restore_world().shared();
        let report = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap();
        assert_eq!(
            report.restored,
            vec![ShowInfo {
                action_index: 0,
                hwnd: 0x20,
                process: "notepad.exe".into(),
                title: Some("a.txt - メモ帳".into()),
                changed: true,
                reached: true,
                maximized: false,
            }]
        );
        assert!(report.minimized.is_empty());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["restored"][0]["changed"], true);
        assert_eq!(json["restored"][0]["reached"], true);
        let w = world.borrow();
        assert_eq!(w.show_calls, vec![(0x20, ShowCmd::ShowNoActivate)]);
        assert_eq!(
            w.foreground.as_ref().unwrap().hwnd,
            0x10,
            "前面は端末のまま"
        );
        assert!(w.sent.is_empty(), "入力を送らない: {:?}", w.sent);
        assert!(w.focus_calls.is_empty());
        assert!(w.now_ms < SHOW_SETTLE_MS, "届けば待たない: {}", w.now_ms);
        drop(w);
        // restore の無い操作列の出力には restored を出さない
        let r = restore_exec(
            &world,
            &policy(ENABLED),
            &script(r#"{"type":"wait","ms":1}"#),
        );
        assert!(
            serde_json::to_value(r.unwrap())
                .unwrap()
                .get("restored")
                .is_none()
        );
    }

    /// 前面が対象と同じプロセスの窓 (同じ pid の別の窓) なら、起動した側でなくても戻す
    #[test]
    fn restore_allows_front_of_same_process() {
        let mut w = restore_world();
        let mut sibling = w.top[0].info.clone();
        sibling.hwnd = 0x21;
        sibling.title = "b.txt - メモ帳".into();
        w.foreground = Some(sibling);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &restore_json(""),
        );
        assert!(r.unwrap().restored[0].reached);
        assert_eq!(
            world.borrow().show_calls,
            vec![(0x20, ShowCmd::ShowNoActivate)]
        );
    }

    /// 前面が別のアプリなら送らずに 7 (front_elsewhere)。detail は前面の window (題名なし) と foreground_is_host。
    /// 端末が前面でも起動した側に数えられなければ (D-056 の穴) 同じく断り、foreground_is_host は false
    #[test]
    fn restore_refuses_when_other_app_in_front_without_sending() {
        let mut w = restore_world();
        w.foreground = Some(chrome());
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE));
        assert_eq!(e.hint.as_deref(), restore_hint(Hint::RestoreFrontElsewhere));
        let d = e.detail.clone().unwrap();
        assert_eq!(d["window"]["process"], "chrome.exe", "{d}");
        assert_eq!(d["window"]["hwnd"], 0x11, "{d}");
        assert!(d["window"].get("title").is_none(), "{d}");
        assert_eq!(d["foreground_is_host"], false, "{d}");
        assert!(e.message.contains("chrome.exe"), "{}", e.message);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert!(world.borrow().show_calls.is_empty());
        // 端末が前面でも、起動した側に数えられなければ断る
        let world = restore_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &restore_json(""),
        );
        let e = r.unwrap_err();
        assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE));
        assert_eq!(e.detail.as_ref().unwrap()["window"]["process"], "Zed.exe");
        assert_eq!(e.detail.as_ref().unwrap()["foreground_is_host"], false);
        assert!(world.borrow().show_calls.is_empty());
    }

    /// 前面が無いときも送らずに 7 (front_elsewhere)。detail の window は null
    #[test]
    fn restore_refuses_when_no_foreground_window() {
        let mut w = restore_world();
        w.foreground = None;
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE));
        let d = e.detail.clone().unwrap();
        assert_eq!(d["window"], serde_json::Value::Null, "{d}");
        assert_eq!(d["foreground_is_host"], false, "{d}");
        assert!(world.borrow().show_calls.is_empty());
    }

    /// 同じプロセスに見える窓 (Z 順で前) と最小化の窓があれば、最小化の窓を戻す (D-182)
    #[test]
    fn restore_prefers_minimized_window_among_matches() {
        let mut w = restore_world();
        let shown = top(0x21, "notepad.exe", "b.txt - メモ帳");
        w.top.insert(0, shown);
        w.geometry
            .insert(0x21, geometry(Rect::new(100, 100, 800, 600), Some(96)));
        let world = w.shared();
        let s = script(r#"{"type":"restore","process":"notepad.exe"}"#);
        let report = restore_exec(&world, &policy(ENABLED), &s).unwrap();
        assert_eq!(report.restored[0].hwnd, 0x20);
        assert!(report.restored[0].changed);
        assert_eq!(
            world.borrow().show_calls,
            vec![(0x20, ShowCmd::ShowNoActivate)]
        );
    }

    /// ロック中は 14 で、窓を探さず要求も置かない (前面が読めず front_elsewhere の誤った理由にしない)。
    /// 開始時の判定 (needs_desktop) で断るので、action_index も進み具合も無い
    #[test]
    fn restore_refuses_while_locked_with_14() {
        let mut w = restore_world();
        w.input_desktop = Ok(lock_curtain());
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_desktop_refused(&world, &e, reason::LOCKED);
        let w = world.borrow();
        assert!(w.show_calls.is_empty());
        assert_eq!(w.find_window_calls, 0);
    }

    /// [wait, restore] の途中でロックになれば、restore の直前の判定で 14 (action_index 1)。要求を置かない
    #[test]
    fn restore_after_wait_refuses_when_locked_midway() {
        let mut w = restore_world();
        w.input_desktop_after_reads = Some((1, Ok(InputDesktop::Locked { name: None })));
        let world = w.shared();
        let s = script(
            r#"{"type":"wait","ms":10},{"type":"restore","process":"notepad.exe","title":"a.txt"}"#,
        );
        let e = restore_exec(&world, &policy(ENABLED), &s).unwrap_err();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert_eq!(e.action_index, Some(1));
        let w = world.borrow();
        assert!(w.show_calls.is_empty());
        assert_eq!(w.input_desktop_reads, 2, "開始時と restore の直前");
    }

    /// 最小化でない窓 (最大化を含む) には何も送らず成功 (changed: false、reached: true)。最大化は解かない。
    /// 前面の判定より前なので、前面が別のアプリでも成功する
    #[test]
    fn restore_not_minimized_sends_nothing() {
        let mut w = restore_world();
        w.geometry.get_mut(&0x20).unwrap().minimized = false;
        w.top[0].minimized = false;
        w.foreground = Some(chrome());
        let world = w.shared();
        let report = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap();
        let info = &report.restored[0];
        assert!(!info.changed);
        assert!(info.reached);
        assert!(!info.maximized);
        assert!(world.borrow().show_calls.is_empty(), "送った呼びが 0 回");
        assert_eq!(world.borrow().now_ms, 0);
        // 最大化の窓
        let mut w = restore_world();
        let g = w.geometry.get_mut(&0x20).unwrap();
        g.minimized = false;
        g.maximized = true;
        w.top[0].minimized = false;
        let world = w.shared();
        let report = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap();
        let info = &report.restored[0];
        assert!(!info.changed && info.reached && info.maximized);
        assert!(world.borrow().show_calls.is_empty());
    }

    /// 前面が対象でなくても (端末)、人が操作中なら 10 で送らない。文は前面のことを言わない
    #[test]
    fn restore_requires_idle_even_when_target_not_front() {
        let mut w = restore_world();
        w.idle_ms = 1000;
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.hint.as_deref(), restore_hint(Hint::RestoreUserActive));
        assert!(
            e.message.starts_with("人が操作中なので戻さない"),
            "{}",
            e.message
        );
        assert!(!e.message.contains("前面にあり"), "{}", e.message);
        assert_eq!(
            e.detail.as_deref(),
            Some(&serde_json::json!({"idle_ms": 1000, "min_idle_ms": 3000}))
        );
        assert!(world.borrow().show_calls.is_empty());
    }

    /// D-172: 同じ操作列の自分の入力 (前面の同じアプリへの type) の直後は人の操作に数えず戻す
    #[test]
    fn restore_idle_exempts_own_input_in_same_run() {
        let mut w = restore_world();
        let mut sibling = w.top[0].info.clone();
        sibling.hwnd = 0x21;
        sibling.title = "b.txt - メモ帳".into();
        w.foreground = Some(sibling);
        w.input_resets_idle = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"restore","process":"notepad.exe","title":"a.txt"}"#,
            ),
        );
        assert!(r.unwrap().restored[0].reached);
        assert_eq!(
            world.borrow().show_calls,
            vec![(0x20, ShowCmd::ShowNoActivate)]
        );
    }

    /// minimize と同じ守り: 見つからない・設定の deny・自分の端末・起動した側は 12、管理者権限は 7、無効な窓は 7
    /// (target_disabled)。どれも要求を置かない
    #[test]
    fn restore_refuses_missing_denied_and_disabled_targets() {
        let s = restore_json("");
        let world = restore_world().shared();
        let not_found = |e: AppError| {
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
            assert_eq!(e.hint.as_deref(), restore_hint(Hint::RestoreNotFound));
            assert!(
                e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
                "{}",
                e.message
            );
        };
        let e = restore_exec(
            &world,
            &policy(ENABLED),
            &script(r#"{"type":"restore","process":"notepad.exe","title":"b.txt"}"#),
        )
        .unwrap_err();
        not_found(e);
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"));
        not_found(restore_exec(&world, &p, &s).unwrap_err());
        let me = world.borrow().top[0].info.clone();
        let (r, _) = exec_with(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            Some(&me),
            &[TERMINAL_PID],
        );
        not_found(r.unwrap_err());
        let (r, _) = exec_with(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            None,
            &[TERMINAL_PID, me.pid],
        );
        not_found(r.unwrap_err());
        world.borrow_mut().disabled = vec![0x20];
        let e = restore_exec(&world, &policy(ENABLED), &s).unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.reason, Some(reason::TARGET_DISABLED));
        assert_eq!(e.hint.as_deref(), restore_hint(Hint::RestoreDisabled));
        assert!(e.message.ends_with("なので戻さない"), "{}", e.message);
        world.borrow_mut().disabled.clear();
        world.borrow_mut().top[0].info.elevated = Some(true);
        let e = restore_exec(&world, &policy(ENABLED), &s).unwrap_err();
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.hint.as_deref(), Some(ELEVATED_HINT));
        assert!(
            world.borrow().show_calls.is_empty(),
            "どの拒否でも要求を置かない"
        );
    }

    /// 最大化のまま最小化された窓を戻すと、結果の maximized は真 (モックは最大化に戻す。実機は
    /// `fixture_real_restore_from_maximized`)
    #[test]
    fn restore_reports_maximized_after_restore() {
        let mut w = resize_world(Some(96));
        w.geometry.get_mut(&0x20).unwrap().maximized = true;
        let world = w.shared();
        let s = script(
            r#"{"type":"minimize","process":"notepad.exe"},{"type":"restore","process":"notepad.exe"}"#,
        );
        let report = restore_exec(&world, &policy(ENABLED), &s).unwrap();
        assert!(!report.minimized[0].maximized);
        let r = &report.restored[0];
        assert_eq!(r.action_index, 1);
        assert!(r.changed && r.reached && r.maximized, "{r:?}");
        assert_eq!(
            world.borrow().show_calls,
            vec![
                (0x20, ShowCmd::MinimizeNoActivate),
                (0x20, ShowCmd::ShowNoActivate)
            ]
        );
        // モックは最大化に戻した窓を前面にもする (同じプロセスのフィクスチャの測り。利用者が許した。D-182。
        // メモ帳では移らなかった。D-231。厳しい側の模擬)。ai-cu は入力を送っていない
        let w = world.borrow();
        assert_eq!(w.foreground.as_ref().map(|f| f.hwnd), Some(0x20));
        assert!(w.sent.is_empty());
    }

    /// 応答しない窓には要求を置かず 7 (`not_responding`)
    #[test]
    fn restore_refuses_hung_window_without_sending() {
        let mut w = restore_world();
        w.geometry.get_mut(&0x20).unwrap().hung = true;
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(e.reason, Some(reason::NOT_RESPONDING));
        assert_eq!(e.hint.as_deref(), restore_hint(Hint::RestoreNotResponding));
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert!(world.borrow().show_calls.is_empty());
    }

    /// 要求を置いた後の読み直しで窓が消えたら、partial を立てたまま 12。要求を置けなければ partial なしの 12
    #[test]
    fn restore_window_gone_after_request_is_12_with_partial() {
        let mut w = restore_world();
        w.show_gone = true;
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        let h = e.hint.as_deref().unwrap_or_default();
        assert!(
            h.ends_with(hint(Hint::RestoreGoneAfterRequest, Surface::Cli)),
            "{h}"
        );
        assert!(!h.contains("戻していない"), "{h}");
        assert!(
            e.message.contains("要求を置いた後に窓が消えた"),
            "{}",
            e.message
        );
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(world.borrow().show_calls.len(), 1);
        let mut w = restore_world();
        w.show_fails = true;
        let world = w.shared();
        let e = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.hint.as_deref(), restore_hint(Hint::RestoreNotFound));
        assert_eq!(progress(&e)["partial"], false);
    }

    /// アプリが拒んだら、上限まで読み直して成功のまま reached: false
    #[test]
    fn restore_reports_not_reached_when_app_ignores() {
        let mut w = restore_world();
        w.show_ignored = true;
        let world = w.shared();
        let report = restore_exec(&world, &policy(ENABLED), &restore_json("")).unwrap();
        assert!(report.restored[0].changed);
        assert!(!report.restored[0].reached);
        assert_eq!(
            serde_json::to_value(&report).unwrap()["restored"][0]["reached"],
            false
        );
        let waited = world.borrow().now_ms;
        assert!(
            (SHOW_SETTLE_MS..SHOW_SETTLE_MS + 200).contains(&waited),
            "上限まで読み直す: {waited}"
        );
    }

    /// D-152: 撮影の許可が無ければ、process だけの restore は成功し、結果の title は null
    #[test]
    fn restore_hides_title_without_capture() {
        let s = script(r#"{"type":"restore","process":"notepad.exe"}"#);
        let world = restore_world().shared();
        let report = restore_exec(&world, &policy(NO_CAPTURE), &s).unwrap();
        assert_eq!(report.restored[0].hwnd, 0x20);
        assert_eq!(report.restored[0].title, None);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["restored"][0].get("title"),
            Some(&serde_json::Value::Null),
            "{json}"
        );
        assert!(!json.to_string().contains("メモ帳"), "{json}");
        // 断りの文にも題名を出さない
        let mut w = restore_world();
        w.foreground = Some(chrome());
        let world = w.shared();
        let e = restore_exec(&world, &policy(NO_CAPTURE), &s).unwrap_err();
        assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE));
        assert!(!e.message.contains("メモ帳"), "{}", e.message);
    }

    /// restore だけの操作列でも入力の錠と予告の枠を取る (D-093、D-113。`changes_screen`)
    #[test]
    fn input_lock_and_overlay_taken_for_restore_only() {
        let world = restore_world().shared();
        let r = restore_exec(&world, &notepad_policy(), &restore_json(""));
        assert_eq!(r.unwrap().restored.len(), 1);
        let w = world.borrow();
        assert_eq!(w.lock_try_calls, 1, "restore だけ");
        assert_eq!(lock_releases(&w), 1);
        assert_eq!(w.shows.len(), 1, "枠を出す");
        assert_eq!(w.releases, vec![0]);
        assert!(w.sent.is_empty());
    }

    // --- 自分の minimize で前面が移った後の restore (D-230) ---

    const MIN_A: &str = r#"{"type":"minimize","process":"notepad.exe"}"#;
    const REST_A: &str = r#"{"type":"restore","process":"notepad.exe"}"#;
    const WAIT_500: &str = r#"{"type":"wait","ms":500}"#;

    /// 前面のメモ帳 (0x20) を最小化すると、OS が chrome (端末でも同じアプリでもない) を前面にする world。
    /// 最後の人の入力は時計の 0 で、いまは 10 秒。SendInput も最後の入力に数える
    fn own_minimize_world() -> World {
        let mut w = minimize_world();
        w.foreground = Some(w.top[0].info.clone());
        w.front_after_minimize = Some(chrome());
        w.now_ms = 10_000;
        w.last_input_at_ms = Some(0);
        w.input_resets_idle = true;
        w
    }

    /// 起動した側を端末 (pid 1) にして、持ち越し `carry` を渡して実行する
    fn own_minimize_exec(
        world: &Rc<RefCell<World>>,
        p: &Policy,
        actions: &[&str],
        carry: Option<&mut OwnInputCarry>,
    ) -> Result<RunReport, AppError> {
        exec_carry_hosts(
            world,
            p,
            &actions.join(","),
            carry,
            &mut StopSet::new(),
            &[TERMINAL_PID],
        )
    }

    /// メモ帳を最小化し、記録の入った持ち越しを返す
    fn carry_after_own_minimize(world: &Rc<RefCell<World>>, p: &Policy) -> OwnInputCarry {
        let mut carry = OwnInputCarry::default();
        own_minimize_exec(world, p, &[MIN_A], Some(&mut carry)).unwrap();
        let own = carry.own_minimize.expect("記録がある");
        assert_eq!((own.hwnd, own.front_hwnd), (0x20, 0x11), "{own:?}");
        carry
    }

    /// 7 (front_elsewhere) で断り、戻す要求を置いていない
    fn assert_front_elsewhere(world: &Rc<RefCell<World>>, r: Result<RunReport, AppError>) {
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE), "{e}");
        let w = world.borrow();
        assert!(
            w.show_calls
                .iter()
                .all(|(_, cmd)| *cmd != ShowCmd::ShowNoActivate),
            "{:?}",
            w.show_calls
        );
    }

    /// 同じ操作列の minimize で前面が別のアプリに移っただけなら、続く restore は戻す。前面は移った先のまま
    #[test]
    fn restore_after_own_minimize_in_same_run_restores() {
        let world = own_minimize_world().shared();
        let report = own_minimize_exec(&world, &policy(ENABLED), &[MIN_A, REST_A], None).unwrap();
        assert!(report.minimized[0].reached && report.restored[0].reached);
        let w = world.borrow();
        assert_eq!(
            w.show_calls,
            vec![(0x20, ShowCmd::Minimize), (0x20, ShowCmd::ShowNoActivate)]
        );
        assert_eq!(w.foreground.as_ref().unwrap().hwnd, 0x11, "前面は移った先");
        assert!(w.sent.is_empty() && w.focus_calls.is_empty());
    }

    /// 前の実行 (MCP の前の呼び出し) の minimize の後、人の入力が無ければ時間が空いても戻し、記録は使い終わって消える
    #[test]
    fn restore_after_own_minimize_in_next_run_restores_with_carry() {
        let world = own_minimize_world().shared();
        let mut carry = carry_after_own_minimize(&world, &policy(ENABLED));
        world.borrow_mut().now_ms += 60_000;
        let r = own_minimize_exec(&world, &policy(ENABLED), &[REST_A], Some(&mut carry));
        assert!(r.unwrap().restored[0].reached);
        assert_eq!(world.borrow().foreground.as_ref().unwrap().hwnd, 0x11);
        assert_eq!(carry.own_minimize, None, "{carry:?}");
    }

    /// 持ち越しの無い実行器 (CLI と TUI) は、別々の実行の minimize を覚えない
    #[test]
    fn restore_after_own_minimize_without_carry_is_refused() {
        let world = own_minimize_world().shared();
        own_minimize_exec(&world, &policy(ENABLED), &[MIN_A], None).unwrap();
        let r = own_minimize_exec(&world, &policy(ENABLED), &[REST_A], None);
        assert_front_elsewhere(&world, r);
    }

    /// minimize の後に人の入力があれば、無操作の下限より古くても断る。無操作を見ない設定 (0) でも同じ
    #[test]
    fn restore_after_own_minimize_then_human_input_is_refused() {
        for extra in ["", "[capture]\nmin_idle_ms = 0\n"] {
            let p = policy(&format!("{ENABLED}{extra}"));
            let world = own_minimize_world().shared();
            let mut carry = carry_after_own_minimize(&world, &p);
            {
                let mut w = world.borrow_mut();
                let t = w.now_ms + 1000;
                w.inputs_at_ms.push(t);
                w.now_ms = t + 10_000;
            }
            let r = own_minimize_exec(&world, &p, &[REST_A], Some(&mut carry));
            assert_front_elsewhere(&world, r);
        }
    }

    /// 間に自分の入力 (移った先への type) を挟んでも、人の入力に数えずに戻す
    #[test]
    fn restore_after_own_minimize_and_own_input_restores() {
        let world = own_minimize_world().shared();
        let r = own_minimize_exec(
            &world,
            &policy(ENABLED),
            &[MIN_A, WAIT_500, TYPE_AB, REST_A],
            None,
        );
        assert!(r.unwrap().restored[0].reached);
        assert!(!world.borrow().sent.is_empty());
    }

    /// minimize の後の人の入力は、後に続く自分の束に上書きされても見落とさない
    #[test]
    fn restore_after_own_minimize_human_input_before_own_input_is_refused() {
        let world = own_minimize_world().shared();
        let mut carry = carry_after_own_minimize(&world, &policy(ENABLED));
        {
            let mut w = world.borrow_mut();
            let t = w.now_ms + 1000;
            w.inputs_at_ms.push(t);
            w.now_ms = t + 10_000;
        }
        let r = own_minimize_exec(
            &world,
            &policy(ENABLED),
            &[TYPE_AB, REST_A],
            Some(&mut carry),
        );
        assert_eq!(r.as_ref().unwrap_err().action_index, Some(1));
        assert_front_elsewhere(&world, r);
        assert!(!world.borrow().sent.is_empty(), "入力は止めない");
        assert_eq!(carry.own_minimize, None);
    }

    /// 最大化の窓も同じ条件で戻す (本人が決めた)。モックは前面にもする (同じプロセスのフィクスチャの測り。メモ帳では
    /// 移らなかった。D-231。厳しい側の模擬)
    #[test]
    fn restore_after_own_minimize_of_maximized_window_restores() {
        let mut w = own_minimize_world();
        w.geometry.get_mut(&0x20).unwrap().maximized = true;
        let world = w.shared();
        let report = own_minimize_exec(&world, &policy(ENABLED), &[MIN_A, REST_A], None).unwrap();
        let r = &report.restored[0];
        assert!(r.reached && r.maximized, "{r:?}");
        assert_eq!(world.borrow().foreground.as_ref().unwrap().hwnd, 0x20);
    }

    /// 前面が移った先から替わっていれば断る (同じアプリの別の窓、hwnd が同じで別のプロセス)
    #[test]
    fn restore_after_own_minimize_and_front_changed_is_refused() {
        for front in [other("chrome.exe", 0x12, 2), other("x.exe", 0x11, 3)] {
            let world = own_minimize_world().shared();
            let mut carry = carry_after_own_minimize(&world, &policy(ENABLED));
            world.borrow_mut().foreground = Some(front);
            let r = own_minimize_exec(&world, &policy(ENABLED), &[REST_A], Some(&mut carry));
            assert_front_elsewhere(&world, r);
        }
    }

    /// 自分が最小化したのとは別の最小化の窓は戻さない
    #[test]
    fn restore_of_another_window_after_own_minimize_is_refused() {
        let mut w = own_minimize_world();
        let mut paint = top(0x30, "mspaint.exe", "絵");
        paint.info.pid = 9;
        paint.minimized = true;
        paint.rect = None;
        w.top.push(paint);
        let mut g = geometry(Rect::new(200, 200, 800, 600), Some(96));
        g.minimized = true;
        w.geometry.insert(0x30, g);
        let world = w.shared();
        let r = own_minimize_exec(
            &world,
            &policy(ENABLED),
            &[MIN_A, r#"{"type":"restore","process":"mspaint.exe"}"#],
            None,
        );
        assert_front_elsewhere(&world, r);
    }

    /// 前面でない窓の最小化は前面を移さないので、記録を作らない。前面は人が選んだ別のアプリなので断る
    #[test]
    fn restore_after_background_minimize_is_refused() {
        let mut w = own_minimize_world();
        w.foreground = Some(chrome());
        let world = w.shared();
        let r = own_minimize_exec(&world, &policy(ENABLED), &[MIN_A, REST_A], None);
        assert_front_elsewhere(&world, r);
        assert_eq!(
            world.borrow().show_calls,
            vec![(0x20, ShowCmd::MinimizeNoActivate)]
        );
    }

    /// 無操作が読めなければ、人の入力が無いと確かめられないので断る
    #[test]
    fn restore_after_own_minimize_idle_unreadable_is_refused() {
        let world = own_minimize_world().shared();
        let mut carry = carry_after_own_minimize(&world, &policy(ENABLED));
        world.borrow_mut().idle_ms_err = Some(BackendError::Os("GetLastInputInfo".into()));
        let r = own_minimize_exec(&world, &policy(ENABLED), &[REST_A], Some(&mut carry));
        assert_front_elsewhere(&world, r);
    }

    /// 最小化の後の前面が読めなくても minimize は成功で、記録は作らない
    #[test]
    fn minimize_front_read_failure_keeps_success() {
        let mut w = own_minimize_world();
        w.foreground_err_after_minimize = Some(BackendError::Os("GetForegroundWindow".into()));
        let world = w.shared();
        let mut carry = OwnInputCarry::default();
        let r = own_minimize_exec(&world, &policy(ENABLED), &[MIN_A], Some(&mut carry));
        assert!(r.unwrap().minimized[0].reached);
        assert!(world.borrow().foreground_err.is_some(), "読みは失敗する");
        assert_eq!(carry.own_minimize, None);
    }

    /// 前面が対象のまま動かなければ、`FRONT_MOVE_WAIT_MS` まで待ち、記録なしで成功する
    #[test]
    fn minimize_waits_for_front_to_settle_within_budget() {
        let mut w = own_minimize_world();
        w.front_after_minimize = None;
        let start = w.now_ms;
        let world = w.shared();
        let mut carry = OwnInputCarry::default();
        let r = own_minimize_exec(&world, &policy(ENABLED), &[MIN_A], Some(&mut carry));
        assert!(r.unwrap().minimized[0].reached);
        assert_eq!(carry.own_minimize, None);
        let waited = world.borrow().now_ms - start;
        assert!(
            (FRONT_MOVE_WAIT_MS..SHOW_SETTLE_MS).contains(&waited),
            "{waited}"
        );
    }

    /// 前面の移りの途中の窓は覚えず、続けて 2 回同じに読めた窓を移った先にする
    #[test]
    fn minimize_remembers_front_only_after_two_same_reads() {
        // 移った先の 2 回の読みが、実行の最後の前面の読み
        let world = own_minimize_world().shared();
        carry_after_own_minimize(&world, &policy(ENABLED));
        let reads = world.borrow().foreground_calls;
        let mut w = own_minimize_world();
        w.foreground_after_reads = Some((reads - 1, Some(other("x.exe", 0x13, 3))));
        let world = w.shared();
        let mut carry = OwnInputCarry::default();
        own_minimize_exec(&world, &policy(ENABLED), &[MIN_A], Some(&mut carry)).unwrap();
        let own = carry.own_minimize.unwrap();
        assert_eq!((own.front_hwnd, own.front_pid), (0x13, 3));
        assert_eq!(world.borrow().foreground_calls, reads + 1);
    }

    /// 人か停止の仕組みに止められた実行の後は、前の実行の記録を残さない
    #[test]
    fn own_minimize_dropped_after_stopped_run() {
        let world = own_minimize_world().shared();
        let mut carry = carry_after_own_minimize(&world, &policy(ENABLED));
        assert!(carry.own_minimize.is_some());
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let e = exec_carry_stops(
            &world,
            &policy(ENABLED),
            WAIT_500,
            Some(&mut carry),
            &mut stops,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(carry.own_minimize, None);
    }

    fn exec_on(
        world: &Rc<RefCell<World>>,
        stops: &mut StopSet,
        s: &Script,
        host_pids: &[u32],
        surface: Surface,
    ) -> Result<RunReport, AppError> {
        exec_on_with(world, &policy(ENABLED), stops, s, host_pids, surface)
    }

    /// `exec_on` の設定を渡せる形 (D-152 の撮影の許可が無い設定で補助の経路を通すため)
    fn exec_on_with(
        world: &Rc<RefCell<World>>,
        p: &Policy,
        stops: &mut StopSet,
        s: &Script,
        host_pids: &[u32],
        surface: Surface,
    ) -> Result<RunReport, AppError> {
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        Executor {
            policy: p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops,
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute_on(s, &opts(None, host_pids, surface))
    }

    /// focus が断られた world (対象はメモ帳、前面は `fg`)
    fn refused_world(fg: Option<WindowInfo>) -> Rc<RefCell<World>> {
        let mut w = World::new();
        w.foreground = fg;
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.focus_accepts = false;
        w.shared()
    }

    /// 前面が ai-cu を起動した側 (ホスト) なのに断られた (D-056): 前面が別のアプリとは言わず、
    /// reason と detail で分かるようにする。呼ぶのは 1 回、何も送らない。次の手の文は呼ばれ方で選ぶ
    #[test]
    fn focus_refused_with_host_in_front_reports_refused_host_front() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"a"}"#);
        for surface in [Surface::Cli, Surface::Mcp] {
            let world = refused_world(Some(terminal()));
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], surface).unwrap_err();
            assert_eq!(e.kind, ErrorKind::FocusFailed);
            assert_eq!(e.kind.exit_code(), 11);
            assert_eq!(e.action_index, Some(0));
            assert_eq!(e.reason, Some(reason::REFUSED_HOST_FRONT));
            let d = e.detail.clone().expect("detail");
            assert_eq!(d["set_foreground"], 0);
            assert_eq!(d["foreground_process"], "Zed.exe");
            assert_eq!(d["foreground_is_host"], true);
            assert!(d.get("title").is_none(), "題名は入れない: {d}");
            assert!(!e.message.contains("人が別のアプリ"), "{}", e.message);
            assert!(!e.message.contains("前面が別のアプリ"), "{}", e.message);
            assert!(e.message.contains("起動した側"), "{}", e.message);
            assert!(e.message.contains("SetForegroundWindow=0"), "{}", e.message);
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::FocusHostFront, surface)),
                "{surface:?}"
            );
            let w = world.borrow();
            assert_eq!(w.focus_calls, vec![0x20], "繰り返さない");
            assert!(w.sent.is_empty());
        }
    }

    /// 前面がホスト以外のアプリなら refused_other_app。message は前面 (キーの届く窓) と見た目の一番手前を区別し、
    /// 人が使っているとは言い切らない (前面のまま置かれている場合も含める)。CLI の hint は FOCUS_REFUSED_HINT の
    /// まま (D-056 の固定)。MCP の hint は人に対象の窓を 1 回クリックしてもらい、AI 自身には click させない (D-156)
    #[test]
    fn focus_refused_with_other_app_keeps_focus_refused_hint() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let world = refused_world(Some(chrome()));
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP));
        assert_eq!(e.hint.as_deref(), Some(FOCUS_REFUSED_HINT));
        for part in [
            "chrome.exe",
            "前面 (キーの届く窓)",
            "一番手前に見えていても",
            "人が使っている",
            "前面のまま置かれている",
        ] {
            assert!(e.message.contains(part), "{part}: {}", e.message);
        }
        assert!(
            !e.message.contains("人が別のアプリを使っている"),
            "{}",
            e.message
        );
        let d = e.detail.clone().expect("detail");
        assert_eq!(d["set_foreground"], 0);
        assert_eq!(d["foreground_process"], "chrome.exe");
        assert_eq!(d["foreground_is_host"], false);
        // MCP では道具の名前で書いた文
        let world = refused_world(Some(chrome()));
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP));
        let h = hint(Hint::FocusRefused, Surface::Mcp);
        assert_eq!(e.hint.as_deref(), Some(h));
        for part in [
            "1 回クリック",
            "人が使っている",
            "前面のまま置かれている",
            "一番手前に見えていても",
            "click、他のツールで前面にしようとしない",
            "foreground: true",
        ] {
            assert!(h.contains(part), "{part}: {h}");
        }
    }

    /// 前面が端末のアプリ (ホストでない) なら、reason は refused_other_app のまま、message と MCP の hint が
    /// 既定のターミナルが開いた対象自身のコンソールの窓のことがあると言い、起こし直しの手を言う。
    /// CLI の hint は FOCUS_REFUSED_HINT のまま (D-056 の固定)。判定は名前の大文字小文字を問わない完全一致 (D-159)
    #[test]
    fn focus_refused_with_console_host_in_front_suggests_no_new_window() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        for exe in [
            "WindowsTerminal.exe",
            "windowsterminal.exe",
            "OpenConsole.exe",
            "conhost.exe",
        ] {
            let world = refused_world(Some(other(exe, 0x12, 3)));
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
            assert_eq!(e.kind, ErrorKind::FocusFailed, "{exe}");
            assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP), "{exe}");
            assert_eq!(e.hint.as_deref(), Some(FOCUS_REFUSED_HINT), "{exe}");
            for part in [
                exe,
                "既定のターミナル",
                "-NoNewWindow",
                "一番手前に見えていても",
            ] {
                assert!(e.message.contains(part), "{part}: {}", e.message);
            }
            let d = e.detail.clone().expect("detail");
            assert_eq!(d["foreground_process"], exe);
            assert_eq!(d["foreground_is_host"], false);
            assert_eq!(world.borrow().focus_calls, vec![0x20], "繰り返さない");
            let world = refused_world(Some(other(exe, 0x12, 3)));
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
            assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP), "{exe}");
            assert!(e.message.contains("-NoNewWindow"), "{}", e.message);
            let h = hint(Hint::FocusRefusedConsole, Surface::Mcp);
            assert_eq!(e.hint.as_deref(), Some(h), "{exe}");
        }
        let h = hint(Hint::FocusRefusedConsole, Surface::Mcp);
        for part in [
            "-NoNewWindow",
            "1 回クリック",
            "foreground: true",
            "click、他のツールで前面にしようとしない",
            "一番手前に見えていても",
            "人が使っている",
            "前面のまま置かれている",
            "起動した側としては見つかっていない",
        ] {
            assert!(h.contains(part), "{part}: {h}");
        }
        assert!(!h.contains("起動した側ではない"), "{h}");
    }

    /// 名前が端末を含むだけの別物は端末と見なさない (完全一致。D-159)
    #[test]
    fn focus_refused_with_console_like_name_keeps_focus_refused_hint() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let fg = other("WindowsTerminalHelper.exe", 0x12, 3);
        let world = refused_world(Some(fg.clone()));
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
        assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP));
        assert!(!e.message.contains("-NoNewWindow"), "{}", e.message);
        assert!(!e.message.contains("既定のターミナル"), "{}", e.message);
        let world = refused_world(Some(fg));
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::FocusRefused, Surface::Mcp))
        );
    }

    /// 前面の端末がホスト (ai-cu を起動した側) なら refused_host_front のまま、端末の文は出ない (D-159)
    #[test]
    fn focus_refused_with_console_host_as_host_stays_host_front() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        for surface in [Surface::Cli, Surface::Mcp] {
            let world = refused_world(Some(other("WindowsTerminal.exe", 0x12, 1)));
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], surface).unwrap_err();
            assert_eq!(e.reason, Some(reason::REFUSED_HOST_FRONT), "{surface:?}");
            assert!(!e.message.contains("-NoNewWindow"), "{}", e.message);
            assert!(!e.message.contains("既定のターミナル"), "{}", e.message);
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::FocusHostFront, surface)),
                "{surface:?}"
            );
        }
    }

    /// 前面が無い (または pid が読めない) なら refused_unknown。人のせいと断定しない
    #[test]
    fn focus_refused_without_foreground_reports_refused_unknown() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let mut unreadable = chrome();
        unreadable.pid = 0;
        unreadable.process = String::new();
        for fg in [None, Some(unreadable)] {
            let world = refused_world(fg.clone());
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
            assert_eq!(e.kind, ErrorKind::FocusFailed, "{fg:?}");
            assert_eq!(e.reason, Some(reason::REFUSED_UNKNOWN), "{fg:?}");
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::FocusRefusedUnknown, Surface::Cli))
            );
            assert!(!e.message.contains("人が別のアプリ"), "{}", e.message);
            let d = e.detail.clone().expect("detail");
            assert_eq!(d["set_foreground"], 0);
            assert!(d["foreground_process"].is_null(), "{d}");
            assert_eq!(d["foreground_is_host"], false);
            assert_eq!(world.borrow().focus_calls, vec![0x20]);
        }
    }

    /// 断られた後に前面を読めなくても 8 (OS のエラー) にせず、11 の `refused_unknown` にする (D-056。既に失敗の経路)
    #[test]
    fn focus_refused_with_unreadable_foreground_reports_refused_unknown() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let world = refused_world(Some(terminal()));
        // 断られた直後の確かめ (reached) は読め、その後の理由の分類で読めない (間に前面が消えた、など)
        world.borrow_mut().foreground_reads_after_focus = Some(1);
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert_eq!(e.reason, Some(reason::REFUSED_UNKNOWN));
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::FocusRefusedUnknown, Surface::Mcp))
        );
        let d = e.detail.clone().expect("detail");
        assert!(d["foreground_process"].is_null(), "{d}");
        assert_eq!(d["foreground_is_host"], false);
        assert_eq!(world.borrow().focus_calls, vec![0x20]);
    }

    /// 前面がホストで断られた MCP の focus は、補助プロセスに 1 回だけ頼み (D-057)、前面になれば成功。続くキーも届く。
    /// 自分の SetForegroundWindow も 1 回だけ
    #[test]
    fn focus_helper_brings_target_front_when_refused_with_host_in_front_on_mcp() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"a"}"#);
        let world = refused_world(Some(terminal()));
        world.borrow_mut().helper = HelperOutcome::Accepted;
        let report = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap();
        assert_eq!(report.executed, 2);
        assert_eq!(report.focused.len(), 1);
        assert_eq!(report.focused[0].hwnd, 0x20);
        assert!(report.focused[0].helper, "補助で前面にしたことを結果に出す");
        let v = serde_json::to_value(&report.focused[0]).unwrap();
        assert_eq!(v["helper"], true, "出力の JSON にも出す: {v}");
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x20], "自分では 1 回だけ");
        assert_eq!(w.helper_calls, vec![0x20], "補助も 1 回だけ");
        assert_eq!(w.foreground.as_ref().unwrap().hwnd, 0x20);
        assert_eq!(w.sent.len(), 1, "focus 自体は何も送らない: {:?}", w.sent);
    }

    /// 補助も断られた (0)、時間切れ、起動に失敗: 今の分類のまま 11 の refused_host_front。detail に補助の結果を足す。
    /// 補助を繰り返さず、何も送らない
    #[test]
    fn focus_helper_failure_keeps_refused_host_front_with_helper_detail() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"a"}"#);
        for (outcome, label) in [
            (HelperOutcome::Refused, "refused"),
            (HelperOutcome::TimedOut, "timeout"),
            (HelperOutcome::Failed("起動できない".into()), "failed"),
        ] {
            let world = refused_world(Some(terminal()));
            world.borrow_mut().helper = outcome;
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
            assert_eq!(e.kind, ErrorKind::FocusFailed, "{label}");
            assert_eq!(e.action_index, Some(0));
            assert_eq!(e.reason, Some(reason::REFUSED_HOST_FRONT), "{label}");
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::FocusHostFront, Surface::Mcp))
            );
            let d = e.detail.clone().expect("detail");
            assert_eq!(d["set_foreground"], 0);
            assert_eq!(d["foreground_is_host"], true);
            assert_eq!(d["helper"], true, "{d}");
            assert_eq!(d["helper_result"], label, "{d}");
            // 補助が起動できないなどの理由は捨てない (failed のときだけ)
            if label == "failed" {
                assert_eq!(d["helper_error"], "起動できない", "{d}");
                assert!(e.message.contains("failed: 起動できない"), "{}", e.message);
            } else {
                assert!(d["helper_error"].is_null(), "{d}");
            }
            let w = world.borrow();
            assert_eq!(w.focus_calls, vec![0x20]);
            assert_eq!(w.helper_calls, vec![0x20], "{label}");
            assert!(w.sent.is_empty());
        }
    }

    /// 補助の間に対象が閉じられたら、断られた扱いにせず closed にする (人に「前面に出して」と頼ませない)
    #[test]
    fn focus_target_closed_during_helper_reports_closed() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        for outcome in [
            HelperOutcome::Accepted,
            HelperOutcome::Failed("exit 2".into()),
        ] {
            let world = refused_world(Some(terminal()));
            {
                let mut w = world.borrow_mut();
                w.helper = outcome.clone();
                w.helper_closes = true;
            }
            let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
            assert_eq!(e.kind, ErrorKind::FocusFailed, "{outcome:?}");
            assert_eq!(e.reason, Some(reason::CLOSED), "{outcome:?}");
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::FocusNotFound, Surface::Mcp))
            );
            let d = e.detail.clone().expect("detail");
            assert_eq!(d["helper"], true, "{d}");
            assert_eq!(d["helper_result"], outcome.label(), "{d}");
            assert_eq!(world.borrow().helper_calls, vec![0x20]);
        }
    }

    /// 補助が 1 を返しても前面にならなければ (点滅だけ)、短く待ってから 11。補助を使ったことは detail で分かる
    #[test]
    fn focus_helper_accepted_but_not_reached_fails_after_bounded_wait() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let world = refused_world(Some(terminal()));
        {
            let mut w = world.borrow_mut();
            w.helper = HelperOutcome::Accepted;
            w.helper_no_effect = true;
        }
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.reason, Some(reason::REFUSED_HOST_FRONT));
        let d = e.detail.clone().expect("detail");
        assert_eq!(d["helper"], true);
        assert_eq!(d["helper_result"], "accepted");
        let w = world.borrow();
        assert_eq!(w.helper_calls, vec![0x20]);
        assert!(w.now_ms >= FOCUS_SETTLE_MS, "{}", w.now_ms);
        assert!(
            w.now_ms <= FOCUS_SETTLE_MS + STOP_POLL_MS,
            "上限を超えて待たない: {}",
            w.now_ms
        );
    }

    /// 補助を使うのは、MCP で、自分の呼び出しが断られ (0)、前面がホストのときだけ。前面が別のアプリ、前面が
    /// 読めない、CLI (TUI も同じ)、自分の呼び出しが 1 を返したときは起動しない。使わなかったことも detail で分かる
    #[test]
    fn focus_helper_not_spawned_unless_mcp_refused_with_host_in_front() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        // 前面が別のアプリ (人が使っている): 補助は前面ロックの抜け道にしない
        let world = refused_world(Some(chrome()));
        world.borrow_mut().helper = HelperOutcome::Accepted;
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP));
        let d = e.detail.clone().expect("detail");
        assert_eq!(d["helper"], false, "{d}");
        assert!(d["helper_result"].is_null(), "{d}");
        assert!(world.borrow().helper_calls.is_empty());
        // 前面が無い
        let world = refused_world(None);
        world.borrow_mut().helper = HelperOutcome::Accepted;
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.reason, Some(reason::REFUSED_UNKNOWN));
        assert!(world.borrow().helper_calls.is_empty());
        // CLI は都度起動なので、直接の呼び出しで足りる (補助を使わない)
        let world = refused_world(Some(terminal()));
        world.borrow_mut().helper = HelperOutcome::Accepted;
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
        assert_eq!(e.reason, Some(reason::REFUSED_HOST_FRONT));
        assert_eq!(e.detail.clone().expect("detail")["helper"], false);
        assert!(world.borrow().helper_calls.is_empty());
        // 自分の呼び出しが 1 を返した (前面にならなかった) ときも使わない
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.focus_no_effect = true;
        w.helper = HelperOutcome::Accepted;
        let world = w.shared();
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert!(world.borrow().helper_calls.is_empty());
    }

    /// 補助を起動する前にも停止要因 (取り消し、マウス、目印、期限) を見る。止まっていれば起動しない
    #[test]
    fn focus_helper_not_spawned_after_stop() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let world = refused_world(Some(terminal()));
        world.borrow_mut().helper = HelperOutcome::Accepted;
        // 1 回目の poll (操作の前) は通し、補助の前の 2 回目で止める
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let e = exec_on(&world, &mut stops, &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert!(world.borrow().helper_calls.is_empty());
    }

    /// 隠れたウィンドウの撮影 (7) とクリックの点の下のガード (7) も、MCP では道具の名前の文になる。判定は変わらない
    #[test]
    fn capture_and_mouse_guard_hints_follow_surface() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        w.windows_at = vec![(Rect::new(100, 100, 300, 200), chrome())];
        w.foreground = Some(chrome());
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let shot =
            script(r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}}"#);
        let click = script(r#"{"type":"click","x":150,"y":150}"#);
        for surface in [Surface::Cli, Surface::Mcp] {
            for (s, h) in [(&shot, Hint::CaptureOccluded), (&click, Hint::MouseGuard)] {
                let mut sink = MockSink(world.clone());
                let desktop = MockDesktop(world.clone());
                let mut clock = MockClock(world.clone());
                let mut images = MemoryImages::default();
                let e = Executor {
                    policy: &p,
                    sink: &mut sink,
                    desktop: &desktop,
                    clock: &mut clock,
                    stops: &mut StopSet::new(),
                    images: &mut images,
                    indicator: &mut MockIndicator(world.clone()),
                    input_lock: &mut MockInputLock(world.clone()),
                    carry: None,
                }
                .execute_on(s, &opts(None, &[1], surface))
                .unwrap_err();
                assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{h:?} {surface:?}");
                assert_eq!(
                    e.hint.as_deref(),
                    Some(hint(h, surface)),
                    "{h:?} {surface:?}"
                );
                assert!(images.written.is_empty());
            }
        }
        assert!(world.borrow().sent.is_empty());
    }

    /// 見つからない、最小化、閉じられた、にも reason が付く。終了コードと次の手 (CLI) は変わらない
    #[test]
    fn focus_existing_paths_carry_reason() {
        let s = script(r#"{"type":"focus","process":"notepad.exe","title":"a.txt"}"#);
        // 見つからない
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "b.txt")];
        let e = exec_on(&w.shared(), &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
        assert_eq!(
            (e.kind.exit_code(), e.reason),
            (11, Some(reason::NOT_FOUND))
        );
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        // 最小化
        let mut w = World::new();
        w.foreground = Some(terminal());
        let mut np = top(0x20, "notepad.exe", "a.txt");
        np.minimized = true;
        np.rect = None;
        w.top = vec![np];
        let e = exec_on(&w.shared(), &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
        assert_eq!(
            (e.kind.exit_code(), e.reason),
            (11, Some(reason::MINIMIZED))
        );
        assert_eq!(e.hint.as_deref(), Some(FOCUS_MINIMIZED_HINT));
        // 閉じられた
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.focus_closes = true;
        let world = w.shared();
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Cli).unwrap_err();
        assert_eq!((e.kind.exit_code(), e.reason), (11, Some(reason::CLOSED)));
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        assert!(world.borrow().sent.is_empty());
        // MCP では、見つからないときの次の手に CLI の書き方を出さない
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "b.txt")];
        let e = exec_on(&w.shared(), &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.reason, Some(reason::NOT_FOUND));
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::FocusNotFound, Surface::Mcp))
        );
    }

    /// 受け付けられても前面にならず、前面はホストのまま: 待ちの上限と停止要因はそのままで、refused_host_front
    #[test]
    fn focus_accepted_but_not_reached_with_host_front_waits_then_host_hint() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a")];
        w.focus_no_effect = true;
        let world = w.shared();
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed);
        assert_eq!(e.reason, Some(reason::REFUSED_HOST_FRONT));
        assert!(e.message.contains("SetForegroundWindow=1"), "{}", e.message);
        assert_eq!(e.detail.as_ref().unwrap()["set_foreground"], 1);
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::FocusHostFront, Surface::Mcp))
        );
        {
            let w = world.borrow();
            assert_eq!(w.focus_calls, vec![0x20]);
            assert!(w.now_ms >= FOCUS_SETTLE_MS, "{}", w.now_ms);
            assert!(w.now_ms <= FOCUS_SETTLE_MS + STOP_POLL_MS, "{}", w.now_ms);
        }
        // 待ちの間の停止要因も今までどおり
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let e = exec_on(&world, &mut stops, &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
    }

    /// フォアグラウンドガードの次の手も呼ばれ方で選ぶ。判定と送るものは変わらない
    #[test]
    fn guard_hints_follow_surface_without_changing_decisions() {
        let mut w = World::new();
        w.foreground = Some(chrome());
        let world = w.shared();
        let s = script(r#"{"type":"key","keys":"a"}"#);
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        for (surface, expected) in [
            (Surface::Cli, KEYBOARD_GUARD_HINT),
            (Surface::Mcp, hint(Hint::KeyboardGuard, Surface::Mcp)),
        ] {
            let mut sink = MockSink(world.clone());
            let desktop = MockDesktop(world.clone());
            let mut clock = MockClock(world.clone());
            let mut images = MemoryImages::default();
            let e = Executor {
                policy: &p,
                sink: &mut sink,
                desktop: &desktop,
                clock: &mut clock,
                stops: &mut StopSet::new(),
                images: &mut images,
                indicator: &mut MockIndicator(world.clone()),
                input_lock: &mut MockInputLock(world.clone()),
                carry: None,
            }
            .execute_on(&s, &opts(None, &[], surface))
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard);
            assert_eq!(e.hint.as_deref(), Some(expected), "{surface:?}");
            assert_eq!(e.reason, None);
        }
        assert!(world.borrow().sent.is_empty());
        // ホストのウィンドウ
        world.borrow_mut().foreground = Some(terminal());
        let e = exec_on(&world, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap_err();
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::HostWindow, Surface::Mcp))
        );
        assert!(world.borrow().sent.is_empty());
    }

    #[test]
    fn forbid_real_input_backend_refusal_maps_to_exit_9() {
        let mut w = World::new();
        w.refuse = Some(BackendError::Forbidden("dev".into()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":1,"y":1}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForbiddenDevEnv);
        assert_eq!(e.kind.exit_code(), 9);
    }

    #[test]
    fn run_rejects_points_outside_screen_before_sending() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":-5,"y":1}"#),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::InvalidScript);
        assert!(world.borrow().sent.is_empty());
    }

    /// screenshot の window (D-053): 撮る直前に find_window で矩形を解き、結果に window を出す。
    /// 見つからない / 最小化 / 画面と交わらないは 12 で何も撮らない。許可されないクラスは 4。はみ出す分は切り詰める
    #[test]
    fn screenshot_window_resolves_rect_at_capture_time() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let mut w = World::new();
        // 矩形の中はどこも対象自身 (隠れていない)
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let s =
            script(r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}}"#);
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.executed, 1);
        let shot = &report.screenshots[0];
        assert_eq!(
            (shot.x, shot.y, shot.width, shot.height),
            (100, 100, 800, 600)
        );
        assert_eq!(
            shot.window
                .as_ref()
                .map(|w| (w.hwnd, w.process.as_str(), w.title.as_str())),
            Some((0x20, "Notepad.exe", "a.txt - メモ帳"))
        );
        assert_eq!(images.written.len(), 1);
        // 許可されていないプロセスは検証で 4 (allow.processes)。許可されたプロセスで一致する窓が無ければ 12
        let other =
            script(r#"{"type":"screenshot","path":"a.png","window":{"process":"chrome.exe"}}"#);
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &other);
        assert_eq!(r.unwrap_err().kind, ErrorKind::PolicyDenied);
        let missing = script(
            r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe","title":"zzz"}}"#,
        );
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &missing);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.action_index, Some(0));
        assert!(e.message.contains("zzz"), "{}", e.message);
        assert!(images.written.is_empty(), "何も撮らない");
        {
            let mut w = world.borrow_mut();
            w.top[0].minimized = true;
            w.top[0].rect = None;
        }
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert!(e.message.contains("最小化"), "{}", e.message);
        {
            let mut w = world.borrow_mut();
            w.top[0].minimized = false;
            w.top[0].rect = Some(Rect::new(3800, 2100, 800, 600));
        }
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let report = r.unwrap();
        let shot = &report.screenshots[0];
        assert_eq!(
            (shot.x, shot.y, shot.width, shot.height),
            (3800, 2100, 40, 60),
            "画面からはみ出す分は切り詰める"
        );
        world.borrow_mut().top[0].rect = Some(Rect::new(-900, 0, 800, 600));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        assert_eq!(
            r.unwrap_err().kind,
            ErrorKind::WindowNotFound,
            "画面と交わらない"
        );
        world.borrow_mut().top[0].rect = Some(Rect::new(100, 100, 800, 600));
        let denied_class = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nclasses=[\"TargetClass\"]\n"
        ));
        // クラスで断られる窓は名指しの候補に入らない (D-139。無いときと同じ 12)
        let (r, images) = exec(&world, &denied_class, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(
            e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
            "{}",
            e.message
        );
        assert!(images.written.is_empty());
    }

    /// 対象が他のウィンドウに隠れていれば撮らない (D-053 の追記): 矩形の撮影には上に重なるウィンドウの中身が
    /// 写り込む (deny の端末など)。7 で「先に focus」。対象に所有されたダイアログが重なっているのは対象の一部なので撮る
    #[test]
    fn screenshot_window_refuses_when_covered_by_another_window() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        // 左上の一角に Chrome が重なっている
        w.windows_at = vec![(Rect::new(100, 100, 300, 200), chrome())];
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let s =
            script(r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}}"#);
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert!(e.message.contains("chrome.exe"), "{}", e.message);
        assert!(e.message.contains("隠れている"), "{}", e.message);
        assert!(e.hint().contains("focus"), "{}", e.hint());
        assert!(images.written.is_empty(), "何も撮らない");
        let mut dialog = window("Notepad.exe", "#32770");
        dialog.hwnd = 0x21;
        {
            let mut w = world.borrow_mut();
            w.windows_at = vec![(Rect::new(300, 300, 200, 100), dialog)];
            w.owners = vec![(0x21, 0x20)];
        }
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        assert!(r.is_ok(), "対象に所有されたダイアログは対象の一部: {r:?}");
    }

    // --- 操作列の撮影の隠れの猶予 (D-082) ---

    const NOTEPAD_RECT: Rect = Rect::new(100, 100, 800, 600);

    /// メモ帳 (0x20) の矩形全体に Chrome が重なっている世界。重なりの時刻の範囲は呼ぶ側が決める
    fn covered_notepad_world() -> World {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        w.windows_at = vec![(NOTEPAD_RECT, chrome())];
        w
    }

    fn notepad_policy() -> Policy {
        policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"))
    }

    const NOTEPAD_SHOT: &str =
        r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}}"#;

    /// 隠れが猶予のうちに消えれば撮る: 50 ms ごとに解き直し、t = 150 で前面に描かれて 1 回だけ撮る
    #[test]
    fn screenshot_window_waits_out_transient_cover() {
        let mut w = covered_notepad_world();
        w.windows_at_until_ms = Some(120);
        let world = w.shared();
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(NOTEPAD_SHOT),
        );
        let report = r.unwrap();
        assert_eq!(report.screenshots.len(), 1);
        assert_eq!(images.written.len(), 1);
        let w = world.borrow();
        assert_eq!(w.capture_calls, 1);
        assert!((120..OCCLUDED_GRACE_MS).contains(&w.now_ms), "{}", w.now_ms);
        // 隠れが解けて撮れたときは、deny の無い設定で重なりの一覧を読まない (D-077、D-135)
        assert_eq!(w.stack_calls, 0);
    }

    /// 猶予の間に窓が消えれば (閉じかけの窓に次の窓が重なっていた)、隠れの 7 ではなく 12。撮らない
    #[test]
    fn screenshot_window_closing_under_cover_is_12() {
        let mut w = covered_notepad_world();
        // 3 回目の find_window から一覧に無い
        w.top_after_finds = Some((2, Vec::new()));
        let world = w.shared();
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(NOTEPAD_SHOT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(images.written.is_empty());
        let w = world.borrow();
        assert_eq!(w.capture_calls, 0);
        assert_eq!(w.find_window_calls, 3);
        assert_eq!(w.now_ms, 2 * STOP_POLL_MS);
    }

    /// 猶予を使い切っても隠れたままなら 7。message に待った時間を添え、hint は今までの隠れの文。撮らない
    #[test]
    fn screenshot_window_cover_outlasting_grace_is_7() {
        let world = covered_notepad_world().shared();
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(NOTEPAD_SHOT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("隠れている"), "{}", e.message);
        assert!(e.message.contains("ms 待っても隠れたまま"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_OCCLUDED_HINT));
        // 隠れを見つけた点 (メモ帳の矩形の内側 8 の左上。D-135)
        assert_eq!(
            detail(&e)["point"],
            serde_json::json!({ "x": 108, "y": 108 })
        );
        assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
        assert!(images.written.is_empty());
        let w = world.borrow();
        assert_eq!(w.capture_calls, 0);
        assert!(
            (OCCLUDED_GRACE_MS..=OCCLUDED_GRACE_MS + STOP_POLL_MS).contains(&w.now_ms),
            "{}",
            w.now_ms
        );
        // 重なりの一覧は猶予を使い切った 1 回だけ読む (周回ごとには読まない。D-135)
        assert!(w.find_window_calls > 1, "{}", w.find_window_calls);
        assert_eq!(w.stack_calls, 1);
    }

    /// 隠れ以外の 12 / 7 は待たずに返す (解き直さない): 見つからない、許可の外れ (deny のクラス。D-139 で 12)、
    /// ai-cu を起動した側の窓 (D-139 で 12)、対象の枠の内側 8 ピクセルの帯にある小さい deny の窓 (7)。
    /// 最初の 3 つは対象を覆いで隠しておき、覆いがあってもこれらが隠れより先に返ることも確かめる
    #[test]
    fn screenshot_window_other_errors_do_not_wait() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let base = || {
            let mut w = World::new();
            w.default_window = Some(np.info.clone());
            w.top = vec![np.clone()];
            w.windows_at = vec![(NOTEPAD_RECT, chrome())];
            w
        };
        let s = script(NOTEPAD_SHOT);
        let check = |world: &Rc<RefCell<World>>, r: Result<RunReport, AppError>, kind, why| {
            let e = r.unwrap_err();
            assert_eq!(e.kind, kind, "{why}: {e}");
            let w = world.borrow();
            assert_eq!(w.now_ms, 0, "{why}");
            assert_eq!(w.find_window_calls, 1, "{why}");
            assert_eq!(w.capture_calls, 0, "{why}");
            e
        };
        // 見つからない (12)
        let mut w = base();
        w.top.clear();
        let world = w.shared();
        let (r, _) = exec(&world, &notepad_policy(), &mut StopSet::new(), &s);
        check(&world, r, ErrorKind::WindowNotFound, "見つからない");
        // 許可の外れ (4)
        let world = base().shared();
        let denied_class = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nclasses=[\"TargetClass\"]\n"
        ));
        let (r, _) = exec(&world, &denied_class, &mut StopSet::new(), &s);
        let e = check(&world, r, ErrorKind::WindowNotFound, "許可の外れ");
        assert!(
            e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
            "{}",
            e.message
        );
        // ai-cu を起動した側の窓 (12。D-139)
        let world = base().shared();
        let (r, _) = exec_with(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &s,
            None,
            &[np.info.pid],
        );
        let e = check(&world, r, ErrorKind::WindowNotFound, "ホストの窓");
        assert!(
            e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
            "{}",
            e.message
        );
        // 帯の中の小さい deny の窓が見えている (7)
        let small = Rect::new(102, 102, 5, 5);
        let mut w = base();
        w.windows_at = vec![(small, terminal())];
        w.stack = vec![
            stacked(terminal(), small, false),
            stacked(np.info.clone(), NOTEPAD_RECT, false),
        ];
        let world = w.shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nprocesses=[\"zed.exe\"]\n"
        ));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = check(&world, r, ErrorKind::ForegroundGuard, "deny の窓");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT));
    }

    /// 間引きの点に掛かる deny の窓の覆いは隠れとして猶予を使い、使い切ってから隠れの 7 (D-077 の判定は変えない)
    #[test]
    fn screenshot_window_denied_cover_on_sample_point_uses_grace() {
        let mut w = covered_notepad_world();
        w.windows_at = vec![(NOTEPAD_RECT, terminal())];
        w.stack = vec![
            stacked(terminal(), NOTEPAD_RECT, false),
            stacked(w.top[0].info.clone(), NOTEPAD_RECT, false),
        ];
        let world = w.shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nprocesses=[\"zed.exe\"]\n"
        ));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(NOTEPAD_SHOT));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_OCCLUDED_HINT));
        assert!(e.message.contains("ms 待っても隠れたまま"), "{}", e.message);
        let w = world.borrow();
        assert_eq!(w.capture_calls, 0);
        assert!(w.now_ms >= OCCLUDED_GRACE_MS, "{}", w.now_ms);
    }

    // --- 撮影の window と region の併用 (D-178) ---

    const REGION_WINDOW_RECT: Rect = Rect::new(100, 50, 640, 480);

    /// メモ帳 (0x20) の窓が `rect` にあり、矩形の中はどこも対象自身 (隠れていない) の世界
    fn region_window_world(rect: Rect) -> World {
        let mut np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        np.rect = Some(rect);
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        w
    }

    /// window と region の screenshot の操作列 (region は画面の座標)
    fn region_window_shot(r: Rect) -> Script {
        script(&format!(
            r#"{{"type":"screenshot","path":"a.png","region":{{"x":{},"y":{},"w":{},"h":{}}},"window":{{"process":"notepad.exe"}}}}"#,
            r.x, r.y, r.w, r.h
        ))
    }

    /// 窓の中の region を撮る: 結果の矩形と撮った矩形は region、window に撮った窓が入る
    #[test]
    fn screenshot_window_region_captures_region_inside_window() {
        let world = region_window_world(REGION_WINDOW_RECT).shared();
        let region = Rect::new(200, 150, 300, 200);
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(region),
        );
        let report = r.unwrap();
        let shot = &report.screenshots[0];
        assert_eq!(
            (shot.x, shot.y, shot.width, shot.height),
            (200, 150, 300, 200)
        );
        assert_eq!(
            shot.window.as_ref().map(|w| (w.hwnd, w.process.as_str())),
            Some((0x20, "Notepad.exe"))
        );
        assert_eq!(images.written.len(), 1);
        assert_eq!(world.borrow().capture_rects, vec![region]);
    }

    /// region が窓の矩形とちょうど同じ (右下の端が一致) なら撮る (12 にしない)
    #[test]
    fn screenshot_window_region_equal_to_window_rect_is_captured() {
        let world = region_window_world(REGION_WINDOW_RECT).shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(REGION_WINDOW_RECT),
        );
        let report = r.unwrap();
        assert_eq!(report.screenshots.len(), 1);
        assert_eq!(world.borrow().capture_rects, vec![REGION_WINDOW_RECT]);
    }

    /// region が窓の外 (画面の内側) にはみ出せば、撮らずに 12。reason は region_outside_window、detail に窓
    /// (window_detail の 4 キーと画面で切り詰めた rect) と渡した region、hint は作り直しの文
    #[test]
    fn screenshot_window_region_outside_window_is_12_with_reason() {
        let world = region_window_world(REGION_WINDOW_RECT).shared();
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(Rect::new(700, 50, 100, 100)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.kind.exit_code(), 12);
        assert_eq!(e.reason, Some(reason::REGION_OUTSIDE_WINDOW));
        assert_eq!(e.reason, Some("region_outside_window"));
        let d = detail(&e);
        assert_eq!(
            d["window"]["rect"],
            serde_json::json!({"x":100,"y":50,"w":640,"h":480})
        );
        assert_eq!(d["window"]["process"], "Notepad.exe");
        assert_eq!(d["window"]["class"], "TargetClass");
        assert_eq!(d["window"]["hwnd"], 0x20);
        assert!(d["window"].get("pid").is_some(), "{d}");
        assert!(d["window"].get("title").is_none(), "{d}");
        assert_eq!(
            d["region"],
            serde_json::json!({"x":700,"y":50,"w":100,"h":100})
        );
        assert_eq!(e.hint.as_deref(), Some(REGION_OUTSIDE_WINDOW_HINT));
        assert!(images.written.is_empty(), "何も撮らない");
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// 窓が画面の右端から一部はみ出し、region がその画面の外の部分にかかる: 実行器の解き方を直に呼ぶと 12
    /// (画面で切り詰めた窓の矩形に収まらない)。操作列の経路では検証が先に形の誤りで断る (どちらも撮らない)
    #[test]
    fn resolve_capture_window_region_on_offscreen_part_is_12() {
        let world = region_window_world(Rect::new(3500, 100, 640, 480)).shared();
        let region = Rect::new(3800, 200, 100, 100);
        let e = resolve_capture_in(&world, &notepad_policy(), "notepad.exe", Some(region), &[])
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.reason, Some(reason::REGION_OUTSIDE_WINDOW));
        assert_eq!(
            detail(&e)["window"]["rect"],
            serde_json::json!({"x":3500,"y":100,"w":340,"h":480})
        );
        // 画面の内側の部分だけの region は撮れる
        let (rect, w) = resolve_capture_in(
            &world,
            &notepad_policy(),
            "notepad.exe",
            Some(Rect::new(3700, 200, 100, 100)),
            &[],
        )
        .unwrap();
        assert_eq!(rect, Rect::new(3700, 200, 100, 100));
        assert_eq!(w.hwnd, 0x20);
        // 操作列では、画面からはみ出す region は検証の形の誤り (12 より先)
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(region),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidScript, "{e}");
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// 窓の region の外に別の窓が重なっていても撮る (写りうるのは region の中だけ)
    #[test]
    fn screenshot_window_region_ignores_cover_outside_region() {
        let mut w = region_window_world(REGION_WINDOW_RECT);
        // 窓の左上の一角に Chrome が重なっている (region の外)
        w.windows_at = vec![(Rect::new(100, 50, 200, 200), chrome())];
        let world = w.shared();
        let region = Rect::new(400, 300, 200, 100);
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(region),
        );
        let report = r.unwrap();
        assert_eq!(report.screenshots.len(), 1);
        assert_eq!(images.written.len(), 1);
        assert_eq!(world.borrow().capture_rects, vec![region]);
        // 同じ覆いで、window だけなら隠れの 7 (覆いは間引きの点に掛かる)
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(NOTEPAD_SHOT),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::ForegroundGuard);
    }

    /// region の中に別の窓が重なっていれば、猶予 (D-082) の後に隠れの 7。撮らない。
    /// detail.visible は覆う窓のうち撮る矩形 (region) に見えている部分で、窓全体の部分ではない
    #[test]
    fn screenshot_window_region_refuses_cover_inside_region() {
        let mut w = region_window_world(REGION_WINDOW_RECT);
        // 覆いは region の中から region の外 (窓の中) へはみ出す
        let cover = Rect::new(450, 320, 200, 200);
        w.windows_at = vec![(cover, chrome())];
        w.stack = vec![
            stacked(chrome(), cover, false),
            stacked(w.top[0].info.clone(), REGION_WINDOW_RECT, false),
        ];
        let world = w.shared();
        let region = Rect::new(400, 300, 200, 100);
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(region),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_OCCLUDED_HINT));
        assert!(e.message.contains("ms 待っても隠れたまま"), "{}", e.message);
        // 窓全体なら (450,320,200,200)。region で切ると (450,320,150,80)
        assert_eq!(
            detail(&e)["visible"],
            serde_json::json!({"x":450,"y":320,"w":150,"h":80})
        );
        assert!(images.written.is_empty());
        let w = world.borrow();
        assert_eq!(w.capture_calls, 0);
        assert!(w.now_ms >= OCCLUDED_GRACE_MS, "{}", w.now_ms);
    }

    /// 小さい region でも隠れを見る (最低 1 点): 覆いは窓全体の間引きの格子の点を含まない位置にあり、
    /// 窓全体の間引きでは見逃すが、region の上で間引くと当たって 7
    #[test]
    fn screenshot_window_region_tiny_region_still_checks_cover() {
        let cover = Rect::new(299, 299, 8, 8);
        // 窓全体の間引きの格子 (x は 108 から 64 ごと、y は 58 から 64 ごと、と両端) の点を含まない
        let whole = occlusion_sample(&REGION_WINDOW_RECT, None).unwrap();
        assert_eq!((whole.x, whole.y), (108, 58));
        let axis = |a: i64, b: i64| -> Vec<i64> {
            let mut v: Vec<i64> = (a..=b).step_by(64).collect();
            if v.last() != Some(&b) {
                v.push(b);
            }
            v
        };
        let xs = axis(108, i64::from(whole.x) + i64::from(whole.w) - 1);
        let ys = axis(58, i64::from(whole.y) + i64::from(whole.h) - 1);
        for &y in &ys {
            for &x in &xs {
                assert!(
                    !cover.contains(Point::new(x as i32, y as i32)),
                    "格子の点 ({x}, {y}) が覆いに入っている"
                );
            }
        }
        let mut w = region_window_world(REGION_WINDOW_RECT);
        w.windows_at = vec![(cover, chrome())];
        let world = w.shared();
        // 窓全体 (window だけ) なら覆いを見逃して撮る
        let s = script(NOTEPAD_SHOT);
        let (r, _) = exec(&world, &notepad_policy(), &mut StopSet::new(), &s);
        assert!(r.is_ok(), "{r:?}");
        let (r, images) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(Rect::new(300, 300, 4, 4)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_OCCLUDED_HINT));
        assert!(images.written.is_empty());
    }

    /// region の中に deny の窓が見えていれば 7 (機密。D-077)。deny の窓は「region と窓の 8 px 内側の重なり」の
    /// 外 (縁の帯) にあり、隠れの間引きの点に掛からない
    #[test]
    fn screenshot_window_region_refuses_visible_denied_window() {
        let small = Rect::new(103, 53, 4, 4);
        let region = Rect::new(102, 52, 100, 100);
        let sample = occlusion_sample(&REGION_WINDOW_RECT, Some(&region)).unwrap();
        assert_eq!(sample, Rect::new(108, 58, 94, 94));
        assert!(sample.intersection(&small).is_none());
        let mut w = region_window_world(REGION_WINDOW_RECT);
        w.windows_at = vec![(small, terminal())];
        w.stack = vec![
            stacked(terminal(), small, false),
            stacked(w.top[0].info.clone(), REGION_WINDOW_RECT, false),
        ];
        let world = w.shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nprocesses=[\"zed.exe\"]\n"
        ));
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &region_window_shot(region));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT));
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// wait_stable の window と region: 撮るたびに region を撮り、waited[0].rect は region
    #[test]
    fn wait_stable_window_region_watches_region() {
        let world = region_window_world(REGION_WINDOW_RECT).shared();
        let s = script(
            r#"{"type":"wait_stable","region":{"x":200,"y":150,"w":300,"h":200},"window":{"process":"notepad.exe"}}"#,
        );
        let (r, _) = exec(&world, &notepad_policy(), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let region = Rect::new(200, 150, 300, 200);
        assert_eq!(report.waited[0].rect, Some(region));
        assert_eq!(report.waited[0].window.as_ref().map(|w| w.hwnd), Some(0x20));
        let w = world.borrow();
        assert!(!w.capture_rects.is_empty());
        assert!(
            w.capture_rects.iter().all(|r| *r == region),
            "{:?}",
            w.capture_rects
        );
    }

    /// 撮る矩形の規則 (allow.regions、全画面) と deny の窓の判定は、窓ではなく region に掛ける
    #[test]
    fn screenshot_window_region_rules_apply_to_region_not_window() {
        let region = Rect::new(200, 150, 300, 200);
        // (1) allow.regions が region を含むが窓全体は含まない
        let world = region_window_world(REGION_WINDOW_RECT).shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\nregions=[\"150,100,400,300\"]\n"
        ));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &region_window_shot(region));
        assert!(r.is_ok(), "allow.regions: {r:?}");
        // (2) 画面全体を覆う窓 (全画面の許可なし) の中の小さい region
        let screen = world.borrow().screen;
        let world = region_window_world(screen).shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &region_window_shot(region),
        );
        assert!(r.is_ok(), "全画面の窓: {r:?}");
        assert_eq!(world.borrow().capture_rects, vec![region]);
        // 同じ世界で window だけなら全画面の 4 (この配置が全画面の規則に当たることの確かめ)
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(NOTEPAD_SHOT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            Some("capture.full_screen"),
            "{e}"
        );
        // (3) deny の窓が窓の中に見えているが、region の外
        let small = Rect::new(600, 400, 20, 20);
        let mut w = region_window_world(REGION_WINDOW_RECT);
        w.stack = vec![
            stacked(terminal(), small, false),
            stacked(w.top[0].info.clone(), REGION_WINDOW_RECT, false),
        ];
        // 間引きの点の下は対象自身 (deny の窓は隠れとしては見えない所。機密の判定だけが見る)
        let world = w.shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nprocesses=[\"zed.exe\"]\n"
        ));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &region_window_shot(region));
        assert!(r.is_ok(), "region の外の deny の窓: {r:?}");
        // 同じ世界で window だけなら機密の 7 (この配置が判定に当たることの確かめ)
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(NOTEPAD_SHOT));
        let e = r.unwrap_err();
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT), "{e}");
    }

    /// 猶予の間も停止要因を見る: poll 1 は操作の前、poll 2 は猶予の 1 回目の待ち (通す)、poll 3 は 2 回目の待ちで
    /// 止まる。2 回解いた (解き直してから止まった) 後で、撮らない
    #[test]
    fn occluded_grace_honors_stop_sources() {
        let world = covered_notepad_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(2)));
        let (r, images) = exec(&world, &notepad_policy(), &mut stops, &script(NOTEPAD_SHOT));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert!(images.written.is_empty());
        let w = world.borrow();
        assert_eq!(w.capture_calls, 0);
        assert_eq!(w.find_window_calls, 2);
        assert_eq!(w.now_ms, 2 * STOP_POLL_MS);
    }

    // --- 操作列の focus の直後のマウスの束のガードの猶予 (D-175) ---

    /// メモ帳の矩形の中の点 (覆いの chrome の下)
    const FOCUS_CLICK: &str =
        r#"{"type":"focus","process":"notepad.exe"},{"type":"click","x":300,"y":300}"#;

    /// `covered_notepad_world` で、前面は最初 chrome (focus の前の前面が対象の上に重なっている)
    fn focus_cover_world() -> World {
        let mut w = covered_notepad_world();
        w.foreground = Some(chrome());
        w
    }

    /// focus の後の時刻 (同じ世界で focus だけを打った時計)。focus の待ちを差し引いて読むため
    fn after_focus_ms(w: World) -> u64 {
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        r.unwrap();
        world.borrow().now_ms
    }

    fn is_click(events: &[InputEvent]) -> bool {
        events
            .iter()
            .any(|e| matches!(e, InputEvent::Button { down: true, .. }))
    }

    /// 過渡が 120 ms で消える: 待って通り、送るのはガードが通った後の 1 回だけ
    #[test]
    fn click_after_focus_waits_out_transient_cover() {
        let base = after_focus_ms(focus_cover_world());
        let mut w = focus_cover_world();
        w.windows_at_until_ms = Some(base + 120);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(FOCUS_CLICK),
        );
        let report = r.unwrap();
        assert_eq!(report.executed, 2);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1, "{:?}", w.sent);
        assert!(is_click(&w.sent[0]), "{:?}", w.sent);
        let waited = w.now_ms - base;
        assert!((120..OCCLUDED_GRACE_MS).contains(&waited), "{waited}");
    }

    /// 覆いが消えない: 使い切って今までどおりの 7。message に待った時間、hint は変えない。何も送らない
    #[test]
    fn click_after_focus_gives_up_after_grace_with_waited_note() {
        let base = after_focus_ms(focus_cover_world());
        let world = focus_cover_world().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(FOCUS_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(
            e.message.ends_with(&format!(
                "前面にした直後 (この実行の focus の後) のため {OCCLUDED_GRACE_MS} ms 待って点の下の窓を確かめ直した"
            )),
            "{}",
            e.message
        );
        // hint は今までの点の下の窓の文 (頭に実行済みの前置きが付く)
        let h = e.hint.as_deref().unwrap();
        assert!(h.ends_with(hint(Hint::MouseGuard, Surface::Cli)), "{h}");
        assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
        assert_eq!(detail(&e)["point"], serde_json::json!({"x": 300, "y": 300}));
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert!(w.now_ms - base >= OCCLUDED_GRACE_MS, "{}", w.now_ms);
    }

    /// 判定に時間がかかっても、1 度も待たずに返す失敗の message に「待って」と書かない
    #[test]
    fn refusal_without_waiting_has_no_waited_note() {
        let mut no_focus = covered_notepad_world();
        no_focus.foreground = Some(no_focus.top[0].info.clone());
        let mut no_window = focus_cover_world();
        no_window.windows_at.clear();
        no_window.default_window = None;
        let both = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\", \"chrome\"]\n"
        ));
        for (why, mut w, p, s, reason) in [
            (
                "focus の後の type の target 違い",
                focus_cover_world(),
                both,
                script_to(
                    r#"{"process":"chrome.exe"}"#,
                    r#"{"type":"focus","process":"notepad.exe"},{"type":"type","text":"abc"}"#,
                ),
                Some(reason::TARGET_MISMATCH),
            ),
            (
                "focus の無いクリック",
                no_focus,
                notepad_policy(),
                script(r#"{"type":"click","x":300,"y":300}"#),
                None,
            ),
            (
                "点の下に窓が無い",
                no_window,
                notepad_policy(),
                script(FOCUS_CLICK),
                None,
            ),
        ] {
            w.window_read_ms = 2;
            let world = w.shared();
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{why}: {e}");
            assert_eq!(e.reason, reason, "{why}: {e}");
            assert!(!e.message.contains("ms 待って"), "{why}: {}", e.message);
            let w = world.borrow();
            assert!(w.now_ms > 0, "{why}: 時計が進んでいない");
            assert!(w.sent.is_empty(), "{why}: {:?}", w.sent);
        }
    }

    /// 使い切った 7 の文の時間は、最初に断られてから最後に断られるまで (最初の判定の時間を含めない)
    #[test]
    fn waited_note_counts_from_first_refusal() {
        const READ_MS: u64 = 2;
        let slow = || {
            let mut w = focus_cover_world();
            w.window_read_ms = READ_MS;
            w
        };
        let base = after_focus_ms(slow());
        let world = slow().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(FOCUS_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        // 引くのは、最初に断られるまでの窓の読み (点の下の窓の 1 回) の分
        let waited = world.borrow().now_ms - base - READ_MS;
        assert!(waited >= OCCLUDED_GRACE_MS, "{waited}");
        assert!(
            e.message.ends_with(&format!(
                "のため {waited} ms 待って点の下の窓を確かめ直した"
            )),
            "{waited}: {}",
            e.message
        );
        assert!(world.borrow().sent.is_empty());
    }

    /// focus の無い操作列 (人が前に置いた窓の上をクリック) の 7 は待たない
    #[test]
    fn click_without_focus_does_not_wait() {
        let mut w = covered_notepad_world();
        w.foreground = Some(w.top[0].info.clone());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":300,"y":300}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(!e.message.contains("ms 待って"), "{}", e.message);
        let w = world.borrow();
        assert_eq!(w.now_ms, 0);
        assert!(w.sent.is_empty(), "{:?}", w.sent);
    }

    /// focus の後でも、点の判定 (モニターの隙間、点の下に窓が無い) の 7 は待たない
    #[test]
    fn click_after_focus_off_monitor_or_no_window_does_not_wait() {
        // (1) モニターの隙間 (two_monitors の (1920..3840, 0..200))
        let gap = || {
            let mut w = focus_cover_world();
            two_monitors(&mut w);
            w
        };
        let base = after_focus_ms(gap());
        let world = gap().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(
                r#"{"type":"focus","process":"notepad.exe"},{"type":"click","x":2000,"y":100}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::OFF_MONITOR));
        assert_eq!(world.borrow().now_ms, base, "隙間では待たない");
        // (2) 点の下に窓が無い
        let none = || {
            let mut w = focus_cover_world();
            w.windows_at.clear();
            w.default_window = None;
            w
        };
        let base = after_focus_ms(none());
        let world = none().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(FOCUS_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(detail(&e)["window"].is_null(), "{:?}", e.detail);
        assert_eq!(world.borrow().now_ms, base, "窓が無ければ待たない");
        assert!(world.borrow().sent.is_empty());
    }

    /// `[focus, drag]` で、押した後の途中の点だけが覆われる: 押している最中は待たずにドラッグの途中の 7
    #[test]
    fn drag_after_focus_midway_cover_does_not_wait() {
        let midway = || {
            let mut w = focus_cover_world();
            // 押す点 (300, 300) は覆わず、x が 450 以上の途中の点と離す点を覆う
            w.windows_at = vec![(Rect::new(450, 100, 450, 600), chrome())];
            w
        };
        let base = after_focus_ms(midway());
        let world = midway().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(
                r#"{"type":"focus","process":"notepad.exe"},{"type":"drag","from":{"x":300,"y":300},"to":{"x":700,"y":300},"steps":4,"duration_ms":40}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert!(
            w.sent.contains(&anchored_left(300, 300, true)),
            "{:?}",
            w.sent
        );
        // ドラッグの間隔 (40 ms) の分だけ進み、猶予の分は延びない (時計の断言を message より先に置く)
        assert!(
            w.now_ms - base < OCCLUDED_GRACE_MS,
            "時計: {} {base}",
            w.now_ms
        );
        assert!(!e.message.contains("ms 待って"), "{}", e.message);
    }

    /// 猶予の途中で前面が focus の窓から変わったら、そこで待つのをやめて最後の失敗を返す
    #[test]
    fn click_after_focus_stops_waiting_when_foreground_moves() {
        // focus だけで読む前面の回数。ガードの判定の読みはその後に始まる
        let world = focus_cover_world().shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        r.unwrap();
        let (base, reads) = {
            let w = world.borrow();
            (w.now_ms, w.foreground_calls)
        };
        let mut w = focus_cover_world();
        // 判定の 1 回目 (待つ前) と 2 回目 (50 ms 後) は focus の窓、3 回目 (100 ms 後) から chrome
        w.foreground_after_reads = Some((reads + 2, Some(chrome())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(FOCUS_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(
            e.message.ends_with(&format!(
                "のため {} ms 待って点の下の窓を確かめ直した",
                2 * STOP_POLL_MS
            )),
            "{}",
            e.message
        );
        let w = world.borrow();
        assert_eq!(w.now_ms - base, 2 * STOP_POLL_MS);
        assert!(w.sent.is_empty(), "{:?}", w.sent);
    }

    /// 猶予の間も停止要因を見る: 止まれば 6 で、何も送らない
    #[test]
    fn click_after_focus_grace_honors_stop() {
        // focus だけで停止を見る回数
        let world = focus_cover_world().shared();
        let mut stops = StopSet::new();
        let counter = Rc::new(RefCell::new(0u32));
        struct Count(Rc<RefCell<u32>>);
        impl StopSource for Count {
            fn poll(&mut self) -> Option<StopReason> {
                *self.0.borrow_mut() += 1;
                None
            }
        }
        stops.push(Box::new(Count(counter.clone())));
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut stops,
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        r.unwrap();
        let base = world.borrow().now_ms;
        let polls = *counter.borrow();
        // focus の分と、click の頭の 1 回と、猶予の 1 回目の待ちを通し、2 回目の待ちで止まる
        let world = focus_cover_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(polls + 2)));
        let (r, _) = exec(&world, &notepad_policy(), &mut stops, &script(FOCUS_CLICK));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(1));
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.now_ms - base, 2 * STOP_POLL_MS);
    }

    /// 本物のガード (`batch_guard`) の断りの枝の出力を `focus_transient` に通し、点の下の窓の判定 (`check_window` と
    /// `check_target`。D-226) の枝でだけ真になることを確かめる (判定の約束の形を固定する。D-175)。
    /// 前面は focus の窓 (メモ帳) という条件
    #[test]
    fn focus_transient_matches_only_point_window_branch_of_real_guard() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳").info;
        let focused = [FocusInfo::new(0, &np, None, false)];
        let guard_err_to = |w: World,
                            p: &Policy,
                            host_pids: &[u32],
                            at: Point,
                            events: &[InputEvent],
                            input_target: Option<&InputTarget>| {
            let world = w.shared();
            let mut sink = MockSink(world.clone());
            let desktop = MockDesktop(world.clone());
            let mut clock = MockClock(world.clone());
            let mut images = MemoryImages::default();
            let mut stops = StopSet::new();
            let mut indicator = MockIndicator(world.clone());
            let mut input_lock = MockInputLock(world.clone());
            let ex = Executor {
                policy: p,
                sink: &mut sink,
                desktop: &desktop,
                clock: &mut clock,
                stops: &mut stops,
                images: &mut images,
                indicator: &mut indicator,
                input_lock: &mut input_lock,
                carry: None,
            };
            let ctx = Ctx {
                screen: world.borrow().screen,
                target: input_target,
                start_ms: 0,
                before: WaitBefore::default(),
                self_elevated: false,
                self_hwnd: None,
                host_pids,
                surface: Surface::Cli,
                executed: 0,
                partial: false,
                batches_sent: 0,
                hold_click: false,
                shots: Vec::new(),
                focused: focused.to_vec(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                clipboard: Vec::new(),
                trace_chars_left: MAX_TRACE_CHARS,
                trace_entries_left: MAX_TRACE_ENTRIES_PER_RUN,
            };
            let target = Target::Mouse { points: vec![at] };
            ex.batch_guard(&target, events, false, &ctx).unwrap_err()
        };
        let guard_err =
            |w: World, p: &Policy, host_pids: &[u32], at: Point, events: &[InputEvent]| {
                guard_err_to(w, p, host_pids, at, events, None)
            };
        let base = || {
            let mut w = World::new();
            w.foreground = Some(np.clone());
            w.default_window = Some(np.clone());
            w
        };
        let p = notepad_policy();
        let click = [InputEvent::Button {
            button: Button::Left,
            down: true,
        }];
        let at = Point::new(300, 300);
        let mut cases: Vec<(&str, AppError, bool)> = Vec::new();
        // 画面の外
        cases.push((
            "画面の外",
            guard_err(base(), &p, &[], Point::new(5000, 100), &click),
            false,
        ));
        // モニターの隙間
        let mut w = base();
        two_monitors(&mut w);
        cases.push((
            "モニターの隙間",
            guard_err(w, &p, &[], Point::new(2000, 100), &click),
            false,
        ));
        // ClipCursor の外
        let mut w = base();
        w.clip = Some(Rect::new(0, 0, 200, 200));
        cases.push(("ClipCursor の外", guard_err(w, &p, &[], at, &click), false));
        // 設定の点 (deny.regions の 4)
        let denied_region = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nregions=[\"200,200,200,200\"]\n"
        ));
        cases.push((
            "deny.regions",
            guard_err(base(), &denied_region, &[], at, &click),
            false,
        ));
        // 点の下に窓が無い
        let mut w = base();
        w.default_window = None;
        cases.push(("窓が無い", guard_err(w, &p, &[], at, &click), false));
        // 点の下の窓の check_window: 設定の外 (chrome)
        let mut w = base();
        w.windows_at = vec![(NOTEPAD_RECT, chrome())];
        cases.push(("設定の外の窓", guard_err(w, &p, &[], at, &click), true));
        // 点の下の窓の check_window: 起動した側の窓
        let mut w = base();
        w.windows_at = vec![(NOTEPAD_RECT, terminal())];
        let allow_zed = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\", \"zed\"]\n"
        ));
        cases.push((
            "起動した側の窓",
            guard_err(w, &allow_zed, &[terminal().pid], at, &click),
            true,
        ));
        // 修飾キーつきのクリックの前面のガード (前面が設定の外。点の下はメモ帳)
        let mut w = base();
        w.foreground = Some(chrome());
        let ctrl_click = [
            InputEvent::Key {
                vk: 0x11,
                down: true,
                extended: false,
            },
            InputEvent::Button {
                button: Button::Left,
                down: true,
            },
        ];
        cases.push((
            "修飾キーの前面のガード",
            guard_err(w, &p, &[], at, &ctrl_click),
            false,
        ));
        // target (D-226) の枝: 点の下の窓が許可済みの別のアプリなら真、修飾キーの前面のガードなら偽
        let all_allowed = policy(ENABLED);
        let to_notepad = InputTarget {
            process: "notepad.exe".into(),
            hwnd: None,
        };
        let mut w = base();
        w.windows_at = vec![(NOTEPAD_RECT, chrome())];
        cases.push((
            "target と違う点の下の窓",
            guard_err_to(w, &all_allowed, &[], at, &click, Some(&to_notepad)),
            true,
        ));
        let mut w = base();
        w.foreground = Some(chrome());
        cases.push((
            "target と違う前面 (修飾キー)",
            guard_err_to(w, &all_allowed, &[], at, &ctrl_click, Some(&to_notepad)),
            false,
        ));
        for (why, e, want) in &cases {
            assert_eq!(
                focus_transient(e, Some(&np), &focused, false),
                *want,
                "{why}: {e} {:?}",
                e.detail
            );
        }
        // 断りの枝の種類を取り違えていないこと (偽の行が狙いと別の枝で断られても表は通るので、枝ごとに確かめる)
        let (_, off_screen, _) = &cases[0];
        assert!(
            off_screen.message.starts_with("座標 (5000, 100)")
                && off_screen.message.contains("の外"),
            "{off_screen}"
        );
        assert_eq!(off_screen.reason, None, "{off_screen}");
        assert!(
            detail(off_screen)["window"].is_null(),
            "{:?}",
            off_screen.detail
        );
        assert_eq!(
            cases[1].1.reason,
            Some(reason::OFF_MONITOR),
            "{}",
            cases[1].1
        );
        assert_eq!(
            cases[2].1.reason,
            Some(reason::CURSOR_CLIPPED),
            "{}",
            cases[2].1
        );
        assert_eq!(cases[3].1.kind, ErrorKind::PolicyDenied, "{}", cases[3].1);
        let (_, no_window, _) = &cases[4];
        assert!(
            no_window.message.ends_with("の下にウィンドウが無い"),
            "{no_window}"
        );
        assert!(
            detail(no_window)["window"].is_null(),
            "{:?}",
            no_window.detail
        );
        assert_eq!(
            cases[6].1.hint.as_deref(),
            Some(hint(Hint::HostWindow, Surface::Cli))
        );
        assert!(
            detail(&cases[7].1).get("point").is_none(),
            "{:?}",
            cases[7].1.detail
        );
        for i in [8, 9] {
            assert_eq!(
                cases[i].1.reason,
                Some(reason::TARGET_MISMATCH),
                "{}",
                cases[i].1
            );
        }
    }

    /// 純粋な関数の表: 条件が 1 つでも欠ければ偽、全部そろって真
    #[test]
    fn focus_transient_requires_focused_foreground_and_window_detail() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳").info;
        let focused = [FocusInfo::new(0, &np, None, false)];
        let full = || {
            AppError::new(ErrorKind::ForegroundGuard, "座標の下").with_detail(serde_json::json!({
                "point": {"x": 300, "y": 300},
                "window": window_detail(&chrome()),
            }))
        };
        assert!(focus_transient(&full(), Some(&np), &focused, false));
        assert!(
            !focus_transient(&full(), Some(&np), &focused, true),
            "押している最中"
        );
        let mut e = full();
        e.kind = ErrorKind::PolicyDenied;
        assert!(
            !focus_transient(&e, Some(&np), &focused, false),
            "PolicyDenied"
        );
        let mut e = full();
        e.kind = ErrorKind::OsError;
        assert!(!focus_transient(&e, Some(&np), &focused, false), "OsError");
        let e = AppError::new(ErrorKind::ForegroundGuard, "detail 無し");
        assert!(
            !focus_transient(&e, Some(&np), &focused, false),
            "detail 無し"
        );
        let e = AppError::new(ErrorKind::ForegroundGuard, "前面")
            .with_detail(serde_json::json!({ "window": window_detail(&chrome()) }));
        assert!(
            !focus_transient(&e, Some(&np), &focused, false),
            "point 無し"
        );
        let e = AppError::new(ErrorKind::ForegroundGuard, "窓無し")
            .with_detail(serde_json::json!({ "point": {"x": 1, "y": 1}, "window": null }));
        assert!(
            !focus_transient(&e, Some(&np), &focused, false),
            "window が null"
        );
        assert!(
            !focus_transient(&full(), None, &focused, false),
            "前面が読めない"
        );
        assert!(
            !focus_transient(&full(), Some(&chrome()), &focused, false),
            "前面が focus の窓でない"
        );
        assert!(
            !focus_transient(&full(), Some(&np), &[], false),
            "focus が無い"
        );
        let e =
            AppError::new(ErrorKind::ForegroundGuard, "同じ窓").with_detail(serde_json::json!({
                "point": {"x": 300, "y": 300},
                "window": window_detail(&np),
            }));
        assert!(
            !focus_transient(&e, Some(&np), &focused, false),
            "断られた窓が前面と同じ"
        );
    }

    // --- 隠れの 7 の error.detail (D-135) ---

    /// 撮る矩形 (メモ帳の枠)
    const OCC_RECT: Rect = Rect::new(100, 50, 640, 480);
    /// 覆う窓 (chrome、0x11) の枠
    const OCC_COVER: Rect = Rect::new(500, 300, 400, 400);

    /// 撮る矩形 `OCC_RECT` のメモ帳 (0x20) の右下を、枠 `OCC_COVER` の chrome (0x11) が覆う世界。重なりの一覧は `stack`
    fn occluded_world(stack: Vec<StackWindow>) -> World {
        let mut np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        np.rect = Some(OCC_RECT);
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        w.windows_at = vec![(OCC_COVER, chrome())];
        w.stack = stack;
        w
    }

    /// `resolve_capture_window` を直接呼び、隠れの 7 を返す (kind も確かめる)
    fn resolve_occluded(world: &Rc<RefCell<World>>) -> AppError {
        let e = resolve_capture(world, &notepad_policy(), "notepad.exe", &[]).unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_OCCLUDED_HINT));
        e
    }

    /// 撮る矩形の外の別の窓 (一覧の先頭に置き、hwnd の照合を確かめる)
    fn elsewhere(rect: Rect) -> StackWindow {
        stacked(other("explorer.exe", 0x30, 5), rect, false)
    }

    /// 隠れの 7 の detail: 覆う窓 (題名なし)、見つけた点、見えている部分の外接矩形、see_through。
    /// 点は間引きの内側 8、間隔 64 で最初に覆いに当たる (108 + 64 * 7, 58 + 64 * 4)
    #[test]
    fn occluded_detail_names_cover_point_visible_and_see_through() {
        let world = occluded_world(vec![
            elsewhere(Rect::new(2000, 2000, 100, 100)),
            stacked(chrome(), OCC_COVER, true),
        ])
        .shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(d["window"]["process"], "chrome.exe");
        assert_eq!(d["window"]["class"], "Chrome_WidgetWin_1");
        assert_eq!(d["window"]["pid"], 2);
        assert_eq!(d["window"]["hwnd"], 0x11);
        assert!(d["window"].get("title").is_none(), "{d}");
        assert_no_title(&e);
        assert_eq!(d["point"], serde_json::json!({ "x": 556, "y": 314 }));
        assert_eq!(
            d["visible"],
            serde_json::json!({ "x": 500, "y": 300, "w": 240, "h": 230 })
        );
        assert_eq!(d["see_through"], true);
        assert_eq!(world.borrow().stack_calls, 1);
        assert_eq!(
            world.borrow().stack_window_calls,
            0,
            "一覧にあれば直接は読まない"
        );
    }

    /// 覆う窓の手前の不透明な窓は visible から引く (機密の 7 と同じ定義)。see_through は偽で入る
    #[test]
    fn occluded_detail_visible_subtracts_opaque_windows_in_front() {
        let world = occluded_world(vec![
            elsewhere(Rect::new(700, 300, 200, 400)),
            stacked(chrome(), OCC_COVER, false),
        ])
        .shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(
            d["visible"],
            serde_json::json!({ "x": 500, "y": 300, "w": 200, "h": 230 })
        );
        assert_eq!(d["see_through"], false);
    }

    /// 覆う窓が、OS の窓の一覧に出ない窓 (`listed` が偽) として重なりの一覧にあれば、直接は読まずに一覧の側から
    /// visible と see_through を入れる。visible は、手前に並ぶ一覧に出ない窓を引かない。see_through は窓から読んだ値の
    /// まま (覆いに数えないからといって真に差し替えない) (D-251)
    #[test]
    fn occluded_detail_uses_unlisted_cover_from_the_stack() {
        let world = occluded_world(vec![
            unlisted(
                other("explorer.exe", 0x30, 5),
                Rect::new(700, 300, 200, 400),
            ),
            unlisted(chrome(), OCC_COVER),
        ])
        .shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(d["window"]["hwnd"], 0x11);
        assert_eq!(
            d["visible"],
            serde_json::json!({ "x": 500, "y": 300, "w": 240, "h": 230 })
        );
        assert_eq!(d["see_through"], false);
        assert_eq!(world.borrow().stack_calls, 1);
        assert_eq!(world.borrow().stack_window_calls, 0);
    }

    /// 覆う窓が一覧に無ければ、その窓だけを 1 回直接読む (D-250。たどりでも見つからなかった窓。D-251)。
    /// visible は枠と撮る矩形の重なり (はみ出した分は切る)
    #[test]
    fn occluded_detail_reads_unlisted_cover_directly() {
        let mut w = occluded_world(vec![elsewhere(Rect::new(2000, 2000, 100, 100))]);
        w.unlisted = vec![stacked(chrome(), OCC_COVER, false)];
        let world = w.shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(d["window"]["hwnd"], 0x11);
        assert_eq!(d["point"], serde_json::json!({ "x": 556, "y": 314 }));
        assert_eq!(
            d["visible"],
            serde_json::json!({ "x": 500, "y": 300, "w": 240, "h": 230 })
        );
        assert_eq!(d["see_through"], false);
        assert_eq!(world.borrow().stack_calls, 1);
        assert_eq!(world.borrow().stack_window_calls, 1);
    }

    /// 一覧に無い窓は Z 順が分からないので、手前かもしれない窓があっても visible から引かない (広めに出る。D-250)。
    /// see_through は、直接読んだ窓の値がそのまま入る
    #[test]
    fn occluded_detail_does_not_subtract_front_windows_from_unlisted_cover() {
        let mut w = occluded_world(vec![elsewhere(Rect::new(700, 300, 200, 400))]);
        w.unlisted = vec![stacked(chrome(), OCC_COVER, true)];
        let world = w.shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(
            d["visible"],
            serde_json::json!({ "x": 500, "y": 300, "w": 240, "h": 230 })
        );
        assert_eq!(d["see_through"], true);
    }

    /// 直接の読みが失敗しても 7 のまま (8 にしない)。visible と see_through を省く (D-250)
    #[test]
    fn occluded_detail_omits_visible_when_direct_read_fails() {
        let mut w = occluded_world(vec![elsewhere(Rect::new(2000, 2000, 100, 100))]);
        w.unlisted = vec![stacked(chrome(), OCC_COVER, false)];
        w.stack_window_err = true;
        let world = w.shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(d["window"]["hwnd"], 0x11);
        assert_eq!(d["point"], serde_json::json!({ "x": 556, "y": 314 }));
        assert!(d.get("visible").is_none(), "{d}");
        assert!(d.get("see_through").is_none(), "{d}");
        assert_eq!(world.borrow().stack_window_calls, 1);
    }

    /// 覆う窓が一覧に無く、直接読んでも無ければ (もう消えている) visible と see_through を省く (window と point は
    /// ある。7 のまま)
    #[test]
    fn occluded_detail_omits_visible_when_cover_is_not_in_stack() {
        let world = occluded_world(vec![elsewhere(OCC_COVER)]).shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(d["window"]["hwnd"], 0x11);
        assert_eq!(d["point"], serde_json::json!({ "x": 556, "y": 314 }));
        assert!(d.get("visible").is_none(), "{d}");
        assert!(d.get("see_through").is_none(), "{d}");
        assert_eq!(world.borrow().stack_window_calls, 1);
    }

    /// 一覧が読めなくても 7 のまま (8 にしない)。visible と see_through を省く。一覧の門を別の口で抜けないよう、
    /// 直接の読みにも行かない (D-250)
    #[test]
    fn occluded_detail_omits_visible_when_stack_read_fails() {
        let mut w = occluded_world(vec![stacked(chrome(), OCC_COVER, false)]);
        w.stack_err = true;
        let world = w.shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert_eq!(d["window"]["process"], "chrome.exe");
        assert_eq!(d["point"], serde_json::json!({ "x": 556, "y": 314 }));
        assert!(d.get("visible").is_none(), "{d}");
        assert!(d.get("see_through").is_none(), "{d}");
        assert_eq!(world.borrow().stack_calls, 1);
        assert_eq!(world.borrow().stack_window_calls, 0);
    }

    /// 覆う窓の枠が撮る矩形と交わらなければ visible だけを省く (see_through はある)
    #[test]
    fn occluded_detail_omits_only_visible_when_frame_does_not_meet_rect() {
        let world = occluded_world(vec![stacked(
            chrome(),
            Rect::new(2000, 2000, 100, 100),
            false,
        )])
        .shared();
        let e = resolve_occluded(&world);
        let d = detail(&e);
        assert!(d.get("visible").is_none(), "{d}");
        assert_eq!(d["see_through"], false);
    }

    // --- 覆う窓が IME の候補の窓とみられるときの hint (D-250) ---

    /// 名前とクラスの両方がそろった窓だけが当たる。ストアアプリの枠 (同じクラスで持ち主が違う)、explorer の
    /// フォルダの窓 (クラスが違う)、名前を読めない窓は当たらない
    #[test]
    fn is_ime_candidate_window_needs_explorer_and_frame_class() {
        for (process, class, want) in [
            ("explorer.exe", "ApplicationFrameWindow", true),
            ("Explorer.EXE", "applicationframewindow", true),
            ("ApplicationFrameHost.exe", "ApplicationFrameWindow", false),
            ("explorer.exe", "CabinetWClass", false),
            ("", "ApplicationFrameWindow", false),
        ] {
            assert_eq!(
                is_ime_candidate_window(&window(process, class)),
                want,
                "{process:?} {class:?}"
            );
        }
    }

    /// `occluded_world` の覆いを `process` / `class` の窓 (0x11) にし、一覧には出さず直接の読みだけで見せる世界
    fn unlisted_cover_world(process: &str, class: &str) -> World {
        let mut cover = other(process, 0x11, 2);
        cover.class = class.into();
        let mut w = occluded_world(vec![elsewhere(Rect::new(2000, 2000, 100, 100))]);
        w.windows_at = vec![(OCC_COVER, cover.clone())];
        w.unlisted = vec![stacked(cover, OCC_COVER, false)];
        w
    }

    /// 覆いが `process` / `class` の窓のとき、(a) `resolve_capture_window` の 7 と (b) 操作列の screenshot の猶予の後の 7 が、
    /// どちらの面でも種類 `want` の hint と `detail.visible` を持つ。何も撮らない
    fn assert_occluded_hint(process: &str, class: &str, want: Hint) {
        for surface in [Surface::Cli, Surface::Mcp] {
            let shown = format!("{process} {class} {surface:?}");
            let world = unlisted_cover_world(process, class).shared();
            let direct =
                resolve_capture_on(&world, &notepad_policy(), "notepad.exe", None, &[], surface)
                    .unwrap_err();
            assert_eq!(world.borrow().now_ms, 0, "{shown}: 猶予なし");
            let run = exec_on_with(
                &world,
                &notepad_policy(),
                &mut StopSet::new(),
                &script(NOTEPAD_SHOT),
                &[],
                surface,
            )
            .unwrap_err();
            assert!(
                run.message.contains("ms 待っても隠れたまま"),
                "{shown}: {}",
                run.message
            );
            for e in [&direct, &run] {
                assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{shown}: {e}");
                assert_eq!(e.hint.as_deref(), Some(hint(want, surface)), "{shown}");
                assert_eq!(
                    detail(e)["visible"],
                    serde_json::json!({ "x": 500, "y": 300, "w": 240, "h": 230 }),
                    "{shown}"
                );
            }
            assert_eq!(world.borrow().capture_calls, 0, "{shown}");
        }
    }

    /// 覆う窓が IME の候補の窓とみられれば、7 のまま MCP の hint だけが専用の文になる。CLI の hint は普通の隠れと同じ
    #[test]
    fn occluded_by_ime_candidates_gets_its_own_mcp_hint() {
        assert_occluded_hint(
            "explorer.exe",
            "ApplicationFrameWindow",
            Hint::CaptureOccludedIme,
        );
        // 2 つの種類は MCP でだけ文が違う (上の断言が、どちらの種類でも通る形になっていないことの確かめ)
        assert_ne!(
            hint(Hint::CaptureOccludedIme, Surface::Mcp),
            hint(Hint::CaptureOccluded, Surface::Mcp)
        );
        assert_eq!(
            hint(Hint::CaptureOccludedIme, Surface::Cli),
            CAPTURE_OCCLUDED_HINT
        );
    }

    /// ストアアプリの枠と explorer のフォルダの窓が覆う 7 は、普通の隠れの文のまま
    #[test]
    fn occluded_by_store_app_or_folder_window_keeps_plain_hint() {
        for (process, class) in [
            ("ApplicationFrameHost.exe", "ApplicationFrameWindow"),
            ("explorer.exe", "CabinetWClass"),
        ] {
            assert_occluded_hint(process, class, Hint::CaptureOccluded);
        }
    }

    // --- 対象と同じアプリの付属の窓を隠れに数えない (D-142) ---

    /// 対象のメモ帳 (0x20、pid 4242) と同じ pid とプロセスの、題名が無いツールチップ (0x21)
    fn popup() -> WindowInfo {
        let mut p = window("Notepad.exe", "tooltips_class32");
        p.hwnd = 0x21;
        p.title = String::new();
        p
    }

    fn traits(plain_top: bool, see_through: bool) -> CoverTraits {
        CoverTraits {
            plain_top,
            see_through,
        }
    }

    /// `occluded_world` の覆い (枠 `OCC_COVER`) を `cover` にし、その性質を `traits` (None なら登録しない) にした世界。
    /// 対象 0x20 と `cover` のスレッドはどちらも 7
    fn popup_world(cover: WindowInfo, traits: Option<CoverTraits>) -> World {
        let mut w = occluded_world(Vec::new());
        if let Some(t) = traits {
            w.cover_traits.push((cover.hwnd, t));
        }
        w.threads = vec![(0x20, 7), (cover.hwnd, 7)];
        w.windows_at = vec![(OCC_COVER, cover)];
        w
    }

    /// 同じ pid・同じスレッドの、題名が無いかツールウィンドウの透けない窓は隠れに数えず、撮る
    #[test]
    fn same_process_popup_does_not_occlude() {
        let world = popup_world(popup(), Some(traits(false, false))).shared();
        let (rect, shot) = resolve_capture(&world, &notepad_policy(), "notepad.exe", &[]).unwrap();
        assert_eq!(rect, OCC_RECT);
        assert_eq!(shot.hwnd, 0x20);
    }

    /// 同じ pid でも、題名がありツールウィンドウでない窓 (Chrome の別の窓の形) は 7
    #[test]
    fn same_process_plain_top_window_still_occludes() {
        let world = popup_world(popup(), Some(traits(true, false))).shared();
        resolve_occluded(&world);
    }

    /// 同じ pid の付属の窓でも、透けるなら 7 (下の別の窓が写りうる)
    #[test]
    fn same_process_see_through_popup_still_occludes() {
        let world = popup_world(popup(), Some(traits(false, true))).shared();
        resolve_occluded(&world);
    }

    /// 性質が読めなければ (None) 7 (断る向き)
    #[test]
    fn same_process_popup_without_traits_still_occludes() {
        let world = popup_world(popup(), None).shared();
        resolve_occluded(&world);
    }

    /// 別の pid (同じ実行ファイル名の別のインスタンス) の付属の窓は 7。スレッドは同じ値にして pid の項だけを撃つ
    #[test]
    fn other_process_popup_still_occludes() {
        let mut cover = popup();
        cover.pid = 4243;
        let world = popup_world(cover, Some(traits(false, false))).shared();
        let e = resolve_occluded(&world);
        assert_eq!(detail(&e)["window"]["pid"], 4243);
    }

    /// 同じ pid でも別のスレッドの窓は 7 (explorer のタスクバーのサムネイルの形)
    #[test]
    fn same_process_other_thread_popup_still_occludes() {
        let mut w = popup_world(popup(), Some(traits(false, false)));
        w.threads = vec![(0x20, 7), (0x21, 8)];
        resolve_occluded(&w.shared());
    }

    /// 付属の窓のスレッドが読めなければ 7
    #[test]
    fn same_process_popup_without_thread_still_occludes() {
        let mut w = popup_world(popup(), Some(traits(false, false)));
        w.threads = vec![(0x20, 7)];
        resolve_occluded(&w.shared());
    }

    /// 対象の窓のスレッドだけが読めなくても 7
    #[test]
    fn same_process_popup_target_thread_unknown_still_occludes() {
        let mut w = popup_world(popup(), Some(traits(false, false)));
        w.threads = vec![(0x21, 7)];
        resolve_occluded(&w.shared());
    }

    /// どちらのスレッドも読めなければ 7 (None 同士を等しいとみなさない)
    #[test]
    fn same_process_popup_both_threads_unknown_still_occludes() {
        let mut w = popup_world(popup(), Some(traits(false, false)));
        w.threads.clear();
        resolve_occluded(&w.shared());
    }

    /// 付属の窓を飛ばした後の点で別のアプリの窓が見つかれば 7 (最初の点で抜けない)
    #[test]
    fn popup_is_skipped_but_later_cover_is_found() {
        let mut w = popup_world(popup(), Some(traits(false, false)));
        w.windows_at = vec![
            (Rect::new(100, 50, 200, 100), popup()),
            (OCC_COVER, chrome()),
        ];
        let e = resolve_occluded(&w.shared());
        assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
    }

    /// deny のクラスの付属の窓は隠れの判定を素通りし、撮る直前の機密の判定 (D-077) が機密の 7 で断る
    #[test]
    fn denied_class_popup_is_refused_as_sensitive() {
        let mut w = popup_world(popup(), Some(traits(false, false)));
        let np = w.top[0].info.clone();
        w.stack = vec![
            stacked(popup(), OCC_COVER, false),
            stacked(np, OCC_RECT, false),
        ];
        let world = w.shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nclasses=[\"tooltips_class32\"]\n"
        ));
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &script(NOTEPAD_SHOT));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT));
        assert_eq!(detail(&e)["window"]["class"], "tooltips_class32");
        assert!(images.written.is_empty());
    }

    // --- 撮影の対象の 7 と 12 の error.detail.window (D-135) ---

    /// メモ帳 (0x20、pid 4242) だけがある世界。`edit` で窓を変える
    fn capture_world(edit: impl FnOnce(&mut TopWindow)) -> Rc<RefCell<World>> {
        let mut np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        edit(&mut np);
        let mut w = World::new();
        w.top = vec![np];
        w.shared()
    }

    /// `resolve_capture_window` を直接呼ぶ (題名の指定なし、TUI の端末なし、CLI 向け)
    fn resolve_capture(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        process: &str,
        host_pids: &[u32],
    ) -> Result<(Rect, ShotWindow), AppError> {
        resolve_capture_in(world, policy, process, None, host_pids)
    }

    /// `resolve_capture` に region (窓の中の撮る範囲。D-178) を足したもの
    fn resolve_capture_in(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        process: &str,
        region: Option<Rect>,
        host_pids: &[u32],
    ) -> Result<(Rect, ShotWindow), AppError> {
        resolve_capture_on(world, policy, process, region, host_pids, Surface::Cli)
    }

    /// `resolve_capture_in` の面を渡せる形 (hint の文は面で変わる。D-056)
    fn resolve_capture_on(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        process: &str,
        region: Option<Rect>,
        host_pids: &[u32],
        surface: Surface,
    ) -> Result<(Rect, ShotWindow), AppError> {
        let desktop = MockDesktop(world.clone());
        let screen = world.borrow().screen;
        let target = WindowTarget {
            process: process.into(),
            title: None,
            hwnd: None,
        };
        resolve_capture_window(
            &desktop, policy, screen, &target, region, host_pids, None, surface,
        )
    }

    /// `resolve_capture` の失敗を返す
    fn resolve_capture_err(
        world: &Rc<RefCell<World>>,
        policy: &Policy,
        process: &str,
        host_pids: &[u32],
    ) -> AppError {
        resolve_capture(world, policy, process, host_pids).unwrap_err()
    }

    /// 見つけた窓の window (題名なし)
    fn assert_found_window(e: &AppError) {
        let d = detail(e);
        assert_eq!(d["window"]["process"], "Notepad.exe");
        assert_eq!(d["window"]["class"], "TargetClass");
        assert_eq!(d["window"]["pid"], 4242);
        assert_eq!(d["window"]["hwnd"], 0x20);
        assert!(d["window"].get("title").is_none(), "{d}");
        assert_no_title(e);
    }

    /// 名指しの失敗 `e` が、同じ名指しで窓が 1 つも無いときの失敗と同じ (kind、message、hint、detail。D-139)
    fn assert_capture_like_absent(e: &AppError, policy: &Policy, process: &str) {
        let mut w = World::new();
        w.top.clear();
        let absent = resolve_capture_err(&w.shared(), policy, process, &[]);
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_like_absent(e, &absent);
        assert!(e.detail.is_none(), "{:?}", e.detail);
    }

    /// 起動した側の窓は名指しの候補に入らない。無いときと同じ 12 で、window を持たない (D-139。以前は 7)
    #[test]
    fn capture_host_window_is_not_found_like_absent() {
        let world = capture_world(|_| {});
        let p = notepad_policy();
        let e = resolve_capture_err(&world, &p, "notepad.exe", &[4242]);
        assert_capture_like_absent(&e, &p, "notepad.exe");
    }

    /// 起動した側で deny の窓も、無いときと同じ 12 (D-139。以前は 7)
    #[test]
    fn capture_host_denied_window_is_not_found_like_absent() {
        let world = capture_world(|_| {});
        let p = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        let e = resolve_capture_err(&world, &p, "notepad.exe", &[4242]);
        assert_capture_like_absent(&e, &p, "notepad.exe");
    }

    /// 許可された窓が最小化なら 12 で、その窓の window を持つ
    #[test]
    fn capture_minimized_detail_has_window() {
        let world = capture_world(|np| {
            np.minimized = true;
            np.rect = None;
        });
        let e = resolve_capture_err(&world, &notepad_policy(), "notepad.exe", &[]);
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(e.message.contains("最小化"), "{}", e.message);
        assert_found_window(&e);
    }

    /// 画面の外の 12 は、その窓の window を持つ
    #[test]
    fn capture_offscreen_detail_has_window() {
        let world = capture_world(|np| np.rect = Some(Rect::new(-900, 0, 800, 600)));
        let e = resolve_capture_err(&world, &notepad_policy(), "notepad.exe", &[]);
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(e.message.contains("の外にある"), "{}", e.message);
        assert_found_window(&e);
    }

    /// deny の窓が最小化なら、無いときと同じ 12 で、「最小化」の文も detail も出さない (許可の外の窓の有無を
    /// 漏らさない。D-139)
    #[test]
    fn capture_minimized_denied_window_has_no_detail() {
        let world = capture_world(|np| {
            np.minimized = true;
            np.rect = None;
        });
        let p = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        let e = resolve_capture_err(&world, &p, "notepad.exe", &[]);
        assert!(!e.message.contains("最小化"), "{}", e.message);
        assert_capture_like_absent(&e, &p, "notepad.exe");
    }

    /// 実行器の screenshot の window (D-139): TUI の端末 (self_hwnd) の窓は名指しの候補に入らず 12 で、撮らない。
    /// 同じ実行ファイル名の別の窓が後ろにあれば、そちらを撮る
    #[test]
    fn grab_window_skips_tui_terminal() {
        let me = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let mut w = World::new();
        w.default_window = Some(me.info.clone());
        w.top = vec![me.clone()];
        let world = w.shared();
        let s = script(NOTEPAD_SHOT);
        let p = notepad_policy();
        let (r, images) = exec_excluding(&world, &p, &mut StopSet::new(), &s, Some(&me.info));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(
            e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
            "{}",
            e.message
        );
        assert!(e.detail.is_none(), "{:?}", e.detail);
        assert_eq!(world.borrow().capture_calls, 0);
        assert!(images.written.is_empty());
        // 後ろに同じ実行ファイル名の別の窓があれば、そちらが見つかる
        let mut behind = top(0x21, "Notepad.exe", "b.txt - メモ帳");
        behind.info.pid = 4243;
        // 隠れの判定 (座標の下の窓) が後ろの窓自身を返すようにする
        world.borrow_mut().default_window = Some(behind.info.clone());
        world.borrow_mut().top.push(behind);
        let (r, _) = exec_excluding(&world, &p, &mut StopSet::new(), &s, Some(&me.info));
        let report = r.unwrap();
        assert_eq!(report.screenshots[0].window.as_ref().unwrap().hwnd, 0x21);
    }

    /// 実行器の screenshot の window (D-143): メモ帳の本体 (0x20) の前にツールチップ (0x21、PopupHost。所有者は本体)
    /// が出ていても、process だけの名指しは本体に解け、本体の矩形を撮る。前面が帯のあるダイアログ (ポップアップらしく
    /// ない) なら、今までどおりそちらに解ける
    #[test]
    fn grab_window_puts_popup_after_main_window() {
        let body = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let body_rect = body.rect.unwrap();
        let mut tip = top(0x21, "Notepad.exe", "PopupHost");
        let tip_rect = Rect::new(300, 300, 120, 30);
        tip.rect = Some(tip_rect);
        let mut w = World::new();
        w.default_window = Some(body.info.clone());
        w.top = vec![tip.clone(), body.clone()];
        w.windows_at = vec![(tip_rect, tip.info.clone())];
        w.owners = vec![(0x21, 0x20)];
        w.popup = vec![0x21];
        let world = w.shared();
        let s = script(NOTEPAD_SHOT);
        let p = notepad_policy();
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.screenshots[0].window.as_ref().unwrap().hwnd, 0x20);
        assert_eq!(images.written.len(), 1);
        assert_eq!(world.borrow().capture_rects, vec![body_rect]);

        // 前面が帯のあるダイアログ (popup に入れない) なら、そちらに解ける
        let mut dialog = top(0x22, "Notepad.exe", "メモ帳");
        let dialog_rect = Rect::new(300, 250, 400, 200);
        dialog.rect = Some(dialog_rect);
        let mut w = World::new();
        w.default_window = Some(body.info.clone());
        w.top = vec![dialog.clone(), body];
        w.windows_at = vec![(dialog_rect, dialog.info.clone())];
        w.owners = vec![(0x22, 0x20)];
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.screenshots[0].window.as_ref().unwrap().hwnd, 0x22);
        assert_eq!(world.borrow().capture_rects, vec![dialog_rect]);
    }

    /// 見つからない 12 は detail を持たない (足す情報が無い)
    #[test]
    fn capture_not_found_has_no_detail() {
        let world = capture_world(|_| {});
        let e = resolve_capture_err(&world, &notepad_policy(), "absent.exe", &[]);
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert!(e.message.contains("見つからない"), "{}", e.message);
        assert!(e.detail.is_none(), "{:?}", e.detail);
    }

    /// Z 順の窓 1 つ (D-077)。`stack_windows` と同じく題名は空にする。OS の窓の一覧に出る窓 (`listed` が真)
    fn stacked(info: WindowInfo, rect: Rect, see_through: bool) -> StackWindow {
        let mut info = info;
        info.title = String::new();
        StackWindow {
            info,
            rect,
            see_through,
            hung: false,
            listed: true,
        }
    }

    /// OS の窓の一覧 (`EnumWindows`) に出ない窓 (D-251)。`stack_windows` の先頭に並ぶ
    fn unlisted(info: WindowInfo, rect: Rect) -> StackWindow {
        StackWindow {
            listed: false,
            ..stacked(info, rect, false)
        }
    }

    /// 応答しない (`IsHungAppWindow` が真の) 不透明な窓 (D-115)
    fn hung_stacked(info: WindowInfo, rect: Rect) -> StackWindow {
        StackWindow {
            hung: true,
            ..stacked(info, rect, false)
        }
    }

    /// OS が出すゴーストの窓 (D-115)。実際の形に合わせて process は空 (ai-cu の読み方では dwm.exe の名前が
    /// 読めない見込み)、pid と hwnd は応答しない窓とも `terminal()` とも別 (ゴースト自身が除外で外れないように)
    fn ghost(class: &str, rect: Rect) -> StackWindow {
        let mut info = other("", 0x50, 2024);
        info.class = class.into();
        stacked(info, rect, false)
    }

    fn notepad_cover(rect: Rect) -> StackWindow {
        stacked(other("notepad.exe", 0x20, 3), rect, false)
    }

    fn deny_zed() -> Policy {
        policy(&format!("{ENABLED}[deny]\nprocesses=[\"zed.exe\"]\n"))
    }

    const WHOLE: Rect = Rect::new(0, 0, 1000, 1000);

    /// 前面の不透明な窓に完全に覆われた deny の窓は通り、1 ピクセルでも残れば (その窓, 残りの外接矩形) (D-077)。
    /// 覆いが撮る矩形の外まで伸びていても同じ
    #[test]
    fn sensitive_window_passes_covered_and_refuses_one_pixel_visible() {
        let p = deny_zed();
        let zed = stacked(terminal(), Rect::new(100, 100, 200, 200), false);
        let covered = [notepad_cover(Rect::new(0, 0, 500, 500)), zed.clone()];
        assert_eq!(sensitive_window(&covered, &p, &WHOLE, &[], None), None);
        let beyond = [
            notepad_cover(Rect::new(-100, -100, 3000, 3000)),
            zed.clone(),
        ];
        assert_eq!(sensitive_window(&beyond, &p, &WHOLE, &[], None), None);
        // 右端の 1 列だけ残る
        let strip = [notepad_cover(Rect::new(0, 0, 299, 500)), zed.clone()];
        let (w, visible) = sensitive_window(&strip, &p, &WHOLE, &[], None).unwrap();
        assert_eq!(w.hwnd, 0x10);
        assert_eq!(w.process, "Zed.exe");
        assert_eq!(visible, Rect::new(299, 100, 1, 200));
        // 覆いが無ければ、撮る矩形との重なり全体
        let (_, visible) =
            sensitive_window(&[zed], &p, &Rect::new(150, 0, 1000, 250), &[], None).unwrap();
        assert_eq!(visible, Rect::new(150, 100, 150, 150));
    }

    /// 矩形がいくつもあるときの機密の窓の判定 (D-146): 窓の重なりは 1 回だけ読み、最初に当たった矩形で、その矩形を
    /// 1 つで渡した `check_sensitive_capture` と同じ 7 (文、detail、rule) を返す。次の手だけが `on_hit` の文。
    /// どれにも当たらなければ通り、deny の窓の規則が無ければ列挙しない
    #[test]
    fn check_sensitive_capture_rects_reads_stack_once_and_refuses_first_hit() {
        let p = deny_zed();
        let world = World::new().shared();
        world.borrow_mut().stack = vec![stacked(terminal(), Rect::new(100, 100, 200, 200), false)];
        let desktop = MockDesktop(world.clone());
        let rects = [
            Rect::new(0, 0, 10, 10),
            Rect::new(150, 150, 1, 1),
            Rect::new(200, 200, 1, 1),
        ];
        let e = check_sensitive_capture_rects(
            &desktop,
            &p,
            &rects,
            &[],
            None,
            Surface::Cli,
            Hint::PixelSensitive,
        )
        .unwrap_err();
        assert_eq!(world.borrow().stack_calls, 1, "窓の重なりは 1 回だけ読む");
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert!(e.message.contains("撮る矩形 150,150,1,1"), "{}", e.message);
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::PixelSensitive, Surface::Cli))
        );
        let one =
            check_sensitive_capture(&desktop, &p, &rects[1], &[], None, Surface::Cli).unwrap_err();
        assert_eq!(e.message, one.message);
        assert_eq!(e.detail, one.detail);
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            one.deny.as_ref().map(|d| d.rule)
        );
        assert_eq!(e.deny.as_ref().map(|d| d.rule), Some("deny.processes"));
        assert_eq!(one.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT));
        let detail = e.detail.as_deref().unwrap();
        assert_eq!(detail["window"]["hwnd"], 0x10);
        assert_eq!(
            detail["visible"],
            serde_json::to_value(Rect::new(150, 150, 1, 1)).unwrap()
        );
        // どれにも当たらなければ通る (読みは 1 回)
        let before = world.borrow().stack_calls;
        let miss = [Rect::new(0, 0, 10, 10), Rect::new(400, 400, 1, 1)];
        check_sensitive_capture_rects(
            &desktop,
            &p,
            &miss,
            &[],
            None,
            Surface::Cli,
            Hint::PixelSensitive,
        )
        .unwrap();
        assert_eq!(world.borrow().stack_calls, before + 1);
        // deny の窓の規則が無ければ列挙しない
        check_sensitive_capture_rects(
            &desktop,
            &policy(ENABLED),
            &rects,
            &[],
            None,
            Surface::Cli,
            Hint::PixelSensitive,
        )
        .unwrap();
        assert_eq!(world.borrow().stack_calls, before + 1);
    }

    /// 窓の一覧を読めない (最上位の窓をたどり切れない) ときは、見落としたまま撮らずに 8。撮影も `pixel` の判定も同じ。
    /// deny の窓の規則が無ければ一覧を読まないので、同じ世界でも撮れる (D-251)
    #[test]
    fn sensitive_capture_refuses_when_window_list_cannot_be_read() {
        let world = || {
            let mut w = World::new();
            w.stack_err = true;
            w.shared()
        };
        let s = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":400,"h":400}}"#,
        );
        let refused = world();
        let (r, images) = exec(&refused, &deny_zed(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert_eq!(e.kind.exit_code(), 8);
        assert_eq!(refused.borrow().stack_calls, 1);
        assert_eq!(refused.borrow().capture_calls, 0, "撮らない");
        assert!(images.written.is_empty(), "書かない");

        let e = check_sensitive_capture_rects(
            &MockDesktop(world()),
            &deny_zed(),
            &[Rect::new(0, 0, 1, 1)],
            &[],
            None,
            Surface::Cli,
            Hint::PixelSensitive,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");

        let passed = world();
        let (r, images) = exec(&passed, &policy(ENABLED), &mut StopSet::new(), &s);
        r.unwrap();
        assert_eq!(passed.borrow().stack_calls, 0, "一覧を読まない");
        assert_eq!(images.written.len(), 1);
    }

    /// 透けうる窓 (see_through) は覆いにしない。deny の窓より奥の窓は、どれだけ大きく不透明でも覆いにしない (D-077)
    #[test]
    fn sensitive_window_ignores_see_through_covers_and_windows_behind() {
        let p = deny_zed();
        let zed = stacked(terminal(), Rect::new(100, 100, 200, 200), false);
        let glass = stacked(chrome(), Rect::new(0, 0, 1000, 1000), true);
        let (w, visible) =
            sensitive_window(&[glass.clone(), zed.clone()], &p, &WHOLE, &[], None).unwrap();
        assert_eq!((w.hwnd, visible), (0x10, Rect::new(100, 100, 200, 200)));
        // 奥の大きな不透明の窓
        let behind = [zed.clone(), notepad_cover(Rect::new(0, 0, 1000, 1000))];
        let (w, visible) = sensitive_window(&behind, &p, &WHOLE, &[], None).unwrap();
        assert_eq!((w.hwnd, visible), (0x10, Rect::new(100, 100, 200, 200)));
        // 透ける窓と不透明な窓が両方前面にあれば、不透明な方だけが引かれる
        let mixed = [
            glass,
            notepad_cover(Rect::new(100, 100, 100, 200)),
            zed.clone(),
        ];
        let (_, visible) = sensitive_window(&mixed, &p, &WHOLE, &[], None).unwrap();
        assert_eq!(visible, Rect::new(200, 100, 100, 200));
    }

    /// OS の窓の一覧に出ない窓 (IME の候補の窓など) も、プロセスでもクラスでも deny の相手になる。いちばん手前に
    /// あるとみなすので、奥に並ぶ大きな不透明の窓があっても、見えている部分は枠と撮る矩形の重なりのまま。枠の外の
    /// 矩形なら通る (D-251)
    #[test]
    fn sensitive_window_finds_unlisted_window_even_behind_covers_in_the_list() {
        let frame = Rect::new(0, 10, 460, 333);
        let mut candidate = other("explorer.exe", 0x40, 5);
        candidate.class = "ApplicationFrameWindow".into();
        let stack = [
            unlisted(candidate, frame),
            notepad_cover(Rect::new(0, 0, 1000, 1000)),
        ];
        for deny in [
            "processes=[\"explorer.exe\"]",
            "classes=[\"ApplicationFrameWindow\"]",
        ] {
            let p = policy(&format!("{ENABLED}[deny]\n{deny}\n"));
            let hit = sensitive_window(&stack, &p, &WHOLE, &[], None);
            assert_eq!(
                hit.map(|(w, visible)| (w.hwnd, visible)),
                Some((0x40, frame)),
                "{deny}"
            );
            assert_eq!(
                sensitive_window(&stack, &p, &Rect::new(500, 500, 10, 10), &[], None),
                None,
                "枠の外: {deny}"
            );
        }
    }

    /// OS の窓の一覧に出ない窓は、枠が画面いっぱいでも一部しか塗らないとみられるものがある (スタートメニューなど) ので、
    /// 覆いに数えない。後ろの deny の窓は隠れたことにならない。同じ窓でも一覧に出る (`listed` が真) なら覆い (D-251)
    #[test]
    fn sensitive_window_does_not_count_unlisted_window_as_cover() {
        let p = deny_zed();
        let zed = stacked(terminal(), Rect::new(100, 100, 200, 200), false);
        let start = unlisted(other("StartMenuExperienceHost.exe", 0x41, 6), WHOLE);
        let hit = sensitive_window(&[start.clone(), zed.clone()], &p, &WHOLE, &[], None);
        assert_eq!(
            hit.map(|(w, visible)| (w.hwnd, visible)),
            Some((0x10, Rect::new(100, 100, 200, 200)))
        );
        let in_list = StackWindow {
            listed: true,
            ..start
        };
        assert_eq!(
            sensitive_window(&[in_list, zed], &p, &WHOLE, &[], None),
            None,
            "listed だけで分かれる"
        );
    }

    /// 撮る矩形の外の deny の窓は見ない。allow に無いだけの窓は数えない。起動した側 (host_pids) と TUI の端末
    /// (self_hwnd) の窓は deny でも数えないが、覆いとしては引く (本人の決定、D-077)
    #[test]
    fn sensitive_window_skips_rects_outside_allowed_and_host_windows() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad.exe\"]\n[deny]\nprocesses=[\"zed.exe\",\"keepass.exe\"]\n"
        ));
        let zed = stacked(terminal(), Rect::new(100, 100, 200, 200), false);
        assert_eq!(
            sensitive_window(
                std::slice::from_ref(&zed),
                &p,
                &Rect::new(300, 100, 50, 50),
                &[],
                None
            ),
            None,
            "右端のすぐ外に接する矩形"
        );
        let only_not_allowed = [stacked(chrome(), Rect::new(0, 0, 1000, 1000), false)];
        assert_eq!(
            sensitive_window(&only_not_allowed, &p, &WHOLE, &[], None),
            None
        );
        let keepass = stacked(
            other("KeePass.exe", 0x30, 5),
            Rect::new(150, 150, 50, 50),
            false,
        );
        let stack = [zed.clone(), keepass.clone()];
        assert_eq!(sensitive_window(&stack, &p, &WHOLE, &[1], None), None);
        assert_eq!(sensitive_window(&stack, &p, &WHOLE, &[], Some(0x10)), None);
        let (w, _) = sensitive_window(&stack, &p, &WHOLE, &[], None).unwrap();
        assert_eq!(w.hwnd, 0x10, "起動した側でなければ前面の deny の窓");
        // 起動した側の窓が奥の deny の窓を一部だけ覆うなら、残りで断る
        let partial = [
            stacked(terminal(), Rect::new(100, 100, 60, 200), false),
            keepass,
        ];
        let (w, visible) = sensitive_window(&partial, &p, &WHOLE, &[1], None).unwrap();
        assert_eq!((w.hwnd, visible), (0x30, Rect::new(160, 150, 40, 50)));
    }

    /// プロセス名が読めない窓 (昇格したプロセスなど) は、クラスが deny に当たるときだけ数える (D-077)
    #[test]
    fn sensitive_window_judges_unnamed_window_by_class() {
        let mut unnamed = other("", 0x40, 6);
        unnamed.class = "SecretClass".into();
        let stack = [stacked(unnamed, Rect::new(0, 0, 10, 10), false)];
        assert_eq!(
            sensitive_window(&stack, &deny_zed(), &WHOLE, &[], None),
            None
        );
        let by_class = policy(&format!("{ENABLED}[deny]\nclasses=[\"secretclass\"]\n"));
        let (w, _) = sensitive_window(&stack, &by_class, &WHOLE, &[], None).unwrap();
        assert_eq!(w.hwnd, 0x40);
    }

    /// 操作列の screenshot (region): deny の窓が見えていれば撮らずに 7。detail に window (題名なし) と visible、
    /// hint は CAPTURE_SENSITIVE_HINT (前の操作が済んでいれば実行済みの一文が頭に付く) (D-077)
    #[test]
    fn run_screenshot_region_refuses_visible_denied_window_with_detail() {
        let mut w = World::new();
        w.stack = vec![
            notepad_cover(Rect::new(0, 0, 150, 400)),
            stacked(terminal(), Rect::new(100, 100, 200, 200), false),
        ];
        let world = w.shared();
        let s = script(
            r#"{"type":"wait","ms":10},{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":400,"h":400}}"#,
        );
        let (r, images) = exec(&world, &deny_zed(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert_eq!(progress(&e)["executed"], 1);
        assert_eq!(
            e.message,
            "撮る矩形 0,0,400,400 に、設定で拒否されたウィンドウ (process=\"Zed.exe\", class=\"Chrome_WidgetWin_1\") が見えている"
        );
        let h = e.hint.as_deref().unwrap();
        assert!(h.starts_with("actions[0] は実行済み (executed=1)。"), "{h}");
        assert!(h.ends_with(CAPTURE_SENSITIVE_HINT), "{h}");
        let d = e.detail.as_deref().unwrap();
        assert_eq!(
            d["window"],
            serde_json::json!({ "process": "Zed.exe", "class": "Chrome_WidgetWin_1", "pid": 1, "hwnd": 0x10 })
        );
        assert_eq!(
            d["visible"],
            serde_json::json!({ "x": 150, "y": 100, "w": 150, "h": 200 })
        );
        assert!(images.written.is_empty(), "何も撮らない");
        assert_eq!(world.borrow().capture_calls, 0);
        assert_eq!(world.borrow().stack_calls, 1);
        assert!(!e.message.contains("ゴースト"), "{}", e.message);
    }

    const GHOST_AREA: Rect = Rect::new(100, 100, 200, 200);

    /// 応答しない deny の窓があれば、その真前のゴーストの窓 (クラス Ghost) を deny の窓として数える。
    /// ゴーストが元の窓と重ならない位置に動かされても当たる (元の窓と結ばない。D-115)
    #[test]
    fn sensitive_window_counts_ghost_when_denied_window_hangs() {
        let p = deny_zed();
        let stack = [
            ghost("Ghost", GHOST_AREA),
            hung_stacked(terminal(), GHOST_AREA),
        ];
        let (w, visible) = sensitive_window(&stack, &p, &Rect::new(150, 150, 10, 10), &[], None)
            .expect("ゴーストの真後ろの応答しない deny の窓");
        assert_eq!((w.class.as_str(), w.hwnd), ("Ghost", 0x50));
        assert_eq!(visible, Rect::new(150, 150, 10, 10));
        // 動かしたゴースト
        let moved_area = Rect::new(500, 500, 100, 100);
        let moved = [
            ghost("Ghost", moved_area),
            hung_stacked(terminal(), GHOST_AREA),
        ];
        let (w, visible) = sensitive_window(&moved, &p, &Rect::new(520, 520, 10, 10), &[], None)
            .expect("動かしたゴースト");
        assert_eq!(w.class, "Ghost", "動かしたゴースト");
        assert_eq!(visible, Rect::new(520, 520, 10, 10), "動かしたゴースト");
    }

    /// 応答しない deny の窓が無ければ、ゴーストは数えない (deny の窓が応答している、または応答しないのが
    /// deny でない窓)。ゴーストに覆われた元の窓も見えない。応答しない deny の窓があっても、クラスが Ghost で
    /// ない窓は数えない (D-115)
    #[test]
    fn sensitive_window_ignores_ghost_without_hung_denied_window() {
        let p = deny_zed();
        let answering = [
            ghost("Ghost", GHOST_AREA),
            stacked(terminal(), GHOST_AREA, false),
        ];
        assert_eq!(
            sensitive_window(&answering, &p, &WHOLE, &[], None),
            None,
            "zed.exe が応答している"
        );
        let notepad_hangs = [
            ghost("Ghost", GHOST_AREA),
            hung_stacked(other("notepad.exe", 0x20, 3), GHOST_AREA),
        ];
        assert_eq!(
            sensitive_window(&notepad_hangs, &p, &WHOLE, &[], None),
            None,
            "応答しないのは deny でない notepad.exe"
        );
        // 応答しない deny の窓があっても、その前にあるゴーストでない窓は数えない (覆いとして引くだけ)
        let non_ghost_cover = [
            notepad_cover(GHOST_AREA),
            hung_stacked(terminal(), GHOST_AREA),
        ];
        assert_eq!(
            sensitive_window(
                &non_ghost_cover,
                &p,
                &Rect::new(150, 150, 10, 10),
                &[],
                None
            ),
            None,
            "ゴーストでない notepad.exe の窓"
        );
    }

    /// 起動した側 (host_pids) と TUI の端末 (self_hwnd) の応答しない窓は、ゴーストの元に数えない (D-115)
    #[test]
    fn sensitive_window_ghost_rule_skips_host_windows() {
        let p = deny_zed();
        let stack = [
            ghost("Ghost", GHOST_AREA),
            hung_stacked(terminal(), GHOST_AREA),
        ];
        assert_eq!(
            sensitive_window(&stack, &p, &WHOLE, &[1], None),
            None,
            "host_pids"
        );
        assert_eq!(
            sensitive_window(&stack, &p, &WHOLE, &[], Some(0x10)),
            None,
            "self_hwnd"
        );
    }

    /// ゴーストのクラス名は大文字小文字を区別しない (D-115)
    #[test]
    fn sensitive_window_ghost_class_is_case_insensitive() {
        let stack = [
            ghost("ghost", GHOST_AREA),
            hung_stacked(terminal(), GHOST_AREA),
        ];
        let (w, _) = sensitive_window(&stack, &deny_zed(), &WHOLE, &[], None).expect("ghost");
        assert_eq!(w.hwnd, 0x50);
        assert!(is_ghost_window(&w));
    }

    /// 操作列の screenshot (region): 応答しない deny の窓のゴーストが見えていれば 7。message にゴーストと添え、
    /// detail の window はゴースト、rule は応答しない窓に当たった設定のキーで、fix は無い (D-077、D-079、D-115)
    #[test]
    fn run_screenshot_region_refuses_ghost_of_hung_denied_window() {
        let refuse = |p: &Policy| {
            let mut w = World::new();
            w.stack = vec![
                ghost("Ghost", GHOST_AREA),
                hung_stacked(terminal(), GHOST_AREA),
            ];
            let world = w.shared();
            let s = script(
                r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":400,"h":400}}"#,
            );
            let (r, images) = exec(&world, p, &mut StopSet::new(), &s);
            assert!(images.written.is_empty(), "何も撮らない");
            assert_eq!(world.borrow().capture_calls, 0);
            r.unwrap_err()
        };
        let e = refuse(&deny_zed());
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            e.message,
            "撮る矩形 0,0,400,400 に、設定で拒否されたウィンドウ (process=\"\", class=\"Ghost\") が見えている (応答しない deny のウィンドウの代わりに OS が出したゴースト)"
        );
        let v = e.to_json();
        assert_eq!(
            v["error"]["detail"]["window"],
            serde_json::json!({ "process": "", "class": "Ghost", "pid": 2024, "hwnd": 0x50 }),
            "{v}"
        );
        assert_eq!(
            v["error"]["detail"]["visible"],
            serde_json::json!({ "x": 100, "y": 100, "w": 200, "h": 200 }),
            "{v}"
        );
        assert_eq!(v["error"]["rule"], "deny.processes", "deny.processes: {v}");
        assert!(v["error"].get("fix").is_none(), "{v}");
        // 応答しない窓をクラスで当てたなら、rule は deny.classes
        let by_class = policy(&format!(
            "{ENABLED}[deny]\nclasses=[\"Chrome_WidgetWin_1\"]\n"
        ));
        let e = refuse(&by_class);
        assert!(e.message.contains("ゴースト"), "{}", e.message);
        let v = e.to_json();
        assert_eq!(v["error"]["rule"], "deny.classes", "deny.classes: {v}");
        assert!(v["error"].get("fix").is_none(), "{v}");
    }

    /// 撮る矩形に deny の窓が見えている 7 は、当たった設定のキーの rule だけを付け、fix は付けない
    /// (設定を緩めるよう頼ませない。D-077、D-079)
    #[test]
    fn sensitive_capture_refusal_has_rule_but_no_fix() {
        let mut w = World::new();
        w.stack = vec![stacked(terminal(), Rect::new(100, 100, 200, 200), false)];
        let world = w.shared();
        let s = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":400,"h":400}}"#,
        );
        let (r, _) = exec(&world, &deny_zed(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let v = e.to_json();
        assert_eq!(v["error"]["rule"], "deny.processes", "{v}");
        assert!(v["error"].get("fix").is_none(), "{v}");
        assert_eq!(e.fix(), None);
    }

    /// 名指しの候補の述語 (D-139) は `windows` の一覧と同じ: 許可された窓は通り、deny のクラス、起動した側
    /// (host_pids)、TUI の端末 (self_hwnd) は通らない
    #[test]
    fn named_window_admitted_matches_windows_listing() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad.exe\"]\n[deny]\nclasses=[\"DeniedClass\"]\n"
        ));
        let ok = top(0x20, "notepad.exe", "a").info;
        assert!(named_window_admitted(&p, &ok, &[], None), "許可");
        let mut denied_class = ok.clone();
        denied_class.class = "DeniedClass".into();
        assert!(
            !named_window_admitted(&p, &denied_class, &[], None),
            "deny のクラス"
        );
        assert!(
            !named_window_admitted(&p, &ok, &[ok.pid], None),
            "起動した側"
        );
        assert!(
            !named_window_admitted(&p, &ok, &[], Some(ok.hwnd)),
            "TUI の端末"
        );
        assert!(
            named_window_admitted(&p, &ok, &[ok.pid + 1], Some(ok.hwnd + 1)),
            "別の pid と別の窓なら通る"
        );
        // 一覧の述語 (`cli::window_allowed`) と同じ答え
        for w in [&ok, &denied_class] {
            for host in [&[][..], &[ok.pid][..]] {
                assert_eq!(
                    crate::cli::window_allowed(&p, w, host),
                    named_window_admitted(&p, w, host, None)
                );
            }
        }
    }

    /// 名指しの前の名前だけの判定 (D-139): allow.processes の外の名前は 4 で、rule と fix が付く
    #[test]
    fn check_named_process_denies_by_name_with_fix() {
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"calc.exe\"]\n"));
        assert!(check_named_process(&p, "calc.exe").is_ok());
        let e = check_named_process(&p, "notepad.exe").unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(e.kind.exit_code(), 4);
        let v = e.to_json();
        assert_eq!(v["error"]["rule"], "allow.processes", "{v}");
        let fix = e.fix().expect("fix");
        assert!(
            fix.contains("allow.processes に \"notepad.exe\" を足す"),
            "{fix}"
        );
    }

    /// 検証の失敗のエラーは、最初の問題 (添字と同じもの) の rule と fix を写す (D-079)
    #[test]
    fn validation_error_copies_first_issue_rule_and_fix() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"calc.exe\"]\n[deny]\nactions=[\"close\"]\n"
        ));
        let s = script(
            r#"{"type":"wait","ms":1},{"type":"focus","process":"notepad.exe"},{"type":"close","process":"calc.exe","title":"x"}"#,
        );
        let e = validation_error(&crate::validate::validate(&s, &p, None)).unwrap();
        assert_eq!(e.action_index, Some(1));
        let v = e.to_json();
        assert_eq!(v["error"]["rule"], "allow.processes", "{v}");
        let fix = v["error"]["fix"].as_str().unwrap();
        assert!(
            fix.contains("allow.processes に \"notepad.exe\" を足す"),
            "{fix}"
        );
        // 組み込みのキーが最初なら rule は builtin で fix が無い
        let s = script(r#"{"type":"key","keys":"win+r"},{"type":"focus","process":"notepad.exe"}"#);
        let e = validation_error(&crate::validate::validate(&s, &p, None)).unwrap();
        assert_eq!(e.action_index, Some(0));
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            Some(crate::policy::RULE_BUILTIN)
        );
        assert_eq!(e.fix(), None);
        // 形の誤りが勝つときは、その問題 (rule なし) を写す
        let s = script(
            r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"ctrl+bogus"}"#,
        );
        let e = validation_error(&crate::validate::validate(&s, &p, None)).unwrap();
        assert_eq!(e.kind, ErrorKind::InvalidScript);
        assert!(e.deny.is_none());
    }

    /// どの層にも deny のプロセスかクラスが無ければ窓を列挙せず、今と同じに撮る (allow の一覧だけでも同じ。D-077)
    #[test]
    fn run_screenshot_without_deny_lists_does_not_enumerate() {
        for toml in [
            ENABLED.to_string(),
            format!("{ENABLED}[allow]\nprocesses=[\"notepad.exe\"]\n"),
        ] {
            let mut w = World::new();
            w.stack = vec![stacked(terminal(), Rect::new(0, 0, 100, 100), false)];
            let world = w.shared();
            let s = script(
                r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":50,"h":50}}"#,
            );
            let (r, images) = exec(&world, &policy(&toml), &mut StopSet::new(), &s);
            assert!(r.is_ok(), "{toml}: {r:?}");
            assert_eq!(images.written.len(), 1);
            assert_eq!(world.borrow().stack_calls, 0, "{toml}");
        }
    }

    /// window で撮るとき、対象の枠の内側 8 ピクセルの帯 (隠れの確認の間引きが見ない所) に小さい deny の窓が
    /// あれば、隠れの確認ではなく機密の判定が 7 で断る。対象が deny の窓の前面で覆っていれば通る (D-077)
    #[test]
    fn run_screenshot_window_refuses_small_denied_window_over_target() {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let small = Rect::new(102, 102, 5, 5);
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.windows_at = vec![(small, terminal())];
        w.stack = vec![
            stacked(terminal(), small, false),
            stacked(np.info.clone(), Rect::new(100, 100, 800, 600), false),
        ];
        w.top = vec![np.clone()];
        let world = w.shared();
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nprocesses=[\"zed.exe\"]\n"
        ));
        let s =
            script(r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}}"#);
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(
            e.message.contains("設定で拒否されたウィンドウ"),
            "{}",
            e.message
        );
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT));
        assert_ne!(e.hint.as_deref(), Some(CAPTURE_OCCLUDED_HINT));
        assert_eq!(
            e.detail.as_deref().unwrap()["visible"],
            serde_json::json!({ "x": 102, "y": 102, "w": 5, "h": 5 })
        );
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
        // 対象が前面で deny の窓を覆っていれば撮る
        world.borrow_mut().stack = vec![
            stacked(np.info.clone(), Rect::new(100, 100, 800, 600), false),
            stacked(terminal(), small, false),
        ];
        world.borrow_mut().windows_at.clear();
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(images.written.len(), 1);
    }

    /// TUI からの実行 (self_hwnd): ai-cu を動かしている端末の窓は deny に当たっても数えない (D-077)
    #[test]
    fn run_screenshot_skips_self_window_in_tui() {
        let mut w = World::new();
        w.stack = vec![stacked(terminal(), Rect::new(0, 0, 100, 100), false)];
        let world = w.shared();
        let s =
            script(r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":50,"h":50}}"#);
        let me = terminal();
        let (r, images) = exec_excluding(&world, &deny_zed(), &mut StopSet::new(), &s, Some(&me));
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(images.written.len(), 1);
        let (r, _) = exec(&world, &deny_zed(), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::ForegroundGuard);
    }

    /// 縮尺 (D-053): 保存する画像を縮め、結果の scale と大きさに反映する。原点は変わらない
    #[test]
    fn screenshot_scale_shrinks_saved_image() {
        let world = World::new().shared();
        let s = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":10,"y":20,"w":40,"h":20},"scale":0.5}"#,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let shot = &report.screenshots[0];
        assert_eq!((shot.x, shot.y, shot.width, shot.height), (10, 20, 20, 10));
        assert_eq!(shot.scale, 0.5);
        let saved = &images.written[0].1;
        assert_eq!((saved.width, saved.height), (20, 10));
    }

    /// 拡大 (D-170): 2 以上の整数の scale は保存する画像を最近傍で拡げ、結果の scale と大きさに反映する。原点は変わらない
    #[test]
    fn screenshot_integer_scale_upscales_saved_image() {
        let world = World::new().shared();
        let s = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":10,"y":20,"w":40,"h":20},"scale":3}"#,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let shot = &report.screenshots[0];
        assert_eq!((shot.x, shot.y, shot.width, shot.height), (10, 20, 120, 60));
        assert_eq!(shot.scale, 3.0);
        let saved = &images.written[0].1;
        assert_eq!((saved.width, saved.height), (120, 60));
        assert_eq!(saved.rgba.len(), 120 * 60 * 4);
    }

    /// 長辺の上限 (D-072。scale が 1 以下のときの規則): 縮尺は scale と max_edge / 長辺 の小さい方。結果の scale に実際の値が入る。原点は変わらない
    #[test]
    fn screenshot_max_edge_shrinks_long_edge_and_reports_effective_scale() {
        let region = r#""region":{"x":10,"y":20,"w":40,"h":20}"#;
        for (extra, size, scale) in [
            (r#""max_edge":10"#, (10, 5), 0.25),
            (r#""scale":0.1,"max_edge":10"#, (4, 2), 0.1),
            (r#""max_edge":100"#, (40, 20), 1.0),
        ] {
            let world = World::new().shared();
            let s = script(&format!(
                r#"{{"type":"screenshot","path":"a.png",{region},{extra}}}"#
            ));
            let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
            let report = r.unwrap();
            let shot = &report.screenshots[0];
            assert_eq!((shot.x, shot.y), (10, 20), "{extra}");
            assert_eq!((shot.width, shot.height), size, "{extra}");
            assert_eq!(shot.scale, scale, "{extra}");
            let saved = &images.written[0].1;
            assert_eq!((saved.width, saved.height), size, "{extra}");
        }
    }

    /// MCP の既定 1568 (D-072) は操作列に漏れない。矩形は 1568 より大きくする (D-072)
    #[test]
    fn screenshot_without_max_edge_keeps_full_size_above_mcp_default() {
        let world = World::new().shared();
        let s = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":2000,"h":1000}}"#,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let shot = &report.screenshots[0];
        assert_eq!((shot.width, shot.height), (2000, 1000));
        assert_eq!(shot.scale, 1.0);
        let saved = &images.written[0].1;
        assert_eq!((saved.width, saved.height), (2000, 1000));
    }

    /// 失敗の進み具合 (D-065) を読む
    fn progress(e: &AppError) -> &serde_json::Value {
        e.progress.as_deref().expect("progress")
    }

    /// 座標の下が許可されたメモ帳、(500,0)-(600,100) だけ許可外の chrome の world と、メモ帳だけ許可する設定
    fn notepad_with_chrome_corner() -> (Rc<RefCell<World>>, Policy) {
        let mut w = World::new();
        w.default_window = Some(top(0x20, "notepad.exe", "a.txt").info);
        w.windows_at = vec![(Rect::new(500, 0, 100, 100), chrome())];
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        (w.shared(), p)
    }

    /// 2 つ済んでから 3 つ目が実行時のガードで 7 (D-065): 進み具合と、hint の頭の実行済みの一文
    #[test]
    fn failure_after_click_reports_executed_and_done_prefix() {
        let (world, p) = notepad_with_chrome_corner();
        let s = script(
            r#"{"type":"click","x":10,"y":10},{"type":"wait","ms":10},{"type":"click","x":550,"y":50}"#,
        );
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(2));
        let pr = progress(&e);
        assert_eq!(pr["executed"], 2);
        assert_eq!(pr["executed"], e.action_index.unwrap());
        assert_eq!(pr["partial"], false);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with("actions[0]〜actions[1] は実行済み (executed=2)。操作ごと打ち直さない。残りは、以下の hint に従い、ai-cu windows"),
            "{h}"
        );
        assert!(
            h.ends_with(&format!(
                "以下は失敗した actions[2] について: {MOUSE_GUARD_HINT}"
            )),
            "{h}"
        );
        assert_eq!(world.borrow().sent.len(), 1, "1 つ目の click だけ送った");
        // 出力の JSON の最上位にも出る
        let v = e.to_json();
        assert_eq!(v["executed"], 2);
        assert_eq!(v["ok"], false);
    }

    /// 先頭の操作で失敗 (何も済んでいない): hint は元のまま、executed は 0
    #[test]
    fn failure_at_first_action_keeps_hint_and_reports_zero() {
        let (world, p) = notepad_with_chrome_corner();
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":550,"y":50}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(e.hint.as_deref(), Some(MOUSE_GUARD_HINT));
    }

    /// key のバッチを送った後の待ちの途中で止まる: 失敗した操作が途中まで届いている
    #[test]
    fn stop_during_key_settle_marks_partial() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        // 1 回目 (束の前) と 2 回目 (パスワード欄かを読んだ後。D-090) は通し、待ちの中の 3 回目で止める
        stops.push(Box::new(StopAfterPolls(2)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with("actions[0] も途中まで行った (partial=true)。操作ごと打ち直さない。"),
            "{h}"
        );
        assert!(
            h.ends_with(&format!(
                "以下は actions[0] の止まった所から先について (それより前に起こしたことはそのまま): {}",
                ErrorKind::Stopped.hint()
            )),
            "{h}"
        );
        assert!(!world.borrow().sent.is_empty(), "キーは送られている");
    }

    /// 入力デスクトップが使えない (GetCursorPos の 5) は 14 `other_desktop`、名前は null。OS の失敗は 8 のまま (D-066)
    #[test]
    fn backend_error_maps_desktop_unavailable_to_14_other_desktop() {
        let e = backend_error(BackendError::DesktopUnavailable(
            "GetCursorPos が失敗 (GetLastError=5)".into(),
        ));
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable);
        assert_eq!(e.kind.exit_code(), 14);
        assert_eq!(e.reason, Some("other_desktop"));
        let v = e.to_json();
        assert_eq!(v["error"]["code"], "desktop_unavailable");
        assert_eq!(v["error"]["reason"], "other_desktop");
        assert!(v["error"]["detail"]["input_desktop"].is_null(), "{v}");
        assert!(
            v["error"]["detail"]
                .as_object()
                .unwrap()
                .contains_key("input_desktop"),
            "{v}"
        );
        assert!(
            e.message.contains("入力デスクトップが使えない"),
            "{}",
            e.message
        );

        let os = backend_error(BackendError::Os("GetCursorPos".into()));
        assert_eq!(os.kind, ErrorKind::OsError);
        assert_eq!(os.reason, None);
        assert_eq!(os.detail, None);
    }

    /// UIA の時間切れ (D-104) は 8 の os_error。reason も detail も付けない
    #[test]
    fn backend_error_maps_timed_out_to_os_error() {
        let e = backend_error(BackendError::TimedOut(
            "UIA の読み取りが 30 秒で時間切れ".into(),
        ));
        assert_eq!(e.kind, ErrorKind::OsError);
        assert_eq!(e.kind.exit_code(), 8);
        assert!(e.message.contains("時間切れ"), "{}", e.message);
        assert_eq!(e.reason, None);
        assert_eq!(e.detail, None);
    }

    /// OS の失敗 (一部が挿入されたかもしれない) は partial。先頭のバッチの失敗でも立てる
    #[test]
    fn os_failure_in_batch_is_partial() {
        let world = World::new().shared();
        let p = policy(ENABLED);
        let mut sink = FailOnce {
            world: world.clone(),
            fail_at: 1,
            calls: 0,
        };
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let e = Executor {
            policy: &p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut StopSet::new(),
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute(&script(r#"{"type":"type","text":"ab"}"#))
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        assert!(
            e.hint
                .as_deref()
                .unwrap()
                .starts_with("actions[0] も途中まで行った (partial=true)。"),
            "{:?}",
            e.hint
        );
        // OS の失敗でも、前置きは「断った」ではなく中立の「止まった所から先について」で結ぶ
        assert!(
            e.hint
                .as_deref()
                .unwrap()
                .contains("以下は actions[0] の止まった所から先について (それより前に起こしたことはそのまま): "),
            "{:?}",
            e.hint
        );
    }

    /// 最下層が断ったバッチ (9) は何も挿入していないので partial ではなく、hint も付けない
    #[test]
    fn backend_refusal_is_not_partial() {
        let mut w = World::new();
        w.refuse = Some(BackendError::Forbidden("dev".into()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":1,"y":1}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForbiddenDevEnv);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(e.hint, None);
    }

    /// 撮影が済んでから次の操作で失敗: 撮った画像の記録を捨てない
    #[test]
    fn failure_keeps_earlier_screenshots() {
        let (world, p) = notepad_with_chrome_corner();
        let s = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":4,"h":3}},{"type":"click","x":550,"y":50}"#,
        );
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.action_index, Some(1));
        let shots = progress(&e)["screenshots"].as_array().unwrap();
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0]["action_index"], 0);
        assert_eq!(images.written.len(), 1);
    }

    /// 実行器が操作に入る前の失敗 (検証) には進み具合を付けない
    #[test]
    fn pre_run_failure_has_no_progress() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &Policy::closed(),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied);
        assert!(e.progress.is_none());
        assert!(e.to_json().get("executed").is_none());
    }

    fn detail(e: &AppError) -> &serde_json::Value {
        e.detail.as_deref().expect("detail")
    }

    /// detail に題名を入れない (D-065)
    fn assert_no_title(e: &AppError) {
        let s = serde_json::to_string(detail(e)).unwrap();
        assert!(!s.contains("title"), "{s}");
    }

    /// マウスのガードの 7: 届く先のウィンドウと点 (D-065)
    #[test]
    fn mouse_guard_detail_has_window_and_point() {
        let (world, p) = notepad_with_chrome_corner();
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":550,"y":50}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        let d = detail(&e);
        assert_eq!(d["window"]["process"], "chrome.exe");
        assert_eq!(d["window"]["class"], "Chrome_WidgetWin_1");
        assert_eq!(d["window"]["pid"], 2);
        assert_eq!(d["window"]["hwnd"], 0x11);
        assert_eq!(d["point"], serde_json::json!({"x": 550, "y": 50}));
        assert_no_title(&e);
        // 出力の JSON の error.detail に出る
        assert_eq!(e.to_json()["error"]["detail"]["point"]["x"], 550);
    }

    /// OS のゴーストの窓 (持ち主の読みは空、権限は読めたことにする) と、deny.classes だけの設定 (ゴーストは deny に
    /// 当たらない)。deny.processes を持つ設定では、名前の空いたゴーストは設定でも断られる (D-145) ので、ここでは
    /// ゴーストの判定そのもの (D-119) を確かめるために deny.processes を持たせない
    fn ghost_under_point_world() -> (Rc<RefCell<World>>, Policy) {
        let mut ghost = window("", "Ghost");
        ghost.hwnd = 0x50;
        ghost.pid = 2024;
        let mut w = World::new();
        w.default_window = Some(top(0x20, "notepad.exe", "a.txt").info);
        w.windows_at = vec![(Rect::new(500, 0, 100, 100), ghost.clone())];
        w.foreground = Some(ghost);
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"ZedWindow\"]\n"));
        (w.shared(), p)
    }

    /// ゴーストの窓の上の点には、権限が読めて deny に当たらなくても送らない (D-119)
    #[test]
    fn mouse_guard_refuses_ghost_window_even_when_not_denied() {
        let (world, p) = ghost_under_point_world();
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":550,"y":50}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("ゴーストの窓なので送らない"), "{e}");
        assert_eq!(detail(&e)["window"]["class"], "Ghost");
        assert!(world.borrow().sent.is_empty(), "何も送らない");
        // 対照: 同じ点の窓がゴーストでなければ (deny に当たらず、権限も読める) 通る
        let mut plain = window("", "Notepad");
        plain.hwnd = 0x50;
        plain.pid = 2024;
        world.borrow_mut().windows_at = vec![(Rect::new(500, 0, 100, 100), plain)];
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":550,"y":50}"#),
        );
        assert!(r.is_ok(), "{r:?}");
    }

    /// プロセス名を読めない窓 (権限は読めた) には、deny.processes の層があれば前面 (type) にも座標の下 (click)
    /// にも送らない (7、rule は deny.processes、fix なし。D-145)。deny の無い設定では今までどおり通る
    #[test]
    fn guards_refuse_unreadable_process_name_with_deny_list() {
        let mut unreadable = window("", "SomeClass");
        unreadable.hwnd = 0x60;
        let world_with = |w: &WindowInfo| {
            let mut world = World::new();
            world.foreground = Some(w.clone());
            world.default_window = Some(w.clone());
            world.windows_at = vec![(Rect::new(500, 0, 100, 100), w.clone())];
            world.shared()
        };
        let deny = policy(&format!("{ENABLED}[deny]\nprocesses=[\"zed.exe\"]\n"));
        for action in [
            r#"{"type":"type","text":"x"}"#,
            r#"{"type":"click","x":550,"y":50}"#,
        ] {
            let world = world_with(&unreadable);
            let (r, _) = exec(&world, &deny, &mut StopSet::new(), &script(action));
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{action}: {e}");
            let v = e.to_json();
            assert_eq!(v["error"]["rule"], "deny.processes", "{action}: {v}");
            assert!(v["error"].get("fix").is_none(), "{action}: {v}");
            assert_eq!(detail(&e)["window"]["class"], "SomeClass", "{action}");
            assert!(world.borrow().sent.is_empty(), "{action}: 何も送らない");
        }
        // deny の無い設定では通る
        let world = world_with(&unreadable);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"x"}"#),
        );
        assert!(r.is_ok(), "{r:?}");
    }

    /// 名指しと一覧の述語 (D-139) も、deny.processes の設定では名前を読めない窓を通さない (D-145)。
    /// `windows` の一覧と前面に出ない。deny の無い設定では通る
    #[test]
    fn named_window_admitted_refuses_unreadable_name_only_with_deny_list() {
        let w = window("", "X");
        let deny = policy(&format!("{ENABLED}[deny]\nprocesses=[\"zed.exe\"]\n"));
        assert!(!named_window_admitted(&deny, &w, &[], None));
        assert!(!crate::cli::window_allowed(&deny, &w, &[]));
        let open = policy(ENABLED);
        assert!(named_window_admitted(&open, &w, &[], None));
        assert!(crate::cli::window_allowed(&open, &w, &[]));
    }

    /// 正規化で空になる process (`.exe`) の名指しは、deny.processes の有無によらず、窓を探す前に 3 で断る (D-235)。
    /// 名前を読めない窓を前面にしない
    #[test]
    fn focus_with_name_normalizing_to_empty_is_refused() {
        let s = script(r#"{"type":"focus","process":".exe"}"#);
        for p in [
            policy(&format!("{ENABLED}[deny]\nprocesses=[\"zed.exe\"]\n")),
            policy(ENABLED),
        ] {
            let mut w = World::new();
            w.foreground = Some(terminal());
            w.top = vec![top(0x30, "", "t")];
            let world = w.shared();
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::InvalidScript, "{e}");
            assert!(world.borrow().focus_calls.is_empty(), "前面にしない");
        }
    }

    /// 前面がゴーストの窓なら、キーと文字も送らない (クラス名の大文字小文字は区別しない。D-119)
    #[test]
    fn keyboard_guard_refuses_ghost_foreground() {
        let (world, p) = ghost_under_point_world();
        world.borrow_mut().foreground.as_mut().unwrap().class = "GHOST".into();
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("ゴーストの窓なので送らない"), "{e}");
        assert!(world.borrow().sent.is_empty(), "何も送らない");
    }

    /// キーのガードの 7: 前面のウィンドウ (点は無い)
    #[test]
    fn keyboard_guard_detail_has_foreground_window() {
        let (world, p) = notepad_with_chrome_corner();
        world.borrow_mut().foreground = Some(chrome());
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
        assert!(detail(&e).get("point").is_none());
        assert_no_title(&e);
    }

    /// 届く先が無い 7: 画面の外の点、下にウィンドウが無い点、前面が無いキー
    #[test]
    fn guard_detail_window_null_cases() {
        // 点の無い scroll はカーソルの位置に届く。カーソルが画面の外
        let mut w = World::new();
        w.cursor = Point::new(5000, 100);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"scroll","clicks":1}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("の外"), "{}", e.message);
        assert_eq!(
            *detail(&e),
            serde_json::json!({"point": {"x": 5000, "y": 100}, "window": null})
        );
        // 下にウィンドウが無い
        let mut w = World::new();
        w.default_window = None;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":20}"#),
        );
        let e = r.unwrap_err();
        assert!(e.message.contains("ウィンドウが無い"), "{}", e.message);
        assert_eq!(
            *detail(&e),
            serde_json::json!({"point": {"x": 10, "y": 20}, "window": null})
        );
        // 前面が無いキー
        let mut w = World::new();
        w.foreground = None;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(*detail(&e), serde_json::json!({"window": null}));
    }

    /// focus の対象が断られた (7): 前面にする対象のウィンドウ。設定の外の窓は名指しの候補に入らない (D-139) ので、
    /// 見つけた窓で断られる管理者権限で組む
    #[test]
    fn focus_denied_detail_has_window() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let mut target = top(0x20, "notepad.exe", "a");
        target.info.elevated = Some(true);
        w.top = vec![target];
        let world = w.shared();
        let p = policy(ENABLED);
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(detail(&e)["window"]["process"], "notepad.exe");
        assert_eq!(detail(&e)["window"]["hwnd"], 0x20);
        assert_no_title(&e);
    }

    /// close の対象が断られた (7): 閉じる対象のウィンドウ。設定の外の窓は名指しの候補に入らない (D-139) ので、
    /// 見つけた窓で断られる管理者権限で組む
    #[test]
    fn close_denied_detail_has_window() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let mut target = top(0x20, "notepad.exe", "a.txt");
        target.info.elevated = Some(true);
        w.top = vec![target];
        let world = w.shared();
        let p = policy(ENABLED);
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(detail(&e)["window"]["process"], "notepad.exe");
        assert_eq!(detail(&e)["window"]["class"], "TargetClass");
        assert_no_title(&e);
    }

    /// deny のクラスに当たる窓 (検証の名前の判定は通る。D-139 の述語だけが撃つ)
    fn class_denied_policy() -> Policy {
        policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"))
    }

    /// 窓が 1 つも無い世界で `s` を走らせた失敗 (名指しの失敗の比べ先。D-139)
    fn absent_err(p: &Policy, s: &Script) -> AppError {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let (r, _) = exec(&w.shared(), p, &mut StopSet::new(), s);
        r.unwrap_err()
    }

    /// 名指しの失敗 `e` が窓が無いときの失敗 `absent` と同じ (kind、reason、message、hint、detail) で、message が
    /// 範囲の文で終わる (D-139)
    fn assert_like_absent(e: &AppError, absent: &AppError) {
        assert_like_absent_in(e, absent, NAMED_WINDOW_SCOPE_NOTE);
    }

    /// `assert_like_absent` の、範囲の文 `scope` を渡せる形 (`end_session` は隠れた窓も名指せる。D-252)
    fn assert_like_absent_in(e: &AppError, absent: &AppError, scope: &str) {
        assert_eq!(e.kind, absent.kind, "{e}");
        assert_eq!(e.reason, absent.reason);
        assert_eq!(e.message, absent.message);
        assert_eq!(e.hint, absent.hint);
        assert_eq!(e.detail, absent.detail);
        assert!(e.message.ends_with(scope), "{}", e.message);
    }

    /// focus (D-139): deny のクラスに当たる窓は名指しの候補に入らず、窓が無いときと同じ 11 の not_found で、
    /// SetForegroundWindow を呼ばない
    #[test]
    fn focus_class_denied_window_is_not_found() {
        let s = script(r#"{"type":"focus","process":"notepad.exe","title":"a.txt"}"#);
        let p = class_denied_policy();
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_eq!(e.reason, Some(reason::NOT_FOUND));
        assert_eq!(e.hint.as_deref(), Some(FOCUS_NOT_FOUND_HINT));
        assert_like_absent(&e, &absent_err(&p, &s));
        assert!(world.borrow().focus_calls.is_empty());
    }

    /// focus の取り直し (`still_there`。D-139): 断られた後、題名の一致する許可の外の窓が前に出てきても、それを
    /// 「対象が閉じられた」の根拠にしない (closed にならず、前面のプロセスで分けた refused_* になる)
    #[test]
    fn focus_recheck_ignores_denied_window() {
        let s = script(r#"{"type":"focus","process":"notepad.exe","title":"a.txt"}"#);
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"SecretClass\"]\n"));
        let target = top(0x20, "notepad.exe", "a.txt");
        let mut denied = top(0x30, "notepad.exe", "a.txt");
        denied.info.class = "SecretClass".into();
        let mut w = World::new();
        w.foreground = Some(chrome());
        w.top = vec![target.clone()];
        w.focus_accepts = false;
        // 2 回目の探索 (取り直し) から、許可の外の窓が前に出る
        w.top_after_finds = Some((1, vec![denied, target]));
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(FOCUS_REFUSED_HINT));
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x20]);
        assert!(w.find_window_calls >= 2, "取り直しで探した");
    }

    /// close (D-139): deny のクラスに当たる窓は名指しの候補に入らず、窓が無いときと同じ 12 で、WM_CLOSE を置かない
    #[test]
    fn close_class_denied_window_is_not_found() {
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#);
        let p = class_denied_policy();
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        let world = w.shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CLOSE_NOT_FOUND_HINT));
        assert_like_absent(&e, &absent_err(&p, &s));
        assert!(world.borrow().close_calls.is_empty());
    }

    /// wait_for の absent (D-139): deny のクラスに当たる窓しか無ければ最初の確認で満たされ、窓を出さず、note は
    /// 窓が無いときと同じ文 (許可の外を無いと数えることを書いた文)
    #[test]
    fn wait_for_absent_counts_denied_window_as_absent() {
        let s = script(&wait_json(r#","absent":true"#, 1000));
        let p = class_denied_policy();
        let world = wait_world().shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!(wi.checks, 1);
        assert!(wi.window.is_none());
        let n = waited_note(&report).expect("note");
        assert!(
            n.contains("許可の外と ai-cu を起動した側の窓は無いと数える"),
            "{n}"
        );
        let mut w = World::new();
        w.foreground = Some(terminal());
        let (r, _) = exec(&w.shared(), &p, &mut StopSet::new(), &s);
        assert_eq!(waited_note(&r.unwrap()).as_deref(), Some(n.as_str()));
        assert_eq!(world.borrow().ui_element_calls, 0);
    }

    /// wait_for の present (D-139 の限界): deny のクラスに当たる窓を待つと、即時の 4 ではなく時間切れまで待って
    /// 15 で、message と detail と hint は窓が無いときと同じ (message は範囲の文で終わる)
    #[test]
    fn wait_for_present_on_denied_window_times_out_like_absent() {
        let s = script(&wait_json("", 300));
        let p = class_denied_policy();
        let world = wait_world().shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(d["unmet"], "window");
        assert!(d["window"].is_null(), "{d}");
        assert_like_absent(&e, &absent_err(&p, &s));
        assert_eq!(world.borrow().now_ms, 300, "時間切れまで待つ");
    }

    // --- hwnd での名指し (D-180) ---

    /// 同じ process・題名の窓が 2 つ (0x20 が前面に近く、0x30 が後ろ)。前面は端末
    fn twin_world() -> World {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![
            top(0x20, "notepad.exe", "a.txt - メモ帳"),
            top(0x30, "notepad.exe", "a.txt - メモ帳"),
        ];
        w
    }

    #[test]
    fn hwnd_matches_none_is_true() {
        let mut w = window("notepad.exe", "TargetClass");
        w.hwnd = 0x30;
        assert!(hwnd_matches(None, &w));
        assert!(hwnd_matches(Some(0x30), &w));
        assert!(!hwnd_matches(Some(0x20), &w));
        assert_eq!(hwnd_shown(None), "");
        assert_eq!(hwnd_shown(Some(0x30)), ", hwnd=0x30");
    }

    /// focus の hwnd: 後ろの窓 (0x30) を名指しすればそれが前面になる。hwnd なしなら前面に近い 0x20
    #[test]
    fn focus_with_hwnd_picks_back_window() {
        let world = twin_world().shared();
        let s = script(r#"{"type":"focus","process":"notepad.exe","hwnd":48}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().focused[0].hwnd, 0x30);
        assert_eq!(world.borrow().focus_calls, vec![0x30]);
        let world = twin_world().shared();
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().focused[0].hwnd, 0x20);
    }

    /// focus の取り直し (`still_there`) も hwnd の述語で探す: 断られた後、前面に近い同じ題名の 0x20 を拾って
    /// 「閉じられた」(closed) と誤らず、前面のプロセスで分けた断られた側の理由になる
    #[test]
    fn focus_refused_with_hwnd_is_not_reported_closed() {
        let mut w = twin_world();
        w.foreground = Some(chrome());
        w.focus_accepts = false;
        let world = w.shared();
        let s = script(r#"{"type":"focus","process":"notepad.exe","hwnd":48}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::FocusFailed, "{e}");
        assert_ne!(e.reason, Some(reason::CLOSED), "{}", e.message);
        assert_eq!(e.reason, Some(reason::REFUSED_OTHER_APP), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(FOCUS_REFUSED_HINT));
        let w = world.borrow();
        assert_eq!(w.focus_calls, vec![0x30]);
        assert!(w.find_window_calls >= 2, "取り直しで探した");
    }

    /// close の hwnd: WM_CLOSE を受けるのは名指しした 0x30 だけ
    #[test]
    fn close_with_hwnd_closes_named_window() {
        let world = twin_world().shared();
        let s = script(r#"{"type":"close","process":"notepad.exe","title":"a.txt","hwnd":48}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().closed[0].hwnd, 0x30);
        assert_eq!(world.borrow().close_calls, vec![0x30]);
    }

    /// resize の hwnd: 大きさを変えるのは名指しした 0x30 だけ
    #[test]
    fn resize_with_hwnd_resizes_named_window() {
        let mut w = twin_world();
        for h in [0x20, 0x30] {
            w.geometry
                .insert(h, geometry(Rect::new(100, 100, 1000, 700), Some(96)));
        }
        let world = w.shared();
        let s = script(
            r#"{"type":"resize","process":"notepad.exe","hwnd":48,"width":800,"height":600}"#,
        );
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().resized[0].hwnd, 0x30);
        let w = world.borrow();
        assert!(!w.resize_calls.is_empty());
        assert!(
            w.resize_calls.iter().all(|c| c.0 == 0x30),
            "{:?}",
            w.resize_calls
        );
    }

    /// screenshot の window の hwnd: 名指しした 0x30 の矩形を撮り、結果の window も 0x30
    #[test]
    fn screenshot_window_with_hwnd_captures_named_window() {
        let mut w = twin_world();
        w.top[1].rect = Some(Rect::new(300, 200, 400, 300));
        // 隠れの判定 (座標の下の窓) が名指しした窓自身を返すようにする
        w.default_window = Some(w.top[1].info.clone());
        let world = w.shared();
        let s = script(
            r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe","hwnd":48}}"#,
        );
        let (r, _) = exec(&world, &notepad_policy(), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let shot = &report.screenshots[0];
        assert_eq!(shot.window.as_ref().unwrap().hwnd, 0x30);
        assert_eq!(
            (shot.x, shot.y, shot.width, shot.height),
            (300, 200, 400, 300)
        );
    }

    /// wait_for の absent + hwnd: 名指しした 0x30 が無ければ、同じ題名の 0x20 が残っていても満たす
    #[test]
    fn wait_for_absent_with_hwnd_ignores_other_window() {
        let world = wait_world().shared();
        let s = script(&wait_json(r#","hwnd":48,"absent":true"#, 1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.waited[0].checks, 1);
        assert!(report.waited[0].window.is_none());
        // 比べる側: hwnd なしなら 0x20 が残っているので時間切れ
        let world = wait_world().shared();
        let s = script(&wait_json(r#","absent":true"#, 300));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::WaitTimeout);
    }

    /// hwnd が名指しの範囲の外の窓 (deny のクラス、別の process、起動した側) を指すなら、同じ process の許可された
    /// 0x20 があっても拾わず、窓が無いときと同じ (focus は 11 の not_found、screenshot は 12、wait_for は無いと数える)
    #[test]
    fn hwnd_naming_out_of_scope_is_not_found() {
        let p = policy(&format!("{ENABLED}[deny]\nclasses=[\"SecretClass\"]\n"));
        let mut denied = top(0x30, "notepad.exe", "a.txt - メモ帳");
        denied.info.class = "SecretClass".into();
        let mut host = top(0x30, "notepad.exe", "a.txt - メモ帳");
        host.info.pid = 777;
        let mut chrome_w = top(0x30, "chrome.exe", "a.txt - メモ帳");
        chrome_w.info.pid = 2;
        let cases: [(&str, TopWindow); 3] = [
            ("deny", denied),
            ("host", host),
            ("other process", chrome_w),
        ];
        for (why, back) in cases {
            let world_of = || {
                let mut w = World::new();
                w.foreground = Some(terminal());
                let front = top(0x20, "notepad.exe", "a.txt - メモ帳");
                w.default_window = Some(front.info.clone());
                w.top = vec![front, back.clone()];
                w.shared()
            };
            let run = |s: &Script| {
                let world = world_of();
                let (r, _) = exec_with(&world, &p, &mut StopSet::new(), s, None, &[777]);
                (r, world)
            };
            let focus = script(r#"{"type":"focus","process":"notepad.exe","hwnd":48}"#);
            let (r, world) = run(&focus);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::FocusFailed, "{why}: {e}");
            assert_eq!(e.reason, Some(reason::NOT_FOUND), "{why}");
            assert_like_absent(&e, &absent_err(&p, &focus));
            assert!(world.borrow().focus_calls.is_empty(), "{why}");
            let shot = script(
                r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe","hwnd":48}}"#,
            );
            let (r, world) = run(&shot);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{why}: {e}");
            assert!(e.detail.is_none(), "{why}: {:?}", e.detail);
            assert_eq!(world.borrow().capture_calls, 0, "{why}");
            let wait = script(&wait_json(r#","hwnd":48,"absent":true"#, 1000));
            let (r, _) = run(&wait);
            let report = r.unwrap();
            assert_eq!(report.waited[0].checks, 1, "{why}");
            assert!(report.waited[0].window.is_none(), "{why}");
        }
    }

    /// 見つからないときの message に名指しの hwnd が 16 進で出る (撮影・focus・close・resize・wait_for の 15)
    #[test]
    fn not_found_messages_show_hwnd() {
        let cases = [
            r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe","hwnd":48}}"#
                .to_string(),
            r#"{"type":"focus","process":"notepad.exe","hwnd":48}"#.to_string(),
            r#"{"type":"close","process":"notepad.exe","title":"a.txt","hwnd":48}"#.to_string(),
            r#"{"type":"resize","process":"notepad.exe","hwnd":48,"width":800,"height":600}"#
                .to_string(),
            wait_json(r#","hwnd":48"#, 300),
        ];
        for a in cases {
            let world = wait_world().shared();
            let (r, _) = exec(&world, &notepad_policy(), &mut StopSet::new(), &script(&a));
            let e = r.unwrap_err();
            assert!(
                matches!(
                    e.kind,
                    ErrorKind::WindowNotFound | ErrorKind::FocusFailed | ErrorKind::WaitTimeout
                ),
                "{a}: {e}"
            );
            assert!(e.message.contains("hwnd=0x30"), "{a}: {}", e.message);
        }
    }

    /// 利用者のマウスでの停止 (6): 読んだカーソルと、直前の移動の線分
    #[test]
    fn user_mouse_stop_detail_has_cursor() {
        let mut w = World::new();
        w.user_moves.push((0, Point::new(1500, 900)));
        let world = w.shared();
        let s = script(r#"{"type":"move","x":10,"y":10},{"type":"move","x":20,"y":20}"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        let d = detail(&e);
        assert_eq!(d["cursor"], serde_json::json!({"x": 1500, "y": 900}));
        assert_eq!(d["expected"], serde_json::json!({"x": 10, "y": 10}));
        // from は直前の移動の始点 (モックの初期カーソル (100,100))。expected やカーソルとの取り違えを落とす
        assert_eq!(d["from"], serde_json::json!({"x": 100, "y": 100}));
        // distance_px は線分 from → expected からカーソルまでの距離を丸めた値 (切り捨てではない)
        let want = Point::new(1500, 900)
            .distance_to_segment(Point::new(100, 100), Point::new(10, 10))
            .round() as i64;
        assert_eq!(d["distance_px"].as_i64(), Some(want), "{d}");
        assert!(
            want > i64::from(policy(ENABLED).mouse_threshold_px()),
            "{d}"
        );
    }

    #[test]
    fn run_type_sends_unicode_pairs() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"日本"}"#),
        );
        r.unwrap();
        let ev = world.borrow().all_events();
        assert_eq!(ev.len(), 4);
        assert_eq!(
            ev[0],
            InputEvent::Unicode {
                unit: '日' as u16,
                down: true
            }
        );
    }

    // --- パスワード欄への入力 (D-090) ---

    const ALLOW_TARGET: &str = "[allow]\nprocesses=[\"target\"]\n";

    fn pw_world(focused: Result<Option<bool>, BackendError>) -> Rc<RefCell<World>> {
        let mut w = World::new();
        w.focused_password = focused;
        w.shared()
    }

    /// 既定の設定 (password_input 偽) でフォーカスがパスワード欄なら、type も key も 4 で何も送らない
    #[test]
    fn password_focus_refuses_type_and_key_by_default() {
        for action in [
            r#"{"type":"type","text":"ab"}"#,
            r#"{"type":"key","keys":"enter"}"#,
        ] {
            let world = pw_world(Ok(Some(true)));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(action),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{action}: {e}");
            assert_eq!(
                e.deny.as_ref().map(|d| d.rule),
                Some("general.password_input")
            );
            assert!(
                e.deny.as_ref().and_then(|d| d.fix.as_deref()).is_some(),
                "直し方がある"
            );
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::PasswordField, Surface::Cli))
            );
            assert_eq!(detail(&e)["window"]["hwnd"], 0x1000);
            assert_eq!(detail(&e)["window"]["process"], "target.exe");
            assert_no_title(&e);
            assert_eq!(progress(&e)["executed"], 0);
            assert_eq!(progress(&e)["partial"], false);
            let w = world.borrow();
            assert!(w.sent.is_empty(), "{action}: {:?}", w.sent);
            assert_eq!(w.focused_password_calls, 1);
        }
    }

    /// 全層が password_input 真で、撮影の許可も無ければ、フォーカスの要素を読まずに送る
    #[test]
    fn password_focus_allowed_by_config_does_not_read_uia() {
        let world = pw_world(Ok(Some(true)));
        let p = policy("[general]\ninput_enabled = true\npassword_input = true\n");
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"},{"type":"key","keys":"enter"}"#),
        );
        r.unwrap();
        let w = world.borrow();
        assert!(!w.sent.is_empty());
        assert_eq!(w.focused_password_calls, 0);
    }

    /// 読めない (`Ok(None)`、時間切れでない `Err`) かパスワード欄でなければ送る (fail-open)
    #[test]
    fn password_focus_unknown_or_error_passes() {
        for focused in [
            Ok(None),
            Ok(Some(false)),
            Err(BackendError::Os("UIA の失敗".into())),
        ] {
            let world = pw_world(focused.clone());
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(r#"{"type":"type","text":"ab"}"#),
            );
            r.unwrap_or_else(|e| panic!("{focused:?}: {e}"));
            let w = world.borrow();
            assert_eq!(w.sent.len(), 2, "{focused:?}");
            assert_eq!(w.focused_password_calls, 1, "{focused:?}");
        }
    }

    /// 判定の時間切れ (`TimedOut`) は、type も key も何も送らずに 8 で断る (D-104、本人の決定)
    #[test]
    fn password_focus_timeout_refuses_with_os_error() {
        for action in [
            r#"{"type":"type","text":"ab"}"#,
            r#"{"type":"key","keys":"enter"}"#,
        ] {
            let world = pw_world(Err(BackendError::TimedOut("時間切れ".into())));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(action),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::OsError, "{action}: {e}");
            assert!(e.message.contains("時間切れ"), "{action}: {}", e.message);
            assert!(
                e.message.contains("パスワード欄かの判定") && e.message.contains("送らずに断った"),
                "{action}: {}",
                e.message
            );
            assert!(
                e.message.contains(Executor::PASSWORD_CHECK_TIMEOUT_NEXT),
                "{action}: {}",
                e.message
            );
            let w = world.borrow();
            assert!(w.sent.is_empty(), "{action}: {:?}", w.sent);
            assert_eq!(w.focused_password_calls, 1, "{action}");
        }
    }

    /// 全層が password_input 真で、撮影の許可も無ければ読まないので、判定が時間切れになる状況でも送る (D-104)
    #[test]
    fn password_focus_allowed_by_config_sends_even_if_timeout() {
        let world = pw_world(Err(BackendError::TimedOut("時間切れ".into())));
        let p = policy("[general]\ninput_enabled = true\npassword_input = true\n");
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"}"#),
        );
        r.unwrap();
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2);
        assert_eq!(w.focused_password_calls, 0);
    }

    /// 1 つの操作の中では最初のキーの束で 1 回だけ読み、操作が変われば読み直す
    #[test]
    fn password_focus_read_once_per_action() {
        let world = pw_world(Ok(Some(false)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"abc","interval_ms":10}"#),
        );
        r.unwrap();
        assert_eq!(world.borrow().sent.len(), 3, "束は 3 つ");
        assert_eq!(world.borrow().focused_password_calls, 1);

        let world = pw_world(Ok(Some(false)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"click","x":10,"y":10},{"type":"type","text":"cd"}"#,
            ),
        );
        r.unwrap();
        assert_eq!(world.borrow().focused_password_calls, 2);
    }

    /// type の途中の Tab と改行はフォーカスを動かしうるので、その次のキーの束で読み直す (D-090)。
    /// Tab の後でパスワード欄に入ったら、それ以降は送らない
    #[test]
    fn password_focus_rechecked_after_tab_and_enter_in_type() {
        let world = pw_world(Ok(Some(false)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"a\tb\nc"}"#),
        );
        r.unwrap();
        assert_eq!(world.borrow().sent.len(), 5, "束は 5 つ");
        // 最初の束、Tab の次、改行の次
        assert_eq!(world.borrow().focused_password_calls, 3);

        // Tab を送った後にフォーカスがパスワード欄に移る: "a" と Tab は送り、"b" から先は 4 で送らない
        let world = pw_world(Ok(Some(false)));
        world.borrow_mut().password_after_calls = Some((1, Ok(Some(true))));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"a\tb"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied);
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            Some("general.password_input")
        );
        assert_eq!(world.borrow().sent.len(), 2, "a と Tab だけ");
    }

    /// type の途中 (Tab の後) にパスワード欄で断ったとき、前置きの「途中まで行った」と、続く
    /// PasswordField の「何も送っていない」が食い違わない: 前置きは「止まった所から先について」と結ぶ
    #[test]
    fn password_hint_after_partial_type_reads_consistently() {
        let world = pw_world(Ok(Some(false)));
        world.borrow_mut().password_after_calls = Some((1, Ok(Some(true))));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"a\tb"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(world.borrow().sent.len(), 2, "a と Tab だけ");
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with("actions[0] も途中まで行った (partial=true)。"),
            "{h}"
        );
        assert!(!h.contains("以下は失敗した"), "{h}");
        assert!(
            h.ends_with(&format!(
                "以下は actions[0] の止まった所から先について (それより前に起こしたことはそのまま): {}",
                hint(Hint::PasswordField, Surface::Cli)
            )),
            "{h}"
        );
    }

    /// Tab の後の 2 回目の判定が時間切れなら、"a" と Tab を送った後に 8 で断る。message は場面と次の手を言い
    /// (D-163)、送り済みの扱いは hint の頭 (D-065) が言う
    #[test]
    fn password_focus_timeout_after_tab_refuses_with_next_step() {
        let world = pw_world(Ok(Some(false)));
        world.borrow_mut().password_after_calls =
            Some((1, Err(BackendError::TimedOut("時間切れ".into()))));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"a\tb"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert!(
            e.message.contains(Executor::PASSWORD_CHECK_TIMEOUT_NEXT),
            "{}",
            e.message
        );
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(world.borrow().sent.len(), 2, "a と Tab だけ");
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with("actions[0] も途中まで行った (partial=true)。操作ごと打ち直さない。"),
            "{h}"
        );
    }

    /// Tab と Enter の押下だけを、フォーカスを動かしうる束とみなす (D-090)
    #[test]
    fn moves_focus_matches_tab_and_enter_down_only() {
        use crate::device::InputEvent;
        let key = |vk, down| InputEvent::Key {
            vk,
            down,
            extended: false,
        };
        assert!(moves_focus(&[key(0x09, true), key(0x09, false)]));
        assert!(moves_focus(&[key(0x0D, true), key(0x0D, false)]));
        assert!(!moves_focus(&[key(0x41, true), key(0x41, false)]));
        assert!(!moves_focus(&[key(0x09, false)]));
        assert!(!moves_focus(&[InputEvent::Unicode {
            unit: 0x09,
            down: true
        }]));
    }

    /// マウスの操作ではフォーカスの要素を読まない
    #[test]
    fn password_focus_not_read_for_mouse_actions() {
        let world = pw_world(Ok(Some(true)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"click","x":10,"y":10},{"type":"scroll","x":10,"y":10,"clicks":-1}"#,
            ),
        );
        r.unwrap();
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2);
        assert_eq!(w.focused_password_calls, 0);
    }

    /// 読んだ後にガードを取り直す: 読む間に前面が許可されていない窓になれば、既存のガードの 7 で何も送らない
    #[test]
    fn password_focus_regards_after_read() {
        let world = pw_world(Ok(Some(false)));
        world.borrow_mut().foreground_after_password_read = Some(chrome());
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(!e.message.contains("前面のウィンドウが変わった"), "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::KeyboardGuard, Surface::Cli))
        );
        assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.focused_password_calls, 1);
    }

    /// 読む間に前面が許可された別の窓に変われば、読み直さずに 7 で断る (古い判定で送らない)
    #[test]
    fn password_focus_refuses_when_foreground_changed_during_read() {
        let world = pw_world(Ok(Some(false)));
        let mut moved = window("target.exe", "TargetClass");
        moved.hwnd = 0x2000;
        world.borrow_mut().foreground_after_password_read = Some(moved);
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("前面のウィンドウが変わった"), "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::ForegroundChanged, Surface::Cli))
        );
        assert_eq!(detail(&e)["window"]["hwnd"], 0x2000);
        assert_no_title(&e);
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.focused_password_calls, 1, "読み直さない");
    }

    // ---- ドラッグの途中でガードに断られたときの次の手 (D-132) ----

    /// (10, 10) から (200, 10) へ 4 歩: 補間の点の x は 58、105、153、200
    const DRAG_4: &str = r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40}"#;

    /// x が 100 以上の場所の下が `at` の窓になる world (2 点目の x=105 から許可外)
    fn drag_world(at: WindowInfo) -> Rc<RefCell<World>> {
        let mut w = World::new();
        w.windows_at = vec![(Rect::new(100, 0, 3000, 2000), at)];
        w.shared()
    }

    fn is_button(events: &[InputEvent], down: bool) -> bool {
        matches!(events, [InputEvent::Button { down: d, .. }] if *d == down)
    }

    /// 実行器が `(x, y)` へ戻してから送る、左ボタン 1 つの束 (D-240)
    fn anchored_left(x: i32, y: i32, down: bool) -> Vec<InputEvent> {
        vec![
            InputEvent::MoveTo { x, y },
            InputEvent::Button {
                button: Button::Left,
                down,
            },
        ]
    }

    #[test]
    fn drag_refused_midway_says_partial_and_how_to_rebuild() {
        let world = drag_world(chrome());
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, None);
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(
            h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        assert_eq!(detail(&e)["point"]["x"], 105);
        assert_eq!(detail(&e)["point"]["y"], 10);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        let w = world.borrow();
        assert!(
            !w.sent
                .iter()
                .any(|b| b.contains(&InputEvent::MoveTo { x: 105, y: 10 })),
            "断った点は送らない: {:?}",
            w.sent
        );
        assert!(
            w.sent.contains(&anchored_left(10, 10, true)),
            "押してある: {:?}",
            w.sent
        );
        assert!(
            is_button(w.sent.last().unwrap(), false),
            "押したボタンは離す: {:?}",
            w.sent
        );
    }

    /// 始点で断られたら何も送っていないので、個々の hint のまま (前置きも付かない)
    #[test]
    fn drag_refused_at_start_keeps_mouse_guard_hint() {
        let mut w = World::new();
        w.windows_at = vec![(Rect::new(0, 0, 3000, 2000), chrome())];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::MouseGuard, Surface::Cli))
        );
        assert!(world.borrow().sent.is_empty());
    }

    /// 始点への移動は送ったが押す前に断られた: partial でもボタンは押していないのでドラッグの途中の文にしない
    #[test]
    fn drag_refused_before_press_keeps_mouse_guard_hint() {
        let mut w = World::new();
        w.windows_at = vec![(Rect::new(0, 0, 3000, 2000), chrome())];
        // 移動のガード (t = 0) の後、DRAG_SETTLE_MS の Sleep の間に点の下が変わる
        w.windows_at_from_ms = Some(1);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(h.ends_with(hint(Hint::MouseGuard, Surface::Cli)), "{h}");
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1, "始点への移動だけ: {:?}", w.sent);
        assert!(!sent_button_down(&w), "押していない: {:?}", w.sent);
    }

    /// 途中の点の下がホストの窓なら、個々の hint (focus の案内) でなくドラッグの途中の文を呼ばれ方で出す
    #[test]
    fn drag_midway_over_host_window_uses_drag_hint() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let world = drag_world(terminal());
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(DRAG_4),
                &[terminal().pid],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
            let h = e.hint.as_deref().unwrap();
            assert!(h.ends_with(hint(Hint::DragGuardMidway, surface)), "{h}");
        }
    }

    /// 補間の点は始点と終点の間にあり、validate を通った drag では途中の点が画面の外にならないので、純関数で見る
    #[test]
    fn drag_midway_off_screen_uses_drag_hint() {
        let mouse = Target::Mouse {
            points: vec![Point::new(5000, 10)],
        };
        for surface in [Surface::Cli, Surface::Mcp] {
            let e = AppError::new(ErrorKind::ForegroundGuard, "画面の外");
            let e = mid_drag_hint(e, true, &mouse, surface);
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::DragGuardMidway, surface))
            );
        }
    }

    /// 途中の `target_mismatch` だけが target 用の途中の文になる (D-226)
    #[test]
    fn mid_drag_hint_uses_target_text_for_target_mismatch() {
        let mouse = Target::Mouse { points: vec![] };
        for surface in [Surface::Cli, Surface::Mcp] {
            let e = AppError::new(ErrorKind::ForegroundGuard, "target と違う")
                .with_reason(reason::TARGET_MISMATCH);
            let e = mid_drag_hint(e, true, &mouse, surface);
            assert_eq!(
                e.hint.as_deref(),
                Some(hint(Hint::DragTargetMidway, surface))
            );
        }
    }

    #[test]
    fn mid_drag_hint_leaves_keyboard_and_policy_denied_alone() {
        let mouse = Target::Mouse { points: vec![] };
        let e = AppError::new(ErrorKind::ForegroundGuard, "前面").with_hint("元の文");
        let e = mid_drag_hint(e, true, &Target::Keyboard, Surface::Cli);
        assert_eq!(e.hint.as_deref(), Some("元の文"));
        let e = AppError::new(ErrorKind::PolicyDenied, "領域");
        let e = mid_drag_hint(e, true, &mouse, Surface::Cli);
        assert_eq!(e.hint, None);
    }

    // ---- モニターの隙間と ClipCursor の範囲の外 (送る前の 7。D-151) ----

    /// 横に 2 枚。2 枚目は 200 下にずれているので、(1920..3840, 0..200) は隙間
    fn two_monitors(w: &mut World) {
        w.monitors = vec![
            Rect::new(0, 0, 1920, 1080),
            Rect::new(1920, 200, 1920, 1080),
        ];
    }

    #[test]
    fn guard_refuses_click_in_monitor_gap_before_sending() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let mut w = World::new();
            two_monitors(&mut w);
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(r#"{"type":"click","x":2000,"y":100}"#),
                &[],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
            assert_eq!(e.reason, Some(reason::OFF_MONITOR));
            assert_eq!(e.reason, Some("off_monitor"));
            assert_eq!(
                detail(&e)["point"],
                serde_json::json!({"x": 2000, "y": 100})
            );
            assert!(detail(&e)["window"].is_null(), "{:?}", e.detail);
            assert!(detail(&e).get("clip").is_none(), "{:?}", e.detail);
            assert_eq!(e.hint.as_deref(), Some(hint(Hint::OffMonitor, surface)));
            assert!(e.message.contains("(2000, 100)"), "{}", e.message);
            assert!(world.borrow().sent.is_empty(), "{:?}", world.borrow().sent);
        }
    }

    #[test]
    fn guard_allows_click_on_second_monitor() {
        let mut w = World::new();
        two_monitors(&mut w);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":2000,"y":500}"#),
        );
        r.unwrap();
        assert!(!world.borrow().sent.is_empty());
    }

    /// drag の途中の点 (x = 105) が隙間なら 7 off_monitor。押してあり、離してあり、ドラッグの途中の hint
    #[test]
    fn guard_refuses_drag_midway_through_gap_and_releases() {
        let mut w = World::new();
        w.monitors = vec![Rect::new(0, 0, 100, 2160), Rect::new(150, 0, 3690, 2160)];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::OFF_MONITOR), "reason は保つ");
        assert_eq!(detail(&e)["point"]["x"], 105);
        assert!(detail(&e)["window"].is_null(), "{:?}", e.detail);
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(
            h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        assert_eq!(progress(&e)["partial"], true);
        let w = world.borrow();
        assert!(
            !w.sent
                .iter()
                .any(|b| b.contains(&InputEvent::MoveTo { x: 105, y: 10 })),
            "断った点は送らない: {:?}",
            w.sent
        );
        assert!(
            w.sent.contains(&anchored_left(10, 10, true)),
            "{:?}",
            w.sent
        );
        assert!(
            is_button(w.sent.last().unwrap(), false),
            "押したボタンは離す: {:?}",
            w.sent
        );
    }

    #[test]
    fn guard_refuses_click_outside_cursor_clip_before_sending() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let mut w = World::new();
            w.clip = Some(Rect::new(0, 0, 500, 500));
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(r#"{"type":"click","x":600,"y":100}"#),
                &[],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
            assert_eq!(e.reason, Some("cursor_clipped"));
            assert_eq!(detail(&e)["point"], serde_json::json!({"x": 600, "y": 100}));
            assert!(detail(&e)["window"].is_null(), "{:?}", e.detail);
            assert_eq!(
                detail(&e)["clip"],
                serde_json::json!({"x": 0, "y": 0, "w": 500, "h": 500})
            );
            assert_eq!(e.hint.as_deref(), Some(hint(Hint::CursorClipped, surface)));
            assert!(e.message.contains("ClipCursor"), "{}", e.message);
            assert!(world.borrow().sent.is_empty(), "{:?}", world.borrow().sent);
        }
        // 範囲の中の点は通る
        let mut w = World::new();
        w.clip = Some(Rect::new(0, 0, 500, 500));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":100,"y":100}"#),
        );
        r.unwrap();
        assert!(!world.borrow().sent.is_empty());
    }

    /// 範囲が読めなければ送らない (断る向き)。5 は 14 other_desktop、ほかは 8 (D-151)
    #[test]
    fn guard_cursor_clip_read_failure_is_os_error_without_sending() {
        for (fail, kind) in [
            (
                BackendError::Os("GetClipCursor が失敗 (GetLastError=87)".into()),
                ErrorKind::OsError,
            ),
            (
                BackendError::DesktopUnavailable("GetClipCursor が失敗 (GetLastError=5)".into()),
                ErrorKind::DesktopUnavailable,
            ),
        ] {
            let mut w = World::new();
            w.clip_fail = Some((0, fail));
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(r#"{"type":"click","x":100,"y":100}"#),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, kind, "{e}");
            assert!(e.message.contains("GetClipCursor"), "{}", e.message);
            assert!(world.borrow().sent.is_empty(), "{:?}", world.borrow().sent);
        }
    }

    /// ドロップの点が隙間なら、パスワード欄かを読まずに飛ばし (`guard_first`)、断りは離す束のガードの 7 off_monitor
    #[test]
    fn drop_point_in_gap_is_not_read_for_password() {
        let world = pt_world(Ok(Some(true)));
        world.borrow_mut().monitors =
            vec![Rect::new(0, 0, 190, 2160), Rect::new(210, 0, 3630, 2160)];
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::OFF_MONITOR));
        assert_eq!(detail(&e)["point"]["x"], 200);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.point_password_calls, 0);
        assert!(
            w.sent.contains(&anchored_left(10, 10, true)),
            "{:?}",
            w.sent
        );
        assert!(is_button(w.sent.last().unwrap(), false), "{:?}", w.sent);
    }

    /// ドロップの点がカーソルの動く範囲 (ClipCursor) の外でも、パスワード欄かを読まずに飛ばし、
    /// 断りは離す束のガードの 7 cursor_clipped (D-151)
    #[test]
    fn drop_point_outside_clip_is_not_read_for_password() {
        let world = pt_world(Ok(Some(true)));
        world.borrow_mut().clip = Some(Rect::new(0, 0, 190, 2160));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::CURSOR_CLIPPED));
        assert_eq!(detail(&e)["point"]["x"], 200);
        assert_eq!(detail(&e)["clip"]["w"], 190);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.point_password_calls, 0);
        assert!(
            w.sent.contains(&anchored_left(10, 10, true)),
            "{:?}",
            w.sent
        );
        assert!(is_button(w.sent.last().unwrap(), false), "{:?}", w.sent);
    }

    /// 送った後のずれの判定に使う操作列: click (800, 100) の後に待つ (モックの始めのカーソルは (100, 100)。
    /// click の束は移動を 1 つ含むので、送った後の線分は (100, 100) → (800, 100))
    const CLICK_THEN_WAIT: &str = r#"{"type":"click","x":800,"y":100},{"type":"wait","ms":100}"#;

    /// 送った後に別のアプリが範囲を掛けてカーソルを寄せ、寄せた点が線分から閾値より離れれば、人の操作ではなく
    /// 6 `cursor_clipped` で止め、残りを送らない。人に止められた扱い (`stopped_by_user`) にしない (D-151)
    #[test]
    fn clip_set_after_send_stops_with_cursor_clipped() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let mut w = World::new();
            w.clip_after_sends = vec![(0, Rect::new(0, 200, 500, 500))];
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(CLICK_THEN_WAIT),
                &[],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
            assert_eq!(e.reason, Some(reason::CURSOR_CLIPPED));
            let d = detail(&e);
            assert_eq!(
                d["clip"],
                serde_json::json!({"x": 0, "y": 200, "w": 500, "h": 500})
            );
            assert_eq!(d["expected"], serde_json::json!({"x": 800, "y": 100}));
            assert_eq!(d["cursor"], serde_json::json!({"x": 499, "y": 200}));
            assert_eq!(d["from"], serde_json::json!({"x": 100, "y": 100}));
            assert_eq!(d["distance_px"].as_i64(), Some(100), "{d}");
            assert!(100 > i64::from(policy(ENABLED).mouse_threshold_px()));
            assert!(e.message.contains("予定の位置 (800, 100)"), "{}", e.message);
            assert!(e.message.contains("(499, 200)"), "{}", e.message);
            assert!(
                !e.message.contains("マウスが予定の位置から"),
                "{}",
                e.message
            );
            assert!(!e.stopped_by_user(), "{e:?}");
            assert!(!crate::error::stopped_by_user_json(&e.to_json()["error"]));
            let h = e.hint.as_deref().unwrap();
            assert!(h.ends_with(hint(Hint::CursorClipped, surface)), "{h}");
            // wait の後には何も送らない (click の束だけ)
            assert_eq!(world.borrow().sent.len(), 1, "{:?}", world.borrow().sent);
        }
    }

    /// 範囲の縁が線分を横切り、寄せた点が線分の上に乗る (閾値の内) なら止めない (D-151)
    #[test]
    fn clip_on_segment_within_threshold_does_not_stop() {
        let mut w = World::new();
        w.clip_after_sends = vec![(0, Rect::new(0, 0, 500, 500))];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK_THEN_WAIT),
        );
        r.unwrap();
        assert_eq!(world.borrow().cursor, Point::new(499, 100));
    }

    /// 範囲が無いときの人の移動は、今どおり reason の無い 6 (人に止められた扱い)
    #[test]
    fn user_move_without_clip_stays_plain_stop() {
        let mut w = World::new();
        w.user_moves.push((0, Point::new(1500, 900)));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK_THEN_WAIT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None);
        assert!(detail(&e).get("clip").is_none(), "{:?}", e.detail);
        assert!(e.stopped_by_user());
    }

    /// 送った後だけ範囲が読めなければ、隠さずに今どおりの 6 (reason なし)。送る前のガードは読める
    #[test]
    fn clip_read_failure_after_send_stays_plain_stop() {
        let mut w = World::new();
        w.clip_after_sends = vec![(0, Rect::new(0, 200, 500, 500))];
        w.clip_fail = Some((1, BackendError::Os("GetClipCursor が失敗".into())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK_THEN_WAIT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None);
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 範囲を掛けたのと同じ頃に人が範囲の中の別の所へ動かした (読んだカーソルが、予定の点を範囲へ丸めた点から
    /// 閾値より離れている) なら、寄せではなく人の操作の 6 (reason なし、人に止められた扱い。D-151)
    #[test]
    fn user_move_inside_clip_after_clip_set_stays_plain_stop() {
        let mut w = World::new();
        w.clip_after_sends = vec![(0, Rect::new(0, 200, 500, 500))];
        w.user_moves.push((0, Point::new(100, 600)));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK_THEN_WAIT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None, "{e}");
        assert!(detail(&e).get("clip").is_none(), "{:?}", e.detail);
        assert_eq!(
            detail(&e)["cursor"],
            serde_json::json!({"x": 100, "y": 600})
        );
        assert!(e.stopped_by_user(), "{e:?}");
        assert_eq!(world.borrow().sent.len(), 1, "{:?}", world.borrow().sent);
    }

    /// 寄せの判定の境目: 読んだカーソルが、予定の点を範囲へ丸めた点からちょうど閾値なら cursor_clipped、
    /// 閾値 + 1 なら人の操作の 6 (reason なし。D-151)
    #[test]
    fn clip_clamped_point_threshold_boundary() {
        let t = i32::try_from(policy(ENABLED).mouse_threshold_px()).unwrap();
        // 丸めた点は (499, 200)。下へずらした点も範囲 (0, 200, 500, 500) の中に収まる
        assert!(200 + t + 1 < 700, "{t}");
        for (dy, want) in [(t, Some(reason::CURSOR_CLIPPED)), (t + 1, None)] {
            let mut w = World::new();
            w.clip_after_sends = vec![(0, Rect::new(0, 200, 500, 500))];
            w.user_moves.push((0, Point::new(499, 200 + dy)));
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(CLICK_THEN_WAIT),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::Stopped, "{dy}: {e}");
            assert_eq!(e.reason, want, "{dy}: {e}");
            assert_eq!(
                detail(&e)["cursor"],
                serde_json::json!({"x": 499, "y": 200 + dy})
            );
        }
    }

    /// 範囲が掛かっていても予定の点が範囲の中なら寄せは起きないので、人が閾値より離れた所へ動かせば
    /// 普通の 6 (reason なし、detail に clip なし、人に止められた扱い。D-151)
    #[test]
    fn user_move_with_expected_inside_clip_stays_plain_stop() {
        let mut w = World::new();
        w.clip = Some(Rect::new(0, 0, 1000, 1000));
        w.user_moves.push((0, Point::new(100, 600)));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK_THEN_WAIT),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None, "{e}");
        assert!(detail(&e).get("clip").is_none(), "{:?}", e.detail);
        assert_eq!(
            detail(&e)["expected"],
            serde_json::json!({"x": 800, "y": 100})
        );
        assert!(e.stopped_by_user(), "{e:?}");
    }

    /// ガードの判定の順 (D-151): 隙間の点に範囲も掛かっていれば off_monitor (隙間が先)
    #[test]
    fn guard_order_gap_before_cursor_clip() {
        let mut w = World::new();
        w.monitors = vec![Rect::new(0, 0, 190, 2160), Rect::new(210, 0, 3630, 2160)];
        w.clip = Some(Rect::new(0, 0, 190, 2160));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":200,"y":100}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::OFF_MONITOR), "{e}");
        assert!(world.borrow().sent.is_empty());
    }

    /// ガードの判定の順 (D-151): 範囲の外の点が設定の deny.regions の中でも cursor_clipped の 7 (範囲が設定より先)。
    /// 操作列に書いた点は validate が先に deny.regions で断る (領域の規則があれば座標なしの scroll も断る) ので、
    /// ガード (`Executor::guard`) を直に呼んで確かめる
    #[test]
    fn guard_order_cursor_clip_before_deny_regions() {
        let mut w = World::new();
        w.clip = Some(Rect::new(0, 0, 500, 500));
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[deny]\nregions=[\"550,0,100,200\"]\n"));
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let mut stops = StopSet::new();
        let mut indicator = MockIndicator(world.clone());
        let mut input_lock = MockInputLock(world.clone());
        let ex = Executor {
            policy: &p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut stops,
            images: &mut images,
            indicator: &mut indicator,
            input_lock: &mut input_lock,
            carry: None,
        };
        let ctx = Ctx {
            screen: world.borrow().screen,
            target: None,
            start_ms: 0,
            before: WaitBefore::default(),
            self_elevated: false,
            self_hwnd: None,
            host_pids: &[],
            surface: Surface::Cli,
            executed: 0,
            partial: false,
            batches_sent: 0,
            hold_click: false,
            shots: Vec::new(),
            focused: Vec::new(),
            typed_into: Vec::new(),
            closed: Vec::new(),
            waited: Vec::new(),
            resized: Vec::new(),
            minimized: Vec::new(),
            restored: Vec::new(),
            end_session: Vec::new(),
            clipboard: Vec::new(),
            trace_chars_left: MAX_TRACE_CHARS,
            trace_entries_left: MAX_TRACE_ENTRIES_PER_RUN,
        };
        let mouse = Target::Mouse {
            points: vec![Point::new(600, 100)],
        };
        assert!(
            p.check_point(Point::new(600, 100)).is_err(),
            "点は設定でも断られる"
        );
        let e = ex.guard(&mouse, &ctx).unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::CURSOR_CLIPPED), "{e}");
        assert_eq!(detail(&e)["point"], serde_json::json!({"x": 600, "y": 100}));
        assert!(world.borrow().sent.is_empty());
    }

    /// 移動を送っていない (待ちだけの) 経路は、待ちの途中で別のアプリが範囲を掛けてカーソルが寄せられても、
    /// 今どおり人の操作の 6 (範囲を読まない。何も送っていないのに「予定の位置に届かず」と言わない。D-151)。
    /// 始めは範囲なしで、2 回のカーソルの読みの後に範囲 (0, 200, 500, 500) が掛かり、(100, 100) が (100, 200) に寄る
    /// (OS で起こりうる場。範囲の外で始まった待ちに後から範囲が掛かる)
    #[test]
    fn clip_before_any_move_stays_plain_stop() {
        let mut w = World::new();
        w.clip_after_reads = vec![(2, Rect::new(0, 200, 500, 500))];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"wait","ms":300}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None);
        let w = world.borrow();
        assert!(w.sent.is_empty());
        assert_eq!(
            w.clip,
            Some(Rect::new(0, 200, 500, 500)),
            "待ちの途中で範囲が掛かった"
        );
        assert_eq!(w.cursor, Point::new(100, 200), "寄せられた");
    }

    const ALLOW_TARGET_AND_NOTEPAD: &str = "[allow]\nprocesses=[\"target\",\"notepad\"]\n";

    /// type の途中で前面が許可された別のプロセスに移れば、残りを送らずに 7 (target_changed) で止める (D-100)
    #[test]
    fn type_stops_when_foreground_moves_to_another_allowed_process() {
        let world = World::new().shared();
        world
            .borrow_mut()
            .foreground_after_sends
            .push((0, other("notepad.exe", 0x3000, 77)));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET_AND_NOTEPAD}")),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"abc","interval_ms":0}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::TARGET_CHANGED));
        // 途中まで送ったので、with_progress が「操作ごと打ち直さない」の前置きを足す
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(h.ends_with(hint(Hint::TargetChanged, Surface::Cli)), "{h}");
        assert_eq!(detail(&e)["window"]["pid"], 77);
        assert_eq!(detail(&e)["window"]["process"], "notepad.exe");
        assert_eq!(detail(&e)["pinned_pid"], 4242);
        assert_no_title(&e);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true, "最初の文字は送ってある");
        assert_eq!(world.borrow().sent.len(), 1, "残りは送らない");
    }

    /// 同じプロセスの別の窓 (type の Enter で開いたダイアログなど) への移りは止めない (D-100)
    #[test]
    fn type_continues_when_foreground_moves_within_same_process() {
        let world = World::new().shared();
        let mut dialog = window("target.exe", "#32770");
        dialog.hwnd = 0x2000;
        world.borrow_mut().foreground_after_sends.push((0, dialog));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"abc","interval_ms":0}"#),
        );
        r.unwrap();
        assert_eq!(world.borrow().sent.len(), 3);
    }

    /// 固定は操作ごと: 次の操作は新しい前面 (許可されていれば) に送る (D-100)
    #[test]
    fn foreground_pin_resets_for_each_action() {
        let world = World::new().shared();
        world
            .borrow_mut()
            .foreground_after_sends
            .push((0, other("notepad.exe", 0x3000, 77)));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET_AND_NOTEPAD}")),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"a"},{"type":"type","text":"b"}"#),
        );
        r.unwrap();
        assert_eq!(world.borrow().sent.len(), 2);
    }

    // --- key の repeat と keys_sent (D-168) ---

    /// 送った束が n 個になった後の最初の確認で止める (repeat の key の回の間に停止の目印が立つのを模す)
    struct StopWhenSent(Rc<RefCell<World>>, usize);

    impl StopSource for StopWhenSent {
        fn poll(&mut self) -> Option<StopReason> {
            (self.0.borrow().sent.len() >= self.1).then(|| StopReason::External {
                message: "test".into(),
            })
        }
    }

    /// 送った押下のうち、仮想キー vk のもの
    fn key_downs(world: &World, vk: u16) -> usize {
        world
            .all_events()
            .iter()
            .filter(|e| matches!(e, InputEvent::Key { vk: v, down: true, .. } if *v == vk))
            .count()
    }

    const VK_DOWN: u16 = 0x28;

    /// repeat 3 の down は 3 回の押下を送り、前面の確認 (ガード) は束ごとに掛かる (D-168)
    #[test]
    fn run_key_repeat_sends_each_press_through_guard() {
        let mut calls = Vec::new();
        for repeat in 1..=3 {
            let world = World::new().shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&format!(
                    r#"{{"type":"key","keys":"down","repeat":{repeat},"interval_ms":60}}"#
                )),
            );
            r.unwrap();
            let w = world.borrow();
            assert_eq!(w.sent.len(), repeat, "束は回数分");
            assert_eq!(key_downs(&w, VK_DOWN), repeat);
            calls.push(w.foreground_calls);
        }
        // 1 回増えるごとに前面の読みが同じ数だけ (0 より多く) 増える: 束ごとにガードを通している
        let per_press = calls[1] - calls[0];
        assert!(per_press > 0, "{calls:?}");
        assert_eq!(calls[2] - calls[1], per_press, "{calls:?}");
    }

    /// 2 回目の束の後 (回の間の待ち) に止められると 6 で、keys_sent は 2、partial。hint の頭に回数の一文 (D-168)
    #[test]
    fn run_key_repeat_stopped_midway_reports_keys_sent() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopWhenSent(world.clone(), 2)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(r#"{"type":"key","keys":"down","repeat":5,"interval_ms":60}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(progress(&e)["keys_sent"], 2);
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(progress(&e)["executed"], 0);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with(
                "actions[0] も途中まで行った (partial=true)。actions[0] の key は keys_sent=2 回送った (打ち直すなら残りの回数だけ)。"
            ),
            "{h}"
        );
        assert_eq!(key_downs(&world.borrow(), VK_DOWN), 2);
        // 出力の最上位に executed / partial と並んで出る (CLI と MCP は同じ to_json)
        let v = e.to_json();
        assert_eq!(v["keys_sent"], 2, "{v}");
        assert_eq!(v["partial"], true, "{v}");
    }

    /// 1 回目の前に断られれば keys_sent は 0 で partial でない。先頭の操作なら hint は元のまま。
    /// 前の操作の束は数えない (各操作の頭で 0 に戻す)
    #[test]
    fn run_key_repeat_refused_before_first_press_reports_zero() {
        let world = World::new().shared();
        world.borrow_mut().foreground = Some(chrome());
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"down","repeat":3}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(progress(&e)["keys_sent"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::KeyboardGuard, Surface::Cli))
        );
        assert!(world.borrow().sent.is_empty());

        // 1 つ目の key の束を送った後に前面が許可の外へ: 2 つ目の key の 1 回目の前に断る
        let world = World::new().shared();
        world
            .borrow_mut()
            .foreground_after_sends
            .push((0, chrome()));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"},{"type":"key","keys":"down","repeat":3}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert_eq!(progress(&e)["executed"], 1);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(progress(&e)["keys_sent"], 0, "1 つ目の操作の束を数えない");
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.starts_with(
                "actions[0] は実行済み (executed=1)。actions[1] の key は keys_sent=0 回送った (打ち直すなら残りの回数だけ)。"
            ),
            "{h}"
        );
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// repeat 1 の key や他の操作の失敗では keys_sent を出さない (D-168)
    #[test]
    fn run_keys_sent_absent_for_single_key_and_other_actions() {
        let cases = [
            // repeat 1 の key が 2 つ目で断られる
            (
                r#"{"type":"key","keys":"a"},{"type":"key","keys":"b"}"#,
                0,
                Some(1),
            ),
            // repeat 3 の key の後の type で断られる (失敗した操作は type)
            (
                r#"{"type":"key","keys":"down","repeat":3,"interval_ms":0},{"type":"type","text":"ab"}"#,
                2,
                Some(1),
            ),
            // type の途中で断られる
            (
                r#"{"type":"type","text":"abc","interval_ms":0}"#,
                0,
                Some(0),
            ),
        ];
        for (actions, after, index) in cases {
            let world = World::new().shared();
            world
                .borrow_mut()
                .foreground_after_sends
                .push((after, chrome()));
            let (r, _) = exec(
                &world,
                &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
                &mut StopSet::new(),
                &script(actions),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{actions}: {e}");
            assert_eq!(e.action_index, index, "{actions}");
            assert!(progress(&e).get("keys_sent").is_none(), "{actions}");
            assert!(e.to_json().get("keys_sent").is_none(), "{actions}");
            assert!(
                !e.hint.as_deref().unwrap().contains("keys_sent"),
                "{actions}"
            );
        }
    }

    /// repeat の enter は回ごとにフォーカスを動かしうるので、次の束の前にパスワード欄を読み直す (D-090、D-168)
    #[test]
    fn run_key_repeat_enter_rechecks_password_each_press() {
        let world = pw_world(Ok(Some(false)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"enter","repeat":2}"#),
        );
        r.unwrap();
        assert_eq!(world.borrow().focused_password_calls, 2);
        // フォーカスを動かさないキーは最初の束だけ
        let world = pw_world(Ok(Some(false)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a","repeat":2}"#),
        );
        r.unwrap();
        assert_eq!(world.borrow().focused_password_calls, 1);
        // 1 回目の enter の後にパスワード欄へ移れば、2 回目は送らずに 4
        let world = pw_world(Ok(Some(false)));
        world.borrow_mut().password_after_calls = Some((1, Ok(Some(true))));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"enter","repeat":2}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(progress(&e)["keys_sent"], 1);
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 3 回目の束の前に前面が許可された別のプロセスへ移れば 7 (target_changed)。hint の頭に keys_sent=2 と
    /// 残りの回数の一文が「以下は」より前に入り、書き替えた TargetChanged の文で終わる。CLI と MCP の両方 (D-168)
    #[test]
    fn run_key_repeat_target_changed_hint_names_keys_sent() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let world = World::new().shared();
            world
                .borrow_mut()
                .foreground_after_sends
                .push((1, other("notepad.exe", 0x3000, 77)));
            let e = exec_on_with(
                &world,
                &policy(&format!("{ENABLED}{ALLOW_TARGET_AND_NOTEPAD}")),
                &mut StopSet::new(),
                &script(r#"{"type":"key","keys":"down","repeat":4,"interval_ms":0}"#),
                &[],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
            assert_eq!(e.reason, Some(reason::TARGET_CHANGED));
            assert_eq!(progress(&e)["keys_sent"], 2);
            assert_eq!(progress(&e)["partial"], true);
            let h = e.hint.as_deref().unwrap();
            let sent = h.find("keys_sent=2").expect(h);
            assert!(h.contains("残りの回数だけ"), "{h}");
            assert!(sent < h.find("以下は").expect(h), "{h}");
            assert!(h.ends_with(hint(Hint::TargetChanged, surface)), "{h}");
            assert!(!h.contains("文字を打っている間に"), "{h}");
            assert!(!h.contains("全文を送り直す"), "{h}");
            assert_eq!(world.borrow().sent.len(), 2, "残りは送らない");
        }
    }

    /// ガード → 読む の順: 前面が許可されていなければ、読まずにガードの 7
    #[test]
    fn password_focus_not_read_when_foreground_not_allowed() {
        let world = pw_world(Ok(Some(true)));
        world.borrow_mut().foreground = Some(chrome());
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::KeyboardGuard, Surface::Cli))
        );
        let w = world.borrow();
        assert!(w.sent.is_empty());
        assert_eq!(w.focused_password_calls, 0);
    }

    /// 読んだ後に停止を確かめ直す: 手順の頭の check_stop の次 (読んだ後) で止まれば何も送らない
    #[test]
    fn password_focus_rechecks_stop_after_read() {
        let world = pw_world(Ok(Some(false)));
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.focused_password_calls, 1);
    }

    // --- 打ち始めにフォーカスがあった要素 (typed_into。D-246) ---

    /// 撮影の許可と password_input がどちらも真 (パスワード欄では断らないが、結果に出す要素のために読む)
    const PASSWORD_ALLOWED: &str =
        "[general]\ninput_enabled = true\ncapture_enabled = true\npassword_input = true\n";

    /// フォーカスの要素が読める world (パスワード欄ではない)
    fn typed_world() -> Rc<RefCell<World>> {
        let world = pw_world(Ok(Some(false)));
        world.borrow_mut().focused_element =
            Some(FocusedElement::new("edit".into(), "検索", "box"));
        world
    }

    fn typed_json(r: &RunReport) -> serde_json::Value {
        serde_json::to_value(r).unwrap()["typed_into"].take()
    }

    /// 失敗の進み具合に出た `typed_into` (無ければ None)
    fn typed_in_progress(e: &AppError) -> Option<&serde_json::Value> {
        progress(e).get("typed_into")
    }

    fn search_box() -> serde_json::Value {
        serde_json::json!({"type": "edit", "name": "検索", "automation_id": "box"})
    }

    /// type、key、key_down は操作ごとに 1 件。key_up は件を作らない
    #[test]
    fn typed_into_records_focus_for_type_key_and_key_down() {
        let world = typed_world();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(
                r#"{"type":"type","text":"ab"},{"type":"key","keys":"enter"},{"type":"key_down","keys":"a"},{"type":"key_up","keys":"a"}"#,
            ),
        );
        let r = r.unwrap();
        assert_eq!(r.executed, 4);
        assert_eq!(
            typed_json(&r),
            serde_json::json!([
                {"action_index": 0, "element": search_box()},
                {"action_index": 1, "element": search_box()},
                {"action_index": 2, "element": search_box()},
            ])
        );
        assert_eq!(world.borrow().focused_describe, [true, true, true]);
    }

    /// 読めなければ `element` は `null` (キーは省かない)。入力は送る
    #[test]
    fn typed_into_null_when_focus_unknown() {
        for focused in [Ok(None), Err(BackendError::Os("UIA の失敗".into()))] {
            let world = pw_world(focused.clone());
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(r#"{"type":"type","text":"ab"}"#),
            );
            let r = r.unwrap_or_else(|e| panic!("{focused:?}: {e}"));
            assert_eq!(
                typed_json(&r),
                serde_json::json!([{"action_index": 0, "element": null}]),
                "{focused:?}"
            );
            assert_eq!(world.borrow().sent.len(), 2, "{focused:?}");
        }
    }

    /// 撮影の許可が無ければ、名前を読まず、欄ごと出さない。パスワード欄の判定は今までどおり効く
    #[test]
    fn typed_into_absent_without_capture_permission() {
        for toml in [
            "[general]\ninput_enabled = true\ncapture_enabled = false\n".to_string(),
            format!("{ENABLED}[deny]\nactions = [\"screenshot\"]\n"),
        ] {
            let p = policy(&toml);
            let s = script(r#"{"type":"type","text":"a\tb"},{"type":"key","keys":"enter"}"#);
            let world = typed_world();
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
            let v = serde_json::to_value(r.unwrap()).unwrap();
            assert!(v.get("typed_into").is_none(), "{toml}: {v}");
            assert_eq!(world.borrow().focused_describe, [false; 3], "{toml}");

            let world = typed_world();
            world.borrow_mut().focused_password = Ok(Some(true));
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{toml}: {e}");
            assert!(world.borrow().sent.is_empty(), "{toml}");
            assert_eq!(world.borrow().focused_describe, [false], "{toml}");
        }
    }

    /// password_input を許す設定でも読むが、パスワードの要素でも時間切れでも断らない
    #[test]
    fn typed_into_read_when_password_input_allowed_but_never_refuses() {
        let s = script(r#"{"type":"type","text":"ab"}"#);
        for (focused, element) in [
            (Ok(Some(true)), search_box()),
            (
                Err(BackendError::TimedOut("時間切れ".into())),
                serde_json::Value::Null,
            ),
        ] {
            let world = typed_world();
            world.borrow_mut().focused_password = focused.clone();
            let (r, _) = exec(&world, &policy(PASSWORD_ALLOWED), &mut StopSet::new(), &s);
            let r = r.unwrap_or_else(|e| panic!("{focused:?}: {e}"));
            assert_eq!(
                typed_json(&r),
                serde_json::json!([{"action_index": 0, "element": element}]),
                "{focused:?}"
            );
            assert_eq!(world.borrow().sent.len(), 2, "{focused:?}");
        }
    }

    /// 許す設定で読んだときも、読んだ後に停止を確かめ直す
    #[test]
    fn typed_into_password_allowed_still_rechecks_stop() {
        let world = typed_world();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(
            &world,
            &policy(PASSWORD_ALLOWED),
            &mut stops,
            &script(r#"{"type":"key","keys":"a"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(typed_in_progress(&e), None);
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.focused_password_calls, 1);
    }

    /// 許す設定で読んだときも、読む間に前面が変われば 7。文は判定の設定によらず正しい言い方にする
    #[test]
    fn typed_into_password_allowed_still_rechecks_foreground() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let h = hint(Hint::ForegroundChanged, surface);
            assert!(h.contains("フォーカスの要素を確かめる間に"), "{h}");
            assert!(!h.contains("パスワード欄かを"), "{h}");
        }
        let world = typed_world();
        let mut moved = window("target.exe", "TargetClass");
        moved.hwnd = 0x2000;
        world.borrow_mut().foreground_after_password_read = Some(moved);
        let (r, _) = exec(
            &world,
            &policy(PASSWORD_ALLOWED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(
            e.message.contains("フォーカスの要素を確かめる間に"),
            "{}",
            e.message
        );
        assert!(!e.message.contains("パスワード欄かを"), "{}", e.message);
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::ForegroundChanged, Surface::Cli))
        );
        assert_eq!(typed_in_progress(&e), None);
        assert!(world.borrow().sent.is_empty());
    }

    /// type の途中の Tab や改行の後の読み直しでは、名前を読まず、件も増やさない
    #[test]
    fn typed_into_only_first_batch_of_type() {
        let world = typed_world();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"a\tb\nc"}"#),
        );
        assert_eq!(r.unwrap().typed_into.len(), 1);
        assert_eq!(world.borrow().focused_describe, [true, false, false]);
    }

    /// 打っていない操作の件は作らない: パスワード欄の 4、読んだ後のガードの 7、最初の束の送信の失敗。
    /// 前の操作の件は、後の操作が断られても失敗の進み具合に出る
    #[test]
    fn typed_into_not_recorded_when_nothing_sent() {
        let one = script(r#"{"type":"type","text":"ab"}"#);
        let p = policy(&format!("{ENABLED}{ALLOW_TARGET}"));

        let password = typed_world();
        password.borrow_mut().focused_password = Ok(Some(true));
        let guarded = typed_world();
        guarded.borrow_mut().foreground_after_password_read = Some(chrome());
        let failed = typed_world();
        failed.borrow_mut().refuse = Some(BackendError::Os("SendInput".into()));
        for (world, kind) in [
            (password, ErrorKind::PolicyDenied),
            (guarded, ErrorKind::ForegroundGuard),
            (failed, ErrorKind::OsError),
        ] {
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &one);
            let e = r.unwrap_err();
            assert_eq!(e.kind, kind, "{e}");
            assert_eq!(typed_in_progress(&e), None, "{e}");
            assert_eq!(world.borrow().focused_describe, [true], "読んではいる: {e}");
        }

        let world = typed_world();
        world.borrow_mut().password_after_calls = Some((1, Ok(Some(true))));
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"type","text":"ab"},{"type":"key","keys":"enter"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(
            typed_in_progress(&e),
            Some(&serde_json::json!([{"action_index": 0, "element": search_box()}]))
        );
    }

    /// 行き先がマウスの点で決まる操作 (クリック、修飾キーつきのクリック、drag の離す直前のキー) は件を作らない
    #[test]
    fn typed_into_skips_mouse_and_drag_keys() {
        for toml in [ENABLED, PASSWORD_ALLOWED] {
            let world = typed_world();
            let (r, _) = exec(
                &world,
                &policy(toml),
                &mut StopSet::new(),
                &script(
                    r#"{"type":"click","x":10,"y":10},{"type":"click","x":10,"y":10,"modifiers":["ctrl"]},{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40,"keys_before_release":"esc"}"#,
                ),
            );
            let r = r.unwrap_or_else(|e| panic!("{toml}: {e}"));
            assert_eq!(r.executed, 3, "{toml}");
            assert_eq!(r.typed_into, [], "{toml}");
            assert!(
                world.borrow().focused_describe.iter().all(|d| !d),
                "{toml}: {:?}",
                world.borrow().focused_describe
            );
        }
    }

    // --- 右クリックとドロップの点のパスワード欄 (D-149) ---

    const RIGHT_CLICK: &str = r#"{"type":"click","x":10,"y":10,"button":"right"}"#;
    const RIGHT_DRAG_4: &str = r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40,"button":"right"}"#;

    fn pt_world(r: Result<Option<bool>, BackendError>) -> Rc<RefCell<World>> {
        let mut w = World::new();
        w.point_password = r;
        w.shared()
    }

    fn sent_button_down(w: &World) -> bool {
        w.all_events()
            .iter()
            .any(|e| matches!(e, InputEvent::Button { down: true, .. }))
    }

    fn checks_of(action: &str) -> Vec<MouseCheck> {
        let s = script(action);
        password_mouse_checks(&crate::plan::plan(&s.actions[0]).unwrap())
    }

    /// 束の後に押されたままのボタンの数え (`State::apply` と共有)
    #[test]
    fn held_after_counts_downs_and_ups() {
        let b = |button, down| InputEvent::Button { button, down };
        assert_eq!(
            held_after(&[], &[b(Button::Left, true)]),
            vec![Button::Left]
        );
        assert_eq!(
            held_after(&[Button::Left], &[b(Button::Left, false)]),
            Vec::<Button>::new()
        );
        assert_eq!(
            held_after(&[], &[b(Button::Right, true), b(Button::Right, false)]),
            Vec::<Button>::new()
        );
    }

    /// 読む束と点: 左の click は無し、右の click は押す点、drag は押下の束で離す点 (ガードを先に試す)、
    /// 右の drag は同じ束に押す点と離す点の順
    #[test]
    fn password_mouse_checks_right_click_and_drag_drop() {
        let from = Point::new(10, 10);
        let to = Point::new(200, 10);
        assert!(checks_of(r#"{"type":"click","x":10,"y":10}"#).is_empty());
        assert!(checks_of(r#"{"type":"click","x":10,"y":10,"modifiers":["ctrl"]}"#).is_empty());
        assert!(checks_of(r#"{"type":"move","x":10,"y":10}"#).is_empty());
        assert!(checks_of(r#"{"type":"scroll","x":10,"y":10,"clicks":-2}"#).is_empty());
        assert_eq!(
            checks_of(RIGHT_CLICK),
            vec![MouseCheck {
                step: 0,
                point: from,
                guard_first: false
            }]
        );
        assert_eq!(
            checks_of(r#"{"type":"double_click","x":10,"y":10,"button":"right"}"#),
            vec![MouseCheck {
                step: 0,
                point: from,
                guard_first: false
            }]
        );
        // drag の手順は 移動の束 → Sleep → 押下の束 (添字 2) → 補間 → 離す束
        let steps = crate::plan::plan(&script(DRAG_4).actions[0]).unwrap();
        assert!(matches!(
            &steps[2],
            Step::Batch { events, .. } if is_button(events, true)
        ));
        assert_eq!(
            checks_of(DRAG_4),
            vec![MouseCheck {
                step: 2,
                point: to,
                guard_first: true
            }]
        );
        assert_eq!(
            checks_of(RIGHT_DRAG_4),
            vec![
                MouseCheck {
                    step: 2,
                    point: from,
                    guard_first: false
                },
                MouseCheck {
                    step: 2,
                    point: to,
                    guard_first: true
                }
            ]
        );
    }

    /// 押して保つ click (D-181) の操作の JSON
    fn hold_click(button: &str, modifiers: &str) -> String {
        format!(r#"{{"type":"click","x":10,"y":10,"button":"{button}","hold_ms":300{modifiers}}}"#)
    }

    const DRAG_SAME_POINT: &str =
        r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":10,"y":10},"steps":2,"duration_ms":40}"#;

    fn plan_of(action: &str) -> Vec<Step> {
        crate::plan::plan(&script(action).actions[0]).unwrap()
    }

    /// 保つ click の形は計画の「押下の束 → 待ち → 離しの束」だけ。保たない click、double_click、同じ点の drag
    /// (補間の移動の束が間に入る) は当たらない (D-181)
    #[test]
    fn hold_click_shape_matches_only_hold_click_plan() {
        for b in ["left", "right", "middle"] {
            assert!(hold_click_shape(&plan_of(&hold_click(b, ""))), "{b}");
            let m = hold_click(b, r#","modifiers":["ctrl","shift"]"#);
            assert!(hold_click_shape(&plan_of(&m)), "{m}");
            // 次が type・key・key_down・key_up なら、validate が離しの束の後に待ちを足す (D-059、D-189)
            let mut settled = plan_of(&hold_click(b, ""));
            settled.push(Step::Sleep {
                ms: crate::plan::CLICK_SETTLE_MS,
            });
            assert!(hold_click_shape(&settled), "{b} + settle");
            // 待ち以外の手順が続けば当たらない
            let mut more = plan_of(&hold_click(b, ""));
            more.push(more[0].clone());
            assert!(!hold_click_shape(&more), "{b} + batch");
        }
        for action in [
            r#"{"type":"click","x":10,"y":10}"#,
            r#"{"type":"click","x":10,"y":10,"modifiers":["ctrl"]}"#,
            r#"{"type":"double_click","x":10,"y":10}"#,
            DRAG_SAME_POINT,
            DRAG_4,
        ] {
            assert!(!hold_click_shape(&plan_of(action)), "{action}");
        }
    }

    /// 保つ click のパスワード欄の判定の点は保たない click と同じ: 左と中は読まず、右は押す点 (D-149、D-181)。
    /// 同じ点の drag は今までどおり離す点 (ドロップ) を読む
    #[test]
    fn password_mouse_checks_hold_click_like_unheld_click() {
        let p = Point::new(10, 10);
        assert!(checks_of(&hold_click("left", "")).is_empty());
        assert!(checks_of(&hold_click("middle", "")).is_empty());
        assert!(checks_of(&hold_click("left", r#","modifiers":["ctrl"]"#)).is_empty());
        assert_eq!(
            checks_of(&hold_click("right", "")),
            vec![MouseCheck {
                step: 0,
                point: p,
                guard_first: false
            }]
        );
        assert_eq!(
            checks_of(DRAG_SAME_POINT),
            vec![MouseCheck {
                step: 2,
                point: p,
                guard_first: true
            }]
        );
    }

    /// 保つ click は押下の束と離しの束の 2 回で送り、その間に hold_ms の待ちがある (D-181)
    #[test]
    fn hold_click_sends_press_then_release_after_hold() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&hold_click("left", "")),
        );
        assert_eq!(r.unwrap().executed, 1);
        let w = world.borrow();
        let left = |down| InputEvent::Button {
            button: Button::Left,
            down,
        };
        assert_eq!(
            w.sent,
            vec![
                vec![InputEvent::MoveTo { x: 10, y: 10 }, left(true)],
                vec![InputEvent::MoveTo { x: 10, y: 10 }, left(false)],
            ]
        );
        assert!(
            w.sent_at_ms[1] - w.sent_at_ms[0] >= 300,
            "{:?}",
            w.sent_at_ms
        );
    }

    /// 保つ間に人がカーソルを動かして止まれば、後始末は押した点へ戻ってボタンを離す。partial は真 (D-181)
    #[test]
    fn hold_click_stopped_during_hold_releases_button() {
        let mut w = World::new();
        w.user_moves.push((0, Point::new(2000, 1500)));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&hold_click("left", "")),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], true);
        let w = world.borrow();
        assert_eq!(
            w.sent[1..],
            [
                vec![InputEvent::MoveTo { x: 10, y: 10 }],
                vec![InputEvent::Button {
                    button: Button::Left,
                    down: false
                }],
            ],
            "{:?}",
            w.sent
        );
    }

    /// 修飾キーつきの保つ click が保つ間に止まれば、後始末はボタンを先に離してから修飾キーを離す。後始末は
    /// 離す方向だけで、抑えのキー (0xE8) も押下も送らない (D-137、D-181)
    #[test]
    fn hold_modifier_click_stopped_releases_button_before_keys() {
        let mut w = World::new();
        w.user_moves.push((0, Point::new(2000, 1500)));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&hold_click("left", r#","modifiers":["ctrl"]"#)),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::Stopped);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 4, "{:?}", w.sent);
        assert_eq!(
            w.sent[1..],
            [
                vec![InputEvent::MoveTo { x: 10, y: 10 }],
                vec![InputEvent::Button {
                    button: Button::Left,
                    down: false
                }],
                vec![InputEvent::Key {
                    vk: 0x11,
                    down: false,
                    extended: false
                }],
            ],
            "{:?}",
            w.sent
        );
        assert!(
            w.sent[1..]
                .iter()
                .flatten()
                .all(|e| e.is_release() || matches!(e, InputEvent::MoveTo { .. })),
            "後始末は離す方向だけ: {:?}",
            w.sent
        );
    }

    /// 保つ click の離しの束が点の下の窓のガードで断られたら 7。押したボタンは後始末で離し、hint は drag の途中の
    /// 文に差し替えない (元のマウスのガードの文。D-181)
    #[test]
    fn hold_click_release_refused_under_point_keeps_mouse_hint() {
        let mut w = World::new();
        w.windows_at = vec![(Rect::new(0, 0, 3000, 2000), chrome())];
        // 押下の束のガード (t = 0) の後、保つ間に点の下が許可の外の窓になる
        w.windows_at_from_ms = Some(1);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(&hold_click("left", "")),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(
            !h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        assert!(h.ends_with(hint(Hint::MouseGuard, Surface::Cli)), "{h}");
        assert_eq!(progress(&e)["partial"], true);
        let w = world.borrow();
        assert!(w.sent.iter().any(|b| b.contains(&InputEvent::Button {
            button: Button::Left,
            down: true
        })));
        assert!(
            is_button(w.sent.last().unwrap(), false),
            "押したボタンは離す: {:?}",
            w.sent
        );
    }

    /// 修飾キーつきの保つ click の離しの束が前面のガードで断られても 7 で、hint は drag の途中の文に差し替えない。
    /// 後始末はボタン → 修飾キーの順に離す (D-181)
    #[test]
    fn hold_modifier_click_release_refused_by_foreground_keeps_hint() {
        let mut w = World::new();
        w.foreground_after_sends.push((0, chrome()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(&hold_click("left", r#","modifiers":["ctrl"]"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("修飾キーつきのクリック"), "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(
            !h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        assert!(h.ends_with(hint(Hint::KeyboardGuard, Surface::Cli)), "{h}");
        let w = world.borrow();
        let n = w.sent.len();
        assert_eq!(
            w.sent[n - 2..],
            [
                vec![InputEvent::Button {
                    button: Button::Left,
                    down: false
                }],
                vec![InputEvent::Key {
                    vk: 0x11,
                    down: false,
                    extended: false
                }],
            ],
            "{:?}",
            w.sent
        );
    }

    /// 保つ左と中のクリックは、点がパスワード欄でも読まず断らない (保たない click と同じ。D-149、D-181)
    #[test]
    fn password_point_not_read_for_hold_left_and_middle_click() {
        for b in ["left", "middle"] {
            let world = pt_world(Ok(Some(true)));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&hold_click(b, "")),
            );
            r.unwrap_or_else(|e| panic!("{b}: {e}"));
            let w = world.borrow();
            assert_eq!(w.sent.len(), 2, "{b}: {:?}", w.sent);
            assert_eq!(w.point_password_calls, 0, "{b}");
        }
    }

    /// 保つ右クリックは押す点を読み、パスワード欄なら何も押さずに 4。同じ点の drag は今までどおり離す点で断る
    #[test]
    fn password_point_refuses_hold_right_click_and_same_point_drag() {
        for action in [hold_click("right", ""), DRAG_SAME_POINT.to_string()] {
            let world = pt_world(Ok(Some(true)));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&action),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{action}: {e}");
            assert_eq!(
                e.deny.as_ref().map(|d| d.rule),
                Some("general.password_input")
            );
            let w = world.borrow();
            assert_eq!(
                w.point_password_points,
                vec![Point::new(10, 10)],
                "{action}"
            );
            assert!(!sent_button_down(&w), "{action}: {:?}", w.sent);
        }
    }

    /// 保つ左クリックの次が type なら、validate が足す待ち (D-059) が手順の末尾にあっても保つ click と判定する。
    /// 点がパスワード欄でも click は読まずに押して離し、断りは type の側 (フォーカスの判定) で起きる (D-181)
    #[test]
    fn password_point_not_read_for_hold_click_followed_by_type() {
        let mut w = World::new();
        w.point_password = Ok(Some(true));
        w.focused_password = Ok(Some(true));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{},{{"type":"type","text":"ab"}}"#,
                hold_click("left", "")
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(e.action_index, Some(1), "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.ends_with(hint(Hint::PasswordField, Surface::Cli)), "{h}");
        assert_eq!(progress(&e)["executed"], 1);
        let w = world.borrow();
        assert_eq!(w.point_password_calls, 0);
        let left = |down| InputEvent::Button {
            button: Button::Left,
            down,
        };
        assert_eq!(
            w.sent,
            vec![
                vec![InputEvent::MoveTo { x: 10, y: 10 }, left(true)],
                vec![InputEvent::MoveTo { x: 10, y: 10 }, left(false)],
            ]
        );
    }

    /// 保つ click の次が key でも (末尾に待ちが足される)、離しの束が点の下の窓のガードで断られたときの hint は
    /// drag の途中の文に差し替えない (D-181)
    #[test]
    fn hold_click_followed_by_key_release_refused_keeps_mouse_hint() {
        let mut w = World::new();
        w.windows_at = vec![(Rect::new(0, 0, 3000, 2000), chrome())];
        w.windows_at_from_ms = Some(1);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(&format!(
                r#"{},{{"type":"key","keys":"enter"}}"#,
                hold_click("left", "")
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(0), "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("partial=true"), "{h}");
        assert!(
            !h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        assert!(h.ends_with(hint(Hint::MouseGuard, Surface::Cli)), "{h}");
        let w = world.borrow();
        assert!(
            is_button(w.sent.last().unwrap(), false),
            "押したボタンは離す: {:?}",
            w.sent
        );
    }

    const KEY_HOLD_ENTER_A: &str = r#"{"type":"key_down","keys":"enter"},{"type":"type","text":"a"},{"type":"key_up","keys":"enter"}"#;

    fn vk_return(down: bool) -> InputEvent {
        InputEvent::Key {
            vk: 0x0D,
            down,
            extended: false,
        }
    }

    fn unicode_a(down: bool) -> InputEvent {
        InputEvent::Unicode {
            unit: u16::from(b'a'),
            down,
        }
    }

    /// [key_down enter, type a, key_up enter] は Enter の押下 → a → Enter の離しの順に送り、後始末の束は無い (D-189)
    #[test]
    fn run_key_down_type_key_up_sends_in_order() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(KEY_HOLD_ENTER_A),
        );
        assert_eq!(r.unwrap().executed, 3);
        let w = world.borrow();
        assert_eq!(
            w.sent,
            vec![
                vec![vk_return(true)],
                vec![unicode_a(true), unicode_a(false)],
                vec![vk_return(false)],
            ]
        );
    }

    /// 押したままの間の type が前面のガードで断られたら 7。押した Enter は後始末で離し、進み具合の released_keys と
    /// hint の頭の一文で key_down から送り直すよう言う (D-189)
    #[test]
    fn run_key_hold_failure_releases_held_key() {
        let world = World::new().shared();
        world
            .borrow_mut()
            .foreground_after_sends
            .push((0, chrome()));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(KEY_HOLD_ENTER_A),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(1), "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("残りの操作の先頭に key_down を足して"), "{h}");
        assert!(
            h.starts_with("押したままは途切れた (後始末で離した: enter)。"),
            "{h}"
        );
        assert!(h.ends_with(hint(Hint::KeyboardGuard, Surface::Cli)), "{h}");
        assert_eq!(progress(&e)["released_keys"], serde_json::json!(["enter"]));
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2, "{:?}", w.sent);
        assert!(
            w.sent.last().unwrap().contains(&vk_return(false)),
            "{:?}",
            w.sent
        );
    }

    /// key_down の後に前面が許可された別のプロセスに移れば、次の type の最初の束で 7 target_changed (操作をまたぐ
    /// 固定。D-189)。partial は偽、hint は押したままの形 (残りだけを送ると言わない)。Enter は後始末で離す
    #[test]
    fn run_key_hold_target_changed_between_actions() {
        let world = World::new().shared();
        world
            .borrow_mut()
            .foreground_after_sends
            .push((0, other("notepad.exe", 0x3000, 77)));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET_AND_NOTEPAD}")),
            &mut StopSet::new(),
            &script(KEY_HOLD_ENTER_A),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::TARGET_CHANGED));
        assert_eq!(e.action_index, Some(1), "{e}");
        assert!(
            e.message
                .contains("押したままの間に前面が別のプロセスの窓に変わった"),
            "{e}"
        );
        assert_eq!(detail(&e)["pinned_pid"], 4242);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(progress(&e)["executed"], 1);
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("key_down を足して"), "{h}");
        assert!(!h.contains("残りだけを送る"), "{h}");
        assert!(
            h.ends_with(hint(Hint::TargetChangedHeld, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.sent, vec![vec![vk_return(true)], vec![vk_return(false)]]);
    }

    /// key_up で押したままが無くなれば固定の pid を外す (D-189)。その後に前面が許可された別のプロセスに移っても
    /// 次の type は 7 target_changed にならずに送る。後の失敗には released_keys も押したままの一文も付かない
    #[test]
    fn run_key_up_clears_hold_pin() {
        let world = World::new().shared();
        {
            let mut w = world.borrow_mut();
            w.foreground_after_sends
                .push((1, other("notepad.exe", 0x3000, 77)));
            w.foreground_after_sends.push((2, chrome()));
        }
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET_AND_NOTEPAD}")),
            &mut StopSet::new(),
            &script(
                r#"{"type":"key_down","keys":"enter"},{"type":"key_up","keys":"enter"},{"type":"type","text":"a"},{"type":"type","text":"a"}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_ne!(e.reason, Some(reason::TARGET_CHANGED), "{e}");
        assert_eq!(e.action_index, Some(3), "{e}");
        assert_eq!(progress(&e)["executed"], 3);
        assert!(progress(&e).get("released_keys").is_none(), "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(!h.contains("押したままは途切れた"), "{h}");
        let w = world.borrow();
        assert_eq!(
            w.sent,
            vec![
                vec![vk_return(true)],
                vec![vk_return(false)],
                vec![unicode_a(true), unicode_a(false)],
            ]
        );
    }

    /// 押したままの間の type の途中で前面が移れば 7 target_changed で partial は真。hint は押したままの形 (D-189)
    #[test]
    fn run_key_hold_target_changed_mid_type() {
        let world = World::new().shared();
        world
            .borrow_mut()
            .foreground_after_sends
            .push((1, other("notepad.exe", 0x3000, 77)));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET_AND_NOTEPAD}")),
            &mut StopSet::new(),
            &script(
                r#"{"type":"key_down","keys":"enter"},{"type":"type","text":"ab","interval_ms":0},{"type":"key_up","keys":"enter"}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.reason, Some(reason::TARGET_CHANGED), "{e}");
        assert_eq!(e.action_index, Some(1), "{e}");
        assert_eq!(progress(&e)["partial"], true);
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("key_down を足して"), "{h}");
        assert!(!h.contains("残りだけを送る"), "{h}");
        assert!(
            h.ends_with(hint(Hint::TargetChangedHeld, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.sent.len(), 3, "{:?}", w.sent);
        assert_eq!(w.sent[2], vec![vk_return(false)]);
    }

    /// 離しだけの束 (key_up) はパスワード欄の判定を呼ばない。押した後にフォーカスがパスワード欄に移っても
    /// key_up は 4 にならず送られる (D-189)
    #[test]
    fn run_key_up_skips_password_check() {
        let mut w = World::new();
        w.focused_password = Ok(Some(false));
        w.password_after_calls = Some((1, Ok(Some(true))));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"key_down","keys":"enter"},{"type":"key_up","keys":"enter"}"#),
        );
        r.unwrap();
        let w = world.borrow();
        assert_eq!(w.focused_password_calls, 1, "key_down だけが読む");
        assert_eq!(w.sent, vec![vec![vk_return(true)], vec![vk_return(false)]]);
    }

    /// 押したままの間の待ちで止まれば 6。Enter は後始末で離し、hint の頭で key_down から送り直すよう言う (D-189)
    #[test]
    fn run_key_hold_stop_releases_held_key() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(2)));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut stops,
            &script(
                r#"{"type":"key_down","keys":"enter"},{"type":"wait","ms":50},{"type":"key_up","keys":"enter"}"#,
            ),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(1), "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("key_down を足して"), "{h}");
        assert_eq!(progress(&e)["released_keys"], serde_json::json!(["enter"]));
        let w = world.borrow();
        assert_eq!(w.sent, vec![vec![vk_return(true)], vec![vk_return(false)]]);
    }

    /// 押して保つ修飾クリック (D-181) の失敗は key_down ではないので、押したままの一文も released_keys も出さない
    #[test]
    fn run_hold_click_failure_has_no_held_keys_note() {
        let mut w = World::new();
        w.foreground_after_sends.push((0, chrome()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(&hold_click("left", r#","modifiers":["ctrl"]"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(!h.contains(crate::hint::HELD_KEYS_RELEASED_NOTE), "{h}");
        assert!(progress(&e).get("released_keys").is_none(), "{e:?}");
    }

    /// 既定の設定で右クリックの点がパスワード欄なら、何も押さずに 4 (`detail.point` は押す点)
    #[test]
    fn password_point_refuses_right_click_by_default() {
        let world = pt_world(Ok(Some(true)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(RIGHT_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            Some("general.password_input")
        );
        assert!(e.deny.as_ref().and_then(|d| d.fix.as_deref()).is_some());
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::PasswordFieldMouse, Surface::Cli))
        );
        assert_eq!(detail(&e)["point"]["x"], 10);
        assert_eq!(detail(&e)["point"]["y"], 10);
        assert!(detail(&e).get("window").is_none(), "{:?}", e.detail);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.point_password_calls, 1);
        assert_eq!(w.point_password_points, vec![Point::new(10, 10)]);
        assert_eq!(w.focused_password_calls, 0);
    }

    /// 2 つ目の操作の右クリック: 誤りの添字は操作の添字 (手順の添字ではない)
    #[test]
    fn password_point_uses_action_index_for_second_action() {
        let world = pt_world(Ok(Some(true)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"move","x":5,"y":5}},{RIGHT_CLICK}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(e.action_index, Some(1));
        let w = world.borrow();
        assert_eq!(w.point_password_calls, 1);
        assert!(!sent_button_down(&w), "{:?}", w.sent);
        assert_eq!(w.sent.len(), 1, "move だけ: {:?}", w.sent);
    }

    /// 左クリック (修飾つきも)、移動、スクロールでは点を読まずに送る
    #[test]
    fn password_point_not_read_for_left_click_move_scroll() {
        for action in [
            r#"{"type":"click","x":10,"y":10}"#,
            r#"{"type":"click","x":10,"y":10,"modifiers":["ctrl"]}"#,
            r#"{"type":"double_click","x":10,"y":10}"#,
            r#"{"type":"move","x":10,"y":10}"#,
            r#"{"type":"scroll","x":10,"y":10,"clicks":-1}"#,
        ] {
            let world = pt_world(Ok(Some(true)));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(action),
            );
            r.unwrap_or_else(|e| panic!("{action}: {e}"));
            let w = world.borrow();
            assert!(!w.sent.is_empty(), "{action}");
            assert_eq!(w.point_password_calls, 0, "{action}");
        }
    }

    /// drag の離す点がパスワード欄なら、押す前に 4 (ボタンを押していないので、押されたままにならない)
    #[test]
    fn password_point_refuses_drop_before_pressing() {
        let world = pt_world(Ok(Some(true)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            Some("general.password_input")
        );
        assert_eq!(detail(&e)["point"]["x"], 200);
        assert_eq!(detail(&e)["point"]["y"], 10);
        let w = world.borrow();
        assert_eq!(w.point_password_points, vec![Point::new(200, 10)]);
        assert!(!sent_button_down(&w), "{:?}", w.sent);
        assert!(
            !w.all_events()
                .iter()
                .any(|e| matches!(e, InputEvent::Button { .. })),
            "離しも送らない: {:?}",
            w.sent
        );
    }

    /// 右の drag は押す点と離す点の両方を読む。離す点がパスワード欄なら 4 で何も押さない
    #[test]
    fn password_point_right_drag_reads_both_points() {
        let world = pt_world(Ok(Some(false)));
        world.borrow_mut().point_password_after_calls = Some((1, Ok(Some(true))));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(RIGHT_DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(detail(&e)["point"]["x"], 200);
        let w = world.borrow();
        assert_eq!(
            w.point_password_points,
            vec![Point::new(10, 10), Point::new(200, 10)]
        );
        assert!(!sent_button_down(&w), "{:?}", w.sent);
    }

    /// 離す点が許可の外なら読まずに飛ばし、結果は今と同じ (途中の点で 7、押してあり、離してある。D-132)
    #[test]
    fn password_point_not_read_when_drop_point_not_allowed() {
        let world = drag_world(chrome());
        world.borrow_mut().point_password = Ok(Some(true));
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(detail(&e)["point"]["x"], 105);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.point_password_calls, 0);
        assert!(
            w.sent.contains(&anchored_left(10, 10, true)),
            "{:?}",
            w.sent
        );
        assert!(is_button(w.sent.last().unwrap(), false), "{:?}", w.sent);
    }

    /// ガード → 読む の順: 右クリックの点の下が許可の外の窓なら、読まずに束のガードの 7 で何も送らない
    #[test]
    fn password_point_not_read_when_right_click_point_not_allowed() {
        let world = pt_world(Ok(Some(true)));
        world.borrow_mut().windows_at = vec![(Rect::new(0, 0, 3000, 2000), chrome())];
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(RIGHT_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::MouseGuard, Surface::Cli))
        );
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.point_password_calls, 0);
    }

    /// 読む間に右クリックの点の下が許可の外の窓になれば、取り直したガードの 7 で何も送らない
    #[test]
    fn password_point_rechecks_guard_after_read() {
        let world = pt_world(Ok(Some(false)));
        world.borrow_mut().windows_at_after_point_read =
            Some(vec![(Rect::new(0, 0, 3000, 2000), chrome())]);
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(RIGHT_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::MouseGuard, Surface::Cli))
        );
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.point_password_calls, 1);
    }

    /// ドロップの点を読む間に押す点 (from) の下が許可の外の窓になれば、押す束のガードの取り直しで 7、押さない
    #[test]
    fn password_point_drop_read_rechecks_press_guard() {
        let world = pt_world(Ok(Some(false)));
        world.borrow_mut().windows_at_after_point_read =
            Some(vec![(Rect::new(0, 0, 50, 50), chrome())]);
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(detail(&e)["point"]["x"], 10);
        let w = world.borrow();
        assert_eq!(w.point_password_points, vec![Point::new(200, 10)]);
        assert!(!sent_button_down(&w), "{:?}", w.sent);
    }

    /// ドロップの点を読んだ後に停止を確かめ直す: 読んだ後の確認で止まれば押さない
    #[test]
    fn password_point_drop_read_rechecks_stop() {
        let world = pt_world(Ok(Some(false)));
        let mut stops = StopSet::new();
        // 停止の確認は、移動の束の頭 (1)、Sleep の頭 (2)、Sleep の中で STOP_POLL_MS ごとに 1 回ずつ、押下の束の
        // 頭で 1 回。その次 (読んだ後の取り直し) で止める。Sleep の長さは plan の drag の手順 (添字 1) から読む
        let steps = crate::plan::plan(&script(DRAG_4).actions[0]).unwrap();
        let Step::Sleep { ms: settle } = steps[1] else {
            panic!("drag の 2 つ目の手順は Sleep: {steps:?}");
        };
        let polls = 2 + settle.div_ceil(STOP_POLL_MS) + 1;
        stops.push(Box::new(StopAfterPolls(polls as u32)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(DRAG_4));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let w = world.borrow();
        assert_eq!(w.point_password_calls, 1);
        assert!(!sent_button_down(&w), "{:?}", w.sent);
    }

    /// ctrl つきの右クリック: 読む間に前面が許可の外の窓になれば、取り直した前面のガード (D-137) の 7 で何も送らない
    #[test]
    fn password_point_rechecks_foreground_for_modifier_right_click() {
        let world = pt_world(Ok(Some(false)));
        world.borrow_mut().foreground_after_password_read = Some(chrome());
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10,"button":"right","modifiers":["ctrl"]}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert!(e.message.contains("修飾キーつきのクリック"), "{e}");
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.point_password_calls, 1);
    }

    /// 全層が password_input 真なら、点を読まずに送る
    #[test]
    fn password_point_allowed_by_config_does_not_read() {
        let p = policy("[general]\ninput_enabled = true\npassword_input = true\n");
        for action in [RIGHT_CLICK, DRAG_4] {
            let world = pt_world(Ok(Some(true)));
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(action));
            r.unwrap_or_else(|e| panic!("{action}: {e}"));
            let w = world.borrow();
            assert!(sent_button_down(&w), "{action}");
            assert_eq!(w.point_password_calls, 0, "{action}");
        }
    }

    /// 時間切れは 8 で何も押さない。読めない (`Ok(None)`、時間切れでない `Err`) なら送る (fail-open)
    #[test]
    fn password_point_timeout_refuses_and_unknown_passes() {
        let world = pt_world(Err(BackendError::TimedOut("時間切れ".into())));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(RIGHT_CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert!(
            e.message.contains("パスワード欄かの判定") && e.message.contains("押さずに断った"),
            "{}",
            e.message
        );
        assert!(
            e.message.contains(Executor::PASSWORD_CHECK_TIMEOUT_NEXT),
            "{}",
            e.message
        );
        assert!(world.borrow().sent.is_empty());
        for r in [
            Ok(None),
            Err(BackendError::Os("UIA の失敗".into())),
            Err(BackendError::OutOfScope("フィクスチャの外".into())),
        ] {
            let world = pt_world(r.clone());
            let (res, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(RIGHT_CLICK),
            );
            res.unwrap_or_else(|e| panic!("{r:?}: {e}"));
            let w = world.borrow();
            assert!(sent_button_down(&w), "{r:?}");
            assert_eq!(w.point_password_calls, 1, "{r:?}");
        }
    }

    /// 右クリックの点を読んだ後に停止を確かめ直す: 手順の頭の check_stop の次 (読んだ後) で止まれば何も送らない
    #[test]
    fn password_point_rechecks_stop_after_read() {
        let world = pt_world(Ok(Some(false)));
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(RIGHT_CLICK));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.point_password_calls, 1);
    }

    // --- 操作に入る前の読み取りの判定 (D-066) ---

    const SHOT: &str = r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":4,"h":3}}"#;
    const CLOSE_A: &str = r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#;

    fn winlogon() -> InputDesktop {
        InputDesktop::Other {
            name: Some("Winlogon".into()),
        }
    }

    fn cursor_locked() -> BackendError {
        BackendError::DesktopUnavailable("GetCursorPos が失敗 (GetLastError=5)".into())
    }

    /// 閉じる対象のメモ帳がある world。前面は無い (ロック中は GetForegroundWindow が null)
    fn close_world() -> World {
        let mut w = World::new();
        w.foreground = None;
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w
    }

    /// 何も送っていない 14: 進み具合が無く、何にも触れていない
    fn assert_desktop_refused(world: &Rc<RefCell<World>>, e: &AppError, why: &str) {
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert_eq!(e.kind.exit_code(), 14);
        assert_eq!(e.reason, Some(why));
        assert_eq!(e.action_index, None);
        assert!(e.progress.is_none(), "{e}");
        assert!(e.to_json().get("executed").is_none());
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert!(w.focus_calls.is_empty());
        assert!(w.close_calls.is_empty());
        assert_eq!(w.keys_held_calls, 0, "14 の後は keys_held を見ない");
    }

    /// セーバー中の click は何も送らず 14 `screensaver`
    #[test]
    fn preflight_screensaver_refuses_click_with_14() {
        let mut w = World::new();
        w.input_desktop = Ok(InputDesktop::ScreenSaver {
            name: Some("Screen-saver".into()),
        });
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10}"#),
        );
        let e = r.unwrap_err();
        assert_desktop_refused(&world, &e, reason::SCREENSAVER);
        assert_eq!(
            *detail(&e),
            serde_json::json!({"input_desktop": "Screen-saver"})
        );
        assert_eq!(world.borrow().cursor_reads, 0, "カーソルより先に断る");
    }

    /// 別のデスクトップ (Winlogon) では、key、focus だけ、screenshot だけの操作列も 14 `other_desktop`
    #[test]
    fn preflight_other_desktop_refuses_key_focus_and_screenshot_with_14() {
        for actions in [
            r#"{"type":"key","keys":"a"}"#,
            r#"{"type":"focus","process":"notepad.exe"}"#,
            SHOT,
        ] {
            let mut w = close_world();
            w.input_desktop = Ok(winlogon());
            let world = w.shared();
            let (r, images) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(actions),
            );
            let e = r.unwrap_err();
            assert_desktop_refused(&world, &e, reason::OTHER_DESKTOP);
            assert_eq!(
                *detail(&e),
                serde_json::json!({"input_desktop": "Winlogon"}),
                "{actions}"
            );
            assert!(e.message.contains("Winlogon"), "{}", e.message);
            assert!(images.written.is_empty(), "撮っていない: {actions}");
        }
        // 名前が読めない (開けない) ときは null
        let mut w = World::new();
        w.input_desktop = Ok(InputDesktop::Other { name: None });
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &script(SHOT));
        let e = r.unwrap_err();
        assert_desktop_refused(&world, &e, reason::OTHER_DESKTOP);
        assert_eq!(*detail(&e), serde_json::json!({"input_desktop": null}));
    }

    /// ロック中 (カーソルが 5 で読めない) でも、close だけの操作列は監視なしで閉じる。間に wait があっても同じ
    #[test]
    fn preflight_close_only_runs_unmonitored_while_locked() {
        for actions in [
            CLOSE_A.to_string(),
            format!(r#"{{"type":"wait","ms":200}},{CLOSE_A}"#),
        ] {
            let mut w = close_world();
            w.input_desktop = Ok(winlogon());
            w.cursor_fail_after_reads = Some((0, cursor_locked()));
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&actions),
            );
            let report = r.unwrap_or_else(|e| panic!("{actions}: {e}"));
            assert_eq!(report.closed.len(), 1, "{actions}");
            assert!(report.closed[0].gone);
            assert!(!report.closed[0].hidden);
            let w = world.borrow();
            assert_eq!(w.close_calls, vec![0x20]);
            assert!(w.sent.is_empty());
            assert_eq!(w.keys_held_calls, 0, "入力が無いので keys_held を見ない");
        }
    }

    /// close だけの操作列でも、5 以外のカーソルの読みの失敗は今までどおり 8 (監視が黙って外れない)
    #[test]
    fn preflight_close_only_with_other_cursor_failure_is_8() {
        let mut w = close_world();
        w.cursor_fail_after_reads = Some((0, BackendError::Os("GetCursorPos".into())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLOSE_A),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert!(world.borrow().close_calls.is_empty());
    }

    /// 監視なしで始めても、カーソルが読めるようになった (人が解除した) 時点から監視が戻り、人の移動で 6
    #[test]
    fn preflight_unmonitored_close_resumes_mouse_watch_after_unlock() {
        let mut w = close_world();
        w.input_desktop = Ok(winlogon());
        // 読み 0 (開始) と 1 (最初の停止の確認) は読めない。2 で読めて監視を始め、3 の前に人が動かす
        w.cursor_fail_until_reads = Some((2, cursor_locked()));
        w.cursor_moves_after_reads = vec![(3, Point::new(1500, 900))];
        let world = w.shared();
        let s = script(&format!(r#"{{"type":"wait","ms":500}},{CLOSE_A}"#));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.kind.exit_code(), 6);
        assert_eq!(
            detail(&e)["cursor"],
            serde_json::json!({"x": 1500, "y": 900})
        );
        assert_eq!(
            detail(&e)["expected"],
            serde_json::json!({"x": 100, "y": 100})
        );
        assert!(world.borrow().close_calls.is_empty());
    }

    /// 通常の画面では、close だけの操作列にも今までどおりマウスの監視がある
    #[test]
    fn preflight_close_only_keeps_mouse_watch_on_normal_desktop() {
        let mut w = close_world();
        w.cursor_moves_after_reads = vec![(1, Point::new(1500, 900))];
        let world = w.shared();
        let s = script(&format!(r#"{{"type":"wait","ms":200}},{CLOSE_A}"#));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(world.borrow().close_calls.is_empty());
    }

    /// 押されたままの Shift で click は何も送らず 10 `keys_held`。hint は呼ばれ方ごとの専用の文 (MCP は status を読む。D-073)
    #[test]
    fn preflight_keys_held_refuses_input_with_10() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let mut w = World::new();
            w.held.keys = vec!["shift"];
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(r#"{"type":"click","x":10,"y":10}"#),
                &[],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
            assert_eq!(e.kind.exit_code(), 10);
            assert_eq!(e.reason, Some(reason::KEYS_HELD));
            assert_eq!(
                *detail(&e),
                serde_json::json!({"keys": ["shift"], "buttons": []})
            );
            assert!(e.message.contains("shift"), "{}", e.message);
            assert!(e.progress.is_none());
            assert!(e.to_json().get("executed").is_none());
            let h = e.hint.as_deref().unwrap();
            assert_eq!(h, hint(Hint::KeysHeld, surface));
            assert!(!h.contains("ai-cu "), "{h}");
            let w = world.borrow();
            assert!(w.sent.is_empty(), "{:?}", w.sent);
            assert_eq!(w.keys_held_calls, 1);
        }
    }

    /// 入力の無い操作列 (screenshot だけ、close だけ) は、ボタンが押されたままでも keys_held を見ない
    #[test]
    fn preflight_keys_held_is_not_checked_without_input() {
        for actions in [SHOT, CLOSE_A] {
            let mut w = close_world();
            w.held.buttons = vec!["left"];
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(actions),
            );
            r.unwrap_or_else(|e| panic!("{actions}: {e}"));
            assert_eq!(world.borrow().keys_held_calls, 0, "{actions}");
        }
    }

    /// 撮影を付けた close (close の後に screenshot) は撮影を含むので、ロック中は 14 で WM_CLOSE を置かない
    #[test]
    fn preflight_close_with_screenshot_is_refused_while_locked() {
        let mut w = close_world();
        w.input_desktop = Ok(winlogon());
        w.cursor_fail_after_reads = Some((0, cursor_locked()));
        let world = w.shared();
        let (r, images) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!("{CLOSE_A},{SHOT}")),
        );
        let e = r.unwrap_err();
        assert_desktop_refused(&world, &e, reason::OTHER_DESKTOP);
        assert!(images.written.is_empty());
    }

    /// resize (D-150) は close と同じく入力デスクトップを要らない: ロック中も撮影を付けなければ監視なしで大きさを
    /// 変え、撮影を付ければ 14 で何も置かない。resize を needs_desktop に足すと前半が落ちる
    #[test]
    fn preflight_resize_runs_unmonitored_while_locked_unless_shot() {
        let resize =
            r#"{"type":"resize","process":"notepad.exe","title":"a.txt","width":800,"height":600}"#;
        let locked = || {
            let mut w = resize_world(Some(96));
            w.foreground = None;
            w.input_desktop = Ok(winlogon());
            w.cursor_fail_after_reads = Some((0, cursor_locked()));
            w.shared()
        };
        let world = locked();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(resize),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.resized.len(), 1);
        let w = world.borrow();
        assert_eq!(w.resize_calls.len(), 1);
        assert!(w.sent.is_empty() && w.focus_calls.is_empty());
        assert_eq!(w.keys_held_calls, 0, "入力が無いので keys_held を見ない");
        drop(w);

        let world = locked();
        let (r, images) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!("{resize},{SHOT}")),
        );
        let e = r.unwrap_err();
        assert_desktop_refused(&world, &e, reason::OTHER_DESKTOP);
        assert!(world.borrow().resize_calls.is_empty());
        assert!(images.written.is_empty());
    }

    /// keys_held は実行の最初の 1 回だけ (drag の途中で自分の押下に引っかからない)
    #[test]
    fn preflight_keys_held_is_checked_once_per_run() {
        let world = World::new().shared();
        let s = script(
            r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":5,"duration_ms":50},{"type":"key","keys":"ctrl+a"}"#,
        );
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().executed, 2);
        assert_eq!(world.borrow().keys_held_calls, 1);
    }

    /// 途中のステップでカーソルが 5 で読めなくなる (実行中のロック) と 14 で、進み具合と実行済みの一文が付く。
    /// hint は実行済みの一文の後に 14 の既定の文
    #[test]
    fn preflight_cursor_lost_mid_run_is_14_with_progress() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let mut w = World::new();
            // 読み 0 (開始) と 1 (1 つ目の click の前) は読め、2 (2 つ目の click の前) から読めない
            w.cursor_fail_after_reads = Some((2, cursor_locked()));
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(r#"{"type":"click","x":10,"y":10},{"type":"click","x":20,"y":20}"#),
                &[],
                surface,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
            assert_eq!(e.reason, Some(reason::OTHER_DESKTOP));
            assert_eq!(e.action_index, Some(1));
            assert_eq!(progress(&e)["executed"], 1);
            assert_eq!(e.to_json()["executed"], 1);
            let h = e.hint.as_deref().unwrap();
            assert!(h.starts_with("actions[0] は実行済み (executed=1)。"), "{h}");
            assert!(
                h.ends_with(&format!(
                    "以下は失敗した actions[1] について: {}",
                    ErrorKind::DesktopUnavailable.hint()
                )),
                "{h}"
            );
            assert!(h.contains("executed が無ければ"), "{h}");
            assert_eq!(world.borrow().sent.len(), 1, "1 つ目の click だけ送った");
        }
    }

    /// 入力デスクトップが読めない (OS の失敗) は 8。判定が読めないのを「ロック」と決めつけない
    #[test]
    fn preflight_input_desktop_read_failure_is_8() {
        let mut w = World::new();
        w.input_desktop = Err(BackendError::Os("OpenInputDesktop".into()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert!(world.borrow().sent.is_empty());
    }

    /// 判定が漏れても (Available と読めたのにカーソルが 5)、入力の操作列は何も送らず 14 `other_desktop`
    #[test]
    fn preflight_cursor_denied_backs_up_available_desktop() {
        let mut w = World::new();
        w.cursor_fail_after_reads = Some((0, cursor_locked()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert_eq!(e.reason, Some(reason::OTHER_DESKTOP));
        assert!(e.progress.is_none());
        assert!(e.to_json().get("executed").is_none());
        assert!(world.borrow().sent.is_empty());
    }

    /// 写しの関数 (`shot` も使う): Available は None
    #[test]
    fn input_desktop_error_maps_states() {
        assert!(input_desktop_error(&InputDesktop::Available).is_none());
        let e = input_desktop_error(&InputDesktop::ScreenSaver { name: None }).unwrap();
        assert_eq!(e.kind.exit_code(), 14);
        assert_eq!(e.reason, Some(reason::SCREENSAVER));
        assert_eq!(*detail(&e), serde_json::json!({"input_desktop": null}));
        let e = input_desktop_error(&winlogon()).unwrap();
        assert_eq!(e.reason, Some(reason::OTHER_DESKTOP));
        // WTS のロック (D-067): reason は locked、detail は読めた名前 (幕の間は Default)
        let e = input_desktop_error(&lock_curtain()).unwrap();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable);
        assert_eq!(e.kind.exit_code(), 14);
        assert_eq!(e.reason, Some(reason::LOCKED));
        assert_eq!(e.reason, Some("locked"));
        assert_eq!(*detail(&e), serde_json::json!({"input_desktop": "Default"}));
        assert_eq!(e.message, "画面がロックされているので何も送らない");
        let e = input_desktop_error(&InputDesktop::Locked { name: None }).unwrap();
        assert_eq!(e.reason, Some(reason::LOCKED));
        assert_eq!(*detail(&e), serde_json::json!({"input_desktop": null}));
    }

    // --- セッションのロック (WTS) と、途中の撮影と focus の直前の判定 (D-067) ---

    /// ロックの直後の幕 (LockApp) の間: WTS ではロック、入力デスクトップの名前は Default のまま
    fn lock_curtain() -> InputDesktop {
        InputDesktop::Locked {
            name: Some("Default".into()),
        }
    }

    /// ロック中の click、focus だけ、screenshot だけの操作列は、何も送らず 14 `locked` (D-067)
    #[test]
    fn preflight_session_lock_refuses_with_14_locked() {
        for actions in [
            r#"{"type":"click","x":10,"y":10}"#,
            r#"{"type":"focus","process":"notepad.exe"}"#,
            SHOT,
        ] {
            let mut w = close_world();
            w.input_desktop = Ok(lock_curtain());
            let world = w.shared();
            let (r, images) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(actions),
            );
            let e = r.unwrap_err();
            assert_desktop_refused(&world, &e, reason::LOCKED);
            assert_eq!(
                *detail(&e),
                serde_json::json!({"input_desktop": "Default"}),
                "{actions}"
            );
            assert!(images.written.is_empty(), "撮っていない: {actions}");
        }
    }

    /// 途中の screenshot の直前にロック、セーバー、読めない判定になると、撮らずに 14 `locked`、
    /// 14 `screensaver`、8 で止まり、click は済んでいるので進み具合 (executed 1) が付く
    #[test]
    fn mid_run_screenshot_is_refused_when_desktop_becomes_unavailable() {
        let cases: [(Result<InputDesktop, BackendError>, ErrorKind, Option<&str>); 3] = [
            (
                Ok(lock_curtain()),
                ErrorKind::DesktopUnavailable,
                Some(reason::LOCKED),
            ),
            (
                Ok(InputDesktop::ScreenSaver {
                    name: Some("Screen-saver".into()),
                }),
                ErrorKind::DesktopUnavailable,
                Some(reason::SCREENSAVER),
            ),
            (
                Err(BackendError::Os("OpenInputDesktop".into())),
                ErrorKind::OsError,
                None,
            ),
        ];
        for (later, kind, why) in cases {
            let mut w = World::new();
            // 読み 0 (開始時) は使える。読み 1 (screenshot の直前) から変わる
            w.input_desktop_after_reads = Some((1, later.clone()));
            let world = w.shared();
            let (r, images) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&format!(r#"{{"type":"click","x":10,"y":10}},{SHOT}"#)),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, kind, "{later:?}: {e}");
            assert_eq!(e.reason, why, "{later:?}");
            assert_eq!(e.action_index, Some(1), "{later:?}");
            assert_eq!(progress(&e)["executed"], 1, "{later:?}");
            assert_eq!(e.to_json()["executed"], 1, "{later:?}");
            let h = e.hint.as_deref().unwrap();
            assert!(h.starts_with("actions[0] は実行済み (executed=1)。"), "{h}");
            assert!(images.written.is_empty(), "撮っていない: {later:?}");
            let w = world.borrow();
            assert_eq!(w.input_desktop_reads, 2, "開始時と撮影の直前");
            assert!(!w.sent.is_empty(), "click は送った");
        }
    }

    /// 途中の focus の直前にロックになると、前面化を呼ばずに 14 `locked` (以前は 11 になっていた)
    #[test]
    fn mid_run_focus_is_refused_with_14_when_session_locks() {
        let mut w = World::new();
        w.top = vec![top(0x20, "notepad.exe", "a.txt")];
        w.input_desktop_after_reads = Some((1, Ok(lock_curtain())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"click","x":10,"y":10},{"type":"focus","process":"notepad.exe"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert_eq!(e.reason, Some(reason::LOCKED));
        assert_eq!(*detail(&e), serde_json::json!({"input_desktop": "Default"}));
        assert_eq!(e.action_index, Some(1));
        assert_eq!(progress(&e)["executed"], 1);
        let w = world.borrow();
        assert!(w.focus_calls.is_empty(), "前面化を呼ばない");
        assert!(w.helper_calls.is_empty());
        assert_eq!(w.input_desktop_reads, 2, "開始時と focus の直前");
    }

    // --- 条件がそろうまで待つ wait_for (D-068) ---

    /// `wait_for` の操作 (対象は notepad.exe)。`extra` は `,"title":"…"` のような追加のフィールド
    fn wait_json(extra: &str, timeout_ms: u64) -> String {
        format!(r#"{{"type":"wait_for","process":"notepad.exe"{extra},"timeout_ms":{timeout_ms}}}"#)
    }

    fn el(name: &str, ty: &str, rect: Option<Rect>, text: Option<&str>) -> UiElement {
        UiElement {
            name: name.into(),
            control_type: ty.into(),
            automation_id: String::new(),
            class: String::new(),
            rect,
            enabled: true,
            offscreen: rect.is_none(),
            clipped: false,
            focused: false,
            password: false,
            toggle: None,
            selected: None,
            expanded: None,
            text: text.map(Into::into),
        }
    }

    fn save_button() -> (usize, UiElement) {
        (
            0x20,
            el("保存", "button", Some(Rect::new(110, 60, 40, 20)), None),
        )
    }

    fn document() -> (usize, UiElement) {
        (
            0x20,
            el(
                "テキスト エディター",
                "document",
                Some(Rect::new(100, 100, 600, 400)),
                Some("一手ずつ\r\n二行目"),
            ),
        )
    }

    /// 対象のメモ帳 (0x20) が一覧にあり、前面は端末の world
    fn wait_world() -> World {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt - メモ帳")];
        w
    }

    fn wait_timeout(e: &AppError) -> &serde_json::Value {
        assert_eq!(e.kind, ErrorKind::WaitTimeout, "{e}");
        assert_eq!(e.kind.exit_code(), 15);
        assert_eq!(e.reason, None);
        assert_no_title(e);
        detail(e)
    }

    /// (1) ウィンドウの条件が最初から満たされる: 何も送らず、入力デスクトップも keys_held も読まない。
    /// 結果の waited に窓が入り、要素のキーは無い。wait_for の無い操作列の出力には waited を出さない
    #[test]
    fn wait_for_window_present_is_satisfied_immediately_without_sending() {
        let world = wait_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json("", 1000)),
        );
        let report = r.unwrap();
        assert_eq!(report.executed, 1);
        assert_eq!(report.waited.len(), 1);
        let wi = &report.waited[0];
        assert_eq!(wi.action_index, 0);
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        assert_eq!(wi.checks, 1);
        assert_eq!(wi.elapsed_ms, 0);
        assert!(wi.element.is_none());
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["waited"][0]["window"]["process"], "notepad.exe");
        assert_eq!(v["waited"][0]["window"]["title"], "a.txt - メモ帳");
        assert!(v["waited"][0].get("element").is_none(), "{v}");
        assert!(
            v["waited"][0].get("note").is_none(),
            "present が最初から満たされても注意は付けない (D-070): {v}"
        );
        {
            let w = world.borrow();
            assert!(w.sent.is_empty(), "{:?}", w.sent);
            assert!(w.focus_calls.is_empty());
            assert_eq!(w.input_desktop_reads, 0, "読むだけなので判定しない");
            assert_eq!(w.keys_held_calls, 0);
            assert_eq!(w.find_window_calls, 1);
            assert_eq!(w.ui_element_calls, 0, "ウィンドウの条件では要素を読まない");
            assert_eq!(w.now_ms, 0, "待たない");
        }
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"wait","ms":1}"#),
        );
        assert!(
            serde_json::to_value(r.unwrap())
                .unwrap()
                .get("waited")
                .is_none(),
            "wait_for の無い操作列の出力は今までどおり"
        );
    }

    /// (2) 最初は無く、3 回目の判定で現れる: 250 ms ごとに確かめ、checks 3、elapsed_ms は 2 回分の間隔
    #[test]
    fn wait_for_polls_every_250ms_until_window_appears() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top_after_finds = Some((2, vec![top(0x20, "notepad.exe", "a.txt")]));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json("", 5000)),
        );
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!(wi.checks, 3);
        // 間隔は 250 ms 固定 (D-068)。定数ではなく数で固定して、間隔の書き換えをここで捕まえる
        assert_eq!(wi.elapsed_ms, 500, "2 回の間隔");
        assert_eq!(wi.elapsed_ms, 2 * WAIT_FOR_POLL_MS);
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        let w = world.borrow();
        assert_eq!(w.find_window_calls, 3);
        assert_eq!(w.now_ms, 500);
        assert!(w.sent.is_empty());
    }

    /// (3) 要素の条件: 要素があれば waited の element に center つきで入る (種類は正規化して比べる)。
    /// 2 回目の読みで現れれば checks 2。無ければ 15 で unmet が element、window に対象 (題名なし)
    #[test]
    fn wait_for_element_condition_reports_center_or_15_unmet_element() {
        let mut w = wait_world();
        w.elements = vec![save_button()];
        let world = w.shared();
        let s = script(&wait_json(
            r#","element":{"name":"保存","type":"Button"}"#,
            600,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let wi = &report.waited[0];
        let el = wi.element.as_ref().unwrap();
        assert_eq!(el["center"], serde_json::json!({ "x": 130, "y": 70 }));
        assert_eq!(el["type"], "button");
        assert_eq!(el["name"], "保存");
        assert!(el.get("text").is_none());
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        assert_eq!(wi.checks, 1);
        // 2 回目の読みで現れる
        let mut w = wait_world();
        w.elements_after_reads = Some((1, vec![save_button()]));
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let wi = &r.unwrap().waited[0];
        assert_eq!(wi.checks, 2);
        assert_eq!(wi.elapsed_ms, WAIT_FOR_POLL_MS);
        assert!(wi.element.is_some());
        // 無ければ 15
        let world = wait_world().shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(d["unmet"], "element");
        assert_eq!(d["timeout_ms"], 600);
        assert_eq!(d["checks"], 4, "t = 0、250、500、600 の 4 回");
        assert_eq!(
            d["window"],
            serde_json::json!({"process": "notepad.exe", "class": "TargetClass", "pid": 4242, "hwnd": 0x20})
        );
        assert!(e.message.contains("element が無い"), "{}", e.message);
        assert!(
            e.message.contains("name=\"保存\"") && e.message.contains("type=\"Button\""),
            "{}",
            e.message
        );
        assert_eq!(e.to_json()["error"]["code"], "wait_timeout");
        assert_eq!(world.borrow().now_ms, 600);
    }

    /// 要素の名前の条件は確かめるたびに部分一致で引き直す: 名前に状態を出す要素 (値を持たない list_item) の
    /// 名前が 2 回目の読みで変われば checks 2 で満たされる (名前の変化は text でなく element.name で待つ。D-154)
    #[test]
    fn wait_for_element_name_rechecked_each_poll() {
        let row = |name: &str| {
            (
                0x20,
                el(name, "list_item", Some(Rect::new(100, 200, 300, 20)), None),
            )
        };
        let mut w = wait_world();
        w.elements = vec![row("行A 実行中")];
        w.elements_after_reads = Some((1, vec![row("行A 完了")]));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(
                r#","element":{"name":"完了","type":"list_item"}"#,
                1000,
            )),
        );
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!(wi.checks, 2);
        assert_eq!(wi.elapsed_ms, WAIT_FOR_POLL_MS);
        let el = wi.element.as_ref().unwrap();
        assert_eq!(el["name"], "行A 完了");
        assert_eq!(el["type"], "list_item");
    }

    /// 名前が部分文字列の関係にある二つのボタン: 「取り込みを開く」(先) と「取り込み」(後)。対象のメモ帳 0x20
    fn import_buttons() -> Vec<(usize, UiElement)> {
        vec![
            (
                0x20,
                el(
                    "取り込みを開く",
                    "button",
                    Some(Rect::new(110, 60, 80, 20)),
                    None,
                ),
            ),
            (
                0x20,
                el("取り込み", "button", Some(Rect::new(210, 60, 40, 20)), None),
            ),
        ]
    }

    /// 名前の完全一致 (D-195): 部分一致の `name` は木の順で先の「取り込みを開く」に当たり、`name_exact` は名前が
    /// そっくり同じ「取り込み」だけに当たる (name と両方書けば AND)。合う要素が無ければ 15 で、message の条件に
    /// `name_exact=` が出る (大文字小文字も区別する)
    #[test]
    fn wait_for_name_exact_picks_the_exact_element() {
        let mut w = wait_world();
        w.elements = import_buttons();
        let world = w.shared();
        let name_of = |extra: &str| {
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(extra, 0)),
            );
            let report = r.unwrap();
            let el = report.waited[0].element.as_ref().unwrap();
            (
                el["name"].as_str().unwrap().to_string(),
                el["center"].clone(),
            )
        };
        assert_eq!(
            name_of(r#","element":{"name":"取り込み","type":"button"}"#).0,
            "取り込みを開く"
        );
        let (name, center) = name_of(r#","element":{"name_exact":"取り込み","type":"button"}"#);
        assert_eq!(name, "取り込み");
        assert_eq!(center, serde_json::json!({ "x": 230, "y": 70 }));
        // name_exact だけでも、name と両方 (AND) でも同じ要素
        assert_eq!(
            name_of(r#","element":{"name_exact":"取り込み"}"#).0,
            "取り込み"
        );
        assert_eq!(
            name_of(r#","element":{"name":"取り","name_exact":"取り込み"}"#).0,
            "取り込み"
        );
        // 合う要素が無い (名前の一部、name と食い違う組、種類違い) なら 15 で、条件の字に name_exact が出る
        for extra in [
            r#","element":{"name_exact":"取り込"}"#,
            r#","element":{"name":"開く","name_exact":"取り込み"}"#,
            r#","element":{"name_exact":"取り込み","type":"edit"}"#,
        ] {
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(extra, 0)),
            );
            let e = r.unwrap_err();
            assert_eq!(wait_timeout(&e)["unmet"], "element", "{extra}");
            assert!(e.message.contains("name_exact=\"取り込"), "{}", e.message);
        }
        // 大文字小文字を区別する
        world.borrow_mut().elements = vec![(
            0x20,
            el("Save", "button", Some(Rect::new(110, 60, 40, 20)), None),
        )];
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","element":{"name_exact":"save"}"#, 0)),
        );
        let e = r.unwrap_err();
        assert!(e.message.contains("name_exact=\"save\""), "{}", e.message);
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","element":{"name_exact":"Save"}"#, 0)),
        );
        assert!(r.is_ok(), "{r:?}");
        assert!(world.borrow().sent.is_empty());
    }

    /// 文字列の条件と `name_exact` の組 (`for_text` の経路。D-195): 完全一致の要素の文字列だけを見る。部分一致の
    /// `name` だと先の要素 (文字列「準備中」) を読むので「完了」は満たされないが、`name_exact` なら後の要素
    /// (文字列「完了」) を読んで満たされる
    #[test]
    fn wait_for_text_condition_reads_only_name_exact_element() {
        let mut w = wait_world();
        w.elements = vec![
            (
                0x20,
                el(
                    "取り込みを開く",
                    "edit",
                    Some(Rect::new(110, 60, 80, 20)),
                    Some("準備中"),
                ),
            ),
            (
                0x20,
                el(
                    "取り込み",
                    "edit",
                    Some(Rect::new(210, 60, 40, 20)),
                    Some("完了"),
                ),
            ),
        ];
        let world = w.shared();
        let run = |extra: &str| {
            exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(extra, 0)),
            )
            .0
        };
        let e = run(r#","element":{"name":"取り込み"},"text":"完了""#).unwrap_err();
        assert_eq!(wait_timeout(&e)["unmet"], "text");
        let report = run(r#","element":{"name_exact":"取り込み"},"text":"完了""#).unwrap();
        let el = report.waited[0].element.as_ref().unwrap();
        assert_eq!(el["name"], "取り込み");
        // 完全一致の要素の文字列に無い字は、先の要素にあっても満たされない
        let e = run(r#","element":{"name_exact":"取り込み"},"text":"準備中""#).unwrap_err();
        assert_eq!(wait_timeout(&e)["unmet"], "text");
        assert!(
            e.message.contains("name_exact=\"取り込み\""),
            "{}",
            e.message
        );
    }

    // --- wait_for の matches (満たした回に、条件に合う要素を数える。D-195) ---

    /// 名前に「取り込み」を含むボタン n 個 (対象のメモ帳 0x20)
    fn import_buttons_n(n: usize) -> Vec<(usize, UiElement)> {
        (0..n)
            .map(|k| {
                (
                    0x20,
                    el(
                        &format!("取り込み {k}"),
                        "button",
                        Some(Rect::new(110, 60, 40, 20)),
                        None,
                    ),
                )
            })
            .collect()
    }

    /// `wait_for` を 1 つ走らせ、結果の `waited[0]` の JSON と、要素の読みの回数を返す
    fn wait_matches(w: World, extra: &str) -> (serde_json::Value, usize) {
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(extra, 0)),
        );
        let report = r.unwrap_or_else(|e| panic!("{extra}: {e}"));
        let v = serde_json::to_value(&report).unwrap();
        let calls = world.borrow().ui_element_calls;
        (v["waited"][0].clone(), calls)
    }

    const IMPORT_BY_NAME: &str = r#","element":{"name":"取り込み","type":"button"}"#;

    /// `matches_of` の表 (D-195): 判定の読みが飛ばした要素を持てば数を出さない (more の真偽によらず)。単独なら
    /// 読み直さずに 1。複数なら数える読みの数で、読みが無い (打っていないか失敗)・空・飛ばした要素ありは出さず、
    /// 上限で切れたら上限の値と打ち切りの印
    #[test]
    fn matches_of_table() {
        let read = |n: usize, truncated: bool, skipped: usize| Elements {
            elements: import_buttons_n(n).into_iter().map(|(_, e)| e).collect(),
            truncated,
            skipped,
            ..Elements::default()
        };
        let three = read(3, false, 0);
        assert_eq!(matches_of(1, false, None), (None, false));
        assert_eq!(matches_of(1, true, Some(&three)), (None, false));
        assert_eq!(matches_of(0, false, None), (Some(1), false));
        // 単独なら、数える読みの結果を渡されても見ない
        assert_eq!(matches_of(0, false, Some(&three)), (Some(1), false));
        assert_eq!(matches_of(0, true, None), (None, false));
        assert_eq!(matches_of(0, true, Some(&read(0, false, 0))), (None, false));
        assert_eq!(matches_of(0, true, Some(&read(3, false, 1))), (None, false));
        assert_eq!(
            matches_of(0, true, Some(&read(WAIT_MATCHES_CAP, true, 1))),
            (None, false)
        );
        assert_eq!(
            matches_of(0, true, Some(&read(WAIT_MATCHES_CAP, true, 0))),
            (Some(WAIT_MATCHES_CAP), true)
        );
        assert_eq!(matches_of(0, true, Some(&three)), (Some(3), false));
        // 数える読みの時点で 1 つに減っていれば、その数
        assert_eq!(
            matches_of(0, true, Some(&read(1, false, 0))),
            (Some(1), false)
        );
    }

    /// 合う要素が単独なら `matches` は 1 で、数える読みを打たない (要素の読みは判定の 1 回だけ。D-195)
    #[test]
    fn wait_for_single_match_reports_one_without_second_read() {
        let mut w = wait_world();
        w.elements = vec![save_button()];
        let (wi, calls) = wait_matches(w, r#","element":{"name":"保存","type":"button"}"#);
        assert_eq!(wi["matches"], 1, "{wi}");
        assert!(wi.get("matches_truncated").is_none(), "{wi}");
        assert_eq!(calls, 1, "判定の読みだけ");
        // 2 回目の判定で現れた単独の要素でも、読みは判定の 2 回だけ
        let mut w = wait_world();
        w.elements_after_reads = Some((1, vec![save_button()]));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(
                r#","element":{"name":"保存","type":"button"}"#,
                1000,
            )),
        );
        let report = r.unwrap();
        assert_eq!(report.waited[0].matches, Some(1));
        assert_eq!(report.waited[0].elapsed_ms, WAIT_FOR_POLL_MS);
        assert_eq!(world.borrow().ui_element_calls, 2);
    }

    /// 名前が部分文字列の関係のボタン二つ: 部分一致の `name` は両方に合うので `matches` は 2 (element は先の要素)、
    /// `name_exact` は片方だけなので 1 (D-195)。複数のときだけ数える読みが 1 回増える
    #[test]
    fn wait_for_reports_matches_when_several_elements_match() {
        let mut w = wait_world();
        w.elements = import_buttons();
        let (wi, calls) = wait_matches(w, IMPORT_BY_NAME);
        assert_eq!(wi["element"]["name"], "取り込みを開く", "{wi}");
        assert_eq!(wi["matches"], 2, "{wi}");
        assert!(wi.get("matches_truncated").is_none(), "{wi}");
        assert_eq!(wi["elapsed_ms"], 0, "{wi}");
        assert_eq!(calls, 2, "判定の読みと数える読み");
        let mut w = wait_world();
        w.elements = import_buttons();
        let (wi, calls) =
            wait_matches(w, r#","element":{"name_exact":"取り込み","type":"button"}"#);
        assert_eq!(wi["element"]["name"], "取り込み", "{wi}");
        assert_eq!(wi["matches"], 1, "{wi}");
        assert_eq!(calls, 1, "単独なので数える読みを打たない");
    }

    /// 上限: 合う要素が `WAIT_MATCHES_CAP` を超えると `matches` は上限の値で `matches_truncated` が立つ。
    /// ちょうど上限の数なら印は出ない (D-195)
    #[test]
    fn wait_for_matches_is_capped() {
        let mut w = wait_world();
        w.elements = import_buttons_n(WAIT_MATCHES_CAP + 1);
        let (wi, calls) = wait_matches(w, IMPORT_BY_NAME);
        assert_eq!(wi["matches"], WAIT_MATCHES_CAP, "{wi}");
        assert_eq!(wi["matches_truncated"], true, "{wi}");
        assert_eq!(calls, 2);
        let mut w = wait_world();
        w.elements = import_buttons_n(WAIT_MATCHES_CAP);
        let (wi, _) = wait_matches(w, IMPORT_BY_NAME);
        assert_eq!(wi["matches"], WAIT_MATCHES_CAP, "{wi}");
        assert!(wi.get("matches_truncated").is_none(), "{wi}");
    }

    /// 数える読み (判定の読みの次。合う要素が複数の World) が失敗しても、その番に要素が消えていても、
    /// wait_for は成功のままで `matches` のキーが出ない (窓の探し直しもしない。D-195)
    #[test]
    fn wait_for_matches_is_omitted_when_count_read_fails() {
        let mut w = wait_world();
        w.elements = import_buttons();
        w.ui_elements_fail_at = Some((1, BackendError::Os("読めない".into())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(IMPORT_BY_NAME, 0)),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        let v = serde_json::to_value(&report).unwrap();
        let wi = &v["waited"][0];
        assert_eq!(wi["element"]["name"], "取り込みを開く", "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert!(wi.get("matches_truncated").is_none(), "{wi}");
        let w = world.borrow();
        assert_eq!(w.ui_element_calls, 2, "数える読みは 1 回だけ打った");
        assert_eq!(w.find_window_calls, 1, "失敗しても窓を探し直さない");
        drop(w);
        // 数える読みの番に要素が消えた (空の読み)
        let mut w = wait_world();
        w.elements = import_buttons();
        w.elements_seq = vec![(1, Vec::new())];
        let (wi, calls) = wait_matches(w, IMPORT_BY_NAME);
        assert_eq!(wi["element"]["name"], "取り込みを開く", "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 2);
    }

    /// trace つきの待ちでは、読みの番は 判定 → trace → 数える の順 (D-195): 3 番目の読みで要素が増えれば
    /// `matches` だけが増えた数を言い、trace の件は前の読みの名前のまま。3 番目の読みが失敗しても trace は返り、
    /// `matches` だけが省かれる
    #[test]
    fn wait_for_counts_matches_after_trace_read() {
        const WITH_TRACE: &str =
            r#","element":{"name":"取り込み","type":"button"},"trace":["取り込み"]"#;
        let names = |wi: &serde_json::Value| -> Vec<String> {
            wi["trace"][0]["names"]
                .as_array()
                .unwrap_or_else(|| panic!("{wi}"))
                .iter()
                .map(|n| n.as_str().unwrap().to_string())
                .collect()
        };
        let mut w = wait_world();
        w.elements = import_buttons();
        w.elements_seq = vec![(2, import_buttons_n(3))];
        let (wi, calls) = wait_matches(w, WITH_TRACE);
        assert_eq!(wi["element"]["name"], "取り込みを開く", "{wi}");
        assert_eq!(names(&wi), strs(&["取り込みを開く", "取り込み"]), "{wi}");
        assert_eq!(wi["matches"], 3, "数える読みは trace の読みの後: {wi}");
        assert_eq!(calls, 3, "判定、trace、数える読み");
        let mut w = wait_world();
        w.elements = import_buttons();
        w.ui_elements_fail_at = Some((2, BackendError::Os("読めない".into())));
        let (wi, calls) = wait_matches(w, WITH_TRACE);
        assert_eq!(names(&wi), strs(&["取り込みを開く", "取り込み"]), "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 3);
    }

    /// `waited[].elapsed_ms` は判定までの時間で、その後の trace の読みと数える読みの時間を含まない (D-195)。
    /// 読みごとに時間を持たせ、時計は全部の読みの分だけ進んでいることも見る (数える読みが失敗しても同じ)
    #[test]
    fn wait_for_elapsed_excludes_trace_and_count_reads() {
        const WITH_TRACE: &str =
            r#","element":{"name":"取り込み","type":"button"},"trace":["取り込み"]"#;
        let run = |extra: &str, read_ms: &[(usize, u64)], fail_at: Option<usize>| {
            let mut w = wait_world();
            w.elements = import_buttons();
            w.ui_element_read_ms = read_ms.to_vec();
            w.ui_elements_fail_at = fail_at.map(|n| (n, BackendError::Os("読めない".into())));
            let world = w.shared();
            let before = world.borrow().now_ms;
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(extra, 0)),
            );
            let report = r.unwrap_or_else(|e| panic!("{extra}: {e}"));
            let v = serde_json::to_value(&report).unwrap();
            let w = world.borrow();
            (
                v["waited"][0].clone(),
                w.now_ms - before,
                w.ui_element_calls,
            )
        };
        // 判定 40、数える読み 700
        let (wi, spent, calls) = run(IMPORT_BY_NAME, &[(0, 40), (1, 700)], None);
        assert_eq!(wi["elapsed_ms"], 40, "数える読みの時間を含まない: {wi}");
        assert_eq!(wi["matches"], 2, "{wi}");
        assert_eq!((spent, calls), (740, 2));
        // 判定 40、trace 90、数える読み 700
        let (wi, spent, calls) = run(WITH_TRACE, &[(0, 40), (1, 90), (2, 700)], None);
        assert_eq!(wi["elapsed_ms"], 40, "trace の読みの時間も含まない: {wi}");
        assert_eq!(wi["trace"][0]["elapsed_ms"], 40, "{wi}");
        assert_eq!(wi["matches"], 2, "{wi}");
        assert_eq!((spent, calls), (830, 3));
        // 数える読みが時間をかけて失敗した
        let (wi, spent, calls) = run(IMPORT_BY_NAME, &[(0, 40), (1, 700)], Some(1));
        assert_eq!(wi["elapsed_ms"], 40, "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!((spent, calls), (740, 2));
    }

    /// 読めずに飛ばした要素 (`skipped`) があった回は数を言い切らない (D-195): (a) 判定の読みが立てたら、合う要素が
    /// 複数でも数える読みを打たない (b) 数える読みが立てたら出さない
    #[test]
    fn wait_for_matches_is_omitted_when_elements_were_skipped() {
        let mut w = wait_world();
        w.elements = import_buttons();
        w.ui_elements_skipped_at = vec![(0, 1)];
        let (wi, calls) = wait_matches(w, IMPORT_BY_NAME);
        assert_eq!(wi["element"]["name"], "取り込みを開く", "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 1, "数える読みを打たない");
        let mut w = wait_world();
        w.elements = import_buttons();
        w.ui_elements_skipped_at = vec![(1, 2)];
        let (wi, calls) = wait_matches(w, IMPORT_BY_NAME);
        assert!(wi.get("matches").is_none(), "{wi}");
        assert!(wi.get("matches_truncated").is_none(), "{wi}");
        assert_eq!(calls, 2);
        // 単独の要素でも、判定の読みが飛ばした要素を持てば 1 と言い切らない
        let mut w = wait_world();
        w.elements = vec![save_button()];
        w.ui_elements_skipped_at = vec![(0, 1)];
        let (wi, calls) = wait_matches(w, r#","element":{"name":"保存"}"#);
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 1);
    }

    /// ほかの条件では `matches` を出さず、数える読みも打たない (D-195): text の条件 (合う要素が複数でも)、absent、
    /// 窓だけ、foreground、時間切れ (15)。要素の読みの回数は今までと同じ
    #[test]
    fn wait_for_matches_is_not_read_for_other_conditions() {
        let two_edits = || {
            vec![
                (0x20, el("取り込みを開く", "edit", None, Some("完了"))),
                (0x20, el("取り込み", "edit", None, Some("完了"))),
            ]
        };
        // text の条件: 文字列を持つ最初の要素で打ち切る別の読み
        let mut w = wait_world();
        w.elements = two_edits();
        let (wi, calls) = wait_matches(w, r#","element":{"name":"取り込み"},"text":"完了""#);
        assert_eq!(wi["element"]["name"], "取り込みを開く", "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 1);
        // text だけ (element 無し)
        let mut w = wait_world();
        w.elements = two_edits();
        let (wi, calls) = wait_matches(w, r#","text":"完了""#);
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 1);
        // absent: 合う要素が無くて満たされる
        let (wi, calls) = wait_matches(
            wait_world(),
            r#","element":{"name":"取り込み"},"absent":true"#,
        );
        assert!(wi.get("element").is_none(), "{wi}");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 1);
        // 窓だけ: 要素を読まない
        let mut w = wait_world();
        w.elements = import_buttons();
        let (wi, calls) = wait_matches(w, "");
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 0);
        // foreground: 要素を読まない
        let mut w = wait_world();
        w.elements = import_buttons();
        w.foreground = Some(notepad_front());
        let (wi, calls) = wait_matches(w, r#","foreground":true"#);
        assert!(wi.get("matches").is_none(), "{wi}");
        assert_eq!(calls, 0);
        // 時間切れ (15): 合う要素が複数のまま absent を待っても、読みは判定の回数だけ
        let mut w = wait_world();
        w.elements = import_buttons();
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(
                r#","element":{"name":"取り込み"},"absent":true"#,
                600,
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(wait_timeout(&e)["checks"], 4, "{e}");
        assert_eq!(world.borrow().ui_element_calls, 4, "判定の 4 回だけ");
        // 時間切れ (15): 合う要素が無い待ち
        let world = wait_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(IMPORT_BY_NAME, 600)),
        );
        assert_eq!(wait_timeout(&r.unwrap_err())["checks"], 4);
        assert_eq!(world.borrow().ui_element_calls, 4);
    }

    // --- wait_for の trace (D-169) ---

    /// trace の語に当たる要素 (対象のメモ帳 0x20 の list_item)
    fn named(name: &str) -> (usize, UiElement) {
        (
            0x20,
            el(name, "list_item", Some(Rect::new(100, 200, 300, 20)), None),
        )
    }

    /// 終わりの条件の印 (trace の語には当たらない)
    fn done_mark() -> (usize, UiElement) {
        (
            0x20,
            el("完了", "text", Some(Rect::new(100, 240, 60, 20)), None),
        )
    }

    /// 件ごとの名前の並び
    fn trace_names(t: &[TraceEntry]) -> Vec<Vec<String>> {
        t.iter().map(|e| e.names.clone()).collect()
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// 80 char ちょうどの名前 (`tag` を x で埋める。切られない最長)
    fn long_name(tag: &str) -> String {
        format!("{tag:x<80}")
    }

    /// 1 件に 80 char の名前を 20 個 (計 1600 char) 持つ一覧。`k` で並びの中身を変える
    fn long_names(k: usize) -> Vec<(usize, UiElement)> {
        (0..20)
            .map(|i| named(&long_name(&format!("生成中{k:02}-{i:02}"))))
            .collect()
    }

    /// 名前が「生成中 28%」→「生成中 38%」→「エンジンの起動を待っています」→「生成中 42%」→ 消える (完了の印だけ) と
    /// 移り変わる。1 回の判定で条件と trace の 2 読み。「生成中 28%」は 2 回の判定で続くが件は 1 つ (変わった回だけ)。
    /// 件は 5 つで、時刻はその件が立った判定の経過
    #[test]
    fn wait_for_trace_records_name_transitions_until_done() {
        let mut w = wait_world();
        w.elements = vec![named("生成中 28%")];
        w.elements_seq = vec![
            (4, vec![named("生成中 38%")]),
            (6, vec![named("エンジンの起動を待っています")]),
            (8, vec![named("生成中 42%")]),
            (10, vec![done_mark()]),
        ];
        let world = w.shared();
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["生成中","エンジン"]"#,
            5000,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!(wi.checks, 6);
        let t = wi.trace.as_ref().expect("trace");
        assert_eq!(
            trace_names(t),
            vec![
                strs(&["生成中 28%"]),
                strs(&["生成中 38%"]),
                strs(&["エンジンの起動を待っています"]),
                strs(&["生成中 42%"]),
                Vec::new(),
            ]
        );
        let times: Vec<u64> = t.iter().map(|e| e.elapsed_ms).collect();
        assert_eq!(times, vec![0, 500, 750, 1000, 1250]);
        assert!(t.iter().all(|e| !e.window_missing && !e.truncated));
        assert_eq!(wi.trace_dropped, None);
        let w = world.borrow();
        assert_eq!(w.ui_element_calls, 12, "判定ごとに条件と trace の 2 読み");
        assert!(w.sent.is_empty(), "読むだけ");
    }

    /// 時間切れ (15) では error.detail.trace に途中の件が入る (捨てていなければ trace_dropped は無い)
    #[test]
    fn wait_for_trace_returned_in_timeout_detail() {
        let mut w = wait_world();
        w.elements = vec![named("生成中 28%")];
        w.elements_seq = vec![(2, vec![named("生成中 38%")])];
        let world = w.shared();
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["生成中"]"#,
            600,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(
            d["trace"],
            serde_json::json!([
                {"elapsed_ms": 0, "names": ["生成中 28%"]},
                {"elapsed_ms": 250, "names": ["生成中 38%"]},
            ])
        );
        assert!(d.get("trace_dropped").is_none(), "{d}");
        assert!(!e.to_json().to_string().contains("\"waited\""));
    }

    /// 種類が title_bar の要素は、trace の語に当たっても件に入らない (題名が読みの間に変わったときの守り)
    #[test]
    fn wait_for_trace_skips_title_bar() {
        let mut w = wait_world();
        w.elements = vec![
            (
                0x20,
                el(
                    "生成中 - 別の題名",
                    "title_bar",
                    Some(Rect::new(100, 100, 800, 30)),
                    None,
                ),
            ),
            named("生成中 10%"),
        ];
        let world = w.shared();
        let s = script(&wait_json(r#","trace":["生成中"]"#, 1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let t = report.waited[0].trace.as_ref().unwrap();
        assert_eq!(trace_names(t), vec![strs(&["生成中 10%"])]);
    }

    /// 窓の題名と同じ名前の要素は、trace の語に当たっても件にも 15 の detail にも出ない
    #[test]
    fn wait_for_trace_skips_element_named_like_window_title() {
        let mut w = wait_world();
        w.elements = vec![
            (
                0x20,
                el(
                    "a.txt - メモ帳",
                    "text",
                    Some(Rect::new(100, 100, 300, 20)),
                    None,
                ),
            ),
            named("メモ帳の進捗"),
        ];
        let world = w.shared();
        // 15: detail に題名が無い (wait_timeout が assert_no_title も見る)
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["メモ帳"]"#,
            300,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["trace"][0]["names"], serde_json::json!(["メモ帳の進捗"]));
        assert!(!d.to_string().contains("a.txt"), "{d}");
        // 満たされたときの waited の trace にも出ない
        let world = {
            let mut w = wait_world();
            w.elements = world.borrow().elements.clone();
            w.shared()
        };
        let s = script(&wait_json(r#","trace":["メモ帳"]"#, 300));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let t = report.waited[0].trace.as_ref().unwrap();
        assert_eq!(trace_names(t), vec![strs(&["メモ帳の進捗"])]);
        assert!(!serde_json::to_string(t).unwrap().contains("a.txt"));
    }

    /// 窓が待つ途中で消えて戻る: 「名前」「names: [] と window_missing」「戻った名前」の順
    #[test]
    fn wait_for_trace_marks_window_missing_and_recovers() {
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        w.top_seq = vec![
            (1, Vec::new()),
            (2, vec![top(0x20, "notepad.exe", "a.txt - メモ帳")]),
        ];
        // 窓の無い回は読まないので、3 回目の判定の条件の読みは 0 始まりで 2 番目
        w.elements_seq = vec![(2, vec![named("生成中 10%"), done_mark()])];
        let world = w.shared();
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["生成中"]"#,
            5000,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let t = report.waited[0].trace.as_ref().unwrap();
        assert_eq!(
            serde_json::to_value(t).unwrap(),
            serde_json::json!([
                {"elapsed_ms": 0, "names": ["生成中 10%"]},
                {"elapsed_ms": 250, "names": [], "window_missing": true},
                {"elapsed_ms": 500, "names": ["生成中 10%"]},
            ])
        );
    }

    /// 1 回の読みが上限 (20) で切れたら件に truncated
    #[test]
    fn wait_for_trace_marks_truncated_read() {
        let mut w = wait_world();
        w.elements = (0..=TRACE_READ_LIMIT)
            .map(|i| named(&format!("生成中 {i}")))
            .collect();
        let world = w.shared();
        let s = script(&wait_json(r#","trace":["生成中"]"#, 1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let t = report.waited[0].trace.as_ref().unwrap();
        assert_eq!(t.len(), 1);
        assert!(t[0].truncated);
        assert_eq!(t[0].names.len(), TRACE_READ_LIMIT);
        assert_eq!(
            serde_json::to_value(&t[0]).unwrap()["truncated"],
            serde_json::json!(true)
        );
    }

    /// 条件が要素を読まない待ち (窓だけ、foreground) でも trace の読みは行われる
    #[test]
    fn wait_for_trace_reads_even_when_condition_reads_no_elements() {
        // 窓だけ
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        let world = w.shared();
        let s = script(&wait_json(r#","trace":["生成中"]"#, 1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let t = r.unwrap().waited[0].trace.clone().unwrap();
        assert_eq!(trace_names(&t), vec![strs(&["生成中 10%"])]);
        assert_eq!(world.borrow().ui_element_calls, 1, "trace の読みだけ");
        // foreground
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        w.foreground = Some(top(0x20, "notepad.exe", "a.txt - メモ帳").info);
        let world = w.shared();
        let s = script(&wait_json(r#","foreground":true,"trace":["生成中"]"#, 1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let t = r.unwrap().waited[0].trace.clone().unwrap();
        assert_eq!(trace_names(&t), vec![strs(&["生成中 10%"])]);
        assert_eq!(world.borrow().ui_element_calls, 1, "trace の読みだけ");
    }

    /// timeout_ms 0 (1 回だけ確かめる) でも、満たされても満たされなくても件はちょうど 1 つ
    #[test]
    fn wait_for_trace_first_check_recorded_with_timeout_zero() {
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        let world = w.shared();
        let s = script(&wait_json(r#","trace":["生成中"]"#, 0));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap().waited[0].trace.as_ref().unwrap().len(), 1);
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        let world = w.shared();
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["生成中"]"#,
            0,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["trace"].as_array().map(Vec::len), Some(1), "{d}");
    }

    /// 名前の並びの順だけが変わる (A,B → B,A) のも別の件
    #[test]
    fn wait_for_trace_order_change_counts_as_transition() {
        let mut w = wait_world();
        w.elements = vec![named("生成中 A"), named("生成中 B")];
        w.elements_seq = vec![
            (2, vec![named("生成中 B"), named("生成中 A")]),
            (4, vec![named("生成中 B"), named("生成中 A"), done_mark()]),
        ];
        let world = w.shared();
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["生成中"]"#,
            5000,
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let t = report.waited[0].trace.as_ref().unwrap();
        assert_eq!(
            trace_names(t),
            vec![
                strs(&["生成中 A", "生成中 B"]),
                strs(&["生成中 B", "生成中 A"])
            ]
        );
    }

    fn entry(names: Vec<String>) -> TraceEntry {
        TraceEntry {
            elapsed_ms: 0,
            names,
            window_missing: false,
            truncated: false,
        }
    }

    /// 記録の上限: 件は entry_cap、名前の文字数の合計は char_cap を超えたら古い方から捨てて dropped に数える
    #[test]
    fn name_trace_caps_entries_and_chars_and_counts_dropped() {
        // (a) 件の上限 100: 105 回足すと 100 件、5 つ捨て、残る最初は 6 回目に足したもの
        let mut t = NameTrace::new(MAX_TRACE_CHARS, MAX_TRACE_ENTRIES);
        for k in 0..105 {
            t.push(entry(vec![format!("n{k}")]));
        }
        assert_eq!(t.entries.len(), 100);
        assert_eq!(t.dropped, 5);
        assert_eq!(t.entries[0].names, vec!["n5".to_string()]);
        // (b) 文字数の上限 20000: 1600 char の件を 20 回 → 12 件 (19200) が残り、8 つ捨てる
        let mut t = NameTrace::new(MAX_TRACE_CHARS, MAX_TRACE_ENTRIES);
        for k in 0..20 {
            t.push(entry(
                (0..20)
                    .map(|i| long_name(&format!("{k:02}-{i:02}")))
                    .collect(),
            ));
        }
        assert_eq!(t.entries.len(), 12);
        assert_eq!(t.dropped, 8);
        let total: usize = t.entries.iter().map(TraceEntry::chars).sum();
        assert_eq!(total, 19200);
        assert_eq!(t.chars, total);
        assert!(t.chars <= MAX_TRACE_CHARS);
        // (c) 残りが 1000 で 1600 char の件 → 足したばかりの件も捨てる
        let mut t = NameTrace::new(1000, MAX_TRACE_ENTRIES);
        let big: Vec<String> = (0..20).map(|i| long_name(&format!("{i:02}"))).collect();
        t.push(entry(big.clone()));
        assert_eq!(t.entries.len(), 0);
        assert_eq!(t.dropped, 1);
        assert_eq!(t.chars, 0);
        // 捨てて件が空でも、同じ読みは最後の件 (last) と比べて足さない。dropped は増えない
        t.push(entry(big));
        assert_eq!(t.entries.len(), 0);
        assert_eq!(t.dropped, 1);
        // (d) 件の上限 3 で 5 回 → 3 件、2 つ捨てる。前の件と同じ読みは足さない (捨てた後も最後の件と比べる)
        let mut t = NameTrace::new(MAX_TRACE_CHARS, 3);
        for k in 0..5 {
            t.push(entry(vec![format!("n{k}")]));
        }
        t.push(entry(vec!["n4".to_string()]));
        assert_eq!(t.entries.len(), 3);
        assert_eq!(t.dropped, 2);
    }

    /// 実行器を通さず `wait_for` を呼ぶ (run の予算を `Ctx` に直に置く)。結果と、呼んだ後の残りの予算を返す
    fn direct_wait(
        world: &Rc<RefCell<World>>,
        spec: &WaitSpec<'_>,
        chars_left: usize,
        entries_left: usize,
    ) -> (Result<(), AppError>, Vec<WaitInfo>, usize, usize) {
        let p = policy(ENABLED);
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let mut stops = StopSet::new();
        let mut indicator = MockIndicator(world.clone());
        let mut input_lock = MockInputLock(world.clone());
        let mut ex = Executor {
            policy: &p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut stops,
            images: &mut images,
            indicator: &mut indicator,
            input_lock: &mut input_lock,
            carry: None,
        };
        let mut ctx = Ctx {
            screen: world.borrow().screen,
            target: None,
            start_ms: 0,
            before: WaitBefore::default(),
            self_elevated: false,
            self_hwnd: None,
            host_pids: &[],
            surface: Surface::Cli,
            executed: 0,
            partial: false,
            batches_sent: 0,
            hold_click: false,
            shots: Vec::new(),
            focused: Vec::new(),
            typed_into: Vec::new(),
            closed: Vec::new(),
            waited: Vec::new(),
            resized: Vec::new(),
            minimized: Vec::new(),
            restored: Vec::new(),
            end_session: Vec::new(),
            clipboard: Vec::new(),
            trace_chars_left: chars_left,
            trace_entries_left: entries_left,
        };
        let mut state = State::default();
        let r = ex.wait_for(0, spec, &mut state, &mut ctx);
        (r, ctx.waited, ctx.trace_chars_left, ctx.trace_entries_left)
    }

    /// 名前が毎回変わり、5 回目の判定で完了の印が出る world (件は 5 つ立つ)
    fn changing_world() -> Rc<RefCell<World>> {
        let mut w = wait_world();
        w.elements = vec![named("生成中 0")];
        w.elements_seq = (1..5)
            .map(|k| {
                let mut list = vec![named(&format!("生成中 {k}"))];
                if k == 4 {
                    list.push(done_mark());
                }
                (2 * k, list)
            })
            .collect();
        w.shared()
    }

    /// run の件の予算は Ctx から NameTrace に渡り、記録を返した後に残した分だけ引かれる
    #[test]
    fn wait_for_trace_run_entries_budget_wired_through_ctx() {
        let filter = ElementFilter {
            name: Some("完了".into()),
            name_exact: None,
            control_type: None,
        };
        let names = strs(&["生成中"]);
        let spec = WaitSpec {
            process: "notepad.exe",
            title: None,
            hwnd: None,
            element: Some(&filter),
            text: None,
            absent: false,
            foreground: false,
            or_host: false,
            trace: Some(&names),
            observe: false,
            timeout_ms: 5000,
        };
        // 残りが 3 件なら、5 件のうち古い 2 つを捨てる
        let (r, waited, _, entries_left) = direct_wait(&changing_world(), &spec, 20000, 3);
        r.unwrap();
        let t = waited[0].trace.as_ref().unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(waited[0].trace_dropped, Some(2));
        assert_eq!(t[0].names, strs(&["生成中 2"]));
        assert_eq!(entries_left, 0);
        // 予算が足りれば 5 件が残り、件の数と名前の文字数がその分だけ引かれる
        let (r, waited, chars_left, entries_left) =
            direct_wait(&changing_world(), &spec, 20000, 200);
        r.unwrap();
        let t = waited[0].trace.as_ref().unwrap();
        assert_eq!(t.len(), 5);
        assert_eq!(waited[0].trace_dropped, None);
        let used: usize = t.iter().map(TraceEntry::chars).sum();
        assert_eq!(used, 5 * "生成中 0".chars().count());
        assert_eq!(entries_left, 195);
        assert_eq!(chars_left, 20000 - used);
    }

    /// 1 回の run の名前の文字数の予算は、trace つきの wait_for の間で共有される: 1 つ目が 12 件 19200 char を残すと、
    /// 2 つ目は残り 800 char を上限にして 1600 char の件を捨てる
    #[test]
    fn wait_for_trace_run_budget_shared_across_actions() {
        let mut w = wait_world();
        w.elements = long_names(1);
        // 1 つ目: 判定 k (1〜13) の条件の読みは 0 始まりで 2(k-1) 番目。13 回目で完了の印が出る
        w.elements_seq = (2..=13)
            .map(|k| {
                let mut list = long_names(k);
                if k == 13 {
                    list.push(done_mark());
                }
                (2 * (k - 1), list)
            })
            .collect();
        let world = w.shared();
        let one = wait_json(r#","element":{"name":"完了"},"trace":["生成中"]"#, 10000);
        let s = script(&format!("{one},{one}"));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let v = serde_json::to_value(r.unwrap()).unwrap();
        let first = v["waited"][0]["trace"].as_array().unwrap();
        assert_eq!(first.len(), 12, "13 件のうち古い 1 つを捨てる");
        assert_eq!(v["waited"][0]["trace_dropped"], 1);
        assert_eq!(v["waited"][1]["trace_dropped"], 1, "{}", v["waited"][1]);
        let second: usize = v["waited"][1]["trace"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|e| e["names"].as_array().unwrap().iter())
            .map(|n| n.as_str().unwrap().chars().count())
            .sum();
        assert!(second <= MAX_TRACE_CHARS - 19200, "{second}");
    }

    /// trace の読みの失敗は条件の読みと同じ扱い: (a) 探し直して窓が無ければその回は window_missing で待ちは続く
    /// (b) 窓が残っていれば 8
    #[test]
    fn wait_for_trace_read_failure_follows_condition_rule() {
        let s = script(&wait_json(
            r#","element":{"name":"完了"},"trace":["生成中"]"#,
            5000,
        ));
        // (a) 1 回目の判定の trace の読み (0 始まりで 1 番目) が失敗し、同じ回の探し直し (find の 1 番目) で窓が無い
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        w.ui_elements_fail_at = Some((1, BackendError::Os("読めない".into())));
        w.top_seq = vec![
            (1, Vec::new()),
            (2, vec![top(0x20, "notepad.exe", "a.txt - メモ帳")]),
        ];
        w.elements_seq = vec![(2, vec![named("生成中 10%"), done_mark()])];
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.waited[0].checks, 2, "待ちは続いた");
        let t = report.waited[0].trace.as_ref().unwrap();
        assert_eq!(
            serde_json::to_value(t).unwrap(),
            serde_json::json!([
                {"elapsed_ms": 0, "names": [], "window_missing": true},
                {"elapsed_ms": 250, "names": ["生成中 10%"]},
            ])
        );
        // (b) 窓が残れば 8
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        w.ui_elements_fail_at = Some((1, BackendError::Os("読めない".into())));
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 8, "{e}");
    }

    // --- 時間まで記録するだけの wait_for の observe (D-211) ---

    fn observe_wait_json(timeout_ms: u64) -> String {
        wait_json(r#","trace":["生成中"],"observe":true"#, timeout_ms)
    }

    /// observe は窓があってもすぐには満たさず、timeout_ms まで名前の移り変わりを記録して成功で返す。同じ画面で observe を
    /// 外せば 1 回ですぐ返る。timeout_ms 0 は 1 回だけ読んで成功
    #[test]
    fn wait_for_observe_records_until_timeout_and_succeeds() {
        let observed = || {
            let mut w = wait_world();
            w.elements = vec![named("生成中 10%")];
            w.elements_seq = vec![(2, vec![named("生成中 20%")])];
            w.shared()
        };
        let world = observed();
        let s = script(&observe_wait_json(1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!(wi.elapsed_ms, 1000);
        assert_eq!(wi.checks, 5);
        assert_eq!(
            serde_json::to_value(&wi.trace).unwrap(),
            serde_json::json!([
                {"elapsed_ms": 0, "names": ["生成中 10%"]},
                {"elapsed_ms": 500, "names": ["生成中 20%"]},
            ])
        );
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        assert_eq!(wi.note, None);
        assert_eq!(wi.element, None);
        assert_eq!(wi.matches, None);
        assert_eq!(wi.front, None);
        assert_eq!(world.borrow().ui_element_calls, 5, "trace の読みだけ");
        assert!(world.borrow().sent.is_empty(), "読むだけ");
        // observe を外すと、窓があるので 1 回ですぐ返る (今までどおり)
        let world = observed();
        let s = script(&wait_json(r#","trace":["生成中"]"#, 1000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.waited[0].checks, 1);
        assert_eq!(report.waited[0].elapsed_ms, 0);
        // timeout_ms 0 は 1 回だけ読む
        let world = observed();
        let s = script(&observe_wait_json(0));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.waited[0].checks, 1);
        assert_eq!(report.waited[0].trace.as_ref().map(Vec::len), Some(1));
    }

    /// 窓を 1 度も読めなければ、「変化なしの成功」にせず今までどおり 15 (unmet は window)
    #[test]
    fn wait_for_observe_without_window_times_out() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let s = script(&observe_wait_json(600));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "window", "{d}");
        assert_eq!(d["checks"], 4, "{d}");
        assert_eq!(
            d["trace"],
            serde_json::json!([{"elapsed_ms": 0, "names": [], "window_missing": true}])
        );
        assert!(e.message.contains(", observe=true"), "{}", e.message);
        assert!(e.message.contains(NAMED_WINDOW_SCOPE_NOTE), "{}", e.message);
    }

    /// 1 度でも窓を読めたら、途中で消えて最後まで無くても、時間まで続けて成功。始めに無くて途中で出る形も成功
    #[test]
    fn wait_for_observe_keeps_recording_when_window_goes_away() {
        let s = script(&observe_wait_json(1000));
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        w.top_seq = vec![(2, Vec::new())];
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!((wi.elapsed_ms, wi.checks), (1000, 5));
        assert!(wi.window.is_none(), "最後の確かめで窓が無い");
        assert_eq!(wi.note, None);
        assert_eq!(
            serde_json::to_value(&wi.trace).unwrap(),
            serde_json::json!([
                {"elapsed_ms": 0, "names": ["生成中 10%"]},
                {"elapsed_ms": 500, "names": [], "window_missing": true},
            ])
        );
        let mut w = wait_world();
        let shown = std::mem::take(&mut w.top);
        w.elements = vec![named("生成中 10%")];
        w.top_seq = vec![(2, shown)];
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!((wi.elapsed_ms, wi.checks), (1000, 5));
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        assert_eq!(
            serde_json::to_value(&wi.trace).unwrap(),
            serde_json::json!([
                {"elapsed_ms": 0, "names": [], "window_missing": true},
                {"elapsed_ms": 500, "names": ["生成中 10%"]},
            ])
        );
    }

    /// 語に合う名前が 1 度も出なければ、成功のまま note が付く (窓の題名と同じ名前しか無いときも)。
    /// 途中の 1 回だけでも出ていれば付かない
    #[test]
    fn wait_for_observe_notes_when_no_name_matched() {
        let note = |elements: Vec<(usize, UiElement)>, later: Vec<(usize, UiElement)>| {
            let mut w = wait_world();
            w.elements = elements;
            w.elements_seq = vec![(1, later), (2, vec![done_mark()])];
            let world = w.shared();
            let s = script(&wait_json(
                r#","trace":["生成中","メモ帳"],"observe":true"#,
                600,
            ));
            let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
            r.unwrap().waited[0].note
        };
        assert_eq!(
            note(vec![done_mark()], vec![done_mark()]),
            Some(OBSERVE_NO_NAMES_NOTE)
        );
        let title = || vec![named("a.txt - メモ帳")];
        assert_eq!(note(title(), title()), Some(OBSERVE_NO_NAMES_NOTE));
        assert_eq!(note(vec![done_mark()], vec![named("生成中 10%")]), None);
    }

    /// 件が予算で捨てられても、窓を読めたことと名前が出たことは残る (observe の成否と note が予算に依らない。D-211)
    #[test]
    fn name_trace_remembers_names_after_dropping() {
        let mut t = NameTrace::new(MAX_TRACE_CHARS, 0);
        assert!(!t.read_once && !t.named_once);
        t.push(TraceEntry {
            window_missing: true,
            ..entry(Vec::new())
        });
        assert!(!t.read_once && !t.named_once, "窓の無い読みは数えない");
        t.push(entry(Vec::new()));
        assert!(t.read_once && !t.named_once);
        t.push(entry(strs(&["生成中 10%"])));
        assert!(t.entries.is_empty(), "件は残らない");
        assert!(t.read_once && t.named_once);
        // run の件の予算が残っていない observe でも成功し、note は付かない
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        let names = strs(&["生成中"]);
        let spec = WaitSpec {
            process: "notepad.exe",
            title: None,
            hwnd: None,
            element: None,
            text: None,
            absent: false,
            foreground: false,
            or_host: false,
            trace: Some(&names),
            observe: true,
            timeout_ms: 500,
        };
        let (r, waited, _, _) = direct_wait(&w.shared(), &spec, MAX_TRACE_CHARS, 0);
        r.unwrap();
        assert_eq!(waited[0].trace, Some(Vec::new()));
        assert_eq!(waited[0].trace_dropped, Some(1));
        assert_eq!(waited[0].note, None);
    }

    /// ai-cu の枠が見えていれば (D-233)、記録の途中で人がマウスを動かすと、今の待ちと同じく 6 で止まる
    /// (前面の待ちのような見逃しはしない)
    #[test]
    fn wait_for_observe_stops_on_user_mouse() {
        let mut w = wait_world();
        w.indicator_shown_for = Some(1000);
        w.elements = vec![named("生成中 10%")];
        w.cursor_moves_after_reads = vec![(2, FAR)];
        let world = w.shared();
        let s = script(&observe_wait_json(5000));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(e.message.contains("マウスが予定の位置から"), "{e}");
        assert!(world.borrow().now_ms < 5000, "時間まで待たない");
        assert!(world.borrow().sent.is_empty());
    }

    /// trace の無い待ちの出力は今までどおり (trace と trace_dropped のキーが無い)
    #[test]
    fn wait_for_without_trace_output_unchanged() {
        let world = wait_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json("", 1000)),
        );
        let v = serde_json::to_value(r.unwrap()).unwrap();
        assert!(v["waited"][0].get("trace").is_none(), "{v}");
        assert!(v["waited"][0].get("trace_dropped").is_none(), "{v}");
    }

    /// 要素の条件で満たされた waited の element に、フォーカスと状態が出る (D-089。要素の条件は find の問い合わせ)
    #[test]
    fn wait_for_element_reports_focus_and_states_in_waited() {
        let mut w = wait_world();
        let (h, mut e) = save_button();
        e.focused = true;
        e.toggle = Some("off".into());
        w.elements = vec![(h, e)];
        let world = w.shared();
        let s = script(&wait_json(r#","element":{"name":"保存"}"#, 600));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        let el = report.waited[0].element.as_ref().unwrap();
        assert_eq!(el["focused"], true, "{el}");
        assert_eq!(el["toggle"], "off", "{el}");
        assert!(el.get("selected").is_none(), "{el}");
        assert!(el.get("expanded").is_none(), "{el}");
    }

    /// (4) 文字列の条件: 最初に文字列を持つ要素の文字列 (LF にそろえる) が含めば満たされ、要素に text キーは無い。
    /// 含まなければ 15 で unmet が text。一致した要素が値を持たないだけでも unmet は text で、message に数と
    /// 名前の変化の待ち方 (element.name / --name) が出る (D-154)。値を持つ要素が混ざって含まないときは数を出さない
    #[test]
    fn wait_for_text_condition_matches_or_15_unmet_text_or_element() {
        let mut w = wait_world();
        w.elements = vec![save_button(), document()];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","text":"二行目""#, 600)),
        );
        let report = r.unwrap();
        let wi = &report.waited[0];
        let el = wi.element.as_ref().unwrap();
        assert_eq!(el["type"], "document");
        assert!(el.get("text").is_none(), "{el}");
        assert!(!serde_json::to_string(&report).unwrap().contains("一手ずつ"));
        assert_eq!(el["center"], serde_json::json!({ "x": 400, "y": 300 }));
        // LF にそろえた文字列に対する部分一致。条件の側を CRLF / CR で書いても同じ (両方を LF にそろえる)
        for needle in [
            r#"一手ずつ\n二行目"#,
            r#"一手ずつ\r\n二行目"#,
            r#"一手ずつ\r二行目"#,
        ] {
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(&format!(r#","text":"{needle}""#), 0)),
            );
            assert!(r.is_ok(), "{needle}: {r:?}");
        }
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","text":"三行目""#, 300)),
        );
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(d["unmet"], "text");
        assert_eq!(d["window"]["hwnd"], 0x20);
        assert!(e.message.contains("text が無い"), "{}", e.message);
        // 値を持つ要素が混ざって含まないだけなら、値を持たない要素の数は出さない (D-154)
        assert!(
            !e.message.contains("文字列 (値) を持たない"),
            "{}",
            e.message
        );
        // 値を持たない要素だけ: unmet は text で、数と名前の変化の待ち方が message に出る (D-154)
        let textless_timeout = |e: &AppError| {
            assert_eq!(wait_timeout(e)["unmet"], "text");
            for want in [
                "一致した要素 1 個は文字列 (値) を持たない",
                "element.name",
                "--name",
            ] {
                assert!(e.message.contains(want), "{want}: {}", e.message);
            }
        };
        // 絞り込みの中に文字列を持つ要素が無い (button には文字列が無い)
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(
                r#","element":{"type":"button"},"text":"二行目""#,
                0,
            )),
        );
        textless_timeout(&r.unwrap_err());
        // 文字列を持つ要素が 1 つも無い
        world.borrow_mut().elements = vec![save_button()];
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","text":"二行目""#, 0)),
        );
        textless_timeout(&r.unwrap_err());
    }

    /// 文字列の条件はパスワードの要素の文字列を読まずに飛ばす (D-090): その要素だけの窓では、文字列が一致しても
    /// 満たされず 15 で unmet は element。absent を付けると最初の判定で満たされ、note は既存の element の文
    /// (パスワードの要素は最初から無いと数える。受け入れた振る舞いを固定する)。パスワードだけなら element の文
    /// (値を持たない要素とは分かれる。D-154)
    #[test]
    fn wait_for_text_condition_never_matches_password_element() {
        let secret = || {
            let mut e = el(
                "パスワード",
                "edit",
                Some(Rect::new(110, 60, 200, 20)),
                None,
            );
            e.text = Some("secret".into());
            e.password = true;
            (0x20, e)
        };
        let mut w = wait_world();
        w.elements = vec![secret()];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","text":"secret""#, 300)),
        );
        let e = r.unwrap_err();
        assert_eq!(wait_timeout(&e)["unmet"], "element");
        // absent: 最初の判定で満たされ、note は要素が無いときの element の文
        let report = |elements: Vec<(usize, UiElement)>| {
            let mut w = wait_world();
            w.elements = elements;
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(r#","text":"secret","absent":true"#, 1000)),
            );
            r.unwrap()
        };
        let got = report(vec![secret()]);
        assert_eq!(got.waited[0].checks, 1);
        assert!(got.waited[0].element.is_none());
        let note = waited_note(&got).expect("note");
        assert_eq!(note, absent_note("element", 0));
        assert!(!serde_json::to_string(&got).unwrap().contains("secret"));
    }

    /// (5) absent: ウィンドウが無ければ即時に満たされ window キーは無い。要素があれば時間切れで unmet が element。
    /// 2 回目に消えれば checks 2。absent + text が「要素はあるが含まない」で満たされたときは window はあり element は無い
    #[test]
    fn wait_for_absent_is_satisfied_when_missing_and_times_out_while_present() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","absent":true"#, 1000)),
        );
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert!(wi.window.is_none());
        assert!(wi.element.is_none());
        assert_eq!(wi.checks, 1);
        let v = serde_json::to_value(&report).unwrap();
        assert!(v["waited"][0].get("window").is_none(), "{v}");
        assert_eq!(v["waited"][0]["checks"], 1);
        // 要素が残っていれば時間切れ
        let mut w = wait_world();
        w.elements = vec![save_button()];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(
                r#","element":{"name":"保存"},"absent":true"#,
                300,
            )),
        );
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(d["unmet"], "element");
        assert_eq!(d["window"]["hwnd"], 0x20);
        assert!(e.message.contains("element がまだある"), "{}", e.message);
        assert!(e.message.contains("absent=true"), "{}", e.message);
        // ウィンドウ自身が残っていれば unmet は window
        let world = wait_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","absent":true"#, 0)),
        );
        assert_eq!(wait_timeout(&r.unwrap_err())["unmet"], "window");
        // 2 回目の判定で消える
        let mut w = wait_world();
        w.top_after_finds = Some((1, vec![]));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","absent":true"#, 1000)),
        );
        let wi = &r.unwrap().waited[0];
        assert_eq!(wi.checks, 2);
        assert!(wi.window.is_none(), "消えた後は窓を出さない");
        assert_eq!(wi.elapsed_ms, WAIT_FOR_POLL_MS);
        // absent + text: 要素はあるが含まない → 満たされ、window はあり element は無い
        let mut w = wait_world();
        w.elements = vec![document()];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","text":"三行目","absent":true"#, 1000)),
        );
        let report = r.unwrap();
        let wi = &report.waited[0];
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        assert!(wi.element.is_none());
        let v = serde_json::to_value(&report).unwrap();
        assert!(v["waited"][0].get("window").is_some());
        assert!(v["waited"][0].get("element").is_none(), "{v}");
        // absent + text で含んでいれば時間切れで unmet が text
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","text":"二行目","absent":true"#, 0)),
        );
        assert_eq!(wait_timeout(&r.unwrap_err())["unmet"], "text");
    }

    /// 満たされた結果の JSON の `waited[0].note` (無ければ None)
    fn waited_note(report: &RunReport) -> Option<String> {
        let v = serde_json::to_value(report).unwrap();
        v["waited"][0]
            .get("note")
            .map(|n| n.as_str().expect("note は文字列").to_string())
    }

    /// (5b) absent が最初の判定で満たされると、最初に無かった段 (window / element / text) に応じて
    /// 次に確かめる道具を書いた note が付く (D-070)
    #[test]
    fn wait_for_absent_note_on_first_check_names_next_tool() {
        let run = |w: World, extra: &str| -> RunReport {
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&wait_json(extra, 1000)),
            );
            r.unwrap()
        };
        // (a) ウィンドウが最初から無い → window の文
        let mut w = World::new();
        w.foreground = Some(terminal());
        let report = run(w, r#","absent":true"#);
        assert_eq!(report.waited[0].checks, 1);
        let n = waited_note(&report).expect("note");
        assert!(n.contains("windows") && n.contains("最小化"), "{n}");
        assert!(n.starts_with("最初の確認で既に無かった。"), "{n}");
        // 最小化されているだけでも同じ文
        let mut w = wait_world();
        w.top[0].minimized = true;
        w.top[0].rect = None;
        assert_eq!(
            waited_note(&run(w, r#","absent":true"#)).as_deref(),
            Some(n.as_str())
        );
        // (b) ウィンドウはあるが要素が最初から無い → element の文
        let report = run(
            wait_world(),
            r#","element":{"name":"文書の索引"},"absent":true"#,
        );
        let ne = waited_note(&report).expect("note");
        assert!(ne.contains("find") && ne.contains("gpui"), "{ne}");
        assert!(!ne.contains("windows"), "{ne}");
        assert_eq!(report.waited[0].window.as_ref().map(|w| w.hwnd), Some(0x20));
        // absent + text だけで、一致した要素が値を持たない → 値を持たない要素の専用の文 (D-154)
        let mut w = wait_world();
        w.elements = vec![save_button()];
        let report = run(w, r#","text":"二行目","absent":true"#);
        let nl = waited_note(&report).expect("note");
        assert_eq!(nl, absent_note("text", 1));
        assert_ne!(nl, ne);
        assert!(
            nl.contains("文字列 (値) を持たない")
                && nl.contains("element.name")
                && nl.contains("--name")
                && nl.contains("find"),
            "{nl}"
        );
        // (c) 要素はあるが最初から含まない → text の文
        let mut w = wait_world();
        w.elements = vec![document()];
        let nt = waited_note(&run(w, r#","text":"三行目","absent":true"#)).expect("note");
        assert!(nt.contains("text で"), "{nt}");
        assert!(!nt.contains("gpui") && !nt.contains("windows"), "{nt}");
    }

    /// absent でも、2 回目の判定で満たされたときと、timeout_ms 0 (1 回だけ確かめる) では note のキーが無い (D-070)
    #[test]
    fn wait_for_absent_note_absent_after_second_check_or_timeout_zero() {
        // (a) 2 回目に消えた
        let mut w = wait_world();
        w.top_after_finds = Some((1, vec![]));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","absent":true"#, 1000)),
        );
        let report = r.unwrap();
        assert_eq!(report.waited[0].checks, 2);
        assert_eq!(waited_note(&report), None);
        assert!(report.waited[0].note.is_none());
        // (b) timeout_ms 0 で最初から無い
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","absent":true"#, 0)),
        );
        let report = r.unwrap();
        assert_eq!(report.waited[0].checks, 1);
        assert_eq!(waited_note(&report), None);
    }

    /// (6) 時間切れの進み具合: click の後の wait_for が 15。executed 1、partial false、hint の頭に実行済みの一文、
    /// 末尾は 15 の既定の文。detail の checks は t = 0、250、300 の 3 回、window は null (キーはある)
    #[test]
    fn wait_for_timeout_after_click_reports_progress_and_default_hint() {
        let world = World::new().shared();
        let s = script(&format!(
            r#"{{"type":"click","x":10,"y":10}},{}"#,
            wait_json(r#","title":"zzz""#, 300)
        ));
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(e.action_index, Some(1));
        assert_eq!(progress(&e)["executed"], 1);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(d["timeout_ms"], 300);
        assert_eq!(d["checks"], 3);
        assert_eq!(d["unmet"], "window");
        assert!(d["window"].is_null(), "{d}");
        assert!(d.as_object().unwrap().contains_key("window"));
        let h = e.hint.as_deref().unwrap();
        assert!(h.starts_with("actions[0] は実行済み (executed=1)。"), "{h}");
        assert!(
            h.ends_with(&format!(
                "以下は失敗した actions[1] について: {}",
                ErrorKind::WaitTimeout.hint()
            )),
            "{h}"
        );
        assert!(
            e.message.contains("300 ms") && e.message.contains("確かめた回数 3"),
            "{}",
            e.message
        );
        assert!(e.message.contains("title=\"zzz\""), "{}", e.message);
        let v = e.to_json();
        assert_eq!(v["error"]["code"], "wait_timeout");
        assert_eq!(v["error"]["exit_code"], 15);
        assert_eq!(v["executed"], 1);
        assert!(v.get("waited").is_none(), "満たされた wait_for は無い: {v}");
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1, "click だけ送った");
        assert_eq!(w.now_ms, 300);
    }

    /// (7) 待っている間も停止要因 (目印など) と期限を見る: 最初の 50 ms の待ちで止まる。期限は時計を進める停止要因で
    #[test]
    fn wait_for_honors_stop_sources_and_deadline_while_waiting() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let mut stops = StopSet::new();
        // 1 回目の poll (操作の前) は通し、待ちの中の 2 回目で止める
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(&wait_json("", 5000)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(progress(&e)["partial"], false, "何も送っていない");
        assert_eq!(world.borrow().now_ms, STOP_POLL_MS);
        // 期限: 予算 900 + 余裕 1000 <= 2000 で検証は通るが、待ちの途中で期限が先に来る
        let world = World::new().shared();
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        let mut stops = StopSet::new();
        stops.push(Box::new(Jump(world.clone())));
        let (r, _) = exec(&world, &p, &mut stops, &script(&wait_json("", 900)));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
        assert!(world.borrow().sent.is_empty());
    }

    /// (8) 最小化は「無い」。ホスト、自分の端末、設定の拒否 (deny のクラス) の窓も「無い」(D-139) で、要素も読まない
    #[test]
    fn wait_for_treats_minimized_host_self_and_denied_as_absent() {
        let mut w = wait_world();
        w.top[0].minimized = true;
        w.top[0].rect = None;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json("", 0)),
        );
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(d["unmet"], "window");
        assert!(d["window"].is_null(), "最小化は見なかったのと同じ: {d}");
        assert_eq!(d["checks"], 1, "timeout_ms 0 は 1 回だけ確かめる");
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","absent":true"#, 0)),
        );
        assert!(r.unwrap().waited[0].window.is_none());
        // ホスト (起動した側)、自分の端末 (TUI からの実行)、deny.classes の窓は名指しの候補に入らず、「無い」と
        // 数える (D-139。以前は待たずに 7 / 4)。時間切れまで待って 15 で、要素を読まず、窓を出さない
        let s = script(&wait_json(r#","element":{"name":"保存"}"#, 300));
        let me = wait_world().top[0].info.clone();
        let denied = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nclasses=[\"TargetClass\"]\n"
        ));
        let cases: [(&str, &Policy, Option<&WindowInfo>, &[u32]); 3] = [
            ("host", &policy(ENABLED), None, &[me.pid]),
            ("self", &policy(ENABLED), Some(&me), &[]),
            ("deny.classes", &denied, None, &[]),
        ];
        for (label, p, self_window, host) in cases {
            let world = wait_world().shared();
            let (r, _) = exec_with(&world, p, &mut StopSet::new(), &s, self_window, host);
            let e = r.unwrap_err();
            let d = wait_timeout(&e).clone();
            assert_eq!(d["unmet"], "window", "{label}");
            assert!(d["window"].is_null(), "{label}: {d}");
            assert!(
                e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE),
                "{label}: {}",
                e.message
            );
            assert_eq!(progress(&e)["executed"], 0, "{label}");
            let w = world.borrow();
            assert_eq!(w.now_ms, 300, "{label}: 時間切れまで待つ");
            assert_eq!(w.ui_element_calls, 0, "{label}: 要素を読まない");
            assert!(w.sent.is_empty(), "{label}");
        }
    }

    /// (9) 要素の読み取りの失敗: 読む直前にウィンドウが消えていればその回は「無い」(absent なら満たされる)、
    /// 残っていれば 8
    #[test]
    fn wait_for_tolerates_element_read_failure_when_window_vanished_else_8() {
        let s = script(&wait_json(
            r#","element":{"name":"保存"},"absent":true"#,
            1000,
        ));
        let mut w = wait_world();
        w.elements = vec![save_button()];
        w.ui_elements_fail_at = Some((0, BackendError::Os("ElementFromHandle".into())));
        w.top_after_finds = Some((1, vec![]));
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let wi = &r.unwrap().waited[0];
        assert_eq!(wi.checks, 1);
        assert!(wi.window.is_none());
        assert_eq!(world.borrow().find_window_calls, 2, "探し直した");
        let mut w = wait_world();
        w.elements = vec![save_button()];
        w.ui_elements_fail_at = Some((0, BackendError::Os("ElementFromHandle".into())));
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(progress(&e)["executed"], 0);
        assert!(e.message.contains("ElementFromHandle"), "{}", e.message);
    }

    /// (10) wait_for だけの操作列は入力デスクトップを読まず、ロック中 (カーソルが 5) でも監視なしで読める
    #[test]
    fn wait_for_only_script_skips_input_desktop_and_runs_while_locked() {
        let mut w = wait_world();
        w.input_desktop = Ok(winlogon());
        w.cursor_fail_after_reads = Some((0, cursor_locked()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{{"type":"wait","ms":100}},{}"#,
                wait_json("", 1000)
            )),
        );
        let report = r.unwrap();
        assert_eq!(report.executed, 2);
        assert_eq!(report.waited.len(), 1);
        let w = world.borrow();
        assert_eq!(w.input_desktop_reads, 0);
        assert_eq!(w.keys_held_calls, 0);
        assert!(w.sent.is_empty());
        // 撮影を付けると (wait_for の後に screenshot) 撮影を含むので、ロック中は 14 で止まる
        drop(w);
        let (r, images) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!("{},{SHOT}", wait_json("", 1000))),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert!(images.written.is_empty());
    }

    // --- 対象の窓が前面になるまで待つ wait_for の foreground (D-167) ---

    /// 前面の待ちの対象のメモ帳 (0x20) の窓の情報 (`wait_world` の一覧の窓と同じ)
    fn notepad_front() -> WindowInfo {
        wait_world().top[0].info.clone()
    }

    /// 対象のメモ帳が開いたダイアログ (同じ pid、0x30。所有者の根が 0x20) と、題名
    const DIALOG_TITLE: &str = "保存の確認ダイアログ";
    fn owned_dialog() -> WindowInfo {
        let mut d = window("notepad.exe", "#32770");
        d.hwnd = 0x30;
        d.title = DIALOG_TITLE.into();
        d
    }

    fn fg_wait(timeout_ms: u64) -> String {
        wait_json(r#","foreground":true"#, timeout_ms)
    }

    /// 遠くの点 (閾値より大きく動かした人のカーソル)
    const FAR: Point = Point { x: 1500, y: 900 };

    /// 前面が対象なら最初の判定で満たされる。waited の窓は対象で、要素のキーは無く、何も送らない
    #[test]
    fn wait_for_foreground_met_when_target_is_foreground() {
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(1000)),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        let wi = &report.waited[0];
        assert_eq!(wi.checks, 1);
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        let v = serde_json::to_value(&report).unwrap();
        assert!(v["waited"][0].get("element").is_none(), "{v}");
        assert!(v["waited"][0].get("note").is_none(), "{v}");
        let w = world.borrow();
        assert!(w.sent.is_empty());
        assert_eq!(w.ui_element_calls, 0, "要素は読まない");
        assert!(w.focus_calls.is_empty(), "前面は変えない");
    }

    /// 前面が対象の所有するダイアログなら満たされる。waited の窓は対象の窓で、ダイアログの題名は出力のどこにも無い
    #[test]
    fn wait_for_foreground_met_when_owned_dialog_is_foreground() {
        let mut w = wait_world();
        w.foreground = Some(owned_dialog());
        w.owners = vec![(0x30, 0x20)];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(0)),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].window.as_ref().map(|w| w.hwnd), Some(0x20));
        let v = serde_json::to_value(&report).unwrap().to_string();
        assert!(!v.contains(DIALOG_TITLE), "{v}");
        assert!(!v.contains("#32770"), "{v}");
    }

    /// 前面でない: (a) 同じ pid の所有関係の無い窓 (b) 別の pid の窓 (所有者の根が対象でも) (c) 前面なし
    /// (d) 前面の pid が 0。どれも 15 で unmet は foreground、message に「前面でない」、hint は前面の待ちの文
    #[test]
    fn wait_for_foreground_not_met_for_unowned_other_pid_or_none() {
        let mut unowned = owned_dialog();
        unowned.hwnd = 0x31;
        let mut pid0 = notepad_front();
        pid0.pid = 0;
        type Case = (&'static str, Option<WindowInfo>, Vec<(usize, usize)>);
        let cases: [Case; 4] = [
            ("同じ pid の別の窓", Some(unowned), Vec::new()),
            ("別の pid", Some(chrome()), vec![(0x11, 0x20)]),
            ("前面なし", None, Vec::new()),
            ("pid 0", Some(pid0), Vec::new()),
        ];
        for (label, fg, owners) in cases {
            for surface in [Surface::Cli, Surface::Mcp] {
                let mut w = wait_world();
                w.foreground = fg.clone();
                w.owners = owners.clone();
                let world = w.shared();
                let e = exec_on(
                    &world,
                    &mut StopSet::new(),
                    &script(&fg_wait(0)),
                    &[],
                    surface,
                )
                .unwrap_err();
                let d = wait_timeout(&e).clone();
                assert_eq!(d["unmet"], "foreground", "{label}: {d}");
                assert_eq!(d["window"]["hwnd"], 0x20, "{label}: {d}");
                assert!(e.message.contains("前面でない"), "{label}: {}", e.message);
                assert!(
                    e.message.contains("foreground=true"),
                    "{label}: {}",
                    e.message
                );
                assert_eq!(
                    e.hint.as_deref(),
                    // 面ごとの文 (MCP は呼び出しの制限時間を越えて待つ道を足す。D-190)
                    Some(crate::hint::hint(Hint::ForegroundWait, surface)),
                    "{label}"
                );
                assert!(!e.to_json().to_string().contains(DIALOG_TITLE), "{label}");
            }
        }
    }

    /// 2 回目の判定で前面が対象になる: checks 2、elapsed_ms は 1 回分の間隔
    #[test]
    fn wait_for_foreground_polls_until_target_becomes_foreground() {
        let mut w = wait_world();
        w.foreground_after_reads = Some((1, Some(notepad_front())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(5000)),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].checks, 2);
        assert_eq!(report.waited[0].elapsed_ms, 250);
        assert_eq!(world.borrow().foreground_calls, 2);
    }

    /// 窓が無いなら今までどおり unmet は window で、hint は 15 の既定の文。前面は読まない
    #[test]
    fn wait_for_foreground_missing_window_reports_unmet_window_with_default_hint() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(0)),
        );
        let e = r.unwrap_err();
        let d = wait_timeout(&e).clone();
        assert_eq!(d["unmet"], "window", "{d}");
        // 専用の hint を付けない (出力では 15 の既定の文になる)
        assert_eq!(e.hint, None);
        assert_eq!(
            e.to_json()["error"]["hint"],
            ErrorKind::WaitTimeout.hint(),
            "{e}"
        );
        assert!(e.message.contains(NAMED_WINDOW_SCOPE_NOTE), "{}", e.message);
        assert_eq!(world.borrow().foreground_calls, 0);
    }

    /// absent: 前面が別の窓なら最初の判定で満たされ、note は前面の段の文。前面が対象のままなら 15 で「まだ前面」
    #[test]
    fn wait_for_foreground_absent_met_when_not_foreground_with_note() {
        let world = wait_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","foreground":true,"absent":true"#, 1000)),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].checks, 1);
        assert_eq!(report.waited[0].note, Some(absent_note("foreground", 0)));
        assert!(absent_note("foreground", 0).contains("前面でなかった"));
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json(r#","foreground":true,"absent":true"#, 0)),
        );
        let e = r.unwrap_err();
        assert_eq!(wait_timeout(&e)["unmet"], "foreground");
        assert!(e.message.contains("まだ前面"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(crate::hint::FOREGROUND_WAIT_HINT));
    }

    /// 待つ間に人がカーソルを動かしても、前面の待ちは 6 にならず、3 回目の判定で満たされる。
    /// 同じ移動で foreground の無い wait_for (窓が出ないまま) は今どおり 6 (user_mouse)
    #[test]
    fn wait_for_foreground_is_not_stopped_by_user_mouse() {
        let mut w = wait_world();
        // 読み 0 は開始、1 は操作の前の停止の確認。2 番目の読みの前 (待ちの間) に人が動かす
        w.cursor_moves_after_reads = vec![(2, FAR)];
        w.foreground_after_reads = Some((2, Some(notepad_front())));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(5000)),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].checks, 3);
        assert_eq!(world.borrow().cursor_reads, 2, "待つ間はカーソルを読まない");

        let mut w = World::new();
        w.foreground = Some(terminal());
        w.cursor_moves_after_reads = vec![(2, FAR)];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&wait_json("", 5000)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("マウスが予定の位置から"), "{e}");
    }

    /// 待ち終えたら見張りの基準を今のカーソルに置き直す: 待つ間の移動で後の操作が 6 にならず最後まで実行する。
    /// 続く入力の間は今どおり見張る (move を送った後の wait の間の人の移動で 6)
    #[test]
    fn wait_for_foreground_rebaselines_mouse_watch_after_wait() {
        let actions = format!(
            r#"{},{{"type":"move","x":50,"y":60}},{{"type":"wait","ms":100}}"#,
            fg_wait(5000)
        );
        let run = |moves: Vec<(usize, Point)>| {
            let mut w = wait_world();
            w.foreground_after_reads = Some((2, Some(notepad_front())));
            w.cursor_moves_after_reads = moves;
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&actions),
            );
            (r, world)
        };
        // 読み 0 は開始、1 は wait_for の前の停止の確認。2 は待ちの後 (move の前) の確認で、その前に人が動かした
        let (r, world) = run(vec![(2, FAR)]);
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.executed, 3);
        assert_eq!(world.borrow().sent.len(), 1, "move を送った");
        let reads = world.borrow().cursor_reads;
        // move を送った後の wait の間 (最後の読み) に人が動かすと 6
        let (r, world) = run(vec![(2, FAR), (reads - 1, Point::new(10, 2000))]);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("マウスが予定の位置から"), "{e}");
        assert_eq!(e.action_index, Some(2), "{e}");
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 待ちの後に入力が残っていれば、押されたままのボタンを掛け直して 10 (keys_held) で止め、move を送らない。
    /// 後ろに入力が無ければ満たされて終わる
    #[test]
    fn wait_for_foreground_rechecks_keys_held_before_following_input() {
        let held = || crate::device::HeldInputs {
            keys: Vec::new(),
            buttons: vec!["left"],
        };
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        // run の最初の判定 (読み 0) は通し、待ちの後の判定から押されたまま
        w.held_after_calls = Some((1, held()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{},{{"type":"move","x":50,"y":60}}"#,
                fg_wait(1000)
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.reason, Some(reason::KEYS_HELD), "{e}");
        {
            let w = world.borrow();
            assert!(w.sent.is_empty(), "{:?}", w.sent);
            assert_eq!(w.keys_held_calls, 2);
        }

        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        w.held = held();
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(1000)),
        );
        r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(world.borrow().keys_held_calls, 0);
    }

    /// foreground を付けない wait_for は今どおり: 後ろに入力があっても待ちの後に keys_held を掛け直さず、
    /// run の最初の 1 回だけで move を送る (D-167 の掛け直しは前面の待ちだけ)
    #[test]
    fn wait_for_without_foreground_does_not_recheck_keys_held() {
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        // 掛け直せば押されたままで 10 になる world
        w.held_after_calls = Some((
            1,
            crate::device::HeldInputs {
                keys: Vec::new(),
                buttons: vec!["left"],
            },
        ));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(
                r#"{},{{"type":"move","x":50,"y":60}}"#,
                wait_json("", 1000)
            )),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.executed, 2);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1, "move を送った");
        assert_eq!(w.keys_held_calls, 1);
    }

    /// 時間切れ (15) でも基準を置き直すので、待つ間の人の移動で on_error の 1 枚が user_mouse で断られず、
    /// 止められた扱いにならない
    #[test]
    fn wait_for_foreground_timeout_rebaselines_before_error_shot() {
        let mut w = wait_world();
        // 読み 0 は開始、1 は操作の前の確認。2 は失敗の撮影の前の確認で、その前 (待ちの間) に人が動かした
        w.cursor_moves_after_reads = vec![(2, FAR)];
        let world = w.shared();
        let s = script_on_error(&fg_wait(500), ERR_REGION);
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WaitTimeout, "{e}");
        let json = e.to_json();
        assert_eq!(json["error_shot"]["ok"], true, "{json}");
        assert_eq!(images.written.len(), 1);
    }

    /// 前面の待ちの間も、停止の要求と実行の期限は効く (6)
    #[test]
    fn wait_for_foreground_honors_stop_request_and_deadline() {
        let world = wait_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(&fg_wait(5000)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(world.borrow().now_ms, STOP_POLL_MS);

        let world = wait_world().shared();
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        let mut stops = StopSet::new();
        stops.push(Box::new(Jump(world.clone())));
        let (r, _) = exec(&world, &p, &mut stops, &script(&fg_wait(900)));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
    }

    // --- 起動した側の端末が前面でも満たす wait_for の or_host (D-199) ---

    fn or_host_wait(timeout_ms: u64) -> String {
        wait_json(r#","foreground":true,"or_host":true"#, timeout_ms)
    }

    /// 前面が起動した側の窓なら最初の判定で満たされる。front は host、note は次の手、窓は対象。
    /// 端末の題名もプロセス名も出さず、何も送らず、前面も変えない
    #[test]
    fn wait_for_or_host_met_by_host_front() {
        let world = wait_world().shared();
        let report = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&or_host_wait(1000)),
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let wi = &report.waited[0];
        assert_eq!(wi.checks, 1);
        assert_eq!(wi.front, Some(WaitFront::Host));
        assert_eq!(wi.note, Some(HOST_FRONT_NOTE));
        assert_eq!(wi.window.as_ref().map(|w| w.hwnd), Some(0x20));
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["waited"][0]["front"], "host", "{v}");
        let text = v.to_string();
        assert!(!text.contains("Zed.exe"), "{text}");
        assert!(!text.contains(&terminal().title), "{text}");
        let w = world.borrow();
        assert!(w.sent.is_empty());
        assert!(w.focus_calls.is_empty(), "前面は変えない");
        assert_eq!(w.ui_element_calls, 0, "要素は読まない");
    }

    /// 前面が対象なら front は target で、note のキーは無い (起動した側が分かっていても対象を先に見る)
    #[test]
    fn wait_for_or_host_met_by_target_front() {
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        let world = w.shared();
        let report = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&or_host_wait(1000)),
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].front, Some(WaitFront::Target));
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["waited"][0]["front"], "target", "{v}");
        assert!(v["waited"][0].get("note").is_none(), "{v}");
    }

    /// or_host の無い前面の待ちは今どおり: 前面が起動した側でも 15。対象が前面で満たしても front のキーを出さない
    #[test]
    fn wait_for_foreground_without_or_host_ignores_host_front() {
        let world = wait_world().shared();
        let e = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&fg_wait(0)),
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_err();
        assert_eq!(wait_timeout(&e)["unmet"], "foreground");
        assert!(e.message.contains("対象の窓が前面でない"), "{}", e.message);
        assert!(!e.message.contains("or_host"), "{}", e.message);
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        let world = w.shared();
        let report = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&fg_wait(0)),
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].front, None);
        let v = serde_json::to_value(&report).unwrap();
        assert!(v["waited"][0].get("front").is_none(), "{v}");
    }

    /// 前面が無関係なアプリから 2 回目の判定で起動した側に移る: checks 2、elapsed_ms は 1 回分の間隔
    #[test]
    fn wait_for_or_host_polls_until_host_returns() {
        let mut w = wait_world();
        w.foreground = Some(chrome());
        w.foreground_after_reads = Some((1, Some(terminal())));
        let world = w.shared();
        let report = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&or_host_wait(5000)),
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let wi = &report.waited[0];
        assert_eq!((wi.checks, wi.elapsed_ms), (2, 250));
        assert_eq!(wi.front, Some(WaitFront::Host));
    }

    /// 無関係なアプリ、前面なし、pid 0 の前面 (host_pids に 0 があっても) では満たさない。15 で unmet は
    /// foreground、message は or_host の文と端末が数えられていない場合の 1 文、hint は前面の待ちの文
    #[test]
    fn wait_for_or_host_not_met_by_other_app_or_pid_zero() {
        let mut pid0 = terminal();
        pid0.pid = 0;
        let cases: [(&str, Option<WindowInfo>, Vec<u32>); 3] = [
            ("別のアプリ", Some(chrome()), vec![TERMINAL_PID]),
            ("前面なし", None, vec![TERMINAL_PID]),
            ("pid 0", Some(pid0), vec![0]),
        ];
        for (label, fg, hosts) in cases {
            let mut w = wait_world();
            w.foreground = fg;
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(&or_host_wait(0)),
                &hosts,
                Surface::Cli,
            )
            .unwrap_err();
            let d = wait_timeout(&e).clone();
            assert_eq!(d["unmet"], "foreground", "{label}: {d}");
            for want in [
                "起動した側と分かっている窓も前面でない",
                "起動した側に数えられていない",
                "or_host=true",
            ] {
                assert!(e.message.contains(want), "{label}: {}", e.message);
            }
            assert_eq!(
                e.hint.as_deref(),
                Some(crate::hint::hint(Hint::ForegroundWait, Surface::Cli)),
                "{label}"
            );
        }
    }

    /// 対象の窓が無い・最小化なら、起動した側が前面でも満たさず今どおり unmet は window
    #[test]
    fn wait_for_or_host_missing_window_is_unmet_window() {
        let mut gone = World::new();
        gone.foreground = Some(terminal());
        let mut minimized = wait_world();
        minimized.top[0].minimized = true;
        for (label, w) in [("無い", gone), ("最小化", minimized)] {
            let world = w.shared();
            let e = exec_on(
                &world,
                &mut StopSet::new(),
                &script(&or_host_wait(0)),
                &[TERMINAL_PID],
                Surface::Cli,
            )
            .unwrap_err();
            assert_eq!(wait_timeout(&e)["unmet"], "window", "{label}");
            assert_eq!(e.hint, None, "{label}");
        }
    }

    /// 起動した側を特定できない (host_pids が空) なら断らずに待ち、15 の message に特定できないことを書く
    #[test]
    fn wait_for_or_host_says_when_host_is_unknown() {
        let world = wait_world().shared();
        let e = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&or_host_wait(0)),
            &[],
            Surface::Cli,
        )
        .unwrap_err();
        assert_eq!(wait_timeout(&e)["unmet"], "foreground");
        assert!(e.message.contains("特定できない"), "{}", e.message);
        assert!(!e.message.contains("数えられていない"), "{}", e.message);
    }

    /// 起動した側の前面で満たした後に入力が続いても、前面のガードが今どおり 7 で断り、何も送らない
    #[test]
    fn wait_for_or_host_then_input_is_refused_on_host() {
        let world = wait_world().shared();
        let s = script(&format!(
            r#"{},{{"type":"key","keys":"ctrl+s"}}"#,
            or_host_wait(1000)
        ));
        let e = exec_on(
            &world,
            &mut StopSet::new(),
            &s,
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.kind.exit_code(), 7);
        assert_eq!(e.action_index, Some(1), "{e}");
        assert!(world.borrow().sent.is_empty());
    }

    /// 待つ間に人がカーソルを動かしても 6 にならず、起動した側に戻った回で満たす (D-167 と同じ待ちの輪)
    #[test]
    fn wait_for_or_host_is_not_stopped_by_user_mouse() {
        let mut w = wait_world();
        w.foreground = Some(chrome());
        w.cursor_moves_after_reads = vec![(2, FAR)];
        w.foreground_after_reads = Some((2, Some(terminal())));
        let world = w.shared();
        let report = exec_on(
            &world,
            &mut StopSet::new(),
            &script(&or_host_wait(5000)),
            &[TERMINAL_PID],
            Surface::Cli,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].checks, 3);
        assert_eq!(report.waited[0].front, Some(WaitFront::Host));
        assert_eq!(world.borrow().cursor_reads, 2, "待つ間はカーソルを読まない");
    }

    // --- 前面の待ちを合計の長さまで打ち直す execute_foreground_wait (D-248) ---

    /// 1 回分の待ちが 1000 ms (2000 から実行の余裕 1000 を引いた値) になる設定
    fn retry_policy() -> Policy {
        policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"))
    }

    /// 設定の上限 (1 時間) が 1 つの待ちの上限 `MAX_SINGLE_WAIT_MS` より長い設定
    fn widened_policy() -> Policy {
        policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 3600000\n"))
    }

    /// 前面の待ち `s` を合計 `total_ms` まで打ち直す。起動した側は端末
    fn exec_retry(
        world: &Rc<RefCell<World>>,
        p: &Policy,
        stops: &mut StopSet,
        s: &Script,
        total_ms: u64,
    ) -> Result<RunReport, AppError> {
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        Executor {
            policy: p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops,
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute_foreground_wait(s, &opts(None, &[TERMINAL_PID], Surface::Cli), total_ms)
    }

    /// 打ち直す前面の待ち。`timeout_ms` は 1 回分の長さに置き換わるので、使われない値を書く
    fn retry_wait() -> Script {
        script(&fg_wait(1))
    }

    /// poll のたびに world を見て変え、理由を返せば止める停止要因 (待ちの途中の出来事を時計の時刻で起こす)
    struct OnPoll<F: FnMut(&mut World) -> Option<StopReason>>(Rc<RefCell<World>>, F);

    impl<F: FnMut(&mut World) -> Option<StopReason>> StopSource for OnPoll<F> {
        fn poll(&mut self) -> Option<StopReason> {
            (self.1)(&mut self.0.borrow_mut())
        }
    }

    /// 時計が `at` 以上になった最初の poll で、1 回だけ時計を `ms` 進める停止要因 (PC のスリープを模す)
    fn jump_once(world: &Rc<RefCell<World>>, at: u64, ms: u64) -> StopSet {
        let mut jumped = false;
        let mut stops = StopSet::new();
        stops.push(Box::new(OnPoll(world.clone(), move |w: &mut World| {
            if !jumped && w.now_ms >= at {
                jumped = true;
                w.now_ms += ms;
            }
            None
        })));
        stops
    }

    /// 合計 3500 を 1000 ずつ区切って待ち切ると、1 つの長い待ちの時間切れとして返す: 長さも回数も始めからの合計。
    /// 何も送らず、枠も入力の錠も使わない
    #[test]
    fn foreground_wait_retries_until_total_then_times_out() {
        let world = wait_world().shared();
        let e = exec_retry(
            &world,
            &retry_policy(),
            &mut StopSet::new(),
            &retry_wait(),
            3500,
        )
        .unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "foreground", "{d}");
        assert_eq!(d["timeout_ms"], 3500, "{d}");
        assert_eq!(d["checks"], 18, "5 + 5 + 5 + 3: {d}");
        assert!(e.message.contains("3500 ms のうちに"), "{}", e.message);
        assert!(e.message.contains("確かめた回数 18"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(crate::hint::FOREGROUND_WAIT_HINT));
        assert_eq!(progress(&e)["elapsed_ms"], 3500);
        let w = world.borrow();
        assert_eq!(w.now_ms, 3500);
        assert!(w.sent.is_empty());
        assert!(w.focus_calls.is_empty());
        assert!(w.shows.is_empty() && w.releases.is_empty());
        assert_eq!(w.beeps, 0);
        assert_eq!(w.lock_try_calls, 0);
    }

    /// 既定の [limits] で 2 時間待てる。同じ長さを 1 回の待ちとして渡すと、待ちに入らずに断られる
    #[test]
    fn foreground_wait_covers_hours_with_default_limits() {
        const TWO_HOURS: u64 = 7_200_000;
        let world = wait_world().shared();
        let e = exec_retry(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &retry_wait(),
            TWO_HOURS,
        )
        .unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["timeout_ms"], TWO_HOURS, "{d}");
        // 599000 の回が 12 (1 回に 2397) と、残り 12000 の回が 1 (49)
        assert_eq!(d["checks"], 12 * 2397 + 49, "{d}");
        assert_eq!(world.borrow().now_ms, TWO_HOURS);

        let world = wait_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&fg_wait(TWO_HOURS)),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::InvalidScript);
        let w = world.borrow();
        assert_eq!((w.now_ms, w.foreground_calls), (0, 0));
    }

    /// `max_duration_ms` を 1 つの待ちの上限 (600000) より広げた設定でも、1 回分は 600000 を超えない
    /// (超えると形の検査の 3 で始めから待てない)
    #[test]
    fn foreground_wait_covers_hours_with_widened_limit() {
        const TWO_HOURS: u64 = 7_200_000;
        let world = wait_world().shared();
        let e = exec_retry(
            &world,
            &widened_policy(),
            &mut StopSet::new(),
            &retry_wait(),
            TWO_HOURS,
        )
        .unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["timeout_ms"], TWO_HOURS, "{d}");
        // 600000 の回が 12 (1 回に 2401)
        assert_eq!(d["checks"], 12 * 2401, "{d}");
        assert_eq!(world.borrow().now_ms, TWO_HOURS);
    }

    /// 後の回で前面になったら成功で、`waited` は 1 件。長さも回数も始めからの合計
    #[test]
    fn foreground_wait_met_in_later_round_reports_totals() {
        let mut w = wait_world();
        w.foreground_after_reads = Some((7, Some(notepad_front())));
        let world = w.shared();
        let report = exec_retry(
            &world,
            &retry_policy(),
            &mut StopSet::new(),
            &retry_wait(),
            3500,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.executed, 1);
        assert_eq!(waited_at(&report), (1500, 8));
        assert_eq!(report.elapsed_ms, 1500);
        assert_eq!(world.borrow().now_ms, 1500);
    }

    /// or_host と absent も後の回で満たせる。absent の後の回の確認は最初の確認ではないので、note は付かない
    #[test]
    fn foreground_wait_or_host_and_absent_work_in_later_rounds() {
        let mut w = wait_world();
        w.foreground = Some(chrome());
        w.foreground_after_reads = Some((7, Some(terminal())));
        let report = exec_retry(
            &w.shared(),
            &retry_policy(),
            &mut StopSet::new(),
            &script(&or_host_wait(1)),
            3500,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_at(&report), (1500, 8));
        assert_eq!(report.waited[0].front, Some(WaitFront::Host));

        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        w.foreground_after_reads = Some((7, Some(terminal())));
        let report = exec_retry(
            &w.shared(),
            &retry_policy(),
            &mut StopSet::new(),
            &script(&wait_json(r#","foreground":true,"absent":true"#, 1)),
            3500,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_at(&report), (1500, 8));
        assert_eq!(report.waited[0].note, None);
    }

    /// 窓が無い時間切れは打ち直さず、その回の終わりで返す。`timeout_ms` はそこまでに待った長さ
    #[test]
    fn foreground_wait_returns_window_unmet_at_round_end() {
        let mut gone = World::new();
        gone.foreground = Some(terminal());
        let world = gone.shared();
        let e = exec_retry(
            &world,
            &retry_policy(),
            &mut StopSet::new(),
            &retry_wait(),
            3500,
        )
        .unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "window", "{d}");
        assert_eq!(d["timeout_ms"], 1000, "{d}");
        assert_eq!(e.hint, None);
        assert_eq!(world.borrow().now_ms, 1000);

        // 2 回目の回の途中で窓が消える
        let world = wait_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(OnPoll(world.clone(), |w: &mut World| {
            if w.now_ms >= 1200 {
                w.top.clear();
            }
            None
        })));
        let e = exec_retry(&world, &retry_policy(), &mut stops, &retry_wait(), 3500).unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "window", "{d}");
        assert_eq!(d["timeout_ms"], 2000, "{d}");
        assert_eq!(world.borrow().now_ms, 2000);
    }

    /// 停止の要求は後の回の途中でもすぐ効き、打ち直さない
    #[test]
    fn foreground_wait_is_not_retried_after_stop_request() {
        let world = wait_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopWhen(world.clone(), |w| w.now_ms >= 1200)));
        let e = exec_retry(&world, &retry_policy(), &mut stops, &retry_wait(), 3500).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(!e.past_deadline);
        assert_eq!(progress(&e)["elapsed_ms"], 1200);
        assert_eq!(world.borrow().now_ms, 1200);
    }

    /// 時計が飛んで 1 回分の時間の上限を超えただけなら、続きを待つ。飛んだ回に確かめた 2 回は `checks` に入らない
    #[test]
    fn foreground_wait_continues_after_clock_jump() {
        let mut w = wait_world();
        w.foreground_after_reads = Some((5, Some(notepad_front())));
        let world = w.shared();
        let mut stops = jump_once(&world, 500, 600_000);
        let report = exec_retry(
            &world,
            &retry_policy(),
            &mut stops,
            &retry_wait(),
            3_600_000,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_at(&report), (601_250, 4));
        assert_eq!(report.elapsed_ms, 601_250);
    }

    /// 時計が合計より先まで飛んだら、待たずに 1 回だけ確かめて返す (前面でなければ 15、前面なら成功)
    #[test]
    fn foreground_wait_checks_once_after_jump_past_total() {
        let world = wait_world().shared();
        let mut stops = jump_once(&world, 500, 600_000);
        let e = exec_retry(&world, &retry_policy(), &mut stops, &retry_wait(), 5000).unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "foreground", "{d}");
        assert_eq!(d["timeout_ms"], 600_500, "{d}");
        {
            let w = world.borrow();
            assert_eq!(w.now_ms, 600_500, "飛んだ後は待たない");
            assert_eq!(w.foreground_calls, 3, "飛ぶ前の 2 回と、飛んだ後の 1 回");
        }

        let mut w = wait_world();
        w.foreground_after_reads = Some((2, Some(notepad_front())));
        let world = w.shared();
        let mut stops = jump_once(&world, 500, 600_000);
        let report = exec_retry(&world, &retry_policy(), &mut stops, &retry_wait(), 5000)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_at(&report), (600_500, 1));
    }

    /// 時計が飛んだ間に停止の要求も出ていたら、続きを待たずに停止の要求の 6 を返す (時間の上限の文にしない)。
    /// 飛んだ後に前面を読まない
    #[test]
    fn foreground_wait_stops_when_jump_and_stop_request_coincide() {
        let world = wait_world().shared();
        let mut stops = StopSet::new();
        // 時計を飛ばした poll は時間の上限で終わり、次の poll で停止の要求が見える
        stops.push(Box::new(OnPoll(world.clone(), |w: &mut World| {
            if w.now_ms >= 600_000 {
                return Some(StopReason::External {
                    message: "test".into(),
                });
            }
            if w.now_ms >= 500 {
                w.now_ms += 600_000;
            }
            None
        })));
        let e = exec_retry(
            &world,
            &retry_policy(),
            &mut stops,
            &retry_wait(),
            3_600_000,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("停止: "), "{}", e.message);
        assert!(!e.message.contains("最大実行時間"), "{}", e.message);
        assert_eq!(world.borrow().foreground_calls, 2, "飛ぶ前のまま");
    }

    /// 時計が飛んだ回の回数は残らないので `checks` は 1 だが、始めの確認ではないので absent の note を付けない
    #[test]
    fn foreground_wait_absent_after_clock_jump_has_no_first_check_note() {
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        w.foreground_after_reads = Some((2, Some(terminal())));
        let world = w.shared();
        let mut stops = jump_once(&world, 500, 600_000);
        let report = exec_retry(
            &world,
            &retry_policy(),
            &mut stops,
            &script(&wait_json(r#","foreground":true,"absent":true"#, 1)),
            3_600_000,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_at(&report), (600_500, 1));
        assert_eq!(report.waited[0].note, None);
    }

    /// 区切った回の終わりが遅れて合計を越えたら、1 回だけ確かめ直し、実際に待った長さを返す (指定より短い
    /// 3000 と書かない)
    #[test]
    fn foreground_wait_late_round_end_reports_full_length() {
        let world = wait_world().shared();
        let mut stops = jump_once(&world, 2950, 800);
        let e = exec_retry(&world, &retry_policy(), &mut stops, &retry_wait(), 3500).unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "foreground", "{d}");
        // 飛んだ後に、眠りの残り 50 がある
        assert_eq!(d["timeout_ms"], 3800, "{d}");
        assert_eq!(d["checks"], 5 + 5 + 5 + 1, "{d}");
        assert_eq!(world.borrow().now_ms, 3800);
    }

    /// 時計が飛び続けても終わる: 合計を過ぎた後の回も時間の上限を超えたら、6 をそのまま返す
    #[test]
    fn foreground_wait_ends_when_clock_keeps_jumping() {
        let world = wait_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(OnPoll(world.clone(), |w: &mut World| {
            w.now_ms += 600_000;
            None
        })));
        let e = exec_retry(&world, &retry_policy(), &mut stops, &retry_wait(), 5000).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
        assert_eq!(world.borrow().now_ms, 1_200_000, "2 回で終わる");
    }

    /// 設定の上限が小さく、1 回分が確かめる間隔より短くなるなら、待たずに 4 (休まず打ち直す輪にしない)。
    /// 合計が 1 回に収まれば通る
    #[test]
    fn foreground_wait_too_small_limit_is_denied() {
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1100\n"));
        let world = wait_world().shared();
        let e = exec_retry(&world, &p, &mut StopSet::new(), &retry_wait(), 5000).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(deny_rule(&e), Some("limits.max_duration_ms"));
        {
            let w = world.borrow();
            assert_eq!((w.now_ms, w.foreground_calls), (0, 0));
        }
        let e = exec_retry(&world, &p, &mut StopSet::new(), &retry_wait(), 100).unwrap_err();
        assert_eq!(wait_timeout(&e)["timeout_ms"], 100);
        assert_eq!(world.borrow().now_ms, 100);
    }

    /// 1 回分の操作列: `timeout_ms` だけを替える。前面の待ち 1 つだけの操作列でなければ Internal
    #[test]
    fn foreground_wait_round_accepts_only_single_foreground_wait() {
        let p = policy(ENABLED);
        for (left, want) in [(0, 0), (12_000, 12_000), (7_200_000, 599_000)] {
            let round = foreground_wait_round(&retry_wait(), &p, left).unwrap();
            assert_eq!(round, script(&fg_wait(want)), "{left}");
        }
        // 設定の上限を広げても、1 つの待ちの上限で頭打ち
        let round = foreground_wait_round(&retry_wait(), &widened_policy(), 7_200_000).unwrap();
        assert_eq!(round, script(&fg_wait(MAX_SINGLE_WAIT_MS)));
        let top_level = |field: &str| {
            Script::from_json(&format!(
                r#"{{"version":1,"actions":[{}],{field}}}"#,
                fg_wait(1)
            ))
            .unwrap()
        };
        let cases = [
            ("foreground 無し", script(&wait_json("", 1))),
            (
                "操作 2 つ",
                script(&format!("{},{}", fg_wait(1), fg_wait(1))),
            ),
            (
                "trace",
                script(&wait_json(r#","foreground":true,"trace":["a"]"#, 1)),
            ),
            (
                "observe",
                script(&wait_json(r#","foreground":true,"observe":true"#, 1)),
            ),
            ("on_error", script_on_error(&fg_wait(1), ERR_REGION)),
            ("target", top_level(r#""target":{"process":"notepad.exe"}"#)),
            (
                "watch_responding",
                top_level(r#""watch_responding":{"process":"notepad.exe"}"#),
            ),
        ];
        for (label, s) in cases {
            let e = foreground_wait_round(&s, &p, 1000).expect_err(label);
            assert_eq!(e.kind, ErrorKind::Internal, "{label}: {e}");
        }
    }

    // --- 画面の待ち (wait_stable / wait_change。D-081) ---
    // 矩形は 10x10 (100 点。長辺 256 以下なので縮小を素通りし、差は frames の k の差 / 100)

    const SCREEN_RECT: Rect = Rect::new(0, 0, 10, 10);

    /// `{"type": kind, "region": 10x10, ...extra}`
    fn screen_json(kind: &str, extra: &str) -> String {
        format!(r#"{{"type":"{kind}","region":{{"x":0,"y":0,"w":10,"h":10}}{extra}}}"#)
    }

    fn screen_world(frames: Vec<usize>) -> Rc<RefCell<World>> {
        let mut w = World::new();
        w.frames = frames;
        w.shared()
    }

    fn run_screen(
        world: &Rc<RefCell<World>>,
        json: &str,
    ) -> (Result<RunReport, AppError>, MemoryImages) {
        exec(world, &policy(ENABLED), &mut StopSet::new(), &script(json))
    }

    /// 満たされた記録 (waited) の elapsed_ms と checks
    fn waited_at(report: &RunReport) -> (u64, usize) {
        assert_eq!(report.waited.len(), 1, "{report:?}");
        (report.waited[0].elapsed_ms, report.waited[0].checks)
    }

    /// 動かない画面: stable_ms 300 で t = 0、100、200、300 の 4 回撮って満たす。何も送らず、何も保存しない。
    /// waited に最後の矩形 (rect) が入り、changed_ratio、element、note、window は出さない
    #[test]
    fn wait_stable_still_screen_settles_after_stable_ms() {
        let world = screen_world(Vec::new());
        let (r, images) = run_screen(&world, &screen_json("wait_stable", ""));
        let report = r.unwrap();
        assert_eq!(report.executed, 1);
        assert_eq!(waited_at(&report), (300, 4));
        assert_eq!(report.waited[0].rect, Some(SCREEN_RECT));
        assert!(report.screenshots.is_empty());
        let w = world.borrow();
        assert_eq!(w.capture_calls, 4);
        assert_eq!(w.capture_rects, vec![SCREEN_RECT; 4]);
        assert!(w.sent.is_empty(), "何も送らない");
        assert!(images.written.is_empty(), "画像は保存しない");
        assert_eq!(w.now_ms, 300);
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(
            v["waited"][0],
            serde_json::json!({"action_index":0,"elapsed_ms":300,"checks":4,"rect":{"x":0,"y":0,"w":10,"h":10}})
        );
    }

    /// `{"type":"screenshot","path":"a.png","region":{w x h}, ...extra}`
    fn shot_json(w: u32, h: u32, extra: &str) -> String {
        format!(
            r#"{{"type":"screenshot","path":"a.png","region":{{"x":0,"y":0,"w":{w},"h":{h}}}{extra}}}"#
        )
    }

    /// screenshot の settle (D-081): 動かない画面は wait_stable と同じく t = 0、100、200、300 の 4 回撮って落ち着き、
    /// 最後のフレームを 1 枚だけ保存する (撮り直さない)。結果に settled: true と settle_ms (待った時間) が付く。
    /// settle の無い screenshot の結果には、どちらのキーも出ない
    #[test]
    fn screenshot_settle_waits_until_stable_and_saves_last_frame() {
        let world = screen_world(Vec::new());
        let (r, images) = run_screen(&world, &shot_json(10, 10, r#","settle":{}"#));
        let report = r.unwrap();
        assert_eq!(report.executed, 1);
        assert_eq!(report.screenshots.len(), 1);
        assert_eq!(report.screenshots[0].settled, Some(true));
        assert_eq!(report.screenshots[0].settle_ms, Some(300));
        assert!(report.waited.is_empty(), "settle は waited に積まない");
        let w = world.borrow();
        assert_eq!(
            w.capture_calls, 4,
            "落ち着いた最後のフレームを使い、撮り直さない"
        );
        assert_eq!(w.capture_rects, vec![SCREEN_RECT; 4]);
        assert!(w.sent.is_empty(), "何も送らない");
        assert_eq!(w.now_ms, 300);
        drop(w);
        assert_eq!(images.written.len(), 1, "保存は 1 枚");
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["screenshots"][0]["settled"], true);
        assert_eq!(v["screenshots"][0]["settle_ms"], 300);
        // settle の無い screenshot: 1 回だけ撮り、settled / settle_ms のキーは無い
        let world = screen_world(Vec::new());
        let (r, _) = run_screen(&world, &shot_json(10, 10, ""));
        let report = r.unwrap();
        assert_eq!(world.borrow().capture_calls, 1);
        assert_eq!(report.screenshots[0].settled, None);
        let v = serde_json::to_value(&report).unwrap();
        assert!(v["screenshots"][0].get("settled").is_none(), "{v}");
        assert!(v["screenshots"][0].get("settle_ms").is_none(), "{v}");
    }

    /// screenshot の settle (D-081) で保存するのは、比べるのに縮めた画像 (長辺 256) ではなく撮った大きさの画像。
    /// 長辺 256 を超える矩形 (1000x500) で、settle の無い同じ screenshot と同じ大きさになる
    #[test]
    fn screenshot_settle_saves_full_size_frame() {
        let world = screen_world(Vec::new());
        let (r, images) = run_screen(&world, &shot_json(1000, 500, r#","settle":{}"#));
        let settled = r.unwrap();
        let world = screen_world(Vec::new());
        let (r, _) = run_screen(&world, &shot_json(1000, 500, ""));
        let plain = r.unwrap();
        let size = |rep: &RunReport| (rep.screenshots[0].width, rep.screenshots[0].height);
        assert_eq!(size(&settled), (1000, 500));
        assert_eq!(size(&settled), size(&plain));
        assert_eq!(settled.screenshots[0].settled, Some(true));
        assert_eq!(
            (images.written[0].1.width, images.written[0].1.height),
            (1000, 500)
        );
    }

    /// screenshot の settle (D-081) の時間切れは失敗にしない: 動き続ける画面で既定の 3000 ms 待ち、最後のフレームを
    /// 保存して settled: false、settle_ms 3000 の成功で返す
    #[test]
    fn screenshot_settle_times_out_as_settled_false() {
        // 最後 (31 回目。frames[30]) だけを他のどのフレームとも違う 37 にする (範囲外も最後の値で 37)
        let mut frames: Vec<usize> = (0..30).map(|i| (i % 2) * 100).collect();
        frames.push(37);
        let world = screen_world(frames);
        let (r, images) = run_screen(&world, &shot_json(10, 10, r#","settle":{}"#));
        let report = r.unwrap();
        assert_eq!(report.executed, 1);
        assert_eq!(report.screenshots[0].settled, Some(false));
        assert_eq!(
            report.screenshots[0].settle_ms,
            Some(crate::script::DEFAULT_SETTLE_TIMEOUT_MS)
        );
        assert_eq!(
            world.borrow().capture_calls,
            31,
            "t = 0 から 3000 まで 100 ms ごと"
        );
        assert_eq!(images.written.len(), 1);
        // 最後 (31 回目。frames[30] = 37) のフレームを保存した: 先頭 37 点が 0x00、残りが 0x7f
        let rgba = &images.written[0].1.rgba;
        assert!(rgba[..37 * 4].iter().all(|&b| b == 0x00), "最後のフレーム");
        assert!(rgba[37 * 4..].iter().all(|&b| b == 0x7f), "最後のフレーム");
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["screenshots"][0]["settled"], false);
    }

    /// 最初は動いていて 4 回目 (t = 300) から止まる: 変化のたびに静けさの始まりが進み、最後の変化 + 300 で満たす
    #[test]
    fn wait_stable_resets_quiet_start_on_change() {
        let world = screen_world(vec![0, 1, 2, 3]);
        let (r, _) = run_screen(&world, &screen_json("wait_stable", ""));
        assert_eq!(waited_at(&r.unwrap()), (600, 7));
    }

    /// threshold 以下の小さな変化 (1 段 0.01) は静けさを破らない。threshold 0 なら破る
    #[test]
    fn wait_stable_ignores_change_within_threshold() {
        let frames = vec![0, 1, 2, 3, 4];
        let world = screen_world(frames.clone());
        let (r, _) = run_screen(&world, &screen_json("wait_stable", r#","threshold":0.01"#));
        assert_eq!(waited_at(&r.unwrap()), (300, 4), "0.01 ちょうどは静か");
        let world = screen_world(frames);
        let (r, _) = run_screen(&world, &screen_json("wait_stable", ""));
        assert_eq!(waited_at(&r.unwrap()), (700, 8), "threshold 0 は破る");
    }

    /// 動き続ける画面 (毎回全点が変わる): 15、unmet: stable、detail に最後の矩形と差 1.0、hint は画面の待ちの文
    #[test]
    fn wait_stable_times_out_with_unmet_stable_and_screen_hint() {
        let frames: Vec<usize> = (0..40).map(|i| if i % 2 == 0 { 0 } else { 100 }).collect();
        let world = screen_world(frames);
        let (r, images) = run_screen(&world, &screen_json("wait_stable", r#","timeout_ms":1000"#));
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(
            d,
            &serde_json::json!({
                "timeout_ms": 1000,
                "checks": 11,
                "unmet": "stable",
                "window": null,
                "rect": {"x":0,"y":0,"w":10,"h":10},
                "last_changed_ratio": 1.0,
            })
        );
        assert_eq!(e.action_index, Some(0));
        assert_eq!(e.hint.as_deref(), Some(SCREEN_WAIT_HINT));
        assert_ne!(e.hint.as_deref(), Some(ErrorKind::WaitTimeout.hint()));
        assert!(e.message.contains("落ち着かなかった"), "{}", e.message);
        assert_eq!(progress(&e)["executed"], 0);
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(world.borrow().capture_calls, 11);
        assert!(images.written.is_empty());
        // MCP でも同じ文
        let world = screen_world((0..40).map(|i| (i % 2) * 100).collect());
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let e = Executor {
            policy: &policy(ENABLED),
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut StopSet::new(),
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute_on(
            &script(&screen_json("wait_stable", r#","timeout_ms":300"#)),
            &opts(None, &[], Surface::Mcp),
        )
        .unwrap_err();
        assert_eq!(e.hint.as_deref(), Some(SCREEN_WAIT_HINT));
    }

    /// wait_change: 4 回目 (t = 300) で半分が変わると満たし、changed_ratio に基準との差。
    /// 変わらなければ 15 で unmet: change、last_changed_ratio 0
    #[test]
    fn wait_change_satisfied_on_change_or_15_unmet_change() {
        let world = screen_world(vec![0, 0, 0, 50]);
        let (r, _) = run_screen(&world, &screen_json("wait_change", ""));
        let report = r.unwrap();
        assert_eq!(waited_at(&report), (300, 4));
        assert_eq!(report.waited[0].changed_ratio, Some(0.5));
        assert_eq!(report.waited[0].rect, Some(SCREEN_RECT));
        let world = screen_world(Vec::new());
        let (r, _) = run_screen(&world, &screen_json("wait_change", r#","timeout_ms":500"#));
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_eq!(d["unmet"], "change");
        assert_eq!(d["checks"], 6);
        assert_eq!(d["last_changed_ratio"], 0.0);
        assert_eq!(d["timeout_ms"], 500);
        assert!(e.message.contains("変わらなかった"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(SCREEN_WAIT_HINT));
        assert_eq!(world.borrow().now_ms, 500);
    }

    /// wait_change の threshold: それ以下の変化 (0.03 <= 0.05) では満たさず、超えれば (0.06) 満たす
    #[test]
    fn wait_change_ignores_change_within_threshold() {
        let world = screen_world(vec![0, 0, 3]);
        let (r, _) = run_screen(
            &world,
            &screen_json("wait_change", r#","threshold":0.05,"timeout_ms":500"#),
        );
        let e = r.unwrap_err();
        assert_eq!(wait_timeout(&e)["last_changed_ratio"], 0.03);
        let world = screen_world(vec![0, 0, 6]);
        let (r, _) = run_screen(
            &world,
            &screen_json("wait_change", r#","threshold":0.05,"timeout_ms":500"#),
        );
        let report = r.unwrap();
        assert_eq!(waited_at(&report), (200, 3));
        assert_eq!(report.waited[0].changed_ratio, Some(0.06));
    }

    /// wait_change は直前ではなく基準 (待ち始めのフレーム) と比べる: 1 段ずつ 0.01 だけ変わる画面でも、基準との差が
    /// threshold 0.025 を超えた 3 段目で満たし changed_ratio は 0.03。2 段で止まれば時間切れで last_changed_ratio 0.02
    #[test]
    fn wait_change_compares_with_baseline_not_previous() {
        let json = screen_json("wait_change", r#","threshold":0.025,"timeout_ms":1000"#);
        let world = screen_world(vec![0, 1, 2, 3]);
        let (r, _) = run_screen(&world, &json);
        let report = r.unwrap();
        assert_eq!(waited_at(&report), (300, 4));
        assert_eq!(report.waited[0].changed_ratio, Some(0.03));
        let world = screen_world(vec![0, 1, 2]);
        let (r, _) = run_screen(&world, &json);
        let e = r.unwrap_err();
        assert_eq!(wait_timeout(&e)["last_changed_ratio"], 0.02);
    }

    /// window で待つ: 矩形の位置だけが変わった比較 (大きさは同じ) は変化と数える (差 1.0)。waited に窓と動いた後の
    /// 矩形。時間切れの detail.window に題名は無い。見つからなければ 12 で撮らない
    #[test]
    fn wait_screen_window_move_counts_as_change_and_missing_window_is_12() {
        let np = |rect: Rect| {
            let mut t = top(0x20, "Notepad.exe", "a.txt - メモ帳");
            t.rect = Some(rect);
            t
        };
        let a = Rect::new(100, 100, 200, 100);
        let b = Rect::new(120, 100, 200, 100);
        let mut w = World::new();
        w.default_window = Some(np(a).info);
        w.top = vec![np(a)];
        // 2 回の find_window (撮影 2 回) の後に、同じ大きさのまま右へ動く
        w.top_after_finds = Some((2, vec![np(b)]));
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let s = script(r#"{"type":"wait_change","window":{"process":"notepad.exe"}}"#);
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(waited_at(&report), (200, 3));
        assert_eq!(report.waited[0].changed_ratio, Some(1.0));
        assert_eq!(report.waited[0].rect, Some(b));
        assert_eq!(report.waited[0].window.as_ref().map(|w| w.hwnd), Some(0x20));
        assert_eq!(world.borrow().capture_rects, vec![a, a, b]);
        // 動かない窓の時間切れ: detail.window に題名を入れない
        let s =
            script(r#"{"type":"wait_change","window":{"process":"notepad.exe"},"timeout_ms":200}"#);
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        let d = wait_timeout(&e);
        assert_no_title(&e);
        assert_eq!(d["window"]["hwnd"], 0x20);
        assert_eq!(d["window"]["process"], "Notepad.exe");
        assert_eq!(
            d["rect"],
            serde_json::json!({"x":120,"y":100,"w":200,"h":100})
        );
        // 見つからない
        let before = world.borrow().capture_calls;
        let s =
            script(r#"{"type":"wait_stable","window":{"process":"notepad.exe","title":"zzz"}}"#);
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(world.borrow().capture_calls, before, "撮らない");
        assert_eq!(world.borrow().now_ms, 400, "待たない (前の 2 回の分だけ)");
    }

    /// 撮るたびの判定 (D-081): deny の窓が見えていれば撮らず待たずに 7。待つ間にロックされたら次の撮影の前に 14
    #[test]
    fn wait_screen_refuses_denied_window_and_lock_without_waiting() {
        let mut w = World::new();
        w.stack = vec![stacked(terminal(), Rect::new(5, 5, 200, 200), false)];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &deny_zed(),
            &mut StopSet::new(),
            &script(&screen_json("wait_stable", "")),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.hint.as_deref(), Some(CAPTURE_SENSITIVE_HINT));
        assert_eq!(detail(&e)["window"]["hwnd"], 0x10);
        assert_no_title(&e);
        assert_eq!(world.borrow().capture_calls, 0, "撮らない");
        assert_eq!(world.borrow().now_ms, 0, "待たない");
        // 読みの 0 回目は操作に入る前、1 回目は最初の撮影、2 回目 (次の撮影の前) からロック
        let world = screen_world(Vec::new());
        world.borrow_mut().input_desktop_after_reads = Some((2, Ok(lock_curtain())));
        let (r, _) = run_screen(&world, &screen_json("wait_change", ""));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert_eq!(e.reason, Some(reason::LOCKED));
        assert_eq!(e.action_index, Some(0));
        assert_eq!(progress(&e)["partial"], false);
        let w = world.borrow();
        assert_eq!(w.capture_calls, 1, "ロックの後は撮らない");
        assert_eq!(w.input_desktop_reads, 3);
    }

    /// n 回目の poll で目印のファイルを作る停止要因 (待ちの途中で目印が置かれたことを模す)
    struct SentinelAt {
        polls: u32,
        at: u32,
        inner: crate::estop::SentinelStop,
        path: std::path::PathBuf,
    }

    impl StopSource for SentinelAt {
        fn poll(&mut self) -> Option<StopReason> {
            self.polls += 1;
            if self.polls == self.at {
                std::fs::write(&self.path, b"").unwrap();
            }
            self.inner.poll()
        }
    }

    /// n 回目の poll で時計を ms だけ進める停止要因 (待ちの途中で期限を過ぎたことを模す)
    struct JumpAt(Rc<RefCell<World>>, u32, u64);

    impl StopSource for JumpAt {
        fn poll(&mut self) -> Option<StopReason> {
            if self.1 > 0 {
                self.1 -= 1;
                if self.1 == 0 {
                    self.0.borrow_mut().now_ms += self.2;
                }
            }
            None
        }
    }

    /// 待つ間も停止要因を見る: 停止の要因と目印のファイルで 6、期限 (max_duration_ms) で 6。何も送らない
    #[test]
    fn wait_screen_honors_stop_sources_and_deadline() {
        let world = screen_world(Vec::new());
        let mut stops = StopSet::new();
        // 1 回目の poll (操作の前) は通し、待ちの中の 2 回目で止める
        stops.push(Box::new(StopAfterPolls(1)));
        let json = screen_json("wait_change", r#","timeout_ms":5000"#);
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(&json));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(0));
        assert_eq!(progress(&e)["partial"], false);
        assert_eq!(world.borrow().now_ms, STOP_POLL_MS);
        assert_eq!(world.borrow().capture_calls, 1);
        // 目印のファイル: 3 回目の poll (待ちの 2 回目の区切り) で置かれる
        let path = crate::testing::unique_temp_dir("wait-screen-stop").join("STOP");
        let world = screen_world(Vec::new());
        let mut stops = StopSet::new();
        stops.push(Box::new(SentinelAt {
            polls: 0,
            at: 3,
            inner: crate::estop::SentinelStop::new(vec![path.clone()]),
            path,
        }));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(&json));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("STOP"), "{}", e.message);
        assert_eq!(world.borrow().now_ms, 2 * STOP_POLL_MS);
        // 期限: 予算 900 + 余裕 1000 <= 2000 で検証は通るが、待ちの途中で時計が期限を越える
        let world = screen_world(Vec::new());
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        let mut stops = StopSet::new();
        stops.push(Box::new(JumpAt(world.clone(), 2, 2500)));
        let json = screen_json("wait_change", r#","timeout_ms":900"#);
        let (r, _) = exec(&world, &p, &mut stops, &script(&json));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.message.contains("最大実行時間"), "{}", e.message);
        assert!(world.borrow().sent.is_empty());
    }

    /// 画面の待ちだけの操作列も、操作に入る前に入力デスクトップを判定する (needs_desktop。D-081): ロック中は
    /// 14 で止まり、action_index が付かない (grab の中の判定なら 0 が付く)。撮らない
    #[test]
    fn wait_screen_only_script_checks_input_desktop_before_start() {
        for kind in ["wait_stable", "wait_change"] {
            let world = screen_world(Vec::new());
            world.borrow_mut().input_desktop = Ok(lock_curtain());
            let (r, _) = run_screen(&world, &screen_json(kind, ""));
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{kind}: {e}");
            assert_eq!(e.reason, Some(reason::LOCKED));
            assert_eq!(e.action_index, None, "{kind}");
            let w = world.borrow();
            assert_eq!(w.capture_calls, 0, "{kind}");
            assert_eq!(w.input_desktop_reads, 1, "{kind}");
        }
    }

    /// D-153 の面: `allow.actions` に画面の待ちの名前だけを並べた設定 (総スイッチは真) では、実行器は
    /// 撮らずに 4 (rule は allow.actions、fix に screenshot) で止まる。`screenshot` も並べれば今までどおり満たされる
    #[test]
    fn wait_screen_needs_screenshot_in_allow_actions() {
        for kind in ["wait_stable", "wait_change"] {
            let json = screen_json(kind, r#","timeout_ms":1000"#);
            let world = screen_world(Vec::new());
            let p = policy(&format!("{ENABLED}[allow]\nactions = [\"{kind}\"]\n"));
            let (r, images) = exec(&world, &p, &mut StopSet::new(), &script(&json));
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{kind}: {e}");
            assert!(e.message.contains(kind), "{kind}: {}", e.message);
            assert!(e.message.contains("撮影"), "{kind}: {}", e.message);
            let v = e.to_json();
            assert_eq!(v["error"]["rule"], "allow.actions", "{kind}: {v}");
            let fix = v["error"]["fix"].as_str().unwrap();
            assert!(fix.contains("screenshot"), "{kind}: {fix}");
            let w = world.borrow();
            assert_eq!(w.capture_calls, 0, "{kind}: 撮らない");
            assert!(w.sent.is_empty(), "{kind}");
            assert!(images.written.is_empty(), "{kind}");
            drop(w);
            // 対照: screenshot も並べれば満たされる (動かない画面は wait_stable が落ち着き、
            // 変わる画面は wait_change が変化を捉える)
            let frames = if kind == "wait_change" {
                vec![0, 100]
            } else {
                Vec::new()
            };
            let world = screen_world(frames);
            let p = policy(&format!(
                "{ENABLED}[allow]\nactions = [\"{kind}\", \"screenshot\"]\n"
            ));
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(&json));
            let report = r.unwrap_or_else(|e| panic!("{kind}: {e}"));
            assert_eq!(report.waited.len(), 1, "{kind}: {report:?}");
            assert!(world.borrow().capture_calls > 0, "{kind}");
        }
    }

    // --- 画面の待ちの隠れの猶予 (D-082)。メモ帳 800x600 で、frames の大きな値は全点が変わったフレーム ---

    const ALL_DARK: usize = 1_000_000;

    fn notepad_wait(kind: &str, extra: &str) -> Script {
        script(&format!(
            r#"{{"type":"{kind}","window":{{"process":"notepad.exe"}}{extra}}}"#
        ))
    }

    /// 最初から隠れていて t = 120 で前面に描かれる: 最初のフレームは猶予の後に撮り、変化を捉えて満たす
    #[test]
    fn wait_change_window_waits_out_transient_cover() {
        let mut w = covered_notepad_world();
        w.windows_at_until_ms = Some(120);
        w.frames = vec![0, ALL_DARK];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &notepad_wait("wait_change", r#","timeout_ms":5000"#),
        );
        let report = r.unwrap();
        assert_eq!(report.waited.len(), 1);
        assert_eq!(report.waited[0].changed_ratio, Some(1.0));
        assert_eq!(world.borrow().capture_calls, 2);
    }

    /// 最初のフレームの猶予 (400 ms) は待ちの起点をずらすので、それより短い timeout_ms (300) を食わない:
    /// 15 ではなく満たし、elapsed_ms は猶予を含まない
    #[test]
    fn wait_change_first_frame_grace_does_not_eat_timeout() {
        let mut w = covered_notepad_world();
        w.windows_at_until_ms = Some(400);
        w.frames = vec![0, ALL_DARK];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &notepad_wait("wait_change", r#","timeout_ms":300"#),
        );
        let report = r.unwrap();
        let (elapsed, checks) = waited_at(&report);
        assert!(elapsed < 300, "{elapsed}");
        assert_eq!(checks, 2);
        assert_eq!(world.borrow().now_ms, 400 + WAIT_SCREEN_POLL_MS);
    }

    /// 待つ途中 (t = 50 から 350) の隠れの猶予は elapsed_ms に入る (起点をずらすのは最初のフレームだけ):
    /// t = 0 で基準、t = 100 から 350 まで猶予、350 で 2 枚目 (同じ)、450 で 3 枚目が変わる
    #[test]
    fn wait_change_mid_wait_grace_counts_in_elapsed() {
        let mut w = covered_notepad_world();
        w.windows_at_from_ms = Some(50);
        w.windows_at_until_ms = Some(350);
        w.frames = vec![0, 0, ALL_DARK];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &notepad_wait("wait_change", r#","timeout_ms":5000"#),
        );
        let report = r.unwrap();
        let (elapsed, checks) = waited_at(&report);
        assert!(elapsed >= 350, "{elapsed}");
        assert_eq!(checks, 3);
        assert_eq!(report.waited[0].changed_ratio, Some(1.0));
    }

    /// wait_stable の途中 (t = 50 から 550) の隠れの猶予は静けさに数えない: 猶予の後の 2 枚目では満たさず、
    /// そこから stable_ms (300) の静けさを確かめてから満たす
    #[test]
    fn wait_stable_mid_wait_grace_is_not_quiet() {
        let mut w = covered_notepad_world();
        w.windows_at_from_ms = Some(50);
        w.windows_at_until_ms = Some(550);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &notepad_wait("wait_stable", r#","stable_ms":300,"timeout_ms":5000"#),
        );
        let report = r.unwrap();
        let (elapsed, checks) = waited_at(&report);
        assert!(checks >= 4, "{checks}");
        assert!(elapsed >= 550 + 300, "{elapsed}");
    }

    // ---- 枠と予告の間 (D-093) ----

    const CLICK: &str = r#"{"type":"click","x":10,"y":10}"#;

    /// 入力を許す設定に `[indicator]` の行を足した方針
    fn indicator_policy(extra: &str) -> Policy {
        policy(&format!("{ENABLED}[indicator]\n{extra}"))
    }

    /// 枠の見え方 (`shown_for_ms` の値) を決めた world
    fn indicator_world(shown_for: Option<u64>) -> World {
        let mut w = World::new();
        w.indicator_shown_for = shown_for;
        w
    }

    /// 呼ばれ方: 残す時間 `linger_ms`、予告を省くか
    fn lead_opts(linger_ms: u64, skip_lead: bool) -> ExecOptions<'static> {
        ExecOptions {
            self_window: None,
            host_pids: &[],
            surface: Surface::Cli,
            linger_ms,
            skip_lead,
        }
    }

    /// 予告の間に待った長さ: 実行の開始 (モックの時計の `start`) から `ctx` の起点 (`elapsed_ms` の起点) まで
    fn waited_before_run(world: &Rc<RefCell<World>>, start: u64, report: &RunReport) -> u64 {
        world.borrow().now_ms - start - report.elapsed_ms
    }

    /// 予告の間で止まった失敗: 何も送らず、進み具合が無く、枠を 1 回出して残さずに解く
    fn assert_lead_refused(world: &Rc<RefCell<World>>, e: &AppError) {
        assert!(e.progress.is_none(), "{e:?}");
        assert!(e.to_json().get("executed").is_none());
        assert_eq!(e.action_index, None);
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.shows.len(), 1);
        assert_eq!(w.releases, vec![0], "止められた実行の後は枠を残さない");
    }

    #[test]
    fn overlay_shows_and_releases_for_input_script() {
        let world = World::new().shared();
        let r = exec_opts(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
            &lead_opts(5000, false),
        );
        r.unwrap();
        let w = world.borrow();
        assert_eq!(w.shows.len(), 1);
        assert_eq!(w.releases, vec![5000]);
        assert_eq!(w.sent.len(), 1);
    }

    /// 入力のバッチが無くても、focus だけ、close だけの操作列は画面を変えるので枠を出す
    #[test]
    fn overlay_shows_for_focus_only_and_close_only() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "Notepad.exe", "a.txt - メモ帳")];
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        assert_eq!(r.unwrap().focused.len(), 1);
        assert_eq!(world.borrow().shows.len(), 1, "focus だけ");
        assert_eq!(world.borrow().releases, vec![0]);

        let world = close_world().shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(CLOSE_A));
        assert_eq!(r.unwrap().closed.len(), 1);
        assert_eq!(world.borrow().shows.len(), 1, "close だけ");
        assert_eq!(world.borrow().releases, vec![0]);
    }

    /// 撮影と待ちだけ (画面を変えない) の操作列では、枠を読まず出さない
    #[test]
    fn overlay_not_shown_for_read_only_script() {
        let world = indicator_world(None).shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{SHOT},{{"type":"wait","ms":100}}"#)),
        );
        r.unwrap();
        let w = world.borrow();
        assert!(w.shows.is_empty());
        assert!(w.releases.is_empty());
        assert_eq!(w.indicator_reads, 0);
        assert_eq!(w.now_ms, 100, "予告を待たない");
    }

    /// 枠を出さない操作列 (待ちだけ) でも、止められた実行の後は前の呼び出しが残した自分の枠を消す (D-107)
    #[test]
    fn stopped_read_only_script_releases_overlay() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        // 1 回目の poll (操作の前) は通し、待ちの中の 2 回目で止める
        stops.push(Box::new(StopAfterPolls(1)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(r#"{"type":"wait","ms":5000}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.kind.exit_code(), 6);
        let w = world.borrow();
        assert!(w.shows.is_empty(), "枠を新しく出さない");
        assert_eq!(w.releases, vec![0], "残っている枠を消す");
    }

    /// 検証の失敗 (4)、ロック (14)、押されたままのキー (10) で断る実行では枠を出さない
    #[test]
    fn overlay_not_shown_when_validation_or_precheck_fails() {
        let world = indicator_world(None).shared();
        let (r, _) = exec(
            &world,
            &Policy::closed(),
            &mut StopSet::new(),
            &script(CLICK),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::PolicyDenied);
        assert!(world.borrow().shows.is_empty(), "検証の失敗");

        let mut w = indicator_world(None);
        w.input_desktop = Ok(InputDesktop::Locked { name: None });
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::DesktopUnavailable);
        assert!(world.borrow().shows.is_empty(), "ロック");

        let mut w = indicator_world(None);
        w.held.keys = vec!["shift"];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        assert_eq!(r.unwrap_err().reason, Some(reason::KEYS_HELD));
        let w = world.borrow();
        assert!(w.shows.is_empty(), "押されたままのキー");
        assert!(w.releases.is_empty());
        assert_eq!(w.indicator_reads, 0);
    }

    /// `enabled = false` なら枠も予告の間も無い
    #[test]
    fn overlay_disabled_skips_show_and_lead() {
        let world = indicator_world(None).shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("enabled = false\nsound = true\n"),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let report = r.unwrap();
        assert_eq!(waited_before_run(&world, 0, &report), 0);
        let w = world.borrow();
        assert!(w.shows.is_empty());
        assert!(w.releases.is_empty());
        assert_eq!((w.indicator_reads, w.beeps), (0, 0));
        assert_eq!(w.sent.len(), 1);
    }

    /// 枠が出ていなければ lead_ms まるごと待ってから最初の入力を送る。sound が false なら鳴らさない
    #[test]
    fn lead_waits_when_no_overlay() {
        let world = indicator_world(None).shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("lead_ms = 3000\n"),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let report = r.unwrap();
        assert_eq!(waited_before_run(&world, 0, &report), 3000);
        let w = world.borrow();
        assert_eq!(w.beeps, 0);
        assert_eq!(w.indicator_reads, 1);
        assert_eq!(w.sent.len(), 1);
    }

    /// 枠が出て間もなければ (1000 ms 前)、残り (2000 ms) だけ待つ
    #[test]
    fn lead_waits_only_remaining_when_overlay_is_young() {
        let world = indicator_world(Some(1000)).shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("lead_ms = 3000\n"),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let report = r.unwrap();
        let waited = waited_before_run(&world, 0, &report);
        assert!((2000..3000).contains(&waited), "{waited}");
        assert_eq!(waited, 2000);
    }

    /// 枠が lead_ms 以上前から出ていれば待たず、音も鳴らさない (枠は出す)
    #[test]
    fn lead_skipped_when_overlay_old_enough() {
        let world = indicator_world(Some(3000)).shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("lead_ms = 3000\nsound = true\n"),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let report = r.unwrap();
        assert_eq!(waited_before_run(&world, 0, &report), 0);
        let w = world.borrow();
        assert_eq!(w.beeps, 0);
        assert_eq!(w.shows.len(), 1);
    }

    /// TUI (skip_lead) は枠を出すが、枠を読まず待たない
    #[test]
    fn lead_skipped_for_tui() {
        let world = indicator_world(None).shared();
        let report = exec_opts(
            &world,
            &indicator_policy("lead_ms = 3000\nsound = true\n"),
            &mut StopSet::new(),
            &script(CLICK),
            &lead_opts(0, true),
        )
        .unwrap();
        assert_eq!(waited_before_run(&world, 0, &report), 0);
        let w = world.borrow();
        assert_eq!(w.indicator_reads, 0);
        assert_eq!(w.beeps, 0);
        assert_eq!(w.shows.len(), 1);
        assert_eq!(w.releases, vec![0]);
    }

    /// 静かさ 2000 ms を求め、`capture.min_idle_ms` を 0 にした予告 3000 ms の方針 (実効の静かさは 2000)
    const QUIET_2000: &str = "lead_ms = 3000\nquiet_ms = 2000\n[capture]\nmin_idle_ms = 0\n";

    /// 予告の間の実行: 残す時間を 0 以外にして、予告の間の失敗が release(0) になることを見分ける
    fn lead_exec(world: &Rc<RefCell<World>>, extra: &str) -> Result<RunReport, AppError> {
        exec_opts(
            world,
            &indicator_policy(extra),
            &mut StopSet::new(),
            &script(CLICK),
            &lead_opts(5000, false),
        )
    }

    /// 予告の後半 (2500 ms) にカーソルを動かしても止まらず、基準を置き直して静かさ (2000 ms) の分だけ遅れて送る。
    /// 続く click の確認で 6 にならない (D-184)
    #[test]
    fn lead_mouse_move_rebaselines_and_runs() {
        let mut w = indicator_world(None);
        // 読み 0 は開始の読み。予告の間の k 回目の確認 (k * 50 ms) が読み k
        w.cursor_moves_after_reads = vec![(50, Point::new(1500, 900))];
        let world = w.shared();
        let report = lead_exec(&world, QUIET_2000).unwrap_or_else(|e| panic!("{e}"));
        let waited = waited_before_run(&world, 0, &report);
        assert!(waited >= 4500, "{waited}");
        assert_eq!(waited, 4500);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1);
        assert_eq!(w.releases, vec![5000], "止められていない");
    }

    /// 予告の間 (2500 ms) のキー入力 (無操作の長さで見る) では止まらず、静かさがそろう 4500 ms で送る
    #[test]
    fn lead_input_delays_start_until_quiet() {
        let mut w = indicator_world(None);
        w.inputs_at_ms = vec![2500];
        let world = w.shared();
        let report = lead_exec(&world, QUIET_2000).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 4500);
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 実効の静かさは quiet_ms と capture.min_idle_ms の長い方: quiet 2000・min_idle 3000 で 2500 ms の入力なら 5500 ms
    #[test]
    fn lead_quiet_uses_capture_min_idle_when_longer() {
        let mut w = indicator_world(None);
        w.inputs_at_ms = vec![2500];
        let world = w.shared();
        let report = lead_exec(
            &world,
            "lead_ms = 3000\nquiet_ms = 2000\n[capture]\nmin_idle_ms = 3000\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 5500);
    }

    /// 人が上限 (lead_max_ms 10000) まで触り続けたら、何も送らずに 10 `lead_input` で枠をすぐ消す
    #[test]
    fn lead_gives_up_at_lead_max_with_lead_input() {
        let mut w = indicator_world(None);
        w.inputs_at_ms = (1..=50).map(|k| k * 200).collect();
        let world = w.shared();
        let e = lead_exec(&world, "lead_ms = 3000\n").unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.kind.exit_code(), 10);
        assert_eq!(e.reason, Some(reason::LEAD_INPUT));
        assert_eq!(
            *detail(&e),
            serde_json::json!({
                "idle_ms": 0,
                "lead_ms": 3000,
                "quiet_ms": 3000,
                "min_idle_ms": 3000,
                "lead_max_ms": 10000,
                "waited_ms": 10000,
            })
        );
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::LeadUserActive, Surface::Cli))
        );
        assert_lead_refused(&world, &e);
        assert_eq!(world.borrow().now_ms, 10000);
    }

    /// 予告の前から静かなら lead_ms (3000 ms) で送る
    #[test]
    fn lead_starts_at_lead_ms_when_already_quiet() {
        let mut w = indicator_world(None);
        w.now_ms = 10_000;
        w.last_input_at_ms = Some(1000);
        let world = w.shared();
        let report = lead_exec(&world, "lead_ms = 3000\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 10_000, &report), 3000);
    }

    /// 枠が出て間もない (1000 ms 前。wait_ms 2000) 予告でも静かさを求める: 500 ms の入力なら 2500 ms で送る
    #[test]
    fn lead_young_overlay_still_requires_quiet() {
        let mut w = indicator_world(Some(1000));
        w.inputs_at_ms = vec![500];
        let world = w.shared();
        let report = lead_exec(&world, QUIET_2000).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 2500);
    }

    /// 枠が 2000 ms 前から出ている (wait_ms 1000) 予告は、予告の前から静かなら実効の静かさ (3000) より短い wait_ms で送る
    #[test]
    fn lead_young_overlay_quiet_before_starts_at_wait() {
        let world = indicator_world(Some(2000)).shared();
        let report = lead_exec(&world, "lead_ms = 3000\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 1000);
    }

    /// 静かさがそろった時点で、入力を含む操作列なら押されたままのボタンを読み直し、あれば 10 (keys_held) で何も送らず
    /// 枠を残さない
    #[test]
    fn lead_rechecks_keys_held_after_quiet() {
        let mut w = indicator_world(None);
        // run の最初の判定 (呼び出し 0) は通し、予告の後の判定から押されたまま
        w.held_after_calls = Some((
            1,
            crate::device::HeldInputs {
                keys: Vec::new(),
                buttons: vec!["left"],
            },
        ));
        let world = w.shared();
        let e = lead_exec(&world, "lead_ms = 3000\n").unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.reason, Some(reason::KEYS_HELD), "{e}");
        assert_lead_refused(&world, &e);
        let w = world.borrow();
        assert_eq!(w.keys_held_calls, 2);
        assert!(w.now_ms >= 3000, "{}", w.now_ms);
    }

    /// 入力の無い操作列 (close だけ) は、予告の後も押されたままのキーを読まない
    #[test]
    fn lead_skips_keys_held_recheck_without_input() {
        let mut w = close_world();
        w.indicator_shown_for = None;
        w.held = crate::device::HeldInputs {
            keys: vec!["shift"],
            buttons: vec!["left"],
        };
        let world = w.shared();
        let report = exec_opts(
            &world,
            &indicator_policy("lead_ms = 3000\n"),
            &mut StopSet::new(),
            &script(CLOSE_A),
            &lead_opts(5000, false),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.closed.len(), 1);
        assert_eq!(waited_before_run(&world, 0, &report), 3000);
        assert_eq!(world.borrow().keys_held_calls, 0);
    }

    /// 無操作の長さが読めなければ、カーソルの側だけで数え、動きが無ければ予告の始めから数える。
    /// 枠が若い (wait_ms 1000) 予告で実効の静かさ 3000: 動きが無ければ 3000 ms、2500 ms に動けば 5500 ms で送る。
    /// 上限 (1000 + 延び 7000) まで動き続ければ 10 で、detail に idle_ms が無い
    #[test]
    fn lead_idle_unreadable_counts_from_lead_start() {
        let run = |moves: Vec<(usize, Point)>| {
            let mut w = indicator_world(Some(2000));
            w.idle_ms_err = Some(BackendError::Os("GetLastInputInfo".into()));
            w.cursor_moves_after_reads = moves;
            let world = w.shared();
            let r = lead_exec(&world, "lead_ms = 3000\n");
            (world, r)
        };
        let (world, r) = run(Vec::new());
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 3000);

        let (world, r) = run(vec![(50, Point::new(1500, 900))]);
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 5500);

        // 読みごとに 2 点を行き来する
        let moves = (1..=200)
            .map(|k| {
                let p = if k % 2 == 0 {
                    Point::new(1500, 900)
                } else {
                    Point::new(300, 300)
                };
                (k, p)
            })
            .collect();
        let (world, r) = run(moves);
        let e = r.unwrap_err();
        assert_eq!(e.reason, Some(reason::LEAD_INPUT), "{e}");
        assert_eq!(
            *detail(&e),
            serde_json::json!({
                "lead_ms": 3000,
                "quiet_ms": 3000,
                "min_idle_ms": 3000,
                "lead_max_ms": 10000,
                "waited_ms": 8000,
            })
        );
        assert_lead_refused(&world, &e);
    }

    /// quiet_ms が 0 なら静かさを求めず、入力が続いていても wait_ms (3000 ms) で送る
    #[test]
    fn lead_quiet_zero_starts_at_wait() {
        let mut w = indicator_world(None);
        w.inputs_at_ms = (1..=50).map(|k| k * 200).collect();
        let world = w.shared();
        let report =
            lead_exec(&world, "lead_ms = 3000\nquiet_ms = 0\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_before_run(&world, 0, &report), 3000);
        assert_eq!(world.borrow().sent.len(), 1);
    }

    /// 予告の間に目印のファイル (停止要因) があれば 6 で止まり、枠を残さない
    #[test]
    fn lead_stop_file_releases_without_linger() {
        let world = indicator_world(None).shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(3)));
        let e = exec_opts(
            &world,
            &indicator_policy("lead_ms = 3000\n"),
            &mut stops,
            &script(CLICK),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_lead_refused(&world, &e);
        assert_eq!(world.borrow().now_ms, 4 * STOP_POLL_MS);
    }

    /// 予告の間は時間の上限に数えない: 上限 1500 ms で予告 3000 ms でも、click は通る
    #[test]
    fn lead_does_not_count_toward_max_duration() {
        let world = indicator_world(None).shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("lead_ms = 3000\n[limits]\nmax_duration_ms = 1500\n"),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.executed, 1);
        assert!(report.elapsed_ms < 1500, "{}", report.elapsed_ms);
        assert_eq!(waited_before_run(&world, 0, &report), 3000);
    }

    /// 枠の期限は 予告の間を諦める時刻 (待つときだけ。wait_ms + 延び。延び = 寄せた後の lead_max_ms − lead_ms。
    /// D-184) + 時間の上限 + 残す時間 + 余裕
    #[test]
    fn overlay_deadline_covers_lead_and_run() {
        let rest = 600_000 + 5000 + OVERLAY_DEADLINE_MARGIN_MS;
        for (shown_for, lead_max, want) in [
            (None, "", 3000 + 7000 + rest),
            (Some(1000), "", 2000 + 7000 + rest),
            (Some(3000), "", rest),
            (None, "lead_max_ms = 20000\n", 3000 + 17_000 + rest),
            // lead_ms 未満の上限は lead_ms に寄せる (延びは 0)
            (None, "lead_max_ms = 1000\n", 3000 + rest),
        ] {
            let world = indicator_world(shown_for).shared();
            exec_opts(
                &world,
                &indicator_policy(&format!(
                    "lead_ms = 3000\n{lead_max}[limits]\nmax_duration_ms = 600000\n"
                )),
                &mut StopSet::new(),
                &script(CLICK),
                &lead_opts(5000, false),
            )
            .unwrap();
            assert_eq!(world.borrow().shows, vec![want], "{shown_for:?} {lead_max}");
        }
    }

    /// sound なら、予告の間に入るときに 1 回鳴らす
    #[test]
    fn overlay_sound_beeps_once_when_waiting() {
        let world = indicator_world(None).shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("sound = true\n"),
            &mut StopSet::new(),
            &script(&format!("{CLICK},{CLICK}")),
        );
        r.unwrap();
        assert_eq!(world.borrow().beeps, 1);
    }

    /// 実行の途中の失敗 (7) でも枠を解き、残す時間はそのまま。途中で人に止められた (6) なら残さない
    #[test]
    fn overlay_released_after_failure() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let e = exec_opts(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(world.borrow().releases, vec![5000]);

        let mut w = World::new();
        w.user_moves.push((0, Point::new(1500, 900)));
        let world = w.shared();
        let e = exec_opts(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"move","x":10,"y":10},{"type":"move","x":20,"y":20}"#),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_eq!(world.borrow().releases, vec![0]);
    }

    /// 始めのカーソルが読めない (ロック中) close だけの操作列では、枠も予告も出さず、14 にせず close を走らせる
    #[test]
    fn overlay_skipped_when_desktop_unavailable_at_start() {
        let mut w = close_world();
        w.indicator_shown_for = None;
        w.input_desktop = Ok(winlogon());
        w.cursor_fail_after_reads = Some((0, cursor_locked()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &indicator_policy("lead_ms = 3000\n"),
            &mut StopSet::new(),
            &script(CLOSE_A),
        );
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.closed.len(), 1);
        assert_eq!(waited_before_run(&world, 0, &report), 0);
        let w = world.borrow();
        assert!(w.shows.is_empty());
        assert!(w.releases.is_empty());
        assert_eq!(w.indicator_reads, 0);
        assert_eq!(w.close_calls, vec![0x20]);
    }

    // ---- 枠の見えていない、待ちだけの実行 (D-233) ----

    /// 枠の見え方を決め、待ちの間 (開始と最初の停止の確認の後の、カーソルの読み 2) に人が大きく動かす world
    fn moved_while_waiting(mut w: World, shown_for: Option<u64>) -> Rc<RefCell<World>> {
        w.indicator_shown_for = shown_for;
        w.cursor_moves_after_reads = vec![(2, FAR)];
        w.shared()
    }

    /// 決めた回に world を書き換える関数 (`EditAtPolls`)
    type WorldEdit = fn(&mut World);

    /// 決めた回の poll で world を書き換える停止要因 (同じ確認のカーソルと枠の読みは、書き換えた後になる)。
    /// 自分では止めない
    struct EditAtPolls {
        world: Rc<RefCell<World>>,
        edits: Vec<(u32, WorldEdit)>,
        polls: u32,
    }

    impl StopSource for EditAtPolls {
        fn poll(&mut self) -> Option<StopReason> {
            self.polls += 1;
            for (_, edit) in self.edits.iter().filter(|(at, _)| *at == self.polls) {
                edit(&mut self.world.borrow_mut());
            }
            None
        }
    }

    /// 枠が見えていなければ、待ちだけの実行は人のマウスで止まらない: 待ちの種類ごとに、最後まで待つか条件で返る。
    /// 何も送らず、枠も出さない
    #[test]
    fn wait_only_run_without_frame_ignores_user_mouse() {
        let run = |w: World, json: &str| {
            let world = moved_while_waiting(w, None);
            let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &script(json));
            {
                let w = world.borrow();
                assert_eq!(w.cursor, FAR, "人の移動が起きている: {json}");
                assert_eq!(w.indicator_reads, 1, "動いたときに 1 回だけ読む: {json}");
                assert!(w.sent.is_empty(), "{json}");
                assert!(w.shows.is_empty(), "{json}");
            }
            (r, world)
        };
        // (a) wait は最後まで待つ
        let (r, world) = run(World::new(), WAIT_500);
        assert_eq!(r.unwrap_or_else(|e| panic!("{e}")).executed, 1);
        assert_eq!(world.borrow().now_ms, 500);
        // (b) 満たされない wait_for は時間切れ
        let (r, _) = run(World::new(), &wait_json("", 1000));
        assert_eq!(wait_timeout(&r.unwrap_err())["unmet"], "window");
        // (c) 途中で条件がそろう wait_for は満たされる
        let mut w = wait_world();
        w.elements = vec![named("生成中")];
        w.elements_seq = vec![(2, vec![named("完了")])];
        let (r, _) = run(w, &wait_json(r#","element":{"name":"完了"}"#, 5000));
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].checks, 3);
        // (d) observe は時間まで記録して成功
        let mut w = wait_world();
        w.elements = vec![named("生成中 10%")];
        let (r, _) = run(w, &observe_wait_json(1000));
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(report.waited[0].elapsed_ms, 1000);
        // (e) wait_stable は落ち着くまで待つ
        let (r, _) = run(World::new(), &screen_json("wait_stable", ""));
        let report = r.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waited_at(&report), (300, 4));
    }

    /// 枠が見えていれば (前の呼び出しが残した枠など)、同じ移動で今までどおり 6
    #[test]
    fn wait_only_run_with_frame_stops_on_user_mouse() {
        for json in [WAIT_500.to_string(), wait_json("", 1000)] {
            let world = moved_while_waiting(World::new(), Some(1000));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script(&json),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind.exit_code(), 6, "{e}");
            assert!(e.message.contains("マウスが予定の位置から"), "{e}");
            assert_eq!(world.borrow().releases, vec![0], "残っている枠を消す");
        }
    }

    /// 枠の見え方は、人の動きを見た時点で読む。止めなかった動きは基準を置き直すので、後から枠が出ただけでは止まらない
    #[test]
    fn wait_only_run_reads_frame_when_mouse_moves() {
        let run = |shown_for: Option<u64>, edits: Vec<(u32, WorldEdit)>| {
            let world = indicator_world(shown_for).shared();
            let mut stops = StopSet::new();
            stops.push(Box::new(EditAtPolls {
                world: world.clone(),
                edits,
                polls: 0,
            }));
            let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(WAIT_500));
            let reads = world.borrow().indicator_reads;
            (r, reads)
        };
        let hide: WorldEdit = |w| w.indicator_shown_for = None;
        let show: WorldEdit = |w| w.indicator_shown_for = Some(0);
        let far: WorldEdit = |w| w.cursor = FAR;
        let back: WorldEdit = |w| w.cursor = Point::new(100, 100);
        // (a) 枠が消えた後の移動では止まらない
        let (r, _) = run(Some(1000), vec![(3, hide), (5, far)]);
        assert!(r.is_ok(), "{r:?}");
        // (b) 枠が無い間に動き、その後に枠が出ても、動かなければ止まらない
        let (r, reads) = run(None, vec![(3, far), (5, show)]);
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(reads, 1);
        // (c) 枠が出た後にさらに大きく動けば 6 (起点は置き直した点)
        let (r, reads) = run(None, vec![(3, far), (5, show), (7, back)]);
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(e.message.contains("マウスが予定の位置から"), "{e}");
        assert_eq!(
            detail(&e)["from"],
            serde_json::json!({ "x": FAR.x, "y": FAR.y })
        );
        assert_eq!(reads, 2);
        // (d) 動かなければ枠を読まない
        let (r, reads) = run(None, Vec::new());
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(reads, 0);
    }

    /// TUI からの実行 (skip_lead) は、枠が無くても待ちだけの実行を人のマウスで止める
    #[test]
    fn wait_only_run_from_tui_stops_without_frame() {
        let world = moved_while_waiting(World::new(), None);
        let e = exec_opts(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(WAIT_500),
            &lead_opts(0, true),
        )
        .unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(e.message.contains("マウスが予定の位置から"), "{e}");
    }

    /// 画面を変える実行は、枠を切っていて何も見えていなくても、操作の後の待ちの間の移動で 6
    #[test]
    fn screen_changing_run_without_frame_still_stops_on_user_mouse() {
        let world = indicator_world(None).shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(UserMovesAtPoll {
            world: world.clone(),
            at: 6,
            to: FAR,
            polls: 0,
        }));
        let (r, _) = exec(
            &world,
            &indicator_policy("enabled = false\n"),
            &mut stops,
            &script(&format!("{CLICK},{WAIT_500}")),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(e.message.contains("マウスが予定の位置から"), "{e}");
        assert_eq!(e.action_index, Some(1), "待ちの間に止まる");
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1);
        assert!(w.shows.is_empty());
    }

    /// 枠が見えず人が動かした待ちだけの実行でも、停止の要求と実行の期限は効く (6)。止めた理由は人のマウスではない
    #[test]
    fn wait_only_run_without_frame_honors_stop_request_and_deadline() {
        // (a) 停止の要求。人の移動 (読み 2) の後の poll で止める
        let world = moved_while_waiting(World::new(), None);
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(4)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(WAIT_500));
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(e.message.contains("test"), "{e}");
        assert!(!e.message.contains("マウスが予定の位置から"), "{e}");
        assert_eq!(world.borrow().indicator_reads, 1, "先に人の移動を見ている");

        // (b) 実行の期限。検証は通る長さで、5 回目の poll で時計が進んで期限を越える
        let world = moved_while_waiting(World::new(), None);
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        let mut stops = StopSet::new();
        stops.push(Box::new(JumpAt(world.clone(), 5, 3000)));
        let (r, _) = exec(&world, &p, &mut stops, &script(WAIT_500));
        let e = r.unwrap_err();
        assert_eq!(e.kind.exit_code(), 6, "{e}");
        assert!(e.message.contains("最大実行時間"), "{e}");
        assert!(!e.message.contains("マウスが予定の位置から"), "{e}");
        assert_eq!(world.borrow().indicator_reads, 1, "先に人の移動を見ている");
    }

    /// 撮影を含む実行 (`screenshot`、その `settle`、`on_error`) は、枠が見えていなくても今までどおり人のマウスで 6 に
    /// 止まり、1 枚も残さない
    #[test]
    fn capturing_run_without_frame_still_stops_on_user_mouse() {
        let run = |s: &Script| {
            let world = moved_while_waiting(World::new(), None);
            let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), s);
            let e = r.unwrap_err();
            assert_eq!(e.kind.exit_code(), 6, "{e}");
            assert!(e.message.contains("マウスが予定の位置から"), "{e}");
            assert!(images.written.is_empty(), "撮った画像を残さない");
            world.borrow().capture_calls
        };
        // (a) 待ってから撮る
        assert_eq!(run(&script(&format!("{WAIT_500},{SHOT}"))), 0);
        // (b) settle の待ちの間 (比べるための撮影はある)
        assert!(run(&script(&shot_json(10, 10, r#","settle":{}"#))) > 0);
        // (c) on_error 付きの wait_for
        assert_eq!(run(&script_on_error(&wait_json("", 1000), ERR_REGION)), 0);
    }

    // ---- 入力の錠 (別の ai-cu との排他。D-113) ----

    /// 錠の `release` が呼ばれた回数
    fn lock_releases(w: &World) -> usize {
        w.lock_events
            .iter()
            .filter(|e| matches!(e, LockEvent::Release { .. }))
            .count()
    }

    /// 錠を取ってから操作の前の判定 (押されたままのキー) と枠に進み、途中で止まった drag の離す束を送って枠を解いた
    /// 後に錠を解く
    #[test]
    fn input_lock_taken_before_checks_and_released_after_release_batches() {
        let mut w = World::new();
        // ボタンを押した直後 (2 回目の send の後) に利用者が別の場所へ動かした
        w.user_moves.push((1, Point::new(2000, 1500)));
        let world = w.shared();
        let s = script(
            r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40}"#,
        );
        let e = exec_opts(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let w = world.borrow();
        assert!(
            matches!(
                w.sent.last().unwrap()[..],
                [InputEvent::Button { down: false, .. }]
            ),
            "送信の最後が離す束: {:?}",
            w.sent
        );
        assert_eq!(w.indicator_calls.last(), Some(&"release"));
        assert_eq!(
            w.lock_events,
            vec![
                LockEvent::Acquire {
                    got: true,
                    now_ms: 0,
                    sent: 0,
                    keys_held_calls: 0,
                    indicator_calls: 0,
                },
                LockEvent::Release {
                    now_ms: w.now_ms,
                    sent: w.sent.len(),
                    keys_held_calls: w.keys_held_calls,
                    indicator_calls: w.indicator_calls.len(),
                },
            ],
            "錠は判定と枠より前に取り、離す束と枠の解放の後に解く"
        );
        assert_eq!(w.keys_held_calls, 1, "押されたままのキーの判定は錠の後");
    }

    /// 入力のバッチが無くても、focus だけ、close だけの操作列は画面を変えるので錠を取る
    #[test]
    fn input_lock_taken_for_focus_only_and_close_only() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "Notepad.exe", "a.txt - メモ帳")];
        let world = w.shared();
        let p = notepad_policy();
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        assert_eq!(r.unwrap().focused.len(), 1);
        assert_eq!(world.borrow().lock_try_calls, 1, "focus だけ");
        assert_eq!(lock_releases(&world.borrow()), 1);

        let world = close_world().shared();
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(CLOSE_A));
        assert_eq!(r.unwrap().closed.len(), 1);
        assert_eq!(world.borrow().lock_try_calls, 1, "close だけ");
        assert_eq!(lock_releases(&world.borrow()), 1);
    }

    /// resize だけの操作列も、入力を送らないが画面を変えるので、入力の錠を取り枠を出す (D-150)
    #[test]
    fn input_lock_and_overlay_taken_for_resize_only() {
        let world = resize_world(Some(96)).shared();
        let (r, _) = exec(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &resize_json(r#","width":800,"height":600"#),
        );
        assert_eq!(r.unwrap().resized.len(), 1);
        let w = world.borrow();
        assert_eq!(w.lock_try_calls, 1, "resize だけ");
        assert_eq!(lock_releases(&w), 1);
        assert_eq!(w.shows.len(), 1, "枠を出す");
        assert_eq!(w.releases, vec![0]);
        assert!(w.sent.is_empty());
    }

    // --- clipboard (D-157) ---

    const CLIP_AB: &str = r#"{"type":"clipboard","text":"a\nb"}"#;

    /// 改行を CRLF にそろえて置き、結果に chars・lines・history_excluded を出す (文は出さない)。入力は送らない
    #[test]
    fn clipboard_sets_crlf_text_and_reports_counts() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLIP_AB),
        );
        let report = r.unwrap();
        assert_eq!(report.executed, 1);
        assert_eq!(
            report.clipboard,
            vec![ClipboardInfo {
                action_index: 0,
                chars: 4,
                lines: 2,
                history_excluded: true,
            }]
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["clipboard"],
            serde_json::json!([{"action_index":0,"chars":4,"lines":2,"history_excluded":true}])
        );
        assert!(!json.to_string().contains("a\\r\\nb"), "{json}");
        let w = world.borrow();
        assert_eq!(w.clipboard_sets, vec!["a\r\nb".to_string()]);
        assert!(w.sent.is_empty(), "入力は送らない");
        drop(w);
        // clipboard の無い操作列の出力には clipboard を出さない (今までの出力を変えない)
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"wait","ms":0}"#),
        );
        assert!(
            serde_json::to_value(r.unwrap())
                .unwrap()
                .get("clipboard")
                .is_none()
        );
    }

    /// 人が操作中なら、前面が端末 (許可の外) でも 10 で何も置かない
    #[test]
    fn clipboard_refuses_when_user_active_without_setting() {
        let mut w = World::new();
        w.idle_ms = 100;
        w.foreground = Some(terminal());
        let world = w.shared();
        let p = policy(&format!("{ENABLED}[capture]\nmin_idle_ms = 3000\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(CLIP_AB));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert!(e.message.contains("クリップボードを書き換えない"), "{e}");
        assert_eq!(detail(&e)["idle_ms"], 100);
        assert_eq!(detail(&e)["min_idle_ms"], 3000);
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::ClipboardUserActive, Surface::Cli))
        );
        assert_eq!(progress(&e)["partial"], false);
        assert!(world.borrow().clipboard_sets.is_empty());
    }

    /// ai-cu 自身の入力の直後も人の操作に数える: [move, clipboard] は 10 で、hint が置く順を案内する。
    /// [clipboard, move] は通る
    #[test]
    fn clipboard_after_own_input_in_same_run_is_10() {
        let mut w = World::new();
        w.input_resets_idle = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"move","x":10,"y":10}},{CLIP_AB}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(
            e.hint.as_deref().unwrap().contains("入力の前に置く"),
            "{e:?}"
        );
        assert!(world.borrow().clipboard_sets.is_empty());

        let mut w = World::new();
        w.input_resets_idle = true;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{CLIP_AB},{{"type":"move","x":10,"y":10}}"#)),
        );
        assert_eq!(r.unwrap().executed, 2);
        let w = world.borrow();
        assert_eq!(w.clipboard_sets.len(), 1);
        assert_eq!(w.sent.len(), 1);
    }

    /// 設定の limits.max_text_len を超える文は 4 (type と同じ判定)。何も置かない
    #[test]
    fn clipboard_over_max_text_len_is_4() {
        let world = World::new().shared();
        let p = policy(&format!("{ENABLED}[limits]\nmax_text_len = 5\n"));
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"clipboard","text":"abcdef"}"#),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(e.deny.as_ref().map(|d| d.rule), Some("limits.max_text_len"));
        assert!(world.borrow().clipboard_sets.is_empty());
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"clipboard","text":"abcde"}"#),
        );
        r.unwrap();
    }

    /// 改行を含む文は enter、タブを含む文は tab のキーの規則に通す (type と同じ判定)。断れば 4 で何も置かない
    #[test]
    fn clipboard_newline_refused_when_enter_denied_is_4() {
        for (deny, bad, ok) in [
            ("enter", r#""a\nb""#, r#""ab""#),
            ("enter", r#""a\rb""#, r#""a\tb""#),
            ("tab", r#""a\tb""#, r#""a\nb""#),
        ] {
            let p = policy(&format!("{ENABLED}[deny]\nkeys=[\"{deny}\"]\n"));
            let world = World::new().shared();
            let (r, _) = exec(
                &world,
                &p,
                &mut StopSet::new(),
                &script(&format!(r#"{{"type":"clipboard","text":{bad}}}"#)),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{deny} {bad}: {e}");
            assert_eq!(e.deny.as_ref().map(|d| d.rule), Some("deny.keys"));
            assert!(world.borrow().clipboard_sets.is_empty());
            let (r, _) = exec(
                &world,
                &p,
                &mut StopSet::new(),
                &script(&format!(r#"{{"type":"clipboard","text":{ok}}}"#)),
            );
            r.unwrap_or_else(|e| panic!("{deny} {ok}: {e}"));
        }
    }

    /// 他のアプリが開いていれば試し直し、開けたら置く
    #[test]
    fn clipboard_busy_retries_then_sets() {
        let mut w = World::new();
        w.clipboard_busy = 2;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLIP_AB),
        );
        assert_eq!(r.unwrap().clipboard.len(), 1);
        let w = world.borrow();
        assert_eq!(w.clipboard_sets.len(), 1);
        assert_eq!(w.now_ms, 2 * STOP_POLL_MS, "50 ms ごとに 2 回待った");
    }

    /// 試し直しの上限まで開けなければ 8 (`clipboard_busy`)。最後の GetLastError を message に添える。partial は偽
    #[test]
    fn clipboard_busy_times_out_with_reason() {
        let mut w = World::new();
        w.clipboard_busy = u32::MAX;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLIP_AB),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert_eq!(e.reason, Some(reason::CLIPBOARD_BUSY));
        assert!(
            e.message.starts_with("クリップボードは書き換えていない。"),
            "{e}"
        );
        assert!(
            e.message.contains(&format!(
                "GetLastError={}",
                crate::testing::MOCK_CLIPBOARD_BUSY_ERROR
            )),
            "{e}"
        );
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::ClipboardBusy, Surface::Cli))
        );
        assert_eq!(progress(&e)["partial"], false);
        let w = world.borrow();
        assert!(w.clipboard_sets.is_empty());
        assert!(
            w.now_ms >= CLIPBOARD_OPEN_MS,
            "上限まで待った: {}",
            w.now_ms
        );
        assert!(w.now_ms < CLIPBOARD_OPEN_MS + 2 * STOP_POLL_MS);
    }

    /// 前の手の後の 8 の hint は、D-065 の前置き (操作ごと打ち直さない) と clipboard の手だけの案内の両方を持つ
    #[test]
    fn clipboard_busy_after_prior_action_hint_says_only_clipboard() {
        let mut w = World::new();
        w.clipboard_busy = u32::MAX;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"wait","ms":0}},{CLIP_AB}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.reason, Some(reason::CLIPBOARD_BUSY));
        let h = e.hint.as_deref().unwrap();
        assert!(h.contains("操作ごと打ち直さない"), "{h}");
        assert!(h.contains("clipboard の手だけ"), "{h}");
        assert_eq!(progress(&e)["executed"], 1);
        assert_eq!(progress(&e)["partial"], false);
    }

    /// 試し直しの待ちの間も停止要因を見る (6)
    #[test]
    fn clipboard_busy_wait_honors_stop_sources() {
        let mut w = World::new();
        w.clipboard_busy = u32::MAX;
        let world = w.shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(3)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(CLIP_AB));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let w = world.borrow();
        assert!(w.clipboard_sets.is_empty());
        assert!(w.now_ms < CLIPBOARD_OPEN_MS, "上限より前に止まる");
    }

    /// 空にした後に置けなければ 8 と partial (元の中身は失われた)。前の手の後なら前置きと clipboard の手だけの
    /// 案内の両方を持つ
    #[test]
    fn clipboard_failure_after_empty_is_8_with_partial() {
        let mut w = World::new();
        w.clipboard_fail = Some(crate::testing::ClipboardFail::AfterEmpty);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{{"type":"wait","ms":0}},{CLIP_AB}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert!(
            e.message.contains("元の中身は失われ、クリップボードは空"),
            "{e}"
        );
        assert!(!e.message.contains("書き換えていない"), "{e}");
        assert_eq!(progress(&e)["partial"], true);
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(hint(Hint::ClipboardEmptied, Surface::Cli)),
            "{h}"
        );
        assert!(h.contains("操作ごと打ち直さない"), "{h}");
        assert!(h.contains("clipboard の手だけ"), "{h}");
        assert!(world.borrow().clipboard_sets.is_empty());
    }

    /// 開く前の失敗は 8 で、partial は偽 (中身は変わらない)
    #[test]
    fn clipboard_failure_before_open_is_8_without_partial() {
        let mut w = World::new();
        w.clipboard_fail = Some(crate::testing::ClipboardFail::BeforeOpen);
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLIP_AB),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert_eq!(e.reason, None);
        assert_eq!(progress(&e)["partial"], false);
        assert!(world.borrow().clipboard_sets.is_empty());
    }

    /// deny.actions の clipboard は 4 で、何も置かない
    #[test]
    fn clipboard_denied_by_policy_is_4() {
        let world = World::new().shared();
        let p = policy(&format!("{ENABLED}[deny]\nactions=[\"clipboard\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(CLIP_AB));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(e.deny.as_ref().map(|d| d.rule), Some("deny.actions"));
        assert!(world.borrow().clipboard_sets.is_empty());
    }

    /// allow.actions に clipboard が無ければ 4
    #[test]
    fn clipboard_not_in_allow_actions_is_4() {
        let world = World::new().shared();
        let p = policy(&format!("{ENABLED}[allow]\nactions=[\"key\"]\n"));
        let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(CLIP_AB));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(e.deny.as_ref().map(|d| d.rule), Some("allow.actions"));
        assert!(world.borrow().clipboard_sets.is_empty());
    }

    /// general.input_enabled が偽の設定と、層が空の既定では 4 (resize と同じく実入力の側)
    #[test]
    fn clipboard_refused_when_input_disabled_is_4() {
        for p in [
            policy("[general]\ninput_enabled = false\ncapture_enabled = true\n"),
            Policy::closed(),
        ] {
            let world = World::new().shared();
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(CLIP_AB));
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
            assert!(world.borrow().clipboard_sets.is_empty());
        }
    }

    /// clipboard だけの操作列も、人の環境を変えるので入力の錠を取り枠を出す (D-157)
    #[test]
    fn input_lock_and_overlay_taken_for_clipboard_only() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLIP_AB),
        );
        assert_eq!(r.unwrap().clipboard.len(), 1);
        let w = world.borrow();
        assert_eq!(w.lock_try_calls, 1, "clipboard だけ");
        assert_eq!(lock_releases(&w), 1);
        assert_eq!(w.shows.len(), 1, "枠を出す");
        assert!(w.sent.is_empty());
    }

    /// [clipboard, key ctrl+v] がパスワード欄に向かうと、key の束のパスワード欄の判定 (D-090) で 4。clipboard は済んでいる
    #[test]
    fn clipboard_then_paste_into_password_field_is_refused_by_key_guard() {
        let world = pw_world(Ok(Some(true)));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(&format!(r#"{CLIP_AB},{{"type":"key","keys":"ctrl+v"}}"#)),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied, "{e}");
        assert_eq!(
            e.deny.as_ref().map(|d| d.rule),
            Some("general.password_input")
        );
        assert_eq!(e.action_index, Some(1));
        assert_eq!(progress(&e)["executed"], 1);
        let w = world.borrow();
        assert_eq!(w.clipboard_sets.len(), 1);
        assert!(w.sent.is_empty(), "ctrl+v は送っていない");
    }

    /// 撮影だけ、待ちだけ、wait_for だけの操作列は画面を変えないので錠を取らない
    #[test]
    fn input_lock_not_taken_for_capture_wait_or_read_only_scripts() {
        let wait_for = wait_json("", 0);
        // 前面の待ち (D-167) も読むだけ
        let wait_fg = wait_json(r#","foreground":true"#, 0);
        for actions in [
            SHOT,
            r#"{"type":"wait","ms":100}"#,
            wait_for.as_str(),
            wait_fg.as_str(),
        ] {
            let world = World::new().shared();
            let (_r, _) = exec(
                &world,
                &notepad_policy(),
                &mut StopSet::new(),
                &script(actions),
            );
            let w = world.borrow();
            assert_eq!(w.lock_try_calls, 0, "{actions}");
            assert!(w.lock_events.is_empty(), "{actions}");
        }
    }

    /// 検証で断る操作列 (4) は錠を取らない
    #[test]
    fn input_lock_not_taken_when_validation_refuses() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &Policy::closed(),
            &mut StopSet::new(),
            &script(CLICK),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::PolicyDenied);
        assert_eq!(world.borrow().lock_try_calls, 0);
    }

    /// 取れない間は 50 ms ごとに試し、4 回目 (始めから 150 ms) で取って送る。取れない間はキーの状態を読まない
    #[test]
    fn input_lock_waits_until_free_then_runs() {
        let start = 1000;
        let mut w = World::new();
        w.now_ms = start;
        w.lock_busy = 3;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        r.unwrap_or_else(|e| panic!("{e}"));
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1);
        assert_eq!(w.lock_try_calls, 4);
        let acquires: Vec<(bool, u64, usize)> = w
            .lock_events
            .iter()
            .filter_map(|e| match *e {
                LockEvent::Acquire {
                    got,
                    now_ms,
                    keys_held_calls,
                    ..
                } => Some((got, now_ms - start, keys_held_calls)),
                LockEvent::Release { .. } => None,
            })
            .collect();
        assert_eq!(
            acquires,
            vec![
                (false, 0, 0),
                (false, STOP_POLL_MS, 0),
                (false, 2 * STOP_POLL_MS, 0),
                (true, 3 * STOP_POLL_MS, 0),
            ]
        );
        assert_eq!(lock_releases(&w), 1);
    }

    /// 錠を待った実行は、枠が十分前から出ていても、TUI (skip_lead) でも、予告の間を縮めず lead_ms をまるごと待つ。
    /// 待たない実行は今までどおり省く。lead_ms が 0 なら待った後も待たない
    #[test]
    fn input_lock_wait_runs_full_lead_even_if_frame_shown() {
        let run = |busy: usize, extra: &str, skip_lead: bool| {
            // 枠は lead_ms より十分前から出ている
            let mut w = indicator_world(Some(u64::MAX));
            w.lock_busy = busy;
            let world = w.shared();
            let report = exec_opts(
                &world,
                &indicator_policy(extra),
                &mut StopSet::new(),
                &script(CLICK),
                &lead_opts(0, skip_lead),
            )
            .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(world.borrow().sent.len(), 1);
            waited_before_run(&world, 0, &report)
        };
        for skip_lead in [false, true] {
            assert_eq!(run(0, "lead_ms = 3000\n", skip_lead), 0, "{skip_lead}");
            assert_eq!(
                run(1, "lead_ms = 3000\n", skip_lead),
                STOP_POLL_MS + 3000,
                "{skip_lead}"
            );
            assert_eq!(
                run(1, "lead_ms = 0\n", skip_lead),
                STOP_POLL_MS,
                "{skip_lead}"
            );
        }
    }

    /// ずっと取れなければ、30 秒で 16 (`input_busy`) を返し、何も送らない。進み具合を付けず、錠も枠も解かない
    #[test]
    fn input_lock_timeout_is_16_without_sending() {
        let mut w = World::new();
        w.lock_busy = usize::MAX;
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::InputBusy);
        assert_eq!(e.kind.exit_code(), 16);
        let v = e.to_json();
        assert_eq!(v["error"]["code"], "input_busy");
        assert!(
            e.message
                .contains(&format!("{} 秒", INPUT_LOCK_WAIT_MS / 1000)),
            "{}",
            e.message
        );
        let waited = detail(&e)["waited_ms"].as_u64().unwrap();
        assert!(waited >= INPUT_LOCK_WAIT_MS, "{waited}");
        assert!(e.progress.is_none());
        assert!(v.get("executed").is_none());
        assert!(v.get("partial").is_none());
        assert_eq!(e.hint(), ErrorKind::InputBusy.hint());
        let w = world.borrow();
        assert!(w.sent.is_empty());
        assert_eq!(lock_releases(&w), 0);
        assert!(w.shows.is_empty());
        assert!(w.releases.is_empty());
        assert_eq!(w.keys_held_calls, 0);
    }

    /// 錠を待つ間に停止要因が立つと 6 で何も送らず、前の呼び出しの枠を 1 回だけ消す。待った後の予告の間で
    /// 止まる (人の入力が上限まで続いた 10 `lead_input`。D-184) ときも、枠の解放は 1 回だけ
    #[test]
    fn input_lock_wait_honors_stop_file() {
        let mut w = World::new();
        w.lock_busy = usize::MAX;
        let world = w.shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(2)));
        let e = exec_opts(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(CLICK),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert!(e.progress.is_none());
        {
            let w = world.borrow();
            assert!(w.sent.is_empty());
            assert_eq!(w.now_ms, 3 * STOP_POLL_MS, "3 回目の待ちの後の確認で止まる");
            assert!(w.shows.is_empty());
            assert_eq!(w.releases, vec![0], "前の呼び出しの枠を 1 回だけ消す");
            assert_eq!(lock_releases(&w), 0);
        }

        let mut w = World::new();
        w.lock_busy = 1;
        // 予告の間ずっと人が入力し続ける (200 ms ごと。錠の待ちの分も覆う)
        w.inputs_at_ms = (1..=100).map(|k| k * 200).collect();
        let world = w.shared();
        let e = exec_opts(
            &world,
            &indicator_policy("lead_ms = 3000\n"),
            &mut StopSet::new(),
            &script(CLICK),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.reason, Some(reason::LEAD_INPUT), "{e}");
        assert_lead_refused(&world, &e);
        assert_eq!(lock_releases(&world.borrow()), 1);
    }

    /// 錠を待つ間はマウスを読まない (動かしているのは前の ai-cu で、見ると誤って 6 になる)。待つ間に
    /// カーソルが動いていても、監視は錠を取った後の始めの読みから始まり、6 にならずに送る。
    /// 取れないまま 16 で終わる待ちでも、カーソルを 1 度も読まない
    #[test]
    fn input_lock_wait_ignores_mouse_moves() {
        let mut w = World::new();
        w.lock_busy = 3;
        // 待つ間に前の ai-cu が動かした: 始めの読みの時点で、もう遠くにある
        w.cursor_moves_after_reads = vec![(0, Point::new(3000, 2000))];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        r.unwrap_or_else(|e| panic!("{e}"));
        {
            let w = world.borrow();
            assert_eq!(w.sent.len(), 1);
            assert_eq!(w.lock_try_calls, 4);
        }

        let mut w = World::new();
        w.lock_busy = usize::MAX;
        w.cursor_moves_after_reads = vec![(0, Point::new(3000, 2000)), (1, Point::new(10, 10))];
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::InputBusy);
        let w = world.borrow();
        assert_eq!(w.cursor_reads, 0, "錠を待つ間にマウスを読まない");
        assert!(w.sent.is_empty());
    }

    /// 実行の途中の失敗 (7) と停止 (6) の後も錠を 1 回解く
    #[test]
    fn input_lock_released_after_failure_and_stop() {
        let mut w = World::new();
        w.foreground = Some(terminal());
        let world = w.shared();
        let e = exec_opts(
            &world,
            &notepad_policy(),
            &mut StopSet::new(),
            &script(r#"{"type":"key","keys":"a"}"#),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard);
        assert_eq!(lock_releases(&world.borrow()), 1);

        let mut w = World::new();
        w.user_moves.push((0, Point::new(1500, 900)));
        let world = w.shared();
        let e = exec_opts(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(r#"{"type":"move","x":10,"y":10},{"type":"move","x":20,"y":20}"#),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_eq!(lock_releases(&world.borrow()), 1);
    }

    /// 錠の試みが失敗したら 8 で何も送らない (守りの層なので断る向き)
    #[test]
    fn input_lock_error_is_8_without_sending() {
        let mut w = World::new();
        w.lock_err = Some(BackendError::Os("CreateMutexExW が失敗".into()));
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError);
        assert_eq!(e.kind.exit_code(), 8);
        let w = world.borrow();
        assert!(w.sent.is_empty());
        assert_eq!(w.lock_try_calls, 1);
        assert!(w.lock_events.is_empty());
        assert!(w.shows.is_empty());
        assert_eq!(w.keys_held_calls, 0);
    }

    /// 入力は許し、撮影を切った設定 (D-152)
    const NO_CAPTURE: &str = "[general]\ninput_enabled = true\ncapture_enabled = false\n";

    /// 断った軸の設定のキー (`rule`)
    fn deny_rule(e: &AppError) -> Option<&'static str> {
        e.deny.as_ref().map(|d| d.rule)
    }

    /// 端末が前面で、メモ帳 (0x20、題名 "a.txt - メモ帳") を前面にしてよい world
    fn titled_notepad_world() -> World {
        let mut w = World::new();
        w.foreground = Some(terminal());
        w.top = vec![top(0x20, "notepad.exe", "a.txt - メモ帳")];
        w
    }

    /// D-152: 撮影の許可が無ければ、process だけの focus は今までどおり成功し、結果の title は null (キーは残す)。
    /// 撮影の許可があれば題名を出す (対照)
    #[test]
    fn focus_hides_title_without_capture() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let world = titled_notepad_world().shared();
        let (r, _) = exec(&world, &policy(NO_CAPTURE), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.focused.len(), 1);
        assert_eq!(report.focused[0].hwnd, 0x20);
        assert_eq!(report.focused[0].title, None);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["focused"][0].get("title"),
            Some(&serde_json::Value::Null),
            "{json}"
        );
        assert!(!json.to_string().contains("メモ帳"), "{json}");
        assert_eq!(world.borrow().focus_calls, vec![0x20]);
        // 対照: 撮影の許可があれば題名を出す
        let world = titled_notepad_world().shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(
            r.unwrap().focused[0].title.as_deref(),
            Some("a.txt - メモ帳")
        );
    }

    /// D-152: 既に前面の早い成功の経路も、同じ作り方で題名を伏せる
    #[test]
    fn focus_already_foreground_hides_title_without_capture() {
        let mut w = titled_notepad_world();
        w.foreground = Some(w.top[0].info.clone());
        let world = w.shared();
        let (r, _) = exec(
            &world,
            &policy(NO_CAPTURE),
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        let report = r.unwrap();
        assert!(
            world.borrow().focus_calls.is_empty(),
            "既に前面なら呼ばない"
        );
        assert_eq!(report.focused[0].hwnd, 0x20);
        assert_eq!(report.focused[0].title, None);
    }

    /// D-152: capture_enabled は真でも allow.actions に screenshot が無ければ (`windows` が 4 の設定)、題名を伏せる
    #[test]
    fn focus_hides_title_when_screenshot_not_in_allow_actions() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nactions = [\"focus\", \"close\", \"resize\"]\n"
        ));
        let world = titled_notepad_world().shared();
        let (r, _) = exec(
            &world,
            &p,
            &mut StopSet::new(),
            &script(r#"{"type":"focus","process":"notepad.exe"}"#),
        );
        let report = r.unwrap();
        assert_eq!(report.focused[0].hwnd, 0x20);
        assert_eq!(report.focused[0].title, None);
    }

    /// D-152: 撮影の許可が無ければ、process だけの resize は成功し、結果の title は null。撮影の許可があれば出す (対照)
    #[test]
    fn resize_hides_title_without_capture() {
        let s = script(r#"{"type":"resize","process":"notepad.exe","width":800,"height":600}"#);
        let world = resize_world(Some(96)).shared();
        let (r, _) = exec(&world, &policy(NO_CAPTURE), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.resized[0].hwnd, 0x20);
        assert_eq!(report.resized[0].title, None);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["resized"][0].get("title"),
            Some(&serde_json::Value::Null),
            "{json}"
        );
        assert!(!json.to_string().contains("メモ帳"), "{json}");
        assert_eq!(world.borrow().resize_calls.len(), 1);
        let world = resize_world(Some(96)).shared();
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(
            r.unwrap().resized[0].title.as_deref(),
            Some("a.txt - メモ帳")
        );
    }

    /// 題名での名指し (focus / resize の title、close) の操作 (D-152)
    const TITLED_NAMING: [&str; 3] = [
        r#"{"type":"focus","process":"notepad.exe","title":"a.txt"}"#,
        r#"{"type":"resize","process":"notepad.exe","title":"a.txt","width":800,"height":600}"#,
        r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#,
    ];

    /// D-152: 撮影の許可が無ければ、title での名指しと close は (検証で) 4。rule は撮影を断った軸、hint は専用の文。
    /// 窓に何もしない
    #[test]
    fn titled_naming_and_close_refused_without_capture() {
        for json in TITLED_NAMING {
            let world = resize_world(Some(96)).shared();
            let (r, _) = exec(
                &world,
                &policy(NO_CAPTURE),
                &mut StopSet::new(),
                &script(json),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{json}: {e}");
            assert_eq!(e.kind.exit_code(), 4);
            assert_eq!(deny_rule(&e), Some("general.capture_enabled"), "{json}");
            assert_eq!(
                e.hint.as_deref(),
                Some(crate::hint::TITLE_NAMING_HINT),
                "{json}"
            );
            let w = world.borrow();
            assert!(w.focus_calls.is_empty(), "{json}");
            assert!(w.close_calls.is_empty(), "{json}");
            assert!(w.resize_calls.is_empty(), "{json}");
        }
    }

    /// 検証を通さずに、実行器の本体 (`execute_checked`) へ渡す (守りの重ねのテスト)
    fn exec_unvalidated(
        world: &Rc<RefCell<World>>,
        p: &Policy,
        s: &Script,
    ) -> Result<RunReport, AppError> {
        let plans = s
            .actions
            .iter()
            .map(|a| crate::plan::plan(a).unwrap())
            .collect();
        let v = crate::validate::Validation {
            issues: vec![],
            plans,
            key_repeats: vec![],
            on_error: None,
        };
        let mut sink = MockSink(world.clone());
        let desktop = MockDesktop(world.clone());
        let mut clock = MockClock(world.clone());
        let mut images = MemoryImages::default();
        let mut stops = StopSet::new();
        let screen = desktop.virtual_screen().unwrap();
        let mut cleanup = Cleanup::default();
        Executor {
            policy: p,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut stops,
            images: &mut images,
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute_checked(
            screen,
            &v,
            s,
            &opts(None, &[], Surface::Cli),
            WaitBefore::default(),
            true,
            false,
            &mut State::default(),
            &mut cleanup,
        )
    }

    /// D-152 の守りの重ね: 検証を通さずに実行器の本体 (`execute_checked`) へ渡しても、title での名指しと close は
    /// 探す前に 4 で断る (入口の配線を撃つ)
    #[test]
    fn executor_refuses_titled_naming_without_validation() {
        let p = policy(NO_CAPTURE);
        for json in TITLED_NAMING {
            let world = resize_world(Some(96)).shared();
            let e = exec_unvalidated(&world, &p, &script(json)).unwrap_err();
            assert_eq!(e.kind, ErrorKind::PolicyDenied, "{json}: {e}");
            assert_eq!(e.action_index, Some(0), "{json}");
            assert_eq!(deny_rule(&e), Some("general.capture_enabled"), "{json}");
            let w = world.borrow();
            assert_eq!(w.find_window_calls, 0, "探す前に断る: {json}");
            assert!(w.focus_calls.is_empty(), "{json}");
            assert!(w.close_calls.is_empty(), "{json}");
            assert!(w.resize_calls.is_empty(), "{json}");
        }
    }

    /// D-152: 守りの重ねの自由関数。撮影の許可が無く題名で名指ししたときだけ 4 (rule と fix は撮影の軸、hint は専用の文)
    #[test]
    fn refuse_title_naming_denies_only_titled_naming_without_capture() {
        let no_capture = policy(NO_CAPTURE);
        let e = refuse_title_naming(&no_capture, true).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PolicyDenied);
        assert_eq!(deny_rule(&e), Some("general.capture_enabled"));
        assert!(e.deny.as_ref().unwrap().fix.is_some(), "{e:?}");
        assert!(e.message.starts_with("題名での名指し"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some(crate::hint::TITLE_NAMING_HINT));
        assert!(refuse_title_naming(&no_capture, false).is_ok());
        assert!(refuse_title_naming(&policy(ENABLED), true).is_ok());
        let no_shot_action = policy(&format!("{ENABLED}[allow]\nactions = [\"focus\"]\n"));
        let e = refuse_title_naming(&no_shot_action, true).unwrap_err();
        assert_eq!(deny_rule(&e), Some("allow.actions"));
    }

    /// D-152: 撮影の許可が無ければ、失敗の message (最小化の 11 と 7) の対象の表示から題名を外し、process と hwnd で
    /// 示す。撮影の許可があれば題名を含む (対照)
    #[test]
    fn failure_message_omits_title_without_capture() {
        let focus = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        let resize =
            script(r#"{"type":"resize","process":"notepad.exe","width":800,"height":600}"#);
        for (p, readable) in [(policy(NO_CAPTURE), false), (policy(ENABLED), true)] {
            for s in [&focus, &resize] {
                let mut w = resize_world(Some(96));
                w.top[0].minimized = true;
                let world = w.shared();
                let (r, _) = exec(&world, &p, &mut StopSet::new(), s);
                let e = r.unwrap_err();
                assert_eq!(e.reason, Some(reason::MINIMIZED), "{e}");
                assert!(e.message.contains("hwnd=0x20"), "{}", e.message);
                assert!(e.message.contains("\"notepad.exe\""), "{}", e.message);
                assert_eq!(
                    e.message.contains("a.txt"),
                    readable,
                    "readable={readable}: {}",
                    e.message
                );
            }
        }
    }

    /// D-152: MCP の補助プロセスで前面にした経路 (helper = true) も、撮影の許可が無ければ結果の title を null にし、
    /// 結果の JSON のどこにも題名を出さない。撮影の許可があれば題名を出す (対照)
    #[test]
    fn focus_helper_hides_title_without_capture() {
        let s = script(r#"{"type":"focus","process":"notepad.exe"}"#);
        for (p, readable) in [(policy(NO_CAPTURE), false), (policy(ENABLED), true)] {
            let world = refused_world(Some(terminal()));
            {
                let mut w = world.borrow_mut();
                w.top[0].info.title = "a.txt - メモ帳".into();
                w.helper = HelperOutcome::Accepted;
            }
            let report =
                exec_on_with(&world, &p, &mut StopSet::new(), &s, &[1], Surface::Mcp).unwrap();
            assert_eq!(report.focused.len(), 1, "readable={readable}");
            assert_eq!(report.focused[0].hwnd, 0x20);
            assert!(report.focused[0].helper, "補助の経路を通った");
            assert_eq!(world.borrow().helper_calls, vec![0x20]);
            let json = serde_json::to_value(&report).unwrap();
            if readable {
                assert_eq!(report.focused[0].title.as_deref(), Some("a.txt - メモ帳"));
            } else {
                assert_eq!(report.focused[0].title, None);
                assert_eq!(
                    json["focused"][0].get("title"),
                    Some(&serde_json::Value::Null),
                    "{json}"
                );
                assert!(!json.to_string().contains("メモ帳"), "{json}");
            }
        }
    }

    // ---- 失敗のとき撮る 1 枚 (on_error。D-158) ----

    /// on_error の撮る矩形 (region)。操作列の `SHOT` とは別の矩形 (同じ撮影の失敗の除外に当たらない)
    const ERR_REGION: &str = r#"{"path":"err.png","region":{"x":0,"y":0,"w":8,"h":6}}"#;

    /// 操作列に on_error を足した形。`shot` は screenshot の項目の JSON
    fn script_on_error(actions: &str, shot: &str) -> Script {
        Script::from_json(&format!(
            "{{\"version\":1,\"actions\":[{actions}],\"on_error\":{{\"screenshot\":{shot}}}}}"
        ))
        .unwrap()
    }

    /// 条件が真になった poll から止める停止要因 (撮る前の停止の判定を撃つ)
    struct StopWhen(Rc<RefCell<World>>, fn(&World) -> bool);

    impl StopSource for StopWhen {
        fn poll(&mut self) -> Option<StopReason> {
            (self.1)(&self.0.borrow()).then(|| StopReason::External {
                message: "test".into(),
            })
        }
    }

    /// メモ帳 (許可) が (100, 100, 800, 600) にあり、その外の (1990, 1990, 50, 50) の下は許可外の chrome。
    /// click (10, 10) はメモ帳に届き、click (2000, 2000) は前面のガードで 7 になる
    fn on_error_world() -> World {
        let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
        let mut w = World::new();
        w.default_window = Some(np.info.clone());
        w.top = vec![np];
        w.windows_at = vec![(Rect::new(1990, 1990, 50, 50), chrome())];
        w
    }

    fn notepad_only() -> Policy {
        policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"))
    }

    const CLICK_THEN_GUARDED: &str =
        r#"{"type":"click","x":10,"y":10},{"type":"click","x":2000,"y":2000}"#;
    const ERR_NOTEPAD: &str = r#"{"path":"err.png","window":{"process":"notepad.exe"}}"#;

    /// 操作に入った後の失敗 (2 つ目の click が 7) で on_error の窓を 1 枚撮り、最上位の error_shot に出す。
    /// executed と screenshots には数えず、action_index は失敗した操作の添字
    #[test]
    fn on_error_shot_taken_after_guard_failure() {
        let world = on_error_world().shared();
        let s = script_on_error(CLICK_THEN_GUARDED, ERR_NOTEPAD);
        let (r, images) = exec(&world, &notepad_only(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(1));
        let json = e.to_json();
        assert_eq!(json["executed"], 1, "{json}");
        let shot = &json["error_shot"];
        assert_eq!(shot["ok"], true, "{json}");
        assert_eq!(shot["path"], "err.png", "{json}");
        assert_eq!(shot["action_index"], 1, "{json}");
        assert_eq!(shot["window"]["hwnd"], 0x20, "{json}");
        assert!(shot.get("hint").is_none(), "{json}");
        assert_eq!(json["screenshots"], serde_json::json!([]), "{json}");
        assert_eq!(json["error"]["code"], "foreground_guard", "{json}");
        assert_eq!(images.written.len(), 1);
        assert_eq!(images.written[0].0, "err.png");
    }

    /// 停止の目印の 6 では撮らない (error_shot のキーが無い)
    #[test]
    fn on_error_shot_not_taken_on_stop() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let s = script_on_error(
            r#"{"type":"click","x":10,"y":10},{"type":"wait","ms":5000}"#,
            ERR_REGION,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let json = e.to_json();
        assert!(
            json.get("executed").is_some(),
            "操作に入った後の失敗: {json}"
        );
        assert!(json.get("error_shot").is_none(), "{json}");
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// 実行の途中の 10 (自分の入力の直後の clipboard) では撮らない。撮影は無操作を見ないので、除外が無ければ撮れてしまう
    #[test]
    fn on_error_shot_not_taken_on_user_active_mid_run() {
        let mut w = World::new();
        w.input_resets_idle = true;
        let world = w.shared();
        let s = script_on_error(
            &format!(r#"{{"type":"move","x":10,"y":10}},{CLIP_AB}"#),
            ERR_REGION,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::UserActive, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(e.to_json().get("error_shot").is_none(), "{e:?}");
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// 2 つ目の操作 (screenshot) の直前にロックになった 14 では撮らない
    #[test]
    fn on_error_shot_not_taken_on_desktop_unavailable_mid_run() {
        let mut w = World::new();
        w.input_desktop_after_reads = Some((1, Ok(InputDesktop::Locked { name: None })));
        let world = w.shared();
        let s = script_on_error(
            &format!(r#"{{"type":"click","x":10,"y":10}},{SHOT}"#),
            ERR_REGION,
        );
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::DesktopUnavailable, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(e.to_json().get("error_shot").is_none(), "{e:?}");
        assert!(images.written.is_empty());
        assert_eq!(
            world.borrow().input_desktop_reads,
            2,
            "開始時と撮影の直前だけ"
        );
    }

    /// cursor_clipped の 6 (人の操作ではない) も撮らない (撮る前の停止の判定が同じずれを拾い直すので。D-158)
    #[test]
    fn on_error_shot_not_taken_on_cursor_clipped() {
        let mut w = World::new();
        w.clip_after_sends = vec![(0, Rect::new(0, 200, 500, 500))];
        let world = w.shared();
        let s = script_on_error(CLICK_THEN_WAIT, ERR_REGION);
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, Some(reason::CURSOR_CLIPPED));
        assert!(e.to_json().get("error_shot").is_none(), "{e:?}");
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// 枠を出さない操作列 (撮影だけ) の失敗の後、撮る前の停止の判定で止められたら、撮らずに ok: false (6) を出し、
    /// 前の呼び出しが残した枠を release(0) で消す (後始末を停止と同じにする。D-158)
    #[test]
    fn on_error_shot_stop_releases_frame_without_shown_frame() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        // 2 つ目の撮影の窓を探した (見つからずに 12 で失敗した) 後の poll から止める
        stops.push(Box::new(StopWhen(world.clone(), |w| {
            w.find_window_calls >= 1
        })));
        let s = script_on_error(
            &format!(
                r#"{SHOT},{{"type":"screenshot","path":"b.png","window":{{"process":"notepad.exe"}}}}"#
            ),
            ERR_REGION,
        );
        let (r, images) = exec(&world, &notepad_only(), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound, "{e}");
        assert_eq!(e.action_index, Some(1));
        let json = e.to_json();
        let shot = &json["error_shot"];
        assert_eq!(shot["ok"], false, "{json}");
        assert_eq!(shot["code"], "stopped", "{json}");
        assert_eq!(shot["exit_code"], 6, "{json}");
        assert!(shot.get("hint").is_none(), "{json}");
        assert_eq!(images.written.len(), 1, "操作列の SHOT だけ");
        let w = world.borrow();
        assert!(w.shows.is_empty(), "枠を新しく出さない");
        assert_eq!(w.releases, vec![0], "残っている枠を消す");
    }

    /// 7 の失敗の後、撮る前の停止の判定で人のマウスの移動に当たれば、撮らずに ok: false (6)。元の error は 7 のまま。
    /// 枠は残す時間 (linger) ではなく release(0) で解く
    #[test]
    fn on_error_shot_checks_stop_before_capture() {
        // 失敗までのカーソルの読みの回数を、on_error の無い同じ実行で数える (次の読みが撮る前の停止の判定)
        let world = on_error_world().shared();
        let e = exec_opts(
            &world,
            &notepad_only(),
            &mut StopSet::new(),
            &script(CLICK_THEN_GUARDED),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let reads = world.borrow().cursor_reads;
        assert_eq!(world.borrow().releases, vec![5000]);

        let mut w = on_error_world();
        w.cursor_moves_after_reads = vec![(reads, Point::new(3000, 2000))];
        let world = w.shared();
        let e = exec_opts(
            &world,
            &notepad_only(),
            &mut StopSet::new(),
            &script_on_error(CLICK_THEN_GUARDED, ERR_NOTEPAD),
            &lead_opts(5000, false),
        )
        .unwrap_err();
        assert_eq!(
            e.kind,
            ErrorKind::ForegroundGuard,
            "元の失敗は変えない: {e}"
        );
        assert_eq!(e.action_index, Some(1));
        let json = e.to_json();
        let shot = &json["error_shot"];
        assert_eq!(shot["ok"], false, "{json}");
        assert_eq!(shot["code"], "stopped", "{json}");
        assert_eq!(shot["exit_code"], 6, "{json}");
        let w = world.borrow();
        assert_eq!(w.capture_calls, 0, "撮らない");
        assert_eq!(w.shows.len(), 1);
        assert_eq!(w.releases, vec![0], "止められたので枠を残さない");
    }

    /// on_error の撮る矩形に deny の窓が見えていれば撮らずに ok: false (7)。元の error (code、message、hint) は変えない
    #[test]
    fn on_error_shot_refused_keeps_original_error() {
        let make = || {
            let mut w = World::new();
            w.windows_at = vec![(Rect::new(1990, 1990, 50, 50), chrome())];
            w.stack = vec![
                notepad_cover(Rect::new(0, 0, 150, 400)),
                stacked(terminal(), Rect::new(100, 100, 200, 200), false),
            ];
            w.shared()
        };
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"target\"]\n[deny]\nprocesses=[\"zed.exe\"]\n"
        ));
        let (r, _) = exec(
            &make(),
            &p,
            &mut StopSet::new(),
            &script(CLICK_THEN_GUARDED),
        );
        let base = r.unwrap_err();
        let world = make();
        let s = script_on_error(
            CLICK_THEN_GUARDED,
            r#"{"path":"err.png","region":{"x":0,"y":0,"w":400,"h":400}}"#,
        );
        let (r, images) = exec(&world, &p, &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            (&e.message, e.action_index, e.reason, e.hint()),
            (&base.message, base.action_index, base.reason, base.hint())
        );
        assert_eq!(e.to_json()["error"], base.to_json()["error"]);
        let json = e.to_json();
        let shot = &json["error_shot"];
        assert_eq!(shot["ok"], false, "{json}");
        assert_eq!(shot["code"], "foreground_guard", "{json}");
        assert_eq!(shot["exit_code"], 7, "{json}");
        assert!(
            shot["message"].as_str().unwrap().contains("Zed.exe"),
            "{json}"
        );
        assert!(shot.get("hint").is_none(), "{json}");
        // 値があるときだけ rule、fix を写す (機密の窓の拒否は rule だけで fix は無い。D-077、D-079)
        assert_eq!(shot["rule"], "deny.processes", "{json}");
        assert!(shot.get("fix").is_none(), "{json}");
        assert!(images.written.is_empty());
        assert_eq!(world.borrow().capture_calls, 0);
    }

    /// 失敗した操作が on_error と同じ窓の撮影 (隠れの 7) なら撮らない (隠れの待ちを繰り返さない)
    #[test]
    fn on_error_shot_skipped_when_same_screenshot_failed() {
        let make = || {
            let np = top(0x20, "Notepad.exe", "a.txt - メモ帳");
            let mut w = World::new();
            w.default_window = Some(np.info.clone());
            w.top = vec![np];
            // メモ帳の矩形の中に許可外の窓が重なっている (隠れ)
            w.windows_at = vec![(Rect::new(150, 150, 300, 300), chrome())];
            w.shared()
        };
        let actions = r#"{"type":"wait","ms":10},{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}}"#;
        // on_error の無い同じ実行 (隠れの待ちは操作列の撮影の 1 回分)
        let base_world = make();
        let (r, _) = exec(
            &base_world,
            &notepad_only(),
            &mut StopSet::new(),
            &script(actions),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::ForegroundGuard);

        let world = make();
        let s = script_on_error(actions, ERR_NOTEPAD);
        let (r, images) = exec(&world, &notepad_only(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.action_index, Some(1));
        assert!(e.to_json().get("error_shot").is_none(), "{e:?}");
        assert!(images.written.is_empty());
        let (w, b) = (world.borrow(), base_world.borrow());
        assert_eq!(
            (w.find_window_calls, w.now_ms),
            (b.find_window_calls, b.now_ms),
            "隠れの待ちを繰り返さない"
        );
    }

    /// 成功では撮らず、結果の JSON に error_shot のキーが無い
    #[test]
    fn on_error_shot_not_taken_on_success() {
        let world = World::new().shared();
        let s = script_on_error(r#"{"type":"click","x":10,"y":10}"#, ERR_REGION);
        let (r, images) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        let report = r.unwrap();
        assert_eq!(report.error_shot, None);
        let json = serde_json::to_value(&report).unwrap();
        assert!(json.get("error_shot").is_none(), "{json}");
        assert!(images.written.is_empty());
    }

    // ---- 入力の届く先を 1 つのアプリに限る指定 (target。D-226) ----

    /// 操作列に target を足した形。`target` は最上位の target の JSON
    fn script_to(target: &str, actions: &str) -> Script {
        Script::from_json(&format!(
            "{{\"version\":1,\"actions\":[{actions}],\"target\":{target}}}"
        ))
        .unwrap()
    }

    const TO_NOTEPAD: &str = r#"{"process":"notepad.exe"}"#;

    /// 前面も点の下も同じ窓 `at` の世界
    fn everywhere(at: &WindowInfo) -> Rc<RefCell<World>> {
        let mut w = World::new();
        w.foreground = Some(at.clone());
        w.default_window = Some(at.clone());
        w.shared()
    }

    /// 許可済みの別のアプリ (と、名前の読めない窓) に届く入力は、キーもマウスも送らずに 7 (target_mismatch)。
    /// target を外すか、合う target (大文字、`.exe` なし) なら同じ世界で送る。許可の判定が先に断らないよう、
    /// processes の allow と deny が無い方針で撃つ
    #[test]
    fn target_mismatch_sends_nothing_for_keys_and_mouse() {
        let p = policy(ENABLED);
        let unnamed = other("", 0x12, 3);
        for (json, point) in [
            (r#"{"type":"type","text":"a"}"#, None),
            (r#"{"type":"key","keys":"a"}"#, None),
            (r#"{"type":"click","x":10,"y":20}"#, Some((10, 20))),
            (r#"{"type":"double_click","x":10,"y":20}"#, Some((10, 20))),
            (r#"{"type":"move","x":10,"y":20}"#, Some((10, 20))),
            (
                r#"{"type":"scroll","x":10,"y":20,"clicks":-1}"#,
                Some((10, 20)),
            ),
        ] {
            for at in [&chrome(), &unnamed] {
                let world = everywhere(at);
                let (r, _) = exec(
                    &world,
                    &p,
                    &mut StopSet::new(),
                    &script_to(TO_NOTEPAD, json),
                );
                let e = r.unwrap_err();
                assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{json}: {e}");
                assert_eq!(e.reason, Some(reason::TARGET_MISMATCH), "{json}: {e}");
                assert_eq!(e.action_index, Some(0), "{json}");
                assert_eq!(
                    e.hint.as_deref(),
                    Some(hint(Hint::TargetMismatch, Surface::Cli)),
                    "{json}"
                );
                let d = detail(&e);
                assert_eq!(d["window"]["process"], at.process.as_str(), "{json}: {d}");
                assert_eq!(
                    d["target"],
                    serde_json::json!({ "process": "notepad.exe" }),
                    "{json}: {d}"
                );
                assert_eq!(
                    d.get("point").cloned(),
                    point.map(|(x, y)| serde_json::json!({ "x": x, "y": y })),
                    "{json}: {d}"
                );
                assert_no_title(&e);
                assert_eq!(progress(&e)["partial"], false, "{json}");
                assert!(world.borrow().sent.is_empty(), "{json}");
                // target が無ければ今までどおり送る
                let world = everywhere(at);
                let (r, _) = exec(&world, &p, &mut StopSet::new(), &script(json));
                r.unwrap();
                assert!(!world.borrow().sent.is_empty(), "{json}");
            }
            let world = everywhere(&chrome());
            let (r, _) = exec(
                &world,
                &p,
                &mut StopSet::new(),
                &script_to(r#"{"process":"CHROME"}"#, json),
            );
            r.unwrap();
            assert!(!world.borrow().sent.is_empty(), "{json}");
        }
    }

    /// type の途中で前面が許可済みの別のアプリに変われば、残りを送らずに 7 (target_mismatch)、partial は真。
    /// 同じ名前の別プロセスへの移りは target に合うので、今までどおり target_changed (D-100)
    #[test]
    fn target_mismatch_midway_through_type_reports_partial() {
        for (next, want) in [
            (
                other("notepad.exe", 0x3000, 77),
                (reason::TARGET_MISMATCH, Hint::TargetMismatch),
            ),
            (
                other("target.exe", 0x3000, 77),
                (reason::TARGET_CHANGED, Hint::TargetChanged),
            ),
        ] {
            let world = World::new().shared();
            world.borrow_mut().foreground_after_sends.push((0, next));
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script_to(
                    r#"{"process":"target.exe"}"#,
                    r#"{"type":"type","text":"abc","interval_ms":0}"#,
                ),
            );
            let e = r.unwrap_err();
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
            assert_eq!(e.reason, Some(want.0), "{e}");
            let h = e.hint.as_deref().unwrap();
            assert!(h.contains("partial=true"), "{h}");
            assert!(h.ends_with(hint(want.1, Surface::Cli)), "{h}");
            assert_eq!(detail(&e)["window"]["pid"], 77);
            assert_eq!(progress(&e)["partial"], true);
            assert_eq!(world.borrow().sent.len(), 1, "残りは送らない");
        }
    }

    /// hwnd の指定は、その窓、所有されたダイアログ、同じスレッドのメニューを通し、同じアプリの別の主窓、別スレッドの
    /// 題名なしの窓、透ける窓、process の違う窓を断る。キー (前面) でもマウス (点の下) でも同じ
    #[test]
    fn target_hwnd_admits_window_its_dialogs_and_popups_only() {
        let np = |hwnd: usize| {
            let mut w = window("Notepad.exe", "Notepad");
            w.hwnd = hwnd;
            w
        };
        let mut chrome_same_hwnd = chrome();
        chrome_same_hwnd.hwnd = 0x20;
        for (why, at, admitted) in [
            ("その窓", np(0x20), true),
            ("所有されたダイアログ", np(0x21), true),
            ("同じスレッドのメニュー", np(0x22), true),
            ("同じスレッドの別の主窓", np(0x23), false),
            ("別スレッドの題名なしの窓", np(0x24), false),
            ("同じスレッドの透ける窓", np(0x25), false),
            ("process が違う", chrome_same_hwnd, false),
        ] {
            for json in [
                r#"{"type":"key","keys":"a"}"#,
                r#"{"type":"click","x":10,"y":10}"#,
            ] {
                let world = everywhere(&at);
                {
                    let mut w = world.borrow_mut();
                    w.owners = vec![(0x21, 0x20)];
                    // ダイアログは別スレッドにし、所有の根の枝だけで通ることを見る
                    w.threads = vec![
                        (0x20, 7),
                        (0x21, 8),
                        (0x22, 7),
                        (0x23, 7),
                        (0x24, 8),
                        (0x25, 7),
                    ];
                    w.cover_traits = vec![
                        (0x20, traits(true, false)),
                        (0x21, traits(true, false)),
                        (0x22, traits(false, false)),
                        (0x23, traits(true, false)),
                        (0x24, traits(false, false)),
                        (0x25, traits(false, true)),
                    ];
                }
                let (r, _) = exec(
                    &world,
                    &policy(ENABLED),
                    &mut StopSet::new(),
                    &script_to(r#"{"process":"notepad.exe","hwnd":32}"#, json),
                );
                if admitted {
                    r.unwrap_or_else(|e| panic!("{why} {json}: {e}"));
                    assert!(!world.borrow().sent.is_empty(), "{why} {json}");
                } else {
                    let e = r.err().unwrap_or_else(|| panic!("{why} {json}: 送った"));
                    assert_eq!(e.reason, Some(reason::TARGET_MISMATCH), "{why}: {e}");
                    assert!(e.message.contains("hwnd=0x20"), "{}", e.message);
                    assert_eq!(detail(&e)["target"]["hwnd"], 32, "{why}");
                    assert!(world.borrow().sent.is_empty(), "{why} {json}");
                }
            }
        }
    }

    /// focus の直後、点の下に許可済みの前の前面が 200 ms 残る: target があれば待って解き直し、1 回だけ送る。
    /// 無ければ待たずに前の前面へ送る (D-175 の限界。今の動きを固定する)
    #[test]
    fn target_mismatch_after_focus_waits_out_transient() {
        let base = after_focus_ms(focus_cover_world());
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\", \"chrome\"]\n"
        ));
        for (s, targeted) in [
            (script_to(TO_NOTEPAD, FOCUS_CLICK), true),
            (script(FOCUS_CLICK), false),
        ] {
            let mut w = focus_cover_world();
            w.windows_at_until_ms = Some(base + 200);
            let world = w.shared();
            let (r, _) = exec(&world, &p, &mut StopSet::new(), &s);
            assert_eq!(r.unwrap().executed, 2);
            let w = world.borrow();
            assert_eq!(w.sent.len(), 1, "{:?}", w.sent);
            assert!(is_click(&w.sent[0]), "{:?}", w.sent);
            let waited = w.sent_at_ms[0] - base;
            if targeted {
                assert!((200..OCCLUDED_GRACE_MS).contains(&waited), "{waited}");
            } else {
                assert_eq!(waited, 0, "target が無ければ待たない");
            }
        }
    }

    /// 修飾キーつきのクリックは、点の下が target に合っても、前面が別のアプリなら送らずに 7 (point は無い)。
    /// 前面が合って点の下が違うときも 7 (point つき)
    #[test]
    fn modified_click_checks_target_on_foreground_too() {
        let np = other("notepad.exe", 0x20, 9);
        for (foreground, under, has_point) in [(chrome(), np.clone(), false), (np, chrome(), true)]
        {
            let mut w = World::new();
            w.foreground = Some(foreground);
            w.default_window = Some(under);
            let world = w.shared();
            let (r, _) = exec(
                &world,
                &policy(ENABLED),
                &mut StopSet::new(),
                &script_to(
                    TO_NOTEPAD,
                    r#"{"type":"click","x":10,"y":10,"modifiers":["ctrl"]}"#,
                ),
            );
            let e = r.unwrap_err();
            assert_eq!(e.reason, Some(reason::TARGET_MISMATCH), "{e}");
            assert_eq!(e.message.contains("修飾キー"), !has_point, "{e}");
            assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
            assert_eq!(detail(&e).get("point").is_some(), has_point, "{e}");
            assert!(world.borrow().sent.is_empty(), "{:?}", world.borrow().sent);
        }
    }

    /// ドラッグの途中の点が許可済みの別のアプリなら 7 (target_mismatch)。ボタンを離し、次の手は途中の文の target 版 (D-132、D-226)
    #[test]
    fn drag_target_mismatch_midway_releases_button() {
        let world = drag_world(chrome());
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script_to(r#"{"process":"target.exe"}"#, DRAG_4),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(e.reason, Some(reason::TARGET_MISMATCH));
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(hint(Hint::DragTargetMidway, Surface::Cli)),
            "{h}"
        );
        assert_eq!(detail(&e)["point"]["x"], 105);
        assert_eq!(progress(&e)["partial"], true);
        let w = world.borrow();
        assert!(
            !w.sent
                .iter()
                .any(|b| b.contains(&InputEvent::MoveTo { x: 105, y: 10 })),
            "{:?}",
            w.sent
        );
        assert!(
            w.sent.contains(&anchored_left(10, 10, true)),
            "{:?}",
            w.sent
        );
        assert!(is_button(w.sent.last().unwrap(), false), "{:?}", w.sent);
    }

    // --- drag の離す直前のキー (D-239) ---

    /// `DRAG_4` と同じ引きで、離す直前に Esc を送る。束は 移動、押下、補間の移動 4 つ、Esc、離し の 8 つ
    const DRAG_4_ESC: &str = r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40,"keys_before_release":"esc"}"#;
    const VK_ESC: u16 = 0x1B;

    fn esc_event(down: bool) -> InputEvent {
        InputEvent::Key {
            vk: VK_ESC,
            down,
            extended: false,
        }
    }

    /// キーを送らずに断った後の形: 押してあり、キーのイベントは無く、最後にボタンを離している
    fn assert_released_without_keys(w: &World) {
        assert!(sent_button_down(w), "押してある: {:?}", w.sent);
        assert!(
            !crate::plan::has_key_events(&w.all_events()),
            "キーは送らない: {:?}",
            w.sent
        );
        assert!(
            is_button(w.sent.last().unwrap(), false),
            "ボタンは離す: {:?}",
            w.sent
        );
    }

    /// 断りの次の手は、頭書きの後に drag のキー用の文。「何も送っていない」とは言わない
    fn assert_drag_keys_hint(e: &AppError, surface: Surface) {
        assert_eq!(progress(e)["executed"], 0);
        assert_eq!(progress(e)["partial"], true);
        let h = e.hint.as_deref().unwrap();
        assert!(h.ends_with(hint(Hint::DragKeysMidway, surface)), "{h}");
        assert!(!h.contains("何も送っていない"), "{h}");
    }

    #[test]
    fn run_drag_keys_before_release_order_and_result() {
        let world = World::new().shared();
        let (r, _) = exec(
            &world,
            &policy(&format!("{ENABLED}{ALLOW_TARGET}")),
            &mut StopSet::new(),
            &script(DRAG_4_ESC),
        );
        assert_eq!(r.unwrap().executed, 1);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 8, "{:?}", w.sent);
        assert_eq!(w.sent[1], anchored_left(10, 10, true));
        for b in &w.sent[2..6] {
            assert!(matches!(b[..], [InputEvent::MoveTo { .. }]), "{:?}", w.sent);
        }
        assert_eq!(w.sent[6], [esc_event(true), esc_event(false)]);
        assert_eq!(w.sent[7], anchored_left(200, 10, false));
        assert!(w.sent_at_ms[6] - w.sent_at_ms[5] >= 50);
        assert!(w.sent_at_ms[7] - w.sent_at_ms[6] >= 50);
    }

    /// 点の下は許可された窓でも、キーの届く前面が許可の外か target と違えば、キーを送らずにボタンを離して 7
    #[test]
    fn run_drag_keys_refused_by_foreground_releases_button_with_drag_hint() {
        for surface in [Surface::Cli, Surface::Mcp] {
            let foreground_chrome = || {
                let mut w = World::new();
                w.foreground = Some(chrome());
                w.shared()
            };
            for (toml, s, reason) in [
                (ALLOW_TARGET, script(DRAG_4_ESC), None),
                (
                    "",
                    script_to(r#"{"process":"target.exe"}"#, DRAG_4_ESC),
                    Some(reason::TARGET_MISMATCH),
                ),
            ] {
                let world = foreground_chrome();
                let e = exec_on_with(
                    &world,
                    &policy(&format!("{ENABLED}{toml}")),
                    &mut StopSet::new(),
                    &s,
                    &[],
                    surface,
                )
                .unwrap_err();
                assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
                assert_eq!(e.reason, reason);
                assert_eq!(detail(&e)["window"]["process"], "chrome.exe");
                assert!(detail(&e).get("point").is_none(), "{e}");
                assert_drag_keys_hint(&e, surface);
                assert_released_without_keys(&world.borrow());
            }
        }
    }

    /// 前面のフォーカスがパスワード欄なら 4、判定が時間切れなら 8。どちらもキーを送らずにボタンを離す
    #[test]
    fn run_drag_keys_refused_by_password_field_releases_button() {
        for surface in [Surface::Cli, Surface::Mcp] {
            for (read, kind, rule) in [
                (
                    Ok(Some(true)),
                    ErrorKind::PolicyDenied,
                    Some("general.password_input"),
                ),
                (
                    Err(BackendError::TimedOut("時間切れ".into())),
                    ErrorKind::OsError,
                    None,
                ),
            ] {
                let world = pw_world(read);
                let e = exec_on(
                    &world,
                    &mut StopSet::new(),
                    &script(DRAG_4_ESC),
                    &[],
                    surface,
                )
                .unwrap_err();
                assert_eq!(e.kind, kind, "{e}");
                assert_eq!(e.deny.as_ref().map(|d| d.rule), rule);
                assert_drag_keys_hint(&e, surface);
                assert_released_without_keys(&world.borrow());
            }
        }
    }

    /// キーを送った後の待ちで止まれば 6。ボタンは離れ、キーは押したままにならず、次の手は停止の文のまま
    #[test]
    fn run_drag_keys_stop_after_keys_releases_button_and_leaves_no_key() {
        let world = World::new().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopWhenSent(world.clone(), 7)));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(DRAG_4_ESC));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(crate::hint::default_hint(ErrorKind::Stopped, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.sent[6], [esc_event(true), esc_event(false)]);
        let keys = |down| {
            w.all_events()
                .iter()
                .filter(|e| **e == esc_event(down))
                .count()
        };
        assert_eq!((keys(true), keys(false)), (1, 1), "{:?}", w.sent);
        assert!(is_button(w.sent.last().unwrap(), false), "{:?}", w.sent);
    }

    /// パスワード欄の読みの直後の停止の確認で止まれば、キーを送らずに 6。次の手は停止の文のまま
    #[test]
    fn run_drag_keys_stop_during_password_read_keeps_stop_hint() {
        let world = pw_world(Ok(Some(false)));
        let mut stops = StopSet::new();
        stops.push(Box::new(StopWhen(world.clone(), |w| {
            w.focused_password_calls > 0
        })));
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &script(DRAG_4_ESC));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        let h = e.hint.as_deref().unwrap();
        assert!(
            h.ends_with(crate::hint::default_hint(ErrorKind::Stopped, Surface::Cli)),
            "{h}"
        );
        let w = world.borrow();
        assert_eq!(w.focused_password_calls, 1);
        assert_released_without_keys(&w);
    }

    /// 替えるのは、ボタンを押したままのキーボードの束の 7・4・8 だけ
    #[test]
    fn drag_keys_hint_only_touches_keyboard_mid_drag() {
        let mouse = Target::Mouse { points: vec![] };
        for surface in [Surface::Cli, Surface::Mcp] {
            let of = |kind, mid_drag, target: &Target| {
                drag_keys_hint(
                    AppError::new(kind, "x").with_hint("元の文"),
                    mid_drag,
                    target,
                    surface,
                )
                .hint
                .unwrap()
            };
            for kind in [
                ErrorKind::ForegroundGuard,
                ErrorKind::PolicyDenied,
                ErrorKind::OsError,
            ] {
                assert_eq!(
                    of(kind, true, &Target::Keyboard),
                    hint(Hint::DragKeysMidway, surface),
                    "{kind:?}"
                );
                assert_eq!(of(kind, false, &Target::Keyboard), "元の文", "{kind:?}");
                assert_eq!(of(kind, true, &mouse), "元の文", "{kind:?}");
            }
            assert_eq!(of(ErrorKind::Stopped, true, &Target::Keyboard), "元の文");
        }
    }

    // --- 移動を含まないマウスの束の戻しと、戻した分の足し込み (D-240) ---

    const SCROLL_AT: Point = Point::new(300, 300);

    /// `at` での、下へ `n` ノッチの scroll
    fn scroll_down(at: Point, n: u32) -> String {
        format!(
            r#"{{"type":"scroll","x":{},"y":{},"clicks":{n}}}"#,
            at.x, at.y
        )
    }

    /// `at` から x へ `dx` ずれた点
    fn right_of(at: Point, dx: i32) -> Point {
        Point::new(at.x + dx, at.y)
    }

    /// 1 ノッチの束 (戻しの移動つき)。向きは計画から取る
    fn notch_at(at: Point) -> Vec<InputEvent> {
        let plan = plan_of(&scroll_down(at, 1));
        let [Step::Batch { events, .. }] = &plan[..] else {
            panic!("{plan:?}");
        };
        assert!(
            matches!(events[..], [InputEvent::MoveTo { x, y }, InputEvent::Wheel { .. }]
                if (x, y) == (at.x, at.y)),
            "{events:?}"
        );
        events.clone()
    }

    /// 計画の束 (戻しの無い列)
    fn planned_batches(action: &str) -> Vec<Vec<InputEvent>> {
        plan_of(action)
            .into_iter()
            .filter_map(|s| match s {
                Step::Batch { events, .. } => Some(events),
                _ => None,
            })
            .collect()
    }

    /// `events` の頭に `at` への移動を足した列
    fn anchored(at: Point, events: &[InputEvent]) -> Vec<InputEvent> {
        std::iter::once(InputEvent::move_to(at))
            .chain(events.iter().copied())
            .collect()
    }

    fn run_enabled(
        w: World,
        stops: &mut StopSet,
        actions: &str,
    ) -> (Result<RunReport, AppError>, Rc<RefCell<World>>) {
        let world = w.shared();
        let (r, _) = exec(&world, &policy(ENABLED), stops, &script(actions));
        (r, world)
    }

    /// scroll の 2 ノッチ目以降も、判定した点への移動を頭に足した 1 つの束で送る
    #[test]
    fn anchor_scroll_returns_to_point_on_every_notch() {
        let mut w = World::new();
        w.user_moves.push((0, right_of(SCROLL_AT, 10)));
        let (r, world) = run_enabled(w, &mut StopSet::new(), &scroll_down(SCROLL_AT, 3));
        assert_eq!(r.unwrap().executed, 1);
        assert_eq!(world.borrow().sent, vec![notch_at(SCROLL_AT); 3]);
    }

    /// drag の押下は始点へ、離しは終点へ戻してから送る。ほかの束は計画のまま
    #[test]
    fn anchor_drag_press_and_release_return_to_their_points() {
        let mut w = World::new();
        // 始点への移動 (0) の後と、最後の補間の移動 (5) の後に、人が少し動かす
        w.user_moves.push((0, Point::new(20, 10)));
        w.user_moves.push((5, Point::new(210, 10)));
        let (r, world) = run_enabled(w, &mut StopSet::new(), DRAG_4);
        assert_eq!(r.unwrap().executed, 1);
        let mut want = planned_batches(DRAG_4);
        assert_eq!(want.len(), 7, "{want:?}");
        assert!(is_button(&want[1], true) && is_button(&want[6], false));
        want[1] = anchored(Point::new(10, 10), &want[1]);
        want[6] = anchored(Point::new(200, 10), &want[6]);
        assert_eq!(world.borrow().sent, want);
    }

    /// 保つ click の離しも押した点へ戻してから送る。修飾つきでも、後ろは計画の列のまま
    #[test]
    fn anchor_hold_click_release_returns_to_point() {
        for modifiers in ["", r#","modifiers":["ctrl","shift"]"#] {
            let action = hold_click("left", modifiers);
            let mut w = World::new();
            w.user_moves.push((0, Point::new(25, 10)));
            let (r, world) = run_enabled(w, &mut StopSet::new(), &action);
            assert_eq!(r.unwrap().executed, 1, "{action}");
            let mut want = planned_batches(&action);
            assert_eq!(want.len(), 2, "{want:?}");
            want[1] = anchored(Point::new(10, 10), &want[1]);
            assert_eq!(world.borrow().sent, want, "{action}");
        }
    }

    /// 座標を省いた scroll は「今のカーソルの位置」への指定なので、戻さない
    #[test]
    fn anchor_not_added_to_scroll_without_point() {
        let mut w = World::new();
        w.user_moves.push((0, Point::new(110, 100)));
        let action = r#"{"type":"scroll","clicks":3}"#;
        let (r, world) = run_enabled(w, &mut StopSet::new(), action);
        assert_eq!(r.unwrap().executed, 1);
        let w = world.borrow();
        assert_eq!(w.sent, planned_batches(action));
        assert_eq!(w.sent.len(), 3);
        assert!(
            !w.all_events()
                .iter()
                .any(|e| matches!(e, InputEvent::MoveTo { .. })),
            "{:?}",
            w.sent
        );
        assert_eq!(w.cursor, Point::new(110, 100));
    }

    /// 戻すたびに人の動きが 0 に戻らない: 束ごとに 20 px なら、3 束の後に合計 60 px で 6
    #[test]
    fn anchor_nudges_add_up_to_user_mouse_stop() {
        let mut w = World::new();
        for n in 0..10 {
            w.user_moves.push((n, right_of(SCROLL_AT, 20)));
        }
        let (r, world) = run_enabled(w, &mut StopSet::new(), &scroll_down(SCROLL_AT, 10));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None);
        assert!(e.stopped_by_user());
        assert_eq!(world.borrow().sent.len(), 3, "{:?}", world.borrow().sent);
        let d = detail(&e);
        assert_eq!(d["distance_px"], 60, "{d}");
        assert_eq!(d["cursor"], serde_json::json!({"x": 320, "y": 300}));
        assert_eq!(d["expected"], serde_json::json!({"x": 300, "y": 300}));
        assert!(e.message.contains("戻した分を含む"), "{}", e.message);
    }

    /// 足し込みは向きつき: 行って戻る小さな揺れでは止まらない
    #[test]
    fn anchor_nudges_in_opposite_directions_cancel() {
        let mut w = World::new();
        for n in 0..10usize {
            let dx = if n % 2 == 0 { 20 } else { -20 };
            w.user_moves.push((n, right_of(SCROLL_AT, dx)));
        }
        let (r, world) = run_enabled(w, &mut StopSet::new(), &scroll_down(SCROLL_AT, 10));
        assert_eq!(r.unwrap().executed, 1);
        assert_eq!(world.borrow().sent.len(), 10);
    }

    /// 計画にある移動を送ったら、足し込みは 0 から数え直す
    #[test]
    fn anchor_nudge_is_cleared_by_planned_move() {
        let mut w = World::new();
        // 束 0〜2 が scroll (足し込みは 40)、束 3 が move
        w.user_moves.push((0, right_of(SCROLL_AT, 20)));
        w.user_moves.push((1, right_of(SCROLL_AT, 20)));
        w.user_moves.push((3, Point::new(640, 300)));
        let (r, world) = run_enabled(
            w,
            &mut StopSet::new(),
            &format!(
                r#"{},{{"type":"move","x":600,"y":300}},{{"type":"wait","ms":100}}"#,
                scroll_down(SCROLL_AT, 3)
            ),
        );
        assert_eq!(r.unwrap_or_else(|e| panic!("{e}")).executed, 3);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 4);
        assert_eq!(w.cursor, Point::new(640, 300), "move の後に人が動かした");
    }

    /// ループの頭の確認の後、送る直前の読みで閾値を超えていれば、戻して打ち消さずに 6
    #[test]
    fn anchor_checks_user_mouse_again_right_before_sending() {
        let mut w = World::new();
        // 読み: 0 開始、1 束 0 の前、2 待ちの前、3 待ちの後、4 束 1 の前 (ループの頭)、5 束 1 を送る直前
        w.cursor_moves_after_reads = vec![(5, Point::new(1500, 900))];
        let (r, world) = run_enabled(w, &mut StopSet::new(), &scroll_down(SCROLL_AT, 2));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.reason, None);
        assert_eq!(e.action_index, Some(0));
        assert!(!e.message.contains("戻した分"), "{}", e.message);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 1, "{:?}", w.sent);
        assert_eq!(w.cursor_reads, 6);
    }

    /// 足し込みは、scroll の後の待ちの間の見張りにも効く
    #[test]
    fn anchor_nudge_counts_during_following_wait() {
        let mut w = World::new();
        w.user_moves.push((0, right_of(SCROLL_AT, 30)));
        let world = w.shared();
        let mut stops = StopSet::new();
        // 確認: 1 束 0、2 と 3 ノッチの間の待ち、4 束 1、5 wait の頭、6 wait の 50 ms 後
        stops.push(Box::new(UserMovesAtPoll {
            world: world.clone(),
            at: 6,
            to: right_of(SCROLL_AT, 30),
            polls: 0,
        }));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(&format!(
                r#"{},{{"type":"wait","ms":200}}"#,
                scroll_down(SCROLL_AT, 2)
            )),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        assert_eq!(e.action_index, Some(1), "{e}");
        assert_eq!(detail(&e)["distance_px"], 60);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2);
        assert_eq!(w.now_ms - w.sent_at_ms[1], 50, "wait の間に止まった");
    }

    /// 自分の移動の線分の途中を読んだだけなら、人の動きに数えない (遠い点でも、閾値の内の短い移動でも)
    #[test]
    fn anchor_midway_of_own_move_is_not_a_nudge() {
        // モックの始めのカーソルは (100, 100)
        let mut w = World::new();
        w.user_moves.push((0, Point::new(500, 100)));
        let (r, world) = run_enabled(
            w,
            &mut StopSet::new(),
            &scroll_down(Point::new(1000, 100), 3),
        );
        assert_eq!(r.unwrap_or_else(|e| panic!("{e}")).executed, 1);
        assert_eq!(
            world.borrow().sent,
            vec![notch_at(Point::new(1000, 100)); 3]
        );

        // 45 px の移動の始点をまだ読み、続けて人が同じ向きに 6 px 動かす (終点から測れば合計 51 px)
        let near = Point::new(145, 100);
        let mut w = World::new();
        w.user_moves.push((0, Point::new(100, 100)));
        w.user_moves.push((1, right_of(near, -6)));
        let (r, world) = run_enabled(w, &mut StopSet::new(), &scroll_down(near, 3));
        assert_eq!(r.unwrap_or_else(|e| panic!("{e}")).executed, 1);
        assert_eq!(world.borrow().sent, vec![notch_at(near); 3]);
    }

    /// 前面の待ちで見張りの基準を外したら、足し込みも 0 に戻る
    #[test]
    fn anchor_nudge_is_cleared_by_foreground_wait() {
        let mut w = wait_world();
        w.foreground = Some(notepad_front());
        w.user_moves.push((0, right_of(SCROLL_AT, 40)));
        let world = w.shared();
        let mut stops = StopSet::new();
        // 確認: 1〜4 scroll、5 wait_for の頭、6 wait の頭 (見張りの始め直し)、7〜10 wait の途中
        stops.push(Box::new(UserMovesAtPoll {
            world: world.clone(),
            at: 8,
            to: right_of(SCROLL_AT, 20),
            polls: 0,
        }));
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut stops,
            &script(&format!(
                r#"{},{},{{"type":"wait","ms":200}}"#,
                scroll_down(SCROLL_AT, 2),
                fg_wait(1000)
            )),
        );
        assert_eq!(r.unwrap_or_else(|e| panic!("{e}")).executed, 3);
        let w = world.borrow();
        assert_eq!(w.sent.len(), 2);
        assert_eq!(w.cursor, right_of(SCROLL_AT, 20), "wait の間に人が動かした");
    }

    /// 戻しつきの離しの束が OS の失敗になっても、後始末は点へ戻してから離す。
    /// 失敗の記録は戻しを含む列で行うので、見張りの線分は戻した点に縮み、後始末の後に人が始めの点 (押す前の移動の
    /// 始点) へ動かせば、失敗の撮影は 6 で断る
    #[test]
    fn anchor_failed_release_still_returns_to_point_and_releases() {
        let p = Point::new(10, 10);
        let up = InputEvent::Button {
            button: Button::Left,
            down: false,
        };
        let mut w = on_error_world();
        let start = w.cursor;
        assert!(start.distance_to_segment(p, p) > 50.0, "{start:?}");
        // 送れた束: 0 押下、1 後始末の戻し、2 後始末の離し
        w.user_moves.push((0, right_of(p, 30)));
        w.user_moves.push((2, start));
        let world = w.shared();
        let policy = policy(ENABLED);
        let mut sink = FailOnce {
            world: world.clone(),
            fail_at: 2,
            calls: 0,
        };
        let r = Executor {
            policy: &policy,
            sink: &mut sink,
            desktop: &MockDesktop(world.clone()),
            clock: &mut MockClock(world.clone()),
            stops: &mut StopSet::new(),
            images: &mut MemoryImages::default(),
            indicator: &mut MockIndicator(world.clone()),
            input_lock: &mut MockInputLock(world.clone()),
            carry: None,
        }
        .execute(&script_on_error(&hold_click("left", ""), ERR_NOTEPAD));
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        assert_eq!(progress(&e)["partial"], true);
        assert_eq!(
            world.borrow().sent[1..],
            [vec![InputEvent::move_to(p)], vec![up]]
        );

        let json = e.to_json();
        assert_eq!(json["error_shot"]["ok"], false, "{json}");
        assert_eq!(json["error_shot"]["exit_code"], 6, "{json}");
    }

    /// 戻す点を持つのは、移動を含まず、点のあるマウスの束だけ
    #[test]
    fn anchor_point_only_for_mouse_batches_without_move() {
        let p = Point::new(10, 20);
        let up = InputEvent::Button {
            button: Button::Left,
            down: false,
        };
        let at = Target::Mouse { points: vec![p] };
        assert_eq!(anchor_point(&at, &[up]), Some(p));
        assert_eq!(anchor_point(&at, &[InputEvent::move_to(p), up]), None);
        assert_eq!(anchor_point(&Target::Mouse { points: vec![] }, &[up]), None);
        assert_eq!(anchor_point(&Target::Keyboard, &[esc_event(true)]), None);
    }

    // ---- 操作列のあいだ、窓が応答しなかった時間を測る (watch_responding。D-245) ----

    const WATCH_NOTEPAD: &str = r#"{"process":"notepad.exe","threshold_ms":80}"#;

    /// 操作列に watch_responding を足した形。`extra` は最上位に足す残りの欄 (頭のコンマつき)
    fn script_watch(watch: &str, actions: &str, extra: &str) -> Script {
        Script::from_json(&format!(
            "{{\"version\":1,\"actions\":[{actions}],\"watch_responding\":{watch}{extra}}}"
        ))
        .unwrap()
    }

    fn watch_outcome() -> WatchOutcome {
        WatchOutcome {
            watched_ms: 3020,
            probes: 171,
            longest_ms: 412,
            unresponsive: vec![crate::response_watch::Gap {
                at_ms: 18,
                duration_ms: 412,
                recovered: true,
            }],
            omitted: 0,
            lost_at_ms: None,
        }
    }

    /// `on_error_world` (メモ帳 0x20 がある) に、見張りの結果を決めたもの
    fn watch_world() -> World {
        let mut w = on_error_world();
        w.watch_outcome = watch_outcome();
        w
    }

    /// 合う窓の hwnd・pid・しきい値で 1 回だけ始まり、最初の入力より前に始まって最後の入力より後に終わり、結果に入る
    #[test]
    fn watch_reports_outcome_with_target_window() {
        for (watch, hwnd, pid, process) in [
            (WATCH_NOTEPAD, 0x21, 77, "NOTEPAD.EXE"),
            (
                r#"{"process":"notepad","hwnd":32,"threshold_ms":80}"#,
                0x20,
                4242,
                "Notepad.exe",
            ),
        ] {
            let mut w = watch_world();
            // 同じ名前の手前の窓。hwnd の指定が無ければこちら、あれば 0x20 を見張る
            let mut near = top(0x21, "NOTEPAD.EXE", "b.txt");
            near.info.pid = 77;
            w.top.insert(0, near);
            let world = w.shared();
            let s = script_watch(
                watch,
                r#"{"type":"click","x":10,"y":10},{"type":"click","x":20,"y":20}"#,
                "",
            );
            let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
            let json = serde_json::to_value(r.unwrap()).unwrap();
            assert_eq!(
                json["watch_responding"],
                serde_json::json!({
                    "hwnd": hwnd,
                    "process": process,
                    "threshold_ms": 80,
                    "watched_ms": 3020,
                    "probes": 171,
                    "longest_ms": 412,
                    "unresponsive": [{ "at_ms": 18, "duration_ms": 412, "recovered": true }],
                }),
                "{watch}"
            );
            let w = world.borrow();
            assert_eq!(w.watch_started, vec![(hwnd, pid, 80)], "{watch}");
            assert_eq!((w.watch_finished, w.watch_dropped), (1, 0));
            let sent = w.sent.len();
            assert_eq!(sent, 2, "{:?}", w.sent);
            assert_eq!(
                w.watch_events,
                vec![
                    WatchEvent::Start {
                        sent: 0,
                        indicator_calls: 1
                    },
                    WatchEvent::Finish {
                        sent,
                        indicator_calls: 1,
                        captures: 0
                    },
                ]
            );
        }
    }

    #[test]
    fn watch_absent_starts_nothing() {
        let world = watch_world().shared();
        let (r, _) = exec(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &script(CLICK),
        );
        let json = serde_json::to_value(r.unwrap()).unwrap();
        assert!(json.get("watch_responding").is_none(), "{json}");
        let w = world.borrow();
        assert!(w.watch_started.is_empty() && w.watch_events.is_empty());
        assert_eq!(w.find_window_calls, 0, "窓も探さない");
    }

    /// 操作に入る前の断り: 進み具合が無く、入力も枠も見張りも 0
    fn assert_watch_refused(world: &Rc<RefCell<World>>, e: &AppError, why: &str) {
        let json = e.to_json();
        assert!(json.get("executed").is_none(), "{why}: {json}");
        assert!(json.get("watch_responding").is_none(), "{why}: {json}");
        assert_eq!(e.action_index, None, "{why}");
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{why}: {:?}", w.sent);
        assert!(w.shows.is_empty(), "{why}: 枠を出さない");
        assert!(w.watch_started.is_empty(), "{why}: 見張らない");
    }

    /// 見張る窓が無ければ、測れないまま操作せずに 12
    #[test]
    fn watch_window_not_found_is_12_without_sending() {
        for watch in [
            r#"{"process":"absent.exe"}"#,
            r#"{"process":"notepad.exe","hwnd":153}"#,
        ] {
            for surface in [Surface::Cli, Surface::Mcp] {
                let world = watch_world().shared();
                let r = exec_opts(
                    &world,
                    &policy(ENABLED),
                    &mut StopSet::new(),
                    &script_watch(watch, CLICK, ""),
                    &opts(None, &[], surface),
                );
                let e = r.unwrap_err();
                assert_eq!(e.kind, ErrorKind::WindowNotFound, "{watch}: {e}");
                assert_eq!(e.hint.as_deref(), Some(hint(Hint::WatchNotFound, surface)));
                assert!(e.message.ends_with(NAMED_WINDOW_SCOPE_NOTE), "{e}");
                assert_watch_refused(&world, &e, watch);
            }
        }
    }

    /// 起動した側、自分の端末、許可の外 (クラス) の窓は無いのと同じ 12、管理者権限と権限の読めない窓とゴーストは 7
    #[test]
    fn watch_refuses_host_and_elevated_windows() {
        let run =
            |world: &Rc<RefCell<World>>, p: &Policy, me: Option<&WindowInfo>, hosts: &[u32]| {
                let s = script_watch(WATCH_NOTEPAD, CLICK, "");
                exec_with(world, p, &mut StopSet::new(), &s, me, hosts)
                    .0
                    .unwrap_err()
            };
        let me = watch_world().top[0].info.clone();
        let no_class = policy(&format!("{ENABLED}[deny]\nclasses=[\"TargetClass\"]\n"));
        let open = policy(ENABLED);
        for (why, p, me, hosts) in [
            ("起動した側", &open, None, &[me.pid][..]),
            ("自分の端末", &open, Some(&me), &[][..]),
            ("許可の外", &no_class, None, &[][..]),
        ] {
            let world = watch_world().shared();
            let e = run(&world, p, me, hosts);
            assert_eq!(e.kind, ErrorKind::WindowNotFound, "{why}: {e}");
            assert_watch_refused(&world, &e, why);
        }
        for elevated in [Some(true), None] {
            let world = watch_world().shared();
            world.borrow_mut().top[0].info.elevated = elevated;
            let e = run(&world, &open, None, &[]);
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{elevated:?}: {e}");
            assert_eq!(e.hint.as_deref(), Some(ELEVATED_HINT));
            assert!(e.message.starts_with("応答を見張る対象"), "{e}");
            assert_eq!(detail(&e)["window"]["process"], "Notepad.exe");
            assert_no_title(&e);
            assert_watch_refused(&world, &e, "管理者権限");
        }
        let world = watch_world().shared();
        world.borrow_mut().top[0].info.class = "Ghost".into();
        let e = run(&world, &open, None, &[]);
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        assert_eq!(
            e.hint.as_deref(),
            Some(hint(Hint::WatchDenied, Surface::Cli))
        );
        assert_watch_refused(&world, &e, "ゴースト");
    }

    /// 途中の失敗 (7) と停止 (6) でも、進み具合と並べて結果が出て、見張りは 1 回だけ終わる
    #[test]
    fn watch_outcome_is_kept_on_failure_and_stop() {
        let check = |world: &Rc<RefCell<World>>, e: &AppError| {
            let json = e.to_json();
            assert!(json.get("executed").is_some(), "{json}");
            assert_eq!(json["watch_responding"]["hwnd"], 0x20, "{json}");
            assert_eq!(json["watch_responding"]["longest_ms"], 412, "{json}");
            let w = world.borrow();
            assert_eq!((w.watch_finished, w.watch_dropped), (1, 0), "{json}");
        };
        let world = watch_world().shared();
        let s = script_watch(WATCH_NOTEPAD, CLICK_THEN_GUARDED, "");
        let (r, _) = exec(&world, &notepad_only(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        check(&world, &e);

        let world = watch_world().shared();
        let mut stops = StopSet::new();
        stops.push(Box::new(StopAfterPolls(1)));
        let s = script_watch(
            WATCH_NOTEPAD,
            r#"{"type":"click","x":10,"y":10},{"type":"wait","ms":5000}"#,
            "",
        );
        let (r, _) = exec(&world, &policy(ENABLED), &mut stops, &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped, "{e}");
        check(&world, &e);
    }

    /// 見張りを始められなければ、操作に入る前の失敗 (8)。枠は残さずに解き、on_error があっても撮らない
    #[test]
    fn watch_start_failure_sends_nothing_and_releases_frame() {
        let mut w = watch_world();
        w.watch_err = Some(BackendError::Os("スレッド".into()));
        let world = w.shared();
        let s = script_watch(
            WATCH_NOTEPAD,
            CLICK,
            &format!(",\"on_error\":{{\"screenshot\":{ERR_REGION}}}"),
        );
        let r = exec_opts(
            &world,
            &policy(ENABLED),
            &mut StopSet::new(),
            &s,
            &lead_opts(5000, false),
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::OsError, "{e}");
        let json = e.to_json();
        for key in ["executed", "error_shot", "watch_responding"] {
            assert!(json.get(key).is_none(), "{key}: {json}");
        }
        let w = world.borrow();
        assert!(w.sent.is_empty(), "{:?}", w.sent);
        assert_eq!(w.capture_calls, 0);
        assert_eq!((w.shows.len(), w.releases.clone()), (1, vec![0]));
    }

    /// 見張りを終わらせるのに掛かった時間は `elapsed_ms` に入らない
    #[test]
    fn watch_finish_time_is_not_in_elapsed_ms() {
        let elapsed = |finish_ms: u64| {
            let mut w = watch_world();
            w.watch_finish_ms = finish_ms;
            let world = w.shared();
            let s = script_watch(WATCH_NOTEPAD, r#"{"type":"wait","ms":300}"#, "");
            let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
            (r.unwrap().elapsed_ms, world.borrow().now_ms)
        };
        let (plain, plain_end) = elapsed(0);
        let (slow, slow_end) = elapsed(100);
        assert_eq!(plain, slow);
        assert_eq!(slow_end, plain_end + 100, "モックの時計は進んでいる");
    }

    /// ボタンを押したまま止まった操作列でも、離す束 → 見張りの終わり → 枠を解く、の順
    #[test]
    fn watch_finishes_after_release_and_before_frame_release() {
        let mut w = watch_world();
        w.user_moves.push((1, Point::new(2000, 1500)));
        let world = w.shared();
        let s = script_watch(
            WATCH_NOTEPAD,
            r#"{"type":"drag","from":{"x":10,"y":10},"to":{"x":200,"y":10},"steps":4,"duration_ms":40}"#,
            "",
        );
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert_eq!(r.unwrap_err().kind, ErrorKind::Stopped);
        let w = world.borrow();
        assert!(
            matches!(
                w.sent.last().unwrap()[..],
                [InputEvent::Button { down: false, .. }]
            ),
            "{:?}",
            w.sent
        );
        assert_eq!(w.indicator_calls, vec!["show", "release"]);
        assert_eq!(
            w.watch_events.last(),
            Some(&WatchEvent::Finish {
                sent: w.sent.len(),
                indicator_calls: 1,
                captures: 0,
            }),
            "{:?}",
            w.watch_events
        );
    }

    /// on_error の 1 枚があれば、撮ってから見張りを終える。結果には error_shot と並んで出る
    #[test]
    fn watch_finishes_after_on_error_shot() {
        let world = watch_world().shared();
        let s = script_watch(
            WATCH_NOTEPAD,
            CLICK_THEN_GUARDED,
            &format!(",\"on_error\":{{\"screenshot\":{ERR_NOTEPAD}}}"),
        );
        let (r, _) = exec(&world, &notepad_only(), &mut StopSet::new(), &s);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
        let json = e.to_json();
        assert_eq!(json["error_shot"]["ok"], true, "{json}");
        assert_eq!(json["watch_responding"]["longest_ms"], 412, "{json}");
        let w = world.borrow();
        assert_eq!(w.capture_calls, 1);
        assert_eq!(
            w.watch_events.last(),
            Some(&WatchEvent::Finish {
                sent: w.sent.len(),
                indicator_calls: 1,
                captures: 1,
            }),
            "{:?}",
            w.watch_events
        );
    }

    /// 見張りは入力ではない: 待ちだけの操作列に付けても、錠も枠も取らず、枠が見えなければ人のマウスで止まらない (D-233)
    #[test]
    fn watch_does_not_take_input_lock_or_frame() {
        let mut w = watch_world();
        w.indicator_shown_for = None;
        w.cursor_moves_after_reads = vec![(2, Point::new(2000, 1500))];
        let world = w.shared();
        let s = script_watch(WATCH_NOTEPAD, r#"{"type":"wait","ms":500}"#, "");
        let (r, _) = exec(&world, &policy(ENABLED), &mut StopSet::new(), &s);
        assert!(r.unwrap().watch_responding.is_some());
        let w = world.borrow();
        assert_eq!(w.lock_try_calls, 0);
        assert!(w.lock_events.is_empty() && w.indicator_calls.is_empty());
        assert_eq!(w.watch_finished, 1);
    }
}
