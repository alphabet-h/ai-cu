//! 実際の装置 (Win32)。`unsafe` は `win32` の下にあり、ここは安全な層。
//!
//! 実入力の最下層の拒否点 (D-022): `RealSink` は、開発シェル (`AI_CU_DEV_FORBID_REAL_INPUT`) では
//! 作れず、送るたびにも確かめ直す。フィクスチャ専用のコンストラクタだけがこの変数の影響を受けず、
//! 代わりにすべてのイベントがフィクスチャの矩形と前面の条件を満たすことを、送る前に確かめる (D-020)。

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::{EnvLookup, ProcessEnv, dev_forbid_active};
use crate::device::{
    BackendError, ClickReceiver, ClipboardSet, CoverTraits, Desktop, ExitWatch, FrameState,
    HeldInputs, HelperOutcome, HiddenWindow, Image, Indicator, InputDesktop, InputEvent, InputLock,
    InputSink, PostedClick, ShowCmd, StackWindow, TopWindow, WindowGeometry, WindowInfo,
    WindowOwner, WindowPlacement, WindowPresence,
};
use crate::end_session::{EndSessionRun, SendOutcome, SessionEnding, SessionPort};
use crate::geometry::{Point, Rect};
use crate::response_watch::{Answer, ResponseWatch, Watcher};
use crate::win32;

/// フィクスチャのウィンドウと、入力を許す矩形 (クライアント領域。帯つきの drag の実機テストとその帯なしの対照だけ上へ広げる。D-036 の追記、D-132)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixtureScope {
    pub hwnd: usize,
    pub rect: Rect,
}

/// 範囲確認のための観測 (テストでは差し替える)。
pub trait ScopeProbe {
    fn cursor(&self) -> Result<Point, BackendError>;
    fn root_at(&self, p: Point) -> usize;
    fn foreground(&self) -> usize;
}

/// `GetCursorPos` と GetClipCursor (D-151) の失敗の写し (1 か所だけに置く。D-066): 5 は入力デスクトップが使えない (14)、
/// ほかは OS の失敗 (8)
impl From<win32::input::CursorError> for BackendError {
    fn from(e: win32::input::CursorError) -> Self {
        match e {
            win32::input::CursorError::AccessDenied(m) => BackendError::DesktopUnavailable(m),
            win32::input::CursorError::Other(m) => BackendError::Os(m),
        }
    }
}

/// `GetClipCursor` の矩形から、カーソルの動く範囲が絞られているかを決める (純関数。D-151)。
/// 絞られていなければ画面全体が返る (Microsoft Learn)。仮想画面と同じときだけ絞りなし (`None`)。
/// 主モニターちょうどの矩形は絞りとみなす (全画面のアプリの典型の形で、絞りなしとみなすと 2 枚目の点が
/// ガードを素通りする。D-151)
pub(crate) fn confined_clip(clip: Rect, virtual_screen: Rect) -> Option<Rect> {
    if clip == virtual_screen {
        None
    } else {
        Some(clip)
    }
}

struct Win32Probe;

impl ScopeProbe for Win32Probe {
    fn cursor(&self) -> Result<Point, BackendError> {
        win32::input::cursor_pos().map_err(BackendError::from)
    }

    fn root_at(&self, p: Point) -> usize {
        win32::window::root_at(p)
    }

    fn foreground(&self) -> usize {
        win32::window::foreground_hwnd()
    }
}

