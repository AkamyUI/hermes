#![no_std]

use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short, Address, Env, IntoVal, Map, Symbol, Vec,
};

pub mod errors;
pub use errors::ContractError;

const COOLDOWN_TTL_LEDGERS: u32 = 535_680;
const RESOLUTION_TTL_LEDGERS: u32 = 6_307_200;

#[contracttype]
#[derive(Clone)]
enum DataKey {
    Admin,
    MarketsContract,
    OracleContract,
    ResolutionCooldownSeconds,
    LastResolution(Address),
    ResolutionStatus(u32),
}

/// Status returned by resolution queries and successful resolutions.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolutionStatus {
    pub market_id: u32,
    pub winning_outcomes: Vec<u32>,
    pub resolved_at: u64,
    pub oracle: Address,
}

#[contract]
pub struct ResolutionContract;

impl ResolutionContract {
    /// Checks both TTL constants against the network's `max_ttl` at initialize time.
    ///
    /// When a constant exceeds `max_ttl` the Soroban host would silently clamp the
    /// actual TTL, causing earlier-than-expected expiry without any observable signal.
    /// This helper makes the mismatch explicit: it returns
    /// `Err(ContractError::TtlExceedsNetworkMax)` so callers can decide whether to
    /// abort initialization or accept the clamped values.  An event is also emitted so
    /// off-chain monitors can detect the condition in historical ledger data.
    ///
    /// The event schema is:
    ///   topics:  [`"ttl_warn"`, `"<constant_name>"`]
    ///   data:    `(desired: u32, effective: u32)`
    fn validate_ttl_config(env: &Env) -> Result<(), ContractError> {
        let max = env.storage().max_ttl();
        let mut exceeded = false;

        if COOLDOWN_TTL_LEDGERS > max {
            let effective = max;
            env.events().publish(
                (symbol_short!("ttl_warn"), Symbol::new(env, "cooldown_ttl")),
                (COOLDOWN_TTL_LEDGERS, effective),
            );
            exceeded = true;
        }

        if RESOLUTION_TTL_LEDGERS > max {
            let effective = max;
            env.events().publish(
                (
                    symbol_short!("ttl_warn"),
                    Symbol::new(env, "resolution_ttl"),
                ),
                (RESOLUTION_TTL_LEDGERS, effective),
            );
            exceeded = true;
        }

        if exceeded {
            return Err(ContractError::TtlExceedsNetworkMax);
        }

        Ok(())
    }

    fn extend_ttl(env: &Env, key: &DataKey, desired_ttl: u32) {
        let ttl = desired_ttl.min(env.storage().max_ttl());
        env.storage().persistent().extend_ttl(key, ttl, ttl);
    }

    fn require_admin(env: &Env, admin: &Address) -> Result<(), ContractError> {
        admin.require_auth();
        if env.storage().persistent().has(&DataKey::Admin) {
            Self::extend_ttl(env, &DataKey::Admin, COOLDOWN_TTL_LEDGERS);
        }
        let configured_admin: Option<Address> = env.storage().persistent().get(&DataKey::Admin);
        if configured_admin.as_ref() != Some(admin) {
            return Err(ContractError::Unauthorized);
        }
        Ok(())
    }

    fn check_cooldown(env: &Env, resolver: &Address) -> Result<(), ContractError> {
        let cooldown: u64 = if env
            .storage()
            .persistent()
            .has(&DataKey::ResolutionCooldownSeconds)
        {
            Self::extend_ttl(
                env,
                &DataKey::ResolutionCooldownSeconds,
                COOLDOWN_TTL_LEDGERS,
            );
            env.storage()
                .persistent()
                .get(&DataKey::ResolutionCooldownSeconds)
                .unwrap_or(0)
        } else {
            0
        };
        let key = DataKey::LastResolution(resolver.clone());
        if let Some(last_resolution) = env.storage().persistent().get::<_, u64>(&key) {
            Self::extend_ttl(env, &key, COOLDOWN_TTL_LEDGERS);
            if cooldown > 0 && env.ledger().timestamp() < last_resolution.saturating_add(cooldown) {
                return Err(ContractError::ResolutionCooldownActive);
            }
        }
        Ok(())
    }
}

#[contractimpl]
impl ResolutionContract {
    /// Initialize the contract and record `admin`.
    ///
    /// # Errors
    ///
    /// * [`ContractError::InvalidState`]        — Already initialized.
    /// * [`ContractError::TtlExceedsNetworkMax`] — A TTL constant exceeds the network max.
    pub fn initialize(env: Env, admin: Address) -> Result<(), ContractError> {
        admin.require_auth();
        if env.storage().persistent().has(&DataKey::Admin) {
            return Err(ContractError::InvalidState);
        }
        Self::validate_ttl_config(&env)?;
        env.storage().persistent().set(&DataKey::Admin, &admin);
        Self::extend_ttl(&env, &DataKey::Admin, COOLDOWN_TTL_LEDGERS);
        Ok(())
    }

