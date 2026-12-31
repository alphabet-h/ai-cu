//! AI 向けの使い方の手引き。全文は `guide.md` の 1 つだけに書き、要点版と 1 節ずつの読み出しは、
//! 節の表 (`GUIDE_SECTIONS`) と同じ分け方で全文から切り出す (2 箇所に書かない。D-097、D-247)。

/// 手引きの全文 (`ai-cu guide --full`)。バイナリに埋め込むので、版と説明が必ず一致する (D-042)
pub const GUIDE: &str = include_str!("guide.md");

/// 手引きの 1 節。`name` は CLI の `--section` の値で、一度出したら変えない (呼び手が壊れる。D-247)
#[derive(Debug)]
pub struct GuideSection {
    pub name: &'static str,
    /// `guide.md` の見出しの行そのもの (`#` を含む)
    pub heading: &'static str,
    /// 要点版に入れるか。読み落とすと事故か拒否になる規則の節だけを真にする (D-097)。
    /// 真の節の本文にも、その規則だけを書く。欄の一覧や調べ方は `###` の節に置き、本文からは節の名前で指す (D-262)
    summary: bool,
    /// 要点版の断り書きで名前に添える補足。名前だけで分かるなら空
    gloss: &'static str,
}

const fn in_summary(name: &'static str, heading: &'static str) -> GuideSection {
    GuideSection {
        name,
        heading,
        summary: true,
        gloss: "",
    }
}

const fn more(name: &'static str, heading: &'static str, gloss: &'static str) -> GuideSection {
    GuideSection {
        name,
        heading,
        summary: false,
        gloss,
    }
}

/// 手引きの節の表。並びは `guide.md` の見出しの並びと同じ (テストで突き合わせる)
pub const GUIDE_SECTIONS: &[GuideSection] = &[
    in_summary("points", "## 要点"),
    in_summary("first_checks", "## 最初に確かめること"),
    more("flow", "## 基本の流れ", "基本の流れ"),
    more(
        "steps",
        "## 一手ずつ操作する (押して、撮る)",
        "一手ずつの操作",
    ),
    more(
        "find",
        "## 要素を探す (find) と文字列を読む (text)",
        "tree と text も",
    ),
    more("wait_for", "### 条件がそろうまで待つ (wait_for)", ""),
    more("pixel", "### 点の色を読む (pixel)", ""),
    in_summary("coords", "## 座標 (最も間違えやすい)"),
    in_summary("focus", "## ウィンドウを前面にする"),
    more("script", "## 操作列 JSON", "操作列 JSON"),
    more(
        "key_down",
        "### キーを押したまま字を送る (key_down / key_up)",
        "",
    ),
    more("resize", "### 窓の大きさを変える (resize)", ""),
    more("minimize", "### 窓を最小化する (minimize)", ""),
    more("restore", "### 最小化の窓を戻す (restore)", ""),
    more(
        "clipboard",
        "### クリップボードに文字を置く (clipboard)",
        "",
    ),
    in_summary("close", "## 終わり方の例 (保存せずに閉じる)"),
    in_summary("exit_codes", "## 終了コードと次の手"),
    more(
        "error_detail",
        "### 失敗の詳しい欄を読む (error_detail)",
        "",
    ),
    in_summary("rules", "## してはいけないこと"),
    in_summary("mcp", "## MCP の道具として呼ばれているとき"),
    more(
        "status",
        "### 枠と待ちの長さを調べる (status)",
        "枠と待ちの長さ",
    ),
];

/// 分けた 1 節。`body` は見出しの行から、次の見出しの行の前まで
struct Part<'a> {
    heading: &'a str,
    body: &'a str,
}

