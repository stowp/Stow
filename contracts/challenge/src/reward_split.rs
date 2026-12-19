//! Reward pool split — drain a challenge's prize pool to chosen recipients.
//!
//! By default the prize pool (the penalties taken from unsuccessful
//! participants) is shared equally among the winners as they settle. The
//! creator can instead earmark the pool for arbitrary recipients — sponsors,
//! a treasury, a charity — by calling [`configure`] with a list of recipient
//! addresses and a parallel list of shares in basis points summing to exactly
//! 10 000. While a split is configured:
//!
//! - [`crate::ChallengeContract::settle`] returns stakes and savings as
//!   usual, but winners no longer receive a prize share — the whole pool is
//!   reserved for the split, so it can never be paid twice.
//! - [`distribute`] pays the still-unpaid pool (`prize_pool − prize_paid`)
//!   to the recipients, each getting `pool × bps / 10_000` rounded down.
//!   The rounding remainder goes to the last recipient, mirroring how the
//!   last winner settles under the default path, so the pool is drained
//!   exactly and the contract keeps no dust.
//!
//! Distribution is permissionless once the deadline has passed (any signed
//! `caller` may trigger it); funds only ever go to the recorded recipients.

use soroban_sdk::{token, Address, Env, Symbol, Vec};

use crate::types::{DataKey, Error, RewardSplit};
use crate::{
    bump, extend_instance_ttl, finalize, load_challenge, save_challenge, ChallengeStatus,
    BPS_DENOMINATOR,
};

/// 100% of the pool, in basis points. Shares must sum to exactly this.
pub const TOTAL_SHARE_BPS: u32 = 10_000;

/// Upper bound on recipients per split, keeping distribution bounded.
pub const MAX_SPLIT_RECIPIENTS: u32 = 20;

/// Configure (or reconfigure) the reward pool split for a challenge.
///
/// Creator-only; callable while the challenge is not yet fully settled and
/// its split has not been distributed yet. Reconfiguration replaces the
/// recipients and shares wholesale.
///
/// # Errors
/// - [`Error::NotFound`]                 if the challenge does not exist.
/// - [`Error::Unauthorized`]              if `creator` did not create the challenge.
/// - [`Error::ChallengeClosed`]           if the challenge is fully settled
///                                        or cancelled.
/// - [`Error::SplitAlreadyDistributed`]   if the pool was already paid out.
/// - [`Error::InvalidSplit`]              if the share list is malformed.
pub fn configure(
    env: &Env,
    creator: Address,
    challenge_id: u64,
    recipients: Vec<Address>,
    shares_bps: Vec<u32>,
) -> Result<(), Error> {
    extend_instance_ttl(env);
    creator.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if challenge.creator != creator {
        return Err(Error::Unauthorized);
    }
    // A closed challenge has already refunded or paid out everything, and
    // a cancelled one belongs to the refund path; in both cases there is no
    // pool left to split.
    if challenge.status == ChallengeStatus::Closed
        || challenge.status == ChallengeStatus::Cancelled
    {
        return Err(Error::ChallengeClosed);
    }
    let key = DataKey::RewardSplit(challenge_id);
    let existing: Option<RewardSplit> = env.storage().persistent().get(&key);
    if let Some(existing) = existing {
        if existing.distributed {
            return Err(Error::SplitAlreadyDistributed);
        }
    }

    validate(&recipients, &shares_bps)?;

    let split = RewardSplit {
        challenge_id,
        recipients,
        shares_bps,
        configured_at: env.ledger().timestamp(),
        distributed: false,
        distributed_at: 0,
        total_paid: 0,
    };
    env.storage().persistent().set(&key, &split);
    bump(env, &key);

    env.events().publish(
        (Symbol::new(env, "SplitConfigured"), challenge_id),
        (
            challenge_id,
            creator,
            split.recipients.clone(),
            split.shares_bps.clone(),
            env.ledger().timestamp(),
        ),
    );
    Ok(())
}

/// Check a recipient/share list: non-empty, at most [`MAX_SPLIT_RECIPIENTS`]
/// entries, parallel lengths, no zero share, no duplicate recipient, and a
/// sum of exactly [`TOTAL_SHARE_BPS`].
pub fn validate(recipients: &Vec<Address>, shares_bps: &Vec<u32>) -> Result<(), Error> {
    let len = recipients.len();
    if len == 0 || len > MAX_SPLIT_RECIPIENTS || len != shares_bps.len() {
        return Err(Error::InvalidSplit);
    }

    let mut total: u32 = 0;
    for i in 0..len {
        let share = shares_bps.get_unchecked(i);
        if share == 0 {
            return Err(Error::InvalidSplit);
        }
        total = total.checked_add(share).ok_or(Error::InvalidSplit)?;

        let addr = recipients.get_unchecked(i);
        for j in (i + 1)..len {
            if recipients.get_unchecked(j) == addr {
                return Err(Error::InvalidSplit);
            }
        }
    }

    if total != TOTAL_SHARE_BPS {
        return Err(Error::InvalidSplit);
    }
    Ok(())
}

