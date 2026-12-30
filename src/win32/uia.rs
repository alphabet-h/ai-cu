//! UI Automation (COM) の境界 (D-054)。要素の名前、種類、矩形、文字列を読むだけで、入力は送らない。
//! find の経路ではフォーカスと状態 (Toggle / SelectionItem / ExpandCollapse) とパスワードの要素か (IsPassword) も読む
//! (D-089、D-090)。文字列を読む問い合わせでは IsPassword を先に読み、真の要素の文字列は読まずに飛ばす (D-090)。
//! 入力の判定のために、システム全体のキーボードフォーカスの要素の IsPassword も読む (`focused_element`。D-090)。
//! 頼まれたときは、同じ 1 回の読みで取った要素の種類・名前・automation_id も読む (D-246)。要素が前面の窓そのものかを
//! 実行器が見分けられるよう、窓のハンドルも同じ要求で読む (D-253)。
//! 右クリックとドロップの判定のために、点の下の要素の IsPassword も読む (`point_is_password`。D-149)。
//! find と wait_for の要素の条件の読みでは、結果に入れる要素から問い合わせの窓まで祖先の矩形を上り、center が
//! 祖先か仮想画面の外なら `clipped` を立てる (`read_clipped`。判定は `elements::clip_verdict`。D-176)。
//! 呼び出しごとに専用のスレッドを立てて MTA で COM を初期化する (UIA のクライアントは窓を持たない MTA の
//! スレッドから呼ぶ。Microsoft Learn「Understanding Threading Issues」)。主スレッドでは COM を初期化しない。

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_TIMEOUT, HWND, POINT, RECT, S_OK};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationTextPattern, IUIAutomationTogglePattern, IUIAutomationTreeWalker,
    IUIAutomationValuePattern, TreeScope_Descendants, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_E_TIMEOUT,
    UIA_ExpandCollapsePatternId, UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId,
    UIA_SelectionItemPatternId, UIA_TextPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::core::{BSTR, HRESULT};

use crate::elements::{
    CLIP_ANCESTORS_MAX, ElementQuery, Elements, FocusedElement, FocusedRead, ReadError, TreeSource,
    UiElement, UiTree, WalkStep, clip_verdict, control_type_name, expand_collapse_state_name,
    same_hwnd, skip_or_abort, toggle_state_name, walk_tree,
};
use crate::geometry::{Point, Rect};

/// UIA の層の誤り (D-104)。時間切れ (上限つきの待ちの時間切れ、返らないスレッドの上限、UIA 自身の時間切れ (どの HRESULT かは `is_uia_timeout`。フォーカスの判定と、要素と木の読み (D-110))) を他の失敗と分け、
/// 装置の層で `BackendError::TimedOut` に写す
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiaError {
    /// 読み取りの失敗 (今までの `String` の誤り)
    Failed(String),
    /// 上限の時間で返らなかったか、返らないスレッドが上限の本数だけ残っているか、UIA 自身が時間切れを返した (どの HRESULT かは `is_uia_timeout`。フォーカスの判定と、要素と木の読み。要素と木の読みは最初の時間切れで残りを読まずに返る (D-110))
    TimedOut(String),
}

/// 要素と木の読みの失敗を UIA の層の誤りに写す (D-110)。種類はそのまま (`Failed` は `Failed`、`TimedOut` は `TimedOut`)
impl From<ReadError> for UiaError {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Failed(m) => UiaError::Failed(m),
            ReadError::TimedOut(m) => UiaError::TimedOut(m),
        }
    }
}

/// 要素と木の読み取り (`elements`、`tree`) を待つ上限。UIA の既定の処理の時間切れ (20 秒) で 1 回は正規に返れ、
/// Codex の道具の既定の時間切れ (60 秒) より短い (D-104)
const UIA_READ_LIMIT: Duration = Duration::from_secs(30);

/// 終わっていない UIA のスレッドの本数の上限。これだけ残っていれば新しく立てない (固まったスレッドを積もらせない。D-104)
const MAX_INFLIGHT_UIA_THREADS: usize = 4;

/// 要素と木の読み取り (`elements`、`tree`) の終わっていないスレッドの数 (フォーカスの判定とは別に数える。D-104)
static UIA_READ_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

/// 入口ごとの待ち方の組 (スレッドの名前、上限、数える場所)。COM に依らないので配線をテストで撃てる (D-104)
struct Bounds {
    name: &'static str,
    limit: Duration,
    inflight: &'static AtomicUsize,
}

/// 要素と木の読み取りの組 (`UIA_READ_LIMIT`、`UIA_READ_INFLIGHT`)
fn read_bounds(name: &'static str) -> Bounds {
    Bounds {
        name,
        limit: UIA_READ_LIMIT,
        inflight: &UIA_READ_INFLIGHT,
    }
}

/// 終わっていないスレッドの数を、スレッドの中の Drop で 1 減らす (panic の巻き戻しでも減る。D-104)
struct InflightGuard(&'static AtomicUsize);

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 秒を末尾の 0 を出さずに書く (`0.1`、`4`、`30`)
fn secs_text(d: Duration) -> String {
    let ms = d.as_millis();
    if ms.is_multiple_of(1000) {
        return (ms / 1000).to_string();
    }
    let s = format!("{}.{:03}", ms / 1000, ms % 1000);
    s.trim_end_matches('0').to_string()
}

/// `f` を名前 `name` の専用のスレッドで走らせ、`limit` まで待つ (D-104)。時間切れならスレッドを切り離して
/// `TimedOut` を返す (切り離したスレッドは自分で COM の後始末をして終わる)。`inflight` の数が `max_inflight` 以上
/// なら、立てずにすぐ `TimedOut` を返す。呼び出しは直列が前提で、比べてから足す間の競合は数が一時的に 1 超える程度
fn run_bounded<T: Send + 'static>(
    name: &str,
    limit: Duration,
    inflight: &'static AtomicUsize,
    max_inflight: usize,
    f: impl FnOnce() -> Result<T, UiaError> + Send + 'static,
) -> Result<T, UiaError> {
    run_bounded_with_early(name, limit, inflight, max_inflight, move |_early| f())
}

/// `run_bounded_with_early` のスレッドが送るもの
enum BoundedMsg<T> {
    /// 途中の値 (まだ閉包は続く)
    Early(T),
    /// 閉包の戻り
    Done(Result<T, UiaError>),
}

/// `run_bounded` の本体で、閉包が途中の値を `early` で先に渡せる形 (D-246)。待ちの上限は途中の値の前後を通して 1 つ。
/// 閉包が返ればその値 (Err も) を返し、上限に達するか閉包が panic したときは、途中の値 (最後に渡されたもの) を
/// 受け取っていれば `Ok` で返す。受け取っていなければ `TimedOut` と `Failed`
fn run_bounded_with_early<T: Send + 'static>(
    name: &str,
    limit: Duration,
    inflight: &'static AtomicUsize,
    max_inflight: usize,
    f: impl FnOnce(&dyn Fn(T)) -> Result<T, UiaError> + Send + 'static,
) -> Result<T, UiaError> {
    // 比べて足すのを 1 つの操作にする (呼び出しは今は直列だが、並列になっても上限を超えて立てない)
    if let Err(n) = inflight.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
        (n < max_inflight).then_some(n + 1)
    }) {
        return Err(UiaError::TimedOut(format!(
            "前の UIA の読み取りのスレッドが {n} 本まだ返らないので、新しく読まない (上限 {max_inflight})。\
             応答しないアプリのスレッドはプロセスが終わるまで残りうるので、ai-cu (MCP サーバー) を起動し直す"
        )));
    }
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            // 最初に作り、閉包の panic の巻き戻しでも数を戻す
            let _guard = InflightGuard(inflight);
            // 時間切れの後は受け手がもう無いので、送れなくても捨てる
            let r = f(&|v| {
                let _ = tx.send(BoundedMsg::Early(v));
            });
            let _ = tx.send(BoundedMsg::Done(r));
        });
    let handle = match spawned {
        Ok(h) => h,
        Err(e) => {
            inflight.fetch_sub(1, Ordering::SeqCst);
            return Err(UiaError::Failed(format!("UIA のスレッドを作れない: {e}")));
        }
    };
    let start = Instant::now();
    let mut early = None;
    loop {
        match rx.recv_timeout(limit.saturating_sub(start.elapsed())) {
            Ok(BoundedMsg::Early(v)) => early = Some(v),
            Ok(BoundedMsg::Done(r)) => {
                // 送った後は終わりかけなので待つ。panic はもう起きない (結果は送り済み)
                let _ = handle.join();
                return r;
            }
            Err(RecvTimeoutError::Timeout) => {
                drop(handle);
                return early.ok_or_else(|| {
                    UiaError::TimedOut(format!(
                        "UIA の読み取りが {} 秒で時間切れ (応答しないアプリの恐れ)。スレッドは切り離した。\
                         同じアプリをすぐ読み直すと固まったスレッドが増える",
                        secs_text(limit)
                    ))
                });
            }
            Err(RecvTimeoutError::Disconnected) => {
                // 戻りを送らずに送り手が drop された = 閉包が panic した
                let _ = handle.join();
                return early
                    .ok_or_else(|| UiaError::Failed("UIA のスレッドが異常終了した".into()));
            }
        }
    }
}

/// hwnd が 0 のときの文。`elements`、`tree` と `root_element` の 3 か所の守りで共有し、文がずれないようにする (D-109)
const HWND_ZERO: &str = "hwnd が 0 (無効なウィンドウ)";

/// `hwnd` のウィンドウ自身とその子孫 (コントロールビュー) の要素を、`query` で絞って返す (木の順)。
/// 取得の後に消えた要素は飛ばして `skipped` に数える。待ちは `UIA_READ_LIMIT` まで (D-104)。
/// 窓が固まると、読みの中で最初に UIA が時間切れを返した所で残りを読まずに `TimedOut` を返す (根を読んだ後なら
/// 文の頭は `CHILD_READ_CONTEXT`。時間切れの子を `skipped` に数えたり、属性を既定値にしたりはしない)。待ちは UIA の
/// 1 回分で、そのうちに明ければ読める (縮めた待ちでは、根を読んだ後に固まっても約 1 秒で `TimedOut` になり、
/// 既定の待ちでは 6 秒の固まりを待って読めた。測った事実は docs/design-notes.md の Windows の入力の節、D-109、D-110)
pub fn elements(hwnd: usize, query: &ElementQuery) -> Result<Elements, UiaError> {
    if hwnd == 0 {
        return Err(UiaError::Failed(HWND_ZERO.into()));
    }
    let q = query.clone();
    let b = read_bounds("ai-cu-uia");
    run_bounded(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move || on_mta_thread(hwnd, &q).map_err(UiaError::from),
    )
}

