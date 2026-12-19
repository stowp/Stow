//! Challenge cancellation refund tests (#718).
//!
//! Covers: cancellation by the creator only, the invariants (before the
//! deadline, not on a settled or already-cancelled challenge), the persisted
//! refund state, `claim_refund` applying the expected per-participant refund
//! and completing the state on the last claim, rejection of invalid inputs
//! (unknown challenge, no refund configured, non-participant, replayed
//! claim), the challenge freezing after cancellation, and the
//! `ChallengeCancelled` / `RefundClaimed` event payloads.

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
    /// challenge id for both refund events).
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

// ── Cancellation ──────────────────────────────────────────────────────────

#[test]
fn creator_cancels_and_the_refund_state_is_stored() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    c.client.deposit(&alice, &id, &1_500);
    c.joined(id, 10_000);
    let creator = c.client.get_challenge(&id).creator;

    c.client.cancel_challenge(&creator, &id);
    assert!(c.emitted("ChallengeCancelled", id));
    assert_eq!(c.data_head("ChallengeCancelled"), Some(id));
    assert_eq!(
        c.client.get_challenge(&id).status,
        ChallengeStatus::Cancelled
    );

    let refund = c.client.get_refund(&id).unwrap();
    assert_eq!(refund.challenge_id, id);
    assert_eq!(refund.cancelled_at, START);
    assert_eq!(refund.participant_count, 2);
    // Every stake plus every saving, fixed at cancellation time.
    assert_eq!(refund.total_refund, 2 * STAKE + 1_500);
    assert_eq!(refund.claimed_count, 0);
    assert_eq!(refund.refunded_amount, 0);
    assert!(!refund.completed);
    assert_eq!(refund.completed_at, 0);

    // A second challenge carries no refund state of its own.
    let id2 = c.create(&c.config());
    assert!(c.client.get_refund(&id2).is_none());
}

#[test]
fn only_the_creator_may_cancel() {
    let c = setup();
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;

    let stranger = Address::generate(&c.env);
    assert_eq!(
        c.client.try_cancel_challenge(&stranger, &id),
        Err(Ok(Error::Unauthorized))
    );
    assert_eq!(
        c.client.get_challenge(&id).status,
        ChallengeStatus::Open,
        "nothing changed for an unauthorized caller"
    );
    assert!(c.client.get_refund(&id).is_none());

    c.client.cancel_challenge(&creator, &id);
    assert!(c.client.get_refund(&id).is_some());
}

#[test]
fn invalid_cancellations_are_rejected() {
    let c = setup();
    // Every challenge is created and joined while the clock still sits at
    // START; the ledger time advances only afterwards.
    let id = c.create(&c.config());
    let creator = c.client.get_challenge(&id).creator;

    let id2 = c.create(&c.config());
    let creator2 = c.client.get_challenge(&id2).creator;

    let id3 = c.create(&c.config());
    let creator3 = c.client.get_challenge(&id3).creator;
    let alice = c.joined(id3, 10_000);
    let bob = c.joined(id3, 10_000);

    // Unknown challenge.
    assert_eq!(
        c.client.try_cancel_challenge(&creator, &99),
        Err(Ok(Error::NotFound))
    );

    // Already cancelled.
    c.client.cancel_challenge(&creator2, &id2);
    assert_eq!(
        c.client.try_cancel_challenge(&creator2, &id2),
        Err(Ok(Error::ChallengeAlreadyCancelled))
    );

    // Past the deadline, settlement owns the challenge.
    c.end(id);
    assert_eq!(
        c.client.try_cancel_challenge(&creator, &id),
        Err(Ok(Error::ChallengeEnded))
    );
    assert!(c.client.get_refund(&id).is_none());

    // Fully settled.
    c.client.settle(&id3, &alice);
    c.client.settle(&id3, &bob);
    assert_eq!(
        c.client.get_challenge(&id3).status,
        ChallengeStatus::Closed
    );
    assert_eq!(
        c.client.try_cancel_challenge(&creator3, &id3),
        Err(Ok(Error::ChallengeClosed))
    );
}

// ── Claims ─────────────────────────────────────────────────────────────────

