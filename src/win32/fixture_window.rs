//! 実機テスト専用のフィクスチャウィンドウ (D-020)。一意なタイトルの最前面のポップアップで、
//! 受け取ったマウスとキーのメッセージを記録する。製品の経路からは使わない。
//!
//! IME はこのウィンドウに対して外す (`ImmAssociateContextEx`)。IME が有効だと、キーの押下が
//! `VK_PROCESSKEY` に化けて、送ったキーを検証できない。`open_with_ime` だけは外さず、IME のメッセージ
//! (`WM_IME_STARTCOMPOSITION` など) も記録する (IME がオンのときの `type` の測定用。D-133)。
//!
//! `open_with_controls` は BUTTON と読み取り専用の EDIT を子に持つ (UIA の実機テスト用。子のメッセージは
//! 記録しない。D-088。子の題名は `set_child_text` で書き換えられる。D-169)。`open_with_password` は `ES_PASSWORD` の EDIT を 1 つ子に持つ (D-090)。`open` は子を持たない。
//!
//! `open_with_title_bar` は OS のタイトルバー (`WS_CAPTION`) があって子の無い窓を作る (窓の枠だけの UIA の木の実機テスト用。D-228)。
//!
//! `open_dpi_unaware` は窓を DPI 非対応で作る (DPI 非対応の窓の大きさの読みと `resize` の実機テスト用。D-150)。
//!
//! `set_hide_on_close(true)` にしたフィクスチャは、`WM_CLOSE` で壊れず隠れるだけになる (トレイに入るアプリを模す。D-096)。
//!
//! `set_keydown_delay(Some(dur))` にしたフィクスチャは、キーの押下 (`WM_KEYDOWN`・`WM_SYSKEYDOWN`) を記録した後に窓の
//! スレッドを `dur` だけ眠らせ、後に続く入力を入力の列に残す (打った直後の close が配られていない打鍵を追い越さないかの
//! 実機テスト用。D-174)。
//!
//! `set_end_session(Some(plan))` にしたフィクスチャは、サインアウトの知らせに計画どおりに答えて記録する。知らせの処理の
//! 中でプロセスごと終わる計画もある (`end_session` の実機テスト用。D-252)。
//!
//! `stall` は窓のスレッドを一時的に眠らせ、メッセージを汲まない自プロセスの窓を作る (D-105)。
//! 別のスレッドから眠らせるときは `staller` の値 (`FixtureStaller`) を渡す (D-108)。
//!
//! `open_with_scroll_box` は `open_with_clipped` と同じ子を持ち、入れ物がホイールを受けると中のボタンが縦に動く
//! (`until` つきの scroll の実機テスト用。D-255)。
//!
//! `button_clicks` は子のボタンが押された数を返し、`set_child_enabled` は子を無効にする (`background_click` の実機テスト用。
//! D-260)。
//!
//! `nc_activations` は題名の帯の活性の知らせ (`WM_NCACTIVATE`) を受けた順に返す (`flash` の実機テスト用。D-264)。
//!
//! `set_region` はフィクスチャに窓のリージョン (`SetWindowRgn`) を付け外しする (撮影の覆いの判定の実機テスト用。D-112)。
//!
//! `open_with_caption` は窓の上端の帯 (`FIXTURE_CAPTION_HEIGHT`) を `WM_NCHITTEST` で `HTCAPTION` にして、タイトルバーの
//! 代わりに窓を動かせるようにする (drag の途中のガードの実機テスト用。D-132)。
//!
//! 修飾キーつきのクリックの実機テスト用に、左ボタンの押下の時点の修飾キーの状態、キーの離し、`SC_KEYMENU` を記録する。
//! `SC_KEYMENU` は既定の処理に渡さず捨てる (メニューのモードに残らないように。D-137)。
//!
//! `clip_cursor_for_test` はカーソルの動く範囲 (`ClipCursor`) をフィクスチャの中に数秒だけ掛ける (ClipCursor の範囲の
//! 外の点を断るガードの実機テスト用。`ClipCursorGuard` の `Drop` と見張りのスレッドで必ず外す。D-151)。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SetLastError, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOW, ClientToScreen, CreateEllipticRgn, CreateRectRgn, CreateSolidBrush,
    DeleteObject, EndPaint, FillRect, HBRUSH, HGDIOBJ, HRGN, PAINTSTRUCT, SetWindowRgn,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_UNAWARE, DPI_AWARENESS_UNAWARE, GetAwarenessFromDpiAwarenessContext,
    GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::Ime::{
    GCS_COMPSTR, GCS_RESULTSTR, ImmAssociateContextEx, ImmGetContext, ImmGetOpenStatus,
    ImmReleaseContext, ImmSetOpenStatus,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, BS_PUSHBUTTON, CS_DBLCLKS, ClipCursor, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_MULTILINE, ES_PASSWORD, ES_READONLY,
    GetClientRect, GetDlgItem, GetMessageW, GetWindowRect, GetWindowThreadProcessId, HMENU,
    HTCAPTION, IDC_ARROW, IsHungAppWindow, IsWindowVisible, LoadCursorW, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, SC_KEYMENU, SMTO_ABORTIFHUNG, SW_HIDE, SW_MAXIMIZE,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SendMessageW,
    SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, ShowWindowAsync,
    TranslateMessage, WHEEL_DELTA, WINDOW_STYLE, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_ENDSESSION, WM_ERASEBKGND, WM_GETTEXT, WM_GETTEXTLENGTH, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCHITTEST,
    WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTEXT, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
    WS_VISIBLE,
};

use crate::geometry::{Point, Rect};
use crate::script::Button;
use crate::win32::window::MK_LBUTTON;

/// フィクスチャの塗りの色 (撮影のテストで照合する)
pub const FIXTURE_RGB: (u8, u8, u8) = (0x22, 0x88, 0xDD);

/// 子つきのフィクスチャ (`open_with_controls`) の子のボタンの題名 (UIA の名前になる。D-088)
pub const FIXTURE_BUTTON_TEXT: &str = "ai-cu fixture button";
/// 子つきのフィクスチャ (`open_with_controls`) の子のボタンのコントロール ID (D-088)
pub const FIXTURE_BUTTON_ID: i32 = 101;
/// 子つきのフィクスチャ (`open_with_controls`) の子のエディットの本文。CRLF の改行と日本語を含む 2 行 (D-088)
pub const FIXTURE_EDIT_TEXT: &str = "一行目 fixture\r\n二行目 テキスト";
/// 子つきのフィクスチャ (`open_with_controls`) の子のエディットのコントロール ID (D-088)
pub const FIXTURE_EDIT_ID: i32 = 102;
/// 子つきのフィクスチャ (`open_with_controls`) の子のボタンの位置と大きさ。クライアント座標 (D-088)
pub const FIXTURE_BUTTON_RECT: Rect = Rect::new(10, 10, 200, 32);
/// 子つきのフィクスチャ (`open_with_controls`) の子のエディットの位置と大きさ。クライアント座標 (D-088)
pub const FIXTURE_EDIT_RECT: Rect = Rect::new(10, 52, 300, 80);
/// パスワード欄つきのフィクスチャ (`open_with_password`) の子の `ES_PASSWORD` のエディットの初期の文字列 (D-090)
pub const FIXTURE_PASSWORD_TEXT: &str = "ai-cu-secret";
/// パスワード欄つきのフィクスチャ (`open_with_password`) の子のエディットのコントロール ID (D-090)
pub const FIXTURE_PASSWORD_ID: i32 = 103;
/// パスワード欄つきのフィクスチャ (`open_with_password`) の子のエディットの位置と大きさ。クライアント座標 (D-090)。
/// 右と下に親の空いた所を残す (フォーカスを親に戻すクリックの先)
pub const FIXTURE_PASSWORD_RECT: Rect = Rect::new(10, 10, 300, 28);
/// 帯つきのフィクスチャ (`open_with_caption`) の帯の高さ。窓の上端 (`GetWindowRect`) からのピクセル数 (D-132)
pub const FIXTURE_CAPTION_HEIGHT: i32 = 40;
/// `FixtureEvent::ImeComposition` の `flags` の、未確定の文字列が変わった印 (`GCS_COMPSTR`。D-133)
pub const FIXTURE_GCS_COMPSTR: u32 = GCS_COMPSTR;
/// `FixtureEvent::ImeComposition` の `flags` の、確定した文字列がある印 (`GCS_RESULTSTR`。D-133)
pub const FIXTURE_GCS_RESULTSTR: u32 = GCS_RESULTSTR;
/// `FixtureWindow::end_session_seen` の、終わるか終わらないかの知らせの番号 (`WM_ENDSESSION`。D-252)
pub const FIXTURE_WM_ENDSESSION: u32 = WM_ENDSESSION;
/// 切られた子つきのフィクスチャ (`open_with_clipped`) の入れ物 (専用のクラスの子の窓) の位置と大きさ。
/// 親のクライアント座標 (D-176)
pub const FIXTURE_CLIP_BOX_RECT: Rect = Rect::new(10, 10, 300, 100);
/// 切られた子つきのフィクスチャの入れ物のコントロール ID (D-176)
pub const FIXTURE_CLIP_BOX_ID: i32 = 104;
/// 切られた子つきのフィクスチャの、入れ物に収まったボタンの位置と大きさ。入れ物のクライアント座標 (D-176)
pub const FIXTURE_CLIP_VISIBLE_RECT: Rect = Rect::new(10, 10, 120, 30);
/// 切られた子つきのフィクスチャの、収まったボタンのコントロール ID (D-176)
pub const FIXTURE_CLIP_VISIBLE_ID: i32 = 105;
/// 切られた子つきのフィクスチャの、入れ物の外に丸ごと出たボタン (見えている画素は無い) の位置と大きさ。入れ物の
/// クライアント座標で、中心の y が入れ物の高さ 100 の外 (親のクライアント領域の中) にある (D-176)
pub const FIXTURE_CLIP_HIDDEN_RECT: Rect = Rect::new(10, 150, 120, 30);
/// 切られた子つきのフィクスチャの、はみ出したボタンのコントロール ID (D-176)
pub const FIXTURE_CLIP_HIDDEN_ID: i32 = 106;
/// 収まったボタンの題名 (UIA の名前になる)。tree の印の断言が題名で空振りしないよう、clipped の語を入れない (D-176)
pub const FIXTURE_CLIP_VISIBLE_TEXT: &str = "ai-cu fixture visible";
/// はみ出したボタンの題名 (UIA の名前になる)。clipped の語を入れないのは収まったボタンと同じ (D-176)
pub const FIXTURE_CLIP_HIDDEN_TEXT: &str = "ai-cu fixture hidden";
/// 動く入れ物つきのフィクスチャ (`open_with_scroll_box`) の、1 ノッチで中のボタンが動く長さ (ピクセル)。下に回すと上へ
/// 動く (D-255)
pub const FIXTURE_SCROLL_STEP_PX: i32 = 40;

const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

/// `FixtureWindow::set_region` で付ける窓のリージョン (D-112 の実機テスト用)。`Clear` は外す、`Rect` は窓の左上
/// (`GetWindowRect`) を原点にした矩形、`Ellipse` は窓全体に内接する楕円 (矩形でない形。COMPLEXREGION になる)
#[derive(Debug, Clone, Copy)]
pub enum FixtureRegion {
    Clear,
    Rect(Rect),
    Ellipse,
}

/// 受け取ったメッセージ。座標はクライアント座標。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixtureEvent {
    ButtonDown {
        button: Button,
        x: i32,
        y: i32,
    },
    ButtonUp {
        button: Button,
        x: i32,
        y: i32,
    },
    DoubleClick {
        x: i32,
        y: i32,
    },
    /// 左ボタンを押したままの移動
    DragMove {
        x: i32,
        y: i32,
    },
    Wheel {
        delta: i32,
    },
    KeyDown {
        vk: u16,
    },
    /// 直前も押されていた印の立った押下 (`WM_KEYDOWN` / `WM_SYSKEYDOWN` の lParam)。その `KeyDown` の直前に記録する。
    /// `count` は 1 つのメッセージにまとめられた押下の数。受け手が遅いと OS がまとめるので、送った数と比べるときは
    /// 件数でなく `count` の合計を見る (`key_repeat` の実機テスト用。D-256)
    AutoRepeat {
        vk: u16,
        count: u16,
    },
    Char {
        unit: u16,
    },
    /// `WM_IME_STARTCOMPOSITION`。IME を外さないフィクスチャ (`open_with_ime`) にだけ届く (D-133)
    ImeStart,
    /// `WM_IME_COMPOSITION`。`flags` は `lparam` の下位 32 ビット (`GCS_*`) (D-133)
    ImeComposition {
        flags: u32,
    },
    /// `WM_IME_ENDCOMPOSITION` (D-133)
    ImeEnd,
    /// `WM_LBUTTONDOWN` の時点で押されていた修飾キー (`GetKeyState`)。どれかが押されていたときだけ、その
    /// `ButtonDown` の直前に記録する (修飾キーつきのクリックの実機テスト用。D-137)
    Modifiers {
        ctrl: bool,
        shift: bool,
        alt: bool,
    },
    /// `WM_KEYUP` / `WM_SYSKEYUP` (D-137)
    KeyUp {
        vk: u16,
    },
    /// `WM_SYSCOMMAND` の `SC_KEYMENU` (Alt を押して離したときなどのメニューに入る合図)。既定の処理に渡さず捨てる
    /// (フィクスチャがメニューのモードに残らないように。D-137)
    KeyMenu,
}

static EVENTS: Mutex<Vec<(usize, FixtureEvent)>> = Mutex::new(Vec::new());

