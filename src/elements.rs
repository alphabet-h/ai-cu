//! UI Automation の要素 (D-054)。純粋な型と判定だけ。COM は `win32::uia` に閉じ込める。

use serde::Serialize;

use crate::geometry::{Point, Rect};

/// UI Automation の要素 (`find` と `text` の出力)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UiElement {
    pub name: String,
    /// 種類 (snake_case。例 `button`、`edit`、`document`、`window`)
    #[serde(rename = "type")]
    pub control_type: String,
    pub automation_id: String,
    pub class: String,
    /// 画面上の矩形 (物理ピクセル)。無ければ None
    pub rect: Option<Rect>,
    pub enabled: bool,
    pub offscreen: bool,
    /// center が祖先 (問い合わせの窓まで) か仮想画面の矩形の外 (器に切られて見えていない見込み)。find と wait_for の
    /// 要素の条件の読み (`reads_clipped`) でだけ判定し、それ以外は false。JSON には真のときだけ出す (D-176)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clipped: bool,
    /// キーボードのフォーカスを持つか (UIA の HasKeyboardFocus)。find の問い合わせの経路でだけ読み、
    /// `tree` (describe) では読まずに false のまま (D-089)
    pub focused: bool,
    /// パスワードの要素か (UIA の IsPassword)。find の経路でだけ読み、tree (describe) では読まずに false のまま。
    /// 読めなければ false (D-090)
    pub password: bool,
    /// トグルの状態 (`"off"` / `"on"` / `"indeterminate"`)。状態はパターンを持つ要素で、find の結果に入るときだけ
    /// 読む。パターンが無いか読めなければ None (欄ごと出さない。D-089)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle: Option<String>,
    /// 選ばれているか (SelectionItemPattern)。読み方は `toggle` と同じ (D-089)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// 開閉の状態 (`"collapsed"` / `"expanded"` / `"partially_expanded"` / `"leaf_node"`)。読み方は `toggle` と同じ (D-089)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<String>,
    /// 文字列 (`with_text` のときだけ読む)。持たない要素は None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl UiElement {
    /// 矩形の中心 (クリックに渡す点)
    pub fn center(&self) -> Option<Point> {
        self.rect.as_ref().map(Rect::center)
    }

    /// 画面外で矩形も無い (押せる位置が無い。窓の枠の最小化・最大化・閉じるのボタンなど。D-228)
    fn unplaced(&self) -> bool {
        self.offscreen && self.rect.is_none()
    }
}

/// 要素の絞り込み。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElementQuery {
    /// 名前の部分一致 (大文字小文字を無視)
    pub name: Option<String>,
    /// 名前の完全一致 (大文字小文字を区別。出力で切る前の名前と比べる。`name` とは AND。D-195)
    pub name_exact: Option<String>,
    /// 種類 (snake_case)
    pub control_type: Option<String>,
    /// automation_id の完全一致 (大文字小文字を区別。D-089)
    pub automation_id: Option<String>,
    /// キーボードのフォーカスを持つ要素だけ (D-089)
    pub focused: bool,
    /// 一致した要素の上限 (超えた分は捨てて truncated を立てる)
    pub limit: usize,
    /// 文字列を読む。一致した要素のうち、文字列を持つ最初の 1 つだけを (文字列つきで) 返して打ち切る。
    /// パスワードの要素は文字列を持っていても飛ばす (`skips_text_of_password`、D-090)
    pub with_text: bool,
    /// どれかの部分一致 (大文字小文字を無視)。空なら判定しない。`name` とは AND。D-169
    pub name_any: Vec<String>,
    /// 名前を拾うだけの読み (wait_for の trace。D-169)。窓の根 (名前が題名) は生存だけを見て結果に入れず、
    /// 当たった要素のフォーカス・パスワード・状態を読まない (名前・種類・矩形は今どおり describe で読む)。
    /// 立てるのは `with_text: false` かつ `focused: false` の組だけ (実装置の `query_elements_with` が debug_assert で見る)
    pub names_only: bool,
}

/// `find` が返す要素の上限 (`limit`) の既定。CLI と MCP で同じ値 (D-254)
pub const FIND_LIMIT_DEFAULT: usize = 50;
/// `find` の `limit` に書ける最大。CLI と MCP で同じ値 (D-254)
pub const FIND_LIMIT_MAX: usize = 1000;

/// `name_exact` が空文字か (D-195)。空の名前の完全一致は名前の無い要素に広く当たるので、使い方の誤りとして断る。
/// 真は `Some("")` だけで、空白だけの文字列 (名前が空白だけの要素はありうる) と None は偽。
/// 判定はここ 1 か所に置き、終了コードと文は呼び手が決める
pub fn name_exact_is_empty(x: Option<&str>) -> bool {
    x == Some("")
}

/// `automation_id` が空文字か (D-089)。真は `Some("")` だけ。`name_exact_is_empty` と同じく、判定はここ 1 か所に
/// 置き、終了コードと文は呼び手が決める
pub fn automation_id_is_empty(automation_id: Option<&str>) -> bool {
    automation_id == Some("")
}

impl ElementQuery {
    /// 文字列を読む問い合わせ (`text` の道具と `wait_for` の文字列の条件。D-054、D-068)。
    /// `with_text` では実装置 (src/win32/uia.rs の `consider`) もモックも `limit` を見ずに、文字列を持つ最初の要素で
    /// 打ち切るので、`limit` は形式上の値。パスワードの要素は文字列を持っていても飛ばす
    /// (`skips_text_of_password`、D-090)
    pub fn for_text(name: Option<String>, control_type: Option<String>) -> ElementQuery {
        ElementQuery {
            name,
            name_exact: None,
            control_type,
            automation_id: None,
            focused: false,
            limit: 200,
            with_text: true,
            name_any: Vec::new(),
            names_only: false,
        }
    }

    /// フォーカス以外の判定: 名前の部分一致 (大文字小文字を無視)、名前の完全一致 (`name_exact`。大文字小文字を
    /// 区別し、切る前の名前との `==`。D-195)、名前のどれかの部分一致 (`name_any`。OR で、
    /// 大文字小文字を無視。空なら判定しない。D-169)、種類の一致、automation_id の完全一致 (大文字小文字を区別) の AND。
    /// 判定の本体はここ 1 か所 (D-089)。実装置はフォーカスを読む前にこれで捨てる
    pub fn matches_except_focus(&self, e: &UiElement) -> bool {
        let lower = e.name.to_lowercase();
        let name_ok = self
            .name
            .as_deref()
            .is_none_or(|n| lower.contains(&n.to_lowercase()));
        let exact_ok = self.name_exact.as_deref().is_none_or(|x| e.name == x);
        let any_ok = self.name_any.is_empty()
            || self
                .name_any
                .iter()
                .any(|n| lower.contains(&n.to_lowercase()));
        let type_ok = self
            .control_type
            .as_deref()
            .is_none_or(|t| e.control_type == t);
        let aid_ok = self
            .automation_id
            .as_deref()
            .is_none_or(|a| e.automation_id == a);
        name_ok && exact_ok && any_ok && type_ok && aid_ok
    }

    /// 要素の判定 (`matches_except_focus` にフォーカスを足したもの)。実装置もモックもこれで結果に入れるかを決める
    pub fn matches_element(&self, e: &UiElement) -> bool {
        self.matches_except_focus(e) && (!self.focused || e.focused)
    }

    /// 状態 (toggle / selected / expanded) を読む問い合わせか。文字列を読む問い合わせ (`text` と `wait_for` の
    /// 文字列の条件) では読まない。`names_only` の読みでも読まない (D-169)。実装置 (src/win32/uia.rs の `consider`) と
    /// モックがこれで分ける (D-089)
    pub fn reads_states(&self) -> bool {
        !self.with_text && !self.names_only
    }

    /// 祖先をたどって clipped を判定する問い合わせか (今は `reads_states` と同じ値。text と wait_for の trace では
    /// たどらない)。実装置 (src/win32/uia.rs) とモックがこれで分ける (D-176)
    pub fn reads_clipped(&self) -> bool {
        self.reads_states()
    }

    /// 結果に入れる要素のフォーカスとパスワードを読む問い合わせか。`names_only` の読みでは読まない (focused・password は
    /// false のまま)。実装置 (src/win32/uia.rs の `consider`) とモックがこれで分ける。D-169
    pub fn reads_focus_and_password(&self) -> bool {
        !self.names_only
    }

    /// 文字列を読む問い合わせで、パスワードの要素 (`password` が真) を読まずに飛ばすか。判定の本体はここ 1 か所
    /// (D-090)。実装置 (src/win32/uia.rs の `consider`) とモックがこれを呼び、真なら文字列を読まずに
    /// `Elements::password_skipped` に数える
    pub fn skips_text_of_password(&self, password: bool) -> bool {
        self.with_text && password
    }
}

/// UIA の ToggleState の値を名前にする (Microsoft Learn「ToggleState enumeration (uiautomationcore.h)」:
/// Off 0、On 1、Indeterminate 2)。知らない値は None (D-089)
pub fn toggle_state_name(v: i32) -> Option<&'static str> {
    match v {
        0 => Some("off"),
        1 => Some("on"),
        2 => Some("indeterminate"),
        _ => None,
    }
}

/// UIA の ExpandCollapseState の値を名前にする (Microsoft Learn「ExpandCollapseState enumeration
/// (uiautomationcore.h)」: Collapsed 0、Expanded 1、PartiallyExpanded 2、LeafNode 3)。知らない値は None (D-089)
pub fn expand_collapse_state_name(v: i32) -> Option<&'static str> {
    match v {
        0 => Some("collapsed"),
        1 => Some("expanded"),
        2 => Some("partially_expanded"),
        3 => Some("leaf_node"),
        _ => None,
    }
}

/// `ui_elements` の結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Elements {
    pub elements: Vec<UiElement>,
    /// 上限で打ち切った
    pub truncated: bool,
    /// 一覧の取得の後に消えて読めなかった要素の数 (飛ばした)
    pub skipped: usize,
    /// 文字列を読む問い合わせで、パスワードの要素なので読まずに飛ばした数 (D-090)
    pub password_skipped: usize,
    /// 文字列を読む問い合わせで、一致したが文字列を持たなかった子孫の要素の数 (文字列を持つ最初の要素より前の分。
    /// 窓の根は数えない。D-154)。パスワードで飛ばした要素は `password_skipped` に数え、ここには入れない
    pub textless: usize,
}

/// 一致したが文字列 (値) を持たない要素の数の文。`wait_for` の時間切れと `text` の 13 の message が、
/// これに次の手の句を足す (字面を 1 か所にそろえる。D-154)
pub fn textless_note(n: usize) -> String {
    format!("一致した要素 {n} 個は文字列 (値) を持たない")
}

/// CR / CRLF を LF にそろえる。要素の文字列 (`first_text`) と、`wait_for` の `text` の条件の両方に掛けて、
/// 呼び手が CRLF で書いても画面の表示と比べられるようにする (D-068)
pub fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// 読んだ要素の列から、最初に文字列を持つ要素と、その文字列を CR / CRLF を LF にそろえたもの。無ければ None。
/// `text` の道具と `wait_for` で共有する判定 (D-054、D-068)
pub fn first_text(elements: &[UiElement]) -> Option<(&UiElement, String)> {
    elements
        .iter()
        .find_map(|e| e.text.as_ref().map(|t| (e, t)))
        .map(|(e, t)| (e, normalize_newlines(t)))
}

/// `text` の本文の上限 (字。Rust の `char` の数) の既定 (D-102)
pub const TEXT_MAX_CHARS_DEFAULT: usize = 20_000;
/// `text` の本文の上限の最大 (範囲は 1〜これ。メモリと JSON の大きさの歯止め。D-102)
pub const TEXT_MAX_CHARS_MAX: usize = 1_000_000;
/// 要素の JSON の `name` の上限 (字)。超えたら先頭だけを残し、`name_truncated: true` を足す (「…」は付けない。D-102)
pub const ELEMENT_NAME_MAX_CHARS: usize = 500;

/// 文字列を先頭 `max` 個の `char` に切る。戻り値は (切った文字列、切ったか、元の `char` の数)。
/// `max` 以下ならそのまま返す。`char` 単位なのでサロゲートペアの途中では切れない
/// (結合文字の列の途中では切れうるが、文字列としては壊れない。D-102)
pub fn truncate_chars(s: &str, max: usize) -> (String, bool, usize) {
    let total = s.chars().count();
    if total <= max {
        return (s.to_string(), false, total);
    }
    (s.chars().take(max).collect(), true, total)
}

