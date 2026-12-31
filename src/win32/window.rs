//! ウィンドウとプロセスの情報 (フォアグラウンドガードの判定材料)。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_WINDOW_HANDLE, ERROR_TIMEOUT, GetLastError, HANDLE, HWND, POINT,
    RECT, SetLastError, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, GetWindowRgnBox, MONITOR_DEFAULTTONEAREST, MONITORINFO, MapWindowPoints,
    MonitorFromRect, MonitorFromWindow,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_NATIVE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx,
    ENDSESSION_LOGOFF, EnumWindows, FLASHW_ALL, FLASHWINFO, FindWindowExW, FlashWindowEx,
    GA_PARENT, GA_ROOT, GA_ROOTOWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW,
    GetClientRect, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowDisplayAffinity,
    GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, HTCAPTION,
    InternalGetWindowText, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    LWA_ALPHA, LWA_COLORKEY, PostMessageW, RealChildWindowFromPoint, SMTO_ABORTIFHUNG,
    SMTO_ERRORONEXIT, SMTO_NORMAL, SW_MINIMIZE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED,
    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SendMessageTimeoutW, SendNotifyMessageW, SetForegroundWindow,
    SetWindowPos, ShowWindowAsync, WDA_EXCLUDEFROMCAPTURE, WINDOWPLACEMENT, WM_CLOSE,
    WM_ENDSESSION, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST, WM_NULL, WM_QUERYENDSESSION,
    WPF_RESTORETOMAXIMIZED, WS_CAPTION, WS_EX_LAYERED, WS_EX_LAYOUTRTL, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP, WindowFromPoint,
};

use crate::device::{
    ClickReceiver, CoverTraits, HiddenWindow, PostedClick, ShowCmd, StackWindow, TopWindow,
    WindowGeometry, WindowInfo, WindowOwner, WindowPlacement, WindowPresence,
};
use crate::end_session::SendOutcome;
use crate::geometry::{Point, Rect};

/// マウスのメッセージの wParam の「左ボタンが押されている」(Microsoft Learn の WM_LBUTTONDOWN)。windows-sys では今の
/// features に無いので、値をここに置く (D-260)
pub(crate) const MK_LBUTTON: usize = 0x0001;

/// 閉じ忘れを防ぐハンドルの持ち主。
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: OpenProcess / OpenProcessToken が返した有効なハンドルで、ここで 1 回だけ閉じる。
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn hwnd_value(h: HWND) -> usize {
    h as usize
}

fn root_of(h: HWND) -> HWND {
    // SAFETY: GetAncestor は無効なハンドルに対しては null を返すだけで、メモリを参照しない。
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    if root.is_null() { h } else { root }
}

/// 前面のウィンドウ (ルート)。無ければ None。
pub fn foreground() -> Option<WindowInfo> {
    // SAFETY: 引数なし。前面のウィンドウのハンドル (無ければ null) を返すだけ。
    let h = unsafe { GetForegroundWindow() };
    if h.is_null() {
        None
    } else {
        Some(info(root_of(h)))
    }
}

pub fn foreground_hwnd() -> usize {
    // SAFETY: 引数なし。前面のウィンドウのハンドル (無ければ null) を返すだけ。
    let h = unsafe { GetForegroundWindow() };
    if h.is_null() {
        0
    } else {
        hwnd_value(root_of(h))
    }
}

/// `hwnd` のルート (`GA_ROOT`) の窓の情報を、題名を読まずに返す。0 なら None。前面の切り替わりの記録 (D-166) が
/// 使う (履歴の判定は題名を使わないので、題名は記録にも残らない)。消えた窓のハンドルなら pid 0 の情報になる
pub fn root_info_untitled(hwnd: usize) -> Option<WindowInfo> {
    if hwnd == 0 {
        None
    } else {
        Some(info_untitled(root_of(hwnd as HWND)))
    }
}

/// 座標の下のウィンドウのルート。
pub fn root_at(p: Point) -> usize {
    // SAFETY: POINT を値で渡し、ハンドル (無ければ null) を受け取るだけ。
    let h = unsafe { WindowFromPoint(POINT { x: p.x, y: p.y }) };
    if h.is_null() {
        0
    } else {
        hwnd_value(root_of(h))
    }
}

pub fn at_point(p: Point) -> Option<WindowInfo> {
    // SAFETY: POINT を値で渡し、ハンドル (無ければ null) を受け取るだけ。
    let h = unsafe { WindowFromPoint(POINT { x: p.x, y: p.y }) };
    if h.is_null() {
        None
    } else {
        Some(info(root_of(h)))
    }
}

fn read_wide(f: impl FnOnce(*mut u16, i32) -> i32, cap: usize) -> String {
    let mut buf = vec![0u16; cap];
    let n = f(buf.as_mut_ptr(), cap as i32);
    let n = usize::try_from(n).unwrap_or(0).min(cap);
    String::from_utf16_lossy(&buf[..n])
}

/// 窓の題名 (512 単位まで)。題名の読みはここ 1 か所にまとめ、`InternalGetWindowText` で読む。
/// `GetWindowTextW` / `GetWindowTextLengthW` は使わない: 自プロセスの窓には時間切れなしの WM_GETTEXT /
/// WM_GETTEXTLENGTH を送り、相手のスレッドがメッセージを汲まなければ止まる (Microsoft Learn の GetWindowText の
/// Remarks)。ai-cu は画面の縁の枠のスレッドの窓 (D-093) と各スレッドの IME の窓を持つ。他プロセスの窓では
/// 結果が同じ (D-099、D-105)。Learn の Remarks は他プロセスの帯 (caption) の無い窓に `GetWindowTextW` が空を返すと
/// 書くが、この PC では帯の無い題名つきの窓を含めて食い違いが無かった (D-105 の追記)。
fn window_title(h: HWND) -> String {
    // SAFETY: バッファの先頭と、その要素数 (cap) を渡す。InternalGetWindowText は cchmaxcount を超えて
    // 書かず、メッセージを送らない (窓の構造体から読む)。無効なハンドルなら 0 が返る。
    read_wide(|p, n| unsafe { InternalGetWindowText(h, p, n) }, 512)
}

fn info(h: HWND) -> WindowInfo {
    let mut w = info_untitled(h);
    w.title = window_title(h);
    w
}

/// 題名を読まない `info` (pid、クラス、実行ファイル名、管理者権限か。`title` は空)。撮影の判定 (D-077) に使う。
fn info_untitled(h: HWND) -> WindowInfo {
    let mut pid = 0u32;
    // SAFETY: pid は書き込み可能な u32。ハンドルが無効なら 0 が返り、pid は 0 のまま。
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    // SAFETY: バッファの先頭と、その要素数 (cap) を渡す。関数は cap を超えて書かない。
    let class = read_wide(|p, n| unsafe { GetClassNameW(h, p, n) }, 256);
    let (process, elevated) = process_info(pid);
    WindowInfo {
        hwnd: hwnd_value(h),
        pid,
        process,
        class,
        title: String::new(),
        elevated,
    }
}

fn token_elevated(process: HANDLE) -> Option<bool> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: process は有効なプロセスのハンドル (または現在のプロセスの擬似ハンドル)。token は書き込み先。
    let ok = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) };
    if ok == 0 || token.is_null() {
        return None;
    }
    let token = OwnedHandle(token);
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret = 0u32;
    // SAFETY: token は TOKEN_QUERY で開いた有効なハンドル。出力先は TOKEN_ELEVATION の大きさの領域で、その大きさを渡す。
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        )
    };
    if ok == 0 {
        None
    } else {
        Some(elevation.TokenIsElevated != 0)
    }
}

/// プロセスを PROCESS_QUERY_LIMITED_INFORMATION で開く。pid が 0 か開けなければ None。
fn open_limited(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 {
        return None;
    }
    // SAFETY: 権限の定数と pid を渡すだけ。失敗すれば null が返る。
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        None
    } else {
        Some(OwnedHandle(h))
    }
}

/// 名前を読む最初の容量 (文字数)。普段はこの 1 回で読める。
const IMAGE_NAME_CAP: usize = 1024;
/// 最初の読みが失敗したときに 1 回だけ読み直す容量 (文字数。拡張パスの上限)。
const IMAGE_NAME_CAP_WIDE: usize = 32768;

/// 実行ファイル名を読む手順 (unsafe なし。D-145)。`query(flag, cap)` は形 `flag`
/// (`PROCESS_NAME_WIN32` か `PROCESS_NAME_NATIVE`) と容量 `cap` (文字数) でパスを読み、失敗なら誤りの値を返す。
/// 形は WIN32 → NATIVE の順。各形で `IMAGE_NAME_CAP` で読み、失敗なら誤りの値を問わず `IMAGE_NAME_CAP_WIDE` で
/// 1 回だけ読み直す (足りないときの誤りの値は QueryFullProcessImageNameW の文書に無いので、値で絞らない)。
/// 読めたパスの `\` 区切りの最後の要素が空でなければそれを返し、空なら次の形へ進む。どちらも駄目なら空の文字列。
fn image_name_from(mut query: impl FnMut(u32, usize) -> Result<OsString, u32>) -> String {
    for flag in [PROCESS_NAME_WIN32, PROCESS_NAME_NATIVE] {
        let path = query(flag, IMAGE_NAME_CAP).or_else(|_| query(flag, IMAGE_NAME_CAP_WIDE));
        let Ok(path) = path else { continue };
        let path = path.to_string_lossy();
        let last = path.rsplit('\\').next().unwrap_or_default();
        if !last.is_empty() {
            return last.to_owned();
        }
    }
    String::new()
}

/// 開いたプロセスの実行ファイル名。読めなければ空 (読みの手順は `image_name_from`)。
/// `h` は `open_limited` で開いたハンドルだけを渡す (下の SAFETY の前提)。
fn image_name(h: &OwnedHandle) -> String {
    image_name_from(|flag, cap| {
        let mut buf = vec![0u16; cap];
        let mut len = cap as u32;
        // SAFETY: h は PROCESS_QUERY_LIMITED_INFORMATION で開いた有効なハンドル。flag は PROCESS_NAME_WIN32 か
        // PROCESS_NAME_NATIVE。buf は cap 文字 (u16 で cap 要素) の書き込み可能な領域で、len は入力で容量 (文字数)、
        // 成功時の出力で書いた文字数 (NUL を除く) になる。失敗時の len の値は文書に無いので使わない。
        let ok = unsafe { QueryFullProcessImageNameW(h.0, flag, buf.as_mut_ptr(), &mut len) };
        if ok == 0 {
            // 失敗の直後、他の Win32 を呼ぶ前に読む
            return Err(super::last_error());
        }
        Ok(OsString::from_wide(&buf[..(len as usize).min(buf.len())]))
    })
}

/// 実行ファイル名だけ (管理者権限かは読まない)。開けないプロセスは空。
fn process_name(pid: u32) -> String {
    open_limited(pid)
        .map(|h| image_name(&h))
        .unwrap_or_default()
}

/// (実行ファイル名, 管理者権限か)。開けないプロセスは ("", None)。開くのは 1 回で、名前と権限を同じハンドルから読む。
fn process_info(pid: u32) -> (String, Option<bool>) {
    match open_limited(pid) {
        None => (String::new(), None),
        Some(h) => (image_name(&h), token_elevated(h.0)),
    }
}

unsafe extern "system" fn collect_hwnd(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
    // SAFETY: lparam は top_level_hwnds が渡した、生きている Vec<usize> への排他的なポインタ。
    // EnumWindows は同じスレッドで同期的にこの関数を呼ぶので、その間 Vec は他から触られない。
    let out = unsafe { &mut *(lparam as *mut Vec<usize>) };
    out.push(hwnd as usize);
    1
}

/// 見えていて題名のあるトップレベルのウィンドウ (ツールウィンドウを除く)。TUI の候補の一覧に使う (読み取りだけ)。
pub fn top_level_windows() -> Vec<WindowInfo> {
    top_level_windows_detailed()
        .into_iter()
        .map(|w| w.info)
        .collect()
}

/// 別の仮想デスクトップにあるなど、DWM が隠している (cloaked) ウィンドウか。
fn cloaked(h: HWND) -> bool {
    let mut value: u32 = 0;
    // SAFETY: 出力先は u32 の領域で、その大きさを渡す。DWMWA_CLOAKED は DWORD を書く。失敗したら 0 のまま。
    let hr = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED as u32,
            (&mut value as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr >= 0 && value != 0
}

/// 「見えている」の判定の元 (D-099。純関数)。`visible` は `IsWindowVisible`、`cloaked` は DWM の cloaked。
/// 見えていて cloaked でなければ `None` (見えている。`hidden_windows` に入れない)。それ以外は `Some(c)` で、
/// `c` は見えるが cloaked (別の仮想デスクトップなど) のときだけ真。見えず cloaked の窓は `Some(false)` (hidden)
pub fn hidden_state(visible: bool, cloaked: bool) -> Option<bool> {
    if visible && !cloaked {
        None
    } else {
        Some(visible && cloaked)
    }
}

/// 窓の見え方を読んで `hidden_state` に渡す (D-099)。`shown` と `hidden_top_windows` はこの読み 1 つを使い、
/// 2 つの一覧 (見えている窓と `hidden_windows`) が重ならず漏れないようにする。
fn visibility(h: HWND) -> Option<bool> {
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルや見えないウィンドウなら 0 が返り、メモリは参照しない。
    let visible = unsafe { IsWindowVisible(h) } != 0;
    hidden_state(visible, cloaked(h))
}

/// 見えているトップレベルの窓か (`IsWindowVisible` が真で cloaked でない)。読みは `visibility` 1 つ (D-099)
fn shown(h: HWND) -> bool {
    visibility(h).is_none()
}

/// 見えている枠の矩形 (物理ピクセル)。DWM の枠 (影を除く) が取れなければ GetWindowRect。
fn frame_rect(h: HWND) -> Option<Rect> {
    frame_rect_with_source(h).map(|(r, _)| r)
}

/// `frame_rect` と、DWM の枠が取れたか (偽なら `GetWindowRect` の予備で、見えない縁の分だけ大きい)。
fn frame_rect_with_source(h: HWND) -> Option<(Rect, bool)> {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 出力先は RECT の領域で、その大きさを渡す。DWMWA_EXTENDED_FRAME_BOUNDS は RECT を書く。
    let hr = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut r as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if hr < 0 {
        // SAFETY: 書き込み可能な RECT を渡すだけ。失敗したら 0 が返る。
        if unsafe { GetWindowRect(h, &mut r) } == 0 {
            return None;
        }
    }
    let (w, ht) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || ht <= 0 {
        return None;
    }
    Some((Rect::new(r.left, r.top, w as u32, ht as u32), hr >= 0))
}

/// その点が、ウィンドウの題名の帯 (ドラッグで動かせる部分。ボタンやタブではない) か。
/// 相手のウィンドウに `WM_NCHITTEST` で問い合わせる。応答しないアプリで固まらないよう、短い待ち時間で打ち切る。
/// 問い合わせだけで、入力も状態の変更も起こさない。
pub fn is_caption(hwnd: usize, p: Point) -> bool {
    // MAKELPARAM(x, y): 下位 16 ビットに x、上位 16 ビットに y (どちらも符号付き 16 ビットとして解釈される)
    let lparam = ((u32::from(p.y as u16) << 16) | u32::from(p.x as u16)) as LPARAM;
    let mut result: usize = 0;
    // SAFETY: hwnd は列挙で得たウィンドウのハンドルの値 (無効なら失敗して 0 が返るだけ)。result は書き込み可能な usize。
    // SMTO_ABORTIFHUNG と 100 ms の待ちで、相手が応答しなくても戻る。
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd as HWND,
            WM_NCHITTEST,
            0,
            lparam,
            SMTO_ABORTIFHUNG,
            100,
            &mut result,
        )
    };
    ok != 0 && result as u32 == HTCAPTION
}