fn record(hwnd: HWND, e: FixtureEvent) {
    if let Ok(mut v) = EVENTS.lock() {
        v.push((hwnd as usize, e));
    }
}

/// `WM_CLOSE` を受けても壊さず隠すだけにするフィクスチャのハンドル (`set_hide_on_close`。D-096)
static HIDE_ON_CLOSE: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// `hwnd` が `WM_CLOSE` で隠れるだけのフィクスチャか。lock が毒されていても中身を読む (`set_hide_on_close` と同じ。
/// Drop は WM_CLOSE を置く前に必ず一覧から外すので、毒されていても join が返らなくなることはない)
fn hides_on_close(hwnd: HWND) -> bool {
    HIDE_ON_CLOSE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&(hwnd as usize))
}

/// キーの押下を記録した後に窓のスレッドを眠らせるフィクスチャのハンドルと眠る長さ (`set_keydown_delay`。D-174)
static KEYDOWN_DELAY: Mutex<Vec<(usize, Duration)>> = Mutex::new(Vec::new());

/// `hwnd` のキーの押下の後に眠る長さ。lock が毒されていても中身を読む (`hides_on_close` と同じ。窓の手続きの中で
/// panic させない)。眠る間は lock を持たないように、値を写して返す
fn keydown_delay(hwnd: HWND) -> Option<Duration> {
    KEYDOWN_DELAY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(h, _)| *h == hwnd as usize)
        .map(|(_, d)| *d)
}

/// キーの押下の後に実際に眠った回数をフィクスチャのハンドルごとに数える (`keydown_sleeps`。D-174)。
/// `WM_DESTROY` では外さない (閉じた後にテストが読む)。`set_keydown_delay` が 0 に戻し、Drop が外す
static KEYDOWN_SLEEPS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// `hwnd` の眠った回数を 1 足す。lock が毒されていても中身を使う (窓の手続きの中で panic させない)
fn count_keydown_sleep(hwnd: HWND) {
    let mut v = KEYDOWN_SLEEPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, n)) = v.iter_mut().find(|(h, _)| *h == hwnd as usize) {
        *n += 1;
    } else {
        v.push((hwnd as usize, 1));
    }
}

/// 子のボタンが押された数をフィクスチャのハンドルごとに数える (`button_clicks`。D-260)。`FixtureEvent` には入れない
/// (子のボタンを押す既にあるテストの記録を変えない)。Drop が外す
static BUTTON_CLICKS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// `BUTTON_CLICKS` を取る。毒されていても中身を使う (`stalled` と同じ。窓の手続きの中で panic させない)
fn button_click_counts() -> MutexGuard<'static, Vec<(usize, usize)>> {
    BUTTON_CLICKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `WM_COMMAND` が子のボタンの押下の知らせ (`BN_CLICKED`) なら、`hwnd` の数を 1 足す (D-260)。`BN_CLICKED` は 0 で、
/// メニューの `WM_COMMAND` も上位の語が 0 なので、`lparam` (知らせた子の窓。メニューなら 0) も見る
fn count_button_click(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    if ((wparam >> 16) & 0xFFFF) as u32 != BN_CLICKED || lparam == 0 {
        return;
    }
    let mut v = button_click_counts();
    if let Some((_, n)) = v.iter_mut().find(|(h, _)| *h == hwnd as usize) {
        *n += 1;
    } else {
        v.push((hwnd as usize, 1));
    }
}

/// `hwnd` の子のボタンが押された数 (D-260)
fn button_clicks_of(hwnd: usize) -> usize {
    button_click_counts()
        .iter()
        .find(|(h, _)| *h == hwnd)
        .map_or(0, |(_, n)| *n)
}

/// 題名の帯の活性の知らせ (`WM_NCACTIVATE`) の wParam (真なら活性) を、受けた順にフィクスチャのハンドルつきで記録する
/// (`nc_activations`。D-264)。窓を開くときや前面が移るときにも届くので、`FixtureEvent` には入れない (記録が空なのを
/// 確かめる既にあるテストを変えない)。Drop が外す
static NC_ACTIVATIONS: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());

/// `NC_ACTIVATIONS` を取る。毒されていても中身を使う (`stalled` と同じ。窓の手続きの中で panic させない)
fn nc_activation_log() -> MutexGuard<'static, Vec<(usize, bool)>> {
    NC_ACTIVATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `hwnd` が受けた `WM_NCACTIVATE` を記録する (D-264)
fn record_nc_activation(hwnd: HWND, wparam: WPARAM) {
    nc_activation_log().push((hwnd as usize, wparam != 0));
}

/// `hwnd` が受けた活性の知らせ。受けた順 (D-264)
fn nc_activations_of(hwnd: usize) -> Vec<bool> {
    nc_activation_log()
        .iter()
        .filter(|(h, _)| *h == hwnd)
        .map(|(_, active)| *active)
        .collect()
}

/// `hwnd` の活性の知らせの記録だけを消す (D-264)
fn forget_nc_activations(hwnd: usize) {
    nc_activation_log().retain(|(h, _)| *h != hwnd);
}

/// サインアウトの知らせへの答え方 (`FixtureWindow::set_end_session`。D-252)
#[derive(Debug, Clone, Copy)]
pub struct EndSessionPlan {
    /// 問い合わせ (`WM_QUERYENDSESSION`) に同意するか
    pub agree: bool,
    /// あれば、「終わる」の知らせ (`WM_ENDSESSION`、wParam 1) の処理の中で、この長さだけ眠ってから、この終了コードで
    /// プロセスごと終わる。テストのプロセス自身の窓には付けない (テストごと終わる)
    pub exit: Option<(Duration, u32)>,
}

/// サインアウトの知らせに計画で答えるフィクスチャと、受けた記録 (`set_end_session`、`end_session_seen`。D-252)
struct EndSessionEntry {
    hwnd: usize,
    plan: EndSessionPlan,
    /// (メッセージの番号, wParam)。受けた順
    seen: Vec<(u32, usize)>,
}

static END_SESSION: Mutex<Vec<EndSessionEntry>> = Mutex::new(Vec::new());

/// `END_SESSION` を取る。毒されていても中身を使う (`stalled` と同じ。窓の手続きの中で panic させない)
fn end_session_entries() -> MutexGuard<'static, Vec<EndSessionEntry>> {
    END_SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `hwnd` の計画を付け替える (`None` なら外す)。前の計画の記録は消える
fn plan_end_session(hwnd: usize, plan: Option<EndSessionPlan>) {
    let mut v = end_session_entries();
    v.retain(|e| e.hwnd != hwnd);
    if let Some(plan) = plan {
        v.push(EndSessionEntry {
            hwnd,
            plan,
            seen: Vec::new(),
        });
    }
}

/// 窓が壊れたときに、プロセスごと終わる計画だけを外す (ハンドルが再利用されても、別の窓がプロセスを終わらせない。
/// 受けた記録は残す。D-252)
fn disarm_end_session(hwnd: usize) {
    for e in end_session_entries().iter_mut().filter(|e| e.hwnd == hwnd) {
        e.plan.exit = None;
    }
}

/// `hwnd` が受けたサインアウトの知らせを記録し、計画を返す。計画の無い窓なら、記録せずに `None`。
/// 眠る間も終わる間も lock を持たないように、計画を写して返す
fn receive_end_session(hwnd: HWND, msg: u32, wparam: WPARAM) -> Option<EndSessionPlan> {
    let mut v = end_session_entries();
    let entry = v.iter_mut().find(|e| e.hwnd == hwnd as usize)?;
    entry.seen.push((msg, wparam));
    Some(entry.plan)
}

/// フィクスチャの窓のスレッドを `wparam` ミリ秒だけ眠らせる自前のメッセージ (`stall`。D-105 の実機テスト用)。
/// 枠の窓 (`overlay.rs`) が使う `WM_APP + 1..=3` と重ならない値にする (クラスは別だが、grep で見分けやすくする)
const WM_FIXTURE_STALL: u32 = WM_APP + 0x10;

/// フィクスチャの IME を窓のスレッドで開け閉めする自前のメッセージ (`set_ime_open`。D-133)。`wparam` が非 0 なら開く。
/// 読み戻した状態 (1 か 0) を返し、入力コンテキストが無ければ -1 を返す
const WM_FIXTURE_IME_OPEN: u32 = WM_APP + 0x11;

/// `WM_FIXTURE_STALL` で眠っている間のフィクスチャのハンドル (`stall`、`is_stalled`。D-105)
static STALLED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// `STALLED` を取る。毒されていても中身を使う (`HIDE_ON_CLOSE` と同じ。窓の手続きは `extern "system"` なので、
/// 中で panic すると巻き戻らずにプロセスごと止まる)
fn stalled() -> std::sync::MutexGuard<'static, Vec<usize>> {
    STALLED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 帯つきのフィクスチャのハンドル (`open_with_caption`。D-132)。`WM_DESTROY` で外す
static CAPTION_WINDOWS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// `CAPTION_WINDOWS` を取る。毒されていても中身を使う (`stalled` と同じ。窓の手続きの中で panic させない)
fn caption_windows() -> MutexGuard<'static, Vec<usize>> {
    CAPTION_WINDOWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// ホイールで中のボタンが動く入れ物 (`open_with_scroll_box`。D-255)
struct ScrollBox {
    /// 入れ物の窓のハンドル
    container: usize,
    /// ホイールの記録を付ける先 (フィクスチャの窓のハンドル)
    parent: usize,
    /// 中のボタンの、作った位置からの縦のずれ (ピクセル。負なら上)
    offset: i32,
}

/// 動く入れ物の一覧。`WM_DESTROY` で外す (ハンドルが再利用されても別の窓の子を動かさない)
static SCROLL_BOXES: Mutex<Vec<ScrollBox>> = Mutex::new(Vec::new());

/// `SCROLL_BOXES` を取る。毒されていても中身を使う (`stalled` と同じ。窓の手続きの中で panic させない)
fn scroll_boxes() -> MutexGuard<'static, Vec<ScrollBox>> {
    SCROLL_BOXES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// ホイールの回転量 `delta` (1 ノッチは `WHEEL_DELTA`。下に回すと負) で、中のボタンが縦に動く長さ (負なら上。D-255)
fn scroll_step_px(delta: i32) -> i32 {
    delta.saturating_mul(FIXTURE_SCROLL_STEP_PX) / WHEEL_DELTA as i32
}

/// 入れ物 `container` のずれを `delta` の分だけ進め、(親のハンドル, 進めた後のずれ) を返す。動く入れ物でなければ何も
/// せず `None`。子を動かす間は lock を持たないように、値を写して返す (D-255)
fn advance_scroll_box(container: usize, delta: i32) -> Option<(usize, i32)> {
    let mut v = scroll_boxes();
    let b = v.iter_mut().find(|b| b.container == container)?;
    b.offset = b.offset.saturating_add(scroll_step_px(delta));
    Some((b.parent, b.offset))
}

