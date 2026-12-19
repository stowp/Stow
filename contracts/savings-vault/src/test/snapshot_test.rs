//! Balance snapshot tests (#703).

use soroban_sdk::{
    testutils::{Address as _, Events as _, Ledger, LedgerInfo},
    token::StellarAssetClient,
    Address, Env, IntoVal,
};

use crate::error::Error;
use crate::events::{TOPIC_SNAPSHOT_QUERIED, TOPIC_SNAPSHOT_TAKEN};
use crate::{SavingsVault, SavingsVaultClient};

const UNIT: i128 = 10_000_000; // 1 token (7 decimals)

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

struct Ctx<'a> {
    env: &'a Env,
    client: SavingsVaultClient<'a>,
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
    Ctx { env, client, token }
}

fn mint(env: &Env, token: &Address, recipient: &Address, amount: i128) {
    StellarAssetClient::new(env, token).mint(recipient, &amount);
}

/// Create an owner with a funded and deposited flexible account.
fn deposited_owner(c: &Ctx, amount: i128) -> Address {
    let owner = Address::generate(c.env);
    mint(c.env, &c.token, &owner, amount);
    c.client.deposit(&owner, &amount);
    owner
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

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// An authorized owner with a flexible account can take a snapshot and the
/// stored snapshot matches their current balance and timestamp.
#[test]
fn take_snapshot_succeeds_for_authorized_owner() {
    let env = Env::default();
    let c = ctx(&env);
    set_time(&env, 1_000_000);

    let owner = deposited_owner(&c, 50 * UNIT);
    c.client.take_snapshot(&owner);

    let snap = c.client.get_snapshot(&owner);
    assert_eq!(snap.owner, owner);
    assert_eq!(snap.balance, 50 * UNIT);
    assert_eq!(snap.taken_at, 1_000_000);
}

/// A second `take_snapshot` call overwrites the previous snapshot so the
/// stored balance reflects the latest account state.
#[test]
fn take_snapshot_overwrites_previous_snapshot() {
    let env = Env::default();
    let c = ctx(&env);

    let owner = deposited_owner(&c, 100 * UNIT);
    set_time(&env, 500_000);
    c.client.take_snapshot(&owner);

    // Deposit more and take a fresh snapshot.
    mint(&env, &c.token, &owner, 50 * UNIT);
    c.client.deposit(&owner, &(50 * UNIT));
    set_time(&env, 600_000);
    c.client.take_snapshot(&owner);

    let snap = c.client.get_snapshot(&owner);
    assert_eq!(snap.balance, 150 * UNIT);
    assert_eq!(snap.taken_at, 600_000);
}

/// Calling `take_snapshot` without valid auth is rejected.
///
/// We exercise this by NOT calling `env.mock_all_auths()` and instead using
/// `mock_auths` with no entries, which causes `require_auth` on any address
/// to fail.
#[test]
fn take_snapshot_rejects_unauthorized_caller() {
    let env = Env::default();
    // Fresh env, no blanket auth mock.
    let client = SavingsVaultClient::new(&env, &env.register(SavingsVault, ()));
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    client.initialize(&admin, &token);

    let owner = Address::generate(&env);
    StellarAssetClient::new(&env, &token).mint(&owner, &(100 * UNIT));
    client.deposit(&owner, &(100 * UNIT));

    // Drop the blanket mock and attempt take_snapshot with no auth.
    env.set_auths(&[]);
    let result = client.try_take_snapshot(&owner);
    assert!(
        result.is_err(),
        "expected auth failure but got Ok"
    );
}

/// `get_snapshot` returns `SnapshotNotFound` before any snapshot is taken.
#[test]
fn get_snapshot_returns_error_when_no_snapshot_exists() {
    let env = Env::default();
    let c = ctx(&env);
    let owner = deposited_owner(&c, 10 * UNIT);

    let result = c.client.try_get_snapshot(&owner);
    assert_eq!(result, Err(Ok(Error::SnapshotNotFound)));
}

/// `take_snapshot` returns `NotFound` for an address with no flexible account.
#[test]
fn take_snapshot_rejects_owner_without_flexible_account() {
    let env = Env::default();
    let c = ctx(&env);
    let stranger = Address::generate(&env);

    let result = c.client.try_take_snapshot(&stranger);
    assert_eq!(result, Err(Ok(Error::NotFound)));
}

/// `take_snapshot` emits a `snapshot_taken` event with the correct payload.
#[test]
fn take_snapshot_emits_snapshot_taken_event() {
    let env = Env::default();
    let c = ctx(&env);
    set_time(&env, 2_000_000);

    let owner = deposited_owner(&c, 25 * UNIT);
    c.client.take_snapshot(&owner);

    let events = env.events().all();
    let (_, topics, data) = events.last().unwrap().clone();

    let expected_topics: soroban_sdk::Vec<soroban_sdk::Val> =
        (TOPIC_SNAPSHOT_TAKEN, owner.clone()).into_val(&env);
    let decoded_data: (Address, i128, u64) =
        soroban_sdk::TryFromVal::try_from_val(&env, &data).unwrap();

    assert_eq!(topics, expected_topics);
    assert_eq!(decoded_data, (owner.clone(), 25 * UNIT, 2_000_000u64));
}

/// `get_snapshot` emits a `snapshot_queried` event.
#[test]
fn get_snapshot_emits_snapshot_queried_event() {
    let env = Env::default();
    let c = ctx(&env);
    set_time(&env, 3_000_000);

    let owner = deposited_owner(&c, 30 * UNIT);
    c.client.take_snapshot(&owner);
    // Clear events from take_snapshot before we check get_snapshot.
    let _ = c.client.get_snapshot(&owner);

    let events = env.events().all();
    let (_, topics, data) = events.last().unwrap().clone();

    let expected_topics: soroban_sdk::Vec<soroban_sdk::Val> =
        (TOPIC_SNAPSHOT_QUERIED, owner.clone()).into_val(&env);
    let decoded_data: (Address, i128, u64) =
        soroban_sdk::TryFromVal::try_from_val(&env, &data).unwrap();

    assert_eq!(topics, expected_topics);
    assert_eq!(decoded_data.0, owner);
    assert_eq!(decoded_data.1, 30 * UNIT);
}

/// Snapshot reflects the balance at the time it was taken, not the current
/// balance — i.e. subsequent deposits do not change a previously stored snapshot.
#[test]
fn snapshot_is_frozen_at_take_time() {
    let env = Env::default();
    let c = ctx(&env);

    let owner = deposited_owner(&c, 40 * UNIT);
    c.client.take_snapshot(&owner);

    // Deposit more after the snapshot — the stored snapshot must not change.
    mint(&env, &c.token, &owner, 60 * UNIT);
    c.client.deposit(&owner, &(60 * UNIT));

    let snap = c.client.get_snapshot(&owner);
    assert_eq!(snap.balance, 40 * UNIT, "snapshot changed after a deposit");
}

/// `take_snapshot` respects the contract pause: calling it while paused
/// returns `Error::Paused`.
#[test]
fn take_snapshot_is_blocked_while_paused() {
    let env = Env::default();
    let c = ctx(&env);
    let admin = c.client.admin();

    let owner = deposited_owner(&c, 10 * UNIT);
    c.client.pause(&admin);

    let result = c.client.try_take_snapshot(&owner);
    assert_eq!(result, Err(Ok(Error::Paused)));
}
