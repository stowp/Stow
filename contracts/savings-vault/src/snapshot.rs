//! Balance snapshot mechanism (#703).
//!
//! Allows an account owner to capture a point-in-time record of their
//! flexible-account balance (`take_snapshot`) and later retrieve it
//! (`get_snapshot`).  Snapshots are stored in persistent storage, keyed by
//! owner address, so only one snapshot per owner exists at any time — a
//! subsequent `take_snapshot` overwrites the previous one.
//!
//! ## Authorization
//!
//! `take_snapshot` is a mutating entrypoint: it requires `owner.require_auth()`
//! and respects the contract pause state.  `get_snapshot` is a pure read and
//! imposes neither.
//!
//! ## Events
//!
//! - `snapshot_taken`   — emitted by `take_snapshot` on success.
//! - `snapshot_queried` — emitted by `get_snapshot` on success.

use soroban_sdk::{Address, Env};

use crate::admin;
use crate::error::Error;
use crate::events::{TOPIC_SNAPSHOT_QUERIED, TOPIC_SNAPSHOT_TAKEN};
use crate::storage::{self, extend_instance_ttl};
use crate::types::{BalanceSnapshot, DataKey, FlexibleAccount};

/// Capture the caller's current flexible-account balance and persist it as a
/// [`BalanceSnapshot`].
///
/// - Requires `owner.require_auth()`.
/// - Respects the contract pause and emergency-mode guards.
/// - Errors with [`Error::NotFound`] if the owner has no flexible account.
/// - Overwrites any previously stored snapshot for the same owner.
/// - Emits a `snapshot_taken` event.
pub fn take_snapshot(env: &Env, owner: Address) -> Result<(), Error> {
    extend_instance_ttl(env);
    admin::require_not_paused(env)?;
    owner.require_auth();

    // Load the owner's flexible account; they must have one.
    let flex_key = DataKey::Flexible(owner.clone());
    let account: FlexibleAccount = env
        .storage()
        .persistent()
        .get(&flex_key)
        .ok_or(Error::NotFound)?;
    storage::extend_persistent_ttl(env, &flex_key);

    let now = env.ledger().timestamp();
    let snapshot = BalanceSnapshot {
        owner: owner.clone(),
        balance: account.balance,
        taken_at: now,
        ledger_sequence: env.ledger().sequence(),
    };

    let key = DataKey::Snapshot(owner.clone());
    env.storage().persistent().set(&key, &snapshot);
    storage::extend_persistent_ttl(env, &key);

    env.events().publish(
        (TOPIC_SNAPSHOT_TAKEN, owner.clone()),
        (owner, snapshot.balance, now),
    );

    Ok(())
}

/// Return the most recent snapshot taken for `owner`.
///
/// - Does **not** require auth — anyone can read a public snapshot.
/// - Errors with [`Error::SnapshotNotFound`] if `take_snapshot` has never
///   been called for this owner.
/// - Emits a `snapshot_queried` event.
pub fn get_snapshot(env: &Env, owner: Address) -> Result<BalanceSnapshot, Error> {
    let key = DataKey::Snapshot(owner.clone());
    let snapshot: BalanceSnapshot = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::SnapshotNotFound)?;
    storage::extend_persistent_ttl(env, &key);

    env.events().publish(
        (TOPIC_SNAPSHOT_QUERIED, owner.clone()),
        (owner, snapshot.balance, snapshot.taken_at),
    );

    Ok(snapshot)
}