/// `CoInitializeEx` と `CoUninitialize` の対を構造で保証する (panic で巻き戻るときも Drop で呼ぶ)。
/// COM のオブジェクトより先に作る。ローカルは宣言の逆順に drop されるので、オブジェクトの Release が先になる。
/// `CoUninitialize` は初期化したスレッドで呼ぶ必要があるので、`!Send` にして別のスレッドへ動かせないようにする
struct ComApartment {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl ComApartment {
    fn init_mta() -> Result<ComApartment, String> {
        // SAFETY: 呼び出したスレッドでは他に COM を使っていない。MTA で初期化し、成功 (S_FALSE を含む) なら
        //         Drop で必ず CoUninitialize と対にする。失敗 (RPC_E_CHANGED_MODE など) ならガードを作らず、
        //         対にもしない。
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() {
            return Err(format!("CoInitializeEx: {hr}"));
        }
        Ok(ComApartment {
            _not_send: std::marker::PhantomData,
        })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: init_mta で CoInitializeEx が成功したスレッドで、1 回だけ呼ぶ。このガードより後に作った COM の
        //         オブジェクトは、宣言の逆順の drop (panic の巻き戻しを含む) で先に Release されている。
        unsafe { CoUninitialize() };
    }
}

fn on_mta_thread(hwnd: usize, query: &ElementQuery) -> Result<Elements, ReadError> {
    let _apartment = ComApartment::init_mta().map_err(ReadError::Failed)?;
    query_elements(hwnd, query)
}

/// `CoInitializeEx` 済みのスレッドで、UIA の入口と `hwnd` の窓の要素を作る (本番の要素と木の入口。既定の待ち)。
/// 入口を作れないときは `Failed`、根の Err は `root_element` のまま (時間切れは `TimedOut`。D-110)
fn automation_and_root(hwnd: usize) -> Result<(IUIAutomation, IUIAutomationElement), ReadError> {
    let automation = default_automation().map_err(ReadError::Failed)?;
    let root = root_element(&automation, hwnd)?;
    Ok((automation, root))
}

/// `CoInitializeEx` 済みのスレッドで、`CUIAutomation` の UIA の入口を既定の待ちのまま作る (D-109。作り方と文を 1 か所にする)
fn default_automation() -> Result<IUIAutomation, String> {
    // SAFETY: CoInitializeEx 済みのスレッド (呼び手はどれも ComApartment を作った後に呼ぶ)。CUIAutomation は
    //         in-process のサーバーで、返るインターフェースは windows クレートが参照を数えて drop で Release する。
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("CUIAutomation を作れない: {e}"))
}

/// `automation` で `hwnd` の窓の要素を作る (D-109。本番と計測の入口で共有する)。hwnd が 0 なら UIA を呼ばずに Err
/// (本番の `elements` と `tree` は先に断るのでここには来ない。計測の入口のための守り)。
/// `ElementFromHandle` の UIA の時間切れは `TimedOut`、他の失敗は `Failed` (`read_error`。D-110)
fn root_element(
    automation: &IUIAutomation,
    hwnd: usize,
) -> Result<IUIAutomationElement, ReadError> {
    if hwnd == 0 {
        return Err(ReadError::Failed(HWND_ZERO.into()));
    }
    // SAFETY: automation は同じスレッドで作った有効な入口。hwnd は 0 ではなく、呼び出し側が find_window などで得た値。
    //         無効なら Err になるだけで、メモリには触れない。
    unsafe { automation.ElementFromHandle(HWND(hwnd as *mut core::ffi::c_void)) }
        .map_err(|e| read_error(&format!("ElementFromHandle({hwnd:#x})"), &e))
}

/// フォーカスの要素の読み取りで UIA が待つ上限 (ミリ秒)。既定は Connection 2 秒・Transaction 20 秒で
/// (Microsoft Learn「IUIAutomation2::get_TransactionTimeout」)、応答しないアプリで送る前に長く止まらないように縮める (D-090)。
/// 要素と木の計測の入口 (`probe_elements`、`probe_tree`) も、縮めた待ちとしてこの値を使う (D-109)
const FOCUS_TIMEOUT_MS: u32 = 1000;

/// フォーカスの判定 (`focused_element`) を待つ上限。接続 1 回と処理 2 回 (`GetFocusedElement` と
/// `CurrentIsPassword`) の UIA の待ち (各 `FOCUS_TIMEOUT_MS`) に余裕を足し、UIA 自身の時間切れが先に返れるようにする (D-104)。
/// 種類などの読み (`describe_focused`) の待ちはこの余裕を使い切りうるが、判定の結論はその前に途中の値で受け取っているので、
/// 上限に達しても 8 にはならない (D-246)
const FOCUS_READ_LIMIT: Duration = Duration::from_millis(3 * FOCUS_TIMEOUT_MS as u64 + 1000);

/// フォーカスの判定の終わっていないスレッドの数 (要素と木とは別に数え、別の窓が固まっても判定に響かない。D-104)
static UIA_FOCUS_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

/// フォーカスの判定の組 (`FOCUS_READ_LIMIT`、`UIA_FOCUS_INFLIGHT`)。点の下の要素の判定 (`point_is_password`) も
/// 同じ組を使う (呼び出しの数は同じ 3 回の待ちで、時間切れと失敗の振り分けを 1 つに保つ。D-149)
fn focus_bounds() -> Bounds {
    Bounds {
        name: "ai-cu-uia-focus",
        limit: FOCUS_READ_LIMIT,
        inflight: &UIA_FOCUS_INFLIGHT,
    }
}

/// HRESULT が UIA 自身の時間切れか (D-104)。フォーカスの判定ではこれを他の失敗と分けて断り、要素と木の読みでは
/// これを見たら残りを読まずに読み全体を `TimedOut` にする (`read_error`、`attr`、`walker_step` がこの判定だけを使う。
/// D-110)。`UIA_E_TIMEOUT` (Microsoft Learn の
/// UI Automation Error Codes) は測った: 自プロセスのフィクスチャのスレッドを眠らせると、`GetFocusedElement` も
/// `CurrentIsPassword` も縮めた待ち (約 1 秒) で `UIA_E_TIMEOUT` (0x80131505) を返した (D-108、docs/design-notes.md)。
/// Win32 の `ERROR_TIMEOUT` を包んだ HRESULT (0x800705B4) はその場では出なかったが、接続の段階や別プロセスの窓で
/// 返りうるかは測っていない (推定。`put_ConnectionTimeout` の頁は切れたときの HRESULT を書いていない。win32-reviewer
/// の指摘) ので、外さずに含める
fn is_uia_timeout(code: HRESULT) -> bool {
    code == HRESULT(UIA_E_TIMEOUT as i32) || code == ERROR_TIMEOUT.to_hresult()
}

/// 要素と木の読みの UIA の呼び出し `what` の Err を振り分ける純関数 (D-110)。UIA の時間切れ (`is_uia_timeout`) は
/// `TimedOut` (文はフォーカスの判定の文の形に、対象のアプリの固まりと読める 1 句を足す)、他は `Failed` (今までの文の形)
fn read_error(what: &str, e: &windows::core::Error) -> ReadError {
    let code = e.code();
    if is_uia_timeout(code) {
        ReadError::TimedOut(format!(
            "{what} が UIA の時間切れ ({code})。対象のアプリが応答していない"
        ))
    } else {
        ReadError::Failed(format!("{what}: {e}"))
    }
}

/// 要素の属性やパターンの読み (UIA の呼び出し `what`) の結果を振り分ける純関数 (D-110)。Ok は `Some`、UIA の時間切れは
/// 読み全体を打ち切る Err (`read_error`)、他の Err (要素が消えた、パターンを持たない S_OK の `Error::empty` など) は
/// `None` (呼び手が既定値にするか「無い」とする。今までどおり)
fn attr<T>(what: &str, r: windows::core::Result<T>) -> Result<Option<T>, ReadError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if is_uia_timeout(e.code()) => Err(read_error(what, &e)),
        Err(_) => Ok(None),
    }
}

/// 要素の読みの子の繰り返しで、時間切れで打ち切ったときの文の頭 (D-110。根の時間切れには付けない)
const CHILD_READ_CONTEXT: &str = "子の要素の読み: ";

/// システム全体のキーボードフォーカスの要素を 1 回取り、IsPassword か (D-090) と、`describe` が真なら種類・名前・
/// automation_id (D-246) を読む。`elements` と同じく専用のスレッドで MTA を初期化して読む。フォーカスの要素が無い (null) か
/// IsPassword が読めなければ `password` が None。待ちは `FOCUS_READ_LIMIT` まで。判定の時間切れ (UIA 自身の時間切れを
/// 含む) は `TimedOut` (D-104)。種類などは助言なので、読まないとき (`describe_now`)・失敗・時間切れは `element` を None に
/// するだけで、先に受け取った `password` の結論を返す。
/// hwnd を取らないので、窓で絞らない (呼び出し側の門は `backend::focused_password_allowed` と、`describe` を決める
/// `backend::describes_focus`)
pub fn focused_element(describe: bool) -> Result<FocusedRead, UiaError> {
    let b = focus_bounds();
    run_bounded_with_early(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move |early| focused_element_on_mta_thread(describe, early),
    )
}

/// 結論が出たら、種類などを読む前に `early` へ渡す。結論が Err の生の読み (要素が取れない、IsPassword の時間切れ) では
/// `read_element_raw` は種類などを読まない
fn focused_element_on_mta_thread(
    describe: bool,
    early: &dyn Fn(FocusedRead),
) -> Result<FocusedRead, UiaError> {
    let (raw, element) = read_focus_raw(
        || {},
        |raw| {
            if let Ok(password) = classify_focus(raw, GET_FOCUSED_ELEMENT) {
                early(FocusedRead {
                    password,
                    element: None,
                });
            }
        },
        describe,
    )
    .map_err(UiaError::Failed)?;
    classify_focus(&raw, GET_FOCUSED_ELEMENT).map(|password| FocusedRead { password, element })
}

/// フォーカスの判定で要素を取る UIA の呼び出しの名前 (文に出す。D-108)
const GET_FOCUSED_ELEMENT: &str = "GetFocusedElement";

/// 点の判定で要素を取る UIA の呼び出しの名前 (文に出す。D-149)
const ELEMENT_FROM_POINT: &str = "ElementFromPoint";

/// 点 `p` (物理ピクセルの画面座標) の下の UIA の要素が IsPassword か (D-149。右クリックとドロップの入力の判定)。
/// フォーカスの判定 (`focused_element`) と同じ上限と本数の組 (`focus_bounds`)、同じ生の読み
/// (`read_element_raw`) と同じ振り分け (`classify_focus`) を使い、要素の取り方だけを `ElementFromPoint` にする。
/// `ElementFromPoint` は物理座標を取る (Microsoft Learn「Understanding Screen Scaling Issues」。プロセスは
/// Per-Monitor V2 を宣言している)。点の下に要素が無ければ (S_OK と null) `Ok(None)`、要素が消えていれば
/// (`UIA_E_ELEMENTNOTAVAILABLE`) `Failed`。窓で絞らない (呼び出し側の門は `backend::uia_allowed` を点の下の根の窓に当てる)
pub fn point_is_password(p: Point) -> Result<Option<bool>, UiaError> {
    let b = focus_bounds();
    run_bounded(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move || {
            let pt = POINT { x: p.x, y: p.y };
            let (raw, _) = read_element_raw(
                // SAFETY: CoInitializeEx 済みのスレッドで作った有効な automation オブジェクト (read_element_raw の約束)。
                //         POINT を値で渡すだけ。点の下に要素が無ければ S_OK と null が windows-core の Error::empty
                //         (code が S_OK) に変換されて返るだけ (GetFocusedElement と同じ)。
                |automation| unsafe { automation.ElementFromPoint(pt) },
                || {},
                |_| {},
                false,
            )
            .map_err(UiaError::Failed)?;
            classify_focus(&raw, ELEMENT_FROM_POINT)
        },
    )
}

/// 判定の要素を取る UIA の呼び出し (`GetFocusedElement`、点の判定では `ElementFromPoint`。D-149) の結果 (D-108)。`code` は Err の HRESULT (成功なら None。
/// S_OK は「要素が無い」)、`ms` は呼び出しの経過 (ミリ秒)
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeCall {
    pub code: Option<i32>,
    pub ms: u64,
}

/// `CurrentIsPassword` の結果 (D-108)。`result` は Ok(値) か Err(HRESULT)、`ms` は呼び出しの経過 (ミリ秒)
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordRead {
    pub ms: u64,
    pub result: Result<bool, i32>,
}

