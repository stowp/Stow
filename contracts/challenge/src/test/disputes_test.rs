//! Dispute resolution tests (#728).

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{Address, Env, String};

use crate::{
    ChallengeConfig, ChallengeContract, ChallengeContractClient, ChallengeKind, DisputeStatus,
    Error,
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
fn raise_and_resolve_dispute_succeeds() {
    let (env, client, creator, id) = setup();
    let alice = Address::generate(&env);
    let reason = String::from_str(&env, "missed update");

    let raised = client.raise_dispute(&alice, &id, &reason);
    assert_eq!(raised.status, DisputeStatus::Open);
    assert!(!env.events().all().is_empty());

    let resolved = client.resolve_dispute(&creator, &id, &true);
    assert_eq!(resolved.status, DisputeStatus::Resolved);
}

#[test]
fn empty_reason_and_unauthorized_resolve_rejected() {
    let (env, client, _creator, id) = setup();
    let alice = Address::generate(&env);
    let empty = String::from_str(&env, "");

    assert_eq!(
        client.try_raise_dispute(&alice, &id, &empty),
        Err(Ok(Error::InvalidParameters))
    );

    let reason = String::from_str(&env, "score issue");
    client.raise_dispute(&alice, &id, &reason);
    assert_eq!(
        client.try_resolve_dispute(&alice, &id, &false),
        Err(Ok(Error::Unauthorized))
    );
}
