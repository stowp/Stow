//! Join deadline tests (#717).
//!
//! Covers: configuration by the creator only, the timestamp invariants
//! (future, within the challenge deadline, not after enforcement, not on a
//! closed challenge), persisted deadline state, `check_deadline` reporting
//! the state and completing (enforcing) it exactly once, joins closing at the
//! join deadline while deposits stay open until the challenge deadline, and
//! the `DeadlineSet` / `DeadlineEnforced` event payloads.

extern crate std;

use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::{token, Address, Env, Symbol, TryFromVal, Val};

use crate::{
    ChallengeConfig, ChallengeContract, ChallengeContractClient, ChallengeKind, ChallengeStatus,
    Error,
};

const DAY: u64 = 86_400;
const START: u64 = 1_000_000;
const STAKE: i128 = 1_000;

struct Ctx<'a> {
    env: Env,
    client: ChallengeContractClient<'a>,
    token: Address,
}

fn setup<'a>() -> Ctx<'a> {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|l| l.timestamp = START);
    let client = ChallengeContractClient::new(&env, &env.register(ChallengeContract, ()));
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    Ctx { env, client, token }
}

impl Ctx<'_> {
    fn config(&self) -> ChallengeConfig {
        ChallengeConfig {
            token: self.token.clone(),
            kind: ChallengeKind::TotalSaved,
            target: 5_000,
            entry_fee: STAKE,
            penalty_bps: 2_000, // 20%
            deadline: START + 7 * DAY,
            period: DAY,
            min_participants: 2,
            max_participants: 10,
        }
    }

    fn create(&self, config: &ChallengeConfig) -> u64 {
        self.client
            .create_challenge(&Address::generate(&self.env), config)
    }

    fn funded(&self, amount: i128) -> Address {
        let who = Address::generate(&self.env);
        token::StellarAssetClient::new(&self.env, &self.token).mint(&who, &amount);
        who
    }

    fn joined(&self, id: u64, funds: i128) -> Address {
        let who = self.funded(funds);
        self.client.join(&who, &id);
        who
    }

    fn balance(&self, who: &Address) -> i128 {
        token::Client::new(&self.env, &self.token).balance(who)
    }

    fn advance(&self, seconds: u64) {
        self.env.ledger().with_mut(|l| l.timestamp += seconds);
    }

    fn end(&self, id: u64) {
        let deadline = self.client.get_challenge(&id).config.deadline;
        self.env.ledger().with_mut(|l| l.timestamp = deadline);
    }

    /// Whether any invocation emitted an event whose first topic is `name`,
    /// paired with the given challenge id.
    fn emitted(&self, name: &str, id: u64) -> bool {
        self.count(name, id) > 0
    }

    /// How many events whose first topic is `name` were emitted, paired with
    /// the given challenge id.
    fn count(&self, name: &str, id: u64) -> u32 {
        let topic = Symbol::new(&self.env, name);
        self.env
            .events()
            .all()
            .iter()
            .filter(|(contract, topics, _)| {
                *contract == self.client.address
                    && topics.len() == 2
                    && topics
                        .get(0)
                        .and_then(|v| Symbol::try_from_val(&self.env, &v).ok())
                        == Some(topic.clone())
                    && topics
                        .get(1)
                        .and_then(|v| u64::try_from_val(&self.env, &v).ok())
                        == Some(id)
            })
            .count() as u32
    }

    /// Data tuple of the `name` event: first field decoded as u64 (it is the
    /// challenge id for both deadline events).
    fn data_head(&self, name: &str) -> Option<u64> {
        let topic = Symbol::new(&self.env, name);
        self.env
            .events()
            .all()
            .iter()
            .find_map(|(contract, topics, data)| {
                if contract != self.client.address
                    || topics
                        .get(0)
                        .and_then(|v| Symbol::try_from_val(&self.env, &v).ok())
                        != Some(topic.clone())
                {
                    return None;
                }
                let vals: soroban_sdk::Vec<Val> =
                    soroban_sdk::Vec::try_from_val(&self.env, &data).ok()?;
                vals.get(0)
                    .and_then(|v| u64::try_from_val(&self.env, &v).ok())
            })
    }
}

