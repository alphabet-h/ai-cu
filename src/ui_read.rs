//! 名指しの窓を探して、要素 (UI Automation) を読む本体 (D-254)。
//!
//! 道具の `find` / `tree` / `text` (src/cli.rs) から出したもの。窓の探し方、薄い結果の読み直し、`note` の頭の文を、
//! 操作列の `find` (実行器) と共有するために置く。待ち方だけは呼び手が渡す。

use crate::device::{BackendError, Desktop, TopWindow};
use crate::elements::{ElementQuery, Elements, find_note_head, should_reread};
use crate::error::{AppError, ErrorKind};
use crate::policy::Policy;
use crate::run::{backend_error, check_ui_window};
use crate::script::WindowTarget;

/// 要素を読む対象のウィンドウを探す (D-054)。ウィンドウは `shot --window` と同じく、名前だけの判定
/// (`check_named_process`) の後に、`windows` に出る窓 (`named_target_admitted`。hwnd の指定があればそれに合う窓。
/// D-180) だけから探す (許可の外と起動した側の窓は無いものとして 12。D-139)。`self_hwnd` は TUI の端末 (D-045) で、
/// 実行器だけが渡し、これも無いものとして扱う。撮影の許可は見ない (呼び手が先に確かめる)
pub(crate) fn resolve_ui_window(
    policy: &Policy,
    desktop: &dyn Desktop,
    target: &WindowTarget,
    host_pids: &[u32],
    self_hwnd: Option<usize>,
) -> Result<TopWindow, AppError> {
    // 対象の表示は撮影と同じ組み立て (hwnd の指定があれば添える。D-180)
    let shown = crate::run::capture_target_shown(target);
    // 名前だけの判定は窓の有無に依らないので、探す前に掛ける (許可の外の名前は窓が無くても 4。D-139)
    crate::run::check_named_process(policy, &target.process)?;
    let w = desktop
        .find_window(
            &target.process,
            target.title.as_deref(),
            &|w| crate::run::named_target_admitted(policy, w, host_pids, self_hwnd, target.hwnd),
            false,
        )
        .map_err(backend_error)?
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::WindowNotFound,
                format!(
                    "対象のウィンドウが見つからない ({shown})。{}",
                    crate::run::NAMED_WINDOW_SCOPE_NOTE
                ),
            )
        })?;
    if w.minimized {
        return Err(AppError::new(
            ErrorKind::WindowNotFound,
            format!(
                "対象のウィンドウは最小化されている ({shown})。読み取りは復元しない (restore で戻せる)"
            ),
        ));
    }
    // 起動した側 (D-055) と設定の判定は、wait_for と同じ関数 (D-068)。述語を通った窓には当たらない守りの重ね (D-139)
    check_ui_window(policy, &w, host_pids, self_hwnd, &shown)?;
    Ok(w)
}

/// 読みを 1 回行い、薄い結果 (`thin`) なら `pause` で間を置いて同じ読みを 1 回だけやり直す
/// (1 回目が `REREAD_MAX_FIRST_MS` 以上かかったときは読み直さない。判定は `elements::should_reread`)。
/// 戻り値は (1 回目の種類, 返す読み, 読み直したか)。起動・入力・前面化の直後の一時的な欠けを吸収する (D-185、D-228)。
/// 2 回目の失敗はそのまま返す (窓が消えたのに 1 回目の成功を返さない)。`pause` は読み直すときだけ呼び、間の長さは
/// `elements::REREAD_PAUSE_MS`。`Err` なら読み直さずにそのまま返す (停止を見ながら待つ呼び手のため。D-254)
pub(crate) fn read_with_reread<T, Y: Copy>(
    read: impl Fn() -> Result<T, BackendError>,
    kind: impl Fn(&T) -> Y,
    thin: impl Fn(Y) -> bool,
    pause: impl FnOnce() -> Result<(), AppError>,
) -> Result<(Y, T, bool), AppError> {
    reread_once(|| read().map_err(backend_error), kind, thin, pause)
}

