//! New keys in a session, by either side and around everything else.

use super::*;

impl Side {
    pub(super) fn rekey(&mut self) -> Vec<Effect> {
        let effects = self.session.rekey(&mut self.store, self.now);
        self.checked(effects)
    }

    /// Why the user cannot replace the keys now, after which nothing may be changed.
    fn refuses_to_rekey(&mut self) -> String {
        let before = self.file();
        let effects = self.rekey();
        assert!(self.file() == before);
        let [Effect::Tell(Event::Error { code, message, .. })] = effects.as_slice() else {
            panic!("not refused: {effects:?}");
        };
        assert_eq!(*code, Code::Refused);
        message.clone()
    }

    pub(super) fn epoch(&self) -> u64 {
        let session = self.saved().current.unwrap();
        let epoch = self.session.read(&self.store, |mls| mls.epoch(session));
        epoch.unwrap_or_else(|stop| panic!("{}", Failure::from(stop)))
    }

    /// A message that this side would not make, without any change here.
    fn forge(
        &mut self,
        make: impl FnOnce(&Mls<'_>, SessionId) -> Result<Vec<u8>, mls::Error>,
    ) -> Vec<u8> {
        let session = self.saved().current.unwrap();
        let mut forged = None;
        let undone = self.session.change(&mut self.store, |mls, _| {
            forged = Some(make(mls, session)?);
            Err::<(), _>(Stop::Refused(Failure::new(Code::Refused, "undo")))
        });
        assert!(undone.is_err());
        forged.unwrap()
    }

    /// Encrypts so much chat that is lost.
    fn lose(&mut self, count: u64) {
        let session = self.saved().current.unwrap();
        let lost = self.session.change(&mut self.store, |mls, saved| {
            for _ in 0..count {
                saved.chat_sent += 1;
                mls.encrypt_chat(session, saved.chat_sent, &text("lost"))?;
            }
            Ok(())
        });
        assert!(lost.is_ok());
    }
}

fn updated(epoch: u64) -> Effect {
    Effect::Tell(Event::Updated { epoch })
}

fn updating(epoch: u64) -> Effect {
    session_event(SessionState::Updating, Some(epoch), true)
}

fn active(epoch: u64) -> Effect {
    session_event(SessionState::Active, Some(epoch), false)
}

/// The acknowledgement among effects that may also begin another update.
fn ack_in(effects: &[Effect]) -> Vec<u8> {
    let ack = effects.iter().find_map(|effect| match effect {
        Effect::Once(message) => Some(message.clone()),
        _ => None,
    });
    ack.expect("an acknowledgement")
}

/// Both sides are in this epoch, nothing waits, and chat goes both ways.
pub(super) fn assert_updated(a: &mut Side, b: &mut Side, epoch: u64) {
    assert_connected(a, b);
    assert_eq!((a.epoch(), b.epoch()), (epoch, epoch));
    assert_eq!(shown(&b.receive(&a.say("after"))), ["after"]);
    assert_eq!(shown(&a.receive(&b.say("after"))), ["after"]);
}

/// An update of B from its request to its end.
pub(super) fn update(a: &mut Side, b: &mut Side) {
    let commit = repeated(&a.receive(&repeated(&b.rekey())));
    finish(a, b, &commit);
}

/// B gets the commit, and A the acknowledgement.
fn finish(a: &mut Side, b: &mut Side, commit: &[u8]) {
    let ack = once(&b.receive(commit));
    a.receive(&ack);
}

#[test]
fn b_replaces_the_keys_of_both() {
    let (mut a, mut b) = connected();
    b.now.date += HOUR;
    for epoch in 1..4 {
        let effects = b.rekey();
        let proposal = repeated(&effects);
        assert_eq!(effects, [Effect::Repeat(proposal.clone()), updating(epoch)]);

        let effects = a.receive(&proposal);
        let commit = repeated(&effects);
        let expected = [Effect::Repeat(commit.clone()), updating(epoch + 1)];
        assert_eq!(effects, expected);

        let effects = b.receive(&commit);
        let ack = once(&effects);
        let expected = [
            Effect::Confirmed,
            Effect::Once(ack.clone()),
            updated(epoch + 1),
            active(epoch + 1),
        ];
        assert_eq!(effects, expected);
        let expected = [Effect::Confirmed, updated(epoch + 1), active(epoch + 1)];
        assert_eq!(a.receive(&ack), expected);
        assert_updated(&mut a, &mut b, epoch + 1);
    }
    assert_eq!(b.saved().rekeyed, Some(T + HOUR));
}

#[test]
fn a_replaces_only_its_own_keys() {
    let (mut a, mut b) = connected();
    b.now.date += HOUR;
    let effects = a.rekey();
    let commit = repeated(&effects);
    assert_eq!(effects, [Effect::Repeat(commit.clone()), updating(2)]);
    let effects = b.receive(&commit);
    let ack = once(&effects);
    // Nothing of B's was waiting.
    let expected = [Effect::Once(ack.clone()), updated(2), active(2)];
    assert_eq!(effects, expected);
    let expected = [Effect::Confirmed, updated(2), active(2)];
    assert_eq!(a.receive(&ack), expected);
    assert_updated(&mut a, &mut b, 2);
    // For B's schedule this was no update.
    assert_eq!(b.saved().rekeyed, Some(T));
}

#[test]
fn an_update_needs_a_session_and_nothing_that_is_open() {
    let (identity, _) = identities();
    let reason = Side::new(&identity, None).refuses_to_rekey();
    assert!(reason.contains("no session"), "{reason}");

    let (mut a, mut b) = pair();
    for side in [&mut a, &mut b] {
        let reason = side.refuses_to_rekey();
        assert!(reason.contains("no session"), "{reason}");
        side.start();
        let reason = side.refuses_to_rekey();
        assert!(reason.contains("start"), "{reason}");
    }
    let (mut a, mut b) = connected();
    for side in [&mut a, &mut b] {
        side.rekey();
        let reason = side.refuses_to_rekey();
        assert!(reason.contains("in progress"), "{reason}");
        side.start();
        let reason = side.refuses_to_rekey();
        assert!(reason.contains("start"), "{reason}");
    }
}

#[test]
fn only_b_can_replace_the_keys_by_itself_and_not_while_anything_is_open() {
    let since = |side: &Side| side.session.replaceable_since(&side.store).unwrap();
    let (a, b) = pair();
    assert_eq!([since(&a), since(&b)], [None, None]);

    let (mut a, mut b) = connected();
    assert_eq!([since(&a), since(&b)], [None, Some(T)]);
    a.now.date += 5;
    b.now.date += 5;
    let proposal = repeated(&b.rekey());
    assert_eq!(since(&b), None);
    let commit = repeated(&a.receive(&proposal));
    finish(&mut a, &mut b, &commit);
    assert_eq!([since(&a), since(&b)], [None, Some(T + 5)]);
    b.start();
    assert_eq!(since(&b), None);
}

#[test]
fn chat_waits_for_the_update_and_its_numbers_go_on() {
    let (mut a, mut b) = connected();
    a.say("lost");
    let late = a.say("late");
    let proposal = repeated(&b.rekey());
    let state = |side: &Side| side.session.chat_state(&side.store).unwrap();
    assert_eq!(b.send("too early", None), Sent::Waits);
    assert_eq!(state(&b), ChatState::Updating);
    // The other side does not know of the update yet.
    assert_eq!(
        b.receive(&a.say("still")),
        [gap(2), chat(3, "still", false)]
    );
    let commit = repeated(&a.receive(&proposal));
    assert_eq!(a.send("too early", None), Sent::Waits);
    assert_eq!(state(&a), ChatState::Updating);
    let ack = once(&b.receive(&commit));
    assert_eq!(state(&b), ChatState::Possible);
    a.receive(&ack);
    assert_eq!(state(&a), ChatState::Possible);
    assert_eq!(b.receive(&a.say("next")), [chat(4, "next", false)]);
    assert_eq!(b.receive(&late), [chat(2, "late", true)]);
    assert_eq!(a.receive(&b.say("first")), [chat(1, "first", false)]);
}

#[test]
fn chat_confirms_the_update_if_the_acknowledgement_is_lost() {
    let (mut a, mut b) = connected();
    b.receive(&repeated(&a.rekey()));
    b.say("lost");
    let expected = [
        Effect::Confirmed,
        updated(2),
        active(2),
        gap(1),
        chat(2, "here", false),
    ];
    let said = b.say("here");
    assert_eq!(a.receive(&said), expected);
    a.ignores(&said);
}

#[test]
fn only_a_message_with_the_new_keys_confirms_the_update() {
    let (mut a, mut b) = pair();
    let [_, _, ack] = connect(&mut a, &mut b);
    let late = b.say("late");
    let commit = repeated(&a.rekey());
    assert_eq!(a.receive(&late), [chat(1, "late", false)]);
    a.ignores(&ack);
    let mut forged = once(&b.receive(&commit));
    *forged.last_mut().unwrap() ^= 1;
    a.refuses(&forged);
    assert_eq!(a.state(), SessionState::Updating);
    assert_eq!(a.saved().rekeying, Some(commit));
}

#[test]
fn a_proposal_with_the_new_keys_confirms_the_update_too() {
    let (mut a, mut b) = connected();
    let ack = once(&b.receive(&repeated(&a.rekey())));
    let proposal = repeated(&b.rekey());
    let effects = a.receive(&proposal);
    let commit = repeated(&effects);
    let expected = [
        Effect::Confirmed,
        updated(2),
        Effect::Repeat(commit.clone()),
        updating(3),
    ];
    assert_eq!(effects, expected);
    // The acknowledgement of the update before says nothing about this one.
    assert_eq!(a.receive(&ack), []);
    assert_eq!(a.state(), SessionState::Updating);
    a.receive(&once(&b.receive(&commit)));
    assert_updated(&mut a, &mut b, 3);
}

#[test]
fn an_update_of_a_that_crosses_one_of_b_is_followed_by_another() {
    let (mut a, mut b) = connected();
    b.now.date += HOUR;
    let proposal = repeated(&b.rekey());
    let commit = repeated(&a.rekey());
    a.ignores(&proposal);
    let effects = b.receive(&commit);
    let (ack, again) = (ack_in(&effects), repeated(&effects));
    let expected = [
        Effect::Confirmed,
        Effect::Once(ack.clone()),
        updated(2),
        Effect::Repeat(again.clone()),
        updating(2),
    ];
    assert_eq!(effects, expected);
    assert_eq!(b.saved().rekeyed, Some(T));
    let expected = [Effect::Confirmed, updated(2), active(2)];
    assert_eq!(a.receive(&ack), expected);
    a.ignores(&proposal);
    let commit = repeated(&a.receive(&again));
    finish(&mut a, &mut b, &commit);
    assert_updated(&mut a, &mut b, 3);
    assert_eq!(b.saved().rekeyed, Some(T + HOUR));
}

#[test]
fn a_repeated_commit_is_acknowledged_every_ten_seconds_without_a_change() {
    let (mut a, mut b) = connected();
    // Otherwise the acknowledgement of the Welcome would hold this one back.
    b.now.instant += ACK_PERIOD;
    let commit = repeated(&a.rekey());
    let ack = once(&b.receive(&commit));
    b.ignores(&commit);
    b.now.instant += ACK_PERIOD;
    let before = b.file();
    assert_eq!(b.receive(&commit), [Effect::Once(ack.clone())]);
    for _ in 0..1000 {
        assert_eq!(b.receive(&commit), []);
    }
    assert!(b.file() == before);
    b.reopen();
    assert_eq!(b.receive(&commit), [Effect::Once(ack)]);
    // B's keys were not used up.
    let said = b.say("here");
    assert_eq!(shown(&a.receive(&said)), ["here"]);
    // While B asks for another update, the last commit may still arrive again.
    b.rekey();
    b.now.instant += ACK_PERIOD;
    assert_eq!(b.receive(&commit).len(), 1);
}

#[test]
fn control_messages_of_an_epoch_that_is_over_are_dropped_without_a_report() {
    let (mut a, mut b) = connected();
    let mut old: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for _ in 0..3 {
        let proposal = repeated(&b.rekey());
        let commit = repeated(&a.receive(&proposal));
        a.ignores(&proposal);
        a.receive(&once(&b.receive(&commit)));
        for (proposal, commit) in &old {
            a.ignores(proposal);
            b.ignores(commit);
        }
        old.push((proposal, commit));
    }
    assert_updated(&mut a, &mut b, 4);
}

#[test]
fn control_messages_that_the_peer_never_sends_are_refused() {
    let (mut a, mut b) = connected();
    let commit = b.forge(|mls, session| mls.commit(session));
    let (code, reason) = a.refuses(&commit);
    assert_eq!(code, Code::RejectedMessage);
    assert!(reason.contains("by your side only"), "{reason}");
    let proposal = a.forge(|mls, session| mls.propose_update(session));
    let (code, reason) = b.refuses(&proposal);
    assert_eq!(code, Code::RejectedMessage);
    assert!(reason.contains("by your side only"), "{reason}");

    // An epoch that has not begun: the peer is ahead, which must not happen.
    let peer = b.fingerprint();
    let ahead = b.forge(|mls, session| {
        mls.apply(
            encrypted(&a.forge(|mls, session| mls.commit(session))),
            a.fingerprint(),
        )?;
        mls.propose_update(session)
    });
    assert_eq!(a.refuses(&ahead).0, Code::RejectedMessage);
    let ahead = a.forge(|mls, session| {
        mls.commit(session)?;
        mls.commit(session)
    });
    assert_eq!(b.refuses(&ahead).0, Code::RejectedMessage);

    // The right kind for the right side, but of a session that is gone.
    let proposal = repeated(&b.rekey());
    a.lose_state();
    assert_eq!(a.refuses(&proposal).0, Code::UnknownSession);
    a.pin(Identity::generate().unwrap().fingerprint());
    assert_eq!(a.refuses(&proposal).0, Code::UnknownSession);
    assert_eq!(b.fingerprint(), peer);
}

fn encrypted(message: &[u8]) -> Encrypted {
    match mls::read(message) {
        Ok(Message::Encrypted(message)) => *message,
        _ => panic!("not encrypted"),
    }
}

#[test]
fn a_waiting_update_survives_every_restart_with_the_same_bytes() {
    let (mut a, mut b) = connected();
    let proposal = repeated(&b.rekey());
    assert_eq!(b.reopen(), [Effect::Repeat(proposal.clone())]);
    assert_eq!(b.send("too early", None), Sent::Waits);
    let commit = repeated(&a.receive(&proposal));
    assert_eq!(a.reopen(), [Effect::Repeat(commit.clone())]);
    assert_eq!(a.send("too early", None), Sent::Waits);
    let ack = once(&b.receive(&commit));
    assert_eq!(b.reopen(), []);
    a.receive(&ack);
    assert_eq!(a.reopen(), []);
    assert_updated(&mut a, &mut b, 2);
}

#[test]
fn an_update_makes_chat_readable_after_too_many_were_lost() {
    for by_a in [true, false] {
        let (mut a, mut b) = connected();
        a.lose(1001);
        b.lose(1001);
        a.refuses(&b.say("too far"));
        b.refuses(&a.say("too far"));
        if by_a {
            let commit = repeated(&a.rekey());
            finish(&mut a, &mut b, &commit);
        } else {
            update(&mut a, &mut b);
        }
        let expected = [gap(1002), chat(1003, "here", false)];
        assert_eq!(b.receive(&a.say("here")), expected);
        assert_eq!(a.receive(&b.say("here")), expected);
    }
}

#[test]
fn a_start_of_b_sets_its_update_aside_until_it_expires() {
    let (mut a, mut b) = connected();
    let proposal = repeated(&b.rekey());
    let effects = b.start();
    let offered = session_event(SessionState::Offered, Some(1), true);
    let offer = repeated(&effects);
    assert_eq!(effects, [Effect::Repeat(offer.clone()), offered]);
    assert_eq!(b.reopen(), [Effect::Repeat(offer)]);
    // A has got the proposal before, but its answer belongs to the old session.
    let commit = repeated(&a.receive(&proposal));
    b.ignores(&commit);

    // The second offer is dated one second after the first.
    b.now.date += VALID_FOR + 1;
    let effects = b.session.expire(&mut b.store, b.now);
    let effects = b.checked(effects);
    let [
        Effect::Confirmed,
        Effect::Repeat(again),
        told_expired,
        state,
    ] = effects.as_slice()
    else {
        panic!("{effects:?}");
    };
    assert_eq!(*again, proposal);
    assert_eq!(told(std::slice::from_ref(told_expired)), [Code::Expired]);
    assert_eq!(*state, updating(1));
    assert_eq!(b.reopen(), [Effect::Repeat(proposal)]);
    a.receive(&once(&b.receive(&commit)));
    assert_updated(&mut a, &mut b, 2);
}

#[test]
fn an_offer_that_expires_while_the_helper_is_off_leaves_one_update_to_send() {
    let (_a, mut b) = connected();
    let proposal = repeated(&b.rekey());
    b.start();
    b.now.date += VALID_FOR + 1;
    assert_eq!(repeated(&b.reopen()), proposal);
}

#[test]
fn a_start_of_a_sets_its_update_aside_until_it_expires() {
    let (mut a, mut b) = connected();
    let commit = repeated(&a.rekey());
    let waiting = || session_event(SessionState::WaitingForOffer, Some(2), true);
    // The commit must not be sent any more, although nothing replaces it yet.
    assert_eq!(a.start(), [Effect::Confirmed, waiting()]);
    assert_eq!(a.start(), [waiting()]);
    assert_eq!(a.reopen(), []);
    a.ignores(&b.forge(|mls, session| mls.propose_update(session)));
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    assert_eq!(a.reopen(), [Effect::Repeat(welcome)]);

    for side in [&mut a, &mut b] {
        side.now.date += VALID_FOR + 1;
    }
    let effects = a.session.expire(&mut a.store, a.now);
    let effects = a.checked(effects);
    assert_eq!(effects.first(), Some(&Effect::Confirmed));
    assert_eq!(repeated(&effects), commit);
    assert_eq!(effects.last(), Some(&updating(2)));
    // B's own start command is open until its offer expires, which receiving finds out.
    let ack = once(&b.receive(&commit));
    a.receive(&ack);
    assert_updated(&mut a, &mut b, 2);
}

#[test]
fn an_update_can_end_while_a_start_is_open_and_the_welcome_is_still_sent() {
    let (mut a, mut b) = connected();
    let commit = repeated(&a.rekey());
    let ack = once(&b.receive(&commit));
    a.start();
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    // Not Confirmed, which would stop the Welcome.
    assert_eq!(a.receive(&ack), [updated(2)]);
    assert_eq!(a.saved().rekeying, None);
    assert_eq!(a.reopen(), [Effect::Repeat(welcome.clone())]);
    a.receive(&once(&b.receive(&welcome)));
    assert_updated(&mut a, &mut b, 1);
}

#[test]
fn a_new_session_ends_a_waiting_update() {
    for by_a in [true, false] {
        let (mut a, mut b) = connected();
        let old = repeated(&if by_a { a.rekey() } else { b.rekey() });
        connect(&mut a, &mut b);
        for side in [&mut a, &mut b] {
            assert_eq!(side.saved().rekeying, None);
            assert_eq!(side.reopen(), []);
        }
        let receiver = if by_a { &mut b } else { &mut a };
        assert_eq!(receiver.refuses(&old).0, Code::UnknownSession);
        assert_updated(&mut a, &mut b, 1);
        update(&mut a, &mut b);
        assert_updated(&mut a, &mut b, 2);
    }
}

#[test]
fn an_update_in_a_session_that_a_has_not_confirmed_yet_waits_for_that() {
    let (mut a, mut b) = pair();
    a.start();
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    let ack = once(&b.receive(&welcome));
    let proposal = repeated(&b.rekey());
    a.ignores(&proposal);
    // The Welcome arrives again, because the acknowledgement was lost.
    b.now.instant += ACK_PERIOD;
    assert_eq!(b.receive(&welcome), [Effect::Once(ack.clone())]);
    a.receive(&ack);
    let commit = repeated(&a.receive(&proposal));
    finish(&mut a, &mut b, &commit);
    assert_updated(&mut a, &mut b, 2);
}

#[test]
fn a_new_pin_deletes_a_waiting_update() {
    let (mut a, mut b) = connected();
    let stranger = Identity::generate().unwrap().fingerprint();
    for side in [&mut a, &mut b] {
        side.rekey();
        let effects = side.pin(stranger);
        assert_eq!(effects.first(), Some(&Effect::SendNothing));
        assert_eq!(side.saved(), Saved::default());
        assert_eq!(side.reopen(), []);
    }
}

/// The key counts as used and the state is saved before anything is returned.
#[test]
fn a_failure_to_save_an_update_stops_the_helper() {
    let (mut a, mut b) = connected();
    for side in [&mut a, &mut b] {
        let sql = "CREATE TEMP TRIGGER full BEFORE UPDATE ON session
                   BEGIN SELECT raise(ABORT, 'full'); END";
        side.store
            .read(|connection| connection.execute_batch(sql))
            .unwrap();
        let before = side.file();
        let failure = side.session.rekey(&mut side.store, side.now).unwrap_err();
        assert_eq!(failure.code, Code::SaveFailed);
        assert!(side.file() == before);
    }
}

/// The control message or the acknowledgement of one side, as the network would repeat them.
fn waiting(side: &mut Side) -> Option<Vec<u8>> {
    let mut messages = side.reopen();
    assert!(messages.len() <= 1);
    messages.pop().map(|effect| match effect {
        Effect::Repeat(message) => message,
        other => panic!("{other:?}"),
    })
}

/// See the random test that calls this. A step is a side, what it does, and which message.
pub(super) fn in_any_order(
    steps: Vec<(bool, u8, prop::sample::Index)>,
) -> Result<(), TestCaseError> {
    let (mut a, mut b) = connected();
    // By sender. Chat is numbered over all epochs.
    let mut sent: [Vec<Vec<u8>>; 2] = [Vec::new(), Vec::new()];
    let mut seen: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut told_updates = [Vec::new(), Vec::new()];
    for (at, (is_a, what, which)) in steps.into_iter().enumerate() {
        let (own, peer) = (usize::from(is_a), usize::from(!is_a));
        let side = if is_a { &mut a } else { &mut b };
        side.now.instant += Duration::from_secs(3);
        let effects = match what {
            0..=1 => side.rekey(),
            2..=3 => {
                if let Sent::Message(message) = side.send(&at.to_string(), None) {
                    sent[own].push(message);
                }
                Vec::new()
            }
            4 => side.reopen(),
            _ if sent[peer].is_empty() => Vec::new(),
            _ => side.receive(&sent[peer][which.index(sent[peer].len())]),
        };
        for effect in &effects {
            match effect {
                Effect::Repeat(message) | Effect::Once(message) => sent[own].push(message.clone()),
                Effect::Tell(Event::Updated { epoch }) => told_updates[own].push(*epoch),
                // Every message is genuine, so only repeated or very late chat is refused.
                Effect::Refuse(failure) => {
                    prop_assert!(failure.message.contains("arrived before"), "{}", failure);
                }
                _ => {}
            }
        }
        for text in shown(&effects) {
            prop_assert!(!seen[own].contains(&text));
            seen[own].push(text);
        }
        let lead = a.epoch().checked_sub(b.epoch());
        prop_assert!(lead == Some(0) || lead == Some(1) && a.saved().rekeying.is_some());
    }
    // Both may have asked, so there can be two updates to finish, and the first messages may
    // cross.
    for _ in 0..4 {
        for is_a in [false, true] {
            let (from, to) = if is_a {
                (&mut a, &mut b)
            } else {
                (&mut b, &mut a)
            };
            to.now.instant += ACK_PERIOD;
            let Some(message) = waiting(from) else {
                continue;
            };
            let effects = to.receive(&message);
            let ack = effects.iter().find_map(|effect| match effect {
                Effect::Once(message) => Some(message),
                _ => None,
            });
            let back = ack.map(|ack| from.receive(ack)).unwrap_or_default();
            for (own, effects) in [(usize::from(!is_a), &effects), (usize::from(is_a), &back)] {
                told_updates[own].extend(effects.iter().filter_map(|effect| match effect {
                    Effect::Tell(Event::Updated { epoch }) => Some(*epoch),
                    _ => None,
                }));
            }
        }
    }
    let epoch = a.epoch();
    // Every update is reported once on both sides, and in order.
    let all: Vec<u64> = (2..=epoch).collect();
    prop_assert_eq!(told_updates, [all.clone(), all]);
    assert_updated(&mut a, &mut b, epoch);
    Ok(())
}