/// 1 つのウィンドウの情報、枠の矩形、最小化の状態 (絞り込みはしない)。枠の矩形が取れなければ None。
pub fn describe(hwnd: usize) -> Option<TopWindow> {
    let h = hwnd as HWND;
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルや最小化していないウィンドウなら 0 が返る。
    let minimized = unsafe { IsIconic(h) } != 0;
    // 最小化したウィンドウの矩形は画面の外 (-32000 など) なので出さない
    let rect = if minimized {
        None
    } else {
        Some(frame_rect(h)?)
    };
    Some(TopWindow {
        info: info(h),
        rect,
        minimized,
    })
}

/// トップレベルのウィンドウのハンドルすべて (`EnumWindows`。見えるか、ツールウィンドウか、cloaked かで絞らない)。
/// Z 順 (前面から奥へ)。読み取りだけ (D-074)。戻り値の成否は見ない (途中で止まっても、集めた分を返す)。
/// `EnumWindows` に出ない窓 (IME の候補の窓など。`WindowFromPoint` には当たる。D-250) は入らない。その窓も要る
/// 撮影の判定は、`stack_windows` が別にたどって足す (D-251)。
pub fn top_level_hwnds() -> Vec<usize> {
    let mut hwnds: Vec<usize> = Vec::new();
    // SAFETY: コールバックは上の collect_hwnd で、lparam は呼び出しの間だけ生きている hwnds を指す。
    // EnumWindows は戻る前にすべての呼び出しを終える。
    unsafe { EnumWindows(Some(collect_hwnd), &mut hwnds as *mut Vec<usize> as LPARAM) };
    hwnds
}

/// 見えていて題名のあるトップレベルのウィンドウ (ツールウィンドウと cloaked を除く)。Z 順 (前面から奥へ)。
/// 読み取りだけで、入力も撮影もしない。
pub fn top_level_windows_detailed() -> Vec<TopWindow> {
    top_level_hwnds()
        .into_iter()
        .map(|v| v as HWND)
        .filter(|&h| {
            // 見えていて cloaked でない (判定の元は `hidden_state`。D-099)
            let visible = shown(h);
            let ex = ex_style(h);
            // ツールウィンドウかを見る前に全部の窓の題名を読むのはわざと (短絡させない): 自プロセスの
            // ツールウィンドウにもメッセージを送らない読みを、実機テスト
            // `fixture_real_window_reads_do_not_wait_on_stalled_own_window` で撃つため (D-105)
            let titled = !window_title(h).is_empty();
            visible && listed_style(titled, ex)
        })
        .filter_map(|h| describe(h as usize))
        .collect()
}

/// 窓の拡張スタイル (`GWL_EXSTYLE`)。無効なハンドル (既に無い窓) なら 0。読み取りだけ。
fn ex_style(h: HWND) -> u32 {
    // SAFETY: ハンドルの値を渡すだけ。GWL_EXSTYLE の読み取りだけで、既に無いウィンドウなら 0 が返る。
    unsafe { GetWindowLongW(h, GWL_EXSTYLE) as u32 }
}

/// 窓のスタイル (`GWL_STYLE`)。無効なハンドル (既に無い窓) なら 0。読み取りだけ。
fn win_style(h: HWND) -> u32 {
    // SAFETY: ハンドルの値を渡すだけ。GWL_STYLE の読み取りだけで、既に無いウィンドウなら 0 が返る。
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 }
}

/// ポップアップらしい窓の形か (名指しで後に回す印。D-143)。`WS_EX_NOACTIVATE` を持つか、`WS_POPUP` で題名の帯
/// (`WS_CAPTION` = `WS_BORDER | WS_DLGFRAME` の両方) がそろわないとき真。所有者と `WS_EX_TOPMOST` は見ない
/// (普通のダイアログと、常に手前にした本体を後に回さない)。経験則で、確かめたのは Windows 11 のメモ帳の
/// ツールチップ (PopupHost) だけ
pub fn popup_style(style: u32, ex: u32) -> bool {
    ex & WS_EX_NOACTIVATE != 0 || (style & WS_POPUP != 0 && style & WS_CAPTION != WS_CAPTION)
}

/// 窓がポップアップらしいか (`popup_style`。D-143)。スタイルを 1 回だけ読み、0 なら真: 無効なハンドルは 0 に読め、
/// 列挙の時点で見えていたトップレベルの窓は `WS_POPUP` か `WS_CAPTION` を持つので 0 にならない (隠されて
/// `WS_VISIBLE` が落ちても 0 にはならない。推定)。読めない窓は後に回す側に倒す (列挙の後に消えた
/// ツールチップを本体より前に出さない)。メッセージを送らない (止まった窓でも止まらない。D-105)。読み取りだけ
pub fn looks_popup(hwnd: usize) -> bool {
    let h = hwnd as HWND;
    let st = win_style(h);
    if st == 0 {
        return true;
    }
    popup_style(st, ex_style(h))
}

/// 題名があり、ツールウィンドウ (`WS_EX_TOOLWINDOW`) でない窓の形か (`windows` の一覧に入る形。設定は見ない)。
/// `top_level_windows_detailed` の絞り込み、撮影の隠れの判定の読み (`cover_traits`。D-142)、隠れた窓の `plain_top`
/// (`hidden_top_windows`。D-257) の 3 つが使う
pub fn listed_style(titled: bool, ex: u32) -> bool {
    titled && ex & WS_EX_TOOLWINDOW == 0
}

/// 覆う窓の性質 (撮影の隠れの判定。D-142)。`see_through` は `stack_window` の読みのまま (見えない、cloaked、最小化、
/// 枠が取れない、読む途中で閉じられた窓は None)。`plain_top` は題名 (`window_title`。メッセージを送らない) と
/// 拡張スタイルから `listed_style` で決める。題名と拡張スタイルは `stack_window` より先に読む: 読む途中で閉じられた
/// 窓は題名が空や拡張スタイルが 0 に読めうる。`plain_top` が真に転ぶ側 (拡張スタイルが 0 でツールウィンドウの印が
/// 消える) は隠れに数える向きなので安全で、偽に転ぶ側 (題名が空に読める) は `stack_window` の最後の `IsWindow`
/// などで None に落ちる (None で、隠れに数える向き)。読み取りだけ。
pub fn cover_traits(hwnd: usize) -> Option<CoverTraits> {
    let h = hwnd as HWND;
    let plain_top = listed_style(!window_title(h).is_empty(), ex_style(h));
    let see_through = stack_window(hwnd)?.see_through;
    Some(CoverTraits {
        plain_top,
        see_through,
    })
}

/// 窓を作ったスレッドの id (`GetWindowThreadProcessId` の戻り値)。0 (無効なハンドル) なら None (D-142)。読み取りだけ。
pub fn window_thread(hwnd: usize) -> Option<u32> {
    // SAFETY: ハンドルの値を渡すだけ。pid の出力先は省略可能な引数 ([out, optional]) で、null なら書き込まない
    // (Microsoft Learn の GetWindowThreadProcessId)。無効なハンドルなら 0 が返る。
    let tid = unsafe { GetWindowThreadProcessId(hwnd as HWND, std::ptr::null_mut()) };
    (tid != 0).then_some(tid)
}

/// 窓が下の窓を透かして写しうるか (D-077)。`ex` は拡張スタイル、`layered` は `GetLayeredWindowAttributes` の
/// 結果 (フラグと alpha。呼び出しが失敗したら `None`)。`WS_EX_LAYERED` が無ければ偽 (不透明)。あれば、失敗
/// (`UpdateLayeredWindow` のピクセルごとのアルファを含む)、`LWA_COLORKEY`、255 未満の `LWA_ALPHA` のどれかで真。
/// `WS_EX_TRANSPARENT` はヒットテスト (マウスの素通し) にだけ効くので見ない。真なら覆いとみなさない (断る向き)
pub fn see_through(ex: u32, layered: Option<(u32, u8)>) -> bool {
    if ex & WS_EX_LAYERED == 0 {
        return false;
    }
    match layered {
        None => true,
        Some((flags, alpha)) => {
            flags & LWA_COLORKEY != 0 || (flags & LWA_ALPHA != 0 && alpha < 255)
        }
    }
}

/// 窓のリージョン (`GetWindowRgnBox` の結果。D-112)。`NoRegion` は ERROR (リージョンが無い、または読めない)、
/// `Empty` は NULLREGION、`Simple` は SIMPLEREGION で、矩形は窓の左上 (`GetWindowRect` の左上。DWM の枠ではない)
/// を原点にした座標。`Complex` は COMPLEXREGION と、分類できない値 (範囲外の戻り値、大きさ 0 以下の矩形)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowRegion {
    NoRegion,
    Empty,
    Simple(Rect),
    Complex,
}

/// `GetWindowRgnBox` の戻り値 `code` と RECT の 4 値を分類する (D-112)。0 (ERROR) はリージョンが無いときと
/// 読み取りの失敗を区別できないので、リージョンが無いとみなす (`NoRegion`。D-112)。1 は `Empty`、2 は幅と高さが
/// どちらも 1 以上なら `Simple`、でなければ `Complex`。3 と範囲外の値は `Complex` (断る向き)。幅と高さは i64 で
/// 引く (i32 の端の値で panic しない。2 つの i32 の正の差は u32 に必ず収まるが、変換は守りとして `try_from` で書く)
pub fn classify_region(code: i32, left: i32, top: i32, right: i32, bottom: i32) -> WindowRegion {
    match code {
        0 => WindowRegion::NoRegion,
        1 => WindowRegion::Empty,
        2 => {
            let w = i64::from(right) - i64::from(left);
            let h = i64::from(bottom) - i64::from(top);
            match (u32::try_from(w).ok(), u32::try_from(h).ok()) {
                (Some(w), Some(h)) if w >= 1 && h >= 1 => {
                    WindowRegion::Simple(Rect::new(left, top, w, h))
                }
                _ => WindowRegion::Complex,
            }
        }
        _ => WindowRegion::Complex,
    }
}

/// リージョンが枠 `frame` (画面の物理ピクセル) をまるごと覆うか (覆いに数えてよいか。D-112)。`NoRegion` は真、
/// `Empty` と `Complex` は偽。`Simple` は、窓の原点 `window_origin` (`GetWindowRect` の左上) が読めて、リージョンの
/// 矩形を画面に直した矩形 (足し算は checked。溢れたら偽) が枠を含むときだけ真。原点が読めなければ偽 (断る向き)
pub fn region_covers_frame(
    frame: Rect,
    window_origin: Option<(i32, i32)>,
    region: WindowRegion,
) -> bool {
    match region {
        WindowRegion::NoRegion => true,
        WindowRegion::Empty | WindowRegion::Complex => false,
        WindowRegion::Simple(r) => {
            let Some((ox, oy)) = window_origin else {
                return false;
            };
            match (ox.checked_add(r.x), oy.checked_add(r.y)) {
                (Some(x), Some(y)) => Rect::new(x, y, r.w, r.h).contains_rect(&frame),
                _ => false,
            }
        }
    }
}

/// リージョンの矩形を画面に直すときの原点 (`region_covers_frame` の `window_origin`。D-112)。`window_rect_origin` は
/// `GetWindowRect` の左上 (読めなければ `None`)。右から左のレイアウト (`WS_EX_LAYOUTRTL`) の窓は、SetWindowRgn の文書の
/// Note ではリージョンの座標が窓の右上を原点にする (GetWindowRgnBox の文書は RTL に触れない) ので、左上で直すと位置を取り違え、一部だけのリージョンが枠を含むように見えうる。
/// 測っていないので `None` を返し、`Simple` のリージョンなら覆いに数えない (断る向き)
pub fn region_origin(ex: u32, window_rect_origin: Option<(i32, i32)>) -> Option<(i32, i32)> {
    if ex & WS_EX_LAYOUTRTL != 0 {
        return None;
    }
    window_rect_origin
}

/// 覆いとみなさない窓か (D-077。`stack_window` の `see_through`)。層の属性で透けうる (`see_through`)、撮影から
/// 外れる (`affinity` が `WDA_EXCLUDEFROMCAPTURE`。撮った画像に写らないので奥が写る)、DWM の枠が取れず
/// `GetWindowRect` の予備の矩形 (見えない縁の分だけ大きい) しか無い (`exact_frame` が偽)、リージョンが枠を
/// まるごと覆わない (`region_full` が偽。`region_covers_frame` の答え。D-112) のどれかで真。
/// `affinity` は `GetWindowDisplayAffinity` の結果で、失敗したら `None` (撮影から外れる設定は無いとみなす)。
/// 文書は「層付きの窓でだけ成功する」と書くが、この PC (Windows 11) では層付きでない窓でも成功して値を返した
/// (`fixture_real_capture_excluded_fixture_is_not_a_cover`)。失敗は閉じられた窓などに限ると見て、外れる側には
/// 倒さない (倒すと、失敗する環境では普通の窓まで覆いでなくなり撮影がほぼ断られる)。真は断る向き
pub fn not_a_cover(
    ex: u32,
    layered: Option<(u32, u8)>,
    affinity: Option<u32>,
    exact_frame: bool,
    region_full: bool,
) -> bool {
    see_through(ex, layered)
        || affinity == Some(WDA_EXCLUDEFROMCAPTURE)
        || !exact_frame
        || !region_full
}

/// `GetWindowDisplayAffinity` の値。失敗したら `None`。読み取りだけ。
pub fn display_affinity(hwnd: usize) -> Option<u32> {
    let h = hwnd as HWND;
    let mut affinity = 0u32;
    // SAFETY: affinity は書き込み可能なローカルの u32。どのプロセスの窓にも使える読み取りで、無効なハンドルでは
    // 0 が返り、そのときは affinity を使わない。
    let ok = unsafe { GetWindowDisplayAffinity(h, &mut affinity) };
    (ok != 0).then_some(affinity)
}

/// 層付きの窓の `GetLayeredWindowAttributes` (フラグと alpha)。失敗したら `None`。
fn layered_attributes(h: HWND) -> Option<(u32, u8)> {
    let mut alpha = 0u8;
    let mut flags = 0u32;
    // SAFETY: alpha と flags は書き込み可能なローカル変数。色キーは要らないので NULL を渡す (省略可能な引数)。
    // 無効なハンドルや UpdateLayeredWindow の窓では 0 が返り、そのときは alpha と flags を使わない。
    let ok = unsafe { GetLayeredWindowAttributes(h, std::ptr::null_mut(), &mut alpha, &mut flags) };
    (ok != 0).then_some((flags, alpha))
}

