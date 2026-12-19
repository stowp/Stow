//! Manual winner selection for savings challenges.

use soroban_sdk::{symbol_short, Address, Env};

use crate::{bump, load_challenge, load_participant, DataKey, Error};

/// Select a winner for a challenge.
///
/// Only the challenge creator may select a winner, and the chosen address must
/// be a participant in the challenge. Stores the winner in persistent storage
/// and emits a `WinnerSelected` event.
pub fn select_winner(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    winner: Address,
) -> Result<Address, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    if load_participant(env, challenge_id, winner.clone()).is_none() {
        return Err(Error::NotAParticipant);
    }

    let key = DataKey::Winner(challenge_id);
    env.storage().persistent().set(&key, &winner);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("win_sel"), challenge_id), winner.clone());

    Ok(winner)
}

/// Query the selected winner for a challenge.
///
/// Returns [`Error::NotFound`] if no winner has been selected yet. Emits a
/// `WinnerQueried` event.
pub fn get_winner(env: &Env, challenge_id: u64) -> Result<Address, Error> {
    let _ = load_challenge(env, challenge_id)?;

    let key = DataKey::Winner(challenge_id);
    let winner: Address = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;
    bump(env, &key);

    env.events()
        .publish((symbol_short!("win_qry"), challenge_id), winner.clone());

    Ok(winner)
}
