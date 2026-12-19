//! Join deadline — close a challenge's join window before its full deadline.
//!
//! A challenge's [`ChallengeConfig::deadline`] bounds both joining and
//! saving. A creator who wants a shorter join window (lock the roster early,
//! keep saving open) can call [`set`] with a timestamp inside that window:
//! the record is stored in persistent storage and, while it is in force,
//! [`crate::ChallengeContract::join`] rejects new participants once the join
//! deadline passes — deposits stay open until the challenge's own deadline.
//!
//! The deadline is completed lazily: [`check`] reads it back and, the first
//! time it is observed at or past its timestamp, marks it enforced and emits
//! `DeadlineEnforced`. Once enforced it is immutable; until then the creator
//! may re-set it. Setting emits `DeadlineSet`.

use soroban_sdk::{Address, Env, Symbol};

use crate::types::{DataKey, Error, JoinDeadline};
use crate::{bump, extend_instance_ttl, load_challenge, ChallengeStatus};

/// Configure (or reconfigure) a challenge's join deadline.
///
/// Creator-only; callable while the challenge is not fully settled and the
/// join deadline has not taken effect yet.
///
/// # Errors
/// - [`Error::NotFound`]                  if the challenge does not exist.
/// - [`Error::Unauthorized`]              if `creator` did not create the challenge.
/// - [`Error::ChallengeClosed`]           if the challenge is fully settled
///                                        or cancelled.
/// - [`Error::DeadlineAlreadyEnforced`]   if the join deadline already took effect.
/// - [`Error::InvalidTimestamp`]          if `deadline` is not in the future.
/// - [`Error::InvalidParameters`]         if `deadline` is past the challenge's
///   own deadline (a join deadline can only narrow the window).
pub fn set(env: &Env, creator: Address, challenge_id: u64, deadline: u64) -> Result<(), Error> {
    extend_instance_ttl(env);
    creator.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if challenge.creator != creator {
        return Err(Error::Unauthorized);
    }
    // A closed challenge has already refunded or paid out everything, a
    // cancelled one belongs to the refund path, and either way the join
    // window is gone.
    if challenge.status == ChallengeStatus::Closed
        || challenge.status == ChallengeStatus::Cancelled
    {
        return Err(Error::ChallengeClosed);
    }
    let key = DataKey::JoinDeadline(challenge_id);
    let existing: Option<JoinDeadline> = env.storage().persistent().get(&key);
    if let Some(existing) = existing {
        if existing.enforced {
            return Err(Error::DeadlineAlreadyEnforced);
        }
    }

    let now = env.ledger().timestamp();
    if deadline <= now {
        return Err(Error::InvalidTimestamp);
    }
    if deadline > challenge.config.deadline {
        return Err(Error::InvalidParameters);
    }

    let record = JoinDeadline {
        challenge_id,
        deadline,
        set_at: now,
        enforced: false,
        enforced_at: 0,
    };
    env.storage().persistent().set(&key, &record);
    bump(env, &key);

    env.events().publish(
        (Symbol::new(env, "DeadlineSet"), challenge_id),
        (challenge_id, creator, deadline, now),
    );
    Ok(())
}

/// Read a challenge's join deadline, completing it if its timestamp has
/// passed: the first such observation marks the record enforced, stamps
/// `enforced_at` and emits `DeadlineEnforced`; later calls just read it back.
///
/// # Errors
/// - [`Error::NotFound`]        if the challenge does not exist.
/// - [`Error::DeadlineNotSet`] if no join deadline was configured.
pub fn check(env: &Env, challenge_id: u64) -> Result<JoinDeadline, Error> {
    extend_instance_ttl(env);
    load_challenge(env, challenge_id)?;

    let key = DataKey::JoinDeadline(challenge_id);
    let mut record: JoinDeadline = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::DeadlineNotSet)?;
    bump(env, &key);

    let now = env.ledger().timestamp();
    if !record.enforced && now >= record.deadline {
        record.enforced = true;
        record.enforced_at = now;
        env.storage().persistent().set(&key, &record);
        bump(env, &key);

        env.events().publish(
            (Symbol::new(env, "DeadlineEnforced"), challenge_id),
            (challenge_id, record.deadline, now),
        );
    }
    Ok(record)
}

/// Whether a challenge's join window is closed: a join deadline is in force
/// and its timestamp has passed (or it has already been enforced). A missing
/// record leaves the window bounded by the challenge's own deadline only.
pub fn joins_closed(env: &Env, challenge_id: u64) -> bool {
    let key = DataKey::JoinDeadline(challenge_id);
    let record: Option<JoinDeadline> = env.storage().persistent().get(&key);
    match record {
        Some(record) => {
            bump(env, &key);
            record.enforced || env.ledger().timestamp() >= record.deadline
        }
        None => false,
    }
}

/// Read a challenge's join deadline, if one is configured (enforced or not).
pub fn get(env: &Env, challenge_id: u64) -> Option<JoinDeadline> {
    let key = DataKey::JoinDeadline(challenge_id);
    let record = env.storage().persistent().get(&key);
    if record.is_some() {
        bump(env, &key);
    }
    record
}
