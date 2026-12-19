//! Recurring schedule tests (#730).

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
fn set_and_trigger_recurrence_succeeds() {
    let (env, client, creator, id) = setup();

    let schedule = client.set_recurrence(&creator, &id, &DAY, &3);
    assert_eq!(schedule.current_round, 1);
    assert!(!env.events().all().is_empty());

    env.ledger().with_mut(|l| l.timestamp = START + DAY);
    let next = client.trigger_next_round(&creator, &id);
    assert_eq!(next.current_round, 2);
}

#[test]
fn unauthorized_and_early_trigger_rejected() {
    let (env, client, creator, id) = setup();
    let intruder = Address::generate(&env);

    assert_eq!(
        client.try_set_recurrence(&intruder, &id, &DAY, &3),
        Err(Ok(Error::Unauthorized))
    );

    client.set_recurrence(&creator, &id, &DAY, &3);
    assert_eq!(
        client.try_trigger_next_round(&creator, &id),
        Err(Ok(Error::InvalidTimestamp))
    );
}
