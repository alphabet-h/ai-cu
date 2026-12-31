//! 操作を、装置へ送るバッチと待ちの列に展開する (純関数)。ドライランの出力と、実行器の両方がこれを使う。

use serde::Serialize;

use crate::device::InputEvent;
use crate::elements::REREAD_PAUSE_MS;
use crate::geometry::{Point, Rect};
use crate::keys::KeyCombo;
use crate::script::{
    Action, Button, ClickModifier, ElementFilter, FLASH_INTERVAL_DEFAULT_MS, FindFilter,
    ResizeArea, Settle, WindowTarget,
};

const VK_RETURN: u16 = 0x0D;
const VK_TAB: u16 = 0x09;
pub const WHEEL_DELTA: i32 = 120;
const DRAG_SETTLE_MS: u64 = 50;
/// キーの組み合わせの後の落ち着き待ち。直後の文字入力の先頭が落ちるのを避ける (D-040)
pub const KEY_SETTLE_MS: u64 = 50;
/// クリックの直後にキーと文字が続くときの落ち着き待ち。クリックで移ったフォーカスを、アプリが次の描画で
/// 入力欄に反映するより先に最初の文字が届くと落ちる (gpui など。D-059)
pub const CLICK_SETTLE_MS: u64 = 200;
/// `focus` で `SetForegroundWindow` の後、前面になるのを待つ上限 (D-050)。時間の予算にも数える
pub const FOCUS_SETTLE_MS: u64 = 500;
/// `scroll` のノッチとノッチの間の待ち (D-063)。本物のホイールに合わせて 1 ノッチずつ送る
pub const SCROLL_NOTCH_INTERVAL_MS: u64 = 20;
/// `close` で `WM_CLOSE` を置いた後、ウィンドウが消えるのを待つ上限 (D-062)。消えた後にプロセスが終わるのを待つ分も
/// この中に収める (D-249)。時間の予算にも数える。`end_session` で「終わらない」を伝えた後に、それでも終わらないかを
/// 見る長さにも使う (D-252。こちらは `timeout_ms` の内)
pub const CLOSE_SETTLE_MS: u64 = 1000;
/// 同じ実行で自分の入力を送った後の `close` が、`WM_CLOSE` を置く前に、送り終えた時刻から空ける間 (D-174)。
/// 置いたメッセージは入力より先に取り出される (GetMessage の順) ので、配られていない打鍵を追い越さないように。
/// 時間の予算にも数える。`end_session` と `background_click` も送る前に同じ間を空ける (D-252、D-260)
pub const CLOSE_AFTER_OWN_INPUT_MS: u64 = 200;
/// `end_session` の `timeout_ms` が過ぎた後、裏のスレッドが時間切れの答えを書き終えるのを待つ余裕 (D-252)。
/// これを過ぎたら締めて返る。時間の予算にも数える
pub const END_SESSION_GRACE_MS: u64 = 200;
/// `resize` で大きさの要求を置いた後、狙いの大きさに届くのを読み直して待つ上限 (D-150)。時間の予算にも数える
pub const RESIZE_SETTLE_MS: u64 = 1000;
/// `minimize` (と `restore`) で表示の状態の要求を置いた後、目的の状態に届くのを読み直して待つ上限 (D-182)。
/// 前面だった窓の `minimize` では、届いた後に前面が移った先を読む待ちも合わせてこの上限まで (D-230)。時間の予算にも数える
pub const SHOW_SETTLE_MS: u64 = 1000;
/// `clipboard` で他のアプリが開いているとき、開き直す上限 (D-157)。間隔は実行器の `STOP_POLL_MS`。時間の予算にも数える
pub const CLIPBOARD_OPEN_MS: u64 = 1000;
/// `wait_for` が条件を確かめる間隔 (D-068)。UIA の FindAll は重いので 50 ms では回さない。
/// 最初の判定は待たずに行い、間の待ちは 50 ms ごとに停止要因と期限を見る
pub const WAIT_FOR_POLL_MS: u64 = 250;
/// 画面の待ち (`wait_stable` / `wait_change`、D-081) が撮る間隔。撮影と縮小は UIA の FindAll より軽いので、
/// 300 ms の静けさを 3〜4 回の比較で確かめられる間隔にする。最初の撮影は待たずに行う
pub const WAIT_SCREEN_POLL_MS: u64 = 100;
/// 操作列の撮影 (`Executor::grab`) で対象のウィンドウが隠れて見えたとき、解き直して待つ上限 (D-082)。focus の直後の
/// 描画の過渡と、閉じかけの窓に次の窓が重なる間を覆う。時間の予算には数えない。
/// 操作列の focus の直後のマウスの束のガード (点の下に前の前面の窓が残る間) も、同じ上限で解き直す (D-175)
pub const OCCLUDED_GRACE_MS: u64 = 500;

/// `scroll` の `until` (D-255) で、ノッチの後に要素を読み直す間隔。待ちが最長でも `SCROLL_SETTLE_MAX_MS` で終わるので、
/// `WAIT_FOR_POLL_MS` より短くする
pub const SCROLL_LOOK_POLL_MS: u64 = 50;
/// `until` で、ノッチの後に要素の矩形が動かないまま、「動かなかった」とするまでの長さ (D-255)
pub const SCROLL_MOVE_WAIT_MS: u64 = 500;
/// `until` で、動き続ける矩形が落ち着くのを待つ上限 (ノッチの後の見るの始めから。D-255)
pub const SCROLL_SETTLE_MAX_MS: u64 = 1000;
/// `until` で、合う要素の矩形がどの読みにも無いとき、次のノッチへ進むまでの長さ (D-255)。動いたかが分からないので、
/// 長く待っても得るものが無い
pub const SCROLL_UNSEEN_WAIT_MS: u64 = 150;
/// `until` で、続けてこの数のノッチで要素が動かなければ止める (D-255)
pub const SCROLL_STILL_NOTCHES: u32 = 3;

/// 画面の待ちが満たす条件 (D-081)。`Stable` は直前のフレームとの差が閾値以下の比較が `stable_ms` 続くこと、
/// `Change` は待ち始めのフレーム (基準) との差が閾値を超えること
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Until {
    Stable { stable_ms: u64 },
    Change,
}

/// バッチの入力が届く先。ガードはこれを見て、座標の下か前面のウィンドウを確かめる (D-033)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// マウス。各点の下のウィンドウに届く。空なら現在のカーソル位置
    Mouse { points: Vec<Point> },
    /// キーボード。前面のウィンドウに届く
    Keyboard,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    /// 1 回の SendInput で送るイベント列
    Batch {
        target: Target,
        events: Vec<InputEvent>,
    },
    Sleep {
        ms: u64,
    },
    /// `window` があれば撮る直前にその矩形を解く (D-053)。どちらも None なら仮想デスクトップ全体
    Capture {
        rect: Option<Rect>,
        #[serde(skip_serializing_if = "Option::is_none")]
        window: Option<WindowTarget>,
        scale: f64,
        /// 長辺の上限 (D-072)。実際の縮尺は矩形を解いた後に `image::effective_scale` で決める
        #[serde(skip_serializing_if = "Option::is_none")]
        max_edge: Option<u32>,
        path: String,
        /// 撮る前に画面が落ち着くのを待つ (D-081)。落ち着いたときか時間切れのときの最後のフレームを保存する
        #[serde(skip_serializing_if = "Option::is_none")]
        settle: Option<Settle>,
    },
    /// 許可されたアプリのウィンドウを前面にする (D-050)。入力は送らない
    Focus {
        process: String,
        title: Option<String>,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 許可されたアプリのウィンドウに `WM_CLOSE` を置く (D-062)。入力は送らず、前面も変えない
    Close {
        process: String,
        title: String,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 対象のウィンドウ、要素、文字列が出る (`absent` なら消える) まで待つ (D-068)。読むだけで何も送らない
    WaitFor {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        element: Option<ElementFilter>,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        absent: bool,
        /// 対象の窓が前面になるまで (absent なら前面でなくなるまで) 待つ (D-167)。false は出力に出さない
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        foreground: bool,
        /// 起動した側の端末が前面でも満たす (D-199)。false は出力に出さない
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        or_host: bool,
        /// 待つ間に名前の移り変わりを記録する語 (D-169)。無ければ出力に出さない
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<Vec<String>>,
        /// 終わりの条件なしで `timeout_ms` まで記録する (D-211)。false は出力に出さない
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        observe: bool,
        timeout_ms: u64,
    },
    /// 対象のウィンドウの要素を探して一覧を返す (D-254)。読むだけで何も送らない。無い欄は出力に出さない
    Find {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        element: Option<FindFilter>,
        limit: u32,
    },
    /// 画面が落ち着く / 変わるまで待つ (D-081)。撮る対象は `Capture` と同じ (`window` は撮るたびに矩形を解く)。
    /// 撮るだけで何も送らない
    WaitScreen {
        rect: Option<Rect>,
        #[serde(skip_serializing_if = "Option::is_none")]
        window: Option<WindowTarget>,
        until: Until,
        threshold: f64,
        timeout_ms: u64,
    },
    /// 許可されたアプリのウィンドウの大きさを変える (D-150)。入力は送らず、前面も Z 順も変えない。
    /// `logical` の換算は窓を見つけてから (画面の DPI が要る)
    Resize {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        width: u32,
        height: u32,
        logical: bool,
        area: ResizeArea,
    },
    /// クリップボードに文字を置く (D-157)。入力は送らず、前面も Z 順も変えない。`text` は CRLF にそろえた後の文で、
    /// 計画の出力 (`--dry-run`、validate、MCP の dry_run) には出さない (秘密や長い文を写さない)。`chars` は
    /// そろえた後の `char` の数、`lines` は `"\r\n"` の数 + 1
    Clipboard {
        #[serde(skip_serializing)]
        text: String,
        chars: usize,
        lines: usize,
    },
    /// 許可されたアプリのウィンドウを最小化する (D-182)。入力は送らない。対象 (か対象が開いたダイアログ) が前面の
    /// ときだけ前面が次の窓に移る
    Minimize {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 最小化された許可のアプリのウィンドウを、前面を変えずに戻す (D-182)。入力は送らない。前面が起動した側か
    /// 対象と同じプロセスのときと、自分の `minimize` で前面が移っただけのとき (D-230) だけ
    Restore {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 名指しの窓を持つプロセスの最上位の窓すべてに、サインアウトの知らせを送る (D-252)。入力は送らず、前面も
    /// 変えない。`cancel` なら、問い合わせの後に「終わらない」を伝える
    EndSession {
        process: String,
        hwnd: u64,
        cancel: bool,
        timeout_ms: u64,
    },
    /// 名指しの窓の中の点へ、左の押下と離しのメッセージを 1 組だけ置く (D-260)。入力は送らず、前面も変えない
    BackgroundClick {
        process: String,
        hwnd: u64,
        x: i32,
        y: i32,
    },
    /// 許可されたアプリの窓を、決めた回数だけ点滅させる (D-264)。入力は送らず、前面も変えない。終わりを待たないので、
    /// 時間の予算には数えない
    Flash {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// 名指しの hwnd (D-180)。指定したときだけ出力に出す
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        count: u32,
        /// 省略を解いた後の値
        interval_ms: u32,
    },
    /// `until` つきの scroll の最初の見る (D-255)。要素がもう見えていれば、後ろの束を送らずに操作を終える。読むだけで
    /// 何も送らない。後ろに、1 ノッチの束と `ScrollLook` が上限のノッチ数だけ続く
    ScrollUntil {
        process: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        element: ElementFilter,
        timeout_ms: u64,
    },
    /// 1 ノッチの後の見る (D-255)。動きが落ち着くのを待って読み直し、見えたら残りの束を送らずに操作を終える。条件は
    /// 同じ操作の `ScrollUntil` のもの
    ScrollLook,
}

/// 単独の LF と単独の CR を CRLF にそろえる (既にある CRLF はそのまま。D-157)
pub fn normalize_newlines_crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            _ => out.push(c),
        }
    }
    out
}