/// `read_focus_raw` の結果 (D-108)。COM のオブジェクトは持たない (スレッドの外へ出せる値だけ)
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusRaw {
    /// `CUIAutomation8` を作れて、接続と処理の待ちの setter がどちらも成功したか
    pub short_timeouts: bool,
    /// 要素を取る呼び出し (`GetFocusedElement`、点の判定では `ElementFromPoint`。D-149)。Err の code が S_OK なら要素が無い
    pub focused: ProbeCall,
    /// 要素を取る呼び出しが要素を返したときだけ Some (型で矛盾した状態を作らない)
    pub is_password: Option<PasswordRead>,
}

/// 計測の入口 (`probe_focused_password`) の戻り (D-108)。生の読みと、それを本番と同じ `classify_focus` に通した結果、
/// 本番の判定の上限 (`FOCUS_READ_LIMIT`) と縮めた待ち (`FOCUS_TIMEOUT_MS`) の値 (テストが私的な定数を写さずに比べるため)
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusProbe {
    pub raw: FocusRaw,
    pub classified: Result<Option<bool>, UiaError>,
    pub focus_limit_ms: u64,
    pub short_timeout_ms: u64,
}

/// 要素を取る呼び出し `api` (`GetFocusedElement` か `ElementFromPoint`) の時間切れでない失敗の文 (D-108、D-149)。
/// `text` は `HRESULT::message()` の文で、系の文が引けない HRESULT では空になるので、空なら HRESULT だけにする
/// (末尾に空白を残さない)
fn focus_failed_text(api: &str, hr: HRESULT, text: &str) -> String {
    if text.is_empty() {
        format!("{api}: {hr}")
    } else {
        format!("{api}: {hr} {text}")
    }
}

/// 経過をミリ秒にする (端数は切り捨て)
fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// 判定の生の読み (D-108)。COM を MTA で初期化し、`GetFocusedElement` (経過を測る) → `between()` → 要素があれば
/// `CurrentIsPassword` (経過を測る) の順に呼び、HRESULT と経過を集める。本番 (`between` は何もしない) と計測の入口が
/// 同じ呼び出しを同じ順で行う。COM の初期化や UIA の入口を作れなければ Err。
/// `between` は COM を MTA で初期化したこのスレッドで、UIA のオブジェクトを持ったまま走る。COM のオブジェクトを
/// スレッドの外へ持ち出さない閉包だけを渡す (計測の入口では、上限で切り離された後に走りうる)。
/// `on_password` と `describe` と戻りの 2 つ目は `read_element_raw` のとおり (D-246)
fn read_focus_raw(
    between: impl FnOnce(),
    on_password: impl FnOnce(&FocusRaw),
    describe: bool,
) -> Result<(FocusRaw, Option<FocusedElement>), String> {
    read_element_raw(
        // SAFETY: CoInitializeEx 済みのスレッドで作った有効な automation オブジェクト (read_element_raw の約束)。
        //         フォーカスの要素が無ければ S_OK と null が windows-core の Error::empty (code が S_OK) に変換されて
        //         返るだけ (walker_step と同じ)。
        |automation| unsafe { automation.GetFocusedElement() },
        between,
        on_password,
        describe,
    )
}

/// 種類などを読むか (純関数。D-246)。頼まれていて、縮めた待ちが効いていて、IsPassword の読みが UIA の時間切れでなく
/// (遅いと分かっている相手に往復を足さない)、自分のほかに終わっていない判定のスレッドが無いとき (固まったスレッドを
/// 助言の読みで積もらせると、上限の本数で判定そのものが 8 になる) だけ
fn describe_now(
    describe: bool,
    short_timeouts: bool,
    password_timed_out: bool,
    other_threads: usize,
) -> bool {
    describe && short_timeouts && !password_timed_out && other_threads == 0
}

/// `CurrentIsPassword` の読みが UIA 自身の時間切れか (`is_uia_timeout`)
fn password_timed_out(read: Option<&PasswordRead>) -> bool {
    matches!(read, Some(PasswordRead { result: Err(code), .. }) if is_uia_timeout(HRESULT(*code)))
}

/// 取った要素の種類・名前・automation_id を、キャッシュの要求 1 回 (相手のアプリとの往復 1 回) でまとめて読む (D-246)。
/// どれかの呼び出しが失敗すれば (時間切れを含む) 読み直さずに None。窓のハンドルも同じ要求に載せて読む (往復は
/// 増えない) が、結果に添える文の判定だけに使うので、それだけ載せられないか読めないときは、他の欄は返す (D-253)
fn describe_focused(
    automation: &IUIAutomation,
    el: &IUIAutomationElement,
) -> Option<FocusedElement> {
    // SAFETY: 有効な automation オブジェクトのメソッド。新しいキャッシュの要求を返すだけ。既定の TreeScope は Element
    //         (要素自身だけをキャッシュする。clip_reader と同じ)。
    let request = unsafe { automation.CreateCacheRequest() }.ok()?;
    // 既定の TreeFilter はコントロールビューで、そこに出ない要素はキャッシュされない (Microsoft Learn「Caching UI
    // Automation Properties and Control Patterns」)。フォーカスの要素はどのビューの要素でもありうるので、全要素にする
    // SAFETY: 有効な automation オブジェクトのメソッド。全要素に合う条件を返すだけ。
    let raw_view = unsafe { automation.RawViewCondition() }.ok()?;
    // SAFETY: request と raw_view は同じスレッドで得た有効なオブジェクト。条件を要求に設定するだけ。
    unsafe { request.SetTreeFilter(&raw_view) }.ok()?;
    for id in [
        UIA_ControlTypePropertyId,
        UIA_NamePropertyId,
        UIA_AutomationIdPropertyId,
    ] {
        // SAFETY: request は有効なキャッシュの要求。プロパティの id を値で渡すだけで、知らない id なら Err になるだけ。
        unsafe { request.AddProperty(id) }.ok()?;
    }
    // 窓のハンドルだけは、載せられなくても他の欄を返す (下の getter が Err になり、ハンドル無しになる)
    // SAFETY: 上の AddProperty と同じ。
    let _ = unsafe { request.AddProperty(UIA_NativeWindowHandlePropertyId) };
    // SAFETY: el と request は同じスレッドで得た有効なオブジェクト。元の el は変えず、同じ要素を指す新しい要素を返す
    //         (Microsoft Learn「IUIAutomationElement::BuildUpdatedCache」)。返った要素は drop で Release される。
    //         要素が消えていれば Err に、UIA の待ちが切れれば Err (UIA_E_TIMEOUT など) になるだけ。
    let cached = unsafe { el.BuildUpdatedCache(&request) }.ok()?;
    // SAFETY: cached は有効な要素で、プロパティは上の request に載せてある (窓のハンドルは載っていないこともある)。getter はキャッシュの値を複製して返し
    //         (種類は i32 の newtype、BSTR は windows クレートが解放する、HWND は値で返るだけでハンドルの先には触れない。
    //         窓を持たない要素では 0)、載っていなければ Err になるだけ。
    let (ty, name, aid, window) = unsafe {
        (
            cached.CachedControlType().ok()?,
            cached.CachedName().ok()?,
            cached.CachedAutomationId().ok()?,
            cached.CachedNativeWindowHandle().ok(),
        )
    };
    Some(
        FocusedElement::new(control_type_name(ty.0), &bstr_text(&name), &bstr_text(&aid))
            .with_window(window.map(|h| h.0 as usize)),
    )
}

/// 生の読みの本体 (D-108、D-149)。COM を MTA で初期化し、縮めた待ちの入口を作って、要素の取り方 `get`
/// (`GetFocusedElement` か `ElementFromPoint`。経過を測り、`FocusRaw::focused` に入れる) → `between()` → 要素があれば
/// `CurrentIsPassword` (経過を測る) の順に呼ぶ。`get` は COM を MTA で初期化したこのスレッドで、このスレッドで作った
/// 有効な入口を受けて呼ばれる。返した要素はこの関数の中で Release される。`between` の約束は `read_focus_raw` のとおり。
/// その後 `on_password` に生の読みを 1 回渡し (要素が無くても渡す)、要素があって `describe_now` が真なら種類などを読んで
/// 2 つ目に返す (D-246)。`on_password` も COM のオブジェクトを持ったまま走るので、値だけを受け取る。
/// `describe` を真にするのは `UIA_FOCUS_INFLIGHT` に数えたスレッドからだけ (自分を引いて、他のスレッドの数を読む)
fn read_element_raw(
    get: impl FnOnce(&IUIAutomation) -> windows::core::Result<IUIAutomationElement>,
    between: impl FnOnce(),
    on_password: impl FnOnce(&FocusRaw),
    describe: bool,
) -> Result<(FocusRaw, Option<FocusedElement>), String> {
    let _apartment = ComApartment::init_mta()?;
    let (automation, short_timeouts) = automation_with_short_timeouts()?;
    let start = Instant::now();
    let got = get(&automation);
    let ms = elapsed_ms(start);
    let (focused, element) = match got {
        Ok(el) => (ProbeCall { code: None, ms }, Some(el)),
        Err(e) => (
            ProbeCall {
                code: Some(e.code().0),
                ms,
            },
            None,
        ),
    };
    between();
    let is_password = element.as_ref().map(|el| {
        let start = Instant::now();
        // SAFETY: el は同じスレッドで得た有効な要素 (`_apartment` より後に作った局所の `element` で、先に Release される)。
        //         getter は BOOL を値で返すだけで、要素が消えていれば Err (UIA_E_ELEMENTNOTAVAILABLE) に、UIA の待ちが
        //         切れれば Err (UIA_E_TIMEOUT など) になるだけ (read_password と同じ)。
        let r = unsafe { el.CurrentIsPassword() };
        PasswordRead {
            ms: elapsed_ms(start),
            result: r.map(|b| b.as_bool()).map_err(|e| e.code().0),
        }
    });
    let raw = FocusRaw {
        short_timeouts,
        focused,
        is_password,
    };
    on_password(&raw);
    let described = element.as_ref().and_then(|el| {
        describe_now(
            describe,
            raw.short_timeouts,
            password_timed_out(raw.is_password.as_ref()),
            UIA_FOCUS_INFLIGHT.load(Ordering::SeqCst).saturating_sub(1),
        )
        .then(|| describe_focused(&automation, el))
        .flatten()
    });
    Ok((raw, described))
}

/// 生の読みを判定の戻り値に振り分ける純関数 (D-104、D-108)。要素を取る呼び出し `api` (`GetFocusedElement`、
/// 点の判定では `ElementFromPoint`。D-149) の Err は、S_OK (要素が無い) なら
/// `Ok(None)`、UIA の時間切れ (`is_uia_timeout`) なら `TimedOut`、他は `Failed` (文は `api` の名前と HRESULT と
/// `HRESULT::message()`。`windows::core::Error::from(HRESULT)` は `GetErrorInfo` を呼んでスレッドの誤り情報を
/// 消費するので使わない)。要素があれば、`CurrentIsPassword` の Ok(b) は `Ok(Some(b))`、時間切れは `TimedOut`、
/// 他の Err は `Ok(None)` (読めなければ通す)。要素があるのに IsPassword の読みが無い形も `Ok(None)`
fn classify_focus(raw: &FocusRaw, api: &str) -> Result<Option<bool>, UiaError> {
    if let Some(code) = raw.focused.code {
        let hr = HRESULT(code);
        if hr == S_OK {
            return Ok(None);
        }
        if is_uia_timeout(hr) {
            return Err(UiaError::TimedOut(format!(
                "{api} が UIA の時間切れ ({hr})"
            )));
        }
        return Err(UiaError::Failed(focus_failed_text(api, hr, &hr.message())));
    }
    match &raw.is_password {
        None => Ok(None),
        Some(PasswordRead { result: Ok(b), .. }) => Ok(Some(*b)),
        Some(PasswordRead {
            result: Err(code), ..
        }) if is_uia_timeout(HRESULT(*code)) => Err(UiaError::TimedOut(format!(
            "CurrentIsPassword が UIA の時間切れ ({})",
            HRESULT(*code)
        ))),
        Some(_) => Ok(None),
    }
}

