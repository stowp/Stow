//! Referral entries for savings challenges.

use soroban_sdk::{contracttype, symbol_short, Address, Env};

use crate::{bump, load_challenge, DataKey, Error};

/// Recorded referral for a participant in a challenge.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReferralEntry {
    pub challenge_id: u64,
    pub referrer: Address,
    pub referee: Address,
    pub bonus: i128,
    pub credited: bool,
}

/// Register a referral entry for a challenge.
///
/// The referrer must authorize the call and cannot refer themselves. Emits a
/// `ReferralRegistered` event.
pub fn register_referral(
    env: &Env,
    referrer: Address,
    challenge_id: u64,
    referee: Address,
    bonus: i128,
) -> Result<ReferralEntry, Error> {
    referrer.require_auth();

    let _ = load_challenge(env, challenge_id)?;

    if referrer == referee || bonus <= 0 {
        return Err(Error::InvalidParameters);
    }

    let key = DataKey::Referral(challenge_id, referee.clone());
    if env.storage().persistent().has(&key) {
        return Err(Error::AlreadyJoined);
    }

    let entry = ReferralEntry {
        challenge_id,
        referrer: referrer.clone(),
        referee: referee.clone(),
        bonus,
        credited: false,
    };
    env.storage().persistent().set(&key, &entry);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("ref_reg"), challenge_id), (referrer, referee));

    Ok(entry)
}

/// Credit a registered referral bonus.
///
/// Only the challenge creator may credit a referral. Emits a
/// `ReferralCredited` event.
pub fn credit_referral(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    referee: Address,
) -> Result<ReferralEntry, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    let key = DataKey::Referral(challenge_id, referee.clone());
    let mut entry: ReferralEntry = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;

    if entry.credited {
        return Err(Error::AlreadySettled);
    }

    entry.credited = true;
    env.storage().persistent().set(&key, &entry);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("ref_crd"), challenge_id), (referee, entry.bonus));

    Ok(entry)
}
