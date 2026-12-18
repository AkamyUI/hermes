use markets::{MarketsContract, MarketsContractClient};
use resolution::{
    errors::ContractError, ResolutionContract, ResolutionContractClient, ResolutionStatus,
};
use soroban_sdk::{
    contract, contractimpl,
    testutils::{Address as _, Events as _, Ledger as _},
    Address, Env, Vec,
};

#[contract]
struct MockOracle;

#[contractimpl]
impl MockOracle {
    pub fn set_result(env: Env, market_id: u32, result: Option<Vec<u32>>) {
        match result {
            Some(winners) => env.storage().persistent().set(&market_id, &winners),
            None => env.storage().persistent().remove(&market_id),
        }
    }

    pub fn get_result(env: Env, market_id: u32) -> Option<Vec<u32>> {
        env.storage().persistent().get::<u32, Vec<u32>>(&market_id)
    }
}

struct Fixture {
    env: Env,
    resolver: Address,
    admin: Address,
    resolution_id: Address,
    markets_id: Address,
    oracle_id: Address,
}

impl Fixture {
    fn new() -> Self {
        let env = Env::default();
        env.mock_all_auths();
        let admin = Address::generate(&env);
        let resolver = Address::generate(&env);

        let markets_id = env.register(MarketsContract, ());
        let resolution_id = env.register(ResolutionContract, ());
        let oracle_id = env.register(MockOracle, ());

        MarketsContractClient::new(&env, &markets_id).initialize(&admin);
        let resolution = ResolutionContractClient::new(&env, &resolution_id);
        resolution.initialize(&admin);
        resolution.set_integrations(&admin, &markets_id, &oracle_id);

        Self {
            env,
            resolver,
            admin,
            resolution_id,
            markets_id,
            oracle_id,
        }
    }

    fn resolution(&self) -> ResolutionContractClient<'_> {
        ResolutionContractClient::new(&self.env, &self.resolution_id)
    }

    fn markets(&self) -> MarketsContractClient<'_> {
        MarketsContractClient::new(&self.env, &self.markets_id)
    }

    fn create_market(&self) -> u32 {
        self.create_market_ending_at(self.env.ledger().timestamp())
    }

    fn create_market_ending_at(&self, end_time: u64) -> u32 {
        let outcomes = Vec::from_array(
            &self.env,
            [
                soroban_sdk::String::from_str(&self.env, "yes"),
                soroban_sdk::String::from_str(&self.env, "no"),
                soroban_sdk::String::from_str(&self.env, "maybe"),
            ],
        );
        self.markets().create_market(
            &self.resolver,
            &soroban_sdk::String::from_str(&self.env, "Will it happen?"),
            &soroban_sdk::String::from_str(&self.env, "Test market"),
            &end_time,
            &soroban_sdk::String::from_str(&self.env, "oracle"),
            &outcomes,
            &1i128,
        )
    }

    fn set_oracle_result(&self, market_id: u32, result: Option<Vec<u32>>) {
        let oracle = MockOracleClient::new(&self.env, &self.oracle_id);
        oracle.set_result(&market_id, &result);
    }
}

#[test]
fn resolves_market_and_persists_status_and_all_winning_outcomes() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market();
    fixture.set_oracle_result(market_id, Some(Vec::from_array(&fixture.env, [0, 2])));

    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &market_id);

    assert_eq!(
        status,
        ResolutionStatus {
            market_id,
            winning_outcomes: Vec::from_array(&fixture.env, [0, 2]),
            resolved_at: fixture.env.ledger().timestamp(),
            oracle: fixture.oracle_id.clone(),
        }
    );
    assert_eq!(
        fixture.resolution().get_resolution_status(&market_id),
        Some(status)
    );
    assert_eq!(
        fixture.markets().get_winning_outcomes(&market_id),
        Some(Vec::from_array(&fixture.env, [0, 2]))
    );
}

#[test]
fn rejects_missing_oracle_results() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market();
    fixture.set_oracle_result(market_id, None);

    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &market_id),
        Err(Ok(ContractError::OracleResultNotAvailable))
    );
}

