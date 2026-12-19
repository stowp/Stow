//! Recurring schedule configuration for savings challenges.

use soroban_sdk::{contracttype, symbol_short, Address, Env};

use crate::{bump, load_challenge, DataKey, Error};

/// Recurring round schedule for a challenge.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RecurrenceSchedule {
    pub challenge_id: u64,
    pub interval_seconds: u64,
    pub max_rounds: u32,
    pub current_round: u32,
    pub next_round_at: u64,
}

/// Configure a recurring schedule for a challenge.
///
/// Only the challenge creator may configure recurrence. Emits a
/// `RecurrenceSet` event.
pub fn set_recurrence(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    interval_seconds: u64,
    max_rounds: u32,
) -> Result<RecurrenceSchedule, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    if interval_seconds == 0 || max_rounds == 0 {
        return Err(Error::InvalidParameters);
    }

    let now = env.ledger().timestamp();
    let schedule = RecurrenceSchedule {
        challenge_id,
        interval_seconds,
        max_rounds,
        current_round: 1,
        next_round_at: now.saturating_add(interval_seconds),
    };

    let key = DataKey::Recurrence(challenge_id);
    env.storage().persistent().set(&key, &schedule);
    bump(env, &key);

    env.events().publish(
        (symbol_short!("rec_set"), challenge_id),
        (interval_seconds, max_rounds),
    );

    Ok(schedule)
}

/// Trigger the next round of a recurring challenge.
///
/// Only the challenge creator may trigger the next round once the current
/// interval has elapsed and `current_round < max_rounds`. Emits a
/// `RoundTriggered` event.
pub fn trigger_next_round(
    env: &Env,
    caller: Address,
    challenge_id: u64,
) -> Result<RecurrenceSchedule, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    let key = DataKey::Recurrence(challenge_id);
    let mut schedule: RecurrenceSchedule = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;

    if schedule.current_round >= schedule.max_rounds {
        return Err(Error::InvalidParameters);
    }

    let now = env.ledger().timestamp();
    if now < schedule.next_round_at {
        return Err(Error::InvalidTimestamp);
    }

    schedule.current_round += 1;
    schedule.next_round_at = now.saturating_add(schedule.interval_seconds);
    env.storage().persistent().set(&key, &schedule);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("rnd_trg"), challenge_id), schedule.current_round);

    Ok(schedule)
}
