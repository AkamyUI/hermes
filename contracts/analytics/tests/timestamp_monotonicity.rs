#![cfg(test)]

//! Tests for timestamp monotonicity validation in the Analytics contract.
//!
//! # Design
//!
//! Timestamp monotonicity is a critical invariant: each new data point's
//! timestamp must be >= the most recent recorded timestamp in that metric stream.
//! This ensures that the time-series data is always properly ordered.
//!
//! The monotonicity check happens **before any storage write**, making it atomic:
//! if a timestamp violation is detected, the stream state remains unchanged and
//! the error is returned with no side effects.
//!
//! # Test coverage
//!
//! - **Success paths**: incrementing, equal, and large-gap timestamps
//! - **Boundary cases**: exact equality (boundary between allowed and rejected)
//! - **Failure cases**: decreasing timestamps, skipped values
//! - **Global metrics**: record_metric_at monotonicity
//! - **Market metrics**: record_market_metric_at monotonicity
//! - **State isolation**: violations don't affect other metrics or markets

use analytics::{
    Analytics, AnalyticsClient, ContractError, DataPoint, MetricSummary, TimeWindow,
};
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Ledger},
    vec, Address, Env, Vec,
};

fn setup_env<'a>() -> (Env, AnalyticsClient<'a>, Address) {
    let env = Env::default();
    let contract_id = env.register(Analytics, ());
    let client = AnalyticsClient::new(&env, &contract_id);
    let admin = Address::generate(&env);

    env.mock_all_auths();
    client.initialize(&admin);

    (env, client, admin)
}

// ===========================================================================
// Global Metrics Monotonicity Tests
// ===========================================================================

/// Global metric: Successfully record timestamps in strictly increasing order.
#[test]
fn test_global_metric_strictly_increasing_timestamps() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("price");

    // Record at t=100, then t=200, then t=300
    assert_eq!(client.record_metric_at(&metric, &10, &100), 10);
    assert_eq!(client.record_metric_at(&metric, &20, &200), 20);
    assert_eq!(client.record_metric_at(&metric, &30, &300), 30);

    let points = client.get_data_points(&metric, &0, &400, &0);
    assert_eq!(points.len(), 3);
    assert_eq!(points.get(0).unwrap().timestamp, 100);
    assert_eq!(points.get(1).unwrap().timestamp, 200);
    assert_eq!(points.get(2).unwrap().timestamp, 300);
}

/// Global metric: Successfully record timestamps with equal consecutive values (boundary case).
#[test]
fn test_global_metric_equal_consecutive_timestamps() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("volume");

    // Record at t=100, then t=100 (equal, should succeed)
    assert_eq!(client.record_metric_at(&metric, &50, &100), 50);
    assert_eq!(client.record_metric_at(&metric, &60, &100), 60);

    // Record at t=200, then t=200 again
    assert_eq!(client.record_metric_at(&metric, &70, &200), 70);
    assert_eq!(client.record_metric_at(&metric, &80, &200), 80);

    let points = client.get_data_points(&metric, &0, &300, &0);
    assert_eq!(points.len(), 4);

    // All points should be recorded in insertion order
    assert_eq!(points.get(0).unwrap().value, 50);
    assert_eq!(points.get(1).unwrap().value, 60);
    assert_eq!(points.get(2).unwrap().value, 70);
    assert_eq!(points.get(3).unwrap().value, 80);
}

/// Global metric: Successfully record with large gaps between timestamps.
#[test]
fn test_global_metric_large_timestamp_gaps() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("gap_metric");

    // Record at t=1000, t=1_000_000, t=1_000_000_000
    assert_eq!(client.record_metric_at(&metric, &10, &1000), 10);
    assert_eq!(client.record_metric_at(&metric, &20, &1_000_000), 20);
    assert_eq!(client.record_metric_at(&metric, &30, &1_000_000_000), 30);

    let points = client.get_data_points(&metric, &0, &u64::MAX, &0);
    assert_eq!(points.len(), 3);
    assert_eq!(points.get(0).unwrap().timestamp, 1000);
    assert_eq!(points.get(1).unwrap().timestamp, 1_000_000);
    assert_eq!(points.get(2).unwrap().timestamp, 1_000_000_000);
}

/// Global metric: Reject timestamp strictly less than the latest recorded timestamp.
#[test]
fn test_global_metric_reject_decreasing_timestamp() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("decreasing");

    // Record at t=300
    assert_eq!(client.record_metric_at(&metric, &100, &300), 100);

    // Attempt to record at t=200 (less than 300) should fail with InvalidState
    assert_eq!(
        client.try_record_metric_at(&metric, &200, &200),
        Err(Ok(ContractError::InvalidState))
    );

    // Verify the stream was not modified: still only 1 point
    let summary = client.get_metric_summary(&metric);
    assert_eq!(summary.total_count, 1);
    assert_eq!(summary.latest_timestamp, 300);
}