#[test]
fn rejects_market_that_has_not_closed() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market_ending_at(fixture.env.ledger().timestamp() + 1);
    fixture.set_oracle_result(market_id, Some(Vec::from_array(&fixture.env, [0])));

    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &market_id),
        Err(Ok(ContractError::MarketClosed))
    );
}

#[test]
fn rejects_unknown_market_and_unauthorized_configuration() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &u32::MAX),
        Err(Ok(ContractError::MarketNotFound))
    );

    let unauthorized_admin = Address::generate(&fixture.env);
    assert_eq!(
        fixture.resolution().try_set_integrations(
            &unauthorized_admin,
            &fixture.markets_id,
            &fixture.oracle_id
        ),
        Err(Ok(ContractError::Unauthorized))
    );
}

#[test]
fn rejects_non_creator_resolution() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market();
    let other_resolver = Address::generate(&fixture.env);

    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&other_resolver, &market_id),
        Err(Ok(ContractError::Unauthorized))
    );
}

#[test]
fn rejects_duplicate_and_out_of_range_winners() {
    let fixture = Fixture::new();
    let duplicate_market = fixture.create_market();
    fixture.set_oracle_result(
        duplicate_market,
        Some(Vec::from_array(&fixture.env, [0, 0])),
    );
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &duplicate_market),
        Err(Ok(ContractError::InvalidWinningOutcomes))
    );

    let invalid_market = fixture.create_market();
    fixture.set_oracle_result(invalid_market, Some(Vec::from_array(&fixture.env, [3])));
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &invalid_market),
        Err(Ok(ContractError::InvalidOutcome))
    );

    let empty_market = fixture.create_market();
    fixture.set_oracle_result(empty_market, Some(Vec::new(&fixture.env)));
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &empty_market),
        Err(Ok(ContractError::InvalidWinningOutcomes))
    );
}

#[test]
fn enforces_cooldown_per_resolver() {
    let fixture = Fixture::new();
    fixture
        .resolution()
        .set_resolution_cooldown(&fixture.admin, &60);
    let first_market = fixture.create_market();
    fixture.set_oracle_result(first_market, Some(Vec::from_array(&fixture.env, [0])));
    fixture
        .resolution()
        .resolve_market(&fixture.resolver, &first_market);

    let second_market = fixture.create_market();
    fixture.set_oracle_result(second_market, Some(Vec::from_array(&fixture.env, [1])));
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &second_market),
        Err(Ok(ContractError::ResolutionCooldownActive))
    );
}

#[test]
fn allows_resolution_after_cooldown_expires() {
    let fixture = Fixture::new();
    fixture
        .resolution()
        .set_resolution_cooldown(&fixture.admin, &60);
    let first_market = fixture.create_market();
    fixture.set_oracle_result(first_market, Some(Vec::from_array(&fixture.env, [0])));
    fixture
        .resolution()
        .resolve_market(&fixture.resolver, &first_market);

    let second_market = fixture.create_market();
    fixture.set_oracle_result(second_market, Some(Vec::from_array(&fixture.env, [1])));

    // Advance ledger timestamp beyond cooldown (60 seconds)
    fixture
        .env
        .ledger()
        .set_timestamp(fixture.env.ledger().timestamp() + 61);

    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &second_market);
    assert_eq!(status.market_id, second_market);
}

#[test]
fn rejects_resolving_already_resolved_market() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market();
    fixture.set_oracle_result(market_id, Some(Vec::from_array(&fixture.env, [0])));

    fixture
        .resolution()
        .resolve_market(&fixture.resolver, &market_id);

    // Second resolution attempt should fail
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &market_id),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );
}

#[test]
fn rejects_double_initialization() {
    let fixture = Fixture::new();
    let another_admin = Address::generate(&fixture.env);

    assert_eq!(
        fixture.resolution().try_initialize(&another_admin),
        Err(Ok(ContractError::InvalidState))
    );
}

