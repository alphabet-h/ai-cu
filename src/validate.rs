//! 実行前の検証 (`validate` サブコマンド、`--dry-run`、実行の冒頭で共通)。装置には触れない。

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::device::InputEvent;
use crate::error::ErrorKind;
use crate::geometry::{Point, Rect};
use crate::image;
use crate::keys::{Key, KeyCombo, Modifier};
use crate::plan::{self, Step, Target};
use crate::policy::{Policy, RULE_SAVE_PATH};
use crate::script::{
    Action, ActionKind, INLINE_PATH, MAX_HELD_KEYS, Region, Script, WindowTarget, shape_issue,
};

/// 待ちの合計に足す、実行の余裕 (送信、ガードの確認、撮影の時間)
pub const DEADLINE_MARGIN_MS: u64 = 1000;

/// 待ちの合計の上限: `limits.max_duration_ms` から実行の余裕を引いた値 (D-210)。検証の hint と `ai-cu schema` が使う
pub fn wait_cap_ms(max_duration_ms: u64) -> u64 {
    max_duration_ms.saturating_sub(DEADLINE_MARGIN_MS)
}

/// 待ちの上限で断ったときの次の手 (D-210): 縮める量と待ちの合計の上限。`max_duration_ms` は判定と同じ、
/// 合成した上限 (`Policy::max_duration_ms`) を渡す。`BUILTIN_HINT` と同じく、呼ばれ方 (CLI / MCP) に依らない文にする
fn duration_hint(total_sleep_ms: u64, max_duration_ms: u64) -> String {
    let cap = wait_cap_ms(max_duration_ms);
    let over = total_sleep_ms.saturating_sub(cap);
    format!(
        "待ちの合計の上限による拒否。縮められる待ち (timeout_ms、wait の ms、key の interval_ms など) を合わせて {over} ms 以上縮め、待ちの合計を {cap} ms 以下にすれば、設定を変えずに通る ({cap} は limits.max_duration_ms の {max_duration_ms} から実行の余裕 {DEADLINE_MARGIN_MS} を引いた値)。focus や close などの決まった待ちは縮められない。縮められないか、縮めると用が足りないときだけ、error.fix があれば、その文をそのまま人間に伝える (設定は自分で書き換えない)"
    )
}

/// 設定に関係なく効く保存先の規則 (形と既存ファイル) の断りに付ける次の手 (D-075)。
/// `BUILTIN_HINT` と同じく、呼ばれ方 (CLI / MCP) に依らない文にする
pub const SAVE_PATH_HINT: &str = "保存先の規則 (.png のファイル、PNG でない既存ファイルを上書きしない) は設定では緩められない。人間に頼まず path を直す";

/// 撮影の保存先を断った理由 (D-075)。`rule` は設定では緩められない規則 (形と既存ファイル) なら
/// `RULE_SAVE_PATH`、`capture.save_dirs` の外れならそのキー。`fix` は人間向けの直し方 (D-079)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRefusal {
    pub message: String,
    pub rule: &'static str,
    pub fix: Option<String>,
}

impl SaveRefusal {
    /// 設定で緩められない規則なら `SAVE_PATH_HINT`。save_dirs の外れは None (終了コード 4 の既定の次の手)
    pub fn hint(&self) -> Option<&'static str> {
        (self.rule == RULE_SAVE_PATH).then_some(SAVE_PATH_HINT)
    }
}

/// 撮影の保存先の判定 (D-075)。操作列の検証と `shot` (CLI と MCP) が共有する。`INLINE_PATH` は判定しない。
/// 順に、パスの形 → `cwd` に足して字面で畳む → `capture.save_dirs` → 既にあるものが PNG か
pub fn check_save_target(policy: &Policy, path: &str, cwd: &Path) -> Result<(), SaveRefusal> {
    if path == INLINE_PATH {
        return Ok(());
    }
    let fixed = |message: String| SaveRefusal {
        message,
        rule: RULE_SAVE_PATH,
        fix: None,
    };
    image::check_save_path_shape(path).map_err(fixed)?;
    let abs = image::normalize_save_path(path, cwd);
    policy.check_save_dir(&abs).map_err(|d| SaveRefusal {
        message: d.message,
        // 設定のキーは policy.rs の check_save_dir だけが書く (Policy::denied は rule を必ず持つ)
        rule: d.rule.expect("Policy::denied は rule を持つ"),
        fix: d.fix,
    })?;
    image::check_overwritable(&abs).map_err(fixed)
}

/// 相対の保存先を足す作業ディレクトリ。読めなければ空 (相対のまま。絶対の save_dirs からは外れて断られる = 安全側)
pub(crate) fn current_dir_or_empty() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// 操作列の何番目か。操作列全体の問題なら None
    pub action_index: Option<usize>,
    /// `invalid_script` (形の誤り) か `policy_denied` (設定による拒否)
    pub code: &'static str,
    pub message: String,
    /// 状況に合わせた次の手 (組み込みの拒否、待ちの上限など)。無ければ終了コードの既定
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// 設定による拒否の、当たった設定のキー (`policy::CONFIG_RULES` のどれか、`builtin`、`save_path`。D-079)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<&'static str>,
    /// 人間向けの直し方の 1 文 (D-079)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl Issue {
    fn shape(i: Option<usize>, m: impl Into<String>) -> Self {
        Issue {
            action_index: i,
            code: ErrorKind::InvalidScript.code(),
            message: m.into(),
            hint: None,
            rule: None,
            fix: None,
        }
    }

    fn policy(i: Option<usize>, m: impl Into<String>) -> Self {
        Issue {
            action_index: i,
            code: ErrorKind::PolicyDenied.code(),
            message: m.into(),
            hint: None,
            rule: None,
            fix: None,
        }
    }

    /// 拒否の理由から作り、rule と fix を写す (D-079)。組み込みの拒否なら、その旨の次の手を付ける
    fn denied(i: Option<usize>, d: crate::policy::Denied) -> Self {
        let builtin = d.is_builtin();
        let mut issue = Issue::policy(i, d.message);
        issue.rule = d.rule;
        issue.fix = d.fix;
        if builtin {
            issue.hint = Some(crate::policy::BUILTIN_HINT.to_string());
        }
        issue
    }
}

/// 1 つの操作が送るキーの回数 (D-168、D-256)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySends {
    /// 操作列の型の名前 (`Action::type_name`)
    pub name: &'static str,
    /// `key` と `key_repeat` なら `repeat`、それ以外は 0
    pub repeat: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Validation {
    pub issues: Vec<Issue>,
    /// 各操作の手順 (ドライランの出力に使う)。形の誤りがある操作は空
    #[serde(skip)]
    pub plans: Vec<Vec<Step>>,
    /// 各操作の名前とキーの回数 (D-168、D-256)。`plans` と同じ長さ。失敗の進み具合の `keys_sent` を出すかと、残りの操作に
    /// `key_repeat` があるかを、実行器が引く (添字で直に引かず `get`)
    #[serde(skip)]
    pub key_repeats: Vec<KeySends>,
    /// 失敗のとき撮る 1 枚の計画 (D-158。`Step::Capture`)。on_error が無いか形の誤りなら None
    #[serde(skip)]
    pub on_error: Option<Step>,
}

impl Validation {
    pub fn ok(&self) -> bool {
        self.issues.is_empty()
    }

    /// 問題の種類から、終了コードの種類を決める。形の誤りを優先する。
    pub fn error_kind(&self) -> Option<ErrorKind> {
        if self
            .issues
            .iter()
            .any(|i| i.code == ErrorKind::InvalidScript.code())
        {
            Some(ErrorKind::InvalidScript)
        } else if self.issues.is_empty() {
            None
        } else {
            Some(ErrorKind::PolicyDenied)
        }
    }

    /// 終了コードの種類 (`error_kind`) を決めた最初の問題 (問題が無ければ None)。添字、次の手、
    /// rule と fix を写す元で、`run::first_issue_error` と TUI の事前検査が共有する (D-079)
    pub fn first_issue(&self) -> Option<&Issue> {
        let kind = self.error_kind()?;
        self.issues.iter().find(|i| i.code == kind.code())
    }
}

/// 操作列を検証する。`screen` を渡すと、座標が仮想デスクトップの中にあるかも確かめる。
pub fn validate(script: &Script, policy: &Policy, screen: Option<Rect>) -> Validation {
    let mut issues = Vec::new();
    let mut plans = Vec::new();
    let mut key_repeats = Vec::new();
    if let Err(d) = policy.check_action_count(script.actions.len()) {
        issues.push(Issue::denied(None, d));
    }
    let mut total_sleep: u64 = 0;
    let cwd = current_dir_or_empty();
    for (i, action) in script.actions.iter().enumerate() {
        // plans と同じく、形の誤りの枝でも積んで長さをそろえる
        key_repeats.push(KeySends {
            name: action.type_name(),
            repeat: match action {
                Action::Key { repeat, .. } | Action::KeyRepeat { repeat, .. } => *repeat,
                _ => 0,
            },
        });
        let Some(mut steps) = check_one(i, action, policy, screen, &cwd, &mut issues) else {
            plans.push(Vec::new());
            continue;
        };
        steps.extend(plan::settle_before_next(action, script.actions.get(i + 1)));
        total_sleep = total_sleep.saturating_add(plan::time_budget_ms(&steps));
        plans.push(steps);
    }
    // 押したまま (key_down / key_repeat / key_up) の対と、押したままの間に送れない操作 (D-189)。操作列を通しで 1 回見る
    // 操作ごとの問題は添字の順に積んである。押したままの問題も添字の位置に差し込み、最初の問題 (first_issue) が
    // 操作列の前の側を指すようにする (D-189)
    let mut holds = Vec::new();
    check_key_holds(&script.actions, &plans, &mut holds);
    for issue in holds {
        let at = issue.action_index.map_or(issues.len(), |k| {
            issues
                .iter()
                .position(|i| i.action_index.is_some_and(|j| j > k))
                .unwrap_or(issues.len())
        });
        issues.insert(at, issue);
    }
    check_target(script, policy, &mut issues);
    check_watch(script, policy, &mut issues);
    // 失敗のとき撮る 1 枚 (D-158): 同じ 1 操作の検査に screenshot として通す。誤りは操作列全体の誤り
    // (action_index なし) にし、文の頭に ON_ERROR_PREFIX を付ける。次の操作は無いので settle_before_next は呼ばない
    let mut on_error = None;
    if let Some(oe) = &script.on_error {
        let action = oe.screenshot.to_action();
        let mut own = Vec::new();
        let steps = check_one(0, &action, policy, screen, &cwd, &mut own);
        issues.extend(own.into_iter().map(|mut issue| {
            issue.action_index = None;
            issue.message = format!("{ON_ERROR_PREFIX}{}", issue.message);
            issue
        }));
        if let Some(steps) = steps {
            // 撮影の settle の timeout_ms も時間の上限に数える (上限の守りを on_error で抜けさせない)
            total_sleep = total_sleep.saturating_add(plan::time_budget_ms(&steps));
            on_error = steps.into_iter().next();
        }
    }
    // 実行には待ち以外の時間もかかる。検証を通った操作列が実行時の期限で必ず止まることのないよう、余裕を見る
    // (focus が前面になるのを待つ上限、close で消えるのを待つ上限と自分の入力の後に置く前の間 (D-174)、resize と minimize と restore の読み直しの上限、clipboard を開き直す上限、
    // wait_for、wait_stable、wait_change、screenshot の settle の timeout_ms、end_session の timeout_ms と送る前の間と締めの余裕 (D-252)、
    // background_click の置く前の間 (D-260)、
    // find の読み直しの間 (D-254)、scroll の until の timeout_ms と読み直しの間 (D-255) も数える)
    if let Err(d) = policy.check_duration(total_sleep, DEADLINE_MARGIN_MS) {
        let mut issue = Issue::denied(None, d);
        issue.hint = Some(duration_hint(total_sleep, policy.max_duration_ms()));
        issues.push(issue);
    }
    Validation {
        issues,
        plans,
        key_repeats,
        on_error,
    }
}

/// target の誤りの文の頭 (D-226)
pub const TARGET_PREFIX: &str = "target: ";

/// 入力の届く先の指定 (`target`。D-226) の検査。形 → 設定 (許可の外のアプリなら、ガードで必ず断られるので先に 4) →
/// 入力の操作があるか (効かない守りを効くと思わせない。空の操作列も)。どれも操作列全体の誤り (action_index なし) で、
/// 文の頭に `TARGET_PREFIX` を付ける
fn check_target(script: &Script, policy: &Policy, issues: &mut Vec<Issue>) {
    let Some(t) = &script.target else {
        return;
    };
    if let Some(m) = t.shape_issue() {
        issues.push(Issue::shape(None, format!("{TARGET_PREFIX}{m}")));
    } else if let Err(d) = policy.check_process(&t.process) {
        let mut issue = Issue::denied(None, d);
        issue.message = format!("{TARGET_PREFIX}{}", issue.message);
        issues.push(issue);
    }
    if !script.actions.iter().any(|a| a.kind().is_input()) {
        issues.push(Issue::shape(
            None,
            format!(
                "{TARGET_PREFIX}入力の届く先の確かめなのに、入力の操作 (click、type、key など) が無い"
            ),
        ));
    }
}

/// watch_responding の誤りの文の頭 (D-245)
pub const WATCH_PREFIX: &str = "watch_responding: ";

/// 応答を見張る窓の指定 (`watch_responding`。D-245) の検査。形 (3) → 撮影の許可 (`windows` が返す `responding` と同じ
/// 情報なので、許可も `windows` にそろえる。4) → 設定の process (4)。どれも操作列全体の誤り (action_index なし) で、
/// 文の頭に `WATCH_PREFIX` を付ける
fn check_watch(script: &Script, policy: &Policy, issues: &mut Vec<Issue>) {
    let Some(w) = &script.watch_responding else {
        return;
    };
    let mut issue = if let Some(m) = w.shape_issue() {
        Issue::shape(None, m)
    } else if let Err(mut d) = policy.check_action_kind(ActionKind::Screenshot) {
        d.message = format!(
            "窓の応答を見るには撮影 (screenshot) と同じ許可が要る: {}",
            d.message
        );
        Issue::denied(None, d)
    } else if let Err(d) = policy.check_process(&w.process) {
        Issue::denied(None, d)
    } else {
        return;
    };
    issue.message = format!("{WATCH_PREFIX}{}", issue.message);
    issues.push(issue);
}

/// on_error の誤りの文の頭 (D-158)
pub const ON_ERROR_PREFIX: &str = "on_error.screenshot: ";