/// 窓のリージョン (`GetWindowRgnBox` を `classify_region` で分類したもの) と、リージョンの矩形の原点 (D-112)。
/// 原点は `Simple` のときだけ読み、それ以外は `None` (`region_covers_frame` は `Simple` 以外で原点を見ない)。
/// 原点は必ず `GetWindowRect` の左上 (DWM の枠ではない): 文書のとおりリージョンの座標は窓の矩形の左上が原点で、
/// 見えない縁のある窓では DWM の枠の左上と違う。`GetWindowRect` が失敗したら `None` (覆いに数えない)。
/// 右から左のレイアウト (`WS_EX_LAYOUTRTL`) の窓の扱いは純関数の `region_origin` が決める (`ex` は呼ぶ側が読んだ
/// 拡張スタイルで、ここでは渡すだけ)。読み取りだけ。
fn window_region(h: HWND, ex: u32) -> (WindowRegion, Option<(i32, i32)>) {
    let mut b = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: b は書き込み可能なローカルの RECT。どのプロセスの窓にも使える読み取りで、リージョンが無いときや
    // 無効なハンドルでは ERROR (0) が返り、そのときは b を使わない (`classify_region` は 0 で矩形を見ない)。
    let code = unsafe { GetWindowRgnBox(h, &mut b) };
    let region = classify_region(code, b.left, b.top, b.right, b.bottom);
    if !matches!(region, WindowRegion::Simple(_)) {
        return (region, None);
    }
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: r は書き込み可能なローカルの RECT。無効なハンドルなら 0 が返り、そのときは r を使わない。
    // 原点は `GetWindowRect` (窓の矩形) の左上で、DWM の枠 (`frame_rect_with_source`) ではない (リージョンの原点)。
    // 枠と原点は別の時点の読みで、その間に窓が動く競合は防がない (D-077 の列挙と同じ限界)。
    let ok = unsafe { GetWindowRect(h, &mut r) };
    (
        region,
        region_origin(ex, (ok != 0).then_some((r.left, r.top))),
    )
}

/// 撮影の判定 (D-077) のための 1 つの窓。見えていて、cloaked でなく、最小化しておらず、枠の矩形が取れるときだけ
/// Some。読む途中で閉じられた窓 (pid が 0、または最後の `IsWindow` が偽) も None (空の情報のまま不透明な覆いに
/// 数えて奥の deny の窓を引かないため。覆いを落とすのは断る向き)。題名は読まない。応答しないか (`hung`) は
/// `IsHungAppWindow` で読む (メッセージを送らない。D-115)。OS の窓の一覧は見ないので `listed` は偽 (一覧を読む
/// `stack_windows` が、一覧にあった窓だけ真に入れ直す。D-251)。読み取りだけ。
pub fn stack_window(hwnd: usize) -> Option<StackWindow> {
    let h = hwnd as HWND;
    // 見えないか cloaked なら外す (判定の元は `hidden_state`。D-099)
    if !shown(h) {
        return None;
    }
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルや最小化していないウィンドウなら 0 が返る。
    if unsafe { IsIconic(h) } != 0 {
        return None;
    }
    let (rect, exact_frame) = frame_rect_with_source(h)?;
    let ex = ex_style(h);
    let layered = if ex & WS_EX_LAYERED != 0 {
        layered_attributes(h)
    } else {
        None
    };
    let affinity = display_affinity(hwnd);
    let (region, origin) = window_region(h, ex);
    let region_full = region_covers_frame(rect, origin, region);
    let info = info_untitled(h);
    // 応答しない窓か (ゴーストの窓を deny に数えるかの判定。D-115)。最後の `IsWindow` の確かめより前に読む
    // (読む途中で閉じられた窓は下で落とす)。ゴーストの窓自身も真を返す (文書のとおり)。
    // SAFETY: ハンドルの値を渡すだけで、ポインタは渡さない。窓へメッセージを送らない読み (文書には書かれていないが、
    //         文書の判定はスレッドが最後にメッセージを取りに来た時刻によるので送る必要が無く、D-093 の枠でも使っている)。
    //         無効なハンドルなら偽 (0) が返ると見る (文書には無い。閉じた窓は下の `IsWindow` で落とす)。
    let hung = unsafe { IsHungAppWindow(h) } != 0;
    // SAFETY: ハンドルの値を渡すだけ。閉じられたハンドルなら 0 が返る。
    if info.pid == 0 || unsafe { IsWindow(h) } == 0 {
        return None;
    }
    Some(StackWindow {
        info,
        rect,
        // `rect` はリージョンで縮めない (deny の窓としても覆いとしても枠のまま。D-112)
        see_through: not_a_cover(ex, layered, affinity, exact_frame, region_full),
        hung,
        listed: false,
    })
}

/// 最上位の窓のたどりの 1 歩の結果 (D-251)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WalkStep {
    /// 次の窓
    Next(usize),
    /// 最後まで進んだ
    End,
    /// 途中で切れた (前の窓が閉じられたなど)。続きは分からない。値は `GetLastError` で、失敗の文に入れる
    Lost(u32),
}

/// `after` の次の最上位の窓 (`None` なら最初の窓。D-251)。`FindWindowExW` に親もクラスも題名も指定せずにたどる。
/// `EnumWindows` に出ない窓 (IME の候補の窓など) も返る。読み取りだけ。
fn next_top_window(after: Option<usize>) -> WalkStep {
    let after = after.map_or(std::ptr::null_mut(), |v| v as HWND);
    // 最後まで進んだときの NULL は、誤りの値を 0 のまま残す (測定。文書には無い。D-251)。前の API が残した値で切れたと
    // 読まないように消しておく
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: クラス名と題名は NULL (省略可能な引数) で、ポインタは渡さない。ハンドルは値を渡すだけで、閉じられた
    // ハンドルなら NULL が返る (測定。D-251)。
    // 題名が NULL なら相手の題名を読みに行かないので、応答しない窓で止まらない (Microsoft Learn の FindWindowExW の
    // Remarks は、GetWindowText を呼ぶのを題名が NULL でないときと書く)。
    let h = unsafe {
        FindWindowExW(
            std::ptr::null_mut(),
            after,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
    let err = unsafe { GetLastError() };
    walk_step_from(hwnd_value(h), err)
}

/// `FindWindowExW` の戻り値と直後の `GetLastError` から、1 歩の結果を決める (D-251)。0 (NULL) は、誤りの値が 0 なら
/// 最後まで進んだ、それ以外は途中で切れた (前の窓が閉じられていると 1400 `ERROR_INVALID_WINDOW_HANDLE`)。
/// 前の窓が最上位でなくなった (別の窓の子になった) ときも NULL と 0 で、ここでは見分けられない。その後ろの一覧の窓が
/// 欠けることで見つける (`walk_top_windows`)
fn walk_step_from(hwnd: usize, err: u32) -> WalkStep {
    match (hwnd, err) {
        (0, 0) => WalkStep::End,
        (0, err) => WalkStep::Lost(err),
        (h, _) => WalkStep::Next(h),
    }
}

/// 最上位の窓をたどる回数の上限 (途中で切れたか、一覧の窓が欠けたときの打ち直しを含む。D-251)
const WALK_ATTEMPTS: usize = 5;
/// 1 回のたどりの歩数の上限。窓の順が動き続けて終わらない場合の守りで、越えたら途中で切れたのと同じに扱う (D-251)
const WALK_STEPS: usize = 65_536;

/// 最上位の窓を頭から順にたどり、会った窓を会った順に返す (重複なし。純関数。D-251)。`next` は 1 歩進む口、`list` は
/// `EnumWindows` の一覧を読む口、`alive` は窓がまだあるか。
/// 途中で切れたら頭から打ち直す (切れたまま返すと、残りの窓を黙って落とす)。最後まで進んでも、一覧のうちまだある
/// 窓にその回で会っていなければ打ち直す (前の窓が途中で奥へ動くと、間の窓を飛ばす)。欠けは 1 回ごとに見る: 足し合わせで
/// 見ると、別々の所を飛ばした回どうしで一覧の窓だけがそろい、どの回も飛ばした窓に気づかない。返す窓は、打ち直しを
/// またいで足し合わせる。
/// 一覧は打ち直しのたびに、たどりの直前で読み直す。最初の一覧のままだと、途中で別の窓の子になった窓 (`alive` は真のまま)
/// が、落ち着いた後の回でも欠けに数えられ続ける。
/// 同じ窓にもう一度会っても止まらない (前の窓が手前へ動くと同じ所をまた通る。止めると残りを落とす)。
/// 欠けが続いても、`WALK_ATTEMPTS` 回とも最後まで進めて、毎回同じ窓が欠けたなら、集めた分を返す (たどりに出ない窓がある
/// 環境とみる。その窓は `EnumWindows` の側で入るので、判定からは漏れない)。1 回でも切れたか、欠けた窓が回によって違えば、
/// 窓が動いて間を飛ばした印とみて `Err` (一緒に飛ばした一覧に無い窓を、黙って落とさない)。`Err` の値は最後に切れたときの
/// 誤り (歩数の上限と、欠けた窓が違っただけのときは 0)
fn walk_top_windows(
    list: &dyn Fn() -> Vec<usize>,
    next: &mut dyn FnMut(Option<usize>) -> WalkStep,
    alive: &dyn Fn(usize) -> bool,
) -> Result<Vec<usize>, u32> {
    use std::collections::{BTreeSet, HashSet};
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut cut = None;
    let mut first_missing: Option<BTreeSet<usize>> = None;
    for _ in 0..WALK_ATTEMPTS {
        let listed = list();
        let mut met = HashSet::new();
        let mut after = None;
        let mut lost = Some(0);
        for _ in 0..WALK_STEPS {
            match next(after) {
                WalkStep::Next(h) => {
                    met.insert(h);
                    if seen.insert(h) {
                        found.push(h);
                    }
                    after = Some(h);
                }
                WalkStep::End => {
                    lost = None;
                    break;
                }
                WalkStep::Lost(err) => {
                    lost = Some(err);
                    break;
                }
            }
        }
        if lost.is_some() {
            cut = lost;
            continue;
        }
        // 集合で比べる (読み直すと並びが変わりうる)
        let missing: BTreeSet<usize> = listed
            .into_iter()
            .filter(|&h| !met.contains(&h) && alive(h))
            .collect();
        if missing.is_empty() {
            return Ok(found);
        }
        if first_missing.get_or_insert_with(|| missing.clone()) != &missing {
            cut = cut.or(Some(0));
        }
    }
    match cut {
        Some(err) => Err(err),
        None => Ok(found),
    }
}

/// 重なりの一覧の順 (純関数。D-251)。たどり (`walked`) のうち `EnumWindows` の一覧 (`listed`) に無い窓を先頭に
/// `(hwnd, false)` で、続けて `listed` をそのままの順で `(hwnd, true)` で並べる
fn stack_order(listed: &[usize], walked: &[usize]) -> Vec<(usize, bool)> {
    let known: std::collections::HashSet<usize> = listed.iter().copied().collect();
    walked
        .iter()
        .filter(|h| !known.contains(h))
        .map(|&h| (h, false))
        .chain(listed.iter().map(|&h| (h, true)))
        .collect()
}

/// `EnumWindows` の一覧 (`list` で読む) に、たどって見つけた窓を足した並び (`stack_order`)。たどりを終えられなければ
/// 失敗にする (足すはずの窓を落としたまま、撮ってよいと判定しない。純関数。D-251)。
/// 一覧はたどりの後に読み直して、並びにはそちらを使う (覆いの引き算が古い順に頼ると、漏れる向きに倒れる)
fn stack_hwnds(
    list: &dyn Fn() -> Vec<usize>,
    next: &mut dyn FnMut(Option<usize>) -> WalkStep,
    alive: &dyn Fn(usize) -> bool,
) -> Result<Vec<(usize, bool)>, String> {
    let walked = walk_top_windows(list, next, alive).map_err(|err| {
        format!(
            "最上位の窓の一覧を読み切れない ({WALK_ATTEMPTS} 回たどっても、途中で切れるか一覧の窓が欠けた。最後の誤り {err})"
        )
    })?;
    Ok(stack_order(&list(), &walked))
}

/// 撮影の判定 (D-077) のための、見えていて cloaked でなく最小化していないトップレベルの窓すべて (題名の無いもの、
/// ツールウィンドウを含む)。題名は読まない。読み取りだけ。
/// `EnumWindows` の一覧の窓 (`listed` が真) は、その順 (Z 順。前面から奥へ。design-notes) のまま並べる。一覧に出ない窓
/// (IME の候補の窓など。D-250) は、`FindWindowExW` で最上位の窓をたどって見つけ、`listed` を偽にして先頭に足す (D-251)。
/// - たどりに置き換えずに足すのは、覆いの引き算が頼る一覧の順を変えないため (順が違うと漏れる向きに倒れる)
/// - 先頭 (いちばん手前) に置くのは、手前の窓に隠れたことにしないため。覆いに数えない (`run::visible_in_stack`) のは、
///   枠が画面いっぱいでも一部しか塗らないとみられる窓 (スタートメニューなど) があるため。どちらも断る向き
/// - `GetTopWindow` と `GetWindow(GW_HWNDNEXT)` でたどっても、`EnumWindows` に出ない窓は出なかった
///
/// 一覧はたどりの後に読み直すので、その間に出た普通の窓も `listed` が真で入る。
/// たどりを終えられなければ (`walk_top_windows`) `Err` (呼ぶ側は撮らない)
pub fn stack_windows() -> Result<Vec<StackWindow>, String> {
    let alive = |hwnd: usize| {
        // SAFETY: ハンドルの値を渡すだけ。閉じられたハンドルなら 0 が返る。
        unsafe { IsWindow(hwnd as HWND) != 0 }
    };
    let order = stack_hwnds(&top_level_hwnds, &mut next_top_window, &alive)?;
    Ok(order
        .into_iter()
        .filter_map(|(hwnd, listed)| stack_window(hwnd).map(|w| StackWindow { listed, ..w }))
        .collect())
}

/// 見えないトップレベルの窓 (`IsWindowVisible` が偽か、見えるが cloaked。D-099)。順は `EnumWindows` の順 (Z 順。
/// 前面から奥へ)。見えているかの読みは `shown` と同じ (`visibility`)。許可では絞らず、IME の窓などの雑音も呼ぶ側が
/// 除く。読み取りだけで、入力も撮影もしない。
/// 題名は `window_title` で読む (メッセージを送らない。D-099、D-105)。`plain_top` は題名と拡張スタイルから
/// `listed_style` で決める (D-257)。拡張スタイルは最後の `IsWindow` と pid の読み直しより前に読む: 閉じられた窓は
/// 0 (ツールウィンドウでない) に読めうるが、その窓は下のとおり落ちる。
/// プロセスの名前と権限は pid ごとに 1 回だけ読む (1 回の列挙の間にプロセスが終わって pid が再利用されると、後の
/// 窓に前のプロセスの名前が付きうる。`window_owners` と同じ限界で、極めて稀と推定)。読む途中で閉じられた窓 (pid が 0、最後の `IsWindow` が偽、
/// または読み終えた後の pid が最初と違う = ハンドルが別のプロセスの窓に再利用された) は落とす。同じプロセスの別の窓に
/// 再利用されたときは見分けられない (極めて稀と推定)。
pub fn hidden_top_windows() -> Vec<HiddenWindow> {
    let mut procs: std::collections::HashMap<u32, (String, Option<bool>)> =
        std::collections::HashMap::new();
    top_level_hwnds()
        .into_iter()
        .filter_map(|v| {
            let h = v as HWND;
            // pid は最初に読む: 後の読み (見え方を含む) の間のハンドルの再利用を、最後の読み直しで見つけるため
            let pid = window_pid(h);
            if pid == 0 {
                return None;
            }
            let is_cloaked = visibility(h)?;
            // SAFETY: バッファの先頭と、その要素数 (cap) を渡す。関数は cap を超えて書かない。
            let class = read_wide(|p, n| unsafe { GetClassNameW(h, p, n) }, 256);
            let title = window_title(h);
            let plain_top = listed_style(!title.is_empty(), ex_style(h));
            let (process, elevated) = procs
                .entry(pid)
                .or_insert_with(|| process_info(pid))
                .clone();
            // SAFETY: ハンドルの値を渡すだけ。閉じられたハンドルなら 0 が返る。
            if unsafe { IsWindow(h) } == 0 || window_pid(h) != pid {
                return None;
            }
            Some(HiddenWindow {
                info: WindowInfo {
                    hwnd: v,
                    pid,
                    process,
                    class,
                    title,
                    elevated,
                },
                cloaked: is_cloaked,
                plain_top,
            })
        })
        .collect()
}

/// 窓の持ち主の pid。無効なハンドルなら 0。読み取りだけ。
fn window_pid(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: pid は書き込み可能な u32。ハンドルが無効なら 0 が返り、pid は 0 のまま。
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    pid
}

/// `hwnd` を持つプロセスの最上位の窓すべて (見えるか、題名があるかで絞らない)。`EnumWindows` の順。`hwnd` が最上位の窓に
/// 無いか、ai-cu 自身の窓なら空。読む途中で閉じられたか、持ち主が替わった窓は落とす。読み取りだけ (D-252)。
/// `EnumWindows` に出ない窓 (IME の候補の窓など。D-251) は入らない
pub fn process_top_windows(hwnd: usize) -> Vec<WindowInfo> {
    let all: Vec<(usize, u32)> = top_level_hwnds()
        .into_iter()
        .map(|h| (h, window_pid(h as HWND)))
        .collect();
    let Some(&(_, pid)) = all.iter().find(|(h, _)| *h == hwnd) else {
        return Vec::new();
    };
    same_process_windows(hwnd, std::process::id(), &all)
        .into_iter()
        .map(|h| info(h as HWND))
        // `info` は pid を最初に読む。題名まで読み終えた後にも見て、間に再利用されたハンドルの題名を渡さない
        .filter(|w| w.pid == pid && window_pid(w.hwnd as HWND) == pid)
        .collect()
}

/// 最上位の窓とその持ち主の pid の一覧 `all` から、`hwnd` と同じ pid の窓を元の順で選ぶ (純関数。D-252)。
/// `hwnd` が一覧に無いか、持ち主が分からない (pid 0) か、自分のプロセス (`own_pid`) なら空
fn same_process_windows(hwnd: usize, own_pid: u32, all: &[(usize, u32)]) -> Vec<usize> {
    match all.iter().find(|(h, _)| *h == hwnd) {
        Some(&(_, pid)) if pid != 0 && pid != own_pid => all
            .iter()
            .filter(|(_, p)| *p == pid)
            .map(|(h, _)| *h)
            .collect(),
        _ => Vec::new(),
    }
}

/// トップレベルのウィンドウ (見えないもの、ツールウィンドウ、cloaked を含む。`IsWindowVisible` で絞らない) の
/// 持ち主の pid と実行ファイル名。pid ごとに 1 つで、最初に見た順 (D-074)。名前が読めない持ち主 (昇格したプロセス
/// など) は空の名前で入る。読み取りだけで、入力も撮影もしない。
/// `GetWindowThreadProcessId` と `OpenProcess` の間にプロセスが終わって pid が再利用されると、別のプロセスの名前を
/// 読みうる (呼び出し側が出すのは許可済みの名前だけなので、許可に無い名前は漏れない)。
pub fn window_owners() -> Vec<WindowOwner> {
    let mut pids: Vec<u32> = Vec::new();
    for h in top_level_hwnds() {
        let mut pid = 0u32;
        // SAFETY: pid は書き込み可能な u32。列挙の後に閉じられたハンドルなら 0 が返り、pid は 0 のまま。
        unsafe { GetWindowThreadProcessId(h as HWND, &mut pid) };
        if pid != 0 && !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    pids.into_iter()
        .map(|pid| WindowOwner {
            pid,
            process: process_name(pid),
        })
        .collect()
}

/// 有効なトップレベルのウィンドウか (前面化の補助プロセスが、渡された hwnd を確かめるのに使う。D-057)。
/// 無効なハンドルは枠の矩形が取れない (`describe` が None)。子ウィンドウはルートが自分ではない。読み取りだけ。
pub fn is_top_level(hwnd: usize) -> bool {
    hwnd != 0 && describe(hwnd).is_some() && hwnd_value(root_of(hwnd as HWND)) == hwnd
}

/// `SetForegroundWindow` を 1 回呼ぶ (D-050)。戻り値は OS が受け付けたか。0 になるのは、前面ロックで断られた、
/// ハンドルが無効 (閉じられた)、メニューの表示中、`LockSetForegroundWindow` 中など。1 でも前面になるとは限らない
/// (タスクバーの点滅だけのことがある) ので、前面になったかは呼び出し側が前面のウィンドウを取り直して確かめる。
/// 最小化したウィンドウは復元されずに活性化だけ移るので、呼ぶ前に `IsIconic` で断る。復元 (`ShowWindow`) や前面ロックの回避策
/// (Alt の空打ち、`AttachThreadInput`、`AllowSetForegroundWindow`、`SystemParametersInfo`) は使わない (D-020)。
pub fn set_foreground(hwnd: usize) -> bool {
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
    unsafe { SetForegroundWindow(hwnd as HWND) != 0 }
}

/// `WM_CLOSE` を 1 回、待たずに置く (`PostMessageW`。D-062)。戻り値は置けたか。閉じるか (保存の確認を出すか) は
/// 相手のアプリが決める。入力は送らず、前面も変えない。`SendMessage` は相手が応答しないと戻らないので使わない。
pub fn post_close(hwnd: usize) -> bool {
    // SAFETY: ハンドルの値と、引数を持たないメッセージ (wParam と lParam は 0) を渡すだけ。無効なハンドルなら 0 が
    // 返り、メモリは参照しない。
    unsafe { PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) != 0 }
}

/// `responding` が返事を待つ上限 (ミリ秒。`is_caption` と同じ長さ。D-234)
const RESPONDING_TIMEOUT_MS: u32 = 100;

/// 窓のスレッドがメッセージに応答しているか (D-234)。何もしないメッセージ (`WM_NULL`) を 1 回送り、
/// `RESPONDING_TIMEOUT_MS` まで返事を待つ。応答すれば `Some(true)`、時間切れなら `Some(false)`、ほかの失敗
/// (壊れたハンドルなど) は確かめられないので `None`。窓の状態も入力も前面も変えない。
/// `SMTO_ABORTIFHUNG` は使わない。約 5 秒以上メッセージを汲まない窓では待たずに 0 を返し、`GetLastError` も 0 の
/// ままで、ほかの失敗と見分けられない。`SMTO_NORMAL` なら同じ窓でも上限まで待って `ERROR_TIMEOUT` になる。
/// true は「メッセージを汲んでいる」だけで、閉じるのを断ったとは限らない (裏で保存を続けるアプリもある)。
/// 呼ぶスレッドが持つ窓には使わない (窓の手続きが直に呼ばれ、上限が効かない。Microsoft Learn の Remarks)。実行器の
/// スレッドも、操作列のあいだ裏で問い合わせる見張りのスレッド (`response_watch::Watcher`。D-245) も窓を持たない。
pub fn responding(hwnd: usize) -> Option<bool> {
    let mut result: usize = 0;
    // SendMessageTimeoutW は失敗時に SetLastError を呼ばないことがあるので、前の API の値を消しておく
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: ハンドルの値と、引数を持たないメッセージ (wParam と lParam は 0) を渡すだけ。無効なハンドルなら 0 が
    // 返る。result は呼び出しの間生きている書き込み可能な usize。
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd as HWND,
            WM_NULL,
            0,
            0,
            SMTO_NORMAL,
            RESPONDING_TIMEOUT_MS,
            &mut result,
        )
    } != 0;
    // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
    let err = unsafe { GetLastError() };
    responding_from(ok, err)
}