/// 要素の JSON (`find` / `text` の出力と `wait_for` の `waited[]` で共有)。`rect` の中心を `center` (`{x, y}` か null) で
/// 足し、文字列 (`text`) は落とす (文字列は `text` の道具が別に返す。`waited[]` には入れない)。
/// `name` は先頭 `ELEMENT_NAME_MAX_CHARS` 字に切り、切った要素にだけ `name_truncated: true` を足す (絞り込みは
/// 切る前の全文で済んでいる。D-102)
pub fn element_json(e: &UiElement) -> serde_json::Value {
    let mut v = serde_json::to_value(e).expect("UiElement は JSON にできる");
    v["center"] = e.center().map_or(
        serde_json::Value::Null,
        |p| serde_json::json!({ "x": p.x, "y": p.y }),
    );
    let (name, name_truncated, _) = truncate_chars(&e.name, ELEMENT_NAME_MAX_CHARS);
    v["name"] = serde_json::Value::String(name);
    if name_truncated {
        v["name_truncated"] = serde_json::Value::Bool(true);
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("text");
    }
    v
}

/// clipped を判定するときに上る祖先の段の上限 (実装置。超えたら根に着かなかったとして印を付けない。D-176)
pub const CLIP_ANCESTORS_MAX: usize = 64;

/// clipped の印の意味と次の手 (欄の形に依らない句。呼び手が読む面に埋め込む。D-176)
pub const CLIPPED_NOTE: &str = "clipped は要素の中心が祖先 (スクロールの器、窓) か画面の矩形の外で、見えていない見込み。押す前に scroll で送って引き直すか shot で確かめる";

/// `wait_for` が満たした回に数える、条件に合う要素の上限 (D-195)。超えたら結果の `matches` はこの値で、
/// `matches_truncated` が立つ
pub const WAIT_MATCHES_CAP: usize = 10;

/// `waited[].matches` の読み方の文 (D-195)。操作列の schema の備考と MCP の wait_for の説明に同じ文を出す。
/// 上限の数は `WAIT_MATCHES_CAP` から作る
pub fn wait_matches_note() -> String {
    format!(
        "要素の条件 (text 無し) が「ある」で満たされると waited[].matches に、条件に合う要素の数が出る ({WAIT_MATCHES_CAP} まで。超えたら matches_truncated。absent の待ちと、数が確かでない回は出ない)。複数なら element は最初の要素なので、name_exact・type で絞る"
    )
}

/// `find` の結果が空のとき (focused の問い合わせを除く。focused の空は `FIND_FOCUS_UNSEEN_NOTE`。D-253)、`note` の頭に
/// 置く文 (D-183)。
/// 空を「要素が無い」と読み違えないための手がかり。CLI と MCP で同じ文なので、コマンドの書き方を含まない
pub const FIND_EMPTY_NOTE: &str = "一致する要素が今の木に無かっただけで、無いとは限らない。起動・scroll・前面化の直後に空になり、待つか別の部分文字列や種類で引き直すと取れた事例がある (原因は未確認)。現れるのを待つなら wait_for (要素の name を条件に。type だけだと窓の枠のボタンで満たされうる)、何があるかは tree で見る。名前 (name) は大文字小文字だけを無視した部分一致、name_exact は完全一致。";

/// focused で絞った `find` の結果が空で、対象の窓が前面のとき、`note` の頭に置く文 (D-253)。空を「フォーカスが無い」と
/// 読み違えないための手がかり。CLI と MCP で同じ文なので、コマンドの書き方を含まない
pub const FIND_FOCUS_UNSEEN_NOTE: &str = "窓は前面だが、条件に合うフォーカスの要素を読めなかった。フォーカスが無いとは限らない。名前や種類などでも絞っているなら、focused だけで引き直す。それでも空なら、アプリがフォーカスの場所を UI Automation に出していないことがある (最小化して戻し、前面にし直すと出るようになったアプリの事例がある)。";

/// `typed_into` の要素が前面の窓そのものだったとき、その件の `note` に入れる文 (D-253)。「ボタンや欄のフォーカスは
/// 返らない」と読み違えないための手がかり。CLI と MCP で同じ文なので、コマンドの書き方を含まない
pub const TYPED_INTO_WINDOW_NOTE: &str = "フォーカスの要素が窓そのものだった。中の欄やボタンにフォーカスが無いのか、アプリがその場所を UI Automation に出していないのかは、ここからは分からない。打った先は text か撮影で確かめる (最小化して戻し、前面にし直すと場所が出るようになったアプリの事例がある)。同じ結果の後の件には付けない";

/// `find` の結果が位置の無い要素だけのとき (focused の問い合わせと、上限で切れた結果を除く)、`note` の頭に置く文
/// (D-228)。枠のボタンだけの結果を「中身が無い」と読み違えないための手がかり
pub const FIND_UNPLACED_NOTE: &str = "返した要素はどれも画面外で矩形が無く (窓の最小化・最大化・閉じるのボタンなど)、押せる位置が無い。求める要素が今の木に無いだけのことがあり、無いとは限らない。起動の直後にこうなり、後で引き直すと取れた事例がある (原因は未確認)。現れるのを待つなら wait_for (中身の要素の name を条件に。type だけだと窓の枠のボタンで満たされうる)、何があるかは tree で見る。一覧の画面外の項目なら scroll で送って引き直す。";

/// 1 回目の読みが薄い (find は空か位置の無い要素だけ、tree は窓の枠だけ。`FindYield::needs_hint`、
/// `TreeYield::needs_hint`) とき、2 回目の読みの前に置く間
/// (D-185、D-228)。入力や前面化の直後の UIA の木の組み直しを待つ見込みの長さ (足りるかは未確認)
pub const REREAD_PAUSE_MS: u64 = 500;

/// 1 回目の読みにこれ以上かかったら、薄い結果でも読み直さない (D-185、D-228)。
/// 最悪の長さを 1 回目 + 間 + 2 回目の上限 (UIA の 30 秒。D-104) に収めるため
pub const REREAD_MAX_FIRST_MS: u64 = 5000;

/// 1 回目の読みが空で、読み直すと取れたときに `note` の頭に置く文 (D-185)。「500 ms」は
/// `REREAD_PAUSE_MS` の値 (テストで照らす)
pub const FIND_REREAD_HIT_NOTE: &str = "1 回目の読みは空で、500 ms 置いて読み直すと取れた (入力や前面化の直後は木が組み直しの途中のことがある。原因は未確認)。";

/// 読み直しても空だったときに、`FIND_EMPTY_NOTE` の前に置く文 (D-185)。「500 ms」は `REREAD_PAUSE_MS` の値
pub const FIND_REREAD_EMPTY_NOTE: &str = "500 ms 置いて 1 回読み直したが空だった。";

/// 1 回目の読みが位置の無い要素だけで、読み直すと他の要素が取れたときに `note` の頭に置く文 (D-228)。
/// 「500 ms」は `REREAD_PAUSE_MS` の値
pub const FIND_REREAD_HIT_UNPLACED_NOTE: &str = "1 回目の読みは画面外で矩形の無い要素だけで、500 ms 置いて読み直すと他の要素が取れた (起動の直後は木が組み直しの途中のことがある。原因は未確認)。";

/// 読み直した結果が位置の無い要素だけだったときに、`FIND_UNPLACED_NOTE` の前に置く文 (D-228)。
/// 「500 ms」は `REREAD_PAUSE_MS` の値
pub const FIND_REREAD_UNPLACED_NOTE: &str =
    "500 ms 置いて 1 回読み直したが、返した要素に押せる位置のあるものは無かった。";

/// 同じ run の `find` が返す要素の合計の上限に達したとき、その件の `note` の頭に置く文 (D-254)。数は
/// `run::MAX_FOUND_ELEMENTS_PER_RUN` (テスト `found_run_cap_note_matches_limit` で照らす)
pub const FOUND_RUN_CAP_NOTE: &str = "同じ run で返す要素の上限 (1000 個) に達したので、この結果は途中で切れている (elements が空でも、無いとは限らない)。limit を小さくするか、element で絞るか、run を分ける。";

/// `find` の 1 回の読みの結果の種類 (D-228)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindYield {
    /// 一致する要素が無い
    Empty,
    /// 1 つ以上あり、どれも画面外で矩形が無い
    Unplaced,
    /// `Unplaced` と同じだが、上限で切れている (返していない一致がある)
    UnplacedCut,
    /// それ以外 (位置のある要素を含む)
    Ordinary,
}

impl Elements {
    /// 結果の種類。要素の欄だけで決め、名前や種類で枠のボタンを当てない (名前は表示言語に依る。D-228)
    pub fn find_yield(&self) -> FindYield {
        if self.elements.is_empty() {
            FindYield::Empty
        } else if !self.elements.iter().all(UiElement::unplaced) {
            FindYield::Ordinary
        } else if self.truncated {
            FindYield::UnplacedCut
        } else {
            FindYield::Unplaced
        }
    }
}

impl FindYield {
    /// 薄い結果で、読み直しと手がかりの文が要るか。focused の問い合わせは対象にしない (空も、フォーカスの要素が
    /// 画面外なのも正常な結果。空には、窓が前面のときだけ別の文を出す。`focus_unseen`、D-253)。切れた結果は、
    /// 他にも一致があると `truncated` で分かるので要らない (D-183、D-185、D-228)
    pub fn needs_hint(self, focused: bool) -> bool {
        !focused && matches!(self, FindYield::Empty | FindYield::Unplaced)
    }

    /// focused の問い合わせで、フォーカスの要素が 1 つも読めなかったか (D-253)。真でも、文を出すのは対象の窓が
    /// 前面のときだけ (`find_note_head`)
    pub fn focus_unseen(self, focused: bool) -> bool {
        focused && self == FindYield::Empty
    }
}

/// 1 回目の読みの後に読み直すか (D-185、D-228)。結果が薄く (`thin`。`FindYield::needs_hint`、
/// `TreeYield::needs_hint`)、1 回目の読みが
/// `REREAD_MAX_FIRST_MS` より短いときだけ真
pub fn should_reread(thin: bool, first_read_ms: u64) -> bool {
    thin && first_read_ms < REREAD_MAX_FIRST_MS
}

/// `find` の `note` の頭の文 (D-183、D-185、D-228、D-253)。`reread` は、読み直したなら 2 回目の種類、読み直さなければ
/// `None`。`in_front` は対象の窓が前面か (focused の空にだけ効く。前面でない窓の空は正常な結果)。1 回目に手がかりが
/// 要らなければ空の文字列。読み直して位置の無い要素だけなら、上限で切れていても「取れた」と言わない
pub fn find_note_head(
    first: FindYield,
    reread: Option<FindYield>,
    focused: bool,
    in_front: bool,
) -> String {
    if first.focus_unseen(focused) && in_front {
        return FIND_FOCUS_UNSEEN_NOTE.to_string();
    }
    if !first.needs_hint(focused) {
        return String::new();
    }
    let first_empty = first == FindYield::Empty;
    match reread {
        None if first_empty => FIND_EMPTY_NOTE.to_string(),
        None => FIND_UNPLACED_NOTE.to_string(),
        Some(FindYield::Ordinary) if first_empty => FIND_REREAD_HIT_NOTE.to_string(),
        Some(FindYield::Ordinary) => FIND_REREAD_HIT_UNPLACED_NOTE.to_string(),
        Some(FindYield::Empty) => format!("{FIND_REREAD_EMPTY_NOTE}{FIND_EMPTY_NOTE}"),
        Some(FindYield::Unplaced | FindYield::UnplacedCut) => {
            format!("{FIND_REREAD_UNPLACED_NOTE}{FIND_UNPLACED_NOTE}")
        }
    }
}

/// 要素の矩形の中心が、空でない祖先の矩形のどれかの外にあるか (D-176)。矩形が無ければ偽。
/// 大きさ 0 の祖先 (配置だけの入れ物) は判定に使わない
pub fn center_clipped(rect: Option<Rect>, ancestors: &[Rect]) -> bool {
    let Some(c) = rect.map(|r| r.center()) else {
        return false;
    };
    ancestors.iter().any(|a| !a.is_empty() && !a.contains(c))
}

/// 祖先の読みの結末から clipped の印を決める (D-176)。問い合わせの根 (窓) に着かなかった読み (`reached_root` が偽)
/// では印を付けない。着いたら祖先の後に仮想画面 (`screen`。読めなければ None) を足して `center_clipped` で見る
pub fn clip_verdict(
    rect: Option<Rect>,
    ancestors: &[Rect],
    reached_root: bool,
    screen: Option<Rect>,
) -> bool {
    if !reached_root {
        return false;
    }
    let mut all: Vec<Rect> = ancestors.to_vec();
    all.extend(screen);
    center_clipped(rect, &all)
}

