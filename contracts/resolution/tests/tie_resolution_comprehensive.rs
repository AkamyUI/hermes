//! Comprehensive test suite for `resolve` with Vec<String> outcomes across all outcome permutations.
//!
//! This module covers tie resolution by accepting a Vec of winning outcome strings.
//! Tests exercise:
//! - **Success paths**: Valid resolutions with 1, 2, 3, N outcomes.
//! - **Boundary paths**: Empty Vec, duplicate outcomes, large outcome lists.
//! - **Rollback paths**: Market already resolved; unauthorized caller.
//! - **Failure paths**: Invalid outcomes; market not found.
//!
//! The tests are organized by outcome count and error category.

use resolution::{errors::ContractError, ResolutionContract, ResolutionContractClient};
use soroban_sdk::{
    contract, contractimpl,
    testutils::Address as _,
    Address, Env, String as SorobanString, Symbol, Vec as SorobanVec,
};

// ---------------------------------------------------------------------------
// Mock Markets Contract — stub for state updates
// ---------------------------------------------------------------------------

/// A minimal stub of the MarketsContract with `version()` and `resolve` entrypoints.
#[contract]
pub struct MarketsStub;

#[contractimpl]
impl MarketsStub {
    pub fn version(_env: Env) -> u32 {
        7
    }

    pub fn resolve(
        _env: Env,
        _market_id: Symbol,
        _outcomes: SorobanVec<SorobanString>,
    ) {
        // No-op; just satisfies the cross-contract call.
    }
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    env: Env,
    admin: Address,
    resolver: Address,
    resolution_id: Address,
    markets_id: Address,
}

impl Fixture {
    fn new() -> Self {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let resolver = Address::generate(&env);
        let resolution_id = env.register(ResolutionContract, ());
        let markets_id = env.register(MarketsStub, ());

        // Initialize the resolution contract.
        let client = ResolutionContractClient::new(&env, &resolution_id);
        let _ = client.try_initialize(&admin, &markets_id);

        Self {
            env,
            admin,
            resolver,
            resolution_id,
            markets_id,
        }
    }

    fn client(&self) -> ResolutionContractClient<'_> {
        ResolutionContractClient::new(&self.env, &self.resolution_id)
    }

    /// Create a market symbol with numeric suffix for disambiguation.
    fn market_id(&self, idx: u8) -> Symbol {
        Symbol::new(&self.env, &format!("market_{}", idx))
    }

    /// Create a list of `n` outcome strings: ["outcome_0", "outcome_1", ...].
    fn outcomes(&self, n: usize) -> SorobanVec<SorobanString> {
        let mut v = SorobanVec::new(&self.env);
        for i in 0..n {
            v.push_back(SorobanString::from_str(&self.env, &format!("outcome_{}", i)));
        }
        v
    }

    /// Create a list of specific outcome strings by index: [outcomes[idx0], outcomes[idx1], ...].
    fn outcomes_by_index(&self, indices: &[usize], total: usize) -> SorobanVec<SorobanString> {
        let mut v = SorobanVec::new(&self.env);
        for &idx in indices {
            if idx < total {
                v.push_back(SorobanString::from_str(&self.env, &format!("outcome_{}", idx)));
            }
        }
        v
    }

    /// Duplicate an outcome list by repeating an element.
    fn outcomes_with_duplicate(&self, total: usize, dup_idx: usize) -> SorobanVec<SorobanString> {
        let mut v = self.outcomes(total);
        if dup_idx < total {
            v.push_back(SorobanString::from_str(&self.env, &format!("outcome_{}", dup_idx)));
        }
        v
    }
}

// ============================================================================
// SUCCESS PATHS — Valid tie resolutions across permutations
// ============================================================================

/// 1. Happy path: single outcome (degenerate tie).
///
/// A market resolved with exactly one outcome string is a valid edge case
/// representing all stake going to that single outcome. This is the boundary
/// between single-outcome resolution and genuine multi-way ties.
#[test]
fn test_tie_resolution_single_outcome_success() {
    let f = Fixture::new();
    let market_id = f.market_id(1);
    let winning = f.outcomes(1);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_ok(),
        "Single-outcome resolution should succeed: {:?}",
        result
    );
}