/// 1 操作で閉じる検査 (形 → 計画 → 操作の種類 → 設定 → 撮影の保存先)。誤りは `issues` に `Some(i)` で積む。
/// 計画できなければ None (形の誤り)。次の操作に依る待ち (`settle_before_next`) は呼び手が足す。
/// 操作列の各操作と on_error の撮影 (D-158) が共有する
fn check_one(
    i: usize,
    action: &Action,
    policy: &Policy,
    screen: Option<Rect>,
    cwd: &Path,
    issues: &mut Vec<Issue>,
) -> Option<Vec<Step>> {
    if let Some(m) = shape_issue(action) {
        issues.push(Issue::shape(Some(i), m));
        return None;
    }
    let steps = match plan::plan(action) {
        Ok(s) => s,
        Err(m) => {
            issues.push(Issue::shape(Some(i), m));
            return None;
        }
    };
    match policy.check_action_kind(action.kind()) {
        Err(mut d) => {
            // find の種類は撮影に数えるので、書いた操作の名前と、撮影の許可が要るわけを足す (D-254)
            if matches!(action, Action::Find { .. }) {
                d.message = format!(
                    "find は画面を読むので撮影 (screenshot) と同じ許可が要る: {}",
                    d.message
                );
            }
            issues.push(Issue::denied(Some(i), d));
        }
        // 修飾キーつきのクリック (D-137) と drag の離す直前のキー (D-239): 操作の種類が通ったときだけ見る
        // (input_enabled が偽の設定で、同じ理由の issue を 2 つ出さない)
        Ok(()) => {
            if let Action::Click { modifiers, .. } | Action::DoubleClick { modifiers, .. } = action
                && let Err(d) = policy.check_click_modifiers(modifiers)
            {
                issues.push(Issue::denied(Some(i), d));
            }
            if let Action::Drag {
                keys_before_release: Some(keys),
                ..
            } = action
                && let Ok(combo) = keys.parse::<KeyCombo>()
                && let Err(d) = policy.check_drag_keys(&combo)
            {
                issues.push(Issue::denied(Some(i), d));
            }
        }
    }
    // scroll の until (D-255): 画面を読むので撮影の許可と、読む窓の process も要る。操作の種類 (kind) は scroll のまま
    if let Action::Scroll { until: Some(u), .. } = action {
        if let Err(mut d) = policy.check_action_kind(ActionKind::Screenshot) {
            d.message = format!(
                "scroll の until は画面を読むので撮影 (screenshot) と同じ許可が要る: {}",
                d.message
            );
            issues.push(Issue::denied(Some(i), d));
        }
        if let Err(d) = policy.check_process(&u.process) {
            issues.push(Issue::denied(Some(i), d));
        }
    }
    check_action_policy(i, action, &steps, policy, screen, issues);
    // 撮影の保存先 (D-075): region / window / 全画面のどれでも、撮る前に判定する
    if let Action::Screenshot { path, .. } = action
        && let Err(r) = check_save_target(policy, path, cwd)
    {
        let mut issue = Issue::policy(Some(i), r.message.clone());
        issue.hint = r.hint().map(str::to_string);
        issue.rule = Some(r.rule);
        issue.fix = r.fix;
        issues.push(issue);
    }
    Some(steps)
}

fn check_action_policy(
    i: usize,
    action: &Action,
    steps: &[Step],
    policy: &Policy,
    screen: Option<Rect>,
    issues: &mut Vec<Issue>,
) {
    let mut points: Vec<Point> = plan::mouse_points(steps);
    points.dedup();
    // マウスは触れないが、裏の窓を押す点も click と同じ判定に通す (領域の規則の抜け道にしない。D-260)
    if let Action::BackgroundClick { x, y, .. } = action {
        points.push(Point::new(*x, *y));
    }
    for p in points {
        if let Some(s) = screen
            && !s.contains(p)
        {
            issues.push(Issue::shape(
                Some(i),
                format!("座標 ({}, {}) が画面 {s} の外", p.x, p.y),
            ));
            continue;
        }
        if let Err(d) = policy.check_point(p) {
            issues.push(Issue::denied(Some(i), d));
        }
    }
    match action {
        // 組み合わせで 1 回判定する (repeat で変わらない。D-168)。key_down と key_repeat (D-256) はその 1 キーの組み合わせとして
        // 同じ判定を掛ける (押すことで初めて起きる作用に掛ける)。key_up には掛けない (離しを断ると押したままが残る。D-189)
        Action::Key { keys, .. } | Action::KeyDown { keys } | Action::KeyRepeat { keys, .. } => {
            if let Ok(combo) = keys.parse::<KeyCombo>()
                && let Err(d) = policy.check_key(&combo)
            {
                issues.push(Issue::denied(Some(i), d));
            }
        }
        // 文の長さの上限とキーの規則は、type と clipboard で同じ判定を掛ける (掛けないと [clipboard, key ctrl+v] で
        // type の上限や deny.keys で断った Enter を回れる。D-157)。数えるのは clipboard でも CRLF にそろえる前の文
        Action::Type { text, .. } | Action::Clipboard { text } => {
            if let Err(d) = policy.check_text_len(text) {
                issues.push(Issue::denied(Some(i), d));
            }
            check_text_keys(policy, i, text, issues);
        }
        // 撮る対象 (screenshot と画面の待ち。D-081): 判定は 1 つの関数で通す
        Action::Screenshot { region, window, .. } => check_capture_target(
            i,
            "screenshot",
            region.as_ref(),
            window.as_ref(),
            policy,
            screen,
            issues,
        ),
        Action::WaitStable { region, window, .. } => check_capture_target(
            i,
            "wait_stable",
            region.as_ref(),
            window.as_ref(),
            policy,
            screen,
            issues,
        ),
        Action::WaitChange { region, window, .. } => check_capture_target(
            i,
            "wait_change",
            region.as_ref(),
            window.as_ref(),
            policy,
            screen,
            issues,
        ),
        // 位置なしの scroll は、実行時のカーソルの位置に届く。領域の規則があれば、事前に判定できるよう位置を求める
        Action::Scroll { x: None, .. } if policy.has_region_rules() => issues.push(Issue::policy(
            Some(i),
            "領域の規則があるので、scroll には x と y を指定する",
        )),
        // 前面にする対象のプロセス (D-050)、閉じる対象のプロセス (D-062)、待つ対象のプロセス (D-068)、
        // 大きさを変える対象のプロセス (D-150)、最小化する対象と戻す対象のプロセス (D-182)、
        // サインアウトの知らせを送る対象のプロセス (D-252)、要素を読む対象のプロセス (D-254)、
        // 裏の窓を押す対象のプロセス (D-260)、点滅させる対象のプロセス (D-264)。
        // クラスと起動した側は実行時に、探す候補を絞る述語で判定する (通らない窓は無いと数える。D-139)。権限は見つけた窓で判定する
        Action::Focus { process, .. }
        | Action::Close { process, .. }
        | Action::WaitFor { process, .. }
        | Action::Find { process, .. }
        | Action::Resize { process, .. }
        | Action::Minimize { process, .. }
        | Action::Restore { process, .. }
        | Action::EndSession { process, .. }
        | Action::BackgroundClick { process, .. }
        | Action::Flash { process, .. } => {
            if let Err(d) = policy.check_process(process) {
                issues.push(Issue::denied(Some(i), d));
            }
            // 題名での名指し (focus / resize / minimize / restore / flash の title、close は title が必須) は撮影と同じ許可が要る (D-152)。
            // wait_for と end_session と find はここで見ない。撮影の許可そのものが要り、無ければ操作の種類の判定で断る (D-153、D-252、D-254)
            let named_by_title = match action {
                Action::Focus { title, .. }
                | Action::Resize { title, .. }
                | Action::Minimize { title, .. }
                | Action::Restore { title, .. }
                | Action::Flash { title, .. } => title.is_some(),
                Action::Close { .. } => true,
                _ => false,
            };
            if named_by_title && let Err(d) = policy.check_title_naming() {
                let mut issue = Issue::denied(Some(i), d);
                issue.hint = Some(crate::hint::TITLE_NAMING_HINT.to_string());
                issues.push(issue);
            }
        }
        _ => {}
    }
}

/// 押したまま (`key_down` / `key_repeat` / `key_up`) の通しの検査 (D-189、D-256)。`plans` は `validate` が積む操作ごとの手順
/// (形の誤りの操作は空)。押したままの集合 (主キーの vk と、押した `key_down` の添字) をたどり、次を形の誤りにする:
/// - `key_up` のキーが押したままに無い
/// - `key_repeat` のキーが押したままに無い (送ると、離しの無い 1 打目になる。D-256)
/// - 押したままが `MAX_HELD_KEYS` を超える `key_down` (断ったキーも集合に入れ、後の `key_up` と閉じ忘れの判定を
///   連鎖させない)
/// - 押したままの間の `key` で Alt を含む組 (alt+tab など。前面を移しうる)
/// - 押したままの間の、前面を変える・窓を消す・押した窓を移しうる操作 (focus、close、resize、minimize、restore、
///   end_session、background_click、click、double_click、drag) と、窓を点滅させる flash (D-264)
/// - 押したままの間の操作の手順に、押したままのキーの押下がある (key_down の重ね、key の主キー、type の改行と
///   タブを 1 つの判定で見る)。押したままのキーの押下を重ねるのが意味の `key_repeat` は除く (D-256)
/// - 操作列の終わりで押したままが残る (添字は残ったキーの `key_down`)
///
/// 読めない keys の `key_down` / `key_repeat` / `key_up` (形の誤りは操作ごとの検査が出す) は飛ばす
fn check_key_holds(actions: &[Action], plans: &[Vec<Step>], issues: &mut Vec<Issue>) {
    let name = |vk: u16| Key { vk }.name();
    let mut held: Vec<(u16, usize)> = Vec::new();
    for (i, action) in actions.iter().enumerate() {
        let kind = action.type_name();
        if !held.is_empty() {
            let names = held
                .iter()
                .map(|&(vk, _)| name(vk))
                .collect::<Vec<_>>()
                .join(", ");
            match action {
                Action::Focus { .. }
                | Action::Close { .. }
                | Action::Resize { .. }
                | Action::Minimize { .. }
                | Action::Restore { .. }
                | Action::EndSession { .. }
                | Action::BackgroundClick { .. }
                | Action::Flash { .. }
                | Action::Click { .. }
                | Action::DoubleClick { .. }
                | Action::Drag { .. } => issues.push(Issue::shape(
                    Some(i),
                    format!("{names} を押したままの間は {kind} を送れない (先に key_up する)"),
                )),
                Action::Key { keys, .. }
                    if keys
                        .parse::<KeyCombo>()
                        .is_ok_and(|c| c.has(Modifier::Alt)) =>
                {
                    issues.push(Issue::shape(
                        Some(i),
                        format!(
                            "{names} を押したままの間は Alt を含む key ({keys}) を送れない (前面が移りうる。先に key_up する)"
                        ),
                    ))
                }
                _ => {}
            }
            let repeats = matches!(action, Action::KeyRepeat { .. });
            let pressed = plans.get(i).into_iter().flatten().find_map(|s| match s {
                Step::Batch {
                    target: Target::Keyboard,
                    events,
                } if !repeats => events.iter().find_map(|e| match *e {
                    InputEvent::Key { vk, down: true, .. }
                        if held.iter().any(|&(h, _)| h == vk) =>
                    {
                        Some(vk)
                    }
                    _ => None,
                }),
                _ => None,
            });
            if let Some(vk) = pressed {
                let what = match action {
                    Action::Type { .. } => "type の改行かタブ",
                    _ => kind,
                };
                issues.push(Issue::shape(
                    Some(i),
                    format!(
                        "{} を押したままの間に {what} で同じキーを押せない (先に key_up する)",
                        name(vk)
                    ),
                ));
            }
        }
        match action {
            Action::KeyDown { keys } => {
                let Ok(combo) = keys.parse::<KeyCombo>() else {
                    continue;
                };
                let vk = combo.key.vk;
                // 重ねた key_down は上の押下の判定が断った。集合には 1 つだけ持つ
                if held.iter().any(|&(h, _)| h == vk) {
                    continue;
                }
                if held.len() >= MAX_HELD_KEYS {
                    issues.push(Issue::shape(
                        Some(i),
                        format!("同時に押したままにできるのは {MAX_HELD_KEYS} キーまで"),
                    ));
                }
                held.push((vk, i));
            }
            Action::KeyRepeat { keys, .. } => {
                let Ok(combo) = keys.parse::<KeyCombo>() else {
                    continue;
                };
                let vk = combo.key.vk;
                if !held.iter().any(|&(h, _)| h == vk) {
                    issues.push(Issue::shape(
                        Some(i),
                        format!(
                            "key_repeat の {} は押したままでない (先に key_down が要る)",
                            name(vk)
                        ),
                    ));
                }
            }
            Action::KeyUp { keys } => {
                let Ok(combo) = keys.parse::<KeyCombo>() else {
                    continue;
                };
                let vk = combo.key.vk;
                match held.iter().position(|&(h, _)| h == vk) {
                    Some(pos) => {
                        held.remove(pos);
                    }
                    None => issues.push(Issue::shape(
                        Some(i),
                        format!(
                            "key_up の {} は押したままでない (先に key_down が要る)",
                            name(vk)
                        ),
                    )),
                }
            }
            _ => {}
        }
    }
    for (vk, i) in held {
        issues.push(Issue::shape(
            Some(i),
            format!(
                "key_down の {} が操作列の終わりまでに key_up されていない",
                name(vk)
            ),
        ));
    }
}

/// 文の改行とタブのキーの規則 (D-157 で type から切り出した)。type は改行とタブを Enter と Tab のキーとして送り、
/// clipboard は貼った先で同じ働きをするので、キーの規則にも通す。拒否のたびに push し、早く抜けない
fn check_text_keys(policy: &Policy, i: usize, text: &str, issues: &mut Vec<Issue>) {
    for (c, name) in [('\n', "enter"), ('\r', "enter"), ('\t', "tab")] {
        if text.contains(c) {
            let combo: KeyCombo = name.parse().expect("組み込みの名前");
            if let Err(d) = policy.check_key(&combo) {
                issues.push(Issue::denied(Some(i), d));
            }
        }
    }
}