/// UIA の control type の id と snake_case の名前 (UIAutomationClient.h の UIA_*ControlTypeId)。
const CONTROL_TYPES: [(i32, &str); 41] = [
    (50000, "button"),
    (50001, "calendar"),
    (50002, "check_box"),
    (50003, "combo_box"),
    (50004, "edit"),
    (50005, "hyperlink"),
    (50006, "image"),
    (50007, "list_item"),
    (50008, "list"),
    (50009, "menu"),
    (50010, "menu_bar"),
    (50011, "menu_item"),
    (50012, "progress_bar"),
    (50013, "radio_button"),
    (50014, "scroll_bar"),
    (50015, "slider"),
    (50016, "spinner"),
    (50017, "status_bar"),
    (50018, "tab"),
    (50019, "tab_item"),
    (50020, "text"),
    (50021, "tool_bar"),
    (50022, "tool_tip"),
    (50023, "tree"),
    (50024, "tree_item"),
    (50025, "custom"),
    (50026, "group"),
    (50027, "thumb"),
    (50028, "data_grid"),
    (50029, "data_item"),
    (50030, "document"),
    (50031, "split_button"),
    (50032, "window"),
    (50033, "pane"),
    (50034, "header"),
    (50035, "header_item"),
    (50036, "table"),
    (50037, "title_bar"),
    (50038, "separator"),
    (50039, "semantic_zoom"),
    (50040, "app_bar"),
];

/// control type の id を名前にする。未知なら `control_type_<id>`
pub fn control_type_name(id: i32) -> String {
    CONTROL_TYPES
        .iter()
        .find(|(i, _)| *i == id)
        .map_or_else(|| format!("control_type_{id}"), |(_, n)| (*n).to_string())
}

/// 種類の名前を正規化する (大文字小文字と `-` / 空白 / `_` の違いを無視)。未知なら None
pub fn parse_control_type(s: &str) -> Option<&'static str> {
    let norm: String = s.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    let joined = norm.replace('_', "");
    CONTROL_TYPES
        .iter()
        .map(|(_, n)| *n)
        .find(|n| *n == norm || n.replace('_', "") == joined)
}

/// 種類の名前の一覧 (`--help` と schema 用)
pub fn control_type_names() -> Vec<&'static str> {
    CONTROL_TYPES.iter().map(|(_, n)| *n).collect()
}

/// `tree` の深さの既定 (根が 0。D-084)
pub const TREE_DEPTH_DEFAULT: usize = 8;
/// `tree` の深さの上限 (範囲は 1〜これ)
pub const TREE_DEPTH_MAX: usize = 50;
/// `tree` の行の既定の上限
pub const TREE_LIMIT_DEFAULT: usize = 200;
/// `tree` の行の上限の最大 (範囲は 1〜これ)
pub const TREE_LIMIT_MAX: usize = 2000;
/// `tree` が試す要素の上限 (読めた要素と読めなかった要素の和。時間の上限)
pub const TREE_MAX_NODES: usize = 5000;
/// 名前をこの文字数 (char) を超えたら切る (79 文字 + `…`)
const TREE_NAME_MAX_CHARS: usize = 80;

/// `tree` の出力の `note` (CLI と MCP で共有。D-084)
pub const TREE_NOTE: &str = "@x,y は要素の中心 (物理ピクセル) で、そのまま click X Y に渡せる。\
名前の無い pane / group / custom と画面外の要素は畳んである (all で全部)。\
truncated は行 (limit) か、たどる要素の上限で切ったこと。depth_cut が 0 でなければ depth を上げると深く見える。\
skipped が 0 でなければ、読めなかった要素か枝があり、木の一部が欠けている。矩形や automation_id は find で引く";

/// 木の 1 要素 (前順。根が深さ 0)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub depth: usize,
    pub element: UiElement,
}

/// `walk_tree` の結果 (D-084)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiTree {
    /// 読めた要素 (前順。根が深さ 0)
    pub nodes: Vec<TreeNode>,
    /// 深さの上限の要素で、子を持つのにたどらなかったものの数
    pub depth_cut: usize,
    /// 試した要素が上限に達した後に、まだたどる要素があった (そこで止めた)
    pub node_cap_hit: bool,
    /// 読めなかった要素と、子や兄弟を取れずにたどれなかった枝の数
    pub skipped: usize,
}

/// `tree` の結果が窓の枠だけのとき (欠けのある木を除く)、`note` の頭に置く文 (D-228)。
/// 枠だけの木を「中身が無い」と読み違えないための手がかり。CLI と MCP で同じ文なので、コマンドの書き方を含まない
pub const TREE_FRAME_ONLY_NOTE: &str = "窓とその枠 (タイトルバー、システムのメニューなど) の他に、位置のある要素が今の木に無い。無いとは限らない。起動の直後にこうなり、少し後の読みで中身が取れた事例がある (原因は未確認)。少し待って tree を引き直すか、wait_for (中身の要素の name を条件に) で待つ。続くなら中身を UI Automation に出さないアプリの見込みなので、shot で見る。";

/// 1 回目の木が窓の枠だけで、読み直すと中身が取れたときに `note` の頭に置く文 (D-228)。
/// 「500 ms」は `REREAD_PAUSE_MS` の値 (テストで照らす)
pub const TREE_REREAD_HIT_NOTE: &str = "1 回目の読みは窓とその枠だけで、500 ms 置いて読み直すと中身が取れた (起動の直後は木が組み直しの途中のことがある。原因は未確認)。";

/// 読み直しても窓の枠だけだったときに、`TREE_FRAME_ONLY_NOTE` の前に置く文 (D-228)。
/// 「500 ms」は `REREAD_PAUSE_MS` の値
pub const TREE_REREAD_SAME_NOTE: &str = "500 ms 置いて 1 回読み直したが、窓とその枠だけだった。";

/// `tree` の 1 回の読みの結果の種類 (D-228)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeYield {
    /// 根の他は窓の枠だけ (根だけの木も含む)
    FrameOnly,
    /// 読めた要素は `FrameOnly` と同じだが、木に欠けがある (欠けた所に中身を持ちうる)
    FrameOnlyCut,
    /// それ以外 (中身のある木と、根の無い木)
    Ordinary,
}

impl UiTree {
    /// 木の種類 (D-228)。根以外の読めた要素がどれも、`title_bar` とその子孫か、画面外で矩形の無い要素なら枠だけ。
    /// 畳む前の木で見る。欠けは、要素の上限で止めた、読めなかった要素か枝がある、深さの上限で切った子があって
    /// `title_bar` の外に位置の無い要素がある (切った子がその下にありうる)、のどれか
    pub fn tree_yield(&self) -> TreeYield {
        let mut nodes = self.nodes.iter();
        if nodes.next().is_none() {
            return TreeYield::Ordinary;
        }
        // 前順なので、入ったタイトルバーより深い間はその子孫
        let mut title_bar: Option<usize> = None;
        let mut unplaced_outside = false;
        for n in nodes {
            if title_bar.is_some_and(|depth| n.depth > depth) {
                continue;
            }
            title_bar = None;
            if n.element.control_type == "title_bar" {
                title_bar = Some(n.depth);
            } else if n.element.unplaced() {
                unplaced_outside = true;
            } else {
                return TreeYield::Ordinary;
            }
        }
        if self.node_cap_hit || self.skipped != 0 || (self.depth_cut != 0 && unplaced_outside) {
            TreeYield::FrameOnlyCut
        } else {
            TreeYield::FrameOnly
        }
    }
}

impl TreeYield {
    /// 薄い結果で、読み直しと手がかりの文が要るか。欠けのある木は、`truncated`・`skipped`・`depth_cut` で
    /// 欠けが分かるので要らない (D-228)
    pub fn needs_hint(self) -> bool {
        self == TreeYield::FrameOnly
    }
}

/// `tree` の `note` の頭の文 (D-228)。`reread` は、読み直したなら 2 回目の種類、読み直さなければ `None`。
/// 1 回目に手がかりが要らなければ空の文字列。読み直しても枠だけなら、木に欠けがあっても「取れた」と言わない
pub fn tree_note_head(first: TreeYield, reread: Option<TreeYield>) -> String {
    if !first.needs_hint() {
        return String::new();
    }
    match reread {
        None => TREE_FRAME_ONLY_NOTE.to_string(),
        Some(TreeYield::Ordinary) => TREE_REREAD_HIT_NOTE.to_string(),
        Some(TreeYield::FrameOnly | TreeYield::FrameOnlyCut) => {
            format!("{TREE_REREAD_SAME_NOTE}{TREE_FRAME_ONLY_NOTE}")
        }
    }
}

/// 要素と木の読みの失敗 (D-110)。`TimedOut` は読み元 (UIA) が時間切れを返した (対象のアプリが応答していない) こと、
/// `Failed` はそれ以外の失敗。時間切れは読みの途中でも残りを読まずに打ち切る (`skip_or_abort`)。
/// UIA の層では `UiaError` の同じ名前の腕に写す。`Display` は中の文をそのまま出す
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    Failed(String),
    TimedOut(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Failed(m) | ReadError::TimedOut(m) => f.write_str(m),
        }
    }
}

/// 根より下の読みの失敗の振り分け (D-110)。時間切れでない失敗 (`Failed`) は `skipped` に数えて `Ok(())` (続ける)、
/// 時間切れ (`TimedOut`) は数えずに、文の頭に `context` (打ち切った所。空なら足さない) を足した `TimedOut` の Err
/// (打ち切る)。`walk_tree` と UIA の要素の読みの子の繰り返しの両方が呼ぶ
pub fn skip_or_abort(e: ReadError, skipped: &mut usize, context: &str) -> Result<(), ReadError> {
    match e {
        ReadError::Failed(_) => {
            *skipped += 1;
            Ok(())
        }
        ReadError::TimedOut(m) => Err(ReadError::TimedOut(format!("{context}{m}"))),
    }
}

/// 子や兄弟の取得の結果。`End` は「無い」(終わり)、`Failed` は取得の失敗、`TimedOut` は読み元の時間切れ
/// (中は失敗の文。`walk_tree` はそこで打ち切る。D-110)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalkStep<N> {
    Next(N),
    End,
    Failed,
    TimedOut(String),
}

/// 木の読み方 (D-084)。実装置は UIA の ControlViewWalker、テストとモックは前順の配列
/// (`testing::VecTreeSource`)
pub trait TreeSource {
    type Node;
    /// 要素を読む。根の失敗は全体の失敗、根以外の `Failed` は `skipped` に数え、根以外でも `TimedOut` は
    /// 全体の失敗 (D-110)
    fn describe(&self, n: &Self::Node) -> Result<UiElement, ReadError>;
    fn first_child(&self, n: &Self::Node) -> WalkStep<Self::Node>;
    fn next_sibling(&self, n: &Self::Node) -> WalkStep<Self::Node>;
}

/// 取得を呼んだ元の要素の深さ `depth` に応じた、時間切れの文の頭 (D-110)。深さ 0 (根の子の取得) は空
fn depth_context(depth: usize) -> String {
    if depth == 0 {
        String::new()
    } else {
        format!("深さ {depth} の要素の読み: ")
    }
}

/// `walk_tree` の手の残り (明示のスタック)。`Visit` はその要素を読む、`Sibling` はその要素の次の兄弟を取る
enum Walk<N> {
    Visit(N, usize),
    Sibling(N, usize),
}

