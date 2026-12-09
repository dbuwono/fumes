use std::{fs, path::Path};

use fumes::{
    config::Config,
    creds::{Cache, CredentialError, Source},
};

const FIXTURE_HOME: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/home");

#[test]
fn reads_all_credentials_from_fixture_home() {
    let config = Config::from_home(Path::new(FIXTURE_HOME), false, None).unwrap();
    let mut cache = Cache::default();

    assert_eq!(config.claude_accounts[0].label, "Claude fixture");
    let default = cache.get(&config, Source::Claude(0), 0).unwrap();
    assert_eq!(default.note, Some("Max 5x"));
    let custom = cache.get(&config, Source::Claude(1), 0).unwrap();
    assert_eq!(custom.note, Some("Pro"));
    let codex = cache.get(&config, Source::Codex, 0).unwrap();
    assert!(codex.account_id.as_deref() == Some("FAKE_CODEX_FIXTURE_ACCOUNT"));
    assert!(cache.get(&config, Source::OpenCode, 0).is_ok());
    assert!(matches!(
        cache.get(&config, Source::Claude(0), 2_000_000_000_000),
        Err(CredentialError::Expired)
    ));
}

#[test]
fn cache_rereads_after_invalidation_or_when_near_expiry() {
    let home = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("test-credentials-{}", std::process::id()));
    let path = home.join(".claude/.credentials.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(
        Path::new(FIXTURE_HOME).join(".claude/.credentials.json"),
        &path,
    )
    .unwrap();

    let config = Config::from_home(&home, false, None).unwrap();
    let mut cache = Cache::default();
    let source = Source::Claude(0);
    assert!(cache.get(&config, source, 0).is_ok());

    fs::remove_file(&path).unwrap();
    assert!(cache.get(&config, source, 0).is_ok());
    assert!(matches!(
        cache.get(&config, source, 1_999_999_400_000),
        Err(CredentialError::Missing)
    ));

    fs::copy(
        Path::new(FIXTURE_HOME).join(".claude/.credentials.json"),
        &path,
    )
    .unwrap();
    assert!(cache.get(&config, source, 0).is_ok());
    fs::remove_file(&path).unwrap();
    cache.invalidate(source);
    assert!(matches!(
        cache.get(&config, source, 0),
        Err(CredentialError::Missing)
    ));
    fs::remove_dir_all(home).unwrap();
}