/// Pay the challenge's remaining reward pool to the configured recipients.
///
/// Permissionless (any signed `caller`) once the deadline has passed. Marks
/// the split distributed, zeroes the unpaid pool and returns the total paid.
///
/// # Errors
/// - [`Error::NotFound`]                 if the challenge does not exist.
/// - [`Error::ChallengeNotEnded`]        if the deadline has not passed.
/// - [`Error::ChallengeClosed`]          if the challenge was cancelled.
/// - [`Error::SplitNotConfigured`]       if no split was configured.
/// - [`Error::SplitAlreadyDistributed`]  if the pool was already paid out.
/// - [`Error::Overflow`]                 on arithmetic overflow.
pub fn distribute(env: &Env, caller: Address, challenge_id: u64) -> Result<i128, Error> {
    extend_instance_ttl(env);
    caller.require_auth();

    let mut challenge = load_challenge(env, challenge_id)?;
    // A cancelled challenge holds only refund money: there is no pool to
    // distribute on top of the stakes and savings owed to participants.
    if challenge.status == ChallengeStatus::Cancelled {
        return Err(Error::ChallengeClosed);
    }
    if env.ledger().timestamp() < challenge.config.deadline {
        return Err(Error::ChallengeNotEnded);
    }

    let key = DataKey::RewardSplit(challenge_id);
    let mut split: RewardSplit = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::SplitNotConfigured)?;
    bump(env, &key);
    if split.distributed {
        return Err(Error::SplitAlreadyDistributed);
    }

    // Fix the outcome first so `prize_pool` is meaningful.
    if challenge.status == ChallengeStatus::Open {
        finalize(env, &mut challenge)?;
    }

    let pool = challenge
        .prize_pool
        .checked_sub(challenge.prize_paid)
        .ok_or(Error::Overflow)?;

    // First pass: total of the floor shares, to size the remainder.
    let mut floor_total: i128 = 0;
    for i in 0..split.shares_bps.len() {
        let share = pool
            .checked_mul(i128::from(split.shares_bps.get_unchecked(i)))
            .ok_or(Error::Overflow)?
            / BPS_DENOMINATOR;
        floor_total = floor_total.checked_add(share).ok_or(Error::Overflow)?;
    }
    let remainder = pool.checked_sub(floor_total).ok_or(Error::Overflow)?;

    // Second pass: transfer each share, adding the rounding remainder to the
    // last recipient so the pool is drained exactly.
    let now = env.ledger().timestamp();
    let contract = env.current_contract_address();
    let token = token::Client::new(env, &challenge.config.token);
    let last = split.shares_bps.len().saturating_sub(1);
    for i in 0..split.recipients.len() {
        let mut amount = pool
            .checked_mul(i128::from(split.shares_bps.get_unchecked(i)))
            .ok_or(Error::Overflow)?
            / BPS_DENOMINATOR;
        if i == last {
            amount = amount.checked_add(remainder).ok_or(Error::Overflow)?;
        }
        if amount == 0 {
            continue;
        }
        token.transfer(&contract, &split.recipients.get_unchecked(i), &amount);
    }

    // The pool is now fully paid: record it both on the split and on the
    // challenge, so `settle` can never pay it again.
    challenge.prize_paid = challenge.prize_pool;
    save_challenge(env, &challenge);

    split.distributed = true;
    split.distributed_at = now;
    split.total_paid = pool;
    env.storage().persistent().set(&key, &split);
    bump(env, &key);

    env.events().publish(
        (Symbol::new(env, "RewardsDistributed"), challenge_id),
        (
            challenge_id,
            caller,
            pool,
            split.recipients.clone(),
            split.shares_bps.clone(),
            now,
        ),
    );
    Ok(pool)
}

/// Whether a split is configured for the challenge (distributed or not).
pub fn is_configured(env: &Env, challenge_id: u64) -> bool {
    env.storage()
        .persistent()
        .has(&DataKey::RewardSplit(challenge_id))
}

/// Read a challenge's reward split, if one is configured.
pub fn get(env: &Env, challenge_id: u64) -> Option<RewardSplit> {
    let key = DataKey::RewardSplit(challenge_id);
    let split = env.storage().persistent().get(&key);
    if split.is_some() {
        bump(env, &key);
    }
    split
}
