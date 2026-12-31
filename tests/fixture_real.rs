//! フィクスチャ限定の実機テスト (D-006、D-020)。`cargo test -- --ignored --nocapture --test-threads=1` で、
//! 主エージェントだけが直列に走らせる。
//!
//! 守っていること:
//! - 入力は自前のフィクスチャウィンドウ (最前面) のクライアント領域の中だけ。実バックエンドはフィクスチャ専用の
//!   コンストラクタで作り、送る前にすべてのイベントについて「矩形の中」「座標の下がフィクスチャ」を確かめる
//! - キーと文字は、前面がフィクスチャであることを確かめてから送る。前面にできなければ、キーを 1 つも送らずに失敗にする
//! - 前面化は `SetForegroundWindow` を試し、だめならフィクスチャの矩形の中をクリックする。Alt の空打ちと
//!   `SystemParametersInfo` の変更はしない (Alt を押して離すのは、D-137 の Alt クリックのテストと、前面にした
//!   フィクスチャが SC_KEYMENU を出すかを測る対照のテストだけ)。Win+、Alt+F4、Ctrl+Alt+ 系は送らない (組み込みの拒否でも止まる)
//! - 撮影はフィクスチャの領域だけ。画像は target/ の下に保存し、テストの中で画素を確かめる
//! - 各テストにウォッチドッグを置き、期限を過ぎたらプロセスごと終わらせる
//! - 最初の実機テストで製品の入力の錠 (`INPUT_LOCK_NAME`) を取り、プロセスの終わりまで持つ (D-244)。別の ai-cu の
//!   画面を変える操作と交ざらない。取れなければ、窓も枠も入力も出さずに失敗にする
//! - 予告の間 (D-093) のテスト、待ちだけの実行を人のマウスで止めるかのテスト (D-233)、マウスの束の戻しのテスト
//!   (D-240) だけは、人の手の代わりに別スレッドからフィクスチャの中へ入力を送る (D-095)
//! - 帯つきのフィクスチャの drag のテストとその帯なしの対照だけ、矩形をクライアント領域から上へ 120 px 広げる。動いた窓の上の点を送るため
//!   で、座標の下がフィクスチャであることとプロセスの許可の確かめは残す (D-036 の追記、D-132)
//! - カーソルの動く範囲 (`ClipCursor`) を掛けるのは、範囲の外の点を断るテストだけ。範囲はフィクスチャの左半分で、
//!   `ClipCursorGuard` の Drop と数秒の見張りのスレッドで必ず外す (D-151)
//! - OS のダイアログのテストだけは、自プロセスの MessageBox の箱を対象にする。入力は送らず、`close` を箱だけに限った
//!   装置で実行する (D-232)
//! - 別のプロセスの窓を対象にするのは、テストが自分で起こした子 (`fixture_child_window_process`) の窓だけ。入力は送らず、
//!   その窓だけに限った装置で、`WM_CLOSE` を置く (D-249) か、サインアウトの知らせを送る (D-252) だけ。子は製品の入力の錠を
//!   取らずに窓を出す (親が、子を起こす前に取って持っている。子が取りに行っても取れず、60 秒で諦めて失敗になる)
//! - `background_click` のテストは、自前のフィクスチャの窓にだけ押下のメッセージを置く。本物の入力は送らない (前面にする
//!   `activate` を除く。D-260)
//! - `flash` のテストは、自前のフィクスチャの窓だけを点滅させる。入力は送らない (前面にする `activate` を除く。D-264)
//! - サインアウトの知らせは、名指しした窓のプロセスの最上位の窓すべてに届く。送るのは自分で起こした子の窓だけで、テストの
//!   プロセス自身にも、ほかのアプリにも送らない (D-252)

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use ai_cu::backend::{FixtureScope, RealIndicator, RealInputLock, RealSink, Win32Desktop};
use ai_cu::config::{Config, IndicatorConfig, Layer};
use ai_cu::device::{
    BackendError, Desktop, HeldInputs, Image, Indicator, InputDesktop, InputEvent, InputLock,
    InputSink, NoIndicator, NoInputLock, StackWindow, SystemClock, WindowInfo, WindowPresence,
};
use ai_cu::elements::{
    ElementQuery, Elements, ReadError, TREE_DEPTH_DEFAULT, TREE_LIMIT_DEFAULT, TREE_MAX_NODES,
    TreeYield, UiElement, UiTree, first_text, normalize_newlines, render_tree,
};
use ai_cu::end_session::{EndResult, Told};
use ai_cu::error::{AppError, ErrorKind, reason};
use ai_cu::estop::StopSet;
use ai_cu::foreground_log::{ForegroundLog, WatchState};
use ai_cu::geometry::{Point, Rect};
use ai_cu::hint::{Hint, LEAD_USER_ACTIVE_HINT, Surface, hint};
use ai_cu::image::{PngFileWriter, decode_png, frame_diff, hex_color, thumb};
use ai_cu::policy::Policy;
use ai_cu::run::{
    self, BackgroundClickInfo, CloseInfo, EndSessionInfo, ExecOptions, Executor, RunReport,
    WatchReport,
};
use ai_cu::runner::{DeviceFactory, RealDevices};
use ai_cu::script::{Button, InputTarget, Script, WatchResponding};
use ai_cu::win32::fixture_dialog::{DialogButtons, FixtureDialog};
use ai_cu::win32::fixture_window::{
    EndSessionPlan, FIXTURE_BUTTON_ID, FIXTURE_BUTTON_TEXT, FIXTURE_CAPTION_HEIGHT,
    FIXTURE_CLIP_BOX_ID, FIXTURE_CLIP_HIDDEN_ID, FIXTURE_CLIP_HIDDEN_TEXT, FIXTURE_CLIP_VISIBLE_ID,
    FIXTURE_CLIP_VISIBLE_TEXT, FIXTURE_EDIT_ID, FIXTURE_EDIT_TEXT, FIXTURE_GCS_COMPSTR,
    FIXTURE_GCS_RESULTSTR, FIXTURE_PASSWORD_ID, FIXTURE_PASSWORD_TEXT, FIXTURE_RGB,
    FIXTURE_WM_ENDSESSION, FixtureEvent, FixtureRegion, FixtureWindow, clip_cursor_for_test,
};
use ai_cu::win32::foreground_hook::{self, WatchOptions};
use ai_cu::win32::input_mutex::{INPUT_LOCK_NAME, InputMutex};
use ai_cu::win32::overlay::{
    OVERLAY_CLASS, OverlayThread, OverlayWindow, overlay_shown_for_ms, overlay_windows,
};
use ai_cu::win32::uia::{
    FocusProbe, ReadProbe, UiaError, elements as uia_elements, focused_element, probe_elements,
    probe_focused_password, probe_tree,
};
use ai_cu::win32::{dpi, input, screen, window};

const WATCHDOG: Duration = Duration::from_secs(30);

/// 製品の入力の錠を待つ上限 (D-244)。設定の画面 (TUI) は開いている間ずっと錠を持つので、上限が要る
const PRODUCT_LOCK_WAIT: Duration = Duration::from_secs(60);
/// 錠を試し直す間隔
const PRODUCT_LOCK_POLL: Duration = Duration::from_millis(50);

/// 名前 `name` の錠を `limit` まで待って取り、プロセスの終わりまで持ち続ける (D-244)。Ok は待った長さ。
///
/// 錠は専用のスレッドが持つ。ミューテックスは持ったスレッドが終わると放棄になり、テストのスレッドはテストごとに
/// 替わりうるため。解くのはプロセスの終わりに任せる (放棄された錠は、次の ai-cu が取れたとみなす。D-113)
fn hold_lock_for_process(name: &str, limit: Duration) -> Result<Duration, String> {
    let (tx, rx) = mpsc::channel::<Result<Duration, String>>();
    let name = name.to_string();
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut lock = RealInputLock::with_name(&name);
        loop {
            match lock.try_acquire() {
                Ok(true) => break,
                Ok(false) if start.elapsed() < limit => std::thread::sleep(PRODUCT_LOCK_POLL),
                Ok(false) => {
                    let _ = tx.send(Err(format!(
                        "入力の錠 {name} を {} ms 待っても取れない (D-244)。別の ai-cu が画面を操作しているか、設定の画面 (TUI) が開いたままになっている。終わらせて (設定の画面は閉じて) からやり直す。入力は送っていない",
                        limit.as_millis()
                    )));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                    return;
                }
            }
        }
        let _ = tx.send(Ok(start.elapsed()));
        // 錠 (`lock`) を持ったまま眠り続ける。park は理由なく戻りうるので繰り返す
        loop {
            std::thread::park();
        }
    });
    rx.recv()
        .unwrap_or_else(|_| Err("入力の錠を取るスレッドが答えずに終わった (D-244)".to_string()))
}

/// 製品の入力の錠を、プロセスで最初の 1 回だけ取りに行き、終わりまで持つ (D-244)。入力、窓、枠を出すより前に呼ぶ。
/// 取れなければ失敗にする。結果は覚えるので、残りのテストは待たずに同じ文で失敗する
fn hold_product_input_lock() {
    static HELD: OnceLock<Result<Duration, String>> = OnceLock::new();
    let held = HELD.get_or_init(|| {
        let r = hold_lock_for_process(INPUT_LOCK_NAME, PRODUCT_LOCK_WAIT);
        if let Ok(waited) = &r {
            println!("FIXTURE product_lock held waited_ms={}", waited.as_millis());
        }
        r
    });
    if let Err(e) = held {
        panic!("{e}");
    }
}

struct Watchdog {
    done: Arc<AtomicBool>,
    scope: Arc<Mutex<Option<FixtureScope>>>,
}

/// 押したままかもしれない修飾キーとボタンを離すイベント (離す方向だけ。余計に離すのは無害)
fn release_all() -> Vec<InputEvent> {
    let mut ev: Vec<InputEvent> = [0x11u16, 0x10, 0x12]
        .iter()
        .map(|&vk| InputEvent::Key {
            vk,
            down: false,
            extended: false,
        })
        .collect();
    for button in [Button::Left, Button::Right, Button::Middle] {
        ev.push(InputEvent::Button {
            button,
            down: false,
        });
    }
    ev
}

impl Watchdog {
    /// 製品の入力の錠 (D-244) を持ってから時計を始める (錠を待つ時間を期限に数えない)
    fn start(name: &'static str) -> Watchdog {
        hold_product_input_lock();
        let done = Arc::new(AtomicBool::new(false));
        let scope: Arc<Mutex<Option<FixtureScope>>> = Arc::new(Mutex::new(None));
        let (flag, scope2) = (done.clone(), scope.clone());
        std::thread::spawn(move || {
            let start = Instant::now();
            while !flag.load(Ordering::SeqCst) {
                if start.elapsed() > WATCHDOG {
                    eprintln!(
                        "WATCHDOG: {name} が {WATCHDOG:?} を超えた。押したままを離してから終了する"
                    );
                    if let Some(s) = scope2.lock().ok().and_then(|g| *g) {
                        let _ = RealSink::for_fixture(s).send(&release_all());
                    }
                    std::process::exit(70);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Watchdog { done, scope }
    }

    fn arm(&self, scope: FixtureScope) {
        if let Ok(mut g) = self.scope.lock() {
            *g = Some(scope);
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
    }
}

/// フィクスチャの子の種類
#[derive(Clone, Copy)]
enum Kids {
    None,
    Controls,
    Password,
    /// 子なしで、窓の上端の帯を掴むと窓が動く (D-132)
    Caption,
    /// 子なしで、IME を外さない (D-133)
    Ime,
    /// 子なしで、窓を DPI 非対応で作る (D-150)
    DpiUnaware,
    /// 小さな入れ物の中に、収まったボタンとはみ出したボタン (D-176)
    Clipped,
    /// `Clipped` と同じ子で、入れ物のホイールで中のボタンが動く (D-255)
    ScrollBox,
    /// 子なしで、OS のタイトルバーがある (D-228)
    TitleBar,
}

/// フィクスチャを開いている間、画面の縁の枠を出すか (D-094)。自分の枠を数えるテストは Hide
#[derive(Clone, Copy)]
enum Frame {
    Show,
    Hide,
}

/// フィクスチャの枠を見せる期限 (ウォッチドッグと同じ長さ。テストが固まっても枠は自分で消える。D-094)
const FRAME_SHOW_MS: u64 = WATCHDOG.as_millis() as u64;
const _: () = assert!(FRAME_SHOW_MS >= WATCHDOG.as_secs() * 1000);

/// プロセスで最初に枠を出したフィクスチャが、始まりの知らせを出したか (D-094)
static NOTICE_GIVEN: AtomicBool = AtomicBool::new(false);

/// `Show` なら枠のスレッドを立てて見せる。プロセスで最初に出せたときだけ、始まりの知らせを出して既定の予告の間
/// (`IndicatorConfig::default().lead_ms`) 待つ。音は鳴らさない。立てられなければ枠なしで続ける (知らせも省く。D-094)
fn start_frame(frame: Frame) -> Option<OverlayThread> {
    match frame {
        Frame::Hide => None,
        Frame::Show => {
            // `Watchdog` より先に枠を出すテストがあるので、ここでも錠を確かめる (D-244)
            hold_product_input_lock();
            match OverlayThread::start() {
                Err(e) => {
                    eprintln!("FIXTURE 枠を出せない ({e})。枠なしで続ける");
                    None
                }
                Ok(t) => {
                    t.show(FRAME_SHOW_MS);
                    if !NOTICE_GIVEN.swap(true, Ordering::SeqCst) {
                        let lead = IndicatorConfig::default().lead_ms;
                        println!(
                            "FIXTURE notice: 実入力のテストを始める。画面の縁の枠が出ている間はマウスとキーボードから手を離す (触れるとテストが落ちることがある。{lead} ms 後に始める)"
                        );
                        std::thread::sleep(Duration::from_millis(lead));
                    }
                    Some(t)
                }
            }
        }
    }
}

/// フィクスチャ用の方針: このテストのプロセスと、矩形 `rect` だけを許可する (D-020)。`rect` は既定でクライアント領域で、
/// 帯つきの drag のテストとその帯なしの対照だけ上へ広げた矩形を渡す (D-036 の追記、D-132)。
/// `edit` で設定を足してから層にする (既定の `Fixture::policy` は何も足さない。D-090 のテストは password_input を足す)
fn fixture_policy(rect: Rect, edit: impl FnOnce(&mut Config)) -> Policy {
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    let mut cfg = Config::default();
    cfg.general.input_enabled = true;
    cfg.general.capture_enabled = true;
    cfg.allow.processes = vec![exe_name];
    cfg.allow.regions = vec![rect.to_string()];
    // 前面化 (activate) の注入したクリックも「最後の入力」に数えられるので、focus の無操作の判定は外す
    // (判定そのものは run のモックのテストで確かめる。D-050)
    cfg.capture.min_idle_ms = 0;
    edit(&mut cfg);
    Policy::new(vec![Layer::from_config(&cfg, "fixture").unwrap()])
}

/// 読んだ操作列を、窓 `scope` に限った実バックエンドと方針 `policy` で実行する (フィクスチャ、OS のダイアログの箱
/// (D-232)、子のプロセスの窓 (D-249) が使う)
fn execute_in_scope(
    scope: FixtureScope,
    policy: &Policy,
    script: &Script,
) -> Result<RunReport, AppError> {
    let mut sink = RealSink::for_fixture(scope);
    let desktop = Win32Desktop::for_fixture(scope);
    let mut clock = SystemClock::new();
    let mut stops = StopSet::new();
    let mut images = PngFileWriter;
    Executor {
        policy,
        sink: &mut sink,
        desktop: &desktop,
        clock: &mut clock,
        stops: &mut stops,
        images: &mut images,
        // 実行器には枠を渡さない。テストの間の枠はフィクスチャ (箱と子の窓のテストではテスト自身) が持つ (D-094)。枠の窓そのものは overlay の実機テストが見る (D-093)
        indicator: &mut NoIndicator,
        // 製品の錠 (D-113) はプロセスとして別のスレッドが持っている (`hold_product_input_lock`)。実行器のスレッドは
        // 持ち主でないので、同じ名前を渡すと 30 秒待って 16 になる (D-244)
        input_lock: &mut NoInputLock,
        carry: None,
    }
    .execute(script)
}

struct Fixture {
    win: FixtureWindow,
    client: Rect,
    policy: Policy,
    /// 開いている間の画面の縁の枠 (D-094)。drop で枠のスレッドが窓を壊す
    _frame: Option<OverlayThread>,
    _watchdog: Watchdog,
}

impl Fixture {
    fn open(name: &'static str) -> Fixture {
        Fixture::open_at(name, 0)
    }

    /// `open` と同じ位置に、枠を出さずに開く (自分の枠を数える実機テスト用。D-094)
    fn open_without_frame(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::None, Frame::Hide)
    }

    /// `dx` だけ右にずらして開く (2 つ目のフィクスチャを 1 つ目と重ねないため)
    fn open_at(name: &'static str, dx: i32) -> Fixture {
        Fixture::open_inner(name, dx, Kids::None, Frame::Show)
    }

    /// BUTTON と読み取り専用の EDIT を子に持つフィクスチャを開く (UIA の実機テスト用。D-088)。子の記録は取らない。
    /// D-089 のテストはフォーカスを移す手段として子をクリックする
    fn open_with_controls(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::Controls, Frame::Show)
    }

    /// `ES_PASSWORD` の EDIT を 1 つ子に持つフィクスチャを開く (D-090)。子の記録は取らない。
    /// 親の空いた所の左クリックでフォーカスが親に戻る (`FixtureWindow::open_with_password`)
    fn open_with_password(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::Password, Frame::Show)
    }

    /// 窓の上端の帯を掴むと窓が動くフィクスチャを開く (タイトルバーの drag の実機テスト用。D-132)
    fn open_caption(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::Caption, Frame::Show)
    }

    /// 小さな入れ物 (子の窓) の中に、収まったボタンと中心がはみ出したボタンを置いたフィクスチャを開く
    /// (clipped の印の実機テスト用。D-176)。子の記録は取らない
    fn open_with_clipped(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::Clipped, Frame::Show)
    }

    /// `open_with_clipped` と同じ子で、入れ物がホイールを受けると中のボタンが動くフィクスチャを開く (`until` つきの
    /// scroll の実機テスト用。D-255)。入れ物に届いたホイールは記録される
    fn open_with_scroll_box(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::ScrollBox, Frame::Show)
    }

    /// OS のタイトルバーがあって中身の無いフィクスチャを開く (窓の枠だけの木の判定の実機テスト用。D-228)
    fn open_with_title_bar(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::TitleBar, Frame::Show)
    }

    /// IME を外さないフィクスチャを開く (IME がオンのときの `type` の測定用。D-133)
    fn open_ime(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::Ime, Frame::Show)
    }

    /// DPI 非対応の窓としてフィクスチャを開く (`resize` の実機テスト用。D-150)。矩形は論理の座標として解釈されるので、
    /// 物理の大きさは 640x400 と違いうる (`client` は開いた後の実際の読み)
    fn open_dpi_unaware(name: &'static str) -> Fixture {
        Fixture::open_inner(name, 0, Kids::DpiUnaware, Frame::Show)
    }

    /// 主モニタの左上の角に接して開く (枠の帯の上の点がフィクスチャに重なるように。D-093 の実機テスト)。
    /// 枠を出さない (自分の枠を数える実機テスト用。D-094)
    fn open_at_corner(name: &'static str) -> Fixture {
        Fixture::open_rect(
            name,
            |primary| Rect::new(primary.x, primary.y, 640, 400),
            Kids::None,
            Frame::Hide,
        )
    }

    fn open_inner(name: &'static str, dx: i32, kids: Kids, frame: Frame) -> Fixture {
        Fixture::open_rect(
            name,
            |primary| Rect::new(primary.w as i32 / 4 + dx, primary.h as i32 / 4, 640, 400),
            kids,
            frame,
        )
    }

    /// 主モニタの矩形から `place` で決めた窓の矩形に開く。`frame` が `Show` なら、開いている間ずっと画面の縁の枠を
    /// 出す (D-094)
    fn open_rect(
        name: &'static str,
        place: impl FnOnce(Rect) -> Rect,
        kids: Kids,
        frame: Frame,
    ) -> Fixture {
        let watchdog = Watchdog::start(name);
        dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
        // 始まりの知らせの待ち (最初の 1 回だけ) もウォッチドッグの期限に数えられるが、収まる
        let frame = start_frame(frame);
        let primary = screen::primary_screen().expect("主モニタ");
        let rect = place(primary);
        let title = format!("ai-cu fixture {name} {}", std::process::id());
        let win = match kids {
            Kids::None => FixtureWindow::open(rect, &title),
            Kids::Controls => FixtureWindow::open_with_controls(rect, &title),
            Kids::Password => FixtureWindow::open_with_password(rect, &title),
            Kids::Clipped => FixtureWindow::open_with_clipped(rect, &title),
            Kids::ScrollBox => FixtureWindow::open_with_scroll_box(rect, &title),
            Kids::TitleBar => FixtureWindow::open_with_title_bar(rect, &title),
            Kids::Caption => FixtureWindow::open_with_caption(rect, &title),
            Kids::Ime => FixtureWindow::open_with_ime(rect, &title),
            Kids::DpiUnaware => FixtureWindow::open_dpi_unaware(rect, &title),
        }
        .expect("フィクスチャを開けない");
        std::thread::sleep(Duration::from_millis(300));
        let client = win.client_rect().expect("クライアント領域");
        assert!(
            primary.contains_rect(&client),
            "フィクスチャが主モニタからはみ出す: {client}"
        );
        let policy = fixture_policy(client, |_| {});
        println!("fixture: hwnd={:#x} client={client}", win.hwnd());
        watchdog.arm(FixtureScope {
            hwnd: win.hwnd(),
            rect: client,
        });
        Fixture {
            win,
            client,
            policy,
            _frame: frame,
            _watchdog: watchdog,
        }
    }

    fn scope(&self) -> FixtureScope {
        FixtureScope {
            hwnd: self.win.hwnd(),
            rect: self.client,
        }
    }

    /// クライアント座標をスクリーン座標にする
    fn at(&self, x: i32, y: i32) -> Point {
        Point::new(self.client.x + x, self.client.y + y)
    }

    fn execute(&self, actions: &str) -> Result<RunReport, AppError> {
        self.execute_with(&self.policy, actions)
    }

    /// `execute` と同じ流れで、方針だけを `policy` に差し替えて実行する (D-090。`fixture_policy` で作った方針を渡す)
    fn execute_with(&self, policy: &Policy, actions: &str) -> Result<RunReport, AppError> {
        self.execute_scoped(self.scope(), policy, actions)
    }

    /// 帯 (`CAPTION_GRIP`) を掴んで真上へ `CAPTION_DRAG_UP_PX` 運ぶ drag を、矩形を上へ広げて実行する (D-036 の追記、D-132)。
    /// 広げた同じ矩形を `FixtureScope` と `allow.regions` の両方に渡す。広げないと窓の外の点が領域の 4 で止まり、
    /// ガードの 7 に届かない。広げても座標の下がフィクスチャであることとプロセスの許可は確かめるので、窓の外の点は送る前に断られる
    fn execute_caption_drag(&self, steps: u32, duration_ms: u64) -> Result<RunReport, AppError> {
        let c = self.client;
        let rect = Rect::new(
            c.x,
            c.y - CAPTION_DRAG_UP_PX,
            c.w,
            c.h + CAPTION_DRAG_UP_PX as u32,
        );
        let primary = screen::primary_screen().expect("主モニタ");
        assert!(
            primary.contains_rect(&rect),
            "広げた矩形が主モニタからはみ出す: {rect}"
        );
        let scope = FixtureScope {
            hwnd: self.win.hwnd(),
            rect,
        };
        let from = Point::new(c.x + CAPTION_GRIP.0, window_top(self) + CAPTION_GRIP.1);
        let to = Point::new(from.x, from.y - CAPTION_DRAG_UP_PX);
        self.execute_scoped(
            scope,
            &fixture_policy(rect, |_| {}),
            &format!(
                r#"{{"type":"drag","from":{{"x":{},"y":{}}},"to":{{"x":{},"y":{}}},"steps":{steps},"duration_ms":{duration_ms}}}"#,
                from.x, from.y, to.x, to.y
            ),
        )
    }

    /// `execute_with` と同じ流れで、実バックエンドの矩形だけを `scope` に差し替えて実行する (D-132)
    fn execute_scoped(
        &self,
        scope: FixtureScope,
        policy: &Policy,
        actions: &str,
    ) -> Result<RunReport, AppError> {
        let script = Script::from_json(&format!("{{\"version\":1,\"actions\":[{actions}]}}"))
            .expect("操作列");
        self.execute_script(scope, policy, &script)
    }

    /// `execute_with` と同じ流れで、操作列の最上位に入力の届く先 `target` を付けて実行する (D-226)
    fn execute_target(
        &self,
        policy: &Policy,
        target: InputTarget,
        actions: &str,
    ) -> Result<RunReport, AppError> {
        let mut script = Script::from_json(&format!("{{\"version\":1,\"actions\":[{actions}]}}"))
            .expect("操作列");
        script.target = Some(target);
        self.execute_script(self.scope(), policy, &script)
    }

    /// `execute` と同じ流れで、操作列の最上位に応答の見張り `watch` を付けて実行する (D-245)
    fn execute_watch(&self, watch: WatchResponding, actions: &str) -> Result<RunReport, AppError> {
        let mut script = Script::from_json(&format!("{{\"version\":1,\"actions\":[{actions}]}}"))
            .expect("操作列");
        script.watch_responding = Some(watch);
        self.execute_script(self.scope(), &self.policy, &script)
    }

    /// 読んだ操作列を、矩形 `scope` に限った実バックエンドと方針 `policy` で実行する
    fn execute_script(
        &self,
        scope: FixtureScope,
        policy: &Policy,
        script: &Script,
    ) -> Result<RunReport, AppError> {
        execute_in_scope(scope, policy, script)
    }

    /// `execute_with` と同じ装置で、実行器に枠 `indicator` を渡し、予告の間を入れて実行する (D-093 の予告の間を
    /// 実機で撃つテスト用。D-095)。呼ばれ方は CLI、残す時間は `linger_ms`
    fn execute_lead(
        &self,
        policy: &Policy,
        actions: &str,
        indicator: &mut dyn Indicator,
        linger_ms: u64,
    ) -> Result<RunReport, AppError> {
        self.execute_locked(policy, actions, indicator, &mut NoInputLock, linger_ms)
    }

    /// `execute_lead` と同じ流れで、実行器に入力の錠 `input_lock` も渡す (D-113 の錠を実機で撃つテスト用)
    fn execute_locked(
        &self,
        policy: &Policy,
        actions: &str,
        indicator: &mut dyn Indicator,
        input_lock: &mut dyn InputLock,
        linger_ms: u64,
    ) -> Result<RunReport, AppError> {
        let script = Script::from_json(&format!("{{\"version\":1,\"actions\":[{actions}]}}"))
            .expect("操作列");
        let mut sink = RealSink::for_fixture(self.scope());
        let desktop = Win32Desktop::for_fixture(self.scope());
        let mut clock = SystemClock::new();
        let mut stops = StopSet::new();
        let mut images = PngFileWriter;
        Executor {
            policy,
            sink: &mut sink,
            desktop: &desktop,
            clock: &mut clock,
            stops: &mut stops,
            images: &mut images,
            indicator,
            input_lock,
            carry: None,
        }
        .execute_on(
            &script,
            &ExecOptions {
                self_window: None,
                host_pids: &[],
                surface: Surface::Cli,
                linger_ms,
                skip_lead: false,
            },
        )
    }

    fn is_foreground(&self) -> bool {
        window::foreground_hwnd() == self.win.hwnd()
    }

    fn wait_foreground(&self, limit: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if self.is_foreground() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.is_foreground()
    }

    /// 前面化 (D-020)。前面にできなければ、キーを送らずに失敗にする。
    fn activate(&self) {
        self.win.try_set_foreground();
        if !self.wait_foreground(Duration::from_millis(300)) {
            let c = self.client.center();
            let (x, y) = (c.x, c.y);
            self.execute(&format!(r#"{{"type":"click","x":{x},"y":{y}}}"#))
                .expect("フィクスチャの矩形の中のクリック");
        }
        assert!(
            self.wait_foreground(Duration::from_secs(2)),
            "NOT_FOREGROUND: 2 秒以内にフィクスチャを前面にできなかった。キーは 1 つも送っていない"
        );
        std::thread::sleep(Duration::from_millis(100));
        self.win.clear_events();
    }

    /// 条件を満たすまで (最大 2 秒) 記録を待つ
    fn events_until(&self, pred: impl Fn(&[FixtureEvent]) -> bool) -> Vec<FixtureEvent> {
        self.events_within(Duration::from_secs(2), pred)
    }

    /// 条件を満たすまで (最大 `limit`) 記録を待つ。満たさずに `limit` を過ぎたら、その時点の記録を返す
    fn events_within(
        &self,
        limit: Duration,
        pred: impl Fn(&[FixtureEvent]) -> bool,
    ) -> Vec<FixtureEvent> {
        let start = Instant::now();
        loop {
            let ev = self.win.events();
            if pred(&ev) || start.elapsed() > limit {
                return ev;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_click_double_click_and_right_click() {
    let f = Fixture::open("click");
    let p = f.at(100, 80);
    let q = f.at(400, 300);
    let r = f.at(500, 120);
    f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{}}},{{"type":"wait","ms":700}},{{"type":"double_click","x":{},"y":{}}},{{"type":"wait","ms":700}},{{"type":"click","x":{},"y":{},"button":"right"}}"#,
        p.x, p.y, q.x, q.y, r.x, r.y
    ))
    .expect("クリックの操作列");
    let ev = f.events_until(|e| {
        e.iter().any(|x| {
            matches!(
                x,
                FixtureEvent::ButtonUp {
                    button: Button::Right,
                    ..
                }
            )
        })
    });
    println!("events: {ev:?}");
    assert!(
        ev.contains(&FixtureEvent::ButtonDown {
            button: Button::Left,
            x: 100,
            y: 80
        }),
        "{ev:?}"
    );
    assert!(
        ev.contains(&FixtureEvent::ButtonUp {
            button: Button::Left,
            x: 100,
            y: 80
        }),
        "{ev:?}"
    );
    assert!(
        ev.contains(&FixtureEvent::DoubleClick { x: 400, y: 300 }),
        "{ev:?}"
    );
    assert!(
        ev.contains(&FixtureEvent::ButtonUp {
            button: Button::Right,
            x: 500,
            y: 120
        }),
        "{ev:?}"
    );
    println!("FIXTURE click x=100 y=80 (left), dblclick x=400 y=300, right x=500 y=120");
}

/// 押して保つ click の保つ時間 (`hold_ms` 400)
const CLICK_HOLD_MS: u64 = 400;
/// 押下と離しの観測の間の下限。観測の刻み (5 ms) と窓のメッセージの遅れの分を `CLICK_HOLD_MS` から引く
const CLICK_HOLD_MIN_GAP_MS: u128 = 300;

/// 押して保つ click (D-181): 実行器が `hold_ms` 400 の click を送っている間に、別のスレッドでフィクスチャの記録を
/// 読み直し、左の押下が届いた時点で離しがまだ無いこと、離しが届くまでの間が `CLICK_HOLD_MIN_GAP_MS` 以上で
/// あることを確かめる (実行の所要時間では測らない。待ちの位置を誤っても通るため)。終わった後に、押下と離しが
/// ちょうど 1 つずつ・押下 → 離しの順・同じ点であることを確かめる。計画を 1 束に戻すと、押下と離しが同じ読みに
/// 並んで落ちる (対照)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_click_hold_keeps_button_down() {
    let f = Fixture::open("click-hold");
    let p = f.at(200, 150);
    let action = format!(
        r#"{{"type":"click","x":{},"y":{},"hold_ms":{CLICK_HOLD_MS}}}"#,
        p.x, p.y
    );
    let is_left_down = |e: &FixtureEvent| {
        matches!(
            e,
            FixtureEvent::ButtonDown {
                button: Button::Left,
                ..
            }
        )
    };
    let is_left_up = |e: &FixtureEvent| {
        matches!(
            e,
            FixtureEvent::ButtonUp {
                button: Button::Left,
                ..
            }
        )
    };
    f.win.clear_events();
    let win = &f.win;
    let (tx, rx) = mpsc::channel::<()>();
    let (r, observed) = std::thread::scope(|s| {
        // 押下が見えた時刻とその読みに離しがあったか、離しが見えた時刻を記録する (フィクスチャは借りるだけ)
        let observer = s.spawn(move || {
            if rx.recv().is_err() {
                return Err("合図が来ない".to_string());
            }
            let start = Instant::now();
            let mut down: Option<(Instant, bool)> = None;
            while start.elapsed() < Duration::from_secs(5) {
                let ev = win.events();
                let now = Instant::now();
                if down.is_none() && ev.iter().any(is_left_down) {
                    down = Some((now, ev.iter().any(is_left_up)));
                }
                if let Some((at, up_with_down)) = down
                    && ev.iter().any(is_left_up)
                {
                    return Ok((up_with_down, now.duration_since(at)));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(format!("5 秒のうちに押下と離しがそろわない: {down:?}"))
        });
        tx.send(()).expect("合図を送れない");
        let r = f.execute(&action);
        (r, observer.join().expect("観測のスレッドが落ちた"))
    });
    let r = r.expect("押して保つ click");
    assert_eq!(r.executed, 1);
    let (up_with_down, gap) = observed.expect("押下と離しの観測");
    assert!(
        !up_with_down,
        "押下が届いた時点で離しも届いていた (保っていない)"
    );
    assert!(
        gap.as_millis() >= CLICK_HOLD_MIN_GAP_MS,
        "押下から離しまでが短い: {gap:?}"
    );
    let ev = f.events_until(|e| e.iter().any(is_left_up));
    println!("events: {ev:?}");
    let buttons: Vec<&FixtureEvent> = ev
        .iter()
        .filter(|e| is_left_down(e) || is_left_up(e))
        .collect();
    assert_eq!(
        buttons,
        vec![
            &FixtureEvent::ButtonDown {
                button: Button::Left,
                x: 200,
                y: 150
            },
            &FixtureEvent::ButtonUp {
                button: Button::Left,
                x: 200,
                y: 150
            },
        ],
        "{ev:?}"
    );
    println!(
        "FIXTURE click_hold hold_ms={CLICK_HOLD_MS} observed_gap_ms={} down_then_up=1",
        gap.as_millis()
    );
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_drag_interpolates_between_endpoints() {
    let f = Fixture::open("drag");
    let (a, b) = (f.at(60, 60), f.at(420, 260));
    f.execute(&format!(
        r#"{{"type":"drag","from":{{"x":{},"y":{}}},"to":{{"x":{},"y":{}}},"steps":12,"duration_ms":240}}"#,
        a.x, a.y, b.x, b.y
    ))
    .expect("ドラッグの操作列");
    let ev = f.events_until(|e| e.iter().any(|x| matches!(x, FixtureEvent::ButtonUp { .. })));
    println!("events: {ev:?}");
    let moves = ev
        .iter()
        .filter(|e| matches!(e, FixtureEvent::DragMove { .. }))
        .count();
    assert_eq!(
        ev.iter()
            .find(|e| matches!(e, FixtureEvent::ButtonDown { .. })),
        Some(&FixtureEvent::ButtonDown {
            button: Button::Left,
            x: 60,
            y: 60
        }),
        "{ev:?}"
    );
    assert!(
        ev.contains(&FixtureEvent::ButtonUp {
            button: Button::Left,
            x: 420,
            y: 260
        }),
        "{ev:?}"
    );
    assert!(moves >= 6, "補間の移動が届いていない: {moves}");
    assert!(
        ev.contains(&FixtureEvent::DragMove { x: 420, y: 260 }),
        "{ev:?}"
    );
    println!("FIXTURE drag from=(60,60) to=(420,260) moves={moves}");
}

/// 引いて終点に着いた後、離しの前にキーが届き、着いてからは終点の外へ動いていないか。違えば理由を返す。
///
/// 着いた時点は、終点への最初の移動で数える。位置が変わらなくても、同じ点への `WM_MOUSEMOVE` が後から届く回があり
/// (離しの直前に送る終点への戻しか、Windows が足したもの。D-240 の追記)、最後の移動で数えると、正しい順でも落ちる。
fn check_key_between_end_and_release(
    ev: &[FixtureEvent],
    (x, y): (i32, i32),
    vk: u16,
) -> Result<(), &'static str> {
    let end = FixtureEvent::DragMove { x, y };
    let up = FixtureEvent::ButtonUp {
        button: Button::Left,
        x,
        y,
    };
    let find = |want: &FixtureEvent| ev.iter().position(|e| e == want);
    let arrived = find(&end).ok_or("終点への移動が無い")?;
    let key = find(&FixtureEvent::KeyDown { vk }).ok_or("キーの押下が無い")?;
    let release = find(&up).ok_or("終点の離しが無い")?;
    if key < arrived {
        return Err("キーが、終点に着く前に届いた");
    }
    if release < key {
        return Err("キーが、離しの後に届いた");
    }
    if ev[arrived..]
        .iter()
        .any(|e| matches!(e, FixtureEvent::DragMove { .. }) && *e != end)
    {
        return Err("終点に着いた後、別の点へ動いた");
    }
    Ok(())
}

/// 終点と同じ点への移動がキーの後に届いても通し (D-240)、順の違いと別の点への動きは落とす。窓は使わない
#[test]
fn key_between_end_and_release_ignores_only_moves_to_the_end() {
    const END: (i32, i32) = (420, 260);
    const ESC: u16 = 0x1B;
    let at = |x, y| FixtureEvent::DragMove { x, y };
    let (mid, end) = (at(390, 243), at(END.0, END.1));
    let key = FixtureEvent::KeyDown { vk: ESC };
    let up = FixtureEvent::ButtonUp {
        button: Button::Left,
        x: END.0,
        y: END.1,
    };
    let check = |ev: &[&FixtureEvent]| {
        let ev: Vec<_> = ev.iter().map(|e| (*e).clone()).collect();
        check_key_between_end_and_release(&ev, END, ESC)
    };
    assert_eq!(check(&[&mid, &end, &key, &up]), Ok(()));
    assert_eq!(check(&[&mid, &end, &key, &end, &up]), Ok(()));
    assert_eq!(
        check(&[&mid, &key, &end, &up]),
        Err("キーが、終点に着く前に届いた")
    );
    assert_eq!(
        check(&[&mid, &end, &up, &key]),
        Err("キーが、離しの後に届いた")
    );
    for moved in [[&mid, &end, &key, &mid, &up], [&mid, &end, &mid, &key, &up]] {
        assert_eq!(check(&moved), Err("終点に着いた後、別の点へ動いた"));
    }
    assert_eq!(check(&[&mid, &key, &up]), Err("終点への移動が無い"));
    assert_eq!(check(&[&mid, &end, &up]), Err("キーの押下が無い"));
    assert_eq!(check(&[&mid, &end, &key]), Err("終点の離しが無い"));
}

/// drag の `keys_before_release` (D-239): 終点に着いた後、離しの前に Esc が前面のフィクスチャへ届く
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_drag_sends_keys_before_release() {
    let f = Fixture::open("drag_keys");
    f.activate();
    // 前面にする手の予備のクリックの ButtonUp を拾わない (activate も消すが、ここで要ることを明示する)
    f.win.clear_events();
    let (a, b) = (f.at(60, 60), f.at(420, 260));
    f.execute(&format!(
        r#"{{"type":"drag","from":{{"x":{},"y":{}}},"to":{{"x":{},"y":{}}},"steps":12,"duration_ms":240,"keys_before_release":"esc"}}"#,
        a.x, a.y, b.x, b.y
    ))
    .expect("離す前にキーを送るドラッグの操作列");
    let up = FixtureEvent::ButtonUp {
        button: Button::Left,
        x: 420,
        y: 260,
    };
    let ev = f.events_until(|e| e.contains(&up));
    println!("events: {ev:?}");
    assert_eq!(
        check_key_between_end_and_release(&ev, (420, 260), 0x1B),
        Ok(()),
        "{ev:?}"
    );
    println!("FIXTURE drag_keys order=ok");
}

// ---- タイトルバーの帯の drag (D-132) ----
//
// 窓はカーソルの後から動くので、次の点が窓の外に出ない歩幅なら窓が運ばれ、出る歩幅なら途中の点でガードに断られる

/// 帯の中の掴む点。x はクライアントの左端から、y は窓の上端 (`GetWindowRect`) から。
/// y の 12 が掴みの余裕 (上へ運ぶときの、窓の端までの距離)。帯の高さと同じ基準にして、枠の幅を混ぜない
const CAPTION_GRIP: (i32, i32) = (320, 12);
/// 真上へ運ぶ量。広げる矩形の量でもある (D-036 の追記)
const CAPTION_DRAG_UP_PX: i32 = 120;
const _: () = assert!(CAPTION_GRIP.1 < FIXTURE_CAPTION_HEIGHT);
/// 窓が運ばれたとみなす下限 (全量は断言しない。窓は最後の点より遅れうる)
const CAPTION_MOVED_MIN_PX: i32 = 100;

fn window_top(f: &Fixture) -> i32 {
    f.win.window_rect().expect("窓の矩形").y
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_caption_drag_small_steps_moves_window_up() {
    let f = Fixture::open_caption("caption-small");
    let start = window_top(&f);
    // 1 歩 6 px (掴みの余裕の半分ちょうど)、50 ms
    f.execute_caption_drag(20, 1000)
        .expect("小さい歩幅の帯の drag");
    let moved = wait_until(Duration::from_secs(2), || {
        window_top(&f) <= start - CAPTION_MOVED_MIN_PX
    });
    // 窓の動きが終わってから測る
    std::thread::sleep(Duration::from_millis(200));
    let dy = window_top(&f) - start;
    println!("FIXTURE caption drag steps=20 dy={dy}");
    assert!(
        moved,
        "窓が上へ {CAPTION_MOVED_MIN_PX} px 動いていない: dy={dy}"
    );
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_caption_drag_large_steps_refused_with_midway_hint() {
    let f = Fixture::open_caption("caption-large");
    // 1 歩 60 px。最初の点が窓の上端より上になる
    let e = f
        .execute_caption_drag(2, 200)
        .expect_err("大きい歩幅は途中の点で断られる");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
    assert!(
        e.hint()
            .ends_with(hint(Hint::DragGuardMidway, Surface::Cli)),
        "{}",
        e.hint()
    );
    assert!(e.hint().contains("partial=true"), "{}", e.hint());
    let point = e
        .detail
        .as_deref()
        .and_then(|d| d.get("point"))
        .expect("detail.point");
    println!("FIXTURE caption drag refused point={point}");
}

/// 帯の無いフィクスチャでは、同じ歩幅でも窓は動かず断られる (帯が窓を動かしていることの対照)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_no_caption_drag_small_steps_is_refused() {
    let f = Fixture::open("no-caption");
    let start = window_top(&f);
    let e = f
        .execute_caption_drag(20, 1000)
        .expect_err("帯が無ければ窓は動かず、窓の外の点で断られる");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
    // 窓が遅れて動いた場合も見落とさないよう、少し待ってから測る
    std::thread::sleep(Duration::from_millis(200));
    let dy = window_top(&f) - start;
    println!(
        "FIXTURE no_caption drag dy={dy} point={:?}",
        e.detail.as_deref().and_then(|d| d.get("point"))
    );
    assert_eq!(dy, 0, "帯が無いのに窓が動いた");
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_move_cursor_readback_is_exact() {
    let f = Fixture::open("move");
    let points = [f.at(1, 1), f.at(321, 123), f.at(637, 397), f.at(10, 390)];
    for p in points {
        f.execute(&format!(r#"{{"type":"move","x":{},"y":{}}}"#, p.x, p.y))
            .expect("移動");
        std::thread::sleep(Duration::from_millis(30));
        let got = input::cursor_pos().expect("GetCursorPos");
        assert_eq!(got, p, "正規化した絶対座標が 1 ピクセルずれた");
    }
    println!("FIXTURE move readback ok ({} points)", points.len());
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_scroll_reaches_window_under_cursor() {
    let f = Fixture::open("scroll");
    let p = f.at(200, 200);
    f.execute(&format!(
        r#"{{"type":"scroll","x":{},"y":{},"clicks":-2}}"#,
        p.x, p.y
    ))
    .expect("スクロール");
    let ev = f.events_until(|e| wheels(e).len() >= 2);
    // 1 ノッチずつ 2 回届く (D-063)
    assert_eq!(wheels(&ev), vec![-120, -120], "{ev:?}");
    let total: i32 = wheels(&ev).iter().sum();
    println!("FIXTURE scroll delta={total}");
}

/// 記録の中のホイールの回転量 (届いた順)
fn wheels(events: &[FixtureEvent]) -> Vec<i32> {
    events
        .iter()
        .filter_map(|e| match e {
            FixtureEvent::Wheel { delta } => Some(*delta),
            _ => None,
        })
        .collect()
}

/// `until` つきの scroll (D-255): 入れ物の中のボタンの無い点を下へ回すと、はみ出したボタンが見える 2 ノッチで止まり
/// (上限は 10)、`scrolled[0].element` の矩形が動いた後のボタンの窓の矩形と一致する。続けて同じ操作を打つと 0 ノッチで、
/// ホイールは届かない。開き直したフィクスチャで上へ回すとボタンは遠ざかり、10 ノッチで 15 の `limit_reached` になる。
/// 入れ物が動かなければ `not_moving` で落ちる (対照)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_scroll_until_stops_when_button_is_visible() {
    let process = serde_json::to_string(&test_exe_name()).unwrap();
    let name = serde_json::to_string(FIXTURE_CLIP_HIDDEN_TEXT).unwrap();
    let scroll = |f: &Fixture, clicks: i32| {
        let b = f
            .win
            .clip_child_rect(FIXTURE_CLIP_BOX_ID)
            .expect("入れ物の矩形");
        // ボタンは入れ物の左側だけにあり、縦にしか動かない
        let p = Point::new(b.x + b.w as i32 - 40, b.center().y);
        f.execute(&format!(
            r#"{{"type":"scroll","x":{},"y":{},"clicks":{clicks},"until":{{"process":{process},"hwnd":{},"element":{{"name_exact":{name}}}}}}}"#,
            p.x,
            p.y,
            f.win.hwnd()
        ))
    };

    let f = Fixture::open_with_scroll_box("scroll-until");
    let r = scroll(&f, -10).expect("下へ回す");
    assert_eq!(r.scrolled.len(), 1, "{:?}", r.scrolled);
    let down = &r.scrolled[0];
    let ev = f.events_until(|e| wheels(e).len() >= 2);
    println!(
        "FIXTURE scroll_until down clicks={} wheels={:?} elapsed_ms={}",
        down.clicks,
        wheels(&ev),
        down.elapsed_ms
    );
    assert_eq!(down.clicks, -2, "{down:?}");
    assert_eq!(wheels(&ev), [-120, -120], "{ev:?}");
    assert_eq!(down.window.hwnd, f.win.hwnd(), "{down:?}");
    assert_eq!(down.element["name"], FIXTURE_CLIP_HIDDEN_TEXT, "{down:?}");
    let moved = f
        .win
        .clip_child_rect(FIXTURE_CLIP_HIDDEN_ID)
        .expect("動いた後のボタンの矩形");
    assert_eq!(
        down.element["rect"],
        serde_json::to_value(moved).unwrap(),
        "UIA の矩形がボタンの窓の矩形 {moved} と一致しない: {down:?}"
    );

    let r = scroll(&f, -10).expect("もう見えている");
    assert_eq!(r.scrolled.len(), 1, "{:?}", r.scrolled);
    println!(
        "FIXTURE scroll_until again clicks={} elapsed_ms={}",
        r.scrolled[0].clicks, r.scrolled[0].elapsed_ms
    );
    assert_eq!(r.scrolled[0].clicks, 0, "{:?}", r.scrolled);
    // 遅れて届くホイールを見逃さないよう、少し待ってから数える
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(wheels(&f.win.events()).len(), 2, "{:?}", f.win.events());
    drop(f);

    let f = Fixture::open_with_scroll_box("scroll-until-up");
    let e = scroll(&f, 10).expect_err("上へ回すとボタンは見えない");
    let d = e.detail.as_deref().expect("15 の detail");
    let ev = f.events_until(|e| wheels(e).len() >= 10);
    println!(
        "FIXTURE scroll_until up reason={:?} clicks_sent={} wheels={} elapsed_ms={}",
        e.reason,
        d["clicks_sent"],
        wheels(&ev).len(),
        d["elapsed_ms"]
    );
    assert_eq!(e.kind, ErrorKind::WaitTimeout, "{e:?}");
    assert_eq!(e.reason, Some(reason::LIMIT_REACHED), "{e:?}");
    assert_eq!(d["clicks_sent"], 10, "{d}");
    assert_eq!(wheels(&ev), [120; 10], "{ev:?}");
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_text_unicode_reaches_foreground_fixture() {
    let f = Fixture::open("text");
    f.activate();
    let text = "aB1 日本😀\n";
    f.execute(&format!(
        r#"{{"type":"type","text":{}}}"#,
        serde_json::to_string(text).unwrap()
    ))
    .expect("文字入力");
    let expected: Vec<u16> = "aB1 日本😀\r".encode_utf16().collect();
    let ev = f.events_until(|e| {
        e.iter()
            .filter(|x| matches!(x, FixtureEvent::Char { .. }))
            .count()
            >= expected.len()
    });
    let units: Vec<u16> = ev
        .iter()
        .filter_map(|e| {
            if let FixtureEvent::Char { unit } = e {
                Some(*unit)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(units, expected, "{ev:?}");
    let shown = String::from_utf16_lossy(&units).replace('\r', "\\r");
    println!("FIXTURE text \"{shown}\" units={}", units.len());
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_key_combos_reach_foreground_fixture() {
    let f = Fixture::open("key");
    f.activate();
    f.execute(r#"{"type":"key","keys":"ctrl+a"},{"type":"key","keys":"f5"},{"type":"key","keys":"left"},{"type":"key","keys":"shift+tab"}"#)
        .expect("キーの操作列");
    let ev = f.events_until(|e| {
        e.iter()
            .filter(|x| matches!(x, FixtureEvent::KeyDown { .. }))
            .count()
            >= 6
    });
    let vks: Vec<u16> = ev
        .iter()
        .filter_map(|e| {
            if let FixtureEvent::KeyDown { vk } = e {
                Some(*vk)
            } else {
                None
            }
        })
        .collect();
    println!("keydown: {vks:02x?}");
    assert_eq!(vks, vec![0x11, 0x41, 0x74, 0x25, 0x10, 0x09], "{ev:?}");
    println!("FIXTURE key ctrl+a f5 left shift+tab vk={vks:02x?}");
}

/// key の repeat (D-168): 同じ組み合わせが回数分、束ごとの守りを通ってフィクスチャに届く
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_key_repeat_reaches_foreground_fixture() {
    let f = Fixture::open("key-repeat");
    f.activate();
    f.execute(r#"{"type":"key","keys":"down","repeat":5,"interval_ms":20}"#)
        .expect("repeat の key");
    let ev = f.events_until(|e| {
        e.iter()
            .filter(|x| matches!(x, FixtureEvent::KeyDown { .. }))
            .count()
            >= 5
    });
    let vks: Vec<u16> = ev
        .iter()
        .filter_map(|e| {
            if let FixtureEvent::KeyDown { vk } = e {
                Some(*vk)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(vks, vec![0x28; 5], "{ev:?}");
    println!("FIXTURE key repeat down x5");
}

/// key_down / key_up (D-189): Enter を押したまま 'a' を送り、後で離す。記録で、Enter の押下が 'a' の字より前、
/// Enter の離しがちょうど 1 つで 'a' の字より後 (押下と 'a' の間に Enter の離しが無い) を確かめる。
/// Enter の押下に伴う `\r` の WM_CHAR はあってよい
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_key_down_type_key_up_order() {
    const VK_RETURN: u16 = 0x0D;
    let f = Fixture::open("key-hold");
    f.activate();
    let policy = fixture_policy(f.client, |c| {
        c.allow.actions = vec!["key".to_string(), "type".to_string()];
    });
    f.execute_with(
        &policy,
        r#"{"type":"key_down","keys":"enter"},{"type":"type","text":"a"},{"type":"key_up","keys":"enter"}"#,
    )
    .expect("key_down / type / key_up の操作列");
    let ev = f.events_until(|e| e.contains(&FixtureEvent::KeyUp { vk: VK_RETURN }));
    let order: Vec<String> = ev
        .iter()
        .filter_map(|e| match e {
            FixtureEvent::KeyDown { vk } => Some(format!("down:{vk:02x}")),
            FixtureEvent::KeyUp { vk } => Some(format!("up:{vk:02x}")),
            FixtureEvent::Char { unit } => Some(format!("char:{unit:02x}")),
            _ => None,
        })
        .collect();
    // 失敗の回も順が残るように、断言の前に出す
    println!("FIXTURE key_hold order={order:?}");
    let down = ev
        .iter()
        .position(|e| *e == FixtureEvent::KeyDown { vk: VK_RETURN });
    let ch = ev.iter().position(|e| {
        *e == FixtureEvent::Char {
            unit: u16::from(b'a'),
        }
    });
    let ups: Vec<usize> = ev
        .iter()
        .enumerate()
        .filter(|(_, e)| **e == FixtureEvent::KeyUp { vk: VK_RETURN })
        .map(|(i, _)| i)
        .collect();
    assert_eq!(ups.len(), 1, "Enter の離しがちょうど 1 つでない: {ev:?}");
    let (Some(down), Some(ch)) = (down, ch) else {
        panic!("Enter の押下か 'a' の字が届いていない: {ev:?}");
    };
    assert!(down < ch, "Enter の押下が 'a' の字より前でない: {ev:?}");
    assert!(
        ups[0] > ch,
        "Enter の離しが 'a' の字より後でない (押したままになっていない): {ev:?}"
    );
}

/// key_repeat (D-256): 押したままの上矢印の押下を重ねると、直前も押されていた印の立った押下としてフィクスチャに届く。
/// 受け手が遅いと OS が押下を 1 つのメッセージにまとめるので、続きの押下は件数でなく `count` の合計で数える。`wait` は、印の無い最初の押下に続きがまとめられて
/// 「印が立たない」と見分けられなくなるのを避けるため (最初の押下を受け手が取り出してから続きを送る)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_key_repeat_sets_previous_state_bit() {
    const VK_UP: u16 = 0x26;
    const DOWN: FixtureEvent = FixtureEvent::KeyDown { vk: VK_UP };
    const UP: FixtureEvent = FixtureEvent::KeyUp { vk: VK_UP };
    let f = Fixture::open("key-auto-repeat");
    f.activate();
    f.execute(
        r#"{"type":"key_down","keys":"up"},{"type":"wait","ms":300},{"type":"key_repeat","keys":"up","repeat":5,"interval_ms":60},{"type":"key_up","keys":"up"}"#,
    )
    .expect("key_down / key_repeat / key_up の操作列");
    let ev = f.events_until(|e| e.contains(&UP));
    let order: Vec<String> = ev
        .iter()
        .filter_map(|e| match e {
            FixtureEvent::KeyDown { vk } => Some(format!("down:{vk:02x}")),
            FixtureEvent::AutoRepeat { vk, count } => Some(format!("repeat:{vk:02x}x{count}")),
            FixtureEvent::KeyUp { vk } => Some(format!("up:{vk:02x}")),
            _ => None,
        })
        .collect();
    // 失敗の回も順が残るように、断言の前に出す
    println!("FIXTURE key_auto_repeat order={order:?}");
    let first = ev.iter().position(|e| *e == DOWN);
    let last = ev.iter().rposition(|e| *e == DOWN);
    let (Some(first), Some(last)) = (first, last) else {
        panic!("上矢印の押下が届いていない: {ev:?}");
    };
    assert!(
        !ev[..first]
            .iter()
            .any(|e| matches!(e, FixtureEvent::AutoRepeat { .. })),
        "最初の押下に、直前も押されていた印がある: {ev:?}"
    );
    let repeated: u32 = ev
        .iter()
        .filter_map(|e| match e {
            FixtureEvent::AutoRepeat { vk: VK_UP, count } => Some(u32::from(*count)),
            _ => None,
        })
        .sum();
    assert_eq!(
        repeated, 5,
        "直前も押されていた印の立った押下の数が、送った数と違う: {ev:?}"
    );
    let ups: Vec<usize> = (0..ev.len()).filter(|&i| ev[i] == UP).collect();
    assert_eq!(ups.len(), 1, "上矢印の離しがちょうど 1 つでない: {ev:?}");
    assert!(
        ups[0] > last,
        "上矢印の離しが最後の押下より後でない: {ev:?}"
    );
}

/// IME のキー (D-131): 名前が vk に写り、`WM_KEYDOWN` としてフィクスチャに届く。フィクスチャは IME を外してあるので、
/// IME の反応そのものはここでは見ない (手動確認の手順 33)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_ime_keys_reach_foreground_fixture() {
    let f = Fixture::open("ime-keys");
    f.activate();
    f.execute(r#"{"type":"key","keys":"kanji"},{"type":"key","keys":"convert"},{"type":"key","keys":"nonconvert"},{"type":"key","keys":"imeon"},{"type":"key","keys":"imeoff"}"#)
        .expect("IME のキーの操作列");
    let ev = f.events_until(|e| {
        e.iter()
            .filter(|x| matches!(x, FixtureEvent::KeyDown { .. }))
            .count()
            >= 5
    });
    let vks: Vec<u16> = ev
        .iter()
        .filter_map(|e| {
            if let FixtureEvent::KeyDown { vk } = e {
                Some(*vk)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(vks, vec![0x19, 0x1C, 0x1D, 0x16, 0x1A], "{ev:?}");
    println!("FIXTURE ime_keys vk={vks:02x?}");
}

/// 記号のキー (OEM) とテンキーの演算子 (D-171): 名前が仮想キーに写り、`WM_KEYDOWN` としてフィクスチャに届く。
/// フィクスチャは vk (wParam) だけを記録するので、`divide` の拡張キーの印はここでは見ない (単体テストの `is_extended`)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_oem_keys_reach_foreground_fixture() {
    let f = Fixture::open("oem-keys");
    f.activate();
    f.execute(r#"{"type":"key","keys":"minus"},{"type":"key","keys":"plus"},{"type":"key","keys":"oem1"},{"type":"key","keys":"oem102"},{"type":"key","keys":"add"},{"type":"key","keys":"divide"}"#)
        .expect("記号のキーの操作列");
    let ev = f.events_until(|e| {
        e.iter()
            .filter(|x| matches!(x, FixtureEvent::KeyDown { .. }))
            .count()
            >= 6
    });
    let vks: Vec<u16> = ev
        .iter()
        .filter_map(|e| {
            if let FixtureEvent::KeyDown { vk } = e {
                Some(*vk)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(vks, vec![0xBD, 0xBB, 0xBA, 0xE2, 0x6B, 0x6F], "{ev:?}");
    println!("FIXTURE oem_keys vk={vks:02x?}");
}

/// IME の測定で打つ和文 (D-133)
const IME_MEASURE_TEXT: &str = "今日は天気が良いです";

/// 記録の中の `Char` の UTF-16 の単位を順に返す
fn char_units(events: &[FixtureEvent]) -> Vec<u16> {
    events
        .iter()
        .filter_map(|e| match e {
            FixtureEvent::Char { unit } => Some(*unit),
            _ => None,
        })
        .collect()
}

/// `flags` に `mask` のどれかを持つ `ImeComposition` の数
fn composition_count(events: &[FixtureEvent], mask: u32) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, FixtureEvent::ImeComposition { flags } if flags & mask != 0))
        .count()
}

/// `ImeStart`..`ImeEnd` の区間に入る `Char` の合計。最後の区間に `ImeEnd` が無ければ記録の終わりまで数える (D-133)
fn chars_in_composition(events: &[FixtureEvent]) -> usize {
    let mut total = 0;
    let mut rest = events;
    while let Some(start) = rest.iter().position(|e| *e == FixtureEvent::ImeStart) {
        let after = &rest[start + 1..];
        let end = after
            .iter()
            .position(|e| *e == FixtureEvent::ImeEnd)
            .unwrap_or(after.len());
        total += char_units(&after[..end]).len();
        rest = &after[end..];
    }
    total
}

#[test]
fn chars_in_composition_counts_every_interval_and_open_end() {
    use FixtureEvent::{Char, ImeComposition, ImeEnd, ImeStart};
    let c = || Char { unit: 0x3042 };
    // 区間 2 つ。区間の外の Char は数えない
    let two = [
        c(),
        ImeStart,
        c(),
        ImeComposition { flags: 8 },
        c(),
        ImeEnd,
        c(),
        ImeStart,
        c(),
        ImeEnd,
        c(),
    ];
    assert_eq!(chars_in_composition(&two), 3);
    // 最後の区間に ImeEnd が無ければ記録の終わりまで
    let open_end = [c(), ImeStart, c(), ImeEnd, ImeStart, c(), c()];
    assert_eq!(chars_in_composition(&open_end), 3);
    // 区間が無ければ 0
    assert_eq!(chars_in_composition(&[c(), ImeEnd, c()]), 0);
}

/// IME がオンのときの `type` を、IME を外さないフィクスチャ (IMM32 の受け手) で測る (D-133)。オンの結果は IME の版や
/// 辞書に依るので断言せず `FIXTURE ime on` の行に出す。IME の無い環境は `FIXTURE ime skipped` を出して通す。
/// オンのまま panic しても、入力コンテキストは窓のスレッドと一緒に消える
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_type_with_ime_on_measures_composition() {
    let f = Fixture::open_ime("ime");
    f.activate();
    if f.win.set_ime_open(true) != Some(true) {
        println!("FIXTURE ime skipped no_context");
        return;
    }
    // 対照: IME が生きていれば `key a` で未確定が始まる。esc で片付ける
    f.execute(r#"{"type":"key","keys":"a"},{"type":"key","keys":"esc"}"#)
        .expect("対照のキー");
    std::thread::sleep(Duration::from_millis(500));
    if !f.win.events().contains(&FixtureEvent::ImeStart) {
        println!("FIXTURE ime skipped composition=false");
        let _ = f.win.set_ime_open(false);
        return;
    }

    let type_action = format!(
        r#"{{"type":"type","text":{}}}"#,
        serde_json::to_string(IME_MEASURE_TEXT).unwrap()
    );
    let expected: Vec<u16> = IME_MEASURE_TEXT.encode_utf16().collect();

    // オン: 断言せず印字する
    let mark = f.win.events().len();
    f.execute(&type_action).expect("IME オンの文字入力");
    std::thread::sleep(Duration::from_secs(2));
    let all = f.win.events();
    let on = &all[mark..];
    let units = char_units(on);
    println!(
        "FIXTURE ime on chars=\"{}\" expected=\"{IME_MEASURE_TEXT}\" in_order={} start={} end={} comp={} comp_result={} comp_str={} chars_in_composition={}",
        String::from_utf16_lossy(&units),
        units == expected,
        on.iter().filter(|e| **e == FixtureEvent::ImeStart).count(),
        on.iter().filter(|e| **e == FixtureEvent::ImeEnd).count(),
        on.iter()
            .filter(|e| matches!(e, FixtureEvent::ImeComposition { .. }))
            .count(),
        composition_count(on, FIXTURE_GCS_RESULTSTR),
        composition_count(on, FIXTURE_GCS_COMPSTR),
        chars_in_composition(on),
    );
    // 未確定が残っていれば片付ける
    f.execute(r#"{"type":"key","keys":"esc"}"#)
        .expect("未確定の片付け");
    std::thread::sleep(Duration::from_millis(500));

    // オフ: 順どおりに入り、未確定が始まらない
    assert_eq!(
        f.win.set_ime_open(false),
        Some(false),
        "IME をオフにできない"
    );
    std::thread::sleep(Duration::from_millis(500));
    let mark = f.win.events().len();
    f.execute(&type_action).expect("IME オフの文字入力");
    std::thread::sleep(Duration::from_secs(2));
    let all = f.win.events();
    let off = &all[mark..];
    assert_eq!(char_units(off), expected, "{off:?}");
    assert_eq!(
        off.iter().filter(|e| **e == FixtureEvent::ImeStart).count(),
        0,
        "{off:?}"
    );
    println!("FIXTURE ime off chars=\"{IME_MEASURE_TEXT}\" in_order=true start=0");
}

/// 変換中の撮影の隠れの 7 (D-250): IME を外さないフィクスチャに `a`・`i`・`u` を打って変換中にし、予測の候補の窓に
/// 覆われたまま同じ窓を撮る。候補の窓は `EnumWindows` に出ないが、7 の detail に `visible` (覆う窓の枠と撮る矩形の重なり)
/// と `see_through` が付くこと、`visible` の右を `region` にすれば変換を続けたまま撮れること、変換を消せば窓の全体が
/// 撮れることを見る。撮影はフィクスチャ専用の装置なので、本番の装置の直接の読み (`stack_window`) も同じ窓で撃つ
/// (読むだけ)。IME の無い環境と、候補の窓が重ならない環境では `FIXTURE ime_shot skipped` を出して通す
/// (D-133 と同じ扱い。候補の窓は確かめていない)。hint の文は CLI の面なので見ない (run のモックのテストが見る)
///
/// 機密の判定 (D-251) も同じ候補の窓で撃つ: 本番の装置の `stack_windows` に、一覧に出ない窓が先に並んで入ること、
/// deny に `explorer.exe` を書いた設定で、`visible` だけを撮る判定が候補の窓で 7 になることを見る。フィクスチャは最前面で
/// `visible` をまるごと覆うので、同じ `explorer.exe` のデスクトップとタスクバーは当たらない (候補の窓を見つけなければ
/// 判定は通る)。`region` だけの撮影に候補の窓が写る、という前提も、`visible` の下半分の画素で見る (メモリの中だけで、
/// 保存しない)。この前提の断言が落ちたら、外して通さず、D-251 の場面と限界を測った結果に直して進め方を決め直す
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_shot_during_ime_composition_reports_visible_and_region_works() {
    /// 撮り直す `region` を `visible` の右端から離す幅
    const GAP: i32 = 8;
    /// 撮り直す `region` の最小の幅。これより狭ければ撮り直さない
    const MIN_WIDTH: i32 = 64;

    /// 変換中の撮影を断らせた窓について、候補の窓が消える前に読んだもの
    struct Cover {
        /// `error.detail.window` の値 (題名は無い)
        info: WindowInfo,
        visible: Option<Rect>,
        see_through: Option<bool>,
        /// `window::describe` の枠の矩形
        frame: Option<Rect>,
        /// `window::top_level_hwnds` に含まれるか
        top_level: bool,
        /// 本番の装置の `stack_window`
        direct: Result<Option<StackWindow>, BackendError>,
        /// 本番の装置の `stack_windows` の全体
        stack: Result<Vec<StackWindow>, BackendError>,
        /// deny に `explorer.exe` を書いた設定と本番の装置で、`visible` だけを撮る判定をした結果。`visible` が無ければ None
        guard: Option<Result<(), AppError>>,
        /// `visible` の下半分を撮って数えた (塗りの色でない画素の数, 全体の数)。`visible` が無ければ None
        foreign: Option<Result<(usize, usize), BackendError>>,
        /// `visible` の右を撮り直した範囲と結果。幅が足りなければ None
        beside: Option<(Rect, Result<RunReport, AppError>)>,
    }

    // キャレットの無い窓では、候補の窓が画面の左上 (測ったときは 0,10) に出るので、そこに重ねる
    let f = Fixture::open_rect(
        "ime-shot",
        |primary| Rect::new(primary.x, primary.y, 1000, 600),
        Kids::Ime,
        Frame::Show,
    );
    f.activate();
    if f.win.set_ime_open(true) != Some(true) {
        println!("FIXTURE ime_shot skipped no_context");
        return;
    }
    let shot =
        |region: Rect, tag: &str| f.execute(&window_region_shot("fixture ime-shot", region, tag));
    // `visible` の下半分を `region` だけの撮影と同じ口で撮り、フィクスチャの塗りの色でない画素を数える (画像は保存しない)。
    // 上の方には、既定の IME の窓が未確定の文字列を出しうる (フィクスチャは変換のメッセージを `DefWindowProcW` に渡す)
    // ので使わない。変換の前後で差があるかだけでは、候補の窓が写ったと言えない
    let foreign_in_lower_half = |visible: Rect| {
        let upper = visible.h / 2;
        let lower = Rect::new(
            visible.x,
            visible.y + upper as i32,
            visible.w,
            visible.h - upper,
        );
        Win32Desktop::for_fixture(f.scope())
            .capture(lower)
            .map(|img| {
                let (matching, total) = count_fixture_color(&img);
                (total - matching, total)
            })
    };
    let deny_explorer = deny_process_policy("explorer.exe", "ime-shot");
    shot(f.client, "before").expect("変換の前は撮れる");

    f.execute(
        r#"{"type":"key","keys":"a"},{"type":"key","keys":"i"},{"type":"key","keys":"u"},{"type":"wait","ms":400}"#,
    )
    .expect("変換を始めるキー");
    if !f.win.events().contains(&FixtureEvent::ImeStart) {
        let _ = f.win.set_ime_open(false);
        println!("FIXTURE ime_shot skipped composition=false");
        return;
    }

    let composing = shot(f.client, "composing");
    let cover = composing.as_ref().err().and_then(|e| {
        let d = e.detail.as_deref()?;
        let w = &d["window"];
        let hwnd = w["hwnd"].as_u64()? as usize;
        let text = |key: &str| w[key].as_str().unwrap_or_default().to_string();
        let visible: Option<Rect> = serde_json::from_value(d["visible"].clone()).ok();
        let frame = window::describe(hwnd).and_then(|t| t.rect);
        let top_level = window::top_level_hwnds().contains(&hwnd);
        let real = Win32Desktop::new();
        let direct = real.stack_window(hwnd);
        let stack = real.stack_windows();
        let guard = visible.map(|v| {
            run::check_sensitive_capture(&real, &deny_explorer, &v, &[], None, Surface::Cli)
        });
        let foreign = visible.map(foreign_in_lower_half);
        // 許可の領域も撮影の範囲もクライアント領域なので、region はその中で作る (窓の枠まで広げると 4 で断られる)
        let beside = visible
            .and_then(|v| {
                let x = v.x + v.w as i32 + GAP;
                let width = f.client.x + f.client.w as i32 - x;
                (width >= MIN_WIDTH).then(|| Rect::new(x, f.client.y, width as u32, f.client.h))
            })
            .map(|r| (r, shot(r, "beside")));
        Some(Cover {
            info: WindowInfo {
                hwnd,
                pid: w["pid"].as_u64().unwrap_or_default() as u32,
                process: text("process"),
                class: text("class"),
                title: String::new(),
                elevated: None,
            },
            visible,
            see_through: d["see_through"].as_bool(),
            frame,
            top_level,
            direct,
            stack,
            guard,
            foreign,
            beside,
        })
    });
    // 撮り直した時点で変換が続いているか。変換が終わって候補の窓が消えていても、撮り直しは成功してしまう
    let still_composing = f
        .win
        .events()
        .iter()
        .rev()
        .find(|e| matches!(e, FixtureEvent::ImeStart | FixtureEvent::ImeEnd))
        == Some(&FixtureEvent::ImeStart);

    // 断言より前に、変換を消して IME を閉じる
    let esc = f.execute(
        r#"{"type":"key","keys":"esc"},{"type":"key","keys":"esc"},{"type":"key","keys":"esc"},{"type":"wait","ms":300}"#,
    );
    let _ = f.win.set_ime_open(false);
    let after = shot(f.client, "after");
    let foreign_after = cover
        .as_ref()
        .and_then(|c| c.visible)
        .map(foreign_in_lower_half);
    esc.expect("変換を消すキー");

    let Err(e) = &composing else {
        println!("FIXTURE ime_shot skipped not_covered");
        return;
    };
    // 7 以外の失敗を skip で隠さない
    assert_eq!(
        e.kind,
        ErrorKind::ForegroundGuard,
        "変換中の撮影の失敗は隠れの 7: {e}"
    );
    let c = cover.unwrap_or_else(|| panic!("覆う窓の hwnd が detail にある: {:?}", e.detail));
    let (process, class) = (&c.info.process, &c.info.class);
    if !run::is_ime_candidate_window(&c.info) {
        println!("FIXTURE ime_shot skipped other_cover process={process} class={class}");
        return;
    }
    let beside = match &c.beside {
        None => "none".to_string(),
        Some((r, Ok(_))) => format!("{r}:ok"),
        Some((r, Err(e))) => format!("{r}:exit={}", e.kind.exit_code()),
    };
    // 本番の装置の一覧にある、候補の窓の項
    let in_stack = c
        .stack
        .as_ref()
        .ok()
        .and_then(|s| s.iter().find(|w| w.info.hwnd == c.info.hwnd));
    let guard_hwnd = |e: &AppError| {
        let d = e.detail.as_deref()?;
        d["window"]["hwnd"].as_u64()
    };
    let guard = match &c.guard {
        None => "none".to_string(),
        Some(Ok(())) => "ok".to_string(),
        Some(Err(e)) => format!(
            "exit={} hwnd_match={}",
            e.kind.exit_code(),
            guard_hwnd(e) == Some(c.info.hwnd as u64)
        ),
    };
    let share = |r: &Option<Result<(usize, usize), BackendError>>| match r {
        None => "none".to_string(),
        Some(Ok((n, total))) => format!("{n}/{total}"),
        Some(Err(_)) => "err".to_string(),
    };
    println!(
        "FIXTURE ime_shot process={process} class={class} in_stack={} listed={:?} top_level={} visible={:?} see_through={:?} frame={:?} guard={guard} foreign={} foreign_after={} region={beside} composing={still_composing}",
        in_stack.is_some(),
        in_stack.map(|w| w.listed),
        c.top_level,
        c.visible,
        c.see_through,
        c.frame,
        share(&c.foreign),
        share(&foreign_after)
    );

    let visible = c
        .visible
        .unwrap_or_else(|| panic!("一覧に出ない覆う窓でも visible がある: {:?}", e.detail));
    assert!(
        c.see_through.is_some(),
        "一覧に出ない覆う窓でも see_through がある: {:?}",
        e.detail
    );
    let frame = c.frame.expect("覆う窓の枠の矩形");
    match &c.direct {
        Ok(Some(w)) => assert_eq!(
            w.rect, frame,
            "本番の装置で直接読んだ矩形が describe と一致する"
        ),
        other => panic!("本番の装置で覆う窓を直接読める: {other:?}"),
    }
    // 候補の窓は、打たなければ大きさが変わらない
    assert_eq!(
        Some(visible),
        frame.intersection(&f.client),
        "visible は覆う窓の枠と撮る矩形の重なり: frame={frame} client={}",
        f.client
    );

    // 本番の装置の重なりの一覧 (D-251)
    let stack = c.stack.as_ref().expect("本番の装置で重なりの一覧を読める");
    let me = in_stack.expect("候補の窓が、本番の装置の重なりの一覧にある");
    assert_eq!(
        me.listed, c.top_level,
        "listed は EnumWindows に出たかどうかと一致する"
    );
    assert_eq!(me.rect, frame, "一覧の矩形が describe の枠と一致する");
    assert!(
        stack.iter().is_sorted_by_key(|w| w.listed),
        "listed が偽の窓が、真の窓より先に並ぶ: {:x?}",
        stack
            .iter()
            .map(|w| (w.info.hwnd, w.listed))
            .collect::<Vec<_>>()
    );
    assert_no_repeated_hwnd(stack);
    // deny に書けば、候補の窓が見えている矩形を断る (D-251)
    let e = c
        .guard
        .as_ref()
        .expect("visible があれば判定している")
        .as_ref()
        .expect_err("deny に explorer.exe を書けば、候補の窓が見えている矩形は断る");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "機密の 7: {e}");
    assert_eq!(
        guard_hwnd(e),
        Some(c.info.hwnd as u64),
        "断る窓は候補の窓: {:?}",
        e.detail
    );
    assert_eq!(
        e.deny.as_ref().map(|d| d.rule),
        Some("deny.processes"),
        "当たった設定のキー: {e}"
    );
    // 候補の窓が残った回は、ここで隠れの 7 として落とす。下の画素の断言を先に見ると、取り消しの失敗を
    // 「候補の窓が写る前提」の崩れと読み違える
    after.expect("変換を消した後は、窓の全体が撮れる");
    // 前提: region だけの撮影に候補の窓が写る。取り消した後は同じ所がフィクスチャの塗りに戻る
    let counted = |r: &Option<Result<(usize, usize), BackendError>>, when: &str| match r {
        Some(Ok(v)) => *v,
        other => panic!("{when}、visible の下半分を撮れる: {other:?}"),
    };
    let (foreign, total) = counted(&c.foreign, "変換中に");
    let (left, left_total) = counted(&foreign_after, "変換を消した後に");
    assert!(
        foreign * 2 >= total,
        "region だけの撮影に候補の窓が写る前提: 変換中は塗りの色でない画素が半分以上 ({foreign}/{total})"
    );
    assert!(
        left * 20 <= left_total,
        "region だけの撮影に候補の窓が写る前提: 変換を消した後は塗りの色でない画素が 5% 以下 ({left}/{left_total})"
    );

    if let Some((r, result)) = &c.beside {
        if let Err(e) = result {
            panic!("visible を避けた region {r} は、変換を続けたまま撮れる: {e}");
        }
        assert!(
            still_composing,
            "region {r} を撮り直した時点で変換が続いている"
        );
    }
}

/// focus (D-050): 前面のプロセス (このテスト) が持つ、前面でないフィクスチャ B を `focus` で前面にしてからキーを送る。
/// A を前面にしてプロセスを前面プロセスにしておくので、B への `SetForegroundWindow` は OS の条件を満たす。
/// 実装置の `find_window` (フィクスチャ限定) と `set_foreground` の配線を通す。入力は B のクライアント領域だけ
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_focus_brings_second_fixture_to_front_before_keys() {
    let a = Fixture::open("focus-a");
    a.activate();
    let b = Fixture::open_at("focus-b", 700);
    // B を作ると B が前面になりうるので、A を前面に戻して「B は前面でない」状態を作る
    a.activate();
    assert!(
        a.is_foreground() && !b.is_foreground(),
        "A が前面で B は前面でない"
    );
    b.win.clear_events();
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 題名の一部で B を選ぶ (A も同じプロセス)。フィクスチャ限定の装置は B 以外を候補にしない
    let r = b
        .execute(&format!(
            r#"{{"type":"focus","process":"{exe_name}","title":"fixture focus-b"}},{{"type":"key","keys":"a"}}"#
        ))
        .expect("focus とキーの操作列");
    assert_eq!(r.executed, 2);
    assert_eq!(r.focused.len(), 1, "{:?}", r.focused);
    assert_eq!(r.focused[0].hwnd, b.win.hwnd());
    assert!(b.is_foreground(), "focus の後は B が前面");
    let ev = b.events_until(|e| e.iter().any(|x| matches!(x, FixtureEvent::KeyDown { .. })));
    assert!(
        ev.iter()
            .any(|e| matches!(e, FixtureEvent::KeyDown { vk: 0x41 })),
        "キーは B に届く: {ev:?}"
    );
    assert!(
        !a.win
            .events()
            .iter()
            .any(|e| matches!(e, FixtureEvent::KeyDown { .. })),
        "A には届かない"
    );
    // 既に前面なら何もしない。A (題名が違う) は B 限定の装置では見つからず 11
    let r = b.execute(&format!(
        r#"{{"type":"focus","process":"{exe_name}","title":"fixture focus-b"}}"#
    ));
    assert_eq!(r.expect("既に前面").executed, 1);
    let e = b
        .execute(&format!(
            r#"{{"type":"focus","process":"{exe_name}","title":"fixture focus-a"}}"#
        ))
        .unwrap_err();
    assert_eq!(e.kind.exit_code(), 11, "{e}");
    println!(
        "FIXTURE focus: B foreground={} after focus, key reached B",
        b.is_foreground()
    );
}

/// 入力の届く先の指定 (D-226): 前面と点の下が B のとき、別のアプリの名前の target と、同じプロセスの別の窓 A の hwnd の
/// target では、文字もクリックも 7 (`target_mismatch`) で断られて A にも B にも何も届かず、B の hwnd の target では B に届く。
/// 別の名前も方針で許可する (許可の外なら検証の 4 で止まり、ガードに届かない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_target_blocks_other_window_and_reaches_target() {
    const OTHER: &str = "ai-cu-other-app.exe";
    let a = Fixture::open("target-a");
    let b = Fixture::open_at("target-b", 700);
    b.activate();
    a.win.clear_events();
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    let policy = fixture_policy(b.client, |c| c.allow.processes.push(OTHER.into()));
    let p = b.at(100, 80);
    let type_a = r#"{"type":"type","text":"a"}"#.to_string();
    let click = format!(r#"{{"type":"click","x":{},"y":{}}}"#, p.x, p.y);
    let target = |process: &str, hwnd: Option<usize>| InputTarget {
        process: process.into(),
        hwnd: hwnd.map(|h| h as u64),
    };

    // (1) 別のアプリの名前 (2) 同じプロセスの別の窓 A の hwnd
    for (why, t) in [
        ("別のアプリ", target(OTHER, None)),
        ("別の窓", target(&exe_name, Some(a.win.hwnd()))),
    ] {
        for (actions, mouse) in [(&type_a, false), (&click, true)] {
            assert!(b.is_foreground(), "B が前面: {why}");
            let e = b
                .execute_target(&policy, t.clone(), actions)
                .expect_err("target に合わない窓には送らない");
            assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{why} {actions}: {e}");
            assert_eq!(
                e.reason,
                Some(reason::TARGET_MISMATCH),
                "{why} {actions}: {e}"
            );
            let d = e.detail.as_deref().expect("detail");
            assert_eq!(
                d["window"]["hwnd"].as_u64(),
                Some(b.win.hwnd() as u64),
                "{d}"
            );
            assert_eq!(d.get("point").is_some(), mouse, "{d}");
        }
    }
    // 遅れて届く入力も見落とさないよう、少し待ってから見る
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(a.win.events(), vec![], "A には何も届かない");
    assert_eq!(b.win.events(), vec![], "B には何も届かない");

    // (3) B の hwnd なら届く
    let r = b
        .execute_target(
            &policy,
            target(&exe_name, Some(b.win.hwnd())),
            &format!("{type_a},{click}"),
        )
        .expect("target に合う窓への入力");
    assert_eq!(r.executed, 2);
    let ev = b.events_until(|e| e.iter().any(|x| matches!(x, FixtureEvent::ButtonUp { .. })));
    assert!(
        ev.contains(&FixtureEvent::Char {
            unit: u16::from(b'a')
        }),
        "文字が B に届く: {ev:?}"
    );
    assert!(
        ev.contains(&FixtureEvent::ButtonDown {
            button: Button::Left,
            x: 100,
            y: 80
        }),
        "クリックが B に届く: {ev:?}"
    );
    assert_eq!(a.win.events(), vec![], "A には何も届かない");
    println!("FIXTURE target blocked=4 reached=2");
}

/// [focus, click] を繰り返す回数 (D-177。報告の確かめ方の案の 20 回に合わせた)
const FOCUS_CLICK_ROUNDS: usize = 20;
/// 回ごとに、B の記録に左の離しが出るのを待つ上限 (D-177)
const FOCUS_CLICK_WAIT: Duration = Duration::from_millis(300);

/// focus の直後の click (D-177): A を前面にしてから、1 回の run の [focus B, click B の中] を 20 回繰り返し、
/// 毎回 B に左の押下と離しがちょうど 1 つずつ届くこと、run が断らないことを確かめる。
/// 点は回ごとに 24 px ずつ右へずらす (フィクスチャのクラスは `CS_DBLCLKS` で、同じ点を短い間で続けて押すと
/// 2 回目が `DoubleClick` になり `ButtonDown` として記録されない。24 px は既定のダブルクリックの範囲より十分大きい)。
/// A への漏れは検査しない: フィクスチャ限定の装置は点の下の根が B でなければ送らず (`check_fixture_scope`)、
/// 2 つの窓も重ならないので構造上起きない。ループの後に click を外した対照の回を打ち、数える仕組みが
/// 「届かない」を見分けることを確かめる。限界は D-177 (同じプロセスの中の前面化だけ、窓を重ねない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_focus_then_click_reaches_fixture_each_time() {
    let a = Fixture::open("focus-click-a");
    a.activate();
    let b = Fixture::open_at("focus-click-b", 700);
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    let focus =
        format!(r#"{{"type":"focus","process":"{exe_name}","title":"fixture focus-click-b"}}"#);
    // 点 (px, py) での左の押下 (down = true) か離し (down = false) か
    fn is_left_at(e: &FixtureEvent, down: bool, px: i32, py: i32) -> bool {
        match e {
            FixtureEvent::ButtonDown {
                button: Button::Left,
                x,
                y,
            } if down => *x == px && *y == py,
            FixtureEvent::ButtonUp {
                button: Button::Left,
                x,
                y,
            } if !down => *x == px && *y == py,
            _ => false,
        }
    }
    let mut missing: Vec<usize> = Vec::new();
    let mut run_bad: Vec<(usize, String)> = Vec::new();
    for i in 0..FOCUS_CLICK_ROUNDS {
        let (cx, cy) = (40 + 24 * i as i32, 90);
        let p = b.at(cx, cy);
        a.activate();
        b.win.clear_events();
        let outcome = b.execute(&format!(
            r#"{focus},{{"type":"click","x":{},"y":{}}}"#,
            p.x, p.y
        ));
        let run = match &outcome {
            Ok(r) if r.executed == 2 && r.focused.first().map(|f| f.hwnd) == Some(b.win.hwnd()) => {
                "ok".to_string()
            }
            Ok(r) => format!("executed={} focused={:?}", r.executed, r.focused),
            Err(e) => format!("err exit={} {e}", e.kind.exit_code()),
        };
        if run != "ok" {
            run_bad.push((i, run.clone()));
        }
        let ev = b.events_within(FOCUS_CLICK_WAIT, |e| {
            e.iter().any(|x| is_left_at(x, false, cx, cy))
        });
        let down = ev.iter().filter(|e| is_left_at(e, true, cx, cy)).count();
        let up = ev.iter().filter(|e| is_left_at(e, false, cx, cy)).count();
        if down != 1 || up != 1 {
            missing.push(i);
        }
        println!("FIXTURE focus_click round={i} down={down} up={up} run={run}");
    }
    // 対照: click を外した [focus] だけの回では、同じ待ち方の後、点を問わず B に左の押下も離しも無い
    a.activate();
    b.win.clear_events();
    let r = b.execute(&focus).expect("対照の focus だけの操作列");
    assert_eq!(r.executed, 1, "対照の回");
    assert_eq!(
        r.focused.first().map(|f| f.hwnd),
        Some(b.win.hwnd()),
        "{:?}",
        r.focused
    );
    let ev = b.events_within(FOCUS_CLICK_WAIT, |e| {
        e.iter().any(|x| {
            matches!(
                x,
                FixtureEvent::ButtonUp {
                    button: Button::Left,
                    ..
                }
            )
        })
    });
    assert!(
        !ev.iter().any(|e| matches!(
            e,
            FixtureEvent::ButtonDown {
                button: Button::Left,
                ..
            } | FixtureEvent::ButtonUp {
                button: Button::Left,
                ..
            }
        )),
        "対照の回で B に左の押下か離しが記録された: {ev:?}"
    );
    let reached = (0..FOCUS_CLICK_ROUNDS)
        .filter(|i| !missing.contains(i) && !run_bad.iter().any(|(j, _)| j == i))
        .count();
    println!(
        "FIXTURE focus_click rounds={FOCUS_CLICK_ROUNDS} reached={reached} missing={missing:?} run_bad={run_bad:?}"
    );
    assert!(
        missing.is_empty(),
        "押下か離しが届かなかった回: {missing:?}"
    );
    assert!(run_bad.is_empty(), "run が ok でなかった回: {run_bad:?}");
}

/// 実装置の `post_close` と `window_presence` (D-062、D-096) の配線を通す。閉じるのはフィクスチャ B だけで、入力は送らず、
/// 前面 (A) も変えない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_posts_wm_close_to_background_fixture_only() {
    let a = Fixture::open("close-a");
    a.activate();
    let b = Fixture::open_at("close-b", 700);
    a.activate();
    assert!(
        a.is_foreground() && !b.is_foreground(),
        "A が前面で B は前面でない"
    );
    b.win.clear_events();
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // B 限定の装置では、A (題名が違う) は見つからず 12。何も置かない
    let e = b
        .execute(&format!(
            r#"{{"type":"close","process":"{exe_name}","title":"fixture close-a"}}"#
        ))
        .unwrap_err();
    assert_eq!(e.kind.exit_code(), 12, "{e}");
    assert!(window::is_top_level(a.win.hwnd()), "A は残る");
    let r = b
        .execute(&format!(
            r#"{{"type":"close","process":"{exe_name}","title":"fixture close-b"}}"#
        ))
        .expect("close");
    assert_eq!(r.executed, 1);
    assert_eq!(r.closed.len(), 1, "{:?}", r.closed);
    assert_eq!(r.closed[0].hwnd, b.win.hwnd());
    assert!(r.closed[0].gone, "B は WM_CLOSE で消える: {:?}", r.closed);
    assert!(!window::is_top_level(b.win.hwnd()), "B のハンドルは無効");
    assert!(a.is_foreground(), "前面は A のまま");
    assert!(
        b.win.events().is_empty(),
        "入力は送らない: {:?}",
        b.win.events()
    );
    assert!(!r.closed[0].hidden, "B は壊れたので隠れただけではない");
    // B はテストのプロセス自身の窓なので、窓が壊れてもプロセスは動いている (D-249)
    assert_eq!(r.closed[0].exited, Some(false), "{:?}", r.closed);
    assert_eq!(r.closed[0].exit_code, None, "{:?}", r.closed);
    println!("FIXTURE close: B gone, A still foreground");
}

/// 実機の無操作の読み (`GetLastInputInfo`) が `at_least_ms` 以上になるまで待つ (100 ms ごと、上限 15 秒)。
/// 上限を超えたら読んだ値を出して落とす。返すのは最後に読んだ値
fn wait_idle_at_least(at_least_ms: u64) -> u64 {
    let start = Instant::now();
    loop {
        let idle = input::idle_ms().expect("無操作の読み");
        if idle >= at_least_ms {
            return idle;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "IDLE_NOT_REACHED: 15 秒待っても無操作が {at_least_ms} ms に届かない (最後の読み {idle} ms)"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 同じ操作列で前面のフィクスチャに type した直後 (間の wait は `wait_ms`) に、そのフィクスチャを close する 1 回 (D-172)。
/// close は送り終えてから 200 ms 空けてから判定するので (D-174)、wait 0 でも判定は送り終えた時刻 + 余裕 (32 ms) より後になる。
/// `capture.min_idle_ms` は 3000。run の前に無操作が 3500 ms 以上になるまで待つ (最初の入力の前 3 秒 (capture.min_idle_ms) 以内の
/// 入力があると免除されない。本人の決定)。FIXTURE の行は判定の内側の値ではなく、run の直前と直後の無操作の読みで近似する。
/// 窓はテストのプロセス自身のものなので、close は窓が壊れた後にプロセスの終わりも待ち (D-249)、`run_ms` と
/// `idle_after_ms` にはその約 1 秒が乗る
fn close_after_own_type_round(name: &'static str, wait_ms: u64) {
    const MIN_IDLE_MS: u64 = 3000;
    let f = Fixture::open(name);
    f.activate();
    let idle_before = wait_idle_at_least(MIN_IDLE_MS + 500);
    // 前面でない対象は無操作の判定を飛ばすので、免除の経路を通らずに通るのを防ぐ
    assert!(
        f.is_foreground(),
        "NOT_FOREGROUND: 無操作を待つ間にフィクスチャが前面でなくなった"
    );
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    let wait = if wait_ms == 0 {
        String::new()
    } else {
        format!(r#"{{"type":"wait","ms":{wait_ms}}},"#)
    };
    // "abc" は文字ごとに束が分かれ、2 つ目以降の束の前の無操作の読みが実機の時刻で走る
    let actions = format!(
        r#"{{"type":"type","text":"abc"}},{wait}{{"type":"close","process":"{exe_name}","title":"fixture {name}"}}"#
    );
    let policy = fixture_policy(f.client, |c| c.capture.min_idle_ms = MIN_IDLE_MS);
    let started = Instant::now();
    let r = f.execute_with(&policy, &actions);
    let run_ms = started.elapsed().as_millis();
    let idle_after = input::idle_ms().expect("無操作の読み");
    let exit = match &r {
        Ok(_) => 0,
        Err(e) => e.kind.exit_code(),
    };
    let gone = r
        .as_ref()
        .ok()
        .and_then(|r| r.closed.first())
        .is_some_and(|c| c.gone);
    // 失敗の回も exit と値が残るように、断言の前に出す。idle_after_ms + 32 を wait_ms と比べるときは、プロセスの終わりを
    // 待つ約 1 秒 (D-249) を引く
    println!(
        "FIXTURE close_after_own_input wait_ms={wait_ms} exit={exit} gone={gone} run_ms={run_ms} idle_before_ms={idle_before} idle_after_ms={idle_after}"
    );
    let r = r.expect("同じ操作列の自分の入力の後の close は断られない (D-172)");
    assert_eq!(r.closed.len(), 1, "{:?}", r.closed);
    assert_eq!(r.closed[0].hwnd, f.win.hwnd());
    assert!(r.closed[0].gone, "WM_CLOSE で消える: {:?}", r.closed);
}

/// 同じ操作列の type の直後の close を、前面のフィクスチャに実機で通す (D-172)。close は送り終えた時刻から
/// `CLOSE_AFTER_OWN_INPUT_MS` (200 ms) 空けてから判定する (D-174) ので、wait 0 の run も wait 500 の run と同じく、
/// 送り終えてから余裕 (32 ms) を超えて判定し、余裕の前提 (自分の入力の時刻は送り終えた時刻 + 32 ms 以下) を実機の時刻で
/// 撃つ側になる。D-174 で失われたのは、送り終えてから余裕の内に判定する場面 (D-172 の「打った直後」) を実機で通すこと。
/// 入力は前面のフィクスチャにだけ送る
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_right_after_own_key_closes() {
    close_after_own_type_round("close-own-0", 0);
    close_after_own_type_round("close-own-500", 500);
}

/// 同じ操作列の type の直後の close が、まだ配られていない打鍵を追い越さないことを実機で確かめる (D-174)。
/// フィクスチャはキーの押下ごとに窓のスレッドを 40 ms 眠らせ (`set_keydown_delay`)、後の打鍵を入力の列に残す。
/// 見積もり: パスワード欄の判定 (フィクスチャのスレッドと同期する UIA) は操作の最初の束の前だけ (D-090) で、
/// "abc" の束は 0/20/40 ms に送られる。フィクスチャは a を 0〜40、b を 40〜80、c を 80〜120 ms で処理する。
/// close は送り終えてから 200 ms 空けるので WM_CLOSE は 240 ms 以降に置かれ、全部が届いてから閉じる。待ちが 0 なら
/// WM_CLOSE は 40 ms 台に置かれ、b の処理中に当たって (置かれたメッセージは入力より先に取り出される) c が消える
/// (この「待ちが 0 なら c が消える」は実機で確かめていない見積もり。`CLOSE_AFTER_OWN_INPUT_MS` を 0 にした対照で確かめる)。
/// 眠りが効いたことは、実際に眠った回数 (`keydown_sleeps`) が 3 以上で確かめる。
/// 準備は `close_after_own_type_round` と同じ (前面、無操作 3500 ms を待つ、`capture.min_idle_ms` 3000)。
/// 入力は前面のフィクスチャにだけ送る
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_after_own_type_delivers_all_keys() {
    const MIN_IDLE_MS: u64 = 3000;
    let name = "close-own-keys";
    let f = Fixture::open(name);
    f.activate();
    f.win.set_keydown_delay(Some(Duration::from_millis(40)));
    wait_idle_at_least(MIN_IDLE_MS + 500);
    // 前面でない対象は無操作の判定を飛ばすので、免除の経路を通らずに通るのを防ぐ
    assert!(
        f.is_foreground(),
        "NOT_FOREGROUND: 無操作を待つ間にフィクスチャが前面でなくなった"
    );
    f.win.clear_events();
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 間隔は既定 (20 ms)
    let actions = format!(
        r#"{{"type":"type","text":"abc"}},{{"type":"close","process":"{exe_name}","title":"fixture {name}"}}"#
    );
    let policy = fixture_policy(f.client, |c| c.capture.min_idle_ms = MIN_IDLE_MS);
    let started = Instant::now();
    let r = f.execute_with(&policy, &actions);
    let run_ms = started.elapsed().as_millis();
    let ev = f.win.events();
    let downs = ev
        .iter()
        .filter(|e| matches!(e, FixtureEvent::KeyDown { .. }))
        .count();
    let ups = ev
        .iter()
        .filter(|e| matches!(e, FixtureEvent::KeyUp { .. }))
        .count();
    let chars = String::from_utf16_lossy(&char_units(&ev));
    let sleeps = f.win.keydown_sleeps();
    let exit = match &r {
        Ok(_) => 0,
        Err(e) => e.kind.exit_code(),
    };
    // 失敗の回も exit と値が残るように、断言の前に出す
    println!(
        "FIXTURE close_after_own_type_keys exit={exit} downs={downs} ups={ups} chars={chars} sleeps={sleeps} run_ms={run_ms}"
    );
    let r = r.expect("同じ操作列の自分の入力の後の close は断られない (D-172)");
    assert_eq!(r.closed.len(), 1, "{:?}", r.closed);
    assert_eq!(r.closed[0].hwnd, f.win.hwnd());
    assert!(r.closed[0].gone, "WM_CLOSE で消える: {:?}", r.closed);
    assert_eq!(
        chars, "abc",
        "打った字が全部届いてから閉じる (D-174): {ev:?}"
    );
    assert!(
        downs >= 3 && downs == ups,
        "押下と離しがそろってから閉じる (D-174): downs={downs} ups={ups} {ev:?}"
    );
    // 打鍵が消えた回 (対照で待ちを 0 にした回など) は眠りも減るので、字と数の断言の後に置く。
    // ここで落ちるのは、全部届いたのに眠りが効いていない (追い越しの場面を作れていない) 回だけ
    assert!(
        sleeps >= 3,
        "押下ごとに眠りが効いている (眠らなければ追い越しの場面を作れていない): sleeps={sleeps}"
    );
}

/// `window::presence_of` の 3 状態を実機の窓で見る (D-096)。見える窓は `Visible`、隠した窓は `Hidden`、隠れたまま
/// 違う pid では `Destroyed` (pid を可視より先に見る)、壊した後は `Destroyed`。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_window_presence_reports_visible_hidden_destroyed() {
    let f = Fixture::open("presence");
    let hwnd = f.win.hwnd();
    let pid = std::process::id();
    assert_eq!(window::presence_of(hwnd, pid), WindowPresence::Visible);
    f.win.hide();
    assert!(!f.win.is_visible(), "SW_HIDE で隠れる");
    assert_eq!(window::presence_of(hwnd, pid), WindowPresence::Hidden);
    assert_eq!(
        window::presence_of(hwnd, pid.wrapping_add(1)),
        WindowPresence::Destroyed,
        "隠れた窓でも pid が違えば再利用とみなす"
    );
    drop(f);
    assert_eq!(window::presence_of(hwnd, pid), WindowPresence::Destroyed);
    println!("FIXTURE presence: visible -> hidden -> destroyed");
}

/// WM_CLOSE で壊れず隠れるだけのフィクスチャ (トレイに入るアプリを模す) を `close` すると、`gone: true` と
/// `hidden: true` が返り、ハンドルは有効なまま見えなくなる (D-096)。閉じるのは B だけで、入力は送らず、
/// 前面 (A) も変えない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_reports_hidden_for_hide_on_close_fixture() {
    let a = Fixture::open("close-hide-a");
    a.activate();
    let b = Fixture::open_at("close-hide-b", 700);
    b.win.set_hide_on_close(true);
    a.activate();
    assert!(
        a.is_foreground() && !b.is_foreground(),
        "A が前面で B は前面でない"
    );
    b.win.clear_events();
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    let start = Instant::now();
    let r = b
        .execute(&format!(
            r#"{{"type":"close","process":"{exe_name}","title":"fixture close-hide-b"}}"#
        ))
        .expect("close");
    let elapsed_ms = start.elapsed().as_millis();
    assert_eq!(r.executed, 1);
    assert_eq!(r.closed.len(), 1, "{:?}", r.closed);
    assert_eq!(r.closed[0].hwnd, b.win.hwnd());
    assert!(r.closed[0].gone, "B は見えなくなる: {:?}", r.closed);
    assert!(r.closed[0].hidden, "B は隠れただけ: {:?}", r.closed);
    assert!(
        window::is_top_level(b.win.hwnd()),
        "B のハンドルは有効なまま"
    );
    assert!(!b.win.is_visible(), "B は見えない");
    assert!(a.is_foreground(), "前面は A のまま");
    assert!(
        b.win.events().is_empty(),
        "入力は送らない: {:?}",
        b.win.events()
    );
    println!("FIXTURE close hidden elapsed_ms={elapsed_ms}");
}

/// 窓のスレッドが眠っている間に `close` すると、残った窓が応答しないこと (`responding: false`) と、処理の途中かもしれない
/// ことを伝える `note` が返り、置いた WM_CLOSE は眠りが明けてから処理されて窓が閉じる (D-234)。眠りは `close` の待ち
/// (約 1 秒) と問い合わせの上限 (100 ミリ秒) より十分に長くし、戻った時点でまだ眠っていること (明けていれば空振り) も
/// 見る。閉じるのは B だけで、入力は送らず、前面 (A) も変えない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_reports_not_responding_while_window_thread_sleeps() {
    let a = Fixture::open("close-stall-a");
    a.activate();
    let b = Fixture::open_at("close-stall-b", 700);
    a.activate();
    assert!(
        a.is_foreground() && !b.is_foreground(),
        "A が前面で B は前面でない"
    );
    b.win.clear_events();
    let exe_name = test_exe_name();
    assert!(
        b.win.stall(Duration::from_millis(4000)),
        "close の前に眠りの印が立たない"
    );
    let start = Instant::now();
    let r = b.execute(&format!(
        r#"{{"type":"close","process":"{exe_name}","title":"fixture close-stall-b"}}"#
    ));
    let elapsed_ms = start.elapsed().as_millis();
    let stalled_after = b.win.is_stalled();
    println!("FIXTURE close stalled elapsed_ms={elapsed_ms} stalled_after={stalled_after}");
    let r = r.expect("眠っている窓への close も成功で返る");
    assert!(
        elapsed_ms < 3000,
        "眠っている窓に待たされた: {elapsed_ms} ms"
    );
    assert!(
        stalled_after,
        "close の間に眠りが明けた (空振り): {elapsed_ms} ms"
    );
    assert_eq!(r.executed, 1);
    assert_eq!(r.closed.len(), 1, "{:?}", r.closed);
    let closed = &r.closed[0];
    assert_eq!(closed.hwnd, b.win.hwnd());
    assert!(!closed.gone, "眠っている間は残る: {closed:?}");
    assert!(!closed.hidden, "{closed:?}");
    assert_eq!(closed.responding, Some(false), "{closed:?}");
    let note = closed.note.expect("応答しない窓には note が出る");
    assert!(note.contains("処理している途中"), "{note}");
    // 置いた WM_CLOSE は、眠りが明けた後で処理される
    assert!(
        wait_until(Duration::from_secs(10), || {
            window::presence_of(b.win.hwnd(), std::process::id()) == WindowPresence::Destroyed
        }),
        "眠りが明けても B が閉じない"
    );
    assert!(a.is_foreground(), "前面は A のまま");
    assert!(
        b.win.events().is_empty(),
        "入力は送らない: {:?}",
        b.win.events()
    );
    println!("FIXTURE close responding: responding=false while stalled, closed after wake");
}

/// OS が固まったと見る窓 (`IsHungAppWindow` が真。約 5 秒汲まない) でも、応答の問い合わせは「分からない」ではなく
/// 「応答しない」を返す (D-234)。`SMTO_ABORTIFHUNG` を付けると、待たずに失敗して `GetLastError` も 0 のままなので落ちる。
/// 問い合わせは読むだけで、入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_responding_is_false_for_hung_window() {
    let f = Fixture::open("responding-hung");
    let hwnd = f.win.hwnd();
    assert_eq!(window::responding(hwnd), Some(true), "眠る前は応答する");
    assert!(f.win.stall(Duration::from_secs(9)), "眠りの印が立たない");
    assert!(
        wait_until(Duration::from_secs(8), || f.win.is_hung()),
        "8 秒待っても OS が固まったと見ない"
    );
    let answer = window::responding(hwnd);
    let (hung_after, stalled_after) = (f.win.is_hung(), f.win.is_stalled());
    println!(
        "FIXTURE responding hung answer={answer:?} hung_after={hung_after} stalled_after={stalled_after}"
    );
    assert!(
        hung_after && stalled_after,
        "問い合わせの間に眠りが明けた (空振り)"
    );
    assert_eq!(answer, Some(false));
}

/// 応答の見張りの実機テスト (D-245) のしきい値
const WATCH_THRESHOLD_MS: u64 = 60;
/// 眠りを測る操作列の `wait` の長さ
const WATCH_WAIT_MS: u64 = 1500;
/// 実行を始めてから窓のスレッドを眠らせるまで
const WATCH_STALL_AFTER: Duration = Duration::from_millis(300);
/// 眠らせる長さ
const WATCH_STALL: Duration = Duration::from_millis(500);

/// `f` の窓を見張りながら、`wait` を `wait_ms` だけ行う (D-245)。入力は送らない
fn watch_while_waiting(f: &Fixture, wait_ms: u64) -> (RunReport, WatchReport) {
    let mut report = f
        .execute_watch(
            WatchResponding {
                process: test_exe_name(),
                hwnd: Some(f.win.hwnd() as u64),
                threshold_ms: WATCH_THRESHOLD_MS,
            },
            &format!(r#"{{"type":"wait","ms":{wait_ms}}}"#),
        )
        .expect("待ちだけの操作列");
    let watch = report.watch_responding.take().expect("見張りの結果");
    assert_eq!(watch.hwnd, f.win.hwnd());
    assert_eq!(watch.threshold_ms, WATCH_THRESHOLD_MS);
    (report, watch)
}

/// 操作列の途中で窓のスレッドが 500 ms 眠ると、`watch_responding` がその区間を 1 つにつないで返す (D-245)。
/// 1 回の問い合わせの上限 (100 ms) より長い眠りなので、時間切れをつながなければ長さが足りない。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_watch_responding_measures_stall() {
    let f = Fixture::open("watch-stall");
    let s = f.win.staller();
    let stalling = std::thread::spawn(move || {
        std::thread::sleep(WATCH_STALL_AFTER);
        s.stall(WATCH_STALL)
    });
    let (report, watch) = watch_while_waiting(&f, WATCH_WAIT_MS);
    let stall_set = stalling.join().expect("眠らせるスレッド");
    let o = &watch.outcome;
    println!(
        "FIXTURE watch stall stall_set={stall_set} elapsed_ms={} {o:?}",
        report.elapsed_ms
    );
    assert!(stall_set, "眠りを置けなかった (空振り)");
    let measured = o
        .unresponsive
        .iter()
        .filter(|g| g.at_ms >= 200 && (400..=900).contains(&g.duration_ms) && g.recovered)
        .count();
    assert_eq!(measured, 1, "眠りの区間がちょうど 1 つ: {o:?}");
    assert_eq!(o.lost_at_ms, None, "{o:?}");
    assert!(o.probes >= 20, "{o:?}");
}

/// 眠らせなければ問い合わせに答えが返って最後まで見張り、眠ったまま操作列が終わると `recovered: false` の区間を返して
/// 眠りの明けるのを待たない (D-245)。眠らせない側の区間の数は PC の負荷で揺れるので、印字だけする。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_watch_responding_open_gap_and_quiet_window() {
    const WAIT_MS: u64 = 500;
    let f = Fixture::open("watch-open");

    // (a) 眠らせない
    let (report, watch) = watch_while_waiting(&f, WAIT_MS);
    let o = &watch.outcome;
    println!(
        "FIXTURE watch quiet gaps={} elapsed_ms={} {o:?}",
        o.unresponsive.len(),
        report.elapsed_ms
    );
    assert!(o.probes > 0, "測れていない: {o:?}");
    assert!(o.watched_ms >= WAIT_MS, "{o:?}");
    assert_eq!(o.lost_at_ms, None, "{o:?}");

    // (b) 操作列の終わりより長く眠らせる
    assert!(
        f.win.stall(Duration::from_millis(2500)),
        "実行の前に眠りの印が立たない"
    );
    let (report, watch) = watch_while_waiting(&f, WAIT_MS);
    let stalled_after = f.win.is_stalled();
    let o = &watch.outcome;
    println!(
        "FIXTURE watch open stalled_after={stalled_after} elapsed_ms={} {o:?}",
        report.elapsed_ms
    );
    assert!(stalled_after, "眠りの明けるのを待って返った");
    let open = o.unresponsive.iter().filter(|g| !g.recovered).count();
    assert_eq!(open, 1, "返らないまま終わった区間が 1 つ: {o:?}");
    assert_eq!(o.lost_at_ms, None, "{o:?}");
}

/// 本物の OS のダイアログ (自プロセスの MessageBox) を `close` する (D-232)。はい+いいえ の箱は残って `note` に理由と次の手が
/// 出て、OK+キャンセル の箱は閉じて `note` が出ない。残った箱はメッセージを汲んでいるので `responding` は真、閉じた箱には
/// 出ない (D-234)。入力は送らないので `Watchdog::arm` は呼ばない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_reports_note_for_dialog_without_cancel() {
    let _watchdog = Watchdog::start("close-dialog");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    // 箱より先に置き、テストの終わりまで持つ (D-094)
    let _frame = start_frame(Frame::Show);

    let (mut yes_no, closed) = close_dialog("close-dialog-yesno", DialogButtons::YesNo);
    assert!(!closed.gone, "はい+いいえ は残る: {closed:?}");
    assert!(!closed.hidden, "{closed:?}");
    assert_eq!(
        closed.responding,
        Some(true),
        "開いたままの箱はメッセージを汲む: {closed:?}"
    );
    let note = closed.note.expect("残ったダイアログには note が出る");
    assert!(note.contains("close では閉じない"), "{note}");
    assert_eq!(yes_no.wait_result(Duration::ZERO), None, "箱は開いたまま");
    let hwnd = yes_no.hwnd();
    drop(yes_no);
    assert_eq!(
        window::presence_of(hwnd, std::process::id()),
        WindowPresence::Destroyed,
        "drop で箱を片付ける"
    );

    let (mut ok_cancel, closed) = close_dialog("close-dialog-okcancel", DialogButtons::OkCancel);
    assert!(closed.gone, "OK+キャンセル は閉じる: {closed:?}");
    assert_eq!(closed.note, None, "{closed:?}");
    assert_eq!(closed.responding, None, "消えた箱には出ない: {closed:?}");
    assert_eq!(
        ok_cancel.wait_result(Duration::from_secs(2)),
        Some(2),
        "戻り値は IDCANCEL"
    );
    println!("FIXTURE close dialog: yesno stays with note, okcancel gone");
}

/// `buttons` の箱を開き、箱だけに限った装置で `close` を 1 回実行して、箱と `closed[0]` を返す (D-232)
fn close_dialog(name: &str, buttons: DialogButtons) -> (FixtureDialog, CloseInfo) {
    let title = format!("ai-cu fixture {name} {}", std::process::id());
    let dialog = FixtureDialog::open(&title, buttons).expect("箱を開けない");
    let hwnd = dialog.hwnd();
    let closed = only_closed(close_in_scope(name, hwnd), hwnd);
    (dialog, closed)
}

/// 題名が `ai-cu fixture {name} …` の窓 `hwnd` を、その窓だけに限った装置で `close` する
fn close_in_scope(name: &str, hwnd: usize) -> Result<RunReport, AppError> {
    let exe_name = test_exe_name();
    execute_on_window(
        name,
        hwnd,
        &format!(r#"{{"type":"close","process":"{exe_name}","title":"fixture {name}"}}"#),
    )
}

/// 操作 1 つ `action` を、窓 `hwnd` だけに限った装置で実行する (`Fixture` を通さずに開いた窓用。OS のダイアログの箱
/// (D-232) と、子のプロセスの窓 (D-249、D-252) が使う)
fn execute_on_window(name: &str, hwnd: usize, action: &str) -> Result<RunReport, AppError> {
    let rect = window::describe(hwnd)
        .and_then(|w| w.rect)
        .expect("対象の窓の矩形");
    println!("fixture {name}: hwnd={hwnd:#x} rect={rect}");
    let script =
        Script::from_json(&format!(r#"{{"version":1,"actions":[{action}]}}"#)).expect("操作列");
    execute_in_scope(
        FixtureScope { hwnd, rect },
        &fixture_policy(rect, |_| {}),
        &script,
    )
}

/// `close` 1 つの実行が成功し、閉じた窓が `hwnd` だけだったことを確かめて `closed[0]` を返す
fn only_closed(r: Result<RunReport, AppError>, hwnd: usize) -> CloseInfo {
    let mut r = r.expect("close");
    assert_eq!(r.executed, 1);
    assert_eq!(r.closed.len(), 1, "{:?}", r.closed);
    let closed = r.closed.remove(0);
    assert_eq!(closed.hwnd, hwnd);
    closed
}

// ---- 別のプロセスの窓の close (D-249) と end_session (D-252) ----
//
// フィクスチャの窓はテストのプロセス自身のものなので、終わったときの値を見られず、サインアウトの知らせも送れない。
// テストの実行ファイルが自分をもう 1 つ起こし (`ChildWindow`)、子 (`fixture_child_window_process`) が窓を出す。

/// 子への指示を渡す環境変数。中身は `題名|終了コード|終わる前に眠るミリ秒` (`parse_child_spec`)
const FIXTURE_CHILD_ENV: &str = "AI_CU_FIXTURE_CHILD";
/// サインアウトの問い合わせへの返事を子に渡す環境変数 (`agree` か `refuse`。D-252)。あれば、子は隠れた窓をもう 1 枚開き、
/// その窓だけがこの返事をする
const FIXTURE_CHILD_SESSION_ENV: &str = "AI_CU_FIXTURE_CHILD_SESSION";
/// 子が窓のハンドルを親に知らせる印 (後に 10 進。`child_number_in`)
const CHILD_HWND_MARK: &str = "CHILD_HWND=";
/// 子が、隠れた窓の受けた `WM_ENDSESSION` の wParam を親に知らせる印 (後に 10 進。最初の 1 通だけ。D-252)
const CHILD_END_SESSION_MARK: &str = "CHILD_END_SESSION=";
/// 子の見張り。過ぎたら終了コード `CHILD_LIMIT_EXIT` で終わる (親が先に落ちても、最前面の窓を残さない)
const CHILD_LIMIT: Duration = Duration::from_secs(20);
const CHILD_LIMIT_EXIT: i32 = 99;
/// 親が子の窓のハンドルの知らせを待つ上限
const CHILD_READY_LIMIT: Duration = Duration::from_secs(10);
/// 親が、実行の後に、隠れた窓の受けた `WM_ENDSESSION` の知らせを待つ上限 (D-252)
const CHILD_END_SESSION_LIMIT: Duration = Duration::from_secs(2);

/// `FIXTURE_CHILD_ENV` の中身を (題名, 終了コード, 終わる前に眠るミリ秒) に読む
fn parse_child_spec(spec: &str) -> Option<(&str, u32, u64)> {
    let [title, exit_code, linger_ms]: [&str; 3] =
        spec.split('|').collect::<Vec<_>>().try_into().ok()?;
    Some((title, exit_code.parse().ok()?, linger_ms.parse().ok()?))
}

/// `FIXTURE_CHILD_SESSION_ENV` の中身を、問い合わせに同意するかに読む (D-252)
fn parse_child_session(answer: &str) -> Option<bool> {
    match answer {
        "agree" => Some(true),
        "refuse" => Some(false),
        _ => None,
    }
}

/// 子の標準出力の 1 行から、印 `mark` の後の数を読む。libtest が同じ行の頭に `test <名前> ... ` を書くので、行の途中も探す
fn child_number_in(mark: &str, line: &str) -> Option<usize> {
    let (_, number) = line.split_once(mark)?;
    number.trim_end().parse().ok()
}

/// 子への指示と、子の知らせの行の読み (D-249、D-252)。窓もプロセスも作らないので、既定の `cargo test` で走る
#[test]
fn child_spec_and_lines_are_read() {
    let child_hwnd_in = |line| child_number_in(CHILD_HWND_MARK, line);
    assert_eq!(
        parse_child_spec("ai-cu fixture x 12|3221225477|300"),
        Some(("ai-cu fixture x 12", 3_221_225_477, 300))
    );
    for bad in ["", "x|0", "x|-1|0", "x|0|0|0"] {
        assert_eq!(parse_child_spec(bad), None, "{bad:?}");
    }
    assert_eq!(
        child_hwnd_in("test fixture_child_window_process ... CHILD_HWND=1234\r"),
        Some(1234)
    );
    assert_eq!(child_hwnd_in("CHILD_HWND=1234"), Some(1234));
    assert_eq!(child_hwnd_in("running 1 test"), None);
    assert_eq!(child_hwnd_in("CHILD_HWND="), None);
    assert_eq!(
        child_number_in(CHILD_END_SESSION_MARK, "CHILD_END_SESSION=0\r"),
        Some(0)
    );
    assert_eq!(child_hwnd_in("CHILD_END_SESSION=1"), None);
    assert_eq!(parse_child_session("agree"), Some(true));
    assert_eq!(parse_child_session("refuse"), Some(false));
    assert_eq!(parse_child_session(""), None);
}

/// 子のプロセスの入口 (D-249)。`ChildWindow` が `FIXTURE_CHILD_ENV` を付けて起こしたときだけ、窓を 1 枚出して
/// ハンドルを知らせ、窓が閉じられたら指示の終了コードで終わる。無ければ何もせずに通る (`--ignored` でテストとしても
/// 呼ばれる)。`FIXTURE_CHILD_SESSION_ENV` もあれば、サインアウトの知らせに答える隠れた窓をもう 1 枚開く (D-252)。
/// 入力は送らない。製品の入力の錠 (D-244) は取らず、錠を取る `Watchdog` も使わない (親が持っている)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_child_window_process() {
    let Ok(spec) = std::env::var(FIXTURE_CHILD_ENV) else {
        println!("FIXTURE child skipped ({FIXTURE_CHILD_ENV} なし)");
        return;
    };
    std::thread::spawn(|| {
        std::thread::sleep(CHILD_LIMIT);
        eprintln!("FIXTURE child: {CHILD_LIMIT:?} を超えたので終わる");
        std::process::exit(CHILD_LIMIT_EXIT);
    });
    let (title, exit_code, linger_ms) =
        parse_child_spec(&spec).expect("子への指示は 題名|終了コード|ミリ秒");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    let primary = screen::primary_screen().expect("主モニタ");
    let rect = Rect::new(primary.w as i32 / 4, primary.h as i32 / 4, 640, 400);
    let linger = Duration::from_millis(linger_ms);
    let win = FixtureWindow::open(rect, title).expect("子の窓を開けない");
    let hidden = std::env::var(FIXTURE_CHILD_SESSION_ENV).ok().map(|answer| {
        let agree = parse_child_session(&answer).expect("返事は agree か refuse");
        let hidden =
            FixtureWindow::open(rect, &format!("{title} hidden")).expect("子の 2 枚目を開けない");
        hidden.hide();
        assert!(!hidden.is_visible(), "子の 2 枚目が隠れない");
        hidden.set_end_session(Some(EndSessionPlan {
            agree,
            exit: Some((linger, exit_code)),
        }));
        hidden
    });
    // 親はこの行を読むとすぐ送り始めるので、隠れた窓の支度を終えてから出す
    println!("{CHILD_HWND_MARK}{}", win.hwnd());
    let mut reported = false;
    while window::presence_of(win.hwnd(), std::process::id()) != WindowPresence::Destroyed {
        if !reported && let Some(wparam) = hidden.as_ref().and_then(first_end_session) {
            println!("{CHILD_END_SESSION_MARK}{wparam}");
            reported = true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(linger);
    std::process::exit(exit_code as i32);
}

/// 窓が最初に受けた `WM_ENDSESSION` の wParam (0 は「終わらない」。D-252)
fn first_end_session(w: &FixtureWindow) -> Option<usize> {
    w.end_session_seen()
        .into_iter()
        .find(|(msg, _)| *msg == FIXTURE_WM_ENDSESSION)
        .map(|(_, wparam)| wparam)
}

/// 自分で起こした子 (`fixture_child_window_process`) と、その窓 (D-249)。起こす前に製品の入力の錠を取っておくこと
/// (`Watchdog::start`)。drop で、子がまだ動いていれば終わらせて待つ
struct ChildWindow {
    child: Child,
    hwnd: usize,
    /// 子の標準出力の行
    lines: mpsc::Receiver<String>,
}

impl ChildWindow {
    /// `session` は、サインアウトの問い合わせに隠れた窓が返す返事 (`FIXTURE_CHILD_SESSION_ENV`。D-252)。None なら隠れた
    /// 窓を開かない
    fn open(title: &str, exit_code: u32, linger_ms: u64, session: Option<&str>) -> ChildWindow {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "fixture_child_window_process",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(
                FIXTURE_CHILD_ENV,
                format!("{title}|{exit_code}|{linger_ms}"),
            )
            .envs(session.map(|answer| (FIXTURE_CHILD_SESSION_ENV, answer)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("子を起こせない");
        let stdout = child.stdout.take().expect("子の標準出力");
        let (tx, lines) = mpsc::channel::<String>();
        // 知らせが届かずに落ちても drop が子を片付けるよう、待つ前に組む
        let mut opened = ChildWindow {
            child,
            hwnd: 0,
            lines,
        };
        // 知らせの後も終わりまで読む (読み手を閉じると、子の書き込みが失敗する)
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        opened.hwnd = opened
            .wait_number(CHILD_HWND_MARK, CHILD_READY_LIMIT)
            .expect("子の窓のハンドル");
        opened
    }

    /// 子の標準出力に印 `mark` と数の行が出るのを `limit` まで待つ。出なければ、読んだ行を添えた文を返す
    fn wait_number(&self, mark: &str, limit: Duration) -> Result<usize, String> {
        let start = Instant::now();
        let mut seen = Vec::new();
        loop {
            match self
                .lines
                .recv_timeout(limit.saturating_sub(start.elapsed()))
            {
                Ok(line) => {
                    if let Some(number) = child_number_in(mark, &line) {
                        return Ok(number);
                    }
                    seen.push(line);
                }
                Err(e) => return Err(format!("{mark} が届かない ({e})。子の標準出力: {seen:?}")),
            }
        }
    }
}

impl Drop for ChildWindow {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// 別のプロセスの窓を `close` すると、プロセスが終わったか (`exited`) と終了コード (`exit_code`) が返る (D-249)。
/// 窓が消えるのと同じ頃に 0 で終わる子、300 ms 後に落ちた形の値で終わる子、`close` の上限 (1 秒) を過ぎても動いている子の
/// 3 つを順に起こす。閉じるのは自分で起こした子の窓だけで、入力は送らないので `Watchdog::arm` は呼ばない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_close_reports_exit_code_of_child_process() {
    let _watchdog = Watchdog::start("close-exit-code");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    // 子の窓より先に置き、テストの終わりまで持つ (D-094)
    let _frame = start_frame(Frame::Show);

    let (closed, _) = close_child(0, 0);
    assert_eq!(closed.exited, Some(true), "{closed:?}");
    assert_eq!(closed.exit_code, Some(0), "{closed:?}");

    // 0xC0000005。符号なしの数で返る
    let (closed, _) = close_child(3_221_225_477, 300);
    assert_eq!(closed.exited, Some(true), "{closed:?}");
    assert_eq!(closed.exit_code, Some(3_221_225_477), "{closed:?}");

    let (closed, elapsed_ms) = close_child(7, 3000);
    assert_eq!(closed.exited, Some(false), "{closed:?}");
    assert_eq!(closed.exit_code, None, "{closed:?}");
    assert!(
        elapsed_ms < 3000,
        "子が終わるまで待った (上限は 1 秒): {elapsed_ms} ms"
    );
}

/// 窓が消えてから `linger_ms` 後に `exit_code` で終わる子を起こして窓を 1 回 `close` し、`closed[0]` と `close` の長さ
/// (ミリ秒) を返す (D-249)。窓が壊れたことはここで確かめる
fn close_child(exit_code: u32, linger_ms: u64) -> (CloseInfo, u128) {
    let name = format!("close-exit-{exit_code}");
    let title = format!("ai-cu fixture {name} {}", std::process::id());
    let child = ChildWindow::open(&title, exit_code, linger_ms, None);
    let start = Instant::now();
    let r = close_in_scope(&name, child.hwnd);
    let elapsed_ms = start.elapsed().as_millis();
    // 失敗の回も値が残るように、断言の前に出す
    let seen = r.as_ref().ok().and_then(|r| r.closed.first());
    println!(
        "FIXTURE close exit code={exit_code} linger_ms={linger_ms} elapsed_ms={elapsed_ms} exited={:?} exit_code={:?}",
        seen.and_then(|c| c.exited),
        seen.and_then(|c| c.exit_code)
    );
    let closed = only_closed(r, child.hwnd);
    assert!(closed.gone && !closed.hidden, "子の窓は壊れる: {closed:?}");
    (closed, elapsed_ms)
}

/// 子の見える窓を名指して `end_session` を送ると、同じ子の隠れた窓にも届き、返事と、プロセスの終わりが返る (D-252)。
/// 知らせの処理の中で 300 ms かけて 7 で終わる子、同じ指示で起こし直して取り消し (`cancel`) を送る子、隠れた窓が拒む子の
/// 3 つを順に起こす。見える窓は既定の処理のまま (同意して、終わらない)。送るのは自分で起こした子の窓だけで、入力は
/// 送らないので `Watchdog::arm` は呼ばない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_end_session_reaches_hidden_window_and_reports_exit() {
    let _watchdog = Watchdog::start("end-session");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    // 子の窓より先に置き、テストの終わりまで持つ (D-094)
    let _frame = start_frame(Frame::Show);

    let (info, _) = end_session_child("agree", false);
    assert_eq!(info.agreed, Some(true), "{info:?}");
    assert_eq!(info.told, Some(Told::Ending), "{info:?}");
    assert!(info.windows.len() >= 2, "隠れた窓にも送る: {info:?}");
    // `end_ms` の無い `gone` は、送る前に無くなっていた別の窓
    assert!(
        info.windows
            .iter()
            .any(|w| w.end == Some(EndResult::Gone) && w.end_ms >= Some(CHILD_EXIT_DELAY_MS)),
        "知らせの処理の中で終わった窓: {info:?}"
    );
    assert_eq!(info.exited, Some(true), "{info:?}");
    assert_eq!(info.exit_code, Some(CHILD_EXIT_CODE), "{info:?}");
    assert!(info.exit_ms >= Some(CHILD_EXIT_DELAY_MS), "{info:?}");

    let (info, child_end) = end_session_child("agree", true);
    assert_eq!(info.told, Some(Told::Cancelled), "{info:?}");
    assert_eq!(info.exited, Some(false), "{info:?}");
    assert_eq!(child_end, Ok(0), "隠れた窓に「終わらない」が届く");

    let (info, child_end) = end_session_child("refuse", false);
    assert_eq!(info.agreed, Some(false), "{info:?}");
    assert_eq!(info.told, Some(Told::Cancelled), "{info:?}");
    assert_eq!(info.exited, Some(false), "{info:?}");
    assert_eq!(child_end, Ok(0), "拒んだ窓に「終わらない」が届く");
}

/// 「終わる」の知らせを受けた子が、その処理の中で眠る長さと、終わるときの終了コード (D-252)
const CHILD_EXIT_DELAY_MS: u64 = 300;
const CHILD_EXIT_CODE: u32 = 7;

/// 隠れた窓が問い合わせに `session` (`agree` か `refuse`) と答える子を起こし、見える窓を名指して `end_session` を 1 回
/// 送る。返すのは `end_session[0]` と、隠れた窓が受けた `WM_ENDSESSION` の wParam (D-252)
fn end_session_child(session: &str, cancel: bool) -> (EndSessionInfo, Result<usize, String>) {
    let name = format!("end-session-{session}");
    let title = format!("ai-cu fixture {name} {}", std::process::id());
    let child = ChildWindow::open(&title, CHILD_EXIT_CODE, CHILD_EXIT_DELAY_MS, Some(session));
    let (exe_name, hwnd) = (test_exe_name(), child.hwnd);
    let start = Instant::now();
    let r = execute_on_window(
        &name,
        hwnd,
        &format!(
            r#"{{"type":"end_session","process":"{exe_name}","hwnd":{hwnd},"cancel":{cancel}}}"#
        ),
    );
    let elapsed_ms = start.elapsed().as_millis();
    let child_end = child.wait_number(CHILD_END_SESSION_MARK, CHILD_END_SESSION_LIMIT);
    // 失敗の回も値が残るように、断言の前に出す
    println!(
        "FIXTURE end_session session={session} cancel={cancel} elapsed_ms={elapsed_ms} child_end={child_end:?} result={:?}",
        r.as_ref().ok().and_then(|r| r.end_session.first())
    );
    let mut r = r.expect("end_session");
    assert_eq!(r.executed, 1);
    assert_eq!(r.end_session.len(), 1, "{:?}", r.end_session);
    (r.end_session.remove(0), child_end)
}

/// 自プロセスのテストの実行ファイルの名前 (`close` と `resize` などの `process` に渡す。D-150)
fn test_exe_name() -> String {
    let exe = std::env::current_exe().unwrap();
    exe.file_name().unwrap().to_string_lossy().into_owned()
}

/// `resize` の操作 1 つの JSON (D-150)。`extra` は `,"area":"frame"` のような追いの欄 (空でよい)
fn resize_action(name: &str, width: u32, height: u32, extra: &str) -> String {
    let exe_name = test_exe_name();
    format!(
        r#"{{"type":"resize","process":"{exe_name}","title":"fixture {name}","width":{width},"height":{height}{extra}}}"#
    )
}

/// 実装置の `window_geometry` と `set_window_size` (D-150) の配線を通す。フィクスチャ (640x400) の中身を 500x300 に、
/// 続けて外枠を 520x320 にし、どちらも狙いに届いて (`exact`)、窓の左上が動かず、前面が変わらないことを見る。
/// 入力は送らない (SetWindowPos に要求を置くだけ)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_resize_changes_fixture_size_keeping_top_left() {
    let f = Fixture::open("resize-size");
    let before = f.win.window_rect().expect("窓の矩形");
    let fg_before = window::foreground_hwnd();
    let r = f
        .execute(&resize_action("resize-size", 500, 300, ""))
        .expect("中身の resize");
    assert_eq!(r.executed, 1);
    assert_eq!(r.resized.len(), 1, "{:?}", r.resized);
    let info = &r.resized[0];
    assert_eq!(info.hwnd, f.win.hwnd());
    assert_eq!(info.area, "client");
    assert!(info.exact, "中身は狙いに届く: {info:?}");
    assert_eq!((info.client.w, info.client.h), (500, 300), "{info:?}");
    let client = f.win.client_rect().expect("クライアント領域");
    assert_eq!((client.w, client.h), (500, 300), "フィクスチャの読み");
    let after = f.win.window_rect().expect("窓の矩形");
    assert_eq!(
        (after.x, after.y),
        (before.x, before.y),
        "左上は動かない: 前 {before} 後 {after}"
    );
    assert_eq!(window::foreground_hwnd(), fg_before, "前面は変わらない");
    println!(
        "FIXTURE resize client=({}x{}) frame=({}x{}) exact={}",
        info.client.w, info.client.h, info.frame.w, info.frame.h, info.exact
    );
    // 外枠 (DWM の見えている枠) を基準にする
    let r = f
        .execute(&resize_action(
            "resize-size",
            520,
            320,
            r#","area":"frame""#,
        ))
        .expect("外枠の resize");
    assert_eq!(r.resized.len(), 1, "{:?}", r.resized);
    let info = &r.resized[0];
    assert_eq!(info.area, "frame");
    assert!(info.exact, "外枠は狙いに届く: {info:?}");
    assert_eq!((info.frame.w, info.frame.h), (520, 320), "{info:?}");
    let after = f.win.window_rect().expect("窓の矩形");
    assert_eq!(
        (after.x, after.y),
        (before.x, before.y),
        "左上は動かない: 前 {before} 後 {after}"
    );
    assert_eq!(window::foreground_hwnd(), fg_before, "前面は変わらない");
    println!(
        "FIXTURE resize client=({}x{}) frame=({}x{}) exact={}",
        info.client.w, info.client.h, info.frame.w, info.frame.h, info.exact
    );
}

/// 応答しない窓への `resize` で ai-cu が止まらないこと (`SWP_ASYNCWINDOWPOS`。D-150): フィクスチャの窓のスレッドを
/// `stall` で 3 秒眠らせて resize を打つと、読み直しの上限 (`RESIZE_SETTLE_MS`) 付近で、`exact: false` の成功で返る。
/// 返った時点でまだ眠っていること (眠りが resize より先に明けると空振り) も見る。眠りが明けた後の大きさは印字だけ。
/// 眠りは `IsHungAppWindow` の閾値 (約 5 秒。OS の内部の値で変わりうる) 未満に保つ。超えると resize は
/// `not_responding` の 7 で送る前に断られ、`SWP_ASYNCWINDOWPOS` の経路を撃てない。そのため resize の直前と直後に
/// フィクスチャが hung でないかを印字し、結果が `not_responding` なら専用の文で落とす
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_resize_on_stalled_fixture_returns_within_settle() {
    let f = Fixture::open("resize-stall");
    let before = f.win.client_rect().expect("クライアント領域");
    assert!(
        f.win.stall(Duration::from_secs(3)),
        "resize の前に眠りの印が立たない"
    );
    let hung_before = f.win.is_hung();
    let start = Instant::now();
    let r = f.execute(&resize_action("resize-stall", 500, 300, ""));
    let elapsed = start.elapsed();
    let stalled_after = f.win.is_stalled();
    let hung_after = f.win.is_hung();
    println!("FIXTURE resize stalled hung_before={hung_before} hung_after={hung_after}");
    if let Err(e) = &r {
        assert_ne!(
            e.reason,
            Some(ai_cu::error::reason::NOT_RESPONDING),
            "眠らせたフィクスチャが IsHungAppWindow の閾値を越えて not_responding で断られた (ASYNC の経路を撃てていない。眠りを短くする): {e:?}"
        );
    }
    // 眠りが明けるのを待ってから断言する (眠ったまま窓を壊さない)
    let woke = wait_until(Duration::from_secs(5), || !f.win.is_stalled());
    std::thread::sleep(Duration::from_millis(200));
    let later = f.win.client_rect().expect("クライアント領域");
    println!(
        "FIXTURE resize stalled elapsed_ms={} stalled_after={stalled_after} woke={woke} before=({}x{}) after_wake=({}x{})",
        elapsed.as_millis(),
        before.w,
        before.h,
        later.w,
        later.h
    );
    let r = r.expect("眠っている窓への resize も成功で返る");
    // 上限の断言を空振りの断言より先に置く: 同期で待たされたなら、戻った時点で眠りが明けているので、
    // 順が逆だと「空振り」の文言で落ちて原因を取り違える (対照 target/s5_control.py はこの文言を探す)
    assert!(
        elapsed < Duration::from_millis(2500),
        "resize が眠っている窓に待たされた: {} ms",
        elapsed.as_millis()
    );
    assert!(
        stalled_after,
        "resize の間に眠りが明けた (空振り): {} ms",
        elapsed.as_millis()
    );
    assert!(woke, "眠りが明けない");
    assert_eq!(r.resized.len(), 1, "{:?}", r.resized);
    let info = &r.resized[0];
    assert!(!info.exact, "眠っている間は大きさが変わらない: {info:?}");
    println!(
        "FIXTURE resize stalled result client=({}x{}) frame=({}x{}) exact={}",
        info.client.w, info.client.h, info.frame.w, info.frame.h, info.exact
    );
}

/// DPI 非対応の窓の中身の読みが物理か (D-150 の限界の推定を測る): DPI 非対応のフィクスチャに中身の resize
/// (物理 500x300) を打ち、独立の物理の読みとして結果の `frame` (DWM の枠) が 500x300 から縁と丸めの分しか
/// 違わないことを主に見る。中身の読みと SetWindowPos が同じ倍率で仮想化されていれば、client は 500x300 に見えても
/// frame は倍率の分だけ大きくなり、ここで落ちる。非対応の窓の大きさは論理の単位で保たれ、物理の中身は論理の外枠を
/// 丸めた結果でしか作れないので、中身は丸めの分 (ceil(dpi / 96) px) の違いを許し、`exact` は印字だけにする。
/// 前提 (窓が非対応で作られた) は、確かめたい中身の読みに頼らず、窓の DPI 認識の文脈と、PMv2 からは物理で返る
/// `GetWindowRect` の引き伸ばしで見る
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_resize_dpi_unaware_fixture_client() {
    let f = Fixture::open_dpi_unaware("resize-unaware");
    assert!(
        f.win.is_dpi_unaware(),
        "フィクスチャが DPI 非対応で作られていない (GetWindowDpiAwarenessContext の認識が UNAWARE でない)"
    );
    // 開いた直後の外側 (GetWindowRect。PMv2 の ai-cu からは物理)。論理の 640x400 で作った WS_POPUP の外側
    let opened = f.win.window_rect().expect("窓の矩形");
    let r = f
        .execute(&resize_action("resize-unaware", 500, 300, ""))
        .expect("DPI 非対応の窓の resize");
    assert_eq!(r.resized.len(), 1, "{:?}", r.resized);
    let info = &r.resized[0];
    let fixture_client = f.win.client_rect().expect("クライアント領域");
    println!(
        "FIXTURE resize unaware dpi={:?} client=({}x{}) frame=({}x{}) exact={} fixture_client=({}x{})",
        info.dpi,
        info.client.w,
        info.client.h,
        info.frame.w,
        info.frame.h,
        info.exact,
        fixture_client.w,
        fixture_client.h
    );
    // 画面の DPI が 96 なら、論理と物理が同じなので、下の断言は何も区別しない (素通りの成功を測定と読まない)
    let Some(d) = info.dpi.filter(|d| *d > 96) else {
        println!(
            "FIXTURE resize unaware: 測定は成立していない (画面の DPI が {:?}。96 では論理と物理が同じ)。開いた直後の外側 {}x{}",
            info.dpi, opened.w, opened.h
        );
        return;
    };
    // 引き伸ばしの確認: 非対応の窓の論理の外側 640x400 は、物理では倍率の分だけ大きい。倍率をかけた大きさとの
    // 中間を超えたことを見る (外側は WS_POPUP なので論理の大きさそのもの)
    let mid = |v: u32| (v + v * d / 96) / 2;
    assert!(
        opened.w > mid(640) && opened.h > mid(400),
        "非対応の窓の外側が物理で引き伸ばされていない (開いた直後の外側 {}x{}、dpi={d})",
        opened.w,
        opened.h
    );
    // 丸めの分: 論理の 1 px は物理の ceil(dpi / 96) px までずれうる
    let round = d.div_ceil(96);
    // 主の断言: 独立の物理の読みの枠 (DWM の枠) が、中身 500x300 から縁 (8 px 以内) と丸めの分しか違わない
    let near_frame = |v: u32, want: u32| v.abs_diff(want) <= 8 + round;
    assert!(
        near_frame(info.frame.w, 500) && near_frame(info.frame.h, 300),
        "枠 (物理の読み) が中身の 500x300 から縁と丸めの分を超えて違う (中身の読みが物理でない): {info:?}"
    );
    // 中身の読みは丸めの分の違いを許す (exact は丸めの向きで偽になりうるので断言しない)
    let near_client = |v: u32, want: u32| v.abs_diff(want) <= round;
    assert!(
        near_client(info.client.w, 500) && near_client(info.client.h, 300),
        "中身が 500x300 から丸めの分 ({round} px) を超えて違う: {info:?}"
    );
}

// ---- background_click (D-260) ----

/// フィクスチャ A と B を開き、A を前面、B を裏にする。B は A から `dx` だけ右。B の記録は空にして返す
fn front_and_background(
    front: &'static str,
    background: &'static str,
    kids: Kids,
    dx: i32,
) -> (Fixture, Fixture) {
    let a = Fixture::open(front);
    let b = Fixture::open_inner(background, dx, kids, Frame::Show);
    // B を作ると B が前面になりうるので、後から A を前面にする
    a.activate();
    assert!(
        a.is_foreground() && !b.is_foreground(),
        "A が前面で B は前面でない"
    );
    b.win.clear_events();
    (a, b)
}

/// 画面の点 `p` への `background_click` 1 つを、フィクスチャ `f` を名指しして、`f` だけに限った装置で実行する
fn background_click(f: &Fixture, p: Point) -> Result<BackgroundClickInfo, AppError> {
    let hwnd = f.win.hwnd();
    let mut r = f.execute(&format!(
        r#"{{"type":"background_click","process":"{}","hwnd":{hwnd},"x":{},"y":{}}}"#,
        test_exe_name(),
        p.x,
        p.y
    ))?;
    assert_eq!(r.executed, 1);
    assert_eq!(r.background_clicked.len(), 1, "{:?}", r.background_clicked);
    let info = r.background_clicked.remove(0);
    assert_eq!((info.hwnd, info.x, info.y), (hwnd, p.x, p.y), "{info:?}");
    Ok(info)
}

/// 中身の座標 (x, y) への左の押下と離し 1 つずつ
fn left_press(x: i32, y: i32) -> Vec<FixtureEvent> {
    let button = Button::Left;
    vec![
        FixtureEvent::ButtonDown { button, x, y },
        FixtureEvent::ButtonUp { button, x, y },
    ]
}

/// 置いたメッセージが処理されるのを離しまで待ち、余分に届くものも見落とさないよう、少し置いてから記録を読む
fn events_after_press(f: &Fixture) -> Vec<FixtureEvent> {
    f.events_until(|e| e.iter().any(|x| matches!(x, FixtureEvent::ButtonUp { .. })));
    std::thread::sleep(Duration::from_millis(200));
    f.win.events()
}

/// 裏の窓に、左の押下と離しが 1 つずつ、中身の座標で届く。前面もカーソルも動かず、前面の窓には何も届かない (D-260)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_background_click_reaches_background_fixture() {
    let (a, b) = front_and_background("bgclick-a", "bgclick-b", Kids::None, 700);
    let cursor_before = input::cursor_pos().expect("カーソルの読み");
    let info = background_click(&b, b.at(100, 80)).expect("裏の窓への押下");
    let ev = events_after_press(&b);
    let cursor_after = input::cursor_pos().expect("カーソルの読み");
    let fg_same = a.is_foreground();
    let front_ev = a.win.events();
    println!(
        "FIXTURE background_click events={ev:?} front_events={front_ev:?} fg_same={fg_same} cursor={cursor_before:?}->{cursor_after:?} receiver={:?}",
        info.receiver
    );
    assert_eq!(ev, left_press(100, 80), "B に 1 組だけ届く");
    assert_eq!(info.receiver.hwnd, b.win.hwnd(), "子が無ければ B 自身");
    assert!(fg_same, "前面は A のまま");
    assert_eq!(cursor_after, cursor_before, "カーソルは動かない");
    assert_eq!(front_ev, vec![], "A には何も届かない");
}

/// 別の窓 A に覆われた点でも、名指しした B に届き、覆っている A には届かない (D-260)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_background_click_reaches_covered_point() {
    // B は A より左に 400 px ずらす。重なるのは B の中身の右の端 (x が 400 から先)
    let (a, b) = front_and_background("bgclick-cover-a", "bgclick-cover-b", Kids::None, -400);
    let p = b.at(500, 80);
    assert_eq!(
        window::root_at(p),
        a.win.hwnd(),
        "前提: 点の上に A が重なっている"
    );
    background_click(&b, p).expect("覆われた点への押下");
    let ev = events_after_press(&b);
    let front_ev = a.win.events();
    println!("FIXTURE background_click covered events={ev:?} front_events={front_ev:?}");
    assert_eq!(ev, left_press(500, 80), "B に 1 組だけ届く");
    assert_eq!(front_ev, vec![], "A には届かない");
    assert!(a.is_foreground(), "前面は A のまま");
}

/// 点の下に子のボタンがあれば、ボタンが受け手になって押され、前面は変わらない (D-260)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_background_click_presses_child_button() {
    let (a, b) = front_and_background("bgclick-child-a", "bgclick-child-b", Kids::Controls, 700);
    let button = b.win.child_rect(FIXTURE_BUTTON_ID).expect("ボタンの矩形");
    let info = background_click(&b, button.center()).expect("子のボタンへの押下");
    wait_until(Duration::from_secs(2), || b.win.button_clicks() > 0);
    // 2 回目が遅れて届かないことも見る
    std::thread::sleep(Duration::from_millis(200));
    let clicks = b.win.button_clicks();
    let ev = b.win.events();
    let fg_same = a.is_foreground();
    println!(
        "FIXTURE background_click child receiver={:?} button_clicks={clicks} parent_events={ev:?} fg_same={fg_same}",
        info.receiver
    );
    assert_eq!(info.receiver.class, "Button", "{info:?}");
    assert_ne!(info.receiver.hwnd, b.win.hwnd(), "受け手は子の窓");
    assert_eq!(clicks, 1, "ボタンが 1 回押される");
    assert_eq!(ev, vec![], "親の B には置かない");
    assert!(fg_same, "前面は A のまま");
}

/// 無効な子は飛ばし、本物のマウスと同じく親が受ける (D-260)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_background_click_skips_disabled_child() {
    let (a, b) = front_and_background(
        "bgclick-disabled-a",
        "bgclick-disabled-b",
        Kids::Controls,
        700,
    );
    b.win
        .set_child_enabled(FIXTURE_BUTTON_ID, false)
        .expect("ボタンを無効にする");
    let button = b.win.child_rect(FIXTURE_BUTTON_ID).expect("ボタンの矩形");
    let p = button.center();
    let info = background_click(&b, p).expect("無効な子の上への押下");
    let ev = events_after_press(&b);
    let clicks = b.win.button_clicks();
    println!(
        "FIXTURE background_click disabled_child receiver={:?} button_clicks={clicks} events={ev:?}",
        info.receiver
    );
    assert_eq!(info.receiver.hwnd, b.win.hwnd(), "受け手は名指しの窓");
    let c = b.win.to_client(p).expect("中身の座標");
    assert_eq!(ev, left_press(c.x, c.y), "親に 1 組だけ届く");
    assert_eq!(clicks, 0, "無効なボタンは押されない");
    assert!(a.is_foreground(), "前面は A のまま");
}

/// DPI 非対応の窓は、画面の倍率が 100% でなければ 7 `dpi_scaled` で断り、何も置かない (D-260)。100% の画面では
/// 窓と画面の DPI が同じで断る理由が無く、測れない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_background_click_refuses_dpi_unaware() {
    let f = Fixture::open_dpi_unaware("bgclick-unaware");
    assert!(
        f.win.is_dpi_unaware(),
        "フィクスチャが DPI 非対応で作られていない"
    );
    let screen_dpi = window::geometry(f.win.hwnd())
        .expect("窓の読み")
        .expect("窓がある")
        .dpi;
    if screen_dpi == Some(96) {
        println!("FIXTURE background_click dpi skipped");
        return;
    }
    f.win.clear_events();
    let r = background_click(&f, f.client.center());
    // 置いていれば遅れて届くので、少し待ってから見る
    std::thread::sleep(Duration::from_millis(200));
    let ev = f.win.events();
    println!("FIXTURE background_click dpi screen={screen_dpi:?} result={r:?} events={ev:?}");
    let e = r.expect_err("倍率の違う窓には置かない");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
    assert_eq!(e.reason, Some(reason::DPI_SCALED), "{e}");
    assert_eq!(ev, vec![], "何も届かない");
}

// ---- flash (D-264) ----

/// `flash` の実機テストの点滅の速さ (ミリ秒)
const FLASH_TEST_INTERVAL_MS: u32 = 100;
/// 点滅の知らせが届かなくなったと見る、静かな長さ
const FLASH_QUIET: Duration = Duration::from_millis(500);
/// 点滅の知らせが落ち着くのを待つ上限
const FLASH_SETTLE_LIMIT: Duration = Duration::from_secs(5);
/// 応答しない窓を断るテストで窓のスレッドを眠らせる長さ (OS が固まったと見るまで約 5 秒)
const FLASH_STALL: Duration = Duration::from_secs(9);

/// 点滅の終わりの目安 (`count` x 2 x 間隔)
fn flash_length(count: u32) -> Duration {
    Duration::from_millis(u64::from(count * 2 * FLASH_TEST_INTERVAL_MS))
}

/// `flash` 1 つを、フィクスチャ `f` を名指しして、`f` だけに限った装置で実行する
fn flash(f: &Fixture, count: u32) -> Result<RunReport, AppError> {
    f.execute(&format!(
        r#"{{"type":"flash","process":"{}","hwnd":{},"count":{count},"interval_ms":{FLASH_TEST_INTERVAL_MS}}}"#,
        test_exe_name(),
        f.win.hwnd()
    ))
}

/// 窓を開いて前面を移した分の活性の知らせを捨てる。前面を移した後の知らせは遅れて届くことがあるので、200 ms の間
/// どちらの窓にも届かなくなるまで、`FLASH_SETTLE_LIMIT` を上限に捨て直す
fn quiet_nc_activations(windows: [&Fixture; 2]) {
    let start = Instant::now();
    loop {
        for f in windows {
            f.win.clear_nc_activations();
        }
        std::thread::sleep(Duration::from_millis(200));
        let late = windows.map(|f| f.win.nc_activations());
        if late.iter().all(Vec::is_empty) {
            return;
        }
        println!("FIXTURE flash late_activations={late:?}");
        assert!(
            start.elapsed() < FLASH_SETTLE_LIMIT,
            "前提: 点滅の前に活性の知らせが届き続けている: {late:?}"
        );
    }
}

/// `count` 回の点滅の長さを待ってから、`f` の活性の知らせが `FLASH_QUIET` の間増えなくなるまで待って返す
fn nc_activations_after_flash(f: &Fixture, count: u32) -> Vec<bool> {
    std::thread::sleep(flash_length(count));
    let start = Instant::now();
    let mut seen = f.win.nc_activations();
    let mut since = Instant::now();
    while since.elapsed() < FLASH_QUIET {
        assert!(
            start.elapsed() < FLASH_SETTLE_LIMIT,
            "点滅が終わらない: {seen:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
        let now = f.win.nc_activations();
        if now != seen {
            seen = now;
            since = Instant::now();
        }
    }
    seen
}

/// 裏の窓 B が 3 回点滅し、活性の知らせが 7 件、非活性から交互に届いて非活性で終わる。操作列は点滅の終わりを待たずに
/// 戻り、前面 (A) もカーソルも動かず、A には活性の知らせが届かない (D-264)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_flash_reaches_background_fixture() {
    let (a, b) = front_and_background("flash-a", "flash-b", Kids::None, 700);
    let cursor_before = input::cursor_pos().expect("カーソルの読み");
    quiet_nc_activations([&a, &b]);
    let r = flash(&b, 3);
    let at_return = b.win.nc_activations();
    let r = r.expect("裏の窓の flash");
    let seen = nc_activations_after_flash(&b, 3);
    let front = a.win.nc_activations();
    let fg_same = a.is_foreground();
    let cursor_after = input::cursor_pos().expect("カーソルの読み");
    println!(
        "FIXTURE flash background at_return={at_return:?} seen={seen:?} front={front:?} fg_same={fg_same} cursor={cursor_before:?}->{cursor_after:?} elapsed_ms={}",
        r.elapsed_ms
    );
    assert_eq!(r.executed, 1);
    assert_eq!(r.flashed.len(), 1, "{:?}", r.flashed);
    let info = &r.flashed[0];
    assert_eq!(
        (info.hwnd, info.count, info.interval_ms),
        (b.win.hwnd(), 3, FLASH_TEST_INTERVAL_MS),
        "{info:?}"
    );
    assert_eq!(
        seen,
        [false, true, false, true, false, true, false],
        "B が 3 回点滅する"
    );
    assert!(
        at_return.len() < seen.len(),
        "点滅の終わりを待って戻った: {at_return:?}"
    );
    assert_eq!(front, Vec::<bool>::new(), "A には何も届かない");
    assert!(fg_same, "前面は A のまま");
    assert_eq!(cursor_after, cursor_before, "カーソルは動かない");
}

/// 前面の窓 A を点滅させても前面は A のままで、活性の知らせは非活性から交互に 2N 回届き、最後に今の状態 (活性) へ戻す
/// 1 回が届く (D-264)。2N 回目も活性なので、終わりは活性が 2 つ続く
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_flash_keeps_foreground_when_target_in_front() {
    let (a, b) = front_and_background("flash-front-a", "flash-front-b", Kids::None, 700);
    quiet_nc_activations([&a, &b]);
    let r = flash(&a, 2).expect("前面の窓の flash");
    let seen = nc_activations_after_flash(&a, 2);
    let other = b.win.nc_activations();
    let fg_same = a.is_foreground();
    println!("FIXTURE flash front seen={seen:?} other={other:?} fg_same={fg_same}");
    assert_eq!(r.flashed.len(), 1, "{:?}", r.flashed);
    assert_eq!(
        seen,
        [false, true, false, true, true],
        "A が 2 回点滅し、活性に戻る"
    );
    assert_eq!(other, Vec::<bool>::new(), "B には何も届かない");
    assert!(fg_same, "前面は A のまま");
}

/// OS が固まったと見る窓は 7 `not_responding` で断り、点滅を送らない (D-264)。眠る間は送っていても記録されないので、
/// 眠りが明けて、点滅の長さより長く待ってから、記録が空であることを見る。固まった窓の代わりに OS が出すゴーストとの
/// 前面の行き来が記録に混ざらないよう、眠らせるのは裏の窓 B
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_flash_refuses_hung_fixture() {
    let (a, b) = front_and_background("flash-hung-a", "flash-hung-b", Kids::None, 700);
    assert!(b.win.stall(FLASH_STALL), "眠りの印が立たない");
    assert!(
        wait_until(Duration::from_secs(8), || b.win.is_hung()),
        "8 秒待っても OS が固まったと見ない"
    );
    b.win.clear_nc_activations();
    let r = flash(&b, 2);
    let (hung_after, stalled_after) = (b.win.is_hung(), b.win.is_stalled());
    let woke = wait_until(FLASH_STALL, || !b.win.is_stalled());
    std::thread::sleep(flash_length(2) + FLASH_QUIET);
    let seen = b.win.nc_activations();
    println!(
        "FIXTURE flash hung result={r:?} hung_after={hung_after} stalled_after={stalled_after} woke={woke} seen={seen:?} fg_same={}",
        a.is_foreground()
    );
    assert!(
        hung_after && stalled_after,
        "flash の間に眠りが明けた (空振り)"
    );
    assert!(woke, "眠りが明けない");
    let e = r.expect_err("応答しない窓は断る");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
    assert_eq!(e.reason, Some(reason::NOT_RESPONDING), "{e}");
    assert_eq!(seen, Vec::<bool>::new(), "起きた後にも何も届かない");
}

/// `minimize` の操作 1 つの JSON (D-182)。題名の一部 `fixture {name}` で名指しする
fn minimize_action(name: &str) -> String {
    let exe_name = test_exe_name();
    format!(r#"{{"type":"minimize","process":"{exe_name}","title":"fixture {name}"}}"#)
}

/// フィクスチャの窓が最小化されているか (`IsIconic` の直接の読み。`windows` はフィクスチャ専用の装置では出ない)
fn fixture_minimized(f: &Fixture) -> bool {
    window::geometry(f.win.hwnd())
        .expect("窓の読み")
        .expect("窓がある")
        .minimized
}

/// 実装置の `show_window` (D-182) の配線を通す: 前面でない窓の最小化は `SW_SHOWMINNOACTIVE` で、前面を動かさない。
/// フィクスチャ A と B を開いて B を前面にし、A を `minimize` する。A が最小化され (`IsIconic` の読み)、前面が B のまま
/// であることを見る。もう一度 `minimize` すると何も送らず `changed: false`。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_minimize_background_keeps_foreground() {
    let a = Fixture::open("minimize-bg-a");
    let b = Fixture::open_at("minimize-bg-b", 700);
    b.activate();
    assert!(
        b.is_foreground() && !a.is_foreground(),
        "B が前面で A は前面でない"
    );
    a.win.clear_events();
    let r = a
        .execute(&minimize_action("minimize-bg-a"))
        .expect("前面でない窓の minimize");
    assert_eq!(r.executed, 1);
    assert_eq!(r.minimized.len(), 1, "{:?}", r.minimized);
    let info = &r.minimized[0];
    assert_eq!(info.hwnd, a.win.hwnd());
    let minimized = fixture_minimized(&a);
    let fg_same = b.is_foreground();
    println!(
        "FIXTURE minimize-bg changed={} reached={} minimized={minimized} fg_same={fg_same}",
        info.changed, info.reached
    );
    assert!(info.changed && info.reached, "{info:?}");
    assert!(minimized, "A は最小化された (IsIconic)");
    assert!(
        fg_same,
        "前面は B のまま (SW_SHOWMINNOACTIVE は前面を動かさない)"
    );
    assert!(
        a.win.events().is_empty(),
        "入力は送らない: {:?}",
        a.win.events()
    );
    // 既に最小化なら何も送らない
    let r = a
        .execute(&minimize_action("minimize-bg-a"))
        .expect("既に最小化の窓の minimize");
    assert_eq!(r.minimized.len(), 1, "{:?}", r.minimized);
    let info = &r.minimized[0];
    assert!(!info.changed && info.reached, "{info:?}");
    assert!(b.is_foreground(), "前面は B のまま");
    println!(
        "FIXTURE minimize-bg again changed={} reached={}",
        info.changed, info.reached
    );
}

/// 前面の窓の最小化は `SW_MINIMIZE` で、人の最小化のボタンと同じく前面が次の窓へ移る (D-182)。
/// フィクスチャ A を前面にして `minimize` すると、A が最小化され、前面が A でなくなる
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_minimize_front_minimizes() {
    let a = Fixture::open("minimize-front");
    a.activate();
    assert!(a.is_foreground(), "A が前面");
    let r = a
        .execute(&minimize_action("minimize-front"))
        .expect("前面の窓の minimize");
    assert_eq!(r.executed, 1);
    assert_eq!(r.minimized.len(), 1, "{:?}", r.minimized);
    let info = &r.minimized[0];
    assert_eq!(info.hwnd, a.win.hwnd());
    let minimized = fixture_minimized(&a);
    // 前面の移りは非同期でありうるので、少し待って読む
    let start = Instant::now();
    while a.is_foreground() && start.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let fg_moved = !a.is_foreground();
    println!(
        "FIXTURE minimize-front changed={} reached={} minimized={minimized} fg_moved={fg_moved}",
        info.changed, info.reached
    );
    assert!(info.changed && info.reached, "{info:?}");
    assert!(minimized, "A は最小化された (IsIconic)");
    assert!(
        fg_moved,
        "前面は A でなくなる (SW_MINIMIZE は次の窓を前面にする)"
    );
}

/// `restore` の操作 1 つの JSON (D-182)。題名の一部 `fixture {name}` で名指しする
fn restore_action(name: &str) -> String {
    let exe_name = test_exe_name();
    format!(r#"{{"type":"restore","process":"{exe_name}","title":"fixture {name}"}}"#)
}

/// フィクスチャを `minimize` で最小化し、最小化に届いたことを確かめる (restore の実機テストの前提)
fn minimize_fixture(f: &Fixture, name: &str) {
    let r = f.execute(&minimize_action(name)).expect("前提の minimize");
    assert_eq!(r.minimized.len(), 1, "{:?}", r.minimized);
    assert!(fixture_minimized(f), "前提: 最小化された (IsIconic)");
}

/// 実装置の `show_window` の `SW_SHOWNOACTIVATE` (D-182) の配線を通す: restore は前面を変えずに戻す。
/// 同じプロセスの 2 つのフィクスチャ A と B を開き、A を最小化して B を前面にする (同じプロセスなので restore の前面の
/// 条件を通る)。A を `restore` すると A は最小化でなくなり、前面は B のまま。続く `focus` で A を前面にできる。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_restore_restores_without_changing_foreground() {
    let a = Fixture::open("restore-a");
    let b = Fixture::open_at("restore-b", 700);
    minimize_fixture(&a, "restore-a");
    b.activate();
    assert!(b.is_foreground(), "B が前面");
    a.win.clear_events();
    let r = a
        .execute(&restore_action("restore-a"))
        .expect("最小化の窓の restore");
    assert_eq!(r.executed, 1);
    assert_eq!(r.restored.len(), 1, "{:?}", r.restored);
    let info = &r.restored[0];
    assert_eq!(info.hwnd, a.win.hwnd());
    let minimized = fixture_minimized(&a);
    let fg_same = b.is_foreground();
    println!(
        "FIXTURE restore changed={} reached={} minimized={minimized} fg_same={fg_same}",
        info.changed, info.reached
    );
    assert!(info.changed && info.reached, "{info:?}");
    assert!(!minimized, "A は最小化でない (IsIconic が偽)");
    assert!(
        fg_same,
        "前面は B のまま (SW_SHOWNOACTIVATE は前面を変えない)"
    );
    assert!(
        a.win.events().is_empty(),
        "入力は送らない: {:?}",
        a.win.events()
    );
    // 前面にするのは続く focus
    let exe_name = test_exe_name();
    let r = a
        .execute(&format!(
            r#"{{"type":"focus","process":"{exe_name}","title":"fixture restore-a"}}"#
        ))
        .expect("戻した窓の focus");
    assert_eq!(r.focused.len(), 1, "{:?}", r.focused);
    assert!(
        a.wait_foreground(Duration::from_secs(1)),
        "focus の後は A が前面"
    );
    println!("FIXTURE restore focus foreground={}", a.is_foreground());
}

/// 最大化から最小化された窓を `restore` (`SW_SHOWNOACTIVATE`) で戻すと、最大化に戻るかを測る (D-182)。
/// 断言は最小化でないことだけ。結果の `maximized` と `IsZoomed` の読みを println する。
/// 最大化したフィクスチャは主画面を覆うので、テストの終わりに閉じる (drop)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_restore_from_maximized() {
    let a = Fixture::open("restore-max-a");
    let b = Fixture::open_at("restore-max-b", 700);
    assert!(a.win.maximize(), "前提: A が最大化された (IsZoomed)");
    minimize_fixture(&a, "restore-max-a");
    b.activate();
    assert!(b.is_foreground(), "B が前面");
    let r = a
        .execute(&restore_action("restore-max-a"))
        .expect("最大化から最小化された窓の restore");
    assert_eq!(r.restored.len(), 1, "{:?}", r.restored);
    let info = &r.restored[0];
    let g = window::geometry(a.win.hwnd())
        .expect("窓の読み")
        .expect("窓がある");
    println!(
        "FIXTURE restore-max maximized={} zoomed={} minimized={} changed={} reached={} fg_same={} fg_a={}",
        info.maximized,
        g.maximized,
        g.minimized,
        info.changed,
        info.reached,
        b.is_foreground(),
        a.is_foreground()
    );
    assert!(info.changed && info.reached, "{info:?}");
    assert!(!g.minimized, "A は最小化でない (IsIconic が偽)");
    drop(b);
    drop(a);
}

/// 窓の配置の読み (`window::placement`。D-229): 普通、最大化、最大化から最小化、普通から最小化の 4 つの状態で、
/// `maximized` と `restores_maximized` の組と、`normal_rect` が初めの `GetWindowRect` のままであることを見る。
/// 矩形の換算が分かれるので、ツールウィンドウのフィクスチャと OS のタイトルバーのあるフィクスチャの両方で見る
/// (作業領域のずれが 0 の画面では、換算の足し算と分岐は確かめられない。それは `placement_from` の単体テストが見る)。
/// 閉じたフィクスチャの配置は None。最大化したフィクスチャは主画面を覆うので、見終わるごとに閉じる。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_window_placement_reports_maximized_and_normal_rect() {
    let check = |f: &Fixture, step: &str, want: (bool, bool), outer: Rect| {
        let p = window::placement(f.win.hwnd()).expect("配置を読める");
        println!(
            "FIXTURE placement {step} maximized={} restores_maximized={} normal_rect={:?} outer={outer}",
            p.maximized, p.restores_maximized, p.normal_rect
        );
        assert_eq!((p.maximized, p.restores_maximized), want, "{step}");
        assert_eq!(p.normal_rect, Some(outer), "{step}");
    };
    let outer_of = |f: &Fixture| {
        window::geometry(f.win.hwnd())
            .expect("窓の読み")
            .expect("窓がある")
            .outer
    };
    type Open = fn(&'static str) -> Fixture;
    let kinds: [(&'static str, &'static str, Open); 2] = [
        ("placement-tool-max", "placement-tool-min", Fixture::open),
        (
            "placement-bar-max",
            "placement-bar-min",
            Fixture::open_with_title_bar,
        ),
    ];
    for (max_name, min_name, open) in kinds {
        let f = open(max_name);
        let hwnd = f.win.hwnd();
        let outer = outer_of(&f);
        check(&f, &format!("{max_name} normal"), (false, false), outer);
        assert!(f.win.maximize(), "前提: 最大化された (IsZoomed)");
        check(&f, &format!("{max_name} maximized"), (true, false), outer);
        minimize_fixture(&f, max_name);
        check(&f, &format!("{max_name} minimized"), (false, true), outer);
        drop(f);
        let closed = window::placement(hwnd);
        println!("FIXTURE placement {max_name} closed={closed:?}");
        assert_eq!(closed, None, "閉じた窓の配置は読めない");

        let f = open(min_name);
        let outer = outer_of(&f);
        minimize_fixture(&f, min_name);
        check(&f, &format!("{min_name} minimized"), (false, false), outer);
    }
}

/// 前面がフィクスチャのプロセス以外 (テストを走らせる端末など) のとき、`restore` は送らずに 7 `front_elsewhere` で断る
/// (D-182)。A を最小化して B を閉じ、前面がこのプロセスの窓でなくなった状態で restore する。前面がこのプロセスの
/// 窓のまま (前面を作れない環境) なら、その旨を println して通す
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_restore_refuses_when_front_is_other_app() {
    let a = Fixture::open("restore-else-a");
    let b = Fixture::open_at("restore-else-b", 700);
    b.activate();
    minimize_fixture(&a, "restore-else-a");
    drop(b);
    // B を閉じた後の前面の移りは非同期でありうるので、少し待つ
    let own = std::process::id();
    let front_is_own = || window::foreground().is_some_and(|w| w.pid == own);
    let start = Instant::now();
    while front_is_own() && start.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if front_is_own() {
        println!("FIXTURE restore-else skipped: 前面がこのプロセスの窓のまま (前面を作れない環境)");
        return;
    }
    let e = a
        .execute(&restore_action("restore-else-a"))
        .expect_err("別のアプリが前面なら断る");
    let minimized = fixture_minimized(&a);
    println!(
        "FIXTURE restore-else exit={} reason={:?} minimized={minimized}",
        e.kind.exit_code(),
        e.reason
    );
    assert_eq!(e.kind.exit_code(), 7, "{e}");
    assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE), "{e}");
    assert!(minimized, "A は最小化のまま");
}

/// 前面が他のプロセスの窓か (このプロセスの窓でも、前面なしでもない)
fn front_is_other_process() -> bool {
    window::foreground().is_some_and(|w| w.pid != 0 && w.pid != std::process::id())
}

/// 自分の `minimize` で前面が移っただけなら、続く `restore` は断らない (D-230)。フィクスチャ 1 枚を前面にし、
/// `[minimize, restore]` を 1 回の実行で打つと成功して、窓は最小化でなく、前面はフィクスチャでない。前面にし直して
/// 別々の実行 (持ち越しなし。CLI の別々の呼び出しと同じ) で打つと 7 `front_elsewhere`。最小化の後も前面がこの
/// プロセスの窓か無い (前面を作れない環境) なら、その旨を println して通す。入力は送らない (前面化のクリックを除く)。
/// 前面のアプリの名前は出さない (誤りの文には入るので、終了コードと理由だけを出す)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_restore_after_own_minimize() {
    const NAME: &str = "own-minimize";
    let skipped = |step: &str| {
        println!(
            "FIXTURE own-minimize {step} skipped: 前面が他のプロセスの窓に移らない (前面を作れない環境)"
        );
    };
    let shown = |e: &AppError| format!("exit={} reason={:?}", e.kind.exit_code(), e.reason);
    let a = Fixture::open(NAME);
    a.activate();
    let r = a.execute(&format!(
        "{},{}",
        minimize_action(NAME),
        restore_action(NAME)
    ));
    let other = front_is_other_process();
    let r = match r {
        Ok(r) => r,
        Err(_) if !other => return skipped("same-run"),
        Err(e) => panic!("自分の minimize の後の restore が断られた: {}", shown(&e)),
    };
    assert_eq!(r.executed, 2);
    assert_eq!(r.minimized.len(), 1, "{:?}", r.minimized);
    assert_eq!(r.restored.len(), 1, "{:?}", r.restored);
    let info = &r.restored[0];
    assert_eq!(info.hwnd, a.win.hwnd());
    let minimized = fixture_minimized(&a);
    let fg_a = a.is_foreground();
    println!(
        "FIXTURE own-minimize same-run changed={} reached={} minimized={minimized} fg_a={fg_a} fg_other={other}",
        info.changed, info.reached
    );
    assert!(info.changed && info.reached, "{info:?}");
    assert!(!minimized, "窓は最小化でない (IsIconic が偽)");
    assert!(!fg_a, "前面はフィクスチャでない (restore は前面を変えない)");

    // 別々の実行では覚えていないので、今までどおり断る
    a.activate();
    minimize_fixture(&a, NAME);
    // 前面の移りは非同期でありうるので、少し待つ
    let start = Instant::now();
    while !front_is_other_process() && start.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if !front_is_other_process() {
        return skipped("separate-runs");
    }
    let r = a.execute(&restore_action(NAME));
    let minimized = fixture_minimized(&a);
    let Err(e) = r else {
        panic!("持ち越しなしの別の実行の restore が通った (minimized={minimized})");
    };
    println!(
        "FIXTURE own-minimize separate-runs {} minimized={minimized}",
        shown(&e)
    );
    assert_eq!(e.kind.exit_code(), 7, "{}", shown(&e));
    assert_eq!(e.reason, Some(reason::FRONT_ELSEWHERE), "{}", shown(&e));
    assert!(minimized, "窓は最小化のまま");
    // 最小化の窓は、ここでの drop で窓ごと壊れる (後ろのテストに残らない)
}

/// 画像のうち、フィクスチャの塗りの色 (`FIXTURE_RGB`) と一致する画素の数と、全体の画素の数
fn count_fixture_color(img: &Image) -> (usize, usize) {
    let (r, g, b) = FIXTURE_RGB;
    let matching = img
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] == r && p[1] == g && p[2] == b)
        .count();
    (matching, (img.width * img.height) as usize)
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_screenshot_of_fixture_region_only() {
    let f = Fixture::open("shot");
    // 塗りの確認なので、カーソルの影響を避けてフィクスチャの外寄りに置かない (BitBlt はカーソルを写さない)
    let inner = Rect::new(
        f.client.x + 10,
        f.client.y + 10,
        f.client.w - 20,
        f.client.h - 20,
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp")
        .join(format!("fixture-shot-{}.png", std::process::id()));
    let report = f
        .execute(&format!(
            r#"{{"type":"screenshot","path":{},"region":{{"x":{},"y":{},"w":{},"h":{}}}}}"#,
            serde_json::to_string(&out.display().to_string()).unwrap(),
            inner.x,
            inner.y,
            inner.w,
            inner.h
        ))
        .expect("撮影");
    assert_eq!(report.screenshots[0].width, inner.w);
    let img = decode_png(&std::fs::read(&out).unwrap()).unwrap();
    let (matching, total) = count_fixture_color(&img);
    assert!(
        matching * 100 >= total * 99,
        "フィクスチャの色の画素が少ない: {matching}/{total}"
    );
    println!(
        "FIXTURE shot {}x{} match={matching}/{total}",
        img.width, img.height
    );
}

/// 点の色 (pixel、D-146) の芯: フィクスチャ限定の装置の 1x1 の撮影と `hex_color` の組が塗りの色を返す。
/// 守りの順はモックのテストが、`pixel` の道具の経路は release の手動確認が受け持つ (`cli::pixel` は tests/ から呼べない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_pixel_reads_fixture_fill_color() {
    let f = Fixture::open("pixel");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let (r, g, b) = FIXTURE_RGB;
    let expected = format!("#{r:02X}{g:02X}{b:02X}");
    // 縁と枠の影響を避けて内寄りの 3 点 (左上寄り、中央、右下寄り)
    let (w, h) = (f.client.w as i32, f.client.h as i32);
    let points = [f.at(12, 12), f.at(w / 2, h / 2), f.at(w - 13, h - 13)];
    let colors: Vec<String> = points
        .iter()
        .map(|p| {
            let img = desktop
                .capture(Rect::new(p.x, p.y, 1, 1))
                .expect("1x1 の撮影");
            assert_eq!((img.width, img.height), (1, 1));
            hex_color(&img, 0, 0).expect("1x1 の画素")
        })
        .collect();
    println!(
        "FIXTURE pixel points={} colors={colors:?} expected={expected}",
        points.len()
    );
    for (p, c) in points.iter().zip(&colors) {
        assert_eq!(c, &expected, "点 ({}, {}) の色", p.x, p.y);
    }
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_window_list_reports_fixture_rect() {
    // 読み取りだけ (列挙と問い合わせ)。入力も撮影もしない
    let f = Fixture::open("windows");
    let list = window::top_level_windows_detailed();
    // フィクスチャはツールウィンドウなので、一覧 (利用者が選ぶ対象) には出ない
    assert!(list.iter().all(|w| w.info.hwnd != f.win.hwnd()));
    assert!(
        list.iter().all(|w| w.minimized || w.rect.is_some()),
        "最小化していないウィンドウは矩形を持つ"
    );
    let me = window::describe(f.win.hwnd()).expect("フィクスチャの詳細");
    let expected = f.win.window_rect().unwrap();
    assert_eq!(
        me.rect,
        Some(expected),
        "DWM の枠の矩形が物理ピクセルで一致する"
    );
    assert!(!me.minimized);
    // 枠の無いポップアップには題名の帯が無い
    assert!(!window::is_caption(f.win.hwnd(), f.client.center()));
    println!(
        "FIXTURE windows listed {} windows, fixture rect={expected}",
        list.len()
    );
}

/// 自プロセスの汲まないスレッドの窓 (D-105): フィクスチャの窓のスレッドを `stall` で 2 秒眠らせた間も、`describe`、
/// `top_level_windows_detailed`、`top_level_windows`、`stack_windows`、`placement`、`hidden_top_windows` がそれぞれ 1 秒未満で戻り、
/// `describe` と `hidden_top_windows` がフィクスチャの題名を読めることを確かめる (題名の読みが WM_GETTEXT / WM_GETTEXTLENGTH を送ると、眠りの終わりまで待たされる)。
/// 読みごとに `stall` をかけ直す (1 回の眠りでまとめて測ると、対照で最初の読みが眠りを吸い、後の読みを撃てない)。
/// 読み取りだけで、入力も撮影もしない (`stall` は自分の窓に自分のメッセージを置くだけ)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_window_reads_do_not_wait_on_stalled_own_window() {
    let f = Fixture::open("stall");
    let hwnd = f.win.hwnd();
    let expected_title = format!("ai-cu fixture stall {}", std::process::id());
    let sleep = Duration::from_secs(2);
    let limit = Duration::from_secs(1);
    // 眠らせてから `read` だけを測り、眠りが明けるのを待ってから経過を返す
    let measure = |name: &str, read: &mut dyn FnMut()| -> Duration {
        assert!(f.win.stall(sleep), "{name} の前に眠りの印が立たない");
        let start = Instant::now();
        read();
        let elapsed = start.elapsed();
        let woke = Instant::now();
        while f.win.is_stalled() && woke.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!f.win.is_stalled(), "{name} の後に眠りが明けない");
        assert!(
            elapsed < limit,
            "{name} が眠っている窓に待たされた: {} ms",
            elapsed.as_millis()
        );
        elapsed
    };
    let mut described = None;
    let describe_d = measure("describe", &mut || described = window::describe(hwnd));
    let mut detailed = 0;
    let detailed_d = measure("top_level_windows_detailed", &mut || {
        detailed = window::top_level_windows_detailed().len()
    });
    let mut listed = 0;
    let listed_d = measure("top_level_windows", &mut || {
        listed = window::top_level_windows().len()
    });
    // 撮影の判定の列挙 (D-077)。リージョンの読み (`GetWindowRgnBox`、D-112) を足したので、ここでも撃つ
    let mut stacked = 0;
    let stacked_d = measure("stack_windows", &mut || {
        stacked = window::stack_windows().expect("重なりの一覧").len()
    });
    // `windows` の各行の配置の読み (D-229)
    let mut placed = None;
    let placement_d = measure("placement", &mut || placed = window::placement(hwnd));
    assert!(placed.is_some(), "眠っている窓の配置を読める");
    // `windows` は隠れた窓も毎回読む (D-257)。見えている窓は題名を読む前に外れるので、隠してから測る
    f.win.hide();
    assert!(!f.win.is_visible(), "SW_HIDE の後は見えない");
    let mut hidden = Vec::new();
    let hidden_d = measure("hidden_top_windows", &mut || {
        hidden = window::hidden_top_windows()
    });
    let hidden_title = hidden
        .iter()
        .find(|h| h.info.hwnd == hwnd)
        .map(|h| h.info.title.as_str());
    assert_eq!(
        hidden_title,
        Some(expected_title.as_str()),
        "眠っている隠れた窓の題名を読める"
    );
    let me = described.expect("フィクスチャの詳細");
    assert_eq!(
        me.info.title, expected_title,
        "自プロセスの窓の題名を読める"
    );
    println!(
        "FIXTURE stalled reads describe_ms={} detailed_ms={} listed_ms={} stack_ms={} placement_ms={} hidden_ms={} title=ok (detailed={detailed} listed={listed} stack={stacked})",
        describe_d.as_millis(),
        detailed_d.as_millis(),
        listed_d.as_millis(),
        stacked_d.as_millis(),
        placement_d.as_millis(),
        hidden_d.as_millis()
    );
}

/// 固まった窓のパスワード欄の判定の測り (D-108) で、読みごとにかける眠りの長さ (本番の上限 4 秒と縮めた待ち 1 秒より長い)
const FOCUS_STALL: Duration = Duration::from_secs(6);
/// 読みの後に眠りが明けるのを待つ上限 (D-108)
const FOCUS_WAKE_LIMIT: Duration = Duration::from_secs(8);

/// HRESULT を `0x80131505` の形で書く
fn hr_text(code: i32) -> String {
    format!("{:#010X}", code as u32)
}

/// 判定の戻りを `FIXTURE` の行の形にする。`TimedOut` は文に「UIA の時間切れ」があれば `uia`、なければ `limit`
fn focus_result_text(r: &Result<Option<bool>, UiaError>) -> String {
    match r {
        Ok(v) => format!("Ok({v:?})"),
        Err(UiaError::TimedOut(m)) if m.contains("UIA の時間切れ") => {
            "Err(TimedOut:uia)".into()
        }
        Err(UiaError::TimedOut(_)) => "Err(TimedOut:limit)".into(),
        Err(UiaError::Failed(_)) => "Err(Failed)".into(),
    }
}

/// 計測の入口の戻りを `FIXTURE focus_probe` の行の中身にする
fn focus_probe_text(p: &FocusProbe) -> String {
    let focused = match p.raw.focused.code {
        Some(c) => hr_text(c),
        None => "ok".into(),
    };
    let is_password = match &p.raw.is_password {
        Some(pr) => {
            let v = match pr.result {
                Ok(b) => b.to_string(),
                Err(c) => hr_text(c),
            };
            format!("{v}/{}", pr.ms)
        }
        None => "none".into(),
    };
    format!(
        "short_timeouts={} focused={focused}/{} is_password={is_password} classified={}",
        p.raw.short_timeouts,
        p.raw.focused.ms,
        focus_result_text(&p.classified)
    )
}

/// 場の対照 (D-108): 眠らせない状態で計測の入口を読み、前面のフィクスチャの要素が取れて IsPassword が偽で、
/// 振り分けが `Ok(Some(false))` であることを確かめる (場ができていなければ測らずに落ちる)
fn assert_focus_probe_baseline(tag: &str) {
    let p = probe_focused_password(|| {}).expect("眠らせない計測の入口");
    println!("FIXTURE focus_probe {tag}_base {}", focus_probe_text(&p));
    assert_eq!(
        p.raw.focused.code, None,
        "眠らせない GetFocusedElement が要素を返さない: {p:?}"
    );
    let pw = p.raw.is_password.as_ref().expect("IsPassword の読み");
    assert_eq!(pw.result, Ok(false), "眠らせない IsPassword: {p:?}");
    assert_eq!(p.classified, Ok(Some(false)), "眠らせない振り分け: {p:?}");
}

/// 振り分けが UIA 自身の時間切れ (`TimedOut` で、文に「UIA の時間切れ」。上限の文でない) か (D-108 のステップ 2)。
/// 時間切れかは本番と同じ振り分け (`classified`) だけで読み、HRESULT の一覧は書かない。文の判定は `focus_result_text` の 1 か所
fn assert_uia_timed_out(tag: &str, p: &FocusProbe) {
    assert_eq!(
        focus_result_text(&p.classified),
        "Err(TimedOut:uia)",
        "{tag}: 振り分けが UIA の時間切れでない: {p:?}"
    );
}

/// 読みの後、眠りが明けるまで最大 `FOCUS_WAKE_LIMIT` 待つ (閉じる前に明けさせる。明けたかは行に出すだけ)
fn wait_focus_stall_end(f: &Fixture) -> bool {
    wait_until(FOCUS_WAKE_LIMIT, || !f.win.is_stalled())
}

/// 固まった窓のパスワード欄の判定 (D-108 の (a)): 前面のフィクスチャのスレッドを 6 秒眠らせてから計測の入口を読み、
/// 2 つの UIA の呼び出しの HRESULT と経過を `FIXTURE focus_probe a` の行に出す。断言は場の対照、probe が Ok で
/// 返ったこと、読みの始めと終わりの両方で眠っていたこと、待たされた呼び出しの経過が本番の上限より短いこと、振り分けが
/// UIA の時間切れであること (ステップ 2 で測った結果から足した)、閉じた後の `stall` が偽 (閉じた後は置かない結果を見るだけ)。
/// 入力は `activate` が前面にできなかったときのフィクスチャ内のクリックだけ
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_focus_probe_stalled_before_get_focused() {
    let f = Fixture::open("uia-focus-a");
    f.activate();
    assert_focus_probe_baseline("a");
    let stalled = f.win.stall(FOCUS_STALL);
    let stalled_before = f.win.is_stalled();
    let probe = probe_focused_password(|| {});
    let stalled_after = f.win.is_stalled();
    let woke = wait_focus_stall_end(&f);
    let probe = probe.expect("眠らせた後の計測の入口が返らない");
    println!(
        "FIXTURE focus_probe a {} stalled_before={stalled_before} stalled_after={stalled_after} stall_set={stalled} woke={woke}",
        focus_probe_text(&probe)
    );
    assert!(
        stalled_before && stalled_after,
        "読みの始めと終わりの両方で眠っていない (空振り): before={stalled_before} after={stalled_after}"
    );
    match probe.raw.focused.code {
        Some(_) => assert!(
            probe.raw.focused.ms < probe.focus_limit_ms,
            "GetFocusedElement の時間切れが本番の上限より短く返らない: {probe:?}"
        ),
        None => {
            let pw = probe
                .raw
                .is_password
                .as_ref()
                .expect("GetFocusedElement が待たずに返ったのに IsPassword の読みが無い");
            assert!(pw.result.is_err(), "IsPassword が Err でない: {probe:?}");
            assert!(
                pw.ms >= probe.short_timeout_ms && pw.ms < probe.focus_limit_ms,
                "IsPassword の経過が縮めた待ち以上・本番の上限未満でない: {probe:?}"
            );
        }
    }
    assert_uia_timed_out("a", &probe);
    let s = f.win.staller();
    drop(f);
    assert!(
        !s.stall(Duration::from_millis(100)),
        "閉じた後のフィクスチャに眠りを置いた"
    );
}

/// 固まった窓のパスワード欄の判定 (D-108 の (a')): 前面のフィクスチャのスレッドを 6 秒眠らせてから本番の判定
/// (`focused_element`) を読み、結果と経過を `FIXTURE focus_probe a_prod=` の行に出す。断言は場の対照 (眠らせない
/// 本番の判定が `Ok(Some(false))`)、読みの始めと終わりの両方で眠っていたこと、本番の判定が `Err(TimedOut)` で断る
/// こと (fail-closed。ステップ 2 で足した)。入力は `activate` の前面化のクリックだけ
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_focus_check_on_stalled_fixture() {
    let f = Fixture::open("uia-focus-a-prod");
    f.activate();
    let base = focused_element(false).map(|r| r.password);
    println!(
        "FIXTURE focus_probe a_prod_base={}",
        focus_result_text(&base)
    );
    assert_eq!(base, Ok(Some(false)), "眠らせない本番の判定");
    let stalled = f.win.stall(FOCUS_STALL);
    let stalled_before = f.win.is_stalled();
    let start = Instant::now();
    let r = focused_element(false).map(|r| r.password);
    let ms = start.elapsed().as_millis();
    // 種類などを頼んでも結論は同じ (D-246)。眠りは 6 秒で、2 回の読みの待ちの和より長い
    let described = focused_element(true);
    let stalled_after = f.win.is_stalled();
    let woke = wait_focus_stall_end(&f);
    println!(
        "FIXTURE focus_probe a_prod={} ms={ms} stalled_before={stalled_before} stalled_after={stalled_after} stall_set={stalled} woke={woke}",
        focus_result_text(&r)
    );
    assert!(
        stalled_before && stalled_after,
        "読みの始めと終わりの両方で眠っていない (空振り): before={stalled_before} after={stalled_after}"
    );
    assert!(
        matches!(r, Err(UiaError::TimedOut(_))),
        "固まった窓で本番の判定が断らない (fail-closed でない): {r:?}"
    );
    assert!(
        matches!(described, Err(UiaError::TimedOut(_))),
        "種類などを頼むと、固まった窓で判定が断らない: {described:?}"
    );
}

/// 固まった窓のパスワード欄の判定 (D-108 の (b)): `GetFocusedElement` が返った後、`CurrentIsPassword` の前に
/// フィクスチャのスレッドを 6 秒眠らせ、HRESULT と経過を `FIXTURE focus_probe b` の行に出す。断言は場の対照、probe が
/// Ok で返ったこと、間で眠りを置けたこと、眠らせる前の `GetFocusedElement` が要素を返して `CurrentIsPassword` を
/// 読んだこと (読んでいなければ空振りとして失敗)、`CurrentIsPassword` が縮めた待ち以上待たされたなら振り分けが UIA の時間切れ
/// であること (ステップ 2 で足した。待たされなければその旨を行に出すだけ)。入力は `activate` の前面化のクリックだけ
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_focus_probe_stalled_between_calls() {
    let f = Fixture::open("uia-focus-b");
    f.activate();
    assert_focus_probe_baseline("b");
    let s = f.win.staller();
    let between_stalled = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&between_stalled);
    let stalled_before = f.win.is_stalled();
    let probe = probe_focused_password(move || flag.store(s.stall(FOCUS_STALL), Ordering::SeqCst));
    let stalled_after = f.win.is_stalled();
    let woke = wait_focus_stall_end(&f);
    let probe = probe.expect("間で眠らせた計測の入口が返らない");
    println!(
        "FIXTURE focus_probe b {} stalled_before={stalled_before} stalled_after={stalled_after} between_stalled={} woke={woke}",
        focus_probe_text(&probe),
        between_stalled.load(Ordering::SeqCst)
    );
    assert!(
        between_stalled.load(Ordering::SeqCst),
        "2 つの呼び出しの間で眠りを置けなかった (空振り)"
    );
    assert_eq!(
        probe.raw.focused.code, None,
        "間で眠らせる前の GetFocusedElement が要素を返さない (場が崩れた): {probe:?}"
    );
    let pw = probe
        .raw
        .is_password
        .as_ref()
        .expect("GetFocusedElement の後に IsPassword を読んでいない (空振り)");
    if pw.ms >= probe.short_timeout_ms {
        assert_uia_timed_out("b", &probe);
    } else {
        println!("FIXTURE focus_probe b waited=false (CurrentIsPassword は待たされなかった)");
    }
}

/// 固まった窓の要素と木の読みの測り (D-109) で、読みごとにかける眠りの長さ (縮めた待ち 1 秒の数回分より長く、
/// フィクスチャのウォッチドッグ 30 秒に 1 回だけ収まる)
const READ_STALL: Duration = Duration::from_secs(12);
/// 要素と木の読みの後に眠りが明けるのを待つ上限 (D-109)
const READ_WAKE_LIMIT: Duration = Duration::from_secs(14);

/// 要素の読みの測り (D-109) の問い合わせ。絞り込みなし、上限 20 (子つきのフィクスチャで 3 要素・`skipped` 0・打ち切りなし。
/// 子ごとに describe・フォーカス・IsPassword・状態のパターンまで読む、いちばん呼び出しの多い経路)
fn read_probe_query() -> ElementQuery {
    ElementQuery {
        limit: 20,
        ..Default::default()
    }
}

/// 木の読みの測り (D-109) の深さと上限
const READ_PROBE_TREE_DEPTH: usize = 3;
const READ_PROBE_TREE_NODES: usize = 20;

/// `describe` が出す欄すべて (名前、種類、automation_id、クラス、矩形、有効、画面外)。種類以外の失敗は空文字・None・
/// false に握りつぶされるので、全部を比べる (D-109)
type DescribedFields = (String, String, String, String, Option<Rect>, bool, bool);

fn described_fields(e: &UiElement) -> DescribedFields {
    (
        e.name.clone(),
        e.control_type.clone(),
        e.automation_id.clone(),
        e.class.clone(),
        e.rect,
        e.enabled,
        e.offscreen,
    )
}

/// find の経路でだけ読むフラグと状態 (focused、password、toggle、selected、expanded。D-109)
type FlagFields = (bool, bool, Option<String>, Option<bool>, Option<String>);

fn flag_fields(e: &UiElement) -> FlagFields {
    (
        e.focused,
        e.password,
        e.toggle.clone(),
        e.selected,
        e.expanded.clone(),
    )
}

/// 2 つの要素の並びで、`describe` の欄すべての並びが同じか (`same`)
fn same_described<'a>(
    a: impl Iterator<Item = &'a UiElement>,
    b: impl Iterator<Item = &'a UiElement>,
) -> bool {
    a.map(described_fields).eq(b.map(described_fields))
}

/// 文の頭 60 文字 (行に出す。改行は空白にする)
fn head60(s: &str) -> String {
    s.chars()
        .take(60)
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

/// 要素の読みの結果を、場の対照 `base` と比べて行の `result=` の中身にする。名前そのものは出さない
fn elements_result_text(r: &Result<Elements, ReadError>, base: &Elements) -> String {
    match r {
        Ok(e) => format!(
            "Ok n={} skipped={} truncated={} same={} same_flags={}",
            e.elements.len(),
            e.skipped,
            e.truncated,
            same_described(e.elements.iter(), base.elements.iter()),
            e.elements
                .iter()
                .map(flag_fields)
                .eq(base.elements.iter().map(flag_fields))
        ),
        Err(m) => format!("Err {}", head60(&m.to_string())),
    }
}

/// 木の読みの結果を、場の対照 `base` と比べて行の `result=` の中身にする (`n` は `nodes.len()`、`truncated` は
/// `node_cap_hit`。木はフラグを持たないので `same_flags` は出さない)
fn tree_result_text(r: &Result<UiTree, ReadError>, base: &UiTree) -> String {
    match r {
        Ok(t) => format!(
            "Ok n={} skipped={} truncated={} depth_cut={} same={}",
            t.nodes.len(),
            t.skipped,
            t.node_cap_hit,
            t.depth_cut,
            same_described(
                t.nodes.iter().map(|n| &n.element),
                base.nodes.iter().map(|n| &n.element)
            )
        ),
        Err(m) => format!("Err {}", head60(&m.to_string())),
    }
}

/// `UiaError` の種類だけ (`Probe(<TimedOut|Failed>)` の中身)
fn uia_error_kind(e: &UiaError) -> &'static str {
    match e {
        UiaError::TimedOut(_) => "TimedOut",
        UiaError::Failed(_) => "Failed",
    }
}

/// 計測の入口の戻りを行の `short_timeouts=<b> ms=<n> result=<...>` にする。probe 自体が Err なら
/// `short_timeouts=- ms=<呼び手の側で測った経過> result=Probe(<種類>)`
fn read_probe_text<T>(
    p: &Result<ReadProbe<T>, UiaError>,
    caller_ms: u128,
    result: impl FnOnce(&Result<T, ReadError>) -> String,
) -> String {
    match p {
        Ok(p) => format!(
            "short_timeouts={} ms={} result={}",
            p.short_timeouts,
            p.ms,
            result(&p.result)
        ),
        Err(e) => format!(
            "short_timeouts=- ms={caller_ms} result=Probe({})",
            uia_error_kind(e)
        ),
    }
}

/// 固まった窓の読みが最初の UIA の時間切れで打ち切ったと見なす、閉包で眠りを置いてから probe が返るまでの上限
/// (ミリ秒。D-110)。縮めた待ち (測って約 1000 ms) の 1 回分と、2 回目の待ちが入る (約 2000 ms) ことまでを許し、
/// 待ちの重なり (D-109 の測りで要素 11991 ms、木 8591 ms) を確実に落とす境
const ABORT_LIMIT_MS: u64 = 4000;

/// 場の対照 (D-109): 眠らせない同じ要素の読みが 3 要素 (`skipped` 0、打ち切りなし) を返すことを確かめ、
/// 結果と経過 (`base_ms`) を返す (場ができていなければ測らずに落ちる)
fn read_probe_elements_baseline(tag: &str, hwnd: usize) -> (Elements, u64) {
    let p = probe_elements(hwnd, &read_probe_query(), true, || {}).expect("眠らせない要素の計測");
    let base = p.result.clone().expect("眠らせない要素の読み");
    println!(
        "FIXTURE read_probe {tag}_base short_timeouts={} ms={} result=Ok n={} skipped={} truncated={}",
        p.short_timeouts,
        p.ms,
        base.elements.len(),
        base.skipped,
        base.truncated
    );
    assert_eq!(base.elements.len(), 3, "眠らせない要素の読み: {base:?}");
    assert_eq!(base.skipped, 0, "眠らせない要素の読み: {base:?}");
    assert!(!base.truncated, "眠らせない要素の読み: {base:?}");
    (base, p.ms)
}

/// 閉包の中で眠りを置き、置けたかと `stall` が返った時刻を残す (D-109 の (b)(d))。返るのは閉包と、2 つの共有の値
#[allow(clippy::type_complexity)]
fn stall_in_closure(
    f: &Fixture,
) -> (
    impl FnOnce() + Send + 'static,
    Arc<AtomicBool>,
    Arc<Mutex<Option<Instant>>>,
) {
    let s = f.win.staller();
    let stall_set = Arc::new(AtomicBool::new(false));
    let stalled_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let (flag, at) = (Arc::clone(&stall_set), Arc::clone(&stalled_at));
    let closure = move || {
        let ok = s.stall(READ_STALL);
        flag.store(ok, Ordering::SeqCst);
        if let Ok(mut g) = at.lock() {
            *g = Some(Instant::now());
        }
    };
    (closure, stall_set, stalled_at)
}

/// 閉包で眠りを置いた時刻から `returned` までのミリ秒 (置いていなければ None。D-110)
fn after_ms(stalled_at: &Mutex<Option<Instant>>, returned: Instant) -> Option<u64> {
    stalled_at.lock().ok().and_then(|g| *g).map(|t| {
        u64::try_from(returned.saturating_duration_since(t).as_millis()).unwrap_or(u64::MAX)
    })
}

/// 閉包で眠りを置いた時刻から `returned` までのミリ秒 (置いていなければ `-`)
fn after_ms_text(stalled_at: &Mutex<Option<Instant>>, returned: Instant) -> String {
    match after_ms(stalled_at, returned) {
        Some(ms) => ms.to_string(),
        None => "-".into(),
    }
}

/// 根を読んだ後に眠らせた読みの断言 (D-110 の (b)(d)): probe が Ok (上限の `TimedOut` で返ったら失敗)、`result` が
/// `Err(ReadError::TimedOut(m))` で m が `context` (根より下の読みで打ち切った印) を含み、眠りを置いてから返るまでが
/// `ABORT_LIMIT_MS` 未満
fn assert_aborted_below_root<T: std::fmt::Debug>(
    tag: &str,
    probe: &Result<ReadProbe<T>, UiaError>,
    context: &str,
    after: Option<u64>,
) {
    let p = probe
        .as_ref()
        .unwrap_or_else(|e| panic!("{tag}: 計測の入口が返らなかった (上限か失敗): {e:?}"));
    match &p.result {
        Err(ReadError::TimedOut(m)) => assert!(
            m.contains(context),
            "{tag}: 時間切れの文に「{context}」が無い (根より下で打ち切っていない。測りが無効): {m}"
        ),
        other => panic!("{tag}: 読みが時間切れで打ち切られていない: {other:?}"),
    }
    let after = after.unwrap_or_else(|| panic!("{tag}: 眠りを置いた時刻が無い"));
    assert!(
        after < ABORT_LIMIT_MS,
        "{tag}: 眠りを置いてから {after} ms で返った (上限 {ABORT_LIMIT_MS} ms。待ちが重なった)"
    );
}

/// 固まった窓の要素の読み (D-109 の (a)): 子つきのフィクスチャのスレッドを 12 秒眠らせてから、縮めた待ちの計測の入口で
/// 要素を読み、どこで何秒で終わったかを `FIXTURE read_probe a` の行に出す (重なりではなく打ち切りの位置を測る)。
/// 断言は場の対照、眠りを置けたこと、読みの始めで眠っていたこと、probe が Ok で返ったこと、`result` が
/// `Err(ReadError::TimedOut)` であること (根の読み (`ElementFromHandle`) の UIA の時間切れ。D-110)。前面化も入力もしない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_read_probe_stalled_before_find() {
    let f = Fixture::open_with_controls("read-probe-a");
    let hwnd = f.win.hwnd();
    let (base, base_ms) = read_probe_elements_baseline("a", hwnd);
    let stall_set = f.win.stall(READ_STALL);
    let stalled_before = f.win.is_stalled();
    let start = Instant::now();
    let probe = probe_elements(hwnd, &read_probe_query(), true, || {});
    let caller_ms = start.elapsed().as_millis();
    let stalled_after = f.win.is_stalled();
    let woke = wait_until(READ_WAKE_LIMIT, || !f.win.is_stalled());
    println!(
        "FIXTURE read_probe a {} stalled_before={stalled_before} stalled_after={stalled_after} stall_set={stall_set} woke={woke} base_ms={base_ms}",
        read_probe_text(&probe, caller_ms, |r| elements_result_text(r, &base))
    );
    assert!(stall_set, "眠りを置けなかった (空振り)");
    assert!(
        stalled_before,
        "読みの始めで眠っていない (空振り): before={stalled_before}"
    );
    let p = probe
        .as_ref()
        .unwrap_or_else(|e| panic!("a: 計測の入口が返らなかった (上限か失敗): {e:?}"));
    assert!(
        matches!(p.result, Err(ReadError::TimedOut(_))),
        "a: 読みの前に眠らせたのに時間切れでない: {:?}",
        p.result
    );
}

/// 固まった窓の要素の読み (D-109 の (b)): 縮めた待ちの計測の入口で要素を読み、根を読んだ後・子の繰り返しの前に
/// フィクスチャのスレッドを 12 秒眠らせて、子の読みで最初の UIA の時間切れで打ち切るかを `FIXTURE read_probe b` の行
/// (`after_ms` は眠りを置いた後から probe が返るまで) に出す。断言は場の対照、閉包で眠りを置けたこと、probe が Ok で
/// 返ったこと、`result` が `Err(ReadError::TimedOut(m))` で m が「子の要素の読み: 」を含むこと (眠りが根を読んだ後に
/// 入った確かめ)、`after_ms` が `ABORT_LIMIT_MS` 未満 (待ちが重ならない) こと (D-110)。前面化も入力もしない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_read_probe_stalled_after_root() {
    let f = Fixture::open_with_controls("read-probe-b");
    let hwnd = f.win.hwnd();
    let (base, base_ms) = read_probe_elements_baseline("b", hwnd);
    let (between, stall_set, stalled_at) = stall_in_closure(&f);
    let stalled_before = f.win.is_stalled();
    let start = Instant::now();
    let probe = probe_elements(hwnd, &read_probe_query(), true, between);
    let returned = Instant::now();
    let caller_ms = returned.duration_since(start).as_millis();
    let stalled_after = f.win.is_stalled();
    let woke = wait_until(READ_WAKE_LIMIT, || !f.win.is_stalled());
    let stall_set = stall_set.load(Ordering::SeqCst);
    println!(
        "FIXTURE read_probe b {} stalled_before={stalled_before} stalled_after={stalled_after} stall_set={stall_set} woke={woke} after_ms={} base_ms={base_ms}",
        read_probe_text(&probe, caller_ms, |r| elements_result_text(r, &base)),
        after_ms_text(&stalled_at, returned)
    );
    assert!(
        stall_set,
        "根の後の閉包で眠りを置けなかった (閉包が呼ばれないか、置けない。空振り)"
    );
    assert_aborted_below_root(
        "b",
        &probe,
        "子の要素の読み: ",
        after_ms(&stalled_at, returned),
    );
}

/// 固まった窓の本番の要素の読み (D-109 の (c)): フィクスチャのスレッドを 6 秒眠らせてから本番の `elements` (既定の
/// 待ち) を読み、経過と結果を `FIXTURE read_probe c` の行に出す (既定の待ちが眠りより短く切れずに、明けるまで待つか)。
/// 断言は場の対照 (眠らせない本番の読みが 3 要素)、眠りを置けたこと、読みの始めで眠っていたことだけ。`Ok` も
/// `Err(Failed)` も `Err(TimedOut)` も行に出して通す。前面化も入力もしない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_elements_on_stalled_fixture() {
    let f = Fixture::open_with_controls("read-probe-c");
    let hwnd = f.win.hwnd();
    let start = Instant::now();
    let base = uia_elements(hwnd, &read_probe_query()).expect("眠らせない本番の要素の読み");
    let base_ms = start.elapsed().as_millis();
    println!(
        "FIXTURE read_probe c_base ms={base_ms} result=Ok n={} skipped={} truncated={}",
        base.elements.len(),
        base.skipped,
        base.truncated
    );
    assert_eq!(base.elements.len(), 3, "眠らせない本番の読み: {base:?}");
    assert_eq!(base.skipped, 0, "眠らせない本番の読み: {base:?}");
    assert!(!base.truncated, "眠らせない本番の読み: {base:?}");
    let stall_set = f.win.stall(FOCUS_STALL);
    let stalled_before = f.win.is_stalled();
    let start = Instant::now();
    let r = uia_elements(hwnd, &read_probe_query());
    let ms = start.elapsed().as_millis();
    let stalled_after = f.win.is_stalled();
    let woke = wait_until(FOCUS_WAKE_LIMIT, || !f.win.is_stalled());
    let result = match &r {
        Ok(e) => elements_result_text(&Ok(e.clone()), &base),
        Err(UiaError::Failed(m)) => format!("Err {}", head60(m)),
        Err(e @ UiaError::TimedOut(_)) => format!("Probe({})", uia_error_kind(e)),
    };
    println!(
        "FIXTURE read_probe c ms={ms} result={result} stalled_before={stalled_before} stalled_after={stalled_after} stall_set={stall_set} woke={woke} base_ms={base_ms}"
    );
    assert!(stall_set, "眠りを置けなかった (空振り)");
    assert!(
        stalled_before,
        "読みの始めで眠っていない (空振り): before={stalled_before}"
    );
}

/// 固まった窓の木の読み (D-109 の (d)): 縮めた待ちの計測の入口で木 (深さ 3、上限 20) を読み、根の子を取れた後・最初の子の
/// `describe` の前にフィクスチャのスレッドを 12 秒眠らせて、子の読みで最初の UIA の時間切れで打ち切るかを
/// `FIXTURE read_probe d` の行に出す。断言は場の対照 (眠らせない同じ読みが 3 ノードで `skipped` 0)、閉包で眠りを
/// 置けたこと、probe が Ok で返ったこと、`result` が `Err(ReadError::TimedOut(m))` で m が「深さ 1 の要素の読み: 」を
/// 含むこと (眠りが根を読んだ後に入った確かめ)、`after_ms` が `ABORT_LIMIT_MS` 未満 (待ちが重ならない) こと (D-110)。
/// 前面化も入力もしない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_read_probe_stalled_before_tree_child() {
    let f = Fixture::open_with_controls("read-probe-d");
    let hwnd = f.win.hwnd();
    let bp = probe_tree(
        hwnd,
        READ_PROBE_TREE_DEPTH,
        READ_PROBE_TREE_NODES,
        true,
        || {},
    )
    .expect("眠らせない木の計測");
    let base = bp.result.clone().expect("眠らせない木の読み");
    let base_ms = bp.ms;
    println!(
        "FIXTURE read_probe d_base short_timeouts={} ms={base_ms} result=Ok n={} skipped={} truncated={} depth_cut={}",
        bp.short_timeouts,
        base.nodes.len(),
        base.skipped,
        base.node_cap_hit,
        base.depth_cut
    );
    assert_eq!(base.nodes.len(), 3, "眠らせない木の読み: {base:?}");
    assert_eq!(base.skipped, 0, "眠らせない木の読み: {base:?}");
    let (before_child_read, stall_set, stalled_at) = stall_in_closure(&f);
    let stalled_before = f.win.is_stalled();
    let start = Instant::now();
    let probe = probe_tree(
        hwnd,
        READ_PROBE_TREE_DEPTH,
        READ_PROBE_TREE_NODES,
        true,
        before_child_read,
    );
    let returned = Instant::now();
    let caller_ms = returned.duration_since(start).as_millis();
    let stalled_after = f.win.is_stalled();
    let woke = wait_until(READ_WAKE_LIMIT, || !f.win.is_stalled());
    let stall_set = stall_set.load(Ordering::SeqCst);
    println!(
        "FIXTURE read_probe d {} stalled_before={stalled_before} stalled_after={stalled_after} stall_set={stall_set} woke={woke} after_ms={} base_ms={base_ms}",
        read_probe_text(&probe, caller_ms, |r| tree_result_text(r, &base)),
        after_ms_text(&stalled_at, returned)
    );
    assert!(
        stall_set,
        "最初の子の読みの前の閉包で眠りを置けなかった (閉包が呼ばれないか、置けない。空振り)"
    );
    assert_aborted_below_root(
        "d",
        &probe,
        "深さ 1 の要素の読み: ",
        after_ms(&stalled_at, returned),
    );
}

/// 重なりの一覧に、同じ窓が 2 度入っていないことを確かめる (`EnumWindows` の窓に、たどって見つけた窓を足す。D-251)
fn assert_no_repeated_hwnd(stack: &[StackWindow]) {
    let mut seen = std::collections::HashSet::new();
    let repeated: Vec<usize> = stack
        .iter()
        .map(|w| w.info.hwnd)
        .filter(|&h| !seen.insert(h))
        .collect();
    assert!(
        repeated.is_empty(),
        "重なりの一覧に同じ窓が 2 度入っている: {repeated:x?}"
    );
}

/// 撮影の判定の重なりの一覧 (D-077): フィクスチャ (題名つきのツールウィンドウ) が `stack_windows` に、`describe` と同じ
/// 枠の矩形で、題名なしで出る。フィクスチャ専用の装置の `stack_windows` は、一覧の門 (OutOfScope) で断らずに
/// フィクスチャだけを返す。読み取りだけ (入力も撮影もしない)。
/// 一覧に出ない窓を足しても (D-251)、フィクスチャは `listed` が真で、同じ窓は 2 度入らず、`listed` が真の窓は
/// `EnumWindows` の並びのまま。候補の窓などを出していないときは足す窓が無い (`unlisted=0`) ことがあるので、一覧に出ない
/// 窓が先に並ぶことは、ここでは確かめていない (変換中の撮影のテストが見る)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_stack_windows_report_fixture_frame_untitled() {
    let f = Fixture::open("stack");
    let hwnd = f.win.hwnd();
    let stack = window::stack_windows().expect("重なりの一覧");
    // 並びを比べるので、間を空けずに読む
    let top_level = window::top_level_hwnds();
    let me = stack
        .iter()
        .find(|w| w.info.hwnd == hwnd)
        .expect("フィクスチャが重なりの一覧に出る");
    let expected = window::describe(hwnd)
        .and_then(|d| d.rect)
        .expect("フィクスチャの枠の矩形");
    assert_eq!(me.rect, expected, "枠の矩形が describe と一致する");
    assert!(
        me.info.title.is_empty(),
        "題名は読まない: {:?}",
        me.info.title
    );
    assert_eq!(me.info.pid, std::process::id());
    assert!(me.listed, "フィクスチャは EnumWindows の一覧の窓: {me:?}");
    assert_no_repeated_hwnd(&stack);
    // 2 回の読みの間に出た窓と閉じた窓を除くため、両方にある窓だけで比べる
    let listed: Vec<usize> = stack
        .iter()
        .filter(|w| w.listed)
        .map(|w| w.info.hwnd)
        .collect();
    let common = |from: &[usize], other: &[usize]| -> Vec<usize> {
        from.iter().copied().filter(|h| other.contains(h)).collect()
    };
    assert_eq!(
        common(&listed, &top_level),
        common(&top_level, &listed),
        "listed が真の窓の並びが EnumWindows の並びと同じ"
    );
    let fixture_only = Win32Desktop::for_fixture(f.scope())
        .stack_windows()
        .expect("フィクスチャ専用の装置は断らない");
    assert_eq!(fixture_only.len(), 1, "フィクスチャだけ: {fixture_only:?}");
    assert_eq!(fixture_only[0].info.hwnd, hwnd);
    assert!(fixture_only[0].info.title.is_empty());
    println!(
        "FIXTURE stack {} windows, fixture rect={} see_through={} class={} fixture_only={} unlisted={}",
        stack.len(),
        me.rect,
        me.see_through,
        me.info.class,
        fixture_only.len(),
        stack.len() - listed.len()
    );
}

/// 隠れの 7 の detail (D-135) の前提: 隠れの点で `at_point` が返す窓 (根) を、重なりの一覧 (`stack_windows`) で
/// hwnd で引け、その矩形が `describe` の枠の矩形と一致する。読み取りだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_at_point_root_is_listed_in_stack_windows() {
    let f = Fixture::open("at-point-stack");
    let hwnd = f.win.hwnd();
    let frame = window::describe(hwnd)
        .and_then(|d| d.rect)
        .expect("フィクスチャの枠の矩形");
    let center = frame.center();
    let at = window::at_point(center).expect("中央の点の窓");
    assert_eq!(at.hwnd, hwnd, "中央の点の窓はフィクスチャ");
    let stack = window::stack_windows().expect("重なりの一覧");
    let listed = stack
        .iter()
        .find(|w| w.info.hwnd == at.hwnd)
        .expect("点の窓が重なりの一覧に出る");
    assert_eq!(listed.rect, frame, "一覧の矩形が describe の枠と一致する");
    println!(
        "FIXTURE at_point_stack point={},{} hwnd={:#x} rect={} see_through={} stack={}",
        center.x,
        center.y,
        at.hwnd,
        listed.rect,
        listed.see_through,
        stack.len()
    );
}

/// 撮影の隠れの判定の読みの口 (D-142): フィクスチャ A の一部に重ねてフィクスチャ B を開く (`FixtureWindow::open` は
/// `WS_EX_TOPMOST | WS_EX_TOOLWINDOW` で、窓ごとに別のスレッドで動く)。重なりの点の窓は B で pid は A と同じ、
/// B の `cover_traits` は `plain_top` が偽 (ツールウィンドウ) で `see_through` が偽、A と B のスレッドは
/// どちらも読めて互いに違う (別のスレッドの同じ pid の窓は D-142 で飛ばさない、の前提)。読み取りだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_cover_traits_of_tool_window() {
    let a = Fixture::open("cover-a");
    let b = Fixture::open_at("cover-b", 320);
    let (ha, hb) = (a.win.hwnd(), b.win.hwnd());
    let frame_a = window::describe(ha)
        .and_then(|d| d.rect)
        .expect("A の枠の矩形");
    let frame_b = window::describe(hb)
        .and_then(|d| d.rect)
        .expect("B の枠の矩形");
    // B の左端の少し内側で、A の枠の中にもある点 (重なり)
    let p = Point::new(frame_b.x + 10, frame_b.center().y);
    assert!(frame_a.contains(p), "点が A の枠の中: {p:?} {frame_a}");
    let at = window::at_point(p).expect("重なりの点の窓");
    assert_eq!(at.hwnd, hb, "重なりの点の窓は後から開いた B");
    // A の中央は B の左端の列に当たる (320 ずらしで幅 640) ので、B に掛からない A の左寄りの点で A を引く
    let pa = Point::new(frame_a.x + 10, frame_a.center().y);
    assert!(!frame_b.contains(pa), "点が B の枠の外: {pa:?} {frame_b}");
    let a_info = window::at_point(pa).expect("A の左寄りの点の窓");
    assert_eq!(a_info.hwnd, ha, "A の左寄りの点の窓は A");
    assert_eq!(at.pid, a_info.pid, "A と B は同じ pid");
    let traits = window::cover_traits(hb).expect("B の性質が読める");
    assert!(!traits.plain_top, "B はツールウィンドウ: {traits:?}");
    assert!(!traits.see_through, "B は透けない: {traits:?}");
    let ta = window::window_thread(ha).expect("A のスレッドが読める");
    let tb = window::window_thread(hb).expect("B のスレッドが読める");
    assert_ne!(ta, tb, "A と B は別のスレッド");
    println!(
        "FIXTURE cover_traits point={},{} a={ha:#x} b={hb:#x} pid={} traits={traits:?} thread_a={ta} thread_b={tb}",
        p.x, p.y, at.pid
    );
}

/// `screenshot` の `window` と `region` の併用の 1 回の JSON (D-178)。対象はフィクスチャ A を題名で名指しする
/// (A と B は同じ実行ファイル)。`path` は target/test-tmp の下
fn window_region_shot(title: &str, region: Rect, tag: &str) -> String {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp")
        .join(format!(
            "fixture-window-region-{tag}-{}.png",
            std::process::id()
        ));
    format!(
        r#"{{"type":"screenshot","path":{},"window":{{"process":{},"title":{}}},"region":{{"x":{},"y":{},"w":{},"h":{}}}}}"#,
        serde_json::to_string(&out.display().to_string()).unwrap(),
        serde_json::to_string(&test_exe_name()).unwrap(),
        serde_json::to_string(title).unwrap(),
        region.x,
        region.y,
        region.w,
        region.h
    )
}

/// 撮影の window と region の併用 (D-178): フィクスチャ A の右側に B を重ねる (B は別スレッドの窓なので、同じ pid でも
/// `same_app_popup` に当たらず覆いに数える。`fixture_real_cover_traits_of_tool_window` が確かめている)。
/// (a) A の左の覆われていない所の region は撮れて、結果の window が A、矩形が region (窓の他の所の覆いで断らない)
/// (b) B に覆われた所の region は 7 (隠れ。間引きが region の中を見ている)
/// (c) A の外へはみ出す (画面の内側の) region は 12 で reason が `region_outside_window` (撮らない)。
/// (c) の回だけ、方針の allow.regions を A とはみ出し分を含む矩形に広げる (A だけだと矩形の規則の 4 で止まり 12 に届かない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_capture_window_region_judges_only_region() {
    let a = Fixture::open("wr-a");
    let b = Fixture::open_at("wr-b", 320);
    let title_a = format!("ai-cu fixture wr-a {}", std::process::id());
    let hb = b.win.hwnd();
    let frame_b = window::describe(hb)
        .and_then(|d| d.rect)
        .expect("B の枠の矩形");
    let c = a.client;
    // (a) A の左寄り。B の枠に掛からない
    let left = Rect::new(c.x + 20, c.y + 20, 200, 200);
    assert!(
        left.intersection(&frame_b).is_none(),
        "左の region は B の外: {left} {frame_b}"
    );
    // (b) B の左端の少し内側から。A のクライアント領域の中で、B の枠の中
    let right = Rect::new(frame_b.x + 20, c.y + 20, 100, 100);
    assert!(
        c.contains_rect(&right) && frame_b.contains_rect(&right),
        "右の region は A の中で B に覆われる: {right} A={c} B={frame_b}"
    );
    // (c) A の右端から 50 px はみ出す
    let outside = Rect::new(c.x + c.w as i32 - 50, c.y + 20, 100, 100);
    let primary = screen::primary_screen().expect("主モニタ");
    let wide = Rect::new(c.x, c.y, c.w + 50, c.h);
    assert!(
        primary.contains_rect(&wide) && wide.contains_rect(&outside) && !c.contains_rect(&outside),
        "はみ出す region は画面の内側で A の外: {outside} A={c} wide={wide}"
    );

    let ra = a.execute(&window_region_shot(&title_a, left, "a"));
    let rb = a.execute(&window_region_shot(&title_a, right, "b"));
    let rc = a.execute_with(
        &fixture_policy(wide, |_| {}),
        &window_region_shot(&title_a, outside, "c"),
    );
    let show = |r: &Result<RunReport, AppError>| match r {
        Ok(_) => "ok".to_string(),
        Err(e) => format!("exit={} reason={:?}", e.kind.exit_code(), e.reason),
    };
    println!(
        "FIXTURE window_region a={} left={left} b={} right={right} cover={hb:#x} c={} outside={outside} window_a={c}",
        show(&ra),
        show(&rb),
        show(&rc)
    );

    let report = ra.expect("(a) 覆われていない region は撮れる");
    let shot = &report.screenshots[0];
    assert_eq!(
        (shot.x, shot.y, shot.width, shot.height),
        (left.x, left.y, left.w, left.h),
        "(a) 撮った矩形は region"
    );
    assert_eq!(
        shot.window.as_ref().map(|w| w.hwnd),
        Some(a.win.hwnd()),
        "(a) 撮った窓は A"
    );

    let e = rb.expect_err("(b) B に覆われた region は撮らない");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "(b) 隠れは 7: {e}");
    let d = e.detail.as_deref().expect("(b) detail");
    assert_eq!(
        d["window"]["hwnd"].as_u64(),
        Some(hb as u64),
        "(b) 覆う窓は B: {d}"
    );
    let (px, py) = (
        d["point"]["x"].as_i64().expect("point.x") as i32,
        d["point"]["y"].as_i64().expect("point.y") as i32,
    );
    assert!(
        right.contains(Point::new(px, py)),
        "(b) 隠れを見つけた点は region の中: ({px},{py}) {right}"
    );

    let e = rc.expect_err("(c) A の外へはみ出す region は撮らない");
    assert_eq!(e.kind, ErrorKind::WindowNotFound, "(c) 12: {e}");
    assert_eq!(
        e.reason,
        Some(reason::REGION_OUTSIDE_WINDOW),
        "(c) reason: {e}"
    );
}

/// 撮影から外れる窓 (D-077): 層付きでないフィクスチャでも `GetWindowDisplayAffinity` が成功して値を返すこと
/// (文書には「層付きの窓でだけ成功する」とあり、失敗すると外れた窓を覆いに数えて奥の deny の窓が写る) と、
/// `WDA_EXCLUDEFROMCAPTURE` を付けると重なりの一覧で覆いとみなさないことを確かめる。付けるのは自分の窓だけで、
/// 最後に `WDA_NONE` に戻す。入力も撮影もしない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_capture_excluded_fixture_is_not_a_cover() {
    const WDA_NONE: u32 = 0;
    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;
    let f = Fixture::open("affinity");
    let hwnd = f.win.hwnd();
    let before = window::display_affinity(hwnd);
    // 付ける前は覆い (前後の差がアフィニティによるものだと言うため)
    let cover_before = window::stack_window(hwnd).map(|w| w.see_through);
    let set = f.win.set_display_affinity(WDA_EXCLUDEFROMCAPTURE);
    let after = window::display_affinity(hwnd);
    let me = window::stack_window(hwnd);
    let reset = f.win.set_display_affinity(WDA_NONE);
    println!(
        "FIXTURE affinity before={before:?} see_through_before={cover_before:?} set={set} after={after:?} see_through={:?} reset={reset}",
        me.as_ref().map(|w| w.see_through)
    );
    assert_eq!(before, Some(WDA_NONE), "層付きでない普通の窓でも読める");
    assert_eq!(cover_before, Some(false), "付ける前は覆いとみなす");
    assert!(set, "自分の窓に WDA_EXCLUDEFROMCAPTURE を付けられる");
    assert_eq!(after, Some(WDA_EXCLUDEFROMCAPTURE));
    assert_eq!(
        me.map(|w| w.see_through),
        Some(true),
        "撮影から外れる窓は覆いとみなさない"
    );
    assert!(reset);
}

/// 窓のリージョン (D-112): フィクスチャに `SetWindowRgn` でリージョンを付け、重なりの一覧の 1 窓 (`stack_window`) が
/// 枠まるごとの矩形では覆い (`see_through` が偽)、枠の一部の矩形と楕円では覆いでない (真)、外すと覆いに戻ることと、
/// どれでも `rect` が付ける前と同じ (リージョンで縮めない) ことを確かめる。フィクスチャは見えない縁の無い
/// `WS_POPUP | WS_BORDER` なので、`GetWindowRect` と DWM の枠の左上が同じという前提で、枠まるごとの矩形を
/// `Rect::new(0, 0, before.w, before.h)` にする (違えば (b) で落ちる)。値を全部取ってから外し、断言はその後。
/// 付けるのは自分の窓だけで、入力も撮影もしない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_window_region_drops_partial_cover() {
    let f = Fixture::open("region");
    let hwnd = f.win.hwnd();
    let read = || window::stack_window(hwnd).map(|w| (w.rect, w.see_through));
    // (a) 付ける前
    let a = read();
    let before = a.map(|(r, _)| r).expect("フィクスチャが重なりの一覧に出る");
    // (b) 枠まるごと
    let set_full = f
        .win
        .set_region(FixtureRegion::Rect(Rect::new(0, 0, before.w, before.h)));
    let b = read();
    // (c) 枠の一部の矩形
    let set_part = f
        .win
        .set_region(FixtureRegion::Rect(Rect::new(10, 20, 300, 200)));
    let c = read();
    // (d) 楕円
    let set_ellipse = f.win.set_region(FixtureRegion::Ellipse);
    let d = read();
    // (e) 外した後
    let set_clear = f.win.set_region(FixtureRegion::Clear);
    let e = read();
    let see = |v: Option<(Rect, bool)>| v.map(|(_, s)| s);
    let rects_same = [a, b, c, d, e]
        .iter()
        .all(|v| v.map(|(r, _)| r) == Some(before));
    println!(
        "FIXTURE region before={before:?} full_see={:?} part_see={:?} ellipse_see={:?} cleared_see={:?} rects_same={rects_same}",
        see(b),
        see(c),
        see(d),
        see(e)
    );
    assert!(
        set_full && set_part && set_ellipse && set_clear,
        "自分の窓にリージョンを付け外しできる (full={set_full} part={set_part} ellipse={set_ellipse} clear={set_clear})"
    );
    assert_eq!(see(a), Some(false), "付ける前は覆いとみなす");
    assert_eq!(
        see(b),
        Some(false),
        "枠まるごとのリージョンは覆いとみなす (before={before:?}。GetWindowRect と DWM の枠の左上が同じ前提)"
    );
    assert_eq!(
        see(c),
        Some(true),
        "枠の一部の矩形のリージョンは覆いとみなさない"
    );
    assert_eq!(see(d), Some(true), "楕円のリージョンは覆いとみなさない");
    assert_eq!(see(e), Some(false), "リージョンを外すと覆いに戻る");
    assert!(
        rects_same,
        "rect はリージョンで縮めない (before={before:?} a={a:?} b={b:?} c={c:?} d={d:?} e={e:?})"
    );
}

/// 撮影の判定の実機テスト (D-077、D-115) の設定: テストの実行ファイル名を deny.processes に書く (撮影は有効)
fn deny_own_process_policy(source: &'static str) -> Policy {
    deny_process_policy(&test_exe_name(), source)
}

/// 実行ファイル名 `process` を deny.processes に書いた設定 (撮影は有効。D-077)
fn deny_process_policy(process: &str, source: &'static str) -> Policy {
    let cfg = Config::parse(&format!(
        "version = 1\n[general]\ncapture_enabled = true\n[deny]\nprocesses = ['{process}']\n"
    ))
    .expect("テストの設定");
    let policy = Policy::new(vec![Layer::from_config(&cfg, source).unwrap()]);
    assert!(policy.has_window_deny());
    policy
}

/// 撮影の判定 (D-077): テストの実行ファイル名を deny.processes に書いた設定で、実際の重なりの一覧を読み、フィクスチャの
/// 枠の右端の内側 1 ピクセルにかかる矩形は断り (フィクスチャが見えている)、右端のすぐ外に接する矩形は通す。フィクスチャは
/// 最前面のツールウィンドウなので、ほかの窓に覆われない前提 (`open` の作法)。読み取りと判定だけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_sensitive_window_check_refuses_rect_touching_denied_fixture() {
    let f = Fixture::open("sensitive");
    let hwnd = f.win.hwnd();
    let policy = deny_own_process_policy("sensitive");
    let stack = window::stack_windows().expect("重なりの一覧");
    let r = stack
        .iter()
        .find(|w| w.info.hwnd == hwnd)
        .map(|w| w.rect)
        .expect("フィクスチャが重なりの一覧に出る");
    let mid_y = r.y + r.h as i32 / 2;
    let inside = Rect::new(r.x + r.w as i32 - 1, mid_y, 10, 10);
    let outside = Rect::new(r.x + r.w as i32, mid_y, 10, 10);
    let hit = run::sensitive_window(&stack, &policy, &inside, &[], None);
    let (info, visible) = hit
        .clone()
        .expect("右端の内側 1 ピクセルにかかる矩形は断る");
    assert_eq!(info.hwnd, hwnd, "断る窓はフィクスチャ: {info:?}");
    let overlap = inside.intersection(&r).expect("右端の 1 ピクセルの重なり");
    assert_eq!(overlap.w, 1);
    assert!(
        overlap.contains_rect(&visible),
        "見えている部分は重なりの中: {visible} / {overlap}"
    );
    let miss = run::sensitive_window(&stack, &policy, &outside, &[], None);
    assert!(
        miss.as_ref().is_none_or(|(w, _)| w.hwnd != hwnd),
        "右端のすぐ外に接する矩形ではフィクスチャを数えない: {miss:?}"
    );
    assert!(miss.is_none(), "ほかに deny の窓は無い: {miss:?}");
    println!(
        "FIXTURE sensitive rect={r} inside={inside} visible={visible} outside={outside} hit={} miss={}",
        hit.is_some(),
        miss.is_some()
    );
}

/// ゴーストを待つ上限 (下調べでは眠らせてから約 5〜6 秒で出た。D-115)
const GHOST_APPEAR_LIMIT: Duration = Duration::from_secs(8);
/// フィクスチャを眠らせる長さ (ゴーストを待つ上限より長く、判定を読み終えるまで眠りが続くように)
const GHOST_STALL: Duration = Duration::from_secs(9);

/// `stack` のうち、矩形が `r` と同じゴーストの窓 (`is_ghost_window`) の最初のもの (ゴーストは元の窓と同じ矩形に出る。重なるだけの別のアプリのゴーストを拾わない)
fn ghost_over(stack: &[StackWindow], r: &Rect) -> Option<StackWindow> {
    stack
        .iter()
        .find(|w| run::is_ghost_window(&w.info) && w.rect == *r)
        .cloned()
}

/// 撮影の判定のゴースト (D-115): テストの実行ファイル名を deny.processes に書いた設定で、フィクスチャを眠らせて OS に
/// ゴーストの窓 (クラス Ghost) を出させ、フィクスチャの枠の中央の矩形が、そのゴーストの窓で断られることを確かめる。
/// 応答 (`hung`) をすべて偽にした写しでは通る (変える前の判定ではゴーストが不透明な覆いになり、漏れていた)。
/// 眠りが明けるとフィクスチャの矩形に重なるゴーストが消え、`hung` が偽に戻ることも確かめる。読み取りと判定だけ
/// (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_ghost_of_hung_denied_fixture_is_refused() {
    let f = Fixture::open("ghost");
    let hwnd = f.win.hwnd();
    let policy = deny_own_process_policy("ghost");
    let r = window::stack_windows()
        .expect("重なりの一覧")
        .iter()
        .find(|w| w.info.hwnd == hwnd)
        .map(|w| w.rect)
        .expect("フィクスチャが重なりの一覧に出る");
    assert!(f.win.stall(GHOST_STALL), "眠りの印が立たない");
    let start = Instant::now();
    // 待ちの条件に hung を入れない (対照で hung を偽にしたとき、判定の assert で落ちるように)
    let (stack, ghost) = loop {
        let stack = window::stack_windows().expect("重なりの一覧");
        if let Some(g) = ghost_over(&stack, &r) {
            break (stack, g);
        }
        assert!(
            start.elapsed() < GHOST_APPEAR_LIMIT,
            "ゴーストが出ない ({} ms 待った)",
            start.elapsed().as_millis()
        );
        std::thread::sleep(Duration::from_millis(250));
    };
    let waited_ms = start.elapsed().as_millis();
    // (0) 元の窓は見えたまま (cloaked でもなく) 一覧に残る前提 (hung は見ない)
    let me = stack
        .iter()
        .find(|w| w.info.hwnd == hwnd)
        .cloned()
        .expect("ゴーストが出ている間もフィクスチャが重なりの一覧に残る");
    let pos = |s: &[StackWindow], h: usize| s.iter().position(|w| w.info.hwnd == h);
    let ghost_pos = pos(&stack, ghost.info.hwnd);
    let fixture_pos = pos(&stack, hwnd);
    let c = r.center();
    let mid = Rect::new(c.x - 5, c.y - 5, 10, 10);
    // 実の並びのまま: ゴーストが前でも後ろでも断る (後ろなら元の deny の窓自身が見えて当たる。D-115 の追記)
    let actual_hit = run::sensitive_window(&stack, &policy, &mid, &[], None);
    assert!(
        actual_hit.is_some(),
        "実の並びで断らない: ghost_pos={ghost_pos:?} fixture_pos={fixture_pos:?}"
    );
    // ゴーストが実の並びで前に立つ回は、実の一覧のまま新しい規則で当たる (前のゴーストが先に当たる)
    if ghost_pos < fixture_pos {
        assert!(
            actual_hit
                .as_ref()
                .is_some_and(|(w, _)| w.hwnd == ghost.info.hwnd),
            "ゴーストが前に立つ実の並びで、ゴーストで断らない: {actual_hit:?}"
        );
    }
    // 下調べ (Python の窓) ではゴーストが元の窓の真前に立った。その並びを、実の読みの値のまま作る
    // (フィクスチャの項をゴーストのすぐ後ろに動かす)。ai-cu のフィクスチャでもゴーストは前に立つ回と後ろに立つ回が
    // あった (D-115 の追記) ので、並べ替えて、どちらの回でもゴーストの規則を撃つ
    let mut front: Vec<StackWindow> = stack
        .iter()
        .filter(|w| w.info.hwnd != hwnd)
        .cloned()
        .collect();
    let gi = pos(&front, ghost.info.hwnd).expect("ゴーストは一覧にある");
    front.insert(gi + 1, me.clone());
    // (1) ゴーストが前の並びでは、枠の中央の 10x10 はゴーストで断る
    let hit = run::sensitive_window(&front, &policy, &mid, &[], None);
    let (info, _) = hit
        .clone()
        .expect("Some で無い: 応答しない deny の窓のゴーストで断らない");
    assert!(
        run::is_ghost_window(&info),
        "断る窓はゴースト: {info:?} ghost={ghost:?}"
    );
    assert_eq!(
        info.hwnd, ghost.info.hwnd,
        "断る窓は待ちで見つけたゴースト: {info:?}"
    );
    // (2) フィクスチャは応答しない
    assert!(me.hung, "眠っているフィクスチャの hung が真: {me:?}");
    // (3) ゴーストは不透明な覆いに数えられている (ゴーストが前に立つと、変える前は元の窓を隠して漏れていた前提)
    assert!(!ghost.see_through, "ゴーストは覆い: {ghost:?}");
    // (4) ゴーストが前の並びで hung をすべて偽にした写しでは通る (変える前の判定)
    let unhung: Vec<StackWindow> = front
        .iter()
        .cloned()
        .map(|mut w| {
            w.hung = false;
            w
        })
        .collect();
    let unhung_hit = run::sensitive_window(&unhung, &policy, &mid, &[], None);
    assert!(
        unhung_hit.is_none(),
        "hung を偽にした写しでは通る: {unhung_hit:?}"
    );
    println!(
        "FIXTURE ghost fixture={r} ghost={} ghost_pid={} ghost_process={:?} ghost_see_through={} ghost_elevated={:?} ghost_hung={} hung=true ghost_pos={ghost_pos:?} fixture_pos={fixture_pos:?} actual_hit_class={:?} hit_class={:?} unhung_hit={:?} waited_ms={waited_ms}",
        ghost.rect,
        ghost.info.pid,
        ghost.info.process,
        ghost.see_through,
        ghost.info.elevated,
        ghost.hung,
        actual_hit.map(|(w, _)| w.class),
        info.class,
        unhung_hit.map(|(w, _)| w.class),
    );
    // 眠りが明けるのを最大 5 秒待つ
    let wake = Instant::now();
    while f.win.is_stalled() {
        assert!(wake.elapsed() < Duration::from_secs(5), "眠りが明けない");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 明けた後、フィクスチャの矩形と同じゴーストが消え、hung が偽に戻る (最大 3 秒。デスクトップ全体は見ない:
    // 利用者の別のアプリのゴーストで落ちないため)。どちらが先に起きたかを 20 ms ごとの読みで測る (hung が先に
    // 偽になりゴーストが残る間は、ゴーストが前に立つ並びなら判定が通ってしまう。win32-reviewer の指摘、D-115)
    let after = Instant::now();
    let mut unhung_ms: Option<u128> = None;
    let mut gone_ms: Option<u128> = None;
    let mut gap_reads = 0u32;
    loop {
        let stack = window::stack_windows().expect("重なりの一覧");
        let left = ghost_over(&stack, &r);
        let hung = stack.iter().find(|w| w.info.hwnd == hwnd).map(|w| w.hung);
        let now = after.elapsed().as_millis();
        if hung == Some(false) && unhung_ms.is_none() {
            unhung_ms = Some(now);
        }
        if left.is_none() && gone_ms.is_none() {
            gone_ms = Some(now);
        }
        if hung == Some(false) && left.is_some() {
            gap_reads += 1;
        }
        if left.is_none() && hung == Some(false) {
            break;
        }
        assert!(
            after.elapsed() < Duration::from_secs(3),
            "眠りが明けた後もゴーストか hung が残る: ghost={left:?} hung={hung:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    println!(
        "FIXTURE ghost_recover unhung_ms={unhung_ms:?} ghost_gone_ms={gone_ms:?} gap_reads={gap_reads}"
    );
}

/// 窓の持ち主 (D-074): フィクスチャ (ツールウィンドウなので一覧に出ない) を SW_HIDE で隠した後も、その持ち主として
/// テストのプロセスの pid と実行ファイル名が出る (トレイに隠したのと同じ、見えない窓)。枠なしのフィクスチャ
/// (`open_without_frame`) で開くので、テストのプロセスはフィクスチャのほかに見えるトップレベルの窓を持たない (D-094)。
/// だから自分の pid が出るのは見えない窓から。ただし既定の IME 窓なども同じ pid を
/// 出すので、pid だけではフィクスチャ自身を確かめられない。隠したフィクスチャのハンドルが、見えるかで絞らない列挙
/// (`top_level_hwnds`) に入ることも確かめる。読み取りだけ (隠すのは自分の窓)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_window_owners_include_own_hidden_window() {
    let f = Fixture::open_without_frame("owners");
    f.win.hide();
    assert!(!f.win.is_visible(), "SW_HIDE の後は見えない");
    assert!(
        window::top_level_hwnds().contains(&f.win.hwnd()),
        "隠したフィクスチャも、見えるかで絞らない列挙に入る"
    );
    let me = std::process::id();
    let owners = window::window_owners();
    let mine: Vec<_> = owners.iter().filter(|o| o.pid == me).collect();
    assert_eq!(mine.len(), 1, "pid ごとに 1 つ: {mine:?}");
    let exe = std::env::current_exe().expect("実行ファイルのパス");
    let exe_name = exe
        .file_name()
        .expect("ファイル名")
        .to_string_lossy()
        .into_owned();
    assert!(
        mine[0].process.eq_ignore_ascii_case(&exe_name),
        "{} と {exe_name}",
        mine[0].process
    );
    println!(
        "FIXTURE window_owners {} owners, self={}",
        owners.len(),
        mine[0].process
    );
}

/// 隠れた窓の一覧 (D-099): フィクスチャが見えている間は `hidden_top_windows` に入らず、SW_HIDE で隠した後は
/// そのハンドルが `cloaked: false` (hidden) で、自分の pid、フィクスチャのクラス、空でない題名とともに入る。
/// 自分のプロセスの隠れた窓 (フィクスチャを除く) のクラスも出す (雑音のクラス `IME`、`MSCTFIME UI` の推定を
/// 確かめるため)。枠なしのフィクスチャで開く (自分の枠の窓を数えに入れない。D-094)。読み取りだけ (隠すのは自分の窓)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_hidden_top_windows_include_hidden_fixture() {
    let f = Fixture::open_without_frame("hidden-list");
    let hwnd = f.win.hwnd();
    assert!(f.win.is_visible(), "開いた直後は見えている");
    // 見えている窓の列挙 (stack_windows。題名やツールウィンドウで絞らない) と隠れた窓の列挙の、ちょうど一方に入る
    // (判定の元が hidden_state 1 つであることの実機の確かめ。D-099)
    let in_lists = || {
        let shown = window::stack_windows()
            .expect("重なりの一覧")
            .iter()
            .any(|s| s.info.hwnd == hwnd);
        let hidden = window::hidden_top_windows()
            .into_iter()
            .find(|h| h.info.hwnd == hwnd);
        (shown, hidden)
    };
    // 付け外しの直後に DWM の読みが変わっているかは文書に無いので、条件がそろうまで 1 秒まで読み直す
    let wait_lists = |ok: &dyn Fn(bool, &Option<ai_cu::device::HiddenWindow>) -> bool| {
        let start = std::time::Instant::now();
        loop {
            let (shown, hidden) = in_lists();
            if ok(shown, &hidden) || start.elapsed() > std::time::Duration::from_secs(1) {
                return (shown, hidden);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let (shown, hidden) = in_lists();
    assert!(
        shown && hidden.is_none(),
        "見えている間は見える列挙だけに入る: {shown} {hidden:?}"
    );
    // cloak すると見えるが cloaked として隠れた窓の側に移る (別の仮想デスクトップと同じ見え方)
    assert!(f.win.set_cloak(true), "DWMWA_CLOAK を受け付ける");
    let (shown, hidden) = wait_lists(&|s, h| !s && h.as_ref().is_some_and(|h| h.cloaked));
    let cloaked_ok = !shown && hidden.as_ref().is_some_and(|h| h.cloaked);
    assert!(f.win.set_cloak(false), "cloak を戻せる");
    assert!(
        cloaked_ok,
        "cloak の間は隠れた窓の側に cloaked: true で入る: {shown} {hidden:?}"
    );
    assert!(
        hidden.as_ref().is_some_and(|h| !h.plain_top),
        "このフィクスチャはツールウィンドウなので、一覧に出る形ではない (D-257): {hidden:?}"
    );
    let (shown, hidden) = wait_lists(&|s, h| s && h.is_none());
    assert!(
        shown && hidden.is_none(),
        "cloak を戻すと見える列挙に戻る: {shown} {hidden:?}"
    );
    f.win.hide();
    let (shown, _) = in_lists();
    assert!(!shown, "SW_HIDE の後は見える列挙に入らない");
    assert!(!f.win.is_visible(), "SW_HIDE の後は見えない");
    let start = std::time::Instant::now();
    let hidden = window::hidden_top_windows();
    let hidden_ms = start.elapsed().as_secs_f64() * 1000.0;
    let me = std::process::id();
    let found = hidden
        .iter()
        .find(|h| h.info.hwnd == hwnd)
        .unwrap_or_else(|| panic!("隠したフィクスチャが一覧に無い ({} 件)", hidden.len()));
    assert!(
        !found.cloaked,
        "SW_HIDE は cloaked ではなく hidden: {found:?}"
    );
    assert_eq!(found.info.pid, me, "持ち主はテストのプロセス: {found:?}");
    assert!(
        found.info.class.starts_with("ai_cu_fixture_"),
        "フィクスチャのクラス: {found:?}"
    );
    assert!(!found.info.title.is_empty(), "題名が読める: {found:?}");
    let mut own_classes: Vec<&str> = Vec::new();
    for h in hidden
        .iter()
        .filter(|h| h.info.pid == me && h.info.hwnd != hwnd)
    {
        if !own_classes.contains(&h.info.class.as_str()) {
            own_classes.push(&h.info.class);
        }
    }
    let own = hidden.iter().filter(|h| h.info.pid == me).count();
    println!(
        "FIXTURE hidden_top_windows total={} own={own} own_classes={own_classes:?} hidden_top_windows_ms={hidden_ms:.1}",
        hidden.len()
    );
}

/// 一覧に出る形の窓 (題名があり、ツールウィンドウでない) を cloak すると、`windows` の一覧の元
/// (`top_level_windows_detailed`) から消え、隠れた窓の側に `cloaked: true`、`plain_top: true` で入る。戻すと逆になる
/// (`cloaked_allowed` の材料。D-257)。読み取りだけ (cloak するのは自分の窓)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_cloaked_title_bar_window_is_plain_top() {
    let f = Fixture::open_with_title_bar("cloaked-title-bar");
    let hwnd = f.win.hwnd();
    let in_lists = || {
        let listed = window::top_level_windows_detailed()
            .iter()
            .any(|w| w.info.hwnd == hwnd);
        let hidden = window::hidden_top_windows()
            .into_iter()
            .find(|h| h.info.hwnd == hwnd);
        (listed, hidden)
    };
    // 付け外しの直後に DWM の読みが変わっているかは文書に無いので、条件がそろうまで 1 秒まで読み直す
    let wait_lists = |ok: &dyn Fn(bool, &Option<ai_cu::device::HiddenWindow>) -> bool| {
        let start = std::time::Instant::now();
        loop {
            let (listed, hidden) = in_lists();
            if ok(listed, &hidden) || start.elapsed() > std::time::Duration::from_secs(1) {
                return (listed, hidden);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let (listed, hidden) = in_lists();
    assert!(
        listed && hidden.is_none(),
        "見えている間は一覧だけに入る: {listed} {hidden:?}"
    );
    let away = |l: bool, h: &Option<ai_cu::device::HiddenWindow>| {
        !l && h.as_ref().is_some_and(|h| h.cloaked)
    };
    assert!(f.win.set_cloak(true), "DWMWA_CLOAK を受け付ける");
    let (listed, hidden) = wait_lists(&away);
    // 断言の前に戻す
    assert!(f.win.set_cloak(false), "cloak を戻せる");
    println!("FIXTURE cloaked_title_bar listed={listed} hidden={hidden:?}");
    assert!(
        away(listed, &hidden),
        "cloak の間は一覧から消え、cloaked: true で隠れた窓の側に入る: {listed} {hidden:?}"
    );
    assert!(
        hidden.as_ref().is_some_and(|h| h.plain_top),
        "一覧に出る形の窓: {hidden:?}"
    );
    let (listed, hidden) = wait_lists(&|l, h| l && h.is_none());
    assert!(
        listed && hidden.is_none(),
        "cloak を戻すと一覧に戻り、隠れた窓の側から消える: {listed} {hidden:?}"
    );
}

/// UI Automation (D-054): フィクスチャ自身のウィンドウの要素を COM 経由で見つけられ、矩形が物理ピクセルで
/// フィクスチャの矩形と一致する。読み取りだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_finds_fixture_window_element_in_physical_pixels() {
    let f = Fixture::open("uia");
    let desktop = Win32Desktop::for_fixture(f.scope());
    // 枠の無いポップアップは UIA の種類が window ではなく pane になりうるので、種類では絞らない
    let q = ElementQuery {
        limit: 20,
        ..Default::default()
    };
    let found = desktop
        .ui_elements(f.win.hwnd(), &q)
        .expect("UIA の問い合わせ");
    let expected = f.win.window_rect().unwrap();
    let me = found
        .elements
        .iter()
        .find(|e| e.rect == Some(expected))
        .unwrap_or_else(|| {
            panic!("フィクスチャの矩形 {expected} と一致する要素が無い (UIA の矩形が物理ピクセルでない可能性): {found:?}")
        });
    assert!(
        matches!(me.control_type.as_str(), "window" | "pane"),
        "{me:?}"
    );
    assert!(!me.offscreen);
    // 種類で絞れば、その種類だけが返る
    let typed = ElementQuery {
        control_type: Some(me.control_type.clone()),
        limit: 20,
        ..Default::default()
    };
    let only = desktop.ui_elements(f.win.hwnd(), &typed).unwrap();
    assert!(
        only.elements
            .iter()
            .all(|e| e.control_type == me.control_type),
        "{only:?}"
    );
    // 範囲外のウィンドウには応じない (フィクスチャ専用の装置)
    assert!(matches!(
        desktop.ui_elements(0xDEAD, &q),
        Err(BackendError::OutOfScope(_))
    ));
    println!(
        "FIXTURE uia element name={:?} type={} rect={expected}",
        me.name, me.control_type
    );
}

/// 要素の木 (D-084): フィクスチャの根 (子の無い窓) を ControlViewWalker でたどると、深さ 0 の要素が根の 1 つだけで、
/// 子の無い根の `GetFirstChildElement` の null を失敗に数えない (`skipped` 0)。整形の 1 行目は根の中心を `@x,y` で出す。
/// 読み取りだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_tree_lists_fixture_root_with_center() {
    let f = Fixture::open("uia-tree");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let t = desktop
        .ui_tree(f.win.hwnd(), TREE_DEPTH_DEFAULT, TREE_MAX_NODES)
        .expect("UIA の木");
    let expected = f.win.window_rect().unwrap();
    let root = &t.nodes.first().expect("根が無い").element;
    assert_eq!(t.nodes[0].depth, 0, "{t:?}");
    assert_eq!(root.rect, Some(expected), "{t:?}");
    assert!(
        matches!(root.control_type.as_str(), "window" | "pane"),
        "{root:?}"
    );
    assert_eq!(
        t.nodes.iter().filter(|n| n.depth == 0).count(),
        1,
        "根の兄弟をたどった: {t:?}"
    );
    assert_eq!(t.skipped, 0, "null を失敗に数えた: {t:?}");
    assert_eq!(t.depth_cut, 0, "{t:?}");
    assert!(!t.node_cap_hit, "{t:?}");
    let r = render_tree(
        &t,
        TREE_LIMIT_DEFAULT,
        false,
        ai_cu::win32::screen::virtual_screen().ok(),
    );
    let c = expected.center();
    let first = r.text.lines().next().unwrap_or_default();
    assert!(
        first.contains(&format!("@{},{}", c.x, c.y)),
        "1 行目に中心が無い: {first:?}"
    );
    // 範囲外のウィンドウには応じない (フィクスチャ専用の装置)
    assert!(matches!(
        desktop.ui_tree(0xDEAD, TREE_DEPTH_DEFAULT, TREE_MAX_NODES),
        Err(BackendError::OutOfScope(_))
    ));
    println!(
        "FIXTURE uia tree nodes={} depth_cut={} skipped={} first={:?}",
        t.nodes.len(),
        t.depth_cut,
        t.skipped,
        first
    );
}

/// 子つきのフィクスチャの EDIT (複数行・読み取り専用) の UIA の種類か。
/// D-088 では未確認のため `edit` と `document` の両方を受け入れていたが、D-088 の実機の走りで `edit` だったので、
/// D-089 で `edit` に絞った (別の環境で `document` が出たら戻す)
fn is_fixture_edit_type(t: &str) -> bool {
    t == "edit"
}

/// UIA の子孫と文字列 (D-088): 子つきのフィクスチャで、制限なしの問い合わせが根・ボタン・エディットを木の順に返し、
/// 子の矩形が子の窓の矩形と一致する。名前と種類で絞れ、`text` の問い合わせはエディットの本文を LF にそろえて返し、
/// ボタンの名前で絞ると文字列が無い (CLI の `text` が 13 にする条件) うえ、ボタンを値を持たない要素に数え、
/// 根にだけ当たる名前では数えない (D-154)。読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_find_and_text_read_fixture_children() {
    // 根の要素の名前は題名 `ai-cu fixture <name> <pid>`。名前の絞り込みに根が当たらないよう、
    // name に `button` や `二行目` を含めない
    let f = Fixture::open_with_controls("uia-children");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let button_rect = f.win.child_rect(FIXTURE_BUTTON_ID).expect("ボタンの矩形");
    let edit_rect = f.win.child_rect(FIXTURE_EDIT_ID).expect("エディットの矩形");
    assert!(
        f.client.contains_rect(&button_rect),
        "ボタンがクライアント領域 {} からはみ出す: {button_rect}",
        f.client
    );
    assert!(
        f.client.contains_rect(&edit_rect),
        "エディットがクライアント領域 {} からはみ出す: {edit_rect}",
        f.client
    );

    // (1) 制限なしの問い合わせ: 根、ボタン、エディットの 3 つが木の順に返る
    let all = ElementQuery {
        limit: 20,
        ..Default::default()
    };
    let found = desktop
        .ui_elements(f.win.hwnd(), &all)
        .expect("UIA の問い合わせ");
    assert_eq!(found.elements.len(), 3, "{found:?}");
    assert_eq!(found.skipped, 0, "{found:?}");
    assert!(!found.truncated, "{found:?}");
    let expected_root = f.win.window_rect().unwrap();
    assert_eq!(found.elements[0].rect, Some(expected_root), "{found:?}");
    let button = &found.elements[1];
    assert_eq!(button.control_type, "button", "{found:?}");
    assert_eq!(button.name, FIXTURE_BUTTON_TEXT, "{found:?}");
    assert_eq!(button.rect, Some(button_rect), "{found:?}");
    // automation_id は子の窓の ID (D-088 の実機の走りで "101" / "102"。D-089 で断言にした)
    assert_eq!(button.automation_id, "101", "{found:?}");
    let edit = &found.elements[2];
    assert!(is_fixture_edit_type(&edit.control_type), "{found:?}");
    assert_eq!(edit.rect, Some(edit_rect), "{found:?}");
    assert_eq!(edit.automation_id, "102", "{found:?}");
    let edit_type = edit.control_type.clone();

    // (2) 名前の部分一致 (大文字小文字を無視) でボタンだけ、エディットの実際の種類でエディットだけ
    let by_name = ElementQuery {
        name: Some("FIXTURE BUTTON".into()),
        limit: 20,
        ..Default::default()
    };
    let named = desktop.ui_elements(f.win.hwnd(), &by_name).unwrap();
    assert_eq!(named.elements.len(), 1, "{named:?}");
    assert_eq!(named.elements[0].rect, Some(button_rect), "{named:?}");
    assert!(!named.truncated, "{named:?}");
    // (2b) 名前の完全一致 (D-195): ボタンの名前をそのまま渡すとボタンだけに当たり、名前の先頭の一部だけと
    // 大文字小文字違いでは当たらない (同じ字は、部分一致の `name` なら (2) のとおり当たる)
    let exact = |s: &str| ElementQuery {
        name_exact: Some(s.into()),
        limit: 20,
        ..Default::default()
    };
    let whole = desktop
        .ui_elements(f.win.hwnd(), &exact(FIXTURE_BUTTON_TEXT))
        .unwrap();
    assert_eq!(whole.elements.len(), 1, "{whole:?}");
    assert_eq!(whole.elements[0].rect, Some(button_rect), "{whole:?}");
    assert!(!whole.truncated, "{whole:?}");
    let head: String = FIXTURE_BUTTON_TEXT
        .chars()
        .take(FIXTURE_BUTTON_TEXT.chars().count() - 1)
        .collect();
    assert!(
        !head.is_empty(),
        "ボタンの名前が 1 文字: {FIXTURE_BUTTON_TEXT:?}"
    );
    let upper = FIXTURE_BUTTON_TEXT.to_uppercase();
    assert_ne!(upper, FIXTURE_BUTTON_TEXT, "大文字にしても同じ名前");
    for part in [head.as_str(), upper.as_str()] {
        let by_part = ElementQuery {
            name: Some(part.into()),
            limit: 20,
            ..Default::default()
        };
        let loose = desktop.ui_elements(f.win.hwnd(), &by_part).unwrap();
        assert_eq!(loose.elements.len(), 1, "部分一致 {part:?}: {loose:?}");
        let none = desktop.ui_elements(f.win.hwnd(), &exact(part)).unwrap();
        assert!(none.elements.is_empty(), "完全一致 {part:?}: {none:?}");
    }
    let by_type = ElementQuery {
        control_type: Some(edit_type.clone()),
        limit: 20,
        ..Default::default()
    };
    let typed = desktop.ui_elements(f.win.hwnd(), &by_type).unwrap();
    assert_eq!(typed.elements.len(), 1, "{typed:?}");
    assert_eq!(typed.elements[0].rect, Some(edit_rect), "{typed:?}");
    assert!(!typed.truncated, "{typed:?}");

    // (3) text: 最初に文字列を持つ要素はエディットで、本文は LF にそろう
    let expected_text = normalize_newlines(FIXTURE_EDIT_TEXT);
    for q in [
        ElementQuery::for_text(None, None),
        ElementQuery::for_text(None, Some(edit_type.clone())),
    ] {
        let read = desktop
            .ui_elements(f.win.hwnd(), &q)
            .expect("文字列の問い合わせ");
        let (e, text) = first_text(&read.elements)
            .unwrap_or_else(|| panic!("文字列を持つ要素が無い (q={q:?}): {read:?}"));
        assert!(
            is_fixture_edit_type(&e.control_type)
                && e.rect == Some(edit_rect)
                && text == expected_text,
            "エディットの本文でない (q={q:?}): type={} name={:?} rect={:?} text={text:?}",
            e.control_type,
            e.name,
            e.rect
        );
    }

    // (4) ボタンの名前で絞ると文字列が無い (CLI の `text` が 13 にする条件。src/cli.rs の text_cmd)
    let q = ElementQuery::for_text(Some(FIXTURE_BUTTON_TEXT.into()), None);
    let read = desktop
        .ui_elements(f.win.hwnd(), &q)
        .expect("文字列の問い合わせ");
    if let Some((e, text)) = first_text(&read.elements) {
        panic!(
            "ボタンが文字列を返した: type={} name={:?} rect={:?} text={text:?}",
            e.control_type, e.name, e.rect
        );
    }
    // 一致したが値を持たないボタンは textless に数える (D-154)
    assert!(read.textless >= 1, "値を持たないボタンを数えない: {read:?}");
    // (5) 根 (題名 `ai-cu fixture uia-children <pid>`) にだけ当たる名前: 根は値を持たないが textless に数えない
    // (数えると、子孫の要素を出さないアプリでも unmet が text になり element の案内が失われる。D-154)
    // 先に同じ名前が根だけに当たることを確かめる (当たらなければ下の断言は何も確かめずに通る)
    let root_only = ElementQuery {
        name: Some("ai-cu fixture uia-children".into()),
        limit: 20,
        ..Default::default()
    };
    let roots = desktop.ui_elements(f.win.hwnd(), &root_only).unwrap();
    assert_eq!(roots.elements.len(), 1, "{roots:?}");
    assert_eq!(roots.elements[0].rect, Some(expected_root), "{roots:?}");
    let q = ElementQuery::for_text(Some("ai-cu fixture uia-children".into()), None);
    let read = desktop
        .ui_elements(f.win.hwnd(), &q)
        .expect("文字列の問い合わせ");
    assert!(
        first_text(&read.elements).is_none() && read.textless == 0,
        "根を値を持たない要素に数えた: {read:?}"
    );

    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!(
        "FIXTURE uia children button_aid={:?} edit_aid={:?} edit_type={} edit_name={:?} button_rect={} edit_rect={}",
        button.automation_id, edit.automation_id, edit_type, edit.name, button_rect, edit_rect
    );
}

/// 要素の木の子の行 (D-084、D-088): 子つきのフィクスチャを ControlViewWalker でたどると、根 1 つと深さ 1 の
/// ボタン、エディットの 3 つが前順に返り、整形の 2 行目にボタンの種類と名前と中心の `@x,y` が出る。
/// 読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_tree_lists_fixture_children_with_centers() {
    // 根の要素の名前は題名。name に `button` や `二行目` を含めない (find と text のテストと同じ理由)
    let f = Fixture::open_with_controls("uia-children-tree");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let button_rect = f.win.child_rect(FIXTURE_BUTTON_ID).expect("ボタンの矩形");
    let t = desktop
        .ui_tree(f.win.hwnd(), TREE_DEPTH_DEFAULT, TREE_MAX_NODES)
        .expect("UIA の木");
    assert_eq!(t.nodes.len(), 3, "{t:?}");
    let depths: Vec<usize> = t.nodes.iter().map(|n| n.depth).collect();
    assert_eq!(depths, [0, 1, 1], "{t:?}");
    assert_eq!(t.nodes[1].element.control_type, "button", "{t:?}");
    assert!(
        is_fixture_edit_type(&t.nodes[2].element.control_type),
        "{t:?}"
    );
    assert_eq!(t.skipped, 0, "{t:?}");
    assert_eq!(t.depth_cut, 0, "{t:?}");
    assert!(!t.node_cap_hit, "{t:?}");
    let r = render_tree(
        &t,
        TREE_LIMIT_DEFAULT,
        false,
        ai_cu::win32::screen::virtual_screen().ok(),
    );
    let c = button_rect.center();
    let second = r.text.lines().nth(1).unwrap_or_default();
    assert!(
        second.contains("button")
            && second.contains(FIXTURE_BUTTON_TEXT)
            && second.ends_with(&format!(" @{},{}", c.x, c.y)),
        "2 行目にボタンの種類・名前・行末の中心 @{},{} が無い: {:?}",
        c.x,
        c.y,
        r.text
    );
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!("FIXTURE uia children tree={:?}", r.text);
}

/// 窓の枠だけの木の判定の前提 (D-228): OS のタイトルバーがあって中身の無いフィクスチャの木は、`title_bar` の要素を
/// 含み、枠だけ (`TreeYield::FrameOnly`) と判定される。子つきのフィクスチャの木は普通 (`Ordinary`)。
/// 読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_tree_frame_only_for_title_bar_window() {
    let read = |f: &Fixture| {
        Win32Desktop::for_fixture(f.scope())
            .ui_tree(f.win.hwnd(), TREE_DEPTH_DEFAULT, TREE_MAX_NODES)
            .expect("UIA の木")
    };
    let framed = {
        let f = Fixture::open_with_title_bar("uia-title-bar");
        let t = read(&f);
        assert!(f.win.events().is_empty(), "{:?}", f.win.events());
        t
    };
    let controls = {
        let f = Fixture::open_with_controls("uia-title-bar-controls");
        read(&f)
    };
    let types: Vec<&str> = framed
        .nodes
        .iter()
        .map(|n| n.element.control_type.as_str())
        .collect();
    // 断言より先に出す (前提が外れたときに、実の並びを読めるように)
    println!(
        "FIXTURE uia frame_only title_bar={:?} controls={:?} types={types:?}",
        framed.tree_yield(),
        controls.tree_yield()
    );
    assert!(types.contains(&"title_bar"), "{framed:?}");
    assert_eq!(framed.tree_yield(), TreeYield::FrameOnly, "{framed:?}");
    assert_eq!(controls.tree_yield(), TreeYield::Ordinary, "{controls:?}");
}

/// clipped の印 (D-176): 小さな入れ物 (子の窓) の中で、中心が入れ物の外にはみ出したボタンだけ、find (状態を読む
/// 問い合わせ) が `clipped` を真にし、収まったボタンは偽。同じ窓の tree の行も、はみ出した方だけ `@x,y clipped` になる。
/// はみ出したボタンの `offscreen` と、祖先をたどる find の読みの時間と、たどらない text の読みの時間を FIXTURE の行に
/// 出す (Phase 5 で design-notes に書く)。入れ物が UIA の木に出ず、ボタンが親の直下に並ぶと、はみ出した方の中心は窓の
/// 中なので印が付かずに落ちる。読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_find_marks_button_clipped_by_its_container() {
    let f = Fixture::open_with_clipped("uia-clip");
    let hwnd = f.win.hwnd();
    let box_rect = f
        .win
        .clip_child_rect(FIXTURE_CLIP_BOX_ID)
        .expect("入れ物の矩形");
    let visible_rect = f
        .win
        .clip_child_rect(FIXTURE_CLIP_VISIBLE_ID)
        .expect("収まったボタンの矩形");
    let hidden_rect = f
        .win
        .clip_child_rect(FIXTURE_CLIP_HIDDEN_ID)
        .expect("はみ出したボタンの矩形");
    assert!(
        !box_rect.contains(hidden_rect.center()) && f.client.contains(hidden_rect.center()),
        "はみ出したボタンの中心が入れ物の外・クライアント領域の中に無い: box={box_rect} hidden={hidden_rect} client={}",
        f.client
    );

    let buttons = ElementQuery {
        control_type: Some("button".into()),
        limit: 20,
        ..Default::default()
    };
    let started = Instant::now();
    let found = uia_elements(hwnd, &buttons).expect("UIA の問い合わせ");
    let find_ms = started.elapsed().as_millis();
    let started = Instant::now();
    let texts = uia_elements(hwnd, &ElementQuery::for_text(None, None)).expect("text の問い合わせ");
    let text_ms = started.elapsed().as_millis();
    let by_name = |name: &str| -> UiElement {
        found
            .elements
            .iter()
            .find(|e| e.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} のボタンが無い: {found:?}"))
    };
    let visible = by_name(FIXTURE_CLIP_VISIBLE_TEXT);
    let hidden = by_name(FIXTURE_CLIP_HIDDEN_TEXT);
    println!(
        "FIXTURE clip hidden_offscreen={} hidden_rect={hidden_rect} box_rect={box_rect} visible_clipped={} hidden_clipped={} find_ms={find_ms} text_ms={text_ms} text_elements={}",
        hidden.offscreen,
        visible.clipped,
        hidden.clipped,
        texts.elements.len()
    );
    assert_eq!(visible.rect, Some(visible_rect), "{found:?}");
    assert_eq!(hidden.rect, Some(hidden_rect), "{found:?}");
    assert!(
        hidden.clipped,
        "はみ出したボタンに clipped が無い: {found:?}"
    );
    assert!(
        !visible.clipped,
        "収まったボタンに clipped が付いた: {found:?}"
    );

    let t = ai_cu::win32::uia::tree(hwnd, 8, 5000).expect("UIA の木");
    let r = render_tree(&t, 200, true, screen::virtual_screen().ok());
    let line_of = |name: &str| -> String {
        r.text
            .lines()
            .find(|l| l.contains(name))
            .map(str::to_string)
            .unwrap_or_else(|| panic!("{name} の行が無い: {:?}", r.text))
    };
    let c = hidden_rect.center();
    let hidden_line = line_of(FIXTURE_CLIP_HIDDEN_TEXT);
    assert!(
        hidden_line.contains(&format!("@{},{} clipped", c.x, c.y)),
        "はみ出したボタンの行に @{},{} clipped が無い: {:?}",
        c.x,
        c.y,
        r.text
    );
    let visible_line = line_of(FIXTURE_CLIP_VISIBLE_TEXT);
    assert!(
        !visible_line.contains(" clipped"),
        "収まったボタンの行に clipped が付いた: {:?}",
        r.text
    );
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!("FIXTURE clip tree={:?}", r.text);
}

/// 要素を 1 行で書く (種類と automation_id。0 件なら `none`)。結果の行に使う
fn kind_aid(found: &Elements) -> String {
    if found.elements.is_empty() {
        return "none".into();
    }
    found
        .elements
        .iter()
        .map(|e| format!("{}:{}", e.control_type, e.automation_id))
        .collect::<Vec<_>>()
        .join(",")
}

/// find の絞り込み (D-089): 子つきのフィクスチャで、automation_id は完全一致で効き (`"101"` でボタンだけ、`"10"` で
/// 何も当たらない)、パターンを持たない子 (ボタン、エディット) には toggle / selected / expanded が出ない。
/// 前面化の後のフォーカスを持つ要素は 1 つ以下で、エディットをクリックした後は focused + `"102"` でエディットが当たり、
/// 絞らない問い合わせ (結果に入れる直前に読む経路) と `text` の問い合わせ (with_text の経路) でもエディットの
/// `focused` が真になる。クリックはフォーカスを移す手段で、子の記録は見ない (D-088 の覆る条件に当たらない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_find_filters_fixture_children_by_automation_id_and_focus() {
    // 根の要素の名前は題名 `ai-cu fixture uia-focus <pid>`。名前では絞らない
    let f = Fixture::open_with_controls("uia-focus");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let button_rect = f.win.child_rect(FIXTURE_BUTTON_ID).expect("ボタンの矩形");
    let edit_rect = f.win.child_rect(FIXTURE_EDIT_ID).expect("エディットの矩形");
    // limit を明示する (既定の 0 では 0 件の断言が性質と無関係に通る)
    let q = |aid: Option<&str>, focused: bool| ElementQuery {
        automation_id: aid.map(str::to_string),
        focused,
        limit: 20,
        ..Default::default()
    };
    let ask = |query: &ElementQuery| {
        desktop
            .ui_elements(f.win.hwnd(), query)
            .expect("UIA の問い合わせ")
    };

    // 1. automation_id の完全一致と、パターンを持たない子に状態が出ないこと
    let b = ask(&q(Some("101"), false));
    assert_eq!(b.elements.len(), 1, "{b:?}");
    assert!(!b.truncated, "{b:?}");
    let button = &b.elements[0];
    assert_eq!(button.control_type, "button", "{b:?}");
    assert_eq!(button.rect, Some(button_rect), "{b:?}");
    let none10 = ask(&q(Some("10"), false));
    assert!(
        none10.elements.is_empty() && !none10.truncated,
        "\"10\" が部分一致で当たった: {none10:?}"
    );
    let ed = ask(&q(Some("102"), false));
    assert_eq!(ed.elements.len(), 1, "{ed:?}");
    let edit = &ed.elements[0];
    assert!(is_fixture_edit_type(&edit.control_type), "{ed:?}");
    assert_eq!(edit.rect, Some(edit_rect), "{ed:?}");
    for e in [button, edit] {
        assert!(
            e.toggle.is_none() && e.selected.is_none() && e.expanded.is_none(),
            "パターンを持たないはずの子に状態が出た (出た値を D-089 に記録して断言を見直す): aid={} toggle={:?} selected={:?} expanded={:?}",
            e.automation_id,
            e.toggle,
            e.selected,
            e.expanded
        );
    }

    // 2. 前面化の後: フォーカスを持つ要素は 1 つ以下 (どれかは断言せず出力に出す)
    f.activate();
    let after_activate = ask(&q(None, true));
    assert!(after_activate.elements.len() <= 1, "{after_activate:?}");
    assert!(!after_activate.truncated, "{after_activate:?}");
    if let Some(e) = after_activate.elements.first() {
        assert!(e.focused, "{after_activate:?}");
    }

    // 3. エディットをクリックしてフォーカスを移し、focused + "102" でエディットが当たるまで待つ (最大 2 秒)
    let c = edit_rect.center();
    f.execute(&format!(r#"{{"type":"click","x":{},"y":{}}}"#, c.x, c.y))
        .expect("エディットの中心のクリック");
    let start = Instant::now();
    let after_click = loop {
        let r = ask(&q(Some("102"), true));
        if r.elements.len() == 1 || start.elapsed() > Duration::from_secs(2) {
            break r;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        after_click.elements.len(),
        1,
        "クリックの後 2 秒でエディットがフォーカスを持たない: {after_click:?}"
    );
    assert!(after_click.elements[0].focused, "{after_click:?}");
    let not_button = ask(&q(Some("101"), true));
    assert!(
        not_button.elements.is_empty() && !not_button.truncated,
        "フォーカスの無いボタンが当たった: {not_button:?}"
    );
    // 2 つの経路の結果を先に取ってから、まとめて断言する (片方が外れても、もう片方を出す)
    let unfiltered = ask(&q(Some("102"), false));
    let via_result = unfiltered.elements.first().map(|e| e.focused);
    let read = ask(&ElementQuery::for_text(None, None));
    let via_text = first_text(&read.elements).map(|(e, _)| (e.automation_id.clone(), e.focused));
    assert!(
        via_result == Some(true) && via_text == Some(("102".to_string(), true)),
        "エディットの focused が真でない: 絞らない問い合わせ (i)={via_result:?} text の問い合わせ (ii)={via_text:?} \
         (i)={unfiltered:?} (ii)={read:?}"
    );

    println!(
        "FIXTURE uia focus after_activate={} after_click={}",
        kind_aid(&after_activate),
        kind_aid(&after_click)
    );
}

/// パスワード欄の automation_id ("103") で絞る問い合わせ (limit を明示する。既定の 0 では 0 件の断言が性質と無関係に通る)
fn password_query(focused: bool) -> ElementQuery {
    ElementQuery {
        automation_id: Some(FIXTURE_PASSWORD_ID.to_string()),
        focused,
        limit: 20,
        ..Default::default()
    }
}

/// パスワードの要素 (D-090): `ES_PASSWORD` の EDIT は find で `password == true` になり、文字列を読む問い合わせ
/// (`text` と `wait_for` の文字列の条件の経路) では読まずに飛ばされて `password_skipped` に数えられ、返る要素が無い。
/// 結果のどこにも欄の中身が出ない。読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_uia_password_edit_is_flagged_and_not_read() {
    let f = Fixture::open_with_password("uia-password");
    let desktop = Win32Desktop::for_fixture(f.scope());
    // 中身が無いことの断言が空回りしないよう、欄が実際に中身を持つことを同じプロセスから先に確かめる
    assert_eq!(
        f.win.password_edit_text().as_deref(),
        Ok(FIXTURE_PASSWORD_TEXT)
    );

    let found = desktop
        .ui_elements(f.win.hwnd(), &password_query(false))
        .expect("UIA の問い合わせ");
    assert_eq!(found.elements.len(), 1, "{found:?}");
    let e = &found.elements[0];
    assert!(e.password, "パスワード欄の password が真でない: {found:?}");
    assert!(e.text.is_none(), "{found:?}");

    let read = desktop
        .ui_elements(f.win.hwnd(), &ElementQuery::for_text(None, None))
        .expect("文字列の問い合わせ");
    assert!(
        read.elements.is_empty() && read.password_skipped >= 1,
        "パスワード欄が読まずに飛ばされていない: {read:?}"
    );
    for out in [format!("{found:?}"), format!("{read:?}")] {
        assert!(
            !out.contains(FIXTURE_PASSWORD_TEXT),
            "結果に欄の中身が出た: {out}"
        );
    }
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!(
        "FIXTURE password find={} password={} skipped={}",
        kind_aid(&found),
        e.password,
        read.password_skipped
    );
}

/// 最大 2 秒、`pred` が真になるまで UIA のパスワード欄の問い合わせ (`password_query(focused)`) を繰り返す
fn wait_password_query(
    f: &Fixture,
    desktop: &Win32Desktop,
    focused: bool,
    pred: impl Fn(&Elements) -> bool,
) -> Elements {
    let start = Instant::now();
    loop {
        let r = desktop
            .ui_elements(f.win.hwnd(), &password_query(focused))
            .expect("UIA の問い合わせ");
        if pred(&r) || start.elapsed() > Duration::from_secs(2) {
            return r;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// パスワード欄の文字列の長さが `len` になるまで最大 2 秒待つ (WM_CHAR は非同期に処理される)。最後に読んだ文字列を返す
fn wait_password_len(f: &Fixture, len: usize) -> String {
    let start = Instant::now();
    loop {
        let s = f.win.password_edit_text().expect("パスワード欄の文字列");
        if s.chars().count() == len || start.elapsed() > Duration::from_secs(2) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 4 (`policy_denied`) で、rule が `general.password_input` であること (allow.processes の 4 や 7 と区別する)
fn assert_password_refused(r: Result<RunReport, AppError>, what: &str) {
    let e = match r {
        Ok(rep) => panic!("{what}: パスワード欄への type が通った: {rep:?}"),
        Err(e) => e,
    };
    assert_eq!(e.kind, ErrorKind::PolicyDenied, "{what}: {e}");
    assert_eq!(
        e.deny.as_ref().map(|d| d.rule),
        Some("general.password_input"),
        "{what}: {e}"
    );
}

/// パスワード欄への入力 (D-090): フィクスチャ限定の実入力で、パスワード欄をクリックしてフォーカスを移すと、
/// 既定の設定 (password_input 偽) の type は 4 で欄の文字列は変わらない。同じ操作列の click の直後の type
/// (click の後の落ち着き待ちだけ) でも 4 になる。password_input を許した設定では type が届いて 1 文字増える。
/// 文字列が変わらないことを先に、届くことを最後に見る (届いた後は初期の文字列でなくなるため)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_type_into_password_edit_refused_by_default_and_allowed_by_config() {
    let f = Fixture::open_with_password("password-type");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let edit = f
        .win
        .child_rect(FIXTURE_PASSWORD_ID)
        .expect("パスワード欄の矩形");
    assert!(
        f.client.contains_rect(&edit),
        "パスワード欄がクライアント領域 {} からはみ出す: {edit}",
        f.client
    );
    let c = edit.center();
    let click_edit = format!(r#"{{"type":"click","x":{},"y":{}}}"#, c.x, c.y);
    let type_x = r#"{"type":"type","text":"x"}"#;
    f.activate();

    // (1) 欄をクリックしてフォーカスを移し、focused + "103" で当たるまで待ってから、既定の設定で type する
    f.execute(&click_edit).expect("パスワード欄のクリック");
    let focused = wait_password_query(&f, &desktop, true, |r| r.elements.len() == 1);
    assert_eq!(
        focused.elements.len(),
        1,
        "クリックの後 2 秒でパスワード欄がフォーカスを持たない: {focused:?}"
    );
    let focus = desktop.focused_element(false).map(|r| r.password);
    println!("FIXTURE password focus={focus:?}");
    assert_password_refused(f.execute(type_x), "既定の設定");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        f.win.password_edit_text().as_deref(),
        Ok(FIXTURE_PASSWORD_TEXT),
        "断ったのに欄の文字列が変わった"
    );

    // (2) フォーカスを親に戻し (親の空いた所のクリック)、click と type を 1 つの操作列で既定の設定のまま実行する
    let away = f.at(400, 300);
    assert!(!edit.contains(away), "親の空いた所が欄に重なる: {away:?}");
    f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{}}}"#,
        away.x, away.y
    ))
    .expect("親の空いた所のクリック");
    let unfocused = wait_password_query(&f, &desktop, true, |r| r.elements.is_empty());
    assert!(
        unfocused.elements.is_empty(),
        "親をクリックした後 2 秒でパスワード欄のフォーカスが外れない: {unfocused:?}"
    );
    assert_password_refused(
        f.execute(&format!("{click_edit},{type_x}")),
        "同じ操作列の click の直後",
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        f.win.password_edit_text().as_deref(),
        Ok(FIXTURE_PASSWORD_TEXT),
        "同じ操作列の click の直後: 断ったのに欄の文字列が変わった"
    );

    // (3) password_input を許した設定では type が届き、文字列が 12 から 13 文字になる
    let allowed = fixture_policy(f.client, |cfg| cfg.general.password_input = true);
    let focused = wait_password_query(&f, &desktop, true, |r| r.elements.len() == 1);
    assert_eq!(focused.elements.len(), 1, "{focused:?}");
    f.execute_with(&allowed, type_x)
        .expect("password_input を許した設定の type");
    let after = wait_password_len(&f, FIXTURE_PASSWORD_TEXT.chars().count() + 1);
    assert_eq!(
        after.chars().count(),
        FIXTURE_PASSWORD_TEXT.chars().count() + 1,
        "許した設定の type が欄に届かない"
    );
    println!(
        "FIXTURE password type refused=2 allowed_len={}",
        after.chars().count()
    );
}

/// 打ち始めにフォーカスがあった要素 (`typed_into`。D-246): パスワード欄をクリックしてから打つと、その欄の automation_id が
/// 出て、欄の中身と打った字は結果のどこにも出ない。親の空いた所をクリックしてフォーカスを戻すと、同じ設定の `key` に
/// 別の要素 (窓そのもの) が出て、その件にだけ `note` が付く (D-253)。撮影の許可を切った設定では、同じ `key` を
/// 送っても欄ごと無い
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_typed_into_reports_focused_child() {
    let f = Fixture::open_with_password("typed-into");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let edit = f
        .win
        .child_rect(FIXTURE_PASSWORD_ID)
        .expect("パスワード欄の矩形");
    assert!(
        f.client.contains_rect(&edit),
        "パスワード欄がクライアント領域 {} からはみ出す: {edit}",
        f.client
    );
    let c = edit.center();
    let away = f.at(400, 300);
    assert!(!edit.contains(away), "親の空いた所が欄に重なる: {away:?}");
    let allowed = fixture_policy(f.client, |cfg| {
        cfg.general.capture_enabled = true;
        cfg.general.password_input = true;
    });
    let no_capture = fixture_policy(f.client, |cfg| {
        cfg.general.capture_enabled = false;
        cfg.general.password_input = true;
    });
    let id = FIXTURE_PASSWORD_ID.to_string();
    let key_f5 = r#"{"type":"key","keys":"f5"}"#;
    // 要素の欄は結果の JSON から読む (構造体の欄は、切る前の名前で組めないよう非公開)。null なら落とす
    let automation_id = |r: &RunReport| {
        serde_json::to_value(r).unwrap()["typed_into"][0]["element"]["automation_id"]
            .as_str()
            .unwrap_or_else(|| panic!("打った先の要素が無い: {r:?}"))
            .to_string()
    };
    f.activate();

    // (1) 欄にフォーカスを移してから打つ。打つ字は、結果の他の所に現れない字にする
    f.execute(&format!(r#"{{"type":"click","x":{},"y":{}}}"#, c.x, c.y))
        .expect("パスワード欄のクリック");
    let focused = wait_password_query(&f, &desktop, true, |r| r.elements.len() == 1);
    assert_eq!(
        focused.elements.len(),
        1,
        "クリックの後 2 秒でパスワード欄がフォーカスを持たない: {focused:?}"
    );
    let r = f
        .execute_with(&allowed, r#"{"type":"type","text":"~"}"#)
        .expect("パスワード欄への type");
    println!(
        "FIXTURE typed_into edit={:?} elapsed_ms={}",
        r.typed_into, r.elapsed_ms
    );
    assert_eq!(r.typed_into.len(), 1, "{r:?}");
    assert_eq!(r.typed_into[0].action_index, 0, "{r:?}");
    assert_eq!(automation_id(&r), id, "{r:?}");
    assert_eq!(r.typed_into[0].note, None, "子の欄に窓の文が付いた: {r:?}");
    // 中身が無いことの断言が空回りしないよう、打った字が欄に入ったことを先に確かめる
    let after = wait_password_len(&f, FIXTURE_PASSWORD_TEXT.chars().count() + 1);
    assert!(after.contains('~'), "打った字が欄に届かない");
    let json = serde_json::to_string(&r).unwrap();
    for secret in [FIXTURE_PASSWORD_TEXT, after.as_str(), "~"] {
        assert!(!json.contains(secret), "結果に欄の中身が出た: {json}");
    }

    // (2) フォーカスを親に戻してからキーを打つと、欄ではない要素が出る
    f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{}}}"#,
        away.x, away.y
    ))
    .expect("親の空いた所のクリック");
    let unfocused = wait_password_query(&f, &desktop, true, |r| r.elements.is_empty());
    assert!(
        unfocused.elements.is_empty(),
        "親をクリックした後 2 秒でパスワード欄のフォーカスが外れない: {unfocused:?}"
    );
    let r = f.execute_with(&allowed, key_f5).expect("親への key");
    println!(
        "FIXTURE typed_into parent={:?} elapsed_ms={}",
        r.typed_into, r.elapsed_ms
    );
    assert_eq!(r.typed_into.len(), 1, "{r:?}");
    assert_ne!(automation_id(&r), id, "{r:?}");
    assert_eq!(
        r.typed_into[0].note,
        Some(ai_cu::elements::TYPED_INTO_WINDOW_NOTE),
        "窓そのものの件に文が無い: {r:?}"
    );

    // (3) 撮影の許可を切ると、同じキーを送っても欄ごと無い
    let r = f
        .execute_with(&no_capture, key_f5)
        .expect("撮影の許可の無い設定の key");
    println!(
        "FIXTURE typed_into no_capture={:?} elapsed_ms={}",
        r.typed_into, r.elapsed_ms
    );
    assert_eq!(r.executed, 1, "{r:?}");
    let json = serde_json::to_value(&r).unwrap();
    assert!(json.get("typed_into").is_none(), "{json}");
}

/// パスワード欄の右クリック (D-149): フィクスチャ限定の実入力で、既定の設定 (password_input 偽) のまま
/// パスワードの EDIT の中心を右クリックすると、点の下の要素の IsPassword を読んで 4 (rule が `general.password_input`) で
/// 断り、何も送っていない (誤りの進み具合が executed 0・partial 偽。`detail.point` が押す点)。同じ点の左クリックは
/// 断らずに通る (D-090 の hint の「フォーカスの移動はクリックで」を保つ)。左クリックを後に置くのは、断った後に
/// ボタンが押されたままでない (10 にならない) ことも見るため
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_password_right_click_refused() {
    let f = Fixture::open_with_password("password-right-click");
    let edit = f
        .win
        .child_rect(FIXTURE_PASSWORD_ID)
        .expect("パスワード欄の矩形");
    assert!(
        f.client.contains_rect(&edit),
        "パスワード欄がクライアント領域 {} からはみ出す: {edit}",
        f.client
    );
    let c = edit.center();
    f.activate();

    // (1) 右クリック: 押す前に読んで 4。何も送っていない
    let r = f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{},"button":"right"}}"#,
        c.x, c.y
    ));
    let e = match r {
        Ok(rep) => panic!("パスワード欄の右クリックが通った: {rep:?}"),
        Err(e) => e,
    };
    assert_password_refused(Err(e.clone()), "右クリック");
    let d = e.detail.as_ref().expect("detail");
    assert_eq!(d["point"]["x"], c.x, "{d}");
    assert_eq!(d["point"]["y"], c.y, "{d}");
    let p = e.progress.as_ref().expect("progress");
    assert_eq!(p["executed"], 0, "{p}");
    assert_eq!(p["partial"], false, "{p}");

    // (2) 同じ点の左クリックは通る (押されたままのボタンが無いので 10 にもならない)
    let r = f
        .execute(&format!(r#"{{"type":"click","x":{},"y":{}}}"#, c.x, c.y))
        .expect("パスワード欄の左クリック");
    assert_eq!(r.executed, 1);
    assert_eq!(
        f.win.password_edit_text().as_deref(),
        Ok(FIXTURE_PASSWORD_TEXT),
        "欄の文字列が変わった"
    );
    println!("FIXTURE password right_click refused=1 left_click=ok");
}

/// 操作列の `find` (D-254): 子つきのフィクスチャの窓で `find` を 2 つ並べると、絞らない方は根・ボタン・エディットの
/// 3 要素、種類 `button` で絞った方はボタンだけを返し、矩形がボタンの窓の矩形と一致する。`found` は操作の順で
/// `action_index` が 0 と 1。読むだけ (入力も撮影も前面化もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_run_find_lists_children_twice() {
    let f = Fixture::open_with_controls("run-find");
    let button_rect = f.win.child_rect(FIXTURE_BUTTON_ID).expect("ボタンの矩形");
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 題名は部分一致 (フィクスチャの題名は "ai-cu fixture run-find <pid>")
    let process = serde_json::to_string(&exe_name).unwrap();
    let title = serde_json::to_string("ai-cu fixture run-find").unwrap();
    let actions = format!(
        r#"{{"type":"find","process":{process},"title":{title}}},{{"type":"find","process":{process},"title":{title},"element":{{"type":"button"}}}}"#
    );
    let r = f.execute(&actions).expect("find を 2 つ");
    assert_eq!(r.executed, 2);
    assert_eq!(r.found.len(), 2, "{:?}", r.found);
    for (i, found) in r.found.iter().enumerate() {
        assert_eq!(found.action_index, i, "{found:?}");
        assert_eq!(found.window.hwnd, f.win.hwnd(), "{found:?}");
        assert!(!found.truncated, "{found:?}");
        assert_eq!(found.skipped, 0, "{found:?}");
        assert_eq!(found.note, None, "{found:?}");
    }
    let (all, buttons) = (&r.found[0].elements, &r.found[1].elements);
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(buttons.len(), 1, "{buttons:?}");
    assert_eq!(buttons[0]["type"], "button", "{buttons:?}");
    assert_eq!(buttons[0]["name"], FIXTURE_BUTTON_TEXT, "{buttons:?}");
    assert_eq!(
        buttons[0]["rect"],
        serde_json::to_value(button_rect).unwrap(),
        "UIA の矩形がボタンの窓の矩形 {button_rect} と一致しない: {buttons:?}"
    );
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!(
        "FIXTURE run find all={} buttons={} elapsed_ms={}",
        all.len(),
        buttons.len(),
        r.elapsed_ms
    );
}

/// `wait_for` の文字列の条件が満たされる側 (D-068、D-088): 子つきのフィクスチャの窓に `"text":"二行目"` を付けると、
/// 1 回目の確認でエディットが満たし、`waited[0].element` の種類がエディットの種類、矩形がエディットの窓の矩形になる。
/// 読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_wait_for_text_is_met_by_fixture_edit() {
    let f = Fixture::open_with_controls("wait-text");
    let edit_rect = f.win.child_rect(FIXTURE_EDIT_ID).expect("エディットの矩形");
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 題名は部分一致 (フィクスチャの題名は "ai-cu fixture wait-text <pid>")
    let action = format!(
        r#"{{"type":"wait_for","process":{},"title":{},"text":{},"timeout_ms":3000}}"#,
        serde_json::to_string(&exe_name).unwrap(),
        serde_json::to_string("ai-cu fixture wait-text").unwrap(),
        serde_json::to_string("二行目").unwrap()
    );
    let r = f.execute(&action).expect("wait_for (text)");
    assert_eq!(r.executed, 1);
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    assert_eq!(r.waited[0].checks, 1, "{:?}", r.waited);
    let el = r.waited[0].element.as_ref().expect("要素");
    assert!(
        el["type"].as_str().is_some_and(is_fixture_edit_type),
        "{el}"
    );
    assert_eq!(
        el["rect"],
        serde_json::to_value(edit_rect).unwrap(),
        "UIA の矩形がエディットの窓の矩形 {edit_rect} と一致しない: {el}"
    );
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!("FIXTURE wait_for text element={el}");
}

/// `wait_for` の前面の条件が満たされる側 (D-167): フィクスチャを前面にしてから `"foreground":true` を付けると、
/// 満たされて `waited[0].window` がフィクスチャの窓になる。前面にできなければ `activate` の assert で落ちる
/// (skip にしない)。待ちは読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_wait_for_foreground_is_met_when_fixture_is_foreground() {
    let f = Fixture::open("wait-front");
    f.activate();
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 題名は部分一致 (フィクスチャの題名は "ai-cu fixture wait-front <pid>")
    let action = format!(
        r#"{{"type":"wait_for","process":{},"title":{},"foreground":true,"timeout_ms":3000}}"#,
        serde_json::to_string(&exe_name).unwrap(),
        serde_json::to_string("ai-cu fixture wait-front").unwrap()
    );
    let r = f.execute(&action).expect("wait_for (foreground)");
    assert_eq!(r.executed, 1);
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    assert_eq!(
        r.waited[0].window.as_ref().map(|w| w.hwnd),
        Some(f.win.hwnd()),
        "{:?}",
        r.waited
    );
    assert!(r.waited[0].element.is_none(), "{:?}", r.waited);
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!(
        "FIXTURE wait_for foreground checks={} elapsed_ms={}",
        r.waited[0].checks, r.waited[0].elapsed_ms
    );
}

/// `wait_for` の `trace` の移り変わり (D-169): 子つきのフィクスチャのボタンの名前を、待つ間に別のスレッドから
/// 「ai-cu trace step2」、「ai-cu trace done」の順に書き換えると、`waited[0].trace` に初めの名前・途中・最後の名前の
/// 件が時刻の順に並ぶ。どの件にも題名 (窓の根の名前) を含む名前が無い (根の除外の性質そのものは
/// `fixture_real_names_only_skips_root` が撃つ)。読むだけ (入力も撮影も前面化もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_wait_for_trace_records_button_name_changes() {
    let f = Fixture::open_with_controls("wait-trace");
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 題名は部分一致 (フィクスチャの題名は "ai-cu fixture wait-trace <pid>")。`wait-trace` は題名に当たる語
    let action = format!(
        r#"{{"type":"wait_for","process":{},"title":{},"element":{{"name":"ai-cu trace done"}},"trace":["ai-cu fixture button","ai-cu trace","wait-trace"],"timeout_ms":8000}}"#,
        serde_json::to_string(&exe_name).unwrap(),
        serde_json::to_string("ai-cu fixture wait-trace").unwrap()
    );
    // UIA を温めてから合図を送る (冷えたまま始めると、1 回目の trace の読みが書き換えより遅れて、最初の件に
    // 初めの名前が載らないことがある)
    let warm = Win32Desktop::for_fixture(f.scope())
        .ui_elements(
            f.win.hwnd(),
            &ElementQuery {
                name_any: vec!["ai-cu fixture button".into()],
                limit: 20,
                ..Default::default()
            },
        )
        .expect("UIA の温めの読み");
    assert_eq!(warm.elements.len(), 1, "{warm:?}");
    let win = &f.win;
    let (tx, rx) = mpsc::channel::<()>();
    let (r, renamed) = std::thread::scope(|s| {
        // フィクスチャはスコープを抜けるまで Drop しない (書き換えのスレッドは借りるだけ)
        let renamer = s.spawn(move || {
            if rx.recv().is_err() {
                return Err("合図が来ない".to_string());
            }
            let start = Instant::now();
            let sleep_until = |ms: u64| {
                let at = Duration::from_millis(ms);
                let now = start.elapsed();
                if now < at {
                    std::thread::sleep(at - now);
                }
            };
            sleep_until(2000);
            win.set_child_text(FIXTURE_BUTTON_ID, "ai-cu trace step2")?;
            sleep_until(4000);
            win.set_child_text(FIXTURE_BUTTON_ID, "ai-cu trace done")
        });
        // 合図を送ってから実行器を始める (書き換えの時計は合図から数える)
        tx.send(()).expect("合図を送れない");
        let r = f.execute(&action);
        (r, renamer.join().expect("書き換えのスレッドが落ちた"))
    });
    renamed.expect("ボタンの名前を書き換えられない");
    let r = r.expect("wait_for (trace)");
    assert_eq!(r.executed, 1);
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    let trace = r.waited[0].trace.as_ref().expect("trace が無い");
    assert!(!trace.is_empty(), "{:?}", r.waited);
    assert!(
        trace[0].names.iter().any(|n| n == FIXTURE_BUTTON_TEXT),
        "最初の件に初めの名前が無い: {trace:?}"
    );
    assert!(
        trace
            .iter()
            .any(|e| e.names.iter().any(|n| n == "ai-cu trace step2")),
        "途中の名前の件が無い: {trace:?}"
    );
    assert!(
        trace
            .last()
            .is_some_and(|e| e.names.iter().any(|n| n == "ai-cu trace done")),
        "最後の件に最後の名前が無い: {trace:?}"
    );
    assert!(
        trace.windows(2).all(|w| w[0].elapsed_ms < w[1].elapsed_ms),
        "elapsed_ms が増えていかない: {trace:?}"
    );
    for e in trace {
        assert!(
            !e.names
                .iter()
                .any(|n| n.contains("ai-cu fixture wait-trace")),
            "題名を含む名前が記録に入った: {trace:?}"
        );
        assert!(!e.truncated, "{trace:?}");
        assert!(!e.window_missing, "{trace:?}");
    }
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    let elapsed: Vec<u64> = trace.iter().map(|e| e.elapsed_ms).collect();
    println!(
        "FIXTURE wait_for trace entries={} elapsed={elapsed:?}",
        trace.len()
    );
}

/// 名前だけの読み `names_only` (D-169): 実行器と題名の比較を通さない直の読みで、(1) 題名に当たる語は
/// `names_only: false` なら根に当たる (前提の確かめ) (2) `names_only: true` では根が返らない (3) パスワード欄は
/// `names_only: false` で `password` が真 (前提)、`names_only: true` では要素は返るが `password` が偽 (読まない)。
/// フィクスチャは WS_POPUP でタイトルバーを持たない (タイトルバーの除外はモックのテストが撃つ)。フォーカスを
/// 読まないことは名前だけの読みでは撃てない (クリックが要る)。読むだけ (入力も撮影もしない)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_names_only_skips_root() {
    {
        // 題名は "ai-cu fixture names-only <pid>" (子なし。上のテストの窓と名前を分ける)
        let f = Fixture::open("names-only");
        let desktop = Win32Desktop::for_fixture(f.scope());
        let title_word = ElementQuery {
            name_any: vec!["names-only".into()],
            limit: 20,
            ..Default::default()
        };
        // (1) 当たる前提: names_only なしでは根が 1 件返る
        let roots = desktop
            .ui_elements(f.win.hwnd(), &title_word)
            .expect("UIA の問い合わせ (names_only なし)");
        assert_eq!(roots.elements.len(), 1, "{roots:?}");
        // (2) names_only では根が返らない
        let names = desktop
            .ui_elements(
                f.win.hwnd(),
                &ElementQuery {
                    names_only: true,
                    ..title_word.clone()
                },
            )
            .expect("UIA の問い合わせ (names_only)");
        assert!(names.elements.is_empty(), "根が返った: {names:?}");
        assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    }
    // (3) パスワード欄: names_only ではパスワードを読まない
    let f = Fixture::open_with_password("names-only-pw");
    let desktop = Win32Desktop::for_fixture(f.scope());
    let found = desktop
        .ui_elements(f.win.hwnd(), &password_query(false))
        .expect("UIA の問い合わせ (names_only なし)");
    assert_eq!(found.elements.len(), 1, "{found:?}");
    assert!(
        found.elements[0].password,
        "前提: password が真でない: {found:?}"
    );
    let names = desktop
        .ui_elements(
            f.win.hwnd(),
            &ElementQuery {
                names_only: true,
                ..password_query(false)
            },
        )
        .expect("UIA の問い合わせ (names_only)");
    assert_eq!(names.elements.len(), 1, "{names:?}");
    assert!(
        !names.elements[0].password,
        "names_only でパスワードを読んだ: {names:?}"
    );
    assert!(f.win.events().is_empty(), "{:?}", f.win.events());
    println!(
        "FIXTURE names_only root_plain=1 root_names_only=0 password_plain=true password_names_only=false"
    );
}

/// 条件がそろうまで待つ `wait_for` (D-068)。読むだけで、入力も撮影もしない。フィクスチャのウィンドウと要素が
/// 「ある」で `waited` に入り (要素の矩形はフィクスチャの矩形)、無い題名の `absent` は即時に満たされ、
/// 無い題名の present と無い文字列は 15 になる。最後に 1 回の判定 (`find_window` + `ui_elements`) の所要を出す
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_wait_for_sees_fixture_window_and_element_and_times_out_on_absence() {
    let f = Fixture::open("wait");
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    // 題名は部分一致 (フィクスチャの題名は "ai-cu fixture wait <pid>")
    let title = "ai-cu fixture wait";
    let wait = |title: &str, extra: &str, timeout_ms: u64| -> String {
        format!(
            r#"{{"type":"wait_for","process":{},"title":{}{extra},"timeout_ms":{timeout_ms}}}"#,
            serde_json::to_string(&exe_name).unwrap(),
            serde_json::to_string(title).unwrap()
        )
    };
    // (1) ウィンドウの条件: 最初の判定で満たされる
    let r = f
        .execute(&wait(title, "", 3000))
        .expect("wait_for (window)");
    assert_eq!(r.executed, 1);
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    assert_eq!(
        r.waited[0].window.as_ref().map(|w| w.hwnd),
        Some(f.win.hwnd()),
        "{:?}",
        r.waited
    );
    assert_eq!(r.waited[0].checks, 1);
    assert!(r.waited[0].element.is_none(), "{:?}", r.waited);
    // (2) 要素の条件: フィクスチャの UIA の要素の名前は題名 (fixture_real_uia_finds_fixture_window_element_in_physical_pixels
    // の出力のとおり)。矩形は DWM の枠の矩形と物理ピクセルで一致し、center が付き、text は無い
    let r = f
        .execute(&wait(
            title,
            r#","element":{"name":"ai-cu fixture wait"}"#,
            3000,
        ))
        .expect("wait_for (element)");
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    let el = r.waited[0].element.as_ref().expect("要素");
    let expected = f.win.window_rect().unwrap();
    assert_eq!(
        el["rect"],
        serde_json::to_value(expected).unwrap(),
        "UIA の矩形がフィクスチャの矩形 {expected} と一致しない: {el}"
    );
    // 枠の無いポップアップは window ではなく pane になりうる
    assert!(
        matches!(el["type"].as_str(), Some("window" | "pane")),
        "{el}"
    );
    assert!(!el["center"].is_null(), "{el}");
    assert!(el.get("text").is_none(), "{el}");
    let element_checks = r.waited[0].checks;
    let element_elapsed_ms = r.waited[0].elapsed_ms;
    // (3) 無い題名の absent: 即時に満たされ、window のキーは無い
    let r = f
        .execute(&wait("no-such-fixture-title", r#","absent":true"#, 300))
        .expect("wait_for (absent)");
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    assert_eq!(r.waited[0].checks, 1);
    assert!(r.waited[0].window.is_none(), "{:?}", r.waited);
    let v = serde_json::to_value(&r).unwrap();
    assert!(v["waited"][0].get("window").is_none(), "{v}");
    assert!(v["waited"][0].get("element").is_none(), "{v}");
    // 最初の確認で満たされた absent (timeout_ms 300) には、windows で確かめるよう促す note が付く (D-070)
    assert!(
        r.waited[0].note.is_some_and(|n| n.contains("windows")),
        "{:?}",
        r.waited
    );
    // (4) 無い題名の present: 15、unmet は window、detail.window は null、elapsed_ms は timeout_ms 以上
    let e = f
        .execute(&wait("no-such-fixture-title", "", 300))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::WaitTimeout, "{e}");
    assert_eq!(e.kind.exit_code(), 15);
    let d = e.detail.as_ref().expect("detail");
    assert_eq!(d["unmet"], "window", "{d}");
    assert!(d["window"].is_null(), "{d}");
    assert_eq!(d["timeout_ms"], 300, "{d}");
    let p = e.progress.as_ref().expect("progress");
    assert_eq!(p["executed"], 0, "{p}");
    assert_eq!(p["partial"], false, "{p}");
    assert!(
        p["elapsed_ms"].as_u64().unwrap() >= 300,
        "時間切れは timeout_ms 以上の経過: {p}"
    );
    // (5) 無い文字列: フィクスチャは文字列を持つ要素が無く、子孫も無い。根は値を持たない要素に数えないので
    // unmet は element のまま (D-154)。detail.window にフィクスチャ (題名なし)
    let e = f
        .execute(&wait(title, r#","text":"no-such-text""#, 300))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::WaitTimeout, "{e}");
    let d = e.detail.as_ref().expect("detail");
    assert_eq!(d["unmet"], "element", "{d}");
    assert_eq!(
        d["window"]["hwnd"].as_u64(),
        Some(f.win.hwnd() as u64),
        "{d}"
    );
    assert!(d["window"].get("title").is_none(), "題名は入れない: {d}");
    assert!(
        f.win.events().is_empty(),
        "入力は送らない: {:?}",
        f.win.events()
    );
    // (6) 1 回の判定 (find_window + ui_elements) の所要。主エージェントが読んで design-notes に書くかを決める
    let desktop = Win32Desktop::for_fixture(f.scope());
    let started = Instant::now();
    let w = desktop
        .find_window(&exe_name, Some(title), &|_| true, false)
        .expect("find_window")
        .expect("フィクスチャ");
    let q = ElementQuery {
        name: Some(title.to_string()),
        limit: 1,
        ..Default::default()
    };
    let found = desktop.ui_elements(w.info.hwnd, &q).expect("ui_elements");
    let one_check_ms = started.elapsed().as_millis();
    assert!(!found.elements.is_empty(), "{found:?}");
    println!(
        "FIXTURE wait_for checks={element_checks} elapsed_ms={element_elapsed_ms} one_check_ms={one_check_ms} (1 回の UIA の判定の所要)"
    );
}

/// 画面が落ち着くまで待つ `wait_stable` と、変わるまで待つ `wait_change` (D-081)。入力は送らず、撮った画像は
/// 保存しない (差の割合だけを見る)。(1) 一色のフィクスチャの内側の region で `wait_stable` が満たされる。
/// (2) 1 回の撮影 + 縮小 + 比較の所要を 10 回測る (フィクスチャが見えている間に測り、奥の画面を撮る回数を増やさない)。
/// (3) 同じ region で `wait_change` を始め、別スレッドが (2) で測った撮影の最大の所要から決めた待ち
/// (300 + 4 × 最大、上限 1500 ms。D-173) の後にフィクスチャを隠すと満たされる。隠した後は
/// フィクスチャの奥の画面 (別のアプリの中身) を撮るが保存しない。奥がたまたまフィクスチャと同じ一色なら
/// 満たされず 15 になる (そのときは机の状態を変えて打ち直す)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_wait_stable_and_change_on_fixture() {
    let f = Fixture::open("screen-wait");
    let inner = Rect::new(
        f.client.x + 10,
        f.client.y + 10,
        f.client.w - 20,
        f.client.h - 20,
    );
    let region = format!(
        r#""region":{{"x":{},"y":{},"w":{},"h":{}}}"#,
        inner.x, inner.y, inner.w, inner.h
    );
    // (1) 動かない画面: stable_ms (既定 300) の静けさで満たされる
    let r = f
        .execute(&format!(
            r#"{{"type":"wait_stable",{region},"timeout_ms":3000}}"#
        ))
        .expect("wait_stable");
    assert_eq!(r.executed, 1);
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    let w = &r.waited[0];
    assert_eq!(w.rect, Some(inner), "{w:?}");
    assert!(w.changed_ratio.is_none(), "{w:?}");
    assert!(w.window.is_none(), "{w:?}");
    assert!(w.elapsed_ms >= 300, "静けさは stable_ms 以上: {w:?}");
    assert!(w.checks >= 2, "比べるには 2 回以上撮る: {w:?}");
    assert!(
        r.screenshots.is_empty(),
        "画像は保存しない: {:?}",
        r.screenshots
    );
    let (stable_checks, stable_ms) = (w.checks, w.elapsed_ms);
    // (2) 1 回の撮影 (実の装置の capture) + thumb + frame_diff の所要。主エージェントが読んで design-notes に足す
    let desktop = Win32Desktop::for_fixture(f.scope());
    let base = thumb(&desktop.capture(inner).expect("撮影"));
    let mut costs = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        let small = thumb(&desktop.capture(inner).expect("撮影"));
        // 測るのは所要だけ (通知などが重なっても落とさない。落ち着きは (1) で確かめた)
        std::hint::black_box(frame_diff(&base, &small));
        costs.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    let one_frame_ms_max = costs.iter().cloned().fold(0.0, f64::max);
    let one_frame_ms_avg = costs.iter().sum::<f64>() / costs.len() as f64;
    // 隠すまでの待ち: 遅い回 (撮影、毎回の判定、準備) でも隠す前に基準と 2 枚目を撮れるよう、(2) の最大の
    // 4 倍の余裕を 300 ms に足す。上限 1500 ms で timeout_ms 3000 の中に隠した後の撮影を収める (D-173)
    let hide_delay_ms: u64 = (300 + 4 * one_frame_ms_max.ceil() as u64).min(1500);
    // (3) 変わるのを待つ間に、別スレッドが hide_delay_ms の後にフィクスチャを隠す
    // 時刻はどれもテストの時計 (Instant)。hide の時刻は呼ぶ直前 (隠れる変化はこれより前に起きない)
    let (r, before_wait, done, hide_called) = std::thread::scope(|s| {
        let win = &f.win;
        let hider = s.spawn(move || {
            std::thread::sleep(Duration::from_millis(hide_delay_ms));
            let called = Instant::now();
            win.hide();
            called
        });
        let before_wait = Instant::now();
        let r = f.execute(&format!(
            r#"{{"type":"wait_change",{region},"timeout_ms":3000}}"#
        ));
        let done = Instant::now();
        let called = hider.join().expect("隠すスレッド");
        (r, before_wait, done, called)
    });
    assert!(!f.win.is_visible(), "フィクスチャが隠れていない");
    let r = r.expect("wait_change (フィクスチャを隠した後に満たされる)");
    assert_eq!(r.waited.len(), 1, "{:?}", r.waited);
    let w = &r.waited[0];
    assert_eq!(w.rect, Some(inner), "{w:?}");
    // 起動から待ち始めまでの差 (validate、入力デスクトップの判定) で揺れないよう、時刻はどれもテストの時計で比べる
    let hide_at = hide_called.duration_since(before_wait);
    let change_done = done.duration_since(before_wait);
    // 次に落ちた回に、撮影・毎回の判定・準備のどれが遅いかを読む目安 (D-173)。prep_ms は待ち始めの直前から
    // 製品の待ちの開始までと、戻りの後始末の和。per_check_ms は 1 回の撮影 + 判定 (撮る間隔は製品の
    // WAIT_SCREEN_POLL_MS)
    let prep_ms = change_done
        .as_millis()
        .saturating_sub(u128::from(w.elapsed_ms));
    let checks = w.checks as u64;
    let per_check_ms = w
        .elapsed_ms
        .saturating_sub(ai_cu::plan::WAIT_SCREEN_POLL_MS * checks.saturating_sub(1))
        / checks.max(1);
    // 満たされた wait_change は、基準 (1 回目) と変わったフレームで必ず 2 回以上撮っている。3 回以上なら、
    // 基準と比べて変わらなかったフレームが隠す前に 1 回以上ある (間隔は 100 ms + 撮影、hide は
    // hide_delay_ms の後。(2) で測った撮影の最大の所要から決めた待ち)
    assert!(
        w.checks >= 3,
        "隠す前に基準と 1 回以上比べて、変わらなかった: {w:?} hide_delay_ms={hide_delay_ms} hide_at={hide_at:?} change_done={change_done:?} prep_ms={prep_ms} per_check_ms={per_check_ms} one_frame_ms_max={one_frame_ms_max:.1}"
    );
    // 差の大きさは閾値を超えたこと (満たされたこと) と同じなので見ない。奥の画面しだいで値は揺れる
    let ratio = w.changed_ratio.expect("changed_ratio");
    // 満たされたのは隠した後: 待ち始めの直前から戻るまでの時間は、待ち始めの直前から hide を呼ぶまでの時間以上
    assert!(
        change_done >= hide_at,
        "hide より前に満たされた: 戻り {change_done:?} < hide {hide_at:?} ({w:?})"
    );
    assert!(
        u128::from(w.elapsed_ms) <= change_done.as_millis() + 1,
        "elapsed_ms は待ち始めの直前から戻るまでに収まる: {w:?} {change_done:?}"
    );
    assert!(
        r.screenshots.is_empty(),
        "画像は保存しない: {:?}",
        r.screenshots
    );
    assert!(
        f.win.events().is_empty(),
        "入力は送らない: {:?}",
        f.win.events()
    );
    println!(
        "FIXTURE wait_screen stable_checks={stable_checks} stable_ms={stable_ms} change_ms={} one_frame_ms_max={one_frame_ms_max:.1} one_frame_ms_avg={one_frame_ms_avg:.1} (region {}x{}、debug ビルド。change_checks={} changed_ratio={ratio} hide_at_ms={} hide_delay_ms={hide_delay_ms} prep_ms={prep_ms} per_check_ms={per_check_ms})",
        w.elapsed_ms,
        inner.w,
        inner.h,
        w.checks,
        hide_at.as_millis()
    );
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_scope_rejects_outside_before_sending() {
    let f = Fixture::open("scope");
    let before = input::cursor_pos().unwrap();
    let outside = Point::new(f.client.x + f.client.w as i32 + 50, f.client.y + 10);
    let mut sink = RealSink::for_fixture(f.scope());
    let r = sink.send(&[InputEvent::MoveTo {
        x: outside.x,
        y: outside.y,
    }]);
    assert!(matches!(r, Err(BackendError::OutOfScope(_))), "{r:?}");
    assert_eq!(
        input::cursor_pos().unwrap(),
        before,
        "範囲外の移動は送られていない"
    );
    // 方針でも拒否される (実行器は送る前に止まる)
    let e = f
        .execute(&format!(
            r#"{{"type":"click","x":{},"y":{}}}"#,
            outside.x, outside.y
        ))
        .unwrap_err();
    println!("FIXTURE scope rejected: {e}");
}

/// 主モニタの中央はモニターの上、仮想画面の右下の外はどのモニターの上でもない (`MonitorFromPoint` の
/// `MONITOR_DEFAULTTONULL`。D-151)。読むだけで、入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_on_monitor_reads_primary_center_and_outside() {
    let _watchdog = Watchdog::start("on_monitor");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    let primary = screen::primary_screen().expect("主モニタ");
    let vs = screen::virtual_screen().expect("仮想画面");
    let center = primary.center();
    let outside = Point::new(vs.x + vs.w as i32 + 10, vs.y + vs.h as i32 + 10);
    let desktop = Win32Desktop::new();
    let on_center = desktop.on_monitor(center).expect("on_monitor");
    let on_outside = desktop.on_monitor(outside).expect("on_monitor");
    println!(
        "FIXTURE on_monitor center={center:?}:{on_center} outside={outside:?}:{on_outside} primary={primary} virtual={vs} raw_center={} raw_outside={}",
        screen::point_on_monitor(center),
        screen::point_on_monitor(outside)
    );
    assert!(
        on_center,
        "主モニタの中央 {center:?} がモニターの上と読めない"
    );
    assert!(
        !on_outside,
        "仮想画面の外 {outside:?} がモニターの上と読めた"
    );
}

/// フィクスチャの左半分にカーソルの動く範囲 (`ClipCursor`) を掛けると、`cursor_clip` の読みが掛けた矩形 (物理ピクセル)
/// と一致し、右半分の点の click は送る前に 7 の `cursor_clipped` で断られ、フィクスチャにボタンが届かない。外した後の
/// `cursor_clip` は `None` (D-151)。範囲はフィクスチャの中なので、判定が壊れていてもクリックはフィクスチャに落ちる。
/// 範囲は `ClipCursorGuard` の Drop と 10 秒の見張りで必ず外す。テストの前から範囲が掛かっていれば掛けずに止め、
/// 読み戻しが掛けた矩形と違えば送らずに止める。限界: 掛ける前の確かめ (範囲が無いこと) と `ClipCursor` の間に
/// 利用者のアプリが範囲を掛けると、それを上書きし、外すときに消してしまう (窓は短いので許す)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_click_outside_cursor_clip_is_refused() {
    let f = Fixture::open("clip");
    let c = f.client;
    let left = Rect::new(c.x, c.y, c.w / 2, c.h);
    let target = f.at(c.w as i32 * 3 / 4, c.h as i32 / 2);
    let desktop = Win32Desktop::for_fixture(f.scope());
    // 利用者のアプリ (全画面のゲームなど) が既に範囲を掛けていれば、上書きして消さないよう掛けずに中断する
    let before = desktop.cursor_clip();
    assert!(
        matches!(before, Ok(None)),
        "テストの前から範囲が掛かっている (利用者のアプリの範囲には触れない): {before:?}"
    );
    let guard =
        clip_cursor_for_test(left, Duration::from_secs(10)).expect("ClipCursor を掛けられない");
    let read = desktop.cursor_clip();
    // 送る前に、OS が実際に掛けた範囲が左半分そのものか確かめる (ずれていると、判定が壊れたときに寄せた先が
    // フィクスチャの外になりうる)。合わなければ guard を落としてから止める
    if !matches!(read, Ok(Some(r)) if r == left) {
        drop(guard);
        panic!("読み戻しが掛けた矩形と違うので送らずに止める: set={left} read={read:?}");
    }
    f.win.clear_events();
    let r = f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{}}}"#,
        target.x, target.y
    ));
    let is_button = |x: &FixtureEvent| {
        matches!(
            x,
            FixtureEvent::ButtonDown { .. }
                | FixtureEvent::ButtonUp { .. }
                | FixtureEvent::DoubleClick { .. }
        )
    };
    let ev = f.events_until(|e| e.iter().any(is_button));
    // 断言の前に外す (外した後の読みも見る)
    drop(guard);
    let released = desktop.cursor_clip();
    let raw = input::clip_cursor_rect();
    let vs = screen::virtual_screen();
    let buttons: Vec<&FixtureEvent> = ev.iter().filter(|x| is_button(x)).collect();
    let refused_reason = r.as_ref().err().and_then(|e| e.reason);
    println!(
        "FIXTURE clip set={left} read={read:?} target={target:?} refused_reason={refused_reason:?} events={buttons:?} released={released:?} raw_after={raw:?} virtual={vs:?} raw_equals_virtual={}",
        matches!((&raw, &vs), (Ok(a), Ok(b)) if a == b)
    );
    assert!(
        matches!(read, Ok(Some(r)) if r == left),
        "読み戻しが掛けた矩形と違う: set={left} read={read:?}"
    );
    let e = r.expect_err("範囲の外の click が断られなかった");
    assert_eq!(e.kind, ErrorKind::ForegroundGuard, "{e}");
    assert_eq!(e.reason, Some(ai_cu::error::reason::CURSOR_CLIPPED), "{e}");
    let clip = e
        .detail
        .as_deref()
        .and_then(|d| d.get("clip"))
        .cloned()
        .expect("detail.clip");
    assert_eq!(
        clip,
        serde_json::json!({"x": left.x, "y": left.y, "w": left.w, "h": left.h}),
        "{e}"
    );
    assert!(buttons.is_empty(), "ボタンが届いた: {buttons:?}");
    assert!(
        matches!(released, Ok(None)),
        "外した後の cursor_clip が絞りなしでない: {released:?}"
    );
}

/// ロックしていない今の画面で、入力デスクトップが使える側を返し、WTS のロックが非ロックと読め、
/// 押されたままのキーもボタンも無い (D-066、D-067)。
/// 読むだけで、入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_input_desktop_is_available_and_no_keys_held() {
    // フィクスチャもウォッチドッグも通らないので、ここで錠を取る (別の ai-cu の押下を拾わない。D-244)
    hold_product_input_lock();
    let desktop = Win32Desktop::new();
    assert_eq!(
        desktop.input_desktop().expect("入力デスクトップを読めない"),
        InputDesktop::Available,
        "ロックもセーバーも無い画面で走らせる"
    );
    // WTS のセッションのロック (D-067) が、ロックしていない画面で「非ロック」と読める
    assert_eq!(
        ai_cu::win32::desktop::input_desktop().session_locked,
        Some(false),
        "WTS の SessionFlags がロックしていない画面で UNLOCK を返す"
    );
    assert_eq!(
        desktop.keys_held().expect("keys_held"),
        HeldInputs::default(),
        "確認の間はキーボードとマウスから手を離す"
    );
    println!("FIXTURE input desktop available, no keys held");
}

/// 注入した Shift を、どの経路で抜けても離す (失敗の経路でも押したままにしない)
struct ShiftUp(FixtureScope);

impl Drop for ShiftUp {
    fn drop(&mut self) {
        // 離す送信の失敗 (画面の読みの失敗など) と、UIPI に黙って捨てられた離し (SendInput の戻り値にも出ない) は、
        // 読み直して残っていれば人に知らせる。Shift が押されたままだと、以後の人の操作が狂う
        if let Err(e) = RealSink::for_fixture(self.0).send(&[InputEvent::Key {
            vk: 0x10,
            down: false,
            extended: false,
        }]) {
            eprintln!("FIXTURE Shift を離す送信が失敗: {e}");
        }
        std::thread::sleep(Duration::from_millis(50));
        let still = Win32Desktop::for_fixture(self.0)
            .keys_held()
            .map(|h| h.keys.contains(&"shift"))
            .unwrap_or(true);
        if still {
            eprintln!(
                "FIXTURE Shift が押されたままの可能性がある。手で Shift を 1 回押して離してください"
            );
        }
    }
}

/// 注入した Shift の押下も非同期のキーの状態に載る (Microsoft Learn の GetAsyncKeyState) ので、人が押したままの
/// キーの代わりに使う (D-066)。フィクスチャを前面にしてから Shift を押し、`keys_held` が `shift` を返すことと、
/// 実行器がフィクスチャへの click を 10 `keys_held` で断り、クリックが 1 つも届かないことを確かめ、最後に必ず離す
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_injected_shift_is_seen_by_keys_held_and_run_refuses() {
    let f = Fixture::open("keys-held");
    f.activate();
    let _up = ShiftUp(f.scope());
    RealSink::for_fixture(f.scope())
        .send(&[InputEvent::Key {
            vk: 0x10,
            down: true,
            extended: false,
        }])
        .expect("フィクスチャが前面のときだけ Shift を押す");
    std::thread::sleep(Duration::from_millis(100));
    let held = Win32Desktop::for_fixture(f.scope())
        .keys_held()
        .expect("keys_held");
    assert!(held.keys.contains(&"shift"), "{held:?}");
    f.win.clear_events();
    let c = f.client.center();
    let e = f
        .execute(&format!(r#"{{"type":"click","x":{},"y":{}}}"#, c.x, c.y))
        .unwrap_err();
    assert_eq!(e.kind.exit_code(), 10, "{e}");
    assert_eq!(e.reason, Some("keys_held"));
    assert!(e.progress.is_none(), "何も送る前の失敗: {e}");
    std::thread::sleep(Duration::from_millis(200));
    let ev = f.win.events();
    assert!(
        !ev.iter().any(|x| matches!(
            x,
            FixtureEvent::ButtonDown { .. }
                | FixtureEvent::ButtonUp { .. }
                | FixtureEvent::DoubleClick { .. }
        )),
        "クリックは届いていない: {ev:?}"
    );
    println!("FIXTURE keys_held saw {held:?}, run refused with 10 keys_held");
}

// ---- 修飾キーつきのクリック (D-137) ----
//
// 修飾キーの押下・クリック・抑えのキー (0xE8) の押して離し・逆順の離しが 1 回の SendInput で届くことと、
// Alt クリックで前面の窓がメニュー (SC_KEYMENU) に入らないことを測る。フィクスチャを前面にしてから送る
// (修飾キーは前面の窓に届くので、実行器も前面のガードを通す)

/// Alt の離しから `SC_KEYMENU` が来るのを待つ長さ (離しの記録を見てから)
const KEYMENU_SETTLE_MS: u64 = 200;
/// クリックの後に、押したままの修飾キーが消えるまで待つ上限 (keys_held は非同期のキーの状態を読む)
const MODIFIERS_RELEASED_WITHIN_MS: u64 = 500;

/// 注入した修飾キー (ctrl / shift / alt) を、どの経路で抜けても離す (`ShiftUp` と同じ考え。余計に離すのは無害)。
/// 離した後も残っていれば人に知らせる
struct ModifiersUp(FixtureScope);

impl Drop for ModifiersUp {
    fn drop(&mut self) {
        let keys: Vec<InputEvent> = release_all()
            .into_iter()
            .filter(|e| matches!(e, InputEvent::Key { .. }))
            .collect();
        if let Err(e) = RealSink::for_fixture(self.0).send(&keys) {
            eprintln!("FIXTURE 修飾キーを離す送信が失敗: {e}");
        }
        std::thread::sleep(Duration::from_millis(50));
        let still = Win32Desktop::for_fixture(self.0)
            .keys_held()
            .map(|h| {
                h.keys
                    .iter()
                    .any(|k| matches!(*k, "ctrl" | "shift" | "alt"))
            })
            .unwrap_or(true);
        if still {
            eprintln!(
                "FIXTURE 修飾キーが押されたままの可能性がある。手で Ctrl、Shift、Alt を 1 回ずつ押して離してください"
            );
        }
    }
}

fn keymenu_count(events: &[FixtureEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, FixtureEvent::KeyMenu))
        .count()
}

/// Alt (VK_MENU) の離しの記録を待ち、さらに `KEYMENU_SETTLE_MS` 待ってから記録を読む
fn events_after_alt_up(f: &Fixture) -> Vec<FixtureEvent> {
    let ev = f.events_until(|e| e.contains(&FixtureEvent::KeyUp { vk: 0x12 }));
    assert!(
        ev.contains(&FixtureEvent::KeyUp { vk: 0x12 }),
        "Alt の離しが届かない: {ev:?}"
    );
    std::thread::sleep(Duration::from_millis(KEYMENU_SETTLE_MS));
    f.win.events()
}

/// ctrl+shift のクリックで、左ボタンの押下の時点に Ctrl と Shift が立っていて (Alt は立たない)、実行の後に
/// 押されたままの修飾キーが残らない (D-137)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_click_with_modifiers_reaches_fixture() {
    let f = Fixture::open("click-mods");
    f.activate();
    let _up = ModifiersUp(f.scope());
    let p = f.at(200, 150);
    f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{},"modifiers":["ctrl","shift"]}}"#,
        p.x, p.y
    ))
    .expect("修飾キーつきのクリック");
    let down = FixtureEvent::ButtonDown {
        button: Button::Left,
        x: 200,
        y: 150,
    };
    let ev = f.events_until(|e| e.contains(&FixtureEvent::KeyUp { vk: 0x11 }));
    let released = wait_until(Duration::from_millis(MODIFIERS_RELEASED_WITHIN_MS), || {
        Win32Desktop::for_fixture(f.scope())
            .keys_held()
            .is_ok_and(|h| h.keys.is_empty())
    });
    let at = ev.iter().position(|e| *e == down);
    let before = at.and_then(|i| i.checked_sub(1)).map(|i| &ev[i]);
    println!(
        "FIXTURE click_mods before_down={before:?} released={released} mask_down={} events={}",
        ev.contains(&FixtureEvent::KeyDown { vk: 0xE8 }),
        ev.len()
    );
    assert!(at.is_some(), "クリックが届かない: {ev:?}");
    assert_eq!(
        before,
        Some(&FixtureEvent::Modifiers {
            ctrl: true,
            shift: true,
            alt: false
        }),
        "押下の時点の修飾キー: {ev:?}"
    );
    assert!(
        released,
        "{MODIFIERS_RELEASED_WITHIN_MS} ms 待っても修飾キーが押されたまま"
    );
}

/// alt のクリックで、押下の時点に Alt が立っていて、離した後にフィクスチャがメニュー (SC_KEYMENU) に入らない
/// (離し始める前の抑えのキー 0xE8 が効いている。D-137)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_alt_click_does_not_enter_menu() {
    let f = Fixture::open("alt-click");
    f.activate();
    let _up = ModifiersUp(f.scope());
    let p = f.at(200, 150);
    f.execute(&format!(
        r#"{{"type":"click","x":{},"y":{},"modifiers":["alt"]}}"#,
        p.x, p.y
    ))
    .expect("Alt つきのクリック");
    let ev = events_after_alt_up(&f);
    let keymenu = keymenu_count(&ev);
    println!("FIXTURE alt_click keymenu={keymenu}");
    assert!(
        ev.iter()
            .any(|e| matches!(e, FixtureEvent::Modifiers { alt: true, .. })),
        "押下の時点に Alt が立っていない: {ev:?}"
    );
    let mask = ev
        .iter()
        .position(|e| *e == FixtureEvent::KeyDown { vk: 0xE8 });
    let alt_up = ev
        .iter()
        .position(|e| *e == FixtureEvent::KeyUp { vk: 0x12 });
    assert!(
        matches!((mask, alt_up), (Some(m), Some(u)) if m < u),
        "抑えのキー (0xE8) の押下が Alt の離しより前に届いていない: {ev:?}"
    );
    assert_eq!(keymenu, 0, "Alt クリックでメニューに入った: {ev:?}");
}

/// 対照: 上の Alt クリックと同じ列から抑えのキー (0xE8) だけを抜いて (移動、Alt の押下、左の押下と離し、Alt の離し。
/// 実行器の列 `plan::click_events` と同じ順)
/// フィクスチャ専用の送り口で送り、SC_KEYMENU の数を `FIXTURE alt_click_nomask keymenu=<数>` に出す。断言はしない
/// (1 以上なら、上のテストの 0 件は抑えが効いた証拠になる。0 なら、クリックを挟むだけでメニューに入らないか、
/// このフィクスチャでは測れない。D-137)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_alt_click_without_mask_measures_keymenu() {
    let f = Fixture::open("alt-click-nomask");
    f.activate();
    let _up = ModifiersUp(f.scope());
    let p = f.at(200, 150);
    let alt = |down| InputEvent::Key {
        vk: 0x12,
        down,
        extended: false,
    };
    let left = |down| InputEvent::Button {
        button: Button::Left,
        down,
    };
    RealSink::for_fixture(f.scope())
        .send(&[
            InputEvent::move_to(p),
            alt(true),
            left(true),
            left(false),
            alt(false),
        ])
        .expect("フィクスチャが前面のときだけ、抑えなしの Alt クリックを送る");
    let ev = events_after_alt_up(&f);
    println!(
        "FIXTURE alt_click_nomask keymenu={} alt_at_down={}",
        keymenu_count(&ev),
        ev.iter()
            .any(|e| matches!(e, FixtureEvent::Modifiers { alt: true, .. }))
    );
}

/// 陽性の対照: Alt だけを押して離し (抑えなし)、このフィクスチャが SC_KEYMENU を出す窓かを測る。断言はしない
/// (0 なら、このフィクスチャでは抑えの効き目を測れない。D-137)。前面化のための Alt の空打ちではなく、
/// フィクスチャが前面のときだけ送る (フィクスチャ専用の送り口が前面を確かめる)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_bare_alt_tap_measures_keymenu() {
    let f = Fixture::open("bare-alt");
    f.activate();
    let _up = ModifiersUp(f.scope());
    RealSink::for_fixture(f.scope())
        .send(&[
            InputEvent::Key {
                vk: 0x12,
                down: true,
                extended: false,
            },
            InputEvent::Key {
                vk: 0x12,
                down: false,
                extended: false,
            },
        ])
        .expect("フィクスチャが前面のときだけ Alt を押して離す");
    let ev = events_after_alt_up(&f);
    println!("FIXTURE bare_alt keymenu={}", keymenu_count(&ev));
}

// ---- 操作の前の枠 (D-093、plan 2026-10-28-activity-overlay のステップ 2) ----
//
// 枠の窓 (`src/win32/overlay.rs`) の未確認の前提 (前面を取らない、ヒットテストを素通りする、撮影に写らない、ai-cu の
// 一覧と覆いの判定に出ない、自分の枠の見せる・隠すが `overlay_windows` に映る) を実機で確かめる。入力は送らない
// (フィクスチャの前面化で `activate` がフィクスチャの中をクリックすることはある)。枠は自分のプロセスのものだけを出し、
// テストの終わりに `OverlayThread` の Drop で壊す。ほかのテストのフィクスチャは開いている間ずっと枠を出す (D-094)。
// 自分の枠を数えるテストは枠なしで開き、出す前に `assert_no_own_overlay_shown` で確かめる。
// 予告の間のテスト (D-095) は実行器に `RealIndicator` を渡し、自分の枠が見えてから別スレッドで入力を送る。

/// 枠を見せる期限 (テストの間だけ。ウォッチドッグより短い)
const OVERLAY_SHOW_MS: u64 = 20_000;

/// このプロセスの枠の窓
fn own_overlays() -> Vec<OverlayWindow> {
    overlay_windows(Some(std::process::id()))
}

/// このプロセスの枠のうち、見えているものが `visible` の向き (true: 1 つ以上ある、false: 1 つも無い) になるまで
/// 待つ。なれば、なるまでの経過を返す
fn wait_own_overlay(visible: bool, limit: Duration) -> Option<Duration> {
    let start = Instant::now();
    loop {
        let any = own_overlays().iter().any(|w| w.visible);
        if any == visible {
            return Some(start.elapsed());
        }
        if start.elapsed() > limit {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 出す前に自分の枠が 1 つも見えていないことを確かめる (フィクスチャの枠や前のテストの枠の残りを検出する。D-094)
fn assert_no_own_overlay_shown() {
    assert!(
        own_overlays().iter().all(|w| !w.visible),
        "出す前は自分の枠が見えていない (フィクスチャの枠か前のテストの枠が残っている): {:?}",
        own_overlays()
    );
}

/// 枠のスレッドを立てて見せ、見えるまで待つ
fn show_overlay() -> OverlayThread {
    assert_no_own_overlay_shown();
    let ov = OverlayThread::start().expect("枠のスレッドを立てられない");
    ov.show(OVERLAY_SHOW_MS);
    assert!(
        wait_own_overlay(true, Duration::from_secs(2)).is_some(),
        "show の後 2 秒以内に枠が見えない: {:?}",
        own_overlays()
    );
    // 帯と札の窓がそろって描かれるまで少し待つ
    std::thread::sleep(Duration::from_millis(200));
    ov
}

/// このプロセスの見えている枠の窓の矩形 (重なりの一覧の読み方で)
fn own_overlay_rects() -> Vec<Rect> {
    own_overlays()
        .into_iter()
        .filter(|w| w.visible)
        .filter_map(|w| window::stack_window(w.hwnd))
        .map(|w| w.rect)
        .collect()
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_overlay_does_not_take_foreground() {
    let f = Fixture::open_without_frame("overlay-foreground");
    f.activate();
    let before = window::foreground_hwnd();
    assert_eq!(before, f.win.hwnd(), "フィクスチャが前面");
    let ov = show_overlay();
    std::thread::sleep(Duration::from_millis(300));
    let after = window::foreground_hwnd();
    let shown = own_overlays().iter().filter(|w| w.visible).count();
    ov.release(0);
    println!(
        "FIXTURE overlay foreground before={before:#x} after={after:#x} shown_windows={shown}"
    );
    assert_eq!(after, before, "枠を見せても前面は変わらない");
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_overlay_is_transparent_to_hit_test() {
    let f = Fixture::open_at_corner("overlay-hit");
    let primary = screen::primary_screen().expect("主モニタ");
    let frame = f.win.window_rect().expect("フィクスチャの矩形");
    assert_eq!(
        (frame.x, frame.y),
        (primary.x, primary.y),
        "フィクスチャが主モニタの左上の角にある"
    );
    let ov = show_overlay();
    let rects = own_overlay_rects();
    let hwnd = f.win.hwnd();
    // 上の帯、左の帯、左上の角 (どの帯の太さでも帯の中に入るよう、クライアント領域の縁から 1 ピクセル内側)
    let points = [f.at(100, 1), f.at(1, 100), f.at(1, 1)];
    let mut seen = Vec::new();
    for p in points {
        assert!(
            rects.iter().any(|r| r.contains(p)),
            "点 {p:?} が枠の帯の上にない: {rects:?}"
        );
        seen.push((p, window::root_at(p), window::at_point(p).map(|w| w.hwnd)));
    }
    ov.release(0);
    println!(
        "FIXTURE overlay hit_test fixture={hwnd:#x} overlay_windows={} points={:?}",
        rects.len(),
        seen.iter()
            .map(|(p, root, at)| format!("({},{}) root={root:#x} at={at:#x?}", p.x, p.y))
            .collect::<Vec<_>>()
    );
    for (p, root, at) in seen {
        assert_eq!(root, hwnd, "root_at({p:?}) はフィクスチャ (枠を素通りする)");
        assert_eq!(at, Some(hwnd), "at_point({p:?}) はフィクスチャ");
    }
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_overlay_not_in_capture() {
    let f = Fixture::open_at_corner("overlay-shot");
    let ov = show_overlay();
    let rects = own_overlay_rects();
    // クライアント領域の上の 4 行と左の 4 列 (帯の太さは 96 DPI で 6 ピクセル以上なので、帯の中)
    let c = f.client;
    let strips = [Rect::new(c.x, c.y, c.w, 4), Rect::new(c.x, c.y, 4, c.h)];
    let desktop = Win32Desktop::for_fixture(f.scope());
    let mut results = Vec::new();
    for strip in strips {
        assert!(
            rects.iter().any(|o| o.intersects(&strip)),
            "撮る矩形 {strip} が枠の帯に重ならない: {rects:?}"
        );
        let img = desktop.capture(strip).expect("撮影");
        let (matching, total) = count_fixture_color(&img);
        let first = img.rgba.get(..4).map(|p| p.to_vec());
        results.push((strip, matching, total, first));
    }
    let still_shown = own_overlays().iter().any(|w| w.visible);
    ov.release(0);
    println!(
        "FIXTURE overlay capture shown={still_shown} strips={:?}",
        results
            .iter()
            .map(|(s, m, t, first)| format!("{s} match={m}/{t} first={first:?}"))
            .collect::<Vec<_>>()
    );
    assert!(still_shown, "撮る間も枠が見えていた");
    for (strip, matching, total, _) in results {
        assert!(
            matching * 100 >= total * 99,
            "帯の位置にフィクスチャの色でない画素がある (枠が写った): {strip} {matching}/{total}"
        );
    }
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_overlay_window_lists() {
    // 読み取りだけ (列挙と問い合わせ)。入力も撮影もしない
    let _watchdog = Watchdog::start("overlay-lists");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    let ov = show_overlay();
    let own: Vec<usize> = own_overlays()
        .into_iter()
        .filter(|w| w.visible)
        .map(|w| w.hwnd)
        .collect();
    let listed = window::top_level_windows_detailed();
    let in_list: Vec<usize> = listed
        .iter()
        .filter(|w| w.info.class == OVERLAY_CLASS || own.contains(&w.info.hwnd))
        .map(|w| w.info.hwnd)
        .collect();
    let stack = window::stack_windows().expect("重なりの一覧");
    let in_stack: Vec<(usize, u32, bool)> = stack
        .iter()
        .filter(|w| w.info.class == OVERLAY_CLASS || own.contains(&w.info.hwnd))
        .map(|w| (w.info.hwnd, w.info.pid, w.see_through))
        .collect();
    ov.release(0);
    let own_in_stack = in_stack.iter().filter(|(h, _, _)| own.contains(h)).count();
    println!(
        "FIXTURE overlay lists own_shown={} top_windows={} stack={} own_in_stack={own_in_stack} see_through_all={}",
        own.len(),
        in_list.len(),
        in_stack.len(),
        in_stack.iter().all(|(_, _, s)| *s)
    );
    assert!(!own.is_empty(), "枠が見えていた");
    assert!(
        in_list.is_empty(),
        "windows の一覧に枠の窓が出ない: {in_list:x?}"
    );
    assert_eq!(
        own_in_stack,
        own.len(),
        "見えている自分の枠の窓は重なりの一覧に入る (入ったうえで覆いに数えない): {in_stack:x?}"
    );
    assert!(
        in_stack.iter().all(|(_, _, s)| *s),
        "重なりの一覧の枠の窓は覆いとみなさない (see_through): {in_stack:x?}"
    );
}

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_overlay_own_windows_track_show_and_release() {
    // 読み取りと自分の枠の表示だけ。入力も撮影もしない
    let _watchdog = Watchdog::start("overlay-track");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    let me = std::process::id();
    let others = overlay_windows(None)
        .iter()
        .filter(|w| w.pid != me && w.visible)
        .count();
    assert_no_own_overlay_shown();
    let ov = OverlayThread::start().expect("枠のスレッドを立てられない");
    let created = own_overlays();
    assert!(
        created.iter().all(|w| !w.visible),
        "start は窓を作るだけで見せない: {created:?}"
    );
    // (1) show で見え、見せ始めの時刻を持つ
    ov.show(OVERLAY_SHOW_MS);
    let shown_in = wait_own_overlay(true, Duration::from_secs(2)).expect("show の後に見える");
    std::thread::sleep(Duration::from_millis(100));
    let shown = own_overlays();
    let visible: Vec<&OverlayWindow> = shown.iter().filter(|w| w.visible).collect();
    assert!(
        visible.iter().all(|w| w.since_tick.is_some()),
        "見えている枠は見せ始めの時刻を持つ: {shown:?}"
    );
    // (2) release(0) の後 500 ms 以内に見えなくなり、時刻のプロパティも消える
    ov.release(0);
    let hidden_in = wait_own_overlay(false, Duration::from_millis(500));
    assert!(
        hidden_in.is_some(),
        "release(0) の後 500 ms 以内に見えなくなる: {:?}",
        own_overlays()
    );
    // hide は窓ごとに SW_HIDE してから RemovePropW するので、最後の窓が隠れた直後は
    // プロパティがまだ残っていることがある。消えるまで短く待つ
    let cleared = wait_until(Duration::from_millis(100), || {
        own_overlays().iter().all(|w| w.since_tick.is_none())
    });
    assert!(
        cleared,
        "隠した枠は見せ始めの時刻を持たない: {:?}",
        own_overlays()
    );
    // (3) もう一度 show して release(300): 100 ms 後はまだ見え、200 ms より後かつ 800 ms 以内に見えなくなる。
    // release は命令を積んで起こすだけで戻るので、枠のスレッドが処理し終えた後 (100 ms 後) に読む
    ov.show(OVERLAY_SHOW_MS);
    wait_own_overlay(true, Duration::from_secs(2)).expect("2 回目の show の後に見える");
    let released_at = Instant::now();
    ov.release(300);
    std::thread::sleep(Duration::from_millis(100));
    let still = own_overlays().iter().any(|w| w.visible);
    let still_checked_in = released_at.elapsed();
    let hidden = wait_own_overlay(false, Duration::from_millis(800));
    let lingered_for = hidden.map(|_| released_at.elapsed());
    println!(
        "FIXTURE overlay track windows={} shown_in_ms={} hidden_in_ms={:?} linger300_still={still} (checked in {} ms) linger300_hidden_in_ms={:?} other_pid_shown={others}",
        created.len(),
        shown_in.as_millis(),
        hidden_in.map(|d| d.as_millis()),
        still_checked_in.as_millis(),
        lingered_for.map(|d| d.as_millis())
    );
    assert!(
        still_checked_in < Duration::from_millis(200),
        "release(300) の後の確かめが 200 ms を超えた (残す時間の内側で読めていない): {still_checked_in:?}"
    );
    assert!(still, "release(300) の 100 ms 後はまだ見えている");
    let lingered_for = lingered_for.unwrap_or_else(|| {
        panic!(
            "release(300) の後 800 ms 以内に見えなくなる: {:?}",
            own_overlays()
        )
    });
    assert!(
        lingered_for >= Duration::from_millis(200),
        "release(300) は残す時間を置いてから隠す (200 ms より前に消えた): {lingered_for:?}"
    );
}

/// 延長 (`extend`) は見えていて解かれた枠だけを残し、見えていない枠は出さない (D-107)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_overlay_extend_keeps_released_frame() {
    // 読み取りと自分の枠の表示だけ。入力も撮影もしない
    let _watchdog = Watchdog::start("overlay-extend");
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    assert_no_own_overlay_shown();
    let ov = OverlayThread::start().expect("枠のスレッドを立てられない");
    // (1) 見せていない枠への延長は新しく出さない (立てたばかりのスレッドは active が偽なので、この区間が
    // 見分けるのは extend が active を立ててしまう退行だけ。延長の実装の残りは (2) と (3) が撃つ)
    ov.extend(5000);
    std::thread::sleep(Duration::from_millis(300));
    let not_shown_stays_hidden = own_overlays().iter().all(|w| !w.visible);
    // 断言はすべて計測の行 (println) の後に置く。どれで落ちても経過の値が出力に残る
    // (2) release(1000) の 100 ms 後に extend(3000): 1000 ms の残す時間を越えて残り、延長の後に切れる
    ov.show(OVERLAY_SHOW_MS);
    wait_own_overlay(true, Duration::from_secs(2)).expect("show の後に見える");
    let released_at = Instant::now();
    ov.release(1000);
    std::thread::sleep(Duration::from_millis(100));
    ov.extend(3000);
    let extended_after = released_at.elapsed();
    std::thread::sleep(Duration::from_millis(1500).saturating_sub(released_at.elapsed()));
    let still = own_overlays().iter().any(|w| w.visible);
    let still_at = released_at.elapsed();
    let hidden = wait_own_overlay(
        false,
        Duration::from_millis(4500).saturating_sub(released_at.elapsed()),
    );
    let hidden_in = hidden.map(|_| released_at.elapsed());
    // (3) release(0) で見えなくなった後の延長で戻らない (止められた実行の後)
    ov.show(OVERLAY_SHOW_MS);
    wait_own_overlay(true, Duration::from_secs(2)).expect("3 回目の show の後に見える");
    ov.release(0);
    wait_own_overlay(false, Duration::from_millis(500)).expect("release(0) の後に見えなくなる");
    ov.extend(5000);
    std::thread::sleep(Duration::from_millis(300));
    let stays_hidden_after_release0 = own_overlays().iter().all(|w| !w.visible);
    println!(
        "FIXTURE overlay extend not_shown_stays_hidden={not_shown_stays_hidden} extended_after_ms={} still_at_ms={} hidden_in_ms={:?} release0_stays_hidden={stays_hidden_after_release0}",
        extended_after.as_millis(),
        still_at.as_millis(),
        hidden_in.map(|d| d.as_millis())
    );
    assert!(not_shown_stays_hidden, "見せていない枠は延長で見えない (1)");
    // 重い検査の最中に遅れて、延長が切れた枠に届く誤った落ち方を見分ける
    assert!(
        extended_after < Duration::from_millis(500),
        "release の後 extend を送るまでが 500 ms を超えた (送るのが遅れ、残す時間の内側に届いた保証が無い): {extended_after:?}"
    );
    assert!(
        still_at < Duration::from_millis(2500),
        "release から 1500 ms の確かめが 2500 ms を超えた (延長の内側で読めていない): {still_at:?}"
    );
    assert!(
        still,
        "延長した枠は release(1000) の残す時間を越えて見えている (release から {still_at:?})"
    );
    assert!(
        hidden_in.is_some(),
        "延長の後、release から 4500 ms 以内に見えなくなる: {:?}",
        own_overlays()
    );
    // 延長は送った時刻 (release から 100 ms 以上後) から 3000 ms なので、終わりは release から 3100 ms 以上後。
    // GetTickCount64 の粒度とタイマーのずれを見込んで 2900 ms を下限にする (延長が linger を無視して早く切れる退行を捕まえる)
    assert!(
        hidden_in.is_some_and(|d| d >= Duration::from_millis(2900)),
        "延長した枠は release から 2900 ms より前に消えない: {hidden_in:?}"
    );
    assert!(
        stays_hidden_after_release0,
        "release(0) の後の延長で枠が戻らない: {:?}",
        own_overlays()
    );
    // 後のテストに残さない
    assert_no_own_overlay_shown();
    drop(ov);
}

/// フィクスチャを開いている間は自分の枠が見え、閉じると消える (D-094)。入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_fixture_frame_follows_open_and_drop() {
    assert_no_own_overlay_shown();
    let f = Fixture::open("frame");
    let shown_in = wait_own_overlay(true, Duration::from_secs(2));
    assert!(
        shown_in.is_some(),
        "フィクスチャを開いた後 2 秒以内に自分の枠が見えない: {:?}",
        own_overlays()
    );
    drop(f);
    let hidden_in = wait_own_overlay(false, Duration::from_secs(1));
    println!(
        "FIXTURE frame shown_in_ms={:?} hidden_in_ms={:?}",
        shown_in.map(|d| d.as_millis()),
        hidden_in.map(|d| d.as_millis())
    );
    assert!(
        hidden_in.is_some(),
        "フィクスチャを閉じた後 1 秒以内に自分の枠が消えない: {:?}",
        own_overlays()
    );
}

// ---- 予告の間の人の入力 (D-093、D-095、D-184) ----
//
// 予告の間の人の入力では即座に止まらず、静かさ (`indicator.quiet_ms`) がそろうまで待ってから動き、上限
// (`indicator.lead_max_ms`) まで静かにならなければ何も送らずに 10 `lead_input` で止まり、枠がすぐ消えることを確かめる
// (手順 29 の (b) の置き換え)。人の手の代わりに、別スレッドからフィクスチャの中へ `SendInput` で入力を送る。
// 実行器には `RealIndicator` を渡し、フィクスチャは枠なしで開く (フィクスチャの枠が出ていると予告の間が縮む)。

/// 予告の間の長さ (設定の `indicator.lead_ms`)。方針・断言・時刻はこれから導く
const LEAD_MS: u64 = 1500;
/// 始める直前に要る静かな長さ (設定の `indicator.quiet_ms`。`capture.min_idle_ms` は 0 にして、これが実効の静かさになる)
const LEAD_QUIET_MS: u64 = 700;
/// 静かになるのを待つ上限 (設定の `indicator.lead_max_ms`。延びは `LEAD_MAX_MS - LEAD_MS` の 2000 ms)
const LEAD_MAX_MS: u64 = 3500;
/// 実行の後に枠を残す時間 (止められた実行はすぐ消え、ふつうの終わりは残るのを見分ける)
const LEAD_LINGER_MS: u64 = 5000;
/// マウスのテスト: 自分の枠が見えてから 1 回動かすまで (予告の後半。終わりの 400 ms 前に動かし、静かさが
/// そろうのを予告の終わりより後にする。そろう前に終わる時刻だと、動きを無視する実装でも通ってしまう)
const LEAD_MOUSE_AFTER_MS: u64 = 1100;
/// マウスのテストで静かさが予告の終わりより後にそろう分 (`LEAD_MOUSE_AFTER_MS + LEAD_QUIET_MS - LEAD_MS` の 300 ms)
const LEAD_MOUSE_EXTEND_MS: u64 = LEAD_MOUSE_AFTER_MS + LEAD_QUIET_MS - LEAD_MS;
/// キーのテスト: 自分の枠が見えてから Shift を打つ間隔と、打ち続ける長さ (上限の 3500 ms を越えて打つ)
const LEAD_KEY_EVERY_MS: u64 = 200;
const LEAD_KEY_UNTIL_MS: u64 = 4000;
/// `detail.waited_ms` が上限を越えてよい幅 (眠りの刻みと負荷のずれ)
const LEAD_GIVE_UP_SLACK_MS: u64 = 500;
/// 静かさの比較で見込むずれ (`GetLastInputInfo` の刻みと、送り終えた時刻を入力の時刻より後に取る分)
const LEAD_QUIET_SLACK_MS: u64 = 50;

/// 見えている ai-cu の枠 (どのプロセスでも) の pid
fn visible_overlay_pids() -> Vec<u32> {
    overlay_windows(None)
        .into_iter()
        .filter(|w| w.visible)
        .map(|w| w.pid)
        .collect()
}

/// 見えている枠があれば落とす (黙って飛ばさない。他の枠が見えていると予告の間が縮む)
fn assert_no_overlay_shown_anywhere() {
    let pids = visible_overlay_pids();
    if !pids.is_empty() {
        panic!("他の ai-cu の枠が出ている。消えてからやり直す: pid={pids:?}");
    }
}

/// 予告の間のテストの下ごしらえ: (0) 始まりの知らせ (D-094) を済ませ (出すかは `start_frame` の判定に任せ、
/// 返った枠はすぐ消す)、(1) 見えている枠が無くなるまで 7 秒まで待ち、(2) 自分の枠が見えていないことを確かめる
fn lead_preflight() {
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    drop(start_frame(Frame::Show));
    let _ = wait_own_overlay(false, Duration::from_secs(1));
    let _ = wait_until(Duration::from_secs(7), || visible_overlay_pids().is_empty());
    assert_no_overlay_shown_anywhere();
    assert_no_own_overlay_shown();
}

/// 入力を送るスレッドの送り方
struct LeadSchedule {
    /// 自分の枠が見えてから最初に送るまで
    after_ms: u64,
    /// 2 回目からの間隔と、枠が見えてから打ち続ける長さ (None なら 1 回だけ)
    repeat: Option<(u64, u64)>,
}

/// 入力を送るスレッドの結果
struct LeadInput {
    /// 自分の枠が見えた (見えなければ送らない)
    seen: bool,
    /// 最初に送り終えた時刻 (送れていなければ None)
    first_sent: Option<Instant>,
    /// 送った回数
    sends: u32,
    /// 最初の送信の失敗 (あれば以後は送らない)
    error: Option<BackendError>,
}

/// 自分の枠が見えるまで 2 秒まで待ち、見えてから `schedule` のとおりに `events` をフィクスチャへ送るスレッド
fn spawn_lead_input(
    scope: FixtureScope,
    events: Vec<InputEvent>,
    schedule: LeadSchedule,
) -> std::thread::JoinHandle<LeadInput> {
    std::thread::spawn(move || {
        let mut out = LeadInput {
            seen: false,
            first_sent: None,
            sends: 0,
            error: None,
        };
        if wait_own_overlay(true, Duration::from_secs(2)).is_none() {
            return out;
        }
        out.seen = true;
        let seen_at = Instant::now();
        let mut next = Duration::from_millis(schedule.after_ms);
        loop {
            std::thread::sleep(next.saturating_sub(seen_at.elapsed()));
            if let Err(e) = RealSink::for_fixture(scope).send(&events) {
                out.error = Some(e);
                return out;
            }
            out.first_sent.get_or_insert_with(Instant::now);
            out.sends += 1;
            match schedule.repeat {
                Some((every, until))
                    if next + Duration::from_millis(every) <= Duration::from_millis(until) =>
                {
                    next += Duration::from_millis(every);
                }
                _ => return out,
            }
        }
    })
}

/// 予告の間を撃った 1 回の結果
struct LeadOutcome {
    result: Result<RunReport, AppError>,
    /// 実行を呼んでから返るまで
    returned: Duration,
    /// 実行を呼んでから最初の入力を送り終えるまで (送れていなければ None)
    call_to_sent: Option<Duration>,
    /// 最初の入力を送り終えてから返るまで (送れていなければ None)
    sent_to_return: Option<Duration>,
    /// 返ってから自分の枠が見えなくなるまで (500 ms 以内に消えなければ None)
    hidden_in: Option<Duration>,
    input: LeadInput,
    /// 実行の直前に読んだ `overlay_shown_for_ms()`
    other_shown_ms: Option<u64>,
    /// 返った 200 ms 後のフィクスチャの記録
    events: Vec<FixtureEvent>,
}

impl LeadOutcome {
    /// 失敗を期待するテスト用 (成功していれば落とす)
    fn error(&self) -> &AppError {
        match &self.result {
            Ok(rep) => panic!("予告の間で止まらず実行した: {rep:?}"),
            Err(e) => e,
        }
    }

    /// 成功を期待するテスト用 (失敗していれば落とす)
    fn report(&self) -> &RunReport {
        match &self.result {
            Ok(rep) => rep,
            Err(e) => panic!("予告の間の後に実行しなかった: {e}"),
        }
    }

    /// 予告の間に待った長さ (呼んでから返るまで − 実行の `elapsed_ms`。`elapsed_ms` は予告の後から数える。D-093)。
    /// 実行が失敗していれば None
    fn waited_before_run(&self) -> Option<Duration> {
        self.result.as_ref().ok().map(|r| {
            self.returned
                .saturating_sub(Duration::from_millis(r.elapsed_ms))
        })
    }

    /// フィクスチャにボタンが届いたか
    fn clicked(&self) -> bool {
        self.events.iter().any(|x| {
            matches!(
                x,
                FixtureEvent::ButtonDown { .. }
                    | FixtureEvent::ButtonUp { .. }
                    | FixtureEvent::DoubleClick { .. }
            )
        })
    }
}

/// 入力のスレッドを立て、直前に他の枠を確かめてから、`RealIndicator` でフィクスチャの中心の click を実行する。
/// 方針は `lead_ms` 1500・`quiet_ms` 700・`lead_max_ms` 3500・`capture.min_idle_ms` 0
fn run_lead(f: &Fixture, events: Vec<InputEvent>, schedule: LeadSchedule) -> LeadOutcome {
    let policy = fixture_policy(f.client, |c| {
        c.indicator.lead_ms = LEAD_MS;
        c.indicator.quiet_ms = LEAD_QUIET_MS;
        c.indicator.lead_max_ms = LEAD_MAX_MS;
        c.capture.min_idle_ms = 0;
    });
    let c = f.client.center();
    assert_no_overlay_shown_anywhere();
    let other_shown_ms = overlay_shown_for_ms();
    let input = spawn_lead_input(f.scope(), events, schedule);
    // `ind` は枠が消えたかを読み終えるまで drop しない (Drop が窓を壊すと、消えたかの断言が常に通る)
    let mut ind = RealIndicator::new();
    let start = Instant::now();
    let result = f.execute_lead(
        &policy,
        &format!(r#"{{"type":"click","x":{},"y":{}}}"#, c.x, c.y),
        &mut ind,
        LEAD_LINGER_MS,
    );
    let returned_at = Instant::now();
    let returned = returned_at - start;
    let hidden_in = wait_own_overlay(false, Duration::from_millis(500));
    drop(ind);
    let input = input.join().expect("入力のスレッド");
    let call_to_sent = input
        .first_sent
        .map(|at| at.saturating_duration_since(start));
    let sent_to_return = input
        .first_sent
        .map(|at| returned_at.saturating_duration_since(at));
    std::thread::sleep(Duration::from_millis(200));
    let events = f.win.events();
    LeadOutcome {
        result,
        returned,
        call_to_sent,
        sent_to_return,
        hidden_in,
        input,
        other_shown_ms,
        events,
    }
}

/// 両方のテストに共通の断言: 入力のスレッドが枠を見て送れた
fn assert_lead_input_sent(o: &LeadOutcome) {
    assert!(o.input.seen, "予告の間に自分の枠が見えなかった");
    assert!(
        o.input.error.is_none(),
        "枠を見て入力を送れなかった: {:?}",
        o.input.error
    );
    assert!(o.input.sends > 0, "入力を 1 回も送っていない");
}

/// `FIXTURE lead ...` の 1 行 (重い検査のログから値を拾う)
fn print_lead(what: &str, o: &LeadOutcome, idle_ms: Option<u64>) {
    let opt = |v: Option<u128>| v.map_or("-".to_string(), |v| v.to_string());
    let exit = match &o.result {
        Ok(_) => 0,
        Err(e) => e.kind.exit_code(),
    };
    let waited = o.waited_before_run();
    println!(
        "FIXTURE lead {what} exit={exit} returned_ms={} waited_before_run_ms={} call_to_sent_ms={} sent_to_return_ms={} sends={} idle_ms={} hidden_in_ms={} seen_overlay={} other_shown_ms={}",
        o.returned.as_millis(),
        opt(waited.map(|d| d.as_millis())),
        opt(o.call_to_sent.map(|d| d.as_millis())),
        opt(o.sent_to_return.map(|d| d.as_millis())),
        o.input.sends,
        opt(idle_ms.map(u128::from)),
        opt(o.hidden_in.map(|d| d.as_millis())),
        o.input.seen,
        opt(o.other_shown_ms.map(u128::from)),
    );
}

/// 予告の間にフィクスチャの上でマウスを 1 回 200 px 動かしても止まらず、静かさ (`quiet_ms`) の分だけ遅れてから
/// クリックを送り、枠は残す時間で残る (手順 29 の (b1)。D-184)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_lead_mouse_move_delays_then_runs() {
    lead_preflight();
    let f = Fixture::open_without_frame("lead-mouse");
    let c = f.client.center();
    RealSink::for_fixture(f.scope())
        .send(&[InputEvent::MoveTo {
            x: c.x - 100,
            y: c.y,
        }])
        .expect("カーソルをフィクスチャの中に置く");
    std::thread::sleep(Duration::from_millis(200));
    f.win.clear_events();
    let o = run_lead(
        &f,
        vec![InputEvent::MoveTo {
            x: c.x + 100,
            y: c.y,
        }],
        LeadSchedule {
            after_ms: LEAD_MOUSE_AFTER_MS,
            repeat: None,
        },
    );
    print_lead("mouse", &o, None);
    assert_lead_input_sent(&o);
    let rep = o.report();
    assert!(
        rep.elapsed_ms < LEAD_MS,
        "実行の長さ (予告の後から数える) は click 1 つ分: {rep:?}"
    );
    let waited = o.waited_before_run().expect("成功している");
    let call_to_sent = o.call_to_sent.expect("送れている");
    assert!(
        waited + Duration::from_millis(LEAD_QUIET_SLACK_MS)
            >= Duration::from_millis(LEAD_MS + LEAD_MOUSE_EXTEND_MS),
        "静かさを待って lead_ms {LEAD_MS} より {LEAD_MOUSE_EXTEND_MS} ms 以上延びる (動きを無視すると lead_ms で始まる): {waited:?}"
    );
    assert!(
        waited + Duration::from_millis(LEAD_QUIET_SLACK_MS)
            >= call_to_sent + Duration::from_millis(LEAD_QUIET_MS),
        "動きの後、静かさ (quiet_ms {LEAD_QUIET_MS}) を待ってから動く (待った {waited:?}、呼んでから動かすまで {call_to_sent:?})"
    );
    assert!(
        o.clicked(),
        "クリックがフィクスチャに届いていない: {:?}",
        o.events
    );
    assert!(
        o.hidden_in.is_none(),
        "ふつうの終わりの後は枠が残す時間で残る (500 ms 以内に消えた: {:?})",
        o.hidden_in
    );
}

/// 予告の間に Shift を打ち続けると、上限 (`lead_max_ms`) まで待ってから何も送らずに 10 `lead_input` で止まり、
/// 枠がすぐ消える (手順 29 の (b2)。D-184)。無操作の長さが注入した Shift から来たことも確かめる (`SendInput` が
/// `GetLastInputInfo` を更新する実測)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_lead_gives_up_with_lead_input_while_keys_continue() {
    lead_preflight();
    let f = Fixture::open_without_frame("lead-key");
    f.activate();
    let _up = ShiftUp(f.scope());
    let shift = |down| InputEvent::Key {
        vk: 0x10,
        down,
        extended: false,
    };
    let o = run_lead(
        &f,
        vec![shift(true), shift(false)],
        LeadSchedule {
            after_ms: LEAD_KEY_EVERY_MS,
            repeat: Some((LEAD_KEY_EVERY_MS, LEAD_KEY_UNTIL_MS)),
        },
    );
    let e = o.error();
    let detail = e.detail.as_deref().cloned().unwrap_or_default();
    let idle_ms = detail["idle_ms"].as_u64();
    print_lead("key", &o, idle_ms);
    assert_lead_input_sent(&o);
    assert!(e.progress.is_none(), "何も送る前の失敗: {e}");
    assert_eq!(e.action_index, None, "{e}");
    assert!(e.to_json().get("executed").is_none(), "{}", e.to_json());
    assert_eq!(e.kind.exit_code(), 10, "{e}");
    assert_eq!(e.reason, Some("lead_input"), "{e}");
    assert_eq!(e.hint.as_deref(), Some(LEAD_USER_ACTIVE_HINT), "{e}");
    assert_eq!(detail["lead_ms"].as_u64(), Some(LEAD_MS), "{detail}");
    assert_eq!(detail["quiet_ms"].as_u64(), Some(LEAD_QUIET_MS), "{detail}");
    assert_eq!(detail["min_idle_ms"].as_u64(), Some(0), "{detail}");
    assert_eq!(
        detail["lead_max_ms"].as_u64(),
        Some(LEAD_MAX_MS),
        "{detail}"
    );
    let waited_ms = detail["waited_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("detail に waited_ms が無い: {detail}"));
    assert!(
        (LEAD_MAX_MS..=LEAD_MAX_MS + LEAD_GIVE_UP_SLACK_MS).contains(&waited_ms),
        "上限 (lead_max_ms {LEAD_MAX_MS}) まで待ってから止める: waited_ms={waited_ms}"
    );
    let idle = idle_ms.unwrap_or_else(|| panic!("detail に idle_ms が無い: {detail}"));
    assert!(
        idle < LEAD_QUIET_MS,
        "無操作が注入した Shift から来ていない (idle_ms={idle}、{LEAD_KEY_EVERY_MS} ms ごとに打っている)"
    );
    assert!(
        o.hidden_in.is_some(),
        "返った後 500 ms 以内に自分の枠が消えない: {:?}",
        own_overlays()
    );
    assert!(!o.clicked(), "クリックは届いていない: {:?}", o.events);
}

/// `cond` が真になるまで `limit` の間 10 ms ごとに見る。なれば true
fn wait_until(limit: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if cond() {
            return true;
        }
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- 待ちだけの実行と人のマウス (D-233) ----
//
// 待ちだけの実行は、ai-cu の枠が見えているときだけ人のマウスで止まる。人の手の代わりに、別スレッドから
// フィクスチャの中でカーソルを 1 回動かす。実行器には `RealIndicator` を渡し、フィクスチャは枠なしで開く
// (枠が見えているかを、この `RealIndicator` だけで決めるため)。

/// 待つ長さ (操作列は `wait` 1 つだけ)
const WAIT_ONLY_MS: u64 = 1500;
/// 実行を始めてからカーソルを動かすまで
const WAIT_ONLY_MOVE_AFTER_MS: u64 = 500;
/// 動いたことを読んでから待ちが終わるまでに要る余り (停止の確認は 50 ms ごと。動きを見る確認が必ず入るように)
const WAIT_ONLY_SEEN_MARGIN_MS: u64 = 200;
/// 枠ありの回で、実行の前に解いた枠を残す時間 (実行より長くし、消えるのが停止のためだと分かるように)
const WAIT_ONLY_LINGER_MS: u64 = 10_000;

/// カーソルを動かすスレッドの結果
struct WaitOnlyMove {
    /// 動かす直前に ai-cu の枠 (どのプロセスでも) が見えていたか
    frame: bool,
    /// 動かす直前の時刻
    at: Instant,
    /// 動かした後の位置を読み終えた時刻
    read_at: Instant,
    /// 前後で読んだカーソルの隔たり (物理ピクセル)
    moved_px: f64,
}

/// 待ちだけの実行を撃った 1 回の結果
struct WaitOnlyOutcome {
    result: Result<RunReport, AppError>,
    start: Instant,
    returned_at: Instant,
    /// 返ってから自分の枠が見えなくなるまで (500 ms 以内に消えなければ None。枠なしの回は 0 に近い)
    hidden_in: Option<Duration>,
    moved: WaitOnlyMove,
}

/// カーソルをフィクスチャの中心の左 100 px に置き、`frame` なら前の呼び出しが残した形の枠を見せてから、`wait` だけの
/// 操作列を実行する。始めてから `WAIT_ONLY_MOVE_AFTER_MS` 後に、別スレッドがカーソルを右へ 200 px 動かす。
/// `FIXTURE wait_only ...` の 1 行を出し、送れたこと・動いたこと・枠の見え方を確かめてから返す
fn run_wait_only(f: &Fixture, ind: &mut RealIndicator, frame: bool) -> WaitOnlyOutcome {
    let policy = fixture_policy(f.client, |_| {});
    let c = f.client.center();
    let scope = f.scope();
    RealSink::for_fixture(scope)
        .send(&[InputEvent::MoveTo {
            x: c.x - 100,
            y: c.y,
        }])
        .expect("カーソルをフィクスチャの中に置く");
    std::thread::sleep(Duration::from_millis(200));
    assert_no_overlay_shown_anywhere();
    if frame {
        ind.show(FRAME_SHOW_MS);
        ind.release(WAIT_ONLY_LINGER_MS);
        assert!(
            wait_own_overlay(true, Duration::from_secs(2)).is_some(),
            "show の後 2 秒以内に枠が見えない: {:?}",
            own_overlays()
        );
    }
    let start = Instant::now();
    let mover = std::thread::spawn(move || -> Result<WaitOnlyMove, String> {
        std::thread::sleep(
            Duration::from_millis(WAIT_ONLY_MOVE_AFTER_MS).saturating_sub(start.elapsed()),
        );
        let frame = overlay_shown_for_ms().is_some();
        let before = input::cursor_pos().map_err(|e| format!("動かす前の読み: {e:?}"))?;
        let at = Instant::now();
        RealSink::for_fixture(scope)
            .send(&[InputEvent::MoveTo {
                x: c.x + 100,
                y: c.y,
            }])
            .map_err(|e| format!("送信: {e:?}"))?;
        std::thread::sleep(Duration::from_millis(30));
        let after = input::cursor_pos().map_err(|e| format!("動かした後の読み: {e:?}"))?;
        Ok(WaitOnlyMove {
            frame,
            at,
            read_at: Instant::now(),
            moved_px: after.distance_to_segment(before, before),
        })
    });
    let result = f.execute_lead(
        &policy,
        &format!(r#"{{"type":"wait","ms":{WAIT_ONLY_MS}}}"#),
        ind,
        LEAD_LINGER_MS,
    );
    let returned_at = Instant::now();
    let hidden_in = wait_own_overlay(false, Duration::from_millis(500));
    let moved = mover
        .join()
        .expect("カーソルを動かすスレッド")
        .unwrap_or_else(|e| panic!("カーソルを動かせなかった (frame={frame}): {e}"));
    let exit = match &result {
        Ok(_) => 0,
        Err(e) => e.kind.exit_code(),
    };
    println!(
        "FIXTURE wait_only frame={} exit={exit} returned_ms={} moved_px={}",
        moved.frame,
        (returned_at - start).as_millis(),
        moved.moved_px.round()
    );
    assert_eq!(
        moved.frame, frame,
        "動かした時点の枠の見え方が違う (別の ai-cu の枠が出たか、自分の枠が消えた)"
    );
    // 動いていないと「止まらない」が自明に通る
    assert!(
        moved.moved_px > f64::from(policy.mouse_threshold_px()),
        "カーソルが閾値 {} px を超えて動いていない: {}",
        policy.mouse_threshold_px(),
        moved.moved_px
    );
    WaitOnlyOutcome {
        result,
        start,
        returned_at,
        hidden_in,
        moved,
    }
}

/// 待ちだけの実行は、枠が出ていなければ人のマウスで止まらずに最後まで待ち、前の呼び出しが残した枠が見えていれば
/// 6 で止まって枠もすぐ消える (D-233、D-107)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_wait_only_run_stops_on_mouse_only_with_frame() {
    lead_preflight();
    let f = Fixture::open_without_frame("wait-only");
    // `ind` は枠が消えたかを読み終えるまで drop しない (Drop が窓を壊すと、消えたかの断言が常に通る)
    let mut ind = RealIndicator::new();

    // (1) 枠なし: 動きを見ても止まらない
    let o = run_wait_only(&f, &mut ind, false);
    let rep = match &o.result {
        Ok(rep) => rep,
        Err(e) => panic!("枠が無いのに待ちが止まった: {e}"),
    };
    assert!(
        rep.elapsed_ms >= WAIT_ONLY_MS,
        "最後まで待っていない: {rep:?}"
    );
    assert!(
        o.moved.read_at + Duration::from_millis(WAIT_ONLY_SEEN_MARGIN_MS) <= o.returned_at,
        "待ちの終わり際に動いたので、止まらないことを確かめられていない (始めてから {:?} に動き、{:?} に返った)",
        o.moved.read_at - o.start,
        o.returned_at - o.start
    );

    // (2) 枠あり: 6 で止まり、残っていた枠が消える
    let o = run_wait_only(&f, &mut ind, true);
    let e = match &o.result {
        Ok(rep) => panic!("枠が見えているのに止まらなかった: {rep:?}"),
        Err(e) => e,
    };
    assert_eq!(e.kind.exit_code(), 6, "{e}");
    assert!(e.message.contains("マウスが予定の位置から"), "{e}");
    assert!(
        o.returned_at >= o.moved.at,
        "動かす前に止まった (人が触れた可能性): {e}"
    );
    assert!(
        o.returned_at - o.start < Duration::from_millis(WAIT_ONLY_MS),
        "待ちの途中で返っていない: {:?}",
        o.returned_at - o.start
    );
    assert!(
        o.hidden_in.is_some(),
        "止まった後 500 ms 以内に自分の枠が消えない: {:?}",
        own_overlays()
    );
    drop(ind);
}

// ---- 長い待ちの間の枠 (D-263) ----

/// 枠を残す時間 (待つ間に延ばす長さも同じ。待ちより短くし、延ばさなければ途中で消えるように)
const LONG_WAIT_LINGER_MS: u64 = 2500;
/// 待つ長さ (操作列は `wait` 1 つだけ)
const LONG_WAIT_MS: u64 = 6000;
/// 待つ間に自分の枠を読む間隔
const LONG_WAIT_READ_EVERY_MS: u64 = 100;
/// 返ってから枠が消えるまでの上限 (最後の延長から残す時間 + 余裕)
const LONG_WAIT_HIDE_LIMIT_MS: u64 = 3500;

/// 前の呼び出しが残した枠は、残す時間より長い待ちの間も見え続け、返った後は残す時間のうちに消える (D-263)。
/// 入力は送らない
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_long_wait_keeps_frame() {
    lead_preflight();
    let f = Fixture::open_without_frame("long-wait");
    let policy = fixture_policy(f.client, |_| {});
    // `ind` は枠が消えたかを読み終えるまで drop しない (Drop が窓を壊すと、消えたかの断言が常に通る)
    let mut ind = RealIndicator::new();
    ind.show(FRAME_SHOW_MS);
    ind.release(LONG_WAIT_LINGER_MS);
    assert!(
        wait_own_overlay(true, Duration::from_secs(2)).is_some(),
        "show の後 2 秒以内に枠が見えない: {:?}",
        own_overlays()
    );
    let done = AtomicBool::new(false);
    let (result, (reads, missed)) = std::thread::scope(|s| {
        let reader = s.spawn(|| {
            let (mut reads, mut missed) = (0u32, 0u32);
            while !done.load(Ordering::SeqCst) {
                reads += 1;
                if !own_overlays().iter().any(|w| w.visible) {
                    missed += 1;
                }
                std::thread::sleep(Duration::from_millis(LONG_WAIT_READ_EVERY_MS));
            }
            (reads, missed)
        });
        let result = f.execute_lead(
            &policy,
            &format!(r#"{{"type":"wait","ms":{LONG_WAIT_MS}}}"#),
            &mut ind,
            LONG_WAIT_LINGER_MS,
        );
        done.store(true, Ordering::SeqCst);
        (result, reader.join().expect("枠を読むスレッド"))
    });
    let hidden_in = wait_own_overlay(false, Duration::from_millis(LONG_WAIT_HIDE_LIMIT_MS));
    let exit = match &result {
        Ok(_) => 0,
        Err(e) => e.kind.exit_code(),
    };
    println!(
        "FIXTURE long wait exit={exit} reads={reads} missed={missed} hidden_in_ms={:?}",
        hidden_in.map(|d| d.as_millis())
    );
    match &result {
        Ok(rep) => assert!(rep.elapsed_ms >= LONG_WAIT_MS, "{rep:?}"),
        Err(e) if exit == 6 => {
            panic!("待ちの間に人がマウスに触れたので確かめられていない。触れずにやり直す: {e}")
        }
        Err(e) => panic!("待ちが失敗した: {e}"),
    }
    // 読めていなければ「見えなかった回が無い」が自明に通る。1 回の読みの遅れを見込んで半分を下限にする
    assert!(
        u64::from(reads) >= LONG_WAIT_MS / LONG_WAIT_READ_EVERY_MS / 2,
        "枠を読んだ回数が少ない: {reads}"
    );
    assert_eq!(missed, 0, "待ちの途中で枠が消えた ({reads} 回のうち)");
    assert!(
        hidden_in.is_some(),
        "返った後 {LONG_WAIT_HIDE_LIMIT_MS} ms 以内に自分の枠が消えない: {:?}",
        own_overlays()
    );
    drop(ind);
}

// ---- 移動を含まないマウスの束の戻し (D-240) ----
//
// 実行の間に、人の手の代わりの別スレッドがフィクスチャの中でカーソルを動かす。閾値 (既定 50 px) の内の動きは
// 束の頭で判定した点へ戻され、戻した分は人のマウスの見張りに足し込まれる

/// 保つ click の間にカーソルをずらす量 (閾値の内)
const ANCHOR_HOLD_SHIFT_PX: i32 = 30;
/// 押下が見えてからずらすまで
const ANCHOR_HOLD_MOVE_AFTER_MS: u64 = 100;
/// ゆっくりずらし続ける scroll のノッチの数 (20 ms ごとなので約 1.2 秒)
const ANCHOR_DRIFT_NOTCHES: usize = 60;
/// 1 回にずらす量と間隔、ずらし続ける上限
const ANCHOR_DRIFT_STEP_PX: i32 = 8;
const ANCHOR_DRIFT_EVERY_MS: u64 = 20;
const ANCHOR_DRIFT_FOR_MS: u64 = 1500;

/// カーソルをフィクスチャの中の `p` に置き、記録を消す。実行の最初の移動の線分を 1 点に潰し、別スレッドの動きが
/// 線分の上に乗って「自分の移動の途中」と読まれないようにする
fn put_cursor(f: &Fixture, p: Point) {
    RealSink::for_fixture(f.scope())
        .send(&[InputEvent::move_to(p)])
        .expect("カーソルをフィクスチャの中に置く");
    std::thread::sleep(Duration::from_millis(100));
    f.win.clear_events();
}

/// 押して保つ click の間に人がカーソルを閾値の内で動かしても、離しはガードが判定した点に届く (D-240)。
/// 戻しをやめると、離しが 30 px 右に届いて落ちる (対照)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_click_hold_release_returns_to_guarded_point() {
    let f = Fixture::open("anchor-hold");
    let p = f.at(200, 150);
    put_cursor(&f, p);
    let action = format!(
        r#"{{"type":"click","x":{},"y":{},"hold_ms":{CLICK_HOLD_MS}}}"#,
        p.x, p.y
    );
    let scope = f.scope();
    let win = &f.win;
    let is_up = |e: &FixtureEvent| matches!(e, FixtureEvent::ButtonUp { .. });
    let (r, moved) = std::thread::scope(|s| {
        // 動かした後に読んだ隔たりと、その時点で離しがまだ届いていなかったかを返す
        let mover = s.spawn(move || -> Result<(f64, bool), String> {
            let down = wait_until(Duration::from_secs(5), || {
                win.events()
                    .iter()
                    .any(|e| matches!(e, FixtureEvent::ButtonDown { .. }))
            });
            if !down {
                return Err("5 秒のうちに押下が届かない".to_string());
            }
            std::thread::sleep(Duration::from_millis(ANCHOR_HOLD_MOVE_AFTER_MS));
            let before = input::cursor_pos().map_err(|e| format!("動かす前の読み: {e:?}"))?;
            RealSink::for_fixture(scope)
                .send(&[InputEvent::MoveTo {
                    x: before.x + ANCHOR_HOLD_SHIFT_PX,
                    y: before.y,
                }])
                .map_err(|e| format!("送信: {e:?}"))?;
            std::thread::sleep(Duration::from_millis(30));
            let after = input::cursor_pos().map_err(|e| format!("動かした後の読み: {e:?}"))?;
            Ok((
                after.distance_to_segment(before, before),
                !win.events().iter().any(is_up),
            ))
        });
        let r = f.execute(&action);
        (r, mover.join().expect("カーソルを動かすスレッドが落ちた"))
    });
    let ev = f.events_until(|e| e.iter().any(is_up));
    println!("events: {ev:?}");
    let ups: Vec<&FixtureEvent> = ev.iter().filter(|e| is_up(e)).collect();
    let (moved_px, still_held) = moved.expect("カーソルを動かせなかった");
    let up = match ups.first() {
        Some(FixtureEvent::ButtonUp { x, y, .. }) => format!("({x},{y})"),
        _ => "none".to_string(),
    };
    println!(
        "FIXTURE anchor_hold moved_px={} up={up}",
        moved_px.round() as i32
    );
    // 動いていないか、離しの後に動いたなら、離しの点は自明に合う
    assert_eq!(
        moved_px.round() as i32,
        ANCHOR_HOLD_SHIFT_PX,
        "カーソルが {ANCHOR_HOLD_SHIFT_PX} px 動いていない"
    );
    assert!(still_held, "動かし終える前に離しが届いた");
    assert_eq!(r.expect("閾値の内の動きでは止まらない").executed, 1);
    assert_eq!(
        ups,
        vec![&FixtureEvent::ButtonUp {
            button: Button::Left,
            x: 200,
            y: 150
        }],
        "{ev:?}"
    );
}

/// 束ごとにカーソルを戻しても、人がゆっくり動かし続ければ、戻した分の足し込みで scroll が途中で止まる (D-240)。
/// 足し込みをやめると、ずれが束ごとに 0 に戻り、最後まで送って落ちる (対照)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_scroll_stops_on_slow_mouse_drift() {
    let f = Fixture::open("anchor-drift");
    let c = f.client.center();
    put_cursor(&f, c);
    let action = format!(
        r#"{{"type":"scroll","x":{},"y":{},"clicks":-{ANCHOR_DRIFT_NOTCHES}}}"#,
        c.x, c.y
    );
    let scope = f.scope();
    let win = &f.win;
    let is_wheel = |e: &FixtureEvent| matches!(e, FixtureEvent::Wheel { .. });
    let returned = AtomicBool::new(false);
    let returned_ref = &returned;
    let (r, moves) = std::thread::scope(|s| {
        // 動かした回数を返す。実行が返るか上限の時間で必ず終わるので、実行の側が panic しても scope が合流する
        let mover = s.spawn(move || -> Result<u32, String> {
            if !wait_until(Duration::from_secs(5), || win.events().iter().any(is_wheel)) {
                return Err("5 秒のうちに最初のホイールが届かない".to_string());
            }
            let mut sink = RealSink::for_fixture(scope);
            let start = Instant::now();
            let mut moves = 0;
            while !returned_ref.load(Ordering::SeqCst)
                && start.elapsed() < Duration::from_millis(ANCHOR_DRIFT_FOR_MS)
            {
                let now = input::cursor_pos().map_err(|e| format!("カーソルの読み: {e:?}"))?;
                let next = Point::new(now.x + ANCHOR_DRIFT_STEP_PX, now.y);
                // フィクスチャの外へ出る点は送らない
                if scope.rect.contains(next) {
                    sink.send(&[InputEvent::move_to(next)])
                        .map_err(|e| format!("送信: {e:?}"))?;
                    moves += 1;
                }
                std::thread::sleep(Duration::from_millis(ANCHOR_DRIFT_EVERY_MS));
            }
            Ok(moves)
        });
        let r = f.execute(&action);
        returned.store(true, Ordering::SeqCst);
        (r, mover.join().expect("カーソルを動かすスレッドが落ちた"))
    });
    // 送り終えたホイールが窓に届くのを待ってから数える
    std::thread::sleep(Duration::from_millis(200));
    let wheels = f.win.events().iter().filter(|e| is_wheel(e)).count();
    let exit = match &r {
        Ok(_) => 0,
        Err(e) => e.kind.exit_code(),
    };
    let distance_px = r
        .as_ref()
        .err()
        .and_then(|e| e.detail.as_deref())
        .and_then(|d| d["distance_px"].as_i64());
    println!(
        "FIXTURE anchor_drift exit={exit} wheels={wheels} distance_px={}",
        distance_px.map_or("none".to_string(), |d| d.to_string())
    );
    let moves = moves.expect("カーソルを動かせなかった");
    assert!(moves > 0, "カーソルを 1 回も動かしていない");
    let e = r.expect_err("ゆっくり動かし続けても止まらなかった");
    assert_eq!(e.kind.exit_code(), 6, "{e}");
    assert_eq!(e.reason, None, "{e}");
    assert!(e.message.contains("マウスが予定の位置から"), "{e}");
    assert!(e.message.contains("束の頭で戻した分を含む"), "{e}");
    let threshold = i64::from(f.policy.mouse_threshold_px());
    assert!(
        distance_px.is_some_and(|d| d > threshold),
        "distance_px が閾値 {threshold} を超えていない: {distance_px:?}"
    );
    assert!(
        (1..ANCHOR_DRIFT_NOTCHES).contains(&wheels),
        "途中で止まっていない: wheels={wheels}"
    );
}

// ---- 入力の錠 (D-113) ----
//
// 別のスレッドが pid 入りの名前の錠を持っている間、工場 (`RealDevices`) の配線ごとの実行器が待ち、解かれてから
// フィクスチャの中をクリックすることを確かめる。実行器に渡す錠に既定の名前 `Local\ai-cu-input` は使わない (その錠は
// このプロセスの専用のスレッドが持っていて (D-244)、実行器のスレッドからは取れない)。
// 既定の名前の錠をプロセスとして持てていることは `fixture_real_process_holds_product_input_lock` が見る

/// 別のスレッドが錠を持ち続ける長さ
const LOCK_HOLD_MS: u64 = 700;
/// 実行器が待ったとみなす下限 (持ち続ける長さから、知らせを受けてから時計を始めるまでのずれを引いた分)
const LOCK_WAIT_MIN_MS: u64 = 600;

#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_input_lock_waits_for_other_holder() {
    // 始まりの知らせ (D-094) は済ませ、フィクスチャは枠なしで開く (実行器の枠は工場の `RealIndicator` が出す)
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    drop(start_frame(Frame::Show));
    let f = Fixture::open_without_frame("input_lock");
    f.win.clear_events();
    let name = format!("Local\\ai-cu-input-test-{}-fixture", std::process::id());
    let (held_tx, held_rx) = mpsc::channel::<()>();
    let holder_name = name.clone();
    let holder = std::thread::spawn(move || {
        let m = InputMutex::open(&holder_name).expect("錠を開ける");
        assert!(m.try_lock().expect("錠を試せる"), "空いている錠が取れない");
        held_tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(LOCK_HOLD_MS));
        let released_at = Instant::now();
        m.unlock().expect("持ったスレッドで解ける");
        released_at
    });
    held_rx.recv().expect("錠を取った知らせ");
    // 待った実行の予告の間 (既定 3000 ms) で経過の断言が満たされないように、予告の間は 0 にする
    let policy = fixture_policy(f.client, |c| c.indicator.lead_ms = 0);
    let p = f.at(200, 150);
    let mut devices = RealDevices::with_input_lock_name(&name);
    let start = Instant::now();
    let r = {
        let (mut indicator, mut input_lock) = devices.indicator_and_lock();
        f.execute_locked(
            &policy,
            &format!(r#"{{"type":"click","x":{},"y":{}}}"#, p.x, p.y),
            indicator.as_mut(),
            input_lock.as_mut(),
            0,
        )
    };
    let returned_at = Instant::now();
    let waited = returned_at - start;
    let released_at = holder.join().expect("錠を持つスレッド");
    let ev = f.events_until(|e| {
        e.iter().any(|x| {
            matches!(
                x,
                FixtureEvent::ButtonUp {
                    button: Button::Left,
                    ..
                }
            )
        })
    });
    let clicked = ev.contains(&FixtureEvent::ButtonUp {
        button: Button::Left,
        x: 200,
        y: 150,
    });
    println!(
        "FIXTURE input_lock waited_ms={} clicked={clicked}",
        waited.as_millis()
    );
    r.expect("錠が解かれた後の実行");
    assert!(clicked, "フィクスチャにクリックが届かない: {ev:?}");
    assert!(
        waited >= Duration::from_millis(LOCK_WAIT_MIN_MS),
        "錠を待たずに返った: {waited:?}"
    );
    assert!(
        returned_at > released_at,
        "錠が解かれる前に返った (返るまで {waited:?})"
    );
}

/// フィクスチャを開いている間、製品の入力の錠はこのプロセスの専用のスレッドが持っていて、別のスレッドからは
/// 取れない (別のプロセスからも同じ。D-244)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_process_holds_product_input_lock() {
    let _f = Fixture::open("product_lock");
    let other = InputMutex::open(INPUT_LOCK_NAME).expect("錠を開ける");
    let took = other.try_lock().expect("錠を試せる");
    if took {
        other.unlock().expect("持ったスレッドで解ける");
    }
    println!("FIXTURE product_lock other_try={took}");
    assert!(!took, "実機テストの間、製品の入力の錠が空いている");
}

/// 取った錠は、`hold_lock_for_process` が返った後も持ち続ける (D-244)。実デスクトップに触れない
#[test]
fn hold_lock_for_process_keeps_others_out() {
    let name = format!("Local\\ai-cu-input-test-{}-hold", std::process::id());
    hold_lock_for_process(&name, Duration::from_secs(5)).expect("空いている錠を取れる");
    let other = InputMutex::open(&name).expect("錠を開ける");
    assert!(
        !other.try_lock().expect("錠を試せる"),
        "持ち続けるはずの錠が別のスレッドから取れた"
    );
}

/// 別の持ち主がいる間は `limit` で諦め、次の手が分かる文を返し、錠を残さない (D-244)。実デスクトップに触れない
#[test]
fn hold_lock_for_process_gives_up_when_held() {
    const LIMIT: Duration = Duration::from_millis(200);
    /// 持ち主が自分で解くまでの上限 (`limit` を見ない誤りでも固まらせず、断言で落とす)
    const HOLDER_LIMIT: Duration = Duration::from_secs(5);
    let name = format!("Local\\ai-cu-input-test-{}-give-up", std::process::id());
    let (held_tx, held_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let holder_name = name.clone();
    let holder = std::thread::spawn(move || {
        let m = InputMutex::open(&holder_name).expect("錠を開ける");
        assert!(m.try_lock().expect("錠を試せる"), "空いている錠が取れない");
        held_tx.send(()).unwrap();
        let _ = go_rx.recv_timeout(HOLDER_LIMIT);
        m.unlock().expect("持ったスレッドで解ける");
    });
    held_rx.recv().expect("錠を取った知らせ");
    let start = Instant::now();
    let r = hold_lock_for_process(&name, LIMIT);
    let elapsed = start.elapsed();
    let _ = go_tx.send(());
    holder.join().expect("錠を持つスレッド");
    let e = r.expect_err("別の持ち主がいるのに取れた");
    assert!(e.contains("設定の画面"), "{e}");
    assert!(elapsed >= LIMIT, "待たずに諦めた: {elapsed:?}");
    let other = InputMutex::open(&name).expect("錠を開ける");
    assert!(
        other.try_lock().expect("錠を試せる"),
        "諦めた側が錠を残している"
    );
    other.unlock().expect("解ける");
}

/// clipboard の実機テストを走らせる環境変数 (D-157)。`1` のときだけ利用者のクリップボードに触れる
const CLIPBOARD_REAL_ENV: &str = "AI_CU_CLIPBOARD_REAL";

/// 書き戻しで `Busy` を試し直す間隔と上限 (D-157)
const CLIPBOARD_RESTORE_RETRY_MS: u64 = 50;
const CLIPBOARD_RESTORE_LIMIT_MS: u64 = 1000;

/// 置く前のクリップボードの文を、テストの終わりに (失敗しても) 書き戻す (D-157)。Drop の中で panic しない。
///
/// - 書き戻すのは、置いた後の更新の番号 (`set_sequence`) を記録した後だけ。置く前に panic したら記録が無いので
///   書き戻さない (`FIXTURE clipboard restore_skipped (not set)`)
/// - 元に文が無ければ書き戻さず、テストの文が残る旨を出す (`restore_skipped (no text before ...)`。空にする口は作らない)
/// - 書き戻す直前の番号が記録と違えば、置いた後に人か他のアプリが書き換えたので、その中身を壊さないよう書き戻さない
///   (`restore_skipped (changed after set)`)。番号を見てから `set_text` が開くまでの短い間は許容する
/// - 元の文は UTF-16 のまま持つ。`set_text` は `&str` を取るので、UTF-16 として壊れていれば書き換えずに
///   `restore_skipped (not valid UTF-16)`
/// - 書き戻せなければ `restore_failed`
struct RestoreClipboard {
    before: Option<Vec<u16>>,
    set_sequence: Option<u32>,
}

impl Drop for RestoreClipboard {
    fn drop(&mut self) {
        let Some(expected) = self.set_sequence else {
            println!("FIXTURE clipboard restore_skipped (not set)");
            return;
        };
        let Some(units) = self.before.take() else {
            println!(
                "FIXTURE clipboard restore_skipped (no text before; the test text stays on the clipboard)"
            );
            return;
        };
        if ai_cu::win32::clipboard::sequence_number() != expected {
            println!("FIXTURE clipboard restore_skipped (changed after set)");
            return;
        }
        let Ok(text) = String::from_utf16(&units) else {
            println!("FIXTURE clipboard restore_skipped (not valid UTF-16)");
            return;
        };
        let start = Instant::now();
        loop {
            match ai_cu::win32::clipboard::set_text(&text) {
                Ok(ai_cu::device::ClipboardSet::Set) => return,
                Ok(ai_cu::device::ClipboardSet::Busy(_))
                    if start.elapsed() < Duration::from_millis(CLIPBOARD_RESTORE_LIMIT_MS) =>
                {
                    std::thread::sleep(Duration::from_millis(CLIPBOARD_RESTORE_RETRY_MS));
                }
                other => {
                    println!("FIXTURE clipboard restore_failed ({other:?})");
                    return;
                }
            }
        }
    }
}

/// 操作列の `clipboard` を、フィクスチャ専用の装置で実のクリップボードに通す (D-157)。LF の改行が CRLF にそろって
/// 置かれ、Win+V の履歴とクラウドの同期から外す印 3 つがすべて付き、結果に文字数と行数が出ることを見る。
/// 前面にもフィクスチャにも入力は送らない (フィクスチャは装置の範囲とウォッチドッグのためだけに開く)。
///
/// 利用者のクリップボードを書き換えるので、`AI_CU_CLIPBOARD_REAL=1` のときだけ走る。無ければ
/// `FIXTURE clipboard skipped (set AI_CU_CLIPBOARD_REAL=1)` を出して通る (`--ignored` が通っても clipboard は
/// 確かめていない)。立っていても、置く前のクリップボードに次のどれかがあれば、書き換えずに skip を出して通る:
/// 印 `ExcludeClipboardContentFromMonitorProcessing` (パスワード管理ソフトの秘密の可能性。前に ai-cu が置いた
/// 中身にも付く) は `skipped (monitor-excluded content present)`、文字の形式 (と ai-cu の残りの印) 以外の形式
/// (画像など) は `skipped (non-text formats present)`、確かめた後に書き換えられたら `skipped (changed)`。
/// 置く前の文は `RestoreClipboard` が書き戻すが、文字以外の形式は戻らないので、立てて走らせるのは利用者の了承を
/// 得た回だけ
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_clipboard_sets_text_with_history_exclusion() {
    use ai_cu::win32::clipboard;
    if std::env::var(CLIPBOARD_REAL_ENV).as_deref() != Ok("1") {
        println!("FIXTURE clipboard skipped (set {CLIPBOARD_REAL_ENV}=1)");
        return;
    }
    // フィクスチャを先に開く (開くのに掛かる時間を、確かめてから置くまでの間に入れない)
    let f = Fixture::open("clipboard");
    f.win.clear_events();
    let fg_before = window::foreground_hwnd();
    // 書き戻せない形式や秘密の印があれば何も置かない (読みだけ)。形式・元の文・更新の番号は 1 回開いてまとめて読む
    let marks = clipboard::history_format_ids().expect("印の形式の値");
    let exclusion = clipboard::monitor_exclusion_format_id().expect("印の形式の値");
    let (present, before, seq_before) =
        clipboard::snapshot().expect("置く前のクリップボードを読めない。何も置いていない");
    // 番号が 0 (窓口のクリップボードの権利が無い) なら、変化の確かめがすべて素通りになるので置かない
    if seq_before == 0 {
        println!("FIXTURE clipboard skipped (sequence unavailable)");
        return;
    }
    if present.contains(&exclusion) {
        println!("FIXTURE clipboard skipped (monitor-excluded content present)");
        return;
    }
    let foreign: Vec<u32> = present
        .iter()
        .copied()
        .filter(|f| !clipboard::is_text_format(*f) && !marks.contains(f))
        .collect();
    if !foreign.is_empty() {
        println!("FIXTURE clipboard skipped (non-text formats present) formats={foreign:?}");
        return;
    }
    // 確かめた後に書き換えられていたら置かない (元の文の写しが古い)。残る間 (この読み直しから実行器を通って
    // set_text が OpenClipboard するまで) に書き換えられると、その中身は失われ、書き戻すのは古い写しになる。
    // 短い間なので許容する (D-157 のステップ 5 の追記)
    if clipboard::sequence_number() != seq_before {
        println!("FIXTURE clipboard skipped (changed)");
        return;
    }
    let mut restore = RestoreClipboard {
        before,
        set_sequence: None,
    };
    let r = f.execute(r#"{"type":"clipboard","text":"ai-cu 一行目\n二行目😀"}"#);
    // 失敗 (空にした後の失敗の Emptied を含む) でも、中身が書き換わっていれば番号を記録してから止まる。
    // 番号が置く前と同じなら何も書き換わっていない (Busy で尽きたなど) ので記録しない
    let after = clipboard::sequence_number();
    if after != seq_before {
        restore.set_sequence = Some(after);
    }
    let r = r.expect("clipboard");
    assert_eq!(r.executed, 1);
    assert_eq!(r.clipboard.len(), 1, "{:?}", r.clipboard);
    let info = &r.clipboard[0];
    let expected = "ai-cu 一行目\r\n二行目😀";
    assert_eq!(info.chars, expected.chars().count(), "{info:?}");
    assert_eq!(info.lines, 2, "{info:?}");
    assert!(info.history_excluded, "{info:?}");
    let (text, formats) = clipboard::read_text_and_formats().expect("置いた後の読み");
    let text_ok = text.as_deref() == Some(expected);
    let marks_ok = formats.iter().all(|&m| m);
    // 置いた後の読みで番号が進むかは確かめていないので、置いた文と印のままと読めたら、読みの後の番号を取り直す
    // (読めた中身が違えば取り直さない。記録が古いままなら書き戻さない側に倒れる)
    if text_ok && marks_ok {
        restore.set_sequence = Some(clipboard::sequence_number());
    }
    println!(
        "FIXTURE clipboard text_ok={text_ok} formats={formats:?} chars={} lines={}",
        info.chars, info.lines
    );
    // 失敗の文に読めた文の中身は写さない (人の文が読めた場合に備える)。長さと一致したかだけを出す
    assert!(
        text_ok,
        "置いた文が違う: 読めた長さ={:?} 期待の長さ={} 一致={text_ok}",
        text.as_ref().map(|t| t.chars().count()),
        expected.chars().count()
    );
    assert!(
        marks_ok,
        "印 {:?} が付いていない: {formats:?}",
        clipboard::HISTORY_FORMATS
    );
    assert_eq!(window::foreground_hwnd(), fg_before, "前面は変わらない");
    assert!(
        f.win.events().is_empty(),
        "入力は送らない: {:?}",
        f.win.events()
    );
}

/// 前面の見張り (D-166) を `opts` で立て、フィクスチャを前面にして、その窓の initial でない件が 2 秒以内に入るか
/// を見る。`FIXTURE foreground_watch <label> …` の行を出し、止めた後の状態が `Failed` であることも確かめる。
/// 入力は `activate` が前面にできなかったときのフィクスチャ内のクリックだけ
fn assert_foreground_watch_sees_fixture(label: &str, name: &'static str, opts: WatchOptions) {
    dpi::ensure_per_monitor_v2().expect("Per-Monitor V2 を宣言できない");
    let log = Arc::new(ForegroundLog::new());
    let watch = foreground_hook::spawn_with(Arc::clone(&log), opts).expect("見張りを立てられない");
    let first = log.snapshot();
    assert_eq!(first.state, WatchState::Running, "Ok の時点で Running");
    assert!(
        first.entries.first().is_some_and(|e| e.initial),
        "Ok の時点で initial の件がある: {:?}",
        first.entries
    );
    let f = Fixture::open(name);
    let hwnd = f.win.hwnd();
    // 前面化 (activate) にかかった時間と、その後に記録へ入るまでの時間を分けて数える。
    // 2 秒の期限は activate が返ってから数え、ループの後にもう一度見直す
    // (activate が遅いだけの回を「記録が入らない」と取り違えない)
    let activate_start = Instant::now();
    f.activate();
    let activate_ms = activate_start.elapsed().as_millis();
    let seen = |s: &ai_cu::foreground_log::Snapshot| {
        s.entries
            .iter()
            .any(|e| !e.initial && e.window.as_ref().is_some_and(|w| w.hwnd == hwnd))
    };
    let start = Instant::now();
    let mut fixture_seen_ms = None;
    while start.elapsed() < Duration::from_secs(2) {
        if seen(&log.snapshot()) {
            fixture_seen_ms = Some(start.elapsed().as_millis());
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let snap = log.snapshot();
    if fixture_seen_ms.is_none() && seen(&snap) {
        fixture_seen_ms = Some(start.elapsed().as_millis());
    }
    let stopped = watch.stop();
    let after = log.state();
    println!(
        "FIXTURE foreground_watch {label} state={:?} entries={} activate_ms={activate_ms} fixture_seen_ms={fixture_seen_ms:?} stopped={stopped} after={after:?}",
        snap.state,
        snap.entries.len()
    );
    assert!(
        fixture_seen_ms.is_some(),
        "2 秒以内にフィクスチャの件が入らない: {:?}",
        snap.entries
    );
    assert_eq!(snap.state, WatchState::Running);
    assert!(stopped, "stop が見張りを止めて join できない");
    assert!(
        matches!(after, WatchState::Failed(_)),
        "止めた後は Failed: {after:?}"
    );
}

/// フックだけ (タイマーなし) で、フィクスチャの前面化が記録に入る (D-166)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_foreground_watch_hook_records_fixture_activation() {
    assert_foreground_watch_sees_fixture(
        "hook",
        "fg-watch-hook",
        WatchOptions {
            hook: true,
            poll: None,
        },
    );
}

/// タイマーだけ (フックなし) でも、読み直しでフィクスチャの前面化が記録に入る (D-166。前面が無くなる移りの補い)
#[test]
#[ignore = "実機のフィクスチャ限定。cargo test -- --ignored --test-threads=1"]
fn fixture_real_foreground_watch_poll_records_without_hook() {
    assert_foreground_watch_sees_fixture(
        "poll",
        "fg-watch-poll",
        WatchOptions {
            hook: false,
            poll: Some(Duration::from_millis(500)),
        },
    );
}
