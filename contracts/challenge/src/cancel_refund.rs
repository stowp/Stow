//! Challenge cancellation refund — wind a challenge down and hand everyone
//! their money back.
//!
//! A challenge that will not run (a bad config, a lost sponsor, a creator's
//! change of heart) can be called off by its creator before the deadline:
//! [`cancel`] stores a [`ChallengeRefund`] record in persistent storage, moves
//! the challenge to [`ChallengeStatus::Cancelled`] and emits
//! `ChallengeCancelled`. From then on joins, deposits and settlement are all
//! rejected, so the contract's balance is earmarked for one thing only.
//!
//! [`claim`] then walks the state lazily, one participant at a time: the
//! participant claims their own stake plus everything they saved, the record
//! counts the claim and the amount refunded, and the participant's
//! [`Participant`] entry is marked settled with the refund as its payout so a
//! claim can never be replayed. The claim that drains the last participant
//! completes the refund. Each claim emits `RefundClaimed`.

use soroban_sdk::{token, Address, Env, Symbol};

use crate::types::{ChallengeRefund, DataKey, Error};
use crate::{
    bump, extend_instance_ttl, load_challenge, load_participant, load_participants,
    save_challenge, save_participant, ChallengeStatus,
};

/// Cancel a challenge and initiate the refund of every participant's stake
/// and savings.
///
/// Creator-only; callable only while the challenge is still open (before its
/// deadline, with nothing settled). Cancellation fixes the refund totals in
/// persistent storage; the money itself is paid out per participant by
/// [`claim`].
///
/// # Errors
/// - [`Error::NotFound`]                 if the challenge does not exist.
/// - [`Error::Unauthorized`]             if `creator` did not create the challenge.
/// - [`Error::ChallengeAlreadyCancelled`] if the challenge was already cancelled.
/// - [`Error::ChallengeClosed`]          if the challenge is fully settled.
/// - [`Error::ChallengeEnded`]           if the deadline has passed.
/// - [`Error::Overflow`]                 on arithmetic overflow.
pub fn cancel(env: &Env, creator: Address, challenge_id: u64) -> Result<(), Error> {
    extend_instance_ttl(env);
    creator.require_auth();

    let mut challenge = load_challenge(env, challenge_id)?;
    if challenge.creator != creator {
        return Err(Error::Unauthorized);
    }
    match challenge.status {
        ChallengeStatus::Open => {}
        ChallengeStatus::Cancelled => return Err(Error::ChallengeAlreadyCancelled),
        ChallengeStatus::Settling => return Err(Error::ChallengeEnded),
        ChallengeStatus::Closed => return Err(Error::ChallengeClosed),
    }
    // Settlement opens at the deadline; past it the outcome path owns the
    // challenge and there is nothing left to cancel.
    let now = env.ledger().timestamp();
    if now >= challenge.config.deadline {
        return Err(Error::ChallengeEnded);
    }

    // Fix the refund totals once, so claims cannot drift from what the
    // contract actually holds.
    let list = load_participants(env, challenge_id)?;
    let mut total: i128 = 0;
    for address in list.iter() {
        let p = load_participant(env, challenge_id, address).ok_or(Error::NotFound)?;
        total = total
            .checked_add(p.stake)
            .ok_or(Error::Overflow)?
            .checked_add(p.saved)
            .ok_or(Error::Overflow)?;
    }

    let record = ChallengeRefund {
        challenge_id,
        cancelled_at: now,
        participant_count: challenge.participant_count,
        total_refund: total,
        claimed_count: 0,
        refunded_amount: 0,
        completed: false,
        completed_at: 0,
    };
    let key = DataKey::Refund(challenge_id);
    env.storage().persistent().set(&key, &record);
    bump(env, &key);

    // The challenge is over: joins, deposits, settlement, splits and join
    // deadlines all refuse to touch a cancelled challenge from here on.
    challenge.status = ChallengeStatus::Cancelled;
    save_challenge(env, &challenge);

    env.events().publish(
        (Symbol::new(env, "ChallengeCancelled"), challenge_id),
        (
            challenge_id,
            creator,
            record.participant_count,
            record.total_refund,
            now,
        ),
    );
    Ok(())
}

/// Claim one participant's refund: their stake plus everything they saved.
///
/// Completes the refund state one claim at a time: the record's
/// `claimed_count` and `refunded_amount` advance, and the claim that pays the
/// last participant marks the refund completed. Returns the resulting
/// [`ChallengeRefund`] record.
///
/// # Errors
/// - [`Error::NotFound`]             if the challenge does not exist.
/// - [`Error::RefundNotConfigured`] if the challenge was not cancelled.
/// - [`Error::NotAParticipant`]     if `participant` did not join.
/// - [`Error::RefundAlreadyClaimed`] if `participant` already claimed.
/// - [`Error::Overflow`]            on arithmetic overflow.
pub fn claim(
    env: &Env,
    participant: Address,
    challenge_id: u64,
) -> Result<ChallengeRefund, Error> {
    extend_instance_ttl(env);
    participant.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    let key = DataKey::Refund(challenge_id);
    let mut record: ChallengeRefund = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::RefundNotConfigured)?;
    bump(env, &key);

    let mut p = load_participant(env, challenge_id, participant.clone())
        .ok_or(Error::NotAParticipant)?;
    // A settled participant of a cancelled challenge is precisely one whose
    // refund was already paid; `payout` holds the amount.
    if p.settled {
        return Err(Error::RefundAlreadyClaimed);
    }

    let amount = p.stake.checked_add(p.saved).ok_or(Error::Overflow)?;
    if amount > 0 {
        token::Client::new(env, &challenge.config.token).transfer(
            &env.current_contract_address(),
            &participant,
            &amount,
        );
    }

    p.settled = true;
    p.payout = amount;
    save_participant(env, challenge_id, &p);

    let now = env.ledger().timestamp();
    record.claimed_count = record
        .claimed_count
        .checked_add(1)
        .ok_or(Error::Overflow)?;
    record.refunded_amount = record
        .refunded_amount
        .checked_add(amount)
        .ok_or(Error::Overflow)?;
    if record.claimed_count >= record.participant_count {
        record.completed = true;
        record.completed_at = now;
    }
    env.storage().persistent().set(&key, &record);
    bump(env, &key);

    env.events().publish(
        (Symbol::new(env, "RefundClaimed"), challenge_id),
        (
            challenge_id,
            participant,
            amount,
            record.refunded_amount,
            now,
        ),
    );
    Ok(record)
}

/// Read a challenge's refund record, if the challenge was cancelled.
pub fn get(env: &Env, challenge_id: u64) -> Option<ChallengeRefund> {
    let key = DataKey::Refund(challenge_id);
    let record = env.storage().persistent().get(&key);
    if record.is_some() {
        bump(env, &key);
    }
    record
}