#[test]
fn rejects_unauthorized_cooldown_update() {
    let fixture = Fixture::new();
    let unauthorized_user = Address::generate(&fixture.env);

    assert_eq!(
        fixture
            .resolution()
            .try_set_resolution_cooldown(&unauthorized_user, &100),
        Err(Ok(ContractError::Unauthorized))
    );
}

#[test]
fn returns_correct_version() {
    let fixture = Fixture::new();
    assert_eq!(fixture.resolution().version(), 7);
}

// ── Oracle registry validation tests for resolve_market_with_oracles ────────

/// A mock oracle that implements both `list_oracles` and `get_result`, matching
/// the two entrypoints called by `resolve_market_with_oracles`.
mod registry_mock {
    use soroban_sdk::{contract, contractimpl, Address, Env, Vec};

    #[contract]
    pub struct MockRegistryOracle;

    #[contractimpl]
    impl MockRegistryOracle {
        /// Store `result` for `market_id`.
        pub fn set_result(env: Env, market_id: u32, result: Option<Vec<u32>>) {
            match result {
                Some(winners) => env.storage().persistent().set(&market_id, &winners),
                None => env.storage().persistent().remove(&market_id),
            }
        }

        /// Return the stored result for `market_id`.
        pub fn get_result(env: Env, market_id: u32) -> Option<Vec<u32>> {
            env.storage().persistent().get::<u32, Vec<u32>>(&market_id)
        }

        /// Return the list of addresses stored as registered oracles.
        pub fn list_oracles(env: Env) -> Vec<Address> {
            env.storage()
                .persistent()
                .get(&0u32)
                .unwrap_or_else(|| Vec::new(&env))
        }

        /// Register an oracle address so `list_oracles` returns it.
        pub fn register(env: Env, oracle: Address) {
            let mut list: Vec<Address> = env
                .storage()
                .persistent()
                .get(&0u32)
                .unwrap_or_else(|| Vec::new(&env));
            if !list.contains(&oracle) {
                list.push_back(oracle);
            }
            env.storage().persistent().set(&0u32, &list);
        }
    }
}
use registry_mock::{MockRegistryOracle, MockRegistryOracleClient};

struct RegistryFixture {
    env: Env,
    resolver: Address,
    #[allow(dead_code)]
    admin: Address,
    resolution_id: Address,
    markets_id: Address,
    /// Address of the mock registry oracle contract (plays the role of the oracles contract).
    registry_oracle_id: Address,
    /// A second oracle address registered inside the mock registry.
    registered_oracle: Address,
}

impl RegistryFixture {
    fn new() -> Self {
        let env = Env::default();
        env.mock_all_auths();
        let admin = Address::generate(&env);
        let resolver = Address::generate(&env);

        let markets_id = env.register(MarketsContract, ());
        let resolution_id = env.register(ResolutionContract, ());
        // The registry oracle contract acts as the OracleContract stored in the
        // resolution contract. Its `list_oracles` entrypoint is called to validate
        // the oracle address, and its `get_result` entrypoint is called to fetch
        // the market result.
        let registry_oracle_id = env.register(MockRegistryOracle, ());

        // Self-register so the fixture oracle address is in the registry.
        let registry_client = MockRegistryOracleClient::new(&env, &registry_oracle_id);
        registry_client.register(&registry_oracle_id);

        MarketsContractClient::new(&env, &markets_id).initialize(&admin);
        let resolution = ResolutionContractClient::new(&env, &resolution_id);
        resolution.initialize(&admin);
        resolution.set_integrations(&admin, &markets_id, &registry_oracle_id);

        let registered_oracle = registry_oracle_id.clone();

        Self {
            env,
            resolver,
            admin,
            resolution_id,
            markets_id,
            registry_oracle_id,
            registered_oracle,
        }
    }