/// 根から前順にたどる (D-084)。根 (深さ 0) は子だけをたどり、兄弟は取らない。深さ `max_depth` の要素の子は
/// たどらず、子を持てば `depth_cut` に数える。試した要素 (読めた数 + 読めなかった数) が `max_nodes` に達した後に、
/// まだたどる要素が見つかったら `node_cap_hit` で止める。根の `describe` の失敗は Err。根以外の `describe` の失敗は
/// `skipped` に数えて子をたどらずに兄弟へ、子の取得の `Failed` は `skipped` に数えて兄弟へ、兄弟の取得の `Failed` は
/// `skipped` に数えてその段を諦める。深さの上限で子の有無を見る取得の `Failed` は数えない。
/// 読み元の時間切れ (`describe` の `ReadError::TimedOut`、取得の `WalkStep::TimedOut`) は、深さを問わず (深さの上限で
/// 子の有無を見る取得も) その場で残りを読まずに `Err(ReadError::TimedOut)` を返す (D-110)。文の頭には、根より下の
/// `describe` ならその要素の深さ、取得なら呼んだ元の要素の深さを「深さ <d> の要素の読み: 」の形で足す (深さ 0 は足さない)。
/// 深い木でスタックがあふれないよう、再帰でなく明示のスタックで回す
pub fn walk_tree<S: TreeSource>(
    src: &S,
    root: S::Node,
    max_depth: usize,
    max_nodes: usize,
) -> Result<UiTree, ReadError> {
    let mut tree = UiTree::default();
    let mut tried = 0usize;
    let mut stack = vec![Walk::Visit(root, 0)];
    while let Some(w) = stack.pop() {
        match w {
            Walk::Visit(n, depth) => {
                if tried >= max_nodes {
                    tree.node_cap_hit = true;
                    break;
                }
                tried += 1;
                let element = match src.describe(&n) {
                    Ok(e) => e,
                    Err(e) if depth == 0 => return Err(e),
                    Err(e) => {
                        skip_or_abort(e, &mut tree.skipped, &depth_context(depth))?;
                        stack.push(Walk::Sibling(n, depth));
                        continue;
                    }
                };
                tree.nodes.push(TreeNode { depth, element });
                let child = if depth >= max_depth {
                    match src.first_child(&n) {
                        WalkStep::Next(_) => tree.depth_cut += 1,
                        // 時間切れは数えずに Err で返る (skip_or_abort は TimedOut を数えない)
                        WalkStep::TimedOut(m) => skip_or_abort(
                            ReadError::TimedOut(m),
                            &mut tree.skipped,
                            &depth_context(depth),
                        )?,
                        WalkStep::End | WalkStep::Failed => {}
                    }
                    None
                } else {
                    match src.first_child(&n) {
                        WalkStep::Next(c) => Some(c),
                        WalkStep::End => None,
                        WalkStep::Failed => {
                            tree.skipped += 1;
                            None
                        }
                        WalkStep::TimedOut(m) => {
                            skip_or_abort(
                                ReadError::TimedOut(m),
                                &mut tree.skipped,
                                &depth_context(depth),
                            )?;
                            None
                        }
                    }
                };
                // 兄弟は子孫の後 (前順)。根の兄弟は取らない
                if depth > 0 {
                    stack.push(Walk::Sibling(n, depth));
                }
                if let Some(c) = child {
                    stack.push(Walk::Visit(c, depth + 1));
                }
            }
            Walk::Sibling(n, depth) => match src.next_sibling(&n) {
                WalkStep::Next(s) => stack.push(Walk::Visit(s, depth)),
                WalkStep::End => {}
                WalkStep::Failed => tree.skipped += 1,
                WalkStep::TimedOut(m) => {
                    skip_or_abort(
                        ReadError::TimedOut(m),
                        &mut tree.skipped,
                        &depth_context(depth),
                    )?;
                }
            },
        }
    }
    Ok(tree)
}

/// `render_tree` の結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTree {
    /// 1 行 1 要素 (`\n` 区切り、末尾に改行なし)
    pub text: String,
    pub lines: usize,
    /// 行の上限で捨てたか、`walk_tree` が要素の上限で止めた
    pub truncated: bool,
    /// 畳んだ要素の数 (行の上限で捨てた分は数えない)
    pub folded: usize,
}

/// 畳む要素か (根以外に掛ける): 名前の無い (空白だけを含む) pane / group / custom と、画面外の要素
fn tree_folds(e: &UiElement) -> bool {
    let nameless_container =
        matches!(e.control_type.as_str(), "pane" | "group" | "custom") && e.name.trim().is_empty();
    nameless_container || e.offscreen
}

/// 名前の切り方 (`tree` の行と wait_for の trace で共有。D-084、D-169): 80 char (`TREE_NAME_MAX_CHARS`) を超えたら
/// 79 char + `…` に切る。それ以下はそのまま
pub fn short_name(name: &str) -> String {
    if name.chars().count() > TREE_NAME_MAX_CHARS {
        name.chars()
            .take(TREE_NAME_MAX_CHARS - 1)
            .chain(std::iter::once('…'))
            .collect()
    } else {
        name.to_string()
    }
}

/// キーボードフォーカスの要素の見分け (種類、名前、automation_id。D-246)。名前は画面の情報なので、返すのは撮影の
/// 許可があるときだけ (`Desktop::focused_element` の doc)。値 (欄の中身) は持たない
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FocusedElement {
    #[serde(rename = "type")]
    control_type: String,
    name: String,
    automation_id: String,
    /// 要素が窓を持つなら、そのハンドル (UIA の NativeWindowHandle)。窓そのものかの判定だけに使い、出力に出さない
    /// (D-253)
    #[serde(skip)]
    window: Option<usize>,
}

/// 窓のハンドルが同じか。HWND の意味のある部分は下位 32 ビットなので、そこだけ比べる (符号拡張とゼロ拡張の違いで
/// 同じ窓を見落とさない。D-176、D-253)
pub fn same_hwnd(a: usize, b: usize) -> bool {
    a as u32 == b as u32
}

impl FocusedElement {
    /// 名前と automation_id を `short_name` で切って作る (切る所はここだけ)。窓のハンドルは無し (`with_window` で足す)
    pub fn new(control_type: String, name: &str, automation_id: &str) -> FocusedElement {
        FocusedElement {
            control_type,
            name: short_name(name),
            automation_id: short_name(automation_id),
            window: None,
        }
    }

    /// 要素の窓のハンドルを足す (D-253)。0 は「窓を持たない」(UIA の既定の値) なので None にする
    pub fn with_window(self, hwnd: Option<usize>) -> FocusedElement {
        FocusedElement {
            window: hwnd.filter(|h| *h != 0),
            ..self
        }
    }

    /// 要素が窓 `hwnd` そのものか (D-253)。ハンドルが無ければ (読めなかったときも) 偽
    pub fn is_window(&self, hwnd: usize) -> bool {
        self.window.is_some_and(|w| same_hwnd(w, hwnd))
    }
}

/// フォーカスの要素の 1 回の読みの結果 (D-090、D-246)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FocusedRead {
    /// パスワードの要素 (UIA の IsPassword) か。None は読めなかった (フォーカスの要素が無い、IsPassword が読めない)
    pub password: Option<bool>,
    /// 種類、名前、automation_id。None は頼まなかったか読めなかった
    pub element: Option<FocusedElement>,
}

/// 1 行 (字下げを除く): `種類[ "名前"][ @cx,cy][ clipped][ disabled]`。名前は 80 char を超えたら 79 char + `…` に
/// 切ってから JSON の文字列として引用する。`clipped` は `render_tree` が `clip_verdict` で決めた印 (D-176)
fn tree_line(e: &UiElement, clipped: bool) -> String {
    let mut line = e.control_type.clone();
    if !e.name.is_empty() {
        let name = short_name(&e.name);
        line.push(' ');
        line.push_str(&serde_json::to_string(&name).expect("文字列は JSON にできる"));
    }
    if let Some(p) = e.center() {
        line.push_str(&format!(" @{},{}", p.x, p.y));
    }
    if clipped {
        line.push_str(" clipped");
    }
    if !e.enabled {
        line.push_str(" disabled");
    }
    line
}

