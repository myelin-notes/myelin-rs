use std::{collections::BTreeSet, fmt::Write, path::PathBuf};

use serde_json::Value;

const KEYWORDS: &[&str] = &[
    "type", "continue", "use", "move", "as", "match", "mod", "fn", "ref", "loop", "in", "for",
    "if", "else", "where", "box", "async", "await", "dyn", "try", "do", "macro", "override",
    "priv", "yield", "const", "static", "struct", "enum", "trait", "impl", "let", "mut", "pub",
    "return", "while", "break", "extern", "unsafe", "true", "false", "abstract", "become",
    "final", "typeof", "unsized", "virtual", "gen",
];

fn ident(key: &str) -> String {
    let id: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if KEYWORDS.contains(&id.as_str()) {
        format!("r#{id}")
    } else {
        id
    }
}

fn emit(out: &mut String, group: &serde_json::Map<String, Value>, path: &str) {
    let mut seen = BTreeSet::new();
    for (key, value) in group {
        let name = ident(key);
        assert!(
            seen.insert(name.clone()),
            "locale keys collide after sanitizing: {path}{key}"
        );
        let full = format!("{path}{key}");
        match value {
            Value::String(_) => {
                writeln!(out, "pub const {name}: Key = Key({full:?});").unwrap()
            }
            Value::Object(o) if o.contains_key("other") => {
                writeln!(out, "pub const {name}: PluralKey = PluralKey({full:?});").unwrap()
            }
            Value::Object(o) => {
                writeln!(
                    out,
                    "pub mod {name} {{ use super::super::{{Key, PluralKey}};"
                )
                .unwrap();
                emit(out, o, &format!("{full}."));
                out.push_str("}\n");
            }
            _ => panic!("unsupported locale value at {full}"),
        }
    }
}

fn main() {
    let src = "assets/locales/en.json";
    println!("cargo:rerun-if-changed={src}");
    let en: Value = serde_json::from_str(&std::fs::read_to_string(src).unwrap()).unwrap();
    let mut out = String::from("use super::{Key, PluralKey};\n");
    emit(&mut out, en.as_object().unwrap(), "");
    std::fs::write(
        PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("keys.rs"),
        out,
    )
    .unwrap();
}
