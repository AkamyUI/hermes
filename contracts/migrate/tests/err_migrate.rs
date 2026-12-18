#![cfg(test)]

//! Tests for the error migration script sketch.
//!
//! Validates that `migrate_error_data` correctly guards preconditions,
//! applies version bumps, and rejects invalid inputs.

use migrate::{ContractError, MigrateContract, MigrateContractClient};
use soroban_sdk::{testutils::Address as _, Address, Env};

/// Deploy and initialise a fresh migrate contract.
struct Fixture {
    env: Env,
    client: MigrateContractClient<'static>,
    admin: Address,
}

impl Fixture {
    fn new(initial_version: u32) -> Self {
        let env = Env::default();
        env.mock_all_auths();
        let contract_id = env.register(MigrateContract, ());
        let admin = Address::generate(&env);
        let client = MigrateContractClient::new(&env, &contract_id);
        client.initialize(&admin, &initial_version);
        Self {
            env,
            client,
            admin,
        }
    }
}

// ---------------------------------------------------------------------------
// Happy path
// ---------------------------------------------------------------------------

#[test]
fn successful_migration_bumps_version() {
    let f = Fixture::new(1);

    let result = f.client.try_migrate_error_data(&f.admin, &1, &2);
    assert_eq!(result, Ok(Ok(())), "migration from 1→2 should succeed");

    assert_eq!(
        f.client.current_version(),
        2,
        "stored version must be 2 after migration"
    );
}

#[test]
fn migration_can_skip_multiple_versions() {
    let f = Fixture::new(1);

    assert_eq!(f.client.try_migrate_error_data(&f.admin, &1, &5), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 5);
}

#[test]
fn migrate_from_non_default_start() {
    let f = Fixture::new(10);

    assert_eq!(f.client.try_migrate_error_data(&f.admin, &10, &11), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 11);
}

// ---------------------------------------------------------------------------
// Guard: version compare-and-set
// ---------------------------------------------------------------------------

#[test]
fn rejects_expected_version_mismatch() {
    let f = Fixture::new(3);

    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &2, &4),
        Err(Ok(ContractError::VersionMismatch)),
        "should reject expected=2 when stored=3"
    );
    assert_eq!(
        f.client.current_version(),
        3,
        "state must remain unchanged on error"
    );
}

#[test]
fn rejects_target_equal_to_current() {
    let f = Fixture::new(5);

    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &5, &5),
        Err(Ok(ContractError::InvalidTargetVersion)),
        "target==current is not an upgrade"
    );
    assert_eq!(f.client.current_version(), 5);
}

#[test]
fn rejects_target_lower_than_current() {
    let f = Fixture::new(5);

    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &5, &3),
        Err(Ok(ContractError::InvalidTargetVersion)),
        "downgrade must be rejected"
    );
    assert_eq!(f.client.current_version(), 5);
}

// ---------------------------------------------------------------------------
// Guard: not-initialised
// ---------------------------------------------------------------------------

#[test]
fn rejects_uninitialised_contract() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MigrateContract, ());
    let admin = Address::generate(&env);
    let client = MigrateContractClient::new(&env, &contract_id);

    assert_eq!(
        client.try_migrate_error_data(&admin, &1, &2),
        Err(Ok(ContractError::NotInitialized)),
        "uninitialised contract must return NotInitialized"
    );
}

// ---------------------------------------------------------------------------
// Guard: caller authentication
// ---------------------------------------------------------------------------

#[test]
fn rejects_non_admin_caller() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MigrateContract, ());
    let admin = Address::generate(&env);
    let stranger = Address::generate(&env);
    let client = MigrateContractClient::new(&env, &contract_id);

    client.initialize(&admin, &1);

    assert_eq!(
        client.try_migrate_error_data(&stranger, &1, &2),
        Err(Ok(ContractError::Unauthorized)),
        "non-admin caller must be rejected"
    );
    assert_eq!(client.current_version(), 1, "state must remain unchanged");
}

// ---------------------------------------------------------------------------
// Integrity: state unchanged on failure
// ---------------------------------------------------------------------------