/// 計測の入口 (`probe_focused_password`、`probe_elements`、`probe_tree`) を待つ上限。UIA の既定の接続 2 秒・処理 20 秒より、
/// 縮めた待ち (1 秒) で返る想定に十分で、本番の判定の上限 (4 秒) を超える待ちも記録できる (D-108)。
/// 要素と木の計測では本番の上限 (`UIA_READ_LIMIT` の 30 秒) より短い (フィクスチャのウォッチドッグ 30 秒の中で返るため。D-109)
const PROBE_READ_LIMIT: Duration = Duration::from_secs(20);

/// 計測の入口 (`probe_focused_password`、`probe_elements`、`probe_tree`) の終わっていないスレッドの数
/// (判定とも要素と木とも別に数える。D-108、D-109)
static UIA_PROBE_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

/// 計測の入口全体 (`probe_focused_password`、`probe_elements`、`probe_tree`) の組
/// (`PROBE_READ_LIMIT`、`UIA_PROBE_INFLIGHT`。D-108、D-109)
fn probe_bounds() -> Bounds {
    Bounds {
        name: "ai-cu-uia-probe",
        limit: PROBE_READ_LIMIT,
        inflight: &UIA_PROBE_INFLIGHT,
    }
}

/// 実機の計測用 (D-108)。本番からは呼ばない。本番の判定 (`focused_element`) と同じ生の読みを、2 つの呼び出しの
/// 間に `between` を挟んで行い、生の読みと本番と同じ振り分けの結果を返す。待ちは `PROBE_READ_LIMIT` まで
#[doc(hidden)]
pub fn probe_focused_password(
    between: impl FnOnce() + Send + 'static,
) -> Result<FocusProbe, UiaError> {
    let b = probe_bounds();
    run_bounded(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move || {
            let (raw, _) = read_focus_raw(between, |_| {}, false).map_err(UiaError::Failed)?;
            let classified = classify_focus(&raw, GET_FOCUSED_ELEMENT);
            Ok(FocusProbe {
                raw,
                classified,
                focus_limit_ms: u64::try_from(FOCUS_READ_LIMIT.as_millis()).unwrap_or(u64::MAX),
                short_timeout_ms: u64::from(FOCUS_TIMEOUT_MS),
            })
        },
    )
}

/// 要素と木の計測の入口 (`probe_elements`、`probe_tree`) の戻り (D-109)。COM のオブジェクトは持たない。
/// `short_timeouts` は縮めた待ちの入口 (`automation_with_short_timeouts`) を使い、待ちを縮められたか (既定の待ちの入口なら偽)。
/// `ms` は COM を初期化した後から本体が返るまで (入口と根を作る時間を含む。ミリ秒の切り捨て)。
/// `result` は本体の結果 (入口か根を作れないとき、または読みの途中で UIA が時間切れを返したときの Err (D-110)。
/// 部分的な結果 (`skipped` など) もそのまま見られる)
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct ReadProbe<T> {
    pub short_timeouts: bool,
    pub ms: u64,
    pub result: Result<T, ReadError>,
}

/// 計測の入口の UIA の入口。`short` なら縮めた待ちの入口 (`automation_with_short_timeouts`)、偽なら本番の要素と木と
/// 同じ既定の待ちの入口 (`default_automation`。縮めたかは偽) (D-109)
fn probe_automation(short: bool) -> Result<(IUIAutomation, bool), String> {
    if short {
        automation_with_short_timeouts()
    } else {
        default_automation().map(|a| (a, false))
    }
}

/// 実機の計測用 (D-109)。本番からは呼ばない。本番の要素の読み (`elements`) と同じ本体 (`query_elements_with`) を、
/// 根の要素を読んだ後・子の繰り返しの前に `between` を挟んで行い、経過と結果を返す。入口は `short` で選ぶ
/// (`probe_automation`)。待ちは `PROBE_READ_LIMIT` まで。入口か根を作れないとき、または読みの途中で UIA が時間切れを
/// 返したとき (D-110) は `result` を Err にして返し、
/// `UiaError` は COM の初期化の失敗と `run_bounded` の失敗 (上限の時間切れと本数の上限は `TimedOut`、スレッドを作れない
/// ときと panic は `Failed`) だけ。`between` の約束は `query_elements_with` のとおり
#[doc(hidden)]
pub fn probe_elements(
    hwnd: usize,
    query: &ElementQuery,
    short: bool,
    between: impl FnOnce() + Send + 'static,
) -> Result<ReadProbe<Elements>, UiaError> {
    let q = query.clone();
    let b = probe_bounds();
    run_bounded(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move || {
            let _apartment = ComApartment::init_mta().map_err(UiaError::Failed)?;
            let start = Instant::now();
            // 入口と根はこの腕の中の局所で、`_apartment` より先に Release される。
            // 入口を作れないときは Failed、根と要素の読みの Err は本番と同じ ReadError のまま (D-110)
            let (short_timeouts, result) = match probe_automation(short) {
                Err(e) => (false, Err(ReadError::Failed(e))),
                Ok((automation, short_timeouts)) => (
                    short_timeouts,
                    root_element(&automation, hwnd).and_then(|root| {
                        query_elements_with(&automation, hwnd, &root, &q, between)
                    }),
                ),
            };
            Ok(ReadProbe {
                short_timeouts,
                ms: elapsed_ms(start),
                result,
            })
        },
    )
}

/// 実機の計測用 (D-109)。本番からは呼ばない。本番の木 (`tree`) と同じ本体 (`tree_with`) を、根の最初の子の読み
/// (2 回目の `describe`) の頭で `before_child_read` を 1 回だけ呼んで行い、経過と結果を返す。入口は `short` で選ぶ
/// (`probe_automation`)。待ちは `PROBE_READ_LIMIT` まで。入口か根を作れないとき、または読みの途中で UIA が時間切れを
/// 返したとき (D-110) は `result` を Err にして返し、
/// `UiaError` は COM の初期化の失敗と `run_bounded` の失敗 (上限の時間切れと本数の上限は `TimedOut`、スレッドを作れない
/// ときと panic は `Failed`) だけ。`before_child_read` の約束は `tree_with` のとおり
#[doc(hidden)]
pub fn probe_tree(
    hwnd: usize,
    max_depth: usize,
    max_nodes: usize,
    short: bool,
    before_child_read: impl FnOnce() + Send + 'static,
) -> Result<ReadProbe<UiTree>, UiaError> {
    let b = probe_bounds();
    run_bounded(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move || {
            let _apartment = ComApartment::init_mta().map_err(UiaError::Failed)?;
            let start = Instant::now();
            // 入口と根はこの腕の中の局所 (根は tree_with に移る) で、`_apartment` より先に Release される。
            // 入口を作れないときは Failed、根と木の読みの Err は本番と同じ ReadError のまま (D-110)
            let (short_timeouts, result) = match probe_automation(short) {
                Err(e) => (false, Err(ReadError::Failed(e))),
                Ok((automation, short_timeouts)) => (
                    short_timeouts,
                    root_element(&automation, hwnd).and_then(|root| {
                        tree_with(
                            &automation,
                            hwnd,
                            root,
                            max_depth,
                            max_nodes,
                            Some(Box::new(before_child_read)),
                        )
                    }),
                ),
            };
            Ok(ReadProbe {
                short_timeouts,
                ms: elapsed_ms(start),
                result,
            })
        },
    )
}

/// `CUIAutomation8` の `IUIAutomation2` を作り、接続と応答の待ちを `FOCUS_TIMEOUT_MS` にする。作れなければ
/// (古い OS など) `CUIAutomation` の `IUIAutomation` (`default_automation`) を既定の待ちのまま使う。待ちを縮められなくても
/// 続ける (D-090)。2 つ目の値は待ちを縮められたか (`CUIAutomation8` を作れて、2 つの setter がどちらも成功したときだけ真。D-108)。
/// 要素と木の計測の入口 (`probe_elements`、`probe_tree`) も、縮めた待ちの入口としてこれを使う (D-109)
fn automation_with_short_timeouts() -> Result<(IUIAutomation, bool), String> {
    // SAFETY: CoInitializeEx 済みのスレッド。CUIAutomation8 は in-process のサーバーで、IID は生成コードが
    //         IUIAutomation2::IID を渡す。作れなければ Err になるだけで、返るインターフェースは drop で Release される。
    let a2: windows::core::Result<IUIAutomation2> =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) };
    if let Ok(a2) = a2 {
        // SAFETY: a2 は有効な IUIAutomation2。setter はミリ秒の u32 を値で渡すだけ。失敗しても既定の待ちのまま
        //         (成否は縮めたかの値に入れるだけ)。
        let (connection, transaction) = unsafe {
            (
                a2.SetConnectionTimeout(FOCUS_TIMEOUT_MS).is_ok(),
                a2.SetTransactionTimeout(FOCUS_TIMEOUT_MS).is_ok(),
            )
        };
        // IUIAutomation2 は IUIAutomation を継ぐ (interface_hierarchy の From。QueryInterface を経ず参照を移す)
        return Ok((IUIAutomation::from(a2), connection && transaction));
    }
    // 代わりの経路の作り方と文は default_automation の 1 か所 (その SAFETY の文のとおり)
    default_automation().map(|a| (a, false))
}

/// `hwnd` の窓の要素から、コントロールビューの木を前順に深さで切ってたどる (D-084)。たどり方の判定は
/// `elements::walk_tree` が持ち、ここは UIA の木の読み方 (`UiaTreeSource`) だけを渡す。待ちは `UIA_READ_LIMIT` まで (D-104)。
/// 窓が固まると、たどる中で最初に UIA が時間切れを返した所で残りを読まずに `TimedOut` を返す (文の頭の付け方は
/// `elements::walk_tree` の doc のとおりで、根の子の取得の時間切れには付かない。`elements` と同じく、時間切れの要素を `skipped` に数えたり属性を既定値にしたりはしない)。
/// 縮めた待ちでは、根の子を取れた後に固まっても約 1 秒で `TimedOut` になった (測った事実は docs/design-notes.md の
/// Windows の入力の節、D-109、D-110)
pub fn tree(hwnd: usize, max_depth: usize, max_nodes: usize) -> Result<UiTree, UiaError> {
    if hwnd == 0 {
        return Err(UiaError::Failed(HWND_ZERO.into()));
    }
    let b = read_bounds("ai-cu-uia-tree");
    run_bounded(
        b.name,
        b.limit,
        b.inflight,
        MAX_INFLIGHT_UIA_THREADS,
        move || tree_on_mta_thread(hwnd, max_depth, max_nodes).map_err(UiaError::from),
    )
}

fn tree_on_mta_thread(
    hwnd: usize,
    max_depth: usize,
    max_nodes: usize,
) -> Result<UiTree, ReadError> {
    let _apartment = ComApartment::init_mta().map_err(ReadError::Failed)?;
    let (automation, root) = automation_and_root(hwnd)?;
    tree_with(&automation, hwnd, root, max_depth, max_nodes, None)
}