/// 前書きと節に分ける。節は「## 」か「### 」で始まる行から始まる。``` で囲んだ中の行は見出しと数えない
fn split_sections(text: &str) -> (&str, Vec<Part<'_>>) {
    let mut starts = Vec::new();
    let mut at = 0;
    let mut in_fence = false;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if !in_fence && (line.starts_with("## ") || line.starts_with("### ")) {
            starts.push((at, line.trim_end()));
        }
        at += line.len();
    }
    let preface_end = starts.first().map_or(text.len(), |(s, _)| *s);
    let parts = starts
        .iter()
        .enumerate()
        .map(|(i, &(start, heading))| {
            let end = starts.get(i + 1).map_or(text.len(), |(s, _)| *s);
            Part {
                heading,
                body: &text[start..end],
            }
        })
        .collect();
    (&text[..preface_end], parts)
}

fn section_by_heading(heading: &str) -> Option<&'static GuideSection> {
    GUIDE_SECTIONS.iter().find(|s| s.heading == heading)
}

/// 読める節の名前 (`GUIDE_SECTIONS` の順)
pub fn guide_section_names() -> impl Iterator<Item = &'static str> {
    GUIDE_SECTIONS.iter().map(|s| s.name)
}

/// 要点版に無い節の名前 (補足があれば括弧で添える) の並び
pub fn guide_more_sections() -> String {
    GUIDE_SECTIONS
        .iter()
        .filter(|s| !s.summary)
        .map(|s| {
            if s.gloss.is_empty() {
                s.name.to_string()
            } else {
                format!("{} ({})", s.name, s.gloss)
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

/// 手引きの要点版 (`ai-cu guide`、MCP の `guide` の引数なし)。前書き、断り書き、表で要点版に入れるとした節だけを
/// 元の順で並べる (D-097)
pub fn guide_summary() -> String {
    let (preface, parts) = split_sections(GUIDE);
    let mut out = format!(
        "{preface}これは要点版。続きは節の名前で読む: `ai-cu guide --section find` (MCP は `section`)。要点版に無い節: {}。全文は `ai-cu guide --full` (MCP は `full: true`)\n\n",
        guide_more_sections()
    );
    for part in &parts {
        if section_by_heading(part.heading).is_some_and(|s| s.summary) {
            out.push_str(part.body);
        }
    }
    out
}

/// 手引きの 1 節。頭に要点版を先に読む案内を付ける。「### 」の節を持つ「## 」の節は、子の本文を入れず、
/// 末尾に子の名前だけを並べる。表に無い名前は `None` (D-247)
pub fn guide_section(name: &str) -> Option<String> {
    let section = GUIDE_SECTIONS.iter().find(|s| s.name == name)?;
    let (_, parts) = split_sections(GUIDE);
    let at = parts.iter().position(|p| p.heading == section.heading)?;
    let mut out = format!(
        "これは手引きの節 `{name}`。初めてなら、先に要点版 (`ai-cu guide`、MCP は引数なし) を読む。\n\n{}\n",
        parts[at].body.trim_end()
    );
    if section.heading.starts_with("## ") {
        let children: Vec<String> = parts[at + 1..]
            .iter()
            .take_while(|p| p.heading.starts_with("### "))
            .filter_map(|p| section_by_heading(p.heading))
            .map(|s| format!("`{}`", s.name))
            .collect();
        if !children.is_empty() {
            out.push_str(&format!(
                "\nこの節の続きは別に読む: {}\n",
                children.join("、")
            ));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// 表の見出しは、手引きの見出しと数も順も同じ。節を足して表に足し忘れると落ちる (D-247)
    #[test]
    fn guide_sections_match_headings() {
        let (_, parts) = split_sections(GUIDE);
        let found: Vec<&str> = parts.iter().map(|p| p.heading).collect();
        let table: Vec<&str> = GUIDE_SECTIONS.iter().map(|s| s.heading).collect();
        assert_eq!(found, table);
        let mut names: Vec<&str> = guide_section_names().collect();
        for n in &names {
            assert!(
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{n}"
            );
        }
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "名前が重なっている");
    }

    /// 前書きと節の本文を順につなぐと、全文と一字一句同じ (どの行も落とさない)
    #[test]
    fn guide_sections_cover_the_whole_guide() {
        let (preface, parts) = split_sections(GUIDE);
        let joined: String = std::iter::once(preface)
            .chain(parts.iter().map(|p| p.body))
            .collect();
        assert!(joined == GUIDE, "つないだものが全文と違う");
    }

    #[test]
    fn guide_split_ignores_headings_in_code_fence() {
        let (preface, parts) = split_sections("前\n## a\n```\n## x\n### y\n```\n後\n### b\n");
        assert_eq!(preface, "前\n");
        let got: Vec<(&str, &str)> = parts.iter().map(|p| (p.heading, p.body)).collect();
        assert_eq!(
            got,
            [
                ("## a", "## a\n```\n## x\n### y\n```\n後\n"),
                ("### b", "### b\n")
            ]
        );
    }

    #[test]
    fn guide_section_returns_one_section_with_pointer_to_summary() {
        let s = guide_section("resize").unwrap();
        let first = s.lines().next().unwrap();
        for word in ["`resize`", "要点版", "`ai-cu guide`"] {
            assert!(first.contains(word), "{word}: {first}");
        }
        let headings: Vec<&str> = s.lines().filter(|l| l.starts_with('#')).collect();
        assert_eq!(headings, ["### 窓の大きさを変える (resize)"]);
        assert!(!s.contains("この節の続きは別に読む"), "{s}");
    }

    #[test]
    fn guide_section_with_children_lists_them_without_their_body() {
        for (name, last) in [
            (
                "script",
                "この節の続きは別に読む: `key_down`、`resize`、`minimize`、`restore`、`clipboard`",
            ),
            ("find", "この節の続きは別に読む: `wait_for`、`pixel`"),
            ("exit_codes", "この節の続きは別に読む: `error_detail`"),
            ("mcp", "この節の続きは別に読む: `status`"),
        ] {
            let s = guide_section(name).unwrap();
            assert!(!s.lines().any(|l| l.starts_with("### ")), "{s}");
            assert_eq!(s.lines().last(), Some(last));
        }
    }

    /// `marker` の直後から次の `end` までの語を集める
    fn names_after<'a>(text: &'a str, marker: &str, end: char) -> Vec<&'a str> {
        text.match_indices(marker)
            .filter_map(|(at, _)| text[at + marker.len()..].split(end).next())
            .collect()
    }

    /// 手引きの中の相互参照と、`text --max-chars` の help が指す節は、どれも名前で読める。
    /// 節だけを読むと「上の」「下の」の先が無いので、見出しを位置で指さない
    #[test]
    fn guide_cross_references_name_existing_sections() {
        let refs = names_after(GUIDE, "節 `", '`');
        assert!(!refs.is_empty(), "相互参照が見つからない");
        for name in refs {
            assert!(guide_section(name).is_some(), "手引きが指す節 {name}");
        }
        for by_position in ["上の「", "下の「"] {
            assert!(!GUIDE.contains(by_position), "{by_position}");
        }
        let cli = crate::cli::Cli::command();
        let help = cli
            .find_subcommand("text")
            .and_then(|c| c.get_arguments().find(|a| a.get_id() == "max_chars"))
            .and_then(|a| a.get_help())
            .expect("text --max-chars の help がある")
            .to_string();
        let refs = names_after(&help, "--section ", '`');
        assert!(!refs.is_empty(), "{help}");
        for name in refs {
            assert!(guide_section(name).is_some(), "help が指す節 {name}");
        }
    }

    /// 打った先の要素 (`typed_into`。D-246) の読み方は、一手ずつの節にだけ書く (要点版の余白を使わない。D-247)
    #[test]
    fn guide_steps_section_mentions_typed_into() {
        let s = guide_section("steps").unwrap();
        assert!(
            s.lines()
                .any(|l| l.contains("typed_into") && l.contains("null")),
            "{s}"
        );
        assert!(!guide_summary().contains("typed_into"));
    }

    /// 操作列の `find` (D-254) は、節 `script` では種類の並びに名前だけを挙げ、使い方と例は節 `find` に書く。
    /// 例は操作列として読め、`find` が 2 つある
    #[test]
    fn guide_find_section_shows_find_action() {
        let script = guide_section("script").unwrap();
        let kinds = script
            .lines()
            .find(|l| l.starts_with("- 種類: "))
            .expect("種類の項がある");
        assert!(kinds.contains("`find` (節 `find`)"), "{kinds}");

        let s = guide_section("find").unwrap();
        let line = s
            .lines()
            .find(|l| l.contains("`found[]`"))
            .expect("操作列の find の項がある");
        for word in [
            "`run`",
            "`action_index`",
            "`automation_id`",
            "`focused`",
            "`limit`",
            "空でも成功",
            "同じ `note` は最初の件にだけ付く",
            "合計 1000 個まで",
            "`truncated`",
            "`wait` か `wait_for`",
        ] {
            assert!(line.contains(word), "{word}: {line}");
        }
        let (_, rest) = s.split_once("```json\n").expect("操作列の例がある");
        let (example, _) = rest.split_once("```").expect("例の終わりがある");
        let script = crate::script::Script::from_json(example).expect("例が操作列として読める");
        let finds: Vec<_> = script
            .actions
            .iter()
            .filter(|a| a.type_name() == "find")
            .collect();
        assert_eq!(finds.len(), 2, "{example}");
        for a in &script.actions {
            assert_eq!(crate::script::shape_issue(a), None, "{a:?}");
        }
    }

    /// `key_repeat` (D-256) は、節 `script` では種類の並びに名前だけを挙げ、使い方と例、打ち直すときの数え方は節 `key_down` に
    /// 書く。例は操作列として読め、検証を通る。要点版には入れない
    #[test]
    fn guide_key_down_section_shows_key_repeat() {
        let script = guide_section("script").unwrap();
        assert!(
            script.contains("`key_down` / `key_up` / `key_repeat` (`keys`。run の中だけ)"),
            "{script}"
        );
        let s = guide_section("key_down").unwrap();
        for word in [
            "それぞれの押下の前に `interval_ms`",
            "繰り返しが止まる",
            "足す `key_down` の押下も 1 回と数える",
            "`key_up` より前に無ければ減らさない",
        ] {
            assert!(s.contains(word), "{word}: {s}");
        }
        let example = s
            .split("```json\n")
            .skip(1)
            .filter_map(|b| b.split("```").next())
            .find(|b| b.contains("key_repeat"))
            .expect("key_repeat の例がある");
        let script = crate::script::Script::from_json(example).expect("例が操作列として読める");
        let cfg = crate::config::Config::parse(
            "version = 1\n[general]\ninput_enabled = true\ncapture_enabled = true\n[allow]\nprocesses = [\"notepad.exe\"]\n",
        )
        .unwrap();
        let layer = crate::config::Layer::from_config(&cfg, "t").unwrap();
        let v = crate::validate::validate(&script, &crate::policy::Policy::new(vec![layer]), None);
        assert!(v.ok(), "{:?}", v.issues);
        // 文の「例は 21 回」と合う
        let presses: u32 = 1 + v.key_repeats.iter().map(|k| k.repeat).sum::<u32>();
        assert!(s.contains(&format!("例は {presses} 回")), "{presses}: {s}");
        assert!(!guide_summary().contains("key_repeat"));
    }

    /// `until` つきの `scroll` (D-255) は、節 `find` の `clipped` の項に使い方と例を書く。例は操作列の 1 操作として読める。
    /// 要点版に入る終了コードの節は、15 が回した後でも返ることを言い、`error.detail` の欄は節 `error_detail` が言う
    #[test]
    fn guide_mentions_scroll_until_in_find_section_and_exit_15() {
        let s = guide_section("find").unwrap();
        let line = s
            .lines()
            .find(|l| l.starts_with("- `clipped: true`"))
            .expect("clipped の項がある");
        for word in [
            "`until` つきの `scroll`",
            "`--until-process`",
            "`scrolled[].element.center`",
            "`detail.clicks_sent`",
        ] {
            assert!(line.contains(word), "{word}: {line}");
        }
        let (_, rest) = line.split_once("回す: `").expect("例がある");
        let (example, _) = rest.split_once('`').expect("例の終わりがある");
        let script = format!(r#"{{"version": 1, "actions": [{example}]}}"#);
        let script = crate::script::Script::from_json(&script).expect("例が操作列として読める");
        let action = &script.actions[0];
        assert!(
            matches!(
                action,
                crate::script::Action::Scroll { clicks, until: Some(_), .. } if *clicks < 0
            ),
            "{action:?}"
        );
        assert_eq!(crate::script::shape_issue(action), None);

        let summary = guide_summary();
        let row = summary
            .lines()
            .find(|l| l.starts_with("| 15 | wait_timeout |"))
            .expect("15 の行がある");
        for word in [
            "`until` つきの `scroll` は回した後でも 15",
            "`detail.clicks_sent`",
        ] {
            assert!(row.contains(word), "{word}: {row}");
        }
        let section = guide_section("error_detail").expect("節 error_detail がある");
        let detail = section
            .lines()
            .find(|l| l.starts_with("`error.detail` の状況"))
            .expect("error.detail の段落がある");
        assert!(
            detail.contains("`stopped_by`、`clicks_sent`、`element`"),
            "{detail}"
        );
    }

    /// `end_session` (D-252) は、操作列の節に、隠れた窓の名指し方、試すだけの `cancel`、頼まれたときだけ使うこと、
    /// `close` の代わりにしないことを書く。要点版は、隠れた窓に「操作はできない」と言わず、使える操作の名前だけを言う
    #[test]
    fn guide_mentions_end_session_in_script_section() {
        let s = guide_section("script").unwrap();
        let line = s
            .lines()
            .find(|l| l.starts_with("- `end_session`"))
            .expect("end_session の項がある");
        for word in [
            "頼まれたときだけ使う",
            "`close` で残ったアプリや隠れたアプリを終わらせる代わりにしない",
            "終わらせ方は人間に聞く",
            "人が使っている窓があれば先に聞く",
            "許可は `end_session`、`close`、撮影の 3 つ",
            "`windows --include-hidden`",
            "`cancel: true` (問い合わせた後に「終わらない」と伝える)",
            "`agreed`",
            "`told`",
            "`exited`",
            "`windows[].reply_ms`",
        ] {
            assert!(line.contains(word), "{word}: {line}");
        }
        let kinds = s
            .lines()
            .find(|l| l.starts_with("- 種類: "))
            .expect("種類の項がある");
        assert!(
            kinds.contains("`end_session` (`process`、`hwnd`、"),
            "{kinds}"
        );
        let summary = guide_summary();
        assert!(!summary.contains("操作はできない"), "{summary}");
        assert!(summary.contains("操作は`end_session`だけ"), "{summary}");
    }

    /// `background_click` (D-260) は、節 `script` では種類の並びに名前と欄だけを挙げ、使う場面、例、2 つの許可、本物の入力で
    /// ないこと、効かないときの次の手は節 `steps` に書く。例は操作列の 1 操作として読める。要点版には入れない
    #[test]
    fn guide_mentions_background_click_in_steps_section() {
        let s = guide_section("steps").unwrap();
        let line = s
            .lines()
            .find(|l| l.contains("`background_click`"))
            .expect("background_click の項がある");
        for word in [
            "普段は `click`",
            "許可は `background_click` と `click` の 2 つ",
            "本物の入力ではなく",
            "効かないアプリがあり",
            "効いたかは結果の `background_clicked[]` から分からない",
            "繰り返さず、`focus` してから `click` する",
        ] {
            assert!(line.contains(word), "{word}: {line}");
        }
        let (_, rest) = line.split_once("(例 `").expect("例がある");
        let (example, _) = rest.split_once('`').expect("例の終わりがある");
        let script = format!(r#"{{"version": 1, "actions": [{example}]}}"#);
        let script = crate::script::Script::from_json(&script).expect("例が操作列として読める");
        assert_eq!(script.actions[0].type_name(), "background_click");
        assert_eq!(crate::script::shape_issue(&script.actions[0]), None);

        let script = guide_section("script").unwrap();
        let kinds = script
            .lines()
            .find(|l| l.starts_with("- 種類: "))
            .expect("種類の項がある");
        assert!(
            kinds.contains("`background_click` (`process`、`hwnd`、`x`、`y`)"),
            "{kinds}"
        );
        assert!(!guide_summary().contains("background_click"));
    }

    /// `flash` (D-264) は、節 `script` では種類の並びに名前と欄だけを挙げ、使う場面、例、許可、終わりの目安は節 `steps` に
    /// 書く。例は操作列の 1 操作として読める。要点版には入れない
    #[test]
    fn guide_mentions_flash_in_steps_section() {
        let s = guide_section("steps").unwrap();
        let line = s
            .lines()
            .find(|l| l.contains("`flash`"))
            .expect("flash の項がある");
        for word in [
            "フォーカスの読みが崩れないか",
            "人への通知には使わない",
            "許可は `flash` の 1 つ",
            "終わりを待たずに次の操作へ進む",
            "`count` x 2 x `interval_ms` ミリ秒",
            "`flashed[]` は送ったことだけを言う",
        ] {
            assert!(line.contains(word), "{word}: {line}");
        }
        // 範囲と省略時の値は、書式の定数と同じ
        use crate::script::{
            FLASH_COUNT_MAX, FLASH_INTERVAL_DEFAULT_MS, FLASH_INTERVAL_MAX_MS,
            FLASH_INTERVAL_MIN_MS,
        };
        for range in [
            format!("`count` は 1〜{FLASH_COUNT_MAX}、"),
            format!(
                "`interval_ms` は {FLASH_INTERVAL_MIN_MS}〜{FLASH_INTERVAL_MAX_MS} (省略は {FLASH_INTERVAL_DEFAULT_MS})"
            ),
        ] {
            assert!(line.contains(&range), "{range}: {line}");
        }
        let (_, rest) = line.split_once("(例 `").expect("例がある");
        let (example, _) = rest.split_once('`').expect("例の終わりがある");
        let script = format!(r#"{{"version": 1, "actions": [{example}]}}"#);
        let script = crate::script::Script::from_json(&script).expect("例が操作列として読める");
        assert_eq!(script.actions[0].type_name(), "flash");
        assert_eq!(crate::script::shape_issue(&script.actions[0]), None);

        let script = guide_section("script").unwrap();
        let kinds = script
            .lines()
            .find(|l| l.starts_with("- 種類: "))
            .expect("種類の項がある");
        assert!(
            kinds.contains("`flash` (`process`、`count`、省略可の `title`、`hwnd`、`interval_ms`)"),
            "{kinds}"
        );
        assert!(!guide_summary().contains("flash"));
    }

    /// 欄の一覧と調べ方は節 `error_detail` と `status` にあり、要点版にはその節を指す文と、読み落とすと事故か拒否になる
    /// 規則だけが残る (D-262)
    #[test]
    fn guide_summary_points_to_detail_and_status_sections() {
        let s = guide_summary();
        assert!(
            !s.lines().any(|l| l.starts_with("`error.detail` の状況")),
            "{s}"
        );
        assert!(!s.contains("indicator.frame"), "{s}");
        assert!(s.contains("節 `error_detail`"), "{s}");
        let pointer = s
            .split(['。', '\n'])
            .find(|l| l.contains("節 `status`"))
            .expect("節 status を指す文がある");
        for word in ["青枠", "`lead_ms`"] {
            assert!(pointer.contains(word), "{word}: {pointer}");
        }
        assert!(
            s.lines()
                .any(|l| l.contains("10 や 14 で断られたら") && l.contains("`retry_after_ms`")),
            "{s}"
        );
        for head in ["`error.fix` が無いとき", "前面化について"] {
            assert!(s.lines().any(|l| l.starts_with(head)), "{head}: {s}");
        }

        let status = guide_section("status").expect("節 status がある");
        for word in [
            "`indicator.frame`",
            "`lead_ms`",
            "30 秒で待ちきれなければ 16",
        ] {
            assert!(status.contains(word), "{word}: {status}");
        }
    }

    #[test]
    fn guide_section_unknown_is_none() {
        for name in ["tree", "", "Resize"] {
            assert!(guide_section(name).is_none(), "{name}");
        }
    }

    /// 大きさは読む単位の節で見張る (D-247)。全文は字数で見張る。Claude Code が結果をファイルに逃がす 2 つの境目のうち、
    /// 変数で変えられない 50000 字の方を守るため (D-262)。最初の節は「要点」(D-097)
    #[test]
    fn guide_sections_stay_within_size_budget() {
        let (_, parts) = split_sections(GUIDE);
        assert_eq!(parts[0].heading, "## 要点");
        for p in &parts {
            let name = section_by_heading(p.heading).map_or("(表に無い)", |s| s.name);
            assert!(
                p.body.len() <= 8_000,
                "節 {name} の本文が {} バイトになった。節を `###` に分ける (D-247)",
                p.body.len()
            );
        }
        let chars = GUIDE.chars().count();
        assert!(
            chars <= 45_000,
            "手引きの全文が {chars} 字になった。D-262 を見直す"
        );
    }

    /// 要点版は上限 21000 バイトに収め、前書き・断り書き・表で真の節を含み、偽の節を含まず、断り書きに
    /// 要点版に無い節の名前と、節ごとと全文の読み方を挙げる (D-097、D-247。上限は D-114 で 20000 から 21000 にした)
    #[test]
    fn guide_summary_keeps_flagged_sections_only_and_stays_within_size_budget() {
        let s = guide_summary();
        assert!(
            s.len() <= 21_000,
            "要点版が {} バイトになった (全文 {} バイト)。D-097、D-114、D-227 を見直す",
            s.len(),
            GUIDE.len()
        );
        let (preface, _) = split_sections(GUIDE);
        assert!(s.starts_with(preface), "{s}");
        let notice = s
            .lines()
            .find(|l| l.starts_with("これは要点版。"))
            .expect("断り書きがある");
        for word in [
            "`ai-cu guide --section find`",
            "`section`",
            "`ai-cu guide --full`",
            "`full: true`",
        ] {
            assert!(notice.contains(word), "{word}: {notice}");
        }
        let (_, list) = notice
            .split_once("要点版に無い節: ")
            .expect("節の並びがある");
        let (list, _) = list.split_once("。全文は").expect("並びの終わりがある");
        let listed: Vec<&str> = list
            .split('、')
            .map(|n| n.split(' ').next().unwrap())
            .collect();
        let omitted: Vec<&str> = GUIDE_SECTIONS
            .iter()
            .filter(|x| !x.summary)
            .map(|x| x.name)
            .collect();
        assert_eq!(listed, omitted);
        for section in GUIDE_SECTIONS {
            assert_eq!(
                s.lines().any(|l| l == section.heading),
                section.summary,
                "{}",
                section.heading
            );
        }
        // 終了コードの表は要点版にも入る (表の中身は error.rs のテストが全文と ErrorKind で突き合わせる)
        assert!(s.contains("| 15 | wait_timeout |"), "{s}");
    }
}
