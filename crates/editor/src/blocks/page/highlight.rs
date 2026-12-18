use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex},
};

// ponytail: a heuristic tokenizer (comments, strings, numbers, keywords, calls, types), not grammars: 0.5 ms per 2k lines against 11 ms for tree-sitter and 137 ms for syntect. Upgrade per language to tree-sitter if accuracy matters more.
pub const COMMENT: u8 = 1;
pub const KEYWORD: u8 = 2;
pub const STRING: u8 = 3;
pub const CONSTANT: u8 = 4;
pub const TYPE: u8 = 5;
pub const FUNCTION: u8 = 6;
pub const TAG: u8 = 7;

/// Byte lengths and token class (0 is plain) covering the whole source.
pub type Spans = Arc<Vec<(usize, u8)>>;

const MAX_ENTRIES: usize = 256;
/// Past this the source is left plain: highlighting is cosmetic and runs on the main thread.
const MAX_LEN: usize = 256 * 1024;

static CACHE: Mutex<Option<HashMap<u64, Spans>>> = Mutex::new(None);

/// Cached per (language, source), so re-parsing an unedited block is a lookup.
pub fn highlight(lang: &str, src: &str) -> Spans {
    let mut h = DefaultHasher::new();
    (lang, src).hash(&mut h);
    let key = h.finish();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let map = cache.get_or_insert_with(HashMap::new);
    if let Some(s) = map.get(&key) {
        return s.clone();
    }
    drop(cache);
    let spans = Arc::new(if src.len() > MAX_LEN {
        vec![(src.len(), 0)]
    } else {
        tokenize(&lang.to_ascii_lowercase(), src)
    });
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() >= MAX_ENTRIES {
        map.clear();
    }
    map.insert(key, spans.clone());
    spans
}

/// (label, value) of the languages the tokenizer knows, by label: what a code block's language chip lists, with one value each that `family` accepts.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("Bash", "bash"),
    ("C", "c"),
    ("C#", "c#"),
    ("C++", "c++"),
    ("CSS", "css"),
    ("Dart", "dart"),
    ("Fish", "fish"),
    ("Go", "go"),
    ("Haskell", "haskell"),
    ("HTML", "html"),
    ("Java", "java"),
    ("JavaScript", "javascript"),
    ("JSON", "json"),
    ("JSX", "jsx"),
    ("Kotlin", "kotlin"),
    ("Less", "less"),
    ("Lua", "lua"),
    ("Objective-C", "objc"),
    ("Perl", "perl"),
    ("PHP", "php"),
    ("Python", "python"),
    ("R", "r"),
    ("Ruby", "ruby"),
    ("Rust", "rust"),
    ("Scala", "scala"),
    ("SCSS", "scss"),
    ("Shell", "shell"),
    ("SQL", "sql"),
    ("Svelte", "svelte"),
    ("SVG", "svg"),
    ("Swift", "swift"),
    ("TOML", "toml"),
    ("TSX", "tsx"),
    ("TypeScript", "typescript"),
    ("Vue", "vue"),
    ("XML", "xml"),
    ("YAML", "yaml"),
    ("Zsh", "zsh"),
];

/// Whether `lang` selects a tokenizer rather than plain text.
pub fn supports(lang: &str) -> bool {
    family(&lang.to_ascii_lowercase()).0 != Family::Plain
}

/// What a code block's chip shows for its fence language: the label from the list, `Plain text` for none, or the value itself when it is not in the list (an alias like `py`).
pub fn label(lang: &str) -> &str {
    match lang {
        "" => "Plain text",
        _ => LANGUAGES.iter().find(|l| l.1 == lang).map_or(lang, |l| l.0),
    }
}

/// The rows of the language menu as (label, value): plain text and the languages by label, and the block's own `current` value last when it is none of them, so that opening the menu never rewrites a fence.
pub fn options(current: &str) -> Vec<(&str, &str)> {
    let mut rows = vec![("Plain text", "")];
    rows.extend(LANGUAGES);
    if !current.is_empty() && !rows.iter().any(|r| r.1 == current) {
        rows.push((current, current));
    }
    rows
}

#[derive(Clone, Copy, PartialEq)]
enum Family {
    C,
    Hash,
    Dash,
    Markup,
    Json,
    Plain,
}