fn button(b: Button, down: bool) -> InputEvent {
    InputEvent::Button { button: b, down }
}

fn mouse(points: Vec<Point>, events: Vec<InputEvent>) -> Step {
    Step::Batch {
        target: Target::Mouse { points },
        events,
    }
}

/// 始点と終点の間を `steps` 回で補間した点 (終点を含み、始点は含まない)。
pub fn interpolate(from: Point, to: Point, steps: u32) -> Vec<Point> {
    let steps = steps.max(1);
    (1..=steps)
        .map(|i| {
            let t = f64::from(i) / f64::from(steps);
            let x = f64::from(from.x) + (f64::from(to.x) - f64::from(from.x)) * t;
            let y = f64::from(from.y) + (f64::from(to.y) - f64::from(from.y)) * t;
            Point::new(x.round() as i32, y.round() as i32)
        })
        .collect()
}

/// 修飾キーを離し始める前に押して離す、未割り当ての仮想キー (D-137)。修飾キーだけの押して離しにならないように
/// して、前面の窓のメニュー (Alt の SC_KEYMENU) や入力言語の切り替えに入るのを抑える
pub const MENU_MASK_VK: u16 = 0xE8;

/// 修飾キー (`mod_vks` の順) を押し、`inner` を挟んで、逆順に離す列。`key_events` と修飾つきのクリック (D-137)
/// が共有する
fn hold_modifiers(mod_vks: &[u16], inner: impl IntoIterator<Item = InputEvent>) -> Vec<InputEvent> {
    let mut ev = modifiers_down(mod_vks);
    ev.extend(inner);
    ev.extend(modifiers_up(mod_vks));
    ev
}

fn modifier_key(vk: u16, down: bool) -> InputEvent {
    InputEvent::Key {
        vk,
        down,
        extended: false,
    }
}

/// 修飾キーを `mod_vks` の順に押す列 (`hold_modifiers` の前半。押して保つクリックの押下の束も使う。D-181)
fn modifiers_down(mod_vks: &[u16]) -> Vec<InputEvent> {
    mod_vks.iter().map(|vk| modifier_key(*vk, true)).collect()
}

/// 修飾キーを `mod_vks` の逆順に離す列 (`hold_modifiers` の後半。押して保つクリックの離しの束も使う。D-181)
fn modifiers_up(mod_vks: &[u16]) -> Vec<InputEvent> {
    mod_vks
        .iter()
        .rev()
        .map(|vk| modifier_key(*vk, false))
        .collect()
}

/// キーの組み合わせを、押す・離すの列にする。修飾キーは先に押して後で逆順に離す。1 回で送る (D-019)。
pub fn key_events(combo: &KeyCombo) -> Vec<InputEvent> {
    let mod_vks: Vec<u16> = combo.modifiers.iter().map(|m| m.vk()).collect();
    let extended = combo.key.is_extended();
    hold_modifiers(
        &mod_vks,
        [
            InputEvent::Key {
                vk: combo.key.vk,
                down: true,
                extended,
            },
            InputEvent::Key {
                vk: combo.key.vk,
                down: false,
                extended,
            },
        ],
    )
}

/// 抑えのキー (`MENU_MASK_VK`) の押下と離し (D-137)。抑えの列を作るのはこの関数だけ
pub fn menu_mask_events() -> [InputEvent; 2] {
    let mut ev = Vec::with_capacity(2);
    tap_vk(MENU_MASK_VK, &mut ev);
    [ev[0], ev[1]]
}

/// イベント列にキーボードのイベントがあるか (修飾つきのクリックの束は、マウスの束でも前面の窓にキーが届く。D-137)
pub fn has_key_events(events: &[InputEvent]) -> bool {
    events.iter().any(InputEvent::is_keyboard)
}

/// クリック (`clicks` 回) の束のイベント列。修飾キーがあれば、正規の順に押してからクリックし、抑えのキーを
/// 押して離してから逆順に離す (D-137)。修飾が無ければ移動とボタンだけ
fn click_events(
    p: Point,
    b: Button,
    clicks: usize,
    modifiers: &[ClickModifier],
) -> Vec<InputEvent> {
    let mod_vks = click_modifier_vks(modifiers);
    let mut inner = Vec::with_capacity(clicks * 2 + 2);
    for _ in 0..clicks {
        inner.push(button(b, true));
        inner.push(button(b, false));
    }
    if !mod_vks.is_empty() {
        inner.extend(menu_mask_events());
    }
    let mut ev = vec![InputEvent::move_to(p)];
    ev.extend(hold_modifiers(&mod_vks, inner));
    ev
}

/// クリックの修飾キーの仮想キーを正規の順 (ctrl、alt、shift) で (D-137)
fn click_modifier_vks(modifiers: &[ClickModifier]) -> Vec<u16> {
    ClickModifier::canonical(modifiers)
        .iter()
        .map(|m| m.modifier().vk())
        .collect()
}

/// 押して保つクリック (D-181) の押下の束のイベント列: 移動、修飾キーの押下 (正規の順)、ボタンの押下。
/// `click_hold_release_events` と連結すると、同じ修飾の 1 回の `click_events` と同じ列になる
fn click_hold_press_events(p: Point, b: Button, modifiers: &[ClickModifier]) -> Vec<InputEvent> {
    let mut ev = vec![InputEvent::move_to(p)];
    ev.extend(modifiers_down(&click_modifier_vks(modifiers)));
    ev.push(button(b, true));
    ev
}

/// 押して保つクリック (D-181) の離しの束のイベント列: ボタンの離し、(修飾があれば) 抑えのキーの押して離し、
/// 修飾キーの逆順の離し。修飾キーは保つ間も押したまま (D-137 の順を束をまたいで保つ)
fn click_hold_release_events(b: Button, modifiers: &[ClickModifier]) -> Vec<InputEvent> {
    let mod_vks = click_modifier_vks(modifiers);
    let mut ev = vec![button(b, false)];
    if !mod_vks.is_empty() {
        ev.extend(menu_mask_events());
    }
    ev.extend(modifiers_up(&mod_vks));
    ev
}

fn tap_vk(vk: u16, out: &mut Vec<InputEvent>) {
    out.push(InputEvent::Key {
        vk,
        down: true,
        extended: false,
    });
    out.push(InputEvent::Key {
        vk,
        down: false,
        extended: false,
    });
}

/// 文字列を、1 文字ずつの入力イベントのバッチにする。改行は Enter、タブは Tab、その他は UTF-16 の単位ごとに
/// `KEYEVENTF_UNICODE` (サロゲートペアは 2 単位を同じバッチで順に)。`\r\n` は 1 回の Enter。
/// 受け手 (新しいメモ帳など) は入力を非同期に処理し、まとめて速く送ると文字を落としたり順序を入れ替えたり
/// するので、1 文字ずつ送って間を空ける (D-040)。
pub fn text_events(text: &str) -> Vec<Vec<InputEvent>> {
    let mut chunks = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let mut cur = Vec::new();
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                tap_vk(VK_RETURN, &mut cur);
            }
            '\n' => tap_vk(VK_RETURN, &mut cur),
            '\t' => tap_vk(VK_TAB, &mut cur),
            _ => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf).iter() {
                    cur.push(InputEvent::Unicode {
                        unit: *unit,
                        down: true,
                    });
                    cur.push(InputEvent::Unicode {
                        unit: *unit,
                        down: false,
                    });
                }
            }
        }
        chunks.push(cur);
    }
    chunks
}

/// 1 キーの押下か離しだけの束 (`key_down`、`key_repeat`、`key_up`。D-189、D-256)
fn single_key_batch(keys: &str, down: bool) -> Result<Step, String> {
    let key = keys.parse::<KeyCombo>()?.key;
    Ok(Step::Batch {
        target: Target::Keyboard,
        events: vec![InputEvent::Key {
            vk: key.vk,
            down,
            extended: key.is_extended(),
        }],
    })
}

