//! Progress milestones — a participant's personal savings checkpoint.
//!
//! A [`Participant`] can pin a checkpoint on their own progress by calling
//! [`add`] with an amount of stroops: the record is stored in persistent
//! storage under [`DataKey::Milestone`] and is re-settable until it is
//! completed, mirroring how a join deadline may be re-set until it takes
//! effect. Only the participant themselves may configure it, and only while
//! the challenge is still accepting deposits — a milestone is a checkpoint
//! on live progress, not a post-hoc label.
//!
//! Completion is lazy, like the join deadline's enforcement: [`complete`]
//! reads the milestone back and, the first time it is observed with the
//! participant's savings at or past its target, marks it completed, stamps
//! the completion and emits `MilestoneCompleted`; earlier calls only report
//! the state, and later ones read the completed record back. Adding emits
//! `MilestoneAdded`.
//!
//! Milestones are purely informational: they never move funds and never
//! change settlement payouts, so they compose freely with reward splits and
//! join deadlines.

use soroban_sdk::{Address, Env, Symbol};

use crate::types::{DataKey, Error, Milestone};
use crate::{bump, extend_instance_ttl, load_challenge, load_participant, ChallengeStatus};

/// Pin (or re-pin) a progress milestone on the caller's own savings in a
/// challenge.
///
/// Participant-only; callable only while the challenge is still open and
/// ahead of its deadline. A milestone that is not completed yet may be
/// replaced wholesale; once completed it is immutable.
///
/// # Errors
/// - [`Error::NotFound`]                 if the challenge does not exist.
/// - [`Error::NotAParticipant`]           if `participant` has not joined.
/// - [`Error::ChallengeEnded`]            if the challenge is settling,
///   fully settled, or past its deadline — a milestone is a checkpoint on
///   live progress.
/// - [`Error::ChallengeAlreadyCancelled`] if the challenge was cancelled.
/// - [`Error::MilestoneAlreadyCompleted`]  if this participant's milestone
///   was already completed.
/// - [`Error::InvalidAmount`]            if `target` is not positive.
pub fn add(
    env: &Env,
    participant: Address,
    challenge_id: u64,
    target: i128,
) -> Result<Milestone, Error> {
    extend_instance_ttl(env);
    participant.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    let now = env.ledger().timestamp();
    match challenge.status {
        ChallengeStatus::Open => {}
        ChallengeStatus::Cancelled => return Err(Error::ChallengeAlreadyCancelled),
        ChallengeStatus::Settling | ChallengeStatus::Closed => {
            return Err(Error::ChallengeEnded)
        }
    }
    // A milestone tracks progress as it happens; once the deadline has
    // passed there is nothing left to check off.
    if now >= challenge.config.deadline {
        return Err(Error::ChallengeEnded);
    }
    if load_participant(env, challenge_id, participant.clone()).is_none() {
        return Err(Error::NotAParticipant);
    }

    let key = DataKey::Milestone(challenge_id, participant.clone());
    let existing: Option<Milestone> = env.storage().persistent().get(&key);
    if let Some(existing) = existing {
        if existing.completed {
            return Err(Error::MilestoneAlreadyCompleted);
        }
    }

    if target <= 0 {
        return Err(Error::InvalidAmount);
    }

    let record = Milestone {
        challenge_id,
        participant: participant.clone(),
        target,
        added_at: now,
        completed: false,
        completed_at: 0,
        saved_at_completion: 0,
    };
    env.storage().persistent().set(&key, &record);
    bump(env, &key);

    env.events().publish(
        (Symbol::new(env, "MilestoneAdded"), challenge_id),
        (challenge_id, participant, target, now),
    );
    Ok(record)
}

/// Read a participant's milestone, completing it if their savings have
/// reached its target: the first such observation marks the record
/// completed, stamps `completed_at` and `saved_at_completion` and emits
/// `MilestoneCompleted`; earlier calls just report the state back, and
/// later ones read the completed record unchanged.
///
/// The `caller` must be the milestone's own participant.
///
/// # Errors
/// - [`Error::NotFound`]                if the challenge does not exist.
/// - [`Error::Unauthorized`]            if `caller` is not `participant`.
/// - [`Error::ChallengeClosed`]         if the challenge is fully settled.
/// - [`Error::ChallengeAlreadyCancelled`] if the challenge was cancelled.
/// - [`Error::MilestoneNotFound`]       if `participant` never pinned a
///   milestone on this challenge.
pub fn complete(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    participant: Address,
) -> Result<Milestone, Error> {
    extend_instance_ttl(env);
    caller.require_auth();
    if caller != participant {
        return Err(Error::Unauthorized);
    }

    let challenge = load_challenge(env, challenge_id)?;
    // A closed challenge has already paid everything out, and a cancelled
    // one is owned by the refund path; neither may have its progress
    // history relabelled.
    match challenge.status {
        ChallengeStatus::Open | ChallengeStatus::Settling => {}
        ChallengeStatus::Cancelled => return Err(Error::ChallengeAlreadyCancelled),
        ChallengeStatus::Closed => return Err(Error::ChallengeClosed),
    }

    let key = DataKey::Milestone(challenge_id, participant.clone());
    let mut record: Milestone = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::MilestoneNotFound)?;
    bump(env, &key);

    let now = env.ledger().timestamp();
    if !record.completed {
        let p = load_participant(env, challenge_id, participant.clone())
            .ok_or(Error::NotAParticipant)?;
        if p.saved >= record.target {
            record.completed = true;
            record.completed_at = now;
            record.saved_at_completion = p.saved;
            env.storage().persistent().set(&key, &record);
            bump(env, &key);

            env.events().publish(
                (Symbol::new(env, "MilestoneCompleted"), challenge_id),
                (
                    challenge_id,
                    participant,
                    record.target,
                    record.saved_at_completion,
                    now,
                ),
            );
        }
    }
    Ok(record)
}

/// Read a participant's milestone, if one is pinned (completed or not).
pub fn get(env: &Env, challenge_id: u64, participant: Address) -> Option<Milestone> {
    let key = DataKey::Milestone(challenge_id, participant);
    let record = env.storage().persistent().get(&key);
    if record.is_some() {
        bump(env, &key);
    }
    record
}