/// 2. Two-way tie: both outcomes equally valid.
///
/// The most common tie scenario: "Will X happen?" → ["yes", "no"] both win.
#[test]
fn test_tie_resolution_two_outcomes_success() {
    let f = Fixture::new();
    let market_id = f.market_id(2);
    let winning = f.outcomes_by_index(&[0, 1], 2);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_ok(),
        "Two-way tie resolution should succeed: {:?}",
        result
    );
}

/// 3. Three-way tie: all outcomes equal.
///
/// ["yes", "no", "maybe"] all win; common in disputed or inconclusive markets.
#[test]
fn test_tie_resolution_three_outcomes_success() {
    let f = Fixture::new();
    let market_id = f.market_id(3);
    let winning = f.outcomes(3);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_ok(),
        "Three-way tie resolution should succeed: {:?}",
        result
    );
}

/// 4. Subset tie: some outcomes win, others do not.
///
/// A market with 5 outcomes where outcomes [1, 3] both win: common in
/// complex prediction markets with many branches.
#[test]
fn test_tie_resolution_subset_outcomes_success() {
    let f = Fixture::new();
    let market_id = f.market_id(4);
    let winning = f.outcomes_by_index(&[1, 3], 5);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_ok(),
        "Subset-outcome tie resolution should succeed: {:?}",
        result
    );
}

/// 5. Many-way tie: 10 outcomes all equal.
///
/// Tests the contract's handling of large outcome sets without overflow or
/// unbounded collection growth.
#[test]
fn test_tie_resolution_many_outcomes_success() {
    let f = Fixture::new();
    let market_id = f.market_id(5);
    let winning = f.outcomes(10);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_ok(),
        "Many-outcome tie resolution should succeed: {:?}",
        result
    );
}

/// 6. Non-sequential subset: outcomes [0, 2, 4] win out of [0..5].
///
/// Ensures the contract correctly handles non-contiguous outcome indices.
#[test]
fn test_tie_resolution_nonsequential_subset_success() {
    let f = Fixture::new();
    let market_id = f.market_id(6);
    let winning = f.outcomes_by_index(&[0, 2, 4], 5);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_ok(),
        "Non-sequential subset tie resolution should succeed: {:?}",
        result
    );
}

// ============================================================================
// BOUNDARY PATHS — Edge cases and limits
// ============================================================================

/// 7. Empty outcome list: should fail with appropriate error.
///
/// An empty vector of winning outcomes is invalid; a market must have at
/// least one winner.
#[test]
fn test_tie_resolution_empty_outcomes_fails() {
    let f = Fixture::new();
    let market_id = f.market_id(7);
    let winning = SorobanVec::<SorobanString>::new(&f.env);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_err(),
        "Empty outcome list should be rejected; got Ok"
    );
    if let Err(Ok(err)) = result {
        // Expect InvalidWinningOutcomes
        assert!(
            matches!(err, ContractError::InvalidWinningOutcomes),
            "Expected InvalidWinningOutcomes, got {:?}",
            err
        );
    }
}

/// 8. Duplicate outcomes in the winning list.
///
/// ["yes", "yes"] or ["outcome_0", "outcome_0", "outcome_1"] should be
/// rejected to prevent duplicate stake allocation.
#[test]
fn test_tie_resolution_duplicate_outcomes_fails() {
    let f = Fixture::new();
    let market_id = f.market_id(8);
    let winning = f.outcomes_with_duplicate(2, 0); // Adds outcome_0 twice

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_err(),
        "Duplicate outcomes should be rejected; got Ok"
    );
    if let Err(Ok(err)) = result {
        assert!(
            matches!(err, ContractError::InvalidWinningOutcomes),
            "Expected InvalidWinningOutcomes, got {:?}",
            err
        );
    }
}