/// Global metric: Reject timestamp one unit less than the latest (boundary).
#[test]
fn test_global_metric_reject_one_less_timestamp() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("boundary");

    // Record at t=100
    assert_eq!(client.record_metric_at(&metric, &10, &100), 10);

    // Attempt to record at t=99 (100 - 1) should fail
    assert_eq!(
        client.try_record_metric_at(&metric, &20, &99),
        Err(Ok(ContractError::InvalidState))
    );

    // Verify only 1 point was recorded
    let summary = client.get_metric_summary(&metric);
    assert_eq!(summary.total_count, 1);
}

/// Global metric: Accept timestamp exactly equal to the latest (boundary).
#[test]
fn test_global_metric_accept_equal_timestamp_boundary() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("equal_boundary");

    // Record at t=100
    assert_eq!(client.record_metric_at(&metric, &10, &100), 10);

    // Record at t=100 (equal) should succeed
    assert_eq!(client.record_metric_at(&metric, &20, &100), 20);

    let summary = client.get_metric_summary(&metric);
    assert_eq!(summary.total_count, 2);
    assert_eq!(summary.latest_timestamp, 100);
}

/// Global metric: Monotonicity is enforced per-metric (isolation).
#[test]
fn test_global_metric_monotonicity_isolation() {
    let (_env, client, _admin) = setup_env();
    let metric_a = symbol_short!("metric_a");
    let metric_b = symbol_short!("metric_b");

    // Record metric_a: t=100, t=200
    assert_eq!(client.record_metric_at(&metric_a, &10, &100), 10);
    assert_eq!(client.record_metric_at(&metric_a, &20, &200), 20);

    // Record metric_b: t=150, t=250
    assert_eq!(client.record_metric_at(&metric_b, &30, &150), 30);
    assert_eq!(client.record_metric_at(&metric_b, &40, &250), 40);

    // Attempt to record metric_a at t=50 (less than 200) should fail
    assert_eq!(
        client.try_record_metric_at(&metric_a, &50, &50),
        Err(Ok(ContractError::InvalidState))
    );

    // metric_b should still accept t=300 (later than 250)
    assert_eq!(client.record_metric_at(&metric_b, &50, &300), 50);

    let summary_a = client.get_metric_summary(&metric_a);
    let summary_b = client.get_metric_summary(&metric_b);

    assert_eq!(summary_a.total_count, 2);
    assert_eq!(summary_b.total_count, 3);
}

// ===========================================================================
// Market-Specific Metrics Monotonicity Tests
// ===========================================================================

/// Market metric: Successfully record timestamps in strictly increasing order.
#[test]
fn test_market_metric_strictly_increasing_timestamps() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market_a");
    let metric = symbol_short!("price");

    // Record at t=100, t=200, t=300
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &10, &100),
        10
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &20, &200),
        20
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &30, &300),
        30
    );

    let summary = client.get_market_metric_summary(&market, &metric);
    assert_eq!(summary.total_count, 3);
    assert_eq!(summary.latest_timestamp, 300);
}

/// Market metric: Successfully record with equal consecutive timestamps.
#[test]
fn test_market_metric_equal_consecutive_timestamps() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market_x");
    let metric = symbol_short!("volume");

    // Record at t=50, t=50, t=100, t=100
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &100, &50),
        100
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &110, &50),
        110
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &200, &100),
        200
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &210, &100),
        210
    );

    let summary = client.get_market_metric_summary(&market, &metric);
    assert_eq!(summary.total_count, 4);
    assert_eq!(summary.latest_timestamp, 100);
}

/// Market metric: Reject decreasing timestamps.
#[test]
fn test_market_metric_reject_decreasing_timestamp() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market_dec");
    let metric = symbol_short!("price");

    // Record at t=500
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &100, &500),
        100
    );

    // Attempt to record at t=400 (less than 500) should fail
    assert_eq!(
        client.try_record_market_metric_at(&market, &metric, &200, &400),
        Err(Ok(ContractError::InvalidState))
    );

    let summary = client.get_market_metric_summary(&market, &metric);
    assert_eq!(summary.total_count, 1);
    assert_eq!(summary.latest_timestamp, 500);
}

