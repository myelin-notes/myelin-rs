use std::{
    collections::{BTreeSet, HashMap},
    fmt::{Display, Write},
    sync::Arc,
};

use gpui::{App, Global, SharedString};

macro_rules! catalogs {
    ($($id:literal),*) => {
        pub const LOCALES: &[&str] = &[$($id),*];
        pub(crate) const CATALOGS: &[(&str, &str)] = &[$((concat!("locales/", $id, ".json"), include_str!(concat!("../assets/locales/", $id, ".json")))),*];
    };
}

catalogs!("en", "es", "fr", "tr", "zh-hans");

pub mod keys {
    #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

#[derive(Clone, Copy)]
pub struct Key(&'static str);

#[derive(Clone, Copy)]
pub struct PluralKey(&'static str);

pub enum Message {
    Plain(SharedString),
    Plural {
        one: Option<SharedString>,
        other: SharedString,
    },
}

impl Message {
    pub fn placeholders(&self) -> BTreeSet<&str> {
        let texts: Vec<&str> = match self {
            Message::Plain(s) => vec![s.as_ref()],
            Message::Plural { one, other } => one
                .iter()
                .map(SharedString::as_ref)
                .chain([other.as_ref()])
                .collect(),
        };
        texts
            .into_iter()
            .flat_map(|t| placeholder_names(t))
            .collect()
    }
}

fn placeholder_names(text: &str) -> impl Iterator<Item = &str> {
    text.split('{')
        .skip(1)
        .filter_map(|s| s.split_once('}'))
        .map(|(n, _)| n)
        .filter(|n| is_name(n))
}

fn is_name(n: &str) -> bool {
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[derive(Default)]
pub struct Messages(HashMap<String, Message>);

impl Messages {
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        fn flatten(out: &mut HashMap<String, Message>, prefix: &str, value: serde_json::Value) {
            match value {
                serde_json::Value::String(s) => {
                    out.insert(prefix.to_owned(), Message::Plain(s.into()));
                }
                serde_json::Value::Object(mut o)
                    if matches!(o.get("other"), Some(serde_json::Value::String(_))) =>
                {
                    let text = |v: Option<serde_json::Value>| {
                        v.and_then(|v| v.as_str().map(|s| SharedString::from(s.to_owned())))
                    };
                    let one = text(o.remove("one"));
                    let other = text(o.remove("other")).unwrap_or_default();
                    out.insert(prefix.to_owned(), Message::Plural { one, other });
                }
                serde_json::Value::Object(o) => {
                    for (k, v) in o {
                        flatten(
                            out,
                            &if prefix.is_empty() {
                                k
                            } else {
                                format!("{prefix}.{k}")
                            },
                            v,
                        );
                    }
                }
                _ => {}
            }
        }
        let mut out = HashMap::new();
        flatten(&mut out, "", serde_json::from_str(json)?);
        Ok(Self(out))
    }

    pub fn get(&self, key: &str) -> Option<&Message> {
        self.0.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Message)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }
}

pub fn resolve_locale(tag: &str) -> &'static str {
    let tag = tag.to_lowercase().replace('_', "-");
    if let Some(id) = LOCALES.iter().find(|id| **id == tag) {
        return id;
    }
    let base = tag.split('-').next().unwrap_or_default();
    if base == "zh" {
        return if ["hant", "tw", "hk", "mo"]
            .iter()
            .any(|t| tag.split('-').any(|p| p == *t))
        {
            "en"
        } else {
            "zh-hans"
        };
    }
    LOCALES
        .iter()
        .find(|id| **id == base)
        .copied()
        .unwrap_or("en")
}

fn is_one(locale: &str, n: u64) -> bool {
    match locale {
        "zh-hans" => false,
        "fr" => n <= 1,
        _ => n == 1,
    }
}

pub struct Translator {
    locale: &'static str,
    active: Arc<Messages>,
    fallback: Option<Arc<Messages>>,
}

impl Translator {
    /// `fallback` is English; pass `None` when `active` already is English.
    pub fn new(
        locale: &'static str,
        active: Arc<Messages>,
        fallback: Option<Arc<Messages>>,
    ) -> Self {
        Self {
            locale,
            active,
            fallback,
        }
    }