fn family(lang: &str) -> (Family, &'static [&'static str]) {
    const RUST: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
        "type", "unsafe", "use", "where", "while",
    ];
    const JS: &[&str] = &[
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "of",
        "private",
        "public",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "yield",
    ];
    const PY: &[&str] = &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in",
        "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
        "with", "yield",
    ];
    const GO: &[&str] = &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "for",
        "func",
        "go",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ];
    const JAVA: &[&str] = &[
        "abstract",
        "auto",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "else",
        "enum",
        "extends",
        "final",
        "finally",
        "for",
        "goto",
        "if",
        "implements",
        "import",
        "inline",
        "interface",
        "namespace",
        "new",
        "operator",
        "override",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "sizeof",
        "static",
        "struct",
        "super",
        "switch",
        "template",
        "this",
        "throw",
        "throws",
        "try",
        "typedef",
        "typename",
        "union",
        "using",
        "virtual",
        "void",
        "volatile",
        "while",
    ];
    const SH: &[&str] = &[
        "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if",
        "in", "local", "return", "then", "until", "while",
    ];
    const SQL: &[&str] = &[
        "add", "alter", "and", "as", "asc", "by", "case", "create", "delete", "desc",
        "distinct", "drop", "else", "end", "from", "group", "having", "in", "index", "inner",
        "insert", "into", "is", "join", "left", "like", "limit", "not", "on", "or", "order",
        "outer", "right", "select", "set", "table", "then", "union", "update", "values",
        "when", "where",
    ];
    match lang {
        "rust" | "rs" => (Family::C, RUST),
        "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" | "mjs" | "cjs" | "dart"
        | "php" => (Family::C, JS),
        "go" | "golang" => (Family::C, GO),
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "java" | "cs" | "c#" | "csharp"
        | "kotlin" | "kt" | "swift" | "scala" | "objc" => (Family::C, JAVA),
        "css" | "scss" | "less" => (Family::C, &[]),
        "python" | "py" | "ruby" | "rb" | "toml" | "yaml" | "yml" | "r" | "perl" => {
            (Family::Hash, PY)
        }
        "sh" | "bash" | "zsh" | "shell" | "fish" => (Family::Hash, SH),
        "sql" | "lua" | "haskell" | "hs" => (Family::Dash, SQL),
        "html" | "xml" | "svg" | "vue" | "svelte" => (Family::Markup, &[]),
        "json" | "jsonc" | "json5" => (Family::Json, &[]),
        _ => (Family::Plain, &[]),
    }
}

fn tokenize(lang: &str, src: &str) -> Vec<(usize, u8)> {
    let (fam, keywords) = family(lang);
    let sql = matches!(lang, "sql");
    let rust = matches!(lang, "rust" | "rs");
    let mut out: Vec<(usize, u8)> = Vec::new();
    let mut push = |n: usize, class: u8| match out.last_mut() {
        Some((len, c)) if *c == class => *len += n,
        _ if n > 0 => out.push((n, class)),
        _ => {}
    };
    if fam == Family::Plain {
        return vec![(src.len(), 0)];
    }
    let b = src.as_bytes();
    let (mut i, n) = (0, b.len());
    let starts = |i: usize, p: &str| src[i..].starts_with(p);
    while i < n {
        let c = b[i];
        let rest = &src[i..];
        let end_of =
            |p: &str, from: usize| src[from..].find(p).map_or(n, |k| from + k + p.len());
        let line_end = |from: usize| src[from..].find('\n').map_or(n, |k| from + k);
        let comment_end = match fam {
            Family::C if starts(i, "//") => Some(line_end(i)),
            Family::C if starts(i, "/*") => Some(end_of("*/", i + 2)),
            Family::Hash if c == b'#' => Some(line_end(i)),
            Family::Dash if starts(i, "--") => Some(line_end(i)),
            Family::Markup if starts(i, "<!--") => Some(end_of("-->", i + 4)),
            _ => None,
        };
        if let Some(e) = comment_end {
            push(e - i, COMMENT);
            i = e;
            continue;
        }
        // `'` is a lifetime or a char in Rust, so there it only opens a string when it closes within a few bytes.
        let quote = match c {
            b'"' | b'`' => true,
            b'\'' => !rust || src[i + 1..].chars().take(4).skip(1).any(|ch| ch == '\''),
            _ => false,
        };
        if quote {
            let q = c as char;
            let triple = fam == Family::Hash && (starts(i, "\"\"\"") || starts(i, "'''"));
            let mut e = n;
            if triple {
                e = end_of(&src[i..i + 3], i + 3);
            } else {
                let mut esc = false;
                for (k, ch) in src[i + 1..].char_indices() {
                    let at = i + 1 + k;
                    if esc {
                        esc = false;
                    } else if ch == '\\' {
                        esc = true;
                    } else if ch == q {
                        e = at + 1;
                        break;
                    } else if ch == '\n' && q != '`' {
                        e = at;
                        break;
                    }
                }
            }
            push(e - i, STRING);
            i = e;
            continue;
        }
        if fam == Family::Markup && c == b'<' {
            let e = src[i..].find('>').map_or(n, |k| i + k + 1);
            push(e - i, TAG);
            i = e;
            continue;
        }
        if c.is_ascii_digit() {
            let e = i + rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
                .count();
            push(e - i, CONSTANT);
            i = e;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            let len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
                .count();
            let word = &rest[..len];
            let next = rest[len..]
                .trim_start_matches([' ', '\t'])
                .as_bytes()
                .first()
                .copied();
            let kw = |w: &str| {
                keywords.iter().any(|k| {
                    if sql {
                        k.eq_ignore_ascii_case(w)
                    } else {
                        *k == w
                    }
                })
            };
            let class = match word {
                "true" | "false" | "null" | "None" | "True" | "False" | "nil" | "undefined"
                | "NULL" => CONSTANT,
                w if kw(w) => KEYWORD,
                _ if fam == Family::Json => 0,
                _ if next == Some(b'(') && !sql => FUNCTION,
                w if w.as_bytes()[0].is_ascii_uppercase()
                    && w.len() > 1
                    && w.bytes().any(|b| b.is_ascii_lowercase()) =>
                {
                    TYPE
                }
                _ => 0,
            };
            push(len, class);
            i += len;
            continue;
        }
        let w = rest.chars().next().map_or(1, char::len_utf8);
        push(w, 0);
        i += w;
    }
    out
}
