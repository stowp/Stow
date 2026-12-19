//! Premium payment scheduling tests (#733).

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{Address, Env};

use crate::{Error, InsurancePool, InsurancePoolClient, PoolConfig};

const START: u64 = 1_000_000;
const DAY: u64 = 86_400;

fn setup<'a>() -> (Env, InsurancePoolClient<'a>, Address) {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|l| l.timestamp = START);
    let client = InsurancePoolClient::new(&env, &env.register(InsurancePool, ()));
    let admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let oracle = Address::generate(&env);
    client.initialize(&PoolConfig {
        admin: admin.clone(),
        token,
        oracle,
        premium_rate_bps: 500,
        min_coverage_ratio_bps: 10_000,
    });
    (env, client, admin)
}

#[test]
fn schedule_and_pay_premium_succeeds() {
    let (env, client, admin) = setup();
    let payer = Address::generate(&env);

    let scheduled = client.schedule_premium(&admin, &1, &payer, &250, &(START + DAY));
    assert!(!scheduled.paid);
    assert_eq!(scheduled.amount, 250);
    assert!(!env.events().all().is_empty());

    let paid = client.pay_scheduled_premium(&payer, &1);
    assert!(paid.paid);
}

#[test]
fn unauthorized_schedule_rejected() {
    let (env, client, _admin) = setup();
    let intruder = Address::generate(&env);
    let payer = Address::generate(&env);

    assert_eq!(
        client.try_schedule_premium(&intruder, &1, &payer, &250, &(START + DAY)),
        Err(Ok(Error::Unauthorized))
    );
}

#[test]
fn invalid_schedule_rejected() {
    let (env, client, admin) = setup();
    let payer = Address::generate(&env);

    assert_eq!(
        client.try_schedule_premium(&admin, &1, &payer, &0, &(START + DAY)),
        Err(Ok(Error::InvalidAmount))
    );
}