// ── Configuration ──────────────────────────────────────────────────────────

#[test]
fn creator_sets_a_join_deadline_that_is_stored_and_emitted() {
    let c = setup();
    let creator = Address::generate(&c.env);
    let id = c.client.create_challenge(&creator, &c.config());

    c.client
        .set_join_deadline(&creator, &id, &(START + 2 * DAY));
    assert!(c.emitted("DeadlineSet", id));
    assert_eq!(c.data_head("DeadlineSet"), Some(id));

    let deadline = c.client.get_join_deadline(&id).unwrap();
    assert_eq!(deadline.challenge_id, id);
    assert_eq!(deadline.deadline, START + 2 * DAY);
    assert_eq!(deadline.set_at, START);
    assert!(!deadline.enforced);
    assert_eq!(deadline.enforced_at, 0);

    // A second challenge carries no deadline state of its own.
    let id2 = c.client.create_challenge(&creator, &c.config());
    assert!(c.client.get_join_deadline(&id2).is_none());
}

#[test]
fn only_the_creator_may_set_a_join_deadline() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;

    let stranger = Address::generate(&c.env);
    assert_eq!(
        c.client
            .try_set_join_deadline(&stranger, &id, &(START + 2 * DAY)),
        Err(Ok(Error::Unauthorized))
    );
    assert!(c.client.get_join_deadline(&id).is_none());

    c.client.set_join_deadline(&creator, &id, &(START + 2 * DAY));
    assert!(c.client.get_join_deadline(&id).is_some());
}

#[test]
fn invalid_deadlines_are_rejected() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;

    // Not in the future.
    assert_eq!(
        c.client.try_set_join_deadline(&creator, &id, &START),
        Err(Ok(Error::InvalidTimestamp))
    );
    assert_eq!(
        c.client.try_set_join_deadline(&creator, &id, &(START - 1)),
        Err(Ok(Error::InvalidTimestamp))
    );
    // Past the challenge's own deadline: a join deadline may only narrow
    // the window.
    assert_eq!(
        c.client
            .try_set_join_deadline(&creator, &id, &(START + 8 * DAY)),
        Err(Ok(Error::InvalidParameters))
    );
    // Unknown challenge.
    assert_eq!(
        c.client
            .try_set_join_deadline(&creator, &99, &(START + 2 * DAY)),
        Err(Ok(Error::NotFound))
    );
    // Nothing above was persisted.
    assert!(c.client.get_join_deadline(&id).is_none());
}

#[test]
fn join_deadline_can_be_reset_until_enforced() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;

    c.client.set_join_deadline(&creator, &id, &(START + DAY));
    c.client
        .set_join_deadline(&creator, &id, &(START + 3 * DAY));
    let deadline = c.client.get_join_deadline(&id).unwrap();
    assert_eq!(deadline.deadline, START + 3 * DAY);
    assert_eq!(deadline.set_at, START);
    assert!(!deadline.enforced);

    // Once the deadline takes effect, it is immutable.
    c.advance(3 * DAY);
    assert_eq!(
        c.client.check_deadline(&id).enforced,
        true,
        "the deadline is enforced at its timestamp"
    );
    assert_eq!(
        c.client
            .try_set_join_deadline(&creator, &id, &(START + 4 * DAY)),
        Err(Ok(Error::DeadlineAlreadyEnforced))
    );
}

#[test]
fn join_deadline_cannot_be_set_on_a_closed_challenge() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    let bob = c.joined(id, 10_000);
    c.end(id);
    c.client.settle(&id, &alice);
    c.client.settle(&id, &bob);
    assert_eq!(c.client.get_challenge(&id).status, ChallengeStatus::Closed);

    let creator = c.client.get_challenge(&id).creator;
    assert_eq!(
        c.client
            .try_set_join_deadline(&creator, &id, &(START + 8 * DAY)),
        Err(Ok(Error::ChallengeClosed))
    );
}

