use std::sync::Arc;

use ui::i18n::{LOCALES, Message, Messages, Translator, resolve_locale};

fn catalog(id: &str) -> Messages {
    let path = format!("{}/assets/locales/{id}.json", env!("CARGO_MANIFEST_DIR"));
    Messages::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn translator(locale: &'static str, active: &str, english: &str) -> Translator {
    let fallback = (locale != "en").then(|| Arc::new(Messages::parse(english).unwrap()));
    Translator::new(locale, Arc::new(Messages::parse(active).unwrap()), fallback)
}

const FILES: &str = r#"{"files": {"one": "{count} file", "other": "{count} files"}}"#;

#[test]
fn plural_forms_follow_each_language_family() {
    let at =
        |locale, n| translator(locale, FILES, FILES).text("files", Some(n), &[("count", &n)]);
    assert_eq!(
        [at("en", 0), at("en", 1), at("en", 2)],
        ["0 files", "1 file", "2 files"]
    );
    assert_eq!(
        [at("fr", 0), at("fr", 1), at("fr", 2)],
        ["0 file", "1 file", "2 files"]
    );
    assert_eq!(
        [at("zh-hans", 0), at("zh-hans", 1), at("zh-hans", 2)],
        ["0 files", "1 files", "2 files"]
    );
}

#[test]
fn placeholders_fill_by_name_and_unknown_ones_stay() {
    let t = translator("en", r#"{"m": "{a} of {b} {c} { x } {}"}"#, "{}");
    assert_eq!(
        t.text("m", None, &[("b", &2), ("a", &"one")]),
        "one of 2 {c} { x } {}"
    );
}

#[test]
fn missing_keys_and_forms_fall_back_to_english() {
    let en = r#"{"only": "English", "n": {"one": "{count} item", "other": "{count} items"}}"#;
    let fr = r#"{"n": {"other": "{count} elements"}}"#;
    let t = translator("fr", fr, en);
    assert_eq!(t.text("only", None, &[]), "English");
    assert_eq!(
        t.text("n", Some(1), &[("count", &1)]),
        "1 item",
        "French lacks the singular form"
    );
    assert_eq!(t.text("n", Some(5), &[("count", &5)]), "5 elements");
    assert_eq!(t.text("nowhere", None, &[]), "nowhere");
    let hours = r#"{"h": {"other": "{count} hr ago"}}"#;
    let t = translator("en", hours, hours);
    assert_eq!(t.text("h", Some(1), &[("count", &1)]), "1 hr ago");
}

#[test]
fn locale_tags_resolve_to_a_supported_catalog() {
    for (tag, id) in [
        ("en-US", "en"),
        ("fr-CA", "fr"),
        ("es_MX", "es"),
        ("zh-Hans-CN", "zh-hans"),
        ("zh-CN", "zh-hans"),
        ("zh-SG", "zh-hans"),
        ("zh-TW", "en"),
        ("zh-Hant-HK", "en"),
        ("pt-BR", "en"),
        ("", "en"),
    ] {
        assert_eq!(resolve_locale(tag), id, "{tag}");
    }
}

#[test]
fn every_catalog_matches_english() {
    let en = catalog("en");
    for id in LOCALES {
        let other = catalog(id);
        assert_eq!(
            other.iter().count(),
            en.iter().count(),
            "{id} has a different number of messages"
        );
        for (key, msg) in other.iter() {
            let reference = en
                .get(key)
                .unwrap_or_else(|| panic!("{id}: {key} is not in en"));
            assert_eq!(
                matches!(msg, Message::Plural { .. }),
                matches!(reference, Message::Plural { .. }),
                "{id}: {key} changes between plain and plural"
            );
            assert_eq!(
                msg.placeholders(),
                reference.placeholders(),
                "{id}: {key} placeholders differ from en"
            );
        }
    }
}
