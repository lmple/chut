use super::*;
use crate::crash::testing::{child_dir, child_finishes};
use crate::mls::VALID_FOR;
use proptest::prelude::*;
use std::fs;
use tempfile::TempDir;

mod updates;

const T: u64 = 2_000_000_000;
const HOUR: u64 = 3600;
const PSK_1: &str = "00112233445566778899aabbccddeeff0123456789abcdef0123456789abcdef";
const PSK_2: &str = "ff112233445566778899aabbccddeeff0123456789abcdef0123456789abcdef";

/// One user, with a clock of its own.
struct Side {
    dir: TempDir,
    store: Store,
    session: Session,
    now: Now,
}

impl Side {
    fn new(identity: &Identity, peer: Option<Fingerprint>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        identity.save(dir.path()).unwrap();
        if let Some(peer) = peer {
            pin::save(dir.path(), peer).unwrap();
        }
        Store::create(dir.path()).unwrap();
        let (store, session) = open(dir.path()).unwrap();
        let instant = Instant::now();
        Self {
            dir,
            store,
            session,
            now: Now { date: T, instant },
        }
    }

    /// As after a crash: nothing is kept but the files.
    fn reopen(&mut self) -> Vec<Effect> {
        let (store, session) = open(self.dir.path()).unwrap();
        (self.store, self.session) = (store, session);
        self.session.resume(&mut self.store, self.now).unwrap()
    }

    fn lose_state(&mut self) {
        fs::remove_file(self.dir.path().join(store::FILE)).unwrap();
        Store::create(self.dir.path()).unwrap();
        self.reopen();
    }

    /// Whatever happens, the state can be opened again.
    fn checked(&self, effects: Result<Vec<Effect>, Failure>) -> Vec<Effect> {
        self.session.check(&self.store).unwrap();
        effects.unwrap()
    }

    fn start(&mut self) -> Vec<Effect> {
        let effects = self.session.start(&mut self.store, self.now);
        self.checked(effects)
    }

    fn receive(&mut self, message: &[u8]) -> Vec<Effect> {
        let effects = self.session.receive(&mut self.store, message, self.now);
        self.checked(effects)
    }

    fn pin(&mut self, peer: Fingerprint) -> Vec<Effect> {
        let effects = self.session.pin(&mut self.store, peer);
        self.checked(effects)
    }

    /// Sends chat, which must be possible now.
    fn say(&mut self, said: &str) -> Vec<u8> {
        match self.send(said, None) {
            Sent::Message(message) => message,
            other => panic!("{other:?}"),
        }
    }

    fn send(&mut self, said: &str, prefix_len: Option<u16>) -> Sent {
        let room = Room::new(prefix_len, "nick").unwrap();
        let sent = self.session.send(&mut self.store, &text(said), room);
        self.session.check(&self.store).unwrap();
        sent.unwrap()
    }

    /// Nothing may happen, and nothing may change.
    fn ignores(&mut self, message: &[u8]) {
        let before = self.file();
        assert_eq!(self.receive(message), []);
        assert!(self.file() == before);
    }

    /// The code and text of the refusal, after which nothing may be changed.
    fn refuses(&mut self, message: &[u8]) -> (Code, String) {
        let before = self.file();
        let effects = self.receive(message);
        assert!(self.file() == before);
        let [Effect::Refuse(failure)] = effects.as_slice() else {
            panic!("not refused: {effects:?}");
        };
        (failure.code, failure.message.clone())
    }

    fn file(&self) -> Vec<u8> {
        fs::read(self.dir.path().join(store::FILE)).unwrap()
    }

    fn set_psk(&self, digits: Option<&str>) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.dir.path().join(crate::psk::FILE);
        let Some(digits) = digits else {
            return fs::remove_file(path).unwrap();
        };
        fs::write(&path, digits).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn state(&self) -> SessionState {
        match self.session.status(&self.store).unwrap() {
            Event::Session {
                state,
                epoch,
                chat_paused,
            } => {
                let saved = self.saved();
                let expected = saved.current.map(|session| {
                    let epoch = self.session.read(&self.store, |mls| mls.epoch(session));
                    epoch.unwrap_or_else(|stop| panic!("{}", Failure::from(stop)))
                });
                assert_eq!(epoch, expected);
                assert_eq!(chat_paused, saved.starting || saved.rekeying.is_some());
                state
            }
            other => panic!("{other:?}"),
        }
    }

    fn saved(&self) -> Saved {
        self.store.read(Saved::load).unwrap()
    }

    fn fingerprint(&self) -> Fingerprint {
        self.session.identity.fingerprint()
    }
}

fn open(dir: &Path) -> Result<(Store, Session), Failure> {
    let store = Store::open(dir).unwrap();
    let identity = Identity::load(dir)?;
    let session = Session::open(dir, &store, identity, pin::load(dir)?)?;
    Ok((store, session))
}

/// Two identities, the one of role A first.
fn identities() -> (Identity, Identity) {
    let (one, two) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    if one.fingerprint() < two.fingerprint() {
        (one, two)
    } else {
        (two, one)
    }
}

fn pair() -> (Side, Side) {
    let (a, b) = identities();
    (
        Side::new(&a, Some(b.fingerprint())),
        Side::new(&b, Some(a.fingerprint())),
    )
}

fn text(said: &str) -> Text {
    Text::new(said.to_owned()).unwrap()
}

fn chat(seq: u64, said: &str, late: bool) -> Effect {
    let text = text(said);
    Effect::Tell(Event::Chat { seq, text, late })
}

fn gap(count: u64) -> Effect {
    Effect::Tell(Event::Gap { count })
}

/// The only message in the effects that is sent until it is confirmed.
fn repeated(effects: &[Effect]) -> Vec<u8> {
    let mut messages = effects.iter().filter_map(|effect| match effect {
        Effect::Repeat(message) => Some(message.clone()),
        _ => None,
    });
    let message = messages.next().expect("a control message");
    assert_eq!(messages.next(), None);
    message
}

fn sends_nothing(effects: &[Effect]) -> bool {
    !effects
        .iter()
        .any(|effect| matches!(effect, Effect::Repeat(_) | Effect::Once(_)))
}

/// The acknowledgement, after which nothing else may be sent.
fn once(effects: &[Effect]) -> Vec<u8> {
    let messages: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Once(message) => Some(message.clone()),
            Effect::Repeat(_) => panic!("not only once"),
            _ => None,
        })
        .collect();
    assert_eq!(messages.len(), 1);
    messages[0].clone()
}

fn told(effects: &[Effect]) -> Vec<Code> {
    let codes = effects.iter().filter_map(|effect| match effect {
        Effect::Tell(Event::Error { code, fatal, .. }) => {
            assert!(!fatal);
            Some(*code)
        }
        _ => None,
    });
    codes.collect()
}

fn offers(effects: &[Effect]) -> Vec<u64> {
    let dates = effects.iter().filter_map(|effect| match effect {
        Effect::Tell(Event::Offer { created, .. }) => Some(*created),
        _ => None,
    });
    dates.collect()
}

fn session_event(state: SessionState, epoch: Option<u64>, chat_paused: bool) -> Effect {
    Effect::Tell(Event::Session {
        state,
        epoch,
        chat_paused,
    })
}

