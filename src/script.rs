//! 操作列 JSON の書式 (D-030)。`{"version": 1, "actions": [...]}`。未知のフィールド・種類・版は拒否する。

use serde::{Deserialize, Serialize};

use crate::config::process_name_is_empty;
use crate::elements::{
    ElementQuery, FIND_LIMIT_DEFAULT, FIND_LIMIT_MAX, automation_id_is_empty, name_exact_is_empty,
    parse_control_type,
};
use crate::geometry::{Point, Rect};
use crate::keys::{KeyCombo, Modifier};

pub const SCRIPT_VERSION: u32 = 1;
pub const MAX_DRAG_STEPS: u32 = 1000;
pub const MAX_SINGLE_WAIT_MS: u64 = 600_000;
pub const MAX_DRAG_DURATION_MS: u64 = 60_000;
pub const MAX_SCROLL_CLICKS: i32 = 100;
/// `click` の `hold_ms` の上限 (D-181)。人の長押しと、押してから描き直しを待つ用途に足り、押したまま長く
/// 止まる誤用を抑える。形の検査、`ai-cu schema`、MCP の inputSchema はこの定数から作る (1 か所)
pub const MAX_CLICK_HOLD_MS: u64 = 10_000;
/// MCP で `path` の無い撮影に使う仮のパス。ディスクには書かず、結果の `image` にだけ入れる。
/// 保存先の規則 (D-075) は判定しない。検証 (`validate`) が `mcp` に依らないよう、ここに置く
pub const INLINE_PATH: &str = "mcp:inline";
/// 名指しの process が空 (`config::process_name_is_empty`) のときの文の後半 (D-235)。使う側が頭に主語
/// (`focus の process が` など) を付ける。`.exe` と書いた人に「空」だけでは理由が伝わらないので、空とみなす形も書く
pub(crate) const PROCESS_EMPTY_ISSUE: &str =
    "空 (実行ファイル名を書く。例 notepad.exe。フォルダと .exe だけでは空とみなす)";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub version: u32,
    pub actions: Vec<Action>,
    /// 操作に入った後の失敗で 1 枚撮る (D-158)。省略すると撮らない。撮る窓は呼ぶ側が決める
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_error: Option<OnError>,
    /// 入力の届く先をこのアプリの窓に限る (D-226)。省略すると、許可された窓ならどれにも送る (今までどおり)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<InputTarget>,
    /// 操作列のあいだ、この窓が応答しなかった時間を測る (D-245)。省略すると測らない (結果にも出ない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_responding: Option<WatchResponding>,
}

/// 操作列の最上位の `target` (D-226)。入力 (マウスは点の下、キーは前面、修飾キーつきのクリックは両方) の届く先が
/// この窓でなければ、送らずに 7 (`target_mismatch`)。題名は受けない (一致の成否が題名を漏らす。D-152)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputTarget {
    /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)
    pub process: String,
    /// `windows` の hwnd。その窓と、その窓に属する窓 (ダイアログ、メニューなど) だけに限る
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hwnd: Option<u64>,
}

impl InputTarget {
    /// 形の誤りの文 (無ければ None)。頭の `target: ` は検証 (`validate`) が付ける。process が空かは
    /// `process_name_is_empty` で見る (D-235)
    pub fn shape_issue(&self) -> Option<String> {
        named_window_issue(&self.process, self.hwnd)
    }
}

/// 操作列の最上位で窓を指す `process` と `hwnd` の形の誤りの文 (`target` と `watch_responding` が共有する)
fn named_window_issue(process: &str, hwnd: Option<u64>) -> Option<String> {
    if process_name_is_empty(process) {
        return Some(format!("process が{PROCESS_EMPTY_ISSUE}"));
    }
    (hwnd == Some(0)).then(|| HWND_ZERO_ISSUE.to_string())
}

/// `watch_responding` の `threshold_ms` の既定 (D-245)
pub const DEFAULT_WATCH_THRESHOLD_MS: u64 = 60;
/// `watch_responding` の `threshold_ms` の下限 (D-245)。これより短いと OS の割り当ての揺れを拾うだけになる
pub const MIN_WATCH_THRESHOLD_MS: u64 = 10;
/// `watch_responding` の `threshold_ms` の上限 (D-245)
pub const MAX_WATCH_THRESHOLD_MS: u64 = 60_000;

fn default_watch_threshold() -> u64 {
    DEFAULT_WATCH_THRESHOLD_MS
}

/// 操作列の最上位の `watch_responding` (D-245)。見張る窓と、これを超えたら区間として返すしきい値。
/// 題名は受けない (`target` と同じ。同じアプリの窓が複数なら hwnd で選ぶ)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchResponding {
    /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)
    pub process: String,
    /// `windows` の hwnd。process にも合う窓だけに解く
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hwnd: Option<u64>,
    /// 応答までがこの長さを超えた区間だけを返す (既定 60、10 以上 60000 以下)
    #[serde(default = "default_watch_threshold")]
    pub threshold_ms: u64,
}

impl WatchResponding {
    /// 形の誤りの文 (無ければ None)。頭の `watch_responding: ` は検証 (`validate`) が付ける
    pub fn shape_issue(&self) -> Option<String> {
        named_window_issue(&self.process, self.hwnd).or_else(|| {
            (!(MIN_WATCH_THRESHOLD_MS..=MAX_WATCH_THRESHOLD_MS).contains(&self.threshold_ms)).then(
                || {
                    format!(
                        "threshold_ms は {MIN_WATCH_THRESHOLD_MS} 以上 {MAX_WATCH_THRESHOLD_MS} 以下"
                    )
                },
            )
        })
    }
}

/// 操作列の最上位の `on_error` (D-158)。今は撮影 1 枚だけ
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnError {
    pub screenshot: ErrorShot,
}

/// `on_error.screenshot` の項目 (D-158)。`screenshot` の操作と同じ項目、既定、省略の規則で、検証と実行は
/// `to_action` で `Action::Screenshot` に写して同じ経路に通す (規則を 2 つ持たない)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorShot {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Region>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowTarget>,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_edge: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<Settle>,
}

impl ErrorShot {
    /// 同じ項目の `screenshot` の操作に写す
    pub fn to_action(&self) -> Action {
        Action::Screenshot {
            path: self.path.clone(),
            region: self.region,
            window: self.window.clone(),
            scale: self.scale,
            max_edge: self.max_edge,
            settle: self.settle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

/// `click` / `double_click` で押したままにする修飾キー (D-137)。宣言の順 (ctrl、alt、shift) が正規の押す順で、
/// 離すのはその逆。名前と仮想キーは `keys::Modifier` から引く (対応表を 2 つ作らない)。`win` は入れない
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClickModifier {
    Ctrl,
    Alt,
    Shift,
}

impl ClickModifier {
    /// 正規の順 (押す順)
    pub const ALL: [ClickModifier; 3] = [
        ClickModifier::Ctrl,
        ClickModifier::Alt,
        ClickModifier::Shift,
    ];

    /// キーの組み合わせの側の修飾キー (名前は `name()`、仮想キーは `vk()`)
    pub fn modifier(self) -> Modifier {
        match self {
            ClickModifier::Ctrl => Modifier::Ctrl,
            ClickModifier::Alt => Modifier::Alt,
            ClickModifier::Shift => Modifier::Shift,
        }
    }

    /// 正規の順 (ctrl、alt、shift) に並べ、重複を落とした列。計画 (押す順) と表示の両方がこれを使い、
    /// 2 か所で並べ方が食い違わないようにする (D-137)。形の検査が重複を断るので、dedup は計画や表示を
    /// 単独で呼んだときの保険
    pub fn canonical(mods: &[ClickModifier]) -> Vec<ClickModifier> {
        let mut out = mods.to_vec();
        out.sort();
        out.dedup();
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pos {
    pub x: i32,
    pub y: i32,
}

impl From<Pos> for Point {
    fn from(p: Pos) -> Self {
        Point::new(p.x, p.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl From<Region> for Rect {
    fn from(r: Region) -> Self {
        Rect::new(r.x, r.y, r.w, r.h)
    }
}

pub const DEFAULT_DRAG_STEPS: u32 = 20;
pub const DEFAULT_DRAG_MS: u64 = 300;

fn default_steps() -> u32 {
    DEFAULT_DRAG_STEPS
}

fn default_drag_ms() -> u64 {
    DEFAULT_DRAG_MS
}

pub const DEFAULT_TYPE_INTERVAL_MS: u64 = 20;
pub const MAX_TYPE_INTERVAL_MS: u64 = 1000;
pub const DEFAULT_SHOT_SCALE: f64 = 1.0;

fn default_scale() -> f64 {
    DEFAULT_SHOT_SCALE
}

/// 撮る対象のウィンドウ (D-053)。`focus` と同じ探し方 (実行ファイル名の正規化、題名の部分一致、前面に近いもの。ポップアップらしい窓は後に回す。D-143)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowTarget {
    /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)
    pub process: String,
    /// 題名に含む文字列 (大文字小文字を無視)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hwnd: Option<u64>,
}

/// `hwnd` が 0 のときの形の検査の文 (D-180)。操作の名前 (と `window.`) を頭に付けて使う
const HWND_ZERO_ISSUE: &str = "hwnd は 1 以上 (windows の hwnd)";

/// `resize` の幅と高さの上限 (D-150)。論理の指定は物理に換算した後もこれ以下。SetWindowPos の int で桁あふれしない
pub const RESIZE_MAX: u32 = 16384;

/// `clipboard` の文の文字数 (Rust の `char` の数) の上限 (D-157)。巨大な割り当てを防ぐ
pub const CLIPBOARD_MAX_CHARS: usize = 65536;

/// `resize` の大きさの基準 (D-150)。`client` は中身 (client area)、`frame` は DWM の見えている枠
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeArea {
    #[default]
    Client,
    Frame,
}

impl ResizeArea {
    pub fn as_str(self) -> &'static str {
        match self {
            ResizeArea::Client => "client",
            ResizeArea::Frame => "frame",
        }
    }
}

fn default_type_interval() -> u64 {
    DEFAULT_TYPE_INTERVAL_MS
}

/// `key` の `interval_ms` の既定 (D-168)。`plan::KEY_SETTLE_MS` と同じ値だが、意味が違う (回と回の間の待ち)。
/// `key_repeat` の `interval_ms` (押下の前の待ち) も同じ値を使う (下の 2 つの上限も同じ。D-256)
pub const DEFAULT_KEY_INTERVAL_MS: u64 = 50;
/// `key` の `repeat` の上限 (D-168)
pub const MAX_KEY_REPEAT: u32 = 100;
/// `key` の `interval_ms` の上限 (D-168。`type` の `interval_ms` とそろえる)
pub const MAX_KEY_INTERVAL_MS: u64 = 1000;
/// `key_down` で同時に押したままにできるキーの数の上限 (D-189)。要る場面 (Enter を押したまま字) の 1 キーに
/// 余裕を持たせた推定の値
pub const MAX_HELD_KEYS: usize = 4;
/// `flash` の `count` の上限 (D-264)。点滅は実行の後も OS が続け、途中で止める口が無いので、短い時間に収める
pub const FLASH_COUNT_MAX: u32 = 10;
/// `flash` の `interval_ms` の下限 (D-264)。速すぎる点滅を避ける
pub const FLASH_INTERVAL_MIN_MS: u32 = 100;
/// `flash` の `interval_ms` の上限 (D-264)
pub const FLASH_INTERVAL_MAX_MS: u32 = 1000;
/// `flash` の `interval_ms` を省いたときの値 (D-264)。OS の既定 (0) はカーソルの点滅の速さで、利用者の設定で変わるので使わない
pub const FLASH_INTERVAL_DEFAULT_MS: u32 = 500;

fn default_key_repeat() -> u32 {
    1
}

fn is_default_key_repeat(n: &u32) -> bool {
    *n == default_key_repeat()
}

fn default_key_interval() -> u64 {
    DEFAULT_KEY_INTERVAL_MS
}

fn is_default_key_interval(ms: &u64) -> bool {
    *ms == DEFAULT_KEY_INTERVAL_MS
}

/// `click` の `hold_ms` が既定 (0) か (D-181。0 なら出力に出さない)
fn is_zero_ms(ms: &u64) -> bool {
    *ms == 0
}

/// `wait_for` の `timeout_ms` の既定 (D-068)。起動や描画の待ちに足り、MCP のクライアントの制限時間にも収まる
pub const DEFAULT_WAIT_FOR_TIMEOUT_MS: u64 = 10_000;
/// `wait_for` の `trace` の語の個数の上限 (D-169)
pub const MAX_TRACE_NAMES: usize = 8;
/// `wait_for` の `trace` の語 1 つの文字数 (char) の上限 (D-169)
pub const MAX_TRACE_NAME_CHARS: usize = 100;

fn default_wait_for_timeout() -> u64 {
    DEFAULT_WAIT_FOR_TIMEOUT_MS
}

/// `end_session` の `timeout_ms` の既定 (D-252)。OS の目安は 1 つの返事に 5 秒で、問い合わせと知らせの 2 回ぶん
pub const DEFAULT_END_SESSION_TIMEOUT_MS: u64 = 10_000;

fn default_end_session_timeout() -> u64 {
    DEFAULT_END_SESSION_TIMEOUT_MS
}

/// 画面の待ち (`wait_stable` と screenshot の settle) の `stable_ms` の既定 (D-081)。一手ずつの settle の既定と同じ長さ
pub const DEFAULT_STABLE_MS: u64 = 300;
/// 画面の待ちの `stable_ms` の下限 (D-081)。撮る間隔 (100 ms) より短い静けさは確かめられない
pub const MIN_STABLE_MS: u64 = 100;
/// 画面の待ちの `stable_ms` の上限 (D-081)
pub const MAX_STABLE_MS: u64 = 60_000;
/// `wait_change` の `threshold` の既定 (D-081)。基準と比べるので、キャレットの点滅 1 回では満たさない
pub const DEFAULT_CHANGE_THRESHOLD: f64 = 0.001;

/// screenshot の settle の `timeout_ms` の既定 (D-081)。落ち着かなくても最後の画像で撮る上限
pub const DEFAULT_SETTLE_TIMEOUT_MS: u64 = 3000;

fn default_stable_ms() -> u64 {
    DEFAULT_STABLE_MS
}

fn default_settle_timeout() -> u64 {
    DEFAULT_SETTLE_TIMEOUT_MS
}

/// screenshot の撮る前の落ち着きの待ち (D-081)。`wait_stable` と同じ判定で待ち、落ち着いたときか時間切れのときの
/// 最後のフレームを保存する (時間切れでも失敗にしない)。一手ずつの `settle_ms: "auto"` はこれを既定値で付ける
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settle {
    /// 静けさが続く長さ (既定 300、100 以上 60000 以下)
    #[serde(default = "default_stable_ms")]
    pub stable_ms: u64,
    /// 変わった点の割合の許容 (0 以上 1 未満。既定 0)
    #[serde(default)]
    pub threshold: f64,
    /// 待つ上限 (既定 3000、`stable_ms` 以上 600000 以下)
    #[serde(default = "default_settle_timeout")]
    pub timeout_ms: u64,
}

impl Default for Settle {
    fn default() -> Self {
        Settle {
            stable_ms: DEFAULT_STABLE_MS,
            threshold: 0.0,
            timeout_ms: DEFAULT_SETTLE_TIMEOUT_MS,
        }
    }
}

fn default_change_threshold() -> f64 {
    DEFAULT_CHANGE_THRESHOLD
}

/// `wait_for` の要素の絞り込み (D-068)。`name` は部分一致 (大文字小文字を無視)、`type` は種類の名前
/// (`elements::parse_control_type` で正規化)、`name_exact` は名前の完全一致 (大文字小文字を区別。`name` とは AND。
/// D-195)。name・name_exact・type のどれかは要る
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 名前の完全一致 (大文字小文字を区別。切る前の名前と比べる。D-195)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_exact: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub control_type: Option<String>,
}

impl ElementFilter {
    /// 要素の問い合わせに直す。種類の名前は正規の名前にする (知らない名前は `shape_issue` が先に断る)
    pub fn to_query(&self, limit: usize) -> ElementQuery {
        ElementQuery {
            name: self.name.clone(),
            name_exact: self.name_exact.clone(),
            control_type: self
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
        }
    }

    /// 失敗の message に書く条件 (書いた欄だけ)
    pub(crate) fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(n) = &self.name {
            parts.push(format!("name={n:?}"));
        }
        if let Some(x) = &self.name_exact {
            parts.push(format!("name_exact={x:?}"));
        }
        if let Some(t) = &self.control_type {
            parts.push(format!("type={t:?}"));
        }
        format!("element={{{}}}", parts.join(", "))
    }
}

/// `scroll` の `until` (D-255): 名指しの窓の、条件に合う要素のどれかが見えるまで回す。窓の探し方と `element` の欄は
/// `wait_for` と同じで、`element` は要る
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScrollUntil {
    /// 実行ファイル名 (`focus` と同じ探し方)
    pub process: String,
    /// 題名に含む文字列 (大文字小文字を無視)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hwnd: Option<u64>,
    pub element: ElementFilter,
    /// 見えるまでの時間の上限 (既定 10000、最大 600000)。0 なら最初の読みだけで決める
    #[serde(default = "default_wait_for_timeout")]
    pub timeout_ms: u64,
}

/// 操作列の `find` の要素の絞り込み (D-254)。欄の意味は道具の `find` の引数と同じで、書いた欄は AND。`wait_for` の
/// `ElementFilter` と違い、`automation_id` と `focused` があり、1 つも書かなくてよい (絞らない)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindFilter {
    /// 名前の部分一致 (大文字小文字を無視)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 名前の完全一致 (大文字小文字を区別。切る前の名前と比べる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_exact: Option<String>,
    /// 種類の名前 (`elements::parse_control_type` で正規化)
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub control_type: Option<String>,
    /// automation_id の完全一致 (大文字小文字を区別)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    /// キーボードのフォーカスを持つ要素だけ
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub focused: bool,
}

impl FindFilter {
    /// 要素の問い合わせに直す。種類の名前は正規の名前にする (知らない名前は `shape_issue` が先に断る)
    pub fn to_query(&self, limit: usize) -> ElementQuery {
        ElementQuery {
            name: self.name.clone(),
            name_exact: self.name_exact.clone(),
            control_type: self
                .control_type
                .as_deref()
                .and_then(parse_control_type)
                .map(str::to_string),
            automation_id: self.automation_id.clone(),
            focused: self.focused,
            limit,
            with_text: false,
            name_any: Vec::new(),
            names_only: false,
        }
    }
}

/// `find` の `limit` の既定 (道具の `find` と同じ `FIND_LIMIT_DEFAULT`)
fn default_find_limit() -> u32 {
    FIND_LIMIT_DEFAULT as u32
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Click {
        x: i32,
        y: i32,
        #[serde(default)]
        button: Button,
        /// 押したままクリックする修飾キー (D-137)。空なら修飾なし
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<ClickModifier>,
        /// 押してから離すまで待つミリ秒 (D-181。0〜`MAX_CLICK_HOLD_MS`)。0 は押して離すまでを 1 つの束で
        /// 送る (今までどおり)。0 なら出力に出さない
        #[serde(default, skip_serializing_if = "is_zero_ms")]
        hold_ms: u64,
    },
    DoubleClick {
        x: i32,
        y: i32,
        #[serde(default)]
        button: Button,
        /// 押したままクリックする修飾キー (D-137)。2 回のクリックの間も押したまま
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<ClickModifier>,
    },
    Drag {
        from: Pos,
        to: Pos,
        #[serde(default)]
        button: Button,
        /// 始点と終点の間の補間の回数
        #[serde(default = "default_steps")]
        steps: u32,
        /// ドラッグ全体にかける時間
        #[serde(default = "default_drag_ms")]
        duration_ms: u64,
        /// 終点で離す直前に、前面の窓へ送るキー 1 組 (`key` の `keys` と同じ書き方。例 `esc`。Alt を含む組は書けない。
        /// D-239)。無ければ出力に出さない
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keys_before_release: Option<String>,
    },
    Move {
        x: i32,
        y: i32,
    },
    Scroll {
        /// 指定すると、先にその座標へ移動する
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        /// 正で上 (奥) または右。1 で 1 ノッチ (WHEEL_DELTA = 120)
        clicks: i32,
        #[serde(default)]
        horizontal: bool,
        /// 要素が見えるまで 1 ノッチずつ回して止める (D-255)。`clicks` の符号が向き、絶対値が上限のノッチ数。
        /// 無ければ出力に出さない
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<ScrollUntil>,
    },
    Type {
        text: String,
        /// 文字と文字の間の待ち (ミリ秒)。受け手が追いつけずに文字を落とさないよう、既定で間を空ける (D-040)
        #[serde(default = "default_type_interval")]
        interval_ms: u64,
    },
    /// 同じ組み合わせを `repeat` 回送り、回と回の間に `interval_ms` 待つ (D-168)
    Key {
        keys: String,
        /// 送る回数 (1〜100。既定 1)。1 なら出力に出さない
        #[serde(
            default = "default_key_repeat",
            skip_serializing_if = "is_default_key_repeat"
        )]
        repeat: u32,
        /// 回と回の間の待ち (ミリ秒。0〜1000。既定 50)。既定なら出力に出さない
        #[serde(
            default = "default_key_interval",
            skip_serializing_if = "is_default_key_interval"
        )]
        interval_ms: u64,
    },
    /// キーを押したままにする (D-189)。`keys` は修飾キーを含まない 1 キー。同じ run の `key_up` で離す
    /// (run の終わり・失敗・停止でも実行器の後始末が離す)。操作の種類 (許可の名前) は `key`
    KeyDown {
        keys: String,
    },
    /// `key_down` で押したままのキーの押下だけを、離さずに `repeat` 回重ねて送る (D-256)。受け手に、押しっぱなしの
    /// 自動の繰り返しとして届けるため。`keys` は修飾キーを含まない 1 キー。操作の種類 (許可の名前) は `key`
    KeyRepeat {
        keys: String,
        /// 送る押下の数 (1〜100。既定 1)。1 なら出力に出さない
        #[serde(
            default = "default_key_repeat",
            skip_serializing_if = "is_default_key_repeat"
        )]
        repeat: u32,
        /// それぞれの押下の前の待ち (ミリ秒。0〜1000。既定 50)。既定なら出力に出さない
        #[serde(
            default = "default_key_interval",
            skip_serializing_if = "is_default_key_interval"
        )]
        interval_ms: u64,
    },
    /// `key_down` で押したままのキーを離す (D-189)。操作の種類 (許可の名前) は `key`
    KeyUp {
        keys: String,
    },
    Wait {
        ms: u64,
    },
    Screenshot {
        path: String,
        /// 撮る矩形 (画面の座標)。`window` と一緒なら窓の中の撮る範囲で、窓に収まらなければ 12 (D-178)。
        /// 両方省略すると仮想デスクトップ全体
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Region>,
        /// 撮る対象のウィンドウ (D-053)。矩形は撮る直前に `focus` と同じ探し方で解く
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<WindowTarget>,
        /// 保存する画像の縮尺 (0 より大きく 1 以下、または 2〜16 の整数 (最近傍で拡大。D-170)。既定 1)。
        /// 画像の点 (px, py) は画面の (x + px / scale, y + py / scale)
        #[serde(default = "default_scale")]
        scale: f64,
        /// 長辺の上限 (1 以上、物理ピクセル)。縮尺は scale と max_edge / 長辺 の小さい方 (D-072)。
        /// 拡大 (scale が 2 以上) は、長辺が max_edge (無ければ 4096。大きい値も 4096 まで) を超えない整数倍に落ちる。
        /// 元の長辺が既にそれを超えるなら拡大しない (D-170)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_edge: Option<u32>,
        /// 撮る前に画面が落ち着くのを待つ (D-081)。省略すると待たずに撮る
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settle: Option<Settle>,
    },
    /// 許可されたアプリのウィンドウを前面にする (D-050)。`SetForegroundWindow` を 1 回呼ぶだけで、最小化は復元しない
    /// (最小化の窓は `restore` で戻してから focus する。D-182)
    Focus {
        /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)。省略すると、そのプロセスの最前のウィンドウ
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 許可されたアプリのウィンドウに `WM_CLOSE` を置いて閉じる (D-062)。前面は変えず、入力も送らない。
    /// 閉じるか (保存の確認を出すか) は相手のアプリが決める
    Close {
        /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)。取り違えを防ぐため必須
        title: String,
        /// `windows` の hwnd。process と title にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 対象のウィンドウ、その要素、要素の文字列が出る (`absent` なら消える) まで待つ (D-068)。読むだけで何も送らない。
    /// 条件は一番細かい指定で決まる (text > element > window)。`absent` はその否定。
    /// 250 ms ごとに確かめ、`timeout_ms` のうちに満たされなければ終了コード 15
    WaitFor {
        /// 実行ファイル名 (`focus` と同じ探し方)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        /// 要素の絞り込み。`text` があればその絞り込みの中で文字列を読む
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element: Option<ElementFilter>,
        /// 要素の文字列に含む文字列 (改行は LF にそろえて部分一致。大文字小文字を区別)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// true なら「無くなるまで」待つ
        #[serde(default)]
        absent: bool,
        /// true なら対象の窓が前面になるまで (absent なら前面でなくなるまで) 待つ。element / text と一緒に使えない。
        /// 待つ間は人のマウスで止めない (D-167)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        foreground: bool,
        /// `foreground: true` に重ねると、対象の窓か、ai-cu を起動した側 (端末) のどちらかが前面になれば満たす。
        /// どちらだったかは結果の `waited[].front` (`target` / `host`)。`foreground` が要り、`absent` とは組めない (D-199)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        or_host: bool,
        /// 待つ間、名前がどれかを含む (大文字小文字を無視) 要素の名前の移り変わりを時刻つきで記録する
        /// (1〜8 個、各 1〜100 文字)。省略すると記録しない (D-169)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<Vec<String>>,
        /// true なら終わりの条件なしで `timeout_ms` まで `trace` を記録し、成功で返す。`trace` が要り、
        /// element / text / absent / foreground とは組めない (D-211)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        observe: bool,
        /// 待つ上限 (既定 10000、最大 600000)。0 は 1 回だけ確かめる。`observe` なら記録する長さ
        #[serde(default = "default_wait_for_timeout")]
        timeout_ms: u64,
    },
    /// 対象のウィンドウの要素を探し、一覧を結果の `found[]` に返す (D-254)。読むだけで何も送らない。合う要素が無くても
    /// 成功。許可は撮影 (`kind` が `Screenshot`)。直前の入力の反映は待たない
    Find {
        /// 実行ファイル名 (`focus` と同じ探し方)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        /// 要素の絞り込み。省略と `{}` は絞らない
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element: Option<FindFilter>,
        /// 返す要素の上限 (既定 `FIND_LIMIT_DEFAULT`、1 以上 `FIND_LIMIT_MAX` 以下)。同じ run の合計の上限
        /// (`run::MAX_FOUND_ELEMENTS_PER_RUN`) も掛かる
        #[serde(default = "default_find_limit")]
        limit: u32,
    },
    /// 画面が落ち着くまで待つ (D-081)。直前のフレームとの差が `threshold` 以下の比較が `stable_ms` 以上続けば満たす。
    /// 撮る対象は `screenshot` と同じ (`region` / `window`。両方省略は全画面)。100 ms ごとに撮り、時間切れは 15
    WaitStable {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Region>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<WindowTarget>,
        /// 静けさが続く長さ (既定 300、100 以上 60000 以下)
        #[serde(default = "default_stable_ms")]
        stable_ms: u64,
        /// 変わった点の割合の許容 (0 以上 1 未満。既定 0)
        #[serde(default)]
        threshold: f64,
        /// 待つ上限 (既定 10000、`stable_ms` 以上 600000 以下)
        #[serde(default = "default_wait_for_timeout")]
        timeout_ms: u64,
    },
    /// 画面が変わるまで待つ (D-081)。待ち始めの最初のフレーム (基準) との差が `threshold` を超えれば満たす。
    /// 撮る対象は `screenshot` と同じ。100 ms ごとに撮り、時間切れは 15
    WaitChange {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Region>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<WindowTarget>,
        /// 変わった点の割合の下限 (これを超えたら変わった。0 以上 1 未満。既定 0.001)
        #[serde(default = "default_change_threshold")]
        threshold: f64,
        /// 待つ上限 (既定 10000、1 以上 600000 以下)
        #[serde(default = "default_wait_for_timeout")]
        timeout_ms: u64,
    },
    /// 許可されたアプリのウィンドウの大きさを変える (D-150)。左上は動かさず、前面も Z 順も変えず、入力も送らない。
    /// 最小化・最大化の窓は断る (復元しない)
    Resize {
        /// 実行ファイル名 (`focus` と同じ探し方)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)。省略すると、そのプロセスの最前のウィンドウ
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        /// 幅 (1 以上 16384 以下)。`logical` なら論理の値
        width: u32,
        /// 高さ (1 以上 16384 以下)。`logical` なら論理の値
        height: u32,
        /// true なら論理の大きさ (窓が載っている画面の有効 DPI / 96 で物理に換算する)。既定は物理
        #[serde(default)]
        logical: bool,
        /// 大きさの基準 (既定 `client` = 中身、`frame` = 見えている枠)
        #[serde(default)]
        area: ResizeArea,
    },
    /// クリップボードに文字を置く (D-157)。`CF_UNICODETEXT` で、改行は CRLF にそろえ、Win+V の履歴とクラウドの同期から
    /// 外す印を付ける。入力は送らず、前面も Z 順も変えない。元の中身は戻さない
    Clipboard {
        /// 置く文 (1 以上 `CLIPBOARD_MAX_CHARS` 以下の文字。改行とタブ以外の制御文字は使えない)
        text: String,
    },
    /// 許可されたアプリのウィンドウを最小化する (D-182)。入力は送らない。対象 (か対象が開いたダイアログ) が前面なら
    /// 人の最小化のボタンと同じく次の窓が前面になり、そうでなければ前面を動かさない。もう最小化なら何もしない
    Minimize {
        /// 実行ファイル名 (`focus` と同じ探し方)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)。省略すると、そのプロセスの最前のウィンドウ
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 最小化された許可のアプリのウィンドウを、前面を変えずに戻す (`SW_SHOWNOACTIVATE`。D-182)。入力は送らない。
    /// 前面が ai-cu を起動した側か対象と同じプロセスの窓のときだけ戻す (そうでなければ 7 `front_elsewhere`。
    /// 自分の `minimize` で前面が移っただけなら断らない。D-230)。
    /// 最小化でなければ何もしない (最大化は解かない)。前面にするのは続く `focus`
    Restore {
        /// 実行ファイル名 (`focus` と同じ探し方。合う窓のうち最小化の窓を先に選ぶ)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)。省略すると、そのプロセスの最小化の窓 (無ければ最前のウィンドウ)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
    },
    /// 名指しの窓を持つプロセスの最上位の窓すべてに、Windows のサインアウトと同じ知らせ (`WM_QUERYENDSESSION`、
    /// `WM_ENDSESSION`) を送る (D-252)。入力は送らず、前面も変えない。終わるか (保存するか) は相手のアプリが決め、
    /// 強制終了はしない。操作列だけの操作で、一手ずつのサブコマンドと MCP の道具は無い
    EndSession {
        /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)。`hwnd` の取り違えの歯止め
        process: String,
        /// `windows` か、`include_hidden` の `hidden_windows` の hwnd (必須)。process にも合う窓だけに解く
        hwnd: u64,
        /// true なら、問い合わせの後に「終わらない」を伝える (サインアウトが取り消されたときの動きを確かめる)
        #[serde(default)]
        cancel: bool,
        /// 問い合わせ、知らせ、プロセスの終わりを待つ長さの合計の上限 (既定 10000、1 以上 600000 以下)
        #[serde(default = "default_end_session_timeout")]
        timeout_ms: u64,
    },
    /// 名指しの窓を前面にしないまま、その中の点へ左の押下と離しのメッセージを 1 組だけ置く (D-260)。本物の入力ではないので
    /// マウスは動かず、効いたかは分からない。操作列だけの操作で、一手ずつのサブコマンドと MCP の道具は無い
    BackgroundClick {
        /// 実行ファイル名 (例 `notepad.exe`。大文字小文字と `.exe` の有無は問わない)。`hwnd` の取り違えの歯止め
        process: String,
        /// `windows` の hwnd (必須)。process にも合う窓だけに解く
        hwnd: u64,
        /// 画面の物理ピクセル (`click` と同じ)
        x: i32,
        y: i32,
    },
    /// 許可されたアプリの窓の題名の帯とタスクバーのボタンを、決めた回数だけ点滅させる (`FlashWindowEx`。D-264)。入力は送らず、
    /// 前面も変えない。終わりを待たずに次へ進む。操作列だけの操作で、一手ずつのサブコマンドと MCP の道具は無い
    Flash {
        /// 実行ファイル名 (`focus` と同じ探し方)
        process: String,
        /// 題名に含む文字列 (大文字小文字を無視)。省略すると、そのプロセスの最前のウィンドウ
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `windows` の hwnd。process (と title) にも合う窓だけに解く (D-180)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hwnd: Option<u64>,
        /// 点滅の回数 (1 以上 `FLASH_COUNT_MAX` 以下)
        count: u32,
        /// 点滅の速さ (ミリ秒)。省略すると `FLASH_INTERVAL_DEFAULT_MS`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interval_ms: Option<u32>,
    },
}

