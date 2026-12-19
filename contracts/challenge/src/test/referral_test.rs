//! Referral entries tests (#732).

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{Address, Env};

use crate::{ChallengeConfig, ChallengeContract, ChallengeContractClient, ChallengeKind, Error};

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
    let id = client.create_challenge(
        &creator,
        &ChallengeConfig {
            token,
            kind: ChallengeKind::TotalSaved,
            target: 5_000,
            entry_fee: 1_000,
            penalty_bps: 2_000,
            deadline: START + 7 * DAY,
            period: DAY,
            min_participants: 1,
            max_participants: 10,
        },
    );
    (env, client, creator, id)
}

#[test]
fn register_and_credit_referral_succeeds() {
    let (env, client, creator, id) = setup();
    let referrer = Address::generate(&env);
    let referee = Address::generate(&env);

    let entry = client.register_referral(&referrer, &id, &referee, &100);
    assert!(!entry.credited);
    assert!(!env.events().all().is_empty());

    let credited = client.credit_referral(&creator, &id, &referee);
    assert!(credited.credited);
}

#[test]
fn self_referral_and_unauthorized_credit_rejected() {
    let (env, client, _creator, id) = setup();
    let alice = Address::generate(&env);
    let bob = Address::generate(&env);

    assert_eq!(
        client.try_register_referral(&alice, &id, &alice, &100),
        Err(Ok(Error::InvalidParameters))
    );

    client.register_referral(&alice, &id, &bob, &100);
    assert_eq!(
        client.try_credit_referral(&alice, &id, &bob),
        Err(Ok(Error::Unauthorized))
    );
}