    fn resolution(&self) -> ResolutionContractClient<'_> {
        ResolutionContractClient::new(&self.env, &self.resolution_id)
    }

    fn markets(&self) -> MarketsContractClient<'_> {
        MarketsContractClient::new(&self.env, &self.markets_id)
    }

    fn create_market(&self) -> u32 {
        let outcomes = Vec::from_array(
            &self.env,
            [
                soroban_sdk::String::from_str(&self.env, "yes"),
                soroban_sdk::String::from_str(&self.env, "no"),
            ],
        );
        self.markets().create_market(
            &self.resolver,
            &soroban_sdk::String::from_str(&self.env, "Will it happen?"),
            &soroban_sdk::String::from_str(&self.env, "Test market"),
            &self.env.ledger().timestamp(),
            &soroban_sdk::String::from_str(&self.env, "oracle"),
            &outcomes,
            &1i128,
        )
    }

    fn set_result(&self, market_id: u32, result: Option<Vec<u32>>) {
        MockRegistryOracleClient::new(&self.env, &self.registry_oracle_id)
            .set_result(&market_id, &result);
    }
}

/// A registered oracle address passes the registry check and resolves the market.
#[test]
fn resolve_market_with_oracles_accepts_registered_oracle() {
    let fixture = RegistryFixture::new();
    let market_id = fixture.create_market();
    fixture.set_result(market_id, Some(Vec::from_array(&fixture.env, [0])));

    let status = fixture.resolution().resolve_market_with_oracles(
        &fixture.resolver,
        &market_id,
        &fixture.registered_oracle,
    );

    assert_eq!(status.market_id, market_id);
    assert_eq!(status.winning_outcomes, Vec::from_array(&fixture.env, [0]));
    assert_eq!(status.oracle, fixture.registered_oracle);
    assert_eq!(
        fixture.markets().get_winning_outcomes(&market_id),
        Some(Vec::from_array(&fixture.env, [0]))
    );
}

/// An address that is NOT in the oracle registry is rejected with `OracleNotRegistered`.
#[test]
fn resolve_market_with_oracles_rejects_unregistered_oracle() {
    let fixture = RegistryFixture::new();
    let market_id = fixture.create_market();
    fixture.set_result(market_id, Some(Vec::from_array(&fixture.env, [0])));

    let fake_oracle = Address::generate(&fixture.env);

    assert_eq!(
        fixture.resolution().try_resolve_market_with_oracles(
            &fixture.resolver,
            &market_id,
            &fake_oracle,
        ),
        Err(Ok(ContractError::OracleNotRegistered))
    );
}

/// When the oracle is registered but returns no result, `OracleResultNotAvailable` is returned.
#[test]
fn resolve_market_with_oracles_rejects_missing_oracle_result() {
    let fixture = RegistryFixture::new();
    let market_id = fixture.create_market();
    fixture.set_result(market_id, None);

    assert_eq!(
        fixture.resolution().try_resolve_market_with_oracles(
            &fixture.resolver,
            &market_id,
            &fixture.registered_oracle,
        ),
        Err(Ok(ContractError::OracleResultNotAvailable))
    );
}

// ── TTL validation at initialization ────────────────────────────────────────

/// Helper: register a fresh ResolutionContract and attempt to initialize it
/// against a ledger whose `max_entry_ttl` is set to `max_ttl`.
type TryInitResult = Result<
    Result<(), soroban_sdk::ConversionError>,
    Result<ContractError, soroban_sdk::InvokeError>,
>;

fn try_initialize_with_max_ttl(max_ttl: u32) -> TryInitResult {
    let env = Env::default();
    env.mock_all_auths();

    // Override the ledger's max_entry_ttl so env.storage().max_ttl() returns
    // exactly `max_ttl` during the initialize call.
    env.ledger().set(soroban_sdk::testutils::LedgerInfo {
        timestamp: 0,
        protocol_version: 22,
        sequence_number: 0,
        network_id: Default::default(),
        base_reserve: 10,
        min_temp_entry_ttl: 16,
        min_persistent_entry_ttl: 4096,
        max_entry_ttl: max_ttl + 1,
    });

    let resolution_id = env.register(ResolutionContract, ());
    let resolution = ResolutionContractClient::new(&env, &resolution_id);
    let admin = Address::generate(&env);
    resolution.try_initialize(&admin)
}