/// 操作を手順に展開する。形の検査 (`script::shape_issue`) を通った操作を前提にする。
pub fn plan(action: &Action) -> Result<Vec<Step>, String> {
    Ok(match action {
        Action::Click {
            x,
            y,
            button: b,
            modifiers,
            hold_ms,
        } => {
            let p = Point::new(*x, *y);
            if *hold_ms == 0 {
                vec![mouse(vec![p], click_events(p, *b, 1, modifiers))]
            } else {
                // 押下の束 → 待ち → 離しの束 (D-181)。束の間は drag と同じく停止を見て、止まれば後始末で離す
                vec![
                    mouse(vec![p], click_hold_press_events(p, *b, modifiers)),
                    Step::Sleep { ms: *hold_ms },
                    mouse(vec![p], click_hold_release_events(*b, modifiers)),
                ]
            }
        }
        Action::DoubleClick {
            x,
            y,
            button: b,
            modifiers,
        } => {
            let p = Point::new(*x, *y);
            vec![mouse(vec![p], click_events(p, *b, 2, modifiers))]
        }
        Action::Drag {
            from,
            to,
            button: b,
            steps,
            duration_ms,
            keys_before_release,
        } => {
            let (from, to): (Point, Point) = ((*from).into(), (*to).into());
            let mut out = vec![
                mouse(vec![from], vec![InputEvent::move_to(from)]),
                Step::Sleep { ms: DRAG_SETTLE_MS },
                mouse(vec![from], vec![button(*b, true)]),
            ];
            let per_step = duration_ms / u64::from((*steps).max(1));
            for p in interpolate(from, to, *steps) {
                if per_step > 0 {
                    out.push(Step::Sleep { ms: per_step });
                }
                out.push(mouse(vec![p], vec![InputEvent::move_to(p)]));
            }
            out.push(Step::Sleep { ms: DRAG_SETTLE_MS });
            // 離す直前のキー (引きの取り消しの Esc など。D-239)。前面の窓に届くので、キーボードの束として守りに通す
            if let Some(keys) = keys_before_release {
                let combo: KeyCombo = keys.parse()?;
                out.push(Step::Batch {
                    target: Target::Keyboard,
                    events: key_events(&combo),
                });
                out.push(Step::Sleep { ms: KEY_SETTLE_MS });
            }
            out.push(mouse(vec![to], vec![button(*b, false)]));
            out
        }
        Action::Move { x, y } => {
            let p = Point::new(*x, *y);
            vec![mouse(vec![p], vec![InputEvent::move_to(p)])]
        }
        Action::Scroll {
            x,
            y,
            clicks,
            horizontal,
            until,
        } => {
            // 本物のホイールと同じく 1 ノッチ (WHEEL_DELTA) ずつ、間を空けて送る。大きな delta を 1 つに載せると、
            // 丸めて少ししか動かないアプリがある (gpui。D-063)
            let wheel = InputEvent::Wheel {
                delta: WHEEL_DELTA * clicks.signum(),
                horizontal: *horizontal,
            };
            let at = match (x, y) {
                (Some(x), Some(y)) => Some(Point::new(*x, *y)),
                _ => None,
            };
            let mut out = Vec::new();
            if let Some(u) = until {
                out.push(Step::ScrollUntil {
                    process: u.process.clone(),
                    title: u.title.clone(),
                    hwnd: u.hwnd,
                    element: u.element.clone(),
                    timeout_ms: u.timeout_ms,
                });
            }
            for i in 0..clicks.unsigned_abs() {
                // until では、間の待ちは見る側 (`ScrollLook`) が持つ (D-255)
                if i > 0 && until.is_none() {
                    out.push(Step::Sleep {
                        ms: SCROLL_NOTCH_INTERVAL_MS,
                    });
                }
                out.push(match at {
                    Some(p) if i == 0 => mouse(vec![p], vec![InputEvent::move_to(p), wheel]),
                    Some(p) => mouse(vec![p], vec![wheel]),
                    None => mouse(Vec::new(), vec![wheel]),
                });
                if until.is_some() {
                    out.push(Step::ScrollLook);
                }
            }
            out
        }
        Action::Type { text, interval_ms } => {
            let mut out = Vec::new();
            for (i, chunk) in text_events(text).into_iter().enumerate() {
                if i > 0 && *interval_ms > 0 {
                    out.push(Step::Sleep { ms: *interval_ms });
                }
                out.push(Step::Batch {
                    target: Target::Keyboard,
                    events: chunk,
                });
            }
            out
        }
        // 組み合わせの束を repeat 回、回と回の間に interval_ms (0 なら待たない。束は分けたまま) の待ち、最後に
        // KEY_SETTLE_MS (D-168)。束ごとに実行器の守り (前面、pid の固定、パスワード欄、停止) が掛かる
        Action::Key {
            keys,
            repeat,
            interval_ms,
        } => {
            let combo: KeyCombo = keys.parse()?;
            let events = key_events(&combo);
            let mut out = Vec::new();
            for i in 0..*repeat {
                if i > 0 && *interval_ms > 0 {
                    out.push(Step::Sleep { ms: *interval_ms });
                }
                out.push(Step::Batch {
                    target: Target::Keyboard,
                    events: events.clone(),
                });
            }
            out.push(Step::Sleep { ms: KEY_SETTLE_MS });
            out
        }
        // 押下 1 つの束だけ (D-189)。後の待ちは足さない (押してから次の打鍵までを短くする)
        Action::KeyDown { keys } => {
            vec![single_key_batch(keys, true)?]
        }
        // 押下 1 つの束を repeat 回 (D-256)。待ちはそれぞれの押下の前 (0 なら入れない) で、最後の後には無い: key_down の
        // 直後も、続けて書いた key_repeat の境目も同じ間隔になる。束ごとに実行器の守りが掛かる
        Action::KeyRepeat {
            keys,
            repeat,
            interval_ms,
        } => {
            let press = single_key_batch(keys, true)?;
            let mut out = Vec::new();
            for _ in 0..*repeat {
                if *interval_ms > 0 {
                    out.push(Step::Sleep { ms: *interval_ms });
                }
                out.push(press.clone());
            }
            out
        }
        // 離し 1 つの束と、key と同じ後の待ち (D-189)
        Action::KeyUp { keys } => {
            vec![
                single_key_batch(keys, false)?,
                Step::Sleep { ms: KEY_SETTLE_MS },
            ]
        }
        Action::Wait { ms } => vec![Step::Sleep { ms: *ms }],
        Action::Screenshot {
            path,
            region,
            window,
            scale,
            max_edge,
            settle,
        } => vec![Step::Capture {
            rect: region.map(Rect::from),
            window: window.clone(),
            scale: *scale,
            max_edge: *max_edge,
            path: path.clone(),
            settle: *settle,
        }],
        Action::Focus {
            process,
            title,
            hwnd,
        } => vec![Step::Focus {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
        }],
        Action::Close {
            process,
            title,
            hwnd,
        } => vec![Step::Close {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
        }],
        Action::WaitFor {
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
        } => vec![Step::WaitFor {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
            element: element.clone(),
            text: text.clone(),
            absent: *absent,
            foreground: *foreground,
            or_host: *or_host,
            trace: trace.clone(),
            observe: *observe,
            timeout_ms: *timeout_ms,
        }],
        Action::Find {
            process,
            title,
            hwnd,
            element,
            limit,
        } => vec![Step::Find {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
            element: element.clone(),
            limit: *limit,
        }],
        Action::WaitStable {
            region,
            window,
            stable_ms,
            threshold,
            timeout_ms,
        } => vec![Step::WaitScreen {
            rect: region.map(Rect::from),
            window: window.clone(),
            until: Until::Stable {
                stable_ms: *stable_ms,
            },
            threshold: *threshold,
            timeout_ms: *timeout_ms,
        }],
        Action::WaitChange {
            region,
            window,
            threshold,
            timeout_ms,
        } => vec![Step::WaitScreen {
            rect: region.map(Rect::from),
            window: window.clone(),
            until: Until::Change,
            threshold: *threshold,
            timeout_ms: *timeout_ms,
        }],
        Action::Resize {
            process,
            title,
            hwnd,
            width,
            height,
            logical,
            area,
        } => vec![Step::Resize {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
            width: *width,
            height: *height,
            logical: *logical,
            area: *area,
        }],
        Action::Clipboard { text } => {
            let text = normalize_newlines_crlf(text);
            let chars = text.chars().count();
            let lines = text.matches("\r\n").count() + 1;
            vec![Step::Clipboard { text, chars, lines }]
        }
        Action::Minimize {
            process,
            title,
            hwnd,
        } => vec![Step::Minimize {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
        }],
        Action::Restore {
            process,
            title,
            hwnd,
        } => vec![Step::Restore {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
        }],
        Action::EndSession {
            process,
            hwnd,
            cancel,
            timeout_ms,
        } => vec![Step::EndSession {
            process: process.clone(),
            hwnd: *hwnd,
            cancel: *cancel,
            timeout_ms: *timeout_ms,
        }],
        Action::BackgroundClick {
            process,
            hwnd,
            x,
            y,
        } => vec![Step::BackgroundClick {
            process: process.clone(),
            hwnd: *hwnd,
            x: *x,
            y: *y,
        }],
        Action::Flash {
            process,
            title,
            hwnd,
            count,
            interval_ms,
        } => vec![Step::Flash {
            process: process.clone(),
            title: title.clone(),
            hwnd: *hwnd,
            count: *count,
            interval_ms: interval_ms.unwrap_or(FLASH_INTERVAL_DEFAULT_MS),
        }],
    })
}