/// 木を字下げの文字列にする (D-084)。根は必ず出す。`all` でなければ根以外の畳む要素 (`tree_folds`) は行を出さず、
/// 子孫の見かけの深さを 1 つ浅くする (見かけの深さは畳まなかった祖先の数)。`limit` 行を出した後に、出すはずの行が
/// まだあるときだけ `truncated` (そのとき `limit` 行目より後に畳んだ要素は数えない)。`tree.node_cap_hit` も `truncated`。
/// 各行の ` clipped` の印は、木の中の祖先 (畳んだ祖先も含む) の矩形と仮想画面 (`screen`。読めなければ None) で
/// `clip_verdict` が決める。根の行は仮想画面だけで見る (find と同じ組。D-176)
pub fn render_tree(tree: &UiTree, limit: usize, all: bool, screen: Option<Rect>) -> RenderedTree {
    let mut out: Vec<String> = Vec::new();
    let mut folded = 0usize;
    // limit 行を出した後に畳んだ数 (打ち切ったら捨てる)
    let mut folded_after_limit = 0usize;
    let mut truncated = false;
    // 祖先の (実の深さ, 畳んだか, 矩形)
    let mut ancestors: Vec<(usize, bool, Option<Rect>)> = Vec::new();
    for node in &tree.nodes {
        while ancestors.last().is_some_and(|(d, _, _)| *d >= node.depth) {
            ancestors.pop();
        }
        let fold = !all && node.depth > 0 && tree_folds(&node.element);
        let visible_depth = ancestors.iter().filter(|(_, f, _)| !f).count();
        let clipped = {
            let rects: Vec<Rect> = ancestors.iter().filter_map(|(_, _, r)| *r).collect();
            clip_verdict(node.element.rect, &rects, true, screen)
        };
        ancestors.push((node.depth, fold, node.element.rect));
        if fold {
            if out.len() >= limit {
                folded_after_limit += 1;
            } else {
                folded += 1;
            }
            continue;
        }
        if out.len() >= limit {
            truncated = true;
            break;
        }
        out.push(format!(
            "{}{}",
            "  ".repeat(visible_depth),
            tree_line(&node.element, clipped)
        ));
    }
    if !truncated {
        folded += folded_after_limit;
    }
    RenderedTree {
        lines: out.len(),
        text: out.join("\n"),
        truncated: truncated || tree.node_cap_hit,
        folded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 値を持たない要素の数の文は 1 か所で作る (D-154)
    #[test]
    fn textless_note_names_count() {
        assert_eq!(
            textless_note(1),
            "一致した要素 1 個は文字列 (値) を持たない"
        );
    }

    /// 空の find の note の頭の文は次の手の道具を名指しし、CLI と MCP の両方で読める語で書く (D-183)
    #[test]
    fn find_empty_note_names_next_tools() {
        for want in [
            "wait_for (要素の name を条件に",
            "type だけだと窓の枠のボタンで満たされうる",
            "tree",
            "無いとは限らない",
            "原因は未確認",
            "引き直す",
            "name_exact は完全一致",
        ] {
            assert!(FIND_EMPTY_NOTE.contains(want), "{want}: {FIND_EMPTY_NOTE}");
        }
        for not in ["--", "ai-cu "] {
            assert!(!FIND_EMPTY_NOTE.contains(not), "{not}: {FIND_EMPTY_NOTE}");
        }
        // 3 件目の観測 (前面化の直後) と、読み直しの文の待ちの長さは定数と一致する (D-185)
        assert!(FIND_EMPTY_NOTE.contains("前面化"), "{FIND_EMPTY_NOTE}");
        let pause = format!("{REREAD_PAUSE_MS} ms");
        for note in [
            FIND_REREAD_HIT_NOTE,
            FIND_REREAD_EMPTY_NOTE,
            FIND_REREAD_HIT_UNPLACED_NOTE,
            FIND_REREAD_UNPLACED_NOTE,
        ] {
            assert!(note.contains(&pause), "{pause}: {note}");
        }
        for note in [
            FIND_EMPTY_NOTE,
            FIND_REREAD_HIT_NOTE,
            FIND_REREAD_EMPTY_NOTE,
            FIND_UNPLACED_NOTE,
            FIND_REREAD_HIT_UNPLACED_NOTE,
            FIND_REREAD_UNPLACED_NOTE,
            FIND_FOCUS_UNSEEN_NOTE,
            TYPED_INTO_WINDOW_NOTE,
        ] {
            for not in ["--", "ai-cu "] {
                assert!(!note.contains(not), "{not}: {note}");
            }
        }
        // 位置の無い要素だけの結果の文も、次の手の道具を名指しする (D-228)
        for want in ["無いとは限らない", "wait_for", "tree"] {
            assert!(
                FIND_UNPLACED_NOTE.contains(want),
                "{want}: {FIND_UNPLACED_NOTE}"
            );
        }
    }

    /// 読み直すのは、1 回目が速く、手がかりの要る (薄い) 結果だけ (D-185、D-228)。
    /// 手がかりが要るのは、focused でない空と、位置の無い要素だけの結果
    #[test]
    fn should_reread_only_for_fast_thin_results() {
        assert!(should_reread(true, 0));
        assert!(should_reread(true, REREAD_MAX_FIRST_MS - 1));
        assert!(!should_reread(true, REREAD_MAX_FIRST_MS));
        assert!(!should_reread(false, 0));
        use FindYield::*;
        for (kind, want) in [
            (Empty, true),
            (Unplaced, true),
            (UnplacedCut, false),
            (Ordinary, false),
        ] {
            assert_eq!(kind.needs_hint(false), want, "{kind:?}");
            assert!(!kind.needs_hint(true), "focused は対象にしない: {kind:?}");
        }
    }

    /// 位置の無い要素だけかどうかは、画面外で矩形が無いことの欄だけで決める (D-228)
    #[test]
    fn find_yield_classifies_results() {
        let found = |elements: Vec<UiElement>, truncated: bool| {
            Elements {
                elements,
                truncated,
                ..Elements::default()
            }
            .find_yield()
        };
        let frame = || {
            ["最小化", "最大化", "閉じる"]
                .map(|n| el(n, "button", None, None))
                .to_vec()
        };
        let rect = Some(Rect::new(10, 20, 40, 20));
        assert_eq!(found(vec![], false), FindYield::Empty);
        assert_eq!(found(frame(), false), FindYield::Unplaced);
        let mut mixed = frame();
        mixed.push(el("保存", "button", rect, None));
        assert_eq!(found(mixed, false), FindYield::Ordinary);
        // 画面外でも矩形があれば位置はある (一覧の画面外の項目)
        let mut off = el("項目", "list_item", rect, None);
        off.offscreen = true;
        assert_eq!(found(vec![off], false), FindYield::Ordinary);
        // 矩形が無くても、画面外と言っていなければ数えない
        let mut on = el("項目", "list_item", None, None);
        on.offscreen = false;
        assert_eq!(found(vec![on], false), FindYield::Ordinary);
        // 上限で切れていれば、他にも一致がある
        assert_eq!(found(frame(), true), FindYield::UnplacedCut);
    }

    /// note の頭の全部の場合 (D-185、D-228)
    #[test]
    fn find_note_head_covers_every_case() {
        use FindYield::*;
        let all = [Empty, Unplaced, UnplacedCut, Ordinary];
        let head = |first, reread| find_note_head(first, reread, false, false);
        // 読み直さない: 普通の結果と切れた結果は無し、遅くて読み直さなかった薄い結果はその文だけ
        assert_eq!(head(Ordinary, None), "");
        assert_eq!(head(UnplacedCut, None), "");
        assert_eq!(head(Empty, None), FIND_EMPTY_NOTE);
        assert_eq!(head(Unplaced, None), FIND_UNPLACED_NOTE);
        // 読み直して取れた: 1 回目の種類で文を分ける
        assert_eq!(head(Empty, Some(Ordinary)), FIND_REREAD_HIT_NOTE);
        assert_eq!(
            head(Unplaced, Some(Ordinary)),
            FIND_REREAD_HIT_UNPLACED_NOTE
        );
        // 読み直しても薄い: 2 回目の種類で文を分ける。切れた位置なしも「取れた」と言わない
        for first in [Empty, Unplaced] {
            assert_eq!(
                head(first, Some(Empty)),
                format!("{FIND_REREAD_EMPTY_NOTE}{FIND_EMPTY_NOTE}")
            );
            for second in [Unplaced, UnplacedCut] {
                assert_eq!(
                    head(first, Some(second)),
                    format!("{FIND_REREAD_UNPLACED_NOTE}{FIND_UNPLACED_NOTE}"),
                    "{first:?} → {second:?}"
                );
            }
        }
        for first in all {
            assert_eq!(find_note_head(first, None, true, false), "", "{first:?}");
        }
    }

    /// focused の空の文は、窓が前面のときだけ出す。focused でない空の文は前面かに依らない (D-253)
    #[test]
    fn find_note_head_for_focused_empty_only_when_in_front() {
        use FindYield::*;
        assert_eq!(
            find_note_head(Empty, None, true, true),
            FIND_FOCUS_UNSEEN_NOTE
        );
        assert_eq!(find_note_head(Empty, None, true, false), "");
        assert_eq!(find_note_head(Ordinary, None, true, true), "");
        assert_eq!(find_note_head(Unplaced, None, true, true), "");
        assert_eq!(find_note_head(Empty, None, false, true), FIND_EMPTY_NOTE);
    }

    #[test]
    fn control_type_names_round_trip_and_unknown_ids_are_labeled() {
        assert_eq!(control_type_name(50000), "button");
        assert_eq!(control_type_name(50030), "document");
        assert_eq!(control_type_name(50032), "window");
        assert_eq!(control_type_name(50099), "control_type_50099");
        assert_eq!(parse_control_type("Button"), Some("button"));
        assert_eq!(parse_control_type("list-item"), Some("list_item"));
        assert_eq!(parse_control_type("ListItem"), Some("list_item"));
        assert_eq!(parse_control_type("menu item"), Some("menu_item"));
        assert_eq!(parse_control_type("bogus"), None);
        assert_eq!(control_type_names().len(), 41);
    }

    /// 名前・種類・automation_id・フォーカスの要素 (矩形なし)
    fn qe(name: &str, ty: &str, aid: &str, focused: bool) -> UiElement {
        UiElement {
            automation_id: aid.into(),
            focused,
            ..el(name, ty, None, None)
        }
    }

    #[test]
    fn element_query_matches_element_by_name_type_automation_id_and_focus() {
        let q = ElementQuery {
            name: Some("エディ".into()),
            control_type: Some("document".into()),
            limit: 10,
            ..Default::default()
        };
        assert!(q.matches_element(&qe("テキスト エディター", "document", "", false)));
        assert!(!q.matches_element(&qe("テキスト エディター", "edit", "", false)));
        assert!(!q.matches_element(&qe("保存", "document", "", false)));
        let any = ElementQuery::default();
        assert!(any.matches_element(&qe("", "pane", "", false)));
        let ci = ElementQuery {
            name: Some("SAVE".into()),
            ..Default::default()
        };
        assert!(
            ci.matches_element(&qe("Save As", "button", "", false)),
            "名前は大文字小文字を無視"
        );

        // automation_id は完全一致 (部分一致しない)
        let aid = |a: &str| ElementQuery {
            automation_id: Some(a.into()),
            ..Default::default()
        };
        assert!(aid("101").matches_element(&qe("", "button", "101", false)));
        for other in ["1011", "10", "A101", ""] {
            assert!(
                !aid("101").matches_element(&qe("", "button", other, false)),
                "\"101\" は {other:?} に当たらない"
            );
        }
        assert!(!aid("10").matches_element(&qe("", "button", "101", false)));
        // automation_id は大文字小文字を区別する
        assert!(!aid("Btn").matches_element(&qe("", "button", "btn", false)));
        assert!(aid("Btn").matches_element(&qe("", "button", "Btn", false)));

        // focused で絞ると、フォーカスを持たない要素は外れる
        let focus = ElementQuery {
            focused: true,
            ..Default::default()
        };
        assert!(!focus.matches_element(&qe("a", "edit", "", false)));
        assert!(focus.matches_element(&qe("a", "edit", "", true)));
        // matches_except_focus はフォーカスを見ない (実装置は読む前の false の要素をこれに渡す)
        assert!(focus.matches_except_focus(&qe("a", "edit", "", false)));

        // 名前と focused の AND: 片方だけ満たす要素は外れる
        let both = ElementQuery {
            name: Some("本文".into()),
            focused: true,
            ..Default::default()
        };
        assert!(both.matches_element(&qe("本文", "edit", "", true)));
        assert!(!both.matches_element(&qe("本文", "edit", "", false)));
        assert!(!both.matches_element(&qe("保存", "button", "", true)));
    }

    /// name_exact は名前がそっくり同じときだけ当たる (部分文字列、空白つき、大文字小文字違いは当たらない。D-195)
    #[test]
    fn name_exact_matches_only_the_whole_name() {
        let exact = |x: &str| ElementQuery {
            name_exact: Some(x.into()),
            ..Default::default()
        };
        let target = qe("読み込み", "button", "", false);
        assert!(exact("読み込み").matches_except_focus(&target));
        for other in ["読み込", "読み込み ", "読み込みを開く"] {
            assert!(
                !exact(other).matches_except_focus(&target),
                "{other:?} は \"読み込み\" に当たらない"
            );
        }
        assert!(
            !exact("save").matches_except_focus(&qe("Save", "button", "", false)),
            "大文字小文字を区別する"
        );
        assert!(exact("Save").matches_element(&qe("Save", "button", "", false)));
    }

    /// name_exact は name・name_any・種類・automation_id と AND (D-195)
    #[test]
    fn name_exact_is_anded_with_name_and_type() {
        let target = qe("読み込み", "button", "101", false);
        let base = ElementQuery {
            name_exact: Some("読み込み".into()),
            ..Default::default()
        };
        assert!(base.matches_except_focus(&target));
        let name_off = ElementQuery {
            name: Some("保存".into()),
            ..base.clone()
        };
        assert!(!name_off.matches_except_focus(&target), "name が含まれない");
        let type_off = ElementQuery {
            control_type: Some("edit".into()),
            ..base.clone()
        };
        assert!(!type_off.matches_except_focus(&target), "種類が違う");
        let aid_off = ElementQuery {
            automation_id: Some("102".into()),
            ..base.clone()
        };
        assert!(
            !aid_off.matches_except_focus(&target),
            "automation_id が違う"
        );
        let any_off = ElementQuery {
            name_any: vec!["保存".into(), "開く".into()],
            ..base.clone()
        };
        assert!(
            !any_off.matches_except_focus(&target),
            "name_any のどれも含まない"
        );
        let all_on = ElementQuery {
            name: Some("込み".into()),
            control_type: Some("button".into()),
            automation_id: Some("101".into()),
            name_any: vec!["読み".into()],
            ..base.clone()
        };
        assert!(all_on.matches_except_focus(&target));

        // 逆向き: name (部分一致) と種類は合っているのに、name_exact だけ外れる
        let both = ElementQuery {
            name: Some("読み込み".into()),
            name_exact: Some("読み込み".into()),
            control_type: Some("button".into()),
            ..Default::default()
        };
        assert!(
            !both.matches_except_focus(&qe("読み込みを開く", "button", "", false)),
            "name は含むが name_exact が外れる"
        );
        assert!(both.matches_except_focus(&qe("読み込み", "button", "", false)));
    }

    /// 空の判定は空文字だけが真 (空白だけと None は偽。D-195)
    #[test]
    fn name_exact_is_empty_only_for_empty_string() {
        assert!(name_exact_is_empty(Some("")));
        assert!(!name_exact_is_empty(Some(" ")));
        assert!(!name_exact_is_empty(None));
    }

    /// automation_id の空の判定も空文字だけが真 (D-089)
    #[test]
    fn automation_id_is_empty_only_for_empty_string() {
        assert!(automation_id_is_empty(Some("")));
        assert!(!automation_id_is_empty(Some(" ")));
        assert!(!automation_id_is_empty(None));
    }

    /// name_any はどれかの部分一致 (OR、大文字小文字を無視)。空なら判定しない。name とは AND (D-169)
    #[test]
    fn element_query_name_any_matches_any_substring_case_insensitive() {
        let q = ElementQuery {
            name_any: vec!["生成中".into(), "Engine".into()],
            ..Default::default()
        };
        assert!(q.matches_except_focus(&qe("生成中 28%", "text", "", false)));
        assert!(
            q.matches_except_focus(&qe("waiting ENGINE start", "text", "", false)),
            "大文字小文字を無視"
        );
        assert!(!q.matches_except_focus(&qe("完了", "text", "", false)));
        let empty = ElementQuery::default();
        assert!(empty.matches_except_focus(&qe("完了", "text", "", false)));
        assert!(empty.matches_except_focus(&qe("", "pane", "", false)));
        let both = ElementQuery {
            name: Some("28".into()),
            name_any: vec!["生成中".into()],
            ..Default::default()
        };
        assert!(both.matches_except_focus(&qe("生成中 28%", "text", "", false)));
        assert!(
            !both.matches_except_focus(&qe("生成中 38%", "text", "", false)),
            "name と name_any は AND"
        );
    }

    /// 名前の切り方は tree の行と同じ: 80 char はそのまま、81 char は 79 char + `…` (D-169)
    #[test]
    fn short_name_matches_tree_cut() {
        let eighty: String = "あ".repeat(80);
        assert_eq!(short_name(&eighty), eighty);
        let long: String = "い".repeat(81);
        let cut = short_name(&long);
        assert_eq!(cut.chars().count(), 80);
        assert_eq!(cut, format!("{}…", "い".repeat(79)));
        assert_eq!(short_name(""), "");
    }

    /// フォーカスの要素の名前と automation_id は `tree` と同じく 80 字を超えたら切り、JSON のキーは 3 つだけ (D-246)
    #[test]
    fn focused_element_cuts_long_name_and_id() {
        let json = |name: &str, id: &str| {
            serde_json::to_value(FocusedElement::new("edit".into(), name, id)).unwrap()
        };
        let (name80, id80) = ("あ".repeat(80), "a".repeat(80));
        assert_eq!(
            json(&name80, &id80),
            serde_json::json!({ "type": "edit", "name": name80, "automation_id": id80 })
        );
        assert_eq!(
            json(&"い".repeat(81), &"b".repeat(81)),
            serde_json::json!({
                "type": "edit",
                "name": format!("{}…", "い".repeat(79)),
                "automation_id": format!("{}…", "b".repeat(79)),
            })
        );
    }

    /// 窓のハンドルは下位 32 ビットで比べる: 符号拡張された値は同じ、違う値は別 (D-253)
    #[test]
    fn same_hwnd_compares_low_32_bits() {
        assert!(same_hwnd(0x20, 0x20));
        let extended = 0x8000_0010_u32 as i32 as isize as usize;
        assert_ne!(extended, 0x8000_0010);
        assert!(same_hwnd(extended, 0x8000_0010));
        assert!(!same_hwnd(0x20, 0x21));
    }

    /// 窓そのものと言うのは、同じハンドルを持つときだけ。0 は無しと同じで、相手が 0 でも偽。ハンドルは JSON に出ない
    /// (D-253)
    #[test]
    fn focused_element_is_window_needs_handle() {
        let el = |h| FocusedElement::new("pane".into(), "窓", "").with_window(h);
        assert!(el(Some(0x20)).is_window(0x20));
        assert!(!el(Some(0x21)).is_window(0x20));
        assert!(!el(None).is_window(0x20));
        assert!(!el(None).is_window(0));
        assert!(!el(Some(0)).is_window(0x20));
        assert!(!el(Some(0)).is_window(0));
        assert_eq!(
            serde_json::to_value(el(Some(0x20))).unwrap(),
            serde_json::json!({ "type": "pane", "name": "窓", "automation_id": "" })
        );
    }

    /// names_only の問い合わせは状態もフォーカスとパスワードも読まない。立てない問い合わせは読む (D-169)
    #[test]
    fn element_query_names_only_skips_states() {
        let q = ElementQuery {
            name_any: vec!["生成中".into()],
            names_only: true,
            limit: 20,
            ..Default::default()
        };
        assert!(!q.reads_states());
        assert!(!q.reads_focus_and_password());
        assert!(ElementQuery::default().reads_focus_and_password());
        assert!(ElementQuery::for_text(None, None).reads_focus_and_password());

        // モックの names_only の読み: フォーカスのある要素も focused: false、toggle のある要素も toggle: None で返る
        use crate::device::Desktop;
        let w = crate::testing::World::new().shared();
        w.borrow_mut().elements = vec![
            (
                1,
                UiElement {
                    focused: true,
                    password: true,
                    ..el("生成中 28%", "edit", None, None)
                },
            ),
            (
                1,
                UiElement {
                    toggle: Some("on".into()),
                    selected: Some(true),
                    expanded: Some("expanded".into()),
                    ..el("生成中 オプション", "check_box", None, None)
                },
            ),
            (1, el("完了", "text", None, None)),
        ];
        let d = crate::testing::MockDesktop(w);
        let read = d.ui_elements(1, &q).unwrap();
        assert_eq!(read.elements.len(), 2, "{read:?}");
        assert!(!read.elements[0].focused, "{read:?}");
        assert!(!read.elements[0].password, "{read:?}");
        assert_eq!(read.elements[1].toggle, None, "{read:?}");
        assert_eq!(read.elements[1].selected, None, "{read:?}");
        assert_eq!(read.elements[1].expanded, None, "{read:?}");
        // 立てない問い合わせでは今のまま読む
        let plain = ElementQuery {
            limit: 20,
            ..Default::default()
        };
        let read = d.ui_elements(1, &plain).unwrap();
        assert!(read.elements[0].focused, "{read:?}");
        assert_eq!(read.elements[1].toggle.as_deref(), Some("on"), "{read:?}");
    }

    /// 状態を読むのは文字列を読まない問い合わせだけ
    #[test]
    fn reads_states_only_for_non_text_queries() {
        assert!(ElementQuery::default().reads_states());
        assert!(!ElementQuery::for_text(None, None).reads_states());
    }

    /// パスワードの要素を読まずに飛ばすのは、文字列を読む問い合わせで password が真のときだけ (D-090)
    #[test]
    fn skips_text_of_password_only_for_text_queries() {
        let text = ElementQuery::for_text(None, None);
        assert!(text.skips_text_of_password(true));
        assert!(!text.skips_text_of_password(false));
        let find = ElementQuery::default();
        assert!(!find.skips_text_of_password(true));
        assert!(!find.skips_text_of_password(false));
    }

    /// 共有の JSON に password は常に出る (真の要素も偽の要素も)。text は落とす (D-090)
    #[test]
    fn element_json_shows_password_flag() {
        let e = UiElement {
            password: true,
            ..el("パスワード", "edit", None, Some("secret"))
        };
        let v = element_json(&e);
        assert_eq!(v["password"], true, "{v}");
        assert!(v.get("text").is_none(), "{v}");
        assert!(!v.to_string().contains("secret"), "{v}");
        let v = element_json(&el("閉じる", "button", None, None));
        assert_eq!(v["password"], false, "{v}");
    }

    /// UIA の列挙の値と名前の対応 (Microsoft Learn の ToggleState / ExpandCollapseState)。知らない値は None
    #[test]
    fn state_names_map_uia_enums_and_unknown_is_none() {
        assert_eq!(toggle_state_name(0), Some("off"));
        assert_eq!(toggle_state_name(1), Some("on"));
        assert_eq!(toggle_state_name(2), Some("indeterminate"));
        assert_eq!(toggle_state_name(3), None);
        assert_eq!(toggle_state_name(-1), None);
        assert_eq!(expand_collapse_state_name(0), Some("collapsed"));
        assert_eq!(expand_collapse_state_name(1), Some("expanded"));
        assert_eq!(expand_collapse_state_name(2), Some("partially_expanded"));
        assert_eq!(expand_collapse_state_name(3), Some("leaf_node"));
        assert_eq!(expand_collapse_state_name(4), None);
    }

    /// 共有の JSON に focused は常に、状態は読めたものだけが出る。text は落とす
    #[test]
    fn element_json_shows_focus_and_present_states_only() {
        let e = UiElement {
            focused: true,
            toggle: Some("on".into()),
            selected: Some(false),
            expanded: None,
            ..el("チェック", "check_box", None, Some("秘密"))
        };
        let v = element_json(&e);
        assert_eq!(v["focused"], true, "{v}");
        assert_eq!(v["toggle"], "on", "{v}");
        assert_eq!(v["selected"], false, "{v}");
        assert!(v.get("expanded").is_none(), "{v}");
        assert!(v.get("text").is_none(), "{v}");
        // 状態の無い要素でも focused (false) は出る
        let v = element_json(&el("閉じる", "button", None, None));
        assert_eq!(v["focused"], false, "{v}");
        for k in ["toggle", "selected", "expanded"] {
            assert!(v.get(k).is_none(), "{k}: {v}");
        }
    }

    #[test]
    fn element_center_is_rect_center() {
        let e = UiElement {
            name: "a".into(),
            control_type: "button".into(),
            automation_id: String::new(),
            class: String::new(),
            rect: Some(Rect::new(10, 20, 40, 20)),
            enabled: true,
            offscreen: false,
            clipped: false,
            focused: false,
            password: false,
            toggle: None,
            selected: None,
            expanded: None,
            text: None,
        };
        assert_eq!(e.center(), Some(Point::new(30, 30)));
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["type"], "button");
        assert!(json.get("text").is_none(), "無い文字列は出さない");
    }

    fn el(name: &str, ty: &str, rect: Option<Rect>, text: Option<&str>) -> UiElement {
        UiElement {
            name: name.into(),
            control_type: ty.into(),
            automation_id: String::new(),
            class: String::new(),
            rect,
            enabled: true,
            offscreen: rect.is_none(),
            clipped: false,
            focused: false,
            password: false,
            toggle: None,
            selected: None,
            expanded: None,
            text: text.map(Into::into),
        }
    }

    /// 共有の JSON (D-068): center を足し (rect が無ければ null)、text があっても JSON には出さない
    #[test]
    fn element_json_adds_center_and_drops_text() {
        let v = element_json(&el(
            "本文",
            "document",
            Some(Rect::new(10, 20, 40, 20)),
            Some("秘密の本文"),
        ));
        assert_eq!(v["center"], serde_json::json!({ "x": 30, "y": 30 }));
        assert_eq!(v["type"], "document");
        assert_eq!(v["name"], "本文");
        assert!(v.get("text").is_none(), "{v}");
        assert!(!v.to_string().contains("秘密"), "{v}");
        let v = element_json(&el("閉じる", "button", None, None));
        assert_eq!(v["center"], serde_json::Value::Null);
        assert!(v.get("text").is_none());
    }

    /// `char` 単位で数え、ちょうど上限は切らず、上限 + 1 で切って元の数を返す。サロゲートペアと全角も 1 字 (D-102)
    #[test]
    fn truncate_chars_counts_chars_and_cuts_at_limit() {
        assert_eq!(truncate_chars("abc", 3), ("abc".to_string(), false, 3));
        assert_eq!(truncate_chars("abcd", 3), ("abc".to_string(), true, 4));
        assert_eq!(truncate_chars("", 5), (String::new(), false, 0));
        assert_eq!(truncate_chars("😀あ😀", 2), ("😀あ".to_string(), true, 3));
    }

    /// 要素の JSON の name は 500 字で切り、切った要素にだけ name_truncated。「…」は付けない (D-102)
    #[test]
    fn element_json_cuts_long_name_without_ellipsis() {
        // ちょうど 500 字は切らない
        let exact: String = "あ".repeat(ELEMENT_NAME_MAX_CHARS);
        let v = element_json(&el(&exact, "text", None, None));
        assert_eq!(v["name"], exact.as_str());
        assert!(v.get("name_truncated").is_none(), "{v}");

        // 位置ごとに違う字の 501 字は先頭 500 字にする
        let long: String = (0..=ELEMENT_NAME_MAX_CHARS)
            .map(|i| char::from_u32(0x3042 + (i % 80) as u32).unwrap())
            .collect();
        assert_eq!(long.chars().count(), ELEMENT_NAME_MAX_CHARS + 1);
        let head: String = long.chars().take(ELEMENT_NAME_MAX_CHARS).collect();
        let v = element_json(&el(&long, "text", None, None));
        let name = v["name"].as_str().unwrap();
        assert_eq!(name, head);
        assert_eq!(v["name_truncated"], true, "{v}");
        assert!(!name.contains('…'), "{name}");

        // 短い名前には name_truncated が出ない
        let v = element_json(&el("閉じる", "button", None, None));
        assert_eq!(v["name"], "閉じる");
        assert!(v.get("name_truncated").is_none(), "{v}");
    }

    /// 最初に文字列を持つ要素 (文字列の無い要素は飛ばす)。CR / CRLF / LF の混在を LF にそろえる。無ければ None
    #[test]
    fn first_text_skips_textless_elements_and_normalizes_newlines() {
        let list = vec![
            el("保存", "button", None, None),
            el("本文", "document", None, Some("a\r\nb\rc\nd")),
            el("後ろ", "edit", None, Some("zzz")),
        ];
        let (e, t) = first_text(&list).unwrap();
        assert_eq!(e.name, "本文");
        assert_eq!(t, "a\nb\nc\nd");
        assert!(first_text(&[el("保存", "button", None, None)]).is_none());
        assert!(first_text(&[]).is_none());
        // 条件の側にも掛ける共有の関数。LF だけの文字列は変わらない
        assert_eq!(normalize_newlines("x\r\ny\rz\nw"), "x\ny\nz\nw");
        assert_eq!(normalize_newlines("x\ny"), "x\ny");
    }

    /// 文字列を読む問い合わせは with_text で、名前と種類を写す
    #[test]
    fn for_text_query_reads_text_with_filters() {
        let q = ElementQuery::for_text(Some("本文".into()), Some("document".into()));
        assert!(q.with_text);
        assert_eq!(q.name.as_deref(), Some("本文"));
        assert_eq!(q.control_type.as_deref(), Some("document"));
        assert!(q.limit > 0, "形式上の値だが 0 にはしない");
        let any = ElementQuery::for_text(None, None);
        assert!(any.with_text && any.name.is_none() && any.control_type.is_none());
    }

    use crate::testing::VecTreeSource;

    /// 木の要素 (矩形なし、有効、画面内)
    fn te(ty: &str, name: &str) -> UiElement {
        UiElement {
            name: name.into(),
            control_type: ty.into(),
            automation_id: String::new(),
            class: String::new(),
            rect: None,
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

    /// 深さの並びだけの木 (名前は添字)
    fn src_of_depths(depths: &[usize]) -> VecTreeSource {
        VecTreeSource::new(
            depths
                .iter()
                .enumerate()
                .map(|(i, d)| (*d, te("button", &i.to_string())))
                .collect(),
        )
    }

    fn depths(t: &UiTree) -> Vec<usize> {
        t.nodes.iter().map(|n| n.depth).collect()
    }

    fn names(t: &UiTree) -> Vec<String> {
        t.nodes.iter().map(|n| n.element.name.clone()).collect()
    }

    fn tree_of(items: Vec<(usize, UiElement)>) -> UiTree {
        UiTree {
            nodes: items
                .into_iter()
                .map(|(depth, element)| TreeNode { depth, element })
                .collect(),
            ..Default::default()
        }
    }

    /// 前順で、深さの上限の要素の子はたどらずに depth_cut に数える (D-084)
    #[test]
    fn walk_tree_preorder_cuts_depth_and_counts_children() {
        let src = src_of_depths(&[0, 1, 2, 2, 1, 2]);
        let t = walk_tree(&src, 0, 1, TREE_MAX_NODES).unwrap();
        assert_eq!(depths(&t), vec![0, 1, 1]);
        assert_eq!(names(&t), vec!["0", "1", "4"]);
        assert_eq!(t.depth_cut, 2);
        assert!(!t.node_cap_hit);
        assert_eq!(t.skipped, 0);

        let t = walk_tree(&src, 0, 5, TREE_MAX_NODES).unwrap();
        assert_eq!(depths(&t), vec![0, 1, 2, 2, 1, 2], "入力の前順のまま");
        assert_eq!(names(&t), vec!["0", "1", "2", "3", "4", "5"]);
        assert_eq!(t.depth_cut, 0);
    }

    /// 根の兄弟 (別の窓) は取らない
    #[test]
    fn walk_tree_never_visits_root_siblings() {
        let src = src_of_depths(&[0, 1, 0, 1]);
        let t = walk_tree(&src, 0, 5, TREE_MAX_NODES).unwrap();
        assert_eq!(depths(&t), vec![0, 1]);
        assert_eq!(names(&t), vec!["0", "1"]);
        assert_eq!(t.nodes.iter().filter(|n| n.depth == 0).count(), 1);
    }

    /// 試した要素が上限に達した後に、まだたどる要素があるときだけ node_cap_hit。深さの上限で切った子は数えない
    #[test]
    fn walk_tree_node_cap_boundary() {
        let src = src_of_depths(&[0, 1, 1]);
        let t = walk_tree(&src, 0, 5, 2).unwrap();
        assert_eq!(names(&t), vec!["0", "1"]);
        assert!(t.node_cap_hit);
        let t = walk_tree(&src, 0, 5, 3).unwrap();
        assert_eq!(names(&t), vec!["0", "1", "2"]);
        assert!(!t.node_cap_hit, "ちょうど上限の数の木は打ち切りにしない");

        let src = src_of_depths(&[0, 1, 1, 2]);
        let t = walk_tree(&src, 0, 1, 3).unwrap();
        assert_eq!(names(&t), vec!["0", "1", "2"]);
        assert_eq!(t.depth_cut, 1);
        assert!(!t.node_cap_hit, "深さで切った子はまだたどる要素ではない");
    }

    /// 読めない要素、子や兄弟の取得の失敗は skipped に数えて続ける。根の失敗は Err
    #[test]
    fn walk_tree_skips_failures() {
        // 根以外の describe の失敗: その要素と子が出ず、兄弟は出る
        let mut src = src_of_depths(&[0, 1, 2, 1]);
        src.unreadable = vec![1];
        let t = walk_tree(&src, 0, 5, TREE_MAX_NODES).unwrap();
        assert_eq!(names(&t), vec!["0", "3"]);
        assert_eq!(t.skipped, 1);

        // 子の取得の失敗: 兄弟は出る
        let mut src = src_of_depths(&[0, 1, 2, 1]);
        src.child_fail = vec![1];
        let t = walk_tree(&src, 0, 5, TREE_MAX_NODES).unwrap();
        assert_eq!(names(&t), vec!["0", "1", "3"]);
        assert_eq!(t.skipped, 1);

        // 兄弟の取得の失敗: その段の残りは出ない
        let mut src = src_of_depths(&[0, 1, 1, 1]);
        src.sibling_fail = vec![1];
        let t = walk_tree(&src, 0, 5, TREE_MAX_NODES).unwrap();
        assert_eq!(names(&t), vec!["0", "1"]);
        assert_eq!(t.skipped, 1);

        // 深さの上限で子の有無を見る取得の失敗は数えない
        let mut src = src_of_depths(&[0, 1, 2]);
        src.child_fail = vec![1];
        let t = walk_tree(&src, 0, 1, TREE_MAX_NODES).unwrap();
        assert_eq!(names(&t), vec!["0", "1"]);
        assert_eq!((t.skipped, t.depth_cut), (0, 0));

        // 根の describe の失敗は全体の失敗
        let mut src = src_of_depths(&[0, 1]);
        src.unreadable = vec![0];
        assert!(walk_tree(&src, 0, 5, TREE_MAX_NODES).is_err());

        // 読めない兄弟が上限を超えて続いても、試した数が上限を超えずに止まる
        let mut d = vec![0];
        d.extend([1; 10]);
        let mut src = src_of_depths(&d);
        src.unreadable = (1..=10).collect();
        let t = walk_tree(&src, 0, 5, 5).unwrap();
        assert!(t.node_cap_hit);
        assert_eq!(src.describes.get(), 5, "試した数");
        assert_eq!(names(&t), vec!["0"]);
        assert_eq!(t.skipped, 4);
    }

    /// 時間切れの文が `TimedOut` で、頭が `prefix` で始まるか (`None` なら「深さ」で始まらない)
    fn assert_timed_out(r: Result<UiTree, ReadError>, prefix: Option<&str>) {
        match r {
            Err(ReadError::TimedOut(m)) => match prefix {
                Some(p) => assert!(m.starts_with(p), "文の頭が {p:?} でない: {m}"),
                None => assert!(!m.starts_with("深さ"), "根の文に深さの頭がある: {m}"),
            },
            other => panic!("TimedOut でない: {other:?}"),
        }
    }

    /// 時間切れでない失敗は数えて続け、時間切れは数えずに文の頭を足して打ち切る (D-110)
    #[test]
    fn skip_or_abort_counts_failure_and_stops_on_timeout() {
        let mut skipped = 0;
        assert_eq!(
            skip_or_abort(ReadError::Failed("f".into()), &mut skipped, "頭: "),
            Ok(())
        );
        assert_eq!(skipped, 1);
        assert_eq!(
            skip_or_abort(
                ReadError::TimedOut("x".into()),
                &mut skipped,
                "深さ 2 の要素の読み: "
            ),
            Err(ReadError::TimedOut("深さ 2 の要素の読み: x".into()))
        );
        assert_eq!(skipped, 1, "時間切れは数えない");
        assert_eq!(
            skip_or_abort(ReadError::TimedOut("x".into()), &mut skipped, ""),
            Err(ReadError::TimedOut("x".into()))
        );
        assert_eq!(skipped, 1);
        assert_eq!(ReadError::TimedOut("文".into()).to_string(), "文");
        assert_eq!(ReadError::Failed("文".into()).to_string(), "文");
    }

    /// 根より下の describe の時間切れで打ち切り、後の要素を読まない (D-110)
    #[test]
    fn walk_tree_aborts_on_describe_timeout_below_root() {
        let mut src = src_of_depths(&[0, 1, 1, 2]);
        src.timed_out = vec![1];
        assert_timed_out(
            walk_tree(&src, 0, 5, TREE_MAX_NODES),
            Some("深さ 1 の要素の読み: "),
        );
        assert_eq!(src.describes.get(), 2, "時間切れの後に読まない");
    }

    /// 根の describe の時間切れは文のまま TimedOut (D-110)
    #[test]
    fn walk_tree_aborts_on_root_describe_timeout() {
        let mut src = src_of_depths(&[0, 1]);
        src.timed_out = vec![0];
        assert_timed_out(walk_tree(&src, 0, 5, TREE_MAX_NODES), None);
        assert_eq!(src.describes.get(), 1);
    }

    /// 子と兄弟の取得の時間切れで打ち切る。文の頭は取得を呼んだ元の要素の深さ (深さ 0 は頭なし。D-110)
    #[test]
    fn walk_tree_aborts_on_child_and_sibling_timeout() {
        // 根の子の取得
        let mut src = src_of_depths(&[0, 1, 1]);
        src.child_timeout = vec![0];
        assert_timed_out(walk_tree(&src, 0, 5, TREE_MAX_NODES), None);
        assert_eq!(src.describes.get(), 1);

        // 深さ 1 の兄弟の取得
        let mut src = src_of_depths(&[0, 1, 1]);
        src.sibling_timeout = vec![1];
        assert_timed_out(
            walk_tree(&src, 0, 5, TREE_MAX_NODES),
            Some("深さ 1 の要素の読み: "),
        );
        assert_eq!(src.describes.get(), 2, "添字 2 を読まない");

        // 深さ 1 の子の取得 (頭は元の要素の深さ)
        let mut src = src_of_depths(&[0, 1, 2]);
        src.child_timeout = vec![1];
        assert_timed_out(
            walk_tree(&src, 0, 5, TREE_MAX_NODES),
            Some("深さ 1 の要素の読み: "),
        );
        assert_eq!(src.describes.get(), 2);
    }

    /// 深さの上限で子の有無を見る取得: 失敗は今どおり数えずに Ok、時間切れは打ち切る (D-110)
    #[test]
    fn walk_tree_aborts_on_depth_limit_child_probe_timeout() {
        let mut src = src_of_depths(&[0, 1, 2]);
        src.child_fail = vec![1];
        let t = walk_tree(&src, 0, 1, TREE_MAX_NODES).unwrap();
        assert_eq!(names(&t), vec!["0", "1"]);
        assert_eq!((t.skipped, t.depth_cut), (0, 0));

        let mut src = src_of_depths(&[0, 1, 2]);
        src.child_timeout = vec![1];
        assert_timed_out(
            walk_tree(&src, 0, 1, TREE_MAX_NODES),
            Some("深さ 1 の要素の読み: "),
        );
    }

    /// 窓の枠だけの木: 根と、タイトルバーの中のシステムのメニューと枠のボタン (矩形あり。D-228)
    fn frame_tree() -> Vec<(usize, UiElement)> {
        let rect = Some(Rect::new(10, 0, 40, 20));
        vec![
            (0, el("窓", "window", rect, None)),
            (1, el("", "title_bar", rect, None)),
            (2, el("システム", "menu_bar", rect, None)),
            (3, el("システム", "menu_item", rect, None)),
            (2, el("最小化", "button", rect, None)),
            (2, el("最大化", "button", rect, None)),
            (2, el("閉じる", "button", rect, None)),
        ]
    }

    /// 木が窓の枠だけかは、`title_bar` とその子孫か、位置の無い要素かで決める。欠けのある木は別の種類 (D-228)
    #[test]
    fn tree_yield_classifies_trees() {
        let rect = Some(Rect::new(10, 100, 40, 20));
        let root = || (0, el("窓", "window", rect, None));
        let placeless = || {
            vec![
                root(),
                (1, el("システム", "menu_bar", None, None)),
                (2, el("システム", "menu_item", None, None)),
            ]
        };
        let cut = |items, depth_cut, skipped, node_cap_hit| {
            UiTree {
                depth_cut,
                skipped,
                node_cap_hit,
                ..tree_of(items)
            }
            .tree_yield()
        };
        let whole = |items| cut(items, 0, 0, false);

        // 枠だけ
        assert_eq!(whole(vec![root()]), TreeYield::FrameOnly, "根だけ");
        assert_eq!(whole(frame_tree()), TreeYield::FrameOnly);
        assert_eq!(
            whole(placeless()),
            TreeYield::FrameOnly,
            "位置の無いメニュー"
        );
        // 切られた子はタイトルバーの中のもの
        let bar = vec![root(), (1, el("", "title_bar", rect, None))];
        assert_eq!(cut(bar, 1, 0, false), TreeYield::FrameOnly);

        // 中身がある
        let mut after = frame_tree();
        after.push((1, el("", "pane", rect, None)));
        assert_eq!(
            whole(after.clone()),
            TreeYield::Ordinary,
            "title_bar の後ろの兄弟"
        );
        let mut before = frame_tree();
        before.insert(1, (1, el("保存", "button", rect, None)));
        assert_eq!(whole(before), TreeYield::Ordinary, "title_bar の前の兄弟");
        assert_eq!(whole(vec![]), TreeYield::Ordinary, "根が無い");
        assert_eq!(
            cut(after, 0, 1, false),
            TreeYield::Ordinary,
            "中身のある木の欠け"
        );

        // 読めた要素は枠だけだが、欠けの中に中身があるかもしれない
        assert_eq!(cut(frame_tree(), 0, 0, true), TreeYield::FrameOnlyCut);
        assert_eq!(cut(frame_tree(), 0, 1, false), TreeYield::FrameOnlyCut);
        let shallow = placeless()[..2].to_vec();
        assert_eq!(cut(shallow, 1, 0, false), TreeYield::FrameOnlyCut);
    }

    /// tree の note の頭の全部の場合と、文の字面 (D-228)
    #[test]
    fn tree_note_head_covers_every_case() {
        use TreeYield::*;
        for (kind, want) in [(FrameOnly, true), (FrameOnlyCut, false), (Ordinary, false)] {
            assert_eq!(kind.needs_hint(), want, "{kind:?}");
        }
        // 読み直さない: 普通の木と欠けのある木は無し、遅くて読み直さなかった枠だけの木はその文だけ
        assert_eq!(tree_note_head(Ordinary, None), "");
        assert_eq!(tree_note_head(FrameOnlyCut, None), "");
        assert_eq!(tree_note_head(FrameOnly, None), TREE_FRAME_ONLY_NOTE);
        assert_eq!(
            tree_note_head(FrameOnly, Some(Ordinary)),
            TREE_REREAD_HIT_NOTE
        );
        // 欠けのある 2 回目も「取れた」と言わない
        for second in [FrameOnly, FrameOnlyCut] {
            assert_eq!(
                tree_note_head(FrameOnly, Some(second)),
                format!("{TREE_REREAD_SAME_NOTE}{TREE_FRAME_ONLY_NOTE}"),
                "{second:?}"
            );
        }

        let pause = format!("{REREAD_PAUSE_MS} ms");
        for note in [TREE_REREAD_HIT_NOTE, TREE_REREAD_SAME_NOTE] {
            assert!(note.contains(&pause), "{pause}: {note}");
        }
        for note in [
            TREE_FRAME_ONLY_NOTE,
            TREE_REREAD_HIT_NOTE,
            TREE_REREAD_SAME_NOTE,
        ] {
            for not in ["--", "ai-cu "] {
                assert!(!note.contains(not), "{not}: {note}");
            }
        }
        for want in ["無いとは限らない", "wait_for", "tree", "shot"] {
            assert!(
                TREE_FRAME_ONLY_NOTE.contains(want),
                "{want}: {TREE_FRAME_ONLY_NOTE}"
            );
        }
    }

    /// 字下げは見かけの深さ。@ は矩形の中心で、矩形が無ければ省く
    #[test]
    fn render_tree_indents_by_visible_depth_and_shows_center() {
        let mut root = te("window", "メモ帳");
        root.rect = Some(Rect::new(0, 0, 100, 100));
        let mut item = te("menu_item", "ファイル");
        item.rect = Some(Rect::new(10, 10, 20, 10));
        let t = tree_of(vec![(0, root), (1, te("menu_bar", "アプリ")), (2, item)]);
        let r = render_tree(&t, TREE_LIMIT_DEFAULT, false, None);
        assert_eq!(
            r.text,
            "window \"メモ帳\" @50,50\n  menu_bar \"アプリ\"\n    menu_item \"ファイル\" @20,15"
        );
        assert_eq!((r.lines, r.folded, r.truncated), (3, 0, false));
    }

    /// 名前の無い (空白だけを含む) 入れ物と画面外の要素は畳み、子を 1 段浅く出す。根は必ず出す。all で全部
    #[test]
    fn render_tree_folds_nameless_containers_and_offscreen_but_keeps_root() {
        let mut hidden = te("text", "隠");
        hidden.offscreen = true;
        let t = tree_of(vec![
            (0, te("pane", "")),
            (1, te("pane", "")),
            (2, te("group", "  ")),
            (3, te("custom", "")),
            (4, te("button", "OK")),
            (1, te("pane", "サイド")),
            (2, hidden),
            (3, te("button", "中")),
        ]);
        let r = render_tree(&t, TREE_LIMIT_DEFAULT, false, None);
        assert_eq!(
            r.text,
            "pane\n  button \"OK\"\n  pane \"サイド\"\n    button \"中\""
        );
        assert_eq!((r.lines, r.folded, r.truncated), (4, 4, false));

        let r = render_tree(&t, TREE_LIMIT_DEFAULT, true, None);
        assert_eq!(
            r.text,
            "pane\n  pane\n    group \"  \"\n      custom\n        button \"OK\"\n  pane \"サイド\"\n    text \"隠\"\n      button \"中\""
        );
        assert_eq!((r.lines, r.folded), (8, 0));
    }

    /// 名前は生のまま 80 char で切ってから JSON の文字列として引用する。空の名前は省き、無効は disabled
    #[test]
    fn render_tree_quotes_names_and_truncates_long_ones() {
        let one = |e: UiElement| render_tree(&tree_of(vec![(0, e)]), 10, false, None).text;

        let line = one(te("button", "a\"b\nc\td"));
        assert_eq!(line, "button \"a\\\"b\\nc\\td\"");
        assert!(!line.contains('\n'), "行の中に生の改行が無い");

        let long = "あ".repeat(100);
        assert_eq!(
            one(te("text", &long)),
            format!("text \"{}…\"", "あ".repeat(79))
        );
        let eighty = "x".repeat(80);
        assert_eq!(one(te("text", &eighty)), format!("text \"{eighty}\""));
        assert_eq!(
            one(te("text", &"x".repeat(81))),
            format!("text \"{}…\"", "x".repeat(79))
        );
        assert_eq!(
            one(te("text", &"\u{1}".repeat(100))),
            format!("text \"{}…\"", "\\u0001".repeat(79)),
            "逃がした後に切らない"
        );

        assert_eq!(one(te("button", "")), "button");
        let mut off = te("button", "保存");
        off.enabled = false;
        off.rect = Some(Rect::new(0, 0, 10, 10));
        assert_eq!(one(off), "button \"保存\" @5,5 disabled");
    }

    /// limit 行の後に出す行があるときだけ truncated。捨てた側の畳んだ要素は数えない。node_cap_hit も truncated
    #[test]
    fn render_tree_limit_boundary_and_node_cap() {
        let five = tree_of(vec![
            (0, te("window", "r")),
            (1, te("button", "a")),
            (1, te("button", "b")),
            (1, te("pane", "")),
            (1, te("button", "c")),
            (1, te("button", "d")),
        ]);
        let r = render_tree(&five, 3, false, None);
        assert_eq!((r.lines, r.truncated, r.folded), (3, true, 0));
        assert_eq!(r.text, "window \"r\"\n  button \"a\"\n  button \"b\"");
        let r = render_tree(&five, 5, false, None);
        assert_eq!((r.lines, r.truncated, r.folded), (5, false, 1));

        let three = tree_of(vec![
            (0, te("window", "r")),
            (1, te("button", "a")),
            (1, te("button", "b")),
        ]);
        let r = render_tree(&three, 3, false, None);
        assert_eq!((r.lines, r.truncated), (3, false), "ちょうど limit 行");

        let tail_folded = tree_of(vec![
            (0, te("window", "r")),
            (1, te("button", "a")),
            (1, te("button", "b")),
            (1, te("pane", "")),
        ]);
        let r = render_tree(&tail_folded, 3, false, None);
        assert_eq!((r.lines, r.truncated, r.folded), (3, false, 1));

        let mut capped = three.clone();
        capped.node_cap_hit = true;
        let r = render_tree(&capped, 10, false, None);
        assert_eq!((r.lines, r.truncated), (3, true));
    }

    /// 中心が空でない祖先のどれかの外なら真。空の祖先は使わない。矩形が無ければ偽 (D-176)
    #[test]
    fn center_clipped_is_true_only_when_center_is_outside_a_nonempty_ancestor() {
        let r = Some(Rect::new(0, 100, 10, 10)); // 中心 (5,105)
        assert!(center_clipped(r, &[Rect::new(0, 0, 100, 50)]));
        assert!(!center_clipped(r, &[Rect::new(0, 0, 100, 200)]));
        assert!(!center_clipped(r, &[]));
        assert!(
            !center_clipped(r, &[Rect::new(0, 0, 0, 0)]),
            "大きさ 0 の祖先は使わない"
        );
        assert!(center_clipped(
            r,
            &[Rect::new(0, 0, 100, 200), Rect::new(0, 0, 100, 50)]
        ));
        assert!(!center_clipped(None, &[Rect::new(0, 0, 100, 50)]));
    }

    /// 根に着かなかった読みでは印を付けない。着いたら祖先に仮想画面を足して見る (D-176)
    #[test]
    fn clip_verdict_uses_screen_only_when_root_was_reached() {
        let r = Some(Rect::new(0, 100, 10, 10)); // 中心 (5,105)
        let inside = [Rect::new(0, 0, 100, 200)];
        let outside = [Rect::new(0, 0, 100, 50)];
        assert!(!clip_verdict(
            r,
            &inside,
            false,
            Some(Rect::new(0, 0, 100, 50))
        ));
        assert!(
            !clip_verdict(r, &outside, false, None),
            "根に着かなければ、祖先が外でも偽"
        );
        assert!(!clip_verdict(
            r,
            &inside,
            true,
            Some(Rect::new(0, 0, 100, 200))
        ));
        assert!(clip_verdict(
            r,
            &inside,
            true,
            Some(Rect::new(0, 0, 100, 50))
        ));
        assert!(!clip_verdict(r, &inside, true, None));
        // 根の要素の形: 祖先は空で、仮想画面だけで見る
        assert!(clip_verdict(r, &[], true, Some(Rect::new(0, 0, 100, 50))));
    }

    /// clipped は真のときだけ JSON に出る (D-176)
    #[test]
    fn element_json_has_clipped_only_when_true() {
        let e = el("保存", "button", Some(Rect::new(0, 0, 10, 10)), None);
        let v = element_json(&e);
        assert!(v.get("clipped").is_none(), "{v}");
        let v = element_json(&UiElement { clipped: true, ..e });
        assert_eq!(v["clipped"], true, "{v}");
    }

    /// tree の印は畳んだ祖先の矩形でも判定し、all でも同じ。根の行は仮想画面だけで見る (D-176)
    #[test]
    fn render_tree_marks_clipped_lines_using_folded_ancestors_too() {
        let with_rect = |ty: &str, name: &str, r: Rect| UiElement {
            rect: Some(r),
            ..te(ty, name)
        };
        let t = tree_of(vec![
            (0, with_rect("pane", "", Rect::new(0, 0, 400, 400))),
            (1, with_rect("pane", "", Rect::new(0, 0, 200, 100))),
            (2, with_rect("button", "下", Rect::new(0, 150, 100, 30))),
            (2, with_rect("button", "上", Rect::new(0, 10, 100, 30))),
        ]);
        let big = Some(Rect::new(0, 0, 1000, 1000));
        let r = render_tree(&t, TREE_LIMIT_DEFAULT, false, big);
        assert_eq!(r.folded, 1, "{r:?}");
        assert_eq!(
            r.text,
            "pane @200,200\n  button \"下\" @50,165 clipped\n  button \"上\" @50,25"
        );
        let r = render_tree(&t, TREE_LIMIT_DEFAULT, true, big);
        assert_eq!(
            r.text,
            "pane @200,200\n  pane @100,50\n    button \"下\" @50,165 clipped\n    button \"上\" @50,25"
        );
        let r = render_tree(
            &t,
            TREE_LIMIT_DEFAULT,
            false,
            Some(Rect::new(0, 0, 100, 100)),
        );
        assert_eq!(r.text.lines().next(), Some("pane @200,200 clipped"));
    }

    /// 行の印の順は center、clipped、disabled (D-176)
    #[test]
    fn tree_line_puts_clipped_before_disabled() {
        let mut e = te("button", "保存");
        e.rect = Some(Rect::new(0, 0, 10, 10));
        e.enabled = false;
        assert_eq!(tree_line(&e, true), "button \"保存\" @5,5 clipped disabled");
        assert!(tree_line(&e, true).ends_with(" clipped disabled"));
    }
}