/// フィクスチャの範囲の確認。バッチ全体を送る前に確かめ、1 つでも外れたら何も送らない。
/// 押下 (ボタン、ホイール) はその時点のカーソルの位置で、キーの押下は前面のウィンドウで確かめる。
/// 離す方向のイベントは、押したままを解くために常に通す。
pub fn check_fixture_scope(
    scope: &FixtureScope,
    events: &[InputEvent],
    probe: &dyn ScopeProbe,
) -> Result<(), BackendError> {
    // 離す方向だけのバッチは、カーソルが読めなくても必ず通す (押したままを解けなくなるのを避ける)
    if events.iter().all(InputEvent::is_release) {
        return Ok(());
    }
    let mut pos = probe.cursor()?;
    let in_scope = |p: Point, what: &str| -> Result<(), BackendError> {
        if !scope.rect.contains(p) {
            return Err(BackendError::OutOfScope(format!(
                "{what}: ({}, {}) はフィクスチャの矩形 {} の外",
                p.x, p.y, scope.rect
            )));
        }
        let root = probe.root_at(p);
        if root != scope.hwnd {
            return Err(BackendError::OutOfScope(format!(
                "{what}: ({}, {}) の下はフィクスチャではない (hwnd {root:#x})",
                p.x, p.y
            )));
        }
        Ok(())
    };
    for e in events {
        if e.is_release() {
            continue;
        }
        match *e {
            InputEvent::MoveTo { x, y } => {
                pos = Point::new(x, y);
                in_scope(pos, "移動")?;
            }
            InputEvent::Button { .. } | InputEvent::Wheel { .. } => in_scope(pos, "押下")?,
            InputEvent::Key { .. } | InputEvent::Unicode { .. } => {
                let fg = probe.foreground();
                if fg != scope.hwnd {
                    return Err(BackendError::OutOfScope(format!(
                        "前面がフィクスチャではない (前面 hwnd {fg:#x})。キーは送らない"
                    )));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    General,
    Fixture(FixtureScope),
}

/// `SendInput` を呼ぶ唯一の装置。
pub struct RealSink {
    mode: Mode,
}

impl RealSink {
    /// 通常の実入力の装置。開発シェルでは作れない (D-022)。
    pub fn new(env: &dyn EnvLookup) -> Result<RealSink, BackendError> {
        general_allowed(env)?;
        Ok(RealSink {
            mode: Mode::General,
        })
    }

    /// フィクスチャ専用の装置。開発シェルの拒否の影響を受けない代わりに、送る前に範囲を確かめる。
    pub fn for_fixture(scope: FixtureScope) -> RealSink {
        RealSink {
            mode: Mode::Fixture(scope),
        }
    }
}

/// 通常の実入力を許すか (開発シェルの変数が無いか)。純粋な判定なので単体でテストする。
pub fn general_allowed(env: &dyn EnvLookup) -> Result<(), BackendError> {
    if dev_forbid_active(env) {
        return Err(BackendError::Forbidden(format!(
            "開発シェル ({}) では実入力を送らない。--dry-run、validate、またはフィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        )));
    }
    Ok(())
}

impl InputSink for RealSink {
    fn send(&mut self, events: &[InputEvent]) -> Result<(), BackendError> {
        match &self.mode {
            // 作った後に環境が変わっても止まるよう、送るたびに確かめ直す
            Mode::General => general_allowed(&ProcessEnv)?,
            Mode::Fixture(scope) => check_fixture_scope(scope, events, &Win32Probe)?,
        }
        let screen = win32::screen::virtual_screen().map_err(BackendError::Os)?;
        win32::input::send(events, screen).map_err(BackendError::Os)
    }
}

/// 撮影を許す範囲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    /// 通常の撮影。開発シェルでは拒否する (D-022 を撮影にも広げる。D-038)
    General,
    /// フィクスチャ専用。開発シェルでも、この矩形に丸ごと収まる撮影だけを許す
    Fixture(Rect),
}

/// 撮影してよいか。純粋な判定なので単体でテストする。
pub fn capture_allowed(
    mode: &CaptureMode,
    rect: Rect,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match mode {
        CaptureMode::General => {
            if dev_forbid_active(env) {
                return Err(BackendError::Forbidden(format!(
                    "開発シェル ({}) では実画面を撮影しない。フィクスチャ限定のテストを使う",
                    crate::config::ENV_DEV_FORBID
                )));
            }
            Ok(())
        }
        CaptureMode::Fixture(scope) => {
            if scope.contains_rect(&rect) {
                Ok(())
            } else {
                Err(BackendError::OutOfScope(format!(
                    "撮影の矩形 {rect} がフィクスチャの矩形 {scope} からはみ出す"
                )))
            }
        }
    }
}

/// 窓の一覧と持ち主を出してよいか (`Win32Desktop::listing_allowed` の中身)。`what` は断るときの文に入れる対象の名前
/// (例 `ウィンドウの一覧`)。純粋な判定なので単体でテストする。
fn listing_permitted(
    mode: &CaptureMode,
    what: &str,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match mode {
        CaptureMode::General if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) では{what}を出さない",
            crate::config::ENV_DEV_FORBID
        ))),
        CaptureMode::General => Ok(()),
        CaptureMode::Fixture(_) => Err(BackendError::OutOfScope(format!(
            "フィクスチャ専用の装置では{what}を出さない"
        ))),
    }
}

/// 実際の画面とウィンドウの観測。
pub struct Win32Desktop {
    capture: CaptureMode,
    /// フィクスチャ専用のとき、前面にしてよい唯一のウィンドウ (D-050)
    fixture_hwnd: Option<usize>,
}

impl Win32Desktop {
    /// 通常の観測。撮影は開発シェルでは拒否する。
    pub fn new() -> Self {
        Win32Desktop {
            capture: CaptureMode::General,
            fixture_hwnd: None,
        }
    }

    /// フィクスチャ専用の観測。撮影はフィクスチャの矩形の中だけ、前面にする対象もフィクスチャだけ。
    pub fn for_fixture(scope: FixtureScope) -> Self {
        Win32Desktop {
            capture: CaptureMode::Fixture(scope.rect),
            fixture_hwnd: Some(scope.hwnd),
        }
    }

    /// 窓の一覧と持ち主 (`top_windows`、`window_owners`、`hidden_windows` (D-099)、`window_placement` (D-229)) の共通の門。題名やプロセス名は画面上の情報に近いので、
    /// 撮影と同じく開発シェルでは出さず、フィクスチャ専用の装置では範囲を絞って出さない (D-074)。
    /// 判定は `listing_permitted`。
    fn listing_allowed(&self, what: &str) -> Result<(), BackendError> {
        listing_permitted(&self.capture, what, &ProcessEnv)
    }
}

impl Default for Win32Desktop {
    fn default() -> Self {
        Self::new()
    }
}

impl Desktop for Win32Desktop {
    fn virtual_screen(&self) -> Result<Rect, BackendError> {
        win32::screen::virtual_screen().map_err(BackendError::Os)
    }

    fn cursor_pos(&self) -> Result<Point, BackendError> {
        win32::input::cursor_pos().map_err(BackendError::from)
    }

    fn on_monitor(&self, p: Point) -> Result<bool, BackendError> {
        Ok(win32::screen::point_on_monitor(p))
    }

    fn cursor_clip(&self) -> Result<Option<Rect>, BackendError> {
        let clip = win32::input::clip_cursor_rect().map_err(BackendError::from)?;
        let virtual_screen = win32::screen::virtual_screen().map_err(BackendError::Os)?;
        Ok(confined_clip(clip, virtual_screen))
    }

    fn foreground_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        Ok(win32::window::foreground())
    }

    fn window_at(&self, p: Point) -> Result<Option<WindowInfo>, BackendError> {
        Ok(win32::window::at_point(p))
    }

    fn capture(&self, rect: Rect) -> Result<Image, BackendError> {
        capture_allowed(&self.capture, rect, &ProcessEnv)?;
        win32::capture::capture(rect).map_err(BackendError::Os)
    }

    fn top_windows(&self) -> Result<Vec<TopWindow>, BackendError> {
        // 題名には画面上の情報 (開いている文書の名前など) が含まれうるので、撮影と同じく開発シェルでは出さない。
        // フィクスチャ専用の装置では、撮影と同じく範囲を絞る。一覧は使わないので出さない
        self.listing_allowed("ウィンドウの一覧")?;
        Ok(win32::window::top_level_windows_detailed())
    }

    fn window_owners(&self) -> Result<Vec<WindowOwner>, BackendError> {
        // プロセス名は画面上の情報に近いので、一覧 (top_windows) と同じ門を通す (D-074)
        self.listing_allowed("ウィンドウの持ち主")?;
        Ok(win32::window::window_owners())
    }

    fn hidden_windows(&self) -> Result<Vec<HiddenWindow>, BackendError> {
        // 題名とプロセス名は画面上の情報に近いので、一覧 (top_windows) と同じ門を通す (D-099)
        self.listing_allowed("隠れたウィンドウの一覧")?;
        Ok(win32::window::hidden_top_windows())
    }

    fn stack_windows(&self) -> Result<Vec<StackWindow>, BackendError> {
        match self.capture {
            // フィクスチャ専用の装置では、一覧の門 (OutOfScope) で断ると deny を書いた設定でフィクスチャの撮影まで
            // 止まるので、フィクスチャ自身だけを題名なしで返す (`find_window` と同じ形)。フィクスチャの上に重なる
            // 他の窓は見ない。フィクスチャが見えない (最小化、cloaked など) ときは空 (テストだけで使う装置の限界。D-077)
            CaptureMode::Fixture(_) => Ok(self
                .fixture_hwnd
                .and_then(win32::window::stack_window)
                .into_iter()
                .collect()),
            // プロセス名は画面上の情報に近いので、一覧 (top_windows) と同じ門を通す (開発シェルでは Forbidden)
            CaptureMode::General => {
                self.listing_allowed("重なりの一覧")?;
                win32::window::stack_windows().map_err(BackendError::Os)
            }
        }
    }

    fn stack_window(&self, hwnd: usize) -> Result<Option<StackWindow>, BackendError> {
        match self.capture {
            // フィクスチャ専用の装置では門を通さず、渡された窓をそのまま読む。点の下の窓 (`window_at`) も範囲を
            // 絞らずに読んでいて、これも読むだけ。実機テストが、フィクスチャを覆う窓の矩形を確かめるのに要る (D-250)
            CaptureMode::Fixture(_) => {}
            // 重なりの一覧 (`stack_windows`) と同じ門。一覧を断る所で、1 つずつ読む形で抜けない
            CaptureMode::General => self.listing_allowed("重なりの一覧")?,
        }
        Ok(win32::window::stack_window(hwnd))
    }

    fn is_caption(&self, hwnd: usize, p: Point) -> bool {
        win32::window::is_caption(hwnd, p)
    }

    fn self_elevated(&self) -> bool {
        win32::window::self_elevated()
    }

    fn idle_ms(&self) -> Result<u64, BackendError> {
        win32::input::idle_ms().map_err(BackendError::Os)
    }

    fn input_desktop(&self) -> Result<InputDesktop, BackendError> {
        // 読むだけで、デスクトップの名前は画面の中身を含まない (窓の題名を返す top_windows とは
        // 違う) ので、開発シェルでもフィクスチャ専用でも同じに読む。keys_held も同じ。
        // 生の値は構造体ごと渡す (D-067。値の渡し忘れや取り違えをしない)
        crate::device::classify_input_desktop(win32::desktop::input_desktop())
            .map_err(BackendError::Os)
    }

    fn keys_held(&self) -> Result<HeldInputs, BackendError> {
        Ok(win32::input::keys_held())
    }

    fn find_window(
        &self,
        process: &str,
        title: Option<&str>,
        admit: &dyn Fn(&WindowInfo) -> bool,
        prefer_minimized: bool,
    ) -> Result<Option<TopWindow>, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        // フィクスチャ専用では候補をフィクスチャだけにする (ツールウィンドウなので一覧には出ない)
        let candidates = match self.fixture_hwnd {
            Some(h) => win32::window::describe(h).into_iter().collect(),
            None => win32::window::top_level_windows_detailed(),
        };
        // ポップアップらしい窓 (ツールチップなど) は後に回す (D-143)。読むのは一致した窓だけ
        Ok(crate::device::match_window(
            &candidates,
            process,
            title,
            admit,
            &|w| win32::window::looks_popup(w.info.hwnd),
            prefer_minimized,
        ))
    }

    fn set_foreground(&self, hwnd: usize) -> Result<bool, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        if let Some(h) = self.fixture_hwnd
            && h != hwnd
        {
            return Err(BackendError::OutOfScope(format!(
                "前面にする対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {h:#x}) ではない"
            )));
        }
        Ok(win32::window::set_foreground(hwnd))
    }

    fn set_foreground_by_helper(&self, hwnd: usize) -> Result<HelperOutcome, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        // フィクスチャ専用の装置は使わない (子は範囲を確かめないので、対象の限定を子に持ち込めない)
        if self.fixture_hwnd.is_some() {
            return Err(BackendError::OutOfScope(
                "フィクスチャ専用の装置では前面化の補助プロセスを起動しない".into(),
            ));
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                return Ok(HelperOutcome::Failed(format!(
                    "自分の実行ファイルの場所が分からない: {e}"
                )));
            }
        };
        Ok(crate::focus_helper::spawn_and_wait(
            &exe,
            hwnd,
            crate::focus_helper::TIMEOUT_MS,
        ))
    }

    fn watch_exit(
        &self,
        hwnd: usize,
        pid: u32,
    ) -> Result<Option<Box<dyn ExitWatch>>, BackendError> {
        // `close` と `end_session` が使う。門は post_close と同じで、`end_session` は `end_session_allowed` を
        // 通った後にだけ呼ぶので、「閉じる」と言う断りの文は出ない (D-249、D-252)
        close_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        let Some(handle) = win32::process::ExitHandle::open(pid) else {
            return Ok(None);
        };
        // 開いた後に窓がまだ同じ pid のものなら、開いたのはその窓のプロセス (持っている間は pid が使い回されない)。
        // 先に確かめると、開くまでの間に別のプロセスへ使い回された pid を開きうる
        if win32::window::presence_of(hwnd, pid) == WindowPresence::Destroyed {
            return Ok(None);
        }
        Ok(Some(Box::new(handle)))
    }

    fn post_close(&self, hwnd: usize) -> Result<bool, BackendError> {
        close_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        Ok(win32::window::post_close(hwnd))
    }

    fn process_windows(&self, hwnd: usize) -> Result<Vec<WindowInfo>, BackendError> {
        end_session_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        Ok(win32::window::process_top_windows(hwnd))
    }

    /// 門が見るのは `named` だけ。フィクスチャ専用の装置では、`named` がフィクスチャのときに限り、同じプロセスの
    /// ほかの窓にも届く
    fn begin_end_session(
        &self,
        named: usize,
        pid: u32,
        windows: &[usize],
        cancel: bool,
        timeout_ms: u64,
    ) -> Result<Option<Box<dyn SessionEnding>>, BackendError> {
        end_session_allowed(self.fixture_hwnd, named, &ProcessEnv)?;
        let presence = win32::window::presence_of(named, pid);
        if !may_begin_end_session(pid, std::process::id(), presence) {
            return Ok(None);
        }
        let port = Arc::new(Win32SessionPort { pid });
        let run =
            EndSessionRun::spawn(port, windows.to_vec(), cancel, timeout_ms).map_err(|e| {
                BackendError::Os(format!("終了の知らせを送るスレッドを立てられない: {e}"))
            })?;
        Ok(Some(Box::new(run)))
    }

    fn window_geometry(&self, hwnd: usize) -> Result<Option<WindowGeometry>, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        win32::window::geometry(hwnd).map_err(BackendError::Os)
    }

    fn window_placement(&self, hwnd: usize) -> Result<Option<WindowPlacement>, BackendError> {
        // 一覧の各行に足す読みなので、一覧 (top_windows) と同じ門を通す (D-229)
        self.listing_allowed("ウィンドウの配置")?;
        Ok(win32::window::placement(hwnd))
    }

    fn set_window_size(
        &self,
        hwnd: usize,
        outer_w: u32,
        outer_h: u32,
    ) -> Result<bool, BackendError> {
        resize_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        let (Ok(w), Ok(h)) = (i32::try_from(outer_w), i32::try_from(outer_h)) else {
            return Err(BackendError::Os(format!(
                "窓の大きさ {outer_w}x{outer_h} が SetWindowPos の範囲 (i32) を超える"
            )));
        };
        set_size_result(win32::window::set_size(hwnd, w, h))
    }

    fn show_window(&self, hwnd: usize, cmd: ShowCmd) -> Result<bool, BackendError> {
        // 門を先に通す (resize と同じ形)。開発シェルとフィクスチャ以外の窓では Win32 を呼ばずに断る (D-182)
        show_window_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        win32::window::show_window_async(hwnd, cmd).map_err(|e| {
            BackendError::Os(if e == 0 {
                "窓の表示の状態を変える要求 (ShowWindowAsync) が失敗した (OS は理由を返さなかった)"
                    .to_string()
            } else {
                format!(
                    "窓の表示の状態を変える要求 (ShowWindowAsync) が失敗した (GetLastError {e})"
                )
            })
        })
    }

    fn click_receiver(&self, hwnd: usize, p: Point) -> Result<Option<ClickReceiver>, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        win32::window::click_receiver(hwnd, p).map_err(BackendError::Os)
    }

    fn post_click(
        &self,
        named: usize,
        receiver: &ClickReceiver,
    ) -> Result<PostedClick, BackendError> {
        // 門が見るのは名指しの窓。受け手がその窓自身か子孫かは、window::post_click が置く直前に確かめる (D-260)
        background_click_allowed(self.fixture_hwnd, named, &ProcessEnv)?;
        Ok(win32::window::post_click(named, receiver))
    }

    fn flash_window(
        &self,
        hwnd: usize,
        pid: u32,
        count: u32,
        interval_ms: u32,
    ) -> Result<bool, BackendError> {
        // 門を先に通す (show_window と同じ形)。開発シェルとフィクスチャ以外の窓では Win32 を呼ばずに断る (D-264)
        flash_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        Ok(win32::window::flash(hwnd, pid, count, interval_ms))
    }

    fn set_clipboard_text(&self, text: &str) -> Result<ClipboardSet, BackendError> {
        // 門を先に通す (resize と同じ形)。開発シェルでは Win32 を呼ばずに断る (D-157)
        clipboard_allowed(self.fixture_hwnd.is_some(), &ProcessEnv)?;
        win32::clipboard::set_text(text).map_err(BackendError::Os)
    }

    fn window_presence(&self, hwnd: usize, pid: u32) -> Result<WindowPresence, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        Ok(win32::window::presence_of(hwnd, pid))
    }

    fn window_responding(&self, hwnd: usize) -> Result<Option<bool>, BackendError> {
        // 相手へメッセージを送るので門を通す。範囲は post_close と同じ (D-234、D-245)
        responding_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        Ok(win32::window::responding(hwnd))
    }

    fn watch_responding(
        &self,
        hwnd: usize,
        pid: u32,
        threshold_ms: u64,
    ) -> Result<Box<dyn ResponseWatch>, BackendError> {
        responding_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        let watcher = Watcher::spawn(threshold_ms, move || {
            probe_answer(
                || win32::window::presence_of(hwnd, pid),
                || win32::window::responding(hwnd),
            )
        })
        .map_err(|e| BackendError::Os(format!("窓の応答を見張るスレッドを立てられない: {e}")))?;
        Ok(Box::new(watcher))
    }

    fn window_enabled(&self, hwnd: usize) -> Result<bool, BackendError> {
        focus_allowed(self.fixture_hwnd, &ProcessEnv)?;
        Ok(win32::window::is_enabled(hwnd))
    }

    fn owner_root(&self, hwnd: usize) -> usize {
        win32::window::owner_root(hwnd)
    }

    fn cover_traits(&self, hwnd: usize) -> Option<CoverTraits> {
        win32::window::cover_traits(hwnd)
    }

    fn window_thread(&self, hwnd: usize) -> Option<u32> {
        win32::window::window_thread(hwnd)
    }

    fn ui_elements(
        &self,
        hwnd: usize,
        query: &crate::elements::ElementQuery,
    ) -> Result<crate::elements::Elements, BackendError> {
        uia_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        win32::uia::elements(hwnd, query).map_err(uia_error)
    }

    fn ui_tree(
        &self,
        hwnd: usize,
        max_depth: usize,
        max_nodes: usize,
    ) -> Result<crate::elements::UiTree, BackendError> {
        uia_allowed(self.fixture_hwnd, hwnd, &ProcessEnv)?;
        win32::uia::tree(hwnd, max_depth, max_nodes).map_err(uia_error)
    }

    fn focused_element(
        &self,
        describe: bool,
    ) -> Result<crate::elements::FocusedRead, BackendError> {
        // IsPassword だけなら uia_allowed (hwnd の門) と capture_enabled は通さない (D-090。focused_password_allowed の
        // doc)。種類などは、フィクスチャ専用の装置では前面がフィクスチャのときだけ読む (D-246)
        focused_password_allowed(self.fixture_hwnd, &ProcessEnv)?;
        let describe = describe
            && describes_focus(
                self.fixture_hwnd,
                || Some(win32::window::foreground_hwnd()).filter(|h| *h != 0),
                &ProcessEnv,
            );
        win32::uia::focused_element(describe).map_err(uia_error)
    }

    fn point_is_password(&self, p: Point) -> Result<Option<bool>, BackendError> {
        // 門は要素の読みと同じ uia_allowed を点の下の根の窓に当てる (開発シェルでは断り、フィクスチャ専用の装置では
        // 点の下がフィクスチャのときだけ読む)。capture_enabled は通さない (真偽 1 つだけを読む。D-054 の追記、D-149)
        uia_allowed(self.fixture_hwnd, win32::window::root_at(p), &ProcessEnv)?;
        win32::uia::point_is_password(p).map_err(uia_error)
    }

    fn pause_ms(&self, ms: u64) {
        // 読み取りの道具の短い間合い (D-185)。停止の要因は見ない
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// UIA の層の誤りを装置の層の誤りに写す (D-104)。時間切れは `TimedOut`、他は今までどおり `Os`
fn uia_error(e: win32::uia::UiaError) -> BackendError {
    match e {
        win32::uia::UiaError::Failed(m) => BackendError::Os(m),
        win32::uia::UiaError::TimedOut(m) => BackendError::TimedOut(m),
    }
}

/// UI Automation の最下層の拒否 (D-054)。要素の名前と文字列は画面上の情報なので、撮影と同じく開発シェルでは
/// 読まない。フィクスチャ専用の装置はフィクスチャの hwnd だけに応じる。純粋な判定なので単体でテストする。
pub fn uia_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "要素を読む対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) では要素を読まない (名前と文字列は画面上の情報)。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// `focus` の最下層の拒否 (D-022 を前面化にも広げる。D-050)。フィクスチャ専用の装置は対象が限られているので通す。
/// 純粋な判定なので単体でテストする。
pub fn focus_allowed(fixture_hwnd: Option<usize>, env: &dyn EnvLookup) -> Result<(), BackendError> {
    if fixture_hwnd.is_none() && dev_forbid_active(env) {
        return Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではウィンドウを探したり前面にしたりしない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        )));
    }
    Ok(())
}

