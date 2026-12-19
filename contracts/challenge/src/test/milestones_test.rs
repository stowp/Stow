//! Progress milestone tests (#719).
//!
//! Covers: pinning by the participant only, the target invariants (positive,
//! live challenge, unknown challenge), persisted milestone state, re-pinning
//! until completed, `complete_milestone` reporting the state and completing
//! the milestone exactly once when savings reach the target, milestones
//! never touching funds or payouts, per-participant and per-challenge
//! isolation, and the `MilestoneAdded` / `MilestoneCompleted` event payloads.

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

    /// Data tuple of the `name` event: first field decoded as u64 (it is
    /// the challenge id for both milestone events).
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

// ── Pinning ───────────────────────────────────────────────────────────────

#[test]
fn participant_pins_a_milestone_that_is_stored_and_emitted() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);

    let milestone = c.client.add_milestone(&alice, &id, &3_000);
    assert!(c.emitted("MilestoneAdded", id));
    assert_eq!(c.data_head("MilestoneAdded"), Some(id));
    assert_eq!(milestone.challenge_id, id);
    assert_eq!(milestone.participant, alice);
    assert_eq!(milestone.target, 3_000);
    assert_eq!(milestone.added_at, START);
    assert!(!milestone.completed);
    assert_eq!(milestone.completed_at, 0);
    assert_eq!(milestone.saved_at_completion, 0);

    // The record is readable back on its own, and no funds moved.
    let stored = c.client.get_milestone(&id, &alice).unwrap();
    assert_eq!(stored, milestone);
    assert_eq!(c.balance(&alice), 10_000 - STAKE);
    assert_eq!(c.balance(&c.client.address), STAKE);

    // Neither another participant nor another challenge carries it.
    let bob = c.joined(id, 10_000);
    assert!(c.client.get_milestone(&id, &bob).is_none());
    let id2 = c.create(&c.config());
    assert!(c.client.get_milestone(&id2, &alice).is_none());
}

#[test]
fn only_participants_may_pin_milestones() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);

    // A stranger who never joined, and the creator alike.
    let stranger = c.funded(10_000);
    let creator = c.client.get_challenge(&id).creator;
    assert_eq!(
        c.client.try_add_milestone(&stranger, &id, &3_000),
        Err(Ok(Error::NotAParticipant))
    );
    assert_eq!(
        c.client.try_add_milestone(&creator, &id, &3_000),
        Err(Ok(Error::NotAParticipant))
    );
    assert!(c.client.get_milestone(&id, &stranger).is_none());

    c.client.add_milestone(&alice, &id, &3_000);
    assert!(c.client.get_milestone(&id, &alice).is_some());
}

#[test]
fn invalid_milestones_are_rejected() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);

    // Non-positive targets.
    assert_eq!(
        c.client.try_add_milestone(&alice, &id, &0),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        c.client.try_add_milestone(&alice, &id, &(-1)),
        Err(Ok(Error::InvalidAmount))
    );
    // Unknown challenge.
    assert_eq!(
        c.client.try_add_milestone(&alice, &99, &3_000),
        Err(Ok(Error::NotFound))
    );
    // Past the deadline: a milestone is a checkpoint on live progress.
    c.end(id);
    assert_eq!(
        c.client.try_add_milestone(&alice, &id, &3_000),
        Err(Ok(Error::ChallengeEnded))
    );
    assert!(c.client.get_milestone(&id, &alice).is_none());
}

#[test]
fn milestones_cannot_be_pinned_on_cancelled_or_closed_challenges() {
    let c = setup();

    // Cancelled: the refund path owns the challenge from then on.
    let cancelled = c.create(&c.config());
    let alice = c.joined(cancelled, 10_000);
    let creator = c.client.get_challenge(&cancelled).creator;
    c.client.cancel_challenge(&creator, &cancelled);
    assert_eq!(
        c.client.try_add_milestone(&alice, &cancelled, &3_000),
        Err(Ok(Error::ChallengeAlreadyCancelled))
    );

    // Fully settled: everything has been paid out already.
    let done = c.create(&c.config());
    let winner = c.joined(done, 10_000);
    let loser = c.joined(done, 10_000);
    c.client.deposit(&winner, &done, &5_000);
    c.end(done);
    c.client.settle(&done, &winner);
    c.client.settle(&done, &loser);
    assert_eq!(
        c.client.get_challenge(&done).status,
        ChallengeStatus::Closed
    );
    assert_eq!(
        c.client.try_add_milestone(&winner, &done, &3_000),
        Err(Ok(Error::ChallengeEnded))
    );
}

