//! Category tags tests (#729).

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{Address, Env, String};

use crate::{
    ChallengeConfig, ChallengeContract, ChallengeContractClient, ChallengeKind, Error,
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
fn add_and_remove_category_succeeds_for_creator() {
    let (env, client, creator, id) = setup();
    let tag = String::from_str(&env, "fitness");

    let tags = client.add_category(&creator, &id, &tag);
    assert_eq!(tags.len(), 1);
    assert_eq!(tags.get(0).unwrap(), tag);
    assert!(!env.events().all().is_empty());

    let remaining = client.remove_category(&creator, &id, &tag);
    assert_eq!(remaining.len(), 0);
}

#[test]
fn unauthorized_caller_rejected() {
    let (env, client, _creator, id) = setup();
    let intruder = Address::generate(&env);
    let tag = String::from_str(&env, "savings");

    let res = client.try_add_category(&intruder, &id, &tag);
    assert_eq!(res, Err(Ok(Error::Unauthorized)));
}

#[test]
fn invalid_and_duplicate_tags_rejected() {
    let (env, client, creator, id) = setup();
    let empty = String::from_str(&env, "");
    assert_eq!(
        client.try_add_category(&creator, &id, &empty),
        Err(Ok(Error::InvalidParameters))
    );

    let tag = String::from_str(&env, "daily");
    client.add_category(&creator, &id, &tag);
    assert_eq!(
        client.try_add_category(&creator, &id, &tag),
        Err(Ok(Error::InvalidParameters))
    );
}
