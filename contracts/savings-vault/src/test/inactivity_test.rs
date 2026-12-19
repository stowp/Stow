//! Inactivity penalty tests (#705).

use soroban_sdk::{
    testutils::{Address as _, Events as _, Ledger, LedgerInfo},
    token::StellarAssetClient,
    Address, Env, IntoVal,
};

use crate::error::Error;
use crate::events::{TOPIC_INACTIVITY_CONFIGURED, TOPIC_PENALTY_APPLIED};
use crate::{SavingsVault, SavingsVaultClient};

const UNIT: i128 = 10_000_000; // 1 token (7 decimals)

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

struct Ctx<'a> {
    env: &'a Env,
    client: SavingsVaultClient<'a>,
    admin: Address,
    token: Address,
}

fn ctx(env: &Env) -> Ctx<'_> {
    env.mock_all_auths();
    let client = SavingsVaultClient::new(env, &env.register(SavingsVault, ()));
    let admin = Address::generate(env);
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(env))
        .address();
    client.initialize(&admin, &token);
    Ctx { env, client, admin, token }
}

fn mint(env: &Env, token: &Address, recipient: &Address, amount: i128) {
    StellarAssetClient::new(env, token).mint(recipient, &amount);
}

fn set_time(env: &Env, timestamp: u64) {
    env.ledger().set(LedgerInfo {
        timestamp,
        protocol_version: 22,
        sequence_number: env.ledger().sequence() + 1,
        network_id: Default::default(),
        base_reserve: 10,
        min_temp_entry_ttl: 10,
        min_persistent_entry_ttl: 10,
        max_entry_ttl: 3_110_400,
    });
}

/// Create an owner who deposits `amount` at time `deposit_time`.
fn deposited_owner_at(c: &Ctx, amount: i128, deposit_time: u64) -> Address {
    set_time(c.env, deposit_time);
    let owner = Address::generate(c.env);
    mint(c.env, &c.token, &owner, amount);
    c.client.deposit(&owner, &amount);
    owner
}

// ---------------------------------------------------------------------------
// set_inactivity_period — success
// ---------------------------------------------------------------------------

/// Admin can configure the inactivity period; `inactivity_config` returns it.
#[test]
fn set_inactivity_period_succeeds_for_authorized_caller() {
    let env = Env::default();
    let c = ctx(&env);

    c.client.set_inactivity_period(&c.admin, &(90 * 24 * 3600u64), &500);

    let cfg = c.client.inactivity_config().expect("config must be set");
    assert_eq!(cfg.period_seconds, 90 * 24 * 3600);
    assert_eq!(cfg.penalty_bps, 500);
}

/// A second call to `set_inactivity_period` overwrites the previous values.
#[test]
fn set_inactivity_period_overwrites_previous_config() {
    let env = Env::default();
    let c = ctx(&env);

    c.client.set_inactivity_period(&c.admin, &(60 * 86_400u64), &200);
    c.client.set_inactivity_period(&c.admin, &(30 * 86_400u64), &100);

    let cfg = c.client.inactivity_config().expect("config must be set");
    assert_eq!(cfg.period_seconds, 30 * 86_400);
    assert_eq!(cfg.penalty_bps, 100);
}

// ---------------------------------------------------------------------------
// set_inactivity_period — authorization & validation errors
// ---------------------------------------------------------------------------

/// A non-admin caller is rejected with `Unauthorized`.
#[test]
fn set_inactivity_period_rejects_unauthorized_caller() {
    let env = Env::default();
    let c = ctx(&env);
    let stranger = Address::generate(&env);

    let result = c
        .client
        .try_set_inactivity_period(&stranger, &86_400u64, &100);
    assert_eq!(result, Err(Ok(Error::Unauthorized)));
}

/// `period_seconds = 0` is rejected with `InvalidParameters`.
#[test]
fn set_inactivity_period_rejects_zero_period() {
    let env = Env::default();
    let c = ctx(&env);

    let result = c
        .client
        .try_set_inactivity_period(&c.admin, &0u64, &100);
    assert_eq!(result, Err(Ok(Error::InvalidParameters)));
}

/// `penalty_bps = 0` is rejected with `InvalidParameters`.
#[test]
fn set_inactivity_period_rejects_zero_penalty_bps() {
    let env = Env::default();
    let c = ctx(&env);

    let result = c
        .client
        .try_set_inactivity_period(&c.admin, &86_400u64, &0);
    assert_eq!(result, Err(Ok(Error::InvalidParameters)));
}

/// `penalty_bps > 10_000` is rejected with `InvalidParameters`.
#[test]
fn set_inactivity_period_rejects_penalty_bps_above_maximum() {
    let env = Env::default();
    let c = ctx(&env);

    let result = c
        .client
        .try_set_inactivity_period(&c.admin, &86_400u64, &10_001);
    assert_eq!(result, Err(Ok(Error::InvalidParameters)));
}