/// When `max_ttl` equals or exceeds the larger of the two constants
/// (`RESOLUTION_TTL_LEDGERS = 6_307_200`), initialization must succeed
/// and no warning event is emitted.
#[test]
fn initialize_succeeds_when_max_ttl_is_sufficient() {
    // 6_307_200 is the larger constant; use exactly that value.
    assert_eq!(try_initialize_with_max_ttl(6_307_200), Ok(Ok(())));
}

/// When `max_ttl` is set below `COOLDOWN_TTL_LEDGERS` (535_680) both
/// constants exceed the limit.  `initialize` must return
/// `TtlExceedsNetworkMax` and emit warning events for both constants.
#[test]
fn initialize_fails_and_emits_events_when_both_ttls_exceed_max() {
    // A testnet-like cap that is smaller than COOLDOWN_TTL_LEDGERS (535_680).
    let low_max_ttl: u32 = 100_000;

    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set(soroban_sdk::testutils::LedgerInfo {
        timestamp: 0,
        protocol_version: 22,
        sequence_number: 0,
        network_id: Default::default(),
        base_reserve: 10,
        min_temp_entry_ttl: 16,
        min_persistent_entry_ttl: 4096,
        max_entry_ttl: low_max_ttl + 1,
    });

    let resolution_id = env.register(ResolutionContract, ());
    let resolution = ResolutionContractClient::new(&env, &resolution_id);
    let admin = Address::generate(&env);

    let result = resolution.try_initialize(&admin);
    assert_eq!(result, Err(Ok(ContractError::TtlExceedsNetworkMax)));

    // Both warning events must have been emitted (one per exceeding constant).
    let events = env.events().all();
    assert!(
        events.len() >= 2,
        "expected at least 2 ttl_warn events, got {}",
        events.len()
    );
}

/// When `max_ttl` is between the two constants (above `COOLDOWN_TTL_LEDGERS`
/// but below `RESOLUTION_TTL_LEDGERS`), only `resolution_ttl` exceeds the cap.
/// `initialize` must still return `TtlExceedsNetworkMax`.
#[test]
fn initialize_fails_when_only_resolution_ttl_exceeds_max() {
    // Above COOLDOWN_TTL_LEDGERS (535_680) but below RESOLUTION_TTL_LEDGERS (6_307_200).
    let mid_max_ttl: u32 = 1_000_000;
    assert_eq!(
        try_initialize_with_max_ttl(mid_max_ttl),
        Err(Ok(ContractError::TtlExceedsNetworkMax))
    );
}

/// A second `initialize` call on an already-initialized contract returns
/// `InvalidState`, not `TtlExceedsNetworkMax`, regardless of the max_ttl.
/// This confirms the duplicate-initialization guard fires before the TTL check.
#[test]
fn second_initialize_returns_invalid_state_not_ttl_error() {
    // Use a sufficient max_ttl so the first initialize succeeds.
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set(soroban_sdk::testutils::LedgerInfo {
        timestamp: 0,
        protocol_version: 22,
        sequence_number: 0,
        network_id: Default::default(),
        base_reserve: 10,
        min_temp_entry_ttl: 16,
        min_persistent_entry_ttl: 4096,
        max_entry_ttl: 6_307_201,
    });

    let resolution_id = env.register(ResolutionContract, ());
    let resolution = ResolutionContractClient::new(&env, &resolution_id);
    let admin = Address::generate(&env);

    resolution.initialize(&admin);

    // Second attempt: even with a low cap, InvalidState fires first.
    env.ledger().set(soroban_sdk::testutils::LedgerInfo {
        timestamp: 0,
        protocol_version: 22,
        sequence_number: 0,
        network_id: Default::default(),
        base_reserve: 10,
        min_temp_entry_ttl: 16,
        min_persistent_entry_ttl: 4096,
        max_entry_ttl: 1,
    });
    assert_eq!(
        resolution.try_initialize(&admin),
        Err(Ok(ContractError::InvalidState))
    );
}