#[test]
fn state_not_changed_on_version_mismatch() {
    let f = Fixture::new(7);

    let _ = f.client.try_migrate_error_data(&f.admin, &6, &8);
    assert_eq!(f.client.current_version(), 7);
}

#[test]
fn state_not_changed_on_invalid_target() {
    let f = Fixture::new(4);

    let _ = f.client.try_migrate_error_data(&f.admin, &4, &4);
    assert_eq!(f.client.current_version(), 4);

    let _ = f.client.try_migrate_error_data(&f.admin, &4, &1);
    assert_eq!(f.client.current_version(), 4);
}

// ---------------------------------------------------------------------------
// Happy path: Comprehensive state verification
// ---------------------------------------------------------------------------

#[test]
fn migration_preserves_admin_and_updates_version() {
    let f = Fixture::new(1);

    assert_eq!(f.client.admin(), Ok(f.admin.clone()), "admin should be set");
    assert_eq!(f.client.current_version(), 1, "initial version should be 1");

    // Perform migration
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &1, &3),
        Ok(Ok(())),
        "migration from 1→3 should succeed"
    );

    // Verify post-migration state
    assert_eq!(
        f.client.current_version(),
        3,
        "stored version must be updated to 3"
    );
    assert_eq!(
        f.client.admin(),
        Ok(f.admin.clone()),
        "admin must remain unchanged after migration"
    );
}

#[test]
fn multiple_sequential_migrations_preserve_invariants() {
    let f = Fixture::new(1);

    // First migration: 1 → 2
    assert_eq!(f.client.try_migrate_error_data(&f.admin, &1, &2), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 2);
    assert_eq!(f.client.admin(), Ok(f.admin.clone()));

    // Second migration: 2 → 3
    assert_eq!(f.client.try_migrate_error_data(&f.admin, &2, &3), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 3);
    assert_eq!(f.client.admin(), Ok(f.admin.clone()));

    // Third migration: 3 → 5
    assert_eq!(f.client.try_migrate_error_data(&f.admin, &3, &5), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 5);
    assert_eq!(f.client.admin(), Ok(f.admin.clone()));
}

// ---------------------------------------------------------------------------
// Replay Protection: Idempotency and state commitment
// ---------------------------------------------------------------------------
//
// Replay protection ensures that migrations cannot be re-executed once
// successful. The version compare-and-set pattern is the sole idempotency
// key: once a migration succeeds and bumps the version, any attempt to
// re-run with the original `expected` version will fail with VersionMismatch.
//
// Partial state changes are prevented because the version is set only after
// all migration steps succeed. If any step fails, the version remains
// unchanged, allowing the caller to retry with the same parameters.

#[test]
fn replay_protection_prevents_re_executing_same_migration() {
    let f = Fixture::new(1);

    // First execution: 1 → 2 succeeds
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &1, &2),
        Ok(Ok(())),
        "first execution should succeed"
    );
    assert_eq!(f.client.current_version(), 2);

    // Second execution: attempt same parameters again
    // This should fail because version is now 2, not 1
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &1, &2),
        Err(Ok(ContractError::VersionMismatch)),
        "replay of identical parameters should fail with VersionMismatch"
    );

    // Version should remain 2 (unchanged by failed replay)
    assert_eq!(f.client.current_version(), 2);
}

#[test]
fn replay_protection_via_version_compare_and_set() {
    let f = Fixture::new(10);

    // Execute: 10 → 15
    assert_eq!(f.client.try_migrate_error_data(&f.admin, &10, &15), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 15);

    // Any attempt with expected=10 now fails
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &10, &16),
        Err(Ok(ContractError::VersionMismatch)),
        "expected version must match current state"
    );

    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &10, &20),
        Err(Ok(ContractError::VersionMismatch))
    );

    // Version remains unchanged
    assert_eq!(f.client.current_version(), 15);
}

#[test]
fn failed_migration_does_not_advance_version_preventing_bypass() {
    let f = Fixture::new(3);

    // Attempt migration with wrong expected version
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &2, &4),
        Err(Ok(ContractError::VersionMismatch))
    );

    // Version is still 3
    assert_eq!(f.client.current_version(), 3);

    // This means subsequent retries with the original parameters will also fail
    // (they still see expected=2 but current=3)
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &2, &4),
        Err(Ok(ContractError::VersionMismatch))
    );

    // The only way forward is with the correct expected version
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &3, &4),
        Ok(Ok(())),
        "migration with correct expected version should succeed"
    );
    assert_eq!(f.client.current_version(), 4);
}