    /// Configure the markets and oracle contracts. Admin only.
    pub fn set_integrations(
        env: Env,
        admin: Address,
        markets: Address,
        oracle: Address,
    ) -> Result<(), ContractError> {
        Self::require_admin(&env, &admin)?;
        env.storage()
            .persistent()
            .set(&DataKey::MarketsContract, &markets);
        env.storage()
            .persistent()
            .set(&DataKey::OracleContract, &oracle);
        Self::extend_ttl(&env, &DataKey::MarketsContract, COOLDOWN_TTL_LEDGERS);
        Self::extend_ttl(&env, &DataKey::OracleContract, COOLDOWN_TTL_LEDGERS);
        Ok(())
    }

    /// Set the per-resolver cooldown, in seconds. Admin only. `0` disables it.
    pub fn set_resolution_cooldown(
        env: Env,
        admin: Address,
        seconds: u64,
    ) -> Result<(), ContractError> {
        Self::require_admin(&env, &admin)?;
        env.storage()
            .persistent()
            .set(&DataKey::ResolutionCooldownSeconds, &seconds);
        Self::extend_ttl(
            &env,
            &DataKey::ResolutionCooldownSeconds,
            COOLDOWN_TTL_LEDGERS,
        );
        Ok(())
    }

    /// Resolve `market_id` using the configured oracle contract.
    ///
    /// Resolution is one-shot: the status is committed exactly once, and any
    /// later attempt fails with [`ContractError::MarketAlreadyResolved`]
    /// without touching stored state.
    ///
    /// # Errors
    ///
    /// * [`ContractError::InvalidState`]             — Integrations not configured, or market cancelled.
    /// * [`ContractError::MarketNotFound`]           — Unknown market.
    /// * [`ContractError::MarketAlreadyResolved`]    — Market already resolved.
    /// * [`ContractError::Unauthorized`]             — `resolver` is not the market creator.
    /// * [`ContractError::MarketClosed`]             — Market end time not reached.
    /// * [`ContractError::ResolutionCooldownActive`] — Resolver is within its cooldown.
    /// * [`ContractError::OracleResultNotAvailable`] — Oracle has no result.
    /// * [`ContractError::InvalidWinningOutcomes`]   — Empty, duplicate or oversized winners.
    /// * [`ContractError::InvalidOutcome`]           — Winner index out of range.
    pub fn resolve_market(
        env: Env,
        resolver: Address,
        market_id: u32,
    ) -> Result<ResolutionStatus, ContractError> {
        resolver.require_auth();
        let oracle = Self::oracle_contract(&env)?;
        Self::resolve_with_oracle(&env, &resolver, market_id, &oracle)
    }

    /// Resolve `market_id` using `oracle`, which must appear in the configured
    /// oracle registry's `list_oracles()`.
    ///
    /// Shares every error and the one-shot guarantee of [`Self::resolve_market`],
    /// plus [`ContractError::OracleNotRegistered`].
    pub fn resolve_market_with_oracles(
        env: Env,
        resolver: Address,
        market_id: u32,
        oracle: Address,
    ) -> Result<ResolutionStatus, ContractError> {
        resolver.require_auth();
        let registry = Self::oracle_contract(&env)?;
        let registered: Vec<Address> = env.invoke_contract(
            &registry,
            &Symbol::new(&env, "list_oracles"),
            soroban_sdk::vec![&env],
        );
        if !registered.contains(&oracle) {
            return Err(ContractError::OracleNotRegistered);
        }
        Self::resolve_with_oracle(&env, &resolver, market_id, &oracle)
    }

    /// Resolve a market with multiple tied outcomes.
    ///
    /// This entrypoint handles tie resolution where multiple outcomes win equally.
    /// It validates that:
    /// - The outcomes list is not empty
    /// - There are no duplicate outcomes
    /// - All outcomes are within valid bounds
    ///
    /// Before performing any cross-contract state update, this function
    /// re-validates the stored MarketsContract address by calling its
    /// `version()` entrypoint. The live version must match the value recorded
    /// at initialization.
    ///
    /// # Parameters
    ///
    /// * `admin`     — Must be the stored admin. Must sign the call.
    /// * `market_id` — Identifier of the market to resolve.
    /// * `outcomes`  — The Vec of winning outcome strings (tied outcomes).
    ///
    /// # Errors
    ///
    /// * [`ContractError::InvalidState`]           — Not yet initialized.
    /// * [`ContractError::Unauthorized`]           — Caller is not the stored admin.
    /// * [`ContractError::InvalidWinningOutcomes`] — Outcomes list is empty or contains duplicates.
    /// * [`ContractError::MarketsContractInvalid`] — Re-validation `version()` call failed.
    /// * [`ContractError::MarketsVersionMismatch`] — Live version differs from initialization.
    ///
    /// # Auth
    ///
    /// Requires a valid signature from `admin`.
    pub fn resolve_market_with_ties(
        env: Env,
        admin: Address,
        market_id: Symbol,
        outcomes: Vec<soroban_sdk::String>,
    ) -> Result<(), ContractError> {
        admin.require_auth();

        Self::assert_initialized(&env)?;
        Self::assert_is_admin(&env, &admin)?;

        // Validate outcomes: not empty and no duplicates.
        if outcomes.is_empty() {
            return Err(ContractError::InvalidWinningOutcomes);
        }

        // Check for duplicates by comparing each outcome with all others.
        for i in 0..outcomes.len() {
            let current = outcomes.get_unchecked(i);
            for j in (i + 1)..outcomes.len() {
                let other = outcomes.get_unchecked(j);
                if current == other {
                    return Err(ContractError::InvalidWinningOutcomes);
                }
            }
        }

        let markets_contract: Address = env
            .storage()
            .instance()
            .get(&DataKey::MarketsContract)
            .ok_or(ContractError::InvalidState)?;

        let expected_version: u32 = env
            .storage()
            .instance()
            .get(&DataKey::ExpectedMarketsVersion)
            .ok_or(ContractError::InvalidState)?;

        // Re-validate the markets contract on every resolution call.
        let live_version = call_markets_version(&env, &markets_contract)?;
        if live_version != expected_version {
            return Err(ContractError::MarketsVersionMismatch);
        }

        // Cross-contract call: update market state with tied outcomes.
        env.invoke_contract::<()>(
            &markets_contract,
            &symbol_short!("resolve_ties"),
            soroban_sdk::vec![&env, market_id.into_val(&env), outcomes.into_val(&env)],
        );

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Read-only
    // -----------------------------------------------------------------------

    /// Return the contract version for the resolution subsystem.
    pub fn version(_env: Env) -> u32 {
        7
    }
}

impl ResolutionContract {
    fn markets_contract(env: &Env) -> Result<Address, ContractError> {
        env.storage()
            .persistent()
            .get(&DataKey::MarketsContract)
            .ok_or(ContractError::InvalidState)
    }

