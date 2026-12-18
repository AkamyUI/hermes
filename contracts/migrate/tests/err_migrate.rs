#![cfg(test)]

//! Tests for the error migration script sketch.
//!
//! Validates that `migrate_error_data` correctly guards preconditions,
//! applies version bumps, and rejects invalid inputs.

use migrate::{validate_migration_manifest, ContractError, MigrationRecord, MigrateContract, MigrateContractClient};
use soroban_sdk::{testutils::Address as _, Address, BytesN, Env};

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
// Migration Manifest Schema Validation
// ---------------------------------------------------------------------------

#[test]
fn valid_migration_record_passes_validation() {
    let env = Env::default();
    let record = MigrationRecord {
        from_version: 1,
        to_version: 2,
        timestamp: 1_000_000,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[42u8; 32]),
    };

    assert_eq!(validate_migration_manifest(&record), Ok(()));
}

#[test]
fn manifest_validation_rejects_zero_from_version() {
    let env = Env::default();
    let record = MigrationRecord {
        from_version: 0,
        to_version: 1,
        timestamp: 1_000_000,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[42u8; 32]),
    };

    assert_eq!(
        validate_migration_manifest(&record),
        Err(ContractError::InvalidMigrationManifest),
        "from_version=0 must be rejected"
    );
}

#[test]
fn manifest_validation_rejects_zero_to_version() {
    let env = Env::default();
    let record = MigrationRecord {
        from_version: 1,
        to_version: 0,
        timestamp: 1_000_000,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[42u8; 32]),
    };

    assert_eq!(
        validate_migration_manifest(&record),
        Err(ContractError::InvalidMigrationManifest),
        "to_version=0 must be rejected"
    );
}

#[test]
fn manifest_validation_rejects_non_increasing_versions() {
    let env = Env::default();

    // Test equal versions
    let record = MigrationRecord {
        from_version: 5,
        to_version: 5,
        timestamp: 1_000_000,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[42u8; 32]),
    };
    assert_eq!(
        validate_migration_manifest(&record),
        Err(ContractError::InvalidMigrationManifest),
        "to_version=from_version must be rejected"
    );

    // Test decreasing versions
    let record = MigrationRecord {
        from_version: 10,
        to_version: 5,
        timestamp: 1_000_000,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[42u8; 32]),
    };
    assert_eq!(
        validate_migration_manifest(&record),
        Err(ContractError::InvalidMigrationManifest),
        "to_version<from_version must be rejected"
    );
}

#[test]
fn manifest_validation_rejects_zero_timestamp() {
    let env = Env::default();
    let record = MigrationRecord {
        from_version: 1,
        to_version: 2,
        timestamp: 0,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[42u8; 32]),
    };

    assert_eq!(
        validate_migration_manifest(&record),
        Err(ContractError::InvalidMigrationManifest),
        "timestamp=0 must be rejected"
    );
}

#[test]
fn manifest_validation_accepts_boundary_versions() {
    let env = Env::default();

    // Minimum valid progression: 1 -> 2 with minimum timestamp
    let record = MigrationRecord {
        from_version: 1,
        to_version: 2,
        timestamp: 1,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[0u8; 32]),
    };
    assert_eq!(
        validate_migration_manifest(&record),
        Ok(()),
        "minimum valid progression (1->2, ts=1) must pass"
    );

    // Maximum boundary: near u32::MAX versions
    let record = MigrationRecord {
        from_version: u32::MAX - 1,
        to_version: u32::MAX,
        timestamp: u64::MAX,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[255u8; 32]),
    };
    assert_eq!(
        validate_migration_manifest(&record),
        Ok(()),
        "maximum boundary (u32::MAX-1 -> u32::MAX, ts=u64::MAX) must pass"
    );
}

#[test]
fn manifest_validation_error_propagates_correctly() {
    let env = Env::default();

    // Create a manifest with multiple violations (only first is detected)
    let record = MigrationRecord {
        from_version: 0,
        to_version: 0,
        timestamp: 0,
        migrated_by: Address::generate(&env),
        data_checksum: BytesN::from_array(&env, &[0u8; 32]),
    };

    assert_eq!(
        validate_migration_manifest(&record),
        Err(ContractError::InvalidMigrationManifest),
        "manifest with multiple violations must reject with appropriate error"
    );
}