// ── Check / enforcement ───────────────────────────────────────────────────

#[test]
fn check_deadline_reports_and_completes_the_state() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;
    c.client.set_join_deadline(&creator, &id, &(START + 2 * DAY));

    // Before the timestamp: reported, but not completed.
    let deadline = c.client.check_deadline(&id);
    assert_eq!(deadline.deadline, START + 2 * DAY);
    assert!(!deadline.enforced);
    assert_eq!(deadline.enforced_at, 0);
    assert!(!c.emitted("DeadlineEnforced", id));

    // At the timestamp: completed exactly once, with the event carrying it.
    // (The env event log only reaches back to the latest invocation, so the
    // counts are taken straight after the calls that emit.)
    c.advance(2 * DAY);
    let deadline = c.client.check_deadline(&id);
    assert!(deadline.enforced);
    assert_eq!(deadline.enforced_at, START + 2 * DAY);
    assert_eq!(c.count("DeadlineEnforced", id), 1);
    assert_eq!(c.data_head("DeadlineEnforced"), Some(id));

    // Later calls read the completed state back and emit nothing further.
    c.advance(DAY);
    let deadline = c.client.check_deadline(&id);
    assert!(deadline.enforced);
    assert_eq!(deadline.enforced_at, START + 2 * DAY);
    assert_eq!(c.count("DeadlineEnforced", id), 0);
}

#[test]
fn check_deadline_requires_a_configured_deadline_and_a_real_challenge() {
    let c = setup();
    let id = c.create(&c.config());

    assert_eq!(
        c.client.try_check_deadline(&id),
        Err(Ok(Error::DeadlineNotSet))
    );
    assert_eq!(c.client.try_check_deadline(&99), Err(Ok(Error::NotFound)));
}

// ── Enforcement on join ───────────────────────────────────────────────────

#[test]
fn joins_close_at_the_join_deadline_while_deposits_stay_open() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;

    let winner = c.joined(id, 10_000);
    let loser = c.joined(id, 10_000);
    c.client
        .set_join_deadline(&creator, &id, &(START + 2 * DAY));

    // The roster is closed from the join deadline on...
    c.advance(2 * DAY);
    assert_eq!(
        c.client.try_join(&c.funded(10_000), &id),
        Err(Ok(Error::ChallengeEnded))
    );
    assert_eq!(c.client.get_challenge(&id).participant_count, 2);

    // ...but saving stays open until the challenge's own deadline, and the
    // deadline completes (enforced event included).
    c.client.deposit(&winner, &id, &5_000);
    c.client.deposit(&loser, &id, &1_000);
    assert!(c.client.check_deadline(&id).enforced);
    assert!(c.emitted("DeadlineEnforced", id));

    // Settlement still pays out as usual after the full deadline: the winner
    // also takes the loser's 20% penalty as the prize share.
    c.end(id);
    assert_eq!(c.client.settle(&id, &winner), STAKE + 5_000 + 200);
    assert_eq!(c.client.settle(&id, &loser), STAKE - 200 + 1_000);
    assert_eq!(c.client.get_challenge(&id).status, ChallengeStatus::Closed);
    assert_eq!(c.balance(&c.client.address), 0);
}

#[test]
fn joins_stay_open_until_a_set_deadline_passes() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;
    c.client.set_join_deadline(&creator, &id, &(START + 2 * DAY));

    // The deadline alone does not close anything while it is still ahead.
    c.advance(DAY);
    let late = c.joined(id, 10_000);
    assert_eq!(c.client.get_challenge(&id).participant_count, 1);
    assert_eq!(c.balance(&late), 10_000 - STAKE);
    assert!(!c.client.check_deadline(&id).enforced);
}
