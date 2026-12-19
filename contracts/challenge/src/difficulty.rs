//! Difficulty tiers for savings challenges.

use soroban_sdk::{contracttype, symbol_short, Address, Env};

use crate::{bump, load_challenge, DataKey, Error};

/// Difficulty tier assigned to a challenge.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Difficulty {
    Easy = 1,
    Medium = 2,
    Hard = 3,
    Extreme = 4,
}

/// Set the difficulty tier for a challenge.
///
/// Only the challenge creator may set the difficulty tier. Stores the value in
/// persistent storage and emits a `DifficultySet` event.
pub fn set_difficulty(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    difficulty: Difficulty,
) -> Result<Difficulty, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    let key = DataKey::Difficulty(challenge_id);
    env.storage().persistent().set(&key, &difficulty);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("diff_set"), challenge_id), difficulty);

    Ok(difficulty)
}

/// Query the difficulty tier for a challenge.
///
/// Returns [`Error::NotFound`] if no difficulty tier has been set. Emits a
/// `DifficultyQueried` event.
pub fn get_difficulty(env: &Env, challenge_id: u64) -> Result<Difficulty, Error> {
    let _ = load_challenge(env, challenge_id)?;

    let key = DataKey::Difficulty(challenge_id);
    let difficulty: Difficulty = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;
    bump(env, &key);

    env.events()
        .publish((symbol_short!("diff_qry"), challenge_id), difficulty);

    Ok(difficulty)
}