/// 入れ物の子のボタン 2 つを、作った位置から縦に `offset` ずらした所に置く (D-255)。入れ物を作ったスレッドから呼ぶ
fn place_clip_buttons(container: HWND, offset: i32) {
    for (rect, id) in [
        (FIXTURE_CLIP_VISIBLE_RECT, FIXTURE_CLIP_VISIBLE_ID),
        (FIXTURE_CLIP_HIDDEN_RECT, FIXTURE_CLIP_HIDDEN_ID),
    ] {
        // SAFETY: このスレッドが作った入れ物の窓のハンドルと整数の ID を渡すだけ。無ければ null が返り、メモリは参照しない。
        let child = unsafe { GetDlgItem(container, id) };
        if child.is_null() {
            continue;
        }
        // SAFETY: child は上で得た、このスレッドが作った子の窓。位置だけを変え (大きさ、Z 順、前面はフラグで変えない)、
        //         整数を渡すだけでメモリは参照しない。失敗しても次のホイールで正しい位置に置き直される。
        unsafe {
            SetWindowPos(
                child,
                std::ptr::null_mut(),
                rect.x,
                rect.y.saturating_add(offset),
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
}

/// 入れ物の窓の手続き (`register_box_class`)。動く入れ物 (`SCROLL_BOXES`) に届いたホイールだけを自分で処理し、
/// 残りは既定の処理に渡す (動かない入れ物のホイールも。既定の処理が親へ回す。D-176、D-255)
unsafe extern "system" fn box_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEWHEEL => {
            let delta = wheel_delta(wparam);
            if let Some((parent, offset)) = advance_scroll_box(hwnd as usize, delta) {
                // 先に動かす: 記録が見えたときには、子の移動も済んでいる
                place_clip_buttons(hwnd, offset);
                record(parent as HWND, FixtureEvent::Wheel { delta });
                // 既定の処理に渡すと親にも届き、同じ 1 ノッチが 2 回記録される
                return 0;
            }
        }
        WM_DESTROY => scroll_boxes().retain(|b| b.container != hwnd as usize),
        _ => {}
    }
    // SAFETY: ウィンドウプロシージャが受け取った引数をそのまま既定の処理に渡す。
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// `WM_MOUSEWHEEL` の `wparam` の上位の語 (符号つきの回転量)
fn wheel_delta(wparam: WPARAM) -> i32 {
    i32::from(((wparam >> 16) & 0xFFFF) as u16 as i16)
}

/// 画面座標の `y` が、上端が `window_top` の窓の帯の中か (D-132)。窓より上の点は帯に数えない
/// (マウスを捕まえている間は、窓の外の点でも `WM_NCHITTEST` が窓に届く)
fn in_caption_band(y: i32, window_top: i32) -> bool {
    (0..FIXTURE_CAPTION_HEIGHT).contains(&(y - window_top))
}

/// 座標は符号つきで読む (Microsoft Learn の WM_NCHITTEST の Remarks。複数モニターでは負になりうる)
fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as u16 as i16;
    let y = ((lparam >> 16) & 0xFFFF) as u16 as i16;
    (i32::from(x), i32::from(y))
}

/// `WM_KEYDOWN` / `WM_SYSKEYDOWN` の `lparam` が、直前も押されていた押下 (ビット 30) なら、まとめられた押下の数
/// (下位 16 ビット)。直前に離れていたら None (Microsoft Learn の WM_KEYDOWN と WM_SYSKEYDOWN。D-256)
fn auto_repeat_count(lparam: LPARAM) -> Option<u16> {
    (lparam & (1 << 30) != 0).then_some((lparam & 0xFFFF) as u16)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = lparam_xy(lparam);
    match msg {
        WM_LBUTTONDOWN => {
            // パスワード欄つき (`open_with_password`) だけ、親の空いた所のクリックでフォーカスを親に戻す
            // (既定の処理はクリックでフォーカスを動かさない。子つきと子なしの振る舞いは変えない。D-090)
            // SAFETY: このウィンドウプロシージャが受け取った、このスレッドの窓のハンドルと整数の ID を渡すだけ。
            //         子が無ければ null が返り、メモリは参照しない。
            if !unsafe { GetDlgItem(hwnd, FIXTURE_PASSWORD_ID) }.is_null() {
                // SAFETY: hwnd はこのスレッドが作った窓 (ウィンドウプロシージャは作ったスレッドで呼ばれる)。
                //         SetFocus はそのスレッドの窓にフォーカスを移すだけ。
                unsafe { SetFocus(hwnd) };
            }
            // 修飾キーつきのクリック (D-137) の測定: 修飾キーの状態を読む。GetKeyState が返すのは、このスレッドが
            // 読み終えたキーのメッセージまでの状態 (Microsoft Learn の GetKeyState の Remarks)。キーとマウスの
            // メッセージが同じスレッドのキューに順に積まれるときだけ、この押下の時点の状態と一致する。修飾キーの
            // メッセージはキーボードのフォーカスのスレッドに届くので、それが成り立つのはフィクスチャが前面のときだけ
            // (実機テストは前面にしてから送る)
            // SAFETY: 値の引数 (仮想キーコード) を 1 つ取り、このスレッドのキーの状態を返すだけ。書き込みは無い。
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0;
            // SAFETY: 上と同じ。
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
            // SAFETY: 上と同じ。
            let alt = unsafe { GetKeyState(i32::from(VK_MENU)) } < 0;
            if ctrl || shift || alt {
                record(hwnd, FixtureEvent::Modifiers { ctrl, shift, alt });
            }
            record(
                hwnd,
                FixtureEvent::ButtonDown {
                    button: Button::Left,
                    x,
                    y,
                },
            );
        }
        WM_LBUTTONUP => record(
            hwnd,
            FixtureEvent::ButtonUp {
                button: Button::Left,
                x,
                y,
            },
        ),
        WM_RBUTTONDOWN => record(
            hwnd,
            FixtureEvent::ButtonDown {
                button: Button::Right,
                x,
                y,
            },
        ),
        WM_RBUTTONUP => record(
            hwnd,
            FixtureEvent::ButtonUp {
                button: Button::Right,
                x,
                y,
            },
        ),
        WM_LBUTTONDBLCLK => record(hwnd, FixtureEvent::DoubleClick { x, y }),
        WM_MOUSEMOVE if wparam & MK_LBUTTON != 0 => record(hwnd, FixtureEvent::DragMove { x, y }),
        WM_MOUSEWHEEL => record(
            hwnd,
            FixtureEvent::Wheel {
                delta: wheel_delta(wparam),
            },
        ),
        // 眠りは記録の後 (`set_keydown_delay`。D-174)。TranslateMessage はメッセージループで既に呼ばれ、WM_CHAR は
        // 置かれている。眠る間は後に続く入力が入力の列に残る。眠りの後、置かれた WM_CHAR は後続の入力より先に、
        // 眠りの間に置かれた WM_CLOSE とは置かれた順に取り出される
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = (wparam & 0xFFFF) as u16;
            if let Some(count) = auto_repeat_count(lparam) {
                record(hwnd, FixtureEvent::AutoRepeat { vk, count });
            }
            record(hwnd, FixtureEvent::KeyDown { vk });
            if let Some(d) = keydown_delay(hwnd) {
                std::thread::sleep(d);
                count_keydown_sleep(hwnd);
            }
        }
        // 離しは先に既定の処理に渡し (Alt の離しでメニューに入るかは既定の処理が決め、SC_KEYMENU はその中で同期に
        // 送られてくる)、その後に記録する。KeyUp が見えた時点で、同期の KeyMenu は記録済みになる (D-137)
        WM_KEYUP | WM_SYSKEYUP => {
            // SAFETY: ウィンドウプロシージャが受け取った引数をそのまま既定の処理に渡す。
            let r = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            record(
                hwnd,
                FixtureEvent::KeyUp {
                    vk: (wparam & 0xFFFF) as u16,
                },
            );
            return r;
        }
        // 下位 4 ビットはシステムが使うので 0xFFF0 で落としてから比べる (Microsoft Learn の WM_SYSCOMMAND)。
        // SC_KEYMENU は記録して 0 を返し、既定の処理に渡さない。他の SC_ は下の既定の処理へ (D-137)
        WM_SYSCOMMAND if (wparam & 0xFFF0) as u32 == SC_KEYMENU => {
            record(hwnd, FixtureEvent::KeyMenu);
            return 0;
        }
        WM_CHAR => record(
            hwnd,
            FixtureEvent::Char {
                unit: (wparam & 0xFFFF) as u16,
            },
        ),
        // 数えるだけで、下の既定の処理に進む (D-260)
        WM_COMMAND => count_button_click(hwnd, wparam, lparam),
        // 記録するだけで、下の既定の処理に進む (帯の描き替えと活性の答えは既定の処理。D-264)
        WM_NCACTIVATE => record_nc_activation(hwnd, wparam),
        // IME のメッセージは記録だけして、下の既定の処理に進む (確定の文字を WM_CHAR にするのも既定の処理)。
        // IME を外したフィクスチャには届かない (D-133)
        WM_IME_STARTCOMPOSITION => record(hwnd, FixtureEvent::ImeStart),
        WM_IME_COMPOSITION => record(
            hwnd,
            FixtureEvent::ImeComposition {
                flags: lparam as u32,
            },
        ),
        WM_IME_ENDCOMPOSITION => record(hwnd, FixtureEvent::ImeEnd),
        WM_FIXTURE_IME_OPEN => {
            // SAFETY: このウィンドウプロシージャが受け取った、このスレッドの窓のハンドルを渡すだけ。
            //         入力コンテキストが無ければ null が返り、メモリは参照しない。
            let himc = unsafe { ImmGetContext(hwnd) };
            if himc.is_null() {
                return -1;
            }
            // SAFETY: himc は直前の ImmGetContext が返した非 null のコンテキストで、下の ImmReleaseContext まで有効。
            //         BOOL の値を渡すだけ。
            unsafe { ImmSetOpenStatus(himc, i32::from(wparam != 0)) };
            // SAFETY: himc は上と同じで、状態を読むだけ。
            let open = unsafe { ImmGetOpenStatus(himc) } != 0;
            // SAFETY: 同じ窓のハンドルと、その窓の ImmGetContext が返した himc を 1 回だけ返す。以後 himc は使わない。
            unsafe { ImmReleaseContext(hwnd, himc) };
            return LRESULT::from(open);
        }
        WM_FIXTURE_STALL => {
            // 印を立ててからロックを放して眠る (握ったまま眠ると `stall` / `is_stalled` の確認が眠りの終わりまで
            // 待たされる)。眠る間、このスレッドはメッセージを汲まない (D-105 の実機テスト用)
            stalled().push(hwnd as usize);
            std::thread::sleep(Duration::from_millis(wparam as u64));
            stalled().retain(|h| *h != hwnd as usize);
            return 0;
        }
        // 帯つきのフィクスチャだけ、帯の中をタイトルバーと答える。ここの lparam は画面座標で、掴んだ後の窓の移動は
        // 既定の処理 (DefWindowProc) に任せる。帯の外と読めないときは下の既定の処理に進む (D-132)
        WM_NCHITTEST if caption_windows().contains(&(hwnd as usize)) => {
            if let Ok(window) = screen_rect_of(hwnd)
                && in_caption_band(y, window.y)
            {
                return HTCAPTION as LRESULT;
            }
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: WM_PAINT の処理中に、このウィンドウのハンドルと書き込み可能な PAINTSTRUCT を渡す。
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_null() {
                let (r, g, b) = FIXTURE_RGB;
                let color = u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
                // SAFETY: COLORREF の値を渡すだけ。返されたブラシはこの下で削除する。
                let brush = unsafe { CreateSolidBrush(color) };
                if !brush.is_null() {
                    // SAFETY: hdc は BeginPaint が返した有効な DC、rcPaint は ps の中の有効な RECT、brush は有効。
                    unsafe { FillRect(hdc, &ps.rcPaint, brush) };
                    // SAFETY: 上で作ったブラシを 1 回だけ削除する。DC には選択していない。
                    unsafe { DeleteObject(brush as HGDIOBJ) };
                }
            }
            // SAFETY: 対応する BeginPaint に渡したのと同じ PAINTSTRUCT を渡す。
            unsafe { EndPaint(hwnd, &ps) };
            return 0;
        }
        // 計画を付けたフィクスチャだけが自分で答える。無ければ下の既定の処理に進む (問い合わせに同意し、終わらない。D-252)
        WM_QUERYENDSESSION | WM_ENDSESSION => {
            if let Some(plan) = receive_end_session(hwnd, msg, wparam) {
                if msg == WM_QUERYENDSESSION {
                    return LRESULT::from(plan.agree);
                }
                if wparam != 0
                    && let Some((delay, code)) = plan.exit
                {
                    std::thread::sleep(delay);
                    // 知らせの処理の中で保存して終わるアプリを模す。戻らずに終わるので、送った側には返りが無い。巻き戻しは
                    // 起きず、この時点で一覧の lock は持っていない
                    std::process::exit(code as i32);
                }
                return 0;
            }
        }
        WM_CLOSE if hides_on_close(hwnd) => {
            // トレイに入るアプリを模す: 壊さず隠すだけ (D-096)。一覧に無ければ下の既定の処理 (DestroyWindow) に進む
            // SAFETY: ウィンドウプロシージャは窓を作ったスレッドで呼ばれるので、自分の窓に同期の ShowWindow を
            //         呼んでよい。ハンドルと表示の定数を渡すだけで、メモリは参照しない。
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            return 0;
        }
        WM_DESTROY => {
            caption_windows().retain(|h| *h != hwnd as usize);
            // 押下の眠りも外す (ハンドルが再利用されても別の窓を眠らせない。眠った回数は残す。D-174)
            KEYDOWN_DELAY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(h, _)| *h != hwnd as usize);
            disarm_end_session(hwnd as usize);
            // SAFETY: このスレッドのメッセージループに WM_QUIT を置くだけ。
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    // SAFETY: ウィンドウプロシージャが受け取った引数をそのまま既定の処理に渡す。
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

pub struct FixtureWindow {
    hwnd: usize,
    thread: Option<JoinHandle<()>>,
    /// 生存の印 (開いたときに真、Drop が WM_CLOSE を置く前に偽)。`FixtureStaller` と共有する (D-108)。
    /// `stall` は印を確かめてから置くまでロックを握るので、Drop が印を偽にした後には置かない (win32-reviewer の指摘)
    alive: Arc<Mutex<bool>>,
}

/// 生存の印のロックを取る。毒されていても中身を使う (`stalled` と同じ)
fn lock_alive(alive: &Mutex<bool>) -> MutexGuard<'_, bool> {
    alive.lock().unwrap_or_else(|e| e.into_inner())
}

/// フィクスチャの窓のスレッドを眠らせる値 (D-108)。`FixtureWindow::staller` だけが作る (外から作れない)。
/// `Clone + Send` なので、フィクスチャを借りられない別のスレッド (UIA のスレッドの閉包など) に渡せる。
/// フィクスチャが閉じた後や、hwnd が自プロセスの窓でなくなった後は何も置かない
#[derive(Clone, Debug)]
pub struct FixtureStaller {
    hwnd: usize,
    alive: Arc<Mutex<bool>>,
}

/// 眠りのメッセージを置いてよいか (D-108)。生存の印が真で、窓の持ち主の pid (`GetWindowThreadProcessId`。0 は
/// 読めない) が自分の pid (`GetCurrentProcessId`) と等しいときだけ真
fn may_post(alive: bool, owner_pid: u32, my_pid: u32) -> bool {
    alive && owner_pid != 0 && owner_pid == my_pid
}

impl FixtureStaller {
    fn handle(&self) -> HWND {
        self.hwnd as HWND
    }

    /// フィクスチャの窓のスレッドを `dur` だけ眠らせる (D-105 の実機テスト用)。自分の窓に自分のメッセージ
    /// (`WM_FIXTURE_STALL`) を `PostMessageW` で置くだけで、入力も撮影もしない。眠る間は窓のスレッドがメッセージを
    /// 汲まない。置いたあと、窓の手続きが眠りの印を立てるまで最大 1 秒 (10 ms 刻み) 待ち、立ったかを返す
    /// (立つ前に測り始めると、止まる前に読み終えて対照が効かない)。`dur` は待ちの刻み (10 ms) より十分に長くする。
    /// 前の眠りが続いている間 (`is_stalled` が真) は、メッセージを置かずに偽を返す (前の眠りの印で真を返すと、
    /// 測りが前の眠りの残りにしか掛からない)。置くのに失敗しても偽。1 秒待っても印が立たずに偽を返したときも、
    /// 置いたメッセージはキューに残り、眠りは後で起きうる。Drop の WM_CLOSE は眠りが終わってから処理される。
    /// フィクスチャが閉じた後 (生存の印が偽) か、hwnd の持ち主が自プロセスでなければ、置かずに偽を返す (D-108)。
    /// Drop と並ぶときは、置き終えてから閉じる (Drop の join は眠りの長さだけ待つ) か、置かずに偽を返すかのどちらか
    pub fn stall(&self, dur: Duration) -> bool {
        if self.is_stalled() {
            return false;
        }
        // ミリ秒が WPARAM (usize) に収まらなければ上限に寄せる (テストは数秒しか渡さない)
        let ms = WPARAM::try_from(dur.as_millis()).unwrap_or(WPARAM::MAX);
        {
            // 印を確かめてから置くまでロックを握る。Drop は同じロックを取って印を偽にしてから WM_CLOSE を置くので、
            // 閉じ始めた後には置かない。PostMessageW は待たずに戻るので、握ったままでよい
            let alive = lock_alive(&self.alive);
            let mut owner = 0u32;
            // SAFETY: owner は書き込み可能な u32。ハンドルの値を渡して持ち主を読むだけで、窓へメッセージを送らない。
            //         無効なハンドルなら 0 が返り、owner は 0 のまま。
            unsafe { GetWindowThreadProcessId(self.handle(), &mut owner) };
            // SAFETY: 引数を取らず、このプロセスの id を返すだけ。
            let me = unsafe { GetCurrentProcessId() };
            if !may_post(*alive, owner, me) {
                return false;
            }
            // SAFETY: 生存の印が真 (ロックを握っているので Drop はまだ閉じ始めていない) で持ち主が自プロセスと確かめた
            //         フィクスチャの窓のハンドルに、整数だけを運ぶ自前のメッセージを置いて待たずに戻る。lParam は 0 で
            //         ポインタを渡さない。利用者が窓を閉じた後なら (印は真のまま) 失敗の 0 が返るだけで、メモリは参照しない
            //         (その間に hwnd の値が別のプロセスの窓に使い回される恐れは、持ち主の pid の確かめと hwnd の上位の
            //         再利用の数に頼る)。
            if unsafe { PostMessageW(self.handle(), WM_FIXTURE_STALL, ms, 0) } == 0 {
                return false;
            }
        }
        let start = std::time::Instant::now();
        while !self.is_stalled() {
            if start.elapsed() >= Duration::from_secs(1) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// フィクスチャの窓のスレッドが `stall` で眠っているか (眠りの印に自分のハンドルがあるか。D-105)
    pub fn is_stalled(&self) -> bool {
        stalled().contains(&self.hwnd)
    }
}

/// 親 `parent` の子のコントロールを 1 つ作る。`rect` はクライアント座標。失敗なら `GetLastError` の値を `Err` で返す。
/// 親を作ったスレッドから呼ぶ (子は親と同じスレッドのメッセージループで処理される)。
fn create_child(
    parent: HWND,
    hinst: windows_sys::Win32::Foundation::HINSTANCE,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    rect: Rect,
    id: i32,
) -> Result<HWND, u32> {
    let class_w = super::wide(class);
    let text_w = super::wide(text);
    // SAFETY: クラス名と題名は NUL 終端の UTF-16 で、呼び出しの間生きている。parent はこのスレッドが作った
    // 有効なウィンドウ。WS_CHILD の窓では hMenu はポインタでなくコントロール ID として扱われる (参照されない)。
    let child = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            text_w.as_ptr(),
            style,
            rect.x,
            rect.y,
            rect.w as i32,
            rect.h as i32,
            parent,
            id as isize as HMENU,
            hinst,
            std::ptr::null(),
        )
    };
    if child.is_null() {
        // 失敗の値は CreateWindowExW の直後に読む (class_w と text_w の drop の HeapFree より前)
        return Err(super::last_error());
    }
    Ok(child)
}

/// 子つきのフィクスチャの子 (ボタン、エディットの順) を作る。どちらかが失敗したら、その直後の
/// `GetLastError` を添えた文を返す (親を壊すのは呼び出し側)。
fn create_controls(
    parent: HWND,
    hinst: windows_sys::Win32::Foundation::HINSTANCE,
) -> Result<(), String> {
    // ボタンを先、エディットを後に作る (子は Z 順の下に足されるので、UIA の木の順がボタン、エディットになる)
    create_child(
        parent,
        hinst,
        "BUTTON",
        FIXTURE_BUTTON_TEXT,
        WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as WINDOW_STYLE,
        FIXTURE_BUTTON_RECT,
        FIXTURE_BUTTON_ID,
    )
    .map_err(|err| format!("子 (button) の CreateWindowExW が失敗 (GetLastError={err})"))?;
    create_child(
        parent,
        hinst,
        "EDIT",
        FIXTURE_EDIT_TEXT,
        WS_CHILD
            | WS_VISIBLE
            | WS_BORDER
            | ES_MULTILINE as WINDOW_STYLE
            | ES_READONLY as WINDOW_STYLE,
        FIXTURE_EDIT_RECT,
        FIXTURE_EDIT_ID,
    )
    .map_err(|err| format!("子 (edit) の CreateWindowExW が失敗 (GetLastError={err})"))?;
    Ok(())
}

/// パスワード欄つきのフィクスチャの子 (`ES_PASSWORD | ES_AUTOHSCROLL` の EDIT 1 つ) を作る。失敗したら、その直後の
/// `GetLastError` を添えた文を返す (親を壊すのは呼び出し側。D-090)
fn create_password_edit(
    parent: HWND,
    hinst: windows_sys::Win32::Foundation::HINSTANCE,
) -> Result<(), String> {
    create_child(
        parent,
        hinst,
        "EDIT",
        FIXTURE_PASSWORD_TEXT,
        WS_CHILD
            | WS_VISIBLE
            | WS_BORDER
            | ES_PASSWORD as WINDOW_STYLE
            | ES_AUTOHSCROLL as WINDOW_STYLE,
        FIXTURE_PASSWORD_RECT,
        FIXTURE_PASSWORD_ID,
    )
    .map_err(|err| format!("子 (password edit) の CreateWindowExW が失敗 (GetLastError={err})"))?;
    Ok(())
}

/// 切られた子つきのフィクスチャの入れ物のクラス (`ai_cu_fixture_box_<pid>`) を登録し、その名前を返す。窓の手続きは
/// `box_wndproc` で、動く入れ物のホイールの他は、入力の記録も塗りの上書きもしない。既に登録済み (`ERROR_CLASS_ALREADY_EXISTS`) なら
/// 使い回す (D-176)
fn register_box_class(hinst: windows_sys::Win32::Foundation::HINSTANCE) -> Result<String, String> {
    let name = format!("ai_cu_fixture_box_{}", std::process::id());
    let class = super::wide(&name);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(box_wndproc),
        hInstance: hinst,
        // 背景はシステムの窓の色 (`COLOR_WINDOW + 1` を HBRUSH として渡す、WNDCLASSEXW の約束の形)
        hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    // SAFETY: wc は初期化済みで cbSize が正しく、文字列 class は登録の間生きている (クラス名は登録時に複製される)。
    //         窓の手続きの box_wndproc は WNDPROC と同じ形 (呼び出し規約と引数) で、プロセスの終わりまで有効。
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let err = super::last_error();
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!(
                "入れ物の RegisterClassExW が失敗 (GetLastError={err})"
            ));
        }
    }
    Ok(name)
}

