//! Savings-vault inactivity penalty (#705).
//!
//! Accounts in the flexible savings vault that go untouched for longer than
//! the configured `period_seconds` are considered *inactive*. The admin can
//! then call [`apply_inactivity_penalty`] to deduct a `penalty_bps` fraction
//! of the idle balance and route the proceeds to the configured penalty
//! recipient (falls back to the current admin if none is set).
//!
//! ## Configuration
//!
//! [`set_inactivity_period`] is admin-only and stores an [`InactivityConfig`]
//! in instance storage. Both `period_seconds` and `penalty_bps` are
//! validated before being written:
//!
//! - `period_seconds` must be > 0.
//! - `penalty_bps` must be in `[1, 10_000]`.
//!
//! ## Applying the penalty
//!
//! [`apply_inactivity_penalty`] is permissionless — any caller may trigger it
//! for any owner — but the following invariants are checked first:
//!
//! 1. Inactivity must be configured (errors [`Error::InactivityNotConfigured`]).
//! 2. The owner must have a flexible account (errors [`Error::NotFound`]).
//! 3. The account's `updated_at` must be older than
//!    `ledger.timestamp() - period_seconds` (errors [`Error::AccountNotInactive`]).
//! 4. The account must have a positive balance (errors [`Error::InsufficientBalance`]).
//!
//! The penalty is computed as `balance * penalty_bps / 10_000`, rounded
//! down. The deducted amount is transferred out of the vault to the penalty
//! recipient.
//!
//! ## Events
//!
//! - [`TOPIC_INACTIVITY_CONFIGURED`] — emitted by `set_inactivity_period`.
//! - [`TOPIC_PENALTY_APPLIED`]       — emitted by `apply_inactivity_penalty`.

use soroban_sdk::{Address, Env};

use crate::admin;
use crate::error::Error;
use crate::events::{TOPIC_INACTIVITY_CONFIGURED, TOPIC_PENALTY_APPLIED};
use crate::storage::{extend_instance_ttl, extend_persistent_ttl};
use crate::types::{DataKey, FlexibleAccount, InactivityConfig};

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Return the current inactivity-penalty configuration, or `None` if it has
/// never been set.
pub fn get_config(env: &Env) -> Option<InactivityConfig> {
    env.storage()
        .instance()
        .get(&DataKey::InactivityConfig)
}

/// Configure (or update) the inactivity penalty. Admin-only.
///
/// # Errors
///
/// - [`Error::Unauthorized`]        — `caller` is not the current admin.
/// - [`Error::InvalidParameters`]   — `period_seconds` is `0`, or
///                                    `penalty_bps` is `0` or > `10_000`.
pub fn set_inactivity_period(
    env: &Env,
    caller: Address,
    period_seconds: u64,
    penalty_bps: u32,
) -> Result<(), Error> {
    extend_instance_ttl(env);

    let current_admin = admin::admin(env)?;
    caller.require_auth();
    if caller != current_admin {
        return Err(Error::Unauthorized);
    }

    if period_seconds == 0 {
        return Err(Error::InvalidParameters);
    }
    if penalty_bps == 0 || penalty_bps > 10_000 {
        return Err(Error::InvalidParameters);
    }

    let config = InactivityConfig {
        period_seconds,
        penalty_bps,
    };
    env.storage()
        .instance()
        .set(&DataKey::InactivityConfig, &config);

    env.events().publish(
        (TOPIC_INACTIVITY_CONFIGURED,),
        (caller, period_seconds, penalty_bps, env.ledger().timestamp()),
    );

    Ok(())
}

// ---------------------------------------------------------------------------
// Applying the penalty
// ---------------------------------------------------------------------------

/// Apply the inactivity penalty to `owner`'s flexible account if the account
/// has been idle for longer than the configured period.
///
/// Permissionless: any caller may invoke this for any owner. No `require_auth`
/// is called on the caller.
///
/// Returns the penalty amount deducted (in token stroops).
///
/// # Errors
///
/// - [`Error::InactivityNotConfigured`] — `set_inactivity_period` has not
///                                        been called yet.
/// - [`Error::NotFound`]                — `owner` has no flexible account.
/// - [`Error::AccountNotInactive`]      — the account was updated within the
///                                        configured inactivity window.
/// - [`Error::InsufficientBalance`]     — the account balance is zero or
///                                        negative (nothing to penalise).
/// - [`Error::Overflow`]                — arithmetic overflow (should be
///                                        unreachable for realistic values).
pub fn apply_inactivity_penalty(env: &Env, owner: Address) -> Result<i128, Error> {
    extend_instance_ttl(env);

    // 1. Inactivity must be configured.
    let config = get_config(env).ok_or(Error::InactivityNotConfigured)?;

    // 2. Owner must have a flexible account.
    let flex_key = DataKey::Flexible(owner.clone());
    let mut account: FlexibleAccount = env
        .storage()
        .persistent()
        .get(&flex_key)
        .ok_or(Error::NotFound)?;
    extend_persistent_ttl(env, &flex_key);

    // 3. Account must be inactive (last update older than the threshold).
    let now = env.ledger().timestamp();
    let idle_since = account
        .updated_at
        .checked_add(config.period_seconds)
        .ok_or(Error::Overflow)?;
    if now <= idle_since {
        return Err(Error::AccountNotInactive);
    }

    // 4. Balance must be positive.
    if account.balance <= 0 {
        return Err(Error::InsufficientBalance);
    }

    // 5. Compute penalty (round down).
    let penalty = account
        .balance
        .checked_mul(config.penalty_bps as i128)
        .ok_or(Error::Overflow)?
        / 10_000;

    // A penalty_bps ≥ 1 on a balance ≥ 1 always yields penalty ≥ 0.
    // We only skip the transfer if the rounded-down result is literally 0
    // (e.g. a 1-stroop balance with 1 bps).
    if penalty <= 0 {
        return Ok(0);
    }

    // 6. Determine where the penalty goes.
    let recipient = env
        .storage()
        .instance()
        .get::<_, Address>(&DataKey::PenaltyRecipient)
        .unwrap_or_else(|| {
            // Fallback: current admin. `admin()` is infallible after
            // initialization; we checked `NotInitialized` indirectly by
            // reading `InactivityConfig` above.
            admin::admin(env).unwrap()
        });

    // 7. Deduct from account balance and persist.
    account.balance = account
        .balance
        .checked_sub(penalty)
        .ok_or(Error::Overflow)?;
    account.updated_at = now;
    env.storage().persistent().set(&flex_key, &account);
    extend_persistent_ttl(env, &flex_key);

    // 8. Transfer penalty out of the vault.
    crate::storage::transfer_out(env, &recipient, penalty)?;

    env.events().publish(
        (TOPIC_PENALTY_APPLIED, owner.clone()),
        (owner, penalty, account.balance, now),
    );

    Ok(penalty)
}