#[test]
fn milestones_can_be_re_pinned_until_completed() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);

    c.client.add_milestone(&alice, &id, &2_000);
    let milestone = c.client.add_milestone(&alice, &id, &4_000);
    assert_eq!(milestone.target, 4_000);
    assert_eq!(milestone.added_at, START);
    assert!(!milestone.completed);
    assert_eq!(c.client.get_milestone(&id, &alice).unwrap().target, 4_000);

    // Once completed, the milestone is immutable.
    c.client.deposit(&alice, &id, &4_000);
    c.client.complete_milestone(&alice, &id, &alice);
    assert_eq!(
        c.client.try_add_milestone(&alice, &id, &5_000),
        Err(Ok(Error::MilestoneAlreadyCompleted))
    );
    assert_eq!(c.client.get_milestone(&id, &alice).unwrap().target, 4_000);
}

// ── Completion ────────────────────────────────────────────────────────────

#[test]
fn complete_milestone_reports_and_applies_the_expected_state() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    c.client.add_milestone(&alice, &id, &3_000);

    // Below the target: reported, but not completed.
    c.client.deposit(&alice, &id, &2_000);
    let milestone = c.client.complete_milestone(&alice, &id, &alice);
    assert_eq!(milestone.target, 3_000);
    assert!(!milestone.completed);
    assert_eq!(milestone.completed_at, 0);
    assert_eq!(milestone.saved_at_completion, 0);
    assert!(!c.emitted("MilestoneCompleted", id));

    // Savings cross the target: completed exactly once, with the event
    // carrying it.
    c.advance(DAY);
    c.client.deposit(&alice, &id, &1_500);
    let milestone = c.client.complete_milestone(&alice, &id, &alice);
    assert!(milestone.completed);
    assert_eq!(milestone.completed_at, START + DAY);
    assert_eq!(milestone.saved_at_completion, 3_500);
    assert_eq!(c.count("MilestoneCompleted", id), 1);
    assert_eq!(c.data_head("MilestoneCompleted"), Some(id));
    assert_eq!(c.client.get_milestone(&id, &alice).unwrap(), milestone);

    // Later calls read the completed record back and emit nothing further.
    c.client.deposit(&alice, &id, &500);
    let milestone = c.client.complete_milestone(&alice, &id, &alice);
    assert!(milestone.completed);
    assert_eq!(milestone.saved_at_completion, 3_500);
    assert_eq!(c.count("MilestoneCompleted", id), 0);
}

#[test]
fn only_the_participant_may_complete_their_milestone() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    let bob = c.joined(id, 10_000);
    c.client.add_milestone(&alice, &id, &3_000);
    c.client.add_milestone(&bob, &id, &1_000);
    c.client.deposit(&alice, &id, &5_000);
    c.client.deposit(&bob, &id, &2_000);

    // A stranger completing for alice, and alice completing bob's milestone.
    let stranger = c.funded(10_000);
    assert_eq!(
        c.client.try_complete_milestone(&stranger, &id, &alice),
        Err(Ok(Error::Unauthorized))
    );
    assert_eq!(
        c.client.try_complete_milestone(&alice, &id, &bob),
        Err(Ok(Error::Unauthorized))
    );
    assert!(!c.client.get_milestone(&id, &alice).unwrap().completed);
    assert!(!c.emitted("MilestoneCompleted", id));

    // Both participants remain free to complete their own.
    assert!(c.client.complete_milestone(&alice, &id, &alice).completed);
    assert!(c.client.complete_milestone(&bob, &id, &bob).completed);
}

#[test]
fn completion_requires_a_pinned_milestone_and_a_real_challenge() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    let bob = c.joined(id, 10_000);

    // Nothing pinned by alice; bob never pinned one either.
    assert_eq!(
        c.client.try_complete_milestone(&alice, &id, &alice),
        Err(Ok(Error::MilestoneNotFound))
    );
    assert_eq!(
        c.client.try_complete_milestone(&bob, &id, &bob),
        Err(Ok(Error::MilestoneNotFound))
    );
    // Unknown challenge.
    assert_eq!(
        c.client.try_complete_milestone(&alice, &99, &alice),
        Err(Ok(Error::NotFound))
    );

    // An unpinned milestone stays absent; nothing above was persisted.
    assert!(c.client.get_milestone(&id, &alice).is_none());
}