/// 操作列で `action` の次が `next` のとき、`action` の手順の後に足す待ち。クリックの直後にキーか文字が続くなら
/// `CLICK_SETTLE_MS` (D-059。キーには `key_down` と `key_up` も数える。D-189)。次が `wait` なら、書いた待ちを尊重して足さない。
/// `key_repeat` は数えない: 押したままの間のクリックは検証が断るので、クリックの直後には来ない (D-256)
pub fn settle_before_next(action: &Action, next: Option<&Action>) -> Option<Step> {
    let clicked = matches!(action, Action::Click { .. } | Action::DoubleClick { .. });
    let keys_next = matches!(
        next,
        Some(
            Action::Type { .. }
                | Action::Key { .. }
                | Action::KeyDown { .. }
                | Action::KeyUp { .. }
        )
    );
    (clicked && keys_next).then_some(Step::Sleep {
        ms: CLICK_SETTLE_MS,
    })
}

/// 手順に含まれる、マウスが触れるすべての点 (補間の点を含む)。
pub fn mouse_points(steps: &[Step]) -> Vec<Point> {
    steps
        .iter()
        .flat_map(|s| match s {
            Step::Batch {
                target: Target::Mouse { points },
                ..
            } => points.clone(),
            _ => Vec::new(),
        })
        .collect()
}

/// 手順の待ちの合計 (ミリ秒)。
pub fn total_sleep_ms(steps: &[Step]) -> u64 {
    steps
        .iter()
        .map(|s| match s {
            Step::Sleep { ms } => *ms,
            _ => 0,
        })
        .sum()
}