#[test]
fn version_state_is_the_sole_idempotency_key() {
    let f = Fixture::new(5);

    // First migration: 5 → 7
    assert_eq!(f.client.try_migrate_error_data(&f.admin, &5, &7), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 7);

    // Try to replay with same parameters: fails because version changed
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &5, &7),
        Err(Ok(ContractError::VersionMismatch))
    );

    // Try adjacent version: also fails
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &6, &7),
        Err(Ok(ContractError::VersionMismatch))
    );

    // Even with different target: fails
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &5, &8),
        Err(Ok(ContractError::VersionMismatch))
    );

    // Version remains stable
    assert_eq!(f.client.current_version(), 7);
}

#[test]
fn unauthorized_replay_attempt_rejected_without_state_change() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MigrateContract, ());
    let admin = Address::generate(&env);
    let stranger = Address::generate(&env);
    let client = MigrateContractClient::new(&env, &contract_id);

    client.initialize(&admin, &1);

    // First attempt from authorized admin: succeeds
    assert_eq!(
        client.try_migrate_error_data(&admin, &1, &2),
        Ok(Ok(())),
        "authorized migration should succeed"
    );
    assert_eq!(client.current_version(), 2);

    // Second attempt from unauthorized caller with same parameters: fails
    assert_eq!(
        client.try_migrate_error_data(&stranger, &1, &2),
        Err(Ok(ContractError::VersionMismatch)),
        "replay attempt is blocked by version mismatch (not unauthorized)"
    );

    // Version remains stable
    assert_eq!(client.current_version(), 2);
}

#[test]
fn multiple_failed_attempts_do_not_corrupt_state() {
    let f = Fixture::new(1);

    // Attempt 1: wrong expected version
    let _ = f.client.try_migrate_error_data(&f.admin, &0, &2);
    assert_eq!(f.client.current_version(), 1);

    // Attempt 2: invalid target (same as current)
    let _ = f.client.try_migrate_error_data(&f.admin, &1, &1);
    assert_eq!(f.client.current_version(), 1);

    // Attempt 3: invalid target (downgrade)
    let _ = f.client.try_migrate_error_data(&f.admin, &1, &0);
    assert_eq!(f.client.current_version(), 1);

    // Admin is unchanged
    assert_eq!(f.client.admin(), Ok(f.admin.clone()));

    // State is clean; a valid migration now succeeds
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &1, &2),
        Ok(Ok(())),
        "clean state allows valid migration after multiple failures"
    );
    assert_eq!(f.client.current_version(), 2);
}

// ---------------------------------------------------------------------------
// Boundary Cases: Large version numbers and edge conditions
// ---------------------------------------------------------------------------

#[test]
fn replay_protection_with_large_version_numbers() {
    let f = Fixture::new(u32::MAX - 2);

    // Migration from MAX-2 to MAX-1
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &(u32::MAX - 2), &(u32::MAX - 1)),
        Ok(Ok(())),
        "should handle large version numbers"
    );
    assert_eq!(f.client.current_version(), u32::MAX - 1);

    // Replay attempt fails
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &(u32::MAX - 2), &u32::MAX),
        Err(Ok(ContractError::VersionMismatch)),
        "replay protection works with large versions"
    );
}

#[test]
fn version_one_migration_succeeds() {
    let f = Fixture::new(1);

    assert_eq!(f.client.try_migrate_error_data(&f.admin, &1, &2), Ok(Ok(())));
    assert_eq!(f.client.current_version(), 2);
}

#[test]
fn version_zero_is_rejected_on_migration_attempt() {
    let f = Fixture::new(1);

    // Attempting to migrate to version 0 is invalid (target <= current)
    assert_eq!(
        f.client.try_migrate_error_data(&f.admin, &1, &0),
        Err(Ok(ContractError::InvalidTargetVersion))
    );
    assert_eq!(f.client.current_version(), 1);
}
