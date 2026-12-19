//! Dispute resolution for savings challenges.

use soroban_sdk::{contracttype, symbol_short, Address, Env, String};

use crate::{bump, load_challenge, DataKey, Error};

/// Lifecycle state of a challenge dispute.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum DisputeStatus {
    Open,
    Resolved,
    Rejected,
}

/// A dispute raised against a challenge.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Dispute {
    pub challenge_id: u64,
    pub raised_by: Address,
    pub reason: String,
    pub status: DisputeStatus,
    pub raised_at: u64,
    pub resolved_at: u64,
}

/// Raise a dispute for a challenge.
///
/// The caller must authorize the call and provide a non-empty reason. Emits a
/// `DisputeRaised` event.
pub fn raise_dispute(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    reason: String,
) -> Result<Dispute, Error> {
    caller.require_auth();

    let _ = load_challenge(env, challenge_id)?;

    if reason.is_empty() {
        return Err(Error::InvalidParameters);
    }

    let key = DataKey::Dispute(challenge_id);
    if env.storage().persistent().has(&key) {
        return Err(Error::InvalidParameters);
    }

    let dispute = Dispute {
        challenge_id,
        raised_by: caller.clone(),
        reason: reason.clone(),
        status: DisputeStatus::Open,
        raised_at: env.ledger().timestamp(),
        resolved_at: 0,
    };
    env.storage().persistent().set(&key, &dispute);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("dsp_rsd"), challenge_id), (caller, reason));

    Ok(dispute)
}

/// Resolve an open dispute for a challenge.
///
/// Only the challenge creator may resolve a dispute. Emits a `DisputeResolved`
/// event.
pub fn resolve_dispute(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    upheld: bool,
) -> Result<Dispute, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    let key = DataKey::Dispute(challenge_id);
    let mut dispute: Dispute = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;

    if dispute.status != DisputeStatus::Open {
        return Err(Error::AlreadySettled);
    }

    dispute.status = if upheld {
        DisputeStatus::Resolved
    } else {
        DisputeStatus::Rejected
    };
    dispute.resolved_at = env.ledger().timestamp();
    env.storage().persistent().set(&key, &dispute);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("dsp_rsl"), challenge_id), dispute.status);

    Ok(dispute)
}