/// 操作の種類。設定の `actions` リストで使う名前 (D-028)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActionKind {
    Click,
    DoubleClick,
    Drag,
    Move,
    Scroll,
    Type,
    Key,
    Wait,
    Screenshot,
    Focus,
    Close,
    WaitFor,
    WaitStable,
    WaitChange,
    Resize,
    Clipboard,
    Minimize,
    Restore,
    EndSession,
    BackgroundClick,
    Flash,
}

impl ActionKind {
    pub const ALL: [ActionKind; 21] = [
        ActionKind::Click,
        ActionKind::DoubleClick,
        ActionKind::Drag,
        ActionKind::Move,
        ActionKind::Scroll,
        ActionKind::Type,
        ActionKind::Key,
        ActionKind::Wait,
        ActionKind::Screenshot,
        ActionKind::Focus,
        ActionKind::Close,
        ActionKind::WaitFor,
        ActionKind::WaitStable,
        ActionKind::WaitChange,
        ActionKind::Resize,
        ActionKind::Clipboard,
        ActionKind::Minimize,
        ActionKind::Restore,
        ActionKind::EndSession,
        ActionKind::BackgroundClick,
        ActionKind::Flash,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ActionKind::Click => "click",
            ActionKind::DoubleClick => "double_click",
            ActionKind::Drag => "drag",
            ActionKind::Move => "move",
            ActionKind::Scroll => "scroll",
            ActionKind::Type => "type",
            ActionKind::Key => "key",
            ActionKind::Wait => "wait",
            ActionKind::Screenshot => "screenshot",
            ActionKind::Focus => "focus",
            ActionKind::Close => "close",
            ActionKind::WaitFor => "wait_for",
            ActionKind::WaitStable => "wait_stable",
            ActionKind::WaitChange => "wait_change",
            ActionKind::Resize => "resize",
            ActionKind::Clipboard => "clipboard",
            ActionKind::Minimize => "minimize",
            ActionKind::Restore => "restore",
            ActionKind::EndSession => "end_session",
            ActionKind::BackgroundClick => "background_click",
            ActionKind::Flash => "flash",
        }
    }

    /// 大文字小文字と `-` / `_` の違いを無視して解析する。
    pub fn parse(s: &str) -> Option<ActionKind> {
        let norm = s.trim().to_ascii_lowercase().replace('-', "_");
        let norm = if norm == "doubleclick" || norm == "dblclick" {
            "double_click".to_string()
        } else {
            norm
        };
        ActionKind::ALL.into_iter().find(|k| k.name() == norm)
    }

    /// 本物のマウスかキーボードを動かすか (`focus` は前面を変え、`close` はウィンドウを閉じ、`resize` は窓の大きさを
    /// 変え、`minimize` は窓を最小化し、`restore` は最小化を戻し、`clipboard` はクリップボードを書き換え、`end_session` は
    /// アプリにサインアウトの知らせを送り、`background_click` は窓に押下のメッセージを置き、`flash` は窓を点滅させるが、入力は送らない。`wait_for` は読むだけ。`wait_stable` と `wait_change` は撮るだけ)。
    /// 種類を足したときに黙って真にも偽にもならないよう、網羅の match で書く (D-226)
    pub fn is_input(self) -> bool {
        match self {
            ActionKind::Click
            | ActionKind::DoubleClick
            | ActionKind::Drag
            | ActionKind::Move
            | ActionKind::Scroll
            | ActionKind::Type
            | ActionKind::Key => true,
            ActionKind::Wait
            | ActionKind::Screenshot
            | ActionKind::Focus
            | ActionKind::Close
            | ActionKind::Resize
            | ActionKind::Minimize
            | ActionKind::Restore
            | ActionKind::EndSession
            | ActionKind::BackgroundClick
            | ActionKind::Flash
            | ActionKind::Clipboard
            | ActionKind::WaitFor
            | ActionKind::WaitStable
            | ActionKind::WaitChange => false,
        }
    }
}

impl Action {
    /// 操作の種類 (設定の `actions` で使う名前)。`key_down` / `key_up` (D-189) と `key_repeat` (D-256) は `key`、
    /// `find` は `screenshot` (D-254) に数える
    pub fn kind(&self) -> ActionKind {
        match self {
            Action::Click { .. } => ActionKind::Click,
            Action::DoubleClick { .. } => ActionKind::DoubleClick,
            Action::Drag { .. } => ActionKind::Drag,
            Action::Move { .. } => ActionKind::Move,
            Action::Scroll { .. } => ActionKind::Scroll,
            Action::Type { .. } => ActionKind::Type,
            // 押したまま (D-189。利用者の決定) と押下の繰り返し (D-256) も許可の名前は key に数える
            Action::Key { .. }
            | Action::KeyDown { .. }
            | Action::KeyRepeat { .. }
            | Action::KeyUp { .. } => ActionKind::Key,
            Action::Wait { .. } => ActionKind::Wait,
            // 要素を読む find も、許可は撮影だけ (道具の find と同じ。利用者の決定。D-254)
            Action::Screenshot { .. } | Action::Find { .. } => ActionKind::Screenshot,
            Action::Focus { .. } => ActionKind::Focus,
            Action::Close { .. } => ActionKind::Close,
            Action::WaitFor { .. } => ActionKind::WaitFor,
            Action::WaitStable { .. } => ActionKind::WaitStable,
            Action::WaitChange { .. } => ActionKind::WaitChange,
            Action::Resize { .. } => ActionKind::Resize,
            Action::Clipboard { .. } => ActionKind::Clipboard,
            Action::Minimize { .. } => ActionKind::Minimize,
            Action::Restore { .. } => ActionKind::Restore,
            Action::EndSession { .. } => ActionKind::EndSession,
            Action::BackgroundClick { .. } => ActionKind::BackgroundClick,
            Action::Flash { .. } => ActionKind::Flash,
        }
    }