/// 切られた子つきのフィクスチャの子を作る: 親の子の入れ物 (`FIXTURE_CLIP_BOX_RECT`) と、その子のボタン 2 つ
/// (収まった `FIXTURE_CLIP_VISIBLE_RECT`、はみ出した `FIXTURE_CLIP_HIDDEN_RECT`)。失敗したら、その直後の
/// `GetLastError` を添えた文を返す (親を壊すのは呼び出し側。作れた子は親と一緒に壊れる。D-176)。`scrolls` が真なら、
/// 入れ物がホイールを受けるたびに中のボタンが動く (D-255)
fn create_clipped(
    parent: HWND,
    hinst: windows_sys::Win32::Foundation::HINSTANCE,
    scrolls: bool,
) -> Result<(), String> {
    let class = register_box_class(hinst)?;
    let container = create_child(
        parent,
        hinst,
        &class,
        "",
        WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_BORDER,
        FIXTURE_CLIP_BOX_RECT,
        FIXTURE_CLIP_BOX_ID,
    )
    .map_err(|err| format!("入れ物の CreateWindowExW が失敗 (GetLastError={err})"))?;
    // 収まった方を先に作る (UIA の木の順が visible、hidden になる)
    for (text, rect, id) in [
        (
            FIXTURE_CLIP_VISIBLE_TEXT,
            FIXTURE_CLIP_VISIBLE_RECT,
            FIXTURE_CLIP_VISIBLE_ID,
        ),
        (
            FIXTURE_CLIP_HIDDEN_TEXT,
            FIXTURE_CLIP_HIDDEN_RECT,
            FIXTURE_CLIP_HIDDEN_ID,
        ),
    ] {
        create_child(
            container,
            hinst,
            "BUTTON",
            text,
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as WINDOW_STYLE,
            rect,
            id,
        )
        .map_err(|err| {
            format!("入れ物の子 (button {id}) の CreateWindowExW が失敗 (GetLastError={err})")
        })?;
    }
    if scrolls {
        scroll_boxes().push(ScrollBox {
            container: container as usize,
            parent: parent as usize,
            offset: 0,
        });
    }
    Ok(())
}

/// フィクスチャの子の種類
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Children {
    /// 子なし (`open`)
    None,
    /// BUTTON と読み取り専用の EDIT (`open_with_controls`。D-088)
    Controls,
    /// `ES_PASSWORD` の EDIT 1 つ (`open_with_password`。D-090)
    Password,
    /// 子なしで、窓の上端の帯が `HTCAPTION` になる (`open_with_caption`。D-132)
    Caption,
    /// 子なしで、IME を外さない (`open_with_ime`。D-133)
    Ime,
    /// 子なしで、窓を DPI 非対応 (`DPI_AWARENESS_CONTEXT_UNAWARE`) で作る (`open_dpi_unaware`。D-150)
    DpiUnaware,
    /// 小さな入れ物の子の窓に、収まったボタンとはみ出したボタン (`open_with_clipped`。D-176)
    Clipped,
    /// `Clipped` と同じ子で、入れ物のホイールで中のボタンが動く (`open_with_scroll_box`。D-255)
    ScrollBox,
    /// 子なしで、OS のタイトルバーと枠のボタンがある (`open_with_title_bar`。D-228)
    TitleBar,
}