/// `SendMessageTimeoutW` の成否と直後の `GetLastError` から、応答しているかを決める (D-234)
fn responding_from(ok: bool, err: u32) -> Option<bool> {
    match (ok, err) {
        (true, _) => Some(true),
        (false, ERROR_TIMEOUT) => Some(false),
        (false, _) => None,
    }
}

/// サインアウトの知らせの lParam (D-252)。ポインタではなくビットの組なので、待たない送り方でも渡せる
const SESSION_LPARAM: LPARAM = ENDSESSION_LOGOFF as LPARAM;

/// サインアウトの問い合わせ (`WM_QUERYENDSESSION`) を 1 回送り、返事を `limit_ms` まで待つ (D-252)。`Returned(0)` は
/// 拒んだ、ほかの値は同意した。呼んでよい窓は `send_session_message` のとおり
pub fn query_end_session(hwnd: usize, limit_ms: u64) -> SendOutcome {
    // wParam は予約 (0)
    send_session_message(hwnd, WM_QUERYENDSESSION, 0, limit_ms)
}

/// 「終わる」の知らせ (`WM_ENDSESSION`、wParam 1) を 1 回送り、処理が終わるのを `limit_ms` まで待つ (D-252)。
/// 呼んでよい窓は `send_session_message` のとおり
pub fn tell_session_ending(hwnd: usize, limit_ms: u64) -> SendOutcome {
    send_session_message(hwnd, WM_ENDSESSION, 1, limit_ms)
}

/// `WM_ENDSESSION` (`ending` が偽なら「終わらない」) を待たずに置く (`SendNotifyMessageW`。D-252)。`Returned` は置けた
/// ことだけを言い、値に意味は無い。
/// 待つ送り方は、時間切れになると、相手がまだ受け取っていない分を OS が取り下げる (測定。D-252) ので、取り消しには使えない。
/// 呼んでよい窓は `send_session_message` と同じ
pub fn notify_end_session(hwnd: usize, ending: bool) -> SendOutcome {
    // SAFETY: ハンドルの値と、ポインタを含まない整数 (wParam は 0 か 1、lParam はビットの組) を渡すだけ。無効な
    // ハンドルなら 0 が返り、メモリは参照しない。
    let ok = unsafe {
        SendNotifyMessageW(
            hwnd as HWND,
            WM_ENDSESSION,
            WPARAM::from(ending),
            SESSION_LPARAM,
        )
    } != 0;
    // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
    let err = unsafe { GetLastError() };
    send_outcome_from(ok, err, 0)
}

/// サインアウトの知らせを 1 回送り、窓の手続きが返るのを `limit_ms` まで待つ (D-252)。
/// - 呼ぶスレッドが持つ窓には使わない (窓の手続きが直に呼ばれ、上限が効かない。`responding` と同じ)
/// - 呼ぶ側は、`presence_of` で持ち主を確かめた窓だけを渡す (`HWND_BROADCAST` の値は、すべてのアプリに届いてしまう)
/// - `SMTO_ERRORONEXIT` が無いと、処理の中でプロセスが終わったのが、普通に返ったのと同じに見える (測定。D-252)
/// - `SMTO_ABORTIFHUNG` を使わない理由は `responding` の doc のとおり
fn send_session_message(hwnd: usize, msg: u32, wparam: WPARAM, limit_ms: u64) -> SendOutcome {
    let mut result: usize = 0;
    // SendMessageTimeoutW は失敗時に SetLastError を呼ばないことがあるので、前の API の値を消しておく
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: ハンドルの値と、ポインタを含まない整数 (wparam は 0 か 1、lParam はビットの組) を渡すだけ。無効な
    // ハンドルなら 0 が返る。result は呼び出しの間生きている書き込み可能な usize。
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd as HWND,
            msg,
            wparam,
            SESSION_LPARAM,
            SMTO_NORMAL | SMTO_ERRORONEXIT,
            u32::try_from(limit_ms).unwrap_or(u32::MAX),
            &mut result,
        )
    } != 0;
    // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
    let err = unsafe { GetLastError() };
    send_outcome_from(ok, err, result)
}

/// `SendMessageTimeoutW` (`SMTO_ERRORONEXIT` つき) か `SendNotifyMessageW` の成否、直後の `GetLastError`、窓の手続きの
/// 返り値から、送った結果を決める (D-252)。1400 は、送る前に窓が壊れていたとき、送った後で受け取られる前に窓が壊れたか
/// スレッドが終わったとき、処理の間にプロセスが終わったときに返る (測定)。この 3 つは見分けられない
fn send_outcome_from(ok: bool, err: u32, result: usize) -> SendOutcome {
    match (ok, err) {
        (true, _) => SendOutcome::Returned(result),
        (false, ERROR_TIMEOUT) => SendOutcome::TimedOut,
        (false, ERROR_INVALID_WINDOW_HANDLE) => SendOutcome::Gone,
        (false, err) => SendOutcome::Failed(err),
    }
}

/// RECT (左上と右下) を `Rect` にする。右が左より小さいか下が上より小さければ (読みが壊れている) None。幅 0 は通す
/// (中身の無い窓)。
fn rect_of(r: &RECT) -> Option<Rect> {
    let w = i64::from(r.right) - i64::from(r.left);
    let h = i64::from(r.bottom) - i64::from(r.top);
    if w < 0 || h < 0 {
        return None;
    }
    Some(Rect::new(
        r.left,
        r.top,
        u32::try_from(w).ok()?,
        u32::try_from(h).ok()?,
    ))
}

/// 窓の大きさの読み (D-150)。外側は `GetWindowRect` (見えない縁を含む)、枠は `describe` と同じ DWM の枠 (取れなければ
/// 外側)、中身は `GetClientRect` を `MapWindowPoints` で RECT として (点 2 つを 1 回で) 画面に写したもの。RECT として
/// 写すと、右から左のレイアウト (`WS_EX_LAYOUTRTL`) の窓でも left <= right に入れ替えられる (Microsoft Learn の
/// MapWindowPoints の Remarks。点ごとの `ClientToScreen` は鏡像の窓で幅が負になる)。最大化は `IsZoomed`、DPI は窓が
/// 主に載っている画面の有効 DPI (`MonitorFromWindow` + `GetDpiForMonitor(MDT_EFFECTIVE_DPI)`。読めなければ None で、
/// 96 に倒さない)。最小化 (`IsIconic`) と応答しない (`IsHungAppWindow`。メッセージを送らずに読む) も読み、送る直前の
/// 判定に使う (最小化は `TopWindow::minimized` と 2 重の確認)。
/// 窓が無ければ `Ok(None)`。窓はあるのに外側・中身が読めない (API の失敗か、右 < 左・下 < 上の壊れた矩形) なら
/// `Err` (呼ぶ側は 8 にする。「窓が無い」(12) と混ぜない)。読みに失敗した後に `IsWindow` を見直し、その間に窓が
/// 消えていたなら `Ok(None)` にする。読み取りだけで、メッセージを送らない。
pub fn geometry(hwnd: usize) -> Result<Option<WindowGeometry>, String> {
    let h = hwnd as HWND;
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
    if unsafe { IsWindow(h) } == 0 {
        return Ok(None);
    }
    match read_geometry(h) {
        Ok(g) => Ok(Some(g)),
        // SAFETY: 上と同じ。読みの失敗が窓の消滅によるものかを見分ける。
        Err(_) if unsafe { IsWindow(h) } == 0 => Ok(None),
        Err(e) => Err(format!("窓 (hwnd {hwnd:#x}) の大きさを読めない: {e}")),
    }
}