    /// 操作列の JSON の型の名前 (`type`)。押したまま (D-189、D-256) は許可の名前 (`kind`) が key なので、
    /// `key_down` / `key_repeat` / `key_up` を、`find` (D-254) は許可の名前が screenshot なので `find` を返す。他は `kind().name()` と同じ
    pub fn type_name(&self) -> &'static str {
        match self {
            Action::KeyDown { .. } => "key_down",
            Action::KeyRepeat { .. } => "key_repeat",
            Action::KeyUp { .. } => "key_up",
            Action::Find { .. } => "find",
            other => other.kind().name(),
        }
    }

    /// マウスが触れる点 (ドラッグは始点と終点。補間の点は直線上なので、領域の判定は計画側で全点を見る)。
    /// `background_click` はマウスを動かさないので返さない (点の検証は `validate` が足す。D-260)
    pub fn mouse_points(&self) -> Vec<Point> {
        match self {
            Action::Click { x, y, .. }
            | Action::DoubleClick { x, y, .. }
            | Action::Move { x, y } => {
                vec![Point::new(*x, *y)]
            }
            Action::Drag { from, to, .. } => vec![(*from).into(), (*to).into()],
            Action::Scroll {
                x: Some(x),
                y: Some(y),
                ..
            } => vec![Point::new(*x, *y)],
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptError {
    /// JSON として読めない、または書式に合わない (未知のフィールドや種類を含む)
    Parse(String),
    /// 版が未知
    Version(u32),
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScriptError::Parse(m) => write!(f, "操作列の JSON を読めない: {m}"),
            ScriptError::Version(v) => {
                write!(
                    f,
                    "操作列の version {v} は未対応 (対応しているのは {SCRIPT_VERSION})"
                )
            }
        }
    }
}

impl Script {
    pub fn from_json(text: &str) -> Result<Script, ScriptError> {
        // 版を先に見る。版が違うと他のフィールドの意味も違いうるので、書式エラーより版エラーを優先する
        let raw: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| ScriptError::Parse(e.to_string()))?;
        match raw.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v == u64::from(SCRIPT_VERSION) => {}
            Some(v) => return Err(ScriptError::Version(u32::try_from(v).unwrap_or(u32::MAX))),
            None => return Err(ScriptError::Parse("version (数値) が必要".into())),
        }
        serde_json::from_value(raw).map_err(|e| ScriptError::Parse(e.to_string()))
    }
}