/// Both users start, and every message arrives. Returns all three messages.
fn connect(a: &mut Side, b: &mut Side) -> [Vec<u8>; 3] {
    a.start();
    let offer = repeated(&b.start());
    let welcome = repeated(&a.receive(&offer));
    let ack = once(&b.receive(&welcome));
    a.receive(&ack);
    assert_connected(a, b);
    [offer, welcome, ack]
}

fn assert_connected(a: &Side, b: &Side) {
    assert_eq!(
        (a.state(), b.state()),
        (SessionState::Active, SessionState::Active)
    );
    assert_eq!(a.saved().current, b.saved().current);
}

fn connected() -> (Side, Side) {
    let (mut a, mut b) = pair();
    connect(&mut a, &mut b);
    (a, b)
}

#[test]
fn a_starts_first() {
    let (mut a, mut b) = pair();
    let waiting = session_event(SessionState::WaitingForOffer, None, true);
    assert_eq!(a.start(), [waiting]);

    let effects = b.start();
    let offer = repeated(&effects);
    let offered = session_event(SessionState::Offered, None, true);
    assert_eq!(effects, [Effect::Repeat(offer.clone()), offered]);

    let effects = a.receive(&offer);
    let welcome = repeated(&effects);
    let welcoming = session_event(SessionState::Welcoming, None, true);
    assert_eq!(effects, [Effect::Repeat(welcome.clone()), welcoming]);

    let effects = b.receive(&welcome);
    let ack = once(&effects);
    let active = || session_event(SessionState::Active, Some(1), false);
    let expected = [Effect::Confirmed, Effect::Once(ack.clone()), active()];
    assert_eq!(effects, expected);

    assert_eq!(a.receive(&ack), [Effect::Confirmed, active()]);
    assert_connected(&a, &b);
}

