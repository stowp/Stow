//! Dropout penalty configuration and application for savings challenges.

use soroban_sdk::{symbol_short, Address, Env};

use crate::{bump, load_challenge, load_participant, save_participant, DataKey, Error, BPS_DENOMINATOR};

/// Configure the dropout penalty (in basis points, `0..=10_000`) for a
/// challenge.
///
/// Only the challenge creator may set the penalty. Stores the penalty in
/// persistent storage and emits a `DropoutPenaltySet` event.
pub fn set_dropout_penalty(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    penalty_bps: u32,
) -> Result<u32, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    if i128::from(penalty_bps) > BPS_DENOMINATOR {
        return Err(Error::InvalidParameters);
    }

    let key = DataKey::DropoutPenalty(challenge_id);
    env.storage().persistent().set(&key, &penalty_bps);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("drop_set"), challenge_id), penalty_bps);

    Ok(penalty_bps)
}

/// Apply the configured dropout penalty to a participant's stake.
///
/// Only the challenge creator may apply the penalty. The participant must have
/// joined the challenge and must not already be settled. Returns the penalty
/// amount deducted from the participant's stake and emits a
/// `DropoutPenaltyApplied` event.
pub fn apply_dropout_penalty(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    participant: Address,
) -> Result<i128, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    let key = DataKey::DropoutPenalty(challenge_id);
    let penalty_bps: u32 = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;
    bump(env, &key);

    let mut p = load_participant(env, challenge_id, participant.clone())
        .ok_or(Error::NotAParticipant)?;

    if p.settled {
        return Err(Error::AlreadySettled);
    }

    let penalty_amount = p
        .stake
        .checked_mul(i128::from(penalty_bps))
        .ok_or(Error::Overflow)?
        / BPS_DENOMINATOR;

    p.stake = p
        .stake
        .checked_sub(penalty_amount)
        .ok_or(Error::Overflow)?;
    save_participant(env, challenge_id, &p);

    env.events().publish(
        (symbol_short!("drop_app"), challenge_id),
        (participant, penalty_amount),
    );

    Ok(penalty_amount)
}
