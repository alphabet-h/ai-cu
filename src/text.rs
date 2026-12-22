//! 1 行に出す文字列の整え方 (MCP のログと TUI で同じ規則を使う)。

/// 行の表示を割る文字 (制御文字と U+2028・U+2029。改行、復帰、U+0085、ESC を含む) を `\u{a}` の形に替える。
/// 相手の決める文字 (clientInfo.name、窓の題名など) が行や端末の表示を崩さないように、出口で 1 回掛ける (D-140、D-213)
pub(crate) fn escape_line_breaks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}