    pub fn text(
        &self,
        key: &str,
        count: Option<u64>,
        args: &[(&str, &dyn Display)],
    ) -> SharedString {
        match self.pick(key, count) {
            Some(text) if args.is_empty() => text.clone(),
            Some(text) => interpolate(text, args).into(),
            None => key.to_owned().into(),
        }
    }

    fn pick(&self, key: &str, count: Option<u64>) -> Option<&SharedString> {
        let tables = [
            (Some(&self.active), self.locale),
            (self.fallback.as_ref(), "en"),
        ];
        for (table, locale) in tables {
            match table?.get(key) {
                Some(Message::Plain(s)) => return Some(s),
                Some(Message::Plural { one, other }) => {
                    if !count.is_some_and(|n| is_one(locale, n)) {
                        return Some(other);
                    }
                    if let Some(one) = one {
                        return Some(one);
                    }
                    // English is the last resort, so its "other" stands in for a form it never had.
                    if locale == "en" {
                        return Some(other);
                    }
                }
                None => {}
            }
        }
        None
    }
}

fn interpolate(text: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match rest[1..]
            .split_once('}')
            .map(|(n, _)| n)
            .filter(|n| is_name(n))
        {
            Some(name) => {
                match args.iter().find(|(k, _)| *k == name) {
                    Some((_, v)) => write!(out, "{v}").unwrap(),
                    None => write!(out, "{{{name}}}").unwrap(),
                }
                rest = &rest[name.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Current(Translator);
impl Global for Current {}

fn load(cx: &App, id: &str) -> Option<Arc<Messages>> {
    let bytes = cx.assets().load(format!("locales/{id}.json"))?;
    Messages::parse(std::str::from_utf8(&bytes).ok()?)
        .ok()
        .map(Arc::new)
}

pub fn init(cx: &mut App) {
    set_locale(cx, &sys_locale::get_locale().unwrap_or_default());
}

pub fn set_locale(cx: &mut App, tag: &str) {
    let locale = resolve_locale(tag);
    let english = match cx.try_global::<Current>() {
        Some(Current(t)) if t.locale == "en" => Some(t.active.clone()),
        Some(Current(t)) => t.fallback.clone(),
        None => None,
    };
    let english = english
        .or_else(|| load(cx, "en"))
        .expect("bundled en catalog");
    let translator = if locale == "en" {
        Translator::new("en", english, None)
    } else {
        Translator::new(locale, load(cx, locale).unwrap_or_default(), Some(english))
    };
    cx.set_global(Current(translator));
    cx.refresh_windows();
}

pub fn locale(cx: &App) -> &'static str {
    cx.global::<Current>().0.locale
}

/// For keys made at run time; use [`t!`](crate::t) for the rest.
pub fn lookup(cx: &App, key: &str) -> SharedString {
    cx.global::<Current>().0.text(key, None, &[])
}

impl Key {
    pub fn get(self, cx: &App, args: &[(&str, &dyn Display)]) -> SharedString {
        cx.global::<Current>().0.text(self.0, None, args)
    }
}

impl PluralKey {
    pub fn get(self, cx: &App, count: u64, args: &[(&str, &dyn Display)]) -> SharedString {
        cx.global::<Current>().0.text(self.0, Some(count), args)
    }
}

#[macro_export]
macro_rules! t {
    ($cx:expr, $($p:ident).+) => {
        $crate::i18n::keys::$($p)::+.get(&*$cx, &[])
    };
    ($cx:expr, $($p:ident).+, count = $n:expr $(, $name:ident = $v:expr)* $(,)?) => {{
        let __n = $n;
        $crate::i18n::keys::$($p)::+.get(&*$cx, __n as u64, &[("count", &__n as &dyn ::core::fmt::Display) $(, (stringify!($name), &$v as &dyn ::core::fmt::Display))*])
    }};
    ($cx:expr, $($p:ident).+, $($name:ident = $v:expr),+ $(,)?) => {
        $crate::i18n::keys::$($p)::+.get(&*$cx, &[$((stringify!($name), &$v as &dyn ::core::fmt::Display)),+])
    };
}
