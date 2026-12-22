use client::prefs::Prefs;
use serde_json::json;

fn dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("myelin-prefs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn values_round_trip_and_unknown_keys_survive_writes() {
    let path = dir("round-trip").join("prefs.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{"repository-config": {"kind": "github"}, "theme": "dark"}"#,
    )
    .unwrap();

    let mut prefs = Prefs::open(path.clone());
    prefs.set("language", "fr");
    prefs.set("theme", "light");

    let again = Prefs::open(path);
    assert_eq!(again.get::<String>("language").as_deref(), Some("fr"));
    assert_eq!(again.get::<String>("theme").as_deref(), Some("light"));
    assert_eq!(
        again.get::<serde_json::Value>("repository-config"),
        Some(json!({"kind": "github"}))
    );
    assert_eq!(
        again.get::<bool>("language"),
        None,
        "a value of the wrong type reads as unset"
    );
}

#[test]
fn missing_or_corrupt_file_loads_defaults_and_keeps_the_corrupt_copy() {
    let root = dir("corrupt");
    let missing = Prefs::open(root.join("nope/prefs.json"));
    assert_eq!(missing.get::<String>("theme"), None);

    std::fs::create_dir_all(&root).unwrap();
    for bad in ["{not json", "[1, 2]"] {
        let path = root.join("prefs.json");
        std::fs::write(&path, bad).unwrap();
        let mut prefs = Prefs::open(path.clone());
        assert_eq!(prefs.get::<String>("theme"), None);
        prefs.set("theme", "dark");
        assert_eq!(
            Prefs::open(path.clone()).get::<String>("theme").as_deref(),
            Some("dark")
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.corrupt")).unwrap(),
            bad
        );
    }
}

#[test]
fn the_device_peer_id_survives_a_restart() {
    let path = dir("peer").join("prefs.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let first = Prefs::open(path.clone()).peer_id();
    assert!(!first.is_empty());
    assert_eq!(Prefs::open(path).peer_id(), first);
}