/// 木の本体 (D-084、D-109)。`automation` と `hwnd` の窓の要素 `root` から、根がコントロールビューに属すると読めたときだけ
/// `walk_tree` でたどる (`hwnd` は失敗の文に埋めるため)。本番 (`tree_on_mta_thread`) と計測の入口 (`probe_tree`) が同じ
/// 呼び出しを同じ順で行う。`before_child_read` は 2 回目の `describe` (根の最初の子の読み) の頭で 1 回だけ呼ぶ
/// (根の `describe` が失敗するか、根の子を取れないか、`max_depth` が 0 か、`max_nodes` が 1 以下なら呼ばない)。本番は None。
/// `before_child_read` の約束は `read_focus_raw` の `between` と同じ: COM を MTA で初期化したこのスレッドで、UIA の
/// オブジェクトを持ったまま走る。COM のオブジェクトをスレッドの外へ持ち出さない閉包だけを渡す (計測の入口では、
/// 上限で切り離された後に走りうる)。呼び手の `ComApartment` より後に作った局所の中で呼ぶ
fn tree_with(
    automation: &IUIAutomation,
    hwnd: usize,
    root: IUIAutomationElement,
    max_depth: usize,
    max_nodes: usize,
    before_child_read: Option<Box<dyn FnOnce()>>,
) -> Result<UiTree, ReadError> {
    // 根がコントロールビューに無いと、ControlViewWalker では根の子がビューの上で根の祖先の子に当たり、深さ 1 の
    // 兄弟の経路で根の外 (許可を通していない別の窓) に出るおそれがある。だから根がビューに属すると読めたときだけたどる。
    // 読みの UIA の時間切れは TimedOut、他の失敗は Failed (read_error。D-110)
    // SAFETY: root は同じスレッドで ElementFromHandle が返した有効な要素の getter。BOOL を返すだけで、
    //         要素が消えていれば Err に、UIA の待ちが切れれば Err (UIA_E_TIMEOUT など) になるだけ。
    let in_view = unsafe { root.CurrentIsControlElement() }
        .map_err(|e| read_error(&format!("IsControlElement({hwnd:#x})"), &e))?
        .as_bool();
    if !in_view {
        return Err(ReadError::Failed(format!(
            "ウィンドウ {hwnd:#x} の根の要素がコントロールビューに無い (IsControlElement が偽)"
        )));
    }
    // SAFETY: 有効な automation オブジェクトの getter。コントロールビュー (find の ControlViewCondition と同じ見え方)。
    let walker = unsafe { automation.ControlViewWalker() }
        .map_err(|e| read_error("ControlViewWalker", &e))?;
    // walker を持つ source はこの関数の局所に置き、呼び手の `_apartment` (この関数より外の局所) の CoUninitialize より
    // 先に Release させる (末尾の式の一時値の drop の順に頼らない)。要素 (root と途中の子や兄弟) は walk_tree の中で drop される
    let src = UiaTreeSource {
        walker,
        before_child_read: RefCell::new(before_child_read),
        described: Cell::new(0),
    };
    walk_tree(&src, root, max_depth, max_nodes)
}

/// UIA のコントロールビューの木の読み方 (D-084)。要素は COM の参照で、drop で Release される
/// (このスレッドの `ComApartment` より先に drop される)。`before_child_read` は 2 回目の `describe` の頭で取り出して
/// 1 回だけ呼ぶ閉包、`described` は `describe` の呼び出しの数 (D-109。本番は None で、数えるだけ)
struct UiaTreeSource {
    walker: IUIAutomationTreeWalker,
    before_child_read: RefCell<Option<Box<dyn FnOnce()>>>,
    described: Cell<usize>,
}

impl TreeSource for UiaTreeSource {
    type Node = IUIAutomationElement;

    fn describe(&self, n: &IUIAutomationElement) -> Result<UiElement, ReadError> {
        let k = self.described.get() + 1;
        self.described.set(k);
        // walk_tree は前順なので、1 回目が根、2 回目が根の最初の子 (根の first_child が子を返した後)
        if k == 2 {
            // 借りを先に返してから呼ぶ (閉包の中で source に触れても二重に借りない)
            let f = self.before_child_read.borrow_mut().take();
            if let Some(f) = f {
                f();
            }
        }
        describe(n)
    }

    fn first_child(&self, n: &IUIAutomationElement) -> WalkStep<IUIAutomationElement> {
        // SAFETY: walker と n は同じスレッドで作った有効なオブジェクト。子が無ければ null が返り (Win32 の
        //         GetFirstChildElement の頁は null に触れないので、出典は .NET の TreeWalker.GetFirstChild の
        //         「null reference if there is no such element」と、子の無いフィクスチャの根のテスト)、windows-core が
        //         Err (Error::empty) にする。要素が消えていれば失敗の HRESULT の Err になるだけ。
        walker_step("GetFirstChildElement", unsafe {
            self.walker.GetFirstChildElement(n)
        })
    }

    fn next_sibling(&self, n: &IUIAutomationElement) -> WalkStep<IUIAutomationElement> {
        // SAFETY: first_child と同じ。最後の兄弟の後は S_OK と null (Microsoft Learn の GetNextSiblingElement)。
        walker_step("GetNextSiblingElement", unsafe {
            self.walker.GetNextSiblingElement(n)
        })
    }
}

/// 子や兄弟の取得 (UIA の呼び出し `what`) の結果を、終わりと失敗と時間切れに分ける (D-084、D-110)。windows 0.101 の
/// 生成コードは、S_OK と null を windows-core の `from_abi` で `Error::empty()` (`code()` が S_OK) にする。それは
/// 「無い」(`End`)。UIA の時間切れ (`is_uia_timeout`) は `TimedOut` (文は `read_error`)、それ以外の Err は取得の失敗 (`Failed`)
fn walker_step(
    what: &str,
    r: windows::core::Result<IUIAutomationElement>,
) -> WalkStep<IUIAutomationElement> {
    match r {
        Ok(e) => WalkStep::Next(e),
        Err(e) if e.code() == S_OK => WalkStep::End,
        // read_error は時間切れなら TimedOut を返し、Display はその文
        Err(e) if is_uia_timeout(e.code()) => WalkStep::TimedOut(read_error(what, &e).to_string()),
        Err(_) => WalkStep::Failed,
    }
}

fn query_elements(hwnd: usize, query: &ElementQuery) -> Result<Elements, ReadError> {
    let (automation, root) = automation_and_root(hwnd)?;
    query_elements_with(&automation, hwnd, &root, query, || {})
}

/// 要素の読みの本体 (D-054、D-109)。`automation` と窓の要素 `root` から、コントロールビューの子孫を `FindAll` で取り、
/// 根、子の順に `consider` で見る。`query.names_only` の読み (wait_for の trace。D-169) では、根は `consider` の代わりに
/// `describe` だけで生存を見て (消えていれば、時間切れも、全体を失敗にする)、結果に入れない。
/// 本番 (`query_elements`) と計測の入口 (`probe_elements`) が同じ呼び出しを同じ順で行う。
/// 子の取得 (`GetElement`) と子の `consider` の Err は `elements::skip_or_abort` に通し、時間切れでない失敗 (取得の後に
/// 消えた要素) は `skipped` に数えて次の子へ、UIA の時間切れは残りを読まずに Err (文の頭は `CHILD_READ_CONTEXT`) にする。
/// 根の側 (`ControlViewCondition`、`FindAll`、`Length`、根の `consider` か `names_only` の根の `describe`) の Err は頭を
/// 付けずにそのまま返す (D-110)。
/// `between` は根の判定 (`consider`、`names_only` なら `describe`) の後・子の繰り返しの前に 1 回だけ呼ぶ (`FindAll` か
/// `Length` か根の判定が Err なら、または根で続けない (上限や文字列の打ち切り。`names_only` では起きない) なら呼ばずに
/// 返る)。本番は何もしない閉包。
/// `between` の約束は `read_focus_raw` の `between` と同じ: COM を MTA で初期化したこのスレッドで、UIA のオブジェクトを
/// 持ったまま走る。COM のオブジェクトをスレッドの外へ持ち出さない閉包だけを渡す (計測の入口では、上限で切り離された後に
/// 走りうる)。
/// `hwnd` は `root` の窓のハンドルで、clipped の読み (`read_clipped`) が祖先を上る終わり (根) の印に使う。
/// clipped は `query.reads_clipped()` が真の問い合わせでだけ読み、その準備 (`clip_reader`) はここで 1 回だけ行う。
/// 準備の UIA の時間切れは読み全体を打ち切り、他の失敗は印を付けずに続ける (D-176)
fn query_elements_with(
    automation: &IUIAutomation,
    hwnd: usize,
    root: &IUIAutomationElement,
    query: &ElementQuery,
    between: impl FnOnce(),
) -> Result<Elements, ReadError> {
    // names_only は with_text: false かつ focused: false の組だけ (ElementQuery::names_only の約束。D-169)
    debug_assert!(!(query.names_only && (query.with_text || query.focused)));
    // SAFETY: 有効な automation オブジェクトの getter。コントロールビュー (レイアウト用の要素を除く) の条件。
    let cond = unsafe { automation.ControlViewCondition() }
        .map_err(|e| read_error("ControlViewCondition", &e))?;
    // SAFETY: root と cond は同じスレッドで得た有効なオブジェクト。Descendants はウィンドウ自身を含まないので、
    //         自身は先に別に見る。
    let found = unsafe { root.FindAll(TreeScope_Descendants, &cond) }
        .map_err(|e| read_error("FindAll", &e))?;
    // SAFETY: found は有効な配列。
    let n = unsafe { found.Length() }.map_err(|e| read_error("Length", &e))?;
    // clipped の読みの準備 (reads_clipped が偽なら None。D-176)。walker と要求はこの関数の局所で、呼び手の
    // `_apartment` より先に Release される
    let clip = if query.reads_clipped() {
        clip_reader(automation, hwnd)?
    } else {
        None
    };
    let mut out = Elements::default();
    // ウィンドウ自身が消えていれば (時間切れも)、全体を失敗にする
    if query.names_only {
        // 名前だけの読み (wait_for の trace。D-169): 根 (名前が窓の題名) は describe で生存だけを見て、結果に
        // 入れない (題名を結果 (trace) に載せない。根が上限の枠を使わないので truncated も誤って立たない)
        describe(root)?;
    } else if !consider(root, query, clip.as_ref(), true, &mut out)? {
        return Ok(out);
    }
    // 窓の根は値を持たない要素に数えない。数えると UIA に子孫の要素を出さないアプリ (D-070) でも常に
    // 「値を持たない要素がある」になり、要素が無いときの案内 (find で確かめる) が失われる (D-154)
    out.textless = 0;
    between();
    for i in 0..n {
        // SAFETY: i は 0..Length の範囲。
        let el = match unsafe { found.GetElement(i) } {
            Ok(el) => el,
            Err(e) => {
                skip_or_abort(
                    read_error("GetElement", &e),
                    &mut out.skipped,
                    CHILD_READ_CONTEXT,
                )?;
                continue;
            }
        };
        match consider(&el, query, clip.as_ref(), false, &mut out) {
            Ok(true) => {}
            Ok(false) => break,
            // FindAll の結果は取得時点のもの。その後に消えた要素 (UIA_E_ELEMENTNOTAVAILABLE) は飛ばし、
            // UIA の時間切れは残りを読まずに打ち切る (D-110)
            Err(e) => skip_or_abort(e, &mut out.skipped, CHILD_READ_CONTEXT)?,
        }
    }
    Ok(out)
}

