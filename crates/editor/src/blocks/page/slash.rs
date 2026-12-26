use std::{ops::Range, sync::OnceLock};

use myelin_core::node::{Kind, Node};
use web_time::{SystemTime, UNIX_EPOCH};

use ui::i18n::{Key, keys::canvas::slashInsert as k};

use super::keys::Mark;

#[derive(Clone, Debug)]
pub enum Action {
    /// Retypes the node as this kind.
    Kind(Kind),
    /// Typing continues with the mark on.
    Mark(Mark),
    Table,
    PageBreak,
    Image,
    Link,
    Date(i64, bool),
}

pub struct Item {
    pub title: &'static str,
    pub label: Key,
    pub detail: &'static str,
    keywords: &'static [&'static str],
    pub action: Action,
}

impl Item {
    /// Applies to a whole node, so only at the start of its text.
    fn block(&self) -> bool {
        matches!(
            self.action,
            Action::Kind(_) | Action::Table | Action::PageBreak | Action::Image
        )
    }
}

fn item(
    title: &'static str,
    label: Key,
    detail: &'static str,
    keywords: &'static [&'static str],
    action: Action,
) -> Item {
    Item {
        title,
        label,
        detail,
        keywords,
        action,
    }
}

pub fn items() -> &'static [Item] {
    static ITEMS: OnceLock<Vec<Item>> = OnceLock::new();
    ITEMS.get_or_init(build)
}

// Embed and note link are left out until the app has something to embed or link to.
fn build() -> Vec<Item> {
    let (quote, callout) = (
        Kind::Quote { callout: None },
        Kind::Quote {
            callout: Some("note".into()),
        },
    );
    vec![
        item(
            "Heading 1",
            k::heading1::title,
            "#",
            &["heading", "h1", "title", "#"],
            Action::Kind(Kind::Heading(1)),
        ),
        item(
            "Heading 2",
            k::heading2::title,
            "##",
            &["heading", "h2", "section", "##"],
            Action::Kind(Kind::Heading(2)),
        ),
        item(
            "Heading 3",
            k::heading3::title,
            "###",
            &["heading", "h3", "subheading", "###"],
            Action::Kind(Kind::Heading(3)),
        ),
        item(
            "Quote",
            k::quote::title,
            ">",
            &["quote", "blockquote", ">"],
            Action::Kind(quote),
        ),
        item(
            "Callout",
            k::callout::title,
            "> [!note]",
            &["callout", "note", "info", "aside", "[!note]"],
            Action::Kind(callout),
        ),
        item(
            "Bullet list",
            k::bulletList::title,
            "-",
            &["bullet", "list", "unordered", "-", "*"],
            Action::Kind(Kind::Bullet { level: 0 }),
        ),
        item(
            "Numbered list",
            k::numberedList::title,
            "1.",
            &["numbered", "ordered", "list", "1."],
            Action::Kind(Kind::Ordered { level: 0, start: 1 }),
        ),
        item(
            "Checklist",
            k::todo::title,
            "- [ ]",
            &["todo", "task", "check", "checklist", "[]"],
            Action::Kind(Kind::Task {
                level: 0,
                checked: false,
            }),
        ),
        item(
            "Paragraph",
            k::paragraph::title,
            "",
            &["paragraph", "text", "body", "plain"],
            Action::Kind(Kind::Para),
        ),
        item(
            "Table",
            k::table::title,
            "2x2",
            &["table", "grid", "rows", "columns"],
            Action::Table,
        ),
        item(
            "Page break",
            k::pageBreak::title,
            "",
            &["page break", "new page", "break"],
            Action::PageBreak,
        ),
        item(
            "Code block",
            k::codeBlock::title,
            "```",
            &["code", "code block", "fence", "```"],
            Action::Kind(Kind::Code {
                lang: String::new(),
                id: None,
            }),
        ),
        item(
            "Diagram",
            k::diagram::title,
            "```mermaid",
            &["diagram", "mermaid", "flowchart", "chart", "graph"],
            Action::Kind(Kind::Mermaid),
        ),
        item(
            "Math block",
            k::mathBlock::title,
            "$$",
            &["math", "equation", "latex", "formula", "$$"],
            Action::Kind(Kind::Math),
        ),
        item(
            "Bold",
            k::bold::title,
            "**",
            &["bold", "strong", "**"],
            Action::Mark(Mark::Bold),
        ),
        item(
            "Italic",
            k::italic::title,
            "*",
            &["italic", "emphasis", "em", "*"],
            Action::Mark(Mark::Italic),
        ),
        item(
            "Image",
            k::image::title,
            "![]()",
            &["image", "img", "photo", "picture", "figure", "![]()"],
            Action::Image,
        ),
        item(
            "Link",
            k::link::title,
            "[]()",
            &["link", "url", "hyperlink", "[]()"],
            Action::Link,
        ),
        item(
            "Inline code",
            k::inlineCode::title,
            "`",
            &["code", "inline", "`"],
            Action::Mark(Mark::Code),
        ),
        item(
            "Today",
            k::today::title,
            "",
            &["date", "today", "now", "current"],
            Action::Date(0, false),
        ),
        item(
            "Tomorrow",
            k::tomorrow::title,
            "",
            &["date", "tomorrow", "next"],
            Action::Date(1, false),
        ),
        item(
            "Yesterday",
            k::yesterday::title,
            "",
            &["date", "yesterday", "previous", "last"],
            Action::Date(-1, false),
        ),
        item(
            "Now",
            k::now::title,
            "",
            &["date", "time", "now", "timestamp", "current"],
            Action::Date(0, true),
        ),
    ]
}

pub struct Active {
    pub node: usize,
    /// The slash and what was typed after it, in the node's text.
    pub range: Range<usize>,
    pub query: String,
    /// At the start of the node's text, where block actions apply.
    pub block: bool,
}

/// A slash typed at the start of a rich text node or after whitespace, with no whitespace between it and the caret.
pub fn find(node: usize, n: &Node, caret: usize) -> Option<Active> {
    if !n.kind.is_rich() || !n.text.is_char_boundary(caret) {
        return None;
    }
    let before = &n.text[..caret];
    let slash = before.rfind('/')?;
    let query = &before[slash + 1..];
    if !(slash == 0 || before[..slash].ends_with(char::is_whitespace))
        || query.contains(char::is_whitespace)
    {
        return None;
    }
    Some(Active {
        node,
        range: slash..caret,
        query: query.to_lowercase(),
        block: slash == 0,
    })
}

pub fn filter<'a>(items: &'a [Item], a: &Active) -> Vec<&'a Item> {
    items
        .iter()
        .filter(|i| {
            (a.block || !i.block())
                && (a.query.is_empty()
                    || i.title.to_lowercase().contains(&a.query)
                    || i.keywords.iter().any(|k| k.contains(&a.query)))
        })
        .collect()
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
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let (y, m, d) = civil(unix_secs.div_euclid(86_400) + offset_days);
    let day = format!("{} {d}, {y}", MONTHS[m as usize - 1]);
    let s = unix_secs.rem_euclid(86_400);
    if time {
        format!("{day} at {:02}:{:02} UTC", s / 3600, s % 3600 / 60)
    } else {
        day
    }
}

pub fn now_text(days: i64, time: bool) -> String {
    date_text(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
        days,
        time,
    )
}
