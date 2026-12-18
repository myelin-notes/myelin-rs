use myelin_core::repository::RepositoryConfig;
use serde_json::json;

fn github(owner: &str, repo: &str, branch: &str, credential_id: &str) -> RepositoryConfig {
    RepositoryConfig::GitHub {
        owner: owner.into(),
        repo: repo.into(),
        branch: branch.into(),
        credential_id: credential_id.into(),
    }
}

#[test]
fn legacy_pref_shapes_round_trip() {
    let stored = json!({"kind": "github", "owner": "o", "repo": "r", "credentialId": "work"});
    let config: RepositoryConfig = serde_json::from_value(stored).unwrap();
    assert_eq!(config, github("o", "r", "", "work"));
    let full = json!({"kind": "github", "owner": "o", "repo": "r", "branch": "dev", "credentialId": "work"});
    assert_eq!(
        serde_json::to_value(github("o", "r", "dev", "work")).unwrap(),
        full
    );
    assert_eq!(
        serde_json::from_value::<RepositoryConfig>(json!({"kind": "local"})).unwrap(),
        RepositoryConfig::Local
    );
}

#[test]
fn normalizing_trims_and_defaults() {
    assert_eq!(
        github(" o ", " r", "  ", "").normalized(),
        github("o", "r", "main", "default")
    );
    assert!(!github("o", "  ", "main", "x").is_complete());
}

#[test]
fn storage_dir_is_filesystem_safe_and_per_branch() {
    let dir = |branch| github("o", "my repo", branch, "x").storage_dir();
    assert_eq!(dir("feat/a  b"), "repositories/github/o__my_repo__feat_a_b");
    assert_ne!(dir("main"), dir("dev"));
    assert_eq!(
        github("o", "r", "", "x").storage_dir(),
        github("o", "r", "main", "y").storage_dir()
    );
    assert_eq!(
        github("", "r", "b", "x").storage_dir(),
        "repositories/github/default__r__b"
    );
}