/// フォーカスの要素を読む最下層の拒否 (D-090)。開発シェルでは読まない (入力の装置
/// `RealSink::new` の `general_allowed` が先に断るので、開発シェルでキーが送られる経路は無く、断っても守りは外れない)。
/// フィクスチャ専用の装置では hwnd で絞らずに読む: `GetFocusedElement` は hwnd を取らないので `uia_allowed` の
/// hwnd の門を当てられない。この門だけで読めるのは IsPassword の真偽 1 つ (D-054 の例外。D-090)。画面の情報になる
/// 種類・名前・automation_id も読むかは、`describes_focus` が続けて決める (D-246)。
/// 純粋な判定なので単体でテストする。
pub fn focused_password_allowed(
    fixture_hwnd: Option<usize>,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    if fixture_hwnd.is_none() && dev_forbid_active(env) {
        return Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではフォーカスの要素を読まない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        )));
    }
    Ok(())
}

/// 頼まれたフォーカスの要素の種類・名前・automation_id を読むか (D-246)。普通の装置は読む (`foreground` を呼ばない)。
/// フィクスチャ専用の装置は、前面の窓 `foreground` に門 `uia_allowed` を当てて通るとき (前面がフィクスチャ) だけ読み、
/// 前面を読めなければ読まない (名前は画面の情報なので、真偽 1 つだけの例外 (D-090) を広げない)。確かめるのは読む直前で、
/// 確かめてから読むまでに前面が替わる隙間は残る (実行器の経路では、読んだ後のガードの取り直しが 7 で断る)
fn describes_focus(
    fixture_hwnd: Option<usize>,
    foreground: impl FnOnce() -> Option<usize>,
    env: &dyn EnvLookup,
) -> bool {
    fixture_hwnd.is_none()
        || foreground().is_some_and(|fg| uia_allowed(fixture_hwnd, fg, env).is_ok())
}

/// `close` の最下層の拒否 (D-062)。開発シェルでは閉じない。フィクスチャ専用の装置はフィクスチャの hwnd だけに送る。
/// 純粋な判定なので単体でテストする。
pub fn close_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "閉じる対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではウィンドウを閉じない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// 応答の問い合わせ (`WM_NULL`。D-234、D-245) の最下層の拒否。範囲は `close_allowed` と同じで、文だけが違う。
/// 純粋な判定なので単体でテストする。
pub fn responding_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "応答を問い合わせる対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではウィンドウに応答を問い合わせない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// 見張りの問い合わせ 1 回の答え (D-245)。送る前に窓の持ち主を確かめ、ハンドルの使い回しで別の窓へ送らない。
/// 時間切れ以外の失敗は、窓が壊れたと読めたときだけ「消えた」とし、残っていれば「確かめられない」にする
fn probe_answer(
    presence: impl Fn() -> WindowPresence,
    responding: impl FnOnce() -> Option<bool>,
) -> Answer {
    let gone = || presence() == WindowPresence::Destroyed;
    if gone() {
        return Answer::Gone;
    }
    match responding() {
        Some(true) => Answer::Responded,
        Some(false) => Answer::TimedOut,
        None if gone() => Answer::Gone,
        None => Answer::Unknown,
    }
}

/// `end_session` の最下層の拒否 (D-252)。範囲は `close_allowed` と同じで、文だけが違う。純粋な判定なので単体でテストする。
pub fn end_session_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "終了を知らせる対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではアプリに終了を知らせない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// 実の窓へサインアウトの知らせを送る口 (D-252)。`pid` の窓にだけ送る
struct Win32SessionPort {
    pid: u32,
}

impl SessionPort for Win32SessionPort {
    fn ask(&self, hwnd: usize, limit_ms: u64) -> SendOutcome {
        send_if_owned(
            || win32::window::presence_of(hwnd, self.pid),
            || win32::window::query_end_session(hwnd, limit_ms),
        )
    }

    fn tell_ending(&self, hwnd: usize, limit_ms: u64) -> SendOutcome {
        send_if_owned(
            || win32::window::presence_of(hwnd, self.pid),
            || win32::window::tell_session_ending(hwnd, limit_ms),
        )
    }

    fn notify(&self, hwnd: usize, ending: bool) -> SendOutcome {
        send_if_owned(
            || win32::window::presence_of(hwnd, self.pid),
            || win32::window::notify_end_session(hwnd, ending),
        )
    }
}

/// サインアウトの知らせを送り始めてよいか (D-252)。`named` は、門を通った名指しの窓を `pid` の窓として読んだもの。
/// 送り先を決めるのは `pid` なので、その窓の持ち主でなければ始めない。自分のプロセスにも始めない: 自分の窓には
/// 待たない送り方でも窓の手続きが直に呼ばれ、錠を持ったまま戻らないことがある
fn may_begin_end_session(pid: u32, own_pid: u32, named: WindowPresence) -> bool {
    pid != own_pid && named != WindowPresence::Destroyed
}

/// 送る直前に窓の持ち主を確かめ、壊れたか、ハンドルが別のプロセスの窓に使い回されていれば、送らずに `NotSent` と
/// する (D-252)
fn send_if_owned(
    presence: impl FnOnce() -> WindowPresence,
    send: impl FnOnce() -> SendOutcome,
) -> SendOutcome {
    match presence() {
        WindowPresence::Destroyed => SendOutcome::NotSent,
        WindowPresence::Visible | WindowPresence::Hidden => send(),
    }
}

/// `resize` の最下層の拒否 (D-150。`close_allowed` と同じ形)。開発シェルでは大きさを変えない。フィクスチャ専用の装置は
/// フィクスチャの hwnd だけに送る。純粋な判定なので単体でテストする。
pub fn resize_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "大きさを変える対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではウィンドウの大きさを変えない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// `minimize` と `restore` の最下層の拒否 (D-182。`resize_allowed` と同じ形)。開発シェルでは窓の表示の状態を変えない。
/// フィクスチャ専用の装置はフィクスチャの hwnd だけに送る。純粋な判定なので単体でテストする。
pub fn show_window_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "表示の状態を変える対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではウィンドウを最小化も復元もしない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// `background_click` の最下層の拒否 (D-260。`show_window_allowed` と同じ形)。開発シェルでは裏の窓を押さない。
/// フィクスチャ専用の装置は、名指しの窓がフィクスチャのときだけ置く。純粋な判定なので単体でテストする。
pub fn background_click_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "裏で押す対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) では裏の窓を押さない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// `flash` の最下層の拒否 (D-264。`show_window_allowed` と同じ形)。開発シェルでは窓を点滅させない。
/// フィクスチャ専用の装置はフィクスチャの hwnd だけに送る。純粋な判定なので単体でテストする。
pub fn flash_allowed(
    fixture_hwnd: Option<usize>,
    hwnd: usize,
    env: &dyn EnvLookup,
) -> Result<(), BackendError> {
    match fixture_hwnd {
        Some(f) if f == hwnd => Ok(()),
        Some(f) => Err(BackendError::OutOfScope(format!(
            "点滅させる対象 (hwnd {hwnd:#x}) がフィクスチャ (hwnd {f:#x}) ではない"
        ))),
        None if dev_forbid_active(env) => Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではウィンドウを点滅させない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        ))),
        None => Ok(()),
    }
}