#[test]
fn b_starts_first() {
    let (mut a, mut b) = pair();
    let offer = repeated(&b.start());
    let before = a.file();
    let event = Event::Offer {
        fingerprint: b.fingerprint(),
        created: T,
    };
    assert_eq!(a.receive(&offer), [Effect::Tell(event)]);
    assert!(a.file() == before);
    // It is announced once, however often it arrives.
    a.ignores(&offer);

    let welcome = repeated(&a.start());
    let ack = once(&b.receive(&welcome));
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn one_start_allows_one_session() {
    let (mut a, mut b) = pair();
    let [offer, _, _] = connect(&mut a, &mut b);
    assert_eq!(a.refuses(&offer).0, Code::RejectedMessage);

    let newer = repeated(&b.start());
    let effects = a.receive(&newer);
    assert_eq!(offers(&effects), [T + 1]);
    assert!(sends_nothing(&effects));
    assert_eq!(a.state(), SessionState::Active);
}

#[test]
fn starting_again_sends_the_same_message_again() {
    let (mut a, mut b) = pair();
    let offer = repeated(&b.start());
    let welcome = |a: &mut Side| repeated(&a.start());
    let before = b.file();
    assert_eq!(repeated(&b.start()), offer);
    assert!(b.file() == before);

    a.receive(&offer);
    let first = welcome(&mut a);
    let before = a.file();
    assert_eq!(welcome(&mut a), first);
    a.ignores(&offer);
    assert!(a.file() == before);
}

#[test]
fn a_answers_a_newer_offer_without_another_start() {
    let (mut a, mut b) = pair();
    a.start();
    let first = repeated(&b.start());
    let old = repeated(&a.receive(&first));
    b.receive(&old);
    // The acknowledgement is lost, and B's user starts again.
    let second = repeated(&b.start());
    let answer = repeated(&a.receive(&second));
    // The old answer is of no use any more, and B says nothing to it.
    b.now.instant += ACK_PERIOD;
    b.ignores(&old);
    let ack = once(&b.receive(&answer));
    a.receive(&ack);
    assert_connected(&a, &b);
    assert!(sends_nothing(&a.receive(&second)));
}

#[test]
fn the_newest_offer_wins() {
    let (mut a, mut b) = pair();
    let old = repeated(&b.start());
    // B has lost its state, but the server has kept the offer.
    b.lose_state();
    b.now.date += 60;
    let current = repeated(&b.start());

    a.start();
    let wrong = repeated(&a.receive(&old));
    assert_eq!(b.refuses(&wrong).0, Code::RejectedMessage);
    let right = repeated(&a.receive(&current));
    let (code, text) = a.refuses(&old);
    assert_eq!(code, Code::RejectedMessage);
    assert!(text.contains("older than one"), "{text}");
    a.ignores(&current);

    assert_eq!(b.refuses(&wrong).0, Code::RejectedMessage);
    let ack = once(&b.receive(&right));
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn only_a_newer_offer_is_announced() {
    let (mut a, mut b) = pair();
    let old = repeated(&b.start());
    b.lose_state();
    b.now.date += 60;
    let current = repeated(&b.start());
    assert_eq!(offers(&a.receive(&current)), [T + 60]);
    a.ignores(&old);
    let welcome = repeated(&a.start());
    once(&b.receive(&welcome));
}

#[test]
fn b_dates_each_offer_later_than_the_last() {
    for (last, now, expected) in [
        (None, T, T),
        (Some(T - 1), T, T),
        (Some(T), T, T + 1),
        (Some(T + 100), T, T + 101),
        // The clock was wrong before.
        (Some(T + HOUR), T, T),
        (Some(T + 365 * 24 * HOUR), T, T),
    ] {
        let date = next_date(last, now);
        assert_eq!(date, expected, "{last:?}");
        assert!(!is_too_far_ahead(date, now));
    }
}

#[test]
fn a_small_step_back_of_bs_clock_is_harmless() {
    let (mut a, mut b) = connected();
    b.now.date -= 600;
    connect(&mut a, &mut b);
}

#[test]
fn an_offer_whose_answer_expired_is_answered_again() {
    let (mut a, mut b) = pair();
    // Only so is the offer still valid when its answer is not.
    b.now.date += 1800;
    let offer = repeated(&b.start());
    a.start();
    let expired = repeated(&a.receive(&offer));
    a.now.date += VALID_FOR;
    b.now.date += VALID_FOR - 1800;
    let effects = a.receive(&offer);
    assert_eq!(told(&effects), [Code::Expired]);
    assert_eq!(offers(&effects), [T + 1800]);
    assert_eq!(a.state(), SessionState::None);

    let welcome = repeated(&a.start());
    assert_ne!(welcome, expired);
    let ack = once(&b.receive(&welcome));
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn an_expired_offer_is_given_up_with_its_keys_and_the_old_session_stays() {
    let (mut a, mut b) = connected();
    let old = b.saved().current;
    let offer = repeated(&b.start());
    b.now.date = T + 1 + VALID_FOR - 1;
    let effects = b.session.expire(&mut b.store, b.now);
    assert_eq!(b.checked(effects), []);

    b.now.date += 1;
    let effects = b.session.expire(&mut b.store, b.now);
    let effects = b.checked(effects);
    assert_eq!(told(&effects), [Code::Expired]);
    assert_eq!(effects[0], Effect::Confirmed);
    assert_eq!(
        effects[2],
        session_event(SessionState::Active, Some(1), false)
    );
    assert_eq!(b.saved().current, old);

    // A does not even announce it.
    a.now.date = b.now.date;
    assert_eq!(a.refuses(&offer).0, Code::RejectedMessage);
    connect(&mut a, &mut b);
    assert_ne!(b.saved().current, old);
}

#[test]
fn an_expired_answer_is_given_up_with_its_keys() {
    let (mut a, mut b) = connected();
    let old = a.saved().current;
    a.start();
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    for side in [&mut a, &mut b] {
        side.now.date += VALID_FOR + 1;
    }
    // At the next start of the program.
    let effects = a.reopen();
    assert_eq!(told(&effects), [Code::Expired]);
    assert!(sends_nothing(&effects));
    assert_eq!(a.saved().current, old);
    let effects = b.receive(&welcome);
    assert_eq!(told(&effects), [Code::Expired]);
    assert_eq!(b.saved().current, old);
    connect(&mut a, &mut b);
}

#[test]
fn an_offer_that_became_too_old_is_not_answered_but_the_start_counts() {
    let (mut a, mut b) = pair();
    a.receive(&repeated(&b.start()));
    a.now.date += VALID_FOR;
    b.now.date += VALID_FOR;
    let effects = a.start();
    assert_eq!(told(&effects), [Code::RejectedMessage]);
    assert!(sends_nothing(&effects));
    assert_eq!(a.state(), SessionState::WaitingForOffer);
    let offer = repeated(&b.start());
    repeated(&a.receive(&offer));
}

#[test]
fn an_offer_from_a_wrong_clock_is_refused_and_replaced() {
    let (mut a, mut b) = pair();
    a.start();
    b.now.date += 2 * HOUR;
    let wrong = repeated(&b.start());
    let (code, text) = a.refuses(&wrong);
    assert_eq!(code, Code::RejectedMessage);
    assert!(text.contains("120 minutes"), "{text}");

    b.now.date = T;
    let right = repeated(&b.start());
    assert_ne!(right, wrong);
    let ack = once(&b.receive(&repeated(&a.receive(&right))));
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn an_offer_older_than_one_already_answered_is_replaced_after_ten_minutes() {
    let (mut a, mut b) = connected();
    b.lose_state();
    b.now.date -= 300;
    a.start();
    let old = repeated(&b.start());
    let (_, text) = a.refuses(&old);
    assert!(text.contains("older than one"), "{text}");

    b.now.date += 600;
    assert_eq!(repeated(&b.start()), old);
    b.now.date += 1;
    let new = repeated(&b.start());
    assert_ne!(new, old);
    let ack = once(&b.receive(&repeated(&a.receive(&new))));
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn an_answer_from_a_wrong_clock_is_refused_and_replaced() {
    let (mut a, mut b) = pair();
    a.now.date += 2 * HOUR;
    a.start();
    let offer = repeated(&b.start());
    let wrong = repeated(&a.receive(&offer));
    assert_eq!(b.refuses(&wrong).0, Code::RejectedMessage);
    a.now.date = T;
    let right = repeated(&a.start());
    assert_ne!(right, wrong);
    let ack = once(&b.receive(&right));
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn a_pre_shared_key_can_be_added_on_either_side() {
    let (mut a, mut b) = pair();
    b.set_psk(Some(PSK_1));
    a.start();
    let without = repeated(&a.receive(&repeated(&b.start())));
    let (code, text) = b.refuses(&without);
    assert_eq!(code, Code::PskMismatch);
    assert!(text.contains("your peer did not use one"), "{text}");

    a.set_psk(Some(PSK_2));
    let different = repeated(&a.start());
    let (code, text) = b.refuses(&different);
    assert_eq!(code, Code::PskMismatch);
    assert!(text.contains("probably not the same"), "{text}");

    b.set_psk(None);
    let (code, text) = b.refuses(&different);
    assert_eq!(code, Code::PskMismatch);
    assert!(text.contains("you have none"), "{text}");

    // Corrected at B, the same Welcome is accepted.
    b.set_psk(Some(PSK_2));
    let ack = once(&b.receive(&different));
    a.receive(&ack);
    assert_connected(&a, &b);

    // The file is not needed again before the next start.
    a.set_psk(None);
    b.set_psk(Some("not a key"));
    a.reopen();
    b.reopen();
    assert_connected(&a, &b);
}

#[test]
fn a_wrong_pre_shared_key_file_stops_the_start() {
    let (mut a, mut b) = pair();
    let offer = repeated(&b.start());
    for side in [&mut a, &mut b] {
        side.set_psk(Some("correct horse battery staple"));
        let before = side.file();
        let effects = side.start();
        assert_eq!(told(&effects), [Code::Refused]);
        assert!(sends_nothing(&effects));
        assert!(side.file() == before);
    }
    // The same if the file is damaged only after the start.
    a.set_psk(Some(PSK_1));
    b.set_psk(Some(PSK_1));
    a.start();
    a.set_psk(Some("nothing"));
    assert_eq!(a.refuses(&offer).0, Code::Refused);
    a.set_psk(Some(PSK_1));
    let welcome = repeated(&a.start());
    b.set_psk(Some("nothing"));
    assert_eq!(b.refuses(&welcome).0, Code::Refused);
    b.set_psk(Some(PSK_1));
    once(&b.receive(&welcome));
}

#[test]
fn a_pre_shared_key_that_others_can_read_ends_the_helper() {
    use std::os::unix::fs::PermissionsExt;
    let (mut a, _) = pair();
    a.set_psk(Some(PSK_1));
    let path = a.dir.path().join(crate::psk::FILE);
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    let failure = a.session.start(&mut a.store, a.now).unwrap_err();
    assert_eq!(failure.code, Code::StateExposed);
}

#[test]
fn a_repeated_welcome_changes_nothing_and_is_acknowledged_every_ten_seconds() {
    let (mut a, mut b) = pair();
    let [_, welcome, ack] = connect(&mut a, &mut b);
    let before = b.file();
    let mut answers = 0;
    for _ in 0..1000 {
        b.now.instant += Duration::from_secs(1);
        let effects = b.receive(&welcome);
        if !effects.is_empty() {
            assert_eq!(effects, [Effect::Once(ack.clone())]);
            answers += 1;
        }
    }
    assert_eq!(answers, 100);
    assert!(b.file() == before);
    // The same bytes after a restart, too.
    assert_eq!(b.reopen(), []);
    assert_eq!(b.receive(&welcome), [Effect::Once(ack.clone())]);
    // A has read it already.
    a.ignores(&ack);
}

#[test]
fn a_lost_acknowledgement_is_replaced_by_the_same_one() {
    let (mut a, mut b) = pair();
    a.start();
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    let lost = once(&b.receive(&welcome));
    b.now.instant += ACK_PERIOD;
    assert_eq!(b.receive(&welcome), [Effect::Once(lost.clone())]);
    a.receive(&lost);
    assert_connected(&a, &b);
}

#[test]
fn the_old_session_is_kept_until_the_new_one_is_confirmed() {
    let (mut a, mut b) = connected();
    let old = a.saved().current;
    a.start();
    let offer = repeated(&b.start());
    let effects = a.receive(&offer);
    let event = session_event(SessionState::Welcoming, Some(1), true);
    assert_eq!(effects.last(), Some(&event));
    assert_eq!((a.saved().current, b.saved().current), (old, old));

    let ack = once(&b.receive(&repeated(&effects)));
    assert_ne!(b.saved().current, old);
    assert_eq!(a.saved().current, old);
    a.receive(&ack);
    assert_connected(&a, &b);
}

/// An authentic message with this content, in the session that B has installed.
fn encrypted(side: &mut Side, content: &[u8]) -> Vec<u8> {
    let session = side.saved().current.unwrap();
    let encrypt = |mls: &Mls<'_>, _: &mut Saved| Ok(mls.encrypt(session, content)?);
    side.session.change(&mut side.store, encrypt).ok().unwrap()
}

#[test]
fn an_unknown_kind_confirms_the_session_but_is_refused() {
    let (mut a, mut b) = pair();
    a.start();
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    b.receive(&welcome);
    let effects = a.receive(&encrypted(&mut b, b"from the future"));
    assert_eq!(effects[0], Effect::Confirmed);
    let Effect::Refuse(failure) = &effects[1] else {
        panic!("{effects:?}");
    };
    assert_eq!(failure.code, Code::RejectedMessage);
    assert_connected(&a, &b);

    // In a session that is confirmed, it only uses up its key. A never acknowledges.
    let (mut a, mut b) = connected();
    let message = encrypted(&mut b, b"from the future");
    let theirs = encrypted(&mut a, &[1]);
    for (side, message) in [(&mut a, message), (&mut b, theirs)] {
        let before = side.saved();
        let effects = side.receive(&message);
        let [Effect::Refuse(failure)] = effects.as_slice() else {
            panic!("{effects:?}");
        };
        assert_eq!(failure.code, Code::RejectedMessage);
        assert_eq!(side.saved(), before);
        let (_, again) = side.refuses(&message);
        assert!(again.contains("arrived before"), "{again}");
    }
}

#[test]
fn chat_goes_both_ways_and_is_counted_from_1() {
    let (mut a, mut b) = connected();
    for number in 1..=3 {
        let message = a.say("to b");
        assert_eq!(b.receive(&message), [chat(number, "to b", false)]);
        let message = b.say("to a");
        assert_eq!(a.receive(&message), [chat(number, "to a", false)]);
    }
}

#[test]
fn missing_and_late_chat_is_reported() {
    let (mut a, mut b) = connected();
    let sent: Vec<_> = (1..=9).map(|number| a.say(&number.to_string())).collect();
    // The first ones are lost.
    assert_eq!(b.receive(&sent[2]), [gap(2), chat(3, "3", false)]);
    assert_eq!(b.receive(&sent[3]), [chat(4, "4", false)]);
    assert_eq!(b.receive(&sent[4]), [chat(5, "5", false)]);
    assert_eq!(b.receive(&sent[6]), [gap(1), chat(7, "7", false)]);
    assert_eq!(b.receive(&sent[5]), [chat(6, "6", true)]);
    assert_eq!(b.receive(&sent[0]), [chat(1, "1", true)]);
    // Nothing is forgotten in a restart, and nothing is shown twice.
    b.reopen();
    assert_eq!(b.receive(&sent[8]), [gap(1), chat(9, "9", false)]);
    for shown in [0, 2, 3, 4, 5, 6, 8] {
        let (code, reason) = b.refuses(&sent[shown]);
        assert_eq!(code, Code::RejectedMessage);
        assert!(reason.contains("arrived before"), "{reason}");
    }
    assert_eq!(b.receive(&sent[7]), [chat(8, "8", true)]);
}

#[test]
fn chat_with_a_used_number_is_refused() {
    let (mut a, mut b) = connected();
    b.receive(&a.say("one"));
    b.receive(&a.say("two"));
    let before = b.saved();
    for number in [2, 0] {
        let content = [&[2], u64::to_be_bytes(number).as_slice(), b"secretword"].concat();
        let effects = b.receive(&encrypted(&mut a, &content));
        let [Effect::Refuse(failure)] = effects.as_slice() else {
            panic!("{effects:?}");
        };
        assert_eq!(failure.code, Code::RejectedMessage);
        assert!(!failure.message.contains("secretword"), "{failure}");
        assert_eq!(b.saved(), before);
    }
    assert_eq!(b.receive(&a.say("three")), [chat(3, "three", false)]);
}

#[test]
fn the_highest_number_is_no_problem() {
    let (mut a, mut b) = connected();
    let numbered = |a: &mut Side, number: u64| {
        let content = [&[2], number.to_be_bytes().as_slice(), b"x"].concat();
        encrypted(a, &content)
    };
    let last = numbered(&mut a, u64::MAX);
    let expected = [gap(u64::MAX - 1), chat(u64::MAX, "x", false)];
    assert_eq!(b.receive(&last), expected);
    assert_eq!(b.receive(&a.say("one")), [chat(1, "one", true)]);
    b.reopen();
    let again = numbered(&mut a, u64::MAX);
    assert!(matches!(b.receive(&again)[..], [Effect::Refuse(_)]));
}

#[test]
fn a_text_that_is_not_sent_uses_up_nothing() {
    let (mut a, mut b) = connected();
    let long = "x".repeat(4096);
    let before = a.file();
    // 64 characters or 48 bytes in a line, so 64 lines are too few.
    let narrow = Some(512 - 2 - 64 - 29 - "PRIVMSG nick :".len() as u16);
    assert_eq!(a.send(&long, narrow), Sent::TooManyLines);
    assert!(a.file() == before);
    assert!(matches!(a.send(&long, None), Sent::Message(_)));
    assert_eq!(b.receive(&a.say("next")), [gap(1), chat(2, "next", false)]);

    let session = a.saved().current.unwrap();
    let blocked = a.session.change(&mut a.store, |mls, _| {
        mls.block(session);
        Ok(())
    });
    assert!(blocked.is_ok());
    let before = a.file();
    // chut would call this state damaged, so it must not be checked here.
    let room = Room::new(None, "nick").unwrap();
    let sent = a.session.send(&mut a.store, &text("secretword"), room);
    let Ok(Sent::Failed(failure)) = sent else {
        panic!("it was encrypted");
    };
    assert_eq!(failure.code, Code::Refused);
    assert!(!failure.message.contains("secretword"), "{failure}");
    assert!(a.file() == before);
}

/// The number and the key are saved before the message is returned.
#[test]
fn a_restart_after_encrypting_leaves_a_gap_and_no_second_use() {
    let (mut a, mut b) = connected();
    let lost = a.say("lost");
    a.reopen();
    let next = a.say("next");
    assert_eq!(b.receive(&next), [gap(1), chat(2, "next", false)]);
    assert_eq!(b.receive(&lost), [chat(1, "lost", true)]);
}

/// OpenMLS hides that the database is the cause, but nothing may go on after it.
#[test]
fn a_failure_to_save_a_key_stops_the_helper() {
    let (mut a, _) = connected();
    let before = a.file();
    let fail = |connection: &rusqlite::Connection| {
        for action in ["INSERT", "UPDATE"] {
            let trigger = format!(
                "CREATE TEMP TRIGGER fail_{action} BEFORE {action} ON main.openmls_group_data
                 BEGIN SELECT RAISE(ABORT, 'full'); END"
            );
            connection.execute_batch(&trigger).unwrap();
        }
    };
    a.store.read(fail);
    let room = Room::new(None, "nick").unwrap();
    let result = a.session.send(&mut a.store, &text("hi"), room);
    assert_eq!(result.unwrap_err().code, Code::SaveFailed);
    assert!(a.file() == before);
}

#[test]
fn chat_waits_without_a_session_and_while_starting() {
    let (mut a, mut b) = pair();
    let waits = |side: &mut Side| {
        let before = side.file();
        assert_eq!(side.send("early", None), Sent::Waits);
        assert!(side.file() == before);
    };
    waits(&mut a);
    a.start();
    waits(&mut a);
    let offer = repeated(&b.start());
    waits(&mut b);
    let welcome = repeated(&a.receive(&offer));
    waits(&mut a);
    let ack = once(&b.receive(&welcome));
    let first = b.say("hi");
    a.receive(&ack);
    assert_eq!(a.receive(&first), [chat(1, "hi", false)]);

    // Now with an old session, in which the other side still sends.
    b.start();
    waits(&mut b);
    assert_eq!(b.receive(&a.say("old")), [chat(1, "old", false)]);
    a.start();
    waits(&mut a);
    assert!(b.saved().current.is_some());
}

#[test]
fn chat_can_confirm_the_session_and_the_numbers_begin_again() {
    let (mut a, mut b) = connected();
    for number in 1..=2 {
        b.receive(&a.say("old"));
        assert_eq!(a.receive(&b.say("old")), [chat(number, "old", false)]);
    }
    let late = b.say("late");
    a.start();
    let welcome = repeated(&a.receive(&repeated(&b.start())));
    // Chat of the old session is still shown while A waits.
    assert_eq!(a.receive(&late), [chat(3, "late", false)]);

    let ack = once(&b.receive(&welcome));
    let (lost, first) = (b.say("lost"), b.say("first"));
    let expected = [
        Effect::Confirmed,
        session_event(SessionState::Active, Some(1), false),
        gap(1),
        chat(2, "first", false),
    ];
    assert_eq!(a.receive(&first), expected);
    assert_connected(&a, &b);
    a.reopen();
    // The acknowledgement comes late, or again, and is no chat.
    assert_eq!(a.receive(&ack), []);
    a.ignores(&ack);
    assert_eq!(a.receive(&lost), [chat(1, "lost", true)]);
    a.ignores(&ack);
    a.refuses(&first);
    assert_eq!(b.receive(&a.say("new")), [chat(1, "new", false)]);
    // B still recognises the Welcome, although chat has arrived since.
    b.now.instant += ACK_PERIOD;
    assert_eq!(b.receive(&welcome), [Effect::Once(ack)]);
}

#[test]
fn after_too_many_lost_messages_a_new_session_helps() {
    let (mut a, mut b) = connected();
    let skip = |side: &mut Side, count: u64| {
        let session = side.saved().current.unwrap();
        let skipped = side.session.change(&mut side.store, |mls, saved| {
            for _ in 0..count {
                saved.chat_sent += 1;
                mls.encrypt_chat(session, saved.chat_sent, &text("lost"))?;
            }
            Ok(())
        });
        assert!(skipped.is_ok());
    };
    skip(&mut a, 1000);
    let message = a.say("here");
    assert_eq!(b.receive(&message), [gap(1000), chat(1001, "here", false)]);
    skip(&mut a, 1001);
    for _ in 0..2 {
        let (code, reason) = b.refuses(&a.say("too far"));
        assert_eq!(code, Code::RejectedMessage);
        assert!(reason.contains("Run rekey"), "{reason}");
    }
    connect(&mut a, &mut b);
    assert_eq!(b.receive(&a.say("again")), [chat(1, "again", false)]);
}

#[test]
fn chat_for_a_lost_session_is_reported_and_changes_nothing() {
    let (mut a, mut b) = connected();
    b.lose_state();
    let message = a.say("hello?");
    let before = a.file();
    assert_eq!(b.refuses(&message).0, Code::UnknownSession);
    assert!(a.file() == before);
    // A only answers an offer that is newer than the lost one.
    b.now.date += 1;
    connect(&mut a, &mut b);
    assert_eq!(b.refuses(&message).0, Code::UnknownSession);
    assert_eq!(b.receive(&a.say("hello")), [chat(1, "hello", false)]);
}

#[test]
fn messages_for_the_wrong_side_are_refused() {
    let (mut a, mut b) = pair();
    a.start();
    let offer = repeated(&b.start());
    let welcome = repeated(&a.receive(&offer));
    // As if the server sent our own messages back.
    assert_eq!(a.refuses(&welcome).0, Code::RejectedMessage);
    let (code, text) = b.refuses(&offer);
    assert_eq!(code, Code::RejectedMessage);
    // It must not look like a key that the user could pin.
    assert!(text.contains("offer of your own"), "{text}");
    assert!(!text.contains(&b.fingerprint().to_string()), "{text}");
    let ack = once(&b.receive(&welcome));
    assert_eq!(b.refuses(&ack).0, Code::RejectedMessage);
    // Only B makes offers, even if A signs one correctly.
    let theirs = a.session.read(&a.store, |mls| mls.make_offer(T));
    let (code, text) = b.refuses(&theirs.ok().unwrap());
    assert_eq!(code, Code::RejectedMessage);
    assert!(text.contains("your side only"), "{text}");
    // A Welcome without a waiting offer.
    let (_, mut other) = pair();
    assert_eq!(other.refuses(&welcome).0, Code::RejectedMessage);
    assert_eq!(other.refuses(b"").0, Code::RejectedMessage);
}

#[test]
fn an_offer_from_another_key_shows_its_fingerprint_on_both_sides() {
    let (mut a, mut b) = pair();
    let (_, mut stranger) = pair();
    let offer = repeated(&stranger.start());
    a.start();
    for side in [&mut a, &mut b] {
        let (code, text) = side.refuses(&offer);
        assert_eq!(code, Code::UnpinnedIdentity);
        assert!(text.contains(&stranger.fingerprint().to_string()), "{text}");
    }
}

#[test]
fn a_lost_session_is_reported_and_replaced_only_by_both_users() {
    for a_loses in [true, false] {
        let (mut a, mut b) = connected();
        let from_a = encrypted(&mut a, &[1]);
        let from_b = encrypted(&mut b, &[1]);
        let (side, message) = if a_loses {
            (&mut a, from_b)
        } else {
            (&mut b, from_a)
        };
        side.lose_state();
        let (code, text) = side.refuses(&message);
        assert_eq!(code, Code::UnknownSession);
        // This also happens with a session, if a message of an earlier one is repeated.
        assert!(
            text.contains("a session that does not exist here"),
            "{text}"
        );
        assert!(text.contains("both run start"), "{text}");
        assert_eq!(side.state(), SessionState::None);
        b.now.date += 60;
        connect(&mut a, &mut b);
    }
}

#[test]
fn everything_waiting_survives_a_restart() {
    let (mut a, mut b) = pair();
    a.start();
    assert_eq!(a.reopen(), []);
    assert_eq!(a.state(), SessionState::WaitingForOffer);
    let offer = repeated(&b.start());
    assert_eq!(b.reopen(), [Effect::Repeat(offer.clone())]);
    let welcome = repeated(&a.receive(&offer));
    assert_eq!(a.reopen(), [Effect::Repeat(welcome.clone())]);
    let ack = once(&b.receive(&welcome));
    assert_eq!(b.reopen(), []);
    a.receive(&ack);
    assert_connected(&a, &b);
}

#[test]
fn without_a_pin_nothing_starts() {
    let (a, b) = identities();
    let (mut a, mut b) = (Side::new(&a, None), Side::new(&b, None));
    let before = a.file();
    let effects = a.start();
    assert_eq!(told(&effects), [Code::Refused]);
    assert!(sends_nothing(&effects) && a.file() == before);

    b.pin(a.fingerprint());
    let offer = repeated(&b.start());
    assert_eq!(a.refuses(&offer).0, Code::UnknownSession);
    a.pin(b.fingerprint());
    connect(&mut a, &mut b);
}

#[test]
fn a_new_pin_deletes_everything_of_the_old_peer() {
    let (_, stranger) = identities();
    let stranger = stranger.fingerprint();
    let none = session_event(SessionState::None, None, false);

    // With a session; while B waits; while A waits; with an offer A has only heard of.
    let (active_a, active_b) = connected();
    let (mut waiting_a, mut waiting_b) = connected();
    waiting_a.start();
    waiting_a.receive(&repeated(&waiting_b.start()));
    for mut side in [active_a, active_b, waiting_a, waiting_b] {
        let own = side.fingerprint();
        let before = side.file();
        assert_eq!(told(&side.pin(own)), [Code::Refused]);
        let peer = side.session.peer.unwrap().fingerprint;
        let role = side.session.peer.unwrap().role;
        let same = Event::Pinned {
            fingerprint: peer,
            role,
        };
        assert_eq!(side.pin(peer), [Effect::Tell(same)]);
        assert!(side.file() == before);

        let effects = side.pin(stranger);
        let dropped = Effect::RefuseChat("you have pinned another peer");
        assert_eq!(effects[..2], [Effect::SendNothing, dropped]);
        assert_eq!(effects.last(), Some(&none));
        assert_eq!(side.saved(), Saved::default());
        assert_eq!(pin::load(side.dir.path()).unwrap(), Some(stranger));
        assert_eq!(side.reopen(), []);
    }

    // With this fingerprint the user still has role A.
    let (mut a, mut b) = pair();
    let stranger = std::iter::repeat_with(|| Identity::generate().unwrap().fingerprint())
        .find(|stranger| *stranger > a.fingerprint())
        .unwrap();
    a.receive(&repeated(&b.start()));
    a.pin(stranger);
    let waiting = session_event(SessionState::WaitingForOffer, None, true);
    assert_eq!(a.start(), [waiting]);
}

#[test]
fn child_pins() {
    if let Some(dir) = child_dir() {
        let (mut store, mut session) = open(&dir).unwrap();
        let (_, stranger) = identities();
        session.pin(&mut store, stranger.fingerprint()).unwrap();
    }
}

#[test]
fn a_kill_while_pinning_never_leaves_a_session_with_the_wrong_peer() {
    let (mut kept, mut deleted, mut pinned) = (0, 0, 0);
    for stop_at in 1.. {
        let (mut a, mut b) = connected();
        let old = pin::load(b.dir.path()).unwrap();
        let name = "session::tests::child_pins";
        let finished = child_finishes(name, b.dir.path(), stop_at);
        b.reopen();
        let is_old = pin::load(b.dir.path()).unwrap() == old;
        match (is_old, b.state()) {
            (true, SessionState::Active) => kept += 1,
            (true, SessionState::None) => deleted += 1,
            (false, SessionState::None) => pinned += 1,
            other => panic!("{other:?} after stop {stop_at}"),
        }
        if is_old {
            b.now.date += 60;
            connect(&mut a, &mut b);
        }
        if finished {
            break;
        }
    }
    assert!(kept > 0 && deleted > 0 && pinned > 1);
}

type Change = &'static dyn Fn(&mut Saved);

#[test]
fn a_state_that_does_not_belong_together_is_damage() {
    let damaged = |side: &Side| {
        let before = side.file();
        let failure = open(side.dir.path()).err().expect("damage");
        assert_eq!(failure.code, Code::StateDamaged, "{failure}");
        assert!(side.file() == before);
    };
    let change = |side: &mut Side, change: &dyn Fn(&mut Saved)| -> bool {
        let before = side.saved();
        let result = side.session.change(&mut side.store, |_, saved| {
            change(saved);
            Ok(())
        });
        result.is_ok() && side.saved() != before
    };
    // The states that exist, and what must not be found in any of them.
    let changes: [(&str, Change); 16] = [
        ("not starting", &|saved| saved.starting = false),
        ("b starting without an offer", &|saved| {
            saved.starting |= saved.ack.is_some();
        }),
        ("peer", &|saved| saved.peer = Some([7; 32])),
        ("no peer", &|saved| saved.peer = None),
        ("starting", &|saved| {
            saved.starting = saved.control.is_none();
            saved.ack = None;
            saved.accepted = None;
            saved.rekeyed = None;
        }),
        ("other session", &|saved| saved.current = Some([7; 16])),
        ("no session", &|saved| {
            (saved.current, saved.accepted, saved.ack) = (None, None, None);
            saved.rekeyed = None;
        }),
        ("same session", &|saved| saved.next = saved.current),
        ("next", &|saved| {
            saved.next = Some(saved.next.map_or([7; 16], |_| [8; 16]));
        }),
        ("accepted", &|saved| {
            saved.accepted = saved.accepted.is_none().then_some([7; 32]);
        }),
        ("ack", &|saved| {
            saved.ack = saved.ack.is_none().then(|| vec![7]);
        }),
        ("psk", &|saved| {
            (saved.psk_used, saved.control, saved.next) = (Some([7; 32]), None, None);
        }),
        ("control", &|saved| {
            saved.control = saved.control.is_none().then(|| Control {
                message: vec![7],
                date: 7,
            });
            saved.next = None;
        }),
        ("no offer", &|saved| {
            saved.newest_offer = None;
            saved.answered_offer = Some(vec![7]);
        }),
        ("update", &|saved| saved.rekeying = Some(vec![7])),
        ("date of the keys", &|saved| {
            saved.rekeyed = saved.rekeyed.is_none().then_some(7);
        }),
    ];
    for (what, act) in changes {
        println!("{what}");
        let (a, b) = connected();
        let (mut waiting_a, mut waiting_b) = connected();
        waiting_a.start();
        waiting_a.receive(&repeated(&waiting_b.start()));
        for mut side in [a, b, waiting_a, waiting_b] {
            // Some of them change nothing here, or the table does not accept them.
            if change(&mut side, act) {
                damaged(&side);
            }
        }
    }

    // Another pin, another identity, or none.
    let (a, b) = connected();
    pin::save(a.dir.path(), Identity::generate().unwrap().fingerprint()).unwrap();
    damaged(&a);
    fs::remove_file(b.dir.path().join(pin::FILE)).unwrap();
    damaged(&b);

    // The keys of an offer that nobody waits for.
    let (_, mut b) = connected();
    let orphan = b
        .session
        .change(&mut b.store, |mls, _| Ok(mls.make_offer(T)?));
    assert!(orphan.is_ok());
    damaged(&b);
}

#[test]
fn a_waiting_update_that_does_not_belong_to_the_keys_is_damage() {
    let is_damaged = |side: &Side| match open(side.dir.path()) {
        Ok(_) => false,
        Err(failure) => {
            assert_eq!(failure.code, Code::StateDamaged, "{failure}");
            assert!(failure.message.contains("update"), "{failure}");
            true
        }
    };
    let set = |side: &mut Side, update: Option<&[u8]>| {
        let result = side.session.change(&mut side.store, |_, saved| {
            saved.rekeying = update.map(<[u8]>::to_vec);
            Ok(())
        });
        assert!(result.is_ok());
    };
    fn make(
        side: &mut Side,
        make: fn(&Mls<'_>, SessionId) -> Result<Vec<u8>, mls::Error>,
    ) -> Vec<u8> {
        let session = side.saved().current.unwrap();
        let made = side
            .session
            .change(&mut side.store, |mls, _| Ok(make(mls, session)?));
        made.unwrap_or_else(|stop| panic!("{}", Failure::from(stop)))
    }

    let (mut a, mut b) = connected();
    let (mut other_a, mut other_b) = connected();
    let theirs = [
        make(&mut other_b, |mls, session| mls.propose_update(session)),
        make(&mut other_a, |mls, session| mls.commit(session)),
    ];
    let chat = [a.say("hi"), b.say("hi")];

    let proposal = make(&mut b, |mls, session| mls.propose_update(session));
    assert!(is_damaged(&b), "B's proposal is not saved");
    let commit = make(&mut a, |mls, session| mls.commit(session));
    // The keys of A do not show whether B has confirmed them.
    assert!(!is_damaged(&a));
    let wrong = theirs.iter().chain(&chat).map(Vec::as_slice);
    for wrong in wrong.clone().chain([commit.as_slice(), b"7"]) {
        set(&mut b, Some(wrong));
        assert!(is_damaged(&b));
    }
    set(&mut b, Some(&proposal));
    assert!(!is_damaged(&b));
    for wrong in wrong.chain([proposal.as_slice(), b"7"]) {
        set(&mut a, Some(wrong));
        assert!(is_damaged(&a));
    }
    set(&mut a, Some(&commit));
    assert!(!is_damaged(&a));
    // A has made another commit since.
    make(&mut a, |mls, session| mls.commit(session));
    assert!(is_damaged(&a));
}

#[test]
fn b_saves_when_the_session_began() {
    let (mut a, mut b) = connected();
    assert_eq!((a.saved().rekeyed, b.saved().rekeyed), (None, Some(T)));
    b.now.date += HOUR;
    connect(&mut a, &mut b);
    assert_eq!(
        (a.saved().rekeyed, b.saved().rekeyed),
        (None, Some(T + HOUR))
    );
}

#[test]
fn every_number_of_chat_can_be_saved_but_only_with_a_session() {
    let numbers = [(1, 0), (0, 1), (i64::MAX as u64 + 1, u64::MAX)];
    let (mut a, mut b) = connected();
    for (sent, received) in numbers {
        for side in [&mut a, &mut b] {
            let result = side.session.change(&mut side.store, |_, saved| {
                (saved.chat_sent, saved.chat_received) = (sent, received);
                Ok(())
            });
            assert!(result.is_ok());
            side.reopen();
            let saved = side.saved();
            assert_eq!((saved.chat_sent, saved.chat_received), (sent, received));
        }
    }

    let (mut a, mut b) = pair();
    a.start();
    b.start();
    for (sent, received) in numbers {
        for side in [&mut a, &mut b] {
            let before = side.file();
            let result = side.session.change(&mut side.store, |_, saved| {
                (saved.chat_sent, saved.chat_received) = (sent, received);
                Ok(())
            });
            assert!(result.is_err());
            assert_eq!(side.file(), before);
        }
    }
}

/// One thing that can happen in the random test below.
#[derive(Debug, Clone)]
enum Step {
    Start(bool),
    /// Any message that was ever sent arrives at either side.
    Deliver(bool, prop::sample::Index),
    /// The same, with one bit changed.
    Damage(bool, prop::sample::Index, prop::sample::Index),
    Chat(bool),
    Rekey(bool),
    Crash(bool),
    Lose(bool),
    Clock(bool, i64),
    Psk(bool, u8),
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let side = any::<bool>;
    let index = any::<prop::sample::Index>;
    let clock = prop_oneof![
        Just(1),
        Just(-1800),
        Just(1800),
        Just(7200),
        Just(-7200),
        Just(VALID_FOR as i64)
    ];
    let step = prop_oneof![
        4 => side().prop_map(Step::Start),
        12 => (side(), index()).prop_map(|(side, message)| Step::Deliver(side, message)),
        1 => (side(), index(), index()).prop_map(|(side, message, at)| Step::Damage(side, message, at)),
        6 => side().prop_map(Step::Chat),
        4 => side().prop_map(Step::Rekey),
        1 => side().prop_map(Step::Crash),
        1 => side().prop_map(Step::Lose),
        1 => (side(), clock).prop_map(|(side, by)| Step::Clock(side, by)),
        1 => (side(), 0..3_u8).prop_map(|(side, psk)| Step::Psk(side, psk)),
    ];
    prop::collection::vec(step, 1..40)
}

/// The chat in the effects.
fn shown(effects: &[Effect]) -> Vec<String> {
    let texts = effects.iter().filter_map(|effect| match effect {
        Effect::Tell(Event::Chat { text, .. }) => Some(text.as_str().to_owned()),
        _ => None,
    });
    texts.collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Whatever happens, neither side installs more sessions than its user has started,
    /// the state stays consistent (which every step checks), and both sides find a common
    /// session once clocks and keys are right and both users start again. Chat is shown at
    /// most once, only to the other side, and never sent while a start or an update is open.
    #[test]
    fn any_order_of_events_keeps_the_rules(steps in steps()) {
        let (mut a, mut b) = pair();
        let mut sent: Vec<Vec<u8>> = Vec::new();
        let (mut starts, mut installs) = ([0, 0], [0, 0]);
        // What each side has said, and what it has been shown.
        let (mut said, mut seen) = ([Vec::new(), Vec::new()], [Vec::new(), Vec::new()]);
        let messages = |effects: &[Effect]| -> Vec<Vec<u8>> {
            let messages = effects.iter().filter_map(|effect| match effect {
                Effect::Repeat(message) | Effect::Once(message) => Some(message.clone()),
                _ => None,
            });
            messages.collect()
        };
        for step in steps {
            let (Step::Start(is_a)
            | Step::Deliver(is_a, _)
            | Step::Damage(is_a, ..)
            | Step::Chat(is_a)
            | Step::Rekey(is_a)
            | Step::Crash(is_a)
            | Step::Lose(is_a)
            | Step::Clock(is_a, _)
            | Step::Psk(is_a, _)) = step;
            let side = if is_a { &mut a } else { &mut b };
            let before = side.saved();
            let effects = match step {
                Step::Start(_) => {
                    let was_open = before.starting;
                    let effects = side.start();
                    // An expired start was closed, and is a new one now.
                    let expired = told(&effects).contains(&Code::Expired);
                    if (!was_open || expired) && side.saved().starting {
                        starts[usize::from(is_a)] += 1;
                    }
                    effects
                }
                Step::Deliver(_, message) if !sent.is_empty() => side.receive(&sent[message.index(sent.len())]),
                Step::Damage(_, message, at) if !sent.is_empty() => {
                    let mut message = message.get(&sent).clone();
                    let at = at.index(message.len());
                    message[at] ^= 1;
                    side.receive(&message)
                }
                Step::Deliver(..) | Step::Damage(..) => Vec::new(),
                Step::Chat(_) => {
                    let text = said.iter().map(Vec::len).sum::<usize>().to_string();
                    let may_send = before.current.is_some()
                        && !before.starting
                        && before.rekeying.is_none();
                    match side.send(&text, None) {
                        Sent::Message(message) => {
                            prop_assert!(may_send);
                            said[usize::from(is_a)].push(text);
                            sent.push(message);
                        }
                        other => prop_assert!(!may_send && other == Sent::Waits),
                    }
                    Vec::new()
                }
                Step::Rekey(_) => {
                    let effects = side.rekey();
                    let after = side.saved();
                    if told(&effects).contains(&Code::Refused) {
                        prop_assert_eq!(after.rekeying, before.rekeying);
                    } else {
                        prop_assert!(before.rekeying.is_none() && after.rekeying.is_some());
                    }
                    effects
                }
                Step::Crash(_) => side.reopen(),
                Step::Lose(_) => {
                    side.lose_state();
                    Vec::new()
                }
                Step::Clock(_, by) => {
                    side.now.date = side.now.date.saturating_add_signed(by);
                    Vec::new()
                }
                Step::Psk(_, psk) => {
                    side.set_psk(Some([PSK_1, PSK_2, "damaged"][usize::from(psk)]));
                    Vec::new()
                }
            };
            let after = side.saved();
            if after.current != before.current && after.current.is_some() {
                installs[usize::from(is_a)] += 1;
                prop_assert!(before.starting);
                prop_assert!(!after.starting);
            }
            prop_assert!(installs[0] <= starts[0] && installs[1] <= starts[1]);
            for text in shown(&effects) {
                prop_assert!(said[usize::from(!is_a)].contains(&text));
                prop_assert!(!seen[usize::from(is_a)].contains(&text));
                seen[usize::from(is_a)].push(text);
            }
            sent.extend(messages(&effects));
            // A is at most one epoch ahead, and B never.
            if a.saved().current.is_some() && a.saved().current == b.saved().current {
                let lead = a.epoch().checked_sub(b.epoch());
                prop_assert!(lead.is_some_and(|lead| lead <= 1), "{:?}", lead);
                prop_assert!(lead == Some(0) || a.saved().rekeying.is_some());
            }
        }

        // Returns what A was told about the messages that it refused.
        let both_start = |a: &mut Side, b: &mut Side| -> Vec<String> {
            let mut reasons = Vec::new();
            let mut waiting = [messages(&a.start()), messages(&b.start())];
            for _ in 0..6 {
                for is_a in [true, false] {
                    let (from, to) = if is_a { (0, &mut *b) } else { (1, &mut *a) };
                    for message in std::mem::take(&mut waiting[from]) {
                        let effects = to.receive(&message);
                        waiting[1 - from].extend(messages(&effects));
                        reasons.extend(effects.into_iter().filter_map(|effect| match effect {
                            Effect::Refuse(failure) if !is_a => Some(failure.message),
                            _ => None,
                        }));
                    }
                }
            }
            reasons
        };
        let is_connected = |a: &Side, b: &Side| {
            [a, b].iter().all(|side| side.state() == SessionState::Active)
                && a.saved().current == b.saved().current
        };
        let mut now = a.now.date.max(b.now.date) + 2 * HOUR;
        for side in [&mut a, &mut b] {
            side.now.date = now;
            side.now.instant += ACK_PERIOD;
            side.set_psk(Some(PSK_1));
        }
        let reasons = both_start(&mut a, &mut b);
        if !is_connected(&a, &b) {
            // B does not know that A has already answered an offer with this date or a later
            // one. The user is told, and starts again after 10 minutes, once the clock has
            // passed that date.
            let is_older = |reason: &String| reason.contains("older than one that you have already");
            prop_assert!(reasons.iter().any(is_older), "{:?}", reasons);
            now = now.max(a.saved().newest_offer.unwrap()) + OFFER_PERIOD + 1;
            for side in [&mut a, &mut b] {
                side.now.date = now;
                side.now.instant += ACK_PERIOD;
            }
            both_start(&mut a, &mut b);
        }
        assert_connected(&a, &b);
        prop_assert_eq!(b.receive(&a.say("to b")), [chat(1, "to b", false)]);
        prop_assert_eq!(a.receive(&b.say("to a")), [chat(1, "to a", false)]);
        updates::update(&mut a, &mut b);
        updates::assert_updated(&mut a, &mut b, 2);
    }

    /// Two sides with a session ask for updates and chat, and any message that was ever sent
    /// may arrive again, late or never. In the end one round of what waits is enough.
    #[test]
    fn updates_in_any_order_end_in_the_same_epoch(
        steps in prop::collection::vec((any::<bool>(), 0..10_u8, any::<prop::sample::Index>()), 1..60),
    ) {
        updates::in_any_order(steps)?;
    }

    /// Chat arrives in any order, repeated or not at all, and the receiver restarts now and
    /// then. A plain list of what has arrived tells what must be reported.
    #[test]
    fn gaps_and_late_chat_match_what_has_arrived(
        order in prop::collection::vec((0..20_usize, prop::bool::weighted(0.1)), 1..40),
    ) {
        let (mut a, mut b) = connected();
        let sent: Vec<_> = (1..=20).map(|number| a.say(&number.to_string())).collect();
        let mut arrived: Vec<u64> = Vec::new();
        for (at, restarts) in order {
            if restarts {
                b.reopen();
            }
            let number = at as u64 + 1;
            if arrived.contains(&number) {
                b.refuses(&sent[at]);
                continue;
            }
            let newest = arrived.iter().copied().max().unwrap_or(0);
            let is_late = number < newest;
            let missing = (newest + 1..number).count() as u64;
            let shown = chat(number, &number.to_string(), is_late);
            let expected: Vec<_> = (missing > 0).then(|| gap(missing)).into_iter().chain([shown]).collect();
            prop_assert_eq!(b.receive(&sent[at]), expected);
            arrived.push(number);
        }
    }
}
