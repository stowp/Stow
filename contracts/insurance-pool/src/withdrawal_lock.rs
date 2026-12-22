//! Emergency withdrawal lock mechanism.
//!
//! Allows the admin to lock withdrawals in emergency situations (e.g., 
//! security incident, exploit detection) to prevent capital drain from the pool.
//!
//! 1. **Lock** — the admin calls [`lock_withdrawals`] to prevent all capital 
//!    withdrawals until explicitly unlocked.
//! 2. **Unlock** — the admin calls [`unlock_withdrawals`] to restore normal 
//!    withdrawal operations.
//!
//! When withdrawals are locked, calls to `withdraw_capital` will fail with
//! `WithdrawalsLocked` error.

use soroban_sdk::{contracttype, Address, Env, Symbol};

use crate::{config, load_persistent, require_admin, save_persistent, DataKey, Error};

/// Current state of the withdrawal lock.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WithdrawalLockStatus {
    /// Withdrawals are allowed (default state).
    Unlocked,
    /// Withdrawals are blocked by admin.
    Locked,
}

/// Withdrawal lock state with metadata.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct WithdrawalLock {
    pub status: WithdrawalLockStatus,
    pub locked_at: Option<u64>,
    pub locked_by: Option<Address>,
    pub unlocked_at: Option<u64>,
}

impl Default for WithdrawalLock {
    fn default() -> Self {
        Self {
            status: WithdrawalLockStatus::Unlocked,
            locked_at: None,
            locked_by: None,
            unlocked_at: None,
        }
    }
}

pub(crate) fn get_withdrawal_lock(env: &Env) -> WithdrawalLock {
    load_persistent(env, &DataKey::WithdrawalLock).unwrap_or_default()
}

/// Check if withdrawals are currently locked. Returns `true` if locked.
pub(crate) fn is_withdrawals_locked(env: &Env) -> bool {
    let lock = get_withdrawal_lock(env);
    lock.status == WithdrawalLockStatus::Locked
}

/// Admin: lock all capital withdrawals to prevent fund drain during emergencies.
///
/// Errors: `NotInitialized`, `Unauthorized` (caller is not admin).
pub(crate) fn lock_withdrawals(env: &Env, caller: Address) -> Result<WithdrawalLock, Error> {
    require_admin(env, &caller)?;

    let now = env.ledger().timestamp();
    let lock = WithdrawalLock {
        status: WithdrawalLockStatus::Locked,
        locked_at: Some(now),
        locked_by: Some(caller.clone()),
        unlocked_at: None,
    };

    save_persistent(env, &DataKey::WithdrawalLock, &lock);

    env.events()
        .publish((Symbol::new(env, "withdrawals_locked"), caller), now);

    Ok(lock)
}

/// Admin: unlock capital withdrawals to restore normal operations.
///
/// Errors: `NotInitialized`, `Unauthorized` (caller is not admin).
pub(crate) fn unlock_withdrawals(env: &Env, caller: Address) -> Result<WithdrawalLock, Error> {
    require_admin(env, &caller)?;

    let mut lock = get_withdrawal_lock(env);
    let now = env.ledger().timestamp();
    
    lock.status = WithdrawalLockStatus::Unlocked;
    lock.unlocked_at = Some(now);

    save_persistent(env, &DataKey::WithdrawalLock, &lock);

    env.events()
        .publish((Symbol::new(env, "withdrawals_unlocked"), caller), now);

    Ok(lock)
}
