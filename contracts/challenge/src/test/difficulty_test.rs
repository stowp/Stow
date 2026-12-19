//! Difficulty tiers tests (#715).

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{Address, Env};

use crate::{
    ChallengeConfig, ChallengeContract, ChallengeContractClient, ChallengeKind, Difficulty, Error,
};

const DAY: u64 = 86_400;
const START: u64 = 1_000_000;

fn setup<'a>() -> (Env, ChallengeContractClient<'a>, Address, u64) {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|l| l.timestamp = START);
    let client = ChallengeContractClient::new(&env, &env.register(ChallengeContract, ()));
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let creator = Address::generate(&env);
    let config = ChallengeConfig {
        token,
        kind: ChallengeKind::TotalSaved,
        target: 5_000,
        entry_fee: 1_000,
        penalty_bps: 2_000,
        deadline: START + 7 * DAY,
        period: DAY,
        min_participants: 1,
        max_participants: 10,
    };
    let id = client.create_challenge(&creator, &config);
    (env, client, creator, id)
}

#[test]
fn set_and_get_difficulty_succeeds() {
    let (env, client, creator, id) = setup();

    let set = client.set_difficulty(&creator, &id, &Difficulty::Hard);
    assert_eq!(set, Difficulty::Hard);
    assert!(!env.events().all().is_empty());

    let got = client.get_difficulty(&id);
    assert_eq!(got, Difficulty::Hard);
}

#[test]
fn unauthorized_caller_rejected() {
    let (env, client, _creator, id) = setup();
    let intruder = Address::generate(&env);

    assert_eq!(
        client.try_set_difficulty(&intruder, &id, &Difficulty::Easy),
        Err(Ok(Error::Unauthorized))
    );
}

#[test]
fn get_difficulty_before_set_returns_not_found() {
    let (_env, client, _creator, id) = setup();

    assert_eq!(client.try_get_difficulty(&id), Err(Ok(Error::NotFound)));
}