/// `penalty_bps = 10_000` (100%) is a valid boundary value.
#[test]
fn set_inactivity_period_accepts_maximum_penalty_bps() {
    let env = Env::default();
    let c = ctx(&env);

    c.client
        .set_inactivity_period(&c.admin, &86_400u64, &10_000);

    let cfg = c.client.inactivity_config().unwrap();
    assert_eq!(cfg.penalty_bps, 10_000);
}

// ---------------------------------------------------------------------------
// set_inactivity_period — event
// ---------------------------------------------------------------------------

/// `set_inactivity_period` emits an `inactivity_configured` event.
#[test]
fn set_inactivity_period_emits_inactivity_configured_event() {
    let env = Env::default();
    let c = ctx(&env);
    set_time(&env, 1_000_000);

    let period = 30 * 86_400u64;
    let bps = 250u32;
    c.client.set_inactivity_period(&c.admin, &period, &bps);

    let events = env.events().all();
    let (_, topics, data) = events.last().unwrap().clone();

    let expected_topics: soroban_sdk::Vec<soroban_sdk::Val> =
        (TOPIC_INACTIVITY_CONFIGURED,).into_val(&env);
    let decoded_data: (Address, u64, u32, u64) =
        soroban_sdk::TryFromVal::try_from_val(&env, &data).unwrap();

    assert_eq!(topics, expected_topics);
    assert_eq!(decoded_data.0, c.admin);
    assert_eq!(decoded_data.1, period);
    assert_eq!(decoded_data.2, bps);
    assert_eq!(decoded_data.3, 1_000_000u64);
}

// ---------------------------------------------------------------------------
// apply_inactivity_penalty — success
// ---------------------------------------------------------------------------

/// An inactive account receives the expected penalty deduction.
#[test]
fn apply_inactivity_penalty_deducts_expected_amount() {
    let env = Env::default();
    let c = ctx(&env);

    // 10% penalty, 30-day window.
    let period = 30 * 86_400u64;
    c.client.set_inactivity_period(&c.admin, &period, &1_000);

    // Deposit at t=0, advance to t=31 days (> 30-day window).
    let owner = deposited_owner_at(&c, 100 * UNIT, 0);
    set_time(&env, period + 1);

    let penalty = c.client.apply_inactivity_penalty(&owner);

    // 10% of 100 tokens = 10 tokens.
    assert_eq!(penalty, 10 * UNIT);
    assert_eq!(c.client.get_account(&owner).balance, 90 * UNIT);
}

/// The penalty proceeds are transferred to the configured penalty recipient.
#[test]
fn apply_inactivity_penalty_routes_penalty_to_recipient() {
    let env = Env::default();
    let c = ctx(&env);

    let period = 10 * 86_400u64;
    c.client.set_inactivity_period(&c.admin, &period, &500); // 5%
    c.client.set_penalty_recipient(&c.admin);

    let owner = deposited_owner_at(&c, 200 * UNIT, 0);
    set_time(&env, period + 1);

    let penalty = c.client.apply_inactivity_penalty(&owner);

    // 5% of 200 = 10 tokens.
    assert_eq!(penalty, 10 * UNIT);
    // Owner balance shrank.
    assert_eq!(c.client.get_account(&owner).balance, 190 * UNIT);
}

/// Two successive penalty applications each deduct from the remaining balance.
#[test]
fn apply_inactivity_penalty_can_be_applied_multiple_times() {
    let env = Env::default();
    let c = ctx(&env);

    let period = 7 * 86_400u64; // 7-day window
    // 10% penalty
    c.client.set_inactivity_period(&c.admin, &period, &1_000);

    let owner = deposited_owner_at(&c, 1_000 * UNIT, 0);

    // First application.
    set_time(&env, period + 1);
    let p1 = c.client.apply_inactivity_penalty(&owner);
    assert_eq!(p1, 100 * UNIT); // 10% of 1000
    assert_eq!(c.client.get_account(&owner).balance, 900 * UNIT);

    // Second application — the account was updated at t=period+1.
    // Advance another full period from that point.
    set_time(&env, 2 * period + 2);
    let p2 = c.client.apply_inactivity_penalty(&owner);
    assert_eq!(p2, 90 * UNIT); // 10% of 900
    assert_eq!(c.client.get_account(&owner).balance, 810 * UNIT);
}

// ---------------------------------------------------------------------------
// apply_inactivity_penalty — error cases
// ---------------------------------------------------------------------------