/// 要素を見て、一致すれば `out` に足す。続けないとき (上限、または文字列を持つ最初の要素を見つけたとき) は false。
/// フォーカスは判定を通った要素についてだけ読み (focused で絞る問い合わせは判定の前、それ以外は結果に入れる直前)、
/// 状態は文字列を読まない問い合わせで結果に入れる要素 (上限の判定の後) についてだけ読む (D-089)。
/// IsPassword は、文字列を読む問い合わせでは read_text の前に、それ以外は状態と同じ位置で読む (D-090)。
/// `names_only` の読みではフォーカスとパスワードを読まない (`reads_focus_and_password`。D-169。状態も `reads_states` で読まない)。
/// clipped は、`clip` がある (呼び手が `reads_clipped` の問い合わせで準備できた) ときだけ、状態と同じ位置 (結果に
/// 入れる直前) で読む。`is_root` (問い合わせの窓の要素) なら祖先を上らず仮想画面だけで見る (D-176)。
/// どの読みの UIA の時間切れも、既定値に替えずに `?` で Err として返す (D-110)
fn consider(
    el: &IUIAutomationElement,
    query: &ElementQuery,
    clip: Option<&ClipReader>,
    is_root: bool,
    out: &mut Elements,
) -> Result<bool, ReadError> {
    let mut e = describe(el)?;
    // フォーカスを読む前に、名前・種類・automation_id で外れた要素を捨てる (読み取りを増やさない)
    if !query.matches_except_focus(&e) {
        return Ok(true);
    }
    if query.focused {
        e.focused = read_focus(el)?;
        if !query.matches_element(&e) {
            return Ok(true);
        }
    }
    if query.with_text {
        // パスワードの要素は read_text より先に IsPassword を読み、真なら文字列を読まずに飛ばす
        // (中身をプロセスをまたいで持ち込まない。D-090)。結果に入れる要素の password は false のまま。
        // IsPassword の時間切れは偽とみなさずに打ち切る (読めないまま文字列を読みに進まない。D-110)
        if query.skips_text_of_password(read_password(el)?) {
            out.password_skipped += 1;
            return Ok(true);
        }
        // 文字列を持つ要素だけを返し、最初の 1 つで打ち切る (プロセスをまたぐ読み取りを最小にする)。
        // 状態は読まない (reads_states が偽)
        return Ok(match read_text(el)? {
            Some(t) => {
                if !query.focused {
                    e.focused = read_focus(el)?;
                }
                e.text = Some(t);
                out.elements.push(e);
                false
            }
            None => {
                // 一致したが文字列 (値) を持たない要素を数える。「要素が無い」と分けるため (D-154)。
                // 根の分は呼び手 (query_elements_with) が 0 に戻す
                out.textless += 1;
                true
            }
        });
    }
    if out.elements.len() >= query.limit {
        out.truncated = true;
        return Ok(false);
    }
    // names_only の読み (wait_for の trace) ではフォーカスとパスワードを読まない (false のまま。D-169)
    if query.reads_focus_and_password() {
        if !query.focused {
            e.focused = read_focus(el)?;
        }
        e.password = read_password(el)?;
    }
    if query.reads_states() {
        read_states(el, &mut e)?;
    }
    if let Some(reader) = clip {
        e.clipped = if is_root {
            // 根は祖先を上らない (根より上の矩形は見ない。D-176)
            clip_verdict(e.rect, &[], true, reader.screen)
        } else {
            read_clipped(reader, el, e.rect)?
        };
    }
    out.elements.push(e);
    Ok(true)
}

/// clipped の読み (D-176) に、問い合わせごとに 1 回だけ作って使い回すもの。`walker` はコントロールビュー
/// (find の `ControlViewCondition` と tree と同じ見え方)、`request` は矩形と窓のハンドルを載せたキャッシュの要求、
/// `hwnd` は問い合わせの窓 (祖先がこれになったら根に着いた)、`screen` は仮想画面 (読めなければ None)
struct ClipReader {
    walker: IUIAutomationTreeWalker,
    request: IUIAutomationCacheRequest,
    hwnd: usize,
    screen: Option<Rect>,
}

/// clipped の読みの準備 (D-176)。UIA の時間切れは読み全体を打ち切る Err (D-110)、それ以外の失敗は `Ok(None)`
/// (印を付けずに今の出力のまま続ける。印は助言なので、準備の失敗で find を失敗にしない。振り分けは `attr`)
fn clip_reader(automation: &IUIAutomation, hwnd: usize) -> Result<Option<ClipReader>, ReadError> {
    // SAFETY: 有効な automation オブジェクトの getter。コントロールビューの walker を返す (tree_with と同じ)。
    let Some(walker) = attr("ControlViewWalker", unsafe {
        automation.ControlViewWalker()
    })?
    else {
        return Ok(None);
    };
    // SAFETY: 有効な automation オブジェクトのメソッド。新しいキャッシュの要求を返すだけ。既定の TreeScope は
    //         Element (取った要素自身だけをキャッシュする。Microsoft Learn「IUIAutomationCacheRequest::get_TreeScope」)、
    //         既定の TreeFilter はコントロールビュー (Microsoft Learn「Caching UI Automation Properties and Control
    //         Patterns」の Cache Requests)。walker と同じビューなので、上った親自身の値がキャッシュに載る。
    let Some(request) = attr("CreateCacheRequest", unsafe {
        automation.CreateCacheRequest()
    })?
    else {
        return Ok(None);
    };
    for (what, id) in [
        (
            "AddProperty(BoundingRectangle)",
            UIA_BoundingRectanglePropertyId,
        ),
        (
            "AddProperty(NativeWindowHandle)",
            UIA_NativeWindowHandlePropertyId,
        ),
    ] {
        // SAFETY: request は有効なキャッシュの要求。プロパティの id を値で渡すだけで、知らない id なら Err になるだけ。
        if attr(what, unsafe { request.AddProperty(id) })?.is_none() {
            return Ok(None);
        }
    }
    Ok(Some(ClipReader {
        walker,
        request,
        hwnd,
        screen: crate::win32::screen::virtual_screen().ok(),
    }))
}

/// 要素 `el` (矩形 `rect`) の clipped の印 (D-176)。コントロールビューの親を、窓のハンドルが問い合わせの窓になる段
/// (根) まで最大 `CLIP_ANCESTORS_MAX` 段上り、親の矩形 (キャッシュ) を集めて `clip_verdict` に渡す。判定 (中心と矩形の
/// 比べ、空の矩形を飛ばす、仮想画面を足す) はここで書かない。矩形が無ければ上らず偽。
/// 親の取得の UIA の時間切れは Err (D-110)。親が無い (End。desktop の親は null)・取得の失敗・上限で根に着かなければ、
/// 印を付けない (`reached_root` が偽)。親の矩形と窓のハンドルの時間切れでない失敗は「無い」として続ける (`attr`)
fn read_clipped(
    reader: &ClipReader,
    el: &IUIAutomationElement,
    rect: Option<Rect>,
) -> Result<bool, ReadError> {
    if rect.is_none() {
        return Ok(false);
    }
    let mut ancestors = Vec::new();
    let mut reached_root = false;
    let mut cur = el.clone();
    for _ in 0..CLIP_ANCESTORS_MAX {
        // SAFETY: walker、cur、request は同じスレッドで得た有効なオブジェクト。親が無ければ null が返り (Microsoft Learn
        //         「IUIAutomationTreeWalker::GetParentElementBuildCache」の parent: NULL if there is no parent element)、
        //         windows-core が Err (Error::empty) にする (walker_step の End)。要素が消えていれば失敗の HRESULT の
        //         Err、UIA の待ちが切れれば UIA_E_TIMEOUT などの Err になるだけ。
        let step = walker_step("GetParentElementBuildCache", unsafe {
            reader
                .walker
                .GetParentElementBuildCache(&cur, &reader.request)
        });
        let parent = match step {
            WalkStep::Next(p) => p,
            WalkStep::TimedOut(m) => return Err(ReadError::TimedOut(m)),
            WalkStep::End | WalkStep::Failed => break,
        };
        // SAFETY: parent は上の呼び出しが request (矩形を載せた) で返した有効な要素。キャッシュから RECT を値で返し、
        //         載っていなければ Err になるだけ。
        let r = attr("CachedBoundingRectangle", unsafe {
            parent.CachedBoundingRectangle()
        })?;
        if let Some(a) = r.and_then(rect_from) {
            ancestors.push(a);
        }
        // SAFETY: 同上 (窓のハンドル。窓を持たない要素では 0)。HWND を値で返すだけで、ハンドルの先には触れない。
        let h = attr("CachedNativeWindowHandle", unsafe {
            parent.CachedNativeWindowHandle()
        })?;
        if h.is_some_and(|h| same_hwnd(h.0 as usize, reader.hwnd)) {
            reached_root = true;
            break;
        }
        cur = parent;
    }
    Ok(clip_verdict(rect, &ancestors, reached_root, reader.screen))
}

/// 要素がキーボードのフォーカスを持つか (`CurrentHasKeyboardFocus`)。UIA の時間切れは Err (D-110)、他の読めないときは
/// false (D-089)
fn read_focus(el: &IUIAutomationElement) -> Result<bool, ReadError> {
    // SAFETY: el は同じスレッドで得た有効な要素。getter は BOOL を値で返すだけで、要素が消えていれば
    //         Err (UIA_E_ELEMENTNOTAVAILABLE) に、UIA の待ちが切れれば Err (UIA_E_TIMEOUT など) になるだけ
    //         (describe の Current* と同じ)。
    let r = unsafe { el.CurrentHasKeyboardFocus() };
    Ok(attr("CurrentHasKeyboardFocus", r)?.is_some_and(|b| b.as_bool()))
}

/// 要素がパスワードの要素か (`CurrentIsPassword`)。UIA の時間切れは Err (D-110)、他の読めないときは false (D-090)
fn read_password(el: &IUIAutomationElement) -> Result<bool, ReadError> {
    // SAFETY: el は同じスレッドで得た有効な要素。getter は BOOL を値で返すだけで、要素が消えていれば
    //         Err (UIA_E_ELEMENTNOTAVAILABLE) に、UIA の待ちが切れれば Err (UIA_E_TIMEOUT など) になるだけ
    //         (describe の Current* と同じ)。
    let r = unsafe { el.CurrentIsPassword() };
    Ok(attr("CurrentIsPassword", r)?.is_some_and(|b| b.as_bool()))
}

/// 状態: TogglePattern の ToggleState、SelectionItemPattern の IsSelected、ExpandCollapsePattern の
/// ExpandCollapseState。UIA の時間切れは Err (D-110)。パターンを持たないか、他の読めないときか、知らない値なら、
/// その欄は None のまま (D-089)
fn read_states(el: &IUIAutomationElement, e: &mut UiElement) -> Result<(), ReadError> {
    // SAFETY: el は有効。パターンを持たない要素では、null が Err (windows-core の Error::empty) に変換されて返るだけ。
    //         IID は生成コードが T::IID を渡すので、id と型を取り違えても E_NOINTERFACE の Err になるだけ。
    let toggle =
        unsafe { el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) };
    if let Some(p) = attr("GetCurrentPattern(Toggle)", toggle)? {
        // SAFETY: p は有効な TogglePattern。ToggleState (i32 の newtype) を値で返す。
        let s = unsafe { p.CurrentToggleState() };
        if let Some(s) = attr("CurrentToggleState", s)? {
            e.toggle = toggle_state_name(s.0).map(str::to_string);
        }
    }
    // SAFETY: 同上 (SelectionItemPattern)。
    let selection = unsafe {
        el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
    };
    if let Some(p) = attr("GetCurrentPattern(SelectionItem)", selection)? {
        // SAFETY: p は有効な SelectionItemPattern。BOOL を値で返す。
        let b = unsafe { p.CurrentIsSelected() };
        if let Some(b) = attr("CurrentIsSelected", b)? {
            e.selected = Some(b.as_bool());
        }
    }
    // SAFETY: 同上 (ExpandCollapsePattern)。
    let expand = unsafe {
        el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
    };
    if let Some(p) = attr("GetCurrentPattern(ExpandCollapse)", expand)? {
        // SAFETY: p は有効な ExpandCollapsePattern。ExpandCollapseState (i32 の newtype) を値で返す。
        let s = unsafe { p.CurrentExpandCollapseState() };
        if let Some(s) = attr("CurrentExpandCollapseState", s)? {
            e.expanded = expand_collapse_state_name(s.0).map(str::to_string);
        }
    }
    Ok(())
}