// ── Resolution idempotency (#583) ───────────────────────────────────────────
//
// Contract semantics under test: resolution is one-shot. The first successful
// call commits the status and winning outcomes exactly once; every later
// attempt fails with `MarketAlreadyResolved` and leaves all state untouched.
// A call that fails for any other reason must leave no partial state, so the
// same call can be retried once its cause is fixed.

fn winners(env: &Env, items: &[u32]) -> Vec<u32> {
    Vec::from_slice(env, items)
}

/// Success path: a second resolve is rejected and the first result survives,
/// even when the oracle has since reported a different outcome and time moved.
#[test]
fn idempotency_repeat_resolution_keeps_first_result() {
    let fixture = Fixture::new();
    fixture.env.ledger().set_timestamp(1_000);
    let market_id = fixture.create_market();
    fixture.set_oracle_result(market_id, Some(winners(&fixture.env, &[0, 2])));

    let first = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &market_id);
    assert_eq!(first.resolved_at, 1_000);

    // The oracle changes its answer and time moves on; neither may leak in.
    fixture.set_oracle_result(market_id, Some(winners(&fixture.env, &[1])));
    fixture.env.ledger().set_timestamp(5_000);

    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &market_id),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );

    assert_eq!(
        fixture.resolution().get_resolution_status(&market_id),
        Some(first.clone())
    );
    assert_eq!(
        fixture.markets().get_winning_outcomes(&market_id),
        Some(winners(&fixture.env, &[0, 2]))
    );
}

/// Success path: reading the status is side-effect free and repeatable, and
/// an unresolved or unknown market has no status.
#[test]
fn idempotency_status_reads_are_repeatable() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market();

    assert_eq!(fixture.resolution().get_resolution_status(&market_id), None);
    assert_eq!(fixture.resolution().get_resolution_status(&u32::MAX), None);

    fixture.set_oracle_result(market_id, Some(winners(&fixture.env, &[1])));
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &market_id);

    for _ in 0..3 {
        assert_eq!(
            fixture.resolution().get_resolution_status(&market_id),
            Some(status.clone())
        );
    }
}

/// Success path: the one-shot guarantee holds across both resolve entrypoints,
/// in either order.
#[test]
fn idempotency_holds_across_resolve_entrypoints() {
    let fixture = RegistryFixture::new();
    let oracle = fixture.registered_oracle.clone();

    let first_market = fixture.create_market();
    fixture.set_result(first_market, Some(winners(&fixture.env, &[0])));
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &first_market);
    assert_eq!(
        fixture.resolution().try_resolve_market_with_oracles(
            &fixture.resolver,
            &first_market,
            &oracle
        ),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );
    assert_eq!(
        fixture.resolution().get_resolution_status(&first_market),
        Some(status)
    );

    let second_market = fixture.create_market();
    fixture.set_result(second_market, Some(winners(&fixture.env, &[1])));
    let status = fixture.resolution().resolve_market_with_oracles(
        &fixture.resolver,
        &second_market,
        &oracle,
    );
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &second_market),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );
    assert_eq!(
        fixture.resolution().get_resolution_status(&second_market),
        Some(status)
    );
}

/// Boundary: resolution is rejected one second before `end_time`, leaves no
/// state, and succeeds exactly once at `end_time` itself.
#[test]
fn idempotency_end_time_boundary_commits_once() {
    let fixture = Fixture::new();
    fixture.env.ledger().set_timestamp(1_000);
    let market_id = fixture.create_market_ending_at(1_001);
    fixture.set_oracle_result(market_id, Some(winners(&fixture.env, &[0])));

    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &market_id),
        Err(Ok(ContractError::MarketClosed))
    );
    assert_eq!(fixture.resolution().get_resolution_status(&market_id), None);

    fixture.env.ledger().set_timestamp(1_001);
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &market_id);
    assert_eq!(status.resolved_at, 1_001);

    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &market_id),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );
    assert_eq!(
        fixture.resolution().get_resolution_status(&market_id),
        Some(status)
    );
}