/// `clipboard` の最下層の拒否 (D-157)。開発シェルではクリップボードを書き換えない。フィクスチャ専用の装置では通す
/// (窓を持たない操作なので「フィクスチャの hwnd だけ」の絞りが当たらない)。純粋な判定なので単体でテストする。
pub fn clipboard_allowed(fixture_only: bool, env: &dyn EnvLookup) -> Result<(), BackendError> {
    if fixture_only {
        return Ok(());
    }
    if dev_forbid_active(env) {
        return Err(BackendError::Forbidden(format!(
            "開発シェル ({}) ではクリップボードを書き換えない。フィクスチャ限定のテストを使う",
            crate::config::ENV_DEV_FORBID
        )));
    }
    Ok(())
}

/// `SetWindowPos` の失敗の `GetLastError` の値のうち、窓が無い (無効なハンドル) を表すもの (`ERROR_INVALID_WINDOW_HANDLE`)
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// `win32::window::set_size` の結果を `set_window_size` の形に写す (D-150)。置けたら `Ok(true)`、窓が無い (1400) なら
/// `Ok(false)` (実行器が 12)、それ以外の失敗は `BackendError::Os` (8。文に GetLastError の値を載せる)。純関数なので
/// Win32 を呼ばずに単体でテストする。
fn set_size_result(r: Result<(), u32>) -> Result<bool, BackendError> {
    match r {
        Ok(()) => Ok(true),
        Err(ERROR_INVALID_WINDOW_HANDLE) => Ok(false),
        Err(e) => Err(BackendError::Os(format!(
            "窓の大きさを変える要求 (SetWindowPos) が失敗した (GetLastError {e})"
        ))),
    }
}

/// 実の枠と予告の音 (D-093)。最初の `show` で枠のスレッド (`OverlayThread`) を立て、以後は持ち続ける
/// (MCP の常駐で、実行の後に枠を残す時間を効かせるため)。枠の見え方は、待つか読むだけの実行を人のマウスで止めるかの
/// 判定にも使う (D-233。枠を出せなければ止めない)。枠は知らせる手段で守りの層ではないので、
/// 立てられない (起動時の WDA の失敗を含む) ときや作り直しに失敗したときは、標準エラーに警告を 1 行書いて続ける
/// (同じ文の警告は 1 回だけ)。立てられなかったら、最後の失敗から 60 秒たつまで立て直さない (起動の時間切れは
/// 最大 5 秒待つので、毎回試すと呼び出しのたびに待ちが乗る)。時間切れの失敗では、切り離したスレッドが終わるまで
/// 立て直さない (試すたびに固まったスレッドを増やさない。D-103)。警告の書き先は既定で標準エラーで、
/// MCP では `set_warn_sink` で `--log` のファイルにも載る書き先 (`mcp::log`) に替える (D-061)。
/// 開発シェルの判定は持たない (実入力は `RealSink::new` が先に断る。判定を 2 か所にしない)
pub struct RealIndicator {
    /// 枠のスレッドと、起動の失敗の記録 (D-103)
    keeper: FrameKeeper<win32::overlay::OverlayThread>,
    /// 書いた警告の文 (同じ失敗を繰り返し書かない)
    warned: Vec<String>,
    /// 警告の 1 行 (「ai-cu: 」の後ろ) を書く先
    warn_sink: fn(&str),
}

impl Default for RealIndicator {
    fn default() -> Self {
        Self {
            keeper: FrameKeeper::new(),
            warned: Vec::new(),
            warn_sink: warn_to_stderr,
        }
    }
}

/// 既定の警告の書き先: 標準エラーに「ai-cu: 」を付けて 1 行
fn warn_to_stderr(body: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "ai-cu: {body}");
}

impl RealIndicator {
    pub fn new() -> Self {
        Self::default()
    }

    /// 警告の書き先を替える (MCP では `mcp::log`。標準エラーと `--log` のファイルの両方に載る)
    pub fn set_warn_sink(&mut self, sink: fn(&str)) {
        self.warn_sink = sink;
    }

    fn warn(&mut self, msg: String) {
        if let Some(body) = warn_once(&mut self.warned, msg) {
            (self.warn_sink)(&body);
        }
    }
}

/// 初めての文なら覚えて、書く 1 行 (「ai-cu: 」の後ろ) を返す。書いたことのある文なら None
fn warn_once(warned: &mut Vec<String>, msg: String) -> Option<String> {
    if warned.contains(&msg) {
        return None;
    }
    let body = format!("警告: 画面の縁の枠を出せない ({msg})。枠なしで続ける");
    warned.push(msg);
    Some(body)
}

/// 枠のスレッドの起動に失敗した後、立て直すまでの間隔 (D-103)。最後の失敗からこれだけたてば、次の `show` で試す
pub const INDICATOR_START_RETRY: Duration = Duration::from_secs(60);

/// 枠のスレッドがひとりでに終わったときの失敗の文 (D-103)
const FRAME_THREAD_ENDED: &str = "枠のスレッドが終わった";

/// 時間切れで切り離したスレッドがまだ動いているかを読む閉包
type StillRunning = Box<dyn Fn() -> bool>;

/// 起動の失敗を `FrameKeeper` が受け取る形 (`StartError` に依らず、テストで閉包を差し込めるように)
struct StartFailed {
    message: String,
    /// 時間切れで切り離したスレッドがまだ動いているか。他の失敗では None
    still_running: Option<StillRunning>,
}

/// 最後の起動の失敗の記録
struct StartFailure {
    at: Instant,
    message: String,
    still_running: Option<StillRunning>,
}

/// 枠のスレッドの型に依らない保持役 (D-103)。スレッドを持つか、最後の起動の失敗を覚え、
/// 再試行の判断 (`ensure`) と状態 (`state`) を同じ `retry_in` から決める
struct FrameKeeper<T> {
    thread: Option<T>,
    start_failure: Option<StartFailure>,
}

impl<T> FrameKeeper<T> {
    fn new() -> Self {
        Self {
            thread: None,
            start_failure: None,
        }
    }

    /// 再試行までの残り。記録が無いか、切り離したスレッドがまだ動いていれば None (0 なら次で試す)
    fn retry_in(&self, now: Instant) -> Option<Duration> {
        let failure = self.start_failure.as_ref()?;
        if failure.still_running.as_ref().is_some_and(|alive| alive()) {
            return None;
        }
        Some(INDICATOR_START_RETRY.saturating_sub(now.saturating_duration_since(failure.at)))
    }

    /// スレッドが無ければ (再試行の時刻なら) 立てる。スレッドがひとりでに終わっていれば捨てて失敗として記録する
    /// (その呼び出しでは立て直さない)。失敗の文を Err で返す (呼び手が警告する)
    fn ensure(
        &mut self,
        now: Instant,
        finished: impl Fn(&T) -> bool,
        start: impl FnOnce() -> Result<T, StartFailed>,
    ) -> Result<(), String> {
        if let Some(t) = &self.thread {
            if !finished(t) {
                return Ok(());
            }
            self.thread = None;
            self.start_failure = Some(StartFailure {
                at: now,
                message: FRAME_THREAD_ENDED.to_string(),
                still_running: None,
            });
            return Err(FRAME_THREAD_ENDED.to_string());
        }
        if self.start_failure.is_some() && self.retry_in(now) != Some(Duration::ZERO) {
            return Ok(());
        }
        match start() {
            Ok(t) => {
                self.thread = Some(t);
                self.start_failure = None;
                Ok(())
            }
            Err(e) => {
                self.start_failure = Some(StartFailure {
                    at: now,
                    message: e.message.clone(),
                    still_running: e.still_running,
                });
                Err(e.message)
            }
        }
    }

    /// 今の枠の状態。終わったスレッドは `StartFailed` と読むだけで、捨てて記録するのは次の `ensure`。
    /// その `ensure` が今の時刻で記録するのに合わせ、retry_in_ms は `INDICATOR_START_RETRY` にする
    /// (None は時間切れで切り離したスレッドを待つ間だけ。D-103)
    fn state(
        &self,
        now: Instant,
        finished: impl Fn(&T) -> bool,
        build_error: impl FnOnce(&T) -> Option<String>,
    ) -> FrameState {
        if let Some(t) = &self.thread {
            if finished(t) {
                return FrameState::StartFailed {
                    error: FRAME_THREAD_ENDED.to_string(),
                    retry_in_ms: Some(millis(INDICATOR_START_RETRY)),
                };
            }
            return match build_error(t) {
                Some(error) => FrameState::RebuildFailed { error },
                None => FrameState::Running,
            };
        }
        match &self.start_failure {
            Some(f) => FrameState::StartFailed {
                error: f.message.clone(),
                retry_in_ms: self.retry_in(now).map(millis),
            },
            None => FrameState::NotStarted,
        }
    }
}

/// `FrameState` の retry_in_ms に入れるミリ秒 (収まらなければ u64::MAX)
fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// 起動の誤りを `FrameKeeper` の形にする。切り離したスレッドは `is_finished` の否定で「まだ動いている」と読む
fn start_failure_of(e: win32::overlay::StartError) -> StartFailed {
    StartFailed {
        message: e.message,
        still_running: e
            .detached
            .map(|h| Box::new(move || !h.is_finished()) as StillRunning),
    }
}

impl Indicator for RealIndicator {
    fn shown_for_ms(&self) -> Option<u64> {
        win32::overlay::overlay_shown_for_ms()
    }

    fn show(&mut self, deadline_ms: u64) {
        let ensured = self.keeper.ensure(
            Instant::now(),
            win32::overlay::OverlayThread::is_finished,
            || win32::overlay::OverlayThread::start().map_err(start_failure_of),
        );
        if let Err(e) = ensured {
            self.warn(e);
        }
        let Some(t) = &self.keeper.thread else {
            return;
        };
        // モニターの構成の変化で作り直したときの失敗 (枠のスレッドが積んだもの) を読んで警告する
        let mut errors = Vec::new();
        while let Some(e) = t.take_error() {
            errors.push(e);
        }
        t.show(deadline_ms);
        for e in errors {
            self.warn(e);
        }
    }

    fn release(&mut self, linger_ms: u64) {
        if let Some(t) = &self.keeper.thread {
            t.release(linger_ms);
        }
    }