/// 要素の `describe` の欄を読む。7 つの `Current*` を 1 つずつ順に呼び、UIA の時間切れならそこで残りを呼ばずに Err
/// (D-110。組で呼ぶと 1 要素の中で待ちが重なる)。種類の時間切れでない Err は全体の `Failed`、他の欄の時間切れでない
/// Err は既定値 (空、None、偽) にする (今までどおり)
fn describe(el: &IUIAutomationElement) -> Result<UiElement, ReadError> {
    // 以下の各 Current* の SAFETY: el は同じスレッドで得た有効な要素。getter は値を複製して返し、BSTR は windows クレートが
    // 解放する。要素が消えていれば Err (UIA_E_ELEMENTNOTAVAILABLE) に、UIA の待ちが切れれば Err (UIA_E_TIMEOUT など) に
    // なるだけ。
    // SAFETY: 上のとおり (名前)。
    let name = attr("CurrentName", unsafe { el.CurrentName() })?;
    // SAFETY: 上のとおり (種類)。
    let ty =
        unsafe { el.CurrentControlType() }.map_err(|e| read_error("CurrentControlType", &e))?;
    // SAFETY: 上のとおり (automation_id)。
    let aid = attr("CurrentAutomationId", unsafe { el.CurrentAutomationId() })?;
    // SAFETY: 上のとおり (クラス名)。
    let class = attr("CurrentClassName", unsafe { el.CurrentClassName() })?;
    // SAFETY: 上のとおり (矩形。RECT を値で返す)。
    let rect = attr("CurrentBoundingRectangle", unsafe {
        el.CurrentBoundingRectangle()
    })?;
    // SAFETY: 上のとおり (有効か。BOOL を値で返す)。
    let enabled = attr("CurrentIsEnabled", unsafe { el.CurrentIsEnabled() })?;
    // SAFETY: 上のとおり (画面外か。BOOL を値で返す)。
    let off = attr("CurrentIsOffscreen", unsafe { el.CurrentIsOffscreen() })?;
    Ok(UiElement {
        name: name.map(|b| bstr_text(&b)).unwrap_or_default(),
        control_type: control_type_name(ty.0),
        automation_id: aid.map(|b| bstr_text(&b)).unwrap_or_default(),
        class: class.map(|b| bstr_text(&b)).unwrap_or_default(),
        rect: rect.and_then(rect_from),
        // 分からなければ安全側 (押しても効かないかもしれない)
        enabled: enabled.is_some_and(|b| b.as_bool()),
        offscreen: off.is_some_and(|b| b.as_bool()),
        clipped: false,
        // フォーカスと状態は describe (tree と共有) では読まない。find の経路は consider で読む (D-089)
        focused: false,
        password: false,
        toggle: None,
        selected: None,
        expanded: None,
        text: None,
    })
}

/// BSTR を文字列にする。不正な UTF-16 (片割れのサロゲート) は U+FFFD に置き換え、落ちない (D-236)。
/// `String::try_from` は不正な UTF-16 が 1 つでもあると Err になり、読めた分まで失うので使わない
fn bstr_text(b: &BSTR) -> String {
    b.display().to_string()
}

fn rect_from(r: RECT) -> Option<Rect> {
    let w = r.right.checked_sub(r.left)?;
    let h = r.bottom.checked_sub(r.top)?;
    (w > 0 && h > 0).then(|| Rect::new(r.left, r.top, w as u32, h as u32))
}