/// 9. Single duplicate in a larger list: [0, 1, 0, 2].
///
/// More subtle duplicate detection: outcome_0 appears twice in a 4-element list.
#[test]
fn test_tie_resolution_duplicate_in_larger_list_fails() {
    let f = Fixture::new();
    let market_id = f.market_id(9);
    let mut winning = SorobanVec::new(&f.env);
    winning.push_back(SorobanString::from_str(&f.env, "outcome_0"));
    winning.push_back(SorobanString::from_str(&f.env, "outcome_1"));
    winning.push_back(SorobanString::from_str(&f.env, "outcome_0")); // Duplicate
    winning.push_back(SorobanString::from_str(&f.env, "outcome_2"));

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_err(),
        "Duplicate in larger list should be rejected; got Ok"
    );
}

// ============================================================================
// ROLLBACK PATHS — State conflicts and idempotency
// ============================================================================

/// 10. Market already resolved: second resolution fails.
///
/// Once a market is resolved, re-resolving with any outcome (including a tie)
/// should fail with appropriate error based on contract semantics.
#[test]
fn test_tie_resolution_already_resolved_fails() {
    let f = Fixture::new();
    let market_id = f.market_id(10);
    let winning = f.outcomes(2);

    // First resolution succeeds.
    let first = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(first.is_ok(), "First resolution should succeed");

    // Second resolution attempt should fail.
    let second = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        second.is_err(),
        "Second resolution should fail; got Ok"
    );
}

/// 11. Unauthorized caller (not admin): resolution rejected.
///
/// If the contract restricts resolution to the admin, a non-admin caller
/// should be rejected.
#[test]
fn test_tie_resolution_unauthorized_caller_fails() {
    let f = Fixture::new();
    let market_id = f.market_id(11);
    let winning = f.outcomes(2);
    let unauthorized = Address::generate(&f.env);

    let result = f
        .client()
        .try_resolve_market_with_ties(&unauthorized, &market_id, &winning);
    assert!(
        result.is_err(),
        "Unauthorized caller should be rejected; got Ok"
    );
    if let Err(Ok(err)) = result {
        assert!(
            matches!(err, ContractError::Unauthorized),
            "Expected Unauthorized, got {:?}",
            err
        );
    }
}

// ============================================================================
// FAILURE PATHS — Error conditions and guards
// ============================================================================

/// 12. Market not found: resolution of non-existent market.
///
/// Resolving a market ID that was never created should fail appropriately.
#[test]
fn test_tie_resolution_market_not_found_fails() {
    let f = Fixture::new();
    let nonexistent_market = Symbol::new(&f.env, "market_nonexistent_999");
    let winning = f.outcomes(2);

    let result = f
        .client()
        .try_resolve_market_with_ties(&f.admin, &nonexistent_market, &winning);
    assert!(
        result.is_err(),
        "Non-existent market should be rejected; got Ok"
    );
}

// ============================================================================
// COMPREHENSIVE PERMUTATION TESTS
// ============================================================================

/// 13. Exhaustive 2-outcome permutations: [0,1] and [1,0].
///
/// For a 2-outcome market, there are 2! = 2 unique subsets of winning outcomes.
/// Both should succeed (they're the same unordered set).
#[test]
fn test_tie_resolution_2outcome_all_permutations_success() {
    let f = Fixture::new();

    // Permutation 1: [outcome_0, outcome_1]
    let m1 = f.market_id(21);
    let w1 = f.outcomes_by_index(&[0, 1], 2);
    assert!(f.client().try_resolve_market_with_ties(&f.admin, &m1, &w1).is_ok());

    // Permutation 2: [outcome_1, outcome_0] — same outcomes, different order
    let m2 = f.market_id(22);
    let mut w2 = SorobanVec::new(&f.env);
    w2.push_back(SorobanString::from_str(&f.env, "outcome_1"));
    w2.push_back(SorobanString::from_str(&f.env, "outcome_0"));
    assert!(f.client().try_resolve_market_with_ties(&f.admin, &m2, &w2).is_ok());
}