#[test]
fn claims_return_stake_and_savings_and_complete_the_refund() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    c.client.deposit(&alice, &id, &1_500);
    let bob = c.joined(id, 10_000);
    let creator = c.client.get_challenge(&id).creator;
    c.client.cancel_challenge(&creator, &id);

    // Alice's claim returns her stake and her savings in full — no penalty
    // is taken on a refund.
    let refund = c.client.claim_refund(&alice, &id);
    // (The env event log only reaches back to the latest invocation, so the
    // event assertions come straight after the claim.)
    assert_eq!(c.count("RefundClaimed", id), 1);
    assert_eq!(c.data_head("RefundClaimed"), Some(id));
    assert_eq!(refund.claimed_count, 1);
    assert_eq!(refund.refunded_amount, STAKE + 1_500);
    assert!(!refund.completed);
    assert_eq!(c.balance(&alice), 10_000);

    let p = c.client.get_participant(&id, &alice);
    assert!(p.settled);
    assert_eq!(p.payout, STAKE + 1_500);

    // Bob's claim drains the last participant and completes the refund.
    let refund = c.client.claim_refund(&bob, &id);
    assert_eq!(c.count("RefundClaimed", id), 1);
    assert_eq!(refund.claimed_count, 2);
    assert_eq!(refund.refunded_amount, refund.total_refund);
    assert!(refund.completed);
    assert_eq!(refund.completed_at, START);
    assert_eq!(c.balance(&bob), 10_000);

    // The contract holds nothing once everyone has claimed.
    assert_eq!(c.balance(&c.client.address), 0);
}

#[test]
fn invalid_claims_are_rejected() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);

    // No refund to claim before the challenge is cancelled.
    assert_eq!(
        c.client.try_claim_refund(&alice, &id),
        Err(Ok(Error::RefundNotConfigured))
    );

    let creator = c.client.get_challenge(&id).creator;
    c.client.cancel_challenge(&creator, &id);

    // Unknown challenge.
    assert_eq!(
        c.client.try_claim_refund(&alice, &99),
        Err(Ok(Error::NotFound))
    );
    // Never joined.
    assert_eq!(
        c.client.try_claim_refund(&c.funded(1), &id),
        Err(Ok(Error::NotAParticipant))
    );
    // Replayed claim.
    c.client.claim_refund(&alice, &id);
    assert_eq!(
        c.client.try_claim_refund(&alice, &id),
        Err(Ok(Error::RefundAlreadyClaimed))
    );
    // The replay paid nothing twice: Alice is whole and the contract, whose
    // only participant she was, is empty.
    assert_eq!(c.balance(&alice), 10_000);
    assert_eq!(c.balance(&c.client.address), 0);
}

// ── Frozen challenge ───────────────────────────────────────────────────────

#[test]
fn a_cancelled_challenge_accepts_no_joins_deposits_or_settlement() {
    let c = setup();
    let id = c.create(&c.config());
    let alice = c.joined(id, 10_000);
    let creator = c.client.get_challenge(&id).creator;
    c.client.cancel_challenge(&creator, &id);

    let late = c.funded(STAKE);
    assert_eq!(
        c.client.try_join(&late, &id),
        Err(Ok(Error::ChallengeEnded))
    );
    assert_eq!(
        c.client.try_deposit(&alice, &id, &500),
        Err(Ok(Error::ChallengeEnded))
    );
    assert_eq!(c.balance(&late), STAKE);
    assert_eq!(
        c.client.get_participant(&id, &alice).saved,
        0,
        "the rejected deposit moved no funds"
    );

    // Settlement refuses the challenge even once its deadline passes, and
    // so do the split and join-deadline writers.
    c.end(id);
    assert_eq!(
        c.client.try_settle(&id, &alice),
        Err(Ok(Error::ChallengeClosed))
    );
    let recipients = soroban_sdk::Vec::from_array(
        &c.env,
        [Address::generate(&c.env), Address::generate(&c.env)],
    );
    let shares = soroban_sdk::Vec::from_array(&c.env, [5_000u32, 5_000u32]);
    assert_eq!(
        c.client
            .try_configure_split(&creator, &id, &recipients, &shares),
        Err(Ok(Error::ChallengeClosed))
    );
    assert_eq!(
        c.client
            .try_set_join_deadline(&creator, &id, &(START + 2 * DAY)),
        Err(Ok(Error::ChallengeClosed))
    );
    assert_eq!(
        c.client.try_distribute_rewards(&creator, &id),
        Err(Ok(Error::ChallengeClosed))
    );

    // The refund still pays out in full.
    c.client.claim_refund(&alice, &id);
    assert_eq!(c.balance(&alice), 10_000);
}