#[test]
fn milestones_never_touch_funds_or_payouts() {
    let c = setup();
    let id = c.create(&c.config());
    let winner = c.joined(id, 10_000);
    let loser = c.joined(id, 10_000);

    c.client.add_milestone(&winner, &id, &5_000);
    c.client.add_milestone(&loser, &id, &1_000);
    c.client.deposit(&winner, &id, &5_000);
    c.client.deposit(&loser, &id, &1_000);

    // Milestones completed before settlement change no balance...
    assert!(c.client.complete_milestone(&winner, &id, &winner).completed);
    assert!(c.client.complete_milestone(&loser, &id, &loser).completed);
    assert_eq!(c.balance(&winner), 10_000 - STAKE - 5_000);
    assert_eq!(c.balance(&loser), 10_000 - STAKE - 1_000);
    assert_eq!(c.balance(&c.client.address), 2 * STAKE + 6_000);

    // ...and settlement pays out exactly as it would without them: the
    // winner also takes the loser's 20% penalty as the prize share.
    c.end(id);
    assert_eq!(c.client.settle(&id, &winner), STAKE + 5_000 + 200);
    assert_eq!(c.client.settle(&id, &loser), STAKE - 200 + 1_000);
    assert_eq!(c.balance(&c.client.address), 0);
}

#[test]
fn milestones_complete_from_final_progress_until_the_challenge_closes() {
    let c = setup();
    let id = c.create(&c.config());
    let winner = c.joined(id, 10_000);
    let loser = c.joined(id, 10_000);
    c.client.add_milestone(&winner, &id, &5_000);
    c.client.deposit(&winner, &id, &5_000);

    // The deadline passed but nothing settled yet: the progress is final,
    // and the milestone still completes from it.
    c.end(id);
    assert!(c.client.complete_milestone(&winner, &id, &winner).completed);
    assert_eq!(
        c.client
            .get_milestone(&id, &winner)
            .unwrap()
            .saved_at_completion,
        5_000
    );

    // Once every participant has settled, the milestone state is frozen.
    c.client.settle(&id, &winner);
    c.client.settle(&id, &loser);
    assert_eq!(
        c.client.try_complete_milestone(&winner, &id, &winner),
        Err(Ok(Error::ChallengeClosed))
    );

    // The read still works, pinned milestone or not.
    assert!(c.client.get_milestone(&id, &winner).is_some());
    assert!(c.client.get_milestone(&id, &loser).is_none());
}

#[test]
fn milestones_track_each_participant_separately() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    let bob = c.joined(id, 10_000);

    // Different targets, different progress: each record stands alone.
    let alice_milestone = c.client.add_milestone(&alice, &id, &4_000);
    let bob_milestone = c.client.add_milestone(&bob, &id, &1_000);
    assert_ne!(alice_milestone.target, bob_milestone.target);

    c.client.deposit(&bob, &id, &1_000);
    assert!(c.client.complete_milestone(&bob, &id, &bob).completed);
    // The env event log only reaches back to the latest invocation, so the
    // count is taken straight after the call that emits.
    assert_eq!(c.count("MilestoneCompleted", id), 1);

    let alice_milestone = c.client.get_milestone(&id, &alice).unwrap();
    assert_eq!(alice_milestone.target, 4_000);
    assert!(!alice_milestone.completed);
    assert_eq!(alice_milestone.completed_at, 0);
    assert_eq!(alice_milestone.saved_at_completion, 0);

    // Completing bob's milestone never completed alice's.

    // The same participant in another challenge pins a fresh milestone.
    let id2 = c.create(&c.config());
    c.client.join(&alice, &id2);
    let fresh = c.client.add_milestone(&alice, &id2, &2_000);
    assert_eq!(fresh.challenge_id, id2);
    assert!(!fresh.completed);
    assert!(c.client.get_milestone(&id, &alice).unwrap().target == 4_000);
}

#[test]
fn a_milestone_already_met_completes_on_first_check() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);

    // Savings that already run past the target complete immediately.
    c.client.deposit(&alice, &id, &2_000);
    let milestone = c.client.add_milestone(&alice, &id, &1_500);
    assert!(!milestone.completed);

    let milestone = c.client.complete_milestone(&alice, &id, &alice);
    assert!(milestone.completed);
    assert_eq!(milestone.saved_at_completion, 2_000);
    assert_eq!(c.count("MilestoneCompleted", id), 1);
}