/// 撮る対象 (`region` / `window` / 全画面) の判定 (D-049、D-053)。`screenshot` と画面の待ち (`wait_stable` /
/// `wait_change`、D-081) が共有する。`name` は文に出す操作の名前 (screenshot の文は D-081 の前と同じ)
fn check_capture_target(
    i: usize,
    name: &str,
    region: Option<&Region>,
    window: Option<&WindowTarget>,
    policy: &Policy,
    screen: Option<Rect>,
    issues: &mut Vec<Issue>,
) {
    match (region, window) {
        // region は画面の座標で撮る矩形。window と一緒なら窓の中の撮る範囲 (D-178): 矩形の規則と
        // window の process の判定を両方前倒しする。窓に収まるかは実行時まで分からない
        (Some(r), w) => {
            if let Some(w) = w
                && let Err(d) = policy.check_process(&w.process)
            {
                issues.push(Issue::denied(Some(i), d));
            }
            let rect = Rect::from(*r);
            if let Some(s) = screen
                && !s.contains_rect(&rect)
            {
                issues.push(Issue::shape(
                    Some(i),
                    format!("撮影の矩形 {rect} が画面 {s} からはみ出す"),
                ));
            }
            if let Err(d) = policy.check_capture_rect(&rect) {
                issues.push(Issue::denied(Some(i), d));
            }
            // 画面全体を覆う矩形は全画面 (D-049)。画面を知らなければ判定しない
            if let Err(d) = policy.check_full_screen(Some(&rect), screen.as_ref()) {
                issues.push(Issue::denied(Some(i), d));
            }
        }
        // 対象をウィンドウで指定 (D-053): 矩形は実行時に解いて判定する。ここでは対象のプロセスを focus と同じく通す
        (None, Some(w)) => {
            if let Err(d) = policy.check_process(&w.process) {
                issues.push(Issue::denied(Some(i), d));
            }
        }
        // region の省略は全画面 (D-049)。画面の大きさを知らなくても判定でき、拒否ならそれで終わり
        (None, None) => match policy.check_full_screen(None, screen.as_ref()) {
            Err(d) => issues.push(Issue::denied(Some(i), d)),
            Ok(()) => match screen {
                Some(s) => {
                    if let Err(d) = policy.check_capture_rect(&s) {
                        issues.push(Issue::denied(Some(i), d));
                    }
                }
                // 画面の大きさを読めなかった検証 (DPI 認識の宣言の失敗など。D-058) では判定できない。領域の規則があれば通さない
                None if policy.has_region_rules() => issues.push(Issue::policy(
                    Some(i),
                    format!(
                        "領域の規則があるので、全画面の {name} は実行時まで判定できない。region を指定する"
                    ),
                )),
                None => {}
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Layer};

    fn policy(toml: &str) -> Policy {
        let cfg = Config::parse(&format!("version = 1\n{toml}")).unwrap();
        Policy::new(vec![Layer::from_config(&cfg, "t").unwrap()])
    }

    const ENABLED: &str = "[general]\ninput_enabled = true\ncapture_enabled = true\n";

    fn script(json_actions: &str) -> Script {
        Script::from_json(&format!("{{\"version\":1,\"actions\":[{json_actions}]}}")).unwrap()
    }

    #[test]
    fn validate_ok_when_allowed() {
        let v = validate(
            &script(r#"{"type":"click","x":1,"y":1},{"type":"key","keys":"ctrl+s"}"#),
            &policy(ENABLED),
            None,
        );
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(v.error_kind(), None);
        assert_eq!(v.plans.len(), 2);
    }

    /// クリックの直後のキーと文字の前に待ちが入り、計画と時間の予算に出る。間に wait があれば足さない (D-059)
    #[test]
    fn validate_inserts_click_settle_before_keys_and_text() {
        let settle = Step::Sleep {
            ms: plan::CLICK_SETTLE_MS,
        };
        let v = validate(
            &script(
                r#"{"type":"click","x":1,"y":1},{"type":"type","text":"ab"},{"type":"double_click","x":1,"y":1},{"type":"key","keys":"ctrl+a"},{"type":"click","x":1,"y":1},{"type":"wait","ms":10},{"type":"type","text":"c"}"#,
            ),
            &policy(ENABLED),
            None,
        );
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(v.plans[0].last(), Some(&settle));
        assert_eq!(v.plans[2].last(), Some(&settle));
        assert_ne!(v.plans[4].last(), Some(&settle));
        assert!(!v.plans[1].contains(&settle) && !v.plans[3].contains(&settle));
        // 足した待ちも時間の予算に数える: click → key は 200 + 50 と余裕 1000 で 1250 ミリ秒
        let s = script(r#"{"type":"click","x":1,"y":1},{"type":"key","keys":"enter"}"#);
        let limit = |ms: u64| policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {ms}\n"));
        assert!(validate(&s, &limit(1250), None).ok());
        assert!(!validate(&s, &limit(1249), None).ok());
    }

    /// drag の離す直前のキー (D-239) は、操作の種類 key の許可と、キーの規則と、組み込みの拒否にも通す。
    /// 項目の無い drag は同じ設定で通る
    #[test]
    fn validate_drag_keys_checks_key_kind_and_key_rules() {
        let drag = |keys: &str| {
            script(&format!(
                r#"{{"type":"drag","from":{{"x":1,"y":1}},"to":{{"x":9,"y":9}}{keys}}}"#
            ))
        };
        let esc = drag(r#","keys_before_release":"esc""#);
        let plain = drag("");
        let only = |v: &Validation| -> Issue {
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
            v.issues[0].clone()
        };
        for (toml, rule, by_kind) in [
            ("[deny]\nactions = [\"key\"]\n", "deny.actions", true),
            ("[allow]\nactions = [\"drag\"]\n", "allow.actions", true),
            ("[deny]\nkeys = [\"esc\"]\n", "deny.keys", false),
            ("[allow]\nkeys = [\"enter\"]\n", "allow.keys", false),
        ] {
            let p = policy(&format!("{ENABLED}{toml}"));
            let issue = only(&validate(&esc, &p, None));
            assert_eq!(issue.rule, Some(rule), "{toml}");
            assert_eq!(
                issue
                    .message
                    .starts_with("drag の keys_before_release は操作の種類 key の許可にも通す: "),
                by_kind,
                "{}",
                issue.message
            );
            assert!(validate(&plain, &p, None).ok(), "{toml}");
        }
        // 組み込みの拒否は設定で緩められない
        let ctrl_esc = drag(r#","keys_before_release":"ctrl+esc""#);
        let issue = only(&validate(&ctrl_esc, &policy(ENABLED), None));
        assert_eq!(issue.rule, Some(crate::policy::RULE_BUILTIN));
        assert_eq!(issue.hint.as_deref(), Some(crate::policy::BUILTIN_HINT));
        // 許す設定なら通る
        for toml in [
            "",
            "[allow]\nkeys = [\"esc\"]\n",
            "[allow]\nactions = [\"drag\", \"key\"]\n",
        ] {
            let v = validate(&esc, &policy(&format!("{ENABLED}{toml}")), None);
            assert!(v.ok(), "{toml}: {:?}", v.issues);
        }
        // input_enabled が偽: 同じ理由の issue は 1 つだけ
        let disabled = policy("[general]\ninput_enabled = false\n");
        assert_eq!(
            only(&validate(&esc, &disabled, None)).rule,
            Some("general.input_enabled")
        );
    }

    /// 修飾キーつきのクリック (D-137) は、操作の種類 key の許可にも通し、allow.keys を使う設定では断り、
    /// ctrl と alt の組は組み込みの拒否で断る。deny.keys は見ない
    #[test]
    fn validate_click_modifiers_checks_key_kind_allow_keys_and_builtin() {
        let ctrl = script(r#"{"type":"click","x":1,"y":1,"modifiers":["ctrl"]}"#);
        let ctrl_dbl = script(r#"{"type":"double_click","x":1,"y":1,"modifiers":["ctrl"]}"#);
        let plain = script(r#"{"type":"click","x":1,"y":1}"#);
        let ctrl_alt = script(r#"{"type":"click","x":1,"y":1,"modifiers":["ctrl","alt"]}"#);
        let ctrl_shift = script(r#"{"type":"click","x":1,"y":1,"modifiers":["ctrl","shift"]}"#);
        let only = |v: &Validation| -> Issue {
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
            v.issues[0].clone()
        };

        // 操作の種類 key を断る設定: 修飾つきは 4、修飾なしは通る
        let deny_key = policy(&format!("{ENABLED}[deny]\nactions = [\"key\"]\n"));
        for s in [&ctrl, &ctrl_dbl] {
            let issue = only(&validate(s, &deny_key, None));
            assert_eq!(issue.rule, Some("deny.actions"));
            assert!(issue.message.contains("修飾キー"), "{}", issue.message);
        }
        assert!(validate(&plain, &deny_key, None).ok());

        // allow.actions に key が無い設定: 修飾つきは 4、修飾なしは通る
        let click_only = policy(&format!("{ENABLED}[allow]\nactions = [\"click\"]\n"));
        assert_eq!(
            only(&validate(&ctrl, &click_only, None)).rule,
            Some("allow.actions")
        );
        assert!(validate(&plain, &click_only, None).ok());

        // allow.keys を使う設定: 修飾つきは 4 (rule は allow.keys、fix は「を空にする」)
        let allow_keys = policy(&format!("{ENABLED}[allow]\nkeys = [\"ctrl+s\"]\n"));
        let issue = only(&validate(&ctrl, &allow_keys, None));
        assert_eq!(issue.rule, Some("allow.keys"));
        assert!(
            issue
                .fix
                .as_deref()
                .is_some_and(|f| f.contains("allow.keys を空にする")),
            "{:?}",
            issue.fix
        );
        assert!(
            issue.message.contains("modifiers なし"),
            "{}",
            issue.message
        );
        assert!(validate(&plain, &allow_keys, None).ok());

        // input_enabled が偽: 同じ理由の issue は 1 つだけ
        let disabled = policy("[general]\ninput_enabled = false\n");
        assert_eq!(
            only(&validate(&ctrl, &disabled, None)).rule,
            Some("general.input_enabled")
        );

        // deny.keys だけなら見ない
        let deny_keys = policy(&format!("{ENABLED}[deny]\nkeys = [\"ctrl+s\"]\n"));
        assert!(validate(&ctrl, &deny_keys, None).ok());

        // ctrl と alt の組は、設定によらず組み込みの拒否 (rule は builtin、fix なし、組み込みの次の手)
        let allow_click_key = policy(&format!(
            "{ENABLED}[allow]\nactions = [\"click\", \"key\"]\n"
        ));
        for p in [&policy(ENABLED), &allow_click_key, &deny_key, &allow_keys] {
            let issue = only(&validate(&ctrl_alt, p, None));
            assert_eq!(issue.rule, Some(crate::policy::RULE_BUILTIN), "{issue:?}");
            assert_eq!(issue.fix, None);
            assert_eq!(issue.hint.as_deref(), Some(crate::policy::BUILTIN_HINT));
        }

        // click と key を許す設定なら ctrl+shift は通る
        assert!(validate(&ctrl_shift, &allow_click_key, None).ok());
        assert!(validate(&ctrl_shift, &policy(ENABLED), None).ok());
    }

    #[test]
    fn validate_reports_policy_denial_without_config() {
        let v = validate(
            &script(r#"{"type":"click","x":1,"y":1}"#),
            &Policy::closed(),
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].action_index, Some(0));
    }

    #[test]
    fn validate_shape_errors_take_priority() {
        let v = validate(
            &script(r#"{"type":"click","x":1,"y":1},{"type":"key","keys":"ctrl+bogus"}"#),
            &Policy::closed(),
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
    }

    #[test]
    fn validate_checks_interpolated_drag_points_against_regions() {
        // 始点と終点は許可領域の中だが、途中が deny の領域を横切る
        let p = policy(&format!("{ENABLED}[deny]\nregions=[\"40,0,20,100\"]\n"));
        let v = validate(
            &script(r#"{"type":"drag","from":{"x":0,"y":50},"to":{"x":100,"y":50},"steps":10}"#),
            &p,
            None,
        );
        assert_eq!(
            v.error_kind(),
            Some(ErrorKind::PolicyDenied),
            "{:?}",
            v.issues
        );
    }

    #[test]
    fn validate_builtin_keys_and_text_newlines() {
        let p = policy(&format!("{ENABLED}[deny]\nkeys=[\"enter\"]\n"));
        let v = validate(
            &script(r#"{"type":"key","keys":"alt+f4"},{"type":"type","text":"a\nb"}"#),
            &p,
            None,
        );
        let idx: Vec<_> = v.issues.iter().map(|i| i.action_index).collect();
        assert_eq!(idx, vec![Some(0), Some(1)]);
    }

    /// 全画面の screenshot (D-049): region の省略は画面の大きさを知らなくても拒否、画面全体を覆う矩形は
    /// 画面を知るときに拒否、一部なら通る。capture.full_screen = true ならどれも通る
    #[test]
    fn validate_rejects_full_screen_screenshot_unless_allowed() {
        let screen = Rect::new(0, 0, 3840, 2160);
        let p = policy(ENABLED);
        let omitted = script(r#"{"type":"screenshot","path":"a.png"}"#);
        for s in [None, Some(screen)] {
            let v = validate(&omitted, &p, s);
            assert!(!v.ok(), "{s:?}");
            assert!(
                v.issues[0].message.contains("full_screen"),
                "{}",
                v.issues[0].message
            );
        }
        let whole = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":3840,"h":2160}}"#,
        );
        assert!(!validate(&whole, &p, Some(screen)).ok());
        assert!(
            validate(&whole, &p, None).ok(),
            "画面を知らなければ矩形は判定しない"
        );
        let part = script(
            r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":800,"h":600}}"#,
        );
        assert!(validate(&part, &p, Some(screen)).ok());
        let open = policy(&format!("{ENABLED}[capture]\nfull_screen = true\n"));
        assert!(validate(&omitted, &open, None).ok());
        assert!(validate(&whole, &open, Some(screen)).ok());
    }

    /// focus の対象 (D-050): deny.processes が勝ち、allow.processes があればその中、無ければ通る。
    /// 総スイッチが無効なら他の操作と同じく拒否
    #[test]
    fn validate_focus_checks_target_process_against_allow_and_deny() {
        let focus = script(r#"{"type":"focus","process":"Notepad.exe"}"#);
        assert!(validate(&focus, &policy(ENABLED), None).ok());
        let allowed = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        assert!(validate(&focus, &allowed, None).ok(), "正規化して比べる");
        let other = policy(&format!("{ENABLED}[allow]\nprocesses=[\"chrome\"]\n"));
        let v = validate(&focus, &other, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("allow.processes"),
            "{:?}",
            v.issues
        );
        let denied = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"notepad\"]\n[deny]\nprocesses=[\"notepad.exe\"]\n"
        ));
        let v = validate(&focus, &denied, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("deny.processes"),
            "{:?}",
            v.issues
        );
        assert_eq!(
            validate(&focus, &Policy::closed(), None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "設定が無ければ focus も拒否"
        );
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"focus\"]\n"));
        assert_eq!(
            validate(&focus, &off, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "deny.actions で止められる"
        );
        // focus が前面になるのを待つ上限 (500 ms) は時間の予算に数える: 1 つなら余裕 1000 と合わせて 1500 で通り、
        // 2 つなら 2000 で limits.max_duration_ms = 1600 を超える
        let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1600\n"));
        assert!(validate(&focus, &tight, None).ok());
        let two = script(
            r#"{"type":"focus","process":"notepad.exe"},{"type":"focus","process":"notepad.exe"}"#,
        );
        let v = validate(&two, &tight, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(v.issues[0].message.contains("focus"), "{:?}", v.issues);
    }

    /// close の対象 (D-062): focus と同じく対象のプロセスを allow / deny に通し、deny.actions でも止められる。
    /// title は必須 (形の誤り)。消えるのを待つ上限 (1000 ms) は時間の予算に数える。自分の入力の後に置く前の間
    /// (200 ms。D-174) も数える
    #[test]
    fn validate_close_checks_process_requires_title_and_counts_budget() {
        let close = script(r#"{"type":"close","process":"Notepad.exe","title":"メモ"}"#);
        assert!(validate(&close, &policy(ENABLED), None).ok());
        let other = policy(&format!("{ENABLED}[allow]\nprocesses=[\"chrome\"]\n"));
        let v = validate(&close, &other, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("allow.processes"),
            "{:?}",
            v.issues
        );
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"close\"]\n"));
        assert_eq!(
            validate(&close, &off, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let only_click = policy(&format!("{ENABLED}[allow]\nactions=[\"click\"]\n"));
        assert_eq!(
            validate(&close, &only_click, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "allow.actions を書いた設定では close も書かないと通らない"
        );
        assert_eq!(
            validate(&close, &Policy::closed(), None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let blank = script(r#"{"type":"close","process":"notepad.exe","title":" "}"#);
        assert_eq!(
            validate(&blank, &policy(ENABLED), None).error_kind(),
            Some(ErrorKind::InvalidScript)
        );
        assert!(
            Script::from_json(
                r#"{"version":1,"actions":[{"type":"close","process":"notepad.exe"}]}"#
            )
            .is_err(),
            "title の無い close は読めない"
        );
        // 1000 + 置く前の間 200 + 余裕 1000 = 2200 は 2200 で通り、2199 では超える
        let budget = crate::plan::CLOSE_SETTLE_MS
            + crate::plan::CLOSE_AFTER_OWN_INPUT_MS
            + DEADLINE_MARGIN_MS;
        assert_eq!(budget, 2200);
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {budget}\n"));
        assert!(validate(&close, &fits, None).ok());
        let tight = policy(&format!(
            "{ENABLED}[limits]\nmax_duration_ms = {}\n",
            budget - 1
        ));
        let v = validate(&close, &tight, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(v.issues[0].message.contains("close"), "{:?}", v.issues);
    }

    /// end_session (D-252): 対象のプロセスを allow / deny に通し、撮影の許可が無ければ 4。押したままのキーの間は
    /// 書けない (3)。待ちの合計には timeout_ms と 400 ms を数える
    #[test]
    fn end_session_checks_process_and_permissions() {
        let end = r#"{"type":"end_session","process":"Notepad.exe","hwnd":48,"timeout_ms":5000}"#;
        let s = script(end);
        let v = validate(&s, &policy(ENABLED), None);
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(v.plans[0].len(), 1);

        let denied = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        let v = validate(&s, &denied, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].rule, Some("deny.processes"), "{:?}", v.issues);

        let no_capture = policy("[general]\ninput_enabled = true\n");
        let v = validate(&s, &no_capture, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        // 題名の名指しの判定は掛けず、撮影の許可の断りを 1 回だけ言う
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("general.capture_enabled"));
        assert!(
            v.issues[0]
                .message
                .starts_with("end_session は close と同じく撮影"),
            "{:?}",
            v.issues
        );

        let held = script(&format!("{KD_ENTER},{end},{KU_ENTER}"));
        let v = validate(&held, &policy(ENABLED), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].action_index, Some(1));
        assert!(
            v.issues[0].message.contains("end_session を送れない"),
            "{:?}",
            v.issues
        );

        let budget = 5000 + 400 + DEADLINE_MARGIN_MS;
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {budget}\n"));
        assert!(validate(&s, &fits, None).ok());
        let tight = policy(&format!(
            "{ENABLED}[limits]\nmax_duration_ms = {}\n",
            budget - 1
        ));
        let v = validate(&s, &tight, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("end_session"),
            "{:?}",
            v.issues
        );
    }

    /// background_click (D-260): 対象のプロセスと点を、click と同じ判定に通す (プロセスと領域の規則は 4、画面の外は 3)。
    /// 押したままのキーの間は書けない (3)
    #[test]
    fn background_click_checks_permissions_process_and_point() {
        let press =
            r#"{"type":"background_click","process":"Notepad.exe","hwnd":48,"x":150,"y":150}"#;
        let s = script(press);
        let screen = Some(Rect::new(0, 0, 1000, 1000));
        let v = validate(&s, &policy(ENABLED), screen);
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(v.plans[0].len(), 1);

        for (rules, rule) in [
            ("[deny]\nprocesses=[\"notepad\"]\n", "deny.processes"),
            ("[deny]\nactions=[\"click\"]\n", "deny.actions"),
            ("[deny]\nregions=[\"100,100,100,100\"]\n", "deny.regions"),
            ("[allow]\nregions=[\"0,0,100,100\"]\n", "allow.regions"),
        ] {
            let v = validate(&s, &policy(&format!("{ENABLED}{rules}")), screen);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{rules}");
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            assert_eq!(v.issues[0].rule, Some(rule), "{:?}", v.issues);
            assert_eq!(v.issues[0].action_index, Some(0));
        }
        // 規則の外の点は通る
        let elsewhere = policy(&format!("{ENABLED}[deny]\nregions=[\"0,0,100,100\"]\n"));
        assert!(validate(&s, &elsewhere, screen).ok());

        let v = validate(&s, &policy(ENABLED), Some(Rect::new(0, 0, 100, 100)));
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert!(v.issues[0].message.contains("の外"), "{:?}", v.issues);

        let held = script(&format!("{KD_ENTER},{press},{KU_ENTER}"));
        let v = validate(&held, &policy(ENABLED), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].action_index, Some(1));
        assert!(
            v.issues[0].message.contains("background_click を送れない"),
            "{:?}",
            v.issues
        );
    }

    /// flash (D-264): 対象のプロセスを allow / deny に通す (4)。title での名指しは撮影の許可が要る (4)。押したままの
    /// キーの間は書けない (3)
    #[test]
    fn flash_checks_process_title_and_held_keys() {
        let flash = r#"{"type":"flash","process":"Notepad.exe","count":3}"#;
        let titled = r#"{"type":"flash","process":"Notepad.exe","title":"a","count":3}"#;
        for json in [flash, titled] {
            let v = validate(&script(json), &policy(ENABLED), None);
            assert!(v.ok(), "{:?}", v.issues);
            assert_eq!(v.plans[0].len(), 1);
        }

        for (rules, rule) in [
            ("[deny]\nprocesses=[\"notepad\"]\n", "deny.processes"),
            ("[allow]\nprocesses=[\"mspaint\"]\n", "allow.processes"),
        ] {
            let v = validate(&script(flash), &policy(&format!("{ENABLED}{rules}")), None);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{rules}");
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            assert_eq!(v.issues[0].rule, Some(rule), "{:?}", v.issues);
        }

        let no_capture = policy("[general]\ninput_enabled = true\n");
        assert!(validate(&script(flash), &no_capture, None).ok());
        let v = validate(&script(titled), &no_capture, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("general.capture_enabled"));
        assert_eq!(
            v.issues[0].hint.as_deref(),
            Some(crate::hint::TITLE_NAMING_HINT)
        );

        let held = script(&format!("{KD_ENTER},{flash},{KU_ENTER}"));
        let v = validate(&held, &policy(ENABLED), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].action_index, Some(1));
        assert!(
            v.issues[0].message.contains("flash を送れない"),
            "{:?}",
            v.issues
        );
    }

    /// key の repeat の待ちの合計 ((repeat - 1) × interval_ms + KEY_SETTLE_MS) は時間の予算に数える (D-168)。
    /// 超えれば 4 (`limits.max_duration_ms`) で何も送らない。キーの規則は組み合わせで 1 回
    #[test]
    fn validate_key_repeat_counts_intervals_in_duration() {
        let key = script(r#"{"type":"key","keys":"down","repeat":3,"interval_ms":500}"#);
        let budget = 500 + 500 + crate::plan::KEY_SETTLE_MS + DEADLINE_MARGIN_MS;
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {budget}\n"));
        let v = validate(&key, &fits, None);
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(
            v.key_repeats,
            vec![KeySends {
                name: "key",
                repeat: 3
            }]
        );
        let tight = policy(&format!(
            "{ENABLED}[limits]\nmax_duration_ms = {}\n",
            budget - 1
        ));
        let v = validate(&key, &tight, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("limits.max_duration_ms"));
        // 形の誤りの枝でも key_repeats は plans と同じ長さ
        let mixed = script(
            r#"{"type":"key","keys":"a","repeat":0},{"type":"wait","ms":1},{"type":"key","keys":"b","repeat":2}"#,
        );
        let v = validate(&mixed, &policy(ENABLED), None);
        let sends: Vec<(&str, u32)> = v.key_repeats.iter().map(|k| (k.name, k.repeat)).collect();
        assert_eq!(sends, vec![("key", 0), ("wait", 0), ("key", 2)]);
        assert_eq!(v.key_repeats.len(), v.plans.len());
    }

    /// resize の対象 (D-150): close と同じく対象のプロセスを allow / deny に通し、deny.actions でも止められる。
    /// 総スイッチは input_enabled の側。読み直しの上限 (1000 ms) は時間の予算に数える
    #[test]
    fn validate_resize_checks_process_actions_and_counts_budget() {
        let resize =
            script(r#"{"type":"resize","process":"Notepad.exe","width":800,"height":600}"#);
        assert!(validate(&resize, &policy(ENABLED), None).ok());
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"resize\"]\n"));
        let v = validate(&resize, &off, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].action_index, Some(0), "{:?}", v.issues);
        let deny_proc = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        assert_eq!(
            validate(&resize, &deny_proc, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let only_close = policy(&format!("{ENABLED}[allow]\nactions=[\"close\"]\n"));
        assert_eq!(
            validate(&resize, &only_close, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "allow.actions を書いた設定では resize も書かないと通らない"
        );
        let capture_only = policy("[general]\ncapture_enabled = true\n");
        assert_eq!(
            validate(&resize, &capture_only, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "撮影の総スイッチだけでは通らない (input_enabled の側)"
        );
        let zero = script(r#"{"type":"resize","process":"notepad.exe","width":0,"height":1}"#);
        assert_eq!(
            validate(&zero, &policy(ENABLED), None).error_kind(),
            Some(ErrorKind::InvalidScript)
        );
        // 1000 + 余裕 1000 = 2000 は 2000 で通り、1999 では超える
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        assert!(validate(&resize, &fits, None).ok());
        let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1999\n"));
        let v = validate(&resize, &tight, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(v.issues[0].message.contains("resize"), "{:?}", v.issues);
    }

    /// minimize の対象 (D-182): resize と同じく対象のプロセスを allow / deny に通し、deny.actions でも止められる。
    /// allow.actions を書いた設定では minimize も書かないと通らない。title での名指しは撮影の許可が要る (D-152)
    #[test]
    fn validate_minimize_checks_process_actions_and_title() {
        let minimize = script(r#"{"type":"minimize","process":"Notepad.exe"}"#);
        assert!(validate(&minimize, &policy(ENABLED), None).ok());
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"minimize\"]\n"));
        let v = validate(&minimize, &off, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].action_index, Some(0), "{:?}", v.issues);
        let deny_proc = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        assert_eq!(
            validate(&minimize, &deny_proc, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let only_resize = policy(&format!("{ENABLED}[allow]\nactions=[\"resize\"]\n"));
        assert_eq!(
            validate(&minimize, &only_resize, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "allow.actions を書いた設定では minimize も書かないと通らない"
        );
        let capture_only = policy("[general]\ncapture_enabled = true\n");
        assert_eq!(
            validate(&minimize, &capture_only, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "撮影の総スイッチだけでは通らない (input_enabled の側)"
        );
        // 題名での名指し: 撮影の許可が無ければ 4 (rule は撮影を断った軸)、title が無ければ通る
        let no_capture = policy(
            "[general]\ninput_enabled = true\ncapture_enabled = false\n[allow]\nprocesses = [\"notepad.exe\"]\n",
        );
        let titled = script(r#"{"type":"minimize","process":"notepad.exe","title":"a"}"#);
        let v = validate(&titled, &no_capture, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("general.capture_enabled"));
        assert!(v.issues[0].message.starts_with("題名での名指し"));
        assert!(validate(&titled, &policy(ENABLED), None).ok());
        let untitled = script(r#"{"type":"minimize","process":"notepad.exe"}"#);
        assert!(validate(&untitled, &no_capture, None).ok());
        // 読み直しの上限 1000 + 余裕 1000 = 2000 は 2000 で通り、1999 では超える
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        assert!(validate(&minimize, &fits, None).ok());
        let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1999\n"));
        assert_eq!(
            validate(&minimize, &tight, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let empty = script(r#"{"type":"minimize","process":""}"#);
        assert_eq!(
            validate(&empty, &policy(ENABLED), None).error_kind(),
            Some(ErrorKind::InvalidScript)
        );
    }

    /// restore の対象 (D-182): minimize と同じく対象のプロセスを allow / deny に通し、deny.actions でも止められる。
    /// allow.actions に minimize だけなら通らない。title での名指しは撮影の許可が要る (D-152)
    #[test]
    fn validate_restore_checks_process_actions_and_title() {
        let restore = script(r#"{"type":"restore","process":"Notepad.exe"}"#);
        assert!(validate(&restore, &policy(ENABLED), None).ok());
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"restore\"]\n"));
        let v = validate(&restore, &off, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].action_index, Some(0), "{:?}", v.issues);
        let deny_proc = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        assert_eq!(
            validate(&restore, &deny_proc, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let only_minimize = policy(&format!("{ENABLED}[allow]\nactions=[\"minimize\"]\n"));
        assert_eq!(
            validate(&restore, &only_minimize, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "allow.actions を書いた設定では restore も書かないと通らない"
        );
        // 題名での名指し: 撮影の許可が無ければ 4 (rule は撮影を断った軸)、title が無ければ通る
        let no_capture = policy(
            "[general]\ninput_enabled = true\ncapture_enabled = false\n[allow]\nprocesses = [\"notepad.exe\"]\n",
        );
        let titled = script(r#"{"type":"restore","process":"notepad.exe","title":"a"}"#);
        let v = validate(&titled, &no_capture, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("general.capture_enabled"));
        assert!(v.issues[0].message.starts_with("題名での名指し"));
        assert!(validate(&titled, &policy(ENABLED), None).ok());
        let untitled = script(r#"{"type":"restore","process":"notepad.exe"}"#);
        assert!(validate(&untitled, &no_capture, None).ok());
        // 読み直しの上限 1000 + 余裕 1000 = 2000 は 2000 で通り、1999 では超える
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        assert!(validate(&restore, &fits, None).ok());
        let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1999\n"));
        assert_eq!(
            validate(&restore, &tight, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let empty = script(r#"{"type":"restore","process":""}"#);
        assert_eq!(
            validate(&empty, &policy(ENABLED), None).error_kind(),
            Some(ErrorKind::InvalidScript)
        );
    }

    /// window と region の併用 (D-178) は、region の矩形の規則と window の process の判定を両方行う。
    /// 形の検査を通らない経路として `check_capture_target` を直に呼ぶ
    #[test]
    fn validate_capture_window_and_region_checks_both() {
        let screen = Some(Rect::new(0, 0, 1920, 1080));
        let target = |process: &str| WindowTarget {
            process: process.to_string(),
            title: None,
            hwnd: None,
        };
        let issues_for = |p: &Policy, process: &str, region: Region| {
            let mut issues = Vec::new();
            check_capture_target(
                0,
                "screenshot",
                Some(&region),
                Some(&target(process)),
                p,
                screen,
                &mut issues,
            );
            issues
        };
        let off_screen = Region {
            x: 1900,
            y: 0,
            w: 100,
            h: 100,
        };
        let inside = Region {
            x: 10,
            y: 10,
            w: 100,
            h: 100,
        };

        // 拒否のプロセスと画面の外の region: 拒否と形の誤りの 2 つ
        let deny = policy(&format!("{ENABLED}[deny]\nprocesses = [\"notepad.exe\"]\n"));
        let issues = issues_for(&deny, "notepad.exe", off_screen);
        assert_eq!(issues.len(), 2, "{issues:?}");
        let codes: Vec<&str> = issues.iter().map(|x| x.code).collect();
        assert!(
            codes.contains(&ErrorKind::PolicyDenied.code())
                && codes.contains(&ErrorKind::InvalidScript.code()),
            "{issues:?}"
        );
        assert!(
            issues.iter().any(|x| x.rule == Some("deny.processes")),
            "{issues:?}"
        );

        // 許可のプロセスと画面の内側の region: issue なし
        let allow = policy(&format!(
            "{ENABLED}[allow]\nprocesses = [\"notepad.exe\"]\n"
        ));
        let issues = issues_for(&allow, "notepad.exe", inside);
        assert!(issues.is_empty(), "{issues:?}");
    }

    /// 題名での名指し (D-152): 撮影の許可が無ければ、focus / resize の title の指定と close (title が必須) は 4。
    /// rule は撮影を断った軸、hint は専用の文。title の無い focus / resize は今までどおり通る
    #[test]
    fn title_naming_needs_screenshot_permission() {
        let no_capture = policy(
            "[general]\ninput_enabled = true\ncapture_enabled = false\n[allow]\nprocesses = [\"notepad.exe\"]\n",
        );
        let with_capture = policy(
            "[general]\ninput_enabled = true\ncapture_enabled = true\n[allow]\nprocesses = [\"notepad.exe\"]\n",
        );
        let titled = [
            r#"{"type":"focus","process":"notepad.exe","title":"a"}"#,
            r#"{"type":"resize","process":"notepad.exe","title":"a","width":800,"height":600}"#,
            r#"{"type":"close","process":"notepad.exe","title":"a"}"#,
        ];
        let untitled = [
            r#"{"type":"focus","process":"notepad.exe"}"#,
            r#"{"type":"resize","process":"notepad.exe","width":800,"height":600}"#,
        ];
        for json in titled {
            let v = validate(&script(json), &no_capture, None);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{json}");
            assert_eq!(v.issues.len(), 1, "{json}: {:?}", v.issues);
            let issue = &v.issues[0];
            assert_eq!(issue.action_index, Some(0), "{json}");
            assert_eq!(issue.rule, Some("general.capture_enabled"), "{json}");
            assert!(issue.message.starts_with("題名での名指し"), "{json}");
            assert_eq!(
                issue.hint.as_deref(),
                Some(crate::hint::hint(
                    crate::hint::Hint::TitleNamingDenied,
                    crate::hint::Surface::Mcp
                )),
                "{json}"
            );
            assert!(validate(&script(json), &with_capture, None).ok(), "{json}");
        }
        for json in untitled {
            assert!(validate(&script(json), &no_capture, None).ok(), "{json}");
            assert!(validate(&script(json), &with_capture, None).ok(), "{json}");
        }
        // capture は真で allow.actions に screenshot が無い設定も、windows と同じく 4 (rule はその軸)
        let no_shot_action = policy(&format!(
            "{ENABLED}[allow]\nactions = [\"focus\", \"close\", \"resize\"]\n"
        ));
        for json in titled {
            let v = validate(&script(json), &no_shot_action, None);
            assert_eq!(v.issues.len(), 1, "{json}: {:?}", v.issues);
            assert_eq!(v.issues[0].rule, Some("allow.actions"), "{json}");
        }
        for json in untitled {
            assert!(
                validate(&script(json), &no_shot_action, None).ok(),
                "{json}"
            );
        }
        // wait_for は撮影の許可そのものが要る (D-153): 題名の名指しの判定ではなく操作の種類の判定で 4
        let wait = script(r#"{"type":"wait_for","process":"notepad.exe","title":"a"}"#);
        let wait_only = policy(&format!("{ENABLED}[allow]\nactions = [\"wait_for\"]\n"));
        let v = validate(&wait, &wait_only, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.error_kind().map(ErrorKind::exit_code), Some(4));
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("allow.actions"));
        assert!(
            v.issues[0]
                .fix
                .as_deref()
                .unwrap()
                .contains("に screenshot を足す"),
            "{:?}",
            v.issues[0].fix
        );
        let wait_and_shot = policy(&format!(
            "{ENABLED}[allow]\nactions = [\"wait_for\", \"screenshot\"]\n"
        ));
        assert!(validate(&wait, &wait_and_shot, None).ok());
    }

    /// wait_for の対象 (D-068): 撮影の総スイッチ (capture_enabled) だけで通り、input_enabled は要らない。
    /// capture_enabled = false、deny.actions、allow.actions に無い、allow.processes に無いプロセスは 4。
    /// timeout_ms は時間の予算に全額数え、文に wait_for を含む
    #[test]
    fn validate_wait_for_checks_capture_switch_actions_process_and_budget() {
        let wait = script(r#"{"type":"wait_for","process":"Notepad.exe","timeout_ms":500}"#);
        let capture_only = policy("[general]\ncapture_enabled = true\n");
        assert!(
            validate(&wait, &capture_only, None).ok(),
            "input_enabled は要らない"
        );
        let no_capture = policy("[general]\ninput_enabled = true\n");
        let v = validate(&wait, &no_capture, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("capture_enabled"),
            "{:?}",
            v.issues
        );
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"wait_for\"]\n"));
        assert_eq!(
            validate(&wait, &off, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
        let only_click = policy(&format!("{ENABLED}[allow]\nactions=[\"click\"]\n"));
        assert_eq!(
            validate(&wait, &only_click, None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "allow.actions を書いた設定では wait_for も並べないと通らない"
        );
        let allowed = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        assert!(validate(&wait, &allowed, None).ok(), "正規化して比べる");
        let other = policy(&format!("{ENABLED}[allow]\nprocesses=[\"notepad\"]\n"));
        let chrome = script(r#"{"type":"wait_for","process":"chrome.exe"}"#);
        let v = validate(&chrome, &other, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("allow.processes"),
            "{:?}",
            v.issues
        );
        assert_eq!(
            validate(&wait, &Policy::closed(), None).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "設定が無ければ wait_for も拒否"
        );
        // timeout_ms を全額数える: 500 + 余裕 1000 = 1500 は 1500 で通り、1499 では超える
        let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1500\n"));
        assert!(validate(&wait, &fits, None).ok());
        let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1499\n"));
        let v = validate(&wait, &tight, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(v.issues[0].message.contains("wait_for"), "{:?}", v.issues);
        // 上限の 600000 は既定の max_duration_ms (600000) に余裕が入らず 4
        let max = script(r#"{"type":"wait_for","process":"notepad.exe","timeout_ms":600000}"#);
        let v = validate(&max, &policy(ENABLED), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(v.issues[0].message.contains("待ちの合計"), "{:?}", v.issues);
        // 形の誤りは 3
        let blank = script(r#"{"type":"wait_for","process":" "}"#);
        assert_eq!(
            validate(&blank, &policy(ENABLED), None).error_kind(),
            Some(ErrorKind::InvalidScript)
        );
    }

    /// 1 回の待ちで通る一番長い値 (D-190、D-210。`wait-for --retry-for-ms` の 1 回分の長さでもある。D-248): 既定の設定
    /// ([limits] を書かない) で、前面の待ちだけの操作列は、上限 (`MAX_SINGLE_WAIT_MS`) と max_duration_ms から余裕を
    /// 引いた値の小さい方なら通り、その + 1 なら 4。docs/reference と `--timeout-ms` の help は 599000 と書くので、
    /// 値が変わったら直す合図に 599000 も確かめる
    #[test]
    fn validate_long_foreground_wait_value_fits_default_limits() {
        let n = crate::script::MAX_SINGLE_WAIT_MS
            .min(crate::config::Limits::default().max_duration_ms - DEADLINE_MARGIN_MS);
        assert_eq!(
            n, 599_000,
            "docs/reference と --timeout-ms の help の 599000 を直す"
        );
        let wait = |ms: u64| {
            script(&format!(
                r#"{{"type":"wait_for","process":"notepad.exe","foreground":true,"timeout_ms":{ms}}}"#
            ))
        };
        let p = policy(ENABLED);
        let v = validate(&wait(n), &p, None);
        assert!(v.ok(), "{:?}", v.issues);
        let v = validate(&wait(n + 1), &p, None);
        assert_eq!(
            v.error_kind(),
            Some(ErrorKind::PolicyDenied),
            "{:?}",
            v.issues
        );
        assert!(v.issues[0].message.contains("待ちの合計"), "{:?}", v.issues);
        // 断られても、hint だけで通る値と縮める量が分かる。fix (人間向けの設定の直し方) は今までどおり (D-210)
        assert_eq!(
            wait_cap_ms(crate::config::Limits::default().max_duration_ms),
            n
        );
        let hint = v.issues[0].hint.as_deref().expect("時間の hint");
        assert!(hint.contains("599000 ms 以下"), "{hint}");
        assert!(hint.contains("1 ms 以上縮め"), "{hint}");
        assert!(v.issues[0].fix.is_some(), "{:?}", v.issues);
    }

    /// 待ちの上限の hint は、合成した上限 (層の最小値) から縮める量と合計の上限を言い、そのとおり縮めると
    /// ちょうど通る。CLI の書き方は含まない。決まった待ちだけで超えたら、縮められないと言う (D-210)
    #[test]
    fn validate_duration_hint_says_amount_that_fits() {
        let layer = |toml: &str| {
            let cfg = Config::parse(&format!("version = 1\n{toml}")).unwrap();
            Layer::from_config(&cfg, "t").unwrap()
        };
        let p = Policy::new(vec![
            layer(&format!("{ENABLED}[limits]\nmax_duration_ms = 5000\n")),
            layer(&format!("{ENABLED}[limits]\nmax_duration_ms = 2500\n")),
        ]);
        let run = |timeout: u64| {
            validate(
                &script(&format!(
                    r#"{{"type":"wait","ms":1000}},{{"type":"wait_for","process":"notepad.exe","timeout_ms":{timeout}}}"#
                )),
                &p,
                None,
            )
        };
        let v = run(1200);
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        let hint = v.issues[0].hint.as_deref().expect("時間の hint");
        assert!(hint.contains("て 700 ms 以上縮め"), "{hint}");
        assert!(hint.contains(" 1500 ms 以下"), "{hint}");
        assert!(!hint.contains("--"), "CLI の書き方を含まない: {hint}");
        assert!(run(500).ok(), "hint の量だけ縮めると通る");
        assert_eq!(run(501).error_kind(), Some(ErrorKind::PolicyDenied));
        // 決まった待ち (close) だけで超える
        let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 2000\n"));
        let close = script(r#"{"type":"close","process":"notepad.exe","title":"a"}"#);
        let v = validate(&close, &tight, None);
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].rule, Some("limits.max_duration_ms"));
        let hint = v.issues[0].hint.as_deref().expect("時間の hint");
        assert!(hint.contains("決まった待ちは縮められない"), "{hint}");
    }

    /// 画面の待ち (D-081) は screenshot と同じ撮影の規則に通る: region の画面外は 3、全画面 (region の省略と
    /// 画面を覆う矩形) は 4、window のプロセスの拒否は 4、capture_enabled = false は 4 (input_enabled は要らない)、
    /// deny.actions の wait_stable は 4。全画面の文は操作の名前で書く。timeout_ms は時間の予算に全額数える
    #[test]
    fn validate_wait_screen_applies_capture_rules() {
        let screen = Some(Rect::new(0, 0, 3840, 2160));
        let p = policy(ENABLED);
        let part = r#""region":{"x":0,"y":0,"w":800,"h":600}"#;
        for kind in ["wait_stable", "wait_change"] {
            let s =
                |extra: &str| script(&format!(r#"{{"type":"{kind}",{extra}"timeout_ms":500}}"#));
            assert!(validate(&s(&format!("{part},")), &p, screen).ok());
            let capture_only = policy("[general]\ncapture_enabled = true\n");
            assert!(
                validate(&s(&format!("{part},")), &capture_only, screen).ok(),
                "{kind}: input_enabled は要らない"
            );
            let outside = s(r#""region":{"x":3800,"y":0,"w":100,"h":10},"#);
            assert_eq!(
                validate(&outside, &p, screen).error_kind(),
                Some(ErrorKind::InvalidScript),
                "{kind}"
            );
            let v = validate(&s(""), &p, None);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{kind}");
            assert!(
                v.issues[0].message.contains("full_screen"),
                "{:?}",
                v.issues
            );
            let whole = s(r#""region":{"x":0,"y":0,"w":3840,"h":2160},"#);
            assert_eq!(
                validate(&whole, &p, screen).error_kind(),
                Some(ErrorKind::PolicyDenied),
                "{kind}"
            );
            let win = s(r#""window":{"process":"Notepad.exe"},"#);
            assert!(validate(&win, &p, screen).ok());
            let denied = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
            let v = validate(&win, &denied, screen);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{kind}");
            assert!(
                v.issues[0].message.contains("deny.processes"),
                "{:?}",
                v.issues
            );
            let no_capture = policy("[general]\ninput_enabled = true\n");
            let v = validate(&s(&format!("{part},")), &no_capture, screen);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{kind}");
            assert!(
                v.issues[0].message.contains("capture_enabled"),
                "{:?}",
                v.issues
            );
            // 画面の大きさを読めない検証で領域の規則があれば、全画面は判定できない (文は操作の名前で書く)
            let open = policy(&format!(
                "{ENABLED}[deny]\nregions=[\"0,0,10,10\"]\n[capture]\nfull_screen = true\n"
            ));
            let v = validate(&s(""), &open, None);
            assert!(
                v.issues[0]
                    .message
                    .contains(&format!("全画面の {kind} は実行時まで判定できない")),
                "{:?}",
                v.issues
            );
            // timeout_ms を全額数える: 500 + 余裕 1000 = 1500 は 1500 で通り、1499 では超える
            let fits = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1500\n"));
            assert!(validate(&s(&format!("{part},")), &fits, screen).ok());
            let tight = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 1499\n"));
            assert_eq!(
                validate(&s(&format!("{part},")), &tight, screen).error_kind(),
                Some(ErrorKind::PolicyDenied)
            );
        }
        let off = policy(&format!("{ENABLED}[deny]\nactions=[\"wait_stable\"]\n"));
        let stable = script(&format!(r#"{{"type":"wait_stable",{part}}}"#));
        let v = validate(&stable, &off, screen);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].rule, Some("deny.actions"), "{:?}", v.issues);
        let change = script(&format!(r#"{{"type":"wait_change",{part}}}"#));
        assert!(
            validate(&change, &off, screen).ok(),
            "wait_change は別の種類"
        );
        let only_shot = policy(&format!("{ENABLED}[allow]\nactions=[\"screenshot\"]\n"));
        assert_eq!(
            validate(&stable, &only_shot, screen).error_kind(),
            Some(ErrorKind::PolicyDenied),
            "allow.actions を書いた設定では wait_stable も並べないと通らない"
        );
        // screenshot の全画面の文は今と同じ
        let open = policy(&format!(
            "{ENABLED}[deny]\nregions=[\"0,0,10,10\"]\n[capture]\nfull_screen = true\n"
        ));
        let v = validate(
            &script(r#"{"type":"screenshot","path":"a.png"}"#),
            &open,
            None,
        );
        assert_eq!(
            v.issues[0].message,
            "領域の規則があるので、全画面の screenshot は実行時まで判定できない。region を指定する"
        );
    }

    /// screenshot の window (D-053): 検証では対象のプロセスを allow / deny に通すだけで、矩形は実行時に判定する
    #[test]
    fn validate_screenshot_window_checks_process_and_defers_rect_to_runtime() {
        let shot =
            script(r#"{"type":"screenshot","path":"a.png","window":{"process":"Notepad.exe"}}"#);
        assert!(validate(&shot, &policy(ENABLED), None).ok());
        assert!(validate(&shot, &policy(ENABLED), Some(Rect::new(0, 0, 3840, 2160))).ok());
        // 領域の規則があっても、矩形は実行時に判定する (全画面の省略とは違う)
        let regions = policy(&format!("{ENABLED}[deny]\nregions=[\"0,0,10,10\"]\n"));
        let v = validate(&shot, &regions, None);
        assert!(v.ok(), "{:?}", v.issues);
        let other = policy(&format!("{ENABLED}[allow]\nprocesses=[\"chrome\"]\n"));
        let v = validate(&shot, &other, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("allow.processes"),
            "{:?}",
            v.issues
        );
        let denied = policy(&format!("{ENABLED}[deny]\nprocesses=[\"notepad\"]\n"));
        assert_eq!(
            validate(&shot, &denied, None).error_kind(),
            Some(ErrorKind::PolicyDenied)
        );
    }

    /// 撮影の保存先 (D-075): 形の誤りは設定で緩められない hint つきの 4、save_dirs の外れは hint なしの 4。
    /// `mcp:inline` は save_dirs があっても判定しない
    #[test]
    fn validate_rejects_screenshot_path_outside_shape_or_save_dirs() {
        let shot = |path: &str| {
            let j = serde_json::json!({
                "type": "screenshot", "path": path, "region": { "x": 0, "y": 0, "w": 4, "h": 4 }
            });
            script(&j.to_string())
        };
        let v = validate(&shot("a.txt"), &policy(ENABLED), None);
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].code, ErrorKind::PolicyDenied.code());
        assert_eq!(v.issues[0].action_index, Some(0));
        assert!(v.issues[0].message.contains(".png"), "{:?}", v.issues);
        assert_eq!(v.issues[0].hint.as_deref(), Some(SAVE_PATH_HINT));

        let dir = crate::testing::unique_temp_dir("validate-save-dirs");
        let p = policy(&format!(
            "{ENABLED}[capture]\nsave_dirs = ['{}']\n",
            dir.display()
        ));
        let inside = dir.join("x.png");
        let v = validate(&shot(&inside.to_string_lossy()), &p, None);
        assert!(v.ok(), "{:?}", v.issues);
        let v = validate(&shot("C:\\elsewhere\\x.png"), &p, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("capture.save_dirs"),
            "{:?}",
            v.issues
        );
        assert_eq!(v.issues[0].hint, None, "設定由来なので既定の次の手");
        assert!(validate(&shot(INLINE_PATH), &p, None).ok());
        // 全画面の省略と window の screenshot でも判定する
        let omitted = script(r#"{"type":"screenshot","path":"a.txt"}"#);
        let open = policy(&format!("{ENABLED}[capture]\nfull_screen = true\n"));
        let win = script(r#"{"type":"screenshot","path":"a.txt","window":{"process":"n.exe"}}"#);
        for s in [&omitted, &win] {
            let v = validate(s, &open, None);
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            assert!(v.issues[0].message.contains(".png"), "{:?}", v.issues);
            assert_eq!(v.issues[0].hint.as_deref(), Some(SAVE_PATH_HINT));
        }
    }

    /// target (D-226) の検査: 形の誤りと、入力の操作の無い操作列 (空を含む) は 3、許可の外のアプリは 4 (rule つき)。
    /// どれも操作列全体の誤り (action_index なし) で、文の頭が TARGET_PREFIX。正しい target は通る
    #[test]
    fn validate_target_rejects_bad_shape_denied_process_and_no_input() {
        let check = |target: &str, actions: &str, p: &Policy| {
            let s = Script::from_json(&format!(
                "{{\"version\":1,\"actions\":[{actions}],\"target\":{target}}}"
            ))
            .unwrap();
            validate(&s, p, None)
        };
        let only = |v: &Validation, why: &str| -> Issue {
            assert_eq!(v.issues.len(), 1, "{why}: {:?}", v.issues);
            let issue = v.issues[0].clone();
            assert_eq!(issue.action_index, None, "{why}");
            assert!(
                issue.message.starts_with(TARGET_PREFIX),
                "{why}: {}",
                issue.message
            );
            issue
        };
        const CLICK: &str = r#"{"type":"click","x":1,"y":1}"#;
        const FOCUS: &str = r#"{"type":"focus","process":"notepad.exe"}"#;
        // 許可の一覧がある設定で撃つ (空の process を許可の判定に回すと、4 が混ざって落ちる)
        let p = policy(&format!("{ENABLED}[allow]\nprocesses = [\"notepad\"]\n"));
        for (target, part) in [
            (r#"{"process":"  "}"#, "process が空"),
            (r#"{"process":".exe"}"#, "process が空"),
            (r#"{"process":"C:\\dir\\"}"#, "process が空"),
            (r#"{"process":"notepad.exe","hwnd":0}"#, "hwnd は 1 以上"),
        ] {
            let v = check(target, CLICK, &p);
            assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript), "{target}");
            let issue = only(&v, target);
            assert!(issue.message.contains(part), "{target}: {}", issue.message);
        }
        let denied = policy(&format!("{ENABLED}[deny]\nprocesses = [\"chrome\"]\n"));
        for (p, rule) in [(&p, "allow.processes"), (&denied, "deny.processes")] {
            let v = check(r#"{"process":"chrome.exe"}"#, CLICK, p);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{rule}");
            let issue = only(&v, rule);
            assert_eq!(issue.rule, Some(rule));
            assert!(issue.fix.is_some(), "{issue:?}");
        }
        for actions in [FOCUS, ""] {
            let v = check(r#"{"process":"notepad.exe"}"#, actions, &p);
            assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript), "{actions}");
            let issue = only(&v, actions);
            assert!(
                issue.message.contains("入力の操作"),
                "{actions}: {}",
                issue.message
            );
        }
        for target in [
            r#"{"process":"NOTEPAD"}"#,
            r#"{"process":"notepad.exe","hwnd":32}"#,
        ] {
            let v = check(target, &format!("{FOCUS},{CLICK}"), &p);
            assert!(v.ok(), "{target}: {:?}", v.issues);
        }
    }

    /// watch_responding (D-245) の検査: 形の誤りは 3、撮影の許可が無いか許可の外のアプリは 4 (rule つき)。
    /// どれも操作列全体の誤り (action_index なし) で、文の頭が WATCH_PREFIX。しきい値の両端は通る
    #[test]
    fn watch_shape_and_policy_issues_have_no_action_index() {
        let check = |watch: &str, p: &Policy| {
            let s = Script::from_json(&format!(
                r#"{{"version":1,"actions":[{{"type":"wait","ms":1}}],"watch_responding":{watch}}}"#
            ))
            .unwrap();
            validate(&s, p, None)
        };
        let only = |v: &Validation, kind: ErrorKind, why: &str| -> Issue {
            assert_eq!(v.issues.len(), 1, "{why}: {:?}", v.issues);
            assert_eq!(v.error_kind(), Some(kind), "{why}");
            let issue = v.issues[0].clone();
            assert_eq!(issue.action_index, None, "{why}");
            assert!(
                issue.message.starts_with(WATCH_PREFIX),
                "{why}: {}",
                issue.message
            );
            issue
        };
        let p = policy(&format!("{ENABLED}[allow]\nprocesses = [\"notepad\"]\n"));
        for (watch, part) in [
            (r#"{"process":"  "}"#, "process が空"),
            (r#"{"process":".exe"}"#, "process が空"),
            (r#"{"process":"notepad","hwnd":0}"#, "hwnd は 1 以上"),
            (
                r#"{"process":"notepad","threshold_ms":9}"#,
                "10 以上 60000 以下",
            ),
            (
                r#"{"process":"notepad","threshold_ms":60001}"#,
                "10 以上 60000 以下",
            ),
        ] {
            let issue = only(&check(watch, &p), ErrorKind::InvalidScript, watch);
            assert!(issue.message.contains(part), "{watch}: {}", issue.message);
        }
        let issue = only(
            &check(r#"{"process":"chrome"}"#, &p),
            ErrorKind::PolicyDenied,
            "許可の外",
        );
        assert_eq!(issue.rule, Some("allow.processes"));
        // 撮影の許可 (windows と同じ軸) が無い
        for (toml, rule) in [
            (
                "[general]\ninput_enabled = true\n".to_string(),
                "general.capture_enabled",
            ),
            (
                format!("{ENABLED}[deny]\nactions = [\"screenshot\"]\n"),
                "deny.actions",
            ),
            (
                format!("{ENABLED}[allow]\nactions = [\"wait\"]\n"),
                "allow.actions",
            ),
        ] {
            let issue = only(
                &check(r#"{"process":"notepad"}"#, &policy(&toml)),
                ErrorKind::PolicyDenied,
                rule,
            );
            assert_eq!(issue.rule, Some(rule), "{issue:?}");
            assert!(
                issue.message.contains("撮影 (screenshot) と同じ許可"),
                "{issue:?}"
            );
        }
        for ms in [10, 60_000] {
            let v = check(
                &format!(r#"{{"process":"NOTEPAD.EXE","hwnd":32,"threshold_ms":{ms}}}"#),
                &p,
            );
            assert!(v.ok(), "{ms}: {:?}", v.issues);
        }
    }

    /// 操作列に on_error (D-158) を足した形。`on_error` は screenshot の項目の JSON
    fn script_on_error(json_actions: &str, on_error: &str) -> Script {
        Script::from_json(&format!(
            "{{\"version\":1,\"actions\":[{json_actions}],\"on_error\":{{\"screenshot\":{on_error}}}}}"
        ))
        .unwrap()
    }

    /// on_error の誤りは 1 つだけで、操作列全体の誤り (action_index なし)、文の頭が ON_ERROR_PREFIX
    fn only_on_error_issue(v: &Validation) -> &Issue {
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        let issue = &v.issues[0];
        assert_eq!(issue.action_index, None, "{issue:?}");
        assert!(issue.message.starts_with(ON_ERROR_PREFIX), "{issue:?}");
        issue
    }

    /// on_error の撮影が許されない設定 (allow.actions に screenshot が無い) は、actions の screenshot と同じ拒否 (4)。
    /// 形の誤り (scale) は 3 の側
    #[test]
    fn validate_on_error_denied_screenshot_is_policy_issue() {
        let p = policy(&format!("{ENABLED}[allow]\nactions = [\"click\"]\n"));
        let shot = r#"{"path":"on-error-denied.png","window":{"process":"notepad.exe"}}"#;
        let v = validate(
            &script_on_error(r#"{"type":"click","x":1,"y":1}"#, shot),
            &p,
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        let issue = only_on_error_issue(&v);
        // actions に置いた同じ撮影の拒否と、code、rule、文 (頭を除く) が同じ
        let as_action = validate(
            &script(
                r#"{"type":"screenshot","path":"on-error-denied.png","window":{"process":"notepad.exe"}}"#,
            ),
            &p,
            None,
        );
        assert_eq!(as_action.issues.len(), 1, "{:?}", as_action.issues);
        assert_eq!(issue.code, as_action.issues[0].code);
        assert_eq!(issue.rule, as_action.issues[0].rule);
        assert_eq!(
            issue.message,
            format!("{ON_ERROR_PREFIX}{}", as_action.issues[0].message)
        );
        assert_eq!(v.on_error.as_ref().map(|_| ()), Some(()), "計画はできる");

        let bad_scale = r#"{"path":"a.png","region":{"x":0,"y":0,"w":4,"h":4},"scale":17}"#;
        let v = validate(
            &script_on_error(r#"{"type":"wait","ms":1}"#, bad_scale),
            &policy(ENABLED),
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert!(only_on_error_issue(&v).message.contains("scale"));
        assert_eq!(v.on_error, None);
    }

    /// 名指しの hwnd の 0 は、操作列の操作でも on_error の撮影の window でも invalid_script (3。D-180)
    #[test]
    fn validate_zero_hwnd_is_invalid_script() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses = [\"notepad.exe\"]\n"
        ));
        for action in [
            r#"{"type":"focus","process":"notepad.exe","hwnd":0}"#,
            r#"{"type":"close","process":"notepad.exe","title":"t","hwnd":0}"#,
            r#"{"type":"wait_for","process":"notepad.exe","hwnd":0}"#,
            r#"{"type":"screenshot","path":"a.png","window":{"process":"notepad.exe","hwnd":0}}"#,
        ] {
            let v = validate(&script(action), &p, None);
            assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript), "{action}");
            assert!(
                v.issues
                    .iter()
                    .any(|i| i.message.contains("hwnd は 1 以上")),
                "{action}: {:?}",
                v.issues
            );
        }
        let v = validate(
            &script_on_error(
                r#"{"type":"wait","ms":1}"#,
                r#"{"path":"a.png","window":{"process":"notepad.exe","hwnd":0}}"#,
            ),
            &p,
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert!(
            only_on_error_issue(&v)
                .message
                .contains("window.hwnd は 1 以上")
        );
    }

    /// 正規化で空になる process の名指しは、許可の判定 (4) より前に形の誤り (3) で断る (D-235)。on_error の撮影の
    /// window も同じ検査を通る
    #[test]
    fn validate_refuses_empty_process_name_before_policy() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses = [\"notepad.exe\"]\n"
        ));
        let v = validate(&script(r#"{"type":"focus","process":".exe"}"#), &p, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert!(
            v.issues[0].message.contains("process が空"),
            "{:?}",
            v.issues
        );
        let v = validate(
            &script_on_error(
                r#"{"type":"wait","ms":1}"#,
                r#"{"path":"a.png","window":{"process":".exe"}}"#,
            ),
            &p,
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
        assert!(
            only_on_error_issue(&v)
                .message
                .contains("window.process が空")
        );
    }

    /// on_error の撮影にも全画面の禁止 (D-049) が効く
    #[test]
    fn validate_on_error_full_screen_is_refused() {
        let screen = Rect::new(0, 0, 3840, 2160);
        for s in [None, Some(screen)] {
            let v = validate(
                &script_on_error(r#"{"type":"wait","ms":1}"#, r#"{"path":"a.png"}"#),
                &policy(ENABLED),
                s,
            );
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{s:?}");
            assert!(
                only_on_error_issue(&v).message.contains("full_screen"),
                "{:?}",
                v.issues
            );
        }
    }

    /// on_error の保存先にも capture.save_dirs (D-075) が効く
    #[test]
    fn validate_on_error_save_path_outside_save_dirs_is_refused() {
        let dir = crate::testing::unique_temp_dir("validate-on-error-save-dirs");
        let p = policy(&format!(
            "{ENABLED}[capture]\nsave_dirs = ['{}']\n",
            dir.display()
        ));
        let shot = |path: &str| {
            serde_json::json!({ "path": path, "region": { "x": 0, "y": 0, "w": 4, "h": 4 } })
                .to_string()
        };
        let v = validate(
            &script_on_error(r#"{"type":"wait","ms":1}"#, &shot("C:\\elsewhere\\x.png")),
            &p,
            None,
        );
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        let issue = only_on_error_issue(&v);
        assert!(issue.message.contains("capture.save_dirs"), "{issue:?}");
        assert_eq!(issue.rule, Some("capture.save_dirs"));
        let inside = dir.join("x.png");
        let v = validate(
            &script_on_error(
                r#"{"type":"wait","ms":1}"#,
                &shot(&inside.to_string_lossy()),
            ),
            &p,
            None,
        );
        assert!(v.ok(), "{:?}", v.issues);
    }

    /// on_error は 1 つの Capture に計画され、settle の timeout_ms が時間の上限に数えられる。
    /// 計画 (plans) は actions の分だけ
    #[test]
    fn validate_on_error_plans_one_capture_and_counts_settle_in_budget() {
        let shot =
            r#"{"path":"a.png","window":{"process":"notepad.exe"},"settle":{"timeout_ms":5000}}"#;
        let s = script_on_error(r#"{"type":"wait","ms":1}"#, shot);
        let v = validate(&s, &policy(ENABLED), None);
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(v.plans.len(), 1);
        match &v.on_error {
            Some(Step::Capture {
                path,
                window: Some(w),
                settle: Some(st),
                rect: None,
                ..
            }) => {
                assert_eq!(path, "a.png");
                assert_eq!(w.process, "notepad.exe");
                assert_eq!(st.timeout_ms, 5000);
            }
            other => panic!("{other:?}"),
        }
        // wait 1 + settle 5000 + 余裕 1000 = 6001
        let limit = |ms: u64| policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {ms}\n"));
        assert!(validate(&s, &limit(6001), None).ok());
        let v = validate(&s, &limit(6000), None);
        assert_eq!(
            v.error_kind(),
            Some(ErrorKind::PolicyDenied),
            "{:?}",
            v.issues
        );
        assert_eq!(v.issues[0].action_index, None);
        // on_error が無ければ同じ上限で通る (数えているのは on_error の settle)
        let plain = script(r#"{"type":"wait","ms":1}"#);
        assert!(validate(&plain, &limit(6000), None).ok());
        assert_eq!(validate(&plain, &limit(6000), None).on_error, None);
    }

    /// 保存先の断りの rule と fix (D-079): 形の誤りは save_path で直し方なし、save_dirs の外れはそのキーと直し方
    #[test]
    fn save_refusal_rules() {
        let cwd = Path::new("C:\\work");
        let r = check_save_target(&policy(ENABLED), "a.txt", cwd).unwrap_err();
        assert_eq!(r.rule, RULE_SAVE_PATH);
        assert_eq!(r.fix, None);
        assert_eq!(r.hint(), Some(SAVE_PATH_HINT));
        let p = policy(&format!("{ENABLED}[capture]\nsave_dirs = ['C:\\Shots']\n"));
        let r = check_save_target(&p, "C:\\elsewhere\\sub\\x.png", cwd).unwrap_err();
        assert_eq!(r.rule, "capture.save_dirs");
        assert_eq!(r.hint(), None);
        let fix = r.fix.expect("設定の層で断ったので直し方がある");
        assert!(
            fix.contains("capture.save_dirs に C:\\elsewhere\\sub を足す"),
            "{fix}"
        );
    }

    /// 問題に rule と fix が写る (D-079): 許可に無いプロセス、組み込みのキー (fix なし)、deny.actions、保存先。
    /// JSON では値があるときだけ出る
    #[test]
    fn validate_issues_carry_rule_and_fix() {
        let p = policy(&format!(
            "{ENABLED}[allow]\nprocesses=[\"calc.exe\"]\n[deny]\nactions=[\"close\"]\n"
        ));
        let v = validate(
            &script(
                r#"{"type":"focus","process":"notepad.exe"},{"type":"key","keys":"win+r"},{"type":"close","process":"calc.exe","title":"x"},{"type":"screenshot","path":"a.txt","region":{"x":0,"y":0,"w":2,"h":2}}"#,
            ),
            &p,
            None,
        );
        let first = &v.issues[0];
        assert_eq!(first.action_index, Some(0));
        assert_eq!(first.rule, Some("allow.processes"));
        let fix = first
            .fix
            .as_deref()
            .expect("基本の層で断ったので直し方がある");
        assert!(
            fix.contains("allow.processes に \"notepad.exe\" を足す"),
            "{fix}"
        );
        let at = |i: usize| v.issues.iter().find(|x| x.action_index == Some(i)).unwrap();
        assert_eq!(at(1).rule, Some(crate::policy::RULE_BUILTIN));
        assert_eq!(at(1).fix, None);
        assert_eq!(at(1).hint.as_deref(), Some(crate::policy::BUILTIN_HINT));
        assert_eq!(at(2).rule, Some("deny.actions"));
        assert!(
            at(2)
                .fix
                .as_deref()
                .unwrap()
                .contains("deny.actions から close を外す"),
            "{:?}",
            at(2)
        );
        assert_eq!(at(3).rule, Some(RULE_SAVE_PATH));
        assert_eq!(at(3).fix, None);
        let json = serde_json::to_value(&v.issues).unwrap();
        assert_eq!(json[0]["rule"], "allow.processes");
        assert!(json[0]["fix"].is_string());
        assert!(json[1].get("fix").is_none(), "{}", json[1]);
        // 形の誤りには rule も fix も出ない
        let shape = validate(&script(r#"{"type":"key","keys":"ctrl+bogus"}"#), &p, None);
        let json = serde_json::to_value(&shape.issues).unwrap();
        assert!(json[0].get("rule").is_none() && json[0].get("fix").is_none());
    }

    /// allow.keys に printscreen を書いても、key printscreen は組み込みで断る (D-141)
    #[test]
    fn validate_printscreen_is_builtin_even_when_allowed() {
        let p = policy(&format!("{ENABLED}[allow]\nkeys=[\"printscreen\"]\n"));
        let v = validate(&script(r#"{"type":"key","keys":"printscreen"}"#), &p, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        let issue = &v.issues[0];
        assert_eq!(issue.action_index, Some(0));
        assert_eq!(issue.code, ErrorKind::PolicyDenied.code());
        assert_eq!(issue.rule, Some(crate::policy::RULE_BUILTIN));
        assert_eq!(issue.hint.as_deref(), Some(crate::policy::BUILTIN_HINT));
    }

    /// 上限の判定を Policy に寄せた後も (D-079)、数と待ちの合計の問題は今の文で、操作列全体の問題 (番号なし) のまま
    #[test]
    fn validate_limit_issues_keep_message_and_whole_script_index() {
        let p = policy(&format!(
            "{ENABLED}[limits]\nmax_actions = 1\nmax_duration_ms = 1500\n"
        ));
        let v = validate(
            &script(r#"{"type":"wait","ms":400},{"type":"wait","ms":400}"#),
            &p,
            None,
        );
        assert_eq!(v.issues.len(), 2, "{:?}", v.issues);
        assert!(
            v.issues[0].message.contains("limits.max_actions (1)"),
            "{:?}",
            v.issues
        );
        assert!(
            v.issues[1]
                .message
                .contains("limits.max_duration_ms (1500)"),
            "{:?}",
            v.issues
        );
        assert!(v.issues.iter().all(|i| i.action_index.is_none()));
        // 時間の hint は時間の問題にだけ付き、最初の問題 (max_actions) の error.hint を置き換えない (D-210)
        assert_eq!(v.issues[0].hint, None);
        assert!(v.issues[1].hint.is_some(), "{:?}", v.issues);
        let e = crate::run::first_issue_error(&v, "x".into()).unwrap();
        assert_eq!(e.hint, None);
    }

    /// 既にあるファイルが PNG でなければ (名前が .png でも) 撮る前に断り、設定で緩められない hint を付ける (D-075)
    #[test]
    fn validate_rejects_screenshot_over_existing_non_png() {
        let dir = crate::testing::unique_temp_dir("validate-non-png");
        let text = dir.join("notes.png");
        std::fs::write(&text, "not a png").unwrap();
        let j = serde_json::json!({
            "type": "screenshot", "path": text.to_string_lossy(), "region": { "x": 0, "y": 0, "w": 4, "h": 4 }
        });
        let v = validate(&script(&j.to_string()), &policy(ENABLED), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("PNG ではない"),
            "{:?}",
            v.issues
        );
        assert_eq!(v.issues[0].hint.as_deref(), Some(SAVE_PATH_HINT));
        assert_eq!(std::fs::read(&text).unwrap(), b"not a png");
    }

    #[test]
    fn validate_limits_and_screen_bounds() {
        let p = policy(&format!(
            "{ENABLED}[limits]\nmax_actions = 1\nmax_duration_ms = 1500\n"
        ));
        let v = validate(
            &script(r#"{"type":"wait","ms":600},{"type":"click","x":5000,"y":5}"#),
            &p,
            Some(Rect::new(0, 0, 3840, 2160)),
        );
        assert_eq!(v.issues.len(), 3, "{:?}", v.issues);
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript));
    }

    #[test]
    fn validate_waits_equal_to_deadline_are_rejected_with_margin() {
        let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = 5000\n"));
        let at_limit = validate(&script(r#"{"type":"wait","ms":5000}"#), &p, None);
        assert_eq!(at_limit.error_kind(), Some(ErrorKind::PolicyDenied));
        let with_room = validate(&script(r#"{"type":"wait","ms":4000}"#), &p, None);
        assert!(with_room.ok(), "{:?}", with_room.issues);
    }

    #[test]
    fn validate_without_screen_cannot_approve_full_screen_capture_or_pointless_scroll_under_region_rules()
     {
        // 全画面は許す (D-049) 上で、領域の規則の分岐だけを確かめる
        let p = policy(&format!(
            "{ENABLED}[deny]\nregions=[\"0,0,10,10\"]\n[capture]\nfull_screen = true\n"
        ));
        let shot = validate(&script(r#"{"type":"screenshot","path":"a.png"}"#), &p, None);
        assert_eq!(
            shot.error_kind(),
            Some(ErrorKind::PolicyDenied),
            "{:?}",
            shot.issues
        );
        assert!(
            shot.issues[0].message.contains("実行時まで判定できない"),
            "{}",
            shot.issues[0].message
        );
        let scroll = validate(&script(r#"{"type":"scroll","clicks":1}"#), &p, None);
        assert_eq!(scroll.error_kind(), Some(ErrorKind::PolicyDenied));
        // 領域の規則が無ければ通す (全画面の撮影は設定で許す。D-049)
        let plain = policy(&format!("{ENABLED}[capture]\nfull_screen = true\n"));
        assert!(
            validate(
                &script(r#"{"type":"screenshot","path":"a.png"},{"type":"scroll","clicks":1}"#),
                &plain,
                None
            )
            .ok()
        );
    }

    const KD_ENTER: &str = r#"{"type":"key_down","keys":"enter"}"#;
    const KU_ENTER: &str = r#"{"type":"key_up","keys":"enter"}"#;

    /// 押したままの間に type、key、move、wait を挟み、最後に離す操作列は通る (D-189)
    #[test]
    fn validate_key_hold_pairs_pass() {
        let v = validate(
            &script(&format!(
                r#"{KD_ENTER},{{"type":"type","text":"a"}},{{"type":"key","keys":"k"}},{{"type":"move","x":1,"y":1}},{{"type":"wait","ms":10}},{KU_ENTER}"#
            )),
            &policy(ENABLED),
            None,
        );
        assert!(v.ok(), "{:?}", v.issues);
        assert_eq!(v.plans.len(), 6);
    }

    /// 対の崩れ、閉じ忘れ、押したままの間に送れない操作は形の誤り (3) で、添字は断った操作 (D-189)
    #[test]
    fn validate_key_hold_shape_errors() {
        let kd = |k: &str| format!(r#"{{"type":"key_down","keys":"{k}"}}"#);
        let ku = |k: &str| format!(r#"{{"type":"key_up","keys":"{k}"}}"#);
        let five_down = ["a", "b", "c", "d", "e"].map(kd).join(",");
        let five_up = ["e", "d", "c", "b", "a"].map(ku).join(",");
        let cases: Vec<(String, usize, &str)> = vec![
            (KU_ENTER.to_string(), 0, "押したままでない"),
            (format!("{KD_ENTER},{KD_ENTER},{KU_ENTER}"), 1, "同じキー"),
            (format!("{five_down},{five_up}"), 4, "4 キーまで"),
            (
                format!(r#"{KD_ENTER},{{"type":"focus","process":"target.exe"}},{KU_ENTER}"#),
                1,
                "focus を送れない",
            ),
            (
                format!(r#"{KD_ENTER},{{"type":"click","x":1,"y":1}},{KU_ENTER}"#),
                1,
                "click を送れない",
            ),
            (
                format!(r#"{KD_ENTER},{{"type":"key","keys":"enter"}},{KU_ENTER}"#),
                1,
                "key で同じキー",
            ),
            (
                format!(r#"{KD_ENTER},{{"type":"type","text":"a\nb"}},{KU_ENTER}"#),
                1,
                "type の改行かタブ",
            ),
            (
                format!(
                    r#"{},{{"type":"type","text":"a\tb"}},{}"#,
                    kd("tab"),
                    ku("tab")
                ),
                1,
                "type の改行かタブ",
            ),
            (
                format!(r#"{KD_ENTER},{{"type":"key","keys":"alt+tab"}},{KU_ENTER}"#),
                1,
                "Alt を含む",
            ),
            (KD_ENTER.to_string(), 0, "key_up されていない"),
        ];
        for (actions, index, word) in cases {
            let v = validate(&script(&actions), &policy(ENABLED), None);
            assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript), "{actions}");
            let shape: Vec<&Issue> = v
                .issues
                .iter()
                .filter(|i| i.code == ErrorKind::InvalidScript.code())
                .collect();
            assert_eq!(shape.len(), 1, "{actions}: {shape:?}");
            assert_eq!(shape[0].action_index, Some(index), "{actions}: {shape:?}");
            assert!(shape[0].message.contains(word), "{word}: {shape:?}");
        }
    }

    /// 押したままの問題は添字の位置に差し込む。後ろの操作に形の誤りがあっても、最初の問題は前の key_up を指す (D-189)
    #[test]
    fn validate_key_hold_issue_keeps_index_order() {
        let actions = format!(r#"{KU_ENTER},{{"type":"key","keys":"nosuchkey"}}"#);
        let v = validate(&script(&actions), &policy(ENABLED), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript), "{actions}");
        let indices: Vec<Option<usize>> = v.issues.iter().map(|i| i.action_index).collect();
        assert_eq!(indices, vec![Some(0), Some(1)], "{:?}", v.issues);
        let first = v.first_issue().unwrap();
        assert_eq!(first.action_index, Some(0), "{first:?}");
        assert!(first.message.contains("押したままでない"), "{first:?}");
    }

    /// key_down には deny.keys が掛かり (4)、key_up には掛からない (D-189)
    #[test]
    fn validate_key_down_obeys_deny_keys() {
        let p = policy(&format!("{ENABLED}[deny]\nkeys = [\"enter\"]\n"));
        let v = validate(&script(&format!("{KD_ENTER},{KU_ENTER}")), &p, None);
        assert_eq!(
            v.error_kind(),
            Some(ErrorKind::PolicyDenied),
            "{:?}",
            v.issues
        );
        assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
        assert_eq!(v.issues[0].action_index, Some(0));
        // 許可の名前は key (D-189): actions に key が無ければ key_down も key_up も断る
        let no_key = policy(&format!("{ENABLED}[allow]\nactions = [\"type\"]\n"));
        let v = validate(&script(&format!("{KD_ENTER},{KU_ENTER}")), &no_key, None);
        assert_eq!(
            v.error_kind(),
            Some(ErrorKind::PolicyDenied),
            "{:?}",
            v.issues
        );
        let with_key = policy(&format!("{ENABLED}[allow]\nactions = [\"key\"]\n"));
        let v = validate(&script(&format!("{KD_ENTER},{KU_ENTER}")), &with_key, None);
        assert!(v.ok(), "{:?}", v.issues);
    }

    /// key_repeat (D-256) は押したままのキーにだけ書ける。前に key_down が無い、key_up の後、別のキーは 3 で、添字は
    /// key_repeat。挟んでも、同じキーを重ねる他の操作は断ったまま。deny.keys と deny.actions は key と同じに効く
    #[test]
    fn validate_key_repeat_needs_held_key() {
        const KD: &str = r#"{"type":"key_down","keys":"up"}"#;
        const KR: &str = r#"{"type":"key_repeat","keys":"up","repeat":3,"interval_ms":500}"#;
        const KU: &str = r#"{"type":"key_up","keys":"up"}"#;
        let ok = script(&format!("{KD},{KR},{KR},{KU}"));
        let v = validate(&ok, &policy(ENABLED), None);
        assert!(v.ok(), "{:?}", v.issues);
        let sends: Vec<(&str, u32)> = v.key_repeats.iter().map(|k| (k.name, k.repeat)).collect();
        assert_eq!(
            sends,
            vec![
                ("key_down", 0),
                ("key_repeat", 3),
                ("key_repeat", 3),
                ("key_up", 0)
            ]
        );
        // 最後に押したキーでなくても繰り返せる
        let two = format!(
            r#"{KD},{{"type":"key_down","keys":"a"}},{KR},{{"type":"key_up","keys":"a"}},{KU}"#
        );
        let v = validate(&script(&two), &policy(ENABLED), None);
        assert!(v.ok(), "{:?}", v.issues);

        for (actions, index, word) in [
            (KR.to_string(), 0, "key_repeat の up は押したままでない"),
            (
                format!("{KD},{KU},{KR}"),
                2,
                "key_repeat の up は押したままでない",
            ),
            (
                format!(r#"{KD},{{"type":"key_repeat","keys":"down"}},{KU}"#),
                1,
                "key_repeat の down は押したままでない",
            ),
            (format!("{KD},{KR},{KD},{KU}"), 2, "key_down で同じキー"),
            (
                format!(r#"{KD},{KR},{{"type":"key","keys":"up"}},{KU}"#),
                2,
                "key で同じキー",
            ),
        ] {
            let v = validate(&script(&actions), &policy(ENABLED), None);
            assert_eq!(v.error_kind(), Some(ErrorKind::InvalidScript), "{actions}");
            assert_eq!(v.issues.len(), 1, "{actions}: {:?}", v.issues);
            assert_eq!(v.issues[0].action_index, Some(index), "{:?}", v.issues);
            assert!(v.issues[0].message.contains(word), "{:?}", v.issues);
        }

        // 設定の拒否は key_repeat の添字にも出る
        for deny in ["keys = [\"up\"]", "actions = [\"key\"]"] {
            let p = policy(&format!("{ENABLED}[deny]\n{deny}\n"));
            let v = validate(&ok, &p, None);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{deny}");
            for index in [1, 2] {
                assert!(
                    v.issues.iter().any(|i| i.action_index == Some(index)),
                    "{deny}: {:?}",
                    v.issues
                );
            }
        }

        // 待ちの合計 (押下の前の 6 回と key_up の後) は時間の上限に数える
        let budget = 6 * 500 + crate::plan::KEY_SETTLE_MS + DEADLINE_MARGIN_MS;
        for (max, fits) in [(budget, true), (budget - 1, false)] {
            let p = policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {max}\n"));
            let v = validate(&ok, &p, None);
            assert_eq!(v.ok(), fits, "{:?}", v.issues);
            if !fits {
                assert_eq!(v.issues[0].rule, Some("limits.max_duration_ms"));
            }
        }
    }

    /// find (D-254) の許可は撮影だけ: `allow.actions` は `screenshot` だけで通り、撮影の許可が無ければ、find と書いた文で
    /// 4 (rule は断った軸のまま)。許可の外の process も 4
    #[test]
    fn validate_find_needs_only_screenshot_permission_and_checks_process() {
        let find = script(r#"{"type":"find","process":"Notepad.exe"}"#);
        for ok in [
            "[general]\ncapture_enabled = true\n".to_string(),
            format!("{ENABLED}[allow]\nactions = [\"screenshot\"]\nprocesses = [\"notepad\"]\n"),
        ] {
            let v = validate(&find, &policy(&ok), None);
            assert!(v.ok(), "{ok}: {:?}", v.issues);
        }
        for (toml, rule) in [
            (
                "[general]\ninput_enabled = true\n".to_string(),
                "general.capture_enabled",
            ),
            (
                format!("{ENABLED}[deny]\nactions = [\"screenshot\"]\n"),
                "deny.actions",
            ),
            (
                format!("{ENABLED}[allow]\nactions = [\"wait_for\"]\n"),
                "allow.actions",
            ),
        ] {
            let v = validate(&find, &policy(&toml), None);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{toml}");
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            let issue = &v.issues[0];
            assert!(
                issue
                    .message
                    .starts_with("find は画面を読むので撮影 (screenshot) と同じ許可が要る: "),
                "{issue:?}"
            );
            assert_eq!(issue.rule, Some(rule));
        }
        // 他の操作の文には足さない
        let shot =
            script(r#"{"type":"screenshot","path":"a.png","region":{"x":0,"y":0,"w":1,"h":1}}"#);
        let v = validate(&shot, &policy("[general]\ninput_enabled = true\n"), None);
        assert!(!v.issues[0].message.contains("find"), "{:?}", v.issues);

        let other = policy(&format!("{ENABLED}[allow]\nprocesses = [\"chrome\"]\n"));
        let v = validate(&find, &other, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].rule, Some("allow.processes"));
    }

    /// find の読み直しの間も時間の予算に数え、超えたときの文に find が出る (D-254)
    #[test]
    fn validate_find_counts_reread_pause_in_duration() {
        let one = r#"{"type":"find","process":"notepad.exe"}"#;
        let two = script(&format!("{one},{one}"));
        let limit = |ms: u64| policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {ms}\n"));
        assert!(validate(&two, &limit(2000), None).ok());
        let v = validate(&two, &limit(1999), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("find の読み直しの間"),
            "{:?}",
            v.issues
        );
    }

    const SCROLL_UNTIL: &str = r#"{"type":"scroll","x":1,"y":2,"clicks":-3,"until":{"process":"Notepad.exe","element":{"name":"保存"},"timeout_ms":1000}}"#;

    /// scroll の until (D-255) は、scroll に加えて撮影の許可も要る。無ければ、until と書いた文で 4 (rule は断った軸のまま)。
    /// 許可の外の until.process も 4。until の無い scroll には掛けない
    #[test]
    fn validate_scroll_until_needs_screenshot_permission_and_checks_process() {
        let until = script(SCROLL_UNTIL);
        let plain = script(r#"{"type":"scroll","x":1,"y":2,"clicks":-3}"#);
        let ok = policy(&format!(
            "{ENABLED}[allow]\nactions = [\"scroll\", \"screenshot\"]\nprocesses = [\"notepad\"]\n"
        ));
        let v = validate(&until, &ok, None);
        assert!(v.ok(), "{:?}", v.issues);
        for (toml, rule) in [
            (
                "[general]\ninput_enabled = true\n".to_string(),
                "general.capture_enabled",
            ),
            (
                format!("{ENABLED}[deny]\nactions = [\"screenshot\"]\n"),
                "deny.actions",
            ),
            (
                format!("{ENABLED}[allow]\nactions = [\"scroll\", \"wait_for\"]\n"),
                "allow.actions",
            ),
        ] {
            let v = validate(&until, &policy(&toml), None);
            assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied), "{toml}");
            assert_eq!(v.issues.len(), 1, "{:?}", v.issues);
            let issue = &v.issues[0];
            assert!(
                issue.message.starts_with(
                    "scroll の until は画面を読むので撮影 (screenshot) と同じ許可が要る: "
                ),
                "{issue:?}"
            );
            assert_eq!(issue.rule, Some(rule));
            let v = validate(&plain, &policy(&toml), None);
            assert!(v.ok(), "until の無い scroll: {:?}", v.issues);
        }
        // 撮影だけでは回せない
        let v = validate(&until, &policy("[general]\ncapture_enabled = true\n"), None);
        assert_eq!(v.issues[0].rule, Some("general.input_enabled"));

        let other = policy(&format!("{ENABLED}[allow]\nprocesses = [\"chrome\"]\n"));
        let v = validate(&until, &other, None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert_eq!(v.issues[0].rule, Some("allow.processes"));
        assert!(validate(&plain, &other, None).ok());
    }

    /// until があっても、位置なしの scroll と領域の規則の検査はそのまま効く。timeout_ms と読み直しの間は時間の予算に
    /// 数え、超えたときの文に出る (D-255)
    #[test]
    fn validate_scroll_until_keeps_region_check_and_counts_duration() {
        let no_point = script(&SCROLL_UNTIL.replace(r#""x":1,"y":2,"#, ""));
        let regions = policy(&format!("{ENABLED}[deny]\nregions = [\"0,0,10,10\"]\n"));
        let v = validate(&no_point, &regions, None);
        assert!(
            v.issues
                .iter()
                .any(|i| i.message.contains("scroll には x と y を指定する")),
            "{:?}",
            v.issues
        );
        assert!(validate(&no_point, &policy(ENABLED), None).ok());

        let until = script(SCROLL_UNTIL);
        let limit = |ms: u64| policy(&format!("{ENABLED}[limits]\nmax_duration_ms = {ms}\n"));
        assert!(validate(&until, &limit(2500), None).ok());
        let v = validate(&until, &limit(2499), None);
        assert_eq!(v.error_kind(), Some(ErrorKind::PolicyDenied));
        assert!(
            v.issues[0].message.contains("scroll の until"),
            "{:?}",
            v.issues
        );
    }
}