    fn extend(&mut self, linger_ms: u64) {
        // 枠のスレッドが無ければ何もしない (ensure を呼ばない。延長で枠のスレッドを立てない。D-107)
        if let Some(t) = &self.keeper.thread {
            t.extend(linger_ms);
        }
    }

    fn frame_state(&self) -> Option<FrameState> {
        Some(self.keeper.state(
            Instant::now(),
            win32::overlay::OverlayThread::is_finished,
            win32::overlay::OverlayThread::build_error,
        ))
    }

    fn beep(&mut self) {
        win32::overlay::beep();
    }
}

/// 実の入力の錠 (D-113)。名前付きミューテックス (`win32::input_mutex`) を最初の `try_acquire` で作るか開き、
/// 以後は工場が持ち続ける (`Drop` で閉じる)。持っている数を数え、`release` は持っているときだけ 1 回解く
/// (同じスレッドの取り直しは再帰で数が増える)。持ったスレッドで解く (実行器は 1 本のスレッドで取ってから解くまで走る)
pub struct RealInputLock {
    name: String,
    mutex: Option<win32::input_mutex::InputMutex>,
    held: u32,
    /// 解けない警告の 1 行 (「ai-cu: 」の後ろ) を書く先。既定は標準エラーで、MCP では `mcp::log` (D-061)
    warn_sink: fn(&str),
}

impl Default for RealInputLock {
    fn default() -> Self {
        Self::with_name(win32::input_mutex::INPUT_LOCK_NAME)
    }
}

impl RealInputLock {
    /// 錠の名前を指定する (テスト用)。単体テストと錠の待ちを見る実機テストは pid を入れた名前を使い、利用者の
    /// ai-cu の錠を握らない。実機テストのプロセスだけが、走っている間、既定の名前の錠も持つ (D-244)
    pub fn with_name(name: &str) -> Self {
        Self {
            name: name.to_string(),
            mutex: None,
            held: 0,
            warn_sink: warn_to_stderr,
        }
    }

    /// 警告の書き先を替える (MCP では `mcp::log`。標準エラーと `--log` のファイルの両方に載る。D-061)
    pub fn set_warn_sink(&mut self, sink: fn(&str)) {
        self.warn_sink = sink;
    }

    /// 錠の名前 (開かずに読む)
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// 錠を作れない・開けないときの `BackendError` (8 に写る)。`ERROR_ACCESS_DENIED` は、権限の違う ai-cu が
/// 先に作った錠であることが分かる文にする (やり直しても直らない。D-113)
fn input_lock_open_error(name: &str, e: &std::io::Error) -> BackendError {
    if win32::input_mutex::is_access_denied(e) {
        BackendError::Os(format!(
            "権限の違うプロセス (管理者権限の ai-cu など) が先に作った入力の錠を開けない (D-113)。やり直しても直らないので人間に伝える: {name}: {e}"
        ))
    } else if win32::input_mutex::is_invalid_handle(e) {
        BackendError::Os(format!(
            "入力の錠と同じ名前の、ミューテックスでない物が先にある (D-113)。やり直しても直らないので人間に伝える: {name}: {e}"
        ))
    } else {
        BackendError::Os(format!("入力の錠 {name} を作れない (D-113): {e}"))
    }
}

impl InputLock for RealInputLock {
    fn try_acquire(&mut self) -> Result<bool, BackendError> {
        let m = match &mut self.mutex {
            Some(m) => &*m,
            slot @ None => &*slot.insert(
                win32::input_mutex::InputMutex::open(&self.name)
                    .map_err(|e| input_lock_open_error(&self.name, &e))?,
            ),
        };
        let got = m.try_lock().map_err(|e| {
            BackendError::Os(format!("入力の錠 {} を試せない (D-113): {e}", self.name))
        })?;
        if got {
            self.held += 1;
        }
        Ok(got)
    }