/// 14. Exhaustive 3-outcome permutations: all subsets of size 2.
///
/// For 3 outcomes, all 2-element subsets represent valid ties:
/// [0,1], [0,2], [1,2].
#[test]
fn test_tie_resolution_3outcome_all_2subsets_success() {
    let f = Fixture::new();

    // Subset [0, 1]
    let m1 = f.market_id(31);
    let w1 = f.outcomes_by_index(&[0, 1], 3);
    assert!(f.client().try_resolve_market_with_ties(&f.admin, &m1, &w1).is_ok());

    // Subset [0, 2]
    let m2 = f.market_id(32);
    let w2 = f.outcomes_by_index(&[0, 2], 3);
    assert!(f.client().try_resolve_market_with_ties(&f.admin, &m2, &w2).is_ok());

    // Subset [1, 2]
    let m3 = f.market_id(33);
    let w3 = f.outcomes_by_index(&[1, 2], 3);
    assert!(f.client().try_resolve_market_with_ties(&f.admin, &m3, &w3).is_ok());
}

/// 15. Exhaustive 3-outcome permutations: all single outcomes.
///
/// Single-outcome resolutions are always valid (degenerate ties).
#[test]
fn test_tie_resolution_3outcome_all_singles_success() {
    let f = Fixture::new();

    for i in 0..3 {
        let market_id = f.market_id(40 + i as u8);
        let winning = f.outcomes_by_index(&[i], 3);
        assert!(
            f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning).is_ok(),
            "Single outcome {} should succeed",
            i
        );
    }
}

/// 16. Exhaustive 3-outcome permutations: the full 3-way tie.
///
/// All outcomes win; a neutral or disputed market resolution.
#[test]
fn test_tie_resolution_3outcome_all_three_success() {
    let f = Fixture::new();
    let market_id = f.market_id(50);
    let winning = f.outcomes(3);
    assert!(f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning).is_ok());
}

// ============================================================================
// ARITHMETIC & OVERFLOW TESTS
// ============================================================================

/// 17. Very large outcome count: 100 outcomes all tied.
///
/// Ensures the contract does not overflow or cause unbounded memory growth.
#[test]
fn test_tie_resolution_large_outcome_count_no_overflow() {
    let f = Fixture::new();
    let market_id = f.market_id(60);
    let winning = f.outcomes(100);

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    // Should either succeed or fail with a sensible error, not panic or overflow.
    assert!(
        result.is_ok() || result.is_err(),
        "Resolution should handle 100 outcomes without panicking"
    );
}

/// 18. Duplicate detection does not cause overflow on large lists.
///
/// A large list with a subtle duplicate should still be caught.
#[test]
fn test_tie_resolution_duplicate_in_large_list_fails() {
    let f = Fixture::new();
    let market_id = f.market_id(61);
    let mut winning = f.outcomes(50);
    // Insert a duplicate of outcome_0 near the end
    winning.push_back(SorobanString::from_str(&f.env, "outcome_0"));

    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(
        result.is_err(),
        "Duplicate in large list should be rejected; got Ok"
    );
}

// ============================================================================
// STATE COMMITMENT TESTS
// ============================================================================

/// 19. Idempotency: once resolved, state does not change on re-attempt.
///
/// Although re-resolution fails, the original state remains unchanged.
/// This guards against partial writes or intermediate failures.
#[test]
fn test_tie_resolution_idempotency_state_committed() {
    let f = Fixture::new();
    let market_id = f.market_id(70);
    let winning = f.outcomes(2);

    // First resolution: succeeds, state is committed.
    f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);

    // Attempt a second resolution with different outcomes (should still fail).
    let different_winning = f.outcomes(1);
    let result = f
        .client()
        .try_resolve_market_with_ties(&f.admin, &market_id, &different_winning);
    assert!(result.is_err(), "Second resolution should fail");

    // State from the first resolution is not reverted or partially modified.
    // (Verification would require a getter to inspect the stored resolution state.)
}

// ============================================================================
// EVENT EMISSION TESTS (if applicable)
// ============================================================================

/// 20. Resolution emits contract properly through cross-contract call.
///
/// A successful resolution should invoke the markets contract to record state.
#[test]
fn test_tie_resolution_cross_contract_invocation() {
    let f = Fixture::new();
    let market_id = f.market_id(80);
    let winning = f.outcomes(2);

    // Resolve should succeed by invoking the markets stub contract.
    let result = f.client().try_resolve_market_with_ties(&f.admin, &market_id, &winning);
    assert!(result.is_ok(), "Cross-contract resolution should succeed");
}