fn window_thread(
    rect: Rect,
    title: String,
    children: Children,
    tx: mpsc::SyncSender<Result<usize, String>>,
) {
    let class = super::wide(&format!("ai_cu_fixture_{}", std::process::id()));
    let title_w = super::wide(&title);
    // SAFETY: null を渡すと、この実行ファイルのモジュールのハンドルが返る。
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    // SAFETY: IDC_ARROW は組み込みのカーソルの識別子。hinstance は null (システムのカーソル)。
    let cursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hCursor: cursor,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    // SAFETY: wc は初期化済みで cbSize が正しく、文字列 class は登録の間生きている (クラス名は登録時に複製される)。
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let err = super::last_error();
        if err != ERROR_CLASS_ALREADY_EXISTS {
            let _ = tx.send(Err(format!("RegisterClassExW が失敗 (GetLastError={err})")));
            return;
        }
    }
    // 子つきのときだけ WS_CLIPCHILDREN を足す (親の WM_PAINT の塗りが子を上書きしないため)。子なしは今までどおり
    let style = if matches!(
        children,
        Children::Controls | Children::Password | Children::Clipped | Children::ScrollBox
    ) {
        WS_POPUP | WS_VISIBLE | WS_BORDER | WS_CLIPCHILDREN
    } else if children == Children::TitleBar {
        WS_POPUP | WS_VISIBLE | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX
    } else {
        WS_POPUP | WS_VISIBLE | WS_BORDER
    };
    // ツールウィンドウは枠のボタンが減るので、タイトルバーつきのときだけ付けない (D-228)
    let ex_style = if children == Children::TitleBar {
        WS_EX_TOPMOST
    } else {
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW
    };
    // 窓の DPI 認識は作ったときのスレッドの文脈で決まる (D-150)。DPI 非対応の窓だけ、作る直前にこのスレッドの文脈を
    // 非対応にし、作った直後に元へ戻す (このスレッドは窓 1 つ専用だが、窓の手続きの中の処理は OS が窓の文脈に
    // 切り替えるので、戻しても窓の DPI 認識は変わらない)。`rect` はこのとき論理の座標として解釈される
    let prev_dpi_context = if children == Children::DpiUnaware {
        // SAFETY: 引数は windows-sys が定める擬似ハンドルの定数で、ポインタとして参照されない。呼び出したスレッド
        //         (このフィクスチャの窓の専用スレッド) の文脈だけを変え、前の文脈を返す。失敗なら null。
        let prev = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE) };
        if prev.is_null() {
            // 文書は失敗時に最後のエラーを設定すると書いていないので、GetLastError を文に載せない
            let _ = tx.send(Err(
                "SetThreadDpiAwarenessContext(UNAWARE) が失敗 (null が返った)".to_string(),
            ));
            return;
        }
        Some(prev)
    } else {
        None
    };
    // SAFETY: クラス名とタイトルは NUL 終端の UTF-16 で、呼び出しの間生きている。親とメニューは null。
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class.as_ptr(),
            title_w.as_ptr(),
            style,
            rect.x,
            rect.y,
            rect.w as i32,
            rect.h as i32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    };
    // GetLastError は文脈を戻す前に読む (戻す呼び出しが上書きしうる)
    let create_err = if hwnd.is_null() {
        super::last_error()
    } else {
        0
    };
    if let Some(prev) = prev_dpi_context {
        // SAFETY: prev は上の SetThreadDpiAwarenessContext が返した、このスレッドの前の文脈 (null でない)。
        //         呼び出したスレッドの文脈だけを戻す。作った窓の DPI 認識は作ったときの文脈のまま変わらない。
        let restored = unsafe { SetThreadDpiAwarenessContext(prev) };
        // 戻す呼び出しは、上で非対応にできた同じスレッドで有効な前の文脈を渡すので、失敗は想定しない
        debug_assert!(!restored.is_null(), "スレッドの DPI の文脈を戻せない");
    }
    if hwnd.is_null() {
        let _ = tx.send(Err(format!(
            "CreateWindowExW が失敗 (GetLastError={create_err})"
        )));
        return;
    }
    // IME の測定用のフィクスチャだけ外さない (D-133)
    if children != Children::Ime {
        // SAFETY: hwnd はこのスレッドが作った有効なウィンドウ。null の入力コンテキストを結びつけて IME を外す。
        unsafe { ImmAssociateContextEx(hwnd, std::ptr::null_mut(), 0) };
    }
    let made = match children {
        Children::None
        | Children::Caption
        | Children::Ime
        | Children::DpiUnaware
        | Children::TitleBar => Ok(()),
        Children::Controls => create_controls(hwnd, hinst),
        Children::Password => create_password_edit(hwnd, hinst),
        Children::Clipped => create_clipped(hwnd, hinst, false),
        Children::ScrollBox => create_clipped(hwnd, hinst, true),
    };
    if let Err(e) = made {
        // 最前面の親を残さない。GetLastError は子を作る関数の中で DestroyWindow より先に読んである
        // SAFETY: hwnd はこのスレッドが作った有効なウィンドウで、DestroyWindow は作ったスレッドから呼ぶ必要がある。
        // 作れた子があれば、親と一緒に壊れる。
        unsafe { DestroyWindow(hwnd) };
        let _ = tx.send(Err(e));
        return;
    }
    // 呼び出し側へ返す前に印を付ける (返った直後のドラッグから帯が効く)。外すのは WM_DESTROY
    if children == Children::Caption {
        caption_windows().push(hwnd as usize);
    }
    if tx.send(Ok(hwnd as usize)).is_err() {
        // 呼び出し側が待つのをやめた (タイムアウト)。最前面のウィンドウを残さないよう、作ったスレッドで壊す
        // SAFETY: hwnd はこのスレッドが作った有効なウィンドウで、DestroyWindow は作ったスレッドから呼ぶ必要がある。
        unsafe { DestroyWindow(hwnd) };
        return;
    }
    let mut msg = MSG::default();
    loop {
        // SAFETY: msg は書き込み可能な MSG。このスレッドのすべてのウィンドウのメッセージを受け取る。
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        // SAFETY: GetMessageW が埋めた有効な MSG を渡す。
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 窓の矩形 (スクリーン座標、`GetWindowRect`)。
fn screen_rect_of(hwnd: HWND) -> Result<Rect, String> {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 窓のハンドルと、書き込み可能な RECT を渡す。無効なハンドルなら 0 が返るだけ。
    let ok = unsafe { GetWindowRect(hwnd, &mut r) };
    if ok == 0 {
        return Err("GetWindowRect が失敗".into());
    }
    Ok(Rect::new(
        r.left,
        r.top,
        (r.right - r.left).max(0) as u32,
        (r.bottom - r.top).max(0) as u32,
    ))
}

impl FixtureWindow {
    /// フィクスチャを開く。DPI 認識の宣言 (`dpi::ensure_per_monitor_v2`) を先に済ませておくこと。
    pub fn open(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::None)
    }

    /// 子 (BUTTON と読み取り専用の複数行の EDIT) つきのフィクスチャを開く (UIA の実機テスト用。D-088)。
    /// 子の位置は `FIXTURE_BUTTON_RECT` と `FIXTURE_EDIT_RECT` (クライアント座標)。子のメッセージは記録しない。
    /// キーの記録は親にフォーカスがあるときだけ (子をクリックするとフォーカスが子に移り、子へのキーは記録されない)。子の IME は外していない (`ImmAssociateContextEx` は `IACE_CHILDREN` なし)。
    /// DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_controls(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::Controls)
    }

    /// `ES_PASSWORD | ES_AUTOHSCROLL` の EDIT (ID `FIXTURE_PASSWORD_ID`、初期の文字列 `FIXTURE_PASSWORD_TEXT`、位置は
    /// `FIXTURE_PASSWORD_RECT`) を 1 つ子に持つフィクスチャを開く (パスワード欄の実機テスト用。D-090)。
    /// 子のメッセージは記録しない。このフィクスチャだけ、親の空いた所の左クリックでフォーカスを親に戻す。
    /// DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_password(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::Password)
    }

    /// 窓の上端から `FIXTURE_CAPTION_HEIGHT` までの帯を掴むと窓が動くフィクスチャを開く (タイトルバーの代わり。D-132)。
    /// 帯の押下は非クライアントのメッセージになるので、`events` には記録されない。
    /// DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_caption(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::Caption)
    }

    /// IME を外さないフィクスチャを開く (IME がオンのときの `type` の測定用。D-133)。子を持たず、`WM_IME_*` も
    /// `events` に記録する。IME の開け閉めは `set_ime_open`。DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_ime(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::Ime)
    }

    /// DPI 非対応 (`DPI_AWARENESS_CONTEXT_UNAWARE`) の窓としてフィクスチャを開く (DPI 非対応の窓の大きさの読みと
    /// `resize` の実機テスト用。D-150)。窓を作るスレッドの文脈を作る直前に非対応にし、作った直後に戻す。
    /// `rect` は論理の座標として解釈されるので、表示の倍率が 100% でない画面では物理の矩形が `rect` と違う
    /// (実際の矩形は `window_rect` / `client_rect` で読む)。子は持たない。DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_dpi_unaware(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::DpiUnaware)
    }

    /// 小さな入れ物 (専用のクラスの子の窓、`FIXTURE_CLIP_BOX_RECT`) を子に持ち、その入れ物の子に、収まったボタン
    /// (`FIXTURE_CLIP_VISIBLE_RECT`) と、中心が入れ物の外にはみ出したボタン (`FIXTURE_CLIP_HIDDEN_RECT`) を置いた
    /// フィクスチャを開く (find / tree の clipped の印の実機テスト用。D-176)。子のメッセージは記録しない。
    /// 子の矩形は `clip_child_rect` で読む。DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_clipped(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::Clipped)
    }

    /// `open_with_clipped` と同じ入れ物とボタンを持ち、入れ物がホイールを受けるたびに、中のボタンを 1 ノッチあたり
    /// `FIXTURE_SCROLL_STEP_PX` 動かす (下に回すと上へ) フィクスチャを開く (`until` つきの scroll の実機テスト用。D-255)。
    /// 動く範囲に端は無い。入れ物に届いたホイールは、このフィクスチャの `events` に `Wheel` として入る。
    /// 動いた後の矩形も `clip_child_rect` で読める。DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_scroll_box(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::ScrollBox)
    }

    /// OS のタイトルバー (`WS_CAPTION`。システムのメニューと最小化・最大化・閉じるのボタンつき) があって子の無い
    /// フィクスチャを開く (窓の枠だけの UIA の木の実機テスト用。D-228)。ツールウィンドウにしないので、開いている間は
    /// タスクバーに出る。`rect` はタイトルバーを含む窓全体。DPI 認識の宣言を先に済ませておくのは `open` と同じ。
    pub fn open_with_title_bar(rect: Rect, title: &str) -> Result<FixtureWindow, String> {
        Self::open_impl(rect, title, Children::TitleBar)
    }

    fn open_impl(rect: Rect, title: &str, children: Children) -> Result<FixtureWindow, String> {
        // 容量 0 (ランデブー) にする。受け手が実際に受け取ったときだけ send が成功するので、
        // タイムアウトで受け手が去った後に作られたウィンドウは、作ったスレッドが必ず壊す
        let (tx, rx) = mpsc::sync_channel(0);
        let title = title.to_string();
        let thread = std::thread::spawn(move || window_thread(rect, title, children, tx));
        let hwnd = rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| format!("フィクスチャのウィンドウが作られない: {e}"))??;
        Ok(FixtureWindow {
            hwnd,
            thread: Some(thread),
            alive: Arc::new(Mutex::new(true)),
        })
    }

    pub fn hwnd(&self) -> usize {
        self.hwnd
    }

    fn handle(&self) -> HWND {
        self.hwnd as HWND
    }

    /// ウィンドウ全体の矩形 (スクリーン座標)。
    pub fn window_rect(&self) -> Result<Rect, String> {
        screen_rect_of(self.handle())
    }

    /// 窓が DPI 非対応で作られたか (D-150)。`GetWindowDpiAwarenessContext` の文脈を
    /// `GetAwarenessFromDpiAwarenessContext` で読み、`DPI_AWARENESS_UNAWARE` と比べる。大きさの読み (GetClientRect
    /// など) に頼らずに前提を確かめるための口。読み取りだけ。
    pub fn is_dpi_unaware(&self) -> bool {
        // SAFETY: このフィクスチャのウィンドウのハンドルを渡すだけ。返る文脈はハンドルの値で、参照も解放もしない。
        let ctx = unsafe { GetWindowDpiAwarenessContext(self.handle()) };
        if ctx.is_null() {
            return false;
        }
        // SAFETY: 上で得た null でない DPI の文脈の値を渡すだけ。無効なら DPI_AWARENESS_INVALID が返る。
        unsafe { GetAwarenessFromDpiAwarenessContext(ctx) == DPI_AWARENESS_UNAWARE }
    }

    /// 窓が応答していないと OS が見ているか (`IsHungAppWindow`。D-150)。メッセージは送らず、読み取りだけ。
    /// `stall` で眠らせたフィクスチャが、resize の `not_responding` の閾値 (約 5 秒) を越えていないかを見るため
    pub fn is_hung(&self) -> bool {
        // SAFETY: このフィクスチャのウィンドウのハンドルを渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
        unsafe { IsHungAppWindow(self.handle()) != 0 }
    }

    /// 子つきのフィクスチャ (`open_with_controls`) の子の窓の矩形 (スクリーン座標、`GetWindowRect`)。
    /// `id` は `FIXTURE_BUTTON_ID` か `FIXTURE_EDIT_ID`。その ID の子が無ければ `Err` (D-088)。
    pub fn child_rect(&self, id: i32) -> Result<Rect, String> {
        // SAFETY: このフィクスチャのウィンドウのハンドルと整数の ID を渡すだけ。無ければ null が返り、メモリは参照しない。
        let child = unsafe { GetDlgItem(self.handle(), id) };
        if child.is_null() {
            return Err(format!(
                "ID {id} の子が無い (GetDlgItem が失敗。GetLastError={})",
                super::last_error()
            ));
        }
        screen_rect_of(child)
    }

    /// 切られた子つきのフィクスチャ (`open_with_clipped`、`open_with_scroll_box`) の子の窓の矩形 (スクリーン座標、`GetWindowRect`。入れ物に
    /// 切られて見えない部分も含む)。`id` は `FIXTURE_CLIP_BOX_ID` (入れ物) か、入れ物の子の `FIXTURE_CLIP_VISIBLE_ID` /
    /// `FIXTURE_CLIP_HIDDEN_ID`。その ID の子が無ければ `Err` (D-176)。
    pub fn clip_child_rect(&self, id: i32) -> Result<Rect, String> {
        // SAFETY: このフィクスチャのウィンドウのハンドルと整数の ID を渡すだけ。無ければ null が返り、メモリは参照しない。
        let container = unsafe { GetDlgItem(self.handle(), FIXTURE_CLIP_BOX_ID) };
        if container.is_null() {
            return Err(format!(
                "入れ物 (ID {FIXTURE_CLIP_BOX_ID}) が無い (GetDlgItem が失敗。GetLastError={})",
                super::last_error()
            ));
        }
        if id == FIXTURE_CLIP_BOX_ID {
            return screen_rect_of(container);
        }
        // SAFETY: 上で得た入れ物の窓のハンドルと整数の ID を渡すだけ。無ければ null が返り、メモリは参照しない。
        let child = unsafe { GetDlgItem(container, id) };
        if child.is_null() {
            return Err(format!(
                "入れ物に ID {id} の子が無い (GetDlgItem が失敗。GetLastError={})",
                super::last_error()
            ));
        }
        screen_rect_of(child)
    }

    /// パスワード欄つきのフィクスチャ (`open_with_password`) の子のエディットの文字列を、同じプロセスから
    /// `WM_GETTEXT` で読む (テスト用。打った文字が届いたかを見る。D-090)。子が無ければ `Err`。
    /// `ES_PASSWORD` のエディットは別のプロセスからの `WM_GETTEXT` を断るが、同じプロセスからは返す。
    pub fn password_edit_text(&self) -> Result<String, String> {
        // SAFETY: このフィクスチャのウィンドウのハンドルと整数の ID を渡すだけ。無ければ null が返り、メモリは参照しない。
        let child = unsafe { GetDlgItem(self.handle(), FIXTURE_PASSWORD_ID) };
        if child.is_null() {
            return Err(format!(
                "ID {FIXTURE_PASSWORD_ID} の子が無い (GetDlgItem が失敗。GetLastError={})",
                super::last_error()
            ));
        }
        // SAFETY: 子の窓のハンドルに WM_GETTEXTLENGTH を送るだけ (wParam と lParam は 0)。窓は別のスレッドが持ち、
        //         そのスレッドはメッセージループを回しているので、処理されて戻る。
        let len = unsafe { SendMessageW(child, WM_GETTEXTLENGTH, 0, 0) };
        let cap = usize::try_from(len).unwrap_or(0) + 1;
        let mut buf = vec![0u16; cap];
        // SAFETY: buf は cap 個の u16 の書き込み可能な領域で、送り終わるまで生きている (SendMessageW は処理が終わる
        //         まで戻らない)。wParam に終端の NUL を含む容量を渡すので、エディットはその範囲だけに書く。
        let copied = unsafe { SendMessageW(child, WM_GETTEXT, cap, buf.as_mut_ptr() as LPARAM) };
        let n = usize::try_from(copied).unwrap_or(0).min(cap - 1);
        Ok(String::from_utf16_lossy(&buf[..n]))
    }

    /// `id` の子の窓を引き、メッセージを送ってよい相手か (フィクスチャが閉じ始めておらず、子の持ち主が自プロセス) を
    /// 確かめて返す。`alive` は生存の印で、呼ぶ側は送り終えるまでそのロックを握る
    fn own_child(&self, alive: bool, id: i32) -> Result<HWND, String> {
        if !alive {
            return Err("フィクスチャは閉じ始めている".into());
        }
        // SAFETY: このフィクスチャのウィンドウのハンドルと整数の ID を渡すだけ。無ければ null が返り、メモリは参照しない。
        let child = unsafe { GetDlgItem(self.handle(), id) };
        if child.is_null() {
            return Err(format!(
                "ID {id} の子が無い (GetDlgItem が失敗。GetLastError={})",
                super::last_error()
            ));
        }
        let mut owner = 0u32;
        // SAFETY: owner は書き込み可能な u32。ハンドルの値を渡して持ち主を読むだけで、窓へメッセージを送らない。
        //         無効なハンドルなら 0 が返り、owner は 0 のまま。
        unsafe { GetWindowThreadProcessId(child, &mut owner) };
        // SAFETY: 引数を取らず、このプロセスの id を返すだけ。
        let me = unsafe { GetCurrentProcessId() };
        if !may_post(alive, owner, me) {
            return Err(format!(
                "ID {id} の子の持ち主が自プロセスでない (pid {owner})"
            ));
        }
        Ok(child)
    }

    /// 子つきのフィクスチャの子 (`id` は `FIXTURE_BUTTON_ID` など) を、`on` が偽なら無効に、真なら有効にする
    /// (`EnableWindow`。無効な子を飛ばす `background_click` の実機テスト用。D-260)。変わったかを読み直し、変わっていなければ
    /// 理由の文を `Err` で返す。入力は送らない。送ってよい相手かは `set_child_text` と同じく確かめる。
    /// `EnableWindow` は子に `WM_CANCELMODE` と `WM_ENABLE` を送って待つので、窓のスレッドが `stall` で眠っている間は
    /// 戻らない (眠らせている間に呼ばない)
    pub fn set_child_enabled(&self, id: i32, on: bool) -> Result<(), String> {
        // 送り終えるまでロックを握る (`set_child_text` と同じ)
        let alive = lock_alive(&self.alive);
        let child = self.own_child(*alive, id)?;
        // SAFETY: 生存の印が真の間に引いた、持ち主が自プロセスと確かめた子の窓のハンドルと、BOOL の値を渡すだけ。
        //         メモリは参照しない。返るのは前の状態で、成否ではない。
        unsafe { EnableWindow(child, i32::from(on)) };
        // SAFETY: 同じ子の窓のハンドルを渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
        let now = unsafe { IsWindowEnabled(child) } != 0;
        if now != on {
            return Err(format!("ID {id} の子の有効・無効が変わらない (有効={now})"));
        }
        Ok(())
    }

    /// 子のボタンが押された数 (親が受けた `BN_CLICKED` の数。D-260)。開いてからの通算
    pub fn button_clicks(&self) -> usize {
        button_clicks_of(self.hwnd)
    }

    /// 受けた `WM_NCACTIVATE` の wParam (真なら活性)。受けた順で、開いてからか `clear_nc_activations` から後の分 (D-264)
    pub fn nc_activations(&self) -> Vec<bool> {
        nc_activations_of(self.hwnd)
    }

    /// `nc_activations` の記録を空にする (窓を開くときと前面が移るときにも届くので、測る直前に呼ぶ。D-264)
    pub fn clear_nc_activations(&self) {
        forget_nc_activations(self.hwnd);
    }

    /// 子つきのフィクスチャの子 (`id` は `FIXTURE_BUTTON_ID` など) の題名を `text` に書き換える (wait_for の trace の
    /// 実機テスト用。ボタンなら UIA の名前が変わる。D-169)。`GetDlgItem` で子を引き、`WM_SETTEXT` を送る (BUTTON と EDIT 用。0 を失敗と見る)。
    /// 子が無い・フィクスチャが閉じ始めた・子の持ち主が自プロセスでない・書き換えが失敗した (2 秒で処理されない
    /// ときも) なら、理由の文を `Err` で返す。入力は送らない。
    /// 窓は別のスレッド (フィクスチャのスレッド) が持つ。`WM_SETTEXT` を `SendMessageTimeoutW` で送り (同じプロセスの
    /// 窓では `SetWindowTextW` も `WM_SETTEXT` を送るだけ。Microsoft Learn の SetWindowTextW の Remarks「If the target
    /// window is owned by the current process, SetWindowText causes a WM_SETTEXT message to be sent」)、別スレッドの
    /// 窓ではそのスレッドが処理するまで待つ (SendMessage の Remarks)。`stall` で眠らせている間や窓のスレッドが
    /// 固まっているときに無期限に待たないよう、2 秒 (`SMTO_ABORTIFHUNG`) で諦める。`&self` が保証するのは Rust の値が
    /// 生きていることまでなので、生存の印と子の持ち主の pid を確かめてから送る (`FixtureStaller::stall` と同じ守り。
    /// 利用者が窓を閉じて hwnd の値が他の窓に使い回されても、他人の子には送らない)。
    pub fn set_child_text(&self, id: i32, text: &str) -> Result<(), String> {
        // 印を確かめてから送り終えるまでロックを握る。Drop は同じロックを取って印を偽にしてから閉じるので、
        // 閉じ始めた後には送らない (送りは最長 2 秒で戻る)
        let alive = lock_alive(&self.alive);
        let child = self.own_child(*alive, id)?;
        let text_w = super::wide(text);
        let mut result: usize = 0;
        // SendMessageTimeoutW は失敗時に SetLastError を呼ばないことがあるので、前の API の値を消しておく
        // SAFETY: 引数の整数を、このスレッドの最後のエラーに置くだけ。
        unsafe { SetLastError(0) };
        // SAFETY: child は生存の印が真の間に引いた、持ち主が自プロセスと確かめた子の窓のハンドル。text_w は NUL 終端の
        //         UTF-16 で、処理されて戻ったときは戻るまで生きている (子の窓のプロシージャは文字列を写して保持し、
        //         ポインタを残さない)。時間切れで戻ったときは、相手のスレッドが後で処理して lParam を読みうるので、
        //         下で text_w を解放せずに残す。result は書き込み可能な usize。
        let sent = unsafe {
            SendMessageTimeoutW(
                child,
                WM_SETTEXT,
                0,
                text_w.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                2000,
                &mut result,
            )
        };
        if sent == 0 {
            // 時間切れか失敗。送りが後で処理されたときに lParam が宙に浮かないよう、文字列を解放しない (テスト専用で、
            // この道に入るのはテストが落ちるときだけ。漏れるのは文字列 1 つ)
            let err = super::last_error();
            std::mem::forget(text_w);
            return Err(format!(
                "ID {id} の子の WM_SETTEXT が 2 秒で処理されないか失敗 (GetLastError={err}。0 は理由不明)"
            ));
        }
        // WM_SETTEXT は設定できれば TRUE を返す
        if result == 0 {
            return Err(format!("ID {id} の子の WM_SETTEXT が偽を返した"));
        }
        Ok(())
    }

    /// クライアント領域の矩形 (スクリーン座標)。入力と撮影はこの中だけに限る。
    pub fn client_rect(&self) -> Result<Rect, String> {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: このフィクスチャのウィンドウのハンドルと、書き込み可能な RECT を渡す。
        let ok = unsafe { GetClientRect(self.handle(), &mut r) };
        if ok == 0 {
            return Err("GetClientRect が失敗".into());
        }
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: このフィクスチャのウィンドウのハンドルと、書き込み可能な POINT を渡す。
        let ok = unsafe { ClientToScreen(self.handle(), &mut origin) };
        if ok == 0 {
            return Err("ClientToScreen が失敗".into());
        }
        Ok(Rect::new(
            origin.x,
            origin.y,
            r.right.max(0) as u32,
            r.bottom.max(0) as u32,
        ))
    }

    /// スクリーン座標をクライアント座標にする。
    pub fn to_client(&self, p: Point) -> Result<Point, String> {
        let c = self.client_rect()?;
        Ok(Point::new(p.x - c.x, p.y - c.y))
    }

    /// `SetForegroundWindow` を試すだけ (D-020)。前面にできない条件では何も起きない。
    pub fn try_set_foreground(&self) -> bool {
        // SAFETY: このフィクスチャのウィンドウのハンドルを渡すだけ。
        unsafe { SetForegroundWindow(self.handle()) != 0 }
    }

    /// フィクスチャを SW_HIDE で隠す (タスクトレイに隠した窓を模す実機テスト用。D-074)。窓は別のスレッドが持つので、
    /// Microsoft Learn の勧めどおり `ShowWindowAsync` で置き、見えなくなるまで最大 1 秒待つ (隠れたかは
    /// 呼び出し側が `is_visible` で確かめる)。隠すのは自分のプロセスの窓だけで、入力は送らない。
    /// SW_HIDE は、隠した窓が前面なら前面を他の窓へ移しうる (前面を見るテストの後に呼ぶ)。
    pub fn hide(&self) {
        // SAFETY: このフィクスチャのウィンドウのハンドルと表示の定数を渡すだけ。持ち主のスレッドのキューに
        // 表示の変更を置いて待たずに戻る。既に無ければ失敗するだけで、メモリは参照しない。
        unsafe { ShowWindowAsync(self.handle(), SW_HIDE) };
        let start = std::time::Instant::now();
        while self.is_visible() && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// フィクスチャを SW_MAXIMIZE で最大化する (最大化から最小化された窓の `restore` の実機テスト用。D-182)。
    /// `hide` と同じく持ち主のスレッドのキューに要求を置き、最大化の読み (`IsZoomed`) が真になるまで最大 1 秒待つ。
    /// 戻り値は最大化に届いたか。フィクスチャは最前面のポップアップなので、最大化すると主画面を覆う
    /// (呼んだテストは終わりに必ず閉じる)。入力は送らないが、SW_MAXIMIZE は窓を前面にしうる。
    pub fn maximize(&self) -> bool {
        // SAFETY: このフィクスチャのウィンドウのハンドルと表示の定数を渡すだけ。持ち主のスレッドのキューに
        // 表示の変更を置いて待たずに戻る。メモリは参照しない。`&self` がある間は Drop が走らないが、窓だけが
        // 先に壊れて (WM_CLOSE など) ハンドルの値が再利用されていれば、別の窓に届く競合は残る (`hide` と同じ)。
        unsafe { ShowWindowAsync(self.handle(), SW_MAXIMIZE) };
        let zoomed = || {
            matches!(
                crate::win32::window::geometry(self.hwnd),
                Ok(Some(g)) if g.maximized
            )
        };
        let start = std::time::Instant::now();
        while !zoomed() && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(10));
        }
        zoomed()
    }

    /// `on` が真なら、WM_CLOSE を受けると窓を壊さず SW_HIDE で隠すだけにする (トレイに入るアプリを模す実機テスト用。
    /// D-096)。偽なら既定 (WM_CLOSE で壊れる) に戻す。Drop は自分で既定に戻してから閉じる。入力は送らない。
    pub fn set_hide_on_close(&self, on: bool) {
        // 毒されていても中身を使う (黙って何もしないと、テストが「hidden が false」の分かりにくい落ち方をする)
        let mut v = HIDE_ON_CLOSE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        v.retain(|h| *h != self.hwnd);
        if on {
            v.push(self.hwnd);
        }
    }

    /// キーを押したときに窓のスレッドを眠らせ、後に続く入力を入力の列に残す (D-174 の実機テスト用)。入力は送らない。
    /// `Some(dur)` なら、`WM_KEYDOWN`・`WM_SYSKEYDOWN` を記録した後に `dur` だけ眠る。`None` なら眠らない (既定)。
    /// 呼ぶたびに眠った回数 (`keydown_sleeps`) を 0 に戻す。Drop は自分で外してから閉じる。
    pub fn set_keydown_delay(&self, delay: Option<Duration>) {
        // 毒されていても中身を使う (`set_hide_on_close` と同じ)
        let mut v = KEYDOWN_DELAY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        v.retain(|(h, _)| *h != self.hwnd);
        if let Some(d) = delay {
            v.push((self.hwnd, d));
        }
        drop(v);
        KEYDOWN_SLEEPS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(h, _)| *h != self.hwnd);
    }

    /// `set_keydown_delay` の後に、キーの押下で実際に眠った回数 (D-174 の実機テストが眠りの効きを確かめる)。
    /// 窓が閉じた後も読める
    pub fn keydown_sleeps(&self) -> usize {
        KEYDOWN_SLEEPS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|(h, _)| *h == self.hwnd)
            .map_or(0, |(_, n)| *n)
    }

    /// サインアウトの知らせ (`WM_QUERYENDSESSION`、`WM_ENDSESSION`) に `plan` で答えさせ、受けた分を記録する
    /// (`end_session` の実機テスト用。D-252)。`None` なら既定の処理 (同意して、終わらない) に戻す。呼ぶたびに記録を消す。
    /// Drop は自分で外してから閉じる。入力は送らない。
    pub fn set_end_session(&self, plan: Option<EndSessionPlan>) {
        plan_end_session(self.hwnd, plan);
    }

    /// `set_end_session` の後に受けたサインアウトの知らせの (メッセージの番号, wParam)。受けた順。計画が無ければ空 (D-252)
    pub fn end_session_seen(&self) -> Vec<(u32, usize)> {
        end_session_entries()
            .iter()
            .find(|e| e.hwnd == self.hwnd)
            .map(|e| e.seen.clone())
            .unwrap_or_default()
    }

    /// フィクスチャに表示のアフィニティ (`WDA_NONE`、`WDA_EXCLUDEFROMCAPTURE` など) を付ける (D-077 の実機テスト用)。
    /// 戻り値は OS が受け付けたか。付けるのは自分のプロセスの窓だけで、入力は送らない。
    pub fn set_display_affinity(&self, affinity: u32) -> bool {
        // SAFETY: このフィクスチャ (このプロセスの窓) のハンドルと定数を渡すだけ。文書の条件はトップレベルで現在の
        // プロセスの窓であることだけで、窓を作ったスレッドから呼ぶ必要は無い。無効なハンドルなら 0 が返り、
        // メモリは参照しない。
        unsafe { SetWindowDisplayAffinity(self.handle(), affinity) != 0 }
    }

    /// フィクスチャに窓のリージョンを付ける (`FixtureRegion::Clear` なら外す。D-112 の実機テスト用)。戻り値は OS が
    /// 受け付けたか。`Rect` の座標は窓の左上 (`GetWindowRect`) を原点にした座標、`Ellipse` は窓全体に内接する楕円
    /// (窓の幅と高さは `GetWindowRect` で読む。読めなければ偽)。付けるのは自分のプロセスの窓だけで、入力は送らない。
    /// `SetWindowRgn` は窓に `WM_WINDOWPOSCHANGING` / `WM_WINDOWPOSCHANGED` を送るので、窓のスレッドが `stall` で
    /// 眠っている間は戻らない (眠らせている間に呼ばない)
    pub fn set_region(&self, region: FixtureRegion) -> bool {
        let rgn: HRGN = match region {
            FixtureRegion::Clear => std::ptr::null_mut(),
            FixtureRegion::Rect(r) => {
                let (Some(right), Some(bottom)) = (
                    i32::try_from(r.w).ok().and_then(|w| r.x.checked_add(w)),
                    i32::try_from(r.h).ok().and_then(|h| r.y.checked_add(h)),
                ) else {
                    return false;
                };
                // SAFETY: 整数の 4 値を渡すだけ。失敗したら null が返る (下で見る)。
                unsafe { CreateRectRgn(r.x, r.y, right, bottom) }
            }
            FixtureRegion::Ellipse => {
                let Ok(w) = self.window_rect() else {
                    return false;
                };
                let (Ok(ww), Ok(wh)) = (i32::try_from(w.w), i32::try_from(w.h)) else {
                    return false;
                };
                // SAFETY: 整数の 4 値 (窓の左上を原点にした外接矩形) を渡すだけ。失敗したら null が返る (下で見る)。
                unsafe { CreateEllipticRgn(0, 0, ww, wh) }
            }
        };
        if rgn.is_null() && !matches!(region, FixtureRegion::Clear) {
            return false;
        }
        // SAFETY: このフィクスチャ (このプロセスのトップレベルの窓) のハンドルと、上で作ったリージョン (Clear なら
        // null。null はリージョンを外す) を渡す。窓を作ったスレッドはメッセージループを回しているので、送られる
        // WM_WINDOWPOSCHANGING / WM_WINDOWPOSCHANGED は処理されて戻る。成功したらリージョンの持ち主は OS になり、
        // ここでは消さない (文書: 成功の後に消してはならない)。
        let ok = unsafe { SetWindowRgn(self.handle(), rgn, 1) } != 0;
        if !ok && !rgn.is_null() {
            // SAFETY: 上で作った有効なリージョンを 1 回だけ消す。文書が所有の移動を書くのは成功の後だけで、失敗時の
            // 扱いは明記が無い。持ち主は移らないと読む (通例)。
            unsafe { DeleteObject(rgn as HGDIOBJ) };
        }
        ok
    }

    /// フィクスチャを DWM で cloak する (`on` が偽なら戻す。D-099 の実機テスト用)。`IsWindowVisible` は真のまま、
    /// 画面には描かれない (別の仮想デスクトップの窓と同じく `DWMWA_CLOAKED` が非 0 になる)。戻り値は OS が
    /// 受け付けたか (HRESULT が成功)。付けるのは自分のプロセスの窓だけで、入力は送らない。
    pub fn set_cloak(&self, on: bool) -> bool {
        let value: windows_sys::core::BOOL = i32::from(on);
        // SAFETY: このフィクスチャ (このプロセスのトップレベルの窓) のハンドルと、BOOL の大きさの読み取り専用の
        // 領域とその大きさを渡す。DWMWA_CLOAK は BOOL を読むだけで、呼び出しの間 value は生きている。無効な
        // ハンドルなら失敗の HRESULT が返り、メモリは参照しない。
        let hr = unsafe {
            DwmSetWindowAttribute(
                self.handle(),
                DWMWA_CLOAK as u32,
                (&value as *const windows_sys::core::BOOL).cast(),
                std::mem::size_of::<windows_sys::core::BOOL>() as u32,
            )
        };
        hr >= 0
    }

    /// フィクスチャの IME を開け閉めし、読み戻した状態を返す (`open_with_ime` の測定用。D-133)。入力は送らない。
    /// 入力コンテキストが無い、窓が固まっている、2 秒で返らないときは `None`。処理は窓のスレッドで行う
    pub fn set_ime_open(&self, open: bool) -> Option<bool> {
        let mut result = 0usize;
        // SAFETY: このフィクスチャのウィンドウのハンドルに、整数だけを運ぶ自前のメッセージを送る。result は書き込み
        //         可能な usize で、呼び出しの間生きている。窓が固まっていれば待たずに 0 が返り、メモリは参照しない。
        let sent = unsafe {
            SendMessageTimeoutW(
                self.handle(),
                WM_FIXTURE_IME_OPEN,
                usize::from(open),
                0,
                SMTO_ABORTIFHUNG,
                2000,
                &mut result,
            )
        };
        if sent == 0 || result as LRESULT == -1 {
            return None;
        }
        Some(result != 0)
    }

    /// フィクスチャが見えているか (`IsWindowVisible`。読み取りだけ)。
    pub fn is_visible(&self) -> bool {
        // SAFETY: このフィクスチャのウィンドウのハンドルを渡すだけ。無効なハンドルなら 0 が返る。
        unsafe { IsWindowVisible(self.handle()) != 0 }
    }

    /// 別のスレッドからこのフィクスチャを眠らせる値を返す (生存の印を共有する。D-108)
    pub fn staller(&self) -> FixtureStaller {
        FixtureStaller {
            hwnd: self.hwnd,
            alive: Arc::clone(&self.alive),
        }
    }

    /// フィクスチャの窓のスレッドを `dur` だけ眠らせる。`FixtureStaller::stall` と同じ (本体と詳しい説明はそちら。
    /// D-105、D-108)
    pub fn stall(&self, dur: Duration) -> bool {
        self.staller().stall(dur)
    }

    /// フィクスチャの窓のスレッドが `stall` で眠っているか。`FixtureStaller::is_stalled` と同じ (本体はそちら。
    /// D-105、D-108)
    pub fn is_stalled(&self) -> bool {
        self.staller().is_stalled()
    }

    pub fn events(&self) -> Vec<FixtureEvent> {
        EVENTS
            .lock()
            .map(|v| {
                v.iter()
                    .filter(|(h, _)| *h == self.hwnd)
                    .map(|(_, e)| e.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn clear_events(&self) {
        if let Ok(mut v) = EVENTS.lock() {
            v.retain(|(h, _)| *h != self.hwnd);
        }
    }
}

/// `clip_cursor_for_test` で掛けたカーソルの動く範囲 (`ClipCursor`) を外す値。フィクスチャの実機テスト専用 (D-151)。
/// カーソルは共有の資源なので、掛けたら必ず外す (Microsoft Learn の ClipCursor)。外す処理は 2 つあり、どちらか先に
/// 来た方が 1 回だけ外す: `Drop` (パニックで巻き戻るときも) と、`max` 経ったら外す見張りのスレッド (テストが固まっても
/// 範囲が残らないように)。`Drop` は見張りのスレッドの終わりを待つので、`Drop` の後に見張りが外すことは無い
#[doc(hidden)]
pub struct ClipCursorGuard {
    /// 外したか (見張りと `Drop` のどちらが先でも、`ClipCursor(NULL)` は 1 回だけ)
    released: Arc<AtomicBool>,
    /// 見張りを起こす合図 (落とすと見張りの待ちが切れる)
    wake: Option<mpsc::Sender<()>>,
    watcher: Option<JoinHandle<()>>,
}

/// まだ外していなければ範囲を外す (`ClipCursor(NULL)`)。外せなくても続ける (外すのは後始末で、返す先が無い)
fn release_clip(released: &AtomicBool) {
    if !released.swap(true, Ordering::SeqCst) {
        // SAFETY: NULL を渡すと範囲を外すだけで、ポインタは読まれない (Microsoft Learn の ClipCursor)。
        unsafe { ClipCursor(std::ptr::null()) };
    }
}

/// `Rect` を `ClipCursor` の RECT の 4 辺 (左, 上, 右, 下。右と下は含まない) に直す (純関数)。幅か高さが 0 か、
/// 右か下が i32 に収まらなければ `None`
fn clip_edges(r: Rect) -> Option<(i32, i32, i32, i32)> {
    if r.w == 0 || r.h == 0 {
        return None;
    }
    let right = r.x.checked_add(i32::try_from(r.w).ok()?)?;
    let bottom = r.y.checked_add(i32::try_from(r.h).ok()?)?;
    Some((r.x, r.y, right, bottom))
}

/// カーソルの動く範囲を `r` (物理ピクセルの画面座標) に絞り、外す値を返す。フィクスチャの実機テスト専用 (D-151)。
/// `max` 経つと見張りのスレッドが外す (返した値の `Drop` でも外す)。掛けた時点でカーソルが範囲の外なら、OS が
/// 範囲の中へ寄せる。`r` が空か、`ClipCursor` か見張りのスレッドの起動に失敗したら `Err` (掛けていれば外してから返す)。
/// 範囲はフィクスチャの中に置く (判定が壊れていてもクリックがフィクスチャに落ちるように。D-151)。
/// 製品の経路から呼ばない (実行時ガードを通らずに、利用者と共有のカーソルを絞る)
#[doc(hidden)]
pub fn clip_cursor_for_test(r: Rect, max: Duration) -> Result<ClipCursorGuard, String> {
    let (left, top, right, bottom) =
        clip_edges(r).ok_or_else(|| format!("範囲が空か大きすぎる: {r}"))?;
    let rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    // SAFETY: rect は呼び出しの間生きている読み取り専用の RECT。関数はそこを読むだけ。
    if unsafe { ClipCursor(&rect) } == 0 {
        return Err(format!(
            "ClipCursor が失敗 (GetLastError={})",
            super::last_error()
        ));
    }
    let released = Arc::new(AtomicBool::new(false));
    let (wake, rx) = mpsc::channel::<()>();
    let flag = released.clone();
    let spawned = std::thread::Builder::new()
        .name("ai-cu-clip-watch".into())
        .spawn(move || {
            // 期限切れでも、合図でも、送り手が落ちても外す
            let _ = rx.recv_timeout(max);
            release_clip(&flag);
        });
    match spawned {
        Ok(watcher) => Ok(ClipCursorGuard {
            released,
            wake: Some(wake),
            watcher: Some(watcher),
        }),
        Err(e) => {
            release_clip(&released);
            Err(format!("見張りのスレッドを起こせない ({e})。範囲は外した"))
        }
    }
}

impl Drop for ClipCursorGuard {
    fn drop(&mut self) {
        release_clip(&self.released);
        // 合図を送ってから送り手を落とし、見張りの終わりを待つ (待ちは合図ですぐ切れる)
        if let Some(wake) = self.wake.take() {
            let _ = wake.send(());
        }
        if let Some(t) = self.watcher.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FixtureWindow {
    fn drop(&mut self) {
        // 閉じる前に生存の印を偽にする (残った `FixtureStaller` が閉じた後の窓に置かないように。D-108)
        // 同じロックを取るので、`stall` が確かめてから置くまでの途中とは重ならない (置き終わってから偽にする)
        *lock_alive(&self.alive) = false;
        // 隠れるだけの設定を先に外す (外さないと WM_CLOSE で隠れるだけで、メッセージループが終わらず join が返らない)
        self.set_hide_on_close(false);
        // 押下の眠りも外す (閉じた後のハンドルが再利用されても、別の窓を眠らせないように。D-174)
        self.set_keydown_delay(None);
        // サインアウトの計画も、閉じる前に外す (同じ理由。残すと、使い回された窓がプロセスごと終わらせうる。D-252)
        self.set_end_session(None);
        button_click_counts().retain(|(h, _)| *h != self.hwnd);
        // SAFETY: このフィクスチャのウィンドウに WM_CLOSE を送るだけ (既に無ければ失敗するだけ)。
        unsafe { PostMessageW(self.handle(), WM_CLOSE, 0, 0) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // 窓が閉じるときにも活性の知らせが届きうるので、窓のスレッドが終わってから消す (D-264)
        forget_nc_activations(self.hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::normalize_newlines;

    // 窓は開かない。子の定数の形だけを見る (クライアント領域に収まることは tests/fixture_real.rs の実機テストで見る)

    #[test]
    fn fixture_child_rects_do_not_overlap() {
        assert!(
            !FIXTURE_BUTTON_RECT.intersects(&FIXTURE_EDIT_RECT),
            "button={FIXTURE_BUTTON_RECT:?} edit={FIXTURE_EDIT_RECT:?}"
        );
    }

    /// パスワード欄はクライアント領域 (640x400 の窓の内側) の左上に収まり、右と下に親の空いた所が残る (D-090)
    #[test]
    fn fixture_password_rect_leaves_parent_space() {
        let client = Rect::new(0, 0, 600, 360);
        assert!(
            client.contains_rect(&FIXTURE_PASSWORD_RECT),
            "{FIXTURE_PASSWORD_RECT:?}"
        );
        assert!(!FIXTURE_PASSWORD_RECT.contains(Point::new(400, 300)));
        assert_eq!(FIXTURE_PASSWORD_TEXT.chars().count(), 12);
    }

    /// 帯は窓の上端から高さの手前まで。窓より上の点は帯に入らず、上端が負の座標でも同じ (D-132)
    #[test]
    fn in_caption_band_covers_only_the_top_strip() {
        assert!(in_caption_band(100, 100));
        assert!(in_caption_band(100 + FIXTURE_CAPTION_HEIGHT - 1, 100));
        assert!(!in_caption_band(100 + FIXTURE_CAPTION_HEIGHT, 100));
        assert!(!in_caption_band(99, 100));
        assert!(in_caption_band(-90, -100));
    }

    /// 眠りを置いてよいのは、生存の印が真で、持ち主が自分の pid (0 でない) のときだけ (D-108)
    #[test]
    fn may_post_requires_alive_and_own_pid() {
        let me = std::process::id();
        assert!(may_post(true, me, me));
        assert!(!may_post(false, me, me));
        assert!(!may_post(true, me + 1, me));
        assert!(!may_post(true, 0, me));
        // pid 0 は読めない印なので、0 同士でも置かない
        assert!(!may_post(true, 0, 0));
    }

    /// サインアウトの知らせには、計画を付けた窓だけが計画どおりに答え、受けた順に記録する。「終わらない」(wParam 0) では、
    /// 終わる計画があっても終わらない (終わると、このテストのプロセスごと落ちる)。D-252
    #[test]
    fn end_session_plan_answers_and_records_per_window() {
        // 窓は作らない。下の番号は、窓の手続きと一覧の照合にだけ使う
        const PLANNED: usize = 0xDEAD_0001;
        const OTHER: usize = 0xDEAD_0002;
        // SAFETY: 計画のある番号へのサインアウトの知らせでは、窓の手続きは一覧を引いて値を返すだけで、番号を Win32 に
        //         渡さず、ポインタも読まない。
        let send = |msg, wparam| unsafe { wndproc(PLANNED as HWND, msg, wparam, 0) };
        for agree in [true, false] {
            plan_end_session(
                PLANNED,
                Some(EndSessionPlan {
                    agree,
                    exit: Some((Duration::ZERO, 7)),
                }),
            );
            assert_eq!(send(WM_QUERYENDSESSION, 0), LRESULT::from(agree));
            assert_eq!(send(WM_ENDSESSION, 0), 0);
            // 付け替えると、前の回の記録は残らない
            let seen: Vec<_> = end_session_entries()
                .iter()
                .filter(|e| e.hwnd == PLANNED)
                .map(|e| e.seen.clone())
                .collect();
            assert_eq!(seen, [vec![(WM_QUERYENDSESSION, 0), (WM_ENDSESSION, 0)]]);
        }
        let other = |msg| receive_end_session(OTHER as HWND, msg, 0).is_none();
        assert!(other(WM_QUERYENDSESSION) && other(WM_ENDSESSION));
        // 窓が壊れたら、終わる計画だけが外れる。外れていなければ、次の「終わる」でこのプロセスごと落ちる。
        // WM_DESTROY の処理は呼んだスレッドに WM_QUIT を置くので、別のスレッドで呼ぶ
        std::thread::spawn(|| {
            // SAFETY: WM_DESTROY の処理は一覧から番号を外し、このスレッドに WM_QUIT を置くだけで、番号を Win32 に
            //         渡さず、ポインタも読まない。
            unsafe { wndproc(PLANNED as HWND, WM_DESTROY, 0, 0) }
        })
        .join()
        .unwrap();
        assert_eq!(send(WM_ENDSESSION, 1), 0);
        plan_end_session(PLANNED, None);
        assert!(receive_end_session(PLANNED as HWND, WM_ENDSESSION, 1).is_none());
    }

    /// 数えるのは子のボタンの `BN_CLICKED` だけで、フィクスチャごとに分かれる。メニューの `WM_COMMAND` (lparam が 0) と、
    /// ほかの知らせ (上位の語が 0 でない) は数えない (D-260)。窓は作らず、番号は一覧の照合にだけ使う
    #[test]
    fn button_clicks_count_only_bn_clicked_per_window() {
        const PARENT: usize = 0xDEAD_0021;
        const OTHER: usize = 0xDEAD_0022;
        const CHILD: LPARAM = 0xDEAD_0023;
        let id = FIXTURE_BUTTON_ID as WPARAM;
        let count = |w, l| count_button_click(PARENT as HWND, w, l);
        count(id, 0);
        count((5 << 16) | id, CHILD);
        assert_eq!(button_clicks_of(PARENT), 0);
        count(id, CHILD);
        count(id, CHILD);
        assert_eq!(button_clicks_of(PARENT), 2);
        assert_eq!(button_clicks_of(OTHER), 0);
        button_click_counts().retain(|(h, _)| *h != PARENT);
    }

    /// 活性の知らせは受けた順にフィクスチャごとに分けて残り、消すのも名指した窓の分だけで、`events` の記録には
    /// 混ざらない (D-264)。窓は作らず、番号は一覧の照合にだけ使う
    #[test]
    fn nc_activations_keep_order_per_window_outside_events() {
        const FLASHED: usize = 0xDEAD_0031;
        const OTHER: usize = 0xDEAD_0032;
        for w in [0, 1, 0] {
            record_nc_activation(FLASHED as HWND, w);
        }
        record_nc_activation(OTHER as HWND, 1);
        assert_eq!(nc_activations_of(FLASHED), [false, true, false]);
        assert_eq!(nc_activations_of(OTHER), [true]);
        assert!(
            !EVENTS
                .lock()
                .unwrap()
                .iter()
                .any(|(h, _)| [FLASHED, OTHER].contains(h))
        );
        forget_nc_activations(FLASHED);
        assert!(nc_activations_of(FLASHED).is_empty());
        assert_eq!(nc_activations_of(OTHER), [true]);
        forget_nc_activations(OTHER);
    }

    /// 4 辺は右と下を含まない形 (x + w、y + h)。空の範囲と i32 に収まらない辺は掛けない (D-151)
    #[test]
    fn clip_edges_converts_rect_and_rejects_empty_or_overflow() {
        assert_eq!(
            clip_edges(Rect::new(960, 540, 320, 400)),
            Some((960, 540, 1280, 940))
        );
        assert_eq!(
            clip_edges(Rect::new(-1920, -10, 1920, 20)),
            Some((-1920, -10, 0, 10))
        );
        assert_eq!(clip_edges(Rect::new(0, 0, 0, 10)), None);
        assert_eq!(clip_edges(Rect::new(0, 0, 10, 0)), None);
        assert_eq!(clip_edges(Rect::new(i32::MAX - 5, 0, 10, 10)), None);
        assert_eq!(clip_edges(Rect::new(0, 0, 10, u32::MAX)), None);
    }

    /// 切られた子つきのフィクスチャの形 (D-176): 入れ物はクライアント領域 (640x400 の窓の内側。余裕を見て 600x360 で見る) に収まり、収まった
    /// ボタンの中心は入れ物の内側 (縁の 1 px を引いたクライアント領域) に、はみ出したボタンの中心は入れ物の外で
    /// 親のクライアント領域の中にある。題名に clipped の語が無い (tree の印の断言が題名で空振りしないため)
    #[test]
    fn fixture_clip_rects_put_only_hidden_center_outside_the_box() {
        let client = Rect::new(0, 0, 600, 360);
        assert!(client.contains_rect(&FIXTURE_CLIP_BOX_RECT));
        let box_client = Rect::new(
            0,
            0,
            FIXTURE_CLIP_BOX_RECT.w - 2,
            FIXTURE_CLIP_BOX_RECT.h - 2,
        );
        assert!(box_client.contains(FIXTURE_CLIP_VISIBLE_RECT.center()));
        let hidden = FIXTURE_CLIP_HIDDEN_RECT.center();
        assert!(!box_client.contains(hidden));
        let box_origin = Point::new(FIXTURE_CLIP_BOX_RECT.x + 1, FIXTURE_CLIP_BOX_RECT.y + 1);
        assert!(client.contains(Point::new(box_origin.x + hidden.x, box_origin.y + hidden.y)));
        assert!(!FIXTURE_CLIP_VISIBLE_RECT.intersects(&FIXTURE_CLIP_HIDDEN_RECT));
        for text in [FIXTURE_CLIP_VISIBLE_TEXT, FIXTURE_CLIP_HIDDEN_TEXT] {
            assert!(!text.contains("clipped"), "{text}");
        }
    }

    /// 下に回す (負の回転量) と上へ、1 ノッチで `FIXTURE_SCROLL_STEP_PX`。1 ノッチに満たない回転量は割合で動く。
    /// `wparam` の上位の語は符号つきで読む (D-255)
    #[test]
    fn scroll_step_px_follows_wheel_direction_and_notches() {
        assert_eq!(scroll_step_px(-120), -FIXTURE_SCROLL_STEP_PX);
        assert_eq!(scroll_step_px(120), FIXTURE_SCROLL_STEP_PX);
        assert_eq!(scroll_step_px(-360), -3 * FIXTURE_SCROLL_STEP_PX);
        assert_eq!(scroll_step_px(60), FIXTURE_SCROLL_STEP_PX / 2);
        assert_eq!(scroll_step_px(0), 0);
        assert_eq!(wheel_delta(0xFF88_0000), -120);
        // 下位の語 (修飾キーとボタンの印) は混ぜない
        assert_eq!(wheel_delta(0x0078_000C), 120);
    }

    /// 印はビット 30 だけで決め、数は下位 16 ビットだけを読む (間のスキャンコードと、Alt の印のビット 29 は混ぜない)。D-256
    #[test]
    fn auto_repeat_count_reads_bit_30_and_low_word() {
        assert_eq!(auto_repeat_count(3), None);
        assert_eq!(auto_repeat_count((1 << 30) | 3), Some(3));
        assert_eq!(auto_repeat_count((1 << 29) | 3), None);
        // 上矢印の形: スキャンコード 0x48 と、拡張キーの印 (ビット 24)
        assert_eq!(auto_repeat_count(0x4148_0001), Some(1));
        assert_eq!(auto_repeat_count(0x0148_0001), None);
    }

    /// ずれは入れ物ごとに積もり、一覧に無い入れ物 (動かない `open_with_clipped`) では何も起きない (D-255)。窓は作らず、
    /// 番号は一覧の照合にだけ使う
    #[test]
    fn advance_scroll_box_accumulates_only_for_registered_boxes() {
        const BOX: usize = 0xDEAD_0011;
        const PARENT: usize = 0xDEAD_0012;
        const OTHER: usize = 0xDEAD_0013;
        scroll_boxes().push(ScrollBox {
            container: BOX,
            parent: PARENT,
            offset: 0,
        });
        assert_eq!(advance_scroll_box(BOX, -120), Some((PARENT, -40)));
        assert_eq!(advance_scroll_box(BOX, -120), Some((PARENT, -80)));
        assert_eq!(advance_scroll_box(BOX, 120), Some((PARENT, -40)));
        assert_eq!(advance_scroll_box(OTHER, -120), None);
        scroll_boxes().retain(|b| b.container != BOX);
        assert_eq!(advance_scroll_box(BOX, -120), None);
    }

    /// 実機テスト (`fixture_real_scroll_until_stops_when_button_is_visible`) の前提: はみ出したボタンの中心は、下へ
    /// 1 ノッチではまだ入れ物の外、2 ノッチで中に入り、上へ回すと遠ざかる (D-255)
    #[test]
    fn hidden_button_enters_the_box_at_the_second_notch() {
        let inner_h = FIXTURE_CLIP_BOX_RECT.h as i32 - 2;
        let center_y = |delta| FIXTURE_CLIP_HIDDEN_RECT.center().y + scroll_step_px(delta);
        assert!(center_y(-120) >= FIXTURE_CLIP_BOX_RECT.h as i32);
        assert!((0..inner_h).contains(&center_y(-240)));
        assert!(center_y(120) > center_y(0));
    }

    #[test]
    fn fixture_edit_text_has_crlf_and_two_lines() {
        assert!(FIXTURE_EDIT_TEXT.contains("\r\n"));
        assert_eq!(
            normalize_newlines(FIXTURE_EDIT_TEXT),
            "一行目 fixture\n二行目 テキスト"
        );
    }
}
