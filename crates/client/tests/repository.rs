#![cfg(not(target_family = "wasm"))]

use std::time::Duration;

use client::{
    repository::{Ago, SyncState, ago, refresh_interval, sync_state},
    sync::RepositoryStatus,
};
use myelin_core::repository::RepositoryConfig;

fn status() -> RepositoryStatus {
    RepositoryStatus {
        config: RepositoryConfig::Local,
        initializing: false,
        syncing: false,
        pending_remote_writes: 0,
        online: true,
        last_remote_sync_at: Some(1),
        last_error: None,
        data_version: 0,
        refresh_pending: false,
        needs_sign_in: false,
    }
}

#[test]
fn sync_state_checks_in_the_legacy_order() {
    let busy = RepositoryStatus {
        initializing: true,
        syncing: true,
        pending_remote_writes: 2,
        online: false,
        last_error: Some("x".into()),
        ..status()
    };
    assert_eq!(sync_state(false, &busy), SyncState::SetupRequired);
    assert_eq!(sync_state(true, &busy), SyncState::Loading);
    let busy = RepositoryStatus {
        initializing: false,
        ..busy
    };
    assert_eq!(sync_state(true, &busy), SyncState::Syncing);
    let busy = RepositoryStatus {
        syncing: false,
        ..busy
    };
    assert_eq!(sync_state(true, &busy), SyncState::Pending);
    let failed = RepositoryStatus {
        pending_remote_writes: 0,
        ..busy
    };
    assert_eq!(sync_state(true, &failed), SyncState::Issue);
    assert_eq!(
        sync_state(
            true,
            &RepositoryStatus {
                online: true,
                last_error: None,
                ..failed
            }
        ),
        SyncState::Synced
    );
    assert_eq!(
        sync_state(
            true,
            &RepositoryStatus {
                last_error: None,
                ..status()
            }
        ),
        SyncState::Synced
    );
}

#[test]
fn relative_time_rounds_like_intl() {
    let now = 1_000_000_000_000;
    let at = |secs: u64| ago(now - secs * 1000, now);
    assert_eq!(at(0), Ago::Now);
    assert_eq!(at(59), Ago::Now);
    assert_eq!(at(60), Ago::Minutes(1));
    // JS rounds a half toward the future, so 1.5 minutes is one and the next second is two.
    assert_eq!(at(90), Ago::Minutes(1));
    assert_eq!(at(91), Ago::Minutes(2));
    assert_eq!(at(3_600), Ago::Hours(1));
    assert_eq!(at(86_400 * 2), Ago::Days(2));
    assert_eq!(at(604_800), Ago::Weeks(1));
    assert_eq!(at(31_536_000 * 3), Ago::Years(3));
    assert_eq!(ago(now + 120_000, now), Ago::Now);
}

#[test]
fn refresh_interval_widens_with_age() {
    let now = 1_000_000_000_000;
    let every = |ms: u64| refresh_interval(now - ms, now);
    assert_eq!(every(59_999), Duration::from_secs(10));
    assert_eq!(every(60_000), Duration::from_secs(60));
    assert_eq!(every(3_600_000), Duration::from_secs(300));
    assert_eq!(every(86_400_000), Duration::from_secs(3_600));
}