/// Market metric: Reject timestamp exactly one unit less than latest (boundary).
#[test]
fn test_market_metric_reject_one_less_timestamp_boundary() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market_bound");
    let metric = symbol_short!("metric");

    // Record at t=1000
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &50, &1000),
        50
    );

    // Attempt to record at t=999 (1000 - 1) should fail
    assert_eq!(
        client.try_record_market_metric_at(&market, &metric, &60, &999),
        Err(Ok(ContractError::InvalidState))
    );

    let summary = client.get_market_metric_summary(&market, &metric);
    assert_eq!(summary.total_count, 1);
}

/// Market metric: Accept timestamp exactly equal to latest (boundary).
#[test]
fn test_market_metric_accept_equal_timestamp_boundary() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market_eq");
    let metric = symbol_short!("metric_eq");

    // Record at t=500
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &10, &500),
        10
    );

    // Record at t=500 (equal) should succeed
    assert_eq!(
        client.record_market_metric_at(&market, &metric, &20, &500),
        20
    );

    let summary = client.get_market_metric_summary(&market, &metric);
    assert_eq!(summary.total_count, 2);
    assert_eq!(summary.latest_timestamp, 500);
}

/// Market metric: Monotonicity is enforced per (market, metric) pair.
#[test]
fn test_market_metric_monotonicity_isolation() {
    let (_env, client, _admin) = setup_env();
    let market_a = symbol_short!("market_a");
    let market_b = symbol_short!("market_b");
    let metric = symbol_short!("metric");

    // Record (market_a, metric): t=100, t=200
    assert_eq!(
        client.record_market_metric_at(&market_a, &metric, &10, &100),
        10
    );
    assert_eq!(
        client.record_market_metric_at(&market_a, &metric, &20, &200),
        20
    );

    // Record (market_b, metric): t=150, t=250
    assert_eq!(
        client.record_market_metric_at(&market_b, &metric, &30, &150),
        30
    );
    assert_eq!(
        client.record_market_metric_at(&market_b, &metric, &40, &250),
        40
    );

    // Attempt to record (market_a, metric) at t=50 (less than 200) should fail
    assert_eq!(
        client.try_record_market_metric_at(&market_a, &metric, &50, &50),
        Err(Ok(ContractError::InvalidState))
    );

    // (market_b, metric) should still accept t=300
    assert_eq!(
        client.record_market_metric_at(&market_b, &metric, &50, &300),
        50
    );

    let summary_a = client.get_market_metric_summary(&market_a, &metric);
    let summary_b = client.get_market_metric_summary(&market_b, &metric);

    assert_eq!(summary_a.total_count, 2);
    assert_eq!(summary_b.total_count, 3);
}

/// Market metric: Different metrics in the same market are independent.
#[test]
fn test_market_different_metrics_independent() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market");
    let metric_1 = symbol_short!("metric_1");
    let metric_2 = symbol_short!("metric_2");

    // Record metric_1: t=100, t=200
    assert_eq!(
        client.record_market_metric_at(&market, &metric_1, &10, &100),
        10
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric_1, &20, &200),
        20
    );

    // Record metric_2: t=150, t=250
    assert_eq!(
        client.record_market_metric_at(&market, &metric_2, &30, &150),
        30
    );
    assert_eq!(
        client.record_market_metric_at(&market, &metric_2, &40, &250),
        40
    );

    // Attempt metric_1 at t=50 (less than 200) should fail
    assert_eq!(
        client.try_record_market_metric_at(&market, &metric_1, &50, &50),
        Err(Ok(ContractError::InvalidState))
    );

    // metric_2 should still accept t=300
    assert_eq!(
        client.record_market_metric_at(&market, &metric_2, &50, &300),
        50
    );

    let summary_m1 = client.get_market_metric_summary(&market, &metric_1);
    let summary_m2 = client.get_market_metric_summary(&market, &metric_2);

    assert_eq!(summary_m1.total_count, 2);
    assert_eq!(summary_m2.total_count, 3);
}

// ===========================================================================
// Cross-Global-and-Market Isolation Tests
// ===========================================================================

/// Global and market metrics with the same name are independent.
#[test]
fn test_global_and_market_metrics_independent() {
    let (_env, client, _admin) = setup_env();
    let market = symbol_short!("market");
    let shared_name = symbol_short!("shared");

    // Record global metric at t=100, t=200
    assert_eq!(client.record_metric_at(&shared_name, &10, &100), 10);
    assert_eq!(client.record_metric_at(&shared_name, &20, &200), 20);

    // Record market metric at t=150, t=250
    assert_eq!(
        client.record_market_metric_at(&market, &shared_name, &30, &150),
        30
    );
    assert_eq!(
        client.record_market_metric_at(&market, &shared_name, &40, &250),
        40
    );

    // Attempt to record global at t=50 (less than 200) should fail
    assert_eq!(
        client.try_record_metric_at(&shared_name, &50, &50),
        Err(Ok(ContractError::InvalidState))
    );

    // Market metric should still accept t=300
    assert_eq!(
        client.record_market_metric_at(&market, &shared_name, &50, &300),
        50
    );

    let global_summary = client.get_metric_summary(&shared_name);
    let market_summary = client.get_market_metric_summary(&market, &shared_name);

    assert_eq!(global_summary.total_count, 2);
    assert_eq!(market_summary.total_count, 3);
}