/// `geometry` の本体。窓があることは呼ぶ側が確かめてある。失敗の理由を文字列で返す。
fn read_geometry(h: HWND) -> Result<WindowGeometry, String> {
    let mut o = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 書き込み可能な RECT を渡すだけ。失敗したら 0 が返る。
    if unsafe { GetWindowRect(h, &mut o) } == 0 {
        return Err("GetWindowRect が失敗した".to_string());
    }
    let outer = rect_of(&o).ok_or_else(|| format!("外側の矩形が壊れている ({})", rect_text(&o)))?;
    let frame = frame_rect_with_source(h).map_or(outer, |(r, _)| r);
    let mut c = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 書き込み可能な RECT を渡すだけ。失敗したら 0 が返る。
    if unsafe { GetClientRect(h, &mut c) } == 0 {
        return Err("GetClientRect が失敗した".to_string());
    }
    // MapWindowPoints の 0 は「失敗」と「ずらしが 0 (画面の左上の窓)」の両方でありうるので、前に最後のエラーを 0 に
    // してから呼び、0 が返ったときだけ GetLastError で見分ける (Microsoft Learn の MapWindowPoints の Return value)。
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: RECT は POINT 2 つ (left/top と right/bottom) と同じ配置で、点の数に 2 を渡す (文書の RECT の使い方)。
    // 書き込み先は上の RECT の領域だけ。hWndTo の null は画面座標を意味する。
    let mapped = unsafe {
        MapWindowPoints(
            h,
            std::ptr::null_mut(),
            (&mut c as *mut RECT).cast::<POINT>(),
            2,
        )
    };
    if mapped == 0 {
        // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
        let err = unsafe { GetLastError() };
        if err != 0 {
            return Err(format!("MapWindowPoints が失敗した (GetLastError {err})"));
        }
    }
    let client =
        rect_of(&c).ok_or_else(|| format!("中身の矩形が壊れている ({})", rect_text(&c)))?;
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルや最大化していない窓なら 0 が返る。
    let maximized = unsafe { IsZoomed(h) } != 0;
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルや最小化していない窓なら 0 が返る。
    let minimized = unsafe { IsIconic(h) } != 0;
    // SAFETY: ハンドルの値を渡すだけ。メッセージは送らず、窓のスレッドが一定時間メッセージを汲んでいないかを読む。
    let hung = unsafe { IsHungAppWindow(h) } != 0;
    Ok(WindowGeometry {
        outer,
        frame,
        client,
        maximized,
        dpi: monitor_dpi(h),
        minimized,
        hung,
    })
}

/// 壊れた矩形を理由の文に載せる形 (左, 上, 右, 下)。
fn rect_text(r: &RECT) -> String {
    format!(
        "left {} top {} right {} bottom {}",
        r.left, r.top, r.right, r.bottom
    )
}

/// 窓が主に載っている画面の有効 DPI (D-150)。`GetDpiForWindow` は DPI 非対応の窓に 96 を返すので使わない。
/// 読めなければ None。GetDpiForMonitor の Remarks の一文 (per-monitor の DPI 認識のスレッドで使うべきでない) と、
/// 同じ頁の表 (PROCESS_PER_MONITOR_DPI_AWARE なら実の値を返す) が食い違う。ai-cu は Per-Monitor V2 を宣言していて
/// 実の値が要るので、表に従う。
fn monitor_dpi(h: HWND) -> Option<u32> {
    // SAFETY: ハンドルの値と旗を渡すだけ。MONITOR_DEFAULTTONEAREST なので、窓が有効なら必ずどれかのモニターを返す。
    // 無効なハンドルなら null が返りうる (下で見る)。
    let m = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    if m.is_null() {
        return None;
    }
    let (mut dx, mut dy) = (0u32, 0u32);
    // SAFETY: m は上で得た null でないモニターのハンドル、dx と dy は書き込み可能な u32 (overlay.rs と同じ使い方)。
    let hr = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
    (hr >= 0 && dx > 0).then_some(dx)
}

/// `GetWindowPlacement` の値から配置の読みを作る (D-229。純関数)。
/// `flags` は `SW_SHOWMINIMIZED` のときだけ見る (Microsoft Learn の WINDOWPLACEMENT。最大化を解いた普通の窓にも
/// `WPF_RESTORETOMAXIMIZED` が残ることを測った)。`normal` (`rcNormalPosition`) は、ツールウィンドウ (`tool`) なら
/// 画面座標、それ以外のトップレベルの窓なら作業領域の座標なので、`work_offset` (モニターの左上から作業領域の左上への
/// ずれ) を足して画面座標に直す。ずれが読めない、矩形が壊れている、足し算が溢れるなら `normal_rect` だけ None
pub fn placement_from(
    show_cmd: u32,
    flags: u32,
    normal: &RECT,
    tool: bool,
    work_offset: Option<(i32, i32)>,
) -> WindowPlacement {
    let minimized = show_cmd == SW_SHOWMINIMIZED as u32;
    let offset = if tool { Some((0, 0)) } else { work_offset };
    let normal_rect = rect_of(normal).zip(offset).and_then(|(r, (dx, dy))| {
        Some(Rect::new(
            r.x.checked_add(dx)?,
            r.y.checked_add(dy)?,
            r.w,
            r.h,
        ))
    });
    WindowPlacement {
        maximized: show_cmd == SW_SHOWMAXIMIZED as u32,
        restores_maximized: minimized && flags & WPF_RESTORETOMAXIMIZED != 0,
        normal_rect,
    }
}

/// 窓の配置の読み (D-229)。`GetWindowPlacement` の 1 回の読みから、最大化か、戻すと最大化になるか、元に戻したときの
/// 矩形を `placement_from` で作る。窓が無いか読めなければ None。読み取りだけで、メッセージを送らない (応答しない窓で
/// 待たされないことは `fixture_real_window_reads_do_not_wait_on_stalled_own_window` で測る)。
pub fn placement(hwnd: usize) -> Option<WindowPlacement> {
    let h = hwnd as HWND;
    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: wp は length を正しく入れた書き込み可能なローカルの構造体。無効なハンドルなら 0 が返り、そのときは
    // wp を使わない。
    if unsafe { GetWindowPlacement(h, &mut wp) } == 0 {
        return None;
    }
    Some(placement_from(
        wp.showCmd,
        wp.flags,
        &wp.rcNormalPosition,
        ex_style(h) & WS_EX_TOOLWINDOW != 0,
        work_offset(&wp.rcNormalPosition),
    ))
}

/// `normal` (元に戻したときの矩形) のあるモニターの左上から、作業領域 (タスクバーなどを除いた所) の左上へのずれ (D-229)。
/// 読めなければ None。窓のいまの位置 (`MonitorFromWindow`) では選ばない: 最大化の窓は、元の矩形と別のモニターに
/// ありうる。`normal` は作業領域の座標のままなので、モニターの境目に掛かる窓では、ずれの分だけ選び違えうる。
fn work_offset(normal: &RECT) -> Option<(i32, i32)> {
    // SAFETY: 読み取り可能な RECT への参照と旗を渡すだけ。MONITOR_DEFAULTTONEAREST でも null は下で見る。
    let m = unsafe { MonitorFromRect(normal, MONITOR_DEFAULTTONEAREST) };
    if m.is_null() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: m は上で得た null でないモニターのハンドル、mi は cbSize を正しく入れた書き込み可能な構造体。
    if unsafe { GetMonitorInfoW(m, &mut mi) } == 0 {
        return None;
    }
    Some((
        mi.rcWork.left - mi.rcMonitor.left,
        mi.rcWork.top - mi.rcMonitor.top,
    ))
}

/// 窓の外側の大きさを `w` x `h` にする要求を 1 回置く (D-150)。左上、Z 順、前面は変えない
/// (`SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER`)。`SWP_ASYNCWINDOWPOS` は、呼んだスレッドと窓の
/// スレッドの入力の列が別なら、要求を窓のスレッドに置くだけで戻る (Microsoft Learn の SetWindowPos の uFlags) ので、
/// 応答しないアプリで ai-cu が止まらない (close が SendMessage を避けたのと同じ。D-062)。戻り値は OS が受け付けたかで、
/// 大きさが届いたかは呼ぶ側が `geometry` で読み直す。入力は送らない。
/// 失敗なら `Err(GetLastError の値)` (SetWindowPos は失敗時に最後のエラーを設定する。Microsoft Learn の Return value)。
/// 呼ぶ前に最後のエラーを 0 にしておき、前の呼び出しの残りの値 (たとえば 1400) を失敗の理由と取り違えない。
/// 応答しない窓へは要求が列に残って後から効くので、呼ぶ側が `geometry` の `hung` を見てから呼ぶ。
pub fn set_size(hwnd: usize, w: i32, h: i32) -> Result<(), u32> {
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: ハンドルの値と整数を渡すだけ。hWndInsertAfter の null は HWND_TOP と同じ値で、SWP_NOZORDER で無視される。
    // 無効なハンドルなら 0 が返り、メモリは参照しない。
    let ok = unsafe { SetWindowPos(hwnd as HWND, std::ptr::null_mut(), 0, 0, w, h, flags) } != 0;
    if ok {
        return Ok(());
    }
    // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
    Err(unsafe { GetLastError() })
}

/// 窓の表示の状態を変える要求を 1 回、待たずに置く (`ShowWindowAsync`。D-182)。`ShowCmd` は順に `SW_MINIMIZE`、
/// `SW_SHOWMINNOACTIVE`、`SW_SHOWNOACTIVATE` に写す。Microsoft Learn の ShowWindowAsync の Remarks は「posts a
/// show-window event to the message queue of the given window」で、応答しないアプリを待って ai-cu が止まらない
/// (resize の `SWP_ASYNCWINDOWPOS`、close の PostMessage と同じ。D-062、D-150)。
/// 戻り値の読み: Return value は「If the operation was successfully started, the return value is nonzero」
/// (ShowWindow の「前に見えていたか」とは違う) ので、非 0 なら `Ok(true)` (要求を置けた。届いたかは呼ぶ側が
/// `geometry` で読み直す)。呼ぶ前に `IsWindow` が偽なら `Ok(false)` (窓が無い。呼ぶ側は 12)。0 なら `IsWindow` を
/// 見直し、無ければ (間に閉じられた) `Ok(false)`、あれば `Err(GetLastError の値)` (呼ぶ側は 8)。文書は失敗で最後の
/// エラーを設定するとは書いていないので、呼ぶ前に 0 にしておき、0 のまま返ることもある (推定)。
/// 応答しない窓へは要求が列に残って後から効くので、呼ぶ側が `geometry` の `hung` を見てから呼ぶ。入力は送らない。
/// 呼ぶスレッドが作った窓には使わない (その場合は同期の ShowWindow と同じに動き、戻り値の意味が変わる。推定)。
/// ai-cu の対象は別のプロセスの窓かフィクスチャのスレッドの窓なので、今は当たらない。
pub fn show_window_async(hwnd: usize, cmd: ShowCmd) -> Result<bool, u32> {
    let h = hwnd as HWND;
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。存在の目安で、直後の消滅や
    // ハンドルの再利用の競合は残る (resize、close と同じ)。
    if unsafe { IsWindow(h) } == 0 {
        return Ok(false);
    }
    let n = match cmd {
        ShowCmd::Minimize => SW_MINIMIZE,
        ShowCmd::MinimizeNoActivate => SW_SHOWMINNOACTIVE,
        ShowCmd::ShowNoActivate => SW_SHOWNOACTIVATE,
    };
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: ハンドルの値と SW_ の整数を渡すだけ。要求を窓の列に置いて戻り、無効なハンドルなら 0 が返り、メモリは
    // 参照しない。
    if unsafe { ShowWindowAsync(h, n) } != 0 {
        return Ok(true);
    }
    // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。IsWindow より先に読む (IsWindow が値を
    // 書き換えない保証は文書に無いので)。
    let e = unsafe { GetLastError() };
    // SAFETY: ハンドルの値を渡すだけ。失敗が窓の消滅によるものかを見分ける。
    if unsafe { IsWindow(h) } == 0 {
        return Ok(false);
    }
    Err(e)
}

/// 子の窓を降りる深さの上限 (D-260)。読む間に窓の親子が変わっても終わるように置く。使い切ったら、途中の窓を受け手に
/// せず、読めなかったことにする
const CHILD_DEPTH_MAX: usize = 64;

/// 画面の点 `p` の下の、`hwnd` の中で最も深い子の窓 (無ければ `hwnd` 自身。D-260)。Win32 のボタンは子の窓で、親に
/// 置いたマウスのメッセージでは押されないので、受け手まで降りる。`hwnd` を覆う別の窓は見ない。窓が無ければ `Ok(None)`、
/// 窓はあるのに受け手を読めなければ `Err`。読み取りだけで、入力は送らない。
/// 点が 16 ビットに収まるかの判定は `click_lparam` だけに置く (`in_client` に含める)。
pub fn click_receiver(hwnd: usize, p: Point) -> Result<Option<ClickReceiver>, String> {
    let gone = || {
        // SAFETY: ハンドルの値を渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
        unsafe { IsWindow(hwnd as HWND) == 0 }
    };
    if gone() {
        return Ok(None);
    }
    match read_click_receiver(hwnd, p) {
        // 読みの失敗と、読めた後のどちらも、間に名指しの窓が消えていたら「窓が無い」にする
        _ if gone() => Ok(None),
        Ok(r) => Ok(Some(r)),
        Err(e) => Err(format!(
            "窓 (hwnd {hwnd:#x}) の中で押下を受ける窓を読めない: {e}"
        )),
    }
}

/// `click_receiver` の本体。名指しの窓があることは呼ぶ側が確かめてある。失敗の理由を文字列で返す。
fn read_click_receiver(hwnd: usize, p: Point) -> Result<ClickReceiver, String> {
    let mut at = hwnd;
    let mut reached = false;
    // 終わりを確かめる 1 回を足す
    for _ in 0..=CHILD_DEPTH_MAX {
        let pt = screen_to_client(at as HWND, p)?;
        // SAFETY: ハンドルの値と POINT の値渡しだけで、メモリは参照しない。
        let real = unsafe { RealChildWindowFromPoint(at as HWND, pt) };
        // SAFETY: どちらもハンドルの値を渡すだけ。null や無効なハンドルなら 0 が返り、メモリは参照しない。
        let usable = unsafe { IsWindowVisible(real) != 0 && IsWindowEnabled(real) != 0 };
        let skipping = || {
            let flags = CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT;
            // SAFETY: ハンドルの値、POINT の値渡し、旗だけ。無効なハンドルや親の外の点なら null が返る。
            hwnd_value(unsafe { ChildWindowFromPointEx(at as HWND, pt, flags) })
        };
        match next_child(at, hwnd_value(real), usable, &skipping) {
            Some(child) => at = child,
            None => {
                reached = true;
                break;
            }
        }
    }
    if !reached {
        return Err(format!("子の窓を {CHILD_DEPTH_MAX} 段たどっても終わらない"));
    }
    let h = at as HWND;
    let pt = screen_to_client(h, p)?;
    let client = Point::new(pt.x, pt.y);
    let mut c = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 書き込み可能な RECT を渡すだけ。失敗したら 0 が返る。
    if unsafe { GetClientRect(h, &mut c) } == 0 {
        return Err("GetClientRect が失敗した".to_string());
    }
    let inside = rect_of(&c).is_some_and(|r| r.contains(client));
    let pid = window_pid(h);
    if pid == 0 {
        return Err("受け手の窓の持ち主を読めない".to_string());
    }
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドルなら 0 が返る。
    let dpi = unsafe { GetDpiForWindow(h) };
    Ok(ClickReceiver {
        hwnd: at,
        // SAFETY: バッファの先頭と、その要素数 (cap) を渡す。関数は cap を超えて書かない。
        class: read_wide(|p, n| unsafe { GetClassNameW(h, p, n) }, 256),
        pid,
        client,
        in_client: inside && click_lparam(client).is_some(),
        dpi: (dpi > 0).then_some(dpi),
    })
}

/// 次に降りる子の窓 (純関数。D-260)。`real` は `RealChildWindowFromPoint` の返り、`real_usable` はそれが見えて有効か、
/// `skipping` は見えない・無効・透過の子を飛ばす選び直し。0 は null。`real` が親自身か null なら、選び直さずに終わる
/// (選び直すと、`RealChildWindowFromPoint` が避けたグループボックスが受け手になる)。
fn next_child(
    parent: usize,
    real: usize,
    real_usable: bool,
    skipping: &dyn Fn() -> usize,
) -> Option<usize> {
    let child = |h: usize| (h != 0 && h != parent).then_some(h);
    let real = child(real)?;
    if real_usable {
        Some(real)
    } else {
        child(skipping())
    }
}