    fn release(&mut self) {
        if self.held == 0 {
            return;
        }
        if let Some(m) = &self.mutex
            && let Err(e) = m.unlock()
        {
            (self.warn_sink)(&format!(
                "警告: 入力の錠 {} を解けない ({e})。続ける",
                self.name
            ));
        }
        self.held -= 1;
    }
}

/// 前面の見張りを立ててよいか (D-166)。履歴は窓のプロセス名を時間をかけて集めた一覧なので、窓の一覧の門
/// (`Win32Desktop::listing_allowed`、D-074) と同じく開発シェルでは集めない。純粋な判定なので単体でテストする
pub fn foreground_watch_allowed(env: &dyn EnvLookup) -> Result<(), String> {
    if dev_forbid_active(env) {
        return Err(format!(
            "開発シェル ({}) では前面の履歴を取らない",
            crate::config::ENV_DEV_FORBID
        ));
    }
    Ok(())
}

/// 常駐の MCP の前面の見張りを立てる (D-166)。記録は必ず返し、見張りを立てられなければ記録の状態を `Failed` にして
/// 理由を Err で返す (`status` は `foreground_history` を null にする)。開発シェルでは見張りを立てない。
/// 起動の待ちはふつう数 ms、最大 1 秒
pub fn start_foreground_watch() -> (
    std::sync::Arc<crate::foreground_log::ForegroundLog>,
    Result<win32::foreground_hook::ForegroundWatch, String>,
) {
    use crate::foreground_log::{ForegroundLog, WatchState};
    let log = std::sync::Arc::new(ForegroundLog::new());
    if let Err(e) = foreground_watch_allowed(&ProcessEnv) {
        log.set_state(WatchState::Failed(e.clone()));
        return (log, Err(e));
    }
    let watch = win32::foreground_hook::spawn(std::sync::Arc::clone(&log));
    (log, watch)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::config::{ENV_DEV_FORBID, MapEnv};
    use crate::device::Desktop;
    use crate::script::Button;

    /// UIA の Failed は Os、TimedOut は TimedOut に写り、文はそのまま (D-104)
    #[test]
    fn uia_error_maps_failed_to_os_and_timed_out_to_timed_out() {
        use crate::win32::uia::UiaError;
        assert_eq!(
            uia_error(UiaError::Failed("FindAll".into())),
            BackendError::Os("FindAll".into())
        );
        assert_eq!(
            uia_error(UiaError::TimedOut("30 秒で時間切れ".into())),
            BackendError::TimedOut("30 秒で時間切れ".into())
        );
    }

    /// SetWindowPos の失敗の写し: 置けたら true、無効なハンドル (1400) は false (12)、それ以外は Os (8) で文に値 (D-150)
    #[test]
    fn set_size_result_maps_invalid_handle_to_false_and_other_errors_to_os() {
        assert_eq!(set_size_result(Ok(())), Ok(true));
        assert_eq!(set_size_result(Err(1400)), Ok(false));
        match set_size_result(Err(5)) {
            Err(BackendError::Os(m)) => assert!(m.contains("GetLastError 5"), "{m}"),
            other => panic!("Os でない: {other:?}"),
        }
    }

    /// 枠を出せない警告は、同じ文なら 1 回だけ書く。違う文はそれぞれ 1 回 (D-093)
    #[test]
    fn real_indicator_warns_each_failure_once() {
        let mut warned = Vec::new();
        let first = warn_once(&mut warned, "WDA を付けられない".into()).unwrap();
        assert!(first.starts_with("警告: "), "{first}");
        assert!(first.contains("WDA を付けられない"), "{first}");
        assert!(first.contains("枠なしで続ける"), "{first}");
        assert_eq!(warn_once(&mut warned, "WDA を付けられない".into()), None);
        assert!(warn_once(&mut warned, "作り直しに失敗".into()).is_some());
        assert_eq!(warn_once(&mut warned, "作り直しに失敗".into()), None);
        assert_eq!(warned.len(), 2);
    }

    thread_local! {
        static SUNK: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn record_warning(body: &str) {
        SUNK.with(|s| s.borrow_mut().push(body.to_string()));
    }

    /// 警告は差し替えた書き先 (MCP では `mcp::log`) に、同じ文なら 1 回だけ渡る (D-093、D-061)
    #[test]
    fn real_indicator_warns_through_the_injected_sink() {
        SUNK.with(|s| s.borrow_mut().clear());
        let mut ind = RealIndicator::new();
        ind.set_warn_sink(record_warning);
        ind.warn("WDA を付けられない".into());
        ind.warn("WDA を付けられない".into());
        let got = SUNK.with(|s| s.borrow().clone());
        assert_eq!(
            got,
            vec!["警告: 画面の縁の枠を出せない (WDA を付けられない)。枠なしで続ける".to_string()]
        );
    }

    /// 別のスレッドから同じ名前の錠を試す (取れたら、そのスレッドで解いてから真を返す)
    fn other_thread_can_take(name: &str) -> bool {
        let name = name.to_string();
        std::thread::spawn(move || {
            let m = win32::input_mutex::InputMutex::open(&name).expect("開ける");
            let got = m.try_lock().expect("試める");
            if got {
                m.unlock().expect("持ったスレッドで解ける");
            }
            got
        })
        .join()
        .expect("相手のスレッド")
    }

    /// 錠を作れない・開けない誤りの文は、権限の違うプロセス (5)、同じ名前の別の種類の物 (6)、それ以外で分ける。
    /// 前の 2 つはやり直しても直らないと言う (D-113、win32-reviewer の指摘)
    #[test]
    fn input_lock_open_error_names_access_denied_and_wrong_kind() {
        let msg = |code: i32| match input_lock_open_error(
            "n",
            &std::io::Error::from_raw_os_error(code),
        ) {
            BackendError::Os(m) => m,
            other => panic!("{other:?}"),
        };
        let denied = msg(5);
        assert!(denied.contains("権限の違うプロセス"), "{denied}");
        assert!(denied.contains("やり直しても直らない"), "{denied}");
        let wrong = msg(6);
        assert!(wrong.contains("ミューテックスでない物"), "{wrong}");
        assert!(wrong.contains("やり直しても直らない"), "{wrong}");
        let other = msg(8);
        assert!(other.contains("を作れない"), "{other}");
        assert!(!other.contains("やり直しても直らない"), "{other}");
    }

    /// 実の錠は、取ると別のスレッドから取れず、`release` の後は本当に空く (ReleaseMutex を呼ぶ)。
    /// 持っていないときの `release` は何もしない (解きに行かず、警告も書かない。D-113)
    #[test]
    fn real_input_lock_release_frees_the_mutex() {
        SUNK.with(|s| s.borrow_mut().clear());
        let name = format!("Local\\ai-cu-input-test-{}-real", std::process::id());
        let mut lock = RealInputLock::with_name(&name);
        lock.set_warn_sink(record_warning);
        assert_eq!(lock.try_acquire(), Ok(true));
        assert_eq!(lock.held, 1);
        assert!(
            !other_thread_can_take(&name),
            "持っている錠が別のスレッドから取れた"
        );
        lock.release();
        assert_eq!(lock.held, 0);
        assert!(other_thread_can_take(&name), "release の後も錠が空かない");
        lock.release();
        assert_eq!(lock.held, 0);
        assert!(
            SUNK.with(|s| s.borrow().is_empty()),
            "持っていない release が警告した"
        );
        assert_eq!(lock.try_acquire(), Ok(true), "解いた錠を取り直せない");
        lock.release();
        assert!(
            other_thread_can_take(&name),
            "取り直した錠が release で空かない"
        );
    }

    /// 別々に開いたハンドルでも、同じスレッドなら同じ名前の錠を再帰で取れる (持ち主はスレッドで決まる)。
    /// 片方を解いても、もう片方の持ち分が残る。TUI の錠と TUI の中の実行器の錠はこれに依る (D-147、D-113)
    #[test]
    fn real_input_lock_separate_handles_recurse_on_same_thread() {
        let name = format!("Local\\ai-cu-input-test-{}-recurse", std::process::id());
        let mut a = RealInputLock::with_name(&name);
        let mut b = RealInputLock::with_name(&name);
        assert_eq!(a.try_acquire(), Ok(true), "1 つ目のハンドルで取れない");
        assert_eq!(
            b.try_acquire(),
            Ok(true),
            "同じスレッドの別のハンドルで取り直せない"
        );
        b.release();
        assert!(
            !other_thread_can_take(&name),
            "片方を解いただけで錠が空いた (もう片方の持ち分が消えた)"
        );
        a.release();
        assert!(other_thread_can_take(&name), "両方を解いた後も錠が空かない");
    }

    /// 錠を解けないときは、差し替えた書き先 (MCP では `mcp::log`) に警告を 1 行書いて続ける (D-113、D-061)
    #[test]
    fn real_input_lock_unlock_failure_warns_through_the_injected_sink() {
        SUNK.with(|s| s.borrow_mut().clear());
        let name = format!("Local\\ai-cu-input-test-{}-warn", std::process::id());
        let mut lock = RealInputLock::with_name(&name);
        lock.set_warn_sink(record_warning);
        assert_eq!(lock.try_acquire(), Ok(true));
        lock.release();
        // 持っていない錠を持っていると数えさせ、ReleaseMutex を失敗させる
        lock.held = 1;
        lock.release();
        assert_eq!(lock.held, 0);
        let got = SUNK.with(|s| s.borrow().clone());
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with(&format!("警告: 入力の錠 {name} を解けない (")),
            "{got:?}"
        );
        assert!(got[0].ends_with("。続ける"), "{got:?}");
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn never_finished(_: &u32) -> bool {
        false
    }

    fn no_build_error(_: &u32) -> Option<String> {
        None
    }

    fn fail(message: &str) -> Result<u32, StartFailed> {
        Err(StartFailed {
            message: message.to_string(),
            still_running: None,
        })
    }

    fn must_not_start() -> Result<u32, StartFailed> {
        panic!("start を呼んではいけない");
    }

    fn state_of(k: &FrameKeeper<u32>, now: Instant) -> FrameState {
        k.state(now, never_finished, no_build_error)
    }

    /// 起動の失敗の後は 60 秒たつまで立て直さず、ちょうど 60 秒で試す。成功の後は立て直さない (D-103)
    #[test]
    fn frame_keeper_retries_start_only_after_interval() {
        let t0 = Instant::now();
        let mut k = FrameKeeper::<u32>::new();
        assert_eq!(
            k.ensure(t0, never_finished, || fail("WDA")),
            Err("WDA".to_string())
        );
        assert_eq!(
            state_of(&k, t0),
            FrameState::StartFailed {
                error: "WDA".into(),
                retry_in_ms: Some(60_000)
            }
        );
        assert_eq!(
            k.ensure(t0 + secs(59), never_finished, must_not_start),
            Ok(())
        );
        assert_eq!(
            state_of(&k, t0 + secs(59)),
            FrameState::StartFailed {
                error: "WDA".into(),
                retry_in_ms: Some(1000)
            }
        );
        let started = Cell::new(false);
        let start = || {
            started.set(true);
            Ok(7)
        };
        assert_eq!(k.ensure(t0 + secs(60), never_finished, start), Ok(()));
        assert!(started.get(), "ちょうど 60 秒で試す");
        assert_eq!(state_of(&k, t0 + secs(60)), FrameState::Running);
        assert!(k.start_failure.is_none(), "成功で失敗の記録が消える");
        assert_eq!(
            k.ensure(t0 + secs(61), never_finished, must_not_start),
            Ok(())
        );
        assert_eq!(state_of(&k, t0 + secs(61)), FrameState::Running);
        assert_eq!(k.thread, Some(7));
    }

    /// 再試行の失敗は時刻と文を新しくする (D-103)
    #[test]
    fn frame_keeper_records_latest_failure_time() {
        let t0 = Instant::now();
        let mut k = FrameKeeper::<u32>::new();
        let _ = k.ensure(t0, never_finished, || fail("WDA"));
        let t1 = t0 + secs(60);
        assert_eq!(
            k.ensure(t1, never_finished, || fail("WDA")),
            Err("WDA".to_string())
        );
        assert_eq!(
            state_of(&k, t1),
            FrameState::StartFailed {
                error: "WDA".into(),
                retry_in_ms: Some(60_000)
            }
        );
        assert_eq!(
            k.ensure(t1 + secs(59), never_finished, must_not_start),
            Ok(())
        );
        let t2 = t1 + secs(60);
        let _ = k.ensure(t2, never_finished, || fail("モニターが無い"));
        assert_eq!(
            state_of(&k, t2 + secs(1)),
            FrameState::StartFailed {
                error: "モニターが無い".into(),
                retry_in_ms: Some(59_000)
            }
        );
    }

    /// 時間切れで切り離したスレッドが動いている間は何時間たっても試さず、終われば 60 秒の規則に戻る (D-103)
    #[test]
    fn frame_keeper_waits_for_timed_out_thread() {
        let t0 = Instant::now();
        let alive = std::rc::Rc::new(Cell::new(true));
        let probe = std::rc::Rc::clone(&alive);
        let mut k = FrameKeeper::<u32>::new();
        let _ = k.ensure(t0, never_finished, || {
            Err(StartFailed {
                message: "枠の窓が作られない".into(),
                still_running: Some(Box::new(move || probe.get())),
            })
        });
        let later = t0 + secs(3600);
        assert_eq!(
            state_of(&k, later),
            FrameState::StartFailed {
                error: "枠の窓が作られない".into(),
                retry_in_ms: None
            }
        );
        assert_eq!(k.ensure(later, never_finished, must_not_start), Ok(()));
        alive.set(false);
        assert_eq!(
            state_of(&k, later),
            FrameState::StartFailed {
                error: "枠の窓が作られない".into(),
                retry_in_ms: Some(0)
            }
        );
        let started = Cell::new(false);
        let start = || {
            started.set(true);
            Ok(1)
        };
        assert_eq!(k.ensure(later, never_finished, start), Ok(()));
        assert!(started.get(), "切り離したスレッドが終われば試す");
    }

    /// 切り離したスレッドの `JoinHandle` を「まだ動いているか」に変える (D-103)。窓は作らない普通のスレッド
    #[test]
    fn start_failure_of_reads_detached_thread_liveness() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = rx.recv();
        });
        let failed = start_failure_of(win32::overlay::StartError {
            message: "枠の窓が作られない".into(),
            detached: Some(handle),
        });
        assert_eq!(failed.message, "枠の窓が作られない");
        let still_running = failed.still_running.expect("切り離したスレッドがある");
        assert!(still_running(), "放す前は動いている");
        tx.send(()).unwrap();
        let deadline = Instant::now() + secs(5);
        while still_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!still_running(), "放せば終わる");
        let plain = start_failure_of(win32::overlay::StartError {
            message: "WDA".into(),
            detached: None,
        });
        assert!(plain.still_running.is_none());
    }

    /// 何もしていなければ NotStarted。スレッドがあれば作り直しの失敗で RebuildFailed、無ければ Running (D-103)
    #[test]
    fn frame_keeper_state_reports_rebuild_failure_and_not_started() {
        let t0 = Instant::now();
        let mut k = FrameKeeper::<u32>::new();
        assert_eq!(state_of(&k, t0), FrameState::NotStarted);
        assert_eq!(k.ensure(t0, never_finished, || Ok(3)), Ok(()));
        assert_eq!(
            k.state(t0, never_finished, |_| Some("作り直しに失敗".into())),
            FrameState::RebuildFailed {
                error: "作り直しに失敗".into()
            }
        );
        assert_eq!(state_of(&k, t0), FrameState::Running);
    }

    /// 枠のスレッドがひとりでに終わったら Running と言わず、捨てて失敗として記録し、60 秒後に立て直す (D-103)
    #[test]
    fn frame_keeper_treats_finished_thread_as_start_failure() {
        let t0 = Instant::now();
        let ended = Cell::new(false);
        let finished = |_: &u32| ended.get();
        let mut k = FrameKeeper::<u32>::new();
        assert_eq!(k.ensure(t0, finished, || Ok(5)), Ok(()));
        assert_eq!(k.state(t0, finished, no_build_error), FrameState::Running);
        ended.set(true);
        let t = t0 + secs(10);
        assert_eq!(
            k.state(t, finished, no_build_error),
            FrameState::StartFailed {
                error: FRAME_THREAD_ENDED.into(),
                retry_in_ms: Some(60_000)
            },
            "終わっただけのスレッドを、時間切れの待ち (None) と読ませない"
        );
        assert_eq!(
            k.ensure(t, finished, must_not_start),
            Err(FRAME_THREAD_ENDED.to_string())
        );
        assert_eq!(k.thread, None, "終わったスレッドは捨てる");
        assert_eq!(
            k.state(t, finished, no_build_error),
            FrameState::StartFailed {
                error: FRAME_THREAD_ENDED.into(),
                retry_in_ms: Some(60_000)
            }
        );
        assert_eq!(k.ensure(t + secs(59), finished, must_not_start), Ok(()));
        ended.set(false);
        let started = Cell::new(false);
        let start = || {
            started.set(true);
            Ok(6)
        };
        assert_eq!(k.ensure(t + secs(60), finished, start), Ok(()));
        assert!(started.get(), "60 秒後に立て直す");
        assert_eq!(
            k.state(t + secs(60), finished, no_build_error),
            FrameState::Running
        );
    }

    /// UI Automation の最下層 (D-054): 開発シェルでは拒否、フィクスチャ専用の装置ならフィクスチャの hwnd だけ
    #[test]
    fn uia_allowed_refuses_in_dev_shell_and_limits_fixture_to_its_window() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            uia_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(_))
        ));
        assert!(uia_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(
            uia_allowed(Some(0x10), 0x10, &dev).is_ok(),
            "フィクスチャ自身"
        );
        assert!(matches!(
            uia_allowed(Some(0x10), 0x11, &dev),
            Err(BackendError::OutOfScope(_))
        ));
    }

    struct Probe {
        cursor: Cell<Point>,
        fixture: usize,
        fixture_rect: Rect,
        foreground: usize,
    }

    impl ScopeProbe for Probe {
        fn cursor(&self) -> Result<Point, BackendError> {
            Ok(self.cursor.get())
        }
        fn root_at(&self, p: Point) -> usize {
            if self.fixture_rect.contains(p) {
                self.fixture
            } else {
                0xDEAD
            }
        }
        fn foreground(&self) -> usize {
            self.foreground
        }
    }

    fn scope() -> FixtureScope {
        FixtureScope {
            hwnd: 0x10,
            rect: Rect::new(100, 100, 200, 100),
        }
    }

    fn probe(foreground: usize) -> Probe {
        Probe {
            cursor: Cell::new(Point::new(5, 5)),
            fixture: 0x10,
            fixture_rect: Rect::new(100, 100, 200, 100),
            foreground,
        }
    }

    #[test]
    fn forbid_real_input_general_sink_refused_in_dev_shell() {
        let env = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            RealSink::new(&env),
            Err(BackendError::Forbidden(_))
        ));
        assert!(matches!(
            general_allowed(&env),
            Err(BackendError::Forbidden(_))
        ));
    }

    #[test]
    fn forbid_real_input_capture_refused_in_dev_shell_except_fixture_rect() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        let r = Rect::new(10, 10, 50, 50);
        assert!(matches!(
            capture_allowed(&CaptureMode::General, r, &dev),
            Err(BackendError::Forbidden(_))
        ));
        assert!(capture_allowed(&CaptureMode::General, r, &MapEnv::default()).is_ok());
        let fixture = CaptureMode::Fixture(Rect::new(0, 0, 100, 100));
        assert!(capture_allowed(&fixture, r, &dev).is_ok());
        assert!(matches!(
            capture_allowed(&fixture, Rect::new(60, 60, 50, 50), &dev),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// 窓の一覧の門 (D-074): 開発シェルでは出さず、フィクスチャ専用の装置では変数によらず出さない。文に対象の名前が入る
    #[test]
    fn listing_permitted_refuses_dev_shell_and_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        let what = "重なりの一覧";
        assert!(matches!(
            listing_permitted(&CaptureMode::General, what, &dev),
            Err(BackendError::Forbidden(m)) if m.contains(ENV_DEV_FORBID) && m.contains("重なりの一覧を出さない")
        ));
        assert!(listing_permitted(&CaptureMode::General, what, &MapEnv::default()).is_ok());
        let fixture = CaptureMode::Fixture(Rect::new(0, 0, 100, 100));
        for env in [&dev, &MapEnv::default()] {
            assert!(matches!(
                listing_permitted(&fixture, what, env),
                Err(BackendError::OutOfScope(m)) if m.contains("重なりの一覧を出さない")
            ));
        }
    }

    /// 窓 1 つの直接の読み (D-250) は、フィクスチャ専用の装置では一覧の門 (OutOfScope) で断らない。0 は無効な窓
    #[test]
    fn fixture_desktop_reads_single_window_without_listing_gate() {
        let desktop = Win32Desktop::for_fixture(scope());
        assert_eq!(desktop.stack_window(0), Ok(None));
    }

    /// フォーカスの要素を読む最下層 (D-090): 開発シェルでは読まない。フィクスチャ専用は hwnd で絞らずに通す。
    /// 門だけを撃つ (`Win32Desktop` のメソッドは本物の UIA に届くので呼ばない)
    #[test]
    fn forbid_real_input_focused_password_refused_in_dev_shell_except_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            focused_password_allowed(None, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("フォーカスの要素を読まない")
        ));
        assert!(focused_password_allowed(Some(0x10), &dev).is_ok());
        assert!(focused_password_allowed(None, &MapEnv::default()).is_ok());
    }

    /// フィクスチャ専用の装置では、前面がフィクスチャのときだけフォーカスの要素の種類などを読む。別の窓が前面か、前面を
    /// 読めなければ読まない。普通の装置は前面を読まずに通す (D-246)
    #[test]
    fn describe_focus_limited_to_fixture_foreground() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        for env in [&dev, &MapEnv::default()] {
            assert!(describes_focus(Some(0x10), || Some(0x10), env));
            assert!(!describes_focus(Some(0x10), || Some(0xDEAD), env));
            assert!(!describes_focus(Some(0x10), || None, env));
        }
        assert!(describes_focus(
            None,
            || panic!("普通の装置が前面を余分に読む"),
            &MapEnv::default()
        ));
    }

    /// 前面の見張りの門 (D-166): 開発シェルでは立てず、理由に変数の名前と「前面の履歴」が入る。変数が無ければ通す
    #[test]
    fn foreground_watch_refused_in_dev_shell() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        match foreground_watch_allowed(&dev) {
            Err(m) => assert!(
                m.contains(ENV_DEV_FORBID) && m.contains("前面の履歴"),
                "{m}"
            ),
            Ok(()) => panic!("開発シェルで見張りを立てる"),
        }
        assert!(foreground_watch_allowed(&MapEnv::default()).is_ok());
    }

    /// focus の最下層 (D-050): 開発シェルでは探すことも前面にすることもしない。フィクスチャ専用は通す
    #[test]
    fn forbid_real_input_focus_refused_in_dev_shell_except_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            focus_allowed(None, &dev),
            Err(BackendError::Forbidden(_))
        ));
        assert!(focus_allowed(None, &MapEnv::default()).is_ok());
        assert!(focus_allowed(Some(0x10), &dev).is_ok());
        // フィクスチャ専用の装置は、フィクスチャ以外を前面にしない (Win32 を呼ぶ前に断る)
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.set_foreground(0xDEAD),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// close の最下層 (D-062): 開発シェルでは閉じない。フィクスチャ専用の装置はフィクスチャの hwnd だけ
    #[test]
    fn forbid_real_input_close_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            close_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(_))
        ));
        assert!(close_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(close_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            close_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(_))
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外に WM_CLOSE を置かない (Win32 を呼ぶ前に断る)
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.post_close(0xDEAD),
            Err(BackendError::OutOfScope(_))
        ));
        // 置く前にプロセスを開く口も同じ門 (D-249)
        assert!(matches!(
            desktop.watch_exit(0xDEAD, std::process::id()),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// end_session の最下層 (D-252): 開発シェルでは知らせない。フィクスチャ専用の装置は、名指しがフィクスチャのときだけ
    #[test]
    fn forbid_real_input_end_session_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            end_session_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("終了を知らせない")
        ));
        assert!(end_session_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(end_session_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            end_session_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(_))
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外を名指すと、窓を数えも送りもしない (Win32 を呼ぶ前に断る)
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.process_windows(0xDEAD),
            Err(BackendError::OutOfScope(_))
        ));
        let pid = std::process::id();
        assert!(matches!(
            desktop.begin_end_session(0xDEAD, pid, &[0xDEAD], false, 10),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// D-252: 名指しの窓の持ち主がその pid でなければ、送り始めない。0x10 は無効な窓
    #[test]
    fn begin_end_session_is_none_when_window_is_not_owned_by_pid() {
        let desktop = Win32Desktop::for_fixture(scope());
        assert_eq!(scope().hwnd, 0x10);
        let other = std::process::id() ^ 4;
        assert!(matches!(
            desktop.begin_end_session(0x10, other, &[0x10], false, 10),
            Ok(None)
        ));
    }

    /// D-252: 自分のプロセスには、名指しの窓が在っても送り始めない
    #[test]
    fn may_begin_end_session_refuses_own_process_and_lost_window() {
        use WindowPresence::{Destroyed, Hidden, Visible};
        for (pid, named, want) in [
            (20, Visible, true),
            (20, Hidden, true),
            (20, Destroyed, false),
            (7, Visible, false),
            (7, Hidden, false),
        ] {
            assert_eq!(
                may_begin_end_session(pid, 7, named),
                want,
                "{pid} {named:?}"
            );
        }
    }

    /// D-252: 送る直前に、壊れたか別のプロセスの窓になっていれば送らない。隠れた窓には送る
    #[test]
    fn send_if_owned_sends_only_to_window_of_the_process() {
        use WindowPresence::{Destroyed, Hidden, Visible};
        let send = |presence| {
            let mut sent = 0;
            let outcome = send_if_owned(
                || presence,
                || {
                    sent += 1;
                    SendOutcome::Returned(3)
                },
            );
            (sent, outcome)
        };
        assert_eq!(send(Destroyed), (0, SendOutcome::NotSent));
        assert_eq!(send(Visible), (1, SendOutcome::Returned(3)));
        assert_eq!(send(Hidden), (1, SendOutcome::Returned(3)));
    }

    /// D-249: プロセスを開けても、窓の持ち主がその pid でなければ口を返さない (別のプロセスの終了コードを返さない)。
    /// 0x10 は無効な窓
    #[test]
    fn watch_exit_is_none_when_window_is_not_owned_by_pid() {
        let pid = std::process::id();
        assert!(
            win32::process::ExitHandle::open(pid).is_some(),
            "自分のプロセスは開ける"
        );
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(desktop.watch_exit(0x10, pid), Ok(None)));
    }

    /// 応答の問い合わせの最下層 (D-234、D-245): 範囲は close と同じで、文は「閉じる」と言わない
    #[test]
    fn forbid_real_input_responding_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            responding_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("応答を問い合わせない")
        ));
        assert!(responding_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(responding_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            responding_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(m)) if m.contains("応答を問い合わせる対象")
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外へ WM_NULL を送らず、見張りも始めない
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.window_responding(0xDEAD),
            Err(BackendError::OutOfScope(m)) if m.contains("応答を問い合わせる対象")
        ));
        assert!(matches!(
            desktop.watch_responding(0xDEAD, 1, 60),
            Err(BackendError::OutOfScope(m)) if m.contains("応答を問い合わせる対象")
        ));
    }

    /// 見張りの 1 回の答え (D-245): 壊れていれば送らずに「消えた」、時間切れ以外の失敗は読み直して決める。
    /// 隠れただけの窓は見張り続ける
    #[test]
    fn probe_answer_tells_gone_from_unknown_and_does_not_send_to_destroyed() {
        use WindowPresence::{Destroyed, Hidden, Visible};
        for (first, again, responding, want) in [
            (Visible, Visible, Some(true), Answer::Responded),
            (Hidden, Hidden, Some(true), Answer::Responded),
            (Visible, Visible, Some(false), Answer::TimedOut),
            (Visible, Destroyed, None, Answer::Gone),
            (Visible, Visible, None, Answer::Unknown),
            (Visible, Hidden, None, Answer::Unknown),
        ] {
            let reads = std::cell::Cell::new(0);
            let presence = || {
                reads.set(reads.get() + 1);
                if reads.get() == 1 { first } else { again }
            };
            assert_eq!(
                probe_answer(presence, || responding),
                want,
                "{first:?} {again:?} {responding:?}"
            );
        }
        assert_eq!(
            probe_answer(|| Destroyed, || panic!("壊れた窓へ送らない")),
            Answer::Gone
        );
    }

    /// clipboard の最下層 (D-157): 開発シェルでは書き換えない。フィクスチャ専用の装置は通す。変数が無ければ通す。
    /// 実装置 (`Win32Desktop`) は env を差し込めず Ok の腕が実のクリップボードに届くので、ここでは門だけを撃つ
    #[test]
    fn clipboard_allowed_refuses_dev_shell_and_allows_fixture_only() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            clipboard_allowed(false, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("クリップボードを書き換えない")
        ));
        assert!(clipboard_allowed(true, &dev).is_ok());
        assert!(clipboard_allowed(false, &MapEnv::default()).is_ok());
        assert!(clipboard_allowed(true, &MapEnv::default()).is_ok());
    }

    /// resize の最下層 (D-150): 開発シェルでは大きさを変えない。フィクスチャ専用の装置はフィクスチャの hwnd だけ
    #[test]
    fn forbid_real_input_resize_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            resize_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("大きさを変えない")
        ));
        assert!(resize_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(resize_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            resize_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(_))
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外の大きさを変えない (Win32 を呼ぶ前に断る)
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.set_window_size(0xDEAD, 100, 100),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// minimize と restore の最下層 (D-182): 開発シェルでは表示の状態を変えない。フィクスチャ専用の装置はフィクスチャの
    /// hwnd だけ
    #[test]
    fn forbid_real_input_show_window_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            show_window_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("最小化も復元もしない")
        ));
        assert!(show_window_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(show_window_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            show_window_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(_))
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外の窓の表示の状態を変えない (Win32 を呼ぶ前に断る)
        let desktop = Win32Desktop::for_fixture(scope());
        for cmd in [
            ShowCmd::Minimize,
            ShowCmd::MinimizeNoActivate,
            ShowCmd::ShowNoActivate,
        ] {
            assert!(matches!(
                desktop.show_window(0xDEAD, cmd),
                Err(BackendError::OutOfScope(_))
            ));
        }
    }

    /// background_click の最下層 (D-260): 開発シェルでは押さない。フィクスチャ専用の装置は、名指しの窓がフィクスチャの
    /// ときだけ
    #[test]
    fn forbid_real_input_background_click_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            background_click_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("裏の窓を押さない")
        ));
        assert!(background_click_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(background_click_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            background_click_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(_))
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外を名指した押下を置かない (Win32 を呼ぶ前に断る)。受け手は、門が
        // 壊れていてもどの窓にも届かない値 (hwnd 0、pid 0) にする
        let nowhere = ClickReceiver {
            hwnd: 0,
            class: String::new(),
            pid: 0,
            client: Point::new(1, 1),
            in_client: true,
            dpi: None,
        };
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.post_click(0xDEAD, &nowhere),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// flash の最下層 (D-264): 開発シェルでは点滅させない。フィクスチャ専用の装置はフィクスチャの hwnd だけ
    #[test]
    fn forbid_real_input_flash_refused_in_dev_shell_and_limited_to_fixture() {
        let dev = MapEnv::new(&[(ENV_DEV_FORBID, "1")]);
        assert!(matches!(
            flash_allowed(None, 0x10, &dev),
            Err(BackendError::Forbidden(m)) if m.contains("点滅させない")
        ));
        assert!(flash_allowed(None, 0x10, &MapEnv::default()).is_ok());
        assert!(flash_allowed(Some(0x10), 0x10, &dev).is_ok());
        assert!(matches!(
            flash_allowed(Some(0x10), 0x20, &MapEnv::default()),
            Err(BackendError::OutOfScope(_))
        ));
        // フィクスチャ専用の装置は、フィクスチャ以外を点滅させない (Win32 を呼ぶ前に断る)。pid は、門が壊れていても
        // どの窓にも届かない値 (0) にする
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.flash_window(0xDEAD, 0, 1, 100),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// 前面化の補助プロセス (D-057) は、フィクスチャ専用の装置では起動しない (対象がフィクスチャでも。子は範囲を
    /// 確かめられないので)
    #[test]
    fn forbid_real_input_focus_helper_not_spawned_by_fixture_desktop() {
        let s = scope();
        let desktop = Win32Desktop::for_fixture(s);
        for hwnd in [s.hwnd, 0xDEAD] {
            assert!(matches!(
                desktop.set_foreground_by_helper(hwnd),
                Err(BackendError::OutOfScope(_))
            ));
        }
    }

    /// 窓の持ち主 (D-074) は、一覧 (top_windows) と同じく、フィクスチャ専用の装置では出さない (Win32 を呼ぶ前に断る)
    #[test]
    fn window_owners_refused_by_fixture_desktop_like_top_windows() {
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.window_owners(),
            Err(BackendError::OutOfScope(_))
        ));
        assert!(matches!(
            desktop.top_windows(),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// 隠れた窓の一覧 (D-099) も、一覧 (top_windows) と同じく、フィクスチャ専用の装置では出さない (Win32 を呼ぶ前に断る)
    #[test]
    fn hidden_windows_refused_by_fixture_desktop_like_top_windows() {
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.hidden_windows(),
            Err(BackendError::OutOfScope(_))
        ));
        assert!(matches!(
            desktop.top_windows(),
            Err(BackendError::OutOfScope(_))
        ));
    }

    /// 窓の配置の読み (D-229) も、一覧 (top_windows) と同じく、フィクスチャ専用の装置では出さない (Win32 を呼ぶ前に断る)
    #[test]
    fn window_placement_refused_by_fixture_desktop_like_top_windows() {
        let desktop = Win32Desktop::for_fixture(scope());
        assert!(matches!(
            desktop.window_placement(scope().hwnd),
            Err(BackendError::OutOfScope(_))
        ));
        assert!(matches!(
            desktop.top_windows(),
            Err(BackendError::OutOfScope(_))
        ));
    }

    #[test]
    fn forbid_real_input_allowed_only_without_dev_variable() {
        assert!(general_allowed(&MapEnv::default()).is_ok());
        assert!(general_allowed(&MapEnv::new(&[(ENV_DEV_FORBID, "")])).is_err());
        assert!(general_allowed(&MapEnv::new(&[(ENV_DEV_FORBID, "0")])).is_err());
        assert!(general_allowed(&MapEnv::new(&[(ENV_DEV_FORBID, "yes")])).is_err());
    }

    #[test]
    fn foreground_guard_fixture_scope_rejects_moves_outside_rect() {
        let ev = [
            InputEvent::MoveTo { x: 150, y: 150 },
            InputEvent::MoveTo { x: 301, y: 150 },
        ];
        let r = check_fixture_scope(&scope(), &ev, &probe(0x10));
        assert!(matches!(r, Err(BackendError::OutOfScope(_))));
    }

    #[test]
    fn foreground_guard_fixture_scope_tracks_cursor_within_batch() {
        let ok = [
            InputEvent::MoveTo { x: 150, y: 150 },
            InputEvent::Button {
                button: Button::Left,
                down: true,
            },
            InputEvent::Button {
                button: Button::Left,
                down: false,
            },
        ];
        assert!(check_fixture_scope(&scope(), &ok, &probe(0x10)).is_ok());
        // 移動なしの押下は、現在のカーソル (5, 5) で確かめる → 範囲外
        let press = [InputEvent::Button {
            button: Button::Left,
            down: true,
        }];
        assert!(check_fixture_scope(&scope(), &press, &probe(0x10)).is_err());
        // 離すだけなら常に通す
        let release = [InputEvent::Button {
            button: Button::Left,
            down: false,
        }];
        assert!(check_fixture_scope(&scope(), &release, &probe(0x10)).is_ok());
    }

    /// GetCursorPos の 5 は DesktopUnavailable、ほかは Os。文はそのまま運ぶ (D-066)
    #[test]
    fn cursor_error_maps_access_denied_to_desktop_unavailable() {
        let denied = BackendError::from(win32::input::cursor_error("GetCursorPos", 5));
        match &denied {
            BackendError::DesktopUnavailable(m) => {
                assert!(m.starts_with("GetCursorPos が失敗 (GetLastError=5)"), "{m}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            BackendError::from(win32::input::cursor_error("GetCursorPos", 87)),
            BackendError::Os("GetCursorPos が失敗 (GetLastError=87)".into())
        );
    }

    /// GetClipCursor の矩形が仮想画面と同じときだけ絞りなし。主モニターちょうどは絞りとみなす (D-151)
    #[test]
    fn confined_clip_treats_only_virtual_screen_as_unconfined() {
        let one = Rect::new(0, 0, 3840, 2160);
        assert_eq!(confined_clip(one, one), None, "1 枚: 画面全体");
        let small = Rect::new(0, 0, 100, 100);
        assert_eq!(confined_clip(small, one), Some(small));

        let vs = Rect::new(-1920, 0, 5760, 2160);
        let primary = Rect::new(0, 0, 3840, 2160);
        assert_eq!(confined_clip(vs, vs), None, "複数: 仮想画面");
        assert_eq!(
            confined_clip(primary, vs),
            Some(primary),
            "複数: 主モニターちょうどは絞り"
        );
        let part = Rect::new(0, 0, 1920, 1080);
        assert_eq!(confined_clip(part, vs), Some(part));
    }

    /// GetClipCursor の失敗も GetCursorPos と同じ写しにしておく: 5 は DesktopUnavailable、ほかは Os
    /// (GetClipCursor が 5 を返すかは確かめていない。D-151)
    #[test]
    fn clip_cursor_error_maps_like_cursor_pos() {
        assert!(matches!(
            BackendError::from(win32::input::cursor_error("GetClipCursor", 5)),
            BackendError::DesktopUnavailable(m) if m.starts_with("GetClipCursor が失敗 (GetLastError=5)")
        ));
        assert_eq!(
            BackendError::from(win32::input::cursor_error("GetClipCursor", 87)),
            BackendError::Os("GetClipCursor が失敗 (GetLastError=87)".into())
        );
    }

    struct BrokenCursor;

    impl ScopeProbe for BrokenCursor {
        fn cursor(&self) -> Result<Point, BackendError> {
            Err(BackendError::Os("GetCursorPos".into()))
        }
        fn root_at(&self, _: Point) -> usize {
            0x10
        }
        fn foreground(&self) -> usize {
            0x10
        }
    }

    #[test]
    fn foreground_guard_fixture_scope_passes_release_only_batches_without_cursor() {
        let release = [
            InputEvent::Key {
                vk: 0x11,
                down: false,
                extended: false,
            },
            InputEvent::Button {
                button: Button::Left,
                down: false,
            },
        ];
        assert!(check_fixture_scope(&scope(), &release, &BrokenCursor).is_ok());
        let press = [InputEvent::Button {
            button: Button::Left,
            down: true,
        }];
        assert!(check_fixture_scope(&scope(), &press, &BrokenCursor).is_err());
    }

    #[test]
    fn foreground_guard_fixture_scope_rejects_keys_when_not_foreground() {
        let keys = [
            InputEvent::Key {
                vk: 0x41,
                down: true,
                extended: false,
            },
            InputEvent::Key {
                vk: 0x41,
                down: false,
                extended: false,
            },
        ];
        assert!(check_fixture_scope(&scope(), &keys, &probe(0x99)).is_err());
        assert!(check_fixture_scope(&scope(), &keys, &probe(0x10)).is_ok());
        let up_only = [InputEvent::Key {
            vk: 0x41,
            down: false,
            extended: false,
        }];
        assert!(check_fixture_scope(&scope(), &up_only, &probe(0x99)).is_ok());
    }
}