/// `read_with_reread` の本体。読みの失敗を `AppError` に直すのは呼び手 (失敗したときに窓を探し直す読みを渡せるように。D-255)
fn reread_once<T, Y: Copy>(
    read: impl Fn() -> Result<T, AppError>,
    kind: impl Fn(&T) -> Y,
    thin: impl Fn(Y) -> bool,
    pause: impl FnOnce() -> Result<(), AppError>,
) -> Result<(Y, T, bool), AppError> {
    let started = std::time::Instant::now();
    let found = read()?;
    let first_read_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let first = kind(&found);
    if !should_reread(thin(first), first_read_ms) {
        return Ok((first, found, false));
    }
    pause()?;
    let second = read()?;
    Ok((first, second, true))
}

/// 窓 `hwnd` の要素を 1 回読む。読みが失敗したら `window_gone` で窓を探し直し、真なら None (読む直前に閉じられた競合)、
/// 偽なら元の失敗 (多くは 8) を返す。窓が無いことを失敗にしたい呼び手は、`window_gone` からその失敗を返す
/// (`wait_for` は無いと数え、scroll の `until` は 12。D-068、D-255)
pub(crate) fn read_elements_or_gone(
    desktop: &dyn Desktop,
    hwnd: usize,
    query: &ElementQuery,
    window_gone: impl FnOnce() -> Result<bool, AppError>,
) -> Result<Option<Elements>, AppError> {
    match desktop.ui_elements(hwnd, query) {
        Ok(f) => Ok(Some(f)),
        Err(_) if window_gone()? => Ok(None),
        Err(e) => Err(backend_error(e)),
    }
}

/// `read_find` の結果
#[derive(Debug)]
pub(crate) struct FindRead {
    pub found: Elements,
    /// `note` の頭に置く文 (`elements::find_note_head`)。言うことが無ければ空
    pub head: String,
}

/// 窓 `hwnd` の要素を `query` で探す (D-054、D-089)。
/// 結果が空か、画面外で矩形の無い要素だけなら (focused の問い合わせを除き)、`read_with_reread` で 1 回だけ読み直し、
/// 2 回目の結果を返す。読み直したか、何が取れたかを `head` で伝える (種類の判定は `Elements::find_yield` と
/// `FindYield::needs_hint`、文は `elements::find_note_head`。D-183、D-185、D-228)。focused の問い合わせは空でも読み直さず、
/// 対象の窓が前面なら、アプリがフォーカスの場所を出していない場合があることを `head` で伝える (D-253)
pub(crate) fn read_find(
    desktop: &dyn Desktop,
    hwnd: usize,
    query: &ElementQuery,
    pause: impl FnOnce() -> Result<(), AppError>,
) -> Result<FindRead, AppError> {
    let read = || desktop.ui_elements(hwnd, query).map_err(backend_error);
    read_find_by(desktop, hwnd, query, read, pause)
}

