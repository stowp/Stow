//! Dropout penalty tests (#721).

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{token, Address, Env};

use crate::{
    ChallengeConfig, ChallengeContract, ChallengeContractClient, ChallengeKind, Error,
};

const DAY: u64 = 86_400;
const START: u64 = 1_000_000;
const STAKE: i128 = 1_000;

fn setup<'a>() -> (Env, ChallengeContractClient<'a>, Address, Address, u64) {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|l| l.timestamp = START);
    let client = ChallengeContractClient::new(&env, &env.register(ChallengeContract, ()));
    let token_addr = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let sac = token::StellarAssetClient::new(&env, &token_addr);
    let creator = Address::generate(&env);
    let alice = Address::generate(&env);
    sac.mint(&alice, &10_000);

    let config = ChallengeConfig {
        token: token_addr,
        kind: ChallengeKind::TotalSaved,
        target: 5_000,
        entry_fee: STAKE,
        penalty_bps: 2_000,
        deadline: START + 7 * DAY,
        period: DAY,
        min_participants: 1,
        max_participants: 10,
    };
    let id = client.create_challenge(&creator, &config);
    client.join(&id, &alice);
    (env, client, creator, alice, id)
}

#[test]
fn set_and_apply_dropout_penalty_succeeds() {
    let (env, client, creator, alice, id) = setup();

    let bps = client.set_dropout_penalty(&creator, &id, &2_500);
    assert_eq!(bps, 2_500);
    assert!(!env.events().all().is_empty());

    let deducted = client.apply_dropout_penalty(&creator, &id, &alice);
    assert_eq!(deducted, 250);
}

#[test]
fn unauthorized_caller_rejected() {
    let (env, client, _creator, _alice, id) = setup();
    let intruder = Address::generate(&env);

    assert_eq!(
        client.try_set_dropout_penalty(&intruder, &id, &1_000),
        Err(Ok(Error::Unauthorized))
    );
}

#[test]
fn invalid_penalty_bps_rejected() {
    let (_env, client, creator, _alice, id) = setup();

    assert_eq!(
        client.try_set_dropout_penalty(&creator, &id, &10_001),
        Err(Ok(Error::InvalidParameters))
    );
}

#[test]
fn apply_to_non_participant_rejected() {
    let (env, client, creator, _alice, id) = setup();
    let stranger = Address::generate(&env);
    client.set_dropout_penalty(&creator, &id, &1_000);

    assert_eq!(
        client.try_apply_dropout_penalty(&creator, &id, &stranger),
        Err(Ok(Error::NotAParticipant))
    );
}
