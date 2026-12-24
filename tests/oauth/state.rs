//! `signing.key` and `tokens.json`: creation, startup checks, the lock, pruning.

use std::fs;

use herdr_parrot::oauth::state::{
    RefreshEntry, StateError, StateStore, TokensFile, check_startup, load_signing_key, load_tokens,
    read_signing_key,
};

use crate::support::{CLIENT, NOW, TempDir, chmod, mode};

fn initialized() -> TempDir {
    let dir = TempDir::new();
    StateStore::open(dir.path())
        .unwrap()
        .initialize(false)
        .unwrap();
    dir
}

fn entry(tag: char, expires_at: u64) -> RefreshEntry {
    RefreshEntry {
        sha256: tag.to_string().repeat(64),
        family: tag.to_string().repeat(32),
        client_id: CLIENT.into(),
        expires_at,
        rotated: false,
    }
}

#[test]
fn initialize_writes_both_files_0600_in_the_documented_format() {
    let dir = initialized();
    let key = dir.read("signing.key");
    assert_eq!(key.trim_end().len(), 64);
    assert!(
        key.trim_end()
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    let tokens: serde_json::Value = serde_json::from_str(&dir.read("tokens.json")).unwrap();
    assert_eq!(tokens, serde_json::json!({ "refresh_tokens": [] }));
    for name in ["signing.key", "tokens.json", "state.lock"] {
        assert_eq!(mode(&dir.file(name)), 0o600, "{name}");
    }
    check_startup(dir.path()).unwrap();
}

#[test]
fn initialize_refuses_when_either_file_exists() {
    for kept in ["signing.key", "tokens.json"] {
        let dir = initialized();
        let other = if kept == "signing.key" {
            "tokens.json"
        } else {
            "signing.key"
        };
        fs::remove_file(dir.file(other)).unwrap();
        let before = dir.read(kept);
        let err = StateStore::open(dir.path())
            .unwrap()
            .initialize(false)
            .unwrap_err();
        assert!(
            matches!(err, StateError::AlreadyInitialized { .. }),
            "{err}"
        );
        assert_eq!(dir.read(kept), before);
        assert!(!dir.file(other).exists());
    }
}

#[test]
fn forced_initialize_replaces_both_files_and_deletes_credentials() {
    let dir = initialized();
    let old_key = dir.read("signing.key");
    fs::write(dir.file("credentials"), "token = \"old\"").unwrap();
    let store = StateStore::open(dir.path()).unwrap();
    store
        .save_tokens(&TokensFile {
            refresh_tokens: vec![entry('a', NOW)],
        })
        .unwrap();
    store.initialize(true).unwrap();
    assert_ne!(dir.read("signing.key"), old_key);
    assert!(load_tokens(dir.path()).unwrap().refresh_tokens.is_empty());
    assert!(!dir.file("credentials").exists());
    check_startup(dir.path()).unwrap();
}

#[test]
fn startup_without_any_state_says_to_run_init() {
    let dir = TempDir::new();
    let err = check_startup(dir.path()).unwrap_err();
    assert!(matches!(err, StateError::NotInitialized), "{err}");
    assert!(
        err.to_string().ends_with("run `herdr-parrot init`"),
        "{err}"
    );
    // The hint works.
    StateStore::open(dir.path())
        .unwrap()
        .initialize(false)
        .unwrap();
    check_startup(dir.path()).unwrap();
}

#[test]
fn startup_with_one_file_missing_says_to_run_init_force() {
    for name in ["signing.key", "tokens.json"] {
        let dir = initialized();
        fs::remove_file(dir.file(name)).unwrap();
        let err = check_startup(dir.path()).unwrap_err();
        assert!(matches!(err, StateError::Missing { .. }), "{err}");
        assert!(err.to_string().contains(name));
        assert!(
            err.to_string().ends_with("run `herdr-parrot init --force`"),
            "{err}"
        );
        // The hint works.
        StateStore::open(dir.path())
            .unwrap()
            .initialize(true)
            .unwrap();
        check_startup(dir.path()).unwrap();
    }
}

#[test]
fn startup_refuses_malformed_files_without_echoing_them() {
    let short_hash = r#"{"refresh_tokens":[{"sha256":"beef","family":"beef","client_id":"x","expires_at":1,"rotated":false}]}"#;
    for (name, content) in [
        ("signing.key", ""),
        ("signing.key", "   \n"),
        ("signing.key", "beef"),
        ("signing.key", &"g".repeat(64)),
        ("signing.key", &"a".repeat(66)),
        ("signing.key", &"é".repeat(32)),
        ("tokens.json", ""),
        ("tokens.json", "[]"),
        ("tokens.json", "{}"),
        ("tokens.json", short_hash),
    ] {
        let dir = initialized();
        fs::write(dir.file(name), content).unwrap();
        let err = check_startup(dir.path()).unwrap_err();
        assert!(
            matches!(err, StateError::Malformed { .. }),
            "{name} {content:?}: {err}"
        );
        assert!(!err.to_string().contains("beef"));
        assert!(err.to_string().ends_with("run `herdr-parrot init --force`"));
    }
}

#[test]
fn startup_refuses_loose_permissions_on_either_file_or_the_folder() {
    for name in ["signing.key", "tokens.json"] {
        for loose in [0o640, 0o620, 0o604, 0o602] {
            let dir = initialized();
            chmod(&dir.file(name), loose).unwrap();
            let err = check_startup(dir.path()).unwrap_err();
            assert!(
                matches!(err, StateError::LoosePermissions { .. }),
                "{name} {loose:o}"
            );
            assert!(err.to_string().contains("chmod 600"), "{err}");
        }
    }
    for loose in [0o750, 0o701, 0o755] {
        let dir = initialized();
        chmod(dir.path(), loose).unwrap();
        let err = check_startup(dir.path()).unwrap_err();
        assert!(
            matches!(err, StateError::LoosePermissions { .. }),
            "{loose:o}"
        );
        assert!(err.to_string().contains("chmod 700"), "{err}");
    }
}

#[test]
fn a_folder_stricter_than_0700_passes_startup_but_writes_explain_themselves() {
    let dir = initialized();
    let store = StateStore::open(dir.path()).unwrap();
    chmod(dir.path(), 0o500).unwrap();
    check_startup(dir.path()).unwrap();
    let explains = |err: StateError| {
        let text = err.to_string();
        assert!(
            matches!(err, StateError::FolderNotWritable { .. }),
            "{text}"
        );
        assert!(text.contains(&dir.path().display().to_string()), "{text}");
        assert!(text.contains("needs owner write permission"), "{text}");
    };
    explains(store.save_tokens(&TokensFile::default()).unwrap_err());
    explains(store.revoke_all().unwrap_err());
    drop(store);

    // Creating the lock file is a write too.
    let fresh = TempDir::new();
    chmod(fresh.path(), 0o500).unwrap();
    let err = StateStore::open(fresh.path()).unwrap_err();
    assert!(matches!(err, StateError::FolderNotWritable { .. }), "{err}");
}

#[test]
fn startup_refuses_leftover_credentials_with_the_force_hint() {
    // Both before and after the new files exist: someone upgrading has only
    // `credentials`, and a plain `init` hint would leave it on disk.
    for dir in [TempDir::new(), initialized()] {
        fs::write(dir.file("credentials"), "token = \"old\"").unwrap();
        let err = check_startup(dir.path()).unwrap_err();
        assert!(matches!(err, StateError::LeftoverCredentials), "{err}");
        assert!(err.to_string().contains("run `herdr-parrot init --force`"));
    }
}

#[test]
fn only_one_store_can_be_open_at_a_time() {
    let dir = initialized();
    let store = StateStore::open(dir.path()).unwrap();
    assert!(matches!(
        StateStore::open(dir.path()),
        Err(StateError::Locked)
    ));
    drop(store);
    StateStore::open(dir.path()).unwrap();
}

#[test]
fn prune_drops_only_expired_entries() {
    let dir = initialized();
    let store = StateStore::open(dir.path()).unwrap();
    let mut rotated = entry('c', NOW + 1);
    rotated.rotated = true;
    let kept = vec![entry('b', NOW + 1), rotated];
    let mut all = vec![entry('a', NOW), entry('d', NOW - 5)];
    all.extend(kept.clone());
    store
        .save_tokens(&TokensFile {
            refresh_tokens: all,
        })
        .unwrap();
    assert_eq!(store.prune(NOW).unwrap(), 2);
    assert_eq!(load_tokens(dir.path()).unwrap().refresh_tokens, kept);
    assert_eq!(store.prune(NOW).unwrap(), 0);
}

#[test]
fn revoke_empties_tokens_and_rotates_the_key() {
    let dir = initialized();
    let old_key = dir.read("signing.key");
    let store = StateStore::open(dir.path()).unwrap();
    store
        .save_tokens(&TokensFile {
            refresh_tokens: vec![entry('a', NOW)],
        })
        .unwrap();
    store.revoke_all().unwrap();
    assert!(load_tokens(dir.path()).unwrap().refresh_tokens.is_empty());
    assert_ne!(dir.read("signing.key"), old_key);
    check_startup(dir.path()).unwrap();
}

#[test]
fn writes_leave_no_temporary_files_and_replace_a_planted_link() {
    let dir = initialized();
    let outside = TempDir::new();
    fs::write(outside.file("victim"), "untouched").unwrap();
    fs::remove_file(dir.file("tokens.json")).unwrap();
    std::os::unix::fs::symlink(outside.file("victim"), dir.file("tokens.json")).unwrap();
    let store = StateStore::open(dir.path()).unwrap();
    store.save_tokens(&TokensFile::default()).unwrap();
    assert_eq!(outside.read("victim"), "untouched");
    assert!(!dir.file("tokens.json").is_symlink());
    let mut names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["signing.key", "state.lock", "tokens.json"]);
}

#[test]
fn a_failed_write_keeps_the_old_file_and_removes_the_temporary_one() {
    let dir = initialized();
    fs::remove_file(dir.file("tokens.json")).unwrap();
    // A non-empty folder in the way makes the final rename fail.
    fs::create_dir(dir.file("tokens.json")).unwrap();
    fs::write(dir.file("tokens.json").join("x"), "").unwrap();
    let store = StateStore::open(dir.path()).unwrap();
    assert!(store.save_tokens(&TokensFile::default()).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[tokio::test]
async fn async_key_read_sees_rotation_and_rejects_an_emptied_file() {
    let dir = initialized();
    let read = read_signing_key(dir.path()).await.unwrap();
    assert!(read == load_signing_key(dir.path()).unwrap());
    StateStore::open(dir.path()).unwrap().revoke_all().unwrap();
    assert!(read != read_signing_key(dir.path()).await.unwrap());
    fs::write(dir.file("signing.key"), "").unwrap();
    assert!(read_signing_key(dir.path()).await.is_err());
}