/// Boundary: the winner count may equal the outcome count but not exceed it,
/// which also bounds the work done per call.
#[test]
fn idempotency_winner_count_boundary() {
    let fixture = Fixture::new();

    let full_market = fixture.create_market();
    fixture.set_oracle_result(full_market, Some(winners(&fixture.env, &[0, 1, 2])));
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &full_market);
    assert_eq!(status.winning_outcomes, winners(&fixture.env, &[0, 1, 2]));

    let oversized_market = fixture.create_market();
    fixture.set_oracle_result(oversized_market, Some(winners(&fixture.env, &[0, 1, 2, 0])));
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &oversized_market),
        Err(Ok(ContractError::InvalidWinningOutcomes))
    );
    assert_eq!(
        fixture
            .resolution()
            .get_resolution_status(&oversized_market),
        None
    );
}

/// Boundary + rollback: a rejected attempt does not start the cooldown, and a
/// retry is allowed exactly when `last_resolution + cooldown` is reached.
#[test]
fn idempotency_cooldown_boundary_and_rejected_attempts() {
    let fixture = Fixture::new();
    fixture.env.ledger().set_timestamp(1_000);
    fixture
        .resolution()
        .set_resolution_cooldown(&fixture.admin, &60);

    let first = fixture.create_market();
    let second = fixture.create_market();
    fixture.set_oracle_result(first, Some(winners(&fixture.env, &[0])));
    fixture.set_oracle_result(second, Some(winners(&fixture.env, &[1])));

    fixture
        .resolution()
        .resolve_market(&fixture.resolver, &first);

    // A rejected duplicate must not push the cooldown window forward.
    fixture.env.ledger().set_timestamp(1_030);
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &first),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &second),
        Err(Ok(ContractError::ResolutionCooldownActive))
    );

    fixture.env.ledger().set_timestamp(1_059);
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &second),
        Err(Ok(ContractError::ResolutionCooldownActive))
    );

    fixture.env.ledger().set_timestamp(1_060);
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &second);
    assert_eq!(status.resolved_at, 1_060);
}

/// Rollback: a failed resolution leaves no status, no winning outcomes and no
/// cooldown, and the same call succeeds once the oracle data is corrected.
#[test]
fn idempotency_failed_resolution_rolls_back_and_can_be_retried() {
    let fixture = Fixture::new();
    fixture.env.ledger().set_timestamp(1_000);
    fixture
        .resolution()
        .set_resolution_cooldown(&fixture.admin, &60);

    let bad_market = fixture.create_market();
    let other_market = fixture.create_market();
    fixture.set_oracle_result(bad_market, Some(winners(&fixture.env, &[0, 0])));
    fixture.set_oracle_result(other_market, Some(winners(&fixture.env, &[2])));

    let outcomes_before = fixture.markets().get_winning_outcomes(&bad_market);
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &bad_market),
        Err(Ok(ContractError::InvalidWinningOutcomes))
    );
    assert_eq!(
        fixture.resolution().get_resolution_status(&bad_market),
        None
    );
    assert_eq!(
        fixture.markets().get_winning_outcomes(&bad_market),
        outcomes_before
    );

    // The failed attempt did not consume the cooldown: another market resolves now.
    fixture
        .resolution()
        .resolve_market(&fixture.resolver, &other_market);

    // Correct the oracle; the retry waits out the cooldown, then commits once.
    fixture.set_oracle_result(bad_market, Some(winners(&fixture.env, &[1])));
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &bad_market),
        Err(Ok(ContractError::ResolutionCooldownActive))
    );
    assert_eq!(
        fixture.resolution().get_resolution_status(&bad_market),
        None
    );

    fixture.env.ledger().set_timestamp(1_060);
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &bad_market);
    assert_eq!(status.winning_outcomes, winners(&fixture.env, &[1]));
    assert_eq!(
        fixture
            .resolution()
            .try_resolve_market(&fixture.resolver, &bad_market),
        Err(Ok(ContractError::MarketAlreadyResolved))
    );
}