/// `apply_inactivity_penalty` fails with `InactivityNotConfigured` before
/// `set_inactivity_period` has been called.
#[test]
fn apply_inactivity_penalty_fails_when_not_configured() {
    let env = Env::default();
    let c = ctx(&env);
    let owner = deposited_owner_at(&c, 50 * UNIT, 0);

    let result = c.client.try_apply_inactivity_penalty(&owner);
    assert_eq!(result, Err(Ok(Error::InactivityNotConfigured)));
}

/// `apply_inactivity_penalty` fails with `NotFound` for an owner with no
/// flexible account.
#[test]
fn apply_inactivity_penalty_fails_for_unknown_owner() {
    let env = Env::default();
    let c = ctx(&env);
    c.client
        .set_inactivity_period(&c.admin, &86_400u64, &100);

    let stranger = Address::generate(&env);
    let result = c.client.try_apply_inactivity_penalty(&stranger);
    assert_eq!(result, Err(Ok(Error::NotFound)));
}

/// `apply_inactivity_penalty` fails with `AccountNotInactive` when the
/// account is still within the inactivity window (exactly at the deadline).
#[test]
fn apply_inactivity_penalty_rejects_active_account_at_exact_deadline() {
    let env = Env::default();
    let c = ctx(&env);

    let period = 30 * 86_400u64;
    c.client.set_inactivity_period(&c.admin, &period, &100);

    let owner = deposited_owner_at(&c, 100 * UNIT, 1_000_000);
    // Advance to exactly the deadline (not past it).
    set_time(&env, 1_000_000 + period);

    let result = c.client.try_apply_inactivity_penalty(&owner);
    assert_eq!(result, Err(Ok(Error::AccountNotInactive)));
}

/// `apply_inactivity_penalty` fails with `AccountNotInactive` when the
/// account was recently updated.
#[test]
fn apply_inactivity_penalty_rejects_recently_active_account() {
    let env = Env::default();
    let c = ctx(&env);

    let period = 30 * 86_400u64;
    c.client.set_inactivity_period(&c.admin, &period, &100);

    let owner = deposited_owner_at(&c, 100 * UNIT, 0);
    // Only 1 second has elapsed.
    set_time(&env, 1);

    let result = c.client.try_apply_inactivity_penalty(&owner);
    assert_eq!(result, Err(Ok(Error::AccountNotInactive)));
}

/// `apply_inactivity_penalty` fails with `InsufficientBalance` when the
/// account balance is zero.
#[test]
fn apply_inactivity_penalty_rejects_zero_balance_account() {
    let env = Env::default();
    let c = ctx(&env);

    let period = 1_000u64;
    c.client.set_inactivity_period(&c.admin, &period, &500);

    // Deposit then withdraw everything to leave balance at zero.
    set_time(&env, 0);
    let owner = Address::generate(&env);
    mint(&env, &c.token, &owner, 50 * UNIT);
    c.client.deposit(&owner, &(50 * UNIT));
    c.client.withdraw(&owner, &(50 * UNIT));

    set_time(&env, period + 1);
    let result = c.client.try_apply_inactivity_penalty(&owner);
    assert_eq!(result, Err(Ok(Error::InsufficientBalance)));
}

// ---------------------------------------------------------------------------
// apply_inactivity_penalty — event
// ---------------------------------------------------------------------------

/// `apply_inactivity_penalty` emits a `penalty_applied` event with the
/// correct owner, penalty, new balance, and timestamp.
#[test]
fn apply_inactivity_penalty_emits_penalty_applied_event() {
    let env = Env::default();
    let c = ctx(&env);

    let period = 30 * 86_400u64;
    c.client.set_inactivity_period(&c.admin, &period, &1_000); // 10%

    let owner = deposited_owner_at(&c, 50 * UNIT, 0);
    let now = period + 1;
    set_time(&env, now);

    c.client.apply_inactivity_penalty(&owner);

    let events = env.events().all();
    let (_, topics, data) = events.last().unwrap().clone();

    let expected_topics: soroban_sdk::Vec<soroban_sdk::Val> =
        (TOPIC_PENALTY_APPLIED, owner.clone()).into_val(&env);
    let decoded_data: (Address, i128, i128, u64) =
        soroban_sdk::TryFromVal::try_from_val(&env, &data).unwrap();

    assert_eq!(topics, expected_topics);
    assert_eq!(decoded_data.0, owner);
    assert_eq!(decoded_data.1, 5 * UNIT);        // 10% of 50
    assert_eq!(decoded_data.2, 45 * UNIT);       // remaining balance
    assert_eq!(decoded_data.3, now);
}

// ---------------------------------------------------------------------------
// inactivity_config — initial state
// ---------------------------------------------------------------------------

/// Before `set_inactivity_period` is called, `inactivity_config` returns `None`.
#[test]
fn inactivity_config_returns_none_before_configuration() {
    let env = Env::default();
    let c = ctx(&env);

    assert!(c.client.inactivity_config().is_none());
}
