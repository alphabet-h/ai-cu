//! 設定を編集する TUI (D-009、D-023、D-041)。「状態 (`App`)」「更新 (`App::update`、純関数)」「描画 (`render`)」に分ける。
//! 端末の初期化と復元、イベントの読み込み、ウィンドウの列挙は `run` だけが行う。テストは `update` と `TestBackend` で行う。
//!
//! 画面は 2 ペイン: 左は見出しでまとめた項目の一覧、右は選んだ項目の詳細と編集。編集は常に右ペインの中で行い、
//! 左の一覧は動かさない。許可を広げる操作 (総スイッチを有効にする、allow を空にする、など) は確認を挟む。
//!
//! `r` で操作列 JSON を選んで検証し、確認とカウントダウンを経て実行できる (D-043)。実行は `ScriptRunner` に頼み、
//! 判定は保存済みの設定ファイルで行う。自分の端末のウィンドウには送らない (D-045)。

use std::path::{Path, PathBuf};
use std::time::Duration;

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect as TuiRect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Widget, Wrap,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::config::{
    self, Config, DiskState, EditLayer, SaveError, normalize_class, normalize_process,
};
use crate::device::{InputLock, WindowInfo};
use crate::end_session::Told;
use crate::error::AppError;
use crate::geometry::Rect;
use crate::keys::KeyCombo;
use crate::plan::normalize_newlines_crlf;
use crate::run::{BackgroundClickInfo, EndSessionInfo, FlashInfo, RunReport};
use crate::runner::{FirstBatch, PreflightReport, ScriptRunner};
use crate::script::{Action, ActionKind, Button, ClickModifier, FLASH_INTERVAL_DEFAULT_MS, Script};

pub mod theme;
pub use theme::{Theme, ThemeEnv};

/// 1 ペインに切り替える幅
pub const NARROW_WIDTH: u16 = 80;
const UNDO_LIMIT: usize = 100;
/// 実行までのカウントダウン (利用者が対象のウィンドウを前面にして、マウスから手を離す時間。D-043)
pub const RUN_COUNTDOWN_MS: u64 = 5000;
/// カウントダウン中にキーを待つ間隔 (描画の更新の粒度)
const TICK_MS: u64 = 250;
/// 実行後に、端末に届いた打鍵を読み捨てるときの猶予 (推定。D-045)
const DRAIN_GRACE_MS: u64 = 150;
/// 実行の確認で PageUp / PageDown が送る操作の数 (D-213)
const CONFIRM_PAGE: usize = 5;
/// 結果の画面に出す問題と撮影の行数の上限
const MAX_ISSUE_LINES: usize = 8;
const MAX_SHOT_LINES: usize = 5;

// ---------------------------------------------------------------------------
// 項目
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Actions,
    Processes,
    Classes,
    Regions,
    Keys,
}

impl ListKind {
    fn key(self) -> &'static str {
        match self {
            ListKind::Actions => "actions",
            ListKind::Processes => "processes",
            ListKind::Classes => "classes",
            ListKind::Regions => "regions",
            ListKind::Keys => "keys",
        }
    }

    fn name(self) -> &'static str {
        match self {
            ListKind::Actions => "操作",
            ListKind::Processes => "アプリ (プロセス)",
            ListKind::Classes => "ウィンドウクラス",
            ListKind::Regions => "画面領域",
            ListKind::Keys => "キー",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            ListKind::Actions => "チェックで選ぶ (wait は常に許可されるので対象外)",
            ListKind::Processes => "実行ファイル名。例 notepad.exe (大文字小文字と .exe は無視)",
            ListKind::Classes => "ウィンドウクラス名 (大文字小文字は無視)",
            ListKind::Regions => "x,y,w,h (物理ピクセル)。例 0,0,1920,1080",
            ListKind::Keys => "キーの組み合わせ。例 ctrl+s、alt+tab、f5",
        }
    }

    /// 重複の判定に使う比較用の値 (照合と同じ正規化)。
    fn compare_key(self, s: &str) -> String {
        match self {
            ListKind::Processes => normalize_process(s),
            ListKind::Classes => normalize_class(s),
            ListKind::Keys => s
                .parse::<KeyCombo>()
                .map(|k| k.to_string())
                .unwrap_or_else(|_| s.to_lowercase()),
            ListKind::Regions => s
                .parse::<Rect>()
                .map(|r| r.to_string())
                .unwrap_or_else(|_| s.to_string()),
            ListKind::Actions => ActionKind::parse(s)
                .map(|k| k.name().to_string())
                .unwrap_or_else(|| s.to_string()),
        }
    }
}

const KINDS: [ListKind; 5] = [
    ListKind::Actions,
    ListKind::Processes,
    ListKind::Classes,
    ListKind::Regions,
    ListKind::Keys,
];

/// チェックリストに出す操作 (wait は常に許可されるので出さない)
fn checklist_kinds() -> Vec<ActionKind> {
    ActionKind::ALL
        .into_iter()
        .filter(|k| *k != ActionKind::Wait)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    InputEnabled,
    CaptureEnabled,
    /// パスワード欄への入力 (D-090)
    PasswordInput,
    List(Side, ListKind),
    MaxActions,
    MaxDurationMs,
    MaxTextLen,
    SentinelFile,
    MouseThreshold,
    /// 撮影の制限 (D-049)
    CaptureFullScreen,
    CaptureIdleMs,
    /// 撮影の保存先のフォルダ (D-075)
    CaptureSaveDirs,
    /// 毎回の承認を求める MCP の道具 (D-078)
    McpRequireApproval,
    /// 画面を変える操作の前の枠と予告の間 (D-093)
    IndicatorEnabled,
    IndicatorLeadMs,
    /// 予告の間の静かさと、それを待つ上限 (D-184)
    IndicatorQuietMs,
    IndicatorLeadMaxMs,
    IndicatorSound,
    /// TUI の配色 (D-129)
    Theme,
}

pub fn fields() -> Vec<Field> {
    let mut v = vec![
        Field::InputEnabled,
        Field::CaptureEnabled,
        Field::PasswordInput,
    ];
    v.extend(KINDS.iter().map(|k| Field::List(Side::Allow, *k)));
    v.extend(KINDS.iter().map(|k| Field::List(Side::Deny, *k)));
    v.extend([
        Field::MaxActions,
        Field::MaxDurationMs,
        Field::MaxTextLen,
        Field::SentinelFile,
        Field::MouseThreshold,
        Field::CaptureFullScreen,
        Field::CaptureIdleMs,
        Field::CaptureSaveDirs,
        Field::McpRequireApproval,
        Field::IndicatorEnabled,
        Field::IndicatorLeadMs,
        Field::IndicatorQuietMs,
        Field::IndicatorLeadMaxMs,
        Field::IndicatorSound,
        Field::Theme,
    ]);
    v
}

/// 真偽の項目の現在の値。
fn toggle_value(c: &Config, f: Field) -> bool {
    match f {
        Field::InputEnabled => c.general.input_enabled,
        Field::CaptureEnabled => c.general.capture_enabled,
        Field::PasswordInput => c.general.password_input,
        Field::CaptureFullScreen => c.capture.full_screen,
        Field::IndicatorEnabled => c.indicator.enabled,
        Field::IndicatorSound => c.indicator.sound,
        _ => false,
    }
}

fn set_toggle(c: &mut Config, f: Field, v: bool) {
    match f {
        Field::InputEnabled => c.general.input_enabled = v,
        Field::CaptureEnabled => c.general.capture_enabled = v,
        Field::PasswordInput => c.general.password_input = v,
        Field::CaptureFullScreen => c.capture.full_screen = v,
        Field::IndicatorEnabled => c.indicator.enabled = v,
        Field::IndicatorSound => c.indicator.sound = v,
        _ => {}
    }
}

impl Field {
    pub fn key(self) -> String {
        match self {
            Field::InputEnabled => "general.input_enabled".into(),
            Field::CaptureEnabled => "general.capture_enabled".into(),
            Field::PasswordInput => "general.password_input".into(),
            Field::List(Side::Allow, k) => format!("allow.{}", k.key()),
            Field::List(Side::Deny, k) => format!("deny.{}", k.key()),
            Field::MaxActions => "limits.max_actions".into(),
            Field::MaxDurationMs => "limits.max_duration_ms".into(),
            Field::MaxTextLen => "limits.max_text_len".into(),
            Field::SentinelFile => "stop.sentinel_file".into(),
            Field::MouseThreshold => "stop.mouse_threshold_px".into(),
            Field::CaptureFullScreen => "capture.full_screen".into(),
            Field::CaptureIdleMs => "capture.min_idle_ms".into(),
            Field::CaptureSaveDirs => "capture.save_dirs".into(),
            Field::McpRequireApproval => "mcp.require_approval".into(),
            Field::IndicatorEnabled => "indicator.enabled".into(),
            Field::IndicatorLeadMs => "indicator.lead_ms".into(),
            Field::IndicatorQuietMs => "indicator.quiet_ms".into(),
            Field::IndicatorLeadMaxMs => "indicator.lead_max_ms".into(),
            Field::IndicatorSound => "indicator.sound".into(),
            Field::Theme => "tui.theme".into(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Field::InputEnabled => "実入力 (マウスとキー)",
            Field::CaptureEnabled => "画面撮影",
            Field::PasswordInput => "パスワード欄への入力",
            Field::List(_, k) => k.name(),
            Field::MaxActions => "最大の操作数",
            Field::MaxDurationMs => "最大の実行時間 (ms)",
            Field::MaxTextLen => "最大の文字数 (type・clipboard)",
            Field::SentinelFile => "停止の目印のファイル",
            Field::MouseThreshold => "停止するマウス移動 (px)",
            Field::CaptureFullScreen => "全画面の撮影",
            Field::CaptureIdleMs => "shot と focus の前の無操作 (ms)",
            Field::CaptureSaveDirs => "撮影の保存先のフォルダ",
            Field::McpRequireApproval => "毎回の承認を求める MCP の道具",
            Field::IndicatorEnabled => "操作の前の枠",
            Field::IndicatorLeadMs => "予告の間 (ミリ秒)",
            Field::IndicatorQuietMs => "静かさ (ミリ秒)",
            Field::IndicatorLeadMaxMs => "静かさを待つ上限 (ミリ秒)",
            Field::IndicatorSound => "予告の音",
            Field::Theme => "テーマ",
        }
    }

    fn section(self) -> &'static str {
        match self {
            Field::InputEnabled | Field::CaptureEnabled | Field::PasswordInput => {
                "全般 (総スイッチ)"
            }
            Field::List(Side::Allow, _) => "許可リスト (allow)",
            Field::List(Side::Deny, _) => "拒否リスト (deny)",
            Field::MaxActions | Field::MaxDurationMs | Field::MaxTextLen => "上限",
            Field::SentinelFile | Field::MouseThreshold => "緊急停止",
            Field::CaptureFullScreen | Field::CaptureIdleMs | Field::CaptureSaveDirs => {
                "撮影の制限"
            }
            Field::McpRequireApproval => "MCP",
            Field::IndicatorEnabled
            | Field::IndicatorLeadMs
            | Field::IndicatorQuietMs
            | Field::IndicatorLeadMaxMs
            | Field::IndicatorSound
            | Field::Theme => "表示",
        }
    }

    /// 左の一覧での場所「<節> > <項目>」(D-080)。狭い幅の右の枠の題と、床の fix の表示名 (`policy::tui_label`) の正
    fn location(self) -> String {
        format!("{} > {}", self.section(), self.name())
    }

    fn description(self) -> Vec<String> {
        let v: Vec<&str> = match self {
            Field::InputEnabled => vec![
                "有効にすると、ai-cu が本物のマウスとキーボードを動かせる。",
                "無効なら run はすべて拒否される (validate と --dry-run は使える)。",
            ],
            Field::CaptureEnabled => vec![
                "有効にすると、shot と screenshot で画面を撮れる。",
                "撮った画像には画面上の個人情報が写りうる。",
            ],
            Field::PasswordInput => vec![
                "有効にすると、パスワード欄 (UIA の IsPassword) にフォーカスがあるときも type と key を送れる。",
                "パスワード欄の上での右クリックとドロップ (drag の離す点) も許す。",
                "既定はオフで、パスワードは人が打つ (AI の type / key と、右クリックとドロップは終了コード 4 で断る)。",
            ],
            Field::List(Side::Allow, _) => vec![
                "空なら、この次元は制限しない。",
                "1 件でもあれば、一致したものだけを許可する (それ以外は拒否)。",
                "拒否リストに同じ値があれば、拒否が優先する。",
            ],
            Field::List(Side::Deny, _) => vec!["一致したものを常に拒否する (許可リストより強い)。"],
            Field::MaxActions => vec!["1 回の操作列に書ける操作の数の上限。"],
            Field::MaxDurationMs => vec![
                "1 回の実行にかけてよい時間の上限。",
                "実行の余裕 1000 ms より大きい値にする。",
            ],
            Field::MaxTextLen => vec![
                "1 回の type で入力できる文字数、",
                "clipboard で置ける文字数 (CRLF にそろえる前の数) の上限。",
            ],
            Field::SentinelFile => vec![
                "このファイルが存在したら、実行を止める (絶対パス)。",
                "空なら使わない。",
            ],
            Field::MouseThreshold => {
                vec!["ai-cu が動かした位置から、これより離れてマウスが動いたら止める。"]
            }
            Field::CaptureFullScreen => vec![
                "有効にすると、region を省略した撮影と、画面全体を覆う矩形の撮影を許す。",
                "無効なら、対象のウィンドウなど一部の領域しか撮れない (作業中の画面が丸ごと写るのを防ぐ)。",
            ],
            Field::CaptureIdleMs => vec![
                "shot、pixel、focus (操作列でウィンドウを前面にする) の直前に、人の最後の入力からこれ以上の無操作を求める (ミリ秒)。",
                "満たさなければ撮らず、色も読まず、前面にもせずに終了コード 10 で断る。0 なら求めない。ai-cu 自身の run の直後も数える。",
                "restore (最小化の窓を戻す) と clipboard (クリップボードに文字を置く) の直前にも、前面によらず求める (満たさなければ戻さず、置かずに 10)。",
            ],
            Field::CaptureSaveDirs => vec![
                "撮影の保存先を、このフォルダのどれかの下に限る。",
                "絶対パスを ; で区切る。空なら制限なし。",
            ],
            Field::McpRequireApproval => vec![
                "書いた道具を呼ぶたびに、クライアント (Claude Code) が人に確認を出す (auto のモードや allow のルールでも省かない)。",
                "ai-cu の守りではなく客への依頼で、対応しない客は無視する。",
                "設定の変更は客が道具の一覧を取り直したとき (Claude Code では /mcp の再接続) に効く。",
                "道具の名前を , で区切る。",
            ],
            Field::IndicatorEnabled => vec![
                "有効にすると、画面を変える操作 (マウス、キー、文字入力、focus、close、resize、minimize、restore、clipboard、end_session、background_click、flash) の前に、画面の縁に青い枠と案内の札を出す。",
                "枠が出ていなければ予告の間を待ってから動かす。無効なら予告の間も音も無い。",
                "どれかの層で有効なら出す (追加の層 (--config など) に [indicator] が無ければ、その層は既定の有効で加わる)。",
            ],
            Field::IndicatorLeadMs => vec![
                "枠を出してから最初の操作までの予告の間 (ミリ秒)。0 なら待たない。",
                "枠が予告の間より前から出ていれば待たず、出て間もなければ残りだけ待つ。",
                "その間に人が触れても即座には止めず、静かになるのを待ってから動く。",
                "静かさを待つ上限までに静かにならなければ、何も送らずに止まる (終了コード 10)。",
                "層の最大を使う (上の層は延ばせるが縮められない)。",
                "TUI からの実行は枠を出すが待たず、予告の音も鳴らない (実行前のカウントダウンがあるため)。",
            ],
            Field::IndicatorQuietMs => vec![
                "動き始める直前に要る、人の入力の無い長さ (ミリ秒)。",
                "0 なら求めない。予告の間に人が触れたら、この長さだけ静かになるのを待つ。",
                "0 でなければ、capture.min_idle_ms より短くても実効はその長さ。",
                "層の最大を使う (上の層は延ばせるが縮められない)。",
            ],
            Field::IndicatorLeadMaxMs => vec![
                "予告の間に静かになるのを待つ上限 (ミリ秒)。",
                "枠を出してから数え、枠が先から出ていればその分縮む。",
                "それまでに静かにならなければ、何も送らずに止まる (終了コード 10)。",
                "予告の間より短ければ予告の間に寄せる。",
                "実効の静かさがこれ以上なら、予告の間のどの入力でも止まる。",
                "層の最小を使う (上の層は縮められるが延ばせない)。",
                "延ばすと、人が触れていても動き出す場面が増えるため。",
            ],
            Field::IndicatorSound => vec![
                "有効にすると、予告の間に入るとき (待つときだけ) に Windows の通知音を 1 回鳴らす。",
                "操作の前の枠が無効なら鳴らない。どれかの層で有効なら鳴らす。",
            ],
            Field::Theme => vec![
                "TUI の配色。auto は環境で選ぶ (NO_COLOR なら mono、VT が使えなければ ansi、それ以外は calm)。明るい背景なら calm-light。",
                "calm と calm-light は VT が使えない端末では ansi で表示する。ansi は端末の 16 色、mono は色を使わない。",
                "切り替えるとその場で反映される。許可には関わらない。",
            ],
        };
        let mut out: Vec<String> = v.into_iter().map(String::from).collect();
        if let Field::List(_, k) = self {
            out.push(format!("書き方: {}", k.hint()));
        }
        let limit = match self {
            Field::IndicatorLeadMs => Some(config::INDICATOR_LEAD_MAX_MS),
            Field::IndicatorQuietMs => Some(config::INDICATOR_QUIET_MS_LIMIT),
            Field::IndicatorLeadMaxMs => Some(config::INDICATOR_LEAD_MAX_MS_LIMIT),
            _ => None,
        };
        if let Some(limit) = limit {
            out.push(format!("上限 {limit} (超えると保存しない)。"));
        }
        out
    }

    fn is_list(self) -> bool {
        matches!(self, Field::List(..))
    }
}

fn list_mut(cfg: &mut Config, side: Side, kind: ListKind) -> &mut Vec<String> {
    let rules = match side {
        Side::Allow => &mut cfg.allow,
        Side::Deny => &mut cfg.deny,
    };
    match kind {
        ListKind::Actions => &mut rules.actions,
        ListKind::Processes => &mut rules.processes,
        ListKind::Classes => &mut rules.classes,
        ListKind::Regions => &mut rules.regions,
        ListKind::Keys => &mut rules.keys,
    }
}

pub fn list_ref(cfg: &Config, side: Side, kind: ListKind) -> &Vec<String> {
    let rules = match side {
        Side::Allow => &cfg.allow,
        Side::Deny => &cfg.deny,
    };
    match kind {
        ListKind::Actions => &rules.actions,
        ListKind::Processes => &rules.processes,
        ListKind::Classes => &rules.classes,
        ListKind::Regions => &rules.regions,
        ListKind::Keys => &rules.keys,
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "有効" } else { "無効" }
}

/// 左ペインに出す短い値。
fn short_value(cfg: &Config, f: Field) -> String {
    match f {
        Field::InputEnabled => on_off(cfg.general.input_enabled).into(),
        Field::CaptureEnabled => on_off(cfg.general.capture_enabled).into(),
        Field::PasswordInput => on_off(cfg.general.password_input).into(),
        Field::List(side, kind) => {
            let l = list_ref(cfg, side, kind);
            match (l.len(), side) {
                (0, Side::Allow) => "制限なし".into(),
                (0, Side::Deny) => "なし".into(),
                (n, _) => format!("{n} 件: {}", l.join(", ")),
            }
        }
        Field::MaxActions => cfg.limits.max_actions.to_string(),
        Field::MaxDurationMs => cfg.limits.max_duration_ms.to_string(),
        Field::MaxTextLen => cfg.limits.max_text_len.to_string(),
        Field::SentinelFile => {
            if cfg.stop.sentinel_file.is_empty() {
                "使わない".into()
            } else {
                cfg.stop.sentinel_file.clone()
            }
        }
        Field::MouseThreshold => cfg.stop.mouse_threshold_px.to_string(),
        Field::CaptureFullScreen => on_off(cfg.capture.full_screen).into(),
        Field::CaptureIdleMs => cfg.capture.min_idle_ms.to_string(),
        Field::CaptureSaveDirs => {
            if cfg.capture.save_dirs.is_empty() {
                "制限なし".into()
            } else {
                cfg.capture.save_dirs.join(";")
            }
        }
        Field::McpRequireApproval => {
            if cfg.mcp.require_approval.is_empty() {
                "なし".into()
            } else {
                cfg.mcp.require_approval.join(", ")
            }
        }
        Field::IndicatorEnabled => on_off(cfg.indicator.enabled).into(),
        Field::IndicatorLeadMs => cfg.indicator.lead_ms.to_string(),
        Field::IndicatorQuietMs => cfg.indicator.quiet_ms.to_string(),
        Field::IndicatorLeadMaxMs => cfg.indicator.lead_max_ms.to_string(),
        Field::IndicatorSound => on_off(cfg.indicator.sound).into(),
        Field::Theme => cfg.tui.theme.as_str().into(),
    }
}

/// 項目の値の表示。`short_value` に、環境で決まる情報を添える。
/// テーマは、`auto` なら選ばれたテーマを `(auto: calm)` の形で添え、VT が無くて RGB のテーマから落ちたときは落ち先を添える (D-129)
fn shown_value(app: &App, f: Field) -> String {
    match f {
        Field::Theme => {
            let chosen = app.config.tui.theme;
            let resolved = app.theme().name;
            if chosen == config::ThemeName::Auto {
                format!("(auto: {})", resolved.as_str())
            } else if chosen == resolved {
                chosen.as_str().into()
            } else {
                format!("{}→{}", chosen.as_str(), resolved.as_str())
            }
        }
        _ => short_value(&app.config, f),
    }
}

/// `,` で区切った MCP の道具の名前の入力を、trim して空を捨てた一覧にする (検査は `config::normalized_mcp_tools`)。
fn split_mcp_tools(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

/// `;` で区切った保存先のフォルダの入力を、trim して空を捨てた一覧にする。
fn split_save_dirs(s: &str) -> Vec<String> {
    s.split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(String::from)
        .collect()
}

fn scalar_text(cfg: &Config, f: Field) -> String {
    match f {
        Field::SentinelFile => cfg.stop.sentinel_file.clone(),
        Field::CaptureSaveDirs => cfg.capture.save_dirs.join(";"),
        Field::McpRequireApproval => cfg.mcp.require_approval.join(", "),
        _ => short_value(cfg, f),
    }
}

fn field_changed(a: &Config, b: &Config, f: Field) -> bool {
    match f {
        Field::List(side, kind) => list_ref(a, side, kind) != list_ref(b, side, kind),
        _ => scalar_text(a, f) != scalar_text(b, f),
    }
}

// ---------------------------------------------------------------------------
// 入力の検証 (その場で結果を出す)
// ---------------------------------------------------------------------------

/// 入力の検証の結果。`Ok` は保存する表記、`warning` は通すが注意を出すもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub value: Result<String, String>,
    pub warning: Option<String>,
}

pub fn check_list_input(side: Side, kind: ListKind, input: &str) -> Checked {
    let s = input.trim();
    let value = match kind {
        ListKind::Actions => ActionKind::parse(s)
            .filter(|k| *k != ActionKind::Wait)
            .map(|k| k.name().to_string())
            .ok_or_else(|| format!("未知の操作名: {s:?}")),
        ListKind::Processes | ListKind::Classes => {
            if s.is_empty() {
                Err("名前を入力する".into())
            } else {
                Ok(s.to_string())
            }
        }
        ListKind::Regions => s.parse::<Rect>().map(|r| r.to_string()),
        ListKind::Keys => s.parse::<KeyCombo>().map(|k| k.to_string()),
    };
    let warning = match (kind, &value) {
        (ListKind::Keys, Ok(v)) if side == Side::Allow => v
            .parse::<KeyCombo>()
            .ok()
            .and_then(|k| k.builtin_denied())
            .map(|_| "組み込みの拒否に当たるので、許可リストに入れても効かない".to_string()),
        (ListKind::Processes, Ok(v)) if v.contains(['\\', '/']) => {
            Some("パスの部分は無視され、ファイル名だけで比べる".into())
        }
        (ListKind::Processes, Ok(v)) if v.contains('.') && !v.to_lowercase().ends_with(".exe") => {
            Some(".exe 以外の拡張子は、そのまま名前の一部として比べる".into())
        }
        _ => None,
    };
    Checked { value, warning }
}

pub fn check_scalar_input(f: Field, input: &str) -> Checked {
    let s = input.trim();
    let positive = |name: &str| -> Result<String, String> {
        s.parse::<u32>()
            .ok()
            .filter(|v| *v > 0)
            .map(|v| v.to_string())
            .ok_or_else(|| format!("{name}は 1 以上の整数"))
    };
    let millis = |name: &str| -> Result<String, String> {
        s.parse::<u64>()
            .ok()
            .filter(|v| *v <= i64::MAX as u64)
            .map(|v| v.to_string())
            .ok_or_else(|| format!("{name}は 0 以上の整数 (ミリ秒)"))
    };
    let value = match f {
        Field::MaxActions => positive("最大の操作数"),
        Field::MaxTextLen => positive("最大の文字数"),
        Field::MouseThreshold => positive("移動の閾値"),
        Field::CaptureIdleMs => millis("無操作の時間"),
        // 上限 (config::INDICATOR_LEAD_MAX_MS、INDICATOR_QUIET_MS_LIMIT、INDICATOR_LEAD_MAX_MS_LIMIT) は
        // 保存の経路 (request_save の Layer::from_config) が断る。判定を 2 か所にしない (D-184)
        Field::IndicatorLeadMs => millis("予告の間"),
        Field::IndicatorQuietMs => millis("静かさ"),
        Field::IndicatorLeadMaxMs => millis("静かさを待つ上限"),
        Field::MaxDurationMs => {
            let margin = crate::validate::DEADLINE_MARGIN_MS;
            s.parse::<u64>()
                .ok()
                .filter(|v| *v > margin && *v <= i64::MAX as u64)
                .map(|v| v.to_string())
                .ok_or_else(|| format!("{margin} より大きい整数"))
        }
        Field::SentinelFile => {
            if !s.is_empty() && config::check_setting_abs_path("stop.sentinel_file", s).is_err() {
                Err("絶対パスで書く (環境変数の展開はしない)。空にすると使わない".into())
            } else {
                Ok(s.to_string())
            }
        }
        Field::CaptureSaveDirs => {
            let dirs = split_save_dirs(s);
            config::normalized_save_dirs(&dirs).map(|_| dirs.join(";"))
        }
        Field::McpRequireApproval => {
            let tools = split_mcp_tools(s);
            config::normalized_mcp_tools(&tools).map(|_| tools.join(", "))
        }
        _ => Err("この項目は入力欄で編集しない".into()),
    };
    Checked {
        value,
        warning: None,
    }
}

// ---------------------------------------------------------------------------
// 保存前の要約: 許可を広げる変更と、知らせを弱める変更
// ---------------------------------------------------------------------------

/// 保存済みの設定 `old` から `new` への変更のうち、許可を広げるか知らせを弱める (どちらも安全を緩める) ものの説明。
pub fn widening_changes(old: &Config, new: &Config) -> Vec<String> {
    let mut out = Vec::new();
    if !old.general.input_enabled && new.general.input_enabled {
        out.push("実入力を有効にする".to_string());
    }
    if !old.general.capture_enabled && new.general.capture_enabled {
        out.push("画面撮影を有効にする".to_string());
    }
    if !old.general.password_input && new.general.password_input {
        out.push("パスワード欄への入力を許す".to_string());
    }
    if !old.capture.full_screen && new.capture.full_screen {
        out.push("全画面の撮影を有効にする".to_string());
    }
    if new.capture.min_idle_ms < old.capture.min_idle_ms {
        out.push(format!(
            "無操作の時間を短くする (人の操作中でも shot、pixel、focus を断りにくくなる。{} → {} ms)",
            old.capture.min_idle_ms, new.capture.min_idle_ms
        ));
    }
    // 知らせを弱める変更 (D-093)
    if old.indicator.enabled && !new.indicator.enabled {
        out.push("操作の前の枠をやめる (知らせを弱める。予告の間と音も無くなる)".to_string());
    }
    if new.indicator.lead_ms < old.indicator.lead_ms {
        out.push(format!(
            "予告の間を短くする (知らせを弱める。{} → {} ms)",
            old.indicator.lead_ms, new.indicator.lead_ms
        ));
    }
    // 静かさを縮めるのは知らせを弱め、待つ上限を延ばすのは人が触れていても動き出す場面を増やす
    // (合成で lead_max_ms の最小を取るのと同じ理由。D-184)
    if new.indicator.quiet_ms < old.indicator.quiet_ms {
        out.push(format!(
            "人が離れてから動くまでを短くする (知らせを弱める。{} → {} ms)",
            old.indicator.quiet_ms, new.indicator.quiet_ms
        ));
    }
    if new.indicator.lead_max_ms > old.indicator.lead_max_ms {
        out.push(format!(
            "人が触れていても動き出すまでの上限を延ばす (安全を緩める。{} → {} ms)",
            old.indicator.lead_max_ms, new.indicator.lead_max_ms
        ));
    }
    if old.indicator.sound && !new.indicator.sound {
        out.push("予告の音をやめる (知らせを弱める)".to_string());
    }
    for kind in KINDS {
        let (o, n) = (
            list_ref(old, Side::Allow, kind),
            list_ref(new, Side::Allow, kind),
        );
        let key = |s: &String| kind.compare_key(s);
        if !o.is_empty() && n.is_empty() {
            out.push(format!(
                "許可リストの{}を空にする (制限なしになる)",
                kind.name()
            ));
        } else if !o.is_empty() {
            let added: Vec<&String> = n
                .iter()
                .filter(|x| !o.iter().any(|y| key(y) == key(x)))
                .collect();
            if !added.is_empty() {
                out.push(format!(
                    "許可リストの{}に追加: {}",
                    kind.name(),
                    added
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        let (o, n) = (
            list_ref(old, Side::Deny, kind),
            list_ref(new, Side::Deny, kind),
        );
        let removed: Vec<&String> = o
            .iter()
            .filter(|x| !n.iter().any(|y| key(y) == key(x)))
            .collect();
        if !removed.is_empty() {
            out.push(format!(
                "拒否リストの{}から削除: {}",
                kind.name(),
                removed
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    if new.limits.max_actions > old.limits.max_actions {
        out.push(format!(
            "最大の操作数を上げる ({} → {})",
            old.limits.max_actions, new.limits.max_actions
        ));
    }
    if new.limits.max_duration_ms > old.limits.max_duration_ms {
        out.push(format!(
            "最大の実行時間を延ばす ({} → {})",
            old.limits.max_duration_ms, new.limits.max_duration_ms
        ));
    }
    if new.limits.max_text_len > old.limits.max_text_len {
        out.push(format!(
            "最大の文字数を上げる ({} → {})",
            old.limits.max_text_len, new.limits.max_text_len
        ));
    }
    if new.stop.mouse_threshold_px > old.stop.mouse_threshold_px {
        out.push(format!(
            "停止するマウス移動を大きくする (止まりにくくなる。{} → {})",
            old.stop.mouse_threshold_px, new.stop.mouse_threshold_px
        ));
    }
    if !old.stop.sentinel_file.is_empty() && new.stop.sentinel_file.is_empty() {
        out.push("停止の目印のファイルをやめる".to_string());
    }
    let (o, n) = (&old.capture.save_dirs, &new.capture.save_dirs);
    if !o.is_empty() && n.is_empty() {
        out.push("撮影の保存先の制限をやめる".to_string());
    } else if !o.is_empty() {
        // 旧のどのフォルダの下にも無い新のフォルダが「足す」。畳めなければ安全側で全部を並べる
        let added: Vec<&str> = match (
            config::normalized_save_dirs(o),
            config::normalized_save_dirs(n),
        ) {
            (Ok(od), Ok(nd)) => n
                .iter()
                .zip(&nd)
                .filter(|(_, p)| !od.iter().any(|d| crate::image::path_within(p, d)))
                .map(|(s, _)| s.as_str())
                .collect(),
            _ => n.iter().map(String::as_str).collect(),
        };
        if !added.is_empty() {
            out.push(format!(
                "撮影の保存先のフォルダを足す ({})",
                added.join(", ")
            ));
        }
    }
    // 正規化は config::normalized_mcp_tools の 1 か所。古い側が読めない値なら、古い設定では効いていなかったので挙げない
    if let (Ok(o), Ok(n)) = (
        config::normalized_mcp_tools(&old.mcp.require_approval),
        config::normalized_mcp_tools(&new.mcp.require_approval),
    ) {
        let removed: Vec<&str> = o
            .iter()
            .filter(|t| !n.contains(t))
            .map(String::as_str)
            .collect();
        if !removed.is_empty() {
            out.push(format!(
                "毎回の承認をやめる MCP の道具: {}",
                removed.join(", ")
            ));
        }
    }
    out
}

/// 保存の直前に、ファイルが TUI の外で変わっていたときの確認の行 (D-213)。
/// `now` は今のファイルの状態、`cfg` はこれから書く設定。許可を広げる変更は、開いたときの値ではなく
/// 今のファイルと比べる (人が後から足した deny が消えることを見せる)
fn overwrite_lines(path: &Path, now: &DiskState, cfg: &Config) -> Vec<String> {
    let mut lines = vec![format!(
        "開いた後 (か前の保存の後) に、このファイルが TUI の外で変わった: {}",
        path.display()
    )];
    let (base, answer) = match now.config() {
        Ok(None) => {
            lines.push("今はファイルが無い。y で作り直す".into());
            (Config::default(), "y で上書きする")
        }
        Ok(Some(disk)) => {
            let names: Vec<String> = fields()
                .into_iter()
                .filter(|f| field_changed(&disk, cfg, *f))
                .map(Field::location)
                .collect();
            lines.push(if names.is_empty() {
                "このまま保存しても、今のファイルから変わる項目は無い".into()
            } else {
                format!(
                    "このまま保存すると、今のファイルから変わる項目: {}",
                    names.join("、")
                )
            });
            (disk, "y で上書きする (今のファイルは .bak に残る)")
        }
        Err(why) => {
            lines.push(format!("今のファイルは設定として読めない: {why}"));
            (
                Config::default(),
                "y で上書きする (雛形から書き直し、今のファイルは .broken-<時刻>.bak に残る)",
            )
        }
    };
    lines.extend(
        widening_changes(&base, cfg)
            .iter()
            .map(|w| format!("⚠ {w}")),
    );
    lines.push(answer.into());
    lines.push(
        "今のファイルから編集し直すなら、取りやめて q で閉じ (破棄して終了)、開き直す".into(),
    );
    lines
}

/// 実入力が有効で、対象のアプリと画面がまったく絞られていないか。
pub fn unrestricted(cfg: &Config) -> bool {
    cfg.general.input_enabled
        && cfg.allow.processes.is_empty()
        && cfg.allow.classes.is_empty()
        && cfg.allow.regions.is_empty()
}

// ---------------------------------------------------------------------------
// 1 行の入力欄
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineEditor {
    chars: Vec<char>,
    cursor: usize,
    /// 開いた直後で、最初の文字の入力で全体を置き換える
    fresh: bool,
}

impl LineEditor {
    pub fn new(initial: &str) -> Self {
        let chars: Vec<char> = initial.chars().collect();
        LineEditor {
            cursor: chars.len(),
            fresh: !chars.is_empty(),
            chars,
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    /// キーを処理する。処理したら true。
    pub fn handle(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match k.code {
            // AltGr は CONTROL と ALT の組で届くので、文字として受け付ける
            KeyCode::Char(c) if !c.is_control() && (!ctrl || alt) => {
                if self.fresh {
                    self.chars.clear();
                    self.cursor = 0;
                }
                self.chars.insert(self.cursor, c);
                self.cursor += 1;
            }
            KeyCode::Char('u') if ctrl => {
                self.chars.clear();
                self.cursor = 0;
            }
            KeyCode::Backspace => {
                if self.fresh {
                    self.chars.clear();
                    self.cursor = 0;
                } else if self.cursor > 0 {
                    self.cursor -= 1;
                    self.chars.remove(self.cursor);
                }
            }
            KeyCode::Delete => {
                if self.fresh {
                    self.chars.clear();
                    self.cursor = 0;
                } else if self.cursor < self.chars.len() {
                    self.chars.remove(self.cursor);
                }
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.chars.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.chars.len(),
            _ => return false,
        }
        self.fresh = false;
        true
    }

    /// 幅 `width` の欄に出す文字列と、欄の左端からのカーソルの表示位置。長い値は横にずらす。
    pub fn view(&self, width: usize) -> (String, usize) {
        let width = width.max(1);
        let w = |c: &char| c.width().unwrap_or(0);
        let before: usize = self.chars[..self.cursor].iter().map(w).sum();
        let mut start = 0;
        let mut offset = 0;
        while before - offset >= width && start < self.cursor {
            offset += w(&self.chars[start]);
            start += 1;
        }
        let mut shown = String::new();
        let mut used = 0;
        for c in &self.chars[start..] {
            if used + w(c) > width {
                break;
            }
            used += w(c);
            shown.push(*c);
        }
        (shown, before - offset)
    }
}

// ---------------------------------------------------------------------------
// 状態
// ---------------------------------------------------------------------------

/// 候補の一覧に出すウィンドウ (TUI の外で列挙して渡す)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCandidate {
    pub process: String,
    pub class: String,
    pub title: String,
}

/// 編集するファイルの種類 (D-029)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    /// どの層のファイルか (題名の札に出す。`ConfigPaths::edit_target` が決める。D-213)
    pub layer: EditLayer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Ok,
    Warn,
    Error,
}

/// 入力の錠 (D-113) の持ち方 (D-147)。TUI は開いている間ずっと錠を持ち、別の ai-cu の画面を変える操作を
/// TUI の編集に届かせない。判断は `hold_input_lock` の 1 か所で、`run` は試す・解くだけ
#[derive(Debug, Clone, PartialEq)]
pub enum LockState {
    /// 持っている (`App::new` の既定)
    Held,
    /// 持てていない (別の ai-cu の実行中か、別の TUI が開いている)。Ctrl+C 以外の打鍵を捨てる
    Waiting,
    /// 錠を開けない・試せない (権限の違う ai-cu が先に作った錠など)。編集は許し、警告を出し続ける。
    /// その TUI の間は取り直さない
    Unavailable { error: String },
}

/// 確認のあとに行う操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    Enable(Field),
    SetList(Side, ListKind, Vec<String>),
    Save {
        then_quit: bool,
    },
    /// ファイルが TUI の外で変わっていたのを見せた後の上書き。`seen` は見せた中身で、`y` で新しい基準になる (D-213)
    Overwrite {
        then_quit: bool,
        seen: DiskState,
    },
}

/// 候補の一覧の 1 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub value: String,
    pub detail: String,
}

/// 操作列 JSON の候補 (TUI の外で列挙して渡す)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCandidate {
    pub name: String,
    pub path: PathBuf,
}

/// 実行の要求 (`Effect::RunScript`)。事前検査で見た操作列をそのまま走らせる。
#[derive(Debug, Clone, PartialEq)]
pub struct RunRequest {
    pub report: PreflightReport,
    /// 武装の瞬間の前面 (自分の端末)。届く先がこれなら送らない (D-045)。取れなければ実行しない
    pub self_window: WindowInfo,
}

/// 右ペインの上に重ねて出すもの。
#[derive(Debug, Clone, PartialEq)]
pub enum Overlay {
    None,
    /// 数値と文字列、リストの値の編集 (`item` が Some なら既存の値の書き換え)
    Edit {
        field: Field,
        item: Option<usize>,
        editor: LineEditor,
    },
    /// 操作のチェックリスト
    Checklist {
        side: Side,
        checked: Vec<bool>,
        cursor: usize,
    },
    /// 候補から選ぶか、入力欄で絞り込んで手入力する
    Picker {
        side: Side,
        kind: ListKind,
        filter: LineEditor,
        cursor: usize,
    },
    Confirm {
        title: String,
        lines: Vec<String>,
        pending: Pending,
    },
    QuitDialog,
    Help,
    /// 操作列 JSON を一覧から選ぶか、パスを手入力する (D-043)
    ScriptPicker {
        filter: LineEditor,
        cursor: usize,
    },
    /// 事前検査の結果を見て、`y` で武装する。`top` は操作の一覧の先頭に出す番号 (0 から件数 - 1。
    /// 一覧が入りきるときは使わない。D-213)
    RunConfirm {
        report: PreflightReport,
        top: usize,
    },
    /// 実行までのカウントダウン。`self_window` は武装の瞬間の前面 (`set_self_window` で入る)
    Countdown {
        report: PreflightReport,
        remaining_ms: u64,
        self_window: Option<WindowInfo>,
    },
    /// 同期で実行している間に 1 回だけ描く
    Running {
        report: PreflightReport,
    },
    /// 検査と実行の結果。Enter と Esc 以外のキーは無視する
    RunResult {
        title: String,
        lines: Vec<String>,
        ok: bool,
    },
}

/// 更新の結果、呼び出し側 (`run`) にしてほしいこと。
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    None,
    Save,
    /// 保存し、成功したら終了する (失敗したら開いたまま)
    SaveAndQuit,
    Quit,
    /// 開いているウィンドウを列挙して `set_windows` で渡す
    LoadWindows,
    /// 作業ディレクトリの操作列 JSON を列挙して `set_scripts` で渡す
    LoadScripts,
    /// この操作列を事前検査して `on_preflight` で渡す (装置に触れない)
    Preflight(PathBuf),
    /// 前面のウィンドウ (自分の端末) を取って `set_self_window` で渡す
    ArmRun,
    /// 実行して `on_run_finished` で渡す。その前に 1 回描く
    RunScript(Box<RunRequest>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub target: Target,
    pub config: Config,
    saved: Config,
    /// 左ペインで選んでいる項目 (`fields()` の添字)
    pub selected: usize,
    pub focus: Focus,
    /// 右ペインのリストの行 (値の行の後ろに「＋ 追加」の行がある)
    pub row: usize,
    pub overlay: Overlay,
    pub status: String,
    pub status_kind: StatusKind,
    undo: Vec<Config>,
    pub windows: Option<Vec<WindowCandidate>>,
    /// 領域の雛形 (名前, 矩形)
    pub screens: Vec<(String, Rect)>,
    /// 開いたファイルが読めなかったので、変更が無くても未保存として扱う印。
    /// 雛形で置き換えるかどうかは、保存の直前に読んだ中身で決まる (`config::save_if_unchanged`。D-213)
    pub replace_broken: bool,
    /// 開いたとき (か前の保存) のファイルの状態。保存の直前に、ここから変わっていないかを比べる (D-213)
    disk: DiskState,
    /// 作業ディレクトリの操作列 JSON (None は未読み込み)
    pub scripts: Option<Vec<ScriptCandidate>>,
    /// 最後に検査した操作列 (次に開いたとき入力欄に入れておく)
    last_script: Option<PathBuf>,
    /// 配色の選び方が頼る環境 (`NO_COLOR`、VT の可否)。`run` が 1 回だけ読んで入れる (D-129)
    pub env: ThemeEnv,
    /// 入力の錠の持ち方 (D-147)。`run` が起動で `begin_lock_wait` にし、`hold_input_lock` が進める
    pub lock: LockState,
    /// 待ちの知らせで上書きした前の知らせ (文と種類)。Some なら待ちの知らせを出している (D-147)
    lock_saved_status: Option<(String, StatusKind)>,
    /// `Unavailable` の間にメッセージの行へ出し続ける警告の文 (`hold_input_lock` の Err の腕が組む。D-147)
    lock_unavailable_notice: String,
}

/// RGB の配色を選んだのに VT が使えず、ansi で描いているときの知らせ (D-129)
const FELL_BACK_MSG: &str = "VT が使えないので ansi の配色で表示している";

/// 入力の錠を持てていない間の知らせ (D-147)
const LOCK_WAIT_MSG: &str = "別の ai-cu が画面を操作中か、別の TUI が開いている。終わるまでキーを受け付けない (Ctrl+C で終了)";

/// 入力の錠を開けない・試せないときの警告の頭 (D-147)。後ろに理由が付く
const LOCK_UNAVAILABLE_MSG: &str = "入力の錠を開けないので、別の ai-cu の打鍵を防げない";

/// 雛形 (`config::TEMPLATE`。D-117 の deny.processes つき) の値。
/// 読めることは `config_template_parses_to_default` が保証するが、万一のときも TUI を落とさず既定に落とす
fn template_config() -> Config {
    Config::parse(config::TEMPLATE).unwrap_or_default()
}

/// 新規と読めない設定の置き換えで、編集の値を雛形にする (D-117)。基準 (`saved`) は既定のまま。
/// 取り消しの積みに既定を入れるので、`u` で既定 (ディスクで効いている値) に戻れる
fn open_with_template(app: &mut App) {
    app.undo.push(app.config.clone());
    app.config = template_config();
}

impl App {
    pub fn new(target: Target, config: Config) -> App {
        App {
            target,
            saved: config.clone(),
            config,
            selected: 0,
            focus: Focus::Left,
            row: 0,
            overlay: Overlay::None,
            status: String::new(),
            status_kind: StatusKind::Info,
            undo: Vec::new(),
            windows: None,
            screens: Vec::new(),
            replace_broken: false,
            disk: DiskState::Missing,
            scripts: None,
            last_script: None,
            env: ThemeEnv::default(),
            lock: LockState::Held,
            lock_saved_status: None,
            lock_unavailable_notice: String::new(),
        }
    }

    /// 錠を待つ状態にする (D-147)。メッセージの行には触れない (知らせは取れなかったときに `hold_input_lock` が出す)。
    /// `run` の起動とテストの前準備に使う
    pub fn begin_lock_wait(&mut self) {
        self.lock = LockState::Waiting;
    }

    /// `run` がイベントを時間つきで待つか (真なら `poll`、偽なら `read`)。カウントダウンの間と、
    /// 錠を待つ間 (取り直しの試みを周回させる。D-147)
    pub fn wants_tick(&self) -> bool {
        self.counting_down() || self.lock == LockState::Waiting
    }

    /// 実行のカウントダウン中か (判定はここ 1 か所。`wants_tick` と `step` が使う。D-148)
    fn counting_down(&self) -> bool {
        matches!(self.overlay, Overlay::Countdown { .. })
    }

    /// `Unavailable` の警告をメッセージの行に出し直す (文は `hold_input_lock` が組んだもの。D-147)
    fn show_lock_unavailable(&mut self) {
        let text = self.lock_unavailable_notice.clone();
        self.set_status(StatusKind::Warn, text);
    }

    /// 描画に使う配色。編集中の設定の `[tui] theme` と環境から選ぶ (その場で反映。D-129)
    pub fn theme(&self) -> &'static Theme {
        theme::resolve(self.config.tui.theme, self.env)
    }

    /// ファイルから読む。無ければ・読めなければ雛形 (D-117) の値で開く。
    /// 基準 (saved) は既定 (ディスクで効いている値。D-018 の閉じる側)。読めなければ復旧の導線を状態行に出す。
    pub fn load(target: Target) -> App {
        // 設定と比べる基準を同じバイトから作る (読み直すと、間の変更を見落とす。D-213)
        let disk = DiskState::read(&target.path);
        let mut app = match disk.config() {
            Ok(Some(cfg)) => App::new(target, cfg),
            Ok(None) => {
                let mut app = App::new(target, Config::default());
                open_with_template(&mut app);
                app.set_status(
                    StatusKind::Info,
                    "新しい設定ファイル (まだ無い)。雛形の値で表示中。s で作成する",
                );
                app
            }
            Err(why) => {
                let mut app = App::new(target, Config::default());
                open_with_template(&mut app);
                app.replace_broken = true;
                app.set_status(
                    StatusKind::Warn,
                    format!("読めない: {why} / 雛形の値で表示中。s で保存すると置き換え、元は .broken-<時刻>.bak に残る"),
                );
                app
            }
        };
        app.disk = disk;
        app
    }

    fn set_status(&mut self, kind: StatusKind, text: impl Into<String>) {
        self.status_kind = kind;
        self.status = text.into();
    }

    pub fn dirty(&self) -> bool {
        self.config != self.saved || self.replace_broken
    }

    /// 保存済みと違う項目の数
    pub fn changed_count(&self) -> usize {
        fields()
            .into_iter()
            .filter(|f| field_changed(&self.config, &self.saved, *f))
            .count()
    }

    pub fn field(&self) -> Field {
        fields()[self.selected]
    }

    pub fn set_windows(&mut self, list: Vec<WindowCandidate>) {
        self.windows = Some(list);
    }

    /// 操作列 JSON の一覧を受け取る。読めなければ空の一覧にして、状態行に理由を出す。
    pub fn set_scripts(&mut self, list: Result<Vec<ScriptCandidate>, String>) {
        match list {
            Ok(l) => self.scripts = Some(l),
            Err(e) => {
                self.scripts = Some(Vec::new());
                self.set_status(StatusKind::Error, format!("一覧を読めない: {e}"));
            }
        }
    }

    /// 一覧のうち、名前に絞り込みの文字列を含むもの (大文字小文字は無視)。
    /// 開いた直後 (`fresh`、前回のパスが入っているだけ) は絞り込まない。
    pub fn script_rows(&self, filter: &LineEditor) -> Vec<&ScriptCandidate> {
        let f = if filter.fresh {
            String::new()
        } else {
            filter.text().trim().to_lowercase()
        };
        self.scripts
            .iter()
            .flatten()
            .filter(|s| f.is_empty() || s.name.to_lowercase().contains(&f))
            .collect()
    }

    /// 事前検査の結果を受け取る。通れば確認の画面、問題があれば結果の画面 (武装できない)。
    pub fn on_preflight(&mut self, result: Result<PreflightReport, AppError>) {
        match result {
            Err(e) => {
                self.overlay = Overlay::RunResult {
                    title: "検査できない".into(),
                    lines: error_lines(&e, None),
                    ok: false,
                };
                self.set_status(StatusKind::Error, format!("検査できない: {e}"));
            }
            Ok(report) => {
                self.last_script = Some(report.path.clone());
                if report.runnable() {
                    self.set_status(
                        StatusKind::Info,
                        "検証 OK。内容を確かめて y で実行 (5 秒のカウントダウン)",
                    );
                    self.overlay = Overlay::RunConfirm { report, top: 0 };
                } else {
                    let n = report.validation.issues.len();
                    self.overlay = Overlay::RunResult {
                        title: "検証で問題 (実行しない)".into(),
                        lines: preflight_issue_lines(&report),
                        ok: false,
                    };
                    self.set_status(StatusKind::Error, format!("検証で {n} 件の問題"));
                }
            }
        }
    }

    /// 武装の瞬間の前面のウィンドウ (自分の端末) を受け取る。
    pub fn set_self_window(&mut self, w: Option<WindowInfo>) {
        if let Overlay::Countdown { self_window, .. } = &mut self.overlay {
            *self_window = w;
        }
    }

    /// カウントダウンの時間を進める (純関数)。0 になった瞬間に 1 回だけ実行を頼む。
    pub fn tick(&mut self, elapsed_ms: u64) -> Effect {
        let Overlay::Countdown {
            report,
            remaining_ms,
            self_window,
        } = &mut self.overlay
        else {
            return Effect::None;
        };
        *remaining_ms = remaining_ms.saturating_sub(elapsed_ms);
        if *remaining_ms > 0 {
            return Effect::None;
        }
        // 前面のウィンドウ (自分の端末) が取れていなければ、除外なしでは走らせない (D-045、fail-closed)
        let Some(self_window) = self_window.take() else {
            self.overlay = Overlay::RunResult {
                title: "実行しない".into(),
                lines: vec![
                    "自分の端末のウィンドウを特定できないので、除外なしでは実行しない (何も送っていない)".into(),
                    "この端末を前面にして、もう一度 r から試す".into(),
                ],
                ok: false,
            };
            self.set_status(
                StatusKind::Error,
                "実行しない: 自分の端末のウィンドウを特定できない",
            );
            return Effect::None;
        };
        let req = RunRequest {
            report: report.clone(),
            self_window,
        };
        self.overlay = Overlay::Running {
            report: req.report.clone(),
        };
        self.set_status(StatusKind::Warn, "実行中… 止めるにはマウスを大きく動かす");
        Effect::RunScript(Box::new(req))
    }

    /// 1 周回分の更新: イベントがあれば処理し、その後に経過時間を進める (純関数)。
    /// `run` が毎周回これを呼ぶので、キーが届いた周回でもカウントダウンは実時間で進む。
    /// この周回を待ち始めたときからカウントダウンだったときだけ、実際の経過で時間を進める
    /// (確認の画面を読んでいた時間を引かない。D-148)。
    pub fn step(&mut self, ev: Option<&Event>, elapsed_ms: u64) -> Vec<Effect> {
        let counting = self.counting_down();
        let mut out = Vec::new();
        if let Some(ev) = ev {
            out.push(self.update(ev));
        }
        if counting {
            out.push(self.tick(elapsed_ms));
        }
        out.retain(|e| *e != Effect::None);
        if out.is_empty() {
            out.push(Effect::None);
        }
        out
    }

    /// 実行の結果を受け取る。
    pub fn on_run_finished(&mut self, result: Result<RunReport, AppError>) {
        let script = match &self.overlay {
            Overlay::Running { report } => Some(report.script.clone()),
            _ => None,
        };
        match result {
            Ok(r) => {
                let mut lines = vec![format!(
                    "✓ 成功 (終了コード 0): {} 操作、{} ms",
                    r.executed, r.elapsed_ms
                )];
                for s in r.screenshots.iter().take(MAX_SHOT_LINES) {
                    lines.push(format!(
                        "撮影 actions[{}]: {} ({}, {} {}x{})",
                        s.action_index, s.path, s.x, s.y, s.width, s.height
                    ));
                }
                if r.screenshots.len() > MAX_SHOT_LINES {
                    lines.push(format!("…他 {} 枚", r.screenshots.len() - MAX_SHOT_LINES));
                }
                for c in &r.closed {
                    let title = result_title(c.title.as_deref());
                    lines.push(if c.gone && c.hidden {
                        format!(
                            "隠れた actions[{}]: {} {title} (トレイなど。プロセスは動いている)",
                            c.action_index, c.process
                        )
                    } else if c.gone {
                        format!("閉じた actions[{}]: {} {title}", c.action_index, c.process)
                    } else {
                        format!(
                            "⚠ actions[{}]: {} {title} はまだ開いている (保存の確認などを確かめる)",
                            c.action_index, c.process
                        )
                    });
                }
                for z in &r.resized {
                    lines.push(format!(
                        "大きさを変えた actions[{}]: {} {} 枠 {}x{} (中身 {}x{})",
                        z.action_index,
                        z.process,
                        result_title(z.title.as_deref()),
                        z.frame.w,
                        z.frame.h,
                        z.client.w,
                        z.client.h
                    ));
                    if !z.exact {
                        lines.push(format!(
                            "⚠ actions[{}]: 狙い {}x{} ({}) に届かなかった (アプリの最小・最大の大きさなど。上の行が実際の大きさ)",
                            z.action_index, z.requested.width, z.requested.height, z.area
                        ));
                    }
                }
                for m in &r.minimized {
                    lines.push(format!(
                        "最小化した actions[{}]: {} {}{}",
                        m.action_index,
                        m.process,
                        result_title(m.title.as_deref()),
                        if m.changed {
                            ""
                        } else {
                            " (もう最小化だった)"
                        }
                    ));
                    if !m.reached {
                        lines.push(format!(
                            "⚠ actions[{}]: 最小化に届かなかった (アプリが拒んだなど。windows で minimized を確かめる)",
                            m.action_index
                        ));
                    }
                }
                for m in &r.restored {
                    lines.push(format!(
                        "最小化から戻した actions[{}]: {} {}{}",
                        m.action_index,
                        m.process,
                        result_title(m.title.as_deref()),
                        if m.changed {
                            ""
                        } else {
                            " (最小化ではなかった)"
                        }
                    ));
                    if !m.reached {
                        lines.push(format!(
                            "⚠ actions[{}]: 戻らなかった (アプリが拒んだなど。windows で minimized を確かめる)",
                            m.action_index
                        ));
                    }
                }
                lines.extend(r.end_session.iter().map(end_session_line));
                lines.extend(r.background_clicked.iter().map(background_click_line));
                lines.extend(r.flashed.iter().map(flash_line));
                // 置いた文そのものは結果に無い (D-157)。数と印だけを出す
                for c in &r.clipboard {
                    lines.push(format!(
                        "クリップボードに置いた actions[{}]: {} 文字 / {} 行{}",
                        c.action_index,
                        c.chars,
                        c.lines,
                        if c.history_excluded {
                            " (履歴と同期から外した)"
                        } else {
                            ""
                        }
                    ));
                }
                if let Some(w) = &r.watch_responding {
                    let o = &w.outcome;
                    lines.push(watch_line(
                        o.probes,
                        o.unresponsive.len() + o.omitted,
                        o.longest_ms,
                        o.lost_at_ms.is_some(),
                    ));
                }
                self.overlay = Overlay::RunResult {
                    title: "実行した".into(),
                    lines,
                    ok: true,
                };
                self.set_status(StatusKind::Ok, format!("実行: 成功 ({} 操作)", r.executed));
            }
            Err(e) => {
                self.overlay = Overlay::RunResult {
                    title: "実行に失敗".into(),
                    lines: error_lines(&e, script.as_ref()),
                    ok: false,
                };
                self.set_status(StatusKind::Error, format!("実行: {e}"));
            }
        }
    }

    /// 保存の結果を反映する。ファイルが TUI の外で変わっていたら、上書きの確認を出す (D-213)。
    pub fn on_saved(&mut self, result: Result<DiskState, SaveError>, then_quit: bool) {
        match result {
            Ok(written) => {
                self.disk = written;
                self.saved = self.config.clone();
                self.replace_broken = false;
                self.set_status(
                    StatusKind::Ok,
                    format!("保存した: {}", self.target.path.display()),
                );
            }
            Err(SaveError::Changed(seen)) => {
                self.overlay = Overlay::Confirm {
                    title: "保存の確認: ファイルが変わっている".into(),
                    lines: overwrite_lines(&self.target.path, &seen, &self.config),
                    pending: Pending::Overwrite { then_quit, seen },
                };
                self.set_status(
                    StatusKind::Warn,
                    "まだ保存していない: ファイルが TUI の外で変わった",
                );
            }
            Err(SaveError::Failed(e)) => {
                self.set_status(StatusKind::Error, format!("保存できない: {}", e.message));
            }
        }
    }

    /// 設定を変える前に、取り消し用に今の値を積む。
    fn mutate(&mut self, f: impl FnOnce(&mut Config)) {
        let before = self.config.clone();
        f(&mut self.config);
        if self.config != before {
            self.undo.push(before);
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
    }

    /// 候補の一覧の行 (先頭は「入力した値を追加」の行)
    pub fn picker_rows(&self, side: Side, kind: ListKind, filter: &str) -> Vec<Candidate> {
        let existing: Vec<String> = list_ref(&self.config, side, kind)
            .iter()
            .map(|s| kind.compare_key(s))
            .collect();
        let f = filter.trim().to_lowercase();
        let mut rows: Vec<Candidate> = Vec::new();
        let push = |rows: &mut Vec<Candidate>, value: String, detail: String| {
            let key = kind.compare_key(&value);
            if existing.contains(&key) || rows.iter().any(|r| kind.compare_key(&r.value) == key) {
                return;
            }
            if f.is_empty()
                || value.to_lowercase().contains(&f)
                || detail.to_lowercase().contains(&f)
            {
                rows.push(Candidate { value, detail });
            }
        };
        match kind {
            ListKind::Processes | ListKind::Classes => {
                for w in self.windows.iter().flatten() {
                    let value = if kind == ListKind::Processes {
                        w.process.clone()
                    } else {
                        w.class.clone()
                    };
                    if value.is_empty() {
                        continue;
                    }
                    let detail = if kind == ListKind::Processes {
                        format!("{} — {}", w.class, w.title)
                    } else {
                        format!("{} — {}", w.process, w.title)
                    };
                    push(&mut rows, value, detail);
                }
            }
            ListKind::Regions => {
                for (name, r) in &self.screens {
                    push(&mut rows, r.to_string(), name.clone());
                }
            }
            _ => {}
        }
        rows
    }

    // -----------------------------------------------------------------------
    // 更新
    // -----------------------------------------------------------------------

    /// イベントを 1 つ処理する (純関数。端末にも装置にも触れない)。
    pub fn update(&mut self, ev: &Event) -> Effect {
        match ev {
            // Windows は 1 回の打鍵で Press と Release の両方を流すので、Release は無視する (D-023)
            Event::Key(k) if k.kind == KeyEventKind::Release => Effect::None,
            // 錠を持てていない間は、Ctrl+C (終了と強制終了) の Press 以外の打鍵を捨てる。届いた打鍵が
            // 別の ai-cu の送ったものかもしれず、保存の経路 (s、Ctrl+S、終了の確認の s) を通さない (D-147)
            Event::Key(k)
                if self.lock == LockState::Waiting
                    && !(k.kind == KeyEventKind::Press && is_ctrl_c(k)) =>
            {
                Effect::None
            }
            Event::Key(k) => self.on_key(*k),
            _ => Effect::None,
        }
    }

    fn on_key(&mut self, k: KeyEvent) -> Effect {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let is_ctrl_c = is_ctrl_c(&k);
        // メッセージの行の一時的なメッセージは、次のキーで消す (キーの案内は別の行に常に出る。D-130)。
        // 錠を待つ間は待ちの知らせを残し、錠を開けない間は消す代わりに警告へ戻す (D-147)
        match self.lock {
            LockState::Waiting => {}
            LockState::Unavailable { .. } => self.show_lock_unavailable(),
            LockState::Held => {
                if self.status_kind != StatusKind::Info || !self.status.is_empty() {
                    self.set_status(StatusKind::Info, "");
                }
            }
        }
        // 実行中と結果の画面では、届いた打鍵 (読み捨てをすり抜けた操作列の ctrl+c など) で終了しない (D-045)
        if matches!(
            self.overlay,
            Overlay::Running { .. } | Overlay::RunResult { .. }
        ) && (is_ctrl_c || ctrl)
        {
            return self.on_key_in_run_screen(k);
        }
        // raw モードでは Ctrl+C はキーとして届く。未保存の変更があれば確認に回し、確認の画面でもう一度押すと強制終了する
        if is_ctrl_c {
            if self.overlay == Overlay::QuitDialog || !self.dirty() {
                return Effect::Quit;
            }
            self.overlay = Overlay::QuitDialog;
            return Effect::None;
        }
        // Ctrl+S: 入力や選択の途中では保存せず、内容を残す。終了の確認では「保存して終了」と同じ
        let typing = matches!(self.overlay, Overlay::Edit { .. } | Overlay::Picker { .. });
        if ctrl && matches!(k.code, KeyCode::Char('s') | KeyCode::Char('S')) {
            match self.overlay {
                Overlay::None | Overlay::Help => {
                    self.overlay = Overlay::None;
                    return self.request_save(false);
                }
                Overlay::QuitDialog => {
                    self.overlay = Overlay::None;
                    return self.request_save(true);
                }
                Overlay::ScriptPicker { .. }
                | Overlay::RunConfirm { .. }
                | Overlay::Countdown { .. }
                | Overlay::Running { .. }
                | Overlay::RunResult { .. } => {
                    self.set_status(StatusKind::Warn, "実行の画面を閉じてから保存する");
                    return Effect::None;
                }
                _ => {
                    self.set_status(
                        StatusKind::Warn,
                        "入力を確定 (Enter) するか取り消して (Esc) から保存する",
                    );
                    return Effect::None;
                }
            }
        }
        match self.overlay.clone() {
            Overlay::Edit {
                field,
                item,
                editor,
            } => return self.on_edit(k, field, item, editor),
            Overlay::Checklist {
                side,
                checked,
                cursor,
            } => return self.on_checklist(k, side, checked, cursor),
            Overlay::Picker {
                side,
                kind,
                filter,
                cursor,
            } => return self.on_picker(k, side, kind, filter, cursor),
            Overlay::Confirm { pending, .. } => return self.on_confirm(k, pending),
            Overlay::QuitDialog => return self.on_quit_dialog(k),
            Overlay::Help => {
                self.overlay = Overlay::None;
                return Effect::None;
            }
            Overlay::ScriptPicker { filter, cursor } => {
                return self.on_script_picker(k, filter, cursor);
            }
            Overlay::RunConfirm { report, top } => return self.on_run_confirm(k, report, top),
            Overlay::Countdown { .. } => return self.on_countdown(k),
            // 実行中はキーを受け付けない (同期実行なので届かないが、届いても何もしない)
            Overlay::Running { .. } => return Effect::None,
            Overlay::RunResult { .. } => return self.on_run_result(k),
            Overlay::None => {}
        }
        debug_assert!(!typing);
        // 慣れたキー (D-130): Ctrl+Z は u と同じ、F1 は ? と同じ。入力欄などの最中は上で各場面に渡っている
        if ctrl && matches!(k.code, KeyCode::Char('z') | KeyCode::Char('Z')) {
            self.undo_last();
            return Effect::None;
        }
        match k.code {
            KeyCode::Char('q') => self.quit_or_ask(),
            KeyCode::Char('s') => self.request_save(false),
            KeyCode::Char('r') => self.start_run(),
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.overlay = Overlay::Help;
                Effect::None
            }
            KeyCode::Char('u') => {
                self.undo_last();
                Effect::None
            }
            _ => match self.focus {
                Focus::Left => self.on_left(k),
                Focus::Right => self.on_right(k),
            },
        }
    }

    /// `q` と主画面 (左ペイン) の `Esc`: 未保存があれば終了の確認、無ければ終了 (D-130)
    fn quit_or_ask(&mut self) -> Effect {
        if self.dirty() {
            self.overlay = Overlay::QuitDialog;
            Effect::None
        } else {
            Effect::Quit
        }
    }

    /// `u` と `Ctrl+Z`: 直前の変更を元に戻す
    fn undo_last(&mut self) {
        match self.undo.pop() {
            Some(prev) => {
                self.config = prev;
                self.clamp_row();
                self.set_status(StatusKind::Ok, "直前の変更を元に戻した");
            }
            None => self.set_status(StatusKind::Warn, "元に戻す変更が無い"),
        }
    }

    fn on_left(&mut self, k: KeyEvent) -> Effect {
        let n = fields().len();
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.selected = (self.selected + n - 1) % n,
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1) % n,
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = n - 1,
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right | KeyCode::Tab => {
                return self.open_field();
            }
            // 主画面の Esc で終了する (D-130 が D-041 の Esc の部分を置き換える)
            KeyCode::Esc => return self.quit_or_ask(),
            _ => {}
        }
        self.row = 0;
        Effect::None
    }

    /// 左ペインで選んだ項目を開く: 真偽は切り替え、リストは右ペインへ、数値と文字列は入力欄。
    fn open_field(&mut self) -> Effect {
        let f = self.field();
        match f {
            Field::InputEnabled
            | Field::CaptureEnabled
            | Field::PasswordInput
            | Field::CaptureFullScreen => {
                if toggle_value(&self.config, f) {
                    self.mutate(|c| set_toggle(c, f, false));
                    self.set_status(StatusKind::Ok, format!("{}を無効にした", f.name()));
                } else {
                    let mut lines = vec![format!("{}を有効にする。", f.name())];
                    match f {
                        Field::InputEnabled => {
                            lines.push(
                                "ai-cu が本物のマウスとキーボードを動かせるようになる。".into(),
                            );
                            if unrestricted(&Config {
                                general: config::General {
                                    input_enabled: true,
                                    ..self.config.general.clone()
                                },
                                ..self.config.clone()
                            }) {
                                lines.push("⚠ 許可リスト (アプリ、クラス、領域) が空なので、どのアプリにも操作できる。".into());
                            }
                        }
                        Field::CaptureFullScreen => lines.push(
                            "region を省略した撮影で、作業中の画面が丸ごと写るようになる。".into(),
                        ),
                        Field::PasswordInput => lines.push(
                            "パスワード欄にフォーカスがあっても type / key を送り、パスワード欄の上でも右クリックとドロップをするようになる。パスワードを AI に打たせてよいときだけ有効にする。".into(),
                        ),
                        _ => lines.push("画面上の個人情報が写りうる。".into()),
                    }
                    self.overlay = Overlay::Confirm {
                        title: "有効にする".into(),
                        lines,
                        pending: Pending::Enable(f),
                    };
                }
            }
            // 有効にする向きは知らせを強める側なので確認しない。無効にする向きは保存の要約に ⚠ で並ぶ (D-093)
            Field::IndicatorEnabled | Field::IndicatorSound => {
                let v = !toggle_value(&self.config, f);
                self.mutate(|c| set_toggle(c, f, v));
                self.set_status(StatusKind::Ok, format!("{}を{}にした", f.name(), on_off(v)));
            }
            // 配色は許可に関わらないので確認しない。その場で描画に反映する (D-129)
            Field::Theme => {
                self.mutate(|c| c.tui.theme = c.tui.theme.next());
                if theme::fell_back(self.config.tui.theme, self.env) {
                    // 起動時と同じ知らせ。選んだ RGB の配色では描けないことを Warn で伝える
                    self.set_status(StatusKind::Warn, FELL_BACK_MSG);
                } else {
                    self.set_status(
                        StatusKind::Ok,
                        format!("{}を {} にした", f.name(), self.config.tui.theme.as_str()),
                    );
                }
            }
            Field::List(..) => {
                self.focus = Focus::Right;
                self.row = 0;
            }
            _ => {
                self.focus = Focus::Right;
                self.overlay = Overlay::Edit {
                    field: f,
                    item: None,
                    editor: LineEditor::new(&scalar_text(&self.config, f)),
                };
            }
        }
        Effect::None
    }

    fn list_len(&self) -> usize {
        match self.field() {
            Field::List(side, kind) => list_ref(&self.config, side, kind).len(),
            _ => 0,
        }
    }

    fn clamp_row(&mut self) {
        self.row = self.row.min(self.list_len());
    }

    fn on_right(&mut self, k: KeyEvent) -> Effect {
        let f = self.field();
        let Field::List(side, kind) = f else {
            // 数値と文字列の項目は、入力欄を閉じたら左に戻る。キーは捨てずに左で処理する。
            // ただし Esc は右から左へ戻るだけにして、終了には回さない (D-130)
            self.focus = Focus::Left;
            if k.code == KeyCode::Esc {
                return Effect::None;
            }
            return self.on_left(k);
        };
        let len = self.list_len();
        // 行は値の行 (0..len) と「＋ 追加」の行 (len)
        match k.code {
            KeyCode::Left | KeyCode::Esc => self.focus = Focus::Left,
            KeyCode::Up | KeyCode::Char('k') => self.row = (self.row + len) % (len + 1),
            KeyCode::Down | KeyCode::Char('j') => self.row = (self.row + 1) % (len + 1),
            KeyCode::Char('a') | KeyCode::Insert => return self.start_add(side, kind),
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('e') => {
                if self.row >= len || kind == ListKind::Actions {
                    return self.start_add(side, kind);
                }
                let current = list_ref(&self.config, side, kind)[self.row].clone();
                self.overlay = Overlay::Edit {
                    field: f,
                    item: Some(self.row),
                    editor: LineEditor::new(&current),
                };
            }
            KeyCode::Char('d') | KeyCode::Delete if self.row < len => {
                let mut next = list_ref(&self.config, side, kind).clone();
                let removed = next.remove(self.row);
                if side == Side::Allow && next.is_empty() {
                    self.overlay = Overlay::Confirm {
                        title: "許可リストの最後の 1 件を消す".into(),
                        lines: vec![
                            format!(
                                "{removed} を消すと、許可リストの{}が空になる。",
                                kind.name()
                            ),
                            "空の許可リストは「制限なし」を意味する (すべて許可)。".into(),
                        ],
                        pending: Pending::SetList(side, kind, next),
                    };
                } else {
                    self.mutate(|c| *list_mut(c, side, kind) = next);
                    self.clamp_row();
                    self.set_status(
                        StatusKind::Ok,
                        format!("削除した: {removed} (u で元に戻す)"),
                    );
                }
            }
            _ => {}
        }
        Effect::None
    }

    fn start_add(&mut self, side: Side, kind: ListKind) -> Effect {
        match kind {
            ListKind::Actions => {
                let current = list_ref(&self.config, side, kind);
                // 設定ファイルには別名や大文字でも書けるので、解析してから比べる
                let checked = checklist_kinds()
                    .iter()
                    .map(|k| current.iter().any(|c| ActionKind::parse(c) == Some(*k)))
                    .collect();
                self.overlay = Overlay::Checklist {
                    side,
                    checked,
                    cursor: 0,
                };
                Effect::None
            }
            ListKind::Processes | ListKind::Classes | ListKind::Regions => {
                self.overlay = Overlay::Picker {
                    side,
                    kind,
                    filter: LineEditor::default(),
                    cursor: 0,
                };
                if kind != ListKind::Regions && self.windows.is_none() {
                    Effect::LoadWindows
                } else {
                    Effect::None
                }
            }
            ListKind::Keys => {
                self.overlay = Overlay::Edit {
                    field: Field::List(side, kind),
                    item: None,
                    editor: LineEditor::default(),
                };
                Effect::None
            }
        }
    }

    /// リストを新しい値にする。許可リストが空から 1 件以上に変わるときは確認する。
    fn propose_list(&mut self, side: Side, kind: ListKind, next: Vec<String>, done: String) {
        let before = list_ref(&self.config, side, kind);
        if side == Side::Allow && before.is_empty() && !next.is_empty() {
            self.overlay = Overlay::Confirm {
                title: "許可リストを使い始める".into(),
                lines: vec![
                    format!(
                        "許可リストの{}が「制限なし」から「一致したものだけ」に変わる。",
                        kind.name()
                    ),
                    format!("許可するのは: {}", next.join(", ")),
                    "それ以外はすべて拒否される。".into(),
                ],
                pending: Pending::SetList(side, kind, next),
            };
            return;
        }
        if side == Side::Allow && !before.is_empty() && next.is_empty() {
            self.overlay = Overlay::Confirm {
                title: "許可リストを空にする".into(),
                lines: vec![format!(
                    "許可リストの{}が空になり、「制限なし」(すべて許可) になる。",
                    kind.name()
                )],
                pending: Pending::SetList(side, kind, next),
            };
            return;
        }
        self.overlay = Overlay::None;
        self.mutate(|c| *list_mut(c, side, kind) = next);
        self.clamp_row();
        self.set_status(StatusKind::Ok, done);
    }

    fn on_edit(
        &mut self,
        k: KeyEvent,
        field: Field,
        item: Option<usize>,
        mut editor: LineEditor,
    ) -> Effect {
        match k.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
                if !field.is_list() {
                    self.focus = Focus::Left;
                }
                self.set_status(StatusKind::Info, "取り消した");
            }
            KeyCode::Enter => {
                let text = editor.text();
                match field {
                    Field::List(side, kind) => {
                        let checked = check_list_input(side, kind, &text);
                        let value = match checked.value {
                            Ok(v) => v,
                            Err(e) => {
                                self.set_status(StatusKind::Error, format!("確定できない: {e}"));
                                return Effect::None;
                            }
                        };
                        let mut next = list_ref(&self.config, side, kind).clone();
                        let dup = next.iter().enumerate().any(|(i, x)| {
                            Some(i) != item && kind.compare_key(x) == kind.compare_key(&value)
                        });
                        if dup {
                            self.set_status(StatusKind::Error, format!("既にある: {value}"));
                            return Effect::None;
                        }
                        let msg = match item {
                            Some(i) => {
                                next[i] = value.clone();
                                format!("変更した: {value}")
                            }
                            None => {
                                next.push(value.clone());
                                self.row = next.len() - 1;
                                format!("追加した: {value}")
                            }
                        };
                        self.propose_list(side, kind, next, msg);
                    }
                    _ => {
                        let checked = check_scalar_input(field, &text);
                        match checked.value {
                            Ok(v) => {
                                self.mutate(|c| apply_scalar(c, field, &v));
                                self.overlay = Overlay::None;
                                self.focus = Focus::Left;
                                self.set_status(
                                    StatusKind::Ok,
                                    format!(
                                        "{} = {}",
                                        field.name(),
                                        short_value(&self.config, field)
                                    ),
                                );
                            }
                            Err(e) => {
                                self.set_status(StatusKind::Error, format!("確定できない: {e}"))
                            }
                        }
                    }
                }
            }
            _ => {
                editor.handle(k);
                self.overlay = Overlay::Edit {
                    field,
                    item,
                    editor,
                };
            }
        }
        Effect::None
    }

    fn on_checklist(
        &mut self,
        k: KeyEvent,
        side: Side,
        mut checked: Vec<bool>,
        mut cursor: usize,
    ) -> Effect {
        let n = checked.len();
        match k.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
                self.set_status(StatusKind::Info, "取り消した");
                return Effect::None;
            }
            KeyCode::Up | KeyCode::Char('k') => cursor = (cursor + n - 1) % n,
            KeyCode::Down | KeyCode::Char('j') => cursor = (cursor + 1) % n,
            KeyCode::Char(' ') => checked[cursor] = !checked[cursor],
            KeyCode::Char('a') => {
                let all = checked.iter().all(|c| *c);
                checked.iter_mut().for_each(|c| *c = !all);
            }
            KeyCode::Enter => {
                let current = list_ref(&self.config, side, ListKind::Actions).clone();
                // チェックリストに出ない値 (wait など) は、そのまま残す
                let mut next: Vec<String> = current
                    .iter()
                    .filter(|c| {
                        !ActionKind::parse(c).is_some_and(|k| checklist_kinds().contains(&k))
                    })
                    .cloned()
                    .collect();
                next.extend(
                    checklist_kinds()
                        .iter()
                        .zip(&checked)
                        .filter(|(_, c)| **c)
                        .map(|(k, _)| k.name().to_string()),
                );
                let set = |v: &[String]| {
                    let mut s: Vec<String> =
                        v.iter().map(|x| ListKind::Actions.compare_key(x)).collect();
                    s.sort();
                    s.dedup();
                    s
                };
                if set(&next) == set(&current) {
                    self.overlay = Overlay::None;
                    self.set_status(StatusKind::Info, "変更なし");
                    return Effect::None;
                }
                let msg = format!(
                    "操作の{}を更新した",
                    if side == Side::Allow {
                        "許可リスト"
                    } else {
                        "拒否リスト"
                    }
                );
                self.propose_list(side, ListKind::Actions, next, msg);
                return Effect::None;
            }
            _ => {}
        }
        self.overlay = Overlay::Checklist {
            side,
            checked,
            cursor,
        };
        Effect::None
    }

    fn on_picker(
        &mut self,
        k: KeyEvent,
        side: Side,
        kind: ListKind,
        mut filter: LineEditor,
        mut cursor: usize,
    ) -> Effect {
        let rows = self.picker_rows(side, kind, &filter.text());
        // 行 0 は「入力した値を追加」、行 1.. は候補
        let n = rows.len() + 1;
        match k.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
                self.set_status(StatusKind::Info, "取り消した");
                return Effect::None;
            }
            KeyCode::Up => cursor = (cursor + n - 1) % n,
            KeyCode::Down => cursor = (cursor + 1) % n,
            KeyCode::F(5) if kind != ListKind::Regions => {
                self.windows = None;
                self.overlay = Overlay::Picker {
                    side,
                    kind,
                    filter,
                    cursor: 0,
                };
                return Effect::LoadWindows;
            }
            KeyCode::Enter => {
                let value = if cursor == 0 {
                    filter.text()
                } else {
                    rows[cursor - 1].value.clone()
                };
                let checked = check_list_input(side, kind, &value);
                let value = match checked.value {
                    Ok(v) => v,
                    Err(e) => {
                        self.set_status(StatusKind::Error, format!("追加できない: {e}"));
                        return Effect::None;
                    }
                };
                let mut next = list_ref(&self.config, side, kind).clone();
                if next
                    .iter()
                    .any(|x| kind.compare_key(x) == kind.compare_key(&value))
                {
                    self.set_status(StatusKind::Error, format!("既にある: {value}"));
                    return Effect::None;
                }
                next.push(value.clone());
                self.row = next.len() - 1;
                self.propose_list(side, kind, next, format!("追加した: {value}"));
                return Effect::None;
            }
            _ => {
                if filter.handle(k) {
                    cursor = 0;
                }
            }
        }
        self.overlay = Overlay::Picker {
            side,
            kind,
            filter,
            cursor,
        };
        Effect::None
    }

    fn on_confirm(&mut self, k: KeyEvent, pending: Pending) -> Effect {
        match k.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.overlay = Overlay::None;
                match pending {
                    Pending::Enable(f) => {
                        self.mutate(|c| set_toggle(c, f, true));
                        self.set_status(
                            StatusKind::Warn,
                            format!("{}を有効にした (s で保存)", f.name()),
                        );
                    }
                    Pending::SetList(side, kind, next) => {
                        self.mutate(|c| *list_mut(c, side, kind) = next);
                        self.clamp_row();
                        self.set_status(StatusKind::Ok, "変更した (s で保存、u で元に戻す)");
                    }
                    Pending::Save { then_quit } => return save_effect(then_quit),
                    Pending::Overwrite { then_quit, seen } => {
                        // 見せた中身を基準にする。その後にまた変わっていれば、また確認になる
                        self.disk = seen;
                        return save_effect(then_quit);
                    }
                }
            }
            _ => {
                self.overlay = Overlay::None;
                self.set_status(StatusKind::Info, "取りやめた");
            }
        }
        Effect::None
    }

    fn on_quit_dialog(&mut self, k: KeyEvent) -> Effect {
        match k.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => Effect::Quit,
            // 保存して終了も、通常の保存と同じく、許可を広げる変更の確認を通す
            KeyCode::Char('s') | KeyCode::Char('S') => {
                self.overlay = Overlay::None;
                self.request_save(true)
            }
            _ => {
                self.overlay = Overlay::None;
                self.set_status(StatusKind::Info, "終了を取りやめた");
                Effect::None
            }
        }
    }

    // -----------------------------------------------------------------------
    // 操作列の実行 (D-043)
    // -----------------------------------------------------------------------

    /// `r`: 未保存の変更があれば断る (判定は保存済みの設定で行うので、画面の値と食い違わせない)。
    fn start_run(&mut self) -> Effect {
        if self.dirty() {
            self.set_status(
                StatusKind::Warn,
                "未保存の変更があるので実行しない。実行は保存済みの設定で判定する (s で保存、u で元に戻す)",
            );
            return Effect::None;
        }
        let initial = self
            .last_script
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.overlay = Overlay::ScriptPicker {
            filter: LineEditor::new(&initial),
            cursor: 0,
        };
        if self.scripts.is_none() {
            Effect::LoadScripts
        } else {
            Effect::None
        }
    }

    fn on_script_picker(
        &mut self,
        k: KeyEvent,
        mut filter: LineEditor,
        mut cursor: usize,
    ) -> Effect {
        // 行 0 は「入力したパスを使う」、行 1.. は一覧
        let n = self.script_rows(&filter).len() + 1;
        match k.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
                self.set_status(StatusKind::Info, "取り消した");
                return Effect::None;
            }
            KeyCode::Up => cursor = (cursor + n - 1) % n,
            KeyCode::Down => cursor = (cursor + 1) % n,
            KeyCode::F(5) => {
                self.scripts = None;
                self.overlay = Overlay::ScriptPicker { filter, cursor: 0 };
                return Effect::LoadScripts;
            }
            KeyCode::Enter => {
                let path = if cursor == 0 {
                    let text = filter.text().trim().to_string();
                    if text.is_empty() {
                        self.set_status(StatusKind::Error, "パスを入力するか、一覧から選ぶ");
                        self.overlay = Overlay::ScriptPicker { filter, cursor };
                        return Effect::None;
                    }
                    PathBuf::from(text)
                } else {
                    self.script_rows(&filter)[cursor - 1].path.clone()
                };
                self.overlay = Overlay::ScriptPicker { filter, cursor };
                self.set_status(StatusKind::Info, format!("検査中: {}", path.display()));
                return Effect::Preflight(path);
            }
            _ => {
                if filter.handle(k) {
                    cursor = 0;
                }
            }
        }
        self.overlay = Overlay::ScriptPicker { filter, cursor };
        Effect::None
    }

    /// 確認の画面: `y` で武装してカウントダウンへ。前面のウィンドウ (自分の端末) を取ってもらう。
    /// 上下のキーは操作の一覧を送るだけ (D-213)。他のキーは取りやめ
    fn on_run_confirm(&mut self, k: KeyEvent, report: PreflightReport, top: usize) -> Effect {
        let last = report.actions().saturating_sub(1);
        let scrolled = match k.code {
            KeyCode::Up => Some(top.saturating_sub(1)),
            KeyCode::Down => Some(top + 1),
            KeyCode::PageUp => Some(top.saturating_sub(CONFIRM_PAGE)),
            KeyCode::PageDown => Some(top + CONFIRM_PAGE),
            KeyCode::Home => Some(0),
            KeyCode::End => Some(last),
            _ => None,
        };
        if let Some(to) = scrolled {
            self.overlay = Overlay::RunConfirm {
                report,
                top: to.min(last),
            };
            return Effect::None;
        }
        match k.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.overlay = Overlay::Countdown {
                    report,
                    remaining_ms: RUN_COUNTDOWN_MS,
                    self_window: None,
                };
                self.set_status(
                    StatusKind::Warn,
                    "対象のウィンドウを前面にして、マウスから手を離す (Esc で取りやめ)",
                );
                Effect::ArmRun
            }
            _ => {
                self.overlay = Overlay::None;
                self.set_status(StatusKind::Info, "取りやめた");
                Effect::None
            }
        }
    }

    /// カウントダウン中: Esc と q だけが取りやめ。他のキーは無視する (ウィンドウの切り替えで届く修飾キーで取り消さない)。
    fn on_countdown(&mut self, k: KeyEvent) -> Effect {
        if matches!(
            k.code,
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q')
        ) {
            self.overlay = Overlay::None;
            self.set_status(StatusKind::Info, "取りやめた (何も送っていない)");
        }
        Effect::None
    }

    /// 結果の画面: Enter と Esc で閉じる。他のキーは無視する (実行後に届いた打鍵への保険。D-045)。
    fn on_run_result(&mut self, k: KeyEvent) -> Effect {
        if matches!(k.code, KeyCode::Enter | KeyCode::Esc) {
            self.overlay = Overlay::None;
            self.set_status(StatusKind::Info, "");
        }
        Effect::None
    }

    /// 実行中と結果の画面に届いた修飾キーつきの打鍵: 何もしない (Ctrl+C でも終了しない)。
    fn on_key_in_run_screen(&mut self, k: KeyEvent) -> Effect {
        match self.overlay {
            Overlay::RunResult { .. } => self.on_run_result(k),
            _ => Effect::None,
        }
    }

    /// 保存の要求。許可を広げる変更か知らせを弱める変更があれば、要約を出して確認する。
    fn request_save(&mut self, then_quit: bool) -> Effect {
        if let Err(e) = config::Layer::from_config(&self.config, "") {
            self.set_status(StatusKind::Error, format!("保存しない: {e}"));
            return Effect::None;
        }
        if !self.dirty() {
            if then_quit {
                return Effect::Quit;
            }
            self.set_status(StatusKind::Info, "変更は無い");
            return Effect::None;
        }
        let widening = widening_changes(&self.saved, &self.config);
        if widening.is_empty() {
            return save_effect(then_quit);
        }
        let mut lines = vec!["次の変更は、許可を広げる (安全を緩める):".to_string()];
        lines.extend(widening.iter().map(|w| format!("⚠ {w}")));
        self.overlay = Overlay::Confirm {
            title: "保存の確認".into(),
            lines,
            pending: Pending::Save { then_quit },
        };
        Effect::None
    }
}

/// 保存の Effect (保存して終了なら `SaveAndQuit`)
fn save_effect(then_quit: bool) -> Effect {
    if then_quit {
        Effect::SaveAndQuit
    } else {
        Effect::Save
    }
}

/// Ctrl+C か (raw モードではキーとして届く)。押下か繰り返しかは見ない
fn is_ctrl_c(k: &KeyEvent) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(k.code, KeyCode::Char('c') | KeyCode::Char('C'))
}

/// 入力の錠 (D-113) を待っている TUI で、1 回だけ取る試みをする (D-147)。端末には触れない。
/// 待っている → 取れた の移り目でだけ真を返す (`run` はそのとき端末の入力を読み捨てる)。
/// 持っている間と、錠を開けない (`Unavailable`) 間は試みずに偽を返す。
/// 取れなければ待ちの知らせを出し (前の知らせは退避して、取れたら戻す)、Err なら編集を許して警告を出し続ける
pub fn hold_input_lock(app: &mut App, lock: &mut dyn InputLock) -> bool {
    if app.lock != LockState::Waiting {
        return false;
    }
    match lock.try_acquire() {
        Ok(true) => {
            app.lock = LockState::Held;
            if let Some((text, kind)) = app.lock_saved_status.take() {
                app.set_status(kind, text);
            }
            true
        }
        Ok(false) => {
            // 前の待ちの知らせを退避し直さない (元の知らせを失わない)
            if app.lock_saved_status.is_none() {
                app.lock_saved_status = Some((app.status.clone(), app.status_kind));
            }
            app.set_status(StatusKind::Warn, LOCK_WAIT_MSG);
            false
        }
        Err(e) => {
            // 読み込みの知らせ (読めない設定の復旧の導線など) は消さずに、後ろへ足す
            let before = match app.lock_saved_status.take() {
                Some((text, _)) => text,
                None => app.status.clone(),
            };
            let warn = format!("{LOCK_UNAVAILABLE_MSG} (理由: {e})");
            app.lock_unavailable_notice = if before.is_empty() {
                warn
            } else {
                format!("{before} / {warn}")
            };
            app.lock = LockState::Unavailable {
                error: e.to_string(),
            };
            app.show_lock_unavailable();
            false
        }
    }
}

// ---------------------------------------------------------------------------
// 実行の画面に出す文 (純関数)
// ---------------------------------------------------------------------------

/// 操作の 1 行要約 (実行の確認の一覧と、結果の画面の失敗した操作)。題名などに書ける、行の表示を割る文字は
/// `\u{a}` の形にする (1 件が 1 行のまま読めて、端末の表示も崩れない。D-213)
pub fn action_summary(a: &Action) -> String {
    crate::text::escape_line_breaks(&raw_summary(a))
}

/// `action_summary` の中身 (行の表示を割る文字を替える前)
fn raw_summary(a: &Action) -> String {
    // 押したまま (D-189、D-256) は許可の名前が key、find (D-254) は screenshot なので、型の名前 (key_down や find) を出す
    let kind = a.type_name();
    match a {
        Action::Click {
            x,
            y,
            button,
            modifiers,
            ..
        }
        | Action::DoubleClick {
            x,
            y,
            button,
            modifiers,
        } => {
            let mut line = format!("{kind} ({x}, {y}) {button:?}").to_lowercase();
            if !modifiers.is_empty() {
                // 失敗した操作の表示から修飾キーを落とさない。正規の順 (ctrl、alt、shift) で + でつなぐ (D-137)
                let names: Vec<&str> = ClickModifier::canonical(modifiers)
                    .iter()
                    .map(|m| m.modifier().name())
                    .collect();
                line.push(' ');
                line.push_str(&names.join("+"));
            }
            // 押して保つ click は保つ時間を添える。0 は今の文字列のまま (D-181)
            if let Action::Click { hold_ms, .. } = a
                && *hold_ms > 0
            {
                line.push_str(&format!(" hold={hold_ms}ms"));
            }
            line
        }
        Action::Drag {
            from,
            to,
            button,
            keys_before_release,
            ..
        } => {
            let mut line = format!("{kind} ({}, {}) → ({}, {})", from.x, from.y, to.x, to.y);
            // 左以外のボタンだけ添える (D-213)
            if *button != Button::Left {
                line.push_str(&format!(" {button:?}").to_lowercase());
            }
            // 離す直前に送るキー。失敗した操作の表示からも落とさない (D-239)
            if let Some(keys) = keys_before_release {
                line.push_str(&format!(" keys={keys}"));
            }
            line
        }
        Action::Move { x, y } => format!("{kind} ({x}, {y})"),
        Action::Scroll {
            x,
            y,
            clicks,
            horizontal,
            until,
        } => {
            // 先に移る座標があれば添える (届く先。D-213)
            let at = match (x, y) {
                (Some(x), Some(y)) => format!(" ({x}, {y})"),
                _ => String::new(),
            };
            let mut line = format!(
                "{kind}{at} {clicks} ノッチ{}",
                if *horizontal { " (横)" } else { "" }
            );
            // 見えるまで回す要素 (D-255)。ノッチ数は上限になる
            if let Some(u) = until {
                line.push_str(&format!(
                    " until {}{}",
                    named_window_label(&u.process, u.title.as_deref(), u.hwnd),
                    element_filter_label(&u.element)
                ));
            }
            line
        }
        Action::Type { text, .. } => {
            format!(
                "{kind} {} 文字{}",
                text.chars().count(),
                enter_tab_label(text)
            )
        }
        // 回数は 2 以上のときだけ添える (D-168)
        Action::Key { keys, repeat, .. } | Action::KeyRepeat { keys, repeat, .. }
            if *repeat >= 2 =>
        {
            format!("{kind} {keys} ×{repeat}")
        }
        Action::Key { keys, .. }
        | Action::KeyRepeat { keys, .. }
        | Action::KeyDown { keys }
        | Action::KeyUp { keys } => format!("{kind} {keys}"),
        Action::Wait { ms } => format!("{kind} {ms} ms"),
        Action::Screenshot {
            path,
            region,
            window,
            ..
        } => format!(
            "{kind} {} → {path}",
            capture_target_summary(region.as_ref(), window.as_ref())
        ),
        // 名指しの hwnd があれば添える (実行の確認で狙いが見える。D-180)
        Action::Focus {
            process,
            title,
            hwnd,
        } => match title {
            Some(t) => format!("{kind} {process} \"{t}\"{}", hwnd_label(*hwnd)),
            None => format!("{kind} {process}{}", hwnd_label(*hwnd)),
        },
        Action::Close {
            process,
            title,
            hwnd,
        } => format!("{kind} {process} \"{title}\"{}", hwnd_label(*hwnd)),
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
            ..
        } => {
            let mut s = format!(
                "{kind} {}",
                named_window_label(process, title.as_deref(), *hwnd)
            );
            if let Some(f) = element {
                s.push_str(&element_filter_label(f));
            }
            if let Some(t) = text {
                s.push_str(&format!(" text=\"{t}\""));
            }
            if *foreground {
                s.push_str(" foreground");
            }
            if *or_host {
                s.push_str(" or_host");
            }
            if *absent {
                s.push_str(" absent");
            }
            // trace は語の個数だけ (D-169)
            if let Some(names) = trace {
                s.push_str(&format!(" trace×{}", names.len()));
            }
            if *observe {
                s.push_str(" observe");
            }
            s
        }
        // 要素の並びは wait_for と同じで、後ろに automation_id と focused (D-254)
        Action::Find {
            process,
            title,
            hwnd,
            element,
            limit,
        } => {
            let mut s = format!("{kind} {process}");
            if let Some(t) = title {
                s.push_str(&format!(" \"{t}\""));
            }
            s.push_str(&hwnd_label(*hwnd));
            if let Some(f) = element {
                let parts: Vec<String> = [
                    f.name.clone(),
                    f.name_exact.as_ref().map(|x| format!("name_exact:\"{x}\"")),
                    f.control_type.clone(),
                    f.automation_id
                        .as_ref()
                        .map(|a| format!("automation_id:\"{a}\"")),
                    f.focused.then(|| "focused".to_string()),
                ]
                .into_iter()
                .flatten()
                .collect();
                // 欄の無い element は絞らないのと同じなので出さない
                if !parts.is_empty() {
                    s.push_str(&format!(" element={}", parts.join("/")));
                }
            }
            if *limit as usize != crate::elements::FIND_LIMIT_DEFAULT {
                s.push_str(&format!(" limit={limit}"));
            }
            s
        }
        // 画面の待ち (D-081): 撮る対象と主な値。既定の threshold も書く (どれだけの差で判定するかが要約で分かる)
        Action::WaitStable {
            region,
            window,
            stable_ms,
            threshold,
            ..
        } => format!(
            "{kind} {} {stable_ms} ms threshold={threshold}",
            capture_target_summary(region.as_ref(), window.as_ref())
        ),
        Action::WaitChange {
            region,
            window,
            threshold,
            ..
        } => format!(
            "{kind} {} threshold={threshold}",
            capture_target_summary(region.as_ref(), window.as_ref())
        ),
        Action::Resize {
            process,
            title,
            hwnd,
            width,
            height,
            logical,
            area,
        } => {
            // 論理の指定と枠の指定を物理の中身のように見せない (logical と area が既定でなければ添える)
            let unit = if *logical { " (logical)" } else { "" };
            let basis = match area {
                crate::script::ResizeArea::Client => "",
                crate::script::ResizeArea::Frame => " frame",
            };
            let h = hwnd_label(*hwnd);
            match title {
                Some(t) => format!("{kind} {process} \"{t}\"{h} {width}x{height}{unit}{basis}"),
                None => format!("{kind} {process}{h} {width}x{height}{unit}{basis}"),
            }
        }
        // 文そのものは出さない (D-157)。数えるのは CRLF にそろえる前の文字数 (検証の max_text_len と同じ)
        Action::Clipboard { text } => format!("{kind} {} 文字", text.chars().count()),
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
            let h = hwnd_label(*hwnd);
            match title {
                Some(t) => format!("{kind} {process} \"{t}\"{h}"),
                None => format!("{kind} {process}{h}"),
            }
        }
        Action::EndSession {
            process,
            hwnd,
            cancel,
            ..
        } => format!(
            "{kind} {process}{}{}",
            hwnd_label(Some(*hwnd)),
            if *cancel { " (取り消し)" } else { "" }
        ),
        Action::BackgroundClick {
            process,
            hwnd,
            x,
            y,
        } => format!("{kind} {process}{} ({x}, {y})", hwnd_label(Some(*hwnd))),
        Action::Flash {
            process,
            title,
            hwnd,
            count,
            interval_ms,
        } => {
            let h = hwnd_label(*hwnd);
            let title = title
                .as_deref()
                .map(|t| format!(" \"{t}\""))
                .unwrap_or_default();
            let ms = interval_ms.unwrap_or(FLASH_INTERVAL_DEFAULT_MS);
            format!("{kind} {process}{title}{h} {count} 回 ({ms} ms)")
        }
    }
}

/// `type` の要約に添える改行とタブの数 (D-213)。文は出さないが、改行は Enter、タブは Tab として届き、許可の確認を
/// 通しうるので数は出す。どちらも無ければ空。改行の数え方は、CR・LF・CRLF をそれぞれ 1 つとみなす
/// `plan::normalize_newlines_crlf` に任せる (送る Enter の数と一致する)
fn enter_tab_label(text: &str) -> String {
    let newlines = normalize_newlines_crlf(text).matches("\r\n").count();
    let tabs = text.matches('\t').count();
    let parts: Vec<String> = [("改行", newlines), ("タブ", tabs)]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(name, n)| format!("{name} {n}"))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join("、"))
    }
}

/// 撮る対象の要約 (撮影と画面の待ち。D-081、D-213): window はプロセス (と題名)、region は矩形、
/// 両方あれば「プロセス (と題名) 矩形」(窓の中の範囲。D-178)、両方無ければ全画面
fn capture_target_summary(
    region: Option<&crate::script::Region>,
    window: Option<&crate::script::WindowTarget>,
) -> String {
    let window_label = |w: &crate::script::WindowTarget| match &w.title {
        Some(t) => format!("{} \"{t}\"{}", w.process, hwnd_label(w.hwnd)),
        None => format!("{}{}", w.process, hwnd_label(w.hwnd)),
    };
    match (region, window) {
        // window と一緒の region は窓の中の撮る範囲 (D-178)
        (Some(r), Some(w)) => format!("{} {}", window_label(w), crate::geometry::Rect::from(*r)),
        (Some(r), None) => crate::geometry::Rect::from(*r).to_string(),
        (None, Some(w)) => window_label(w),
        (None, None) => "全画面".to_string(),
    }
}

/// 要約に添える名指しの hwnd (D-180)。Some なら ` hwnd=0x..` (実行器の文と同じ 16 進)、None なら空
fn hwnd_label(hwnd: Option<u64>) -> String {
    hwnd.map(|h| format!(" hwnd={h:#x}")).unwrap_or_default()
}

/// 要約に出す窓の名指し: `<process> "<title>" hwnd=0x..` (無い欄は省く。`wait_for` と scroll の `until` が共有する)
fn named_window_label(process: &str, title: Option<&str>, hwnd: Option<u64>) -> String {
    let title = title.map(|t| format!(" \"{t}\"")).unwrap_or_default();
    format!("{process}{title}{}", hwnd_label(hwnd))
}

/// 要約に添える要素の条件 ` element=<name>/<type>` (`wait_for` と scroll の `until` が共有する)
fn element_filter_label(f: &crate::script::ElementFilter) -> String {
    // 完全一致の名前は name と見分けがつくように name_exact:"…" の形で出す (D-195)
    let exact = f
        .name_exact
        .as_deref()
        .map(|x| format!("name_exact:\"{x}\""));
    let parts: Vec<&str> = [
        f.name.as_deref(),
        exact.as_deref(),
        f.control_type.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(" element={}", parts.join("/"))
}

/// 結果の行に出す窓の題名 (close、resize、minimize、restore、end_session、background_click、flash)。撮影の許可が無く実行器が伏せた (None) なら「(題名は伏せた)」(D-152)
fn result_title(title: Option<&str>) -> String {
    match title {
        Some(t) => format!("\"{t}\""),
        None => "(題名は伏せた)".to_string(),
    }
}

/// `end_session` の結果の 1 行 (D-252)。頭の語はプロセスがどうなったかで、何を伝えたかをかっこに添える
fn end_session_line(e: &EndSessionInfo) -> String {
    let what = format!("{} {}", e.process, result_title(e.title.as_deref()));
    let i = e.action_index;
    let told = match e.told {
        Some(Told::Ending) => "終わると伝えた",
        Some(Told::Cancelled) if e.agreed == Some(false) => {
            "アプリが同意しなかったので、取り消しを伝えた"
        }
        Some(Told::Cancelled) => "取り消しを伝えた",
        None => "何も伝えていない",
    };
    match (e.exited, e.told) {
        (Some(true), _) => format!("終わった actions[{i}]: {what} ({told})"),
        (Some(false), Some(Told::Cancelled)) => {
            format!("取り消した actions[{i}]: {what} ({told}。プロセスは動いている)")
        }
        (Some(false), _) => format!("⚠ actions[{i}]: {what} はまだ動いている ({told})"),
        (None, _) => format!("⚠ actions[{i}]: {what} が終わったかは確かめられない ({told})"),
    }
}

/// `background_click` の結果の 1 行 (D-260)。言えるのは置いたことまでなので、「押した」とは言わない
fn background_click_line(b: &BackgroundClickInfo) -> String {
    format!(
        "押下のメッセージを置いた actions[{}]: {} {} ({}, {}) 受け手 {} (効いたかは分からない)",
        b.action_index,
        b.process,
        result_title(b.title.as_deref()),
        b.x,
        b.y,
        b.receiver.class
    )
}

/// `flash` の結果の 1 行 (D-264)。終わりを待たないので、始めたことまでしか言わない
fn flash_line(f: &FlashInfo) -> String {
    format!(
        "点滅を始めた actions[{}]: {} {} {} 回 ({} ms)",
        f.action_index,
        f.process,
        result_title(f.title.as_deref()),
        f.count,
        f.interval_ms
    )
}

/// エラーを結果の画面の行にする。`script` があれば、失敗した操作の要約を添える。
fn error_lines(e: &AppError, script: Option<&crate::script::Script>) -> Vec<String> {
    let mut lines = vec![format!(
        "✗ [{}] (終了コード {})",
        e.kind.code(),
        e.kind.exit_code()
    )];
    if let Some(i) = e.action_index {
        match script.and_then(|s| s.actions.get(i)) {
            Some(a) => lines.push(format!("actions[{i}]: {}", action_summary(a))),
            None => lines.push(format!("actions[{i}]")),
        }
    }
    lines.push(e.message.clone());
    lines.push(format!("次の手: {}", e.hint()));
    // 既定の次の手が「error.fix を人間に伝える」と言うので、人間が見る TUI にも直し方を出す (D-079)
    if let Some(fix) = e.fix() {
        lines.push(format!("直し方: {fix}"));
    }
    if let Some(line) = error_shot_line(e) {
        lines.push(line);
    }
    if let Some(line) = error_watch_line(e) {
        lines.push(line);
    }
    lines
}

/// 窓の応答の見張り (`watch_responding`。D-245) の結果を 1 行にする。`gaps` は省いた区間も含めた数
fn watch_line(probes: u64, gaps: usize, longest_ms: u64, lost: bool) -> String {
    let mut line = if probes == 0 {
        "窓の応答は測れなかった".to_string()
    } else {
        format!("応答しなかった区間 {gaps} 件、最長 {longest_ms} ms")
    };
    if lost {
        line.push_str(" (途中で窓が消えた)");
    }
    line
}

/// 失敗の結果の `watch_responding` (D-245) を 1 行にする。キーが無ければ None
fn error_watch_line(e: &AppError) -> Option<String> {
    let w = e.progress.as_deref()?.get("watch_responding")?;
    let number = |key: &str| w.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
    let listed = w
        .get("unresponsive")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    let omitted = usize::try_from(number("omitted")).unwrap_or(usize::MAX);
    Some(watch_line(
        number("probes"),
        listed.saturating_add(omitted),
        number("longest_ms"),
        w.get("lost_at_ms").is_some(),
    ))
}

/// 失敗の結果の `error_shot` (操作列の on_error で撮った 1 枚。D-158) を 1 行にする。キーが無ければ None
fn error_shot_line(e: &AppError) -> Option<String> {
    let shot = e.progress.as_deref()?.get("error_shot")?;
    let text = |key: &str| shot.get(key).and_then(|v| v.as_str()).unwrap_or("");
    Some(if shot.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        format!("失敗のとき撮った → {}", text("path"))
    } else {
        format!(
            "失敗のとき撮れなかった: [{}] {}",
            text("code"),
            text("message")
        )
    })
}

/// 検証の問題を結果の画面の行にする (上限あり。全件は `ai-cu validate`)。
fn preflight_issue_lines(r: &PreflightReport) -> Vec<String> {
    let issues = &r.validation.issues;
    let mut lines = vec![format!(
        "ファイル: {} ({} 操作、{} 件の問題)",
        r.path.display(),
        r.actions(),
        issues.len()
    )];
    for i in issues.iter().take(MAX_ISSUE_LINES) {
        lines.push(match i.action_index {
            Some(n) => format!("[{}] actions[{n}]: {}", i.code, i.message),
            None => format!("[{}] {}", i.code, i.message),
        });
    }
    if issues.len() > MAX_ISSUE_LINES {
        lines.push(format!(
            "…他 {} 件 (`ai-cu validate` で全件)",
            issues.len() - MAX_ISSUE_LINES
        ));
    }
    if let Some(kind) = r.validation.error_kind() {
        // 次の手と直し方は、終了コードと添字を決めた最初の問題のもの (`Validation::first_issue`。D-079、D-210)
        let first = r.validation.first_issue();
        let hint = first
            .and_then(|i| i.hint.as_deref())
            .unwrap_or_else(|| kind.hint());
        lines.push(format!("次の手: {hint}"));
        if let Some(fix) = first.and_then(|i| i.fix.as_deref()) {
            lines.push(format!("直し方: {fix}"));
        }
    }
    lines
}

/// 確認の画面の行 (要約、判定に使う層、停止の手段、注意)。
fn confirm_lines(r: &PreflightReport) -> Vec<String> {
    let mut lines = vec![
        format!("ファイル: {}", r.path.display()),
        format!(
            "操作 {} 件 / バッチ {} / 待ち {} ms / 撮影 {} 枚",
            r.actions(),
            r.batches,
            r.wait_total_ms,
            r.screenshots
        ),
        format!("判定に使う設定 (保存済み): {}", r.layer_sources.join(", ")),
    ];
    // on_error は失敗したときだけ撮るので、件数の行の撮影の枚数には数えない (D-158)
    if let Some(on_error) = &r.script.on_error {
        lines.insert(2, format!("失敗のとき撮る → {}", on_error.screenshot.path));
    }
    // 入力の届く先の指定 (D-226)。process は操作列の字なので、操作の要約と同じく制御文字を替える
    if let Some(t) = &r.script.target {
        lines.insert(
            2,
            format!(
                "入力の届く先: {}{} だけ (違えば送らずに 7)",
                crate::text::escape_line_breaks(&t.process),
                crate::run::hwnd_shown(t.hwnd)
            ),
        );
    }
    // 応答を見張る窓 (D-245)。process の扱いは上の行と同じ
    if let Some(w) = &r.script.watch_responding {
        lines.insert(
            2,
            format!(
                "応答を見張る窓: {}{} (しきい値 {} ms)",
                crate::text::escape_line_breaks(&w.process),
                crate::run::hwnd_shown(w.hwnd),
                w.threshold_ms
            ),
        );
    }
    let mut stop = format!(
        "停止: マウスを {} px 以上動かす / 最大 {} ms",
        r.mouse_threshold_px, r.max_duration_ms
    );
    if !r.sentinel_files.is_empty() {
        stop.push_str(&format!(" / 目印ファイル {}", r.sentinel_files.join(", ")));
    }
    lines.push(stop);
    lines.push(match r.first_batch {
        Some(FirstBatch::Keyboard) => {
            "⚠ 最初の操作はキー入力: カウントダウンの間に対象のウィンドウを前面にしないと、何も送らずに 7 で止まる".into()
        }
        Some(FirstBatch::Mouse) => {
            "最初の操作はマウス: その点の下のウィンドウに届く (端末が覆っていれば 7 で止まる)".into()
        }
        Some(FirstBatch::Focus) => {
            "最初の操作は focus: 対象のウィンドウを前面にしてから送る (端末が前面のままでよい。カウントダウンの間は触らない。人が操作中なら 10、前面にできなければ 11 で、何も送らずに止まる)".into()
        }
        Some(FirstBatch::Close) => {
            "最初の操作は close: 前面は変えず、対象のウィンドウに WM_CLOSE を置く (前面で人が使っていれば 10、見つからなければ 12 で止まる)".into()
        }
        Some(FirstBatch::Resize) => {
            "最初の操作は resize: 前面は変えず、対象の窓の大きさを変える (最小化・最大化なら 7、前面で人が使っていれば 10、見つからなければ 12 で止まる)".into()
        }
        Some(FirstBatch::Minimize) => {
            "最初の操作は minimize: 対象の窓を最小化する (対象が前面なら前面は次の窓に移る。無効か応答しなければ 7、前面で人が使っていれば 10、見つからなければ 12 で止まる)".into()
        }
        Some(FirstBatch::Restore) => {
            "最初の操作は restore: 最小化の窓を前面を変えずに戻す (前面が端末か同じアプリでなければ 7、無効か応答しなければ 7、人が使っていれば 10、見つからなければ 12、ロック中は 14 で止まる)".into()
        }
        Some(FirstBatch::EndSession) => {
            "最初の操作は end_session: 前面は変えず、対象のアプリのプロセスの窓すべてに、サインアウトの知らせを送る (送らない相手なら 7、同じアプリを前面で人が使っていれば 10、見つからなければ 12 で止まる)".into()
        }
        Some(FirstBatch::BackgroundClick) => {
            "最初の操作は background_click: 前面は変えず、対象の窓の中に押下のメッセージを置く (最小化・無効・応答しない窓や、中身の外の点なら 7、前面で人が使っていれば 10、見つからなければ 12 で止まる)".into()
        }
        Some(FirstBatch::Flash) => {
            "最初の操作は flash: 前面は変えず、対象の窓とタスクバーのボタンを点滅させる (許可の外か応答しない窓なら 7、見つからなければ 12 で止まる)".into()
        }
        // clipboard はバッチを作らない (D-157)。clipboard を含むなら、そう書く。find (D-254) は要素の読み取り
        None if r.clipboards > 0 => {
            "入力のバッチは無い (待ち、撮影、要素の読み取り、clipboard だけ)".into()
        }
        None => "入力のバッチは無い (待ち、撮影、要素の読み取りだけ)".into(),
    });
    if r.closes > 0 {
        lines.push(format!(
            "⚠ close が {} 件: 対象のウィンドウを閉じる (タブのあるアプリはタブをすべて閉じる。保存の確認が出ることがある)",
            r.closes
        ));
    }
    if r.resizes > 0 {
        lines.push(format!(
            "⚠ resize が {} 件: 窓の大きさを変える (前面は変えない)",
            r.resizes
        ));
    }
    if r.minimizes > 0 {
        lines.push(format!(
            "⚠ minimize が {} 件: 窓を最小化する (対象が前面なら前面が移る)",
            r.minimizes
        ));
    }
    if r.restores > 0 {
        lines.push(format!(
            "⚠ restore が {} 件: 最小化の窓を画面に戻す (前面は変えない)",
            r.restores
        ));
    }
    if r.clipboards > 0 {
        lines.push(format!(
            "⚠ clipboard が {} 件: クリップボードを上書きする (元の中身は戻らない)",
            r.clipboards
        ));
    }
    if r.end_sessions > 0 {
        lines.push(format!(
            "⚠ end_session が {} 件: アプリのプロセスごと終わらせる知らせを送る (同じプロセスの窓は全部閉じうる。知らせた後に止めても、取り消せない)",
            r.end_sessions
        ));
    }
    if r.background_clicks > 0 {
        lines.push(format!(
            "⚠ background_click が {} 件: 裏の窓の中を押す (前面は変えない。効いたかは結果に出ない)",
            r.background_clicks
        ));
    }
    if r.flashes > 0 {
        lines.push(format!(
            "⚠ flash が {} 件: 窓とタスクバーのボタンを点滅させる (終わりを待たずに次へ進む。止めても残りの回数は続く)",
            r.flashes
        ));
    }
    if r.unrestricted {
        lines.push(
            "⚠ 許可リスト (アプリ、クラス、領域) が空: どのアプリにも送れる設定。外すのはこの端末だけで、AI を動かしている別の端末には、拒否リストに無ければ届く"
                .into(),
        );
    }
    lines.push(format!(
        "y を押すと {} 秒のカウントダウン。その間に対象のウィンドウを前面にして、マウスから手を離す",
        RUN_COUNTDOWN_MS / 1000
    ));
    lines.push("実行中はキーでは止められない。止めるにはマウスを大きく動かす".into());
    lines
}

/// 確認の画面の操作の一覧。番号は 0 から (失敗の画面の `actions[i]` と同じ。D-213)
fn operation_lines(script: &Script) -> Vec<String> {
    script
        .actions
        .iter()
        .enumerate()
        .map(|(i, a)| format!("[{i}] {}", action_summary(a)))
        .collect()
}

/// 確認の画面のキーの案内。`↑↓` は、足しても 1 行に収まる幅のときだけ付ける (折れると注意の行が減る。D-213)
fn run_confirm_keys(area_w: u16) -> String {
    let y = format!("y 実行 ({} 秒後)", RUN_COUNTDOWN_MS / 1000);
    let cancel = "Esc など 取りやめる";
    let long = format!("{y}   ↑↓ 操作を見る   {cancel}");
    if UnicodeWidthStr::width(long.as_str()) <= usize::from(area_w.saturating_sub(2)) {
        long
    } else {
        format!("{y}   {cancel}")
    }
}

/// 確認の画面の本文 (D-213)。今までの行 `base` を先に置き、残りの高さに操作の一覧 `ops` を出す。
/// 入りきれば先頭から全部 (`top` は使わない)。入りきらなければ `top` から入るだけ出し、残りを空の行で埋めて
/// 枠の高さを変えない。1 件も出せなければ、`base` は一覧の無いときと同じに切り、案内の上の空の行で知らせる
fn run_confirm_body(area: TuiRect, base: &[String], ops: &[String], top: usize) -> DialogBody {
    let n = ops.len();
    let last = n.saturating_sub(1);
    let head_all = format!("操作の中身 ({n} 件):");
    let head_part = |a: usize, b: usize| format!("操作の中身 ([{a}]〜[{b}] / {n} 件。↑↓ で送る):");
    let hidden = format!("⚠ 操作 {n} 件は入りきらない (端末を広げる)");
    // 見出しは送る位置で長さが変わるので、一番長い形で幅と高さを決める
    let head_max = head_part(last, last);
    let fit = DialogFit::new(
        area,
        base.iter()
            .chain(ops)
            .chain([&head_max, &hidden])
            .map(String::as_str),
        &run_confirm_keys(area.width),
    );
    let mut rows = fit.wrap(base);
    if n == 0 {
        return fit.body(rows);
    }
    let room = fit.budget.saturating_sub(rows.len());
    let mut all = wrap_chars(&head_all, fit.inner_w);
    all.extend(fit.wrap(ops));
    if all.len() <= room {
        rows.extend(all);
        return fit.body(rows);
    }
    let head_h = wrap_chars(&head_max, fit.inner_w).len();
    if room <= head_h {
        let mut body = fit.body(rows);
        body.gap = hidden;
        return body;
    }
    let list_h = room - head_h;
    let first = top.min(last);
    let mut shown = wrap_chars(&ops[first], fit.inner_w);
    let mut end = first;
    if shown.len() > list_h {
        shown.truncate(list_h);
        if let Some(row) = shown.last_mut() {
            while UnicodeWidthStr::width(row.as_str()) + 1 > fit.inner_w && row.pop().is_some() {}
            row.push('…');
        }
    }
    for (i, op) in ops.iter().enumerate().skip(first + 1) {
        let next = wrap_chars(op, fit.inner_w);
        if shown.len() + next.len() > list_h {
            break;
        }
        shown.extend(next);
        end = i;
    }
    rows.extend(wrap_chars(&head_part(first, end), fit.inner_w));
    rows.extend(shown);
    rows.resize(fit.budget, String::new());
    fit.body(rows)
}

fn countdown_lines(r: &PreflightReport, remaining_ms: u64) -> Vec<String> {
    vec![
        format!("ファイル: {}", r.path.display()),
        "対象のウィンドウを前面にして、マウスから手を離す".into(),
        format!(
            "取りやめは Esc か q (この端末が前面の間だけ届く)。残り {} 秒",
            remaining_ms.div_ceil(1000)
        ),
    ]
}

fn running_lines(r: &PreflightReport) -> Vec<String> {
    let mut lines = vec![
        format!("ファイル: {}", r.path.display()),
        format!(
            "止めるには: マウスを {} px 以上動かす / 最大 {} ms で止まる",
            r.mouse_threshold_px, r.max_duration_ms
        ),
    ];
    if !r.sentinel_files.is_empty() {
        lines.push(format!(
            "目印ファイルを作る: {}",
            r.sentinel_files.join(", ")
        ));
    }
    lines.push("キーでは止められない (画面は実行が終わるまで更新されない)".into());
    lines
}

/// ディレクトリ直下の `*.json` (再帰しない、名前順)。読み取りだけ。
pub fn list_scripts(dir: &Path) -> Result<Vec<ScriptCandidate>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out: Vec<ScriptCandidate> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        })
        .map(|e| ScriptCandidate {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path(),
        })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

fn apply_scalar(c: &mut Config, f: Field, v: &str) {
    match f {
        Field::MaxActions => c.limits.max_actions = v.parse().unwrap_or(c.limits.max_actions),
        Field::MaxDurationMs => {
            c.limits.max_duration_ms = v.parse().unwrap_or(c.limits.max_duration_ms)
        }
        Field::MaxTextLen => c.limits.max_text_len = v.parse().unwrap_or(c.limits.max_text_len),
        Field::MouseThreshold => {
            c.stop.mouse_threshold_px = v.parse().unwrap_or(c.stop.mouse_threshold_px)
        }
        Field::SentinelFile => c.stop.sentinel_file = v.to_string(),
        Field::CaptureIdleMs => c.capture.min_idle_ms = v.parse().unwrap_or(c.capture.min_idle_ms),
        Field::CaptureSaveDirs => c.capture.save_dirs = split_save_dirs(v),
        Field::McpRequireApproval => c.mcp.require_approval = split_mcp_tools(v),
        Field::IndicatorLeadMs => c.indicator.lead_ms = v.parse().unwrap_or(c.indicator.lead_ms),
        Field::IndicatorQuietMs => c.indicator.quiet_ms = v.parse().unwrap_or(c.indicator.quiet_ms),
        Field::IndicatorLeadMaxMs => {
            c.indicator.lead_max_ms = v.parse().unwrap_or(c.indicator.lead_max_ms)
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 描画
// ---------------------------------------------------------------------------

/// allow は強調の青 (`accent`)、deny は `danger`。緑は「安全」と読まれるので、実入力を許す側の allow に使わない (D-129)
fn side_color(th: &Theme, side: Side) -> Color {
    match side {
        Side::Allow => th.accent,
        Side::Deny => th.danger,
    }
}

/// 節の見出しの色。allow と deny の節はその色、他は本文の色
fn section_color(th: &Theme, f: Field) -> Color {
    match f {
        Field::List(side, _) => side_color(th, side),
        _ => th.text,
    }
}

/// 本文の基本の書式。色を持たない文字 (項目の名前、説明、帯、ダイアログの本文、入力欄の文字) は
/// 端末の既定の前景ではなく、テーマの `text` の役割で塗る (D-129)
fn body_style(th: &Theme) -> Style {
    Style::new().fg(th.text)
}

/// 実入力とパスワード入力の「有効」。重さを色だけに任せず ⚠ を添える (D-129)
const ON_DANGER: &str = "⚠ 有効";

fn status_style(th: &Theme, kind: StatusKind) -> Style {
    match kind {
        StatusKind::Info => Style::new().fg(th.muted),
        StatusKind::Ok => Style::new().fg(th.ok),
        StatusKind::Warn => Style::new().fg(th.warn),
        StatusKind::Error => Style::new().fg(th.danger).add_modifier(Modifier::BOLD),
    }
}

/// ダイアログの重さ。枠とキーの案内の色を役割で決める (`render_dialog`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Info,
    Ok,
    Warn,
    Danger,
}

impl Tone {
    fn color(self, th: &Theme) -> Color {
        match self {
            Tone::Info => th.accent,
            Tone::Ok => th.ok,
            Tone::Warn => th.warn,
            Tone::Danger => th.danger,
        }
    }
}

/// 有効な状態の要約 (上部の帯)。
fn summary_lines(cfg: &Config, th: &Theme) -> Vec<Line<'static>> {
    let target = |kind: ListKind, all: &str| {
        let l = list_ref(cfg, Side::Allow, kind);
        if l.is_empty() {
            all.to_string()
        } else {
            format!("{} 件", l.len())
        }
    };
    let deny_total: usize = KINDS
        .iter()
        .map(|k| list_ref(cfg, Side::Deny, *k).len())
        .sum();
    let mut first = vec![
        Span::raw("実入力: "),
        if cfg.general.input_enabled {
            Span::styled(
                ON_DANGER,
                Style::new().fg(th.danger).add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(on_off(false), Style::new().fg(th.ok))
        },
        Span::raw("  撮影: "),
        Span::styled(
            on_off(cfg.general.capture_enabled),
            if cfg.general.capture_enabled {
                Style::new().fg(th.warn)
            } else {
                Style::new().fg(th.ok)
            },
        ),
        Span::raw(format!(
            "  アプリ: {}  領域: {}  操作: {}  拒否: {} 件",
            target(ListKind::Processes, "全て"),
            target(ListKind::Regions, "全画面"),
            target(ListKind::Actions, "全て"),
            deny_total
        )),
    ];
    if !cfg.general.input_enabled {
        first.push(Span::styled(
            "  (実入力は無効: run はすべて拒否)",
            Style::new().fg(th.muted),
        ));
    }
    let mut out = vec![Line::from(first)];
    if unrestricted(cfg) {
        out.push(Line::styled(
            "⚠ 許可リスト (アプリ、クラス、領域) が空: どのアプリ、どの画面にも実入力できる",
            Style::new().fg(th.danger).add_modifier(Modifier::BOLD),
        ));
    }
    out
}

pub fn render(app: &App, frame: &mut Frame) {
    let area = frame.area();
    let th = app.theme();
    let summary = summary_lines(&app.config, th);
    // 下の 2 行: メッセージの行 (無ければ空行。長ければ 2 行に折る) と、常に出すキーの案内の行 (D-130)
    let status_h = if UnicodeWidthStr::width(app.status.as_str()) > area.width as usize {
        2
    } else {
        1
    };
    let [title, banner, body, status, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(summary.len() as u16),
        Constraint::Fill(1),
        Constraint::Length(status_h),
        Constraint::Length(1),
    ])
    .areas(area);
    // ダイアログはキーの案内の行に重ねない
    let dialog_area = TuiRect {
        height: area.height.saturating_sub(1),
        ..area
    };

    // 題名: ファイルと層の種類と未保存の件数
    let layer = match app.target.layer {
        EditLayer::Overlay => Span::styled(
            " [追加の層: allow は基本の層より広げられない]",
            Style::new().fg(th.warn),
        ),
        EditLayer::DefaultFloor => {
            Span::styled(" [基本の層: 既定の場所]", Style::new().fg(th.muted))
        }
        EditLayer::DevFloor => Span::styled(
            format!(" [基本の層: 開発シェル ({})]", config::ENV_DEV_FLOOR),
            Style::new().fg(th.muted),
        ),
    };
    let mut t = vec![
        Span::styled(
            "ai-cu 設定",
            Style::new().fg(th.text).add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(" — {}", app.target.path.display())),
        layer,
    ];
    if app.dirty() {
        let n = app.changed_count();
        t.push(Span::styled(
            format!(" [未保存 {n} 件]"),
            Style::new().fg(th.warn).add_modifier(Modifier::BOLD),
        ));
        t.push(Span::styled(" — ", Style::new().fg(th.muted)));
        t.push(Span::styled(
            "s",
            Style::new().fg(th.warn).add_modifier(Modifier::BOLD),
        ));
        t.push(Span::styled(" で保存", Style::new().fg(th.muted)));
    }
    frame.render_widget(Paragraph::new(Line::from(t)).style(body_style(th)), title);
    frame.render_widget(Paragraph::new(summary).style(body_style(th)), banner);

    if body.width < NARROW_WIDTH {
        // 1 ペイン: 右に入っているとき (操作列の一覧を含む) は右ペインを全画面で出す
        if app.focus == Focus::Right || matches!(app.overlay, Overlay::ScriptPicker { .. }) {
            render_right(app, frame, body, true);
        } else {
            render_left(app, frame, body);
        }
    } else {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(body);
        render_left(app, frame, left);
        render_right(app, frame, right, false);
    }

    frame.render_widget(
        Paragraph::new(app.status.as_str())
            .style(status_style(th, app.status_kind))
            .wrap(Wrap { trim: false }),
        status,
    );
    frame.render_widget(Paragraph::new(key_bar(app, keys.width)), keys);

    match &app.overlay {
        Overlay::Confirm { title, lines, .. } => render_dialog(
            frame,
            dialog_area,
            title,
            lines,
            "y 実行する   それ以外のキー 取りやめる",
            Tone::Warn,
            th,
        ),
        Overlay::QuitDialog => render_dialog(
            frame,
            dialog_area,
            "未保存の変更がある",
            &[format!(
                "{} 件の項目が保存されていない。",
                app.changed_count()
            )],
            "s 保存して終了   y 破棄して終了   Esc 戻る   Ctrl+C 強制終了",
            Tone::Warn,
            th,
        ),
        Overlay::Help => render_dialog(
            frame,
            dialog_area,
            "ヘルプ",
            &help_lines(),
            "何かキーを押すと閉じる",
            Tone::Info,
            th,
        ),
        Overlay::RunConfirm { report, top } => draw_dialog(
            frame,
            dialog_area,
            "実行の確認",
            run_confirm_body(
                dialog_area,
                &confirm_lines(report),
                &operation_lines(&report.script),
                *top,
            ),
            if report.unrestricted {
                Tone::Danger
            } else {
                Tone::Warn
            },
            th,
        ),
        Overlay::Countdown {
            report,
            remaining_ms,
            ..
        } => render_dialog(
            frame,
            dialog_area,
            &format!("実行まで {} 秒", remaining_ms.div_ceil(1000)),
            &countdown_lines(report, *remaining_ms),
            "Esc / q 取りやめ",
            Tone::Danger,
            th,
        ),
        Overlay::Running { report } => render_dialog(
            frame,
            dialog_area,
            "実行中…",
            &running_lines(report),
            "止めるにはマウスを大きく動かす",
            Tone::Danger,
            th,
        ),
        Overlay::RunResult { title, lines, ok } => render_dialog(
            frame,
            dialog_area,
            title,
            lines,
            "Enter / Esc 閉じる",
            if *ok { Tone::Ok } else { Tone::Danger },
            th,
        ),
        _ => {}
    }
}

/// キーの案内の札の見え方 (D-130)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TagLook {
    /// キーは accent の太字、意味は muted
    Normal,
    /// 変更が無いときの s / u。キーも意味も muted (控えめ)
    Quiet,
    /// 未保存のときの s / u。キーは warn の太字、意味は text
    Urgent,
}

/// キーの案内の札 (キー, 意味)。`keep` は幅が足りなくても落とさない
struct KeyTag {
    key: &'static str,
    what: String,
    keep: bool,
    look: TagLook,
}

fn tag(key: &'static str, what: impl Into<String>) -> KeyTag {
    KeyTag {
        key,
        what: what.into(),
        keep: false,
        look: TagLook::Normal,
    }
}

impl KeyTag {
    fn keep(mut self) -> Self {
        self.keep = true;
        self
    }

    fn look(mut self, look: TagLook) -> Self {
        self.look = look;
        self
    }

    fn width(&self) -> usize {
        UnicodeWidthStr::width(self.key) + 1 + UnicodeWidthStr::width(self.what.as_str())
    }
}

/// 札と札の区切り
const TAG_SEP: &str = "   ";

/// 場面ごとの札の並び (spec の「キーの案内」)。場面は `overlay`、`focus`、`dirty()` で決める
fn key_tags(app: &App) -> Vec<KeyTag> {
    let save_undo = |look| [tag("s", "保存").look(look), tag("u", "元に戻す").look(look)];
    match &app.overlay {
        Overlay::None => {
            let dirty = app.dirty();
            let mut v = Vec::new();
            if dirty {
                v.extend(save_undo(TagLook::Urgent));
            }
            if app.focus == Focus::Right && app.field().is_list() {
                // 右ペインの一覧: 一覧のキー。未保存のときだけ先頭に s / u
                v.extend([
                    tag("↑↓", "選ぶ"),
                    tag("Enter", "編集/追加"),
                    tag("a", "追加"),
                    tag("d", "削除"),
                ]);
                if !dirty {
                    v.push(tag("u", "元に戻す").look(TagLook::Quiet));
                }
                v.push(tag("←", "戻る").keep());
            } else {
                v.extend([tag("↑↓", "選ぶ"), tag("Enter", "開く・切替")]);
                if !dirty {
                    v.extend(save_undo(TagLook::Quiet));
                }
                v.extend([
                    tag("r", "実行"),
                    tag("F1", "ヘルプ").keep(),
                    tag("Esc", "終了").keep(),
                ]);
            }
            v
        }
        Overlay::Edit { .. } => vec![
            tag("Enter", "確定").keep(),
            tag("Esc", "取消").keep(),
            tag("←→ Home End", "移動"),
            tag("Ctrl+U", "全消去"),
        ],
        Overlay::Checklist { .. } => vec![
            tag("Space", "切替"),
            tag("a", "全部"),
            tag("Enter", "確定").keep(),
            tag("Esc", "取消").keep(),
        ],
        Overlay::Picker { kind, .. } => {
            let mut v = vec![tag("↑↓", "選ぶ"), tag("Enter", "追加").keep()];
            if *kind != ListKind::Regions {
                v.push(tag("F5", "再読み込み"));
            }
            v.push(tag("Esc", "取消").keep());
            v
        }
        Overlay::ScriptPicker { .. } => vec![
            tag("↑↓", "選ぶ"),
            tag("Enter", "検証").keep(),
            tag("F5", "再読み込み"),
            tag("Esc", "取消").keep(),
        ],
        Overlay::Confirm { .. } => vec![
            tag("y", "実行する").keep(),
            tag("それ以外のキー", "取りやめる").keep(),
        ],
        Overlay::QuitDialog => vec![
            tag("s", "保存して終了").keep(),
            tag("y", "破棄して終了").keep(),
            tag("Esc", "戻る").keep(),
            tag("Ctrl+C", "強制終了"),
        ],
        Overlay::Help => vec![tag("何かキー", "閉じる").keep()],
        Overlay::RunConfirm { .. } => vec![
            tag("y", format!("実行 ({} 秒後)", RUN_COUNTDOWN_MS / 1000)).keep(),
            tag("↑↓", "操作を見る"),
            tag("Esc など", "取りやめる").keep(),
        ],
        Overlay::Countdown { .. } => vec![tag("Esc / q", "取りやめ").keep()],
        Overlay::Running { .. } => vec![tag("マウスを大きく動かす", "止める").keep()],
        Overlay::RunResult { .. } => vec![tag("Enter / Esc", "閉じる").keep()],
    }
}

/// 最下行のキーの案内 (D-130)。幅が足りなければ、`keep` でない札を右から落とす
fn key_bar(app: &App, width: u16) -> Line<'static> {
    let th = app.theme();
    let mut tags = key_tags(app);
    let total = |tags: &[KeyTag]| {
        tags.iter().map(KeyTag::width).sum::<usize>() + TAG_SEP.len() * tags.len().saturating_sub(1)
    };
    while total(&tags) > usize::from(width) {
        match tags.iter().rposition(|t| !t.keep) {
            Some(i) => {
                tags.remove(i);
            }
            None => break,
        }
    }
    let mut spans = Vec::new();
    for (i, t) in tags.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(TAG_SEP));
        }
        let (key_style, what_style) = match t.look {
            TagLook::Normal => (
                Style::new().fg(th.accent).add_modifier(Modifier::BOLD),
                Style::new().fg(th.muted),
            ),
            TagLook::Quiet => (Style::new().fg(th.muted), Style::new().fg(th.muted)),
            TagLook::Urgent => (
                Style::new().fg(th.warn).add_modifier(Modifier::BOLD),
                Style::new().fg(th.text),
            ),
        };
        spans.push(Span::styled(t.key, key_style));
        spans.push(Span::styled(format!(" {}", t.what), what_style));
    }
    Line::from(spans)
}

fn pane_block(th: &Theme, title: String, focused: bool) -> Block<'static> {
    let style = if focused {
        Style::new().fg(th.focus)
    } else {
        Style::new().fg(th.border)
    };
    Block::bordered()
        .border_type(if focused {
            BorderType::Thick
        } else {
            BorderType::Plain
        })
        .border_style(style)
        .title(title)
}

fn render_left(app: &App, frame: &mut Frame, area: TuiRect) {
    let th = app.theme();
    let fs = fields();
    let mut items: Vec<ListItem> = Vec::new();
    let mut selected_row = 0;
    let mut last_section = "";
    let name_w = fs
        .iter()
        .map(|f| UnicodeWidthStr::width(f.name()))
        .max()
        .unwrap_or(0);
    for (i, f) in fs.iter().enumerate() {
        if f.section() != last_section {
            last_section = f.section();
            let color = section_color(th, *f);
            items.push(ListItem::new(Line::styled(
                format!("── {} ", last_section),
                Style::new().fg(color).add_modifier(Modifier::BOLD),
            )));
        }
        if i == app.selected {
            selected_row = items.len();
        }
        let changed = field_changed(&app.config, &app.saved, *f);
        let pad = name_w.saturating_sub(UnicodeWidthStr::width(f.name()));
        let mut value = shown_value(app, *f);
        let value_style = match f {
            // 実入力とパスワード入力は安全を緩める側 (D-090)。有効は danger、無効 (安全側) は上部の帯と同じ ok
            Field::InputEnabled | Field::PasswordInput => {
                if toggle_value(&app.config, *f) {
                    value = ON_DANGER.into();
                    Style::new().fg(th.danger).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(th.ok)
                }
            }
            Field::CaptureEnabled if app.config.general.capture_enabled => Style::new().fg(th.warn),
            // 撮影と全画面の撮影の「無効」も安全側なので、上部の帯と同じ ok (D-129)
            Field::CaptureEnabled | Field::CaptureFullScreen if !toggle_value(&app.config, *f) => {
                Style::new().fg(th.ok)
            }
            _ => Style::new().fg(th.accent),
        };
        items.push(ListItem::new(Line::from(vec![
            Span::styled(
                if changed { "● " } else { "  " },
                Style::new().fg(th.changed),
            ),
            Span::styled(format!("{}{}  ", f.name(), " ".repeat(pad)), body_style(th)),
            Span::styled(value, value_style),
        ])));
    }
    let focused = app.focus == Focus::Left && app.overlay == Overlay::None;
    let list = List::new(items)
        .block(pane_block(th, " 項目 ".into(), focused))
        .highlight_symbol("▶")
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut state = ListState::default().with_selected(Some(selected_row));
    frame.render_stateful_widget(list, area, &mut state);
}

/// 右の枠の上部 (項目の鍵と説明) の折り返しの設定。描画と `wrapped_height` の両方がこれを使い、
/// 測る折り返しと描く折り返しが黙ってずれないようにする (D-191)
const HEADER_WRAP: Wrap = Wrap { trim: false };

/// `lines` を幅 `width` で `HEADER_WRAP` のとおり折り返したときの行数。見えない作業用の Buffer に
/// 同じ Paragraph を描き、末尾に足した番兵の行の位置で測る。ratatui の折り返しの規則 (空白の境目、
/// 長い語の分割、全角) を写さずに一致させるため (D-191)。幅 0 は 1 として扱う
fn wrapped_height(lines: &[Line<'_>], width: u16) -> usize {
    let w = width.max(1);
    let cap: usize = lines.iter().map(|l| l.width().max(1)).sum::<usize>() + 2;
    let h = u16::try_from(cap).unwrap_or(u16::MAX);
    let mut text: Vec<Line> = lines.to_vec();
    text.push(Line::raw("#"));
    let area = TuiRect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    Paragraph::new(text)
        .wrap(HEADER_WRAP)
        .render(area, &mut buf);
    // 番兵は最後の行なので、下から最初に空白でないセルを持つ行が番兵の行
    (0..h)
        .rev()
        .find(|&y| (0..w).any(|x| !buf[(x, y)].symbol().trim().is_empty()))
        .map_or(usize::from(h), usize::from)
}

fn render_right(app: &App, frame: &mut Frame, area: TuiRect, narrow: bool) {
    let th = app.theme();
    let f = app.field();
    let picking_script = matches!(app.overlay, Overlay::ScriptPicker { .. });
    let crumb = if picking_script {
        " 操作列を実行 ".to_string()
    } else if narrow {
        format!(" {} (← 戻る) ", f.location())
    } else {
        format!(" {} ", f.name())
    };
    let focused = app.focus == Focus::Right && app.overlay == Overlay::None;
    let block = pane_block(
        th,
        crumb,
        focused
            || !matches!(
                app.overlay,
                Overlay::None | Overlay::Help | Overlay::QuitDialog | Overlay::Confirm { .. }
            ),
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut header: Vec<Line> = if picking_script {
        vec![
            Line::raw("操作列 JSON を選んで検証し、確認してから実行する。"),
            Line::raw(format!(
                "判定は保存済みの設定で行う。実行の前に {} 秒のカウントダウンがある。",
                RUN_COUNTDOWN_MS / 1000
            )),
        ]
    } else {
        let mut h = vec![Line::styled(f.key(), Style::new().fg(th.muted))];
        h.extend(f.description().into_iter().map(Line::raw));
        h
    };
    header.push(Line::raw(""));
    // 折り返した後の行数で高さを決める。下の一覧や入力欄のために、少なくとも 6 行は残す
    let wrapped = wrapped_height(&header, inner.width);
    let header_h = u16::try_from(wrapped)
        .unwrap_or(u16::MAX)
        .min(inner.height.saturating_sub(6).max(2));
    let [head, rest] =
        Layout::vertical([Constraint::Length(header_h), Constraint::Fill(1)]).areas(inner);
    frame.render_widget(
        Paragraph::new(header)
            .style(body_style(th))
            .wrap(HEADER_WRAP),
        head,
    );

    // 追加や編集の最中も、今の値と効果が見えるように、上に 1 行の要約を出す
    let rest = match (&app.overlay, f) {
        (Overlay::Edit { .. } | Overlay::Picker { .. }, Field::List(side, _)) => {
            let [summary, below] =
                Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(rest);
            let color = side_color(th, side);
            frame.render_widget(
                Paragraph::new(Line::styled(
                    format!("今の値: {}", short_value(&app.config, f)),
                    Style::new().fg(color),
                )),
                summary,
            );
            below
        }
        _ => rest,
    };

    match &app.overlay {
        Overlay::Edit {
            field,
            item,
            editor,
        } if *field == f => render_editor(app, frame, rest, *field, *item, editor),
        Overlay::Checklist {
            side,
            checked,
            cursor,
        } => render_checklist(th, frame, rest, *side, checked, *cursor),
        Overlay::Picker {
            side,
            kind,
            filter,
            cursor,
        } => render_picker(app, frame, rest, *side, *kind, filter, *cursor),
        Overlay::ScriptPicker { filter, cursor } => {
            render_script_picker(app, frame, rest, filter, *cursor)
        }
        _ => match f {
            Field::List(side, kind) => render_list_values(app, frame, rest, side, kind),
            _ => {
                let mut lines = vec![Line::from(vec![
                    Span::raw("現在の値: "),
                    Span::styled(shown_value(app, f), Style::new().fg(th.accent)),
                ])];
                lines.push(Line::raw(""));
                lines.push(Line::styled(
                    match f {
                        Field::InputEnabled
                        | Field::CaptureEnabled
                        | Field::PasswordInput
                        | Field::CaptureFullScreen => {
                            "左の一覧で Enter: 切り替え (有効にするときは確認する)"
                        }
                        Field::IndicatorEnabled | Field::IndicatorSound => {
                            "左の一覧で Enter: 切り替え"
                        }
                        Field::Theme => {
                            "左の一覧で Enter: 切り替え (auto → calm → calm-light → ansi → mono)"
                        }
                        _ => "左の一覧で Enter: 編集する",
                    },
                    Style::new().fg(th.muted),
                ));
                frame.render_widget(
                    Paragraph::new(lines)
                        .style(body_style(th))
                        .wrap(Wrap { trim: false }),
                    rest,
                );
            }
        },
    }
}

fn render_list_values(app: &App, frame: &mut Frame, area: TuiRect, side: Side, kind: ListKind) {
    let th = app.theme();
    let values = list_ref(&app.config, side, kind);
    let other = match side {
        Side::Allow => list_ref(&app.config, Side::Deny, kind),
        Side::Deny => list_ref(&app.config, Side::Allow, kind),
    };
    let color = side_color(th, side);
    let effect = match (side, values.len()) {
        (Side::Allow, 0) => "効果: 制限なし (この次元はすべて許可)".to_string(),
        (Side::Allow, n) => format!("効果: この {n} 件だけを許可。それ以外は拒否"),
        (Side::Deny, 0) => "効果: なし".to_string(),
        (Side::Deny, n) => format!("効果: この {n} 件を常に拒否"),
    };
    let mut items: Vec<ListItem> = values
        .iter()
        .map(|v| {
            let overlap = other
                .iter()
                .any(|o| kind.compare_key(o) == kind.compare_key(v));
            let mut spans = vec![Span::styled(v.clone(), Style::new().fg(color))];
            if overlap && side == Side::Allow {
                spans.push(Span::styled(
                    "  (拒否リストにもある: 拒否が優先)",
                    Style::new().fg(th.warn),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let add_label = if kind == ListKind::Actions {
        "✎ チェックで選び直す…"
    } else {
        "＋ 追加…"
    };
    items.push(ListItem::new(Line::styled(
        add_label,
        Style::new().fg(th.accent),
    )));
    let [eff, list_area, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(Line::styled(effect, Style::new().fg(color))),
        eff,
    );
    let focused = app.focus == Focus::Right;
    let list = List::new(items)
        .highlight_symbol(if focused { "▶" } else { " " })
        .highlight_style(if focused {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        });
    let mut state = ListState::default().with_selected(Some(app.row.min(values.len())));
    frame.render_stateful_widget(list, list_area, &mut state);
    // 一覧に入っているときのキーは、最下行のキーの案内に出す (D-130)
    if !focused {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Enter か → で、この一覧を編集する",
                Style::new().fg(th.muted),
            )),
            help,
        );
    }
}

fn render_editor(
    app: &App,
    frame: &mut Frame,
    area: TuiRect,
    field: Field,
    item: Option<usize>,
    editor: &LineEditor,
) {
    let th = app.theme();
    let title = match (field, item) {
        (Field::List(..), Some(i)) => format!(" 値を編集 ({}) ", i + 1),
        (Field::List(..), None) => " 新しい値を追加 ".to_string(),
        _ => " 新しい値 ".to_string(),
    };
    let checked = match field {
        Field::List(side, kind) => check_list_input(side, kind, &editor.text()),
        _ => check_scalar_input(field, &editor.text()),
    };
    let rows = [Constraint::Length(3), Constraint::Length(4)];
    let [input, feedback] = Layout::vertical(rows).areas(area);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(th.focus))
        .title(title);
    let inner = block.inner(input);
    let (shown, cursor) = editor.view(inner.width as usize);
    let text_style = if editor.fresh {
        body_style(th).add_modifier(Modifier::REVERSED)
    } else {
        body_style(th)
    };
    frame.render_widget(
        Paragraph::new(Span::styled(shown, text_style)).block(block),
        input,
    );
    frame.set_cursor_position((inner.x + cursor as u16, inner.y));
    let mut lines = vec![match &checked.value {
        Ok(_) if editor.text().trim().is_empty() && matches!(field, Field::SentinelFile) => {
            Line::styled("✓ 空 (使わない)", Style::new().fg(th.ok))
        }
        Ok(v) if v.is_empty() && matches!(field, Field::CaptureSaveDirs) => {
            Line::styled("✓ 空 (制限なし)", Style::new().fg(th.ok))
        }
        Ok(v) if v.is_empty() && matches!(field, Field::McpRequireApproval) => {
            Line::styled("✓ 空 (なし)", Style::new().fg(th.ok))
        }
        Ok(v) => Line::styled(format!("✓ {v}"), Style::new().fg(th.ok)),
        Err(e) => Line::styled(format!("✗ {e}"), Style::new().fg(th.danger)),
    }];
    if let Some(w) = &checked.warning {
        lines.push(Line::styled(format!("⚠ {w}"), Style::new().fg(th.warn)));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), feedback);
}

fn render_checklist(
    th: &Theme,
    frame: &mut Frame,
    area: TuiRect,
    side: Side,
    checked: &[bool],
    cursor: usize,
) {
    let kinds = checklist_kinds();
    let items: Vec<ListItem> = kinds
        .iter()
        .zip(checked)
        .map(|(k, c)| ListItem::new(format!("{} {}", if *c { "[x]" } else { "[ ]" }, k.name())))
        .collect();
    let n = checked.iter().filter(|c| **c).count();
    let note = match (side, n) {
        (Side::Allow, 0) => "選ばないと「制限なし」(すべての操作を許可)".to_string(),
        (Side::Allow, n) => format!("選んだ {n} 種だけを許可し、他は拒否"),
        (Side::Deny, 0) => "拒否する操作なし".to_string(),
        (Side::Deny, n) => format!("選んだ {n} 種を常に拒否"),
    };
    let [list_area, note_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(th.focus))
        .title(" 操作を選ぶ ");
    let list = List::new(items)
        .block(block)
        .style(body_style(th))
        .highlight_symbol("▶")
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut state = ListState::default().with_selected(Some(cursor));
    frame.render_stateful_widget(list, list_area, &mut state);
    frame.render_widget(
        Paragraph::new(Line::styled(note, Style::new().fg(th.warn))),
        note_area,
    );
}

fn render_picker(
    app: &App,
    frame: &mut Frame,
    area: TuiRect,
    side: Side,
    kind: ListKind,
    filter: &LineEditor,
    cursor: usize,
) {
    let th = app.theme();
    let rows = app.picker_rows(side, kind, &filter.text());
    let [input, verdict, list_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(area);
    let title = match kind {
        ListKind::Regions => " 領域を入力するか、下から選ぶ ".to_string(),
        _ => format!(
            " {}を入力するか、開いているウィンドウから選ぶ ",
            kind.name()
        ),
    };
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(th.focus))
        .title(title);
    let inner = block.inner(input);
    let (shown, c) = filter.view(inner.width as usize);
    frame.render_widget(
        Paragraph::new(Span::styled(shown, body_style(th))).block(block),
        input,
    );
    if cursor == 0 {
        frame.set_cursor_position((inner.x + c as u16, inner.y));
    }
    let checked = check_list_input(side, kind, &filter.text());
    let v = if filter.text().trim().is_empty() {
        Line::styled(
            "文字を打つと絞り込む。そのまま Enter で、打った値を追加",
            Style::new().fg(th.muted),
        )
    } else {
        match (&checked.value, &checked.warning) {
            (Ok(v), Some(w)) => Line::styled(format!("✓ {v}  ⚠ {w}"), Style::new().fg(th.warn)),
            (Ok(v), None) => Line::styled(format!("✓ {v}"), Style::new().fg(th.ok)),
            (Err(e), _) => Line::styled(format!("✗ {e}"), Style::new().fg(th.danger)),
        }
    };
    frame.render_widget(Paragraph::new(v), verdict);
    let mut items = vec![ListItem::new(Line::styled(
        format!("✎ 入力した値を追加: {}", filter.text()),
        Style::new().fg(th.accent),
    ))];
    if kind != ListKind::Regions && app.windows.is_none() {
        items.push(ListItem::new(Line::styled(
            "(開いているウィンドウを読み込み中…)",
            Style::new().fg(th.muted),
        )));
    }
    for r in &rows {
        items.push(ListItem::new(Line::from(vec![
            Span::styled(r.value.clone(), body_style(th)),
            Span::styled(format!("  {}", r.detail), Style::new().fg(th.muted)),
        ])));
    }
    let list = List::new(items)
        .highlight_symbol("▶")
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut state = ListState::default().with_selected(Some(cursor));
    frame.render_stateful_widget(list, list_area, &mut state);
}

fn render_script_picker(
    app: &App,
    frame: &mut Frame,
    area: TuiRect,
    filter: &LineEditor,
    cursor: usize,
) {
    let th = app.theme();
    let rows = app.script_rows(filter);
    let [input, note, list_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(area);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(th.focus))
        .title(" 操作列 JSON のパスを入力するか、下から選ぶ ");
    let inner = block.inner(input);
    let (shown, c) = filter.view(inner.width as usize);
    let text_style = if filter.fresh {
        body_style(th).add_modifier(Modifier::REVERSED)
    } else {
        body_style(th)
    };
    frame.render_widget(
        Paragraph::new(Span::styled(shown, text_style)).block(block),
        input,
    );
    if cursor == 0 {
        frame.set_cursor_position((inner.x + c as u16, inner.y));
    }
    frame.render_widget(
        Paragraph::new(Line::styled(
            "文字を打つと絞り込む。Enter で検証 (装置には触れない)",
            Style::new().fg(th.muted),
        )),
        note,
    );
    let mut items = vec![ListItem::new(Line::styled(
        format!("✎ 入力したパスを使う: {}", filter.text()),
        Style::new().fg(th.accent),
    ))];
    match &app.scripts {
        None => items.push(ListItem::new(Line::styled(
            "(作業ディレクトリの *.json を読み込み中…)",
            Style::new().fg(th.muted),
        ))),
        Some(all) if all.is_empty() => items.push(ListItem::new(Line::styled(
            "(作業ディレクトリに *.json が無い)",
            Style::new().fg(th.muted),
        ))),
        Some(_) => {}
    }
    for r in &rows {
        items.push(ListItem::new(Line::from(vec![
            Span::styled(r.name.clone(), body_style(th)),
            Span::styled(format!("  {}", r.path.display()), Style::new().fg(th.muted)),
        ])));
    }
    let list = List::new(items)
        .highlight_symbol("▶")
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut state = ListState::default().with_selected(Some(cursor));
    frame.render_stateful_widget(list, list_area, &mut state);
}

/// ダイアログの幅と折り返しと高さの割り付け。どのダイアログもここで決める
struct DialogFit {
    /// 枠を含む幅
    w: u16,
    /// 枠の中の幅
    inner_w: usize,
    /// 本文に使える行数 (キーの案内と、その上の空の行を除く)
    budget: usize,
    keys_rows: Vec<String>,
}

/// 割り付けの済んだダイアログの中身。上から本文、空の行 (`gap`)、キーの案内
struct DialogBody {
    w: u16,
    rows: Vec<String>,
    /// 本文とキーの案内の間の行。ふだんは空で、実行の確認が入りきらない知らせに使う (D-213)
    gap: String,
    keys_rows: Vec<String>,
}

impl DialogFit {
    /// `lines` は幅を決める行 (本文に出しうる行)
    fn new<'a>(area: TuiRect, lines: impl Iterator<Item = &'a str>, keys: &'a str) -> Self {
        let content_w = lines
            .chain([keys])
            .map(UnicodeWidthStr::width)
            .max()
            .unwrap_or(20);
        let w = u16::try_from(content_w)
            .unwrap_or(u16::MAX)
            .saturating_add(4)
            .min(area.width)
            .max(20.min(area.width));
        // 長い行は自分で文字単位に折る (ratatui の単語単位の折り返しと高さの見積もりがずれないように)
        let inner_w = usize::from(w.saturating_sub(2)).max(1);
        let keys_rows = wrap_chars(keys, inner_w);
        let budget = usize::from(area.height.saturating_sub(2))
            .saturating_sub(keys_rows.len() + 1)
            .max(1);
        DialogFit {
            w,
            inner_w,
            budget,
            keys_rows,
        }
    }

    fn wrap(&self, lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .flat_map(|l| wrap_chars(l, self.inner_w))
            .collect()
    }

    /// 折った本文を中身にする。収まらなければ本文を省略し、キーの案内は必ず出す
    fn body(self, mut rows: Vec<String>) -> DialogBody {
        if rows.len() > self.budget {
            rows.truncate(self.budget.saturating_sub(1));
            rows.push("…(省略)".into());
        }
        DialogBody {
            w: self.w,
            rows,
            gap: String::new(),
            keys_rows: self.keys_rows,
        }
    }
}

fn render_dialog(
    frame: &mut Frame,
    area: TuiRect,
    title: &str,
    lines: &[String],
    keys: &str,
    tone: Tone,
    th: &Theme,
) {
    let fit = DialogFit::new(area, lines.iter().map(String::as_str), keys);
    let rows = fit.wrap(lines);
    draw_dialog(frame, area, title, fit.body(rows), tone, th);
}

fn draw_dialog(
    frame: &mut Frame,
    area: TuiRect,
    title: &str,
    body: DialogBody,
    tone: Tone,
    th: &Theme,
) {
    let color = tone.color(th);
    let w = body.w;
    let rows = body.rows.len() + 1 + body.keys_rows.len();
    let h = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .saturating_add(2)
        .min(area.height);
    let r = TuiRect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    };
    clear_wide_left_of(frame.buffer_mut(), r);
    frame.render_widget(Clear, r);
    let mut text: Vec<Line> = body
        .rows
        .into_iter()
        .map(|l| Line::styled(l, body_style(th)))
        .collect();
    text.push(Line::styled(body.gap, Style::new().fg(th.warn)));
    text.extend(
        body.keys_rows
            .into_iter()
            .map(|k| Line::styled(k, Style::new().fg(color).add_modifier(Modifier::BOLD))),
    );
    let block = Block::bordered()
        .border_type(BorderType::Double)
        .border_style(Style::new().fg(color))
        .title(format!(" {title} "));
    frame.render_widget(Paragraph::new(text).block(block), r);
}

/// ダイアログの左隣のセルが全角文字の左半分なら消す (D-046)。ratatui の差分描画は、幅 2 の文字のセルの次を
/// 「隠れている」として飛ばすので、そこに枠の左端 (`╔` `║` `╚`) を置いても端末に送られない (docs/design-notes.md)。
fn clear_wide_left_of(buf: &mut Buffer, r: TuiRect) {
    let Some(x) = r.x.checked_sub(1) else {
        return;
    };
    for y in r.top()..r.bottom() {
        if let Some(cell) = buf.cell_mut((x, y))
            && cell.cell_width() > 1
        {
            cell.reset();
        }
    }
}

/// 表示幅 `width` に収まるよう、文字単位で折る (全角は 2 桁)。空文字は 1 行。
fn wrap_chars(s: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            used = 0;
        }
        cur.push(c);
        used += w;
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

fn help_lines() -> Vec<String> {
    [
        "項目の一覧: ↑↓ 選ぶ / Enter・→ 開く (総スイッチは切り替え)",
        "一覧の編集: ↑↓ 選ぶ / Enter 編集・追加 / a 追加 / d 削除 / ← 戻る",
        "どこでも: s・Ctrl+S 保存 / u・Ctrl+Z 元に戻す / ?・F1 ヘルプ / q 終了 (主画面では Esc も) / Ctrl+C 終了",
        "操作列の実行: r で JSON を選ぶ → 検証 → 確認 (↑↓ で送る) → y → 5 秒後に実行 (保存済みの設定で判定。未保存なら先に s)",
        "実行中はマウスを大きく動かすと止まる。自分の端末のウィンドウには送らない",
        "",
        "判定の規則: 組み込みの拒否 > 拒否リスト > 許可リスト",
        "許可リストが空 = その次元は制限なし。1 件でもあれば一致したものだけ",
        "組み込みの拒否: Win を含む組み合わせ、Alt+F4、Ctrl+Alt+ (修飾キーつきのクリックも)、Ctrl+Shift+Esc、Ctrl+Esc",
        "PrintScreen は修飾キーにかかわらず組み込みで拒否 (画面は shot で撮る)",
        "--config と AI_CU_CONFIG の層は、基本の層 (既定の場所) より許可を広げられない",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

// ---------------------------------------------------------------------------
// 端末での実行 (テストしない薄い層)
// ---------------------------------------------------------------------------

/// 端末で TUI を動かす。呼び出し側は、標準入力と標準出力の両方がコンソールであることを確かめておく (D-023)。
/// 操作列の実行は `runner` に頼む (CLI の `run` と同じ経路。D-044)。
///
/// 開いている間ずっと入力の錠 `lock` (D-113) を持ち、別の ai-cu の画面を変える操作を TUI の編集に届かせない (D-147)。
/// 持てていない間は周回ごとに取り直しを試み (判断は `hold_input_lock`)、取れた瞬間に端末の入力を読み捨てる。
/// 終わるときにこのスレッドで解く。TUI の中の実行は、実行器が別に開いたハンドルで同じ錠をこのスレッドから取り直す。
/// 名前付きミューテックスの持ち主はスレッドで決まるので、ハンドルが別でも再帰で取れて待たない
/// (`backend` の `real_input_lock_separate_handles_recurse_on_same_thread`)。実行器を別のスレッドに移すと崩れる
pub fn run(target: &Target, runner: &mut dyn ScriptRunner, lock: &mut dyn InputLock) -> i32 {
    let mut app = App::load(target.clone());
    // 配色の環境は 1 回だけ読む。RGB のテーマを選んだのに VT が無ければ、ansi で描くことを知らせる (D-129)
    app.env = ThemeEnv::detect();
    if theme::fell_back(app.config.tui.theme, app.env) {
        // 読み込みの知らせ (読めないファイルの復旧の導線など) は消さずに、後ろへ足す
        let text = if app.status.is_empty() {
            FELL_BACK_MSG.to_string()
        } else {
            format!("{} / {FELL_BACK_MSG}", app.status)
        };
        app.set_status(StatusKind::Warn, text);
    }
    // NO_COLOR は resolve が mono を選ぶことで扱う。crossterm にも効かせると、明示したテーマの色まで消える
    ratatui::crossterm::style::force_color_output(true);
    // 領域の雛形 (読み取りだけ)
    if let Ok(r) = crate::win32::screen::primary_screen() {
        app.screens
            .push((format!("主画面の全体 ({}x{})", r.w, r.h), r));
    }
    if let Ok(r) = crate::win32::screen::virtual_screen() {
        app.screens
            .push((format!("仮想デスクトップの全体 ({}x{})", r.w, r.h), r));
    }
    let mut terminal = match ratatui::try_init() {
        Ok(t) => t,
        Err(e) => {
            ratatui::restore();
            eprintln!("端末を TUI に切り替えられない: {e}");
            eprintln!("Windows Terminal か PowerShell のウィンドウで、引数なしで実行する。");
            eprintln!("Usage: ai-cu [--config=PATH] [COMMAND]  (ai-cu --help)");
            return 2;
        }
    };
    // 起動の 1 回目は知らせを出さずに試す (取れなかったときだけ hold_input_lock が待ちの知らせを出す。D-147)
    app.begin_lock_wait();
    let code = 'outer: loop {
        // 錠を持てていなければ取り直しを試み、取れた瞬間に、待つ間に届いた打鍵 (別の ai-cu の最後の打鍵を含む) を捨てる
        if hold_input_lock(&mut app, lock)
            && let Err(e) = drain_input()
        {
            break report_io(e);
        }
        if let Err(e) = terminal.draw(|f| render(&app, f)) {
            break report_io(e);
        }
        let started = std::time::Instant::now();
        // カウントダウンの間と錠を待つ間だけ、キーを待ちながら周回する (時間を進める・取り直しを試みる)
        let ev = if app.wants_tick() {
            match event::poll(Duration::from_millis(TICK_MS)) {
                Ok(true) => match event::read() {
                    Ok(ev) => Some(ev),
                    Err(e) => break report_io(e),
                },
                Ok(false) => None,
                Err(e) => break report_io(e),
            }
        } else {
            match event::read() {
                Ok(ev) => Some(ev),
                Err(e) => break report_io(e),
            }
        };
        let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        for effect in app.step(ev.as_ref(), elapsed) {
            if let Effect::RunScript(req) = &effect {
                // 「実行中」を 1 回描いてから、代替画面を保ったまま同期で実行する (D-043)
                if let Err(e) = terminal.draw(|f| render(&app, f)) {
                    break 'outer report_io(e);
                }
                apply_run(&mut app, req, runner);
                // 実行中に端末へ届いた打鍵を捨てる (自分の端末への注入を含む。D-045)
                if let Err(e) = drain_input() {
                    break 'outer report_io(e);
                }
            } else if let Some(code) = apply_effect(&mut app, &effect, runner) {
                break 'outer code;
            }
        }
    };
    // 持っていれば解く (持っていなければ何もしない)。取ったのと同じこのスレッドで解く (D-147)
    lock.release();
    ratatui::restore();
    code
}

/// 実行の要求を runner に渡し、結果を App に戻す。
fn apply_run(app: &mut App, req: &RunRequest, runner: &mut dyn ScriptRunner) {
    let r = runner.run(&req.report.script, Some(&req.self_window));
    app.on_run_finished(r);
}

/// 端末に触れない Effect を実行し、結果を App に戻す。終了するなら終了コードを返す。
/// `RunScript` は呼び出し側が描画と読み捨てを挟むので、ここでは `apply_run` に委ねる。
fn apply_effect(app: &mut App, effect: &Effect, runner: &mut dyn ScriptRunner) -> Option<i32> {
    match effect {
        Effect::None => {}
        Effect::Quit => return Some(0),
        Effect::Save | Effect::SaveAndQuit => {
            let then_quit = *effect == Effect::SaveAndQuit;
            let r = config::save_if_unchanged(&app.target.path, &app.config, &app.disk);
            let ok = r.is_ok();
            app.on_saved(r, then_quit);
            // 保存して終了: 失敗したか確認が要るなら開いたままにして、理由を見せる
            if ok && then_quit {
                return Some(0);
            }
        }
        Effect::LoadWindows => {
            // 読み取りだけの列挙 (入力も撮影もしない)
            let list = crate::win32::window::top_level_windows()
                .into_iter()
                .map(|w| WindowCandidate {
                    process: w.process,
                    class: w.class,
                    title: w.title,
                })
                .collect();
            app.set_windows(list);
        }
        Effect::LoadScripts => {
            // 読み取りだけの列挙 (作業ディレクトリ直下)
            let list = std::env::current_dir()
                .map_err(|e| e.to_string())
                .and_then(|d| list_scripts(&d));
            app.set_scripts(list);
        }
        Effect::Preflight(path) => {
            let r = runner.preflight(path);
            app.on_preflight(r);
        }
        Effect::ArmRun => {
            // 武装の瞬間の前面 (この端末)。読み取りだけ
            let w = runner.foreground();
            app.set_self_window(w);
        }
        Effect::RunScript(req) => apply_run(app, req, runner),
    }
    None
}

/// 短い猶予の間に何も届かなくなるまで、端末の入力を読み捨てる。
fn drain_input() -> std::io::Result<()> {
    while event::poll(Duration::from_millis(DRAIN_GRACE_MS))? {
        let _ = event::read()?;
    }
    Ok(())
}

fn report_io(e: std::io::Error) -> i32 {
    ratatui::restore();
    eprintln!("端末の入出力に失敗: {e}");
    1
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyEventState;

    use super::*;
    use crate::device::WindowInfo;

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn release(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new_with_kind_and_state(
            code,
            KeyModifiers::NONE,
            KeyEventKind::Release,
            KeyEventState::NONE,
        ))
    }

    fn ctrl(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    fn target(layer: EditLayer) -> Target {
        Target {
            path: PathBuf::from("target/test-tmp/tui.toml"),
            layer,
        }
    }

    fn app() -> App {
        App::new(target(EditLayer::DefaultFloor), Config::default())
    }

    fn select(a: &mut App, f: Field) {
        a.selected = fields().iter().position(|x| *x == f).unwrap();
    }

    fn type_str(a: &mut App, s: &str) {
        for c in s.chars() {
            a.update(&press(KeyCode::Char(c)));
        }
    }

    fn buffer_text(t: &Terminal<TestBackend>) -> String {
        let buf = t.backend().buffer();
        let w = buf.area.width as usize;
        buf.content
            .chunks(w)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 全角文字の後ろのセルは空白として読めるので、空白を除いて照合する
    fn has(text: &str, needle: &str) -> bool {
        let strip = |s: &str| s.chars().filter(|c| *c != ' ').collect::<String>();
        strip(text).contains(&strip(needle))
    }

    fn draw(app: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render(app, f)).unwrap();
        buffer_text(&t)
    }

    fn draw_term(app: &App, w: u16, h: u16) -> Terminal<TestBackend> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render(app, f)).unwrap();
        t
    }

    /// セル (x, y) の文字の色
    fn cell_fg(t: &Terminal<TestBackend>, x: u16, y: u16) -> Color {
        t.backend().buffer()[(x, y)].fg
    }

    /// `needle` (空白は無視して照合) が始まるセルの座標を、上の行から順にすべて返す
    fn find_cells(t: &Terminal<TestBackend>, needle: &str) -> Vec<(u16, u16)> {
        let strip = |s: &str| s.chars().filter(|c| *c != ' ').collect::<String>();
        let want = strip(needle);
        let buf = t.backend().buffer();
        let mut out = Vec::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                if buf[(x, y)].symbol().trim().is_empty() {
                    continue;
                }
                let rest: String = (x..buf.area.width).map(|i| buf[(i, y)].symbol()).collect();
                if strip(&rest).starts_with(&want) {
                    out.push((x, y));
                }
            }
        }
        out
    }

    /// `needle` が始まる最初のセルの座標
    fn find_cell(t: &Terminal<TestBackend>, needle: &str) -> (u16, u16) {
        *find_cells(t, needle)
            .first()
            .unwrap_or_else(|| panic!("{needle} が画面に無い:\n{}", buffer_text(t)))
    }

    /// 左ペイン (幅 120 の画面で 54 桁まで) の中で `needle` が始まる最初のセル。右ペインの枠の題と区別する
    fn find_left_cell(t: &Terminal<TestBackend>, needle: &str) -> (u16, u16) {
        *find_cells(t, needle)
            .iter()
            .find(|(x, _)| *x < 54)
            .unwrap_or_else(|| panic!("{needle} が左ペインに無い:\n{}", buffer_text(t)))
    }

    #[test]
    fn allow_heading_uses_accent_not_green() {
        let t = draw_term(&app(), 120, 40);
        let (x, y) = find_cell(&t, "許可リスト (allow)");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.accent);
        let (x, y) = find_cell(&t, "拒否リスト (deny)");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.danger);
    }

    #[test]
    fn unsaved_count_uses_warn_and_mark_uses_changed() {
        let mut a = app();
        a.config.general.capture_enabled = !a.config.general.capture_enabled;
        let t = draw_term(&a, 120, 40);
        let (x, y) = find_cell(&t, "未保存");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.warn);
        let (x, y) = find_cell(&t, "●");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.changed);
    }

    /// 本文 (項目の名前、説明、帯、ダイアログ、入力欄の文字) は、端末の既定の前景ではなく `text` の役割で塗る
    #[test]
    fn body_text_uses_text_role() {
        let mut a = app();
        let t = draw_term(&a, 120, 40);
        // 左ペインの項目の名前 (帯の「実入力:」とは別。空白を除くと「実入力(マウスとキー)」)
        let (x, y) = find_left_cell(&t, "実入力 (マウスとキー)");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.text);
        // 上部の帯の本文
        let (x, y) = find_cell(&t, "撮影:");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.text);
        // 右ペインの説明
        let (x, y) = find_cell(&t, "有効にすると、ai-cu が本物の");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.text);
        // ダイアログの本文
        a.overlay = Overlay::Help;
        let t = draw_term(&a, 120, 40);
        let (x, y) = find_cell(&t, "項目の一覧:");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.text);
        // 入力欄に打った文字
        a.overlay = Overlay::None;
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "7777");
        let t = draw_term(&a, 120, 40);
        let (x, y) = find_cell(&t, "7777");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.text);
    }

    /// 実入力とパスワード入力の「無効」(安全側) は、上部の帯と同じ `ok` で塗る
    #[test]
    fn disabled_master_switches_use_ok_in_left_pane() {
        let t = draw_term(&app(), 120, 40);
        for name in [
            "実入力 (マウスとキー)",
            "パスワード欄への入力",
            "画面撮影",
            "全画面の撮影",
        ] {
            let (_, y) = find_left_cell(&t, name);
            // 左ペイン (幅 54) の同じ行にある「無効」
            let cells: Vec<_> = find_cells(&t, "無効")
                .into_iter()
                .filter(|&(x, cy)| cy == y && x < 54)
                .collect();
            assert_eq!(cells.len(), 1, "{name}\n{}", buffer_text(&t));
            assert_eq!(cell_fg(&t, cells[0].0, y), theme::CALM.ok, "{name}");
        }
    }

    #[test]
    fn input_enabled_shows_warning_mark() {
        let mut a = app();
        a.config.general.input_enabled = true;
        a.config.general.capture_enabled = true;
        let t = draw_term(&a, 120, 40);
        let text = buffer_text(&t);
        assert!(has(&text, "⚠有効"), "{text}");
        // 上部の帯と左ペインの実入力の 2 か所。撮影の有効には ⚠ を付けない
        let cells = find_cells(&t, "⚠ 有効");
        assert_eq!(cells.len(), 2, "{text}");
        for (x, y) in cells {
            assert_eq!(cell_fg(&t, x, y), theme::CALM.danger);
        }
        assert!(has(&text, "撮影:有効"), "{text}");
        assert!(!has(&text, "撮影:⚠"), "{text}");
    }

    #[test]
    fn mono_theme_draws_without_color() {
        let mut a = app();
        a.config.tui.theme = config::ThemeName::Mono;
        a.config.general.input_enabled = true;
        for overlay in [Overlay::None, Overlay::Help] {
            a.overlay = overlay;
            let t = draw_term(&a, 120, 40);
            let buf = t.backend().buffer();
            for c in &buf.content {
                assert_eq!(c.fg, Color::Reset, "{:?}", c.symbol());
            }
        }
        // 選んでいる行の REVERSED は残る
        a.overlay = Overlay::None;
        let t = draw_term(&a, 120, 40);
        assert!(
            t.backend()
                .buffer()
                .content
                .iter()
                .any(|c| c.modifier.contains(Modifier::REVERSED))
        );
    }

    #[test]
    fn ansi_theme_used_without_vt() {
        let mut a = app();
        a.env = ThemeEnv {
            no_color: false,
            vt: false,
        };
        assert_eq!(a.theme().name, config::ThemeName::Ansi);
        a.env = ThemeEnv::default();
        assert_eq!(a.theme().name, config::ThemeName::Calm);
    }

    /// 項目「テーマ」(D-129): 左の一覧の最後に並び、Enter / Space で巡回し、確認なしでその場で配色に反映する
    #[test]
    fn theme_field_cycles_and_applies_immediately() {
        assert_eq!(Field::Theme.key(), "tui.theme");
        assert_eq!(Field::Theme.name(), "テーマ");
        assert_eq!(Field::Theme.location(), "表示 > テーマ");
        assert_eq!(fields().last(), Some(&Field::Theme));
        let mut a = app();
        select(&mut a, Field::Theme);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None, "確認は挟まない");
        assert_eq!(a.config.tui.theme, config::ThemeName::Calm);
        assert_eq!(a.theme().name, config::ThemeName::Calm);
        assert_eq!(a.changed_count(), 1);
        let want = [
            config::ThemeName::CalmLight,
            config::ThemeName::Ansi,
            config::ThemeName::Mono,
            config::ThemeName::Auto,
        ];
        for (i, name) in want.into_iter().enumerate() {
            // Enter と Space のどちらでも次へ進む
            let key = if i % 2 == 0 {
                KeyCode::Char(' ')
            } else {
                KeyCode::Enter
            };
            a.update(&press(key));
            assert_eq!(a.config.tui.theme, name);
            assert_eq!(a.theme().name, theme::resolve(name, a.env).name);
        }
        assert_eq!(a.changed_count(), 0, "auto に戻れば保存済みと同じ");
        assert!(!a.dirty());
    }

    /// `auto` の行には、いま選ばれているテーマを添える。他は名前だけ。VT が無くて落ちたときは落ち先を添える
    #[test]
    fn theme_field_shows_resolved_theme_for_auto() {
        let mut a = app();
        let text = draw(&a, 120, 44);
        assert!(has(&text, "テーマ"), "{text}");
        assert!(has(&text, "(auto:calm)"), "{text}");
        a.env = ThemeEnv {
            no_color: true,
            vt: true,
        };
        assert!(has(&draw(&a, 120, 44), "(auto:mono)"));
        a.env = ThemeEnv::default();
        a.config.tui.theme = config::ThemeName::CalmLight;
        let text = draw(&a, 120, 44);
        assert!(has(&text, "テーマ calm-light"), "{text}");
        assert!(!has(&text, "(auto:"), "{text}");
        a.env = ThemeEnv {
            no_color: false,
            vt: false,
        };
        let text = draw(&a, 120, 44);
        assert!(has(&text, "calm-light→ansi"), "{text}");
        // 右ペインには説明とキーが出る
        select(&mut a, Field::Theme);
        let text = draw(&a, 120, 44);
        assert!(has(&text, "tui.theme"), "{text}");
        assert!(has(&text, "NO_COLOR"), "{text}");
        assert!(has(&text, "左の一覧で Enter: 切り替え"), "{text}");
    }

    #[test]
    fn theme_change_is_undoable_and_not_widening() {
        let mut a = app();
        select(&mut a, Field::Theme);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.tui.theme, config::ThemeName::Calm);
        assert!(
            widening_changes(&a.saved, &a.config).is_empty(),
            "配色は許可を広げない"
        );
        a.update(&press(KeyCode::Char('u')));
        assert_eq!(a.config.tui.theme, config::ThemeName::Auto);
        assert_eq!(a.changed_count(), 0);
        // 配色だけを変えて保存しても、確認を挟まずにそのまま保存する
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::Save);
        assert_eq!(a.overlay, Overlay::None, "確認を挟まない");
    }

    /// VT の無い端末で calm / calm-light に切り替えたら、起動時と同じく ansi で描くことを Warn で知らせる (D-129)
    #[test]
    fn theme_cycle_warns_when_falling_back_without_vt() {
        let mut a = app();
        a.env = ThemeEnv {
            no_color: false,
            vt: false,
        };
        select(&mut a, Field::Theme);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.tui.theme, config::ThemeName::Calm);
        assert_eq!(a.status_kind, StatusKind::Warn);
        assert!(
            a.status
                .contains("VT が使えないので ansi の配色で表示している")
        );
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.tui.theme, config::ThemeName::CalmLight);
        assert_eq!(a.status_kind, StatusKind::Warn);
        // ansi は落ちないので Ok
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.tui.theme, config::ThemeName::Ansi);
        assert_eq!(a.status_kind, StatusKind::Ok);
    }

    // -----------------------------------------------------------------------
    // キーの案内の行と慣れたキー (D-130)
    // -----------------------------------------------------------------------

    /// 画面の行 `y` の文字列
    fn row(t: &Terminal<TestBackend>, y: u16) -> String {
        buffer_text(t)
            .lines()
            .nth(usize::from(y))
            .unwrap_or("")
            .to_string()
    }

    /// 行 `y` で `needle` が始まるセル
    fn find_in_row(t: &Terminal<TestBackend>, y: u16, needle: &str) -> (u16, u16) {
        *find_cells(t, needle)
            .iter()
            .find(|(_, cy)| *cy == y)
            .unwrap_or_else(|| panic!("{needle} が行 {y} に無い:\n{}", buffer_text(t)))
    }

    fn strip(s: &str) -> String {
        s.chars().filter(|c| *c != ' ').collect()
    }

    fn dirty_app() -> App {
        let mut a = app();
        select(&mut a, Field::CaptureEnabled);
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char('y')));
        assert!(a.dirty());
        a
    }

    #[test]
    fn key_bar_clean_main() {
        let t = draw_term(&app(), 120, 40);
        let bar = row(&t, 39);
        for needle in [
            "s 保存",
            "u 元に戻す",
            "Esc 終了",
            "F1 ヘルプ",
            "↑↓ 選ぶ",
            "r 実行",
        ] {
            assert!(has(&bar, needle), "{needle}\n{bar}");
        }
        assert!(strip(&bar).starts_with("↑↓"), "{bar}");
        let (x, y) = find_in_row(&t, 39, "s 保存");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.muted);
        let (x, y) = find_in_row(&t, 39, "F1 ヘルプ");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.accent);
        assert!(
            t.backend().buffer()[(x, y)]
                .modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(cell_fg(&t, x + 3, y), theme::CALM.muted, "意味は muted");
        // 変更が無ければ題名に「s で保存」は出ない
        assert!(!has(&row(&t, 0), "s で保存"));
    }

    #[test]
    fn key_bar_dirty_puts_save_first_in_warn() {
        let t = draw_term(&dirty_app(), 120, 40);
        let bar = row(&t, 39);
        assert!(strip(&bar).starts_with("s保存u元に戻す"), "{bar}");
        let (x, y) = find_in_row(&t, 39, "s 保存");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.warn);
        assert_eq!(cell_fg(&t, x + 2, y), theme::CALM.text, "意味は text");
        let title = row(&t, 0);
        assert!(has(&title, "s で保存"), "{title}");
        let (x, y) = find_in_row(&t, 0, "s で保存");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.warn);
    }

    #[test]
    fn status_message_does_not_hide_key_bar() {
        let mut a = dirty_app();
        a.update(&press(KeyCode::Char('u')));
        assert_eq!(a.status, "直前の変更を元に戻した");
        let t = draw_term(&a, 120, 40);
        assert!(has(&row(&t, 39), "F1 ヘルプ"), "{}", buffer_text(&t));
        assert!(
            has(&row(&t, 38), "直前の変更を元に戻した"),
            "{}",
            buffer_text(&t)
        );
        // 次のキーでメッセージは消え、案内は残る
        a.update(&press(KeyCode::Down));
        assert_eq!(a.status, "");
        let t = draw_term(&a, 120, 40);
        assert!(row(&t, 38).trim().is_empty(), "{}", buffer_text(&t));
        assert!(has(&row(&t, 39), "F1 ヘルプ"));
    }

    #[test]
    fn key_bar_in_dialog_shows_only_dialog_keys() {
        let mut a = dirty_app();
        a.update(&press(KeyCode::Char('q')));
        assert_eq!(a.overlay, Overlay::QuitDialog);
        let t = draw_term(&a, 120, 40);
        let bar = row(&t, 39);
        assert!(!bar.contains("F1"), "{bar}");
        assert!(has(&bar, "Esc 戻る"), "{bar}");
        assert!(has(&bar, "y 破棄して終了"), "{bar}");
    }

    #[test]
    fn key_bar_in_right_list_keeps_save_when_dirty() {
        let mut a = app();
        select(&mut a, Field::List(Side::Deny, ListKind::Keys));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "ctrl+w");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.focus, Focus::Right);
        assert!(a.dirty());
        let t = draw_term(&a, 120, 40);
        let bar = strip(&row(&t, 39));
        assert!(bar.starts_with("s保存u元に戻す"), "{bar}");
        for needle in ["↑↓選ぶ", "Enter編集/追加", "a追加", "d削除", "←戻る"] {
            assert!(bar.contains(needle), "{needle}\n{bar}");
        }
        let (x, y) = find_in_row(&t, 39, "s 保存");
        assert_eq!(cell_fg(&t, x, y), theme::CALM.warn);
        // 変更が無ければ一覧のキーだけ
        let mut a = app();
        select(&mut a, Field::List(Side::Deny, ListKind::Keys));
        a.update(&press(KeyCode::Enter));
        let bar = strip(&row(&draw_term(&a, 120, 40), 39));
        assert!(bar.starts_with("↑↓選ぶ"), "{bar}");
        assert!(!bar.contains("s保存"), "{bar}");
    }

    #[test]
    fn key_bar_keeps_help_and_quit_when_narrow() {
        for a in [app(), dirty_app()] {
            let t = draw_term(&a, 60, 30);
            let bar = row(&t, 29);
            assert!(has(&bar, "F1 ヘルプ"), "{bar}");
            assert!(has(&bar, "Esc 終了"), "{bar}");
        }
        // 純関数として: 幅 30 でも 1 行で、ヘルプと終了は残る
        let line = key_bar(&app(), 30);
        let s: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(s.contains("F1") && s.contains("Esc"), "{s}");
    }

    #[test]
    fn ctrl_z_undoes() {
        let mut a = dirty_app();
        a.update(&ctrl('z'));
        assert!(!a.dirty());
        assert_eq!(a.status, "直前の変更を元に戻した");
    }

    #[test]
    fn ctrl_z_in_editor_does_not_undo_config() {
        let mut a = dirty_app();
        let before = a.config.clone();
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "12");
        a.update(&ctrl('z'));
        assert!(matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text() == "12"));
        assert_eq!(a.config, before);
    }

    #[test]
    fn f1_opens_help() {
        let mut a = app();
        a.update(&press(KeyCode::F(1)));
        assert_eq!(a.overlay, Overlay::Help);
        let help = help_lines().join("\n");
        assert!(help.contains("u・Ctrl+Z 元に戻す"), "{help}");
        assert!(help.contains("?・F1 ヘルプ"), "{help}");
        assert!(help.contains("q 終了 (主画面では Esc も)"), "{help}");
    }

    /// ヘルプの組み込みの拒否の行は修飾キーつきのクリックの Ctrl+Alt にも触れ (D-137)、
    /// 120x32 のヘルプで折られずに 1 行に収まり、次の PrintScreen の行 (D-141) と最後の行まで省略されずに出る
    #[test]
    fn help_builtin_deny_line_mentions_click_modifiers_and_fits() {
        let lines = help_lines();
        let builtin = lines
            .iter()
            .find(|l| l.starts_with("組み込みの拒否:"))
            .expect("組み込みの拒否の行がある");
        assert!(builtin.contains("修飾キーつきのクリック"), "{builtin}");
        let mut a = app();
        a.update(&press(KeyCode::F(1)));
        let text = draw(&a, 120, 32);
        assert!(has(&text, builtin), "{text}");
        // PrintScreen は既存の行を伸ばさず次の行に置き、それも省略されずに出る (D-141)
        let printscreen: Vec<&String> =
            lines.iter().filter(|l| l.contains("PrintScreen")).collect();
        assert_eq!(printscreen.len(), 1, "{lines:?}");
        assert!(
            printscreen[0].contains("修飾キーにかかわらず"),
            "{}",
            printscreen[0]
        );
        assert!(has(&text, printscreen[0]), "{text}");
        assert!(has(&text, lines.last().unwrap()), "{text}");
        assert!(!text.contains("…(省略)"), "{text}");
    }

    #[test]
    fn esc_quits_main_when_clean() {
        let mut a = app();
        assert_eq!(a.focus, Focus::Left);
        assert_eq!(a.update(&press(KeyCode::Esc)), Effect::Quit);
    }

    #[test]
    fn esc_twice_with_unsaved_changes_keeps_changes() {
        let mut a = dirty_app();
        assert_eq!(a.update(&press(KeyCode::Esc)), Effect::None);
        assert_eq!(a.overlay, Overlay::QuitDialog);
        assert_eq!(a.update(&press(KeyCode::Esc)), Effect::None);
        assert_eq!(a.overlay, Overlay::None);
        assert!(a.dirty());
    }

    #[test]
    fn esc_in_right_pane_returns_left_not_quit() {
        let mut a = app();
        select(&mut a, Field::List(Side::Deny, ListKind::Keys));
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.focus, Focus::Right);
        assert_eq!(a.update(&press(KeyCode::Esc)), Effect::None);
        assert_eq!(a.focus, Focus::Left);
    }

    fn windows() -> Vec<WindowCandidate> {
        let w = |p: &str, c: &str, t: &str| WindowCandidate {
            process: p.into(),
            class: c.into(),
            title: t.into(),
        };
        vec![
            w("Notepad.exe", "Notepad", "無題 - メモ帳"),
            w("notepad.exe", "Notepad", "メモ.txt - メモ帳"),
            w("CalculatorApp.exe", "ApplicationFrameWindow", "電卓"),
        ]
    }

    #[test]
    fn tui_render_testbackend_two_panes_with_sections_and_summary() {
        let text = draw(&app(), 120, 32);
        // 評価者と利用者が会話で確認できるよう、描画結果を標準出力にも出す
        println!("{text}");
        for needle in [
            "ai-cu 設定",
            "[基本の層: 既定の場所]",
            "全般 (総スイッチ)",
            "許可リスト (allow)",
            "拒否リスト (deny)",
            "実入力 (マウスとキー)",
            "general.input_enabled",
            "実入力: 無効",
            "F1 ヘルプ",
        ] {
            assert!(has(&text, needle), "{needle}\n{text}");
        }
    }

    #[test]
    fn tui_render_testbackend_add_keeps_both_panes_visible() {
        // 報告の回帰: 追加を押しても、左の一覧と右の一覧が消えない
        let mut a = app();
        select(&mut a, Field::List(Side::Allow, ListKind::Processes));
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.focus, Focus::Right);
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::LoadWindows,
            "追加の行で Enter: 候補を読み込む"
        );
        a.set_windows(windows());
        let text = draw(&a, 120, 32);
        println!("{text}");
        assert!(has(&text, "許可リスト (allow)"), "左の一覧が残る\n{text}");
        assert!(
            has(&text, "開いているウィンドウから選ぶ"),
            "右ペインで選ぶ\n{text}"
        );
        assert!(has(&text, "CalculatorApp.exe"), "{text}");
        // 絞り込んで選び、確認して追加する。追加の後も右ペインに留まる
        type_str(&mut a, "note");
        a.update(&press(KeyCode::Down));
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(a.overlay, Overlay::Confirm { .. }),
            "空の許可リストに 1 件目を足すときは確認"
        );
        a.update(&press(KeyCode::Char('y')));
        assert_eq!(a.config.allow.processes, vec!["Notepad.exe".to_string()]);
        assert_eq!(a.focus, Focus::Right);
        assert_eq!(a.overlay, Overlay::None);
        let text = draw(&a, 120, 32);
        assert!(
            has(&text, "Notepad.exe") && has(&text, "＋ 追加…"),
            "{text}"
        );
    }

    #[test]
    fn tui_actions_checklist_toggles_and_cancels() {
        let mut a = app();
        select(&mut a, Field::List(Side::Deny, ListKind::Actions));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        assert!(matches!(a.overlay, Overlay::Checklist { .. }));
        let text = draw(&a, 120, 32);
        // wait は対象外、wait_for (D-068) は対象 (行末が "[ ] wait" の行は無く、"[ ] wait_for" の行はある)
        assert!(has(&text, "[ ] click"), "{text}");
        assert!(
            text.lines().any(|l| l.contains("[ ] wait_for")),
            "wait_for は出す\n{text}"
        );
        // 画面の待ち (D-081) も対象
        for kind in ["wait_stable", "wait_change"] {
            assert!(
                text.lines().any(|l| l.contains(&format!("[ ] {kind}"))),
                "{kind} は出す\n{text}"
            );
        }
        assert!(
            !text.lines().any(|l| l.trim_end().ends_with("[ ] wait")),
            "wait は出さない\n{text}"
        );
        a.update(&press(KeyCode::Char(' ')));
        a.update(&press(KeyCode::Down));
        a.update(&press(KeyCode::Char(' ')));
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.config.deny.actions,
            vec!["click".to_string(), "double_click".to_string()]
        );
        // Esc で取り消すと変わらない
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char(' ')));
        a.update(&press(KeyCode::Esc));
        assert_eq!(a.config.deny.actions.len(), 2);
        assert_eq!(a.overlay, Overlay::None);
    }

    #[test]
    fn tui_picker_filters_and_rejects_case_insensitive_duplicates() {
        let mut a = app();
        a.set_windows(windows());
        // 大文字小文字だけ違うプロセスは 1 つにまとめる
        assert_eq!(a.picker_rows(Side::Deny, ListKind::Processes, "").len(), 2);
        assert_eq!(
            a.picker_rows(Side::Deny, ListKind::Processes, "電卓").len(),
            1
        );
        a.config.deny.processes = vec!["notepad.exe".into()];
        assert_eq!(
            a.picker_rows(Side::Deny, ListKind::Processes, "").len(),
            1,
            "既にある値は候補に出さない"
        );
        select(&mut a, Field::List(Side::Deny, ListKind::Processes));
        a.update(&press(KeyCode::Enter));
        a.row = 1;
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "NOTEPAD");
        a.update(&press(KeyCode::Enter));
        assert!(a.status.contains("既にある"), "{}", a.status);
        assert_eq!(a.config.deny.processes.len(), 1);
    }

    #[test]
    fn tui_keys_editor_validates_live_and_warns_builtin() {
        let mut a = app();
        select(&mut a, Field::List(Side::Allow, ListKind::Keys));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "Win+R");
        let text = draw(&a, 120, 32);
        assert!(
            has(&text, "✓ win+r") && has(&text, "許可リストに入れても効かない"),
            "{text}"
        );
        a.update(&ctrl('u'));
        type_str(&mut a, "ctrl+nope");
        let text = draw(&a, 120, 32);
        assert!(has(&text, "✗"), "{text}");
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(a.overlay, Overlay::Edit { .. }),
            "不正なら入力欄に留まる"
        );
        assert_eq!(a.status_kind, StatusKind::Error);
    }

    #[test]
    fn tui_regions_picker_offers_screen_presets() {
        let mut a = app();
        a.screens = vec![(
            "主画面の全体 (3840x2160)".into(),
            Rect::new(0, 0, 3840, 2160),
        )];
        select(&mut a, Field::List(Side::Deny, ListKind::Regions));
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::None,
            "領域はウィンドウを読み込まない"
        );
        a.update(&press(KeyCode::Down));
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.deny.regions, vec!["0,0,3840,2160".to_string()]);
    }

    #[test]
    fn tui_line_editor_cursor_keys_and_wide_chars() {
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        let mut e = LineEditor::new("abc");
        e.handle(key(KeyCode::Char('x')));
        assert_eq!(e.text(), "x", "開いた直後の入力は全体を置き換える");
        e.handle(key(KeyCode::Home));
        e.handle(key(KeyCode::Char('日')));
        assert_eq!(e.text(), "日x");
        assert_eq!(
            e.view(10),
            ("日x".to_string(), 2),
            "全角はカーソルを 2 桁進める"
        );
        e.handle(key(KeyCode::End));
        e.handle(key(KeyCode::Left));
        e.handle(key(KeyCode::Delete));
        assert_eq!(e.text(), "日");
        e.handle(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(e.text(), "");
        let long = LineEditor::new(&"あ".repeat(30));
        let (shown, cursor) = long.view(10);
        assert!(
            UnicodeWidthStr::width(shown.as_str()) <= 10 && cursor <= 10,
            "長い値は横にずらす: {shown} {cursor}"
        );
    }

    #[test]
    fn tui_enabling_input_requires_confirmation() {
        let mut a = app();
        a.update(&press(KeyCode::Enter));
        assert!(matches!(a.overlay, Overlay::Confirm { .. }));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "どのアプリにも操作できる"), "{text}");
        a.update(&press(KeyCode::Char('n')));
        assert!(!a.config.general.input_enabled);
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char('y')));
        assert!(a.config.general.input_enabled);
        // 無効にするのは確認なし
        a.update(&press(KeyCode::Enter));
        assert!(!a.config.general.input_enabled);
    }

    #[test]
    fn tui_removing_last_allow_item_confirms_and_undo_restores() {
        let mut cfg = Config::default();
        cfg.allow.processes = vec!["notepad.exe".into()];
        let mut a = App::new(target(EditLayer::DefaultFloor), cfg);
        select(&mut a, Field::List(Side::Allow, ListKind::Processes));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char('d')));
        assert!(
            matches!(a.overlay, Overlay::Confirm { .. }),
            "最後の 1 件は確認"
        );
        a.update(&press(KeyCode::Char('y')));
        assert!(a.config.allow.processes.is_empty());
        a.update(&press(KeyCode::Char('u')));
        assert_eq!(a.config.allow.processes, vec!["notepad.exe".to_string()]);
    }

    #[test]
    fn tui_save_summarizes_widening_changes() {
        let old = Config::default();
        let mut new = old.clone();
        new.general.input_enabled = true;
        new.deny.keys = vec!["ctrl+w".into()];
        let w = widening_changes(&old, &new);
        assert_eq!(
            w,
            vec!["実入力を有効にする".to_string()],
            "deny の追加は広げる変更ではない"
        );
        let mut base = Config::default();
        base.allow.processes = vec!["notepad.exe".into()];
        base.deny.processes = vec!["cmd.exe".into()];
        let mut next = base.clone();
        next.allow.processes.push("calc.exe".into());
        next.deny.processes.clear();
        next.limits.max_actions += 1;
        assert_eq!(widening_changes(&base, &next).len(), 3);
        let mut empty = base.clone();
        empty.allow.processes.clear();
        assert!(widening_changes(&base, &empty)[0].contains("制限なし"));

        // 広げる変更があれば確認、無ければそのまま保存
        let mut a = app();
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char('y')));
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::None);
        let text = draw(&a, 120, 32);
        assert!(has(&text, "⚠ 実入力を有効にする"), "{text}");
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::Save);
        a.on_saved(Ok(DiskState::Missing), false);
        assert!(!a.dirty());
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "25");
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.config.limits.max_actions, 25,
            "開いた直後の入力で置き換わる"
        );
        assert_eq!(a.update(&ctrl('s')), Effect::Save, "下げる変更は確認なし");
    }

    /// パスワード欄への入力 (D-090): 全般の項目で、有効にする向きは確認 (パスワードの文で、撮影の文ではない)、
    /// 無効にする向きは即時。描画では左の一覧に名前と値が出る
    #[test]
    fn password_input_field_toggles_and_renders() {
        let mut a = app();
        assert!(fields().contains(&Field::PasswordInput));
        assert_eq!(
            Field::PasswordInput.location(),
            "全般 (総スイッチ) > パスワード欄への入力"
        );
        select(&mut a, Field::PasswordInput);
        let text = draw(&a, 120, 32);
        assert!(has(&text, "パスワード欄への入力"), "{text}");
        assert!(has(&text, "general.password_input"), "{text}");
        a.update(&press(KeyCode::Enter));
        match &a.overlay {
            Overlay::Confirm { lines, .. } => {
                // 1 行目は f.name() から作るので「パスワード」を必ず含む。専用の文だけが持つ句で見る
                assert!(
                    lines
                        .iter()
                        .any(|l| l.contains("パスワードを AI に打たせてよいときだけ")),
                    "{lines:?}"
                );
                // 右クリックとドロップにも効く (D-149)
                assert!(
                    lines.iter().any(|l| l.contains("右クリックとドロップ")),
                    "{lines:?}"
                );
                assert!(
                    !lines.iter().any(|l| l.contains("個人情報が写りうる")),
                    "撮影の文に落ちない: {lines:?}"
                );
            }
            o => panic!("有効にする向きは確認: {o:?}"),
        }
        let text = draw(&a, 120, 32);
        assert!(has(&text, "パスワード欄への入力を有効にする。"), "{text}");
        a.update(&press(KeyCode::Char('n')));
        assert!(!a.config.general.password_input);
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char('y')));
        assert!(a.config.general.password_input);
        assert!(!a.config.general.input_enabled, "他の総スイッチは動かない");
        let text = draw(&a, 120, 32);
        assert!(has(&text, "パスワード欄への入力  ⚠ 有効"), "{text}");
        a.update(&press(KeyCode::Enter));
        assert!(!a.config.general.password_input, "無効にする向きは即時");
    }

    /// パスワード欄への入力をオンにする変更は許可を広げる変更として並び、オフにする変更は並ばない (D-090)
    #[test]
    fn widening_changes_lists_password_input() {
        let off = Config::default();
        let mut on = off.clone();
        on.general.password_input = true;
        assert_eq!(
            widening_changes(&off, &on),
            vec!["パスワード欄への入力を許す".to_string()]
        );
        assert!(widening_changes(&on, &off).is_empty());
    }

    /// 撮影の制限 (D-049): 全画面は切り替え (有効にする向きは確認で、保存のときも ⚠ が出る)、
    /// 無操作の時間は数値の入力 (0 以上)
    #[test]
    fn tui_capture_fields_toggle_and_edit() {
        let mut a = app();
        let fs = fields();
        assert!(fs.contains(&Field::CaptureFullScreen));
        assert!(fs.contains(&Field::CaptureIdleMs));
        select(&mut a, Field::CaptureFullScreen);
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(a.overlay, Overlay::Confirm { .. }),
            "許可を広げるので確認"
        );
        a.update(&press(KeyCode::Char('y')));
        assert!(a.config.capture.full_screen);
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::None);
        assert!(
            matches!(&a.overlay, Overlay::Confirm { lines, .. } if lines.iter().any(|l| l.contains("全画面"))),
            "保存のときも広げる変更として並ぶ: {:?}",
            a.overlay
        );
        a.update(&press(KeyCode::Esc));
        a.update(&press(KeyCode::Enter));
        assert!(!a.config.capture.full_screen, "無効にする向きは即時");
        select(&mut a, Field::CaptureIdleMs);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "0");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.capture.min_idle_ms, 0);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "abc");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.capture.min_idle_ms, 0, "不正な値は変えない");
        a.update(&press(KeyCode::Esc));
        // 無操作の時間を短くするのは緩める向きなので、保存のときに ⚠ で並ぶ
        assert_eq!(a.update(&ctrl('s')), Effect::None);
        assert!(
            matches!(&a.overlay, Overlay::Confirm { lines, .. } if lines.iter().any(|l| l.contains("無操作"))),
            "{:?}",
            a.overlay
        );
        a.update(&press(KeyCode::Esc));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "撮影の制限"), "{text}");
        assert!(has(&text, "全画面の撮影"), "{text}");
    }

    /// 操作の前の枠 (D-093、D-184): 5 項目がグループ「表示」に並び、左の一覧に名前と値、右に設定のキーが出る
    #[test]
    fn tui_indicator_fields_render_in_display_group() {
        let mut a = app();
        let cases = [
            (
                Field::IndicatorEnabled,
                "indicator.enabled",
                "表示 > 操作の前の枠",
                "操作の前の枠  有効",
            ),
            (
                Field::IndicatorLeadMs,
                "indicator.lead_ms",
                "表示 > 予告の間 (ミリ秒)",
                "予告の間 (ミリ秒)  3000",
            ),
            (
                Field::IndicatorQuietMs,
                "indicator.quiet_ms",
                "表示 > 静かさ (ミリ秒)",
                "静かさ (ミリ秒)  3000",
            ),
            (
                Field::IndicatorLeadMaxMs,
                "indicator.lead_max_ms",
                "表示 > 静かさを待つ上限 (ミリ秒)",
                "静かさを待つ上限 (ミリ秒)  10000",
            ),
            (
                Field::IndicatorSound,
                "indicator.sound",
                "表示 > 予告の音",
                "予告の音  無効",
            ),
        ];
        for (f, key, location, row) in cases {
            assert!(fields().contains(&f), "{f:?}");
            assert_eq!(f.key(), key);
            assert_eq!(f.location(), location);
            select(&mut a, f);
            let text = draw(&a, 120, 40);
            assert!(has(&text, "── 表示"), "{text}");
            assert!(has(&text, row), "{text}");
            assert!(has(&text, key), "{text}");
        }
        // 5 項目は続けて並ぶ (グループの見出しが 1 回だけ出る)
        let fs = fields();
        let i = fs
            .iter()
            .position(|f| *f == Field::IndicatorEnabled)
            .unwrap();
        assert_eq!(
            fs[i..i + 5],
            [
                Field::IndicatorEnabled,
                Field::IndicatorLeadMs,
                Field::IndicatorQuietMs,
                Field::IndicatorLeadMaxMs,
                Field::IndicatorSound
            ]
        );
        for f in [
            Field::IndicatorLeadMs,
            Field::IndicatorQuietMs,
            Field::IndicatorLeadMaxMs,
        ] {
            select(&mut a, f);
            let text = draw(&a, 120, 40);
            assert!(has(&text, "上限 30000"), "{f:?}: {text}");
        }
    }

    /// 真偽の 2 項目は両向きとも確認なしで切り替わり、予告の間は数値の入力で変わる (D-093)
    #[test]
    fn tui_indicator_toggle_and_lead_edit() {
        let mut a = app();
        select(&mut a, Field::IndicatorEnabled);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None, "無効にする向きは即時");
        assert!(!a.config.indicator.enabled);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None, "有効にする向きも確認しない");
        assert!(a.config.indicator.enabled);
        select(&mut a, Field::IndicatorSound);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None);
        assert!(a.config.indicator.sound);
        assert!(a.config.indicator.enabled, "他の項目は動かない");
        let text = draw(&a, 120, 40);
        assert!(has(&text, "予告の音  有効"), "{text}");

        select(&mut a, Field::IndicatorLeadMs);
        a.update(&press(KeyCode::Enter));
        assert!(matches!(a.overlay, Overlay::Edit { .. }));
        type_str(&mut a, "500");
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.config.indicator.lead_ms, 500,
            "開いた直後の入力で置き換わる"
        );
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "-1");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.indicator.lead_ms, 500, "不正な値は変えない");
        a.update(&press(KeyCode::Esc));
        a.update(&press(KeyCode::Esc));
        let text = draw(&a, 120, 40);
        assert!(has(&text, "予告の間 (ミリ秒)  500"), "{text}");
        assert!(a.dirty());
    }

    /// 静かさとその上限も、数でない値と負の値は入力欄が断り、値を変えない。文は項目ごと (D-184)
    #[test]
    fn tui_indicator_quiet_fields_refuse_invalid_input() {
        let cases = [
            (Field::IndicatorQuietMs, "静かさは 0 以上の整数 (ミリ秒)"),
            (
                Field::IndicatorLeadMaxMs,
                "静かさを待つ上限は 0 以上の整数 (ミリ秒)",
            ),
        ];
        for (f, msg) in cases {
            for bad in ["abc", "-1"] {
                assert_eq!(check_scalar_input(f, bad).value, Err(msg.to_string()));
            }
            assert_eq!(check_scalar_input(f, " 0 ").value, Ok("0".to_string()));
            let mut a = app();
            let before = (a.config.indicator.quiet_ms, a.config.indicator.lead_max_ms);
            select(&mut a, f);
            for bad in ["abc", "-1"] {
                a.update(&press(KeyCode::Enter));
                type_str(&mut a, bad);
                a.update(&press(KeyCode::Enter));
                let now = (a.config.indicator.quiet_ms, a.config.indicator.lead_max_ms);
                assert_eq!(now, before, "{f:?} {bad}: 不正な値は変えない");
                a.update(&press(KeyCode::Esc));
            }
            assert!(!a.dirty(), "{f:?}");
        }
    }

    /// 上限 (30000) を超える予告の間は、入力欄では通るが保存の経路 (Layer::from_config) が断る。
    /// 保存の効果を返さないのでファイルは変わらない。30000 なら保存する (D-093)
    #[test]
    fn tui_indicator_lead_over_limit_is_refused_on_save() {
        let mut a = app();
        select(&mut a, Field::IndicatorLeadMs);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "30001");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.indicator.lead_ms, 30001);
        assert_eq!(a.update(&ctrl('s')), Effect::None, "保存しない");
        assert_eq!(a.overlay, Overlay::None, "確認も出さない");
        assert!(a.dirty(), "保存済みの設定は元のまま");
        assert_eq!(a.saved.indicator.lead_ms, 3000);
        // 右ペインの説明にも「保存しない」と key が出るので、ステータスの文にしか無い文で見る
        assert_eq!(a.status_kind, StatusKind::Error);
        assert!(
            a.status.starts_with("保存しない: ")
                && a.status.contains("indicator.lead_ms は 30000 以下"),
            "{}",
            a.status
        );
        let text = draw(&a, 120, 40);
        assert!(has(&text, "indicator.lead_ms は 30000 以下"), "{text}");

        select(&mut a, Field::IndicatorLeadMs);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "30000");
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.update(&ctrl('s')),
            Effect::Save,
            "上限ちょうどは通り、延ばす変更は確認なし"
        );
    }

    /// 上限 (30000) を超える静かさと、静かさを待つ上限も、入力欄では通るが保存の経路が断る。
    /// 30000 なら保存する (D-184)
    #[test]
    fn tui_indicator_quiet_over_limit_is_refused_on_save() {
        for (f, key) in [
            (Field::IndicatorQuietMs, "indicator.quiet_ms"),
            (Field::IndicatorLeadMaxMs, "indicator.lead_max_ms"),
        ] {
            let mut a = app();
            select(&mut a, f);
            a.update(&press(KeyCode::Enter));
            type_str(&mut a, "30001");
            a.update(&press(KeyCode::Enter));
            assert_eq!(short_value(&a.config, f), "30001", "{key}");
            assert_eq!(a.update(&ctrl('s')), Effect::None, "{key}: 保存しない");
            assert_eq!(a.overlay, Overlay::None, "{key}: 確認も出さない");
            assert!(a.dirty(), "{key}: 保存済みの設定は元のまま");
            assert_eq!(a.status_kind, StatusKind::Error);
            let msg = format!("{key} は 30000 以下");
            assert!(
                a.status.starts_with("保存しない: ") && a.status.contains(&msg),
                "{}",
                a.status
            );

            select(&mut a, f);
            a.update(&press(KeyCode::Enter));
            type_str(&mut a, "30000");
            a.update(&press(KeyCode::Enter));
            assert_eq!(short_value(&a.config, f), "30000", "{key}");
            // 静かさは延ばす向き (確認なしで保存)。上限は延ばす向きなので要約の確認が出る
            match f {
                Field::IndicatorQuietMs => {
                    assert_eq!(a.update(&ctrl('s')), Effect::Save, "{key}")
                }
                _ => {
                    assert_eq!(a.update(&ctrl('s')), Effect::None, "{key}");
                    assert!(
                        matches!(&a.overlay, Overlay::Confirm { lines, .. } if lines.iter().any(|l| l.contains("⚠ 人が触れていても動き出すまでの上限を延ばす"))),
                        "{:?}",
                        a.overlay
                    );
                }
            }
        }
    }

    /// 知らせを弱める変更 (枠をやめる、予告の間を縮める、静かさを縮める、静かさを待つ上限を延ばす、音をやめる)
    /// が要約に並び、強める変更は並ばない (D-093、D-184)
    #[test]
    fn widening_changes_reports_indicator_weakening() {
        let mut strong = Config::default();
        strong.indicator.sound = true;
        let mut weak = strong.clone();
        weak.indicator.enabled = false;
        weak.indicator.lead_ms = 1000;
        weak.indicator.quiet_ms = 1000;
        weak.indicator.lead_max_ms = 20_000;
        weak.indicator.sound = false;
        assert_eq!(
            widening_changes(&strong, &weak),
            vec![
                "操作の前の枠をやめる (知らせを弱める。予告の間と音も無くなる)".to_string(),
                "予告の間を短くする (知らせを弱める。3000 → 1000 ms)".to_string(),
                "人が離れてから動くまでを短くする (知らせを弱める。3000 → 1000 ms)".to_string(),
                "人が触れていても動き出すまでの上限を延ばす (安全を緩める。10000 → 20000 ms)"
                    .to_string(),
                "予告の音をやめる (知らせを弱める)".to_string(),
            ]
        );
        assert!(widening_changes(&weak, &strong).is_empty(), "強める変更");
        let mut longer = strong.clone();
        longer.indicator.lead_ms = 5000;
        longer.indicator.quiet_ms = 5000;
        longer.indicator.lead_max_ms = 5000;
        assert!(
            widening_changes(&strong, &longer).is_empty(),
            "予告と静かさを延ばし、上限を縮める変更"
        );
        assert!(widening_changes(&strong, &strong).is_empty());

        // 保存のときも ⚠ で並ぶ
        let mut a = app();
        select(&mut a, Field::IndicatorEnabled);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.update(&ctrl('s')), Effect::None);
        assert!(
            matches!(&a.overlay, Overlay::Confirm { lines, .. } if lines.iter().any(|l| l.contains("⚠ 操作の前の枠をやめる"))),
            "{:?}",
            a.overlay
        );
    }

    /// 撮影の保存先のフォルダ (D-075): ; 区切りの 1 行で編集し、設定の規則 (絶対パス) を通す
    #[test]
    fn tui_edits_capture_save_dirs_as_semicolon_list() {
        let mut a = app();
        assert!(fields().contains(&Field::CaptureSaveDirs));
        select(&mut a, Field::CaptureSaveDirs);
        let text = draw(&a, 120, 32);
        assert!(has(&text, "撮影の保存先のフォルダ"), "{text}");
        assert!(has(&text, "現在の値: 制限なし"), "{text}");
        assert!(has(&text, "絶対パスを ; で区切る"), "{text}");
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text().is_empty()),
            "空の一覧の入力欄は空: {:?}",
            a.overlay
        );
        let text = draw(&a, 120, 32);
        assert!(has(&text, "✓ 空 (制限なし)"), "{text}");
        type_str(&mut a, "C:\\a; C:\\b ;");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.config.capture.save_dirs, vec!["C:\\a", "C:\\b"]);
        assert_eq!(
            short_value(&a.config, Field::CaptureSaveDirs),
            "C:\\a;C:\\b"
        );
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text() == "C:\\a;C:\\b"),
            "{:?}",
            a.overlay
        );
        type_str(&mut a, "rel");
        a.update(&press(KeyCode::Enter));
        assert!(matches!(a.overlay, Overlay::Edit { .. }), "確定できない");
        assert_eq!(
            a.config.capture.save_dirs,
            vec!["C:\\a", "C:\\b"],
            "相対パスは拒否され値が変わらない"
        );
        a.update(&ctrl('u'));
        type_str(&mut a, " ; ");
        let text = draw(&a, 120, 32);
        assert!(
            has(&text, "✓ 空 (制限なし)"),
            "区切りだけは空の一覧: {text}"
        );
        assert!(
            check_scalar_input(Field::CaptureSaveDirs, "C:\\a;%USERPROFILE%\\s")
                .value
                .is_err()
        );
        assert_eq!(
            check_scalar_input(Field::CaptureSaveDirs, " ; ").value,
            Ok(String::new())
        );
    }

    #[test]
    fn widening_changes_reports_save_dirs_loosening() {
        let cfg = |d: &[&str]| {
            let mut c = Config::default();
            c.capture.save_dirs = d.iter().map(|s| s.to_string()).collect();
            c
        };
        let w = |o: &[&str], n: &[&str]| widening_changes(&cfg(o), &cfg(n));
        assert_eq!(w(&["C:\\a"], &[]), vec!["撮影の保存先の制限をやめる"]);
        assert_eq!(
            w(&["C:\\a"], &["C:\\a", "D:\\x"]),
            vec!["撮影の保存先のフォルダを足す (D:\\x)"]
        );
        assert_eq!(
            w(&["C:\\a"], &["C:\\ab"]),
            vec!["撮影の保存先のフォルダを足す (C:\\ab)"],
            "部品の単位で比べる"
        );
        assert!(w(&["C:\\a"], &["C:\\a", "C:\\a\\b"]).is_empty(), "下を足す");
        assert!(w(&["C:\\a"], &["c:\\A\\b"]).is_empty(), "下に絞る");
        assert!(w(&["C:\\a", "C:\\b"], &["C:\\a"]).is_empty(), "減らす");
        assert!(w(&[], &["C:\\a"]).is_empty(), "制限なしから絞る");
        assert_eq!(
            w(&["C:\\a"], &["C:\\a\\b", "rel"]),
            vec!["撮影の保存先のフォルダを足す (C:\\a\\b, rel)"],
            "畳めなければ安全側に全部を並べる"
        );
    }

    /// 毎回の承認を求める MCP の道具 (D-078): , 区切りの 1 行で編集し、名前は config::normalized_mcp_tools で検査する
    #[test]
    fn tui_edits_mcp_require_approval_as_comma_list() {
        let mut a = app();
        assert!(fields().contains(&Field::McpRequireApproval));
        select(&mut a, Field::McpRequireApproval);
        let text = draw(&a, 120, 32);
        assert!(has(&text, "毎回の承認を求める MCP の道具"), "{text}");
        assert!(has(&text, "現在の値: なし"), "{text}");
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text().is_empty()),
            "空の一覧の入力欄は空: {:?}",
            a.overlay
        );
        let text = draw(&a, 120, 32);
        assert!(has(&text, "✓ 空 (なし)"), "{text}");
        type_str(&mut a, "click, Type");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.config.mcp.require_approval, vec!["click", "Type"]);
        assert_eq!(
            short_value(&a.config, Field::McpRequireApproval),
            "click, Type"
        );
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text() == "click, Type"),
            "{:?}",
            a.overlay
        );
        a.update(&ctrl('u'));
        type_str(&mut a, "click,clik");
        a.update(&press(KeyCode::Enter));
        assert!(matches!(a.overlay, Overlay::Edit { .. }), "確定できない");
        assert_eq!(
            a.config.mcp.require_approval,
            vec!["click", "Type"],
            "未知の名前は拒否され値が変わらない"
        );
        let err = check_scalar_input(Field::McpRequireApproval, "click,clik")
            .value
            .unwrap_err();
        assert!(err.contains("clik"), "{err}");
        assert_eq!(
            check_scalar_input(Field::McpRequireApproval, "").value,
            Ok(String::new())
        );
        assert_eq!(
            check_scalar_input(Field::McpRequireApproval, " , ").value,
            Ok(String::new())
        );
    }

    #[test]
    fn widening_changes_reports_removed_approval_tools() {
        let cfg = |t: &[&str]| {
            let mut c = Config::default();
            c.mcp.require_approval = t.iter().map(|s| s.to_string()).collect();
            c
        };
        let w = |o: &[&str], n: &[&str]| widening_changes(&cfg(o), &cfg(n));
        assert_eq!(
            w(&["click", "type"], &["click"]),
            vec!["毎回の承認をやめる MCP の道具: type"]
        );
        assert!(w(&["click"], &["click", "type"]).is_empty(), "足すだけ");
        assert!(w(&["click"], &["click"]).is_empty(), "同じ");
        assert!(
            w(&["Click"], &["click"]).is_empty(),
            "大文字小文字の違いだけ"
        );
        assert!(w(&[" type "], &["type"]).is_empty(), "前後の空白の違いだけ");
        assert!(
            w(&["clik"], &[]).is_empty(),
            "古い側が読めない値なら挙げない"
        );
    }

    #[test]
    fn tui_quit_flows_esc_q_and_ctrl_c() {
        let mut a = app();
        assert_eq!(
            a.update(&press(KeyCode::Esc)),
            Effect::Quit,
            "未保存が無ければ主画面の Esc で終了 (D-130)"
        );
        let mut a = app();
        assert_eq!(
            a.update(&ctrl('c')),
            Effect::Quit,
            "未保存が無ければ Ctrl+C で終了"
        );
        let mut a = app();
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "7");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.update(&press(KeyCode::Char('q'))), Effect::None);
        assert_eq!(a.overlay, Overlay::QuitDialog);
        assert_eq!(
            a.update(&press(KeyCode::Char('s'))),
            Effect::SaveAndQuit,
            "保存して終了 (下げる変更なので確認なし)"
        );
        a.update(&ctrl('c'));
        assert_eq!(
            a.overlay,
            Overlay::QuitDialog,
            "未保存があれば Ctrl+C は確認へ"
        );
        assert_eq!(
            a.update(&ctrl('c')),
            Effect::Quit,
            "確認の画面でもう一度 Ctrl+C で強制終了"
        );
    }

    #[test]
    fn tui_quit_dialog_save_still_confirms_widening_and_then_quits() {
        let mut cfg = Config::default();
        cfg.deny.processes = vec!["cmd.exe".into()];
        let mut a = App::new(target(EditLayer::DefaultFloor), cfg);
        select(&mut a, Field::List(Side::Deny, ListKind::Processes));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Char('d')));
        assert!(
            a.config.deny.processes.is_empty(),
            "拒否リストの削除は確認なし"
        );
        a.update(&press(KeyCode::Char('q')));
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::None);
        assert!(
            matches!(&a.overlay, Overlay::Confirm { lines, .. } if lines.iter().any(|l| l.contains("cmd.exe")))
        );
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::SaveAndQuit);
        // 変更が無ければ、保存して終了はそのまま終了
        let mut a = app();
        a.overlay = Overlay::QuitDialog;
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::Quit);
    }

    #[test]
    fn tui_ctrl_s_while_typing_keeps_the_input() {
        let mut a = app();
        select(&mut a, Field::List(Side::Deny, ListKind::Keys));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "ctrl+w");
        assert_eq!(a.update(&ctrl('s')), Effect::None);
        assert!(matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text() == "ctrl+w"));
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.update(&ctrl('s')), Effect::Save, "確定した後なら保存");
    }

    #[test]
    fn tui_checklist_reads_aliases_and_keeps_unlisted_entries() {
        let mut cfg = Config::default();
        cfg.allow.actions = vec!["Click".into(), "wait".into()];
        let mut a = App::new(target(EditLayer::DefaultFloor), cfg);
        select(&mut a, Field::List(Side::Allow, ListKind::Actions));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        assert!(
            matches!(&a.overlay, Overlay::Checklist { checked, .. } if checked[0]),
            "Click を click として選択済みにする"
        );
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.config.allow.actions,
            vec!["Click".to_string(), "wait".to_string()],
            "変更なしなら書き換えない"
        );
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Down));
        a.update(&press(KeyCode::Char(' ')));
        a.update(&press(KeyCode::Enter));
        assert_eq!(
            a.config.allow.actions,
            vec![
                "wait".to_string(),
                "click".to_string(),
                "double_click".to_string()
            ]
        );
    }

    #[test]
    fn tui_scalar_edit_then_next_key_is_not_swallowed_and_delete_clears() {
        let mut a = app();
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Delete));
        assert!(
            matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text().is_empty()),
            "開いた直後の Delete で全消去"
        );
        type_str(&mut a, "30");
        a.update(&press(KeyCode::Enter));
        let before = a.selected;
        a.update(&press(KeyCode::Down));
        assert_eq!(a.selected, before + 1, "確定の後の最初のキーが効く");
    }

    #[test]
    fn tui_right_pane_header_wraps_at_80_columns() {
        let mut a = app();
        select(&mut a, Field::List(Side::Allow, ListKind::Processes));
        let text = draw(&a, 80, 24);
        assert!(has(&text, "書き方:"), "{text}");
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        a.set_windows(windows());
        let text = draw(&a, 80, 24);
        assert!(
            has(&text, "今の値: 制限なし"),
            "追加の最中も今の値が見える\n{text}"
        );
    }

    /// 語の境目で折り返すと、文字幅を幅で割った見積もり (2) より行が増える (D-191)
    #[test]
    fn wrapped_height_counts_word_wrap() {
        assert_eq!(wrapped_height(&[Line::raw("aaaaaaa bbbbbbb ccc")], 10), 3);
    }

    /// 全角の長い連なりは幅で割った行数になり、空の行も 1 行と数える (D-191)
    #[test]
    fn wrapped_height_long_cjk_run_and_empty_line() {
        let cjk = Line::raw("あ".repeat(12));
        assert_eq!(wrapped_height(std::slice::from_ref(&cjk), 10), 3);
        assert_eq!(wrapped_height(&[Line::raw("")], 10), 1);
        assert_eq!(wrapped_height(&[cjk, Line::raw("")], 10), 4);
    }

    #[test]
    fn wrapped_height_width_one() {
        assert_eq!(wrapped_height(&[Line::raw("ab")], 1), 2);
    }

    /// 細い 1 ペインの端末でも、右の枠の説明の最後の行が切れない (D-191)
    #[test]
    fn tui_right_pane_description_last_line_visible_when_narrow() {
        let mut a = app();
        select(&mut a, Field::IndicatorQuietMs);
        a.focus = Focus::Right;
        let text = draw(&a, 30, 40);
        assert!(has(&text, "上限 30000"), "{text}");
        assert!(has(&text, "超えると保存しない"), "{text}");
    }

    #[test]
    fn tui_banner_warns_when_unrestricted_and_overlay_title() {
        let mut cfg = Config::default();
        cfg.general.input_enabled = true;
        let text = draw(&App::new(target(EditLayer::Overlay), cfg.clone()), 120, 32);
        assert!(has(&text, "どのアプリ、どの画面にも実入力できる"), "{text}");
        assert!(
            has(&text, "追加の層: allow は基本の層より広げられない"),
            "{text}"
        );
        cfg.allow.processes = vec!["notepad.exe".into()];
        let text = draw(&App::new(target(EditLayer::DefaultFloor), cfg), 120, 32);
        assert!(!has(&text, "どのアプリ、どの画面にも"), "{text}");
    }

    /// 編集するファイルがどの層かを、題名の札で分ける (D-213)
    #[test]
    fn title_labels_each_edit_layer() {
        let labels = [
            (
                EditLayer::Overlay,
                "[追加の層: allow は基本の層より広げられない]",
            ),
            (EditLayer::DefaultFloor, "[基本の層: 既定の場所]"),
            (
                EditLayer::DevFloor,
                "[基本の層: 開発シェル (AI_CU_DEV_FLOOR)]",
            ),
        ];
        for (layer, own) in labels {
            let text = draw(&App::new(target(layer), Config::default()), 120, 32);
            let title = text.lines().next().unwrap();
            for (_, label) in labels {
                assert_eq!(
                    has(title, label),
                    label == own,
                    "{layer:?} {label}\n{title}"
                );
            }
            assert_eq!(
                has(title, "既定の場所"),
                layer == EditLayer::DefaultFloor,
                "{title}"
            );
        }
    }

    #[test]
    fn tui_narrow_terminal_shows_one_pane_with_breadcrumb() {
        let mut a = app();
        select(&mut a, Field::List(Side::Allow, ListKind::Keys));
        let text = draw(&a, 60, 24);
        assert!(has(&text, "項目"), "{text}");
        a.update(&press(KeyCode::Enter));
        let text = draw(&a, 60, 24);
        println!("{text}");
        assert!(has(&text, "許可リスト (allow) > キー"), "{text}");
        assert!(!has(&text, "全般 (総スイッチ)"), "左の一覧は隠れる\n{text}");
    }

    #[test]
    fn tui_scalar_messages_and_sentinel_display() {
        assert_eq!(
            check_scalar_input(Field::MaxDurationMs, "1000").value,
            Err("1000 より大きい整数".to_string())
        );
        assert!(
            check_scalar_input(Field::MaxDurationMs, "1001")
                .value
                .is_ok()
        );
        assert!(
            check_scalar_input(Field::SentinelFile, "stop.txt")
                .value
                .is_err()
        );
        let mut cfg = Config::default();
        cfg.stop.sentinel_file = "C:\\stop\\ai-cu.STOP".into();
        assert_eq!(
            short_value(&cfg, Field::SentinelFile),
            "C:\\stop\\ai-cu.STOP",
            "引用符もエスケープも付けない"
        );
    }

    #[test]
    fn tui_release_events_are_ignored() {
        let mut a = app();
        assert_eq!(a.update(&release(KeyCode::Down)), Effect::None);
        assert_eq!(a.selected, 0);
        a.update(&release(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None, "Release で確認が開かない");
    }

    #[test]
    fn tui_edit_accepts_altgr_characters() {
        let mut a = app();
        select(&mut a, Field::SentinelFile);
        a.update(&press(KeyCode::Enter));
        a.update(&Event::Key(KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        )));
        assert!(matches!(&a.overlay, Overlay::Edit { editor, .. } if editor.text() == "@"));
    }

    #[test]
    fn tui_resize_redraws_at_new_size() {
        let a = app();
        let mut t = Terminal::new(TestBackend::new(120, 32)).unwrap();
        t.draw(|f| render(&a, f)).unwrap();
        assert_eq!(
            App::new(target(EditLayer::DefaultFloor), Config::default())
                .update(&Event::Resize(60, 20)),
            Effect::None
        );
        t.backend_mut().resize(60, 20);
        t.resize(ratatui::layout::Rect::new(0, 0, 60, 20)).unwrap();
        t.draw(|f| render(&a, f)).unwrap();
        assert_eq!(t.backend().buffer().area.width, 60);
        assert!(has(&buffer_text(&t), "ai-cu 設定"));
    }

    /// 二重線の枠 (ダイアログだけが使う) の左の桁と、上下の行を返す
    fn double_box(buf: &Buffer, w: u16) -> (u16, u16, u16) {
        let find = |s: &str| {
            let i = buf
                .content
                .iter()
                .position(|c| c.symbol() == s)
                .unwrap_or_else(|| panic!("幅 {w}: {s} が無い"));
            buf.pos_of(i)
        };
        let (x0, y0) = find("╔");
        let (_, y1) = find("╚");
        (x0, y0, y1)
    }

    /// ratatui の差分描画は、幅 2 の文字のセルの次を飛ばす (docs/design-notes.md)。左ペインを描いた後に
    /// ヘルプを重ねたとき、ダイアログの左端が左ペインの全角文字の右半分に乗る行でも、枠の左端 (╔ ║ ╚) が
    /// 端末 (差分の適用後の TestBackend) に届くこと。閉じた後は消した全角が元に戻ること (D-046)
    #[test]
    fn tui_dialog_left_border_reaches_terminal_beside_wide_chars() {
        let mut a = app();
        let mut hazard_rows = 0;
        for w in 90..=140u16 {
            let mut t = Terminal::new(TestBackend::new(w, 32)).unwrap();
            assert!(matches!(a.overlay, Overlay::None));
            let base = t.draw(|f| render(&a, f)).unwrap().buffer.clone();
            a.update(&press(KeyCode::Char('?')));
            assert!(matches!(a.overlay, Overlay::Help));
            let logical = t.draw(|f| render(&a, f)).unwrap().buffer.clone();
            let (x0, y0, y1) = double_box(&logical, w);
            let shown = t.backend().buffer();
            for y in y0..=y1 {
                if x0 > 0 && base[(x0 - 1, y)].cell_width() > 1 {
                    hazard_rows += 1;
                }
                assert_eq!(
                    shown[(x0, y)].symbol(),
                    logical[(x0, y)].symbol(),
                    "幅 {w} の行 {y}: 枠の左端が端末に届いていない"
                );
            }
            a.update(&press(KeyCode::Esc));
            let restored = t.draw(|f| render(&a, f)).unwrap().buffer.clone();
            let shown = t.backend().buffer();
            let x = x0.saturating_sub(1);
            for y in y0..=y1 {
                assert_eq!(
                    shown[(x, y)].symbol(),
                    restored[(x, y)].symbol(),
                    "幅 {w} の行 {y}: 閉じた後に左ペインが戻っていない"
                );
            }
        }
        assert!(
            hazard_rows > 0,
            "全角の右半分に乗る行が 1 つも無く、検出力が無い"
        );
    }

    /// 仕組みの単体テスト (ヘルプの文言に依らない): 全角だけで埋めた画面の上にダイアログを重ねても、枠の左端が
    /// 端末に届く。幅を 4 つ回すと、左端が全角の右半分に乗る幅が必ず含まれる (D-046)
    #[test]
    fn tui_dialog_left_border_over_wide_background() {
        let bg = || Paragraph::new(vec![Line::raw("あ".repeat(40)); 12]);
        let mut hazard_rows = 0;
        for w in 60..=63u16 {
            let mut t = Terminal::new(TestBackend::new(w, 12)).unwrap();
            let base = t
                .draw(|f| {
                    let area = f.area();
                    f.render_widget(bg(), area);
                })
                .unwrap()
                .buffer
                .clone();
            let logical = t
                .draw(|f| {
                    let area = f.area();
                    f.render_widget(bg(), area);
                    render_dialog(f, area, "t", &["x".into()], "k", Tone::Info, &theme::CALM);
                })
                .unwrap()
                .buffer
                .clone();
            let (x0, y0, y1) = double_box(&logical, w);
            let shown = t.backend().buffer();
            for y in y0..=y1 {
                if base[(x0 - 1, y)].cell_width() > 1 {
                    hazard_rows += 1;
                }
                assert_eq!(
                    shown[(x0, y)].symbol(),
                    logical[(x0, y)].symbol(),
                    "幅 {w} の行 {y}: 枠の左端が端末に届いていない"
                );
            }
        }
        assert!(hazard_rows > 0);
    }

    // -----------------------------------------------------------------------
    // 操作列の実行 (D-043)
    // -----------------------------------------------------------------------

    const ENABLED: &str = "[general]\ninput_enabled = true\ncapture_enabled = true\n";

    fn report(actions_json: &str, floor_toml: &str) -> PreflightReport {
        let cfg = Config::parse(&format!("version = 1\n{floor_toml}")).unwrap();
        let policy = crate::policy::Policy::new(vec![
            config::Layer::from_config(&cfg, "C:\\cfg\\config.toml").unwrap(),
        ]);
        let script = crate::script::Script::from_json(&format!(
            "{{\"version\":1,\"actions\":[{actions_json}]}}"
        ))
        .unwrap();
        PreflightReport::build(
            Path::new("C:\\scripts\\steps.json"),
            script,
            &policy,
            Some(Rect::new(0, 0, 3840, 2160)),
            vec!["C:\\x\\STOP".into()],
        )
    }

    fn me() -> WindowInfo {
        crate::testing::window("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS")
    }

    fn scripts() -> Vec<ScriptCandidate> {
        ["a.json", "b.json"]
            .iter()
            .map(|n| ScriptCandidate {
                name: n.to_string(),
                path: PathBuf::from(format!("C:\\s\\{n}")),
            })
            .collect()
    }

    #[test]
    fn tui_run_key_r_opens_script_picker_and_lists_scripts() {
        let mut a = app();
        assert_eq!(a.update(&press(KeyCode::Char('r'))), Effect::LoadScripts);
        assert!(matches!(a.overlay, Overlay::ScriptPicker { .. }));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "読み込み中"), "{text}");
        a.set_scripts(Ok(scripts()));
        let text = draw(&a, 120, 32);
        println!("{text}");
        for needle in ["操作列を実行", "a.json", "b.json", "入力したパス"] {
            assert!(has(&text, needle), "{needle}\n{text}");
        }
        type_str(&mut a, "b");
        let text = draw(&a, 120, 32);
        assert!(
            !has(&text, "a.json") && has(&text, "b.json"),
            "絞り込み\n{text}"
        );
        // 2 回目は読み込まない (F5 で読み直す)
        a.update(&press(KeyCode::Esc));
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.update(&press(KeyCode::Char('r'))), Effect::None);
        assert_eq!(a.update(&press(KeyCode::F(5))), Effect::LoadScripts);
        assert!(a.scripts.is_none());
        a.set_scripts(Err("読めない".into()));
        assert_eq!(a.status_kind, StatusKind::Error);
    }

    #[test]
    fn tui_run_refuses_when_dirty_and_keeps_overlay_none() {
        let mut a = app();
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "7");
        a.update(&press(KeyCode::Enter));
        assert!(a.dirty());
        assert_eq!(a.update(&press(KeyCode::Char('r'))), Effect::None);
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.status_kind, StatusKind::Warn);
        assert!(
            a.status.contains("未保存") && a.status.contains("s で保存"),
            "{}",
            a.status
        );
    }

    #[test]
    fn tui_script_picker_enter_requests_preflight_for_selected_or_typed_path() {
        let mut a = app();
        a.set_scripts(Ok(scripts()));
        a.update(&press(KeyCode::Char('r')));
        // 行 0 は入力したパス。空のまま Enter は断る
        assert_eq!(a.update(&press(KeyCode::Enter)), Effect::None);
        assert_eq!(a.status_kind, StatusKind::Error);
        a.update(&press(KeyCode::Down));
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::Preflight(PathBuf::from("C:\\s\\a.json"))
        );
        // 手入力のパス
        a.update(&press(KeyCode::Esc));
        a.update(&press(KeyCode::Char('r')));
        type_str(&mut a, "C:\\x\\s.json");
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::Preflight(PathBuf::from("C:\\x\\s.json"))
        );
        // 実行の画面では Ctrl+S で保存しない
        assert_eq!(a.update(&ctrl('s')), Effect::None);
    }

    #[test]
    fn tui_preflight_failure_or_issues_show_result_and_cannot_arm() {
        let mut a = app();
        a.on_preflight(Err(crate::error::AppError::new(
            crate::error::ErrorKind::InvalidScript,
            "steps.json を読めない",
        )));
        assert!(matches!(a.overlay, Overlay::RunResult { ok: false, .. }));
        let text = draw(&a, 120, 32);
        assert!(
            has(&text, "[invalid_script]") && has(&text, "読めない"),
            "{text}"
        );
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::None);
        assert!(matches!(a.overlay, Overlay::RunResult { .. }), "y は無視");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None);
        // 検証の問題: 実入力が無効な床では policy_denied
        let r = report(r#"{"type":"key","keys":"a"}"#, "");
        assert!(!r.runnable());
        a.on_preflight(Ok(r));
        let text = draw(&a, 120, 32);
        println!("{text}");
        assert!(
            has(&text, "policy_denied") && has(&text, "actions[0]"),
            "{text}"
        );
        assert!(has(&text, "次の手"), "{text}");
        assert!(!has(&text, "y 実行"), "武装できない\n{text}");
        a.update(&press(KeyCode::Esc));
        assert_eq!(a.overlay, Overlay::None);
    }

    #[test]
    fn tui_result_lines_cap_issues_at_8() {
        let actions: Vec<String> = (0..20)
            .map(|_| r#"{"type":"key","keys":"a"}"#.to_string())
            .collect();
        let r = report(&actions.join(","), "");
        assert_eq!(r.validation.issues.len(), 20);
        let lines = preflight_issue_lines(&r);
        let shown = lines.iter().filter(|l| l.contains("actions[")).count();
        assert_eq!(shown, 8, "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("他 12 件")), "{lines:?}");
    }

    /// 事前検査の「次の手」は最初の問題 (`Validation::first_issue`) のもの: 形の誤りと時間の超過が重なっても
    /// 形の誤りの次の手のままで、時間の超過だけなら時間の hint が出る (D-210)
    #[test]
    fn preflight_next_step_comes_from_first_issue() {
        let next = |r: &PreflightReport| {
            preflight_issue_lines(r)
                .iter()
                .find_map(|l| l.strip_prefix("次の手: ").map(str::to_string))
                .expect("次の手の行")
        };
        let over = r#"{"type":"wait","ms":600000}"#;
        let both = report(&format!(r#"{over},{{"type":"wait","ms":600001}}"#), ENABLED);
        assert_eq!(
            both.validation.issues.len(),
            2,
            "{:?}",
            both.validation.issues
        );
        assert_eq!(next(&both), crate::error::ErrorKind::InvalidScript.hint());
        let only = next(&report(over, ENABLED));
        assert!(only.contains("599000 ms 以下"), "{only}");
    }

    /// 実行の失敗と事前検査の問題に fix があれば、次の手の下に「直し方:」の 1 行を出す。無ければ出さない (D-079)
    #[test]
    fn run_failure_shows_fix_line() {
        let fix_line = |lines: &[String]| lines.iter().find(|l| l.starts_with("直し方: ")).cloned();
        let e = AppError::new(crate::error::ErrorKind::ForegroundGuard, "だめ").with_deny(
            Some("allow.processes"),
            Some("許可してよければ、足す".into()),
        );
        let lines = error_lines(&e, None);
        assert_eq!(
            fix_line(&lines).as_deref(),
            Some("直し方: 許可してよければ、足す")
        );
        let at = lines
            .iter()
            .position(|l| l.starts_with("次の手: "))
            .unwrap();
        assert!(lines[at + 1].starts_with("直し方: "), "{lines:?}");
        let plain = AppError::new(crate::error::ErrorKind::ForegroundGuard, "だめ")
            .with_deny(Some("builtin"), None);
        assert_eq!(fix_line(&error_lines(&plain, None)), None);
        // 事前検査: 実入力が無効な床で key は general.input_enabled の問題になり、床の直し方が付く
        let r = report(r#"{"type":"key","keys":"a"}"#, "");
        let lines = preflight_issue_lines(&r);
        let fix = fix_line(&lines).expect("直し方の行");
        assert!(
            fix.contains("C:\\cfg\\config.toml の general.input_enabled を true にする"),
            "{lines:?}"
        );
        // 組み込みのキーだけなら直し方は無い
        let r = report(r#"{"type":"key","keys":"win+r"}"#, ENABLED);
        let lines = preflight_issue_lines(&r);
        assert!(!r.runnable());
        assert_eq!(fix_line(&lines), None, "{lines:?}");
        // 描画にも出る
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"key","keys":"a"}"#, "")));
        let text = draw(&a, 160, 40);
        assert!(has(&text, "直し方"), "{text}");
    }

    #[test]
    fn tui_run_confirm_shows_summary_warnings_and_y_arms() {
        let mut a = app();
        let r = report(
            r#"{"type":"key","keys":"ctrl+s"},{"type":"wait","ms":100},{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":4,"h":3}}"#,
            ENABLED,
        );
        assert!(r.runnable() && r.unrestricted);
        a.on_preflight(Ok(r.clone()));
        assert!(matches!(a.overlay, Overlay::RunConfirm { .. }));
        let text = draw(&a, 140, 40);
        println!("{text}");
        for needle in [
            "steps.json",
            "操作 3 件",
            "バッチ 1",
            "撮影 1",
            "C:\\cfg\\config.toml",
            "50 px",
            "C:\\x\\STOP",
            "⚠ 最初の操作はキー入力",
            "許可リスト",
            "y 実行",
        ] {
            assert!(has(&text, needle), "{needle}\n{text}");
        }
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::ArmRun);
        assert!(
            matches!(&a.overlay, Overlay::Countdown { remaining_ms, self_window: None, .. } if *remaining_ms == RUN_COUNTDOWN_MS)
        );
        // クリック先頭なら注意の文面が変わり、許可リストがあれば赤の警告は出ない
        let mut a = app();
        a.on_preflight(Ok(report(
            r#"{"type":"click","x":10,"y":10}"#,
            &format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"),
        )));
        let text = draw(&a, 140, 40);
        assert!(has(&text, "最初の操作はマウス"), "{text}");
        assert!(!has(&text, "⚠ 許可リスト"), "{text}");
        // y 以外は取りやめ
        a.update(&press(KeyCode::Char('n')));
        assert_eq!(a.overlay, Overlay::None);
        // focus 先頭なら、前面にしなくてよい旨の注意 (D-050)
        let mut a = app();
        a.on_preflight(Ok(report(
            r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"ctrl+s"}"#,
            &format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"),
        )));
        let text = draw(&a, 140, 40);
        assert!(has(&text, "最初の操作は focus"), "{text}");
        assert!(!has(&text, "⚠ 最初の操作はキー入力"), "{text}");
        assert_eq!(
            action_summary(&crate::script::Action::Focus {
                process: "notepad.exe".into(),
                title: Some("メモ".into()),
                hwnd: None
            }),
            "focus notepad.exe \"メモ\""
        );
    }

    // 実行の確認の、操作の一覧 (D-213)

    /// ダイアログの枠の中の行 (全角の後ろのセルと行末の空白を除いた文字のまま)
    fn dialog_rows(t: &Terminal<TestBackend>) -> Vec<String> {
        let buf = t.backend().buffer();
        let (x0, y0, y1) = double_box(buf, buf.area.width);
        let x1 = (x0 + 1..buf.area.width)
            .find(|&x| buf[(x, y0)].symbol() == "╗")
            .expect("右上の角");
        (y0 + 1..y1)
            .map(|y| {
                let mut line = String::new();
                let mut x = x0 + 1;
                while x < x1 {
                    let cell = &buf[(x, y)];
                    line.push_str(cell.symbol());
                    x += cell.cell_width().max(1);
                }
                line.trim_end().to_string()
            })
            .collect()
    }

    fn confirm_app(actions_json: &str, floor_toml: &str) -> App {
        let mut a = app();
        a.on_preflight(Ok(report(actions_json, floor_toml)));
        assert!(
            matches!(a.overlay, Overlay::RunConfirm { top: 0, .. }),
            "{:?}",
            a.overlay
        );
        a
    }

    fn confirm_top(a: &App) -> usize {
        match &a.overlay {
            Overlay::RunConfirm { top, .. } => *top,
            other => panic!("確認の画面でない: {other:?}"),
        }
    }

    /// 今までの行 (注意と停止の手段) を、枠の中の幅で折ったもの
    fn base_rows(a: &App, inner_w: usize) -> Vec<String> {
        match &a.overlay {
            Overlay::RunConfirm { report, .. } => confirm_lines(report)
                .iter()
                .flat_map(|l| wrap_chars(l, inner_w))
                .map(|l| l.trim_end().to_string())
                .collect(),
            other => panic!("確認の画面でない: {other:?}"),
        }
    }

    /// 最初がキー入力で、残りは番号と同じ座標の move
    fn key_then_moves(n: usize) -> String {
        std::iter::once(r#"{"type":"key","keys":"a"}"#.to_string())
            .chain((1..n).map(|i| format!(r#"{{"type":"move","x":{i},"y":{i}}}"#)))
            .collect::<Vec<_>>()
            .join(",")
    }

    fn key_or_move_line(i: usize) -> String {
        if i == 0 {
            "[0] key a".into()
        } else {
            format!("[{i}] move ({i}, {i})")
        }
    }

    const KEYS_LONG: &str = "y 実行 (5 秒後)   ↑↓ 操作を見る   Esc など 取りやめる";
    const KEYS_SHORT: &str = "y 実行 (5 秒後)   Esc など 取りやめる";

    #[test]
    fn tui_run_confirm_lists_operations() {
        let a = confirm_app(
            r#"{"type":"type","text":"himitsu\n"},{"type":"key","keys":"ctrl+s"},{"type":"click","x":10,"y":20},{"type":"close","process":"notepad.exe","title":"メモ"}"#,
            ENABLED,
        );
        let t = draw_term(&a, 140, 40);
        println!("{}", buffer_text(&t));
        let rows = dialog_rows(&t);
        let at = rows
            .iter()
            .position(|l| l == "操作の中身 (4 件):")
            .unwrap_or_else(|| panic!("{rows:#?}"));
        assert_eq!(
            rows[at + 1..],
            [
                "[0] type 8 文字 (改行 1)",
                "[1] key ctrl+s",
                "[2] click (10, 20) left",
                "[3] close notepad.exe \"メモ\"",
                "",
                KEYS_LONG,
            ]
        );
        assert!(!buffer_text(&t).contains("himitsu"), "文は出さない");
    }

    #[test]
    fn tui_run_confirm_scroll_keys_do_not_cancel_or_arm() {
        let mut a = confirm_app(&key_then_moves(8), ENABLED);
        for (code, want) in [
            (KeyCode::Up, 0),
            (KeyCode::Down, 1),
            (KeyCode::Down, 2),
            (KeyCode::Up, 1),
            (KeyCode::PageDown, 6),
            (KeyCode::PageDown, 7),
            (KeyCode::Down, 7),
            (KeyCode::PageUp, 2),
            (KeyCode::PageUp, 0),
            (KeyCode::End, 7),
            (KeyCode::Home, 0),
        ] {
            assert_eq!(a.update(&press(code)), Effect::None, "{code:?}");
            assert_eq!(confirm_top(&a), want, "{code:?}");
        }
        for code in [KeyCode::Esc, KeyCode::Char('n')] {
            let mut b = a.clone();
            assert_eq!(b.update(&press(code)), Effect::None);
            assert_eq!(b.overlay, Overlay::None, "{code:?}");
            assert_eq!(b.status, "取りやめた");
        }
        // 送った後でも y は武装する
        a.update(&press(KeyCode::Down));
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::ArmRun);
        assert!(matches!(a.overlay, Overlay::Countdown { .. }));
    }

    #[test]
    fn tui_run_confirm_small_terminal_keeps_warnings_and_reaches_last() {
        const N: usize = 30;
        let mut a = confirm_app(&key_then_moves(N), ENABLED);
        let mut seen = std::collections::BTreeSet::new();
        let mut heights = std::collections::BTreeSet::new();
        for top in 0..N {
            assert_eq!(confirm_top(&a), top);
            let t = draw_term(&a, 80, 24);
            if top == 0 || top == N - 1 {
                println!("{}", buffer_text(&t));
            }
            let rows = dialog_rows(&t);
            heights.insert(rows.len());
            // 今までの行 (⚠ と停止の手段を含む) は省略されず、先頭に並ぶ
            let base = base_rows(&a, 78);
            for needle in [
                "⚠ 最初の操作はキー入力",
                "⚠ 許可リスト",
                "停止: マウスを",
                "実行中はキーでは止められない",
            ] {
                assert!(base.iter().any(|l| l.starts_with(needle)), "{needle}");
            }
            assert_eq!(rows[..base.len()], base[..], "top={top}");
            assert_eq!(rows.last().unwrap(), KEYS_LONG);
            // 見出しの範囲と、出ている行の番号が一致する
            let listed: Vec<&String> = rows[base.len() + 1..rows.len() - 2]
                .iter()
                .filter(|l| !l.is_empty())
                .collect();
            assert!(!listed.is_empty(), "top={top}\n{rows:#?}");
            for (k, line) in listed.iter().enumerate() {
                assert_eq!(**line, key_or_move_line(top + k), "top={top}");
                seen.insert(top + k);
            }
            assert_eq!(
                rows[base.len()],
                format!(
                    "操作の中身 ([{top}]〜[{}] / {N} 件。↑↓ で送る):",
                    top + listed.len() - 1
                )
            );
            assert_eq!(a.update(&press(KeyCode::Down)), Effect::None);
        }
        assert_eq!(seen.len(), N, "どの操作も送れば見える");
        assert_eq!(heights.len(), 1, "送っても枠の高さが変わらない");

        // 先頭の 1 件だけで枠より長い
        let long = format!(
            r#"{{"type":"close","process":"notepad.exe","title":"{}"}},{{"type":"move","x":1,"y":1}},{{"type":"move","x":2,"y":2}}"#,
            "長".repeat(500)
        );
        let mut a = confirm_app(&long, ENABLED);
        let t = draw_term(&a, 80, 24);
        println!("{}", buffer_text(&t));
        let rows = dialog_rows(&t);
        let base = base_rows(&a, 78);
        assert_eq!(rows[..base.len()], base[..]);
        assert_eq!(rows[base.len()], "操作の中身 ([0]〜[0] / 3 件。↑↓ で送る):");
        assert!(rows[base.len() + 1].starts_with("[0] close notepad.exe \"長長"));
        assert!(rows[rows.len() - 3].ends_with("長…"), "{rows:#?}");
        assert_eq!(rows.last().unwrap(), KEYS_LONG);
        a.update(&press(KeyCode::Down));
        let rows = dialog_rows(&draw_term(&a, 80, 24));
        assert_eq!(rows[base.len() + 1], "[1] move (1, 1)");
    }

    #[test]
    fn tui_run_confirm_too_small_says_operations_hidden() {
        const HIDDEN: &str = "⚠ 操作 30 件は入りきらない (端末を広げる)";
        let a = confirm_app(&key_then_moves(30), ENABLED);
        // 幅 50 桁では、キーの行に ↑↓ を足すと折れるので付けない
        for (w, keys) in [(80u16, KEYS_LONG), (50, KEYS_SHORT)] {
            let base = base_rows(&a, usize::from(w) - 2);
            // 今までの行、空の行、キーの行、枠 2 行、最下行のキーの案内
            let exact = u16::try_from(base.len()).unwrap() + 1 + 1 + 2 + 1;
            let mut hidden = base.clone();
            hidden.extend([HIDDEN.to_string(), keys.to_string()]);
            // ちょうど収まる高さと、見出しの 1 行だけ余る高さ
            for h in [exact, exact + 1] {
                let t = draw_term(&a, w, h);
                println!("{}", buffer_text(&t));
                assert_eq!(dialog_rows(&t), hidden, "{w}x{h}");
            }
            // もう 1 行あれば操作が 1 件出て、知らせは消える
            let rows = dialog_rows(&draw_term(&a, w, exact + 2));
            assert_eq!(rows[..base.len()], base[..]);
            assert_eq!(rows[base.len() + 1], "[0] key a", "{w}");
            assert!(!rows.iter().any(|l| l == HIDDEN), "{rows:#?}");
            // 1 行足りなければ、今までと同じに末尾を省略し、知らせは残る
            let rows = dialog_rows(&draw_term(&a, w, exact - 1));
            let mut cut = base[..base.len() - 2].to_vec();
            cut.extend(["…(省略)".to_string(), HIDDEN.into(), keys.into()]);
            assert_eq!(rows, cut, "{w}");
        }
    }

    #[test]
    fn tui_run_confirm_all_fit_ignores_top() {
        let mut a = confirm_app(&key_then_moves(5), ENABLED);
        let before = dialog_rows(&draw_term(&a, 140, 40));
        a.update(&press(KeyCode::End));
        assert_eq!(confirm_top(&a), 4);
        let after = dialog_rows(&draw_term(&a, 140, 40));
        assert!(after.contains(&"[0] key a".to_string()), "{after:#?}");
        assert_eq!(before, after);
    }

    #[test]
    fn tui_run_confirm_key_bar_drops_scroll_hint_first() {
        let a = confirm_app(&key_then_moves(3), ENABLED);
        let bar = |w: u16| row(&draw_term(&a, w, 30), 29);
        assert!(has(&bar(80), KEYS_LONG), "{}", bar(80));
        assert!(has(&bar(50), KEYS_SHORT), "{}", bar(50));
        assert!(!has(&bar(50), "操作を見る"));
    }

    #[test]
    fn action_summary_escapes_control_chars() {
        let close = Action::Close {
            process: "notepad.exe".into(),
            title: "a\nb\u{1b}c\u{2028}d".into(),
            hwnd: None,
        };
        let want = "close notepad.exe \"a\\u{a}b\\u{1b}c\\u{2028}d\"";
        assert_eq!(action_summary(&close), want);
        let script = Script::from_json(
            r#"{"version":1,"actions":[{"type":"close","process":"notepad.exe","title":"a\nb\u001bc\u2028d"}]}"#,
        )
        .unwrap();
        assert_eq!(operation_lines(&script), [format!("[0] {want}")]);
        let e = AppError::new(crate::error::ErrorKind::ForegroundGuard, "x").at(0);
        assert!(error_lines(&e, Some(&script)).contains(&format!("actions[0]: {want}")));
    }

    #[test]
    fn action_summary_shows_newlines_and_tabs_of_type() {
        for (text, want) in [
            ("abcde", "type 5 文字"),
            ("abcd\n", "type 5 文字 (改行 1)"),
            ("a\rb\r", "type 4 文字 (改行 2)"),
            ("a\r\nb", "type 4 文字 (改行 1)"),
            ("a\r\n\n\rb", "type 6 文字 (改行 3)"),
            ("a\tb", "type 3 文字 (タブ 1)"),
            ("a\n\t\t", "type 4 文字 (改行 1、タブ 2)"),
        ] {
            let line = action_summary(&Action::Type {
                text: text.into(),
                interval_ms: 0,
            });
            assert_eq!(line, want, "{text:?}");
            // 数は、計画が実際に送る Enter と Tab の数と一致する
            let sent = |want_vk: u16| {
                crate::plan::text_events(text)
                    .iter()
                    .flatten()
                    .filter(|e| {
                        matches!(e, crate::device::InputEvent::Key { vk, down: true, .. } if *vk == want_vk)
                    })
                    .count()
            };
            let shown = |name: &str| {
                line.split_once(name).map_or(0, |(_, rest)| {
                    rest.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                        .parse::<usize>()
                        .unwrap()
                })
            };
            assert_eq!(shown("改行 "), sent(0x0D), "{text:?}");
            assert_eq!(shown("タブ "), sent(0x09), "{text:?}");
        }
    }

    #[test]
    fn action_summary_shows_where_input_lands() {
        let s = Script::from_json(
            r#"{"version":1,"actions":[
                {"type":"drag","from":{"x":1,"y":2},"to":{"x":3,"y":4}},
                {"type":"drag","from":{"x":1,"y":2},"to":{"x":3,"y":4},"button":"right"},
                {"type":"scroll","clicks":-2},
                {"type":"scroll","x":5,"y":6,"clicks":3,"horizontal":true},
                {"type":"screenshot","path":"a.png"},
                {"type":"screenshot","path":"a.png","region":{"x":1,"y":2,"w":30,"h":40}},
                {"type":"screenshot","path":"a.png","window":{"process":"app.exe","title":"メモ"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            operation_lines(&s),
            [
                "[0] drag (1, 2) → (3, 4)",
                "[1] drag (1, 2) → (3, 4) right",
                "[2] scroll -2 ノッチ",
                "[3] scroll (5, 6) 3 ノッチ (横)",
                "[4] screenshot 全画面 → a.png",
                "[5] screenshot 1,2,30,40 → a.png",
                "[6] screenshot app.exe \"メモ\" → a.png",
            ]
        );
    }

    /// drag の離す直前のキーは、送る前に人が見る要約に出す。無ければ今の文字列のまま (D-239)
    #[test]
    fn tui_action_summary_shows_drag_keys() {
        let line = |rest: &str| {
            let s = Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"drag","from":{{"x":1,"y":2}},"to":{{"x":3,"y":4}}{rest}}}]}}"#
            ))
            .unwrap();
            action_summary(&s.actions[0])
        };
        assert_eq!(
            line(r#","keys_before_release":"esc""#),
            "drag (1, 2) → (3, 4) keys=esc"
        );
        assert_eq!(
            line(r#","button":"right","keys_before_release":"esc""#),
            "drag (1, 2) → (3, 4) right keys=esc"
        );
        assert_eq!(line(""), "drag (1, 2) → (3, 4)");
    }

    #[test]
    fn tui_run_confirm_empty_allow_warns_about_ai_terminal() {
        let click = r#"{"type":"click","x":1,"y":1}"#;
        assert!(
            confirm_lines(&report(click, ENABLED)).contains(
                &"⚠ 許可リスト (アプリ、クラス、領域) が空: どのアプリにも送れる設定。外すのはこの端末だけで、AI を動かしている別の端末には、拒否リストに無ければ届く".to_string()
            )
        );
    }

    #[test]
    fn tui_run_countdown_ticks_ignores_keys_and_fires_run_once() {
        let mut a = app();
        let r = report(r#"{"type":"click","x":10,"y":10}"#, ENABLED);
        a.on_preflight(Ok(r.clone()));
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::ArmRun);
        a.set_self_window(Some(me()));
        assert_eq!(a.tick(1000), Effect::None);
        let text = draw(&a, 120, 32);
        assert!(has(&text, "実行まで 4 秒"), "{text}");
        assert_eq!(a.update(&press(KeyCode::Char('x'))), Effect::None);
        assert!(
            matches!(a.overlay, Overlay::Countdown { .. }),
            "他のキーは無視"
        );
        match a.tick(RUN_COUNTDOWN_MS) {
            Effect::RunScript(req) => {
                assert_eq!(req.report, r);
                assert_eq!(req.self_window, me());
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(a.overlay, Overlay::Running { .. }));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "実行中") && has(&text, "マウス"), "{text}");
        assert_eq!(a.tick(1000), Effect::None, "2 回目は無い");
        assert_eq!(
            a.update(&press(KeyCode::Char('q'))),
            Effect::None,
            "実行中は q も無視"
        );
    }

    #[test]
    fn tui_run_countdown_esc_and_q_cancel_without_firing() {
        for key in [KeyCode::Esc, KeyCode::Char('q'), KeyCode::Char('Q')] {
            let mut a = app();
            a.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
            a.update(&press(KeyCode::Char('y')));
            a.set_self_window(Some(me()));
            assert_eq!(a.update(&press(key)), Effect::None);
            assert_eq!(a.overlay, Overlay::None, "{key:?}");
            assert!(a.status.contains("取りやめ"), "{}", a.status);
            assert_eq!(a.tick(RUN_COUNTDOWN_MS), Effect::None);
        }
        // Ctrl+C は従来どおり終了 (D-043)。何も送らない
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
        a.update(&press(KeyCode::Char('y')));
        assert_eq!(a.update(&ctrl('c')), Effect::Quit);
    }

    #[test]
    fn tui_run_countdown_refuses_to_fire_without_self_window() {
        // 前面のウィンドウ (自分の端末) が取れなければ、除外なしでは走らせない (D-045、fail-closed)
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::ArmRun);
        a.set_self_window(None);
        assert_eq!(a.tick(RUN_COUNTDOWN_MS), Effect::None);
        assert!(
            matches!(a.overlay, Overlay::RunResult { ok: false, .. }),
            "{:?}",
            a.overlay
        );
        let text = draw(&a, 120, 32);
        assert!(
            has(&text, "特定できない") && has(&text, "何も送っていない"),
            "{text}"
        );
        assert_eq!(a.status_kind, StatusKind::Error);
    }

    #[test]
    fn tui_run_reopen_after_preflight_keeps_list_and_prefills_path() {
        let mut a = app();
        a.set_scripts(Ok(scripts()));
        a.update(&press(KeyCode::Char('r')));
        a.update(&press(KeyCode::Down));
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::Preflight(PathBuf::from("C:\\s\\a.json"))
        );
        a.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
        a.update(&press(KeyCode::Esc));
        // 2 回目: 前回のパスが入力欄に入っていても、一覧は絞り込まれずに全件出る
        a.update(&press(KeyCode::Char('r')));
        let text = draw(&a, 120, 32);
        println!("{text}");
        assert!(has(&text, "steps.json"), "前回のパスが入力欄にある\n{text}");
        assert!(has(&text, "a.json") && has(&text, "b.json"), "{text}");
        a.update(&press(KeyCode::Down));
        a.update(&press(KeyCode::Down));
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::Preflight(PathBuf::from("C:\\s\\b.json")),
            "一覧から別のファイルを選べる"
        );
        // 行 0 の Enter は前回のパスをそのまま使う
        a.update(&press(KeyCode::Esc));
        a.update(&press(KeyCode::Char('r')));
        assert_eq!(
            a.update(&press(KeyCode::Enter)),
            Effect::Preflight(PathBuf::from("C:\\scripts\\steps.json"))
        );
        // 文字を打つと置き換わり、絞り込みが効く
        a.update(&press(KeyCode::Esc));
        a.update(&press(KeyCode::Char('r')));
        type_str(&mut a, "b");
        let text = draw(&a, 120, 32);
        assert!(!has(&text, "a.json") && has(&text, "b.json"), "{text}");
    }

    #[test]
    fn tui_run_result_ignores_ctrl_c_as_stray_key() {
        // 読み捨てをすり抜けた打鍵 (操作列の ctrl+c など) で TUI を落とさない (D-045)
        let mut a = app();
        a.on_preflight(Err(crate::error::AppError::new(
            crate::error::ErrorKind::InvalidScript,
            "x",
        )));
        assert_eq!(a.update(&ctrl('c')), Effect::None);
        assert!(matches!(a.overlay, Overlay::RunResult { .. }));
        assert_eq!(a.update(&ctrl('s')), Effect::None);
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.update(&ctrl('c')), Effect::Quit, "閉じた後は従来どおり");
    }

    #[test]
    fn tui_dialog_wraps_long_lines_and_keeps_keys_visible() {
        // 長い hint (単語の区切りが無い日本語) でも、末尾のキーの案内が切れない
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"key","keys":"a"}"#, ENABLED)));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        a.on_run_finished(Err(crate::error::AppError::new(
            crate::error::ErrorKind::ForegroundGuard,
            "前面のウィンドウ (process=\"WindowsTerminal.exe\", class=\"CASCADIA_HOSTING_WINDOW_CLASS\", pid=4242) は ai-cu を動かしている端末なので送らない",
        )
        .at(0)
        .with_hint(crate::run::SELF_WINDOW_HINT)));
        for (w, h) in [(120, 32), (60, 24)] {
            let text = draw(&a, w, h);
            println!("{text}");
            assert!(has(&text, "Enter / Esc 閉じる"), "{w}x{h}\n{text}");
            assert!(has(&text, "[foreground_guard]"), "{w}x{h}\n{text}");
        }
        // 確認の画面と、問題が多い結果の画面も、狭い端末で案内が残る
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"key","keys":"ctrl+s"}"#, ENABLED)));
        let text = draw(&a, 60, 24);
        println!("{text}");
        assert!(has(&text, "y 実行"), "{text}");
        let actions: Vec<String> = (0..20)
            .map(|_| r#"{"type":"key","keys":"a"}"#.to_string())
            .collect();
        a.on_preflight(Ok(report(&actions.join(","), "")));
        let text = draw(&a, 60, 24);
        println!("{text}");
        assert!(has(&text, "Enter / Esc 閉じる"), "{text}");
    }

    #[test]
    fn tui_step_advances_countdown_with_real_elapsed_even_when_keys_arrive() {
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
        assert_eq!(
            a.step(Some(&press(KeyCode::Char('y'))), 10),
            vec![Effect::ArmRun]
        );
        a.set_self_window(Some(me()));
        // キーが届いた周回でも時間は進む (無視するキー)
        assert_eq!(
            a.step(Some(&press(KeyCode::Char('x'))), 1200),
            vec![Effect::None]
        );
        assert!(
            matches!(&a.overlay, Overlay::Countdown { remaining_ms, .. } if *remaining_ms == RUN_COUNTDOWN_MS - 1200)
        );
        // タイムアウトの周回
        assert_eq!(a.step(None, 1000), vec![Effect::None]);
        let effects = a.step(None, RUN_COUNTDOWN_MS);
        assert!(matches!(effects[..], [Effect::RunScript(_)]), "{effects:?}");
        // カウントダウン以外では、時間を進めても何も起きない
        let mut b = app();
        assert_eq!(b.step(None, 10_000), vec![Effect::None]);
        assert_eq!(
            b.step(Some(&press(KeyCode::Down)), 10_000),
            vec![Effect::None]
        );
        assert_eq!(b.selected, 1);
    }

    #[test]
    fn tui_step_does_not_count_time_spent_on_confirm_screen() {
        // 確認の画面を 10 秒読んでから y: 武装の周回の経過は数えない (D-148)
        let mut a = app();
        a.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
        assert!(matches!(a.overlay, Overlay::RunConfirm { .. }));
        assert_eq!(
            a.step(Some(&press(KeyCode::Char('y'))), 10_000),
            vec![Effect::ArmRun]
        );
        assert!(
            matches!(&a.overlay, Overlay::Countdown { remaining_ms, self_window: None, .. } if *remaining_ms == RUN_COUNTDOWN_MS),
            "{:?}",
            a.overlay
        );
        a.set_self_window(Some(me()));
        assert_eq!(a.step(None, RUN_COUNTDOWN_MS - 1), vec![Effect::None]);
        assert!(
            matches!(&a.overlay, Overlay::Countdown { remaining_ms, .. } if *remaining_ms == 1)
        );
        let effects = a.step(None, 1);
        assert!(matches!(effects[..], [Effect::RunScript(_)]), "{effects:?}");
        // 5 秒未満でも縮まない
        let mut b = app();
        b.on_preflight(Ok(report(r#"{"type":"click","x":10,"y":10}"#, ENABLED)));
        assert_eq!(
            b.step(Some(&press(KeyCode::Char('y'))), 3_000),
            vec![Effect::ArmRun]
        );
        assert!(
            matches!(&b.overlay, Overlay::Countdown { remaining_ms, .. } if *remaining_ms == RUN_COUNTDOWN_MS),
            "{:?}",
            b.overlay
        );
    }

    /// 呼び出しを記録する runner (TUI の配線のテスト用)
    struct RecordingRunner {
        report: PreflightReport,
        foreground: Option<WindowInfo>,
        calls: Vec<String>,
        ran: Vec<(crate::script::Script, Option<WindowInfo>)>,
    }

    impl ScriptRunner for RecordingRunner {
        fn preflight(&mut self, path: &Path) -> Result<PreflightReport, AppError> {
            self.calls.push(format!("preflight {}", path.display()));
            Ok(self.report.clone())
        }
        fn foreground(&mut self) -> Option<WindowInfo> {
            self.calls.push("foreground".into());
            self.foreground.clone()
        }
        fn run(
            &mut self,
            script: &crate::script::Script,
            self_window: Option<&WindowInfo>,
        ) -> Result<RunReport, AppError> {
            self.calls.push("run".into());
            self.ran.push((script.clone(), self_window.cloned()));
            Ok(RunReport {
                executed: script.actions.len(),
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1,
                error_shot: None,
                watch_responding: None,
            })
        }
    }

    #[test]
    fn tui_apply_effect_wires_preflight_arm_and_run_to_the_runner() {
        let r = report(r#"{"type":"click","x":10,"y":10}"#, ENABLED);
        let mut runner = RecordingRunner {
            report: r.clone(),
            foreground: Some(me()),
            calls: Vec::new(),
            ran: Vec::new(),
        };
        let mut a = app();
        let path = PathBuf::from("C:\\s\\a.json");
        assert_eq!(
            apply_effect(&mut a, &Effect::Preflight(path.clone()), &mut runner),
            None
        );
        assert!(matches!(a.overlay, Overlay::RunConfirm { .. }));
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::ArmRun);
        assert_eq!(apply_effect(&mut a, &Effect::ArmRun, &mut runner), None);
        assert!(
            matches!(&a.overlay, Overlay::Countdown { self_window: Some(w), .. } if *w == me())
        );
        let Effect::RunScript(req) = a.tick(RUN_COUNTDOWN_MS) else {
            panic!("RunScript")
        };
        apply_run(&mut a, &req, &mut runner);
        assert_eq!(
            runner.calls,
            vec!["preflight C:\\s\\a.json", "foreground", "run"]
        );
        assert_eq!(runner.ran, vec![(r.script.clone(), Some(me()))]);
        assert!(matches!(a.overlay, Overlay::RunResult { ok: true, .. }));
        assert_eq!(apply_effect(&mut a, &Effect::Quit, &mut runner), Some(0));
    }

    /// close (D-062): 確認の画面は「要素の読み取りだけ」と言わず、閉じることを警告する。結果の画面は消えたかを出す
    #[test]
    fn tui_confirm_and_result_describe_close() {
        let r = report(
            r#"{"type":"close","process":"notepad.exe","title":"a.txt"}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::Close));
        assert_eq!(r.closes, 1);
        let lines = confirm_lines(&r).join("\n");
        assert!(lines.contains("最初の操作は close"), "{lines}");
        assert!(lines.contains("close が 1 件"), "{lines}");
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        let mut a = app();
        a.on_preflight(Ok(r));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        let info = |gone, hidden| crate::run::CloseInfo {
            action_index: 0,
            hwnd: 0x20,
            process: "notepad.exe".into(),
            title: Some("a.txt - メモ帳".into()),
            gone,
            hidden,
            exited: Some(gone && !hidden),
            exit_code: (gone && !hidden).then_some(0),
            responding: None,
            note: None,
        };
        let finish = |a: &mut App, c: crate::run::CloseInfo| {
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: vec![c],
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1000,
                error_shot: None,
                watch_responding: None,
            }));
            draw(a, 120, 32)
        };
        let text = finish(&mut a, info(false, false));
        assert!(has(&text, "まだ開いている"), "{text}");
        // 隠れただけ (トレイ。D-096) は「閉じた」と言わず、プロセスが動いていると言う
        let text = finish(&mut a, info(true, true));
        assert!(has(&text, "隠れた"), "{text}");
        assert!(has(&text, "プロセスは動いている"), "{text}");
        assert!(!has(&text, "閉じた"), "{text}");
        // 破棄は今までどおり「閉じた」
        let text = finish(&mut a, info(true, false));
        assert!(has(&text, "閉じた actions[0]"), "{text}");
        assert!(has(&text, "\"a.txt - メモ帳\""), "{text}");
        assert!(!has(&text, "隠れた"), "{text}");
        // 撮影の許可が無く題名を伏せた (None。D-152): 「(題名は伏せた)」と出し、None の字は出さない
        for (gone, hidden) in [(true, false), (true, true), (false, false)] {
            let text = finish(
                &mut a,
                crate::run::CloseInfo {
                    title: None,
                    ..info(gone, hidden)
                },
            );
            assert!(has(&text, "(題名は伏せた)"), "{text}");
            assert!(!has(&text, "None"), "{text}");
            assert!(!has(&text, "メモ帳"), "{text}");
        }
    }

    /// end_session (D-252): 確認の画面は「要素の読み取りだけ」と言わず、プロセスごと終わりうることと取り消せないことを
    /// 警告する。結果の画面は、終わった、残った、取り消した、確かめられないを言い分ける
    #[test]
    fn tui_confirm_and_result_describe_end_session() {
        let r = report(
            r#"{"type":"end_session","process":"notepad.exe","hwnd":32}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::EndSession));
        assert_eq!(r.end_sessions, 1);
        let lines = confirm_lines(&r).join("\n");
        for word in [
            "最初の操作は end_session",
            "end_session が 1 件",
            "プロセスごと終わらせる",
            "取り消せない",
        ] {
            assert!(lines.contains(word), "{word}: {lines}");
        }
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        assert_eq!(
            action_summary(&r.script.actions[0]),
            "end_session notepad.exe hwnd=0x20"
        );
        let cancel = report(
            r#"{"type":"end_session","process":"notepad.exe","hwnd":32,"cancel":true}"#,
            ENABLED,
        );
        assert_eq!(cancel.end_sessions, 1);
        assert_eq!(
            action_summary(&cancel.script.actions[0]),
            "end_session notepad.exe hwnd=0x20 (取り消し)"
        );

        let info = |told, agreed, exited| EndSessionInfo {
            action_index: 0,
            hwnd: 0x20,
            process: "notepad.exe".into(),
            title: Some("a.txt - メモ帳".into()),
            agreed,
            told,
            windows: Vec::new(),
            exited,
            exit_code: None,
            exit_ms: None,
            note: None,
        };
        let mut a = app();
        let mut finish = |e: EndSessionInfo| {
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: vec![e],
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1000,
                error_shot: None,
                watch_responding: None,
            }));
            draw(&a, 120, 32)
        };
        let (ending, cancelled) = (Some(Told::Ending), Some(Told::Cancelled));
        for (e, word) in [
            (
                info(ending, Some(true), Some(true)),
                "終わった actions[0]: notepad.exe",
            ),
            (info(ending, Some(true), Some(false)), "はまだ動いている"),
            (
                info(cancelled, Some(true), Some(false)),
                "取り消した actions[0]: notepad.exe",
            ),
            (info(cancelled, Some(false), Some(false)), "同意しなかった"),
            // 取り消したのに終わったアプリを、取り消したとだけ言わない
            (
                info(cancelled, Some(true), Some(true)),
                "終わった actions[0]: notepad.exe",
            ),
            (info(None, None, Some(false)), "何も伝えていない"),
            (info(ending, Some(true), None), "確かめられない"),
        ] {
            let text = finish(e.clone());
            assert!(has(&text, word), "{word}: {text}");
            assert!(has(&text, "\"a.txt - メモ帳\""), "{text}");
            assert_eq!(
                has(&text, "終わった actions"),
                e.exited == Some(true),
                "{text}"
            );
            assert_eq!(
                has(&text, "取り消した actions"),
                e.told == cancelled && e.exited == Some(false),
                "{text}"
            );
        }
    }

    /// background_click (D-260): 確認の画面は、裏の窓の中を押すことと、効いたかが結果に出ないことを言う。結果の画面は
    /// 置いた窓と受け手を出し、「押した」と言い切らない。伏せた題名は伏せたと言う
    #[test]
    fn tui_confirm_and_result_describe_background_click() {
        let r = report(
            r#"{"type":"background_click","process":"notepad.exe","hwnd":32,"x":10,"y":20}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::BackgroundClick));
        assert_eq!(r.background_clicks, 1);
        let lines = confirm_lines(&r).join("\n");
        for word in [
            "最初の操作は background_click: 前面は変えず、対象の窓の中に押下のメッセージを置く",
            "background_click が 1 件: 裏の窓の中を押す",
            "効いたかは結果に出ない",
        ] {
            assert!(lines.contains(word), "{word}: {lines}");
        }
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        assert_eq!(
            action_summary(&r.script.actions[0]),
            "background_click notepad.exe hwnd=0x20 (10, 20)"
        );

        for (title, shown) in [(Some("a.txt"), "\"a.txt\""), (None, "(題名は伏せた)")] {
            let mut a = app();
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: vec![BackgroundClickInfo {
                    action_index: 0,
                    hwnd: 0x20,
                    process: "notepad.exe".into(),
                    title: title.map(str::to_string),
                    x: 10,
                    y: 20,
                    receiver: crate::run::ReceiverInfo {
                        hwnd: 0x21,
                        class: "Button".into(),
                    },
                    note: None,
                }],
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1,
                error_shot: None,
                watch_responding: None,
            }));
            let text = draw(&a, 120, 32);
            for word in [
                "押下のメッセージを置いた actions[0]: notepad.exe",
                shown,
                "(10, 20)",
                "Button",
                "効いたかは分からない",
            ] {
                assert!(has(&text, word), "{word}: {text}");
            }
        }
    }

    /// flash (D-264): 確認の画面は、点滅させることと、終わりを待たないことを言う。結果の画面は「始めた」と言い、終わったとは
    /// 言わない。伏せた題名は伏せたと言う
    #[test]
    fn tui_confirm_and_result_describe_flash() {
        let r = report(
            r#"{"type":"flash","process":"notepad.exe","title":"a.txt","hwnd":32,"count":3,"interval_ms":200},{"type":"flash","process":"notepad.exe","count":1}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::Flash));
        assert_eq!(r.flashes, 2);
        let lines = confirm_lines(&r).join("\n");
        for word in [
            "最初の操作は flash: 前面は変えず、対象の窓とタスクバーのボタンを点滅させる",
            "flash が 2 件: ",
            "止めても残りの回数は続く",
        ] {
            assert!(lines.contains(word), "{word}: {lines}");
        }
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        assert_eq!(
            action_summary(&r.script.actions[0]),
            "flash notepad.exe \"a.txt\" hwnd=0x20 3 回 (200 ms)"
        );
        assert_eq!(
            action_summary(&r.script.actions[1]),
            "flash notepad.exe 1 回 (500 ms)"
        );

        for (title, shown) in [(Some("a.txt"), "\"a.txt\""), (None, "(題名は伏せた)")] {
            let mut a = app();
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: vec![FlashInfo {
                    action_index: 0,
                    hwnd: 0x20,
                    process: "notepad.exe".into(),
                    title: title.map(str::to_string),
                    count: 3,
                    interval_ms: 200,
                }],
                clipboard: Vec::new(),
                elapsed_ms: 1,
                error_shot: None,
                watch_responding: None,
            }));
            let text = draw(&a, 120, 32);
            for word in [
                "点滅を始めた actions[0]: notepad.exe",
                shown,
                "3 回 (200 ms)",
            ] {
                assert!(has(&text, word), "{word}: {text}");
            }
            assert!(!has(&text, "点滅した"), "{text}");
        }
    }

    /// resize (D-150): 確認の画面は大きさを変えることを言い、結果の画面は実際の大きさと、届かなかったことを出す
    #[test]
    fn tui_confirm_and_result_describe_resize() {
        let r = report(
            r#"{"type":"resize","process":"notepad.exe","title":"a.txt","width":1280,"height":720}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::Resize));
        assert_eq!(r.resizes, 1);
        let lines = confirm_lines(&r).join("\n");
        assert!(lines.contains("窓の大きさを変える"), "{lines}");
        assert!(lines.contains("resize が 1 件"), "{lines}");
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        let mut a = app();
        a.on_preflight(Ok(r));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        let info = |exact, cw, ch| crate::run::ResizeInfo {
            action_index: 0,
            hwnd: 0x20,
            process: "notepad.exe".into(),
            title: Some("a.txt - メモ帳".into()),
            area: "client",
            logical: false,
            dpi: Some(120),
            requested: crate::run::Size {
                width: 1280,
                height: 720,
            },
            frame: Rect::new(100, 100, cw + 2, ch + 32),
            client: Rect::new(101, 131, cw, ch),
            exact,
        };
        let finish = |a: &mut App, z: crate::run::ResizeInfo| {
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: vec![z],
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1000,
                error_shot: None,
                watch_responding: None,
            }));
            draw(a, 160, 32)
        };
        let text = finish(&mut a, info(true, 1280, 720));
        assert!(has(&text, "大きさを変えた actions[0]"), "{text}");
        assert!(has(&text, "1282x752"), "{text}");
        assert!(!has(&text, "届かなかった"), "{text}");
        // アプリの最小の大きさで狙いに届かない: 成功のまま、届かなかったことと実際の大きさを出す
        let text = finish(&mut a, info(false, 1400, 720));
        assert!(has(&text, "大きさを変えた actions[0]"), "{text}");
        assert!(has(&text, "1400x720"), "{text}");
        assert!(has(&text, "届かなかった"), "{text}");
        assert!(has(&text, "\"a.txt - メモ帳\""), "{text}");
        // 撮影の許可が無く題名を伏せた (None。D-152): 「(題名は伏せた)」と出し、None の字は出さない
        let text = finish(
            &mut a,
            crate::run::ResizeInfo {
                title: None,
                ..info(true, 1280, 720)
            },
        );
        assert!(has(&text, "大きさを変えた actions[0]"), "{text}");
        assert!(has(&text, "(題名は伏せた)"), "{text}");
        assert!(!has(&text, "None"), "{text}");
        assert!(!has(&text, "メモ帳"), "{text}");
    }

    /// minimize (D-182): 確認の画面は最小化することと前面が移りうることを言い、結果の画面は最小化した窓と、
    /// もう最小化だったこと、届かなかったことを出す
    #[test]
    fn tui_confirm_and_result_describe_minimize() {
        let r = report(
            r#"{"type":"minimize","process":"notepad.exe","title":"a.txt"}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::Minimize));
        assert_eq!(r.minimizes, 1);
        let lines = confirm_lines(&r).join("\n");
        assert!(lines.contains("最初の操作は minimize"), "{lines}");
        assert!(lines.contains("前面は次の窓に移る"), "{lines}");
        assert!(lines.contains("minimize が 1 件"), "{lines}");
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        let mut a = app();
        a.on_preflight(Ok(r));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        let info = |changed, reached| crate::run::ShowInfo {
            action_index: 0,
            hwnd: 0x20,
            process: "notepad.exe".into(),
            title: Some("a.txt - メモ帳".into()),
            changed,
            reached,
            maximized: false,
        };
        let finish = |a: &mut App, m: crate::run::ShowInfo| {
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: vec![m],
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1000,
                error_shot: None,
                watch_responding: None,
            }));
            draw(a, 160, 32)
        };
        let text = finish(&mut a, info(true, true));
        assert!(has(&text, "最小化した actions[0]"), "{text}");
        assert!(has(&text, "\"a.txt - メモ帳\""), "{text}");
        assert!(!has(&text, "届かなかった"), "{text}");
        assert!(!has(&text, "もう最小化だった"), "{text}");
        let text = finish(&mut a, info(false, true));
        assert!(has(&text, "もう最小化だった"), "{text}");
        // アプリが拒んだ: 成功のまま、届かなかったことを出す
        let text = finish(&mut a, info(true, false));
        assert!(has(&text, "最小化した actions[0]"), "{text}");
        assert!(has(&text, "届かなかった"), "{text}");
        // 題名を伏せた (None。D-152)
        let text = finish(
            &mut a,
            crate::run::ShowInfo {
                title: None,
                ..info(true, true)
            },
        );
        assert!(has(&text, "(題名は伏せた)"), "{text}");
        assert!(!has(&text, "メモ帳"), "{text}");
    }

    /// restore (D-182): 確認の画面は前面を変えずに戻すことと前面の条件を言い、結果の画面は戻した窓と、最小化では
    /// なかったこと、戻らなかったことを出す
    #[test]
    fn tui_confirm_and_result_describe_restore() {
        let r = report(
            r#"{"type":"restore","process":"notepad.exe","title":"a.txt"}"#,
            ENABLED,
        );
        assert_eq!(r.first_batch, Some(FirstBatch::Restore));
        assert_eq!(r.restores, 1);
        assert_eq!(r.minimizes, 0);
        let lines = confirm_lines(&r).join("\n");
        assert!(lines.contains("最初の操作は restore"), "{lines}");
        assert!(lines.contains("前面を変えずに戻す"), "{lines}");
        assert!(lines.contains("restore が 1 件"), "{lines}");
        assert!(!lines.contains("要素の読み取りだけ"), "{lines}");
        let mut a = app();
        a.on_preflight(Ok(r));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        let info = |changed, reached| crate::run::ShowInfo {
            action_index: 0,
            hwnd: 0x20,
            process: "notepad.exe".into(),
            title: Some("a.txt - メモ帳".into()),
            changed,
            reached,
            maximized: false,
        };
        let finish = |a: &mut App, m: crate::run::ShowInfo| {
            a.on_run_finished(Ok(crate::run::RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: vec![m],
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 1000,
                error_shot: None,
                watch_responding: None,
            }));
            draw(a, 160, 32)
        };
        let text = finish(&mut a, info(true, true));
        assert!(has(&text, "最小化から戻した actions[0]"), "{text}");
        assert!(has(&text, "\"a.txt - メモ帳\""), "{text}");
        assert!(!has(&text, "戻らなかった"), "{text}");
        assert!(!has(&text, "最小化ではなかった"), "{text}");
        let text = finish(&mut a, info(false, true));
        assert!(has(&text, "最小化ではなかった"), "{text}");
        // アプリが拒んだ: 成功のまま、戻らなかったことを出す
        let text = finish(&mut a, info(true, false));
        assert!(has(&text, "最小化から戻した actions[0]"), "{text}");
        assert!(has(&text, "戻らなかった"), "{text}");
        // 題名を伏せた (None。D-152)
        let text = finish(
            &mut a,
            crate::run::ShowInfo {
                title: None,
                ..info(true, true)
            },
        );
        assert!(has(&text, "(題名は伏せた)"), "{text}");
        assert!(!has(&text, "メモ帳"), "{text}");
        // restore の 1 行要約は minimize と同じ形
        let restore = |title: Option<&str>, hwnd: Option<u64>| Action::Restore {
            process: "notepad.exe".to_string(),
            title: title.map(str::to_string),
            hwnd,
        };
        assert_eq!(action_summary(&restore(None, None)), "restore notepad.exe");
        assert_eq!(
            action_summary(&restore(Some("メモ帳"), Some(0x30))),
            "restore notepad.exe \"メモ帳\" hwnd=0x30"
        );
    }

    /// minimize の 1 行要約は process と、あれば題名と hwnd を出す (D-182)
    #[test]
    fn action_summary_describes_minimize() {
        let minimize = |title: Option<&str>, hwnd: Option<u64>| Action::Minimize {
            process: "notepad.exe".to_string(),
            title: title.map(str::to_string),
            hwnd,
        };
        assert_eq!(
            action_summary(&minimize(None, None)),
            "minimize notepad.exe"
        );
        assert_eq!(
            action_summary(&minimize(Some("メモ帳"), Some(0x30))),
            "minimize notepad.exe \"メモ帳\" hwnd=0x30"
        );
    }

    /// clipboard (D-157): 確認の画面は上書きを警告し、要約にも結果にも置く文そのものを出さない。
    /// [clipboard, key ctrl+v] は最初の入力のバッチが key なので、キー入力の注意が出る。設定のチェックリストにも並ぶ
    #[test]
    fn tui_confirm_and_result_describe_clipboard() {
        let secret = "ひみつの文";
        let r = report(
            &format!(
                r#"{{"type":"clipboard","text":"{secret}\n2"}},{{"type":"key","keys":"ctrl+v"}}"#
            ),
            ENABLED,
        );
        assert_eq!(r.clipboards, 1);
        assert_eq!(r.first_batch, Some(FirstBatch::Keyboard));
        let lines = confirm_lines(&r).join("\n");
        assert!(lines.contains("clipboard が 1 件"), "{lines}");
        assert!(lines.contains("元の中身は戻らない"), "{lines}");
        assert!(lines.contains("最初の操作はキー入力"), "{lines}");
        assert!(!lines.contains(secret), "{lines}");
        // 1 行要約は文字数だけ (CRLF にそろえる前の数)
        let summary = action_summary(&r.script.actions[0]);
        assert_eq!(summary, "clipboard 7 文字");
        assert!(!summary.contains(secret));
        // clipboard だけの操作列はバッチが無い。「要素の読み取りだけ」と書かない
        let only = report(r#"{"type":"clipboard","text":"a"}"#, ENABLED);
        assert_eq!(only.first_batch, None);
        let only_lines = confirm_lines(&only).join("\n");
        assert!(
            only_lines.contains("入力のバッチは無い (待ち、撮影、要素の読み取り、clipboard だけ)"),
            "{only_lines}"
        );
        assert!(!only_lines.contains("要素の読み取りだけ"), "{only_lines}");

        let mut a = app();
        a.on_preflight(Ok(r));
        let text = draw(&a, 160, 40);
        assert!(has(&text, "clipboard が 1 件"), "{text}");
        assert!(!has(&text, secret), "{text}");
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        a.on_run_finished(Ok(crate::run::RunReport {
            executed: 2,
            screenshots: Vec::new(),
            focused: Vec::new(),
            typed_into: Vec::new(),
            closed: Vec::new(),
            waited: Vec::new(),
            found: Vec::new(),
            scrolled: Vec::new(),
            resized: Vec::new(),
            minimized: Vec::new(),
            restored: Vec::new(),
            end_session: Vec::new(),
            background_clicked: Vec::new(),
            flashed: Vec::new(),
            clipboard: vec![crate::run::ClipboardInfo {
                action_index: 0,
                chars: 8,
                lines: 2,
                history_excluded: true,
            }],
            elapsed_ms: 900,
            error_shot: None,
            watch_responding: None,
        }));
        let text = draw(&a, 160, 32);
        assert!(
            has(
                &text,
                "クリップボードに置いた actions[0]: 8 文字 / 2 行 (履歴と同期から外した)"
            ),
            "{text}"
        );
        assert!(!has(&text, secret), "{text}");

        // allow.actions のチェックリストに clipboard が並ぶ (ActionKind::ALL から出る)
        let mut a = app();
        select(&mut a, Field::List(Side::Allow, ListKind::Actions));
        a.update(&press(KeyCode::Enter));
        a.update(&press(KeyCode::Enter));
        assert!(matches!(a.overlay, Overlay::Checklist { .. }));
        let text = draw(&a, 120, 40);
        assert!(
            text.lines().any(|l| l.contains("[ ] clipboard")),
            "clipboard は出す\n{text}"
        );
    }

    /// allow.actions と deny.actions のチェックリストに minimize が並び (ActionKind::ALL から出る。D-182)、
    /// 選ぶと設定の語 "minimize" で入る
    #[test]
    fn tui_actions_checklist_lists_minimize() {
        for side in [Side::Allow, Side::Deny] {
            let mut a = app();
            select(&mut a, Field::List(side, ListKind::Actions));
            a.update(&press(KeyCode::Enter));
            a.update(&press(KeyCode::Enter));
            assert!(matches!(a.overlay, Overlay::Checklist { .. }));
            let text = draw(&a, 120, 40);
            assert!(
                text.lines().any(|l| l.contains("[ ] minimize")),
                "minimize は出す\n{text}"
            );
            // minimize は ALL の末尾から 5 つ目 (後ろは restore、end_session、background_click、flash)。先頭から上へ 5 つ
            // (末尾へ回る) で選ぶ
            let kinds = checklist_kinds();
            assert_eq!(kinds[kinds.len() - 5], ActionKind::Minimize);
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Char(' ')));
            a.update(&press(KeyCode::Enter));
            if side == Side::Allow {
                // 許可リストを使い始めるときは確かめの画面が出る
                assert!(matches!(a.overlay, Overlay::Confirm { .. }));
                a.update(&press(KeyCode::Char('y')));
            }
            let list = match side {
                Side::Allow => &a.config.allow.actions,
                Side::Deny => &a.config.deny.actions,
            };
            assert_eq!(list, &vec!["minimize".to_string()], "{side:?}");
        }
    }

    /// allow.actions と deny.actions のチェックリストに restore が並び (ActionKind::ALL から出る。D-182)、
    /// 選ぶと設定の語 "restore" で入る
    #[test]
    fn tui_actions_checklist_lists_restore() {
        for side in [Side::Allow, Side::Deny] {
            let mut a = app();
            select(&mut a, Field::List(side, ListKind::Actions));
            a.update(&press(KeyCode::Enter));
            a.update(&press(KeyCode::Enter));
            assert!(matches!(a.overlay, Overlay::Checklist { .. }));
            let text = draw(&a, 120, 40);
            assert!(
                text.lines().any(|l| l.contains("[ ] restore")),
                "restore は出す\n{text}"
            );
            // restore は ALL の末尾から 4 つ目 (後ろは end_session、background_click、flash)。先頭から上へ 4 つ (末尾へ回る)
            // で選ぶ
            let kinds = checklist_kinds();
            assert_eq!(kinds[kinds.len() - 4], ActionKind::Restore);
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Up));
            a.update(&press(KeyCode::Char(' ')));
            a.update(&press(KeyCode::Enter));
            if side == Side::Allow {
                // 許可リストを使い始めるときは確かめの画面が出る
                assert!(matches!(a.overlay, Overlay::Confirm { .. }));
                a.update(&press(KeyCode::Char('y')));
            }
            let list = match side {
                Side::Allow => &a.config.allow.actions,
                Side::Deny => &a.config.deny.actions,
            };
            assert_eq!(list, &vec!["restore".to_string()], "{side:?}");
        }
    }

    /// on_error (D-158): 確認の画面に「失敗のとき撮る → <path>」を出し、件数の行の撮影の枚数には数えない。
    /// on_error が無ければ出さない
    #[test]
    fn tui_confirm_shows_on_error_shot_without_counting_it() {
        let cfg = Config::parse(&format!("version = 1\n{ENABLED}")).unwrap();
        let policy = crate::policy::Policy::new(vec![
            config::Layer::from_config(&cfg, "C:\\cfg\\config.toml").unwrap(),
        ]);
        let script = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"click","x":10,"y":10}],"on_error":{"screenshot":{"path":"C:\\out\\err.png","window":{"process":"notepad.exe"}}}}"#,
        )
        .unwrap();
        let r = PreflightReport::build(
            Path::new("C:\\scripts\\steps.json"),
            script,
            &policy,
            Some(Rect::new(0, 0, 3840, 2160)),
            vec![],
        );
        assert!(r.runnable(), "{:?}", r.validation.issues);
        assert!(r.validation.on_error.is_some());
        assert_eq!(r.screenshots, 0);
        let lines = confirm_lines(&r).join("\n");
        assert!(
            lines.contains("失敗のとき撮る → C:\\out\\err.png"),
            "{lines}"
        );
        assert!(lines.contains("撮影 0 枚"), "{lines}");
        let mut a = app();
        a.on_preflight(Ok(r));
        let text = draw(&a, 140, 40);
        assert!(has(&text, "失敗のとき撮る"), "{text}");
        assert!(has(&text, "C:\\out\\err.png"), "{text}");
        // on_error が無ければ出さない
        let plain = report(r#"{"type":"click","x":10,"y":10}"#, ENABLED);
        let lines = confirm_lines(&plain).join("\n");
        assert!(!lines.contains("失敗のとき撮る"), "{lines}");
    }

    /// target (D-226): 確認の画面に届く先の行を出す (hwnd があれば添え、process の制御文字は替える)。無ければ出さない
    #[test]
    fn tui_confirm_shows_input_target() {
        let cfg = Config::parse(&format!("version = 1\n{ENABLED}")).unwrap();
        let policy = crate::policy::Policy::new(vec![
            config::Layer::from_config(&cfg, "C:\\cfg\\config.toml").unwrap(),
        ]);
        let build = |target: &str| {
            let script = crate::script::Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"click","x":10,"y":10}}],"target":{target}}}"#
            ))
            .unwrap();
            PreflightReport::build(
                Path::new("C:\\scripts\\steps.json"),
                script,
                &policy,
                Some(Rect::new(0, 0, 3840, 2160)),
                vec![],
            )
        };
        for (target, want) in [
            (
                r#"{"process":"notepad.exe"}"#,
                "入力の届く先: notepad.exe だけ (違えば送らずに 7)",
            ),
            (
                r#"{"process":"notepad.exe","hwnd":32}"#,
                "入力の届く先: notepad.exe, hwnd=0x20 だけ (違えば送らずに 7)",
            ),
            (
                r#"{"process":"a\u001b[2J.exe"}"#,
                "入力の届く先: a\\u{1b}[2J.exe だけ (違えば送らずに 7)",
            ),
        ] {
            let r = build(target);
            assert!(r.runnable(), "{:?}", r.validation.issues);
            let lines = confirm_lines(&r);
            assert!(lines.iter().any(|l| l == want), "{want}: {lines:?}");
        }
        let mut a = app();
        a.on_preflight(Ok(build(r#"{"process":"notepad.exe"}"#)));
        let text = draw(&a, 140, 40);
        assert!(has(&text, "入力の届く先: notepad.exe だけ"), "{text}");
        let plain = report(r#"{"type":"click","x":10,"y":10}"#, ENABLED);
        let lines = confirm_lines(&plain).join("\n");
        assert!(!lines.contains("入力の届く先"), "{lines}");
    }

    /// watch_responding (D-245): 確認の画面に見張る窓としきい値の行を出す。無ければ出さない
    #[test]
    fn tui_confirm_shows_watched_window() {
        let cfg = Config::parse(&format!("version = 1\n{ENABLED}")).unwrap();
        let policy = crate::policy::Policy::new(vec![
            config::Layer::from_config(&cfg, "C:\\cfg\\config.toml").unwrap(),
        ]);
        for (watch, want) in [
            (
                r#"{"process":"notepad.exe"}"#,
                "応答を見張る窓: notepad.exe (しきい値 60 ms)",
            ),
            (
                r#"{"process":"a\u001b[2J.exe","hwnd":32,"threshold_ms":200}"#,
                "応答を見張る窓: a\\u{1b}[2J.exe, hwnd=0x20 (しきい値 200 ms)",
            ),
        ] {
            let script = crate::script::Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"wait","ms":1}}],"watch_responding":{watch}}}"#
            ))
            .unwrap();
            let r = PreflightReport::build(
                Path::new("C:\\scripts\\steps.json"),
                script,
                &policy,
                Some(Rect::new(0, 0, 3840, 2160)),
                vec![],
            );
            assert!(r.runnable(), "{:?}", r.validation.issues);
            let lines = confirm_lines(&r);
            assert!(lines.iter().any(|l| l == want), "{want}: {lines:?}");
        }
        let plain = report(r#"{"type":"wait","ms":1}"#, ENABLED);
        let lines = confirm_lines(&plain).join("\n");
        assert!(!lines.contains("応答を見張る窓"), "{lines}");
    }

    /// watch_responding の結果の行 (D-245): 区間の数 (省いた分を含む) と最長、測れなかった、途中で消えた。
    /// 成功でも失敗でも同じ文で、欄が無ければ出さない
    #[test]
    fn tui_run_result_shows_watch_line() {
        use crate::response_watch::{Gap, WatchOutcome};
        let gap = Gap {
            at_ms: 18,
            duration_ms: 412,
            recovered: true,
        };
        let measured = WatchOutcome {
            watched_ms: 3020,
            probes: 171,
            longest_ms: 412,
            unresponsive: vec![gap],
            omitted: 2,
            lost_at_ms: None,
        };
        let lost = WatchOutcome {
            lost_at_ms: Some(500),
            ..measured.clone()
        };
        for (outcome, want) in [
            (Some(measured), Some("応答しなかった区間 3 件、最長 412 ms")),
            (
                Some(lost),
                Some("応答しなかった区間 3 件、最長 412 ms (途中で窓が消えた)"),
            ),
            (
                Some(WatchOutcome::default()),
                Some("窓の応答は測れなかった"),
            ),
            (None, None),
        ] {
            let done = RunReport {
                executed: 1,
                screenshots: Vec::new(),
                focused: Vec::new(),
                typed_into: Vec::new(),
                closed: Vec::new(),
                waited: Vec::new(),
                found: Vec::new(),
                scrolled: Vec::new(),
                resized: Vec::new(),
                minimized: Vec::new(),
                restored: Vec::new(),
                end_session: Vec::new(),
                background_clicked: Vec::new(),
                flashed: Vec::new(),
                clipboard: Vec::new(),
                elapsed_ms: 3000,
                error_shot: None,
                watch_responding: outcome.map(|outcome| crate::run::WatchReport {
                    hwnd: 0x20,
                    process: "notepad.exe".into(),
                    threshold_ms: 60,
                    outcome,
                }),
            };
            let failed =
                crate::error::AppError::new(crate::error::ErrorKind::ForegroundGuard, "前面が違う")
                    .with_progress(serde_json::to_value(&done).unwrap());
            for result in [Ok(done), Err(failed)] {
                let mut a = app();
                a.on_run_finished(result);
                let Overlay::RunResult { lines, .. } = &a.overlay else {
                    panic!("{:?}", a.overlay);
                };
                let found = lines
                    .iter()
                    .find(|l| l.contains("応答"))
                    .map(String::as_str);
                assert_eq!(found, want, "{lines:?}");
            }
        }
    }

    /// 失敗の結果の画面: error_shot が ok: true なら撮った path、ok: false なら code と message、無ければ出さない (D-158)
    #[test]
    fn tui_run_failure_shows_error_shot_line() {
        let failed = || {
            crate::error::AppError::new(crate::error::ErrorKind::ForegroundGuard, "前面が違う")
                .at(1)
        };
        let taken = failed().with_progress(serde_json::json!({
            "executed": 1,
            "error_shot": {"ok": true, "action_index": 1, "path": "C:\\out\\err.png",
                "x": 0, "y": 0, "width": 4, "height": 3, "scale": 1.0},
        }));
        let refused = failed().with_progress(serde_json::json!({
            "executed": 1,
            "error_shot": {"ok": false, "code": "stopped", "exit_code": 6,
                "message": "マウスが動いた"},
        }));
        let none = failed().with_progress(serde_json::json!({"executed": 1}));
        let shot_lines = |e: &crate::error::AppError| {
            error_lines(e, None)
                .into_iter()
                .filter(|l| l.starts_with("失敗のとき"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shot_lines(&taken),
            vec!["失敗のとき撮った → C:\\out\\err.png".to_string()]
        );
        assert_eq!(
            shot_lines(&refused),
            vec!["失敗のとき撮れなかった: [stopped] マウスが動いた".to_string()]
        );
        assert!(shot_lines(&none).is_empty());
        assert!(shot_lines(&failed()).is_empty());
        // 描画にも出る
        let mut a = app();
        a.on_preflight(Ok(report(
            r#"{"type":"click","x":10,"y":10},{"type":"click","x":20,"y":20}"#,
            ENABLED,
        )));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        a.on_run_finished(Err(taken));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "失敗のとき撮った"), "{text}");
        assert!(has(&text, "C:\\out\\err.png"), "{text}");
    }

    #[test]
    fn tui_run_result_renders_report_and_error_with_hint() {
        let mut a = app();
        a.on_preflight(Ok(report(
            r#"{"type":"click","x":10,"y":10},{"type":"type","text":"hello"}"#,
            ENABLED,
        )));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        a.on_run_finished(Ok(crate::run::RunReport {
            executed: 2,
            screenshots: vec![crate::run::ShotInfo {
                action_index: 1,
                path: "C:\\out\\a.png".into(),
                x: 0,
                y: 0,
                width: 4,
                height: 3,
                scale: 1.0,
                window: None,
                settled: None,
                settle_ms: None,
            }],
            focused: Vec::new(),
            typed_into: Vec::new(),
            closed: Vec::new(),
            waited: Vec::new(),
            found: Vec::new(),
            scrolled: Vec::new(),
            resized: Vec::new(),
            minimized: Vec::new(),
            restored: Vec::new(),
            end_session: Vec::new(),
            background_clicked: Vec::new(),
            flashed: Vec::new(),
            clipboard: Vec::new(),
            elapsed_ms: 1234,
            error_shot: None,
            watch_responding: None,
        }));
        assert!(matches!(a.overlay, Overlay::RunResult { ok: true, .. }));
        let text = draw(&a, 120, 32);
        println!("{text}");
        for needle in ["成功", "2 操作", "1234 ms", "C:\\out\\a.png"] {
            assert!(has(&text, needle), "{needle}\n{text}");
        }
        assert_eq!(a.status_kind, StatusKind::Ok);
        assert_eq!(
            a.update(&press(KeyCode::Char('q'))),
            Effect::None,
            "読み捨てを抜けた打鍵は無視"
        );
        assert!(matches!(a.overlay, Overlay::RunResult { .. }));
        a.update(&press(KeyCode::Esc));
        assert_eq!(a.overlay, Overlay::None);
        // 失敗: 終了コードの名前、失敗した操作の添字と要約、次の手
        a.on_preflight(Ok(report(
            r#"{"type":"click","x":10,"y":10},{"type":"type","text":"hello"}"#,
            ENABLED,
        )));
        a.update(&press(KeyCode::Char('y')));
        a.set_self_window(Some(me()));
        a.tick(RUN_COUNTDOWN_MS);
        a.on_run_finished(Err(crate::error::AppError::new(
            crate::error::ErrorKind::ForegroundGuard,
            "前面が違う",
        )
        .at(1)
        .with_hint("対象を前面にする")));
        let text = draw(&a, 120, 32);
        println!("{text}");
        for needle in [
            "[foreground_guard]",
            "終了コード 7",
            "actions[1]",
            "type",
            "5 文字",
            "前面が違う",
            "対象を前面にする",
        ] {
            assert!(has(&text, needle), "{needle}\n{text}");
        }
        assert_eq!(a.status_kind, StatusKind::Error);
    }

    /// resize の 1 行要約は、論理の指定と枠の指定を添え、物理の中身の指定と見分けられる (D-150)
    #[test]
    fn action_summary_marks_resize_logical_and_frame() {
        use crate::script::ResizeArea;
        let resize = |title: Option<&str>, logical: bool, area: ResizeArea| Action::Resize {
            process: "notepad.exe".to_string(),
            title: title.map(str::to_string),
            width: 1280,
            height: 720,
            logical,
            area,
            hwnd: None,
        };
        assert_eq!(
            action_summary(&resize(None, false, ResizeArea::Client)),
            "resize notepad.exe 1280x720"
        );
        assert_eq!(
            action_summary(&resize(Some("メモ帳"), true, ResizeArea::Client)),
            "resize notepad.exe \"メモ帳\" 1280x720 (logical)"
        );
        assert_eq!(
            action_summary(&resize(None, true, ResizeArea::Frame)),
            "resize notepad.exe 1280x720 (logical) frame"
        );
    }

    /// クリックの 1 行要約に修飾キーを正規の順で + でつないで出す。修飾なしは今の文字列のまま (D-137)
    #[test]
    fn action_summary_shows_click_modifiers() {
        use crate::script::{Button, ClickModifier};
        let click = |modifiers: Vec<ClickModifier>| Action::Click {
            x: 1,
            y: 2,
            button: Button::Left,
            modifiers,
            hold_ms: 0,
        };
        assert_eq!(
            action_summary(&click(vec![ClickModifier::Shift, ClickModifier::Ctrl])),
            "click (1, 2) left ctrl+shift"
        );
        assert_eq!(action_summary(&click(vec![])), "click (1, 2) left");
        assert_eq!(
            action_summary(&Action::DoubleClick {
                x: 3,
                y: 4,
                button: Button::Right,
                modifiers: vec![ClickModifier::Alt],
            }),
            "double_click (3, 4) right alt"
        );
    }

    /// 押して保つ click の 1 行要約は保つ時間を末尾に添える。0 は今の文字列のまま (D-181)
    #[test]
    fn action_summary_shows_click_hold() {
        use crate::script::{Button, ClickModifier};
        let click = |modifiers: Vec<ClickModifier>, hold_ms: u64| Action::Click {
            x: 1,
            y: 2,
            button: Button::Left,
            modifiers,
            hold_ms,
        };
        assert_eq!(action_summary(&click(vec![], 0)), "click (1, 2) left");
        assert_eq!(
            action_summary(&click(vec![], 400)),
            "click (1, 2) left hold=400ms"
        );
        assert_eq!(
            action_summary(&click(vec![ClickModifier::Ctrl], 300)),
            "click (1, 2) left ctrl hold=300ms"
        );
    }

    /// key の 1 行要約は、repeat が 2 以上なら回数を添える。1 なら今の文字列のまま (D-168)
    #[test]
    fn action_summary_shows_key_repeat() {
        let key = |repeat: u32| Action::Key {
            keys: "down".into(),
            repeat,
            interval_ms: 60,
        };
        assert_eq!(action_summary(&key(20)), "key down ×20");
        assert_eq!(action_summary(&key(1)), "key down");
        // 押したまま (D-189) は型の名前で出す
        assert_eq!(
            action_summary(&Action::KeyDown {
                keys: "enter".into()
            }),
            "key_down enter"
        );
        assert_eq!(
            action_summary(&Action::KeyUp {
                keys: "enter".into()
            }),
            "key_up enter"
        );
        // 押下の繰り返し (D-256) の回数は key と同じ添え方
        let key_repeat = |repeat: u32| Action::KeyRepeat {
            keys: "up".into(),
            repeat,
            interval_ms: 60,
        };
        assert_eq!(action_summary(&key_repeat(20)), "key_repeat up ×20");
        assert_eq!(action_summary(&key_repeat(1)), "key_repeat up");
    }

    /// 撮る対象の要約: window と region が両方あれば「プロセス (題名) 矩形」(D-178)。片方だけと省略は今のまま
    #[test]
    fn capture_target_summary_shows_window_and_region_together() {
        use crate::script::{Region, WindowTarget};
        let region = Region {
            x: 10,
            y: 20,
            w: 30,
            h: 40,
        };
        let window = |title: Option<&str>| WindowTarget {
            process: "notepad.exe".to_string(),
            title: title.map(str::to_string),
            hwnd: None,
        };
        assert_eq!(
            capture_target_summary(Some(&region), Some(&window(None))),
            "notepad.exe 10,20,30,40"
        );
        assert_eq!(
            capture_target_summary(Some(&region), Some(&window(Some("メモ")))),
            "notepad.exe \"メモ\" 10,20,30,40"
        );
        assert_eq!(capture_target_summary(Some(&region), None), "10,20,30,40");
        assert_eq!(
            capture_target_summary(None, Some(&window(None))),
            "notepad.exe"
        );
        assert_eq!(capture_target_summary(None, None), "全画面");
    }

    /// 名指しの hwnd (D-180) は、close などの要約と撮影の対象の要約に 16 進で添え、無ければ出さない
    #[test]
    fn summary_shows_hwnd() {
        use crate::script::WindowTarget;
        let close = |hwnd| Action::Close {
            process: "notepad.exe".into(),
            title: "メモ".into(),
            hwnd,
        };
        assert_eq!(
            action_summary(&close(Some(0x30))),
            "close notepad.exe \"メモ\" hwnd=0x30"
        );
        assert_eq!(action_summary(&close(None)), "close notepad.exe \"メモ\"");
        let focus = Action::Focus {
            process: "notepad.exe".into(),
            title: None,
            hwnd: Some(0x30),
        };
        assert_eq!(action_summary(&focus), "focus notepad.exe hwnd=0x30");
        let resize = Action::Resize {
            process: "notepad.exe".into(),
            title: None,
            hwnd: Some(0x30),
            width: 10,
            height: 20,
            logical: false,
            area: crate::script::ResizeArea::Client,
        };
        assert_eq!(
            action_summary(&resize),
            "resize notepad.exe hwnd=0x30 10x20"
        );
        let wait_for = Action::WaitFor {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            hwnd: Some(0x30),
            element: None,
            text: None,
            absent: true,
            foreground: false,
            or_host: false,
            trace: None,
            observe: false,
            timeout_ms: 0,
        };
        assert_eq!(
            action_summary(&wait_for),
            "wait_for notepad.exe \"メモ\" hwnd=0x30 absent"
        );
        let window = |hwnd| WindowTarget {
            process: "notepad.exe".into(),
            title: Some("メモ".into()),
            hwnd,
        };
        assert_eq!(
            capture_target_summary(None, Some(&window(Some(0x30)))),
            "notepad.exe \"メモ\" hwnd=0x30"
        );
        assert_eq!(
            capture_target_summary(None, Some(&window(None))),
            "notepad.exe \"メモ\""
        );
    }

    #[test]
    fn tui_action_summary_covers_every_kind() {
        let s =
            crate::script::Script::from_json(&crate::cli::schema()["example"].to_string()).unwrap();
        for action in &s.actions {
            let line = action_summary(action);
            assert!(line.contains(action.kind().name()), "{line}");
        }
        // example に無い種類 (drag、scroll、double_click、move、close、wait_for、end_session、background_click、flash) も 1 行要約に種類の名前が出る
        let drag = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"drag","from":{"x":1,"y":2},"to":{"x":3,"y":4}},{"type":"scroll","clicks":-2},{"type":"double_click","x":5,"y":6},{"type":"move","x":7,"y":8},{"type":"close","process":"notepad.exe","title":"メモ"},{"type":"wait_for","process":"notepad.exe","title":"メモ","element":{"name":"保存","type":"button"},"text":"保存しました","absent":true},{"type":"wait_for","process":"notepad.exe"},{"type":"end_session","process":"notepad.exe","hwnd":1},{"type":"background_click","process":"notepad.exe","hwnd":1,"x":2,"y":3},{"type":"flash","process":"notepad.exe","count":1}]}"#,
        )
        .unwrap();
        for action in &drag.actions {
            let line = action_summary(action);
            assert!(line.contains(action.kind().name()), "{line}");
        }
        assert!(action_summary(&drag.actions[0]).contains("(1, 2)"));
        assert!(action_summary(&drag.actions[1]).contains("-2"));
        // until つきの scroll (D-255) は、末尾に wait_for と同じ並びの条件
        let until = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"scroll","x":1,"y":2,"clicks":-30,"until":{"process":"notepad.exe","element":{"name":"保存","type":"button"}}},{"type":"scroll","clicks":3,"horizontal":true,"until":{"process":"notepad.exe","title":"メモ","hwnd":48,"element":{"name_exact":"保存"}}}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&until.actions[0]),
            "scroll (1, 2) -30 ノッチ until notepad.exe element=保存/button"
        );
        assert_eq!(
            action_summary(&until.actions[1]),
            "scroll 3 ノッチ (横) until notepad.exe \"メモ\" hwnd=0x30 element=name_exact:\"保存\""
        );
        // wait_for の要約: 題名、要素 (name/type)、文字列、absent の順。None の項目と absent=false は省く
        let full = action_summary(&drag.actions[5]);
        assert_eq!(
            full,
            "wait_for notepad.exe \"メモ\" element=保存/button text=\"保存しました\" absent"
        );
        assert_eq!(action_summary(&drag.actions[6]), "wait_for notepad.exe");
        // 前面の待ち (D-167) は absent の前に foreground
        let fg = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","foreground":true,"absent":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&fg.actions[0]),
            "wait_for notepad.exe foreground absent"
        );
        // 起動した側の前面でも満たす待ち (D-199) は foreground の次に or_host
        let oh = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","foreground":true,"or_host":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&oh.actions[0]),
            "wait_for notepad.exe foreground or_host"
        );
        // 名前の記録 (D-169) は末尾に語の個数だけ
        let tr = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","element":{"name":"完了"},"absent":true,"trace":["生成中","エンジン"]}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&tr.actions[0]),
            "wait_for notepad.exe element=完了 absent trace×2"
        );
        // 時間まで記録するだけの待ち (D-211) は trace の次に observe
        let ob = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","trace":["生成中"],"observe":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&ob.actions[0]),
            "wait_for notepad.exe trace×1 observe"
        );
        // 名前の完全一致 (D-195) は name の次、type の前に name_exact:"…"。name_exact だけでも要約が空にならない
        let exact = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_for","process":"notepad.exe","element":{"name_exact":"取り込み","type":"button"}},{"type":"wait_for","process":"notepad.exe","element":{"name_exact":"取り込み"}},{"type":"wait_for","process":"notepad.exe","element":{"name":"取り","name_exact":"取り込み","type":"button"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&exact.actions[0]),
            "wait_for notepad.exe element=name_exact:\"取り込み\"/button"
        );
        assert_eq!(
            action_summary(&exact.actions[1]),
            "wait_for notepad.exe element=name_exact:\"取り込み\""
        );
        assert_eq!(
            action_summary(&exact.actions[2]),
            "wait_for notepad.exe element=取り/name_exact:\"取り込み\"/button"
        );
        // 画面の待ち (D-081) の要約: 撮る対象 (window、region、全画面) と主な値
        let screen = crate::script::Script::from_json(
            r#"{"version":1,"actions":[{"type":"wait_stable","window":{"process":"app.exe","title":"メモ"},"stable_ms":500},{"type":"wait_change","region":{"x":1,"y":2,"w":30,"h":40},"threshold":0.05},{"type":"wait_stable"}]}"#,
        )
        .unwrap();
        assert_eq!(
            action_summary(&screen.actions[0]),
            "wait_stable app.exe \"メモ\" 500 ms threshold=0"
        );
        assert_eq!(
            action_summary(&screen.actions[1]),
            "wait_change 1,2,30,40 threshold=0.05"
        );
        assert_eq!(
            action_summary(&screen.actions[2]),
            "wait_stable 全画面 300 ms threshold=0"
        );
    }

    #[test]
    fn tui_list_scripts_lists_only_json_files_in_the_directory() {
        let dir = crate::testing::unique_temp_dir("tui-scripts");
        for f in ["b.JSON", "a.json", "c.txt"] {
            std::fs::write(dir.join(f), "{}").unwrap();
        }
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("d.json"), "{}").unwrap();
        let list = list_scripts(&dir).unwrap();
        assert_eq!(
            list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            vec!["a.json", "b.JSON"]
        );
        assert_eq!(list[0].path, dir.join("a.json"));
        assert!(list_scripts(&dir.join("missing")).is_err());
    }

    #[test]
    fn tui_script_picker_renders_in_narrow_mode_and_help_mentions_run() {
        let mut a = app();
        a.set_scripts(Ok(scripts()));
        a.update(&press(KeyCode::Char('r')));
        let text = draw(&a, 60, 24);
        println!("{text}");
        assert!(has(&text, "操作列を実行") && has(&text, "a.json"), "{text}");
        let a = app();
        let text = draw(&a, 120, 32);
        assert!(has(&text, "r 実行"), "{text}");
        let mut a = app();
        a.update(&press(KeyCode::Char('?')));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "操作列の実行"), "{text}");
    }

    #[test]
    fn tui_load_broken_file_offers_recovery_and_saves_with_backup() {
        let dir = crate::testing::unique_temp_dir("tui-broken");
        let f = dir.join("config.toml");
        std::fs::write(&f, "version = 1\n[general\n").unwrap();
        let mut a = App::load(Target {
            path: f.clone(),
            layer: EditLayer::DefaultFloor,
        });
        assert!(a.replace_broken);
        assert!(a.status.contains(".bak"), "{}", a.status);
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::Save);
        assert_eq!(apply_save(&mut a, Effect::Save), None);
        assert_eq!(a.status_kind, StatusKind::Ok, "{}", a.status);
        // 置き換えた設定は雛形 (D-117) の値で、雛形の deny.processes が残る
        let loaded = Config::load(&f).unwrap();
        assert_eq!(loaded, Config::parse(config::TEMPLATE).unwrap());
        assert!(
            loaded.deny.processes.iter().any(|p| p == "cmd.exe"),
            "{:?}",
            loaded.deny.processes
        );
        let broken: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.broken-")
            })
            .collect();
        assert_eq!(broken.len(), 1);
        assert_eq!(
            std::fs::read_to_string(broken[0].path()).unwrap(),
            "version = 1\n[general\n"
        );
    }

    /// 一時ディレクトリの中の、まだ無い設定ファイル
    fn missing_target(tag: &str) -> Target {
        let dir = crate::testing::unique_temp_dir(tag);
        Target {
            path: dir.join("config.toml"),
            layer: EditLayer::DefaultFloor,
        }
    }

    /// 新規は雛形 (D-117) の値で開き、基準は既定のまま。開いた時点で未保存で、s で雛形の値のファイルを作る
    #[test]
    fn tui_load_missing_file_opens_template_and_creates_it() {
        let t = missing_target("tui-new");
        let f = t.path.clone();
        assert!(!f.exists());
        let mut a = App::load(t);
        assert!(a.status.contains("s で作成する"), "{}", a.status);
        assert_eq!(a.config, template_config());
        assert!(!a.config.deny.processes.is_empty());
        assert_eq!(a.saved, Config::default());
        assert!(a.dirty());
        assert!(widening_changes(&a.saved, &a.config).is_empty());
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::Save);
        assert_eq!(apply_save(&mut a, Effect::Save), None);
        assert_eq!(a.status_kind, StatusKind::Ok, "{}", a.status);
        assert_eq!(Config::load(&f).unwrap(), template_config());
        assert!(!a.dirty());
    }

    /// 新規ですぐ終了すると確認が出る (雛形の deny を黙って捨てない)。u で既定に戻ると未保存が消える
    #[test]
    fn tui_new_file_quit_asks_and_undo_returns_to_default() {
        let mut a = App::load(missing_target("tui-new-quit"));
        assert_eq!(a.update(&press(KeyCode::Char('q'))), Effect::None);
        assert_eq!(a.overlay, Overlay::QuitDialog);
        a.update(&press(KeyCode::Esc));
        assert_eq!(a.overlay, Overlay::None);
        a.update(&press(KeyCode::Char('u')));
        assert_eq!(a.config, Config::default());
        assert!(!a.dirty());
    }

    /// 新規は開いた時点で右のペインに雛形の deny.processes が見え、題名の行に未保存が出る。
    /// 題名の行は折り返さないので、target/ の下の短い相対パスで開く (D-010。保存しないので何も作らない)
    #[test]
    fn tui_new_file_draws_template_deny_and_unsaved() {
        let path = PathBuf::from("target/test-tmp/no-such/config.toml");
        assert!(!path.exists());
        let mut a = App::load(Target {
            path,
            layer: EditLayer::DefaultFloor,
        });
        select(&mut a, Field::List(Side::Deny, ListKind::Processes));
        let text = draw(&a, 120, 32);
        assert!(has(&text, "cmd.exe"), "{text}");
        assert!(has(&text, "未保存"), "{text}");
    }

    /// 最初の保存の前に雛形の deny を消しても、許可を広げる確認には出さない (基準の既定より deny は減らない)
    #[test]
    fn tui_new_file_removing_template_deny_saves_without_widening_confirm() {
        let mut a = App::load(missing_target("tui-new-remove"));
        a.config.deny.processes.retain(|p| p != "cmd.exe");
        assert!(!a.config.deny.processes.iter().any(|p| p == "cmd.exe"));
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::Save);
        assert!(
            !matches!(a.overlay, Overlay::Confirm { .. }),
            "{:?}",
            a.overlay
        );
    }

    /// 拒否の rule (D-079) に入る設定のキーは、どれも TUI で項目を選んだとき、右の枠の先頭に灰色で出るキーにある。
    /// 設定のキーでない builtin と save_path は、その一覧に入れない
    #[test]
    fn config_rules_are_tui_field_keys() {
        let keys: Vec<String> = fields().into_iter().map(Field::key).collect();
        for rule in crate::policy::CONFIG_RULES {
            assert!(keys.iter().any(|k| k == rule), "{rule} が TUI の項目に無い");
        }
        for fixed in [crate::policy::RULE_BUILTIN, crate::policy::RULE_SAVE_PATH] {
            assert!(!crate::policy::CONFIG_RULES.contains(&fixed), "{fixed}");
            assert!(!keys.iter().any(|k| k == fixed), "{fixed}");
        }
    }

    /// 床の fix に添える表示名 (`policy::tui_label`) は、そのキーの項目の左の一覧での場所と一字一句同じ (D-080)
    #[test]
    fn config_rules_tui_labels_match_field_locations() {
        for rule in crate::policy::CONFIG_RULES {
            let f = fields()
                .into_iter()
                .find(|f| f.key() == rule)
                .unwrap_or_else(|| panic!("{rule} が TUI の項目に無い"));
            assert_eq!(
                Some(f.location().as_str()),
                crate::policy::tui_label(rule),
                "{rule}"
            );
        }
    }

    // -----------------------------------------------------------------------
    // 入力の錠 (D-147)
    // -----------------------------------------------------------------------

    /// 錠のモックと、その呼び出しを数える World
    fn mock_lock(
        busy: usize,
        err: Option<crate::device::BackendError>,
    ) -> (
        crate::testing::MockInputLock,
        std::rc::Rc<std::cell::RefCell<crate::testing::World>>,
    ) {
        let mut w = crate::testing::World::new();
        w.lock_busy = busy;
        w.lock_err = err;
        let w = w.shared();
        (crate::testing::MockInputLock(w.clone()), w)
    }

    const LOAD_NOTICE: &str = "読めない: 1 行目 / 雛形の値で表示中";

    /// 錠を待つ間は、Ctrl+C 以外のキー (保存、追加、確定、終了) が何も起こさない
    #[test]
    fn lock_waiting_discards_keys_except_ctrl_c() {
        let mut a = app();
        a.begin_lock_wait();
        let config = a.config.clone();
        for code in [
            KeyCode::Char('s'),
            KeyCode::Char('a'),
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Char('q'),
        ] {
            assert_eq!(a.update(&press(code)), Effect::None, "{code:?}");
            assert_eq!(a.config, config, "{code:?}");
            assert_eq!(a.overlay, Overlay::None, "{code:?}");
        }
        // 繰り返しの Ctrl+C は押下ではないので捨てる (通すのは Press だけ)
        let repeat_ctrl_c = Event::Key(KeyEvent::new_with_kind_and_state(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
            KeyEventKind::Repeat,
            KeyEventState::NONE,
        ));
        assert_eq!(a.update(&repeat_ctrl_c), Effect::None);
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.update(&ctrl('c')), Effect::Quit);
    }

    /// 錠を待つ間は、未保存の変更があっても保存の経路 (s、Ctrl+S) が通らない (攻撃そのものの経路)
    #[test]
    fn lock_waiting_blocks_save_paths() {
        let mut a = dirty_app();
        a.begin_lock_wait();
        let config = a.config.clone();
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::None);
        assert_eq!(a.overlay, Overlay::None, "保存の確認に進まない");
        assert_eq!(a.update(&ctrl('s')), Effect::None);
        assert_eq!(a.overlay, Overlay::None, "保存の確認に進まない");
        assert_eq!(a.config, config);
        assert!(a.dirty());
    }

    /// 錠を待つ間の Ctrl+C: 未保存なら終了の確認に回り、確認の画面の s と y も捨て、もう一度の Ctrl+C で終了する。
    /// 待ちの知らせは確認の画面を出しても残る
    #[test]
    fn lock_waiting_ctrl_c_with_unsaved_changes_asks_first() {
        let mut a = dirty_app();
        a.begin_lock_wait();
        let (mut lock, _w) = mock_lock(usize::MAX, None);
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert!(a.status.starts_with(LOCK_WAIT_MSG), "{}", a.status);
        assert_eq!(a.update(&ctrl('c')), Effect::None);
        assert_eq!(a.overlay, Overlay::QuitDialog);
        assert!(a.status.starts_with(LOCK_WAIT_MSG), "{}", a.status);
        assert_eq!(a.status_kind, StatusKind::Warn);
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::None);
        assert_eq!(a.overlay, Overlay::QuitDialog);
        assert_eq!(a.update(&press(KeyCode::Char('y'))), Effect::None);
        assert_eq!(a.overlay, Overlay::QuitDialog);
        assert!(a.status.starts_with(LOCK_WAIT_MSG), "{}", a.status);
        assert_eq!(a.update(&ctrl('c')), Effect::Quit);
    }

    /// 時間つきで待つのは、錠を待つ間 (とカウントダウンの間) だけ
    #[test]
    fn wants_tick_while_lock_waiting() {
        let mut a = app();
        assert!(!a.wants_tick());
        a.begin_lock_wait();
        assert!(a.wants_tick());
        let (mut lock, _w) = mock_lock(0, None);
        assert!(hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.lock, LockState::Held);
        assert!(!a.wants_tick());
    }

    /// 待っている → 取れた の移り目でだけ真。持ったままの周回では試みもしない
    #[test]
    fn hold_input_lock_transitions_once() {
        let mut a = app();
        a.begin_lock_wait();
        let (mut lock, w) = mock_lock(2, None);
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.lock, LockState::Waiting);
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.lock, LockState::Waiting);
        assert!(hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.lock, LockState::Held);
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert_eq!(w.borrow().lock_try_calls, 3);
    }

    /// 錠を開けないときは編集を許し、警告を出し続ける (本人の決定)。以後は試みない
    #[test]
    fn hold_input_lock_error_allows_editing_with_warning() {
        let mut a = app();
        a.begin_lock_wait();
        let (mut lock, w) = mock_lock(0, Some(crate::device::BackendError::Os("x".into())));
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert!(
            matches!(a.lock, LockState::Unavailable { .. }),
            "{:?}",
            a.lock
        );
        assert!(a.status.starts_with(LOCK_UNAVAILABLE_MSG), "{}", a.status);
        assert!(a.status.contains('x'), "{}", a.status);
        assert_eq!(a.status_kind, StatusKind::Warn);
        // 編集が効く
        select(&mut a, Field::MaxActions);
        a.update(&press(KeyCode::Enter));
        type_str(&mut a, "25");
        a.update(&press(KeyCode::Enter));
        assert_eq!(a.config.limits.max_actions, 25);
        assert!(a.dirty());
        // 次のキーで一時のメッセージを消しても、警告に戻る
        a.update(&press(KeyCode::Down));
        assert!(a.status.starts_with(LOCK_UNAVAILABLE_MSG), "{}", a.status);
        assert_eq!(a.status_kind, StatusKind::Warn);
        assert_eq!(a.update(&press(KeyCode::Char('s'))), Effect::Save);
        // 取り直さない
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert_eq!(w.borrow().lock_try_calls, 1);
    }

    /// 錠を開けないときの警告は、読み込みの知らせを消さずに後ろへ足す。待ちを経てからでも、元の知らせを含む
    #[test]
    fn hold_input_lock_error_keeps_load_notice() {
        let err = || Some(crate::device::BackendError::Os("x".into()));
        // すぐ Err
        let mut a = app();
        a.set_status(StatusKind::Warn, LOAD_NOTICE);
        a.begin_lock_wait();
        let (mut lock, _w) = mock_lock(0, err());
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert!(a.status.contains(LOAD_NOTICE), "{}", a.status);
        assert!(a.status.contains(LOCK_UNAVAILABLE_MSG), "{}", a.status);
        a.update(&press(KeyCode::Down));
        assert!(a.status.contains(LOAD_NOTICE), "{}", a.status);
        assert!(a.status.contains(LOCK_UNAVAILABLE_MSG), "{}", a.status);
        // 1 回待ってから Err
        let mut b = app();
        b.set_status(StatusKind::Warn, LOAD_NOTICE);
        b.begin_lock_wait();
        let (mut lock, w) = mock_lock(1, None);
        assert!(!hold_input_lock(&mut b, &mut lock));
        assert!(b.status.starts_with(LOCK_WAIT_MSG), "{}", b.status);
        w.borrow_mut().lock_err = err();
        assert!(!hold_input_lock(&mut b, &mut lock));
        assert!(b.status.contains(LOAD_NOTICE), "{}", b.status);
        assert!(b.status.contains(LOCK_UNAVAILABLE_MSG), "{}", b.status);
        assert!(!b.status.contains(LOCK_WAIT_MSG), "{}", b.status);
    }

    /// 錠がすぐ取れる普通の起動では、読み込みの知らせを消さない
    #[test]
    fn hold_input_lock_keeps_load_notice_when_free() {
        let mut a = app();
        a.set_status(StatusKind::Warn, LOAD_NOTICE);
        a.begin_lock_wait();
        let (mut lock, _w) = mock_lock(0, None);
        assert!(hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.status, LOAD_NOTICE);
        assert_eq!(a.status_kind, StatusKind::Warn);
    }

    /// 待った後に取れたら、待ちの知らせを元の知らせに戻す
    #[test]
    fn hold_input_lock_restores_notice_after_wait() {
        let mut a = app();
        a.set_status(StatusKind::Warn, LOAD_NOTICE);
        a.begin_lock_wait();
        let (mut lock, _w) = mock_lock(2, None);
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.status, LOCK_WAIT_MSG);
        assert!(!hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.status, LOCK_WAIT_MSG);
        assert!(hold_input_lock(&mut a, &mut lock));
        assert_eq!(a.status, LOAD_NOTICE);
        assert_eq!(a.status_kind, StatusKind::Warn);
    }

    /// 待ちの知らせがメッセージの行に描かれる
    #[test]
    fn render_shows_lock_wait_message() {
        let mut a = app();
        a.begin_lock_wait();
        let (mut lock, _w) = mock_lock(usize::MAX, None);
        assert!(!hold_input_lock(&mut a, &mut lock));
        let text = draw(&a, 200, 40);
        assert!(has(&text, "別の ai-cu が画面を操作中"), "{text}");
    }

    // -----------------------------------------------------------------------
    // 保存の前の読み直しと上書きの確認 (D-213)
    // -----------------------------------------------------------------------

    /// 保存の Effect を、端末での実行と同じ `apply_effect` で実際のファイルに行う
    fn apply_save(a: &mut App, effect: Effect) -> Option<i32> {
        let mut runner = RecordingRunner {
            report: report(r#"{"type":"click","x":10,"y":10}"#, ENABLED),
            foreground: None,
            calls: Vec::new(),
            ran: Vec::new(),
        };
        apply_effect(a, &effect, &mut runner)
    }

    /// `text` を書いたファイルを TUI で開いたもの
    fn open_file(tag: &str, text: &str) -> (App, PathBuf) {
        let t = missing_target(tag);
        let f = t.path.clone();
        std::fs::write(&f, text).unwrap();
        (App::load(t), f)
    }

    /// 上書きの確認の行 (その画面でなければ落とす)
    fn overwrite_dialog(a: &App) -> String {
        match &a.overlay {
            Overlay::Confirm {
                title,
                lines,
                pending: Pending::Overwrite { .. },
            } => {
                assert_eq!(title, "保存の確認: ファイルが変わっている");
                lines.join("\n")
            }
            other => panic!("上書きの確認でない: {other:?} / {}", a.status),
        }
    }

    const ON_DISK: &str =
        "version = 1\n[general]\ninput_enabled = true\n[deny]\nprocesses = [\"cmd.exe\"]\n";

    fn read(f: &Path) -> String {
        std::fs::read_to_string(f).unwrap()
    }

    /// 開いた後に消えたら、作り直す前に、許可が戻ることを見せて確認する。フォルダに替わったら確認でなく失敗
    #[test]
    fn tui_save_treats_missing_file_as_changed() {
        let (mut a, f) = open_file("tui-vanished", ON_DISK);
        a.config.limits.max_actions = 5;
        std::fs::remove_file(&f).unwrap();
        let effect = a.update(&press(KeyCode::Char('s')));
        assert_eq!(effect, Effect::Save);
        assert_eq!(apply_save(&mut a, effect), None);
        let text = overwrite_dialog(&a);
        assert!(text.contains("今はファイルが無い"), "{text}");
        assert!(text.contains("⚠ 実入力を有効にする"), "{text}");
        assert!(!text.contains(".bak"), "{text}");
        assert!(!f.exists());
        // 確認の間に同じパスがフォルダに替わった
        std::fs::create_dir(&f).unwrap();
        let effect = a.update(&press(KeyCode::Char('y')));
        assert_eq!(apply_save(&mut a, effect), None);
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.status_kind, StatusKind::Error);
        assert!(a.status.starts_with("保存できない"), "{}", a.status);
        assert!(a.dirty());
    }

    /// 開いたとき読めなかった設定を人が直したら、黙って雛形に置き換えない。`y` なら直した中身に差分編集する
    #[test]
    fn tui_save_does_not_replace_repaired_file_silently() {
        let (mut a, f) = open_file("tui-repaired", "version = 1\n[general\n");
        assert!(a.replace_broken);
        let repaired = "# 直した人のコメント\nversion = 1\n[deny]\nkeys = [\"ctrl+w\"]\n";
        std::fs::write(&f, repaired).unwrap();
        let effect = a.update(&press(KeyCode::Char('s')));
        assert_eq!(apply_save(&mut a, effect), None);
        overwrite_dialog(&a);
        assert_eq!(read(&f), repaired);
        let effect = a.update(&press(KeyCode::Char('y')));
        assert_eq!(apply_save(&mut a, effect), None);
        assert!(read(&f).contains("# 直した人のコメント"), "{}", read(&f));
        assert_eq!(Config::load(&f).unwrap(), a.config);
        assert_eq!(read(&f.with_file_name("config.toml.bak")), repaired);
        assert!(!a.dirty());
    }

    #[test]
    fn tui_save_conflict_asks_and_y_overwrites() {
        let (mut a, f) = open_file("tui-conflict", ON_DISK);
        let path = f.display().to_string();
        a.config.limits.max_actions = 5;
        let outside = ON_DISK.replace("\"cmd.exe\"", "\"cmd.exe\", \"secret.exe\"");
        std::fs::write(&f, &outside).unwrap();
        let save = |a: &mut App, key: char| {
            let effect = a.update(&press(KeyCode::Char(key)));
            assert_eq!(effect, Effect::Save);
            assert_eq!(apply_save(a, effect), None);
        };
        save(&mut a, 's');
        assert_eq!(a.status_kind, StatusKind::Warn);
        assert!(a.status.starts_with("まだ保存していない"), "{}", a.status);
        let text = overwrite_dialog(&a);
        let deny = Field::List(Side::Deny, ListKind::Processes).location();
        for want in [
            path.as_str(),
            deny.as_str(),
            Field::MaxActions.location().as_str(),
            "⚠ 拒否リストの",
            "secret.exe",
            "(今のファイルは .bak に残る)",
        ] {
            assert!(text.contains(want), "{want}: {text}");
        }
        let drawn = draw(&a, 120, 32);
        println!("{drawn}");
        assert!(
            has(&drawn, "ファイルが変わっている") && has(&drawn, "secret.exe"),
            "{drawn}"
        );
        // 取りやめ: ファイルは外の中身のまま、未保存のまま
        assert_eq!(a.update(&press(KeyCode::Char('n'))), Effect::None);
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(read(&f), outside);
        assert!(a.dirty());
        // また保存すると、また確認
        save(&mut a, 's');
        overwrite_dialog(&a);
        // 確認の間にまた変わったら、上書きせずにまた確認
        let again = outside.replace("secret.exe", "other.exe");
        std::fs::write(&f, &again).unwrap();
        save(&mut a, 'y');
        let text = overwrite_dialog(&a);
        assert!(text.contains("other.exe"), "{text}");
        assert_eq!(read(&f), again);
        save(&mut a, 'y');
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.status_kind, StatusKind::Ok, "{}", a.status);
        assert!(!a.dirty());
        assert_eq!(Config::load(&f).unwrap(), a.config);
        assert_eq!(read(&f.with_file_name("config.toml.bak")), again);
        // 保存の後は、書いた中身が基準になる
        a.config.limits.max_actions = 4;
        save(&mut a, 's');
        assert_eq!(a.status_kind, StatusKind::Ok, "{}", a.status);
    }

    #[test]
    fn tui_save_and_quit_conflict_stays_open_then_quits() {
        let (mut a, f) = open_file("tui-conflict-quit", ON_DISK);
        a.config.limits.max_actions = 5;
        std::fs::write(&f, ON_DISK.replace("cmd.exe", "secret.exe")).unwrap();
        a.update(&press(KeyCode::Char('q')));
        let effect = a.update(&press(KeyCode::Char('s')));
        assert_eq!(effect, Effect::SaveAndQuit);
        assert_eq!(apply_save(&mut a, effect), None);
        overwrite_dialog(&a);
        let effect = a.update(&press(KeyCode::Char('y')));
        assert_eq!(effect, Effect::SaveAndQuit);
        assert_eq!(apply_save(&mut a, effect), Some(0));
        assert_eq!(Config::load(&f).unwrap(), a.config);
    }

    /// 外で読めない中身に変わったときも、確認の後なら雛形から書き直し、元を別の名前に残す
    #[test]
    fn tui_save_conflict_with_broken_file_replaces_on_y() {
        for (tag, outside, reason) in [
            (
                "tui-conflict-toml",
                "version = 1\n[general\n",
                "TOML として読めない",
            ),
            (
                "tui-conflict-key",
                "version = 1\nalow = 1\n",
                "設定の書式が不正",
            ),
        ] {
            let (mut a, f) = open_file(tag, ON_DISK);
            a.config.limits.max_actions = 5;
            std::fs::write(&f, outside).unwrap();
            let effect = a.update(&press(KeyCode::Char('s')));
            assert_eq!(apply_save(&mut a, effect), None);
            let text = overwrite_dialog(&a);
            for want in [reason, ".broken-", "⚠ 実入力を有効にする"] {
                assert!(text.contains(want), "{want}: {text}");
            }
            assert_eq!(read(&f), outside);
            let effect = a.update(&press(KeyCode::Char('y')));
            assert_eq!(apply_save(&mut a, effect), None);
            assert_eq!(a.status_kind, StatusKind::Ok, "{}", a.status);
            assert_eq!(Config::load(&f).unwrap(), a.config);
            let broken: Vec<PathBuf> = std::fs::read_dir(f.parent().unwrap())
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.display().to_string().contains("config.toml.broken-"))
                .collect();
            assert_eq!(broken.len(), 1, "{broken:?}");
            assert_eq!(read(&broken[0]), outside);
        }
    }

    /// find (D-254) の 1 行要約は `find` で始まり、書いた欄だけを出す。既定の limit と、欄の無い element は省く
    #[test]
    fn tui_action_summary_shows_find_fields() {
        let line = |extra: &str| {
            let s = crate::script::Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"find","process":"notepad.exe"{extra}}}]}}"#
            ))
            .unwrap();
            action_summary(&s.actions[0])
        };
        assert_eq!(line(""), "find notepad.exe");
        assert_eq!(line(r#","element":{},"limit":50"#), "find notepad.exe");
        assert_eq!(
            line(
                r#","title":"メモ","hwnd":48,"element":{"name":"保","name_exact":"保存","type":"button","automation_id":"101","focused":true},"limit":20"#
            ),
            "find notepad.exe \"メモ\" hwnd=0x30 element=保/name_exact:\"保存\"/button/automation_id:\"101\"/focused limit=20"
        );
        assert_eq!(
            line(r#","element":{"focused":true}"#),
            "find notepad.exe element=focused"
        );
    }

    /// find だけの操作列の確認の画面は、入力が無いことと、要素を読むことを言う (D-254)
    #[test]
    fn tui_confirm_of_find_only_script_says_elements_are_read() {
        let r = report(r#"{"type":"find","process":"notepad.exe"}"#, ENABLED);
        assert!(r.runnable());
        assert_eq!((r.first_batch, r.batches, r.screenshots), (None, 0, 0));
        let lines = confirm_lines(&r).join("\n");
        assert!(
            lines.contains("入力のバッチは無い (待ち、撮影、要素の読み取りだけ)"),
            "{lines}"
        );
    }
}