/// Rollback: a missing oracle result and an unregistered oracle each leave the
/// market unresolved so a later valid attempt still commits.
#[test]
fn idempotency_oracle_failures_leave_market_resolvable() {
    let fixture = RegistryFixture::new();
    let market_id = fixture.create_market();
    let stranger = Address::generate(&fixture.env);

    assert_eq!(
        fixture.resolution().try_resolve_market_with_oracles(
            &fixture.resolver,
            &market_id,
            &stranger
        ),
        Err(Ok(ContractError::OracleNotRegistered))
    );
    assert_eq!(
        fixture.resolution().try_resolve_market_with_oracles(
            &fixture.resolver,
            &market_id,
            &fixture.registered_oracle
        ),
        Err(Ok(ContractError::OracleResultNotAvailable))
    );
    assert_eq!(fixture.resolution().get_resolution_status(&market_id), None);

    fixture.set_result(market_id, Some(winners(&fixture.env, &[1])));
    let status = fixture.resolution().resolve_market_with_oracles(
        &fixture.resolver,
        &market_id,
        &fixture.registered_oracle,
    );
    assert_eq!(status.winning_outcomes, winners(&fixture.env, &[1]));
}

/// Failure: a cancelled market is rejected with `InvalidState` and no status
/// is ever stored for it.
#[test]
fn idempotency_cancelled_market_is_never_resolved() {
    let fixture = Fixture::new();
    let market_id = fixture.create_market();
    fixture.set_oracle_result(market_id, Some(winners(&fixture.env, &[0])));
    fixture
        .markets()
        .cancel_market(&fixture.resolver, &market_id);

    for _ in 0..2 {
        assert_eq!(
            fixture
                .resolution()
                .try_resolve_market(&fixture.resolver, &market_id),
            Err(Ok(ContractError::InvalidState))
        );
    }
    assert_eq!(fixture.resolution().get_resolution_status(&market_id), None);
}

/// Failure: before `set_integrations` both resolve entrypoints fail with
/// `InvalidState` and store nothing.
#[test]
fn idempotency_unconfigured_contract_rejects_resolution() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let resolver = Address::generate(&env);
    let oracle = Address::generate(&env);
    let resolution_id = env.register(ResolutionContract, ());
    let resolution = ResolutionContractClient::new(&env, &resolution_id);
    resolution.initialize(&admin);

    assert_eq!(
        resolution.try_resolve_market(&resolver, &0),
        Err(Ok(ContractError::InvalidState))
    );
    assert_eq!(
        resolution.try_resolve_market_with_oracles(&resolver, &0, &oracle),
        Err(Ok(ContractError::InvalidState))
    );
    assert_eq!(resolution.get_resolution_status(&0), None);
}

/// Failure: re-initialization is rejected and does not replace the admin, and
/// re-applying the same configuration is harmless.
#[test]
fn idempotency_reinitialize_and_reconfigure_preserve_state() {
    let fixture = Fixture::new();
    let attacker = Address::generate(&fixture.env);

    assert_eq!(
        fixture.resolution().try_initialize(&attacker),
        Err(Ok(ContractError::InvalidState))
    );
    assert_eq!(
        fixture
            .resolution()
            .try_set_resolution_cooldown(&attacker, &1),
        Err(Ok(ContractError::Unauthorized))
    );

    // Original admin is intact; repeating identical configuration is a no-op.
    for _ in 0..2 {
        fixture.resolution().set_integrations(
            &fixture.admin,
            &fixture.markets_id,
            &fixture.oracle_id,
        );
        fixture
            .resolution()
            .set_resolution_cooldown(&fixture.admin, &0);
    }

    let market_id = fixture.create_market();
    fixture.set_oracle_result(market_id, Some(winners(&fixture.env, &[0])));
    let status = fixture
        .resolution()
        .resolve_market(&fixture.resolver, &market_id);
    assert_eq!(status.oracle, fixture.oracle_id);
}
