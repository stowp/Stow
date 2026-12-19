//! Category tags for savings challenges.

use soroban_sdk::{symbol_short, Address, Env, String, Vec};

use crate::{bump, load_challenge, DataKey, Error};

/// Maximum number of category tags allowed per challenge.
pub const MAX_CATEGORIES: u32 = 10;

/// Maximum byte length of a single category tag.
pub const MAX_CATEGORY_LEN: u32 = 32;

/// Add a category tag to a challenge.
///
/// Only the challenge creator may add tags. Tags must be non-empty, at most
/// [`MAX_CATEGORY_LEN`] bytes, and unique per challenge up to
/// [`MAX_CATEGORIES`]. Emits a `CategoryAdded` event.
pub fn add_category(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    tag: String,
) -> Result<Vec<String>, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    if tag.is_empty() || tag.len() > MAX_CATEGORY_LEN {
        return Err(Error::InvalidParameters);
    }

    let key = DataKey::Categories(challenge_id);
    let mut tags: Vec<String> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));

    if tags.len() >= MAX_CATEGORIES || tags.contains(&tag) {
        return Err(Error::InvalidParameters);
    }

    tags.push_back(tag.clone());
    env.storage().persistent().set(&key, &tags);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("cat_add"), challenge_id), tag);

    Ok(tags)
}

/// Remove a category tag from a challenge.
///
/// Only the challenge creator may remove tags. Returns [`Error::NotFound`] if
/// the tag is not present. Emits a `CategoryRemoved` event.
pub fn remove_category(
    env: &Env,
    caller: Address,
    challenge_id: u64,
    tag: String,
) -> Result<Vec<String>, Error> {
    caller.require_auth();

    let challenge = load_challenge(env, challenge_id)?;
    if caller != challenge.creator {
        return Err(Error::Unauthorized);
    }

    if tag.is_empty() || tag.len() > MAX_CATEGORY_LEN {
        return Err(Error::InvalidParameters);
    }

    let key = DataKey::Categories(challenge_id);
    let mut tags: Vec<String> = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(Error::NotFound)?;

    let idx = tags.first_index_of(&tag).ok_or(Error::NotFound)?;
    tags.remove(idx);

    env.storage().persistent().set(&key, &tags);
    bump(env, &key);

    env.events()
        .publish((symbol_short!("cat_rm"), challenge_id), tag);

    Ok(tags)
}