/// `read_find` の、1 回の読み `read` を呼び手が渡す形 (scroll の `until` は、読みの失敗のときだけ窓を探し直す。間を待つ
/// `pause` の失敗はそのまま返る。D-255)
pub(crate) fn read_find_by(
    desktop: &dyn Desktop,
    hwnd: usize,
    query: &ElementQuery,
    read: impl Fn() -> Result<Elements, AppError>,
    pause: impl FnOnce() -> Result<(), AppError>,
) -> Result<FindRead, AppError> {
    let (first, found, reread) = reread_once(
        read,
        Elements::find_yield,
        |y| y.needs_hint(query.focused),
        pause,
    )?;
    let reread = reread.then(|| found.find_yield());
    // 前面を読むのは focused の空だけで、読めなければ前面でないとみなす (文は助言なので、失敗にしない。D-253)
    let in_front = first.focus_unseen(query.focused)
        && matches!(desktop.foreground_window(), Ok(Some(f)) if f.hwnd == hwnd);
    let head = find_note_head(first, reread, query.focused, in_front);
    Ok(FindRead { found, head })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Layer};
    use crate::elements::{FIND_FOCUS_UNSEEN_NOTE, UiElement};
    use crate::geometry::Rect;
    use crate::testing::{MockDesktop, World};

    const HWND: usize = 0x20;

    fn policy() -> Policy {
        let cfg = Config::parse("version = 1\n[general]\ncapture_enabled = true\n").unwrap();
        Policy::new(vec![Layer::from_config(&cfg, "t").unwrap()])
    }

    fn target() -> WindowTarget {
        WindowTarget {
            process: "notepad.exe".into(),
            title: None,
            hwnd: None,
        }
    }

    /// メモ帳の窓 `HWND` が前面にある World。要素は無い
    fn world() -> World {
        let mut info = crate::testing::window("notepad.exe", "Notepad");
        info.hwnd = HWND;
        let mut w = World::new();
        w.foreground = Some(info.clone());
        w.top = vec![TopWindow {
            info,
            rect: Some(Rect::new(100, 50, 640, 480)),
            minimized: false,
        }];
        w
    }

    fn button() -> UiElement {
        UiElement {
            name: "保存".into(),
            control_type: "button".into(),
            automation_id: String::new(),
            class: String::new(),
            rect: Some(Rect::new(110, 60, 40, 20)),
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

    fn query(focused: bool) -> ElementQuery {
        ElementQuery {
            limit: 50,
            focused,
            ..Default::default()
        }
    }

    /// TUI の端末 (`self_hwnd`) の窓は無いものとして 12。渡さなければ見つかる (D-254)
    #[test]
    fn resolve_ui_window_skips_self_window() {
        let desktop = MockDesktop(world().shared());
        let resolve = |self_hwnd| resolve_ui_window(&policy(), &desktop, &target(), &[], self_hwnd);
        assert_eq!(resolve(None).unwrap().info.hwnd, HWND);
        assert_eq!(resolve(Some(HWND + 1)).unwrap().info.hwnd, HWND);
        let e = resolve(Some(HWND)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::WindowNotFound);
        assert_eq!(e.kind.exit_code(), 12);
    }

    /// 読み直しの間の失敗 (停止) はそのまま返し、要素は読み直さない (D-254)
    #[test]
    fn read_find_returns_pause_error() {
        let world = world().shared();
        // 読み直せば取れる形にしておく (誤りを捨てると成功になる)
        world.borrow_mut().elements_seq = vec![(1, vec![(HWND, button())])];
        let desktop = MockDesktop(world.clone());
        let e = read_find(&desktop, HWND, &query(false), || {
            Err(AppError::new(ErrorKind::Stopped, "止めた"))
        })
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Stopped);
        assert_eq!(e.message, "止めた");
        assert_eq!(world.borrow().ui_element_calls, 1);
    }

    /// 1 回目で取れたときと focused の空では、間を置かず読み直さない (D-185、D-253)
    #[test]
    fn read_find_does_not_pause_when_found_or_focused() {
        let world = world().shared();
        world.borrow_mut().elements = vec![(HWND, button())];
        let desktop = MockDesktop(world.clone());
        let pause = || -> Result<(), AppError> { panic!("間を置いた") };
        let r = read_find(&desktop, HWND, &query(false), pause).unwrap();
        assert_eq!((r.found.elements.len(), r.head.as_str()), (1, ""));
        assert_eq!(world.borrow().ui_element_calls, 1);
        let r = read_find(&desktop, HWND, &query(true), pause).unwrap();
        assert_eq!(r.found.elements.len(), 0);
        assert_eq!(r.head, FIND_FOCUS_UNSEEN_NOTE);
        assert_eq!(world.borrow().ui_element_calls, 2);
    }
}
