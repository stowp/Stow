//! Premium payment scheduling for the insurance pool contract.

use soroban_sdk::{contracttype, symbol_short, Address, Env};

use crate::{config, DataKey, Error, PERSISTENT_BUMP, PERSISTENT_THRESHOLD};

/// A scheduled premium payment for a policy.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledPremium {
    pub policy_id: u64,
    pub payer: Address,
    pub amount: i128,
    pub due_at: u64,
    pub paid: bool,
    pub paid_at: u64,
}

/// Schedule a future premium payment for a policy.
///
/// Only the pool admin may schedule a premium payment. Emits a
/// `PremiumScheduled` event.
pub fn schedule_premium(
    env: &Env,
    caller: Address,
    policy_id: u64,
    payer: Address,
    amount: i128,
    due_at: u64,
) -> Result<ScheduledPremium, Error> {
    caller.require_auth();

    let cfg = config(env)?;
    if caller != cfg.admin {
        return Err(Error::Unauthorized);
    }

    if amount <= 0 || due_at <= env.ledger().timestamp() {
        return Err(Error::InvalidAmount);
    }

    let key = DataKey::ScheduledPremium(policy_id);
    let record = ScheduledPremium {
        policy_id,
        payer,
        amount,
        due_at,
        paid: false,
        paid_at: 0,
    };
    env.storage().persistent().set(&key, &record);
    env.storage()
        .persistent()
        .extend_ttl(&key, PERSISTENT_THRESHOLD, PERSISTENT_BUMP);

    env.events()
        .publish((symbol_short!("prem_sch"), policy_id), (amount, due_at));

    Ok(record)
}

/// Mark a scheduled premium payment as paid.
///
/// Only the scheduled payer or pool admin may complete the payment. Emits a
/// `PremiumPaid` event.
pub fn pay_scheduled_premium(
    env: &Env,
    caller: Address,
    policy_id: u64,
) -> Result<ScheduledPremium, Error> {
    caller.require_auth();

    let cfg = config(env)?;
    let key = DataKey::ScheduledPremium(policy_id);
    let mut record: ScheduledPremium = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::PolicyNotFound)?;

    if caller != record.payer && caller != cfg.admin {
        return Err(Error::Unauthorized);
    }

    if record.paid {
        return Err(Error::InvalidParameters);
    }

    record.paid = true;
    record.paid_at = env.ledger().timestamp();
    env.storage().persistent().set(&key, &record);
    env.storage()
        .persistent()
        .extend_ttl(&key, PERSISTENT_THRESHOLD, PERSISTENT_BUMP);

    env.events()
        .publish((symbol_short!("prem_pd"), policy_id), record.amount);

    Ok(record)
}