/// 文字列: TextPattern の文書全体、無ければ ValuePattern の値。どちらも無ければ None。UIA の時間切れは Err (D-110)、
/// 他の読めないときは None (パターンを持たないときと同じ扱い。今までどおり)
fn read_text(el: &IUIAutomationElement) -> Result<Option<String>, ReadError> {
    // SAFETY: el は有効。パターンを持たない要素では、null が Err (windows-core の Error::empty) に変換されて返るだけ。
    let text_pattern =
        unsafe { el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) };
    if let Some(tp) = attr("GetCurrentPattern(Text)", text_pattern)? {
        // SAFETY: tp は有効な TextPattern。
        let range = unsafe { tp.DocumentRange() };
        if let Some(r) = attr("DocumentRange", range)? {
            // SAFETY: r は有効な範囲。-1 は長さの上限なし。
            let s = unsafe { r.GetText(-1) };
            if let Some(s) = attr("GetText", s)? {
                return Ok(Some(bstr_text(&s)));
            }
        }
    }
    // SAFETY: el は有効。パターンを持たない要素では、null が Err (windows-core の Error::empty) に変換されて返るだけ。
    let value_pattern =
        unsafe { el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) };
    if let Some(vp) = attr("GetCurrentPattern(Value)", value_pattern)? {
        // SAFETY: vp は有効な ValuePattern。
        let s = unsafe { vp.CurrentValue() };
        if let Some(s) = attr("CurrentValue", s)? {
            return Ok(Some(bstr_text(&s)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_FAIL;
    use windows::Win32::UI::Accessibility::UIA_E_ELEMENTNOTAVAILABLE;

    /// UIA の時間切れの 2 つの HRESULT (`is_uia_timeout` が真のもの。D-104、D-110)
    fn timeout_codes() -> [HRESULT; 2] {
        [HRESULT(UIA_E_TIMEOUT as i32), ERROR_TIMEOUT.to_hresult()]
    }

    fn err(code: HRESULT) -> windows::core::Error {
        windows::core::Error::from_hresult(code)
    }

    /// 子や兄弟の無いときの null (windows-core の Error::empty) は End、失敗の HRESULT は Failed (D-084)、UIA の時間切れは
    /// TimedOut で文に呼び出しの名前と「UIA の時間切れ」を含む (D-110)。COM も unsafe も使わない
    #[test]
    fn walker_step_null_is_end_and_other_errors_are_failed() {
        assert!(matches!(
            walker_step("GetFirstChildElement", Err(windows::core::Error::empty())),
            WalkStep::End
        ));
        assert!(matches!(
            walker_step("GetFirstChildElement", Err(err(E_FAIL))),
            WalkStep::Failed
        ));
        let gone = HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32);
        assert!(matches!(
            walker_step("GetNextSiblingElement", Err(err(gone))),
            WalkStep::Failed
        ));
        for code in timeout_codes() {
            match walker_step("GetNextSiblingElement", Err(err(code))) {
                WalkStep::TimedOut(m) => assert!(
                    m.starts_with("GetNextSiblingElement が UIA の時間切れ"),
                    "{m}"
                ),
                other => panic!("{code}: TimedOut でない: {}", walk_step_kind(&other)),
            }
        }
    }

    /// `WalkStep` の種類 (要素は Debug を持たないので種類だけを出す)
    fn walk_step_kind<N>(s: &WalkStep<N>) -> &'static str {
        match s {
            WalkStep::Next(_) => "Next",
            WalkStep::End => "End",
            WalkStep::Failed => "Failed",
            WalkStep::TimedOut(_) => "TimedOut",
        }
    }

    /// 属性の読みの振り分け (D-110): Ok は Some、時間切れの 2 つは打ち切りの Err、要素が消えた・E_FAIL・S_OK の empty
    /// (パターンを持たない) は None (既定値にする)
    #[test]
    fn attr_keeps_value_drops_failure_and_stops_on_timeout() {
        assert_eq!(attr("CurrentName", Ok(5)), Ok(Some(5)));
        for code in timeout_codes() {
            match attr::<i32>("CurrentName", Err(err(code))) {
                Err(ReadError::TimedOut(m)) => {
                    assert!(
                        m.contains("UIA の時間切れ") && m.contains("CurrentName"),
                        "{m}"
                    )
                }
                other => panic!("{code}: TimedOut でない: {other:?}"),
            }
        }
        let gone = HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32);
        assert_eq!(attr::<i32>("CurrentName", Err(err(gone))), Ok(None));
        assert_eq!(attr::<i32>("CurrentName", Err(err(E_FAIL))), Ok(None));
        assert_eq!(
            attr::<i32>(
                "GetCurrentPattern(Text)",
                Err(windows::core::Error::empty())
            ),
            Ok(None)
        );
    }

    /// 呼び出しの Err の振り分け (D-110): 時間切れの 2 つは TimedOut (文はフォーカスの判定の形に 1 句を足したもの)、
    /// E_FAIL は Failed (今までの「名前: 誤り」の文)
    #[test]
    fn read_error_splits_timeout_from_failure() {
        for code in timeout_codes() {
            assert_eq!(
                read_error("FindAll", &err(code)),
                ReadError::TimedOut(format!(
                    "FindAll が UIA の時間切れ ({code})。対象のアプリが応答していない"
                ))
            );
        }
        match read_error("FindAll", &err(E_FAIL)) {
            ReadError::Failed(m) => assert!(m.starts_with("FindAll: "), "{m}"),
            other => panic!("Failed でない: {other:?}"),
        }
    }

    /// 読みの失敗を UIA の層の誤りに写すとき、種類と文を保つ (D-110)
    #[test]
    fn uia_error_from_read_error_keeps_kind() {
        assert_eq!(
            UiaError::from(ReadError::Failed("f".into())),
            UiaError::Failed("f".into())
        );
        assert_eq!(
            UiaError::from(ReadError::TimedOut("t".into())),
            UiaError::TimedOut("t".into())
        );
    }

    // 以下の run_bounded のテストは COM に触れない閉包だけを渡す (D-104)。各テストは自分の数を使う

    /// すぐ返る値と閉包の Err はそのまま返り、どちらの後も数が 0 に戻る
    #[test]
    fn run_bounded_returns_value_and_error_and_releases_count() {
        static C: AtomicUsize = AtomicUsize::new(0);
        let r = run_bounded("t-ok", Duration::from_secs(5), &C, 4, || Ok(7));
        assert_eq!(r, Ok(7));
        assert_eq!(C.load(Ordering::SeqCst), 0);
        let r: Result<(), UiaError> = run_bounded("t-err", Duration::from_secs(5), &C, 4, || {
            Err(UiaError::Failed("x".into()))
        });
        assert_eq!(r, Err(UiaError::Failed("x".into())));
        assert_eq!(C.load(Ordering::SeqCst), 0);
    }

    /// 上限より長く眠る閉包は上限の近くで時間切れになり、閉包が終わった後に数が 0 に戻る (実の時計なので範囲で見る)
    #[test]
    fn run_bounded_times_out_and_releases_count_when_thread_ends() {
        static C: AtomicUsize = AtomicUsize::new(0);
        let start = std::time::Instant::now();
        let r = run_bounded("t-slow", Duration::from_millis(100), &C, 4, || {
            std::thread::sleep(Duration::from_secs(3));
            Ok(())
        });
        let elapsed = start.elapsed();
        let Err(UiaError::TimedOut(m)) = r else {
            panic!("時間切れでない: {r:?}");
        };
        assert!(m.contains("時間切れ") && m.contains("0.1"), "{m}");
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(2),
            "{elapsed:?}"
        );
        assert_eq!(
            C.load(Ordering::SeqCst),
            1,
            "切り離したスレッドはまだ数に入る"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while C.load(Ordering::SeqCst) != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(C.load(Ordering::SeqCst), 0);
    }

    /// panic する閉包は「異常終了」の Failed で、数が 0 に戻る
    #[test]
    fn run_bounded_reports_panic_and_releases_count() {
        static C: AtomicUsize = AtomicUsize::new(0);
        let r: Result<(), UiaError> = run_bounded("t-panic", Duration::from_secs(5), &C, 4, || {
            panic!("閉包の panic (テストの意図どおり)")
        });
        let Err(UiaError::Failed(m)) = r else {
            panic!("Failed でない: {r:?}");
        };
        assert!(m.contains("異常終了"), "{m}");
        assert_eq!(C.load(Ordering::SeqCst), 0);
    }

    /// 数が上限に達していれば閉包を呼ばずに TimedOut (起動し直す案内つき) を返し、数は変わらない
    #[test]
    fn run_bounded_refuses_when_inflight_reaches_max() {
        static C: AtomicUsize = AtomicUsize::new(2);
        static CALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let r = run_bounded("t-full", Duration::from_secs(5), &C, 2, || {
            CALLED.store(true, Ordering::SeqCst);
            Ok(())
        });
        let Err(UiaError::TimedOut(m)) = r else {
            panic!("TimedOut でない: {r:?}");
        };
        assert!(m.contains("起動し直す"), "{m}");
        assert!(!CALLED.load(Ordering::SeqCst));
        assert_eq!(C.load(Ordering::SeqCst), 2);
    }

    /// 途中の値を渡した後は、上限に達しても panic しても途中の値を返し、閉包が返ればその値を返す。渡していなければ
    /// 今までどおり TimedOut と Failed (D-246)。眠る閉包は `release` が落ちるまで待つ形で、テストの後に残さない
    #[test]
    fn bounded_read_returns_early_value_when_rest_hangs() {
        static C: AtomicUsize = AtomicUsize::new(0);
        const SHORT: Duration = Duration::from_millis(200);
        const LONG: Duration = Duration::from_secs(5);
        for send_early in [true, false] {
            let (release, hold) = mpsc::channel::<()>();
            let r = run_bounded_with_early("t-early-hang", SHORT, &C, 4, move |early| {
                if send_early {
                    early(1);
                }
                let _ = hold.recv();
                Ok(2)
            });
            assert_eq!(C.load(Ordering::SeqCst), 1, "閉包がまだ待っていない");
            drop(release);
            let deadline = Instant::now() + LONG;
            while C.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(C.load(Ordering::SeqCst), 0);
            if send_early {
                assert_eq!(r, Ok(1));
            } else {
                assert!(matches!(r, Err(UiaError::TimedOut(_))), "{r:?}");
            }

            let r: Result<i32, UiaError> =
                run_bounded_with_early("t-early-panic", LONG, &C, 4, move |early| {
                    if send_early {
                        early(1);
                    }
                    panic!("閉包の panic (テストの意図どおり)")
                });
            if send_early {
                assert_eq!(r, Ok(1));
            } else {
                assert!(matches!(r, Err(UiaError::Failed(_))), "{r:?}");
            }
        }
        let r = run_bounded_with_early("t-early-done", LONG, &C, 4, |early| {
            early(1);
            Ok(2)
        });
        assert_eq!(r, Ok(2));
        assert_eq!(C.load(Ordering::SeqCst), 0);
    }

    /// 種類などは、頼まれていて、縮めた待ちが効き、IsPassword が UIA の時間切れでなく、他に終わっていない判定の
    /// スレッドが無いときだけ読む (D-246)。IsPassword の他の失敗では読む
    #[test]
    fn describe_only_when_password_read_did_not_time_out() {
        let timed_out =
            |r: Result<bool, HRESULT>| password_timed_out(raw(None, Some(r)).is_password.as_ref());
        assert!(describe_now(true, true, timed_out(Ok(false)), 0));
        assert!(describe_now(true, true, timed_out(Err(E_FAIL)), 0));
        assert!(!describe_now(false, true, timed_out(Ok(false)), 0));
        assert!(!describe_now(true, false, timed_out(Ok(false)), 0));
        for t in timeout_codes() {
            assert!(!describe_now(true, true, timed_out(Err(t)), 0), "{t}");
        }
        assert!(!describe_now(true, true, timed_out(Ok(false)), 1));
    }

    /// 要素と木の組は UIA_READ_LIMIT と UIA_READ_INFLIGHT を使う (D-104)
    #[test]
    fn read_bounds_use_read_limit_and_count() {
        let b = read_bounds("x");
        assert_eq!(b.name, "x");
        assert_eq!(b.limit, UIA_READ_LIMIT);
        assert_eq!(UIA_READ_LIMIT, Duration::from_secs(30));
        assert!(std::ptr::eq(b.inflight, &UIA_READ_INFLIGHT));
    }

    /// 不正な UTF-16 を含む BSTR は、落ちずに読めた分と U+FFFD になる (D-236)
    #[test]
    fn bstr_text_replaces_invalid_utf16() {
        assert_eq!(
            bstr_text(&BSTR::from_wide(&[0x41, 0xD800, 0x42])),
            "A\u{FFFD}B"
        );
        assert_eq!(bstr_text(&BSTR::from("日本語")), "日本語");
        assert_eq!(bstr_text(&BSTR::new()), "");
    }

    /// UIA 自身の時間切れの HRESULT だけを時間切れと見る (D-104)
    #[test]
    fn is_uia_timeout_matches_only_uia_timeout() {
        assert!(is_uia_timeout(HRESULT(UIA_E_TIMEOUT as i32)));
        assert!(is_uia_timeout(ERROR_TIMEOUT.to_hresult()));
        // 字面の値でも見る (定数や変換が変わっても、時間切れとみなす値は変えない。D-236)
        assert!(is_uia_timeout(HRESULT(0x8013_1505_u32 as i32)));
        assert!(is_uia_timeout(HRESULT(0x8007_05B4_u32 as i32)));
        assert!(!is_uia_timeout(E_FAIL));
        assert!(!is_uia_timeout(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)));
        assert!(!is_uia_timeout(S_OK));
    }

    /// フォーカスの判定は要素と木とは別の数と、自分の上限と名前を使う (D-104、本人の決定)
    #[test]
    fn focus_and_read_bounds_use_separate_counts() {
        let f = focus_bounds();
        assert!(!std::ptr::eq(read_bounds("x").inflight, f.inflight));
        assert!(std::ptr::eq(f.inflight, &UIA_FOCUS_INFLIGHT));
        assert_eq!(f.limit, FOCUS_READ_LIMIT);
        assert_eq!(f.name, "ai-cu-uia-focus");
    }

    /// 生の読みを組む (COM なし)。`focused` が Some なら GetFocusedElement の Err の HRESULT、`is_password` は
    /// CurrentIsPassword の結果
    fn raw(focused: Option<HRESULT>, is_password: Option<Result<bool, HRESULT>>) -> FocusRaw {
        FocusRaw {
            short_timeouts: true,
            focused: ProbeCall {
                code: focused.map(|h| h.0),
                ms: 3,
            },
            is_password: is_password.map(|r| PasswordRead {
                ms: 5,
                result: r.map_err(|h| h.0),
            }),
        }
    }

    /// 振り分けは D-104 の判定の挙動を写す (D-108)。S_OK の null は通し、2 つの時間切れは TimedOut、他の失敗は
    /// Failed。要素があれば IsPassword の値を返し、時間切れは TimedOut、他の Err と読みの無い形は通す
    #[test]
    fn classify_focus_matches_current_behavior() {
        let timeouts = [HRESULT(UIA_E_TIMEOUT as i32), ERROR_TIMEOUT.to_hresult()];
        assert_eq!(
            classify_focus(&raw(Some(S_OK), None), GET_FOCUSED_ELEMENT),
            Ok(None)
        );
        for t in timeouts {
            let Err(UiaError::TimedOut(m)) =
                classify_focus(&raw(Some(t), None), GET_FOCUSED_ELEMENT)
            else {
                panic!("GetFocusedElement の {t} が TimedOut でない");
            };
            assert!(
                m.contains("GetFocusedElement") && m.contains("時間切れ"),
                "{m}"
            );
        }
        let Err(UiaError::Failed(m)) =
            classify_focus(&raw(Some(E_FAIL), None), GET_FOCUSED_ELEMENT)
        else {
            panic!("GetFocusedElement の E_FAIL が Failed でない");
        };
        assert!(
            m.contains("GetFocusedElement") && m.contains("0x80004005"),
            "{m}"
        );
        // 系の文が空のときは HRESULT だけにし、末尾に空白を残さない (win32-reviewer の nit)
        assert_eq!(
            focus_failed_text(GET_FOCUSED_ELEMENT, E_FAIL, ""),
            "GetFocusedElement: 0x80004005"
        );
        assert_eq!(
            focus_failed_text(GET_FOCUSED_ELEMENT, E_FAIL, "Unspecified error"),
            "GetFocusedElement: 0x80004005 Unspecified error"
        );
        assert_eq!(
            classify_focus(&raw(None, Some(Ok(true))), GET_FOCUSED_ELEMENT),
            Ok(Some(true))
        );
        assert_eq!(
            classify_focus(&raw(None, Some(Ok(false))), GET_FOCUSED_ELEMENT),
            Ok(Some(false))
        );
        for t in timeouts {
            let Err(UiaError::TimedOut(m)) =
                classify_focus(&raw(None, Some(Err(t))), GET_FOCUSED_ELEMENT)
            else {
                panic!("CurrentIsPassword の {t} が TimedOut でない");
            };
            assert!(
                m.contains("CurrentIsPassword") && m.contains("時間切れ"),
                "{m}"
            );
        }
        let gone = HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32);
        assert_eq!(
            classify_focus(&raw(None, Some(Err(gone))), GET_FOCUSED_ELEMENT),
            Ok(None)
        );
        assert_eq!(
            classify_focus(&raw(None, Some(Err(E_FAIL))), GET_FOCUSED_ELEMENT),
            Ok(None)
        );
        assert_eq!(
            classify_focus(&raw(None, None), GET_FOCUSED_ELEMENT),
            Ok(None)
        );
    }

    /// 点の判定 (D-149) では、要素を取る呼び出しの失敗と時間切れの文に `ElementFromPoint` の名前が出て、
    /// `GetFocusedElement` は出ない。点の下に要素が無い (S_OK) のは通し、IsPassword の振り分けはフォーカスと同じ
    #[test]
    fn classify_point_failure_names_element_from_point() {
        let Err(UiaError::Failed(m)) = classify_focus(&raw(Some(E_FAIL), None), ELEMENT_FROM_POINT)
        else {
            panic!("ElementFromPoint の E_FAIL が Failed でない");
        };
        assert!(m.starts_with("ElementFromPoint: 0x80004005"), "{m}");
        assert!(!m.contains(GET_FOCUSED_ELEMENT), "{m}");
        for t in timeout_codes() {
            let Err(UiaError::TimedOut(m)) =
                classify_focus(&raw(Some(t), None), ELEMENT_FROM_POINT)
            else {
                panic!("ElementFromPoint の {t} が TimedOut でない");
            };
            assert_eq!(m, format!("ElementFromPoint が UIA の時間切れ ({t})"));
        }
        assert_eq!(
            classify_focus(&raw(Some(S_OK), None), ELEMENT_FROM_POINT),
            Ok(None)
        );
        assert_eq!(
            classify_focus(&raw(None, Some(Ok(true))), ELEMENT_FROM_POINT),
            Ok(Some(true))
        );
    }

    /// 計測の入口は上限 20 秒で、判定とも要素と木とも別の数を使う (D-108)
    #[test]
    fn probe_bounds_are_separate_from_focus_and_read() {
        let p = probe_bounds();
        assert_eq!(p.limit, Duration::from_secs(20));
        assert!(!std::ptr::eq(p.inflight, &UIA_FOCUS_INFLIGHT));
        assert!(!std::ptr::eq(p.inflight, &UIA_READ_INFLIGHT));
    }

    /// 判定の上限は UIA の待ち 3 回分 (接続 1 回と処理 2 回) より長い (D-104)
    #[test]
    fn focus_read_limit_covers_three_uia_waits() {
        assert!(FOCUS_READ_LIMIT > Duration::from_millis(3 * u64::from(FOCUS_TIMEOUT_MS)));
        assert_eq!(FOCUS_READ_LIMIT, Duration::from_secs(4));
    }

    /// 秒は末尾の 0 を出さずに書く
    #[test]
    fn secs_text_drops_trailing_zeros() {
        assert_eq!(secs_text(Duration::from_millis(100)), "0.1");
        assert_eq!(secs_text(Duration::from_millis(4000)), "4");
        assert_eq!(secs_text(Duration::from_secs(30)), "30");
        assert_eq!(secs_text(Duration::from_millis(1250)), "1.25");
    }
}