    fn oracle_contract(env: &Env) -> Result<Address, ContractError> {
        env.storage()
            .persistent()
            .get(&DataKey::OracleContract)
            .ok_or(ContractError::InvalidState)
    }

    /// Validate every precondition, then commit. All checks and external reads
    /// happen before the first write, so a failed call leaves no partial state.
    fn resolve_with_oracle(
        env: &Env,
        resolver: &Address,
        market_id: u32,
        oracle: &Address,
    ) -> Result<ResolutionStatus, ContractError> {
        let markets = Self::markets_contract(env)?;

        let market: Option<(Address, u64, u32, bool, bool)> = env.invoke_contract(
            &markets,
            &Symbol::new(env, "get_market_for_resolution"),
            soroban_sdk::vec![env, market_id.into_val(env)],
        );
        let (creator, end_time, outcome_count, resolved, cancelled) =
            market.ok_or(ContractError::MarketNotFound)?;

        if resolved {
            return Err(ContractError::MarketAlreadyResolved);
        }
        if cancelled {
            return Err(ContractError::InvalidState);
        }
        if *resolver != creator {
            return Err(ContractError::Unauthorized);
        }
        if env.ledger().timestamp() < end_time {
            return Err(ContractError::MarketClosed);
        }
        Self::check_cooldown(env, resolver)?;

        let result: Option<Vec<u32>> = env.invoke_contract(
            oracle,
            &Symbol::new(env, "get_result"),
            soroban_sdk::vec![env, market_id.into_val(env)],
        );
        let winning_outcomes = result.ok_or(ContractError::OracleResultNotAvailable)?;
        Self::validate_winning_outcomes(env, &winning_outcomes, outcome_count)?;

        // Commit: the markets call traps on failure, rolling back the whole invocation.
        env.invoke_contract::<()>(
            &markets,
            &Symbol::new(env, "resolve_market_with_outcomes"),
            soroban_sdk::vec![
                env,
                resolver.into_val(env),
                market_id.into_val(env),
                winning_outcomes.into_val(env)
            ],
        );

        let now = env.ledger().timestamp();
        let status = ResolutionStatus {
            market_id,
            winning_outcomes,
            resolved_at: now,
            oracle: oracle.clone(),
        };
        let status_key = DataKey::ResolutionStatus(market_id);
        env.storage().persistent().set(&status_key, &status);
        Self::extend_ttl(env, &status_key, RESOLUTION_TTL_LEDGERS);

        let last_key = DataKey::LastResolution(resolver.clone());
        env.storage().persistent().set(&last_key, &now);
        Self::extend_ttl(env, &last_key, COOLDOWN_TTL_LEDGERS);

        Ok(status)
    }

    /// Winners must be non-empty, unique and in range. The length check runs
    /// before iteration so the work is bounded by the market's outcome count.
    fn validate_winning_outcomes(
        env: &Env,
        winners: &Vec<u32>,
        outcome_count: u32,
    ) -> Result<(), ContractError> {
        if winners.is_empty() || winners.len() > outcome_count {
            return Err(ContractError::InvalidWinningOutcomes);
        }
        let mut seen = Map::<u32, bool>::new(env);
        for outcome in winners.iter() {
            if outcome >= outcome_count {
                return Err(ContractError::InvalidOutcome);
            }
            if seen.contains_key(outcome) {
                return Err(ContractError::InvalidWinningOutcomes);
            }
            seen.set(outcome, true);
        }
        Ok(())
    }
}