/// 設定に依存しない、個々の操作の形の検査。問題があれば説明を返す。
pub fn shape_issue(action: &Action) -> Option<String> {
    match action {
        Action::Click { hold_ms, .. } if *hold_ms > MAX_CLICK_HOLD_MS => {
            Some(format!("click の hold_ms は {MAX_CLICK_HOLD_MS} 以下"))
        }
        Action::Click { modifiers, .. } | Action::DoubleClick { modifiers, .. } => {
            click_modifiers_issue(action.kind().name(), modifiers)
        }
        Action::Drag {
            steps,
            duration_ms,
            keys_before_release,
            ..
        } => {
            if *steps == 0 || *steps > MAX_DRAG_STEPS {
                return Some(format!("drag の steps は 1 から {MAX_DRAG_STEPS}"));
            }
            if *duration_ms > MAX_DRAG_DURATION_MS {
                return Some(format!(
                    "drag の duration_ms は {MAX_DRAG_DURATION_MS} 以下"
                ));
            }
            // 離す直前のキー (D-239)。Alt は、押したままの間の key と同じ理由で断る (D-189)
            match keys_before_release.as_deref().map(str::parse::<KeyCombo>) {
                Some(Err(m)) => Some(format!("drag の keys_before_release: {m}")),
                Some(Ok(combo)) if combo.has(Modifier::Alt) => Some(
                    "drag の keys_before_release に Alt を含む組は書けない (ボタンを押したまま前面やメニューに移りうる)"
                        .into(),
                ),
                _ => None,
            }
        }
        Action::Scroll {
            x,
            y,
            clicks,
            until,
            ..
        } => {
            if x.is_some() != y.is_some() {
                return Some("scroll の x と y は両方指定するか、両方省略する".into());
            }
            // abs() は i32::MIN で溢れる (release では負のまま返り検査を抜ける)
            if *clicks == 0 || clicks.unsigned_abs() > MAX_SCROLL_CLICKS.unsigned_abs() {
                return Some(format!(
                    "scroll の clicks は 0 以外で、絶対値 {MAX_SCROLL_CLICKS} 以下"
                ));
            }
            until.as_ref().and_then(scroll_until_issue)
        }
        Action::Type { text, .. } if text.is_empty() => Some("type の text が空".into()),
        Action::Type { interval_ms, .. } if *interval_ms > MAX_TYPE_INTERVAL_MS => Some(format!(
            "type の interval_ms は {MAX_TYPE_INTERVAL_MS} 以下"
        )),
        Action::Type { text, .. } if text.chars().any(forbidden_control) => {
            Some("type の text に改行とタブ以外の制御文字は使えない".into())
        }
        Action::Key {
            keys,
            repeat,
            interval_ms,
        } => match keys.parse::<KeyCombo>() {
            Err(m) => Some(m),
            Ok(_) => key_repeat_issue(action.type_name(), *repeat, *interval_ms),
        },
        Action::KeyDown { keys } | Action::KeyUp { keys } => held_key_issue(keys),
        Action::KeyRepeat {
            keys,
            repeat,
            interval_ms,
        } => held_key_issue(keys)
            .or_else(|| key_repeat_issue(action.type_name(), *repeat, *interval_ms)),
        Action::Wait { ms } if *ms > MAX_SINGLE_WAIT_MS => {
            Some(format!("wait の ms は {MAX_SINGLE_WAIT_MS} 以下"))
        }
        Action::Screenshot {
            path,
            region,
            window,
            scale,
            max_edge,
            settle,
        } => {
            if path.trim().is_empty() {
                return Some("screenshot の path が空".into());
            }
            if let Some(m) = capture_target_issue("screenshot", region.as_ref(), window.as_ref()) {
                return Some(m);
            }
            if let Some(m) = crate::image::scale_issue(*scale) {
                return Some(format!("screenshot の {m}"));
            }
            if *max_edge == Some(0) {
                return Some("screenshot の max_edge は 1 以上".into());
            }
            settle.as_ref().and_then(|s| {
                screen_wait_issue(
                    "screenshot の settle",
                    Some(s.stable_ms),
                    s.threshold,
                    s.timeout_ms,
                )
            })
        }
        Action::Focus {
            process,
            title,
            hwnd,
        } => {
            if process_name_is_empty(process) {
                return Some(format!("focus の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                return Some("focus の title は省略するか、空でない文字列にする".into());
            }
            hwnd_issue("focus", *hwnd)
        }
        Action::Close {
            process,
            title,
            hwnd,
        } => {
            if process_name_is_empty(process) {
                return Some(format!("close の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if title.trim().is_empty() {
                return Some(
                    "close の title が空 (取り違えを防ぐため必須。windows で題名を確かめる)".into(),
                );
            }
            hwnd_issue("close", *hwnd)
        }
        Action::WaitFor {
            process,
            title,
            hwnd,
            element,
            text,
            foreground,
            or_host,
            absent,
            trace,
            observe,
            timeout_ms,
            ..
        } => {
            if let Some(m) = process_issue("wait_for", process) {
                return Some(m);
            }
            if *foreground && (element.is_some() || text.is_some()) {
                return Some(
                    "wait_for の foreground は element / text と一緒に使えない (窓の前面だけを待つ)"
                        .into(),
                );
            }
            // 起動した側の端末が前面でも満たす (D-199)。意味があるのは前面の待ちだけで、absent との組は読み違えやすい
            if *or_host && !*foreground {
                return Some("wait_for の or_host は foreground: true と一緒に使う".into());
            }
            if *or_host && *absent {
                return Some("wait_for の or_host は absent と一緒に使えない".into());
            }
            // 時間まで記録するだけの待ち (D-211)。終わりの条件と両方書くと、どちらで終わったのかが結果から読めない
            if *observe && trace.is_none() {
                return Some(
                    "wait_for の observe は trace と一緒に使う (記録する名前が要る)".into(),
                );
            }
            if *observe && (element.is_some() || text.is_some() || *absent || *foreground) {
                return Some(
                    "wait_for の observe は element / text / absent / foreground と一緒に使えない (終わりの条件なしで timeout_ms まで記録する)"
                        .into(),
                );
            }
            if let Some(m) = title_issue("wait_for", title.as_deref()) {
                return Some(m);
            }
            if let Some(m) = hwnd_issue("wait_for", *hwnd) {
                return Some(m);
            }
            if let Some(m) = element
                .as_ref()
                .and_then(|f| element_filter_issue("wait_for", f))
            {
                return Some(m);
            }
            if text.as_deref().is_some_and(|t| t.is_empty()) {
                return Some("wait_for の text は省略するか、空でない文字列にする".into());
            }
            if let Some(names) = trace {
                if names.is_empty() {
                    return Some("wait_for の trace は 1 個以上 (省略するなら書かない)".into());
                }
                if names.len() > MAX_TRACE_NAMES {
                    return Some(format!("wait_for の trace は {MAX_TRACE_NAMES} 個まで"));
                }
                if names.iter().any(|n| n.trim().is_empty()) {
                    return Some("wait_for の trace に空の文字列がある".into());
                }
                if names
                    .iter()
                    .any(|n| n.chars().count() > MAX_TRACE_NAME_CHARS)
                {
                    return Some(format!(
                        "wait_for の trace の文字列は {MAX_TRACE_NAME_CHARS} 文字まで"
                    ));
                }
            }
            wait_timeout_issue("wait_for", *timeout_ms)
        }
        Action::Find {
            process,
            title,
            hwnd,
            element,
            limit,
        } => {
            if process_name_is_empty(process) {
                return Some(format!("find の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                return Some("find の title は省略するか、空でない文字列にする".into());
            }
            if let Some(m) = hwnd_issue("find", *hwnd) {
                return Some(m);
            }
            // wait_for と違い、欄の無い element も通す (絞らない。D-254)
            if let Some(f) = element {
                if let Some(m) = element_fields_issue(
                    "find",
                    f.name.as_deref(),
                    f.name_exact.as_deref(),
                    f.control_type.as_deref(),
                ) {
                    return Some(m);
                }
                if automation_id_is_empty(f.automation_id.as_deref()) {
                    return Some(
                        "find の element.automation_id は省略するか、空でない文字列にする".into(),
                    );
                }
            }
            if !(1..=FIND_LIMIT_MAX as u32).contains(limit) {
                return Some(format!("find の limit は 1 以上 {FIND_LIMIT_MAX} 以下"));
            }
            None
        }
        Action::WaitStable {
            region,
            window,
            stable_ms,
            threshold,
            timeout_ms,
        } => capture_target_issue("wait_stable", region.as_ref(), window.as_ref()).or_else(|| {
            screen_wait_issue("wait_stable", Some(*stable_ms), *threshold, *timeout_ms)
        }),
        Action::WaitChange {
            region,
            window,
            threshold,
            timeout_ms,
        } => capture_target_issue("wait_change", region.as_ref(), window.as_ref())
            .or_else(|| screen_wait_issue("wait_change", None, *threshold, *timeout_ms)),
        Action::Resize {
            process,
            title,
            hwnd,
            width,
            height,
            ..
        } => {
            if process_name_is_empty(process) {
                return Some(format!("resize の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                return Some("resize の title は省略するか、空でない文字列にする".into());
            }
            if let Some(m) = hwnd_issue("resize", *hwnd) {
                return Some(m);
            }
            if !(1..=RESIZE_MAX).contains(width) || !(1..=RESIZE_MAX).contains(height) {
                return Some(format!(
                    "resize の width と height は 1 以上 {RESIZE_MAX} 以下"
                ));
            }
            None
        }
        Action::Clipboard { text } => {
            if text.is_empty() {
                return Some("clipboard の text は 1 文字以上".into());
            }
            if text.chars().count() > CLIPBOARD_MAX_CHARS {
                return Some(format!(
                    "clipboard の text は {CLIPBOARD_MAX_CHARS} 文字以下"
                ));
            }
            if text.chars().any(forbidden_control) {
                return Some("clipboard の text に改行とタブ以外の制御文字は使えない".into());
            }
            None
        }
        Action::Minimize {
            process,
            title,
            hwnd,
        }
        | Action::Restore {
            process,
            title,
            hwnd,
        } => {
            let name = action.kind().name();
            if process_name_is_empty(process) {
                return Some(format!("{name} の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                return Some(format!(
                    "{name} の title は省略するか、空でない文字列にする"
                ));
            }
            hwnd_issue(name, *hwnd)
        }
        Action::EndSession {
            process,
            hwnd,
            timeout_ms,
            ..
        } => {
            if process_name_is_empty(process) {
                return Some(format!("end_session の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if let Some(m) = hwnd_issue("end_session", Some(*hwnd)) {
                return Some(m);
            }
            if !(1..=MAX_SINGLE_WAIT_MS).contains(timeout_ms) {
                return Some(format!(
                    "end_session の timeout_ms は 1 以上 {MAX_SINGLE_WAIT_MS} 以下"
                ));
            }
            None
        }
        Action::BackgroundClick { process, hwnd, .. } => {
            if process_name_is_empty(process) {
                return Some(format!(
                    "background_click の process が{PROCESS_EMPTY_ISSUE}"
                ));
            }
            hwnd_issue("background_click", Some(*hwnd))
        }
        Action::Flash {
            process,
            title,
            hwnd,
            count,
            interval_ms,
        } => {
            if process_name_is_empty(process) {
                return Some(format!("flash の process が{PROCESS_EMPTY_ISSUE}"));
            }
            if title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                return Some("flash の title は省略するか、空でない文字列にする".into());
            }
            if let Some(m) = hwnd_issue("flash", *hwnd) {
                return Some(m);
            }
            if !(1..=FLASH_COUNT_MAX).contains(count) {
                return Some(format!("flash の count は 1 以上 {FLASH_COUNT_MAX} 以下"));
            }
            if interval_ms
                .is_some_and(|ms| !(FLASH_INTERVAL_MIN_MS..=FLASH_INTERVAL_MAX_MS).contains(&ms))
            {
                return Some(format!(
                    "flash の interval_ms は {FLASH_INTERVAL_MIN_MS} 以上 {FLASH_INTERVAL_MAX_MS} 以下"
                ));
            }
            None
        }
        _ => None,
    }
}

/// 押したままのキーの操作 (`key_down`、`key_repeat`、`key_up`) の `keys` の誤り (D-189、D-256)。
/// 修飾キーそのもの (shift など) は `KeyCombo` の読みが「修飾キー以外のキーが必要」で断る
fn held_key_issue(keys: &str) -> Option<String> {
    match keys.parse::<KeyCombo>() {
        Err(m) => Some(m),
        Ok(combo) if !combo.modifiers.is_empty() => Some(
            "key_down / key_repeat / key_up の keys は修飾キーを含まない 1 キー (例 enter)".into(),
        ),
        Ok(_) => None,
    }
}

/// `key` (D-168) と `key_repeat` (D-256) の `repeat` と `interval_ms` の範囲の誤り。`name` は文の主語にする操作の名前
fn key_repeat_issue(name: &str, repeat: u32, interval_ms: u64) -> Option<String> {
    if repeat == 0 || repeat > MAX_KEY_REPEAT {
        return Some(format!("{name} の repeat は 1 から {MAX_KEY_REPEAT}"));
    }
    if interval_ms > MAX_KEY_INTERVAL_MS {
        return Some(format!(
            "{name} の interval_ms は {MAX_KEY_INTERVAL_MS} 以下"
        ));
    }
    None
}

/// `scroll` の `until` の形の検査 (D-255)。どの判定も `wait_for` と同じ
fn scroll_until_issue(u: &ScrollUntil) -> Option<String> {
    let subject = "scroll の until";
    process_issue(subject, &u.process)
        .or_else(|| title_issue(subject, u.title.as_deref()))
        .or_else(|| hwnd_issue(subject, u.hwnd))
        .or_else(|| element_filter_issue(subject, &u.element))
        .or_else(|| wait_timeout_issue(subject, u.timeout_ms))
}

/// 名指しの `process` の形の検査。`subject` は文の主語 (`wait_for` と `scroll の until` が共有する。D-255)
fn process_issue(subject: &str, process: &str) -> Option<String> {
    process_name_is_empty(process).then(|| format!("{subject} の process が{PROCESS_EMPTY_ISSUE}"))
}

/// 省ける `title` の形の検査 (`process_issue` と同じ 2 つが共有する)
fn title_issue(subject: &str, title: Option<&str>) -> Option<String> {
    title
        .is_some_and(|t| t.trim().is_empty())
        .then(|| format!("{subject} の title は省略するか、空でない文字列にする"))
}

/// 待つ上限 `timeout_ms` の検査 (`process_issue` と同じ 2 つが共有する)
fn wait_timeout_issue(subject: &str, timeout_ms: u64) -> Option<String> {
    (timeout_ms > MAX_SINGLE_WAIT_MS)
        .then(|| format!("{subject} の timeout_ms は {MAX_SINGLE_WAIT_MS} 以下"))
}

/// `ElementFilter` の形の検査: 欄がどれか要り、書いた欄は `element_fields_issue` を通る
fn element_filter_issue(subject: &str, f: &ElementFilter) -> Option<String> {
    if f.name.is_none() && f.name_exact.is_none() && f.control_type.is_none() {
        return Some(format!(
            "{subject} の element には name・name_exact・type のどれかが要る"
        ));
    }
    element_fields_issue(
        subject,
        f.name.as_deref(),
        f.name_exact.as_deref(),
        f.control_type.as_deref(),
    )
}

/// 要素の絞り込みの、`wait_for` (D-068) と `find` (D-254) と `scroll` の `until` (D-255) に共通の欄の形の検査。`action` は文の主語にする操作の名前
fn element_fields_issue(
    action: &str,
    name: Option<&str>,
    name_exact: Option<&str>,
    control_type: Option<&str>,
) -> Option<String> {
    // 空の完全一致は名前の無い要素に広く当たるので断る。空白だけは通す (D-195)
    if name_exact_is_empty(name_exact) {
        return Some(format!(
            "{action} の element.name_exact は省略するか、空でない文字列にする"
        ));
    }
    if let Some(t) = control_type
        && parse_control_type(t).is_none()
    {
        return Some(format!(
            "{action} の element.type が未知: {t:?} (種類の名前は ai-cu find --help)"
        ));
    }
    if name.is_some_and(|n| n.trim().is_empty()) {
        return Some(format!(
            "{action} の element.name は省略するか、空でない文字列にする"
        ));
    }
    None
}

/// `type` と `clipboard` の文に使えない制御文字か (改行 LF・CR とタブ以外の制御文字。D-157 で共有にした)
fn forbidden_control(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\r' | '\t')
}

/// `click` / `double_click` の `modifiers` の形の検査 (D-137)。同じ修飾キーの重複は書き手の誤りとして断る
/// (黙って畳まない)。空は修飾なしと同じ
fn click_modifiers_issue(name: &str, modifiers: &[ClickModifier]) -> Option<String> {
    for (i, m) in modifiers.iter().enumerate() {
        if modifiers[..i].contains(m) {
            return Some(format!(
                "{name} の modifiers に {} が重複している",
                m.modifier().name()
            ));
        }
    }
    None
}

/// 撮る対象 (`region` / `window`) の形の検査。`screenshot` と画面の待ち (D-081) が共有する。
/// `name` は文の主語にする操作の名前 (screenshot の文は D-081 の前と同じ)
fn capture_target_issue(
    name: &str,
    region: Option<&Region>,
    window: Option<&WindowTarget>,
) -> Option<String> {
    if let Some(r) = region
        && (r.w == 0 || r.h == 0)
    {
        return Some(format!("{name} の region の幅と高さは 1 以上"));
    }
    // region と window の併用は、region を窓の中の撮る範囲 (画面の座標) として受ける (D-178)
    if let Some(w) = window {
        if process_name_is_empty(&w.process) {
            return Some(format!("{name} の window.process が{PROCESS_EMPTY_ISSUE}"));
        }
        if w.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
            return Some(format!(
                "{name} の window.title は省略するか、空でない文字列にする"
            ));
        }
        if w.hwnd == Some(0) {
            return Some(format!("{name} の window.{HWND_ZERO_ISSUE}"));
        }
    }
    None
}

/// 窓の名指しの `hwnd` の形の検査 (D-180)。0 は窓のハンドルにならないので断る。`name` は文の主語にする操作の名前
fn hwnd_issue(name: &str, hwnd: Option<u64>) -> Option<String> {
    (hwnd == Some(0)).then(|| format!("{name} の {HWND_ZERO_ISSUE}"))
}

/// 画面の待ち (D-081) の値の範囲の検査。`wait_stable` と screenshot の settle は `stable_ms` に Some を、
/// `wait_change` は None を渡す。`name` は文の主語 (範囲の文は主語のほかは同じ)
fn screen_wait_issue(
    name: &str,
    stable_ms: Option<u64>,
    threshold: f64,
    timeout_ms: u64,
) -> Option<String> {
    if let Some(s) = stable_ms
        && !(MIN_STABLE_MS..=MAX_STABLE_MS).contains(&s)
    {
        return Some(format!(
            "{name} の stable_ms は {MIN_STABLE_MS} 以上 {MAX_STABLE_MS} 以下"
        ));
    }
    // NaN もここで断る (比較がすべて偽になるので範囲に入らない)
    if !(0.0..1.0).contains(&threshold) {
        return Some(format!("{name} の threshold は 0 以上 1 未満"));
    }
    if timeout_ms > MAX_SINGLE_WAIT_MS {
        return Some(format!("{name} の timeout_ms は {MAX_SINGLE_WAIT_MS} 以下"));
    }
    match stable_ms {
        Some(s) if timeout_ms < s => Some(format!(
            "{name} の timeout_ms は stable_ms ({s}) 以上 (短いと落ち着きを確かめられない)"
        )),
        None if timeout_ms == 0 => Some(format!(
            "{name} の timeout_ms は 1 以上 (0 では基準を撮るだけで必ず時間切れになる)"
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_parses_all_action_types() {
        let json = r#"{"version":1,"actions":[
            {"type":"click","x":10,"y":20},
            {"type":"double_click","x":1,"y":2,"button":"right"},
            {"type":"drag","from":{"x":0,"y":0},"to":{"x":5,"y":5},"steps":3},
            {"type":"move","x":3,"y":4},
            {"type":"scroll","clicks":-2},
            {"type":"type","text":"こんにちは\n"},
            {"type":"key","keys":"ctrl+s"},
            {"type":"wait","ms":100},
            {"type":"screenshot","path":"target/a.png","region":{"x":0,"y":0,"w":10,"h":10}}
        ]}"#;
        let s = Script::from_json(json).unwrap();
        assert_eq!(s.actions.len(), 9);
        assert!(matches!(
            &s.actions[5],
            Action::Type {
                interval_ms: DEFAULT_TYPE_INTERVAL_MS,
                ..
            }
        ));
        assert_eq!(
            s.actions[1],
            Action::DoubleClick {
                x: 1,
                y: 2,
                button: Button::Right,
                modifiers: vec![],
            }
        );
        match &s.actions[2] {
            Action::Drag {
                duration_ms, steps, ..
            } => {
                assert_eq!(*duration_ms, 300);
                assert_eq!(*steps, 3);
            }
            other => panic!("{other:?}"),
        }
    }

    /// on_error (D-158) は読んで書き戻すと同じになり、無い操作列の出力にはキーが出ない。
    /// to_action は同じ項目の screenshot に写す
    #[test]
    fn script_on_error_round_trips_and_is_omitted_when_none() {
        let json = r#"{"version":1,"actions":[{"type":"click","x":1,"y":2,"button":"left"}],
            "on_error":{"screenshot":{"path":"target/err.png","window":{"process":"notepad.exe"},
            "scale":0.5,"max_edge":800,"settle":{"stable_ms":300,"threshold":0.0,"timeout_ms":3000}}}}"#;
        let s = Script::from_json(json).unwrap();
        let shot = &s.on_error.as_ref().expect("on_error").screenshot;
        assert_eq!(shot.path, "target/err.png");
        assert_eq!(shot.region, None);
        assert_eq!(
            shot.to_action(),
            Action::Screenshot {
                path: "target/err.png".into(),
                region: None,
                window: Some(WindowTarget {
                    process: "notepad.exe".into(),
                    title: None,
                    hwnd: None,
                }),
                scale: 0.5,
                max_edge: Some(800),
                settle: Some(Settle::default()),
            }
        );
        let input: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_value(&s).unwrap(), input);

        let plain =
            Script::from_json(r#"{"version":1,"actions":[{"type":"wait","ms":1}]}"#).unwrap();
        assert_eq!(plain.on_error, None);
        let out = serde_json::to_value(&plain).unwrap();
        assert!(out.get("on_error").is_none(), "{out}");
        // scale を省くと screenshot と同じ既定 (1)
        let defaulted = Script::from_json(
            r#"{"version":1,"actions":[],"on_error":{"screenshot":{"path":"a.png","region":{"x":0,"y":0,"w":2,"h":2}}}}"#,
        )
        .unwrap();
        assert_eq!(
            defaulted.on_error.unwrap().screenshot.scale,
            DEFAULT_SHOT_SCALE
        );
        // region と window の併用も読め、写した screenshot は形の誤りにならない (D-178)
        let both = Script::from_json(
            r#"{"version":1,"actions":[],"on_error":{"screenshot":{"path":"a.png","region":{"x":0,"y":0,"w":2,"h":2},"window":{"process":"notepad.exe"}}}}"#,
        )
        .unwrap();
        let action = both.on_error.unwrap().screenshot.to_action();
        assert!(
            matches!(
                &action,
                Action::Screenshot {
                    region: Some(_),
                    window: Some(_),
                    ..
                }
            ),
            "{action:?}"
        );
        assert_eq!(shape_issue(&action), None);
    }

    /// watch_responding (D-245) は threshold_ms を省くと既定が入り、未知の欄と process の無い形は書式の誤り。
    /// 無い操作列の出力にはキーが出ない
    #[test]
    fn script_watch_responding_defaults_and_is_omitted_when_absent() {
        let with = |watch: &str| {
            format!(
                r#"{{"version":1,"actions":[{{"type":"wait","ms":1}}],"watch_responding":{watch}}}"#
            )
        };
        let s = Script::from_json(&with(r#"{"process":"notepad.exe"}"#)).unwrap();
        assert_eq!(
            s.watch_responding,
            Some(WatchResponding {
                process: "notepad.exe".into(),
                hwnd: None,
                threshold_ms: DEFAULT_WATCH_THRESHOLD_MS,
            })
        );
        assert_eq!(DEFAULT_WATCH_THRESHOLD_MS, 60);
        let full = with(r#"{"process":"notepad.exe","hwnd":32,"threshold_ms":200}"#);
        let input: serde_json::Value = serde_json::from_str(&full).unwrap();
        let s = Script::from_json(&full).unwrap();
        assert_eq!(serde_json::to_value(&s).unwrap(), input);
        for bad in [
            r#"{"process":"notepad.exe","title":"a"}"#,
            r#"{"process":"notepad.exe","thresold_ms":60}"#,
            r#"{"threshold_ms":60}"#,
        ] {
            assert!(
                matches!(Script::from_json(&with(bad)), Err(ScriptError::Parse(_))),
                "{bad}"
            );
        }
        let plain =
            Script::from_json(r#"{"version":1,"actions":[{"type":"wait","ms":1}]}"#).unwrap();
        assert_eq!(plain.watch_responding, None);
        let out = serde_json::to_value(&plain).unwrap();
        assert!(out.get("watch_responding").is_none(), "{out}");
    }

    /// target (D-226) は process だけでも hwnd つきでも読んで書き戻すと同じになり、無い操作列の出力にはキーが出ない。
    /// 題名と未知の欄、process の無い形は書式の誤り
    #[test]
    fn script_target_parses_and_is_omitted_when_absent() {
        let with = |target: &str| {
            format!(r#"{{"version":1,"actions":[{{"type":"wait","ms":1}}],"target":{target}}}"#)
        };
        for (target, hwnd) in [
            (r#"{"process":"notepad.exe"}"#, None),
            (r#"{"process":"notepad.exe","hwnd":32}"#, Some(32)),
        ] {
            let json = with(target);
            let s = Script::from_json(&json).unwrap();
            assert_eq!(
                s.target,
                Some(InputTarget {
                    process: "notepad.exe".into(),
                    hwnd,
                })
            );
            let input: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(serde_json::to_value(&s).unwrap(), input);
        }
        let plain =
            Script::from_json(r#"{"version":1,"actions":[{"type":"wait","ms":1}]}"#).unwrap();
        assert_eq!(plain.target, None);
        let out = serde_json::to_value(&plain).unwrap();
        assert!(out.get("target").is_none(), "{out}");
        for target in [
            r#"{"process":"notepad.exe","title":"a"}"#,
            r#"{"process":"notepad.exe","foo":1}"#,
            r#"{"hwnd":32}"#,
            r#"{}"#,
            r#""notepad.exe""#,
        ] {
            assert!(
                matches!(Script::from_json(&with(target)), Err(ScriptError::Parse(_))),
                "{target}"
            );
        }
    }

    /// on_error の未知の項目と、screenshot 以外の名前は書式の誤り (終了コード 3 の側)
    #[test]
    fn script_on_error_rejects_unknown_field() {
        for json in [
            r#"{"version":1,"actions":[],"on_error":{"screenshot":{"path":"a.png","foo":1}}}"#,
            r#"{"version":1,"actions":[],"on_error":{"shot":{"path":"a.png"}}}"#,
            r#"{"version":1,"actions":[],"on_error":{}}"#,
        ] {
            assert!(
                matches!(Script::from_json(json), Err(ScriptError::Parse(_))),
                "{json}"
            );
        }
    }

    #[test]
    fn script_rejects_unknown_fields_types_and_versions() {
        let unknown_field = r#"{"version":1,"actions":[{"type":"click","x":1,"y":2,"z":3}]}"#;
        assert!(matches!(
            Script::from_json(unknown_field),
            Err(ScriptError::Parse(_))
        ));
        let unknown_type = r#"{"version":1,"actions":[{"type":"teleport","x":1}]}"#;
        assert!(matches!(
            Script::from_json(unknown_type),
            Err(ScriptError::Parse(_))
        ));
        let top_level = r#"{"version":1,"actions":[],"extra":true}"#;
        assert!(matches!(
            Script::from_json(top_level),
            Err(ScriptError::Parse(_))
        ));
        let version = r#"{"version":2,"actions":[]}"#;
        assert_eq!(Script::from_json(version), Err(ScriptError::Version(2)));
        assert!(matches!(
            Script::from_json(r#"{"actions":[]}"#),
            Err(ScriptError::Parse(_))
        ));
        assert!(matches!(
            Script::from_json("not json"),
            Err(ScriptError::Parse(_))
        ));
        let nested = r#"{"version":1,"actions":[{"type":"drag","from":{"x":0,"y":0,"q":1},"to":{"x":1,"y":1}}]}"#;
        assert!(matches!(
            Script::from_json(nested),
            Err(ScriptError::Parse(_))
        ));
    }

    fn one_action(json: &str) -> Result<Action, ScriptError> {
        Script::from_json(&format!(r#"{{"version":1,"actions":[{json}]}}"#))
            .map(|s| s.actions.into_iter().next().expect("1 つの操作"))
    }

    /// click の modifiers (D-137): 読めて、省略は空、空は直列化でキーを出さない
    #[test]
    fn click_modifiers_parse_and_default_empty() {
        let a = one_action(r#"{"type":"click","x":1,"y":2,"modifiers":["ctrl","shift"]}"#).unwrap();
        assert_eq!(
            a,
            Action::Click {
                x: 1,
                y: 2,
                button: Button::Left,
                modifiers: vec![ClickModifier::Ctrl, ClickModifier::Shift],
                hold_ms: 0,
            }
        );
        let plain = one_action(r#"{"type":"click","x":1,"y":2}"#).unwrap();
        match &plain {
            Action::Click { modifiers, .. } => assert!(modifiers.is_empty()),
            other => panic!("{other:?}"),
        }
        let v = serde_json::to_value(&plain).unwrap();
        assert!(v.get("modifiers").is_none(), "空なら出さない: {v}");
        let v = serde_json::to_value(&a).unwrap();
        assert_eq!(v["modifiers"], serde_json::json!(["ctrl", "shift"]));
        let d = one_action(r#"{"type":"double_click","x":1,"y":2,"modifiers":["alt"]}"#).unwrap();
        assert!(
            matches!(d, Action::DoubleClick { ref modifiers, .. } if modifiers == &[ClickModifier::Alt])
        );
    }

    /// click の hold_ms (D-181): 読めて、省略は 0、0 は直列化で出さず、1 以上は出す
    #[test]
    fn click_hold_ms_parses_defaults_zero_and_serializes_only_when_set() {
        let plain = one_action(r#"{"type":"click","x":1,"y":2}"#).unwrap();
        assert!(
            matches!(plain, Action::Click { hold_ms: 0, .. }),
            "省略は 0: {plain:?}"
        );
        let v = serde_json::to_value(&plain).unwrap();
        assert!(v.get("hold_ms").is_none(), "0 なら出さない: {v}");
        let zero = one_action(r#"{"type":"click","x":1,"y":2,"hold_ms":0}"#).unwrap();
        assert_eq!(zero, plain, "0 を書いても省略と同じ");
        let held = one_action(r#"{"type":"click","x":1,"y":2,"hold_ms":400}"#).unwrap();
        assert_eq!(
            held,
            Action::Click {
                x: 1,
                y: 2,
                button: Button::Left,
                modifiers: vec![],
                hold_ms: 400,
            }
        );
        let v = serde_json::to_value(&held).unwrap();
        assert_eq!(v["hold_ms"], 400, "1 以上は出す: {v}");
        let back: Action = serde_json::from_value(v).unwrap();
        assert_eq!(back, held, "往復で変わらない");
    }

    /// double_click に hold_ms は無い (D-181)。未知のフィールドとして断る
    #[test]
    fn double_click_rejects_hold_ms_as_unknown_field() {
        let e = one_action(r#"{"type":"double_click","x":1,"y":2,"hold_ms":300}"#).unwrap_err();
        assert!(e.to_string().contains("hold_ms"), "{e}");
    }

    /// click の hold_ms の上限 (D-181): MAX_CLICK_HOLD_MS は通り、1 つ上は形の検査で断る (文言は定数から)
    #[test]
    fn click_hold_ms_over_max_is_shape_issue() {
        let click = |hold_ms: u64| Action::Click {
            x: 1,
            y: 2,
            button: Button::Left,
            modifiers: vec![],
            hold_ms,
        };
        for ok in [0, 1, MAX_CLICK_HOLD_MS] {
            assert!(shape_issue(&click(ok)).is_none(), "{ok}");
        }
        let issue = shape_issue(&click(MAX_CLICK_HOLD_MS + 1)).expect("上限を超えると断る");
        assert!(issue.contains("hold_ms"), "{issue}");
        assert!(
            issue.contains(&MAX_CLICK_HOLD_MS.to_string()),
            "文言に上限の値: {issue}"
        );
    }

    /// 未知の名前、win、大文字は serde の誤り (操作列の JSON は小文字だけ。D-137)
    #[test]
    fn click_modifiers_reject_unknown_and_win() {
        for bad in [r#"["win"]"#, r#"["Ctrl"]"#, r#"["meta"]"#] {
            let r = one_action(&format!(
                r#"{{"type":"click","x":1,"y":2,"modifiers":{bad}}}"#
            ));
            assert!(matches!(r, Err(ScriptError::Parse(_))), "{bad}: {r:?}");
        }
    }

    /// 同じ修飾キーの重複は形の検査の誤り (黙って畳まない。D-137)
    #[test]
    fn click_modifiers_reject_duplicate() {
        for json in [
            r#"{"type":"click","x":1,"y":2,"modifiers":["ctrl","ctrl"]}"#,
            r#"{"type":"double_click","x":1,"y":2,"modifiers":["shift","alt","shift"]}"#,
        ] {
            let a = one_action(json).unwrap();
            let issue = shape_issue(&a).expect("重複は誤り");
            assert!(issue.contains("重複"), "{issue}");
        }
        let issue = shape_issue(
            &one_action(r#"{"type":"click","x":1,"y":2,"modifiers":["ctrl","ctrl"]}"#).unwrap(),
        )
        .unwrap();
        assert!(
            issue.contains("modifiers に ctrl が重複している"),
            "{issue}"
        );
    }

    /// 重複の無い修飾キーは形の検査を通る (許可と前面のガードは validate と実行器が見る。D-137)
    #[test]
    fn click_modifiers_pass_shape_check() {
        for json in [
            r#"{"type":"click","x":1,"y":2,"modifiers":["ctrl","shift"]}"#,
            r#"{"type":"click","x":1,"y":2,"modifiers":["ctrl"]}"#,
            r#"{"type":"double_click","x":1,"y":2,"modifiers":["shift"]}"#,
            r#"{"type":"double_click","x":1,"y":2,"modifiers":["alt","shift","ctrl"]}"#,
            r#"{"type":"click","x":1,"y":2}"#,
            r#"{"type":"click","x":1,"y":2,"modifiers":[]}"#,
            r#"{"type":"double_click","x":1,"y":2}"#,
        ] {
            assert_eq!(shape_issue(&one_action(json).unwrap()), None, "{json}");
        }
    }

    /// 操作列の名前は keys の修飾キーの名前と同じ (対応表を 2 つ作らない。D-137)
    #[test]
    fn click_modifier_serde_names_match_keys_names() {
        for m in ClickModifier::ALL {
            assert_eq!(
                serde_json::to_value(m).unwrap(),
                serde_json::Value::String(m.modifier().name().into())
            );
        }
        assert_eq!(
            ClickModifier::ALL.map(|m| m.modifier().name()),
            ["ctrl", "alt", "shift"]
        );
        let mut sorted = ClickModifier::ALL;
        sorted.sort();
        assert_eq!(sorted, ClickModifier::ALL, "宣言の順が正規の順");
    }

    /// 正規化は正規の順に並べて重複を落とす。計画と表示が同じ列を使う (D-137)
    #[test]
    fn click_modifier_canonical_sorts_and_dedups() {
        use ClickModifier::{Alt, Ctrl, Shift};
        assert_eq!(
            ClickModifier::canonical(&[Shift, Ctrl, Shift, Alt]),
            vec![Ctrl, Alt, Shift]
        );
        assert!(ClickModifier::canonical(&[]).is_empty());
    }

    /// focus (D-050): process は必須、title は省略可。空の process と空の title は形の誤り
    #[test]
    fn script_parses_focus_and_rejects_empty_target() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"focus","process":"notepad.exe"},{"type":"focus","process":"Notepad.exe","title":"メモ"}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::Focus {
                process: "notepad.exe".into(),
                title: None,
                hwnd: None
            }
        );
        assert_eq!(s.actions[0].kind(), ActionKind::Focus);
        assert_eq!(ActionKind::parse("Focus"), Some(ActionKind::Focus));
        assert!(!ActionKind::Focus.is_input(), "入力は送らない");
        assert!(s.actions[0].mouse_points().is_empty());
        match &s.actions[1] {
            Action::Focus { title, .. } => assert_eq!(title.as_deref(), Some("メモ")),
            other => panic!("{other:?}"),
        }
        for a in [
            Action::Focus {
                process: " ".into(),
                title: None,
                hwnd: None,
            },
            Action::Focus {
                process: "notepad".into(),
                title: Some("".into()),
                hwnd: None,
            },
        ] {
            assert!(shape_issue(&a).is_some(), "{a:?}");
        }
        assert!(
            Script::from_json(
                r#"{"version":1,"actions":[{"type":"focus","process":"a","pid":1}]}"#
            )
            .is_err(),
            "未知のフィールドは拒否"
        );
    }

    /// resize (D-150): area の既定は client、logical の既定は偽。幅と高さは 1〜16384、title は空にできない。
    /// 未知のフィールドと未知の area は読めない
    #[test]
    fn script_parses_resize_with_defaults_and_rejects_bad_shapes() {
        let a =
            one_action(r#"{"type":"resize","process":"notepad.exe","width":1280,"height":720}"#)
                .unwrap();
        assert_eq!(
            a,
            Action::Resize {
                process: "notepad.exe".into(),
                title: None,
                width: 1280,
                height: 720,
                logical: false,
                area: ResizeArea::Client,
                hwnd: None,
            }
        );
        assert!(shape_issue(&a).is_none());
        assert_eq!(a.kind(), ActionKind::Resize);
        assert!(a.mouse_points().is_empty());
        assert_eq!(ActionKind::Resize.name(), "resize");
        assert_eq!(ActionKind::parse("Resize"), Some(ActionKind::Resize));
        assert!(!ActionKind::Resize.is_input(), "入力は送らない");
        assert_eq!(ActionKind::ALL.len(), 21);
        assert_eq!(ActionKind::ALL[14], ActionKind::Resize);
        let full = one_action(
            r#"{"type":"resize","process":"a","title":"メモ","width":1,"height":16384,"logical":true,"area":"frame"}"#,
        )
        .unwrap();
        assert!(shape_issue(&full).is_none(), "{full:?}");
        assert!(matches!(
            full,
            Action::Resize {
                logical: true,
                area: ResizeArea::Frame,
                ..
            }
        ));
        assert_eq!(ResizeArea::Frame.as_str(), "frame");
        assert_eq!(ResizeArea::default().as_str(), "client");
        let base = Action::Resize {
            process: "a".into(),
            title: None,
            width: 100,
            height: 100,
            logical: false,
            area: ResizeArea::Client,
            hwnd: None,
        };
        let with = |f: &dyn Fn(&mut Action)| {
            let mut a = base.clone();
            f(&mut a);
            a
        };
        for bad in [
            with(&|a| {
                if let Action::Resize { width, .. } = a {
                    *width = 0;
                }
            }),
            with(&|a| {
                if let Action::Resize { height, .. } = a {
                    *height = 0;
                }
            }),
            with(&|a| {
                if let Action::Resize { width, .. } = a {
                    *width = RESIZE_MAX + 1;
                }
            }),
            with(&|a| {
                if let Action::Resize { height, .. } = a {
                    *height = RESIZE_MAX + 1;
                }
            }),
            with(&|a| {
                if let Action::Resize { title, .. } = a {
                    *title = Some(" ".into());
                }
            }),
            with(&|a| {
                if let Action::Resize { title, .. } = a {
                    *title = Some(String::new());
                }
            }),
            with(&|a| {
                if let Action::Resize { process, .. } = a {
                    *process = " ".into();
                }
            }),
        ] {
            assert!(shape_issue(&bad).is_some(), "{bad:?}");
        }
        for json in [
            r#"{"type":"resize","process":"a","width":1,"height":1,"pid":3}"#,
            r#"{"type":"resize","process":"a","width":1,"height":1,"area":"outer"}"#,
            r#"{"type":"resize","process":"a","height":1}"#,
            r#"{"type":"resize","process":"a","width":-1,"height":1}"#,
        ] {
            assert!(one_action(json).is_err(), "{json}");
        }
    }

    /// minimize (D-182): process・任意の title・任意の hwnd だけを読む。process と title は空にできず、
    /// 大きさの欄などの未知のフィールドは読めない。入力は送らず、ALL の末尾に置く
    #[test]
    fn script_parses_minimize_and_rejects_bad_shapes() {
        let a = one_action(r#"{"type":"minimize","process":"notepad.exe"}"#).unwrap();
        assert_eq!(
            a,
            Action::Minimize {
                process: "notepad.exe".into(),
                title: None,
                hwnd: None,
            }
        );
        assert!(shape_issue(&a).is_none());
        assert_eq!(a.kind(), ActionKind::Minimize);
        assert!(a.mouse_points().is_empty());
        assert_eq!(ActionKind::Minimize.name(), "minimize");
        assert_eq!(ActionKind::parse("Minimize"), Some(ActionKind::Minimize));
        assert!(!ActionKind::Minimize.is_input(), "入力は送らない");
        assert_eq!(ActionKind::ALL[16], ActionKind::Minimize);
        let full =
            one_action(r#"{"type":"minimize","process":"a","title":"メモ","hwnd":48}"#).unwrap();
        assert!(shape_issue(&full).is_none(), "{full:?}");
        assert_eq!(serde_json::to_value(&full).unwrap()["hwnd"], 48);
        assert!(
            serde_json::to_value(&a).unwrap().get("title").is_none(),
            "省いた title は書き出さない"
        );
        for (bad, head) in [
            (
                r#"{"type":"minimize","process":" "}"#,
                "minimize の process が空",
            ),
            (
                r#"{"type":"minimize","process":"a","title":""}"#,
                "minimize の title",
            ),
            (
                r#"{"type":"minimize","process":"a","title":" "}"#,
                "minimize の title",
            ),
            (
                r#"{"type":"minimize","process":"a","hwnd":0}"#,
                "minimize の hwnd",
            ),
        ] {
            let a = one_action(bad).unwrap();
            let m = shape_issue(&a).unwrap_or_default();
            assert!(m.starts_with(head), "{bad}: {m}");
        }
        for json in [
            r#"{"type":"minimize","process":"a","width":1}"#,
            r#"{"type":"minimize"}"#,
            r#"{"type":"minimize","process":"a","hwnd":-1}"#,
        ] {
            assert!(one_action(json).is_err(), "{json}");
        }
    }

    /// restore (D-182): minimize と同じ形 (process・任意の title・任意の hwnd)。process と title は空にできず、
    /// 未知のフィールドは読めない。入力は送らず、ALL の minimize の次に置く
    #[test]
    fn script_parses_restore_and_rejects_bad_shapes() {
        let a = one_action(r#"{"type":"restore","process":"notepad.exe"}"#).unwrap();
        assert_eq!(
            a,
            Action::Restore {
                process: "notepad.exe".into(),
                title: None,
                hwnd: None,
            }
        );
        assert!(shape_issue(&a).is_none());
        assert_eq!(a.kind(), ActionKind::Restore);
        assert!(a.mouse_points().is_empty());
        assert_eq!(ActionKind::Restore.name(), "restore");
        assert_eq!(ActionKind::parse("Restore"), Some(ActionKind::Restore));
        assert!(!ActionKind::Restore.is_input(), "入力は送らない");
        assert_eq!(ActionKind::ALL[17], ActionKind::Restore);
        let full =
            one_action(r#"{"type":"restore","process":"a","title":"メモ","hwnd":48}"#).unwrap();
        assert!(shape_issue(&full).is_none(), "{full:?}");
        assert_eq!(serde_json::to_value(&full).unwrap()["hwnd"], 48);
        assert!(
            serde_json::to_value(&a).unwrap().get("title").is_none(),
            "省いた title は書き出さない"
        );
        for (bad, head) in [
            (
                r#"{"type":"restore","process":" "}"#,
                "restore の process が空",
            ),
            (
                r#"{"type":"restore","process":"a","title":""}"#,
                "restore の title",
            ),
            (
                r#"{"type":"restore","process":"a","title":" "}"#,
                "restore の title",
            ),
            (
                r#"{"type":"restore","process":"a","hwnd":0}"#,
                "restore の hwnd",
            ),
        ] {
            let a = one_action(bad).unwrap();
            let m = shape_issue(&a).unwrap_or_default();
            assert!(m.starts_with(head), "{bad}: {m}");
        }
        for json in [
            r#"{"type":"restore","process":"a","width":1}"#,
            r#"{"type":"restore"}"#,
            r#"{"type":"restore","process":"a","hwnd":-1}"#,
        ] {
            assert!(one_action(json).is_err(), "{json}");
        }
    }

    /// end_session (D-252): process と hwnd は必須で、cancel と timeout_ms は既定がある。title を含む未知の欄は読めない。
    /// 入力は送らず、ALL の末尾に置く
    #[test]
    fn end_session_parses_with_defaults_and_requires_hwnd() {
        let a = one_action(r#"{"type":"end_session","process":"notepad.exe","hwnd":48}"#).unwrap();
        assert_eq!(
            a,
            Action::EndSession {
                process: "notepad.exe".into(),
                hwnd: 48,
                cancel: false,
                timeout_ms: DEFAULT_END_SESSION_TIMEOUT_MS,
            }
        );
        assert_eq!(DEFAULT_END_SESSION_TIMEOUT_MS, 10_000);
        assert!(shape_issue(&a).is_none());
        assert_eq!(a.kind(), ActionKind::EndSession);
        assert!(a.mouse_points().is_empty());
        assert_eq!(ActionKind::EndSession.name(), "end_session");
        assert_eq!(
            ActionKind::parse("End-Session"),
            Some(ActionKind::EndSession)
        );
        assert!(!ActionKind::EndSession.is_input(), "入力は送らない");
        assert_eq!(ActionKind::ALL[18], ActionKind::EndSession);
        // 書き出すと、名前が type に戻り、全部の欄が出る
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::json!({
                "type": "end_session", "process": "notepad.exe", "hwnd": 48,
                "cancel": false, "timeout_ms": 10000
            })
        );
        let full = one_action(
            r#"{"type":"end_session","process":"a","hwnd":1,"cancel":true,"timeout_ms":600000}"#,
        )
        .unwrap();
        assert_eq!(
            full,
            Action::EndSession {
                process: "a".into(),
                hwnd: 1,
                cancel: true,
                timeout_ms: MAX_SINGLE_WAIT_MS,
            }
        );
        assert!(shape_issue(&full).is_none(), "{full:?}");
        for json in [
            r#"{"type":"end_session","process":"a"}"#,
            r#"{"type":"end_session","process":"a","hwnd":null}"#,
            r#"{"type":"end_session","process":"a","hwnd":-1}"#,
            r#"{"type":"end_session","hwnd":48}"#,
            r#"{"type":"end_session","process":"a","hwnd":48,"title":"t"}"#,
            r#"{"type":"end_session","process":"a","hwnd":48,"force":true}"#,
        ] {
            assert!(one_action(json).is_err(), "{json}");
        }
    }

    /// end_session の形の誤り (D-252): 正規化で空になる process、hwnd の 0、timeout_ms の範囲の外
    #[test]
    fn end_session_rejects_bad_shapes() {
        for (bad, want) in [
            (
                r#"{"type":"end_session","process":" ","hwnd":48}"#,
                "end_session の process が空",
            ),
            (
                r#"{"type":"end_session","process":".exe","hwnd":48}"#,
                "end_session の process が空",
            ),
            (
                r#"{"type":"end_session","process":"a","hwnd":0}"#,
                "end_session の hwnd は 1 以上",
            ),
            (
                r#"{"type":"end_session","process":"a","hwnd":48,"timeout_ms":0}"#,
                "end_session の timeout_ms は 1 以上 600000 以下",
            ),
            (
                r#"{"type":"end_session","process":"a","hwnd":48,"timeout_ms":600001}"#,
                "end_session の timeout_ms は 1 以上 600000 以下",
            ),
        ] {
            let m = shape_issue(&one_action(bad).unwrap()).unwrap_or_else(|| panic!("{bad}"));
            assert!(m.starts_with(want), "{bad}: {m}");
        }
        let one = r#"{"type":"end_session","process":"a","hwnd":48,"timeout_ms":1}"#;
        assert_eq!(shape_issue(&one_action(one).unwrap()), None);
    }

    /// background_click (D-260): 4 つの欄はどれも必須で、ボタンや題名を含む未知の欄は読めない。`hwnd` の 0 と空の
    /// `process` は形の誤り。入力には数えず、マウスの点も返さない
    #[test]
    fn background_click_parses_and_requires_hwnd_and_point() {
        let json = r#"{"type":"background_click","process":"app.exe","hwnd":48,"x":800,"y":-600}"#;
        let a = one_action(json).unwrap();
        assert_eq!(
            a,
            Action::BackgroundClick {
                process: "app.exe".into(),
                hwnd: 48,
                x: 800,
                y: -600,
            }
        );
        assert_eq!(shape_issue(&a), None);
        assert_eq!(a.kind(), ActionKind::BackgroundClick);
        assert_eq!(a.type_name(), "background_click");
        assert_eq!(
            ActionKind::parse("Background-Click"),
            Some(ActionKind::BackgroundClick)
        );
        assert!(
            !ActionKind::BackgroundClick.is_input(),
            "本物の入力は送らない"
        );
        assert_eq!(ActionKind::ALL[19], ActionKind::BackgroundClick);
        assert!(a.mouse_points().is_empty(), "マウスは触れない");
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );

        for bad in [
            r#"{"type":"background_click","process":"a","x":1,"y":2}"#,
            r#"{"type":"background_click","process":"a","hwnd":null,"x":1,"y":2}"#,
            r#"{"type":"background_click","process":"a","hwnd":1,"y":2}"#,
            r#"{"type":"background_click","process":"a","hwnd":1,"x":1}"#,
            r#"{"type":"background_click","hwnd":1,"x":1,"y":2}"#,
            r#"{"type":"background_click","process":"a","hwnd":1,"x":1,"y":2,"button":"left"}"#,
            r#"{"type":"background_click","process":"a","hwnd":1,"x":1,"y":2,"title":"t"}"#,
        ] {
            assert!(one_action(bad).is_err(), "{bad}");
        }
        for (bad, want) in [
            (
                r#"{"type":"background_click","process":".exe","hwnd":1,"x":1,"y":2}"#,
                "background_click の process が空",
            ),
            (
                r#"{"type":"background_click","process":"a","hwnd":0,"x":1,"y":2}"#,
                "background_click の hwnd は 1 以上",
            ),
        ] {
            let m = shape_issue(&one_action(bad).unwrap()).unwrap_or_else(|| panic!("{bad}"));
            assert!(m.starts_with(want), "{bad}: {m}");
        }
    }

    /// flash (D-264): 必須は `process` と `count` だけ。回数と速さの範囲の外、空の名前と題名、`hwnd` の 0 は形の誤りで、
    /// 未知の欄は読めない。入力には数えず、マウスの点も返さない
    #[test]
    fn flash_parses_and_checks_ranges() {
        let a = one_action(r#"{"type":"flash","process":"app.exe","count":3}"#).unwrap();
        assert_eq!(
            a,
            Action::Flash {
                process: "app.exe".into(),
                title: None,
                hwnd: None,
                count: 3,
                interval_ms: None,
            }
        );
        assert_eq!(shape_issue(&a), None);
        assert_eq!(a.kind(), ActionKind::Flash);
        assert_eq!(a.type_name(), "flash");
        assert_eq!(ActionKind::parse("Flash"), Some(ActionKind::Flash));
        assert!(!ActionKind::Flash.is_input(), "入力は送らない");
        assert_eq!(ActionKind::ALL.last(), Some(&ActionKind::Flash));
        assert!(a.mouse_points().is_empty());
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::json!({"type": "flash", "process": "app.exe", "count": 3}),
            "省いた欄は書き出さない"
        );
        let full = r#"{"type":"flash","process":"app.exe","title":"メモ","hwnd":48,"count":3,"interval_ms":200}"#;
        let a = one_action(full).unwrap();
        assert_eq!(shape_issue(&a), None);
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::from_str::<serde_json::Value>(full).unwrap()
        );

        for ok in [
            r#""count":1"#,
            r#""count":10"#,
            r#""count":1,"interval_ms":100"#,
            r#""count":1,"interval_ms":1000"#,
        ] {
            let a = one_action(&format!(r#"{{"type":"flash","process":"a",{ok}}}"#)).unwrap();
            assert_eq!(shape_issue(&a), None, "{ok}");
        }
        for (bad, want) in [
            (
                r#""process":"a","count":0"#,
                "flash の count は 1 以上 10 以下",
            ),
            (
                r#""process":"a","count":11"#,
                "flash の count は 1 以上 10 以下",
            ),
            (
                r#""process":"a","count":1,"interval_ms":0"#,
                "flash の interval_ms は 100 以上 1000 以下",
            ),
            (
                r#""process":"a","count":1,"interval_ms":99"#,
                "flash の interval_ms は 100 以上 1000 以下",
            ),
            (
                r#""process":"a","count":1,"interval_ms":1001"#,
                "flash の interval_ms は 100 以上 1000 以下",
            ),
            (r#""process":".exe","count":1"#, "flash の process が空"),
            (r#""process":"a","title":" ","count":1"#, "flash の title"),
            (
                r#""process":"a","hwnd":0,"count":1"#,
                "flash の hwnd は 1 以上",
            ),
        ] {
            let a = one_action(&format!(r#"{{"type":"flash",{bad}}}"#)).unwrap();
            let m = shape_issue(&a).unwrap_or_else(|| panic!("{bad}"));
            assert!(m.starts_with(want), "{bad}: {m}");
        }
        for bad in [
            r#""process":"a""#,
            r#""count":1"#,
            r#""process":"a","count":-1"#,
            r#""process":"a","count":1,"stop":true"#,
            r#""process":"a","count":1,"x":1"#,
        ] {
            let json = format!(r#"{{"type":"flash",{bad}}}"#);
            assert!(one_action(&json).is_err(), "{bad}");
        }
    }

    /// clipboard (D-157): 文字数は `char` の数で数える (絵文字 1 つは 1。UTF-16 では 2)。65536 個の絵文字は通り、
    /// 65537 個の ASCII は形の誤り
    #[test]
    fn clipboard_text_length_counts_chars() {
        let emoji = Action::Clipboard {
            text: "😀".repeat(CLIPBOARD_MAX_CHARS),
        };
        assert_eq!(shape_issue(&emoji), None, "65536 個の絵文字は通る");
        let over = Action::Clipboard {
            text: "a".repeat(CLIPBOARD_MAX_CHARS + 1),
        };
        let issue = shape_issue(&over).expect("65537 文字は誤り");
        assert!(issue.contains("65536 文字以下"), "{issue}");
        let max = Action::Clipboard {
            text: "a".repeat(CLIPBOARD_MAX_CHARS),
        };
        assert_eq!(shape_issue(&max), None);
    }

    /// clipboard (D-157): 読み方、種類の名前、入力でないこと、空と NUL は誤り、改行とタブは通る、未知のフィールドは拒否
    #[test]
    fn script_parses_clipboard_and_rejects_bad_shapes() {
        let a = one_action(r#"{"type":"clipboard","text":"a\nb"}"#).unwrap();
        assert_eq!(
            a,
            Action::Clipboard {
                text: "a\nb".into()
            }
        );
        assert_eq!(a.kind(), ActionKind::Clipboard);
        assert!(a.mouse_points().is_empty());
        assert_eq!(ActionKind::Clipboard.name(), "clipboard");
        assert_eq!(ActionKind::parse("clipboard"), Some(ActionKind::Clipboard));
        assert_eq!(ActionKind::parse("Clipboard"), Some(ActionKind::Clipboard));
        assert!(!ActionKind::Clipboard.is_input(), "入力は送らない");
        assert_eq!(ActionKind::ALL[15], ActionKind::Clipboard);
        for ok in ["a\nb", "a\r\nb", "a\rb", "a\tb", "日本語"] {
            assert_eq!(
                shape_issue(&Action::Clipboard { text: ok.into() }),
                None,
                "{ok:?}"
            );
        }
        let empty = shape_issue(&Action::Clipboard { text: "".into() }).expect("空は誤り");
        assert!(empty.contains("1 文字以上"), "{empty}");
        for bad in ["a\u{0}b", "a\u{7}b", "\u{1b}[0m"] {
            let issue = shape_issue(&Action::Clipboard { text: bad.into() }).expect("制御文字");
            assert!(issue.contains("制御文字"), "{bad:?}: {issue}");
        }
        for json in [
            r#"{"type":"clipboard","text":"a","append":true}"#,
            r#"{"type":"clipboard"}"#,
            r#"{"type":"clipboard","text":1}"#,
        ] {
            assert!(one_action(json).is_err(), "{json}");
        }
    }

    /// screenshot の window (D-053): region と一緒に読める (region は窓の中の撮る範囲。D-178)。process は必須、title は省略可。
    /// scale は 0 より大きく 1 以下、または 2 以上 16 以下の整数 (D-170)
    #[test]
    fn script_parses_screenshot_window_and_scale_and_rejects_bad_shapes() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe"}},{"type":"screenshot","path":"b.png","window":{"process":"Notepad","title":"メモ"},"scale":0.5}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::Screenshot {
                path: "a.png".into(),
                region: None,
                window: Some(WindowTarget {
                    process: "notepad.exe".into(),
                    title: None,
                    hwnd: None
                }),
                scale: 1.0,
                max_edge: None,
                settle: None,
            }
        );
        assert!(shape_issue(&s.actions[0]).is_none());
        match &s.actions[1] {
            Action::Screenshot {
                window: Some(w),
                scale,
                ..
            } => {
                assert_eq!(w.title.as_deref(), Some("メモ"));
                assert_eq!(*scale, 0.5);
            }
            other => panic!("{other:?}"),
        }
        let shot =
            |region: Option<Region>, window: Option<WindowTarget>, scale: f64| Action::Screenshot {
                path: "a.png".into(),
                region,
                window,
                scale,
                max_edge: None,
                settle: None,
            };
        let target = |p: &str, t: Option<&str>| WindowTarget {
            process: p.into(),
            title: t.map(Into::into),
            hwnd: None,
        };
        let both = shot(
            Some(Region {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            }),
            Some(target("n", None)),
            1.0,
        );
        assert_eq!(shape_issue(&both), None, "併用は形の誤りではない (D-178)");
        let both_json = Script::from_json(
            r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","region":{"x":10,"y":20,"w":30,"h":40},"window":{"process":"notepad.exe"}}]}"#,
        )
        .unwrap();
        assert_eq!(shape_issue(&both_json.actions[0]), None);
        match &both_json.actions[0] {
            Action::Screenshot {
                region: Some(r),
                window: Some(w),
                ..
            } => {
                assert_eq!((r.x, r.y, r.w, r.h), (10, 20, 30, 40));
                assert_eq!(w.process, "notepad.exe");
            }
            other => panic!("{other:?}"),
        }
        for bad in [
            shot(None, Some(target(" ", None)), 1.0),
            shot(None, Some(target("n", Some(""))), 1.0),
            shot(None, None, 0.0),
            shot(None, None, 1.5),
            shot(None, None, f64::NAN),
        ] {
            assert!(shape_issue(&bad).is_some(), "{bad:?}");
        }
        assert!(
            Script::from_json(
                r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","window":{"process":"n","pid":1}}]}"#
            )
            .is_err(),
            "未知のフィールドは拒否"
        );
    }

    /// screenshot の scale (D-170): 2 以上 16 以下の整数は拡大として通り、1 より大きい非整数と 16 を超える値は形の誤り
    #[test]
    fn script_screenshot_scale_accepts_integer_upscale_and_rejects_fractions_above_one() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":4,"h":4},"scale":4},{"type":"screenshot","path":"b.png","region":{"x":0,"y":0,"w":4,"h":4},"scale":1.5},{"type":"screenshot","path":"c.png","region":{"x":0,"y":0,"w":4,"h":4},"scale":17}]}"#,
        )
        .unwrap();
        assert_eq!(shape_issue(&s.actions[0]), None);
        for a in &s.actions[1..] {
            let m = shape_issue(a).expect("形の誤り");
            assert!(m.starts_with("screenshot の scale は"), "{m}");
        }
    }

    /// screenshot の max_edge (D-072): 書けば読み、書かなければ None。0 は形の誤り。null は省略と同じ
    #[test]
    fn script_parses_screenshot_max_edge_and_rejects_zero() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","max_edge":1568},{"type":"screenshot","path":"b.png"},{"type":"screenshot","path":"c.png","max_edge":0},{"type":"screenshot","path":"d.png","max_edge":null}]}"#,
        )
        .unwrap();
        let edge = |a: &Action| match a {
            Action::Screenshot { max_edge, .. } => *max_edge,
            other => panic!("{other:?}"),
        };
        assert_eq!(edge(&s.actions[0]), Some(1568));
        assert!(shape_issue(&s.actions[0]).is_none());
        assert_eq!(edge(&s.actions[1]), None, "書かないと None");
        assert_eq!(edge(&s.actions[2]), Some(0));
        assert_eq!(
            shape_issue(&s.actions[2]).as_deref(),
            Some("screenshot の max_edge は 1 以上")
        );
        assert_eq!(edge(&s.actions[3]), None, "null は省略と同じ");
        assert!(
            Script::from_json(
                r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","max_edge":-1}]}"#
            )
            .is_err(),
            "負の数は型の誤り"
        );
    }

    /// wait_for (D-068): 全フィールドつきと最小 (process だけ) の解析、既定値 (absent false、timeout_ms 10000)、
    /// 種類の名前の解析 (wait-for)、入力ではない、点を持たない
    #[test]
    fn script_parses_wait_for_with_defaults_and_full_fields() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[
                {"type":"wait_for","process":"notepad.exe"},
                {"type":"wait_for","process":"Notepad.exe","title":"メモ","element":{"name":"保存","type":"button"},"text":"保存しました","absent":true,"timeout_ms":500}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::WaitFor {
                process: "notepad.exe".into(),
                title: None,
                element: None,
                text: None,
                absent: false,
                foreground: false,
                or_host: false,
                trace: None,
                observe: false,
                timeout_ms: DEFAULT_WAIT_FOR_TIMEOUT_MS,
                hwnd: None,
            }
        );
        assert_eq!(DEFAULT_WAIT_FOR_TIMEOUT_MS, 10_000);
        assert_eq!(
            s.actions[1],
            Action::WaitFor {
                process: "Notepad.exe".into(),
                title: Some("メモ".into()),
                element: Some(ElementFilter {
                    name: Some("保存".into()),
                    name_exact: None,
                    control_type: Some("button".into()),
                }),
                text: Some("保存しました".into()),
                absent: true,
                foreground: false,
                or_host: false,
                trace: None,
                observe: false,
                timeout_ms: 500,
                hwnd: None,
            }
        );
        for a in &s.actions {
            assert!(shape_issue(a).is_none(), "{a:?}");
            assert_eq!(a.kind(), ActionKind::WaitFor);
            assert!(a.mouse_points().is_empty());
        }
        assert_eq!(ActionKind::WaitFor.name(), "wait_for");
        assert_eq!(ActionKind::parse("wait-for"), Some(ActionKind::WaitFor));
        assert_eq!(ActionKind::parse("WAIT_FOR"), Some(ActionKind::WaitFor));
        assert!(!ActionKind::WaitFor.is_input(), "読むだけで何も送らない");
        assert_eq!(ActionKind::ALL.len(), 21);
        // 出力 (serialize) では省いた項目を出さず、名前が type に戻る
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type":"wait_for","process":"notepad.exe","absent":false,"timeout_ms":10000})
        );
        let v = serde_json::to_value(&s.actions[1]).unwrap();
        assert_eq!(
            v["element"],
            serde_json::json!({"name":"保存","type":"button"})
        );
    }

    /// wait_for の形の誤り (D-068): 空の process / title / text、空の element、未知の type、空の name、
    /// timeout_ms の上限超え。未知のフィールド (本体と element の中) は読めない
    #[test]
    fn script_wait_for_rejects_bad_shapes_and_unknown_fields() {
        let base = Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground: false,
            or_host: false,
            trace: None,
            observe: false,
            timeout_ms: 100,
            hwnd: None,
        };
        let with = |f: &dyn Fn(&mut Action)| {
            let mut a = base.clone();
            f(&mut a);
            a
        };
        let filter = |name: Option<&str>, ty: Option<&str>| {
            Some(ElementFilter {
                name: name.map(Into::into),
                name_exact: None,
                control_type: ty.map(Into::into),
            })
        };
        let bad: Vec<(Action, &str)> = vec![
            (
                with(&|a| {
                    if let Action::WaitFor { process, .. } = a {
                        *process = " ".into();
                    }
                }),
                "process が空",
            ),
            (
                with(&|a| {
                    if let Action::WaitFor { title, .. } = a {
                        *title = Some("".into());
                    }
                }),
                "title は省略するか",
            ),
            (
                with(&|a| {
                    if let Action::WaitFor { element, .. } = a {
                        *element = filter(None, None);
                    }
                }),
                "name・name_exact・type のどれかが要る",
            ),
            (
                with(&|a| {
                    if let Action::WaitFor { element, .. } = a {
                        *element = filter(None, Some("bogus"));
                    }
                }),
                "element.type が未知",
            ),
            (
                with(&|a| {
                    if let Action::WaitFor { element, .. } = a {
                        *element = filter(Some(" "), None);
                    }
                }),
                "element.name は省略するか",
            ),
            (
                with(&|a| {
                    if let Action::WaitFor { text, .. } = a {
                        *text = Some("".into());
                    }
                }),
                "text は省略するか",
            ),
            (
                with(&|a| {
                    if let Action::WaitFor { timeout_ms, .. } = a {
                        *timeout_ms = MAX_SINGLE_WAIT_MS + 1;
                    }
                }),
                "timeout_ms は 600000 以下",
            ),
        ];
        for (a, expect) in &bad {
            let issue = shape_issue(a).unwrap_or_else(|| panic!("{a:?}"));
            assert!(issue.contains(expect), "{issue}");
            assert!(issue.starts_with("wait_for の"), "{issue}");
        }
        // 種類の名前は正規化して受ける。上限ちょうどは通る。0 も通る (1 回だけ確かめる)
        assert!(
            shape_issue(&with(&|a| {
                if let Action::WaitFor { element, .. } = a {
                    *element = filter(None, Some("List-Item"));
                }
            }))
            .is_none()
        );
        for ms in [0, MAX_SINGLE_WAIT_MS] {
            assert!(
                shape_issue(&with(&|a| {
                    if let Action::WaitFor { timeout_ms, .. } = a {
                        *timeout_ms = ms;
                    }
                }))
                .is_none()
            );
        }
        for json in [
            r#"{"version":1,"actions":[{"type":"wait_for","process":"a","pid":1}]}"#,
            r#"{"version":1,"actions":[{"type":"wait_for","process":"a","element":{"id":"x"}}]}"#,
            r#"{"version":1,"actions":[{"type":"wait_for"}]}"#,
        ] {
            assert!(
                matches!(Script::from_json(json), Err(ScriptError::Parse(_))),
                "{json}"
            );
        }
    }

    /// wait_for の element は name_exact だけでも通り、JSON の往復で保たれる。None のとき name_exact のキーは
    /// 出ない (D-195)
    #[test]
    fn wait_for_element_accepts_name_exact_alone() {
        let json = r#"{"version":1,"actions":[{"type":"wait_for","process":"a.exe","element":{"name_exact":"取り込み"}},{"type":"wait_for","process":"a.exe","element":{"name":"取り","name_exact":"取り込み","type":"button"}},{"type":"wait_for","process":"a.exe","element":{"name":"保存"}}]}"#;
        let s = Script::from_json(json).unwrap();
        for a in &s.actions {
            assert!(shape_issue(a).is_none(), "{a:?}");
        }
        let Action::WaitFor { element, .. } = &s.actions[0] else {
            panic!("{:?}", s.actions[0]);
        };
        assert_eq!(
            element,
            &Some(ElementFilter {
                name: None,
                name_exact: Some("取り込み".into()),
                control_type: None,
            })
        );
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(v["element"], serde_json::json!({"name_exact":"取り込み"}));
        let v = serde_json::to_value(&s.actions[1]).unwrap();
        assert_eq!(
            v["element"],
            serde_json::json!({"name":"取り","name_exact":"取り込み","type":"button"})
        );
        // None は出力に出ない
        let v = serde_json::to_value(&s.actions[2]).unwrap();
        assert_eq!(v["element"], serde_json::json!({"name":"保存"}));
        // 出力を読み直しても同じ値
        let back = Script::from_json(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.actions, s.actions);
    }

    /// 空の name_exact は形の誤り。空白だけは通す (名前が空白だけの要素はありうる。D-195)。name を併記していても
    /// 空は断る
    #[test]
    fn wait_for_element_rejects_empty_name_exact() {
        let action = |element: &str| {
            Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"wait_for","process":"a.exe","element":{element}}}]}}"#
            ))
            .unwrap()
            .actions
            .remove(0)
        };
        for element in [
            r#"{"name_exact":""}"#,
            r#"{"name":"保存","name_exact":""}"#,
            r#"{"name_exact":"","type":"button"}"#,
        ] {
            let issue = shape_issue(&action(element)).unwrap_or_else(|| panic!("{element}"));
            assert_eq!(
                issue, "wait_for の element.name_exact は省略するか、空でない文字列にする",
                "{element}"
            );
        }
        for element in [r#"{"name_exact":" "}"#, r#"{"name_exact":"\n"}"#] {
            assert!(shape_issue(&action(element)).is_none(), "{element}");
        }
    }

    /// key の repeat と interval_ms (D-168): 読めて、既定の値はシリアライズに出さない
    #[test]
    fn script_key_repeat_parses_and_skips_defaults_in_output() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"key","keys":"down","repeat":20,"interval_ms":60}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::Key {
                keys: "down".into(),
                repeat: 20,
                interval_ms: 60,
            }
        );
        assert!(shape_issue(&s.actions[0]).is_none());
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(v["repeat"], 20);
        assert_eq!(v["interval_ms"], 60);
        // 何も書かない key と、既定の値を明示した key は同じ値になり、どちらも 2 つのキーを出さない
        let bare =
            Script::from_json(r#"{"version":1,"actions":[{"type":"key","keys":"down"}]}"#).unwrap();
        let explicit = Script::from_json(&format!(
            r#"{{"version":1,"actions":[{{"type":"key","keys":"down","repeat":1,"interval_ms":{DEFAULT_KEY_INTERVAL_MS}}}]}}"#
        ))
        .unwrap();
        assert_eq!(bare.actions[0], explicit.actions[0]);
        for a in [&bare.actions[0], &explicit.actions[0]] {
            let v = serde_json::to_value(a).unwrap();
            assert_eq!(v, serde_json::json!({"type":"key","keys":"down"}), "{v}");
        }
    }

    /// key の repeat は 1 から 100、interval_ms は 1000 以下 (D-168)。外れれば形の誤り
    #[test]
    fn script_key_repeat_and_interval_bounds() {
        let key = |repeat: u32, interval_ms: u64| Action::Key {
            keys: "down".into(),
            repeat,
            interval_ms,
        };
        for (a, word) in [
            (key(0, 50), "repeat"),
            (key(MAX_KEY_REPEAT + 1, 50), "repeat"),
            (key(2, MAX_KEY_INTERVAL_MS + 1), "interval_ms"),
        ] {
            let issue = shape_issue(&a).unwrap_or_else(|| panic!("{a:?}"));
            assert!(issue.contains(word), "{issue}");
            assert!(issue.starts_with("key の "), "{issue}");
        }
        for a in [
            key(1, 50),
            key(MAX_KEY_REPEAT, 50),
            key(3, 0),
            key(3, MAX_KEY_INTERVAL_MS),
        ] {
            assert!(shape_issue(&a).is_none(), "{a:?}");
        }
        // 組み合わせの誤りが先に出る
        let bad = Action::Key {
            keys: "ctrl+nope".into(),
            repeat: 0,
            interval_ms: 50,
        };
        assert!(!shape_issue(&bad).unwrap().contains("repeat"));
    }

    /// key_down / key_up (D-189): 読めて、シリアライズで同じ形に戻る。操作の種類は key
    #[test]
    fn script_key_down_up_parse_and_round_trip() {
        let json = r#"{"version":1,"actions":[{"type":"key_down","keys":"enter"},{"type":"key_up","keys":"enter"}]}"#;
        let s = Script::from_json(json).unwrap();
        assert_eq!(
            s.actions,
            vec![
                Action::KeyDown {
                    keys: "enter".into()
                },
                Action::KeyUp {
                    keys: "enter".into()
                },
            ]
        );
        for a in &s.actions {
            assert_eq!(a.kind(), ActionKind::Key, "{a:?}");
            assert!(shape_issue(a).is_none(), "{a:?}");
        }
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
    }

    /// key_down / key_up の keys は修飾キーを含まない 1 キー (D-189)。修飾キーそのものと空は既存の読みの文
    #[test]
    fn script_key_down_refuses_modifiers() {
        for make in [
            (|k: &str| Action::KeyDown { keys: k.into() }) as fn(&str) -> Action,
            |k: &str| Action::KeyUp { keys: k.into() },
        ] {
            let issue = shape_issue(&make("ctrl+a")).expect("修飾キーつきは断る");
            assert!(issue.contains("修飾キーを含まない"), "{issue}");
            let issue = shape_issue(&make("shift")).expect("修飾キーそのものは断る");
            assert!(issue.contains("修飾キー以外のキーが必要"), "{issue}");
            assert!(shape_issue(&make("")).is_some(), "空は断る");
            for ok in ["enter", "a", "k"] {
                assert_eq!(shape_issue(&make(ok)), None, "{ok}");
            }
        }
    }

    /// key_down は未知のフィールドを拒む (D-189)
    #[test]
    fn script_key_down_rejects_unknown_field() {
        for json in [
            r#"{"version":1,"actions":[{"type":"key_down","keys":"enter","repeat":2}]}"#,
            r#"{"version":1,"actions":[{"type":"key_up","keys":"enter","interval_ms":2}]}"#,
        ] {
            assert!(
                matches!(Script::from_json(json), Err(ScriptError::Parse(_))),
                "{json}"
            );
        }
    }

    /// key_repeat (D-256): 読めて同じ形に戻り、既定の値は出力に出ない。形の誤りは key_down (keys) と key (回数と間隔) と
    /// 同じ判定で、回数と間隔の文の主語は key_repeat
    #[test]
    fn script_key_repeat_roundtrips_and_checks_shape() {
        let json = r#"{"version":1,"actions":[{"type":"key_repeat","keys":"up","repeat":20,"interval_ms":60}]}"#;
        let s = Script::from_json(json).unwrap();
        let key_repeat = |keys: &str, repeat: u32, interval_ms: u64| Action::KeyRepeat {
            keys: keys.into(),
            repeat,
            interval_ms,
        };
        assert_eq!(s.actions, vec![key_repeat("up", 20, 60)]);
        assert_eq!(s.actions[0].kind(), ActionKind::Key);
        assert_eq!(s.actions[0].type_name(), "key_repeat");
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
        // 既定の値は出力に出ない
        let bare =
            Script::from_json(r#"{"version":1,"actions":[{"type":"key_repeat","keys":"up"}]}"#)
                .unwrap();
        assert_eq!(
            bare.actions[0],
            key_repeat("up", 1, DEFAULT_KEY_INTERVAL_MS)
        );
        assert_eq!(
            serde_json::to_value(&bare.actions[0]).unwrap(),
            serde_json::json!({"type":"key_repeat","keys":"up"})
        );
        assert!(matches!(
            Script::from_json(
                r#"{"version":1,"actions":[{"type":"key_repeat","keys":"up","hold_ms":2}]}"#
            ),
            Err(ScriptError::Parse(_))
        ));
        for (a, word) in [
            (key_repeat("up", 0, 50), "key_repeat の repeat は"),
            (
                key_repeat("up", MAX_KEY_REPEAT + 1, 50),
                "key_repeat の repeat は",
            ),
            (
                key_repeat("up", 2, MAX_KEY_INTERVAL_MS + 1),
                "key_repeat の interval_ms は",
            ),
            (key_repeat("ctrl+a", 1, 50), "修飾キーを含まない"),
            (key_repeat("shift", 1, 50), "修飾キー以外のキーが必要"),
        ] {
            let issue = shape_issue(&a).unwrap_or_else(|| panic!("{a:?}"));
            assert!(issue.contains(word), "{issue}");
        }
        for a in [
            key_repeat("up", MAX_KEY_REPEAT, MAX_KEY_INTERVAL_MS),
            key_repeat("up", 1, 0),
        ] {
            assert_eq!(shape_issue(&a), None, "{a:?}");
        }
    }

    /// wait_for の foreground (D-167): true で読め、false はシリアライズに出さない
    #[test]
    fn script_wait_for_foreground_parses_and_skips_false_in_output() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","foreground":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::WaitFor {
                process: "notepad.exe".into(),
                title: None,
                element: None,
                text: None,
                absent: false,
                foreground: true,
                or_host: false,
                trace: None,
                observe: false,
                timeout_ms: DEFAULT_WAIT_FOR_TIMEOUT_MS,
                hwnd: None,
            }
        );
        assert!(shape_issue(&s.actions[0]).is_none());
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(v["foreground"], true);
        let mut off = s.actions[0].clone();
        if let Action::WaitFor { foreground, .. } = &mut off {
            *foreground = false;
        }
        let v = serde_json::to_value(&off).unwrap();
        assert!(v.get("foreground").is_none(), "{v}");
    }

    /// wait_for の foreground (D-167) は element / text と一緒に使えない。absent とは重ねてよい
    #[test]
    fn script_wait_for_foreground_rejects_element_or_text() {
        let parse = |extra: &str| {
            Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"wait_for","process":"notepad.exe","foreground":true{extra}}}]}}"#
            ))
            .unwrap()
            .actions
            .remove(0)
        };
        for extra in [r#","element":{"name":"保存"}"#, r#","text":"保存しました""#] {
            let a = parse(extra);
            let issue = shape_issue(&a).unwrap_or_else(|| panic!("{a:?}"));
            assert!(issue.starts_with("wait_for の"), "{issue}");
            assert!(issue.contains("foreground"), "{issue}");
        }
        assert!(shape_issue(&parse(r#","absent":true"#)).is_none());
    }

    /// wait_for の or_host (D-199): foreground と一緒に読め、false はシリアライズに出さない
    #[test]
    fn script_wait_for_or_host_parses_and_skips_false_in_output() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","foreground":true,"or_host":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::WaitFor {
                process: "notepad.exe".into(),
                title: None,
                element: None,
                text: None,
                absent: false,
                foreground: true,
                or_host: true,
                trace: None,
                observe: false,
                timeout_ms: DEFAULT_WAIT_FOR_TIMEOUT_MS,
                hwnd: None,
            }
        );
        assert!(shape_issue(&s.actions[0]).is_none());
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(v["or_host"], true);
        let mut off = s.actions[0].clone();
        if let Action::WaitFor { or_host, .. } = &mut off {
            *or_host = false;
        }
        let v = serde_json::to_value(&off).unwrap();
        assert!(v.get("or_host").is_none(), "{v}");
        assert_eq!(v["foreground"], true, "{v}");
    }

    /// wait_for の or_host (D-199) は foreground: true が要り、absent とは組めない (文を照らす)
    #[test]
    fn script_wait_for_or_host_requires_foreground_and_rejects_absent() {
        let parse = |fields: &str| {
            Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"wait_for","process":"notepad.exe"{fields}}}]}}"#
            ))
            .unwrap()
            .actions
            .remove(0)
        };
        for fields in [
            r#","or_host":true"#,
            r#","foreground":false,"or_host":true"#,
        ] {
            assert_eq!(
                shape_issue(&parse(fields)).as_deref(),
                Some("wait_for の or_host は foreground: true と一緒に使う"),
                "{fields}"
            );
        }
        assert_eq!(
            shape_issue(&parse(r#","foreground":true,"absent":true,"or_host":true"#)).as_deref(),
            Some("wait_for の or_host は absent と一緒に使えない")
        );
        // foreground の無い absent との組は、foreground が要るほうの文で断る
        assert_eq!(
            shape_issue(&parse(r#","absent":true,"or_host":true"#)).as_deref(),
            Some("wait_for の or_host は foreground: true と一緒に使う")
        );
        assert!(shape_issue(&parse(r#","foreground":true,"or_host":true"#)).is_none());
    }

    /// wait_for の trace (D-169): 語の配列が順に読め、無ければシリアライズに trace が出ない
    #[test]
    fn script_wait_for_trace_parses_and_skips_none_in_output() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","trace":["生成中","エンジン"]}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::WaitFor {
                process: "notepad.exe".into(),
                title: None,
                element: None,
                text: None,
                absent: false,
                foreground: false,
                or_host: false,
                trace: Some(vec!["生成中".into(), "エンジン".into()]),
                observe: false,
                timeout_ms: DEFAULT_WAIT_FOR_TIMEOUT_MS,
                hwnd: None,
            }
        );
        assert!(shape_issue(&s.actions[0]).is_none());
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(v["trace"], serde_json::json!(["生成中", "エンジン"]));
        let mut off = s.actions[0].clone();
        if let Action::WaitFor { trace, .. } = &mut off {
            *trace = None;
        }
        let v = serde_json::to_value(&off).unwrap();
        assert!(v.get("trace").is_none(), "{v}");
    }

    /// wait_for の observe (D-211): trace と一緒に読め、false はシリアライズに出さない
    #[test]
    fn script_wait_for_observe_parses_and_skips_false_in_output() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","trace":["生成中"],"observe":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::WaitFor {
                process: "notepad.exe".into(),
                title: None,
                element: None,
                text: None,
                absent: false,
                foreground: false,
                or_host: false,
                trace: Some(vec!["生成中".into()]),
                observe: true,
                timeout_ms: DEFAULT_WAIT_FOR_TIMEOUT_MS,
                hwnd: None,
            }
        );
        assert!(shape_issue(&s.actions[0]).is_none());
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(v["observe"], true);
        let mut off = s.actions[0].clone();
        if let Action::WaitFor { observe, .. } = &mut off {
            *observe = false;
        }
        let v = serde_json::to_value(&off).unwrap();
        assert!(v.get("observe").is_none(), "{v}");
        assert_eq!(v["trace"], serde_json::json!(["生成中"]), "{v}");
    }

    /// wait_for の observe (D-211) は trace が要り、終わりの条件 (element / text / absent / foreground) とは組めない
    #[test]
    fn script_wait_for_observe_requires_trace_and_rejects_conditions() {
        let issue = |fields: &str| {
            let a = Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"wait_for","process":"notepad.exe","observe":true{fields}}}]}}"#
            ))
            .unwrap()
            .actions
            .remove(0);
            shape_issue(&a)
        };
        assert_eq!(
            issue("").as_deref(),
            Some("wait_for の observe は trace と一緒に使う (記録する名前が要る)")
        );
        for cond in [
            r#""element":{"name":"完了"}"#,
            r#""text":"完了""#,
            r#""absent":true"#,
            r#""foreground":true"#,
            r#""foreground":true,"or_host":true"#,
        ] {
            assert_eq!(
                issue(&format!(r#","trace":["生成中"],{cond}"#)).as_deref(),
                Some(
                    "wait_for の observe は element / text / absent / foreground と一緒に使えない (終わりの条件なしで timeout_ms まで記録する)"
                ),
                "{cond}"
            );
        }
        // foreground の無い or_host は、or_host の検査が先に断る
        assert_eq!(
            issue(r#","trace":["生成中"],"or_host":true"#).as_deref(),
            Some("wait_for の or_host は foreground: true と一緒に使う")
        );
        assert_eq!(issue(r#","trace":["生成中"]"#), None);
        assert_eq!(
            issue(r#","title":"メモ","hwnd":48,"trace":["生成中"],"timeout_ms":0"#),
            None,
            "窓の名指しと timeout_ms とは組める"
        );
    }

    /// wait_for の trace の形の誤り (D-169): 空の配列、個数の超過、空白だけの語、文字数の超過は
    /// `wait_for の trace` で始まる文で断る。上限ちょうど (8 個、100 文字) と foreground との組は通る
    #[test]
    fn script_wait_for_trace_rejects_bad_shapes() {
        let with = |trace: Vec<String>, foreground: bool| Action::WaitFor {
            process: "notepad.exe".into(),
            title: None,
            element: None,
            text: None,
            absent: false,
            foreground,
            or_host: false,
            trace: Some(trace),
            observe: false,
            timeout_ms: 100,
            hwnd: None,
        };
        let names = |n: usize| (0..n).map(|i| format!("語{i}")).collect::<Vec<_>>();
        let bad = [
            Vec::new(),
            names(MAX_TRACE_NAMES + 1),
            vec!["生成中".into(), "  ".into()],
            vec!["あ".repeat(MAX_TRACE_NAME_CHARS + 1)],
        ];
        for trace in bad {
            let a = with(trace, false);
            let issue = shape_issue(&a).unwrap_or_else(|| panic!("{a:?}"));
            assert!(issue.starts_with("wait_for の trace"), "{issue}");
        }
        assert_eq!(MAX_TRACE_NAMES, 8);
        assert_eq!(MAX_TRACE_NAME_CHARS, 100);
        for ok in [
            with(names(MAX_TRACE_NAMES), false),
            with(vec!["あ".repeat(MAX_TRACE_NAME_CHARS)], false),
            with(vec!["生成中".into()], true),
        ] {
            assert!(shape_issue(&ok).is_none(), "{ok:?}");
        }
    }

    /// wait_stable と wait_change (D-081): 最小 (type だけ) と全フィールドつきの解析、既定値 (stable_ms 300、
    /// threshold は stable 0 / change 0.001、timeout_ms 10000)、種類の名前の解析 (wait-stable)、入力ではない、点を持たない
    #[test]
    fn script_parses_wait_stable_and_wait_change_with_defaults() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[
                {"type":"wait_stable"},
                {"type":"wait_stable","window":{"process":"app.exe","title":"メモ"},"stable_ms":500,"threshold":0.01,"timeout_ms":2000},
                {"type":"wait_change"},
                {"type":"wait_change","region":{"x":0,"y":0,"w":800,"h":600},"threshold":0.05,"timeout_ms":1}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            s.actions[0],
            Action::WaitStable {
                region: None,
                window: None,
                stable_ms: 300,
                threshold: 0.0,
                timeout_ms: 10_000,
            }
        );
        assert_eq!(DEFAULT_STABLE_MS, 300);
        assert_eq!(
            s.actions[1],
            Action::WaitStable {
                region: None,
                window: Some(WindowTarget {
                    process: "app.exe".into(),
                    title: Some("メモ".into()),
                    hwnd: None,
                }),
                stable_ms: 500,
                threshold: 0.01,
                timeout_ms: 2000,
            }
        );
        assert_eq!(
            s.actions[2],
            Action::WaitChange {
                region: None,
                window: None,
                threshold: 0.001,
                timeout_ms: 10_000,
            }
        );
        assert_eq!(
            s.actions[3],
            Action::WaitChange {
                region: Some(Region {
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 600
                }),
                window: None,
                threshold: 0.05,
                timeout_ms: 1,
            }
        );
        for a in &s.actions {
            assert!(shape_issue(a).is_none(), "{a:?}");
            assert!(a.mouse_points().is_empty());
        }
        assert_eq!(s.actions[0].kind(), ActionKind::WaitStable);
        assert_eq!(s.actions[2].kind(), ActionKind::WaitChange);
        assert_eq!(ActionKind::WaitStable.name(), "wait_stable");
        assert_eq!(ActionKind::WaitChange.name(), "wait_change");
        assert_eq!(
            ActionKind::parse("wait-stable"),
            Some(ActionKind::WaitStable)
        );
        assert_eq!(
            ActionKind::parse("Wait-Change"),
            Some(ActionKind::WaitChange)
        );
        assert!(!ActionKind::WaitStable.is_input(), "撮るだけで何も送らない");
        assert!(!ActionKind::WaitChange.is_input(), "撮るだけで何も送らない");
        assert_eq!(ActionKind::ALL[12], ActionKind::WaitStable);
        assert_eq!(ActionKind::ALL[13], ActionKind::WaitChange);
        // 出力 (serialize) では省いた region / window を出さない
        let v = serde_json::to_value(&s.actions[0]).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type":"wait_stable","stable_ms":300,"threshold":0.0,"timeout_ms":10000})
        );
    }

    /// 画面の待ちの形の誤り (D-081): 空の region と window、threshold の 1 と負と NaN、
    /// stable_ms の 99 と 60001、timeout_ms の上限超え、wait_stable の timeout_ms < stable_ms、wait_change の
    /// timeout_ms 0。範囲の文は主語のほかは 2 つの操作で同じ。未知のフィールドは読めない
    #[test]
    fn script_wait_screen_rejects_bad_shapes() {
        let stable = |region: Option<Region>,
                      window: Option<WindowTarget>,
                      stable_ms: u64,
                      threshold: f64,
                      timeout_ms: u64| Action::WaitStable {
            region,
            window,
            stable_ms,
            threshold,
            timeout_ms,
        };
        let change = |region: Option<Region>,
                      window: Option<WindowTarget>,
                      threshold: f64,
                      timeout_ms: u64| Action::WaitChange {
            region,
            window,
            threshold,
            timeout_ms,
        };
        let r = |w: u32| {
            Some(Region {
                x: 0,
                y: 0,
                w,
                h: 10,
            })
        };
        let win = |p: &str, t: Option<&str>| {
            Some(WindowTarget {
                process: p.into(),
                title: t.map(Into::into),
                hwnd: None,
            })
        };
        // region と window の併用は形の誤りではない (region は窓の中の撮る範囲。D-178)
        assert_eq!(
            shape_issue(&stable(r(10), win("a", None), 300, 0.0, 1000)),
            None
        );
        assert_eq!(shape_issue(&change(r(10), win("a", None), 0.1, 1000)), None);
        let bad: Vec<(Action, &str)> = vec![
            (
                stable(r(0), None, 300, 0.0, 1000),
                "wait_stable の region の幅と高さは 1 以上",
            ),
            (
                change(None, win(" ", None), 0.1, 1000),
                "wait_change の window.process が空",
            ),
            (
                stable(None, win("a", Some(" ")), 300, 0.0, 1000),
                "wait_stable の window.title は省略するか",
            ),
            (
                stable(None, None, 300, 1.0, 1000),
                "wait_stable の threshold は 0 以上 1 未満",
            ),
            (
                stable(None, None, 300, -0.1, 1000),
                "wait_stable の threshold は 0 以上 1 未満",
            ),
            (
                change(None, None, f64::NAN, 1000),
                "wait_change の threshold は 0 以上 1 未満",
            ),
            (
                change(None, None, 1.0, 1000),
                "wait_change の threshold は 0 以上 1 未満",
            ),
            (
                stable(None, None, 99, 0.0, 1000),
                "wait_stable の stable_ms は 100 以上 60000 以下",
            ),
            (
                stable(None, None, 60_001, 0.0, 600_000),
                "wait_stable の stable_ms は 100 以上 60000 以下",
            ),
            (
                stable(None, None, 300, 0.0, MAX_SINGLE_WAIT_MS + 1),
                "wait_stable の timeout_ms は 600000 以下",
            ),
            (
                change(None, None, 0.1, MAX_SINGLE_WAIT_MS + 1),
                "wait_change の timeout_ms は 600000 以下",
            ),
            (
                stable(None, None, 300, 0.0, 299),
                "wait_stable の timeout_ms は stable_ms (300) 以上",
            ),
            (
                change(None, None, 0.1, 0),
                "wait_change の timeout_ms は 1 以上",
            ),
        ];
        for (a, expect) in &bad {
            let issue = shape_issue(a).unwrap_or_else(|| panic!("{a:?}"));
            assert!(issue.starts_with(expect), "{issue} / {expect}");
        }
        // 範囲の文は主語のほかは同じ
        let tail = |a: &Action, name: &str| {
            shape_issue(a)
                .unwrap()
                .strip_prefix(name)
                .unwrap()
                .to_string()
        };
        assert_eq!(
            tail(&stable(None, None, 300, 1.0, 1000), "wait_stable"),
            tail(&change(None, None, 1.0, 1000), "wait_change")
        );
        assert_eq!(
            tail(&stable(None, None, 300, 0.0, 600_001), "wait_stable"),
            tail(&change(None, None, 0.1, 600_001), "wait_change")
        );
        // 境界ちょうどは通る
        for ok in [
            stable(None, None, MIN_STABLE_MS, 0.0, MIN_STABLE_MS),
            stable(None, None, MAX_STABLE_MS, 0.999, MAX_SINGLE_WAIT_MS),
            change(None, None, 0.0, 1),
            change(None, win("a", None), 0.5, MAX_SINGLE_WAIT_MS),
        ] {
            assert!(shape_issue(&ok).is_none(), "{ok:?}");
        }
        for json in [
            r#"{"version":1,"actions":[{"type":"wait_stable","hwnd":1}]}"#,
            r#"{"version":1,"actions":[{"type":"wait_change","stable_ms":300}]}"#,
            r#"{"version":1,"actions":[{"type":"wait_stable","window":{"process":"a","pid":1}}]}"#,
        ] {
            assert!(
                matches!(Script::from_json(json), Err(ScriptError::Parse(_))),
                "{json}"
            );
        }
    }

    /// screenshot の settle (D-081): `{}` は既定 (300 / 0 / 3000)、書いた値は読む。省略すると None で、書き出しにも出ない。
    /// timeout_ms 0 と stable_ms 未満、threshold 1、stable_ms の範囲外は形の誤りで、範囲の文は wait_stable と主語のほかは同じ。
    /// settle の中の未知のキーは解析の誤り
    #[test]
    fn script_parses_screenshot_settle_and_rejects_bad_values() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","settle":{}},{"type":"screenshot","path":"b.png","settle":{"stable_ms":500,"threshold":0.01,"timeout_ms":2000}},{"type":"screenshot","path":"c.png"}]}"#,
        )
        .unwrap();
        let settle = |a: &Action| match a {
            Action::Screenshot { settle, .. } => *settle,
            other => panic!("{other:?}"),
        };
        assert_eq!(settle(&s.actions[0]), Some(Settle::default()));
        assert_eq!(
            Settle::default(),
            Settle {
                stable_ms: DEFAULT_STABLE_MS,
                threshold: 0.0,
                timeout_ms: DEFAULT_SETTLE_TIMEOUT_MS,
            }
        );
        assert_eq!((DEFAULT_STABLE_MS, DEFAULT_SETTLE_TIMEOUT_MS), (300, 3000));
        assert_eq!(
            settle(&s.actions[1]),
            Some(Settle {
                stable_ms: 500,
                threshold: 0.01,
                timeout_ms: 2000,
            })
        );
        assert_eq!(settle(&s.actions[2]), None);
        for a in &s.actions {
            assert!(shape_issue(a).is_none(), "{a:?}");
        }
        let v = serde_json::to_value(&s.actions[2]).unwrap();
        assert!(v.get("settle").is_none(), "省略は書き出さない: {v}");
        let shot = |stable_ms: u64, threshold: f64, timeout_ms: u64| Action::Screenshot {
            path: "a.png".into(),
            region: None,
            window: None,
            scale: 1.0,
            max_edge: None,
            settle: Some(Settle {
                stable_ms,
                threshold,
                timeout_ms,
            }),
        };
        for (bad, expect) in [
            (
                shot(300, 0.0, 0),
                "screenshot の settle の timeout_ms は stable_ms (300) 以上",
            ),
            (
                shot(500, 0.0, 499),
                "screenshot の settle の timeout_ms は stable_ms (500) 以上",
            ),
            (
                shot(300, 1.0, 3000),
                "screenshot の settle の threshold は 0 以上 1 未満",
            ),
            (
                shot(300, f64::NAN, 3000),
                "screenshot の settle の threshold は 0 以上 1 未満",
            ),
            (
                shot(99, 0.0, 3000),
                "screenshot の settle の stable_ms は 100 以上 60000 以下",
            ),
            (
                shot(300, 0.0, MAX_SINGLE_WAIT_MS + 1),
                "screenshot の settle の timeout_ms は 600000 以下",
            ),
        ] {
            let issue = shape_issue(&bad).unwrap_or_else(|| panic!("{bad:?}"));
            assert!(issue.starts_with(expect), "{issue} / {expect}");
        }
        assert!(shape_issue(&shot(MIN_STABLE_MS, 0.999, MIN_STABLE_MS)).is_none());
        // 範囲の文は wait_stable と主語のほかは同じ
        let stable = |stable_ms: u64, threshold: f64, timeout_ms: u64| Action::WaitStable {
            region: None,
            window: None,
            stable_ms,
            threshold,
            timeout_ms,
        };
        for (s, t, to) in [(300, 1.0, 3000), (300, 0.0, 200), (99, 0.0, 3000)] {
            assert_eq!(
                shape_issue(&shot(s, t, to))
                    .unwrap()
                    .strip_prefix("screenshot の settle"),
                shape_issue(&stable(s, t, to))
                    .unwrap()
                    .strip_prefix("wait_stable"),
            );
        }
        assert!(
            matches!(
                Script::from_json(
                    r#"{"version":1,"actions":[{"type":"screenshot","path":"a.png","settle":{"ms":300}}]}"#
                ),
                Err(ScriptError::Parse(_))
            ),
            "settle の中の未知のキーは拒否"
        );
    }

    #[test]
    fn script_accepts_bom() {
        assert!(Script::from_json("\u{feff}{\"version\":1,\"actions\":[]}").is_ok());
    }

    #[test]
    fn action_kind_parse_is_case_insensitive() {
        assert_eq!(
            ActionKind::parse("Double-Click"),
            Some(ActionKind::DoubleClick)
        );
        assert_eq!(ActionKind::parse("TYPE"), Some(ActionKind::Type));
        assert_eq!(ActionKind::parse("teleport"), None);
    }

    /// clicks の上限は符号付きの両端で効く。i32::MIN は release (overflow-checks なし) で
    /// `abs()` が負のまま返り、検査を抜けて plan が約 21 億ノッチを展開していた
    #[test]
    fn scroll_clicks_bounds_hold_at_integer_extremes() {
        let scroll = |clicks| Action::Scroll {
            x: None,
            y: None,
            clicks,
            horizontal: false,
            until: None,
        };
        for clicks in [
            i32::MIN,
            i32::MIN + 1,
            i32::MAX,
            -(MAX_SCROLL_CLICKS + 1),
            MAX_SCROLL_CLICKS + 1,
        ] {
            assert!(shape_issue(&scroll(clicks)).is_some(), "{clicks}");
        }
        for clicks in [-MAX_SCROLL_CLICKS, -1, 1, MAX_SCROLL_CLICKS] {
            assert!(shape_issue(&scroll(clicks)).is_none(), "{clicks}");
        }
    }

    /// drag の離す直前のキー (D-239): 往復し、無ければ出力に出ない。Alt を含む組、修飾キーだけ、空、知らないキーは形の誤り
    #[test]
    fn script_drag_keys_before_release_parses_and_is_omitted_when_absent() {
        let drag = |keys: &str| {
            Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"drag","from":{{"x":1,"y":2}},"to":{{"x":3,"y":4}}{keys}}}]}}"#
            ))
            .unwrap()
        };
        for keys in ["esc", "ctrl+a"] {
            let s = drag(&format!(r#","keys_before_release":"{keys}""#));
            assert!(
                matches!(&s.actions[0], Action::Drag { keys_before_release: Some(k), .. } if k == keys),
                "{:?}",
                s.actions[0]
            );
            assert_eq!(shape_issue(&s.actions[0]), None, "{keys}");
            let json = serde_json::to_string(&s).unwrap();
            assert!(json.contains("keys_before_release"), "{json}");
            assert_eq!(Script::from_json(&json).unwrap(), s);
        }
        let s = drag("");
        assert_eq!(shape_issue(&s.actions[0]), None);
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("keys_before_release"), "{json}");
        for keys in ["alt+tab", "shift", "", "nosuch"] {
            let s = drag(&format!(r#","keys_before_release":"{keys}""#));
            let m = shape_issue(&s.actions[0]).unwrap_or_else(|| panic!("{keys:?} が通った"));
            assert!(m.contains("keys_before_release"), "{keys:?}: {m}");
        }
    }

    const SCROLL_UNTIL: &str = r#"{"type":"scroll","x":1,"y":2,"clicks":-30,"until":{"process":"notepad.exe","element":{"name":"保存"}}}"#;

    fn one(action: &str) -> Result<Script, ScriptError> {
        Script::from_json(&format!(r#"{{"version":1,"actions":[{action}]}}"#))
    }

    /// scroll の until (D-255): 往復し、`timeout_ms` は `wait_for` と同じ既定、書かない欄は出力に出ない。until の無い
    /// scroll の JSON は今までと同じ
    #[test]
    fn script_scroll_until_roundtrips_and_is_omitted_when_absent() {
        let s = one(SCROLL_UNTIL).unwrap();
        assert_eq!(shape_issue(&s.actions[0]), None);
        assert_eq!(s.actions[0].kind(), ActionKind::Scroll);
        assert_eq!(
            serde_json::to_value(&s.actions[0]).unwrap(),
            serde_json::json!({
                "type": "scroll", "x": 1, "y": 2, "clicks": -30, "horizontal": false,
                "until": {
                    "process": "notepad.exe",
                    "element": { "name": "保存" },
                    "timeout_ms": DEFAULT_WAIT_FOR_TIMEOUT_MS,
                },
            })
        );
        let full = one(
            r#"{"type":"scroll","clicks":3,"until":{"process":"a","title":"t","hwnd":48,"element":{"name_exact":"x","type":"Button"},"timeout_ms":0}}"#,
        )
        .unwrap();
        assert_eq!(shape_issue(&full.actions[0]), None);
        let json = serde_json::to_string(&full).unwrap();
        assert_eq!(Script::from_json(&json).unwrap(), full, "{json}");
        let Action::Scroll { until: Some(u), .. } = &full.actions[0] else {
            panic!("{:?}", full.actions[0]);
        };
        assert_eq!((u.title.as_deref(), u.hwnd), (Some("t"), Some(48)));
        let q = u.element.to_query(7);
        assert_eq!(q.control_type.as_deref(), Some("button"));
        assert_eq!((q.name_exact.as_deref(), q.limit), (Some("x"), 7));

        let plain = one(r#"{"type":"scroll","clicks":-3}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&plain.actions[0]).unwrap(),
            r#"{"type":"scroll","x":null,"y":null,"clicks":-3,"horizontal":false}"#
        );
    }

    /// scroll の until の書式と形の誤り (D-255)。知らない欄と、process か element の無いものは読めない。文の主語は
    /// `scroll の until`
    #[test]
    fn scroll_until_bad_shapes_are_refused() {
        let until = |u: &str| {
            one(&format!(
                r#"{{"type":"scroll","clicks":1,"until":{{{u}}}}}"#
            ))
        };
        for bad in [
            r#""process":"a","element":{"name":"x"},"text":"y""#,
            r#""process":"a","element":{"name":"x","focused":true}"#,
            r#""process":"a""#,
            r#""element":{"name":"x"}"#,
        ] {
            assert!(matches!(until(bad), Err(ScriptError::Parse(_))), "{bad}");
        }
        for (bad, word) in [
            (r#""process":" ","element":{"name":"x"}"#, "process"),
            (
                r#""process":"a","title":" ","element":{"name":"x"}"#,
                "title",
            ),
            (r#""process":"a","hwnd":0,"element":{"name":"x"}"#, "hwnd"),
            (r#""process":"a","element":{}"#, "どれかが要る"),
            (r#""process":"a","element":{"name":" "}"#, "element.name "),
            (r#""process":"a","element":{"name_exact":""}"#, "name_exact"),
            (
                r#""process":"a","element":{"type":"nosuch"}"#,
                "element.type",
            ),
            (
                r#""process":"a","element":{"name":"x"},"timeout_ms":600001"#,
                "timeout_ms",
            ),
        ] {
            let s = until(bad).unwrap();
            let m = shape_issue(&s.actions[0]).unwrap_or_else(|| panic!("{bad} が通った"));
            assert!(m.starts_with("scroll の until の "), "{m}");
            assert!(m.contains(word), "{word}: {m}");
        }
    }

    #[test]
    fn shape_issues() {
        let bad = [
            Action::Drag {
                from: Pos { x: 0, y: 0 },
                to: Pos { x: 1, y: 1 },
                button: Button::Left,
                steps: 0,
                duration_ms: 1,
                keys_before_release: None,
            },
            Action::Scroll {
                x: Some(1),
                y: None,
                clicks: 1,
                horizontal: false,
                until: None,
            },
            Action::Scroll {
                x: None,
                y: None,
                clicks: 0,
                horizontal: false,
                until: None,
            },
            Action::Type {
                text: String::new(),
                interval_ms: 20,
            },
            Action::Type {
                text: "a\u{7}".into(),
                interval_ms: 20,
            },
            Action::Type {
                text: "a".into(),
                interval_ms: MAX_TYPE_INTERVAL_MS + 1,
            },
            Action::Key {
                keys: "ctrl+nope".into(),
                repeat: 1,
                interval_ms: DEFAULT_KEY_INTERVAL_MS,
            },
            Action::Wait {
                ms: MAX_SINGLE_WAIT_MS + 1,
            },
            Action::Screenshot {
                path: " ".into(),
                region: None,
                window: None,
                scale: 1.0,
                max_edge: None,
                settle: None,
            },
        ];
        for a in &bad {
            assert!(shape_issue(a).is_some(), "{a:?}");
        }
        assert!(
            shape_issue(&Action::Type {
                text: "a\tb\r\n".into(),
                interval_ms: 0,
            })
            .is_none()
        );
    }

    /// 撮る対象の window の hwnd (D-180): 読めて書き戻しにも出る。無ければ書き出しにキーが無い
    #[test]
    fn window_target_accepts_hwnd_and_round_trips() {
        let w: WindowTarget = serde_json::from_str(r#"{"process":"a.exe","hwnd":132456}"#).unwrap();
        assert_eq!(w.hwnd, Some(132456));
        assert_eq!(w.title, None);
        let out = serde_json::to_value(&w).unwrap();
        assert_eq!(out["hwnd"], 132456, "{out}");
        let plain: WindowTarget = serde_json::from_str(r#"{"process":"a.exe"}"#).unwrap();
        assert_eq!(plain.hwnd, None);
        let out = serde_json::to_value(&plain).unwrap();
        assert!(out.get("hwnd").is_none(), "{out}");
        // 操作列の screenshot の window からも読める
        match one_action(
            r#"{"type":"screenshot","path":"a.png","window":{"process":"a","hwnd":48}}"#,
        )
        .unwrap()
        {
            Action::Screenshot { window, .. } => assert_eq!(window.unwrap().hwnd, Some(48)),
            other => panic!("{other:?}"),
        }
    }

    /// focus / close / resize / wait_for は hwnd を読める (D-180)。省略は None で、書き出しにキーが出ない
    #[test]
    fn focus_close_resize_wait_for_accept_hwnd() {
        for json in [
            r#"{"type":"focus","process":"a","hwnd":48}"#,
            r#"{"type":"close","process":"a","title":"t","hwnd":48}"#,
            r#"{"type":"resize","process":"a","width":1,"height":1,"hwnd":48}"#,
            r#"{"type":"wait_for","process":"a","hwnd":48}"#,
        ] {
            let a = one_action(json).unwrap();
            let got = match &a {
                Action::Focus { hwnd, .. }
                | Action::Close { hwnd, .. }
                | Action::Resize { hwnd, .. }
                | Action::WaitFor { hwnd, .. } => *hwnd,
                other => panic!("{other:?}"),
            };
            assert_eq!(got, Some(48), "{json}");
            assert_eq!(serde_json::to_value(&a).unwrap()["hwnd"], 48, "{json}");
            assert!(shape_issue(&a).is_none(), "{json}");
            let without = one_action(&json.replace(r#","hwnd":48"#, "")).unwrap();
            assert!(
                serde_json::to_value(&without)
                    .unwrap()
                    .get("hwnd")
                    .is_none(),
                "{json}"
            );
        }
    }

    /// hwnd の 0 は形の誤り (D-180)。4 つの操作と、screenshot・wait_stable・wait_change の window と
    /// on_error.screenshot.window (to_action で同じ検査を通る) で断り、1 なら通る
    #[test]
    fn shape_rejects_zero_hwnd() {
        let actions = [
            (
                r#"{"type":"focus","process":"a","hwnd":H}"#,
                "focus の hwnd",
            ),
            (
                r#"{"type":"close","process":"a","title":"t","hwnd":H}"#,
                "close の hwnd",
            ),
            (
                r#"{"type":"resize","process":"a","width":1,"height":1,"hwnd":H}"#,
                "resize の hwnd",
            ),
            (
                r#"{"type":"wait_for","process":"a","hwnd":H}"#,
                "wait_for の hwnd",
            ),
            (
                r#"{"type":"screenshot","path":"a.png","window":{"process":"a","hwnd":H}}"#,
                "screenshot の window.hwnd",
            ),
            (
                r#"{"type":"wait_stable","window":{"process":"a","hwnd":H}}"#,
                "wait_stable の window.hwnd",
            ),
            (
                r#"{"type":"wait_change","window":{"process":"a","hwnd":H}}"#,
                "wait_change の window.hwnd",
            ),
        ];
        for (json, head) in actions {
            let zero = one_action(&json.replace('H', "0")).unwrap();
            let m = shape_issue(&zero).unwrap_or_else(|| panic!("{json} の 0 が通った"));
            assert_eq!(m, format!("{head} は 1 以上 (windows の hwnd)"), "{json}");
            let one = one_action(&json.replace('H', "1")).unwrap();
            assert_eq!(shape_issue(&one), None, "{json}");
        }
        let on_error = |h: u32| {
            Script::from_json(&format!(
                r#"{{"version":1,"actions":[],"on_error":{{"screenshot":{{"path":"a.png","window":{{"process":"a","hwnd":{h}}}}}}}}}"#
            ))
            .unwrap()
            .on_error
            .unwrap()
            .screenshot
            .to_action()
        };
        assert_eq!(
            shape_issue(&on_error(0)).as_deref(),
            Some("screenshot の window.hwnd は 1 以上 (windows の hwnd)")
        );
        assert_eq!(shape_issue(&on_error(1)), None);
    }

    /// 窓を process で名指す操作は、正規化で空になる名前 (`.exe`、フォルダで終わるパスなど) を形の誤りにする (D-235)
    #[test]
    fn shape_issue_refuses_process_that_normalizes_to_empty() {
        use serde_json::json;
        let actions = |p: &str| {
            vec![
                json!({"type":"focus","process":p}),
                json!({"type":"close","process":p,"title":"t"}),
                json!({"type":"resize","process":p,"width":1,"height":1}),
                json!({"type":"minimize","process":p}),
                json!({"type":"restore","process":p}),
                json!({"type":"wait_for","process":p}),
                json!({"type":"wait_for","process":p,"absent":true}),
                json!({"type":"screenshot","path":"a.png","window":{"process":p}}),
                json!({"type":"wait_stable","window":{"process":p}}),
                json!({"type":"wait_change","window":{"process":p}}),
            ]
        };
        for p in [
            "",
            " ",
            ".exe",
            ".EXE",
            " .exe ",
            "C:\\x\\",
            "C:/x/",
            "C:\\x\\.exe",
        ] {
            for a in actions(p) {
                let m = shape_issue(&one_action(&a.to_string()).unwrap())
                    .unwrap_or_else(|| panic!("{a} が通った"));
                assert!(m.contains("process が空"), "{a}: {m}");
                assert!(m.contains("notepad.exe"), "{a}: {m}");
            }
        }
        for a in actions("C:\\x\\a.exe") {
            assert_eq!(
                shape_issue(&one_action(&a.to_string()).unwrap()),
                None,
                "{a}"
            );
        }
    }

    /// find (D-254): 各欄を書いた形と、process だけの形 (limit は 50)。種類は撮影で、型の名前は find。未知の欄は拒み、
    /// `wait_for` の element には find だけの欄を足していない
    #[test]
    fn script_parses_find_action_and_kind_is_screenshot() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[
                {"type":"find","process":"notepad.exe","title":"メモ","hwnd":48,"element":{"name":"保","name_exact":"保存","type":"Button","automation_id":"101","focused":true},"limit":20},
                {"type":"find","process":"notepad.exe"}
            ]}"#,
        )
        .unwrap();
        let filter = FindFilter {
            name: Some("保".into()),
            name_exact: Some("保存".into()),
            control_type: Some("Button".into()),
            automation_id: Some("101".into()),
            focused: true,
        };
        assert_eq!(
            s.actions,
            vec![
                Action::Find {
                    process: "notepad.exe".into(),
                    title: Some("メモ".into()),
                    hwnd: Some(48),
                    element: Some(filter.clone()),
                    limit: 20,
                },
                Action::Find {
                    process: "notepad.exe".into(),
                    title: None,
                    hwnd: None,
                    element: None,
                    limit: 50,
                },
            ]
        );
        for a in &s.actions {
            assert_eq!(shape_issue(a), None, "{a:?}");
            assert_eq!(a.kind(), ActionKind::Screenshot);
            assert_eq!(a.type_name(), "find");
            assert!(a.mouse_points().is_empty());
        }
        assert_eq!(ActionKind::parse("find"), None, "設定の名前は足さない");
        assert_eq!(
            serde_json::to_value(&s.actions[1]).unwrap(),
            serde_json::json!({ "type": "find", "process": "notepad.exe", "limit": 50 })
        );
        // 問い合わせ: 種類は正規の名前になり、上限は渡した値
        assert_eq!(
            filter.to_query(7),
            ElementQuery {
                name: Some("保".into()),
                name_exact: Some("保存".into()),
                control_type: Some("button".into()),
                automation_id: Some("101".into()),
                focused: true,
                limit: 7,
                ..Default::default()
            }
        );
        for bad in [
            r#"{"type":"find","process":"notepad.exe","text":"a"}"#,
            r#"{"type":"find","process":"notepad.exe","element":{"foo":1}}"#,
            r#"{"type":"find"}"#,
            r#"{"type":"wait_for","process":"notepad.exe","element":{"name":"a","focused":true}}"#,
            r#"{"type":"wait_for","process":"notepad.exe","element":{"name":"a","automation_id":"1"}}"#,
        ] {
            let json = format!(r#"{{"version":1,"actions":[{bad}]}}"#);
            assert!(Script::from_json(&json).is_err(), "{bad}");
        }
    }

    /// find の形の誤り (D-254)。欄の無い element と、limit の両端は通る
    #[test]
    fn find_shape_issues() {
        let issue = |extra: &str| {
            let json = format!(r#"{{"version":1,"actions":[{{"type":"find"{extra}}}]}}"#);
            shape_issue(&Script::from_json(&json).unwrap().actions[0])
        };
        let named = |extra: &str| issue(&format!(r#","process":"notepad.exe"{extra}"#));
        for (got, want) in [
            (issue(r#","process":" ""#), "find の process が空"),
            (named(r#","title":"""#), "find の title"),
            (named(r#","hwnd":0"#), "find の hwnd は 1 以上"),
            (
                named(r#","element":{"name":" "}"#),
                "find の element.name は",
            ),
            (
                named(r#","element":{"name_exact":""}"#),
                "find の element.name_exact は",
            ),
            (
                named(r#","element":{"automation_id":""}"#),
                "find の element.automation_id は",
            ),
            (
                named(r#","element":{"type":"zzz"}"#),
                "find の element.type が未知",
            ),
            (named(r#","limit":0"#), "find の limit は 1 以上 1000 以下"),
            (
                named(r#","limit":1001"#),
                "find の limit は 1 以上 1000 以下",
            ),
        ] {
            let m = got.unwrap_or_else(|| panic!("通った: {want}"));
            assert!(m.starts_with(want), "{m} / {want}");
        }
        for ok in [r#","element":{}"#, r#","limit":1"#, r#","limit":1000"#] {
            assert_eq!(named(ok), None, "{ok}");
        }
    }
}