/// 画面の点を窓の中身の座標に直す。`ScreenToClient` は右から左のレイアウトの窓で使えない (Microsoft Learn の Remarks) ので
/// `MapWindowPoints` を使う。0 が返ったときの見分けは `read_geometry` と同じ。
fn screen_to_client(h: HWND, p: Point) -> Result<POINT, String> {
    let mut pt = POINT { x: p.x, y: p.y };
    // SAFETY: 整数を 1 つ渡し、呼んだスレッドの最後のエラーの値を書き換えるだけ。メモリは参照しない。
    unsafe { SetLastError(0) };
    // SAFETY: pt は書き込み可能な POINT 1 つで、点の数に 1 を渡す。hWndFrom の null は画面座標を意味する。
    let mapped = unsafe { MapWindowPoints(std::ptr::null_mut(), h, &mut pt, 1) };
    if mapped == 0 {
        // SAFETY: 引数を持たず、呼んだスレッドの最後のエラーの値を読むだけ。
        let err = unsafe { GetLastError() };
        if err != 0 {
            return Err(format!("MapWindowPoints が失敗した (GetLastError {err})"));
        }
    }
    Ok(pt)
}

/// マウスのメッセージの lParam (純関数。D-260)。下位 16 ビットが x、上位 16 ビットが y で、どちらも符号つき。
/// 収まらない座標は、切り詰めると別の点になるので None。
fn click_lparam(p: Point) -> Option<LPARAM> {
    let x = i16::try_from(p.x).ok()? as u16;
    let y = i16::try_from(p.y).ok()? as u16;
    Some(((u32::from(y) << 16) | u32::from(x)) as LPARAM)
}

/// 置いてよいときの lParam (純関数。D-260)。受け手の今の持ち主 (`owner_pid`。窓が無ければ 0) が、読んだときの pid と
/// 違えば (閉じられたか、ハンドルが使い回された) None。受け手が今は名指しの窓の中に無い (`in_named` が偽) ときと、
/// 点が受け手の中身の外のときも None。
fn lparam_to_post(receiver: &ClickReceiver, owner_pid: u32, in_named: bool) -> Option<LPARAM> {
    if receiver.pid == 0 || owner_pid != receiver.pid || !in_named || !receiver.in_client {
        return None;
    }
    click_lparam(receiver.client)
}

/// `hwnd` が `named` 自身か、その子孫か (純関数。D-260)。`parent` は親の窓 (所有者は含まない。無ければ 0)。
/// `IsChild` を使わないのは、`WS_CHILD` を付けないまま `SetParent` で埋め込まれた子を、子でないと言いうるから (推定)。
fn is_within(named: usize, hwnd: usize, parent: &dyn Fn(usize) -> usize) -> bool {
    let mut at = hwnd;
    for _ in 0..=CHILD_DEPTH_MAX {
        if at == 0 {
            return false;
        }
        if at == named {
            return true;
        }
        at = parent(at);
    }
    false
}

/// 左ボタンの押下と離しのメッセージを、受け手の窓に 1 つずつ、待たずに置く (`PostMessageW`。D-260)。本物の入力では
/// なく、カーソルも前面もボタンの状態も動かさないので、効くかはアプリによる。置く直前に、受け手の持ち主と、受け手が
/// 名指しの窓 `named` 自身かその子孫かを見直す (許可を見たのは `named` だけなので。見直しと置くことの間の競合は残る。
/// `post_close` と同じ)。押下を置けなければ、離しは置かない。
pub fn post_click(named: usize, receiver: &ClickReceiver) -> PostedClick {
    let h = receiver.hwnd as HWND;
    let in_named = is_within(named, receiver.hwnd, &|c| {
        // SAFETY: ハンドルの値と旗を渡すだけで、メモリは参照しない。
        hwnd_value(unsafe { GetAncestor(c as HWND, GA_PARENT) })
    });
    let Some(lparam) = lparam_to_post(receiver, window_pid(h), in_named) else {
        return PostedClick::Nothing;
    };
    // SAFETY: ハンドルの値と整数を渡すだけ (このメッセージの wParam と lParam はポインターではない)。無効なハンドルなら
    // 0 が返り、メモリは参照しない。
    if unsafe { PostMessageW(h, WM_LBUTTONDOWN, MK_LBUTTON, lparam) } == 0 {
        return PostedClick::Nothing;
    }
    // SAFETY: 上と同じ。離しの wParam は、押されているボタンが無いので 0。
    if unsafe { PostMessageW(h, WM_LBUTTONUP, 0, lparam) } == 0 {
        return PostedClick::DownOnly;
    }
    PostedClick::Both
}

/// ウィンドウが入力を受け付ける (無効になっていない) か (D-062)。モーダルのダイアログ (保存の確認など) を開いている
/// 間、持ち主のウィンドウは無効になり、その「閉じる」ボタンは押せない。`close` はそれに合わせて断る。
/// 既に無いハンドル (見つけた後に閉じられた) は「無効」と区別するため true を返す (続く `post_close` が失敗して 12 になる)。
/// 読み取りだけ。
pub fn is_enabled(hwnd: usize) -> bool {
    let h = hwnd as HWND;
    // SAFETY: どちらもハンドルの値を渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
    unsafe { IsWindow(h) == 0 || IsWindowEnabled(h) != 0 }
}

/// ハンドルのウィンドウの状態 (`close` の後に消えたかを見る。D-062、D-096)。ハンドルが無効なら `Destroyed`。
/// 持ち主の pid が 0 か `pid` と違えば、ハンドルが別のウィンドウに再利用されたとみなして `Destroyed`。pid が同じで
/// 見えなければ `Hidden` (タスクトレイに入るアプリ)、見えれば `Visible`。pid を読んでから見えるかを見る
/// (再利用された別のウィンドウの可視を読まない)。
/// 壊れる途中の窓も見えない (Microsoft Learn の「Destroying a Window」: WM_DESTROY は窓を画面から外した後に送られる)
/// ので、WM_DESTROY の処理の間は `Hidden` が返る。隠れた瞬間で「隠れただけ」と決めないのは呼ぶ側 (`close` の待ち) の
/// 役目。見えないと読んだ後は、ハンドルと pid を読み直し、読む間に壊れた窓を `Hidden` と言わない。読み取りだけ。
pub fn presence_of(hwnd: usize, pid: u32) -> WindowPresence {
    let h = hwnd as HWND;
    let alive_same_owner = || {
        // SAFETY: ハンドルの値を渡すだけ。無効なハンドルなら 0 が返り、メモリは参照しない。
        if unsafe { IsWindow(h) } == 0 {
            return false;
        }
        let mut owner = 0u32;
        // SAFETY: owner は書き込み可能な u32 で、呼び出しの間だけ使われる。ハンドルが無効なら 0 が返り、owner は 0 のまま。
        unsafe { GetWindowThreadProcessId(h, &mut owner) };
        same_owner(owner, pid)
    };
    if !alive_same_owner() {
        return WindowPresence::Destroyed;
    }
    // SAFETY: ハンドルの値を渡すだけ。無効なハンドル (読む間に壊れた) なら 0 が返り、メモリは参照しない。
    if unsafe { IsWindowVisible(h) } != 0 {
        return WindowPresence::Visible;
    }
    // 見えない。IsWindowVisible は無効なハンドルにも 0 を返すので、読む間に壊れていないかを確かめ直す
    if alive_same_owner() {
        WindowPresence::Hidden
    } else {
        WindowPresence::Destroyed
    }
}

/// 窓の今の持ち主の pid `owner` (読めなければ 0) が、覚えている `expected` と同じか (純関数。D-264)。
/// 0 は「窓が無い」なので、両方 0 でも同じとは言わない。
fn same_owner(owner: u32, expected: u32) -> bool {
    owner != 0 && owner == expected
}

/// 点滅の指定を組む (純関数。D-264)。題名の帯とタスクバーのボタンの両方を `count` 回、`interval_ms` の速さで。
/// 終わりの無い指定 (`FLASHW_TIMER`、`FLASHW_TIMERNOFG`) は付けない。
fn flash_info(hwnd: usize, count: u32, interval_ms: u32) -> FLASHWINFO {
    FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd: hwnd as HWND,
        dwFlags: FLASHW_ALL,
        uCount: count,
        dwTimeout: interval_ms,
    }
}

/// 窓を `count` 回だけ点滅させる (`FlashWindowEx`。D-264)。すぐ戻り、点滅は OS が裏で続ける。入力は送らず、窓の活性も
/// 前面も変えない。戻り値は送ったか。直前に持ち主を見直し、窓が無いか持ち主が `pid` でなければ、送らずに false
/// (見直しと呼び出しの間に窓が替わる競合は残る。`post_close` と同じ)。
/// `FlashWindowEx` の戻り値は見ない。呼ぶ前に題名の帯が活性として描かれていたかを言うだけで、失敗の示し方は文書に無い
/// (Microsoft Learn の FlashWindowEx の Return value)。
pub fn flash(hwnd: usize, pid: u32, count: u32, interval_ms: u32) -> bool {
    if presence_of(hwnd, pid) == WindowPresence::Destroyed {
        return false;
    }
    let info = flash_info(hwnd, count, interval_ms);
    // SAFETY: info は cbSize を正しく入れた FLASHWINFO で、呼び出しの間だけ読まれる。中のハンドルは値として渡すだけで、
    // 無効になっていてもメモリは参照しない。
    unsafe { FlashWindowEx(&info) };
    true
}

/// 所有者の連鎖の根 (`GA_ROOTOWNER`)。所有者が無ければ (または無効なハンドルなら) そのまま返す。読み取りだけ。
pub fn owner_root(hwnd: usize) -> usize {
    // SAFETY: GetAncestor は無効なハンドルに対しては null を返すだけで、メモリを参照しない。
    let r = unsafe { GetAncestor(hwnd as HWND, GA_ROOTOWNER) };
    if r.is_null() { hwnd } else { hwnd_value(r) }
}