// ===========================================================================
// Interaction with Other Validations and Constraints
// ===========================================================================

/// Monotonicity check occurs before capacity check (monotonicity is first line of defense).
#[test]
fn test_monotonicity_checked_before_capacity() {
    let (env, client, _admin) = setup_env();
    let metric = symbol_short!("full_metric");

    // Set a small capacity (3 points)
    client.set_capacity(&Address::generate(&env), &3);

    // Fill to capacity: t=100, t=200, t=300
    assert_eq!(client.record_metric_at(&metric, &10, &100), 10);
    assert_eq!(client.record_metric_at(&metric, &20, &200), 20);
    assert_eq!(client.record_metric_at(&metric, &30, &300), 30);

    // Attempt to record at t=50 (violates monotonicity, not capacity)
    // Should fail with InvalidState, not StoreFull
    assert_eq!(
        client.try_record_metric_at(&metric, &40, &50),
        Err(Ok(ContractError::InvalidState))
    );

    // Verify capacity is still exactly 3
    let summary = client.get_metric_summary(&metric);
    assert_eq!(summary.total_count, 3);
}

/// Monotonicity violation doesn't prevent recording to other metrics.
#[test]
fn test_monotonicity_violation_isolation_from_other_metrics() {
    let (_env, client, _admin) = setup_env();
    let metric_x = symbol_short!("metric_x");
    let metric_y = symbol_short!("metric_y");

    // Record metric_x: t=100
    assert_eq!(client.record_metric_at(&metric_x, &10, &100), 10);

    // Record metric_y: t=200
    assert_eq!(client.record_metric_at(&metric_y, &20, &200), 20);

    // Attempt to record metric_x at t=50 (monotonicity violation)
    assert_eq!(
        client.try_record_metric_at(&metric_x, &30, &50),
        Err(Ok(ContractError::InvalidState))
    );

    // metric_y should still be recordable
    assert_eq!(client.record_metric_at(&metric_y, &40, &150), 40);

    let summary_x = client.get_metric_summary(&metric_x);
    let summary_y = client.get_metric_summary(&metric_y);

    assert_eq!(summary_x.total_count, 1);
    assert_eq!(summary_y.total_count, 2);
}

/// Timestamp monotonicity works with zero-value timestamps.
#[test]
fn test_monotonicity_with_zero_timestamps() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("zero_metric");

    // Record at t=0
    assert_eq!(client.record_metric_at(&metric, &10, &0), 10);

    // Record at t=0 (equal, allowed)
    assert_eq!(client.record_metric_at(&metric, &20, &0), 20);

    // Record at t=1 (after 0)
    assert_eq!(client.record_metric_at(&metric, &30, &1), 30);

    // Reject t=0 (less than 1)
    assert_eq!(
        client.try_record_metric_at(&metric, &40, &0),
        Err(Ok(ContractError::InvalidState))
    );

    let summary = client.get_metric_summary(&metric);
    assert_eq!(summary.total_count, 3);
}

/// Timestamp monotonicity works with maximum u64 timestamps.
#[test]
fn test_monotonicity_with_max_timestamps() {
    let (_env, client, _admin) = setup_env();
    let metric = symbol_short!("max_metric");

    let max_ts = u64::MAX;
    let near_max_ts = u64::MAX - 1;

    // Record at u64::MAX - 1
    assert_eq!(client.record_metric_at(&metric, &10, &near_max_ts), 10);

    // Record at u64::MAX (allowed, greater than near_max)
    assert_eq!(client.record_metric_at(&metric, &20, &max_ts), 20);

    // Record at u64::MAX again (allowed, equal)
    assert_eq!(client.record_metric_at(&metric, &30, &max_ts), 30);

    // Reject any timestamp less than u64::MAX
    assert_eq!(
        client.try_record_metric_at(&metric, &40, &near_max_ts),
        Err(Ok(ContractError::InvalidState))
    );

    let summary = client.get_metric_summary(&metric);
    assert_eq!(summary.total_count, 3);
    assert_eq!(summary.latest_timestamp, max_ts);
}
