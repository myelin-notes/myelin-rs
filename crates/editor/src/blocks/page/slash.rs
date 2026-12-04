use std::ops::Range;

use web_time::{SystemTime, UNIX_EPOCH};

use super::{keys::{Change, line_range}, syntax::row_at};

#[derive(Clone, Copy)]
enum Action {
    /// Retypes the line: its block syntax becomes this prefix.
    Block(&'static str),
    Inline(&'static str, &'static str),
    /// Text and the caret offset inside it.
    Fenced(&'static str, usize),
    Table,
    Date(i64, bool),
    PageBreak,
}

pub struct Item {
    pub title: &'static str,
    pub detail: &'static str,
    keywords: &'static [&'static str],
    action: Action,
}

impl Item {
    pub fn is_table(&self) -> bool {
        matches!(self.action, Action::Table)
    }

    fn block(&self) -> bool {
        matches!(self.action, Action::Block(_) | Action::Fenced(..) | Action::Table | Action::PageBreak)
    }
}

const fn item(title: &'static str, detail: &'static str, keywords: &'static [&'static str], action: Action) -> Item {
    Item { title, detail, keywords, action }
}

// Embed and note link are left out until the app has something to embed or link to; an image is a blob or local path.
pub static ITEMS: &[Item] = &[
    item("Heading 1", "#", &["heading", "h1", "title", "#"], Action::Block("# ")),
    item("Heading 2", "##", &["heading", "h2", "section", "##"], Action::Block("## ")),
    item("Heading 3", "###", &["heading", "h3", "subheading", "###"], Action::Block("### ")),
    item("Quote", ">", &["quote", "blockquote", ">"], Action::Block("> ")),
    item("Callout", "> [!note]", &["callout", "note", "info", "aside", "[!note]"], Action::Block("> [!note] ")),
    item("Bullet list", "-", &["bullet", "list", "unordered", "-", "*"], Action::Block("- ")),
    item("Numbered list", "1.", &["numbered", "ordered", "list", "1."], Action::Block("1. ")),
    item("Checklist", "- [ ]", &["todo", "task", "check", "checklist", "[]"], Action::Block("- [ ] ")),
    item("Paragraph", "", &["paragraph", "text", "body", "plain"], Action::Block("")),
    item("Table", "2x2", &["table", "grid", "rows", "columns"], Action::Table),
    item("Page break", "", &["page break", "new page", "break"], Action::PageBreak),
    item("Code block", "```", &["code", "code block", "fence", "```"], Action::Fenced("```\n\n```", 4)),
    item("Diagram", "```mermaid", &["diagram", "mermaid", "flowchart", "chart", "graph"], Action::Fenced("```mermaid\n\n```", 11)),
    item("Math block", "$$", &["math", "equation", "latex", "formula", "$$"], Action::Fenced("$$\n\n$$", 3)),
    item("Bold", "**", &["bold", "strong", "**"], Action::Inline("**", "**")),
    item("Italic", "*", &["italic", "emphasis", "em", "*"], Action::Inline("*", "*")),
    item("Image", "![]()", &["image", "img", "photo", "picture", "figure", "![]()"], Action::Inline("![", "]()")),
    item("Link", "[]()", &["link", "url", "hyperlink", "[]()"], Action::Inline("[", "]()")),
    item("Inline code", "`", &["code", "inline", "`"], Action::Inline("`", "`")),
    item("Today", "", &["date", "today", "now", "current"], Action::Date(0, false)),
    item("Tomorrow", "", &["date", "tomorrow", "next"], Action::Date(1, false)),
    item("Yesterday", "", &["date", "yesterday", "previous", "last"], Action::Date(-1, false)),
    item("Now", "", &["date", "time", "now", "timestamp", "current"], Action::Date(0, true)),
];

pub struct Active {
    /// The slash and what was typed after it.
    pub range: Range<usize>,
    pub query: String,
    /// At the start of its block's text, where block actions apply.
    pub block: bool,
}

/// A slash typed at the start of a block's text or after whitespace, with no whitespace between it and the caret.
pub fn find(src: &str, caret: usize) -> Option<Active> {
    let row = row_at(src, caret);
    let before = &src[row.at.start..caret];
    let slash = before.rfind('/')?;
    let query = &before[slash + 1..];
    let at = row.at.start + slash;
    let ok = slash == 0 || before[..slash].ends_with(char::is_whitespace);
    if !ok || query.contains(char::is_whitespace) || row.fenced() {
        return None;
    }
    let block = row.content() == at;
    Some(Active { range: at..caret, query: query.to_lowercase(), block })
}

pub fn filter(a: &Active) -> Vec<&'static Item> {
    ITEMS.iter().filter(|i| (a.block || !i.block()) && (a.query.is_empty() || i.title.to_lowercase().contains(&a.query) || i.keywords.iter().any(|k| k.contains(&a.query)))).collect()
}

/// Days since the epoch to (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

// ponytail: dates are English and UTC; use the platform locale and zone when one is exposed.
pub fn date_text(unix_secs: i64, offset_days: i64, time: bool) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let (y, m, d) = civil(unix_secs.div_euclid(86_400) + offset_days);
    let day = format!("{} {d}, {y}", MONTHS[m as usize - 1]);
    let s = unix_secs.rem_euclid(86_400);
    if time { format!("{day} at {:02}:{:02} UTC", s / 3600, s % 3600 / 60) } else { day }
}

pub fn apply(src: &str, a: &Active, item: &Item) -> Change {
    let line = line_range(src, a.range.start);
    let at = |n: usize| (n, n);
    match item.action {
        Action::Block(p) => {
            let tail = line.start..a.range.end;
            Change::replace(tail, p, at(line.start + p.len()))
        }
        Action::Inline(open, close) => {
            let s = format!("{open}{close}");
            Change::replace(a.range.clone(), s, at(a.range.start + open.len()))
        }
        Action::Fenced(text, caret) => {
            let p = row_at(src, a.range.start).pre.len;
            Change::replace(line.start + p..a.range.end, text, at(line.start + p + caret))
        }
        // The menu inserts an embed through `PageEdit::pick_slash`; this only clears the slash.
        Action::Table => Change::replace(a.range.clone(), "", at(a.range.start)),
        Action::Date(days, time) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let t = date_text(now, days, time);
            Change::replace(a.range.clone(), t.clone(), at(a.range.start + t.len()))
        }
        Action::PageBreak => {
            let t = format!("{}\n\n", super::markdown::PAGE_BREAK);
            Change::replace(a.range.clone(), t.clone(), at(a.range.start + t.len()))
        }
    }
}