/// このプロセスが管理者権限で動いているか。確かめられなければ false (管理者のウィンドウへの送信は拒否側に倒れる)。
pub fn self_elevated() -> bool {
    // SAFETY: 引数なし。現在のプロセスの擬似ハンドルを返すだけで、閉じる必要はない。
    let me = unsafe { GetCurrentProcess() };
    token_elevated(me).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{WDA_MONITOR, WS_EX_TRANSPARENT};

    /// (形, 容量) とその読みの答え
    type Answer<'a> = ((u32, usize), Result<&'a str, u32>);

    /// 名前の読み直し (D-145)。`answers` は (flag, cap) ごとの答えで、無い組は 5 で失敗する。呼び出しを記録する
    fn read_name(answers: &[Answer<'_>]) -> (String, Vec<(u32, usize)>) {
        let mut calls = Vec::new();
        let name = image_name_from(|flag, cap| {
            calls.push((flag, cap));
            answers
                .iter()
                .find(|(k, _)| *k == (flag, cap))
                .map(|(_, v)| v.map(OsString::from))
                .unwrap_or(Err(5))
        });
        (name, calls)
    }

    /// 押下の座標の詰め方 (D-260)。負の座標は 16 ビットの符号つきで詰め、相手の半分を汚さない。収まらなければ None
    #[test]
    fn click_lparam_packs_signed_words() {
        let at = |x, y| click_lparam(Point::new(x, y));
        assert_eq!(at(10, 20), Some(0x0014_000A));
        assert_eq!(at(-5, -7), Some(0xFFF9_FFFB));
        assert_eq!(at(-5, 7), Some(0x0007_FFFB));
        assert_eq!(at(32767, -32768), Some(0x8000_7FFF));
        assert_eq!(at(32768, 0), None);
        assert_eq!(at(0, -32769), None);
    }

    /// 子の窓の選び方 (D-260)。選び直すのは、返りの子が見えないか無効のときだけ
    #[test]
    fn next_child_reselects_only_when_child_is_hidden_or_disabled() {
        let (parent, child, other) = (0x10, 0x20, 0x30);
        let never = || -> usize { panic!("選び直さない") };
        for usable in [true, false] {
            assert_eq!(next_child(parent, parent, usable, &never), None);
            assert_eq!(next_child(parent, 0, usable, &never), None);
        }
        assert_eq!(next_child(parent, child, true, &never), Some(child));
        assert_eq!(next_child(parent, child, false, &|| parent), None);
        assert_eq!(next_child(parent, child, false, &|| 0), None);
        assert_eq!(next_child(parent, child, false, &|| other), Some(other));
    }

    /// 置く直前の見直し (D-260)。受け手の持ち主が替わったか、窓が無いか、座標が収まらなければ置かない
    #[test]
    fn lparam_to_post_refuses_changed_owner() {
        let p = Point::new(10, 20);
        let r = |pid| receiver(pid, p, true);
        assert_eq!(lparam_to_post(&r(7), 7, true), click_lparam(p));
        assert!(lparam_to_post(&r(7), 7, true).is_some());
        assert_eq!(lparam_to_post(&r(7), 8, true), None);
        assert_eq!(lparam_to_post(&r(7), 0, true), None);
        assert_eq!(lparam_to_post(&r(0), 7, true), None);
        assert_eq!(lparam_to_post(&r(0), 0, true), None);
        let far = receiver(7, Point::new(32768, 0), true);
        assert_eq!(lparam_to_post(&far, 7, true), None);
    }

    /// 持ち主が同じでも、受け手が名指しの窓の中に無い (親が替わった、同じプロセスでハンドルが使い回された) ときと、
    /// 点が受け手の中身の外のときは置かない (D-260)
    #[test]
    fn lparam_to_post_refuses_receiver_outside_named_or_point_outside_client() {
        let p = Point::new(10, 20);
        assert_eq!(lparam_to_post(&receiver(7, p, true), 7, false), None);
        assert_eq!(lparam_to_post(&receiver(7, p, false), 7, true), None);
    }

    /// 名指しの窓の中か (D-260)。自身と子孫 (上限の深さまで) は中。別の親の窓、消えた窓、親が輪になった窓は外
    #[test]
    fn is_within_follows_parents_up_to_named() {
        // 3 → 2 → 1 → 100 (デスクトップ) → 0。5 → 100
        let parent = |h: usize| match h {
            3 => 2,
            2 => 1,
            1 | 5 => 100,
            _ => 0,
        };
        assert!(is_within(1, 1, &parent));
        assert!(is_within(1, 2, &parent));
        assert!(is_within(1, 3, &parent));
        assert!(!is_within(1, 5, &parent));
        assert!(!is_within(2, 1, &parent));
        assert!(!is_within(1, 0, &parent));
        assert!(!is_within(0, 0, &parent));
        assert!(!is_within(1, 7, &|h| if h == 7 { 8 } else { 7 }));
        let deep = |h: usize| h - 1;
        assert!(is_within(1, 1 + CHILD_DEPTH_MAX, &deep));
        assert!(!is_within(1, 2 + CHILD_DEPTH_MAX, &deep));
    }

    fn receiver(pid: u32, client: Point, in_client: bool) -> ClickReceiver {
        ClickReceiver {
            hwnd: 0,
            class: String::new(),
            pid,
            client,
            in_client,
            dpi: Some(96),
        }
    }

    /// 点滅の指定 (D-264)。題名の帯とタスクバーの両方で、終わりの無い指定を付けず、回数と速さをそのまま渡す
    #[test]
    fn flash_info_uses_all_flags_and_given_count() {
        let i = flash_info(0x10, 3, 200);
        assert_eq!(i.cbSize as usize, size_of::<FLASHWINFO>());
        assert_eq!(i.hwnd as usize, 0x10);
        assert_eq!(i.dwFlags, FLASHW_ALL);
        assert_eq!(i.uCount, 3);
        assert_eq!(i.dwTimeout, 200);
    }

    /// 送る直前の見直し (D-264)。持ち主が替わったか、窓が無ければ点滅させない
    #[test]
    fn flash_refuses_changed_owner_or_missing_window() {
        assert!(same_owner(7, 7));
        assert!(!same_owner(8, 7));
        assert!(!same_owner(0, 7));
        assert!(!same_owner(7, 0));
        assert!(!same_owner(0, 0));
        // どの窓でもないハンドル。見直しが壊れていても、どの窓にも届かない
        assert!(!flash(0, 1, 1, 100));
    }

    /// 応答の問い合わせの結果 (D-234)。0 が返っても、時間切れ (1460) だけを「応答しない」とし、理由の無い失敗 (0) と
    /// 壊れたハンドル (1400) は「分からない」にする
    #[test]
    fn responding_from_tells_timeout_from_other_failures() {
        assert_eq!(responding_from(true, 0), Some(true));
        assert_eq!(responding_from(false, 1460), Some(false));
        assert_eq!(responding_from(false, 0), None);
        assert_eq!(responding_from(false, 1400), None);
    }

    /// 送った結果の読み (D-252)。窓が壊れたかプロセスが終わった (1400) のを、時間切れ (1460) やほかの失敗と分ける。
    /// 返り値を見るのは成功のときだけ
    #[test]
    fn send_outcome_from_tells_gone_from_timeout() {
        assert_eq!(send_outcome_from(true, 0, 1), SendOutcome::Returned(1));
        assert_eq!(send_outcome_from(true, 1400, 0), SendOutcome::Returned(0));
        assert_eq!(send_outcome_from(false, 1460, 1), SendOutcome::TimedOut);
        assert_eq!(send_outcome_from(false, 1400, 1), SendOutcome::Gone);
        assert_eq!(send_outcome_from(false, 5, 1), SendOutcome::Failed(5));
        assert_eq!(send_outcome_from(false, 0, 0), SendOutcome::Failed(0));
    }

    /// 同じプロセスの窓の選び方 (D-252)。別のプロセスの窓が前後と間に挟まっても、同じ pid の窓だけを元の順で返す
    #[test]
    fn same_process_windows_keeps_order_and_excludes_self() {
        let (own, app) = (7, 20);
        let all = [
            (0x50, 30),
            (0x10, app),
            (0x40, own),
            (0x30, app),
            (0x60, 0),
            (0x20, app),
            (0x70, 30),
        ];
        for named in [0x10, 0x30, 0x20] {
            assert_eq!(
                same_process_windows(named, own, &all),
                [0x10, 0x30, 0x20],
                "{named:#x}"
            );
        }
        assert!(same_process_windows(0x99, own, &all).is_empty(), "無い窓");
        assert!(same_process_windows(0x40, own, &all).is_empty(), "自分");
        assert!(same_process_windows(0x60, own, &all).is_empty(), "pid 0");
    }

    /// たどりの 1 歩の結果 (D-251)。NULL は、誤りの値が 0 のときだけ「最後まで進んだ」とし、前の窓が閉じられた (1400)
    /// などは「切れた」にする。窓が返れば、誤りの値は見ない
    #[test]
    fn walk_step_from_tells_end_from_a_cut() {
        assert_eq!(walk_step_from(0, 0), WalkStep::End);
        assert_eq!(walk_step_from(0, 1400), WalkStep::Lost(1400));
        assert_eq!(walk_step_from(0, 5), WalkStep::Lost(5));
        assert_eq!(walk_step_from(0x10, 0), WalkStep::Next(0x10));
        assert_eq!(walk_step_from(0x10, 1400), WalkStep::Next(0x10));
    }

    /// 台本どおりに答える `walk_top_windows` (D-251)。`script` は歩の答えの列で、使い切ったら最後の答えを繰り返す。
    /// 結果と、`next` に渡った値の列を返す
    fn walk(
        listed: &[usize],
        script: &[WalkStep],
        alive: impl Fn(usize) -> bool,
    ) -> (Result<Vec<usize>, u32>, Vec<Option<usize>>) {
        let mut asked = Vec::new();
        let found = walk_top_windows(
            &|| listed.to_vec(),
            &mut |after| {
                let step = script.get(asked.len()).or(script.last());
                asked.push(after);
                *step.expect("台本が空でない")
            },
            &alive,
        );
        (found, asked)
    }

    /// 頭から打った回数 (`next(None)` の回数)
    fn starts(asked: &[Option<usize>]) -> usize {
        asked.iter().filter(|a| a.is_none()).count()
    }

    /// 最後まで順にたどり、前の答えを次の問いに渡す (D-251)
    #[test]
    fn walk_top_windows_collects_in_order_until_end() {
        use WalkStep::{End, Next};
        let (found, asked) = walk(&[1, 2, 3], &[Next(1), Next(2), Next(3), End], |_| true);
        assert_eq!(found, Ok(vec![1, 2, 3]));
        assert_eq!(asked, [None, Some(1), Some(2), Some(3)]);
    }

    /// 途中で切れたら、一覧の窓が欠けていなくても頭から打ち直し、切れる前に会った窓も残す (D-251)
    #[test]
    fn walk_top_windows_restarts_when_cut_and_keeps_what_it_saw() {
        use WalkStep::{End, Lost, Next};
        let steps = [Next(1), Next(2), Lost(1400), Next(1), Next(3), End];
        let (found, asked) = walk(&[1], &steps, |_| true);
        assert_eq!(found, Ok(vec![1, 2, 3]));
        assert_eq!(asked, [None, Some(1), Some(2), None, Some(1), Some(3)]);
    }

    /// 毎回切れるなら、上限の回数で諦めて `Err` (集めた分を、最後まで見たものとして返さない)。値は最後の誤り (D-251)
    #[test]
    fn walk_top_windows_gives_up_when_every_attempt_is_cut() {
        use WalkStep::{Lost, Next};
        let mut asked = Vec::new();
        let found = walk_top_windows(
            &|| vec![1],
            &mut |after| {
                asked.push(after);
                if after.is_none() { Next(1) } else { Lost(1400) }
            },
            &|_| true,
        );
        assert_eq!(found, Err(1400));
        assert_eq!(starts(&asked), 5);
    }

    /// 欠けたまま最後まで進んだ回があっても、ほかの回が切れていれば `Err` (欠けは窓が動いて間を飛ばした印とみる。一緒に
    /// 飛ばした一覧に無い窓を黙って落とさない)。切れた回が先でも後でも同じ (D-251)
    #[test]
    fn walk_top_windows_fails_when_a_short_walk_is_mixed_with_cuts() {
        use WalkStep::{End, Lost, Next};
        let (found, asked) = walk(&[1, 2], &[Next(1), End, Lost(1400)], |_| true);
        assert_eq!(found, Err(1400));
        assert_eq!(starts(&asked), 5);

        let mut cut_first = vec![Lost(5)];
        cut_first.extend([Next(1), End].repeat(WALK_ATTEMPTS));
        let (found, asked) = walk(&[1, 2], &cut_first, |_| true);
        assert_eq!(found, Err(5));
        assert_eq!(starts(&asked), 5);
    }

    /// 同じ窓にもう一度会っても止まらず、足さずに進む (D-251)
    #[test]
    fn walk_top_windows_passes_windows_it_already_saw() {
        use WalkStep::{End, Next};
        let steps = [Next(1), Next(2), Next(1), Next(3), End];
        let (found, asked) = walk(&[1], &steps, |_| true);
        assert_eq!(found, Ok(vec![1, 2, 3]));
        assert_eq!(starts(&asked), 1);
    }

    /// 終わらないたどりは歩数の上限で切り、途中で切れたのと同じに扱う (D-251)
    #[test]
    fn walk_top_windows_stops_at_step_limit() {
        let (found, asked) = walk(&[1], &[WalkStep::Next(1)], |_| true);
        assert_eq!(found, Err(0));
        assert_eq!(asked.len(), WALK_ATTEMPTS * WALK_STEPS);
    }

    /// 欠けは 1 回のたどりごとに見る。1 回目が 2 と 9、2 回目が 9 と 3 を飛ばすと、一覧の窓 1、2、3 は足し合わせでそろうが、
    /// 一覧に無い 9 にはどちらも会っていない。ここで終わらずに打ち直して 9 を拾う (D-251)
    #[test]
    fn walk_top_windows_judges_completeness_per_walk_not_by_the_union() {
        use WalkStep::{End, Next};
        let mut steps = vec![Next(1), Next(3), End, Next(1), Next(2), End];
        steps.extend([Next(1), Next(2), Next(9), Next(3), End]);
        let (found, asked) = walk(&[1, 2, 3], &steps, |_| true);
        assert_eq!(found, Ok(vec![1, 3, 2, 9]));
        assert_eq!(starts(&asked), 3);
    }

    /// 一覧は打ち直しのたびに読み直す。1 回目のたどりの途中で 2 が別の窓の子になると、2 はまだあるが一覧からもたどりからも
    /// 消える。2 回目が落ち着いて最後まで進めば、それで終わる。欠けは集合で比べ、一覧の並びだけの違いは同じ欠けとみる
    /// (D-251)
    #[test]
    fn walk_top_windows_rereads_the_list_for_each_walk() {
        use WalkStep::{End, Next};
        let reads = std::cell::Cell::new(0);
        let read = |lists: [&[usize]; 2]| lists[reads.replace(reads.get() + 1) % 2].to_vec();
        let mut steps = [Next(1), Next(2), End, Next(1), Next(9), Next(3), End].into_iter();
        let found = walk_top_windows(
            &|| read([&[1, 2, 3], &[1, 3]]),
            &mut |_| steps.next().expect("2 回目で終わる"),
            &|_| true,
        );
        assert_eq!(found, Ok(vec![1, 2, 9, 3]));
        assert_eq!(reads.get(), 2);

        let mut steps = [Next(1), End].repeat(WALK_ATTEMPTS).into_iter();
        let found = walk_top_windows(
            &|| read([&[1, 2, 3], &[1, 3, 2]]),
            &mut |_| steps.next().expect("5 回で終わる"),
            &|_| true,
        );
        assert_eq!(found, Ok(vec![1]));
    }

    /// 一覧はたどりの直前に読む。後で読むと、たどりが飛ばした一覧の窓 (2) がその間に別の窓の子になったとき、一覧から
    /// 消えていて欠けに気づかず、一緒に飛ばした 9 を落とす (D-251)
    #[test]
    fn walk_top_windows_reads_the_list_before_each_walk() {
        use WalkStep::{End, Next};
        let walked = std::cell::Cell::new(false);
        let mut steps = [Next(1), End, Next(1), Next(9), End].into_iter();
        let found = walk_top_windows(
            &|| if walked.get() { vec![1] } else { vec![1, 2] },
            &mut |_| {
                walked.set(true);
                steps.next().expect("2 回目で終わる")
            },
            &|_| true,
        );
        assert_eq!(found, Ok(vec![1, 9]));
    }

    /// 5 回とも最後まで進んでも、欠けた窓が回によって違えば `Err` (たどりに出ない窓がある環境ではなく、窓が動いている)。
    /// 切れた回もあれば、値はそのときの誤り (D-251)
    #[test]
    fn walk_top_windows_fails_when_the_missing_windows_differ_between_walks() {
        use WalkStep::{End, Lost, Next};
        let steps = [Next(1), Next(3), End, Next(1), Next(2), End].repeat(WALK_ATTEMPTS);
        let (found, asked) = walk(&[1, 2, 3], &steps, |_| true);
        assert_eq!(found, Err(0));
        assert_eq!(starts(&asked), 5);

        let mut cut_first = vec![Lost(5)];
        cut_first.extend(steps);
        let (found, asked) = walk(&[1, 2, 3], &cut_first, |_| true);
        assert_eq!(found, Err(5));
        assert_eq!(starts(&asked), 5);
    }

    /// 最後まで進んでも、一覧の窓のうちまだあるものに会っていなければ打ち直す。閉じられた窓なら待たない。毎回同じ窓が
    /// 欠けるなら、上限の回数で、集めた分を返す (D-251)
    #[test]
    fn walk_top_windows_retries_when_a_live_listed_window_is_missing() {
        use WalkStep::{End, Next};
        let listed = [1, 2, 3];
        let steps = [Next(1), End, Next(1), Next(2), Next(3), End];
        let (found, asked) = walk(&listed, &steps, |_| true);
        assert_eq!(found, Ok(vec![1, 2, 3]));
        assert_eq!(starts(&asked), 2, "欠けていれば打ち直す");

        let (found, asked) = walk(&listed, &steps, |h| h == 1);
        assert_eq!(found, Ok(vec![1]));
        assert_eq!(starts(&asked), 1, "閉じられた窓は待たない");

        let always_short = [Next(1), End].repeat(WALK_ATTEMPTS);
        let (found, asked) = walk(&listed, &always_short, |_| true);
        assert_eq!(found, Ok(vec![1]));
        assert_eq!(starts(&asked), 5, "欠けが続いても上限まで");
    }

    /// 一覧に無い窓が先に、たどった順で並び、一覧の窓は一覧の順のまま続く (たどりの順には合わせない) (D-251)
    #[test]
    fn stack_order_puts_unlisted_first_and_keeps_listed_order() {
        assert_eq!(
            stack_order(&[10, 11, 12], &[1, 11, 10, 2, 12]),
            [(1, false), (2, false), (10, true), (11, true), (12, true)]
        );
        assert_eq!(stack_order(&[10, 11], &[]), [(10, true), (11, true)]);
    }

    /// たどりが最後まで進めなければ、一覧の窓だけで続けずに失敗にし、文に最後の誤りの値を入れる。進めれば `stack_order` の
    /// 並び (D-251)
    #[test]
    fn stack_hwnds_fails_when_the_walk_never_ends() {
        use WalkStep::{End, Lost, Next};
        let list = || vec![10, 11];
        let e = stack_hwnds(&list, &mut |_| Lost(1400), &|_| true).unwrap_err();
        assert!(e.contains("読み切れない") && e.contains("1400"), "{e}");
        let mut steps = [Next(1), Next(11), Next(10), End].into_iter();
        let order = stack_hwnds(&list, &mut |_| steps.next().unwrap(), &|_| true);
        assert_eq!(order, Ok(stack_order(&[10, 11], &[1, 11, 10])));
        assert_eq!(order, Ok(vec![(1, false), (10, true), (11, true)]));
    }

    /// 並びは、たどりの後に読み直した一覧で決める (たどりの間に手前と奥が入れ替わった窓を、古い順で覆いに使わない。
    /// たどりの間に出た普通の窓も `listed` が真になる) (D-251)
    #[test]
    fn stack_hwnds_orders_by_the_list_read_after_the_walk() {
        use WalkStep::{End, Next};
        let walked = std::cell::Cell::new(false);
        let list = || {
            if walked.get() {
                vec![12, 11, 10]
            } else {
                vec![10, 11]
            }
        };
        let mut steps = [Next(1), Next(12), Next(10), Next(11), End].into_iter();
        let order = stack_hwnds(
            &list,
            &mut |_| {
                walked.set(true);
                steps.next().unwrap()
            },
            &|_| true,
        );
        assert_eq!(
            order,
            Ok(vec![(1, false), (12, true), (11, true), (10, true)])
        );
    }

    /// 配置の読みの判定と換算 (D-229)。状態は `show_cmd` で決め、`flags` は最小化のときだけ見る (最大化を解いた窓に
    /// 残る旗で真にしない)。矩形は、ツールウィンドウならそのまま、それ以外は作業領域のずれを足す
    #[test]
    fn placement_from_reads_state_and_converts_workspace_coordinates() {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        const NORMAL: u32 = SW_SHOWNORMAL as u32;
        const MAX: u32 = SW_SHOWMAXIMIZED as u32;
        const MIN: u32 = SW_SHOWMINIMIZED as u32;
        const TO_MAX: u32 = WPF_RESTORETOMAXIMIZED;
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let plain = rect(300, 200, 918, 647);
        // (show_cmd, flags) → (maximized, restores_maximized)
        for (cmd, flags, want) in [
            (NORMAL, 0, (false, false)),
            (NORMAL, TO_MAX, (false, false)),
            (MAX, TO_MAX, (true, false)),
            (MAX, 0, (true, false)),
            (MIN, 0, (false, false)),
            (MIN, TO_MAX, (false, true)),
        ] {
            let p = placement_from(cmd, flags, &plain, false, Some((0, 0)));
            assert_eq!(
                (p.maximized, p.restores_maximized),
                want,
                "show_cmd={cmd} flags={flags}"
            );
        }
        let normal =
            |r: RECT, tool, offset| placement_from(NORMAL, 0, &r, tool, offset).normal_rect;
        let as_is = Some(Rect::new(300, 200, 618, 447));
        assert_eq!(normal(plain, false, Some((0, 0))), as_is);
        assert_eq!(
            normal(plain, false, Some((60, 48))),
            Some(Rect::new(360, 248, 618, 447))
        );
        // ツールウィンドウは画面座標なので足さない (ずれが読めなくてもよい)
        assert_eq!(normal(plain, true, Some((60, 48))), as_is);
        assert_eq!(normal(plain, true, None), as_is);
        // ずれが読めなければ、ずれた値を返さない
        assert_eq!(normal(plain, false, None), None);
        // 左上が負の画面
        assert_eq!(
            normal(rect(-1900, 100, -1300, 500), false, Some((0, 40))),
            Some(Rect::new(-1900, 140, 600, 400))
        );
        // 壊れた矩形でも状態は返す
        let broken = placement_from(MAX, 0, &rect(500, 0, 400, 100), false, Some((0, 0)));
        assert_eq!(broken.normal_rect, None);
        assert!(broken.maximized);
        // 足し算の溢れ (panic しない)
        assert_eq!(
            normal(rect(i32::MAX - 10, 0, i32::MAX, 10), false, Some((60, 0))),
            None
        );
    }

    /// 1024 で読めればそれだけ。失敗なら誤りの値を問わず 32768 で 1 回読み直し、WIN32 が駄目なら NATIVE。
    /// 最後の要素が空なら次の形へ進み、どちらも駄目なら空 (D-145)
    #[test]
    fn image_name_from_widens_and_falls_back_to_native() {
        const W: u32 = PROCESS_NAME_WIN32;
        const N: u32 = PROCESS_NAME_NATIVE;
        const NATIVE_X: &str = r"\Device\HarddiskVolume3\Apps\x.exe";
        // 1 回で読める
        let (name, calls) = read_name(&[((W, 1024), Ok(r"C:\Windows\notepad.exe"))]);
        assert_eq!(name, "notepad.exe");
        assert_eq!(calls, vec![(W, 1024)]);
        // 1024 が 122 (足りない)、32768 で読める。NATIVE は呼ばれない
        let (name, calls) = read_name(&[
            ((W, 1024), Err(122)),
            ((W, 32768), Ok(r"C:\long\path\app.exe")),
        ]);
        assert_eq!(name, "app.exe");
        assert_eq!(calls, vec![(W, 1024), (W, 32768)]);
        // WIN32 が 5 で失敗、NATIVE で読める
        let (name, _) = read_name(&[((N, 1024), Ok(NATIVE_X))]);
        assert_eq!(name, "x.exe");
        // WIN32 の最後の要素が空なら NATIVE へ進む
        let (name, calls) = read_name(&[((W, 1024), Ok(r"C:\dir\")), ((N, 1024), Ok(NATIVE_X))]);
        assert_eq!(name, "x.exe");
        assert_eq!(calls, vec![(W, 1024), (N, 1024)]);
        // 両方が 1024 でも 32768 でも失敗 → 空
        let (name, calls) = read_name(&[]);
        assert_eq!(name, "");
        assert_eq!(calls, vec![(W, 1024), (W, 32768), (N, 1024), (N, 32768)]);
        // NATIVE の末尾が `\` → 空。NATIVE が空の文字列 → 空
        let (name, _) = read_name(&[((N, 1024), Ok(r"\Device\HarddiskVolume3\dir\"))]);
        assert_eq!(name, "");
        let (name, _) = read_name(&[((N, 1024), Ok(""))]);
        assert_eq!(name, "");
    }

    /// 透けうるかは層の属性で決まる (D-077)。失敗 (ピクセルごとのアルファ)、色キー、255 未満の alpha は透ける。
    /// alpha 255 の層付きの窓と `LWA_ALPHA` の無い層付きの窓は不透明 (層付きのアプリのたびに断らない)。
    /// `WS_EX_TRANSPARENT` (ヒットテストだけ) は見ない
    #[test]
    fn see_through_by_layered_attributes() {
        // 層なし: 属性に関わらず不透明
        assert!(!see_through(0, None));
        assert!(!see_through(WS_EX_TOOLWINDOW, Some((LWA_ALPHA, 0))));
        // 層ありで失敗 (UpdateLayeredWindow など)
        assert!(see_through(WS_EX_LAYERED, None));
        // 色キー
        assert!(see_through(WS_EX_LAYERED, Some((LWA_COLORKEY, 255))));
        assert!(see_through(
            WS_EX_LAYERED,
            Some((LWA_COLORKEY | LWA_ALPHA, 255))
        ));
        // alpha 254 は透け、255 は不透明
        assert!(see_through(WS_EX_LAYERED, Some((LWA_ALPHA, 254))));
        assert!(!see_through(WS_EX_LAYERED, Some((LWA_ALPHA, 255))));
        // LWA_ALPHA が無ければ alpha の値は使わない
        assert!(!see_through(WS_EX_LAYERED, Some((0, 0))));
        // TRANSPARENT だけ (層なし) は不透明、層付きでも TRANSPARENT は判定を変えない
        assert!(!see_through(WS_EX_TRANSPARENT, None));
        assert!(!see_through(
            WS_EX_LAYERED | WS_EX_TRANSPARENT,
            Some((LWA_ALPHA, 255))
        ));
    }

    /// 一覧に入る形 (題名があり、ツールウィンドウでない) の判定 (D-142)。題名が無いか、ツールウィンドウなら偽
    #[test]
    fn listed_style_needs_title_and_no_tool_window() {
        assert!(listed_style(true, 0));
        assert!(listed_style(true, WS_EX_LAYERED));
        assert!(!listed_style(false, 0));
        assert!(!listed_style(true, WS_EX_TOOLWINDOW));
        assert!(!listed_style(false, WS_EX_TOOLWINDOW));
    }

    /// 無効なハンドル (0) では覆う窓の性質もスレッドも読めない (D-142。読めなければ隠れに数える向き)
    #[test]
    fn cover_traits_is_none_for_invalid_handle() {
        assert_eq!(cover_traits(0), None);
        assert_eq!(window_thread(0), None);
    }

    /// ポップアップらしさの印 (D-143): NOACTIVATE か、題名の帯 (BORDER と DLGFRAME の両方) のそろわない POPUP。
    /// 帯のそろったポップアップ (ダイアログ) と普通の窓は当たらない。値はメモ帳で読んだもの (spec の実測)
    #[test]
    fn popup_style_marks_noactivate_and_captionless_popup() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            WS_BORDER, WS_DLGFRAME, WS_OVERLAPPEDWINDOW,
        };
        assert!(popup_style(0, WS_EX_NOACTIVATE));
        assert!(popup_style(WS_OVERLAPPEDWINDOW, WS_EX_NOACTIVATE));
        assert!(popup_style(WS_POPUP, 0));
        assert!(popup_style(WS_POPUP | WS_BORDER, 0), "帯の片方 (BORDER)");
        assert!(
            popup_style(WS_POPUP | WS_DLGFRAME, 0),
            "帯の片方 (DLGFRAME)"
        );
        assert!(
            popup_style(0x9400_0000, 0x0820_0000),
            "メモ帳のツールチップ"
        );
        assert!(!popup_style(WS_POPUP | WS_CAPTION, 0), "ダイアログ");
        assert!(!popup_style(WS_OVERLAPPEDWINDOW, 0));
        assert!(!popup_style(0x14cf_0000, 0x110), "メモ帳の本体");
        assert!(!popup_style(0, 0));
    }

    /// 読めない窓 (無効なハンドル) はポップアップらしい側に倒す (D-143)
    #[test]
    fn looks_popup_is_true_for_invalid_handle() {
        assert!(looks_popup(0));
    }

    /// 見えているかの判定の元 (D-099): 見えて cloaked でなければ入れない (None)。見えて cloaked なら cloaked、
    /// 見えなければ cloaked かどうかに関わらず hidden
    #[test]
    fn hidden_state_splits_shown_hidden_and_cloaked() {
        assert_eq!(hidden_state(true, false), None);
        assert_eq!(hidden_state(true, true), Some(true));
        assert_eq!(hidden_state(false, false), Some(false));
        assert_eq!(hidden_state(false, true), Some(false));
    }

    #[test]
    fn not_a_cover_adds_capture_exclusion_and_inexact_frame() {
        // 普通の不透明な窓 (affinity が読めない場合も含む) は覆い
        assert!(!not_a_cover(0, None, None, true, true));
        assert!(!not_a_cover(0, None, Some(0), true, true));
        // WDA_MONITOR は黒く写るので覆いのまま
        assert!(!not_a_cover(0, None, Some(WDA_MONITOR), true, true));
        // 撮影から外れる窓は写らないので覆いにしない
        assert!(not_a_cover(
            0,
            None,
            Some(WDA_EXCLUDEFROMCAPTURE),
            true,
            true
        ));
        // DWM の枠が取れない窓は覆いにしない
        assert!(not_a_cover(0, None, Some(0), false, true));
        // 層の属性で透ける窓は今までどおり
        assert!(not_a_cover(WS_EX_LAYERED, None, Some(0), true, true));
    }

    /// `GetWindowRgnBox` の戻り値の分類 (D-112)。ERROR はリージョンが無いとみなし、範囲外の値と大きさ 0 以下の
    /// SIMPLEREGION は COMPLEX (断る向き)。i32 の端の値でも panic しない
    #[test]
    fn classify_region_maps_codes_and_fails_closed() {
        assert_eq!(classify_region(0, 0, 0, 0, 0), WindowRegion::NoRegion);
        assert_eq!(classify_region(1, 0, 0, 0, 0), WindowRegion::Empty);
        assert_eq!(
            classify_region(2, 10, 20, 310, 220),
            WindowRegion::Simple(Rect::new(10, 20, 300, 200))
        );
        // 幅 0 と負の幅
        assert_eq!(classify_region(2, 10, 20, 10, 220), WindowRegion::Complex);
        assert_eq!(classify_region(2, 10, 20, 5, 220), WindowRegion::Complex);
        assert_eq!(classify_region(3, 0, 0, 100, 100), WindowRegion::Complex);
        // 範囲外の戻り値
        assert_eq!(classify_region(-1, 0, 0, 100, 100), WindowRegion::Complex);
        assert_eq!(classify_region(4, 0, 0, 100, 100), WindowRegion::Complex);
        // i32 の引き算なら debug で panic する端の値
        assert_eq!(
            classify_region(2, i32::MIN, 0, i32::MAX, 1),
            WindowRegion::Simple(Rect::new(i32::MIN, 0, u32::MAX, 1))
        );
    }

    /// リージョンが枠をまるごと覆うときだけ覆いに数える (D-112)。矩形は窓の原点 (`GetWindowRect` の左上) から
    /// 画面に直して比べる。原点が読めない、足し算が溢れる場合は偽 (断る向き)
    #[test]
    fn region_covers_frame_only_when_region_contains_frame() {
        let frame = Rect::new(960, 540, 640, 400);
        let origin = Some((960, 540));
        assert!(region_covers_frame(frame, origin, WindowRegion::NoRegion));
        assert!(region_covers_frame(frame, None, WindowRegion::NoRegion));
        assert!(!region_covers_frame(frame, origin, WindowRegion::Empty));
        assert!(!region_covers_frame(frame, origin, WindowRegion::Complex));
        let simple = |x, y, w, h| WindowRegion::Simple(Rect::new(x, y, w, h));
        // 枠と同じ、枠より大きい
        assert!(region_covers_frame(frame, origin, simple(0, 0, 640, 400)));
        assert!(region_covers_frame(frame, origin, simple(-5, -5, 700, 500)));
        // 枠の一部
        assert!(!region_covers_frame(
            frame,
            origin,
            simple(10, 20, 300, 200)
        ));
        assert!(!region_covers_frame(frame, origin, simple(0, 0, 639, 400)));
        // 原点が読めない
        assert!(!region_covers_frame(frame, None, simple(0, 0, 640, 400)));
        // 見えない縁で原点が枠より 7 ピクセル左上の窓
        let edged = Some((953, 533));
        assert!(region_covers_frame(frame, edged, simple(0, 0, 654, 414)));
        assert!(!region_covers_frame(frame, edged, simple(0, 0, 640, 400)));
        // 負の原点
        let left = Rect::new(-1000, -500, 400, 300);
        assert!(region_covers_frame(
            left,
            Some((-1000, -500)),
            simple(0, 0, 400, 300)
        ));
        // 足し算の溢れ (panic しない)
        assert!(!region_covers_frame(
            frame,
            Some((i32::MAX, 0)),
            simple(10, 0, 10, 10)
        ));
        // 端の値の Simple (panic しない)
        assert!(!region_covers_frame(
            Rect::new(0, 0, 100, 100),
            Some((0, 0)),
            simple(i32::MIN, 0, u32::MAX, 1)
        ));
    }

    /// リージョンが枠をまるごと覆わない窓は、他が全部覆いでも覆いにしない (D-112)
    #[test]
    fn not_a_cover_adds_partial_region() {
        assert!(not_a_cover(0, None, Some(0), true, false));
        assert!(!not_a_cover(0, None, Some(0), true, true));
    }

    /// 右から左のレイアウトの窓は原点を読まず、枠と同じリージョンでも覆いにしない (D-112。断る向き)。
    /// それ以外の窓は `GetWindowRect` の左上をそのまま使う
    #[test]
    fn region_origin_drops_rtl_layout() {
        let frame = Rect::new(960, 540, 640, 400);
        let full = WindowRegion::Simple(Rect::new(0, 0, 640, 400));
        let read = Some((960, 540));
        assert_eq!(region_origin(0, read), read);
        assert_eq!(region_origin(WS_EX_LAYERED, read), read);
        assert_eq!(region_origin(0, None), None);
        assert_eq!(region_origin(WS_EX_LAYOUTRTL, read), None);
        assert_eq!(region_origin(WS_EX_LAYOUTRTL | WS_EX_LAYERED, read), None);
        assert!(region_covers_frame(frame, region_origin(0, read), full));
        let rtl = region_covers_frame(frame, region_origin(WS_EX_LAYOUTRTL, read), full);
        assert!(!rtl);
        assert!(not_a_cover(WS_EX_LAYOUTRTL, None, Some(0), true, rtl));
        // リージョンの無い RTL の窓 (ほとんどの RTL の窓) は今までどおり覆い
        assert!(region_covers_frame(
            frame,
            region_origin(WS_EX_LAYOUTRTL, None),
            WindowRegion::NoRegion
        ));
    }
}