/// 時間の予算 (ミリ秒): 待ちの合計に、`focus` が前面になるのを待つ上限、`close` で消えるのを待つ上限と
/// 自分の入力の後に置く前の間 (`CLOSE_AFTER_OWN_INPUT_MS`。前に入力があるかによらず常に。D-174)、`resize` で狙いの大きさに届くのを待つ上限、
/// `minimize` で最小化に届くのを待つ上限 (前面が移った先を読む待ちも含む。D-230) と `restore` で戻るのを待つ上限 (D-182)、`clipboard` を開き直す上限、
/// `wait_for`、`wait_stable`、`wait_change` と screenshot の `settle` の `timeout_ms` (全額)、`end_session` の `timeout_ms` (全額) と
/// 送る前の間と締めの余裕 (`CLOSE_AFTER_OWN_INPUT_MS` と `END_SESSION_GRACE_MS`。D-252)、`background_click` の
/// 置く前の間 (`CLOSE_AFTER_OWN_INPUT_MS`。D-260)、`focused` でない `find` の読み直しの間
/// (`elements::REREAD_PAUSE_MS`。読み直すかによらず常に。要素を読む時間は `wait_for` と同じく数えない。D-254)、
/// `scroll` の `until` の `timeout_ms` (全額) と最初の読み直しの間 (D-255) を足したもの。
/// 実行時の期限の検証に使う。
pub fn time_budget_ms(steps: &[Step]) -> u64 {
    steps
        .iter()
        .map(|s| match s {
            Step::Sleep { ms } => *ms,
            Step::Focus { .. } => FOCUS_SETTLE_MS,
            Step::Close { .. } => CLOSE_SETTLE_MS + CLOSE_AFTER_OWN_INPUT_MS,
            Step::Resize { .. } => RESIZE_SETTLE_MS,
            Step::Minimize { .. } | Step::Restore { .. } => SHOW_SETTLE_MS,
            Step::Clipboard { .. } => CLIPBOARD_OPEN_MS,
            Step::WaitFor { timeout_ms, .. } | Step::WaitScreen { timeout_ms, .. } => *timeout_ms,
            // focused の問い合わせは空でも読み直さない (`ui_read::read_find`)
            Step::Find { element, .. } if element.as_ref().is_some_and(|f| f.focused) => 0,
            Step::Find { .. } => REREAD_PAUSE_MS,
            // ノッチの後の見る (`ScrollLook`) の待ちは timeout_ms の内
            Step::ScrollUntil { timeout_ms, .. } => timeout_ms + REREAD_PAUSE_MS,
            Step::EndSession { timeout_ms, .. } => {
                timeout_ms + CLOSE_AFTER_OWN_INPUT_MS + END_SESSION_GRACE_MS
            }
            Step::BackgroundClick { .. } => CLOSE_AFTER_OWN_INPUT_MS,
            Step::Capture {
                settle: Some(s), ..
            } => s.timeout_ms,
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{DEFAULT_KEY_INTERVAL_MS, Pos};

    /// 入力の操作かの判定 (`ActionKind::is_input`。target の検証が使う。D-226) が、計画に入力の束があるかと
    /// すべての種類で一致する
    #[test]
    fn action_kind_is_input_matches_planned_batches() {
        use crate::script::{ActionKind, Script};
        let s = Script::from_json(
            r#"{"version":1,"actions":[
            {"type":"click","x":1,"y":2},
            {"type":"double_click","x":1,"y":2},
            {"type":"drag","from":{"x":1,"y":2},"to":{"x":30,"y":2}},
            {"type":"move","x":1,"y":2},
            {"type":"scroll","clicks":-2},
            {"type":"scroll","clicks":-2,"until":{"process":"a","element":{"name":"x"}}},
            {"type":"type","text":"a"},
            {"type":"key","keys":"a"},
            {"type":"key_down","keys":"enter"},
            {"type":"key_repeat","keys":"enter"},
            {"type":"key_up","keys":"enter"},
            {"type":"wait","ms":1},
            {"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":2,"h":2}},
            {"type":"focus","process":"a"},
            {"type":"close","process":"a","title":"t"},
            {"type":"wait_for","process":"a"},
            {"type":"wait_stable","region":{"x":0,"y":0,"w":2,"h":2}},
            {"type":"wait_change","region":{"x":0,"y":0,"w":2,"h":2}},
            {"type":"resize","process":"a","width":800,"height":600},
            {"type":"clipboard","text":"a"},
            {"type":"minimize","process":"a"},
            {"type":"restore","process":"a"},
            {"type":"end_session","process":"a","hwnd":1},
            {"type":"background_click","process":"a","hwnd":1,"x":1,"y":2},
            {"type":"flash","process":"a","count":1}]}"#,
        )
        .unwrap();
        for a in &s.actions {
            let has_batch = plan(a)
                .unwrap()
                .iter()
                .any(|s| matches!(s, Step::Batch { .. }));
            assert_eq!(a.kind().is_input(), has_batch, "{}", a.type_name());
        }
        for k in ActionKind::ALL {
            assert!(
                s.actions.iter().any(|a| a.kind() == k),
                "例が無い: {}",
                k.name()
            );
        }
        for name in ["key_down", "key_repeat", "key_up"] {
            assert!(s.actions.iter().any(|a| a.type_name() == name), "{name}");
        }
    }

    #[test]
    fn plan_click_is_single_atomic_batch() {
        let steps = plan(&Action::Click {
            x: 5,
            y: 6,
            button: Button::Left,
            modifiers: vec![],
            hold_ms: 0,
        })
        .unwrap();
        assert_eq!(steps.len(), 1);
        match &steps[0] {
            Step::Batch { target, events } => {
                assert_eq!(
                    target,
                    &Target::Mouse {
                        points: vec![Point::new(5, 6)]
                    }
                );
                assert_eq!(events.len(), 3);
                assert_eq!(events[0], InputEvent::MoveTo { x: 5, y: 6 });
            }
            other => panic!("{other:?}"),
        }
    }

    const VK_CTRL: u16 = 0x11;
    const VK_ALT: u16 = 0x12;
    const VK_SHIFT: u16 = 0x10;

    fn k(vk: u16, down: bool) -> InputEvent {
        InputEvent::Key {
            vk,
            down,
            extended: false,
        }
    }

    fn l(down: bool) -> InputEvent {
        button(Button::Left, down)
    }

    /// 押して保つ click (D-181) を計画し、「束・待ち・束」の 3 手順であることを確かめて、押下側と離し側の
    /// イベント列を返す。どちらの束も届く先の点はクリックの点 1 つ
    fn hold_click_halves(
        modifiers: Vec<ClickModifier>,
        hold_ms: u64,
    ) -> (Vec<InputEvent>, Vec<InputEvent>) {
        let p = Point::new(7, 8);
        let steps = plan(&Action::Click {
            x: p.x,
            y: p.y,
            button: Button::Left,
            modifiers,
            hold_ms,
        })
        .unwrap();
        assert_eq!(steps.len(), 3, "押下の束・待ち・離しの束: {steps:?}");
        assert_eq!(steps[1], Step::Sleep { ms: hold_ms });
        let events = |s: &Step| match s {
            Step::Batch { target, events } => {
                assert_eq!(target, &Target::Mouse { points: vec![p] }, "点は 1 つ");
                events.clone()
            }
            other => panic!("{other:?}"),
        };
        (events(&steps[0]), events(&steps[2]))
    }

    /// hold_ms が 1 以上の click は、押下の束 → 待ち → 離しの束に分ける。時間の予算に保つ時間が入る (D-181)
    #[test]
    fn plan_click_hold_splits_press_sleep_release() {
        let (press, release) = hold_click_halves(vec![], 300);
        assert_eq!(press, vec![InputEvent::move_to(Point::new(7, 8)), l(true)]);
        assert_eq!(release, vec![l(false)]);
        let steps = plan(&Action::Click {
            x: 7,
            y: 8,
            button: Button::Left,
            modifiers: vec![],
            hold_ms: 300,
        })
        .unwrap();
        assert!(time_budget_ms(&steps) >= 300, "{steps:?}");
        assert_eq!(total_sleep_ms(&steps), 300);
    }

    /// 修飾つきで保つ click: 押下の束で修飾 → 押下、離しの束で離し → 抑え → 修飾の逆順の離し (D-137、D-181)
    #[test]
    fn plan_click_hold_with_modifiers_keeps_d137_order_across_batches() {
        let (press, release) =
            hold_click_halves(vec![ClickModifier::Shift, ClickModifier::Ctrl], 300);
        assert_eq!(
            press,
            vec![
                InputEvent::move_to(Point::new(7, 8)),
                k(VK_CTRL, true),
                k(VK_SHIFT, true),
                l(true),
            ]
        );
        assert_eq!(
            release,
            vec![
                l(false),
                k(MENU_MASK_VK, true),
                k(MENU_MASK_VK, false),
                k(VK_SHIFT, false),
                k(VK_CTRL, false),
            ]
        );
        assert!(has_key_events(&press) && has_key_events(&release));
    }

    /// 保つ click の押下側と離し側を連結すると、同じ修飾の hold 0 の 1 束と同じ列になる (D-181)
    #[test]
    fn plan_click_hold_halves_concat_to_unheld_batch() {
        let mods = [
            vec![],
            vec![ClickModifier::Alt],
            vec![ClickModifier::Shift, ClickModifier::Ctrl],
            vec![ClickModifier::Alt, ClickModifier::Shift],
        ];
        for m in mods {
            let (mut press, release) = hold_click_halves(m.clone(), 1);
            press.extend(release);
            assert_eq!(press, modifier_click_events(false, m.clone()), "{m:?}");
        }
    }

    /// 修飾つきの click / double_click を 1 つの束に計画し、その束のイベント列を返す
    fn modifier_click_events(double: bool, modifiers: Vec<ClickModifier>) -> Vec<InputEvent> {
        let (x, y, button) = (7, 8, Button::Left);
        let a = if double {
            Action::DoubleClick {
                x,
                y,
                button,
                modifiers,
            }
        } else {
            Action::Click {
                x,
                y,
                button,
                modifiers,
                hold_ms: 0,
            }
        };
        let steps = plan(&a).unwrap();
        assert_eq!(steps.len(), 1, "束は 1 つ: {steps:?}");
        match &steps[0] {
            Step::Batch { target, events } => {
                assert_eq!(
                    target,
                    &Target::Mouse {
                        points: vec![Point::new(7, 8)]
                    },
                    "届く先の点はクリックの点 1 つ"
                );
                events.clone()
            }
            other => panic!("{other:?}"),
        }
    }

    /// 修飾キーは書いた順に依らず正規の順 (ctrl、alt、shift) で押し、逆順に離す。離し始める前に抑えを押して離す (D-137)
    #[test]
    fn click_with_modifiers_presses_in_order_and_releases_in_reverse() {
        let ev = modifier_click_events(false, vec![ClickModifier::Shift, ClickModifier::Ctrl]);
        assert_eq!(
            ev,
            vec![
                InputEvent::move_to(Point::new(7, 8)),
                k(VK_CTRL, true),
                k(VK_SHIFT, true),
                l(true),
                l(false),
                k(MENU_MASK_VK, true),
                k(MENU_MASK_VK, false),
                k(VK_SHIFT, false),
                k(VK_CTRL, false),
            ]
        );
        assert!(has_key_events(&ev));
    }

    /// 抑えは Alt に限らず、修飾があれば最初の修飾の離しの前に 1 回 (D-137)
    #[test]
    fn modifier_click_taps_mask_before_first_release() {
        let ev = modifier_click_events(false, vec![ClickModifier::Alt]);
        assert_eq!(
            ev[3..],
            [
                l(false),
                k(MENU_MASK_VK, true),
                k(MENU_MASK_VK, false),
                k(VK_ALT, false)
            ]
        );
        let ev = modifier_click_events(false, vec![ClickModifier::Shift, ClickModifier::Alt]);
        assert_eq!(
            ev[4..],
            [
                l(false),
                k(MENU_MASK_VK, true),
                k(MENU_MASK_VK, false),
                k(VK_SHIFT, false),
                k(VK_ALT, false)
            ]
        );
        assert_eq!(&ev[1..3], &[k(VK_ALT, true), k(VK_SHIFT, true)]);
        assert_eq!(menu_mask_events(), [k(0xE8, true), k(0xE8, false)]);
    }

    /// double_click は 2 回のクリックの間も押したまま。修飾の離しは最後で、その直前に抑え (D-137)
    #[test]
    fn double_click_with_modifier_holds_across_both_clicks() {
        let ev = modifier_click_events(true, vec![ClickModifier::Ctrl]);
        assert_eq!(
            ev,
            vec![
                InputEvent::move_to(Point::new(7, 8)),
                k(VK_CTRL, true),
                l(true),
                l(false),
                l(true),
                l(false),
                k(MENU_MASK_VK, true),
                k(MENU_MASK_VK, false),
                k(VK_CTRL, false),
            ]
        );
    }

    /// 修飾なしのクリックは今までの列のまま (抑えもキーのイベントも無い)
    #[test]
    fn plain_click_has_no_mask() {
        let ev = modifier_click_events(false, vec![]);
        assert_eq!(
            ev,
            vec![InputEvent::move_to(Point::new(7, 8)), l(true), l(false)]
        );
        assert!(!has_key_events(&ev));
        let ev = modifier_click_events(true, vec![]);
        assert_eq!(
            ev,
            vec![
                InputEvent::move_to(Point::new(7, 8)),
                l(true),
                l(false),
                l(true),
                l(false)
            ]
        );
    }

    #[test]
    fn plan_drag_interpolates_and_balances_button() {
        let steps = plan(&Action::Drag {
            from: Pos { x: 0, y: 0 },
            to: Pos { x: 100, y: 50 },
            button: Button::Left,
            steps: 4,
            duration_ms: 400,
            keys_before_release: None,
        })
        .unwrap();
        let pts = mouse_points(&steps);
        assert_eq!(pts.first(), Some(&Point::new(0, 0)));
        assert_eq!(pts.last(), Some(&Point::new(100, 50)));
        assert!(pts.contains(&Point::new(50, 25)));
        let events: Vec<InputEvent> = steps
            .iter()
            .flat_map(|s| match s {
                Step::Batch { events, .. } => events.clone(),
                _ => vec![],
            })
            .collect();
        let downs = events
            .iter()
            .filter(|e| matches!(e, InputEvent::Button { down: true, .. }))
            .count();
        let ups = events
            .iter()
            .filter(|e| matches!(e, InputEvent::Button { down: false, .. }))
            .count();
        assert_eq!((downs, ups), (1, 1));
        assert_eq!(total_sleep_ms(&steps), 400 + 2 * DRAG_SETTLE_MS);
    }

    /// 離す直前のキー (D-239): 終点への移動 → 待ち → キーの束 → 待ち → 離し。無い計画は、キーの束と後の待ちを
    /// 除いたものと等しい
    #[test]
    fn plan_drag_sends_keys_between_last_settle_and_release() {
        let drag = |keys: Option<&str>| {
            plan(&Action::Drag {
                from: Pos { x: 0, y: 0 },
                to: Pos { x: 100, y: 50 },
                button: Button::Left,
                steps: 2,
                duration_ms: 0,
                keys_before_release: keys.map(str::to_string),
            })
            .unwrap()
        };
        let to = Point::new(100, 50);
        let esc = |down| InputEvent::Key {
            vk: 0x1B,
            down,
            extended: false,
        };
        let mut with = drag(Some("esc"));
        let tail = with.len() - 5;
        assert_eq!(
            with[tail..],
            [
                mouse(vec![to], vec![InputEvent::move_to(to)]),
                Step::Sleep { ms: 50 },
                Step::Batch {
                    target: Target::Keyboard,
                    events: vec![esc(true), esc(false)],
                },
                Step::Sleep { ms: 50 },
                mouse(vec![to], vec![button(Button::Left, false)]),
            ]
        );
        with.drain(tail + 2..tail + 4);
        assert_eq!(with, drag(None));
    }

    #[test]
    fn plan_key_combo_order() {
        let combo: KeyCombo = "shift+ctrl+left".parse().unwrap();
        let ev = key_events(&combo);
        let seq: Vec<(u16, bool)> = ev
            .iter()
            .map(|e| match e {
                InputEvent::Key { vk, down, .. } => (*vk, *down),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            seq,
            vec![
                (0x11, true),
                (0x10, true),
                (0x25, true),
                (0x25, false),
                (0x10, false),
                (0x11, false)
            ]
        );
        assert!(matches!(ev[2], InputEvent::Key { extended: true, .. }));
    }

    #[test]
    fn plan_text_surrogates_newlines_and_chunks() {
        let chunks = text_events("a😀\r\nb\tc");
        let flat: Vec<InputEvent> = chunks.concat();
        let units: Vec<u16> = flat
            .iter()
            .filter_map(|e| match e {
                InputEvent::Unicode { unit, down: true } => Some(*unit),
                _ => None,
            })
            .collect();
        assert_eq!(units, vec![0x61, 0xD83D, 0xDE00, 0x62, 0x63]);
        let vks: Vec<u16> = flat
            .iter()
            .filter_map(|e| match e {
                InputEvent::Key { vk, down: true, .. } => Some(*vk),
                _ => None,
            })
            .collect();
        assert_eq!(vks, vec![VK_RETURN, VK_TAB]);
        // 1 文字 1 バッチ (サロゲートペアは同じバッチ、\r\n は 1 つ)
        assert_eq!(chunks.len(), 6);
        assert_eq!(chunks[1].len(), 4);
    }

    #[test]
    fn plan_type_paces_characters_and_key_settles() {
        let steps = plan(&Action::Type {
            text: "abc".into(),
            interval_ms: 20,
        })
        .unwrap();
        let kinds: Vec<&str> = steps
            .iter()
            .map(|s| match s {
                Step::Batch { .. } => "batch",
                Step::Sleep { ms: 20 } => "sleep20",
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(kinds, vec!["batch", "sleep20", "batch", "sleep20", "batch"]);
        let fast = plan(&Action::Type {
            text: "abc".into(),
            interval_ms: 0,
        })
        .unwrap();
        assert_eq!(total_sleep_ms(&fast), 0);
        let key = plan(&key_action("delete", 1, DEFAULT_KEY_INTERVAL_MS)).unwrap();
        assert_eq!(key.last(), Some(&Step::Sleep { ms: KEY_SETTLE_MS }));
    }

    fn key_action(keys: &str, repeat: u32, interval_ms: u64) -> Action {
        Action::Key {
            keys: keys.into(),
            repeat,
            interval_ms,
        }
    }

    /// key の repeat (D-168): 束を回数分、回と回の間に interval_ms、最後に KEY_SETTLE_MS。0 なら間の待ちが無い。
    /// repeat 1 は今の展開 (束 1 つ + KEY_SETTLE_MS) と等しい
    #[test]
    fn plan_key_repeat_expands_batches_with_interval() {
        let combo: KeyCombo = "down".parse().unwrap();
        let batch = Step::Batch {
            target: Target::Keyboard,
            events: key_events(&combo),
        };
        let gap = Step::Sleep { ms: 60 };
        let settle = Step::Sleep { ms: KEY_SETTLE_MS };
        assert_eq!(
            plan(&key_action("down", 3, 60)).unwrap(),
            vec![
                batch.clone(),
                gap.clone(),
                batch.clone(),
                gap,
                batch.clone(),
                settle.clone()
            ]
        );
        assert_eq!(
            plan(&key_action("down", 3, 0)).unwrap(),
            vec![batch.clone(), batch.clone(), batch.clone(), settle.clone()]
        );
        assert_eq!(
            plan(&key_action("down", 1, 999)).unwrap(),
            vec![batch.clone(), settle.clone()]
        );
        assert_eq!(
            plan(&key_action("down", 1, DEFAULT_KEY_INTERVAL_MS)).unwrap(),
            vec![batch, settle]
        );
        assert_eq!(
            total_sleep_ms(&plan(&key_action("down", 3, 60)).unwrap()),
            60 + 60 + KEY_SETTLE_MS
        );
    }

    /// クリックの直後のキーと文字の前にだけ待ちを足す (D-059)
    #[test]
    fn settle_after_click_only_before_keys_or_text() {
        let click = Action::Click {
            x: 1,
            y: 2,
            button: Button::Left,
            modifiers: vec![],
            hold_ms: 0,
        };
        let double = Action::DoubleClick {
            x: 1,
            y: 2,
            button: Button::Left,
            modifiers: vec![],
        };
        let text = Action::Type {
            text: "a".into(),
            interval_ms: 20,
        };
        let key = key_action("ctrl+a", 1, DEFAULT_KEY_INTERVAL_MS);
        let settle = Some(Step::Sleep {
            ms: CLICK_SETTLE_MS,
        });
        assert_eq!(settle_before_next(&click, Some(&text)), settle);
        assert_eq!(settle_before_next(&click, Some(&key)), settle);
        assert_eq!(settle_before_next(&double, Some(&text)), settle);
        assert_eq!(
            settle_before_next(&click, Some(&Action::Wait { ms: 5 })),
            None
        );
        assert_eq!(settle_before_next(&click, Some(&click)), None);
        assert_eq!(settle_before_next(&click, None), None);
        assert_eq!(settle_before_next(&key, Some(&text)), None);
        assert_eq!(settle_before_next(&text, Some(&text)), None);
    }

    /// クリックの直後の key_down / key_up の前にも待ちを足す (D-059、D-189)
    #[test]
    fn click_then_key_down_waits() {
        let click = Action::Click {
            x: 1,
            y: 2,
            button: Button::Left,
            modifiers: vec![],
            hold_ms: 0,
        };
        let settle = Some(Step::Sleep {
            ms: CLICK_SETTLE_MS,
        });
        for next in [
            Action::KeyDown {
                keys: "enter".into(),
            },
            Action::KeyUp {
                keys: "enter".into(),
            },
        ] {
            assert_eq!(settle_before_next(&click, Some(&next)), settle, "{next:?}");
        }
    }

    /// key_down は押下 1 つの束だけ (待ちなし)、key_up は離し 1 つの束と KEY_SETTLE_MS (D-189)
    #[test]
    fn plan_key_down_up_are_single_event_batches() {
        let key = |down| Step::Batch {
            target: Target::Keyboard,
            events: vec![InputEvent::Key {
                vk: VK_RETURN,
                down,
                extended: false,
            }],
        };
        assert_eq!(
            plan(&Action::KeyDown {
                keys: "enter".into()
            })
            .unwrap(),
            vec![key(true)]
        );
        assert_eq!(
            plan(&Action::KeyUp {
                keys: "enter".into()
            })
            .unwrap(),
            vec![key(false), Step::Sleep { ms: KEY_SETTLE_MS }]
        );
        // 拡張キーの印は key と同じ
        let down = plan(&Action::KeyDown {
            keys: "left".into(),
        })
        .unwrap();
        assert!(
            matches!(&down[..], [Step::Batch { events, .. }] if events == &[InputEvent::Key { vk: 0x25, down: true, extended: true }]),
            "{down:?}"
        );
    }

    /// key_repeat は「待ち → 押下 1 つ」を回数分 (D-256)。離しも最後の後の待ちも無く、間隔 0 なら押下だけ。
    /// 押下の束は key_down と同じ
    #[test]
    fn plan_key_repeat_waits_before_each_press() {
        let key_repeat = |interval_ms: u64| {
            plan(&Action::KeyRepeat {
                keys: "up".into(),
                repeat: 3,
                interval_ms,
            })
            .unwrap()
        };
        let press = Step::Batch {
            target: Target::Keyboard,
            events: vec![InputEvent::Key {
                vk: 0x26,
                down: true,
                extended: true,
            }],
        };
        let gap = Step::Sleep { ms: 60 };
        assert_eq!(
            key_repeat(60),
            vec![
                gap.clone(),
                press.clone(),
                gap.clone(),
                press.clone(),
                gap,
                press.clone()
            ]
        );
        assert_eq!(key_repeat(0), vec![press.clone(); 3]);
        assert_eq!(
            plan(&Action::KeyDown { keys: "up".into() }).unwrap(),
            vec![press]
        );
    }

    #[test]
    fn plan_scroll_with_and_without_point() {
        let s = plan(&Action::Scroll {
            x: None,
            y: None,
            clicks: -3,
            horizontal: false,
            until: None,
        })
        .unwrap();
        // 1 ノッチ (-120) ずつ 3 つのバッチに分け、間に 20 ms 待つ (D-063)
        let notch = Step::Batch {
            target: Target::Mouse { points: vec![] },
            events: vec![InputEvent::Wheel {
                delta: -120,
                horizontal: false,
            }],
        };
        let gap = Step::Sleep {
            ms: SCROLL_NOTCH_INTERVAL_MS,
        };
        assert_eq!(
            s,
            vec![notch.clone(), gap.clone(), notch.clone(), gap, notch]
        );
        assert_eq!(total_sleep_ms(&s), 2 * SCROLL_NOTCH_INTERVAL_MS);
        let s = plan(&Action::Scroll {
            x: Some(1),
            y: Some(2),
            clicks: 2,
            horizontal: true,
            until: None,
        })
        .unwrap();
        // 点への移動は最初のバッチだけ。どのバッチも点を持つ (ガードが毎回その点の下を見る)
        let p = Point::new(1, 2);
        let wheel = InputEvent::Wheel {
            delta: 120,
            horizontal: true,
        };
        assert_eq!(
            s,
            vec![
                Step::Batch {
                    target: Target::Mouse { points: vec![p] },
                    events: vec![InputEvent::move_to(p), wheel],
                },
                Step::Sleep {
                    ms: SCROLL_NOTCH_INTERVAL_MS
                },
                Step::Batch {
                    target: Target::Mouse { points: vec![p] },
                    events: vec![wheel],
                },
            ]
        );
        assert_eq!(mouse_points(&s), vec![p, p]);
        // 上限 (100 ノッチ) でも待ちは約 2 秒
        let s = plan(&Action::Scroll {
            x: None,
            y: None,
            clicks: -100,
            horizontal: false,
            until: None,
        })
        .unwrap();
        assert_eq!(
            s.iter().filter(|s| matches!(s, Step::Batch { .. })).count(),
            100
        );
        assert_eq!(total_sleep_ms(&s), 99 * SCROLL_NOTCH_INTERVAL_MS);
    }

    /// until つきの scroll (D-255): 最初の見る、束、見る、束、見る…。間の固定の待ちは無く、移動は最初の束だけ。予算は
    /// `timeout_ms` と最初の読み直しの間
    #[test]
    fn plan_scroll_until_alternates_batches_and_looks() {
        let steps = |timeout_ms| {
            plan(&Action::Scroll {
                x: Some(1),
                y: Some(2),
                clicks: -3,
                horizontal: false,
                until: Some(crate::script::ScrollUntil {
                    process: "notepad.exe".into(),
                    title: None,
                    hwnd: None,
                    element: ElementFilter {
                        name: Some("保存".into()),
                        name_exact: None,
                        control_type: None,
                    },
                    timeout_ms,
                }),
            })
            .unwrap()
        };
        let s = steps(2000);
        let p = Point::new(1, 2);
        let wheel = InputEvent::Wheel {
            delta: -120,
            horizontal: false,
        };
        assert_eq!(s.len(), 7);
        assert_eq!(
            serde_json::to_value(&s[0]).unwrap(),
            serde_json::json!({
                "step": "scroll_until", "process": "notepad.exe",
                "element": { "name": "保存" }, "timeout_ms": 2000,
            })
        );
        assert_eq!(
            s[1..],
            [
                mouse(vec![p], vec![InputEvent::move_to(p), wheel]),
                Step::ScrollLook,
                mouse(vec![p], vec![wheel]),
                Step::ScrollLook,
                mouse(vec![p], vec![wheel]),
                Step::ScrollLook,
            ]
        );
        assert_eq!(
            serde_json::to_value(&s[2]).unwrap(),
            serde_json::json!({ "step": "scroll_look" })
        );
        assert_eq!(total_sleep_ms(&s), 0);
        assert_eq!(time_budget_ms(&s), 2500);
        assert_eq!(time_budget_ms(&steps(0)), 500);
    }

    /// 名指しの hwnd (D-180) は計画の段に運ばれ、指定したときだけ段の JSON に出る (指定の無い出力の形は変えない)
    #[test]
    fn plan_step_hwnd_serialized_only_when_set() {
        let focus = |hwnd| Action::Focus {
            process: "notepad.exe".into(),
            title: None,
            hwnd,
        };
        let without = serde_json::to_value(plan(&focus(None)).unwrap()).unwrap();
        assert!(without[0].get("hwnd").is_none(), "{without}");
        let with = serde_json::to_value(plan(&focus(Some(48))).unwrap()).unwrap();
        assert_eq!(with[0]["hwnd"], 48, "{with}");
        // close / resize / minimize / wait_for も同じく運ぶ
        for (action, want) in [
            (
                Action::Close {
                    process: "a".into(),
                    title: "t".into(),
                    hwnd: Some(48),
                },
                "close",
            ),
            (
                Action::Resize {
                    process: "a".into(),
                    title: None,
                    hwnd: Some(48),
                    width: 1,
                    height: 1,
                    logical: false,
                    area: ResizeArea::Client,
                },
                "resize",
            ),
            (
                Action::Minimize {
                    process: "a".into(),
                    title: None,
                    hwnd: Some(48),
                },
                "minimize",
            ),
            (
                Action::Restore {
                    process: "a".into(),
                    title: None,
                    hwnd: Some(48),
                },
                "restore",
            ),
            (
                Action::Flash {
                    process: "a".into(),
                    title: None,
                    hwnd: Some(48),
                    count: 1,
                    interval_ms: None,
                },
                "flash",
            ),
            (
                Action::WaitFor {
                    process: "a".into(),
                    title: None,
                    hwnd: Some(48),
                    element: None,
                    text: None,
                    absent: false,
                    foreground: false,
                    or_host: false,
                    trace: None,
                    observe: false,
                    timeout_ms: 0,
                },
                "wait_for",
            ),
        ] {
            let v = serde_json::to_value(plan(&action).unwrap()).unwrap();
            assert_eq!(v[0]["step"], want, "{v}");
            assert_eq!(v[0]["hwnd"], 48, "{v}");
        }
    }

    /// focus は入力のバッチにならず、点も待ちも持たない (D-050)
    #[test]
    fn plan_focus_is_single_step_without_input() {
        let steps = plan(&Action::Focus {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            hwnd: None,
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::Focus {
                process: "notepad.exe".into(),
                title: Some("メモ".into()),
                hwnd: None,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(
            time_budget_ms(&steps),
            FOCUS_SETTLE_MS,
            "期限の予算には前面になるのを待つ上限を数える"
        );
    }

    /// close は入力のバッチにならず、点も待ちも持たない。予算には消えるのを待つ上限と置く前の間を数える (D-062、D-174)
    #[test]
    fn plan_close_is_single_step_without_input() {
        let steps = plan(&Action::Close {
            process: "notepad.exe".into(),
            title: "メモ".into(),
            hwnd: None,
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::Close {
                process: "notepad.exe".into(),
                title: "メモ".into(),
                hwnd: None,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(
            time_budget_ms(&steps),
            CLOSE_SETTLE_MS + CLOSE_AFTER_OWN_INPUT_MS,
            "消えるのを待つ上限と、自分の入力の後に置く前の間 (D-174) を数える"
        );
    }

    /// end_session は入力のバッチにならず、点も待ちも持たない。予算には timeout_ms の全額と、送る前の間と、締めの余裕を
    /// 数える (D-252)
    #[test]
    fn plan_end_session_is_single_step_and_counts_budget() {
        let steps = plan(&Action::EndSession {
            process: "notepad.exe".into(),
            hwnd: 48,
            cancel: true,
            timeout_ms: 5000,
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::EndSession {
                process: "notepad.exe".into(),
                hwnd: 48,
                cancel: true,
                timeout_ms: 5000,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(time_budget_ms(&steps), 5000 + 400);
        assert_eq!(CLOSE_AFTER_OWN_INPUT_MS + END_SESSION_GRACE_MS, 400);
    }

    /// background_click は入力のバッチにならず、マウスの点も待ちも持たない。予算には、自分の入力の後に置く前の間を
    /// 数える。後ろに打鍵が続いても、`click` の後の待ちは足さない (D-260)
    #[test]
    fn plan_background_click_is_single_step_and_counts_budget() {
        let action = Action::BackgroundClick {
            process: "app.exe".into(),
            hwnd: 48,
            x: 800,
            y: 600,
        };
        let steps = plan(&action).unwrap();
        assert_eq!(
            steps,
            vec![Step::BackgroundClick {
                process: "app.exe".into(),
                hwnd: 48,
                x: 800,
                y: 600,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(CLOSE_AFTER_OWN_INPUT_MS, 200);
        assert_eq!(time_budget_ms(&steps), CLOSE_AFTER_OWN_INPUT_MS);
        let key = Action::KeyUp {
            keys: "enter".into(),
        };
        assert_eq!(settle_before_next(&action, Some(&key)), None);
    }

    /// flash は入力のバッチにならず、マウスの点も待ちも持たない。省いた速さは 500 ms に解く。終わりを待たないので、
    /// 時間の予算は 0 (D-264)
    #[test]
    fn plan_flash_is_single_step_with_default_interval() {
        for (given, want) in [(None, 500), (Some(200), 200)] {
            let action = Action::Flash {
                process: "app.exe".into(),
                title: Some("メモ".into()),
                hwnd: Some(48),
                count: 10,
                interval_ms: given,
            };
            let steps = plan(&action).unwrap();
            assert_eq!(
                steps,
                vec![Step::Flash {
                    process: "app.exe".into(),
                    title: Some("メモ".into()),
                    hwnd: Some(48),
                    count: 10,
                    interval_ms: want,
                }]
            );
            assert!(mouse_points(&steps).is_empty());
            assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
            assert_eq!(time_budget_ms(&steps), 0);
        }
    }

    /// clipboard の改行は CRLF にそろう (単独の LF と CR だけを変え、既にある CRLF に CR を重ねない。D-157)
    #[test]
    fn clipboard_text_normalizes_newlines_to_crlf() {
        for (src, want) in [
            ("a\nb", "a\r\nb"),
            ("a\r\nb", "a\r\nb"),
            ("a\rb", "a\r\nb"),
            ("a\r\n\nb", "a\r\n\r\nb"),
            ("\n", "\r\n"),
            ("a\r", "a\r\n"),
            ("ab", "ab"),
            ("a\tb😀", "a\tb😀"),
        ] {
            assert_eq!(normalize_newlines_crlf(src), want, "{src:?}");
        }
        let steps = plan(&Action::Clipboard {
            text: "x\ny\n".into(),
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::Clipboard {
                text: "x\r\ny\r\n".into(),
                chars: 6,
                lines: 3,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(time_budget_ms(&steps), CLIPBOARD_OPEN_MS);
    }

    /// clipboard の計画を JSON にしても文は出ず、chars と lines だけが出る (D-157)
    #[test]
    fn clipboard_plan_json_omits_text() {
        let steps = plan(&Action::Clipboard {
            text: "秘密\nの文".into(),
        })
        .unwrap();
        let v = serde_json::to_value(&steps).unwrap();
        assert_eq!(
            v,
            serde_json::json!([{"step":"clipboard","chars":6,"lines":2}])
        );
        assert!(!v.to_string().contains("秘密"), "{v}");
    }

    /// resize は入力のバッチにならず、点も待ちも持たない。予算には読み直しの上限を数える (D-150)
    #[test]
    fn plan_resize_is_single_step_without_input() {
        let steps = plan(&Action::Resize {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            width: 1280,
            height: 720,
            logical: true,
            area: ResizeArea::Frame,
            hwnd: None,
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::Resize {
                process: "notepad.exe".into(),
                title: Some("メモ".into()),
                width: 1280,
                height: 720,
                logical: true,
                area: ResizeArea::Frame,
                hwnd: None,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(time_budget_ms(&steps), RESIZE_SETTLE_MS);
    }

    /// minimize は入力のバッチにならず、点も待ちも持たない。予算には読み直しの上限を数える (D-182)
    #[test]
    fn plan_minimize_is_single_step_without_input() {
        let steps = plan(&Action::Minimize {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            hwnd: None,
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::Minimize {
                process: "notepad.exe".into(),
                title: Some("メモ".into()),
                hwnd: None,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(time_budget_ms(&steps), SHOW_SETTLE_MS);
    }

    /// restore は minimize と同じく 1 ステップで、入力のバッチにならず、点も待ちも持たない。予算には読み直しの
    /// 上限を数える (D-182)
    #[test]
    fn plan_restore_is_single_step_without_input() {
        let steps = plan(&Action::Restore {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            hwnd: Some(48),
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::Restore {
                process: "notepad.exe".into(),
                title: Some("メモ".into()),
                hwnd: Some(48),
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "待ちではない");
        assert_eq!(time_budget_ms(&steps), SHOW_SETTLE_MS);
    }

    /// wait_for (D-068) は 1 ステップで、入力のバッチにならず、点も固定の待ちも持たない。
    /// 時間の予算には timeout_ms を全額数え、固定の待ちの合計 (TUI の「待ちの合計」) には数えない
    #[test]
    fn plan_wait_for_is_single_step_counted_in_budget_not_in_sleep() {
        let filter = ElementFilter {
            name: Some("保存".into()),
            name_exact: None,
            control_type: Some("button".into()),
        };
        let steps = plan(&Action::WaitFor {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            element: Some(filter.clone()),
            text: Some("保存しました".into()),
            absent: true,
            foreground: false,
            or_host: false,
            trace: None,
            observe: false,
            timeout_ms: 1234,
            hwnd: None,
        })
        .unwrap();
        assert_eq!(
            steps,
            vec![Step::WaitFor {
                process: "notepad.exe".into(),
                title: Some("メモ".into()),
                element: Some(filter),
                text: Some("保存しました".into()),
                absent: true,
                foreground: false,
                or_host: false,
                trace: None,
                observe: false,
                timeout_ms: 1234,
                hwnd: None,
            }]
        );
        assert!(mouse_points(&steps).is_empty());
        assert_eq!(total_sleep_ms(&steps), 0, "固定の待ちではない");
        assert_eq!(
            time_budget_ms(&steps),
            1234,
            "期限の予算には上限を全額数える"
        );
        assert_eq!(WAIT_FOR_POLL_MS, 250);
        // ドライランの出力: None の項目は出さない
        let v = serde_json::to_value(&steps[0]).unwrap();
        assert_eq!(v["step"], "wait_for");
        assert_eq!(v["element"]["type"], "button");
        let minimal = plan(&Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground: false,
            or_host: false,
            trace: None,
            observe: false,
            timeout_ms: 0,
            hwnd: None,
        })
        .unwrap();
        let v = serde_json::to_value(&minimal[0]).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"step":"wait_for","process":"notepad.exe","absent":false,"timeout_ms":0})
        );
        assert_eq!(time_budget_ms(&minimal), 0);
    }

    /// wait_for の foreground (D-167) はドライランの出力に true のときだけ出る
    #[test]
    fn plan_wait_for_foreground_in_dry_run_only_when_true() {
        let action = |foreground| Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground,
            or_host: false,
            trace: None,
            observe: false,
            timeout_ms: 0,
            hwnd: None,
        };
        let on = plan(&action(true)).unwrap();
        assert!(matches!(
            on[0],
            Step::WaitFor {
                foreground: true,
                ..
            }
        ));
        let v = serde_json::to_value(&on[0]).unwrap();
        assert_eq!(v["foreground"], true, "{v}");
        let off = plan(&action(false)).unwrap();
        let v = serde_json::to_value(&off[0]).unwrap();
        assert!(v.get("foreground").is_none(), "{v}");
    }

    /// wait_for の or_host (D-199) はステップに写り、ドライランの出力に true のときだけ出る
    #[test]
    fn plan_wait_for_or_host_in_dry_run_only_when_true() {
        let action = |or_host| Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground: true,
            or_host,
            trace: None,
            observe: false,
            timeout_ms: 0,
            hwnd: None,
        };
        let on = plan(&action(true)).unwrap();
        assert!(matches!(on[0], Step::WaitFor { or_host: true, .. }));
        let v = serde_json::to_value(&on[0]).unwrap();
        assert_eq!(v["or_host"], true, "{v}");
        let off = plan(&action(false)).unwrap();
        assert!(matches!(off[0], Step::WaitFor { or_host: false, .. }));
        let v = serde_json::to_value(&off[0]).unwrap();
        assert!(v.get("or_host").is_none(), "{v}");
        assert_eq!(v["foreground"], true, "{v}");
    }

    /// wait_for の observe (D-211) はステップに写り、ドライランの出力に true のときだけ出る
    #[test]
    fn plan_wait_for_observe_in_dry_run_only_when_true() {
        let action = |observe| Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground: false,
            or_host: false,
            trace: Some(vec!["生成中".into()]),
            observe,
            timeout_ms: 0,
            hwnd: None,
        };
        let on = plan(&action(true)).unwrap();
        assert!(matches!(on[0], Step::WaitFor { observe: true, .. }));
        let v = serde_json::to_value(&on[0]).unwrap();
        assert_eq!(v["observe"], true, "{v}");
        let off = plan(&action(false)).unwrap();
        assert!(matches!(off[0], Step::WaitFor { observe: false, .. }));
        let v = serde_json::to_value(&off[0]).unwrap();
        assert!(v.get("observe").is_none(), "{v}");
        assert_eq!(v["trace"], serde_json::json!(["生成中"]), "{v}");
    }

    /// wait_for の trace (D-169) はステップにそのまま写り、ドライランの出力にはあるときだけ出る
    #[test]
    fn plan_wait_for_trace_in_dry_run_only_when_present() {
        let action = |trace: Option<Vec<String>>| Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground: false,
            or_host: false,
            trace,
            observe: false,
            timeout_ms: 0,
            hwnd: None,
        };
        let names = vec!["生成中".to_string(), "エンジン".to_string()];
        let on = plan(&action(Some(names.clone()))).unwrap();
        assert!(matches!(&on[0], Step::WaitFor { trace: Some(t), .. } if *t == names));
        let v = serde_json::to_value(&on[0]).unwrap();
        assert_eq!(v["trace"], serde_json::json!(["生成中", "エンジン"]), "{v}");
        let off = plan(&action(None)).unwrap();
        let v = serde_json::to_value(&off[0]).unwrap();
        assert!(v.get("trace").is_none(), "{v}");
        assert_eq!(
            v,
            serde_json::json!({"step":"wait_for","process":"notepad.exe","absent":false,"timeout_ms":0})
        );
    }

    /// screenshot の window と scale (D-053) と max_edge (D-072) は、そのまま Capture の手順に乗る (矩形は実行時に解く)
    #[test]
    fn plan_screenshot_window_and_scale_carry_into_capture() {
        let target = WindowTarget {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            hwnd: None,
        };
        let a = Action::Screenshot {
            path: "a.png".into(),
            region: None,
            window: Some(target.clone()),
            scale: 0.5,
            max_edge: Some(10),
            settle: Some(Settle {
                stable_ms: 400,
                threshold: 0.01,
                timeout_ms: 2500,
            }),
        };
        let steps = plan(&a).unwrap();
        assert_eq!(
            steps,
            vec![Step::Capture {
                rect: None,
                window: Some(target),
                scale: 0.5,
                max_edge: Some(10),
                path: "a.png".into(),
                settle: Some(Settle {
                    stable_ms: 400,
                    threshold: 0.01,
                    timeout_ms: 2500,
                }),
            }]
        );
        let json = serde_json::to_value(&steps[0]).unwrap();
        assert_eq!(json["max_edge"], 10, "plan の出力に max_edge が出る");
        assert_eq!(
            json["settle"],
            serde_json::json!({"stable_ms":400,"threshold":0.01,"timeout_ms":2500}),
            "plan の出力に settle が出る"
        );
        assert_eq!(time_budget_ms(&steps), 2500, "予算に settle.timeout_ms");
        let none = plan(&Action::Screenshot {
            path: "a.png".into(),
            region: None,
            window: None,
            scale: 1.0,
            max_edge: None,
            settle: None,
        })
        .unwrap();
        let json = serde_json::to_value(&none[0]).unwrap();
        assert!(json.get("max_edge").is_none(), "書かなければ出ない: {json}");
        assert!(json.get("settle").is_none(), "書かなければ出ない: {json}");
        assert_eq!(time_budget_ms(&none), 0, "settle が無ければ予算に数えない");
    }

    /// wait_stable と wait_change (D-081) は 1 つの WaitScreen に展開し、対象と値をそのまま運ぶ。
    /// 時間の予算には timeout_ms を全額数え、固定の待ちには数えない。ドライランの出力に until が出る
    #[test]
    fn plan_wait_screen_carries_fields_and_budget() {
        let target = WindowTarget {
            process: "app.exe".into(),
            title: None,
            hwnd: None,
        };
        let stable = plan(&Action::WaitStable {
            region: None,
            window: Some(target.clone()),
            stable_ms: 400,
            threshold: 0.01,
            timeout_ms: 1234,
        })
        .unwrap();
        assert_eq!(
            stable,
            vec![Step::WaitScreen {
                rect: None,
                window: Some(target),
                until: Until::Stable { stable_ms: 400 },
                threshold: 0.01,
                timeout_ms: 1234,
            }]
        );
        assert_eq!(time_budget_ms(&stable), 1234);
        assert_eq!(total_sleep_ms(&stable), 0, "固定の待ちではない");
        assert!(mouse_points(&stable).is_empty());
        let change = plan(&Action::WaitChange {
            region: Some(crate::script::Region {
                x: 1,
                y: 2,
                w: 30,
                h: 40,
            }),
            window: None,
            threshold: 0.001,
            timeout_ms: 500,
        })
        .unwrap();
        assert_eq!(
            change,
            vec![Step::WaitScreen {
                rect: Some(Rect::new(1, 2, 30, 40)),
                window: None,
                until: Until::Change,
                threshold: 0.001,
                timeout_ms: 500,
            }]
        );
        assert_eq!(time_budget_ms(&change), 500);
        assert_eq!(WAIT_SCREEN_POLL_MS, 100);
        let v = serde_json::to_value(&stable[0]).unwrap();
        assert_eq!(v["step"], "wait_screen");
        assert_eq!(
            v["until"],
            serde_json::json!({"kind":"stable","stable_ms":400})
        );
        let v = serde_json::to_value(&change[0]).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"step":"wait_screen","rect":{"x":1,"y":2,"w":30,"h":40},"until":{"kind":"change"},"threshold":0.001,"timeout_ms":500})
        );
    }

    #[test]
    fn interpolate_endpoints() {
        assert_eq!(
            interpolate(Point::new(0, 0), Point::new(10, 0), 1),
            vec![Point::new(10, 0)]
        );
        assert_eq!(
            interpolate(Point::new(-10, -10), Point::new(10, 10), 2),
            vec![Point::new(0, 0), Point::new(10, 10)]
        );
    }

    /// find (D-254) は 1 手順で、入力のバッチも固定の待ちも持たない。予算には focused でなければ読み直しの間を数え、
    /// focused なら数えない。ドライランの出力に無い欄は出ない
    #[test]
    fn plan_find_is_single_step_and_budget_counts_reread_pause() {
        let step = |element: Option<FindFilter>| {
            plan(&Action::Find {
                process: "notepad.exe".into(),
                title: None,
                hwnd: None,
                element,
                limit: 50,
            })
            .unwrap()
        };
        let plain = step(None);
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::json!([{ "step": "find", "process": "notepad.exe", "limit": 50 }])
        );
        assert!(mouse_points(&plain).is_empty());
        assert_eq!(total_sleep_ms(&plain), 0);
        assert_eq!(time_budget_ms(&plain), 500);
        assert_eq!(time_budget_ms(&step(Some(FindFilter::default()))), 500);
        let focused = step(Some(FindFilter {
            focused: true,
            ..Default::default()
        }));
        assert_eq!(time_budget_ms(&focused), 0);
    }
}
