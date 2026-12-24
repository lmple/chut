//! The rules of a session: what a command or a message changes, and what follows from it.
//!
//! Every change is one transaction. The caller gets what to send and to tell only after
//! it is saved, and a message that is refused changes nothing.

use crate::chat::Text;
use crate::error::{Code, Failure};
use crate::frame::{self, Room};
use crate::identity::{Fingerprint, Identity};
use crate::mls::{
    self, CLOCK_DIFFERENCE, Content, Encrypted, Kind, Message, Mls, Refusal, SessionId,
    UncheckedWelcome,
};
use crate::pin::{self, Role};
use crate::protocol::{Event, SessionState};
use crate::psk::Psk;
use crate::store::{self, Store};
use saved::{Control, Saved};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod saved;

/// The acknowledgement is sent again at most this often (SES-17).
const ACK_PERIOD: Duration = Duration::from_secs(10);

/// Until then, starting again sends the same offer again. Afterwards it makes a new one,
/// because A may have refused this one without B's knowledge (SES-27).
const OFFER_PERIOD: u64 = 10 * 60;

/// The present, by both clocks.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    /// Seconds since 1970, which the user can change.
    pub date: u64,
    /// For short times.
    pub instant: Instant,
}

/// What the helper has to do, in this order. Everything it depends on is saved.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Tell the user.
    Tell(Event),
    /// Tell the user that a received message was refused, but not too often: anyone on
    /// the network can cause this.
    Refuse(Failure),
    /// Send this again and again, instead of the message before.
    Repeat(Vec<u8>),
    /// Stop sending that message.
    Confirmed,
    /// Send this once.
    Once(Vec<u8>),
    /// Send nothing of all that waits, not even the rest of a message.
    SendNothing,
    /// Give up all chat of the user, for this reason.
    RefuseChat(&'static str),
}

/// Why something was not done.
enum Stop {
    /// The user or the peer did something that is not possible now.
    Refused(Failure),
    /// The helper must end.
    Fatal(Failure),
}

/// Whether chat can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatState {
    /// There is no session, and the user has not started one.
    Impossible,
    /// Chat has to wait for an open start command.
    Starting,
    /// Chat has to wait for an update of the keys.
    Updating,
    /// There is a session.
    Possible,
}

/// What became of a text that was to be sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    /// Send this once. Its number and key are saved as used.
    Message(Vec<u8>),
    /// There is no session, or chat is held back. It can be tried again.
    Waits,
    /// It needs more lines than a message can have.
    TooManyLines,
    /// It cannot be encrypted, for this reason.
    Failed(Failure),
}

/// Why a text was not sent, after which nothing is changed.
enum Unsent {
    TooManyLines,
    Stopped(Stop),
}

impl From<mls::Error> for Unsent {
    fn from(error: mls::Error) -> Self {
        Self::Stopped(error.into())
    }
}

impl From<rusqlite::Error> for Unsent {
    fn from(error: rusqlite::Error) -> Self {
        Self::Stopped(error.into())
    }
}

impl From<mls::Error> for Stop {
    fn from(error: mls::Error) -> Self {
        match error {
            mls::Error::Refused(refusal) => refusal.into(),
            mls::Error::NotEncrypted(error) => Self::Refused(Failure::new(
                Code::Refused,
                format!("a message cannot be encrypted: {error}"),
            )),
            mls::Error::Failed(error) => Self::Fatal(not_saved(error)),
        }
    }
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(Failure::new(refusal.code(), refusal))
    }
}

impl From<rusqlite::Error> for Stop {
    fn from(error: rusqlite::Error) -> Self {
        Self::Fatal(not_saved(error))
    }
}

impl From<Stop> for Failure {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Refused(failure) | Stop::Fatal(failure) => failure,
        }
    }
}

fn not_saved(error: impl fmt::Display) -> Failure {
    Failure::new(
        Code::SaveFailed,
        format!("the session cannot be read or saved, so chut stops: {error}"),
    )
}

fn warning(failure: Failure) -> Effect {
    Effect::Tell(failure.into())
}

fn is_too_far_ahead(date: u64, now: u64) -> bool {
    matches!(mls::check_age(date, now), Err(Refusal::Ahead(_)))
}

/// The date of B's next offer. A only answers one that is newer than the last, unless
/// that one was made with a wrong clock.
fn next_date(last: Option<u64>, now: u64) -> u64 {
    last.filter(|last| *last < now.saturating_add(CLOCK_DIFFERENCE))
        .map_or(now, |last| now.max(last + 1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Peer {
    fingerprint: Fingerprint,
    role: Role,
}

/// An offer that A has checked, but not answered.
struct Heard {
    message: Vec<u8>,
    created: u64,
}

/// The session with the pinned peer. Its keys are never kept in memory.
pub struct Session {
    dir: PathBuf,
    identity: Identity,
    peer: Option<Peer>,
    heard: Option<Heard>,
    ack_sent: Option<Instant>,
}

impl Session {
    /// Checks that what is saved belongs together.
    pub fn open(
        dir: &Path,
        store: &Store,
        identity: Identity,
        peer: Option<Fingerprint>,
    ) -> Result<Self, Failure> {
        let own = identity.fingerprint();
        let peer = peer
            .map(|fingerprint| match Role::of(own, fingerprint) {
                Some(role) => Ok(Peer { fingerprint, role }),
                None => Err(Failure::new(
                    Code::StateDamaged,
                    "the pin is your own fingerprint",
                )),
            })
            .transpose()?;
        let session = Self {
            dir: dir.to_owned(),
            identity,
            peer,
            heard: None,
            ack_sent: None,
        };
        session.check(store)?;
        Ok(session)
    }

    fn check(&self, store: &Store) -> Result<(), Failure> {
        let damaged = |reason: &dyn fmt::Display| {
            let path = self.dir.join(store::FILE);
            let message = format!("{} is damaged: {reason}", path.display());
            Failure::new(Code::StateDamaged, message)
        };
        let reason = |stop| damaged(&Failure::from(stop));
        let saved = self.saved(store).map_err(reason)?;
        let fits = match (saved.peer, self.peer) {
            // The pin may have changed since the session was deleted.
            (None, _) => saved == Saved::default(),
            (Some(saved_peer), Some(peer)) => {
                saved_peer == *peer.fingerprint.as_bytes() && saved.fits(peer.role)
            }
            (Some(_), None) => false,
        };
        if !fits {
            return Err(damaged(&"it does not belong to your identity and pin"));
        }
        let sessions = [saved.current, saved.next].into_iter().flatten();
        let offers = u32::from(saved.next.is_none() && saved.control.is_some());
        let (found, expected) = self
            .read(store, |mls| {
                let expected = sessions
                    .map(|session| mls.epoch(session))
                    .collect::<Result<Vec<_>, _>>()?
                    .len();
                Ok((mls.saved()?, expected))
            })
            .map_err(reason)?;
        if (usize::try_from(found.0).ok(), found.1) != (Some(expected), offers) {
            return Err(damaged(&"it has keys that belong to nothing"));
        }
        let (Some(session), Some(peer)) = (saved.current, self.peer) else {
            return Ok(());
        };
        let update = saved.rekeying.as_deref();
        let is_right = self
            .read(store, |mls| is_waiting(mls, session, peer.role, update))
            .map_err(reason)?;
        if !is_right {
            return Err(damaged(&"its waiting update does not belong to its keys"));
        }
        Ok(())
    }

    fn saved(&self, store: &Store) -> Result<Saved, Stop> {
        Ok(store.read(Saved::load)?)
    }

    fn read<T>(
        &self,
        store: &Store,
        read: impl FnOnce(&Mls<'_>) -> Result<T, mls::Error>,
    ) -> Result<T, Stop> {
        store.read(|connection| Ok(read(&Mls::new(connection, &self.identity)?)?))
    }

    /// Saves everything that `act` changes, or nothing if it fails.
    fn change<T>(
        &self,
        store: &mut Store,
        act: impl FnOnce(&Mls<'_>, &mut Saved) -> Result<T, Stop>,
    ) -> Result<T, Stop> {
        self.try_change(store, act)
    }

    fn try_change<T, E: From<rusqlite::Error> + From<mls::Error>>(
        &self,
        store: &mut Store,
        act: impl FnOnce(&Mls<'_>, &mut Saved) -> Result<T, E>,
    ) -> Result<T, E> {
        store.save(|connection| {
            let mut saved = Saved::load(connection)?;
            let value = act(&Mls::new(connection, &self.identity)?, &mut saved)?;
            saved.save(connection)?;
            Ok(value)
        })
    }

    /// The pre-shared key is read each time it is needed, so that the user can correct it.
    fn psk(&self) -> Result<Option<Psk>, Stop> {
        Psk::load(&self.dir).map_err(|failure| match failure.code {
            Code::Refused => Stop::Refused(failure),
            _ => Stop::Fatal(failure),
        })
    }

    /// The state of the session, as an event.
    pub fn status(&self, store: &Store) -> Result<Event, Failure> {
        Ok(self.describe(store)?)
    }

    fn describe(&self, store: &Store) -> Result<Event, Stop> {
        let saved = self.saved(store)?;
        let state = match self.peer {
            Some(peer) if saved.starting => match peer.role {
                Role::A if saved.next.is_some() => SessionState::Welcoming,
                Role::A => SessionState::WaitingForOffer,
                Role::B => SessionState::Offered,
            },
            _ if saved.rekeying.is_some() => SessionState::Updating,
            _ if saved.current.is_some() => SessionState::Active,
            _ => SessionState::None,
        };
        let epoch = saved
            .current
            .map(|session| self.read(store, |mls| mls.epoch(session)))
            .transpose()?;
        Ok(Event::Session {
            state,
            epoch,
            chat_paused: saved.holds_chat_back(),
        })
    }

    /// What to send after the helper has started.
    pub fn resume(&mut self, store: &mut Store, now: Now) -> Result<Vec<Effect>, Failure> {
        let effects = self.expire(store, now)?;
        if !effects.is_empty() {
            return Ok(effects);
        }
        let saved = self.saved(store)?;
        // A start command sets a waiting update aside.
        let message = if saved.starting {
            saved.control.map(|control| control.message)
        } else {
            saved.rekeying
        };
        Ok(message.map(Effect::Repeat).into_iter().collect())
    }

    /// Gives up an offer or a Welcome that is too old. To be called before anything is
    /// sent; the commands and messages below do it themselves.
    pub fn expire(&mut self, store: &mut Store, now: Now) -> Result<Vec<Effect>, Failure> {
        let saved = self.saved(store)?;
        let is_expired = saved
            .control
            .is_some_and(|control| mls::check_age(control.date, now.date) == Err(Refusal::Expired));
        if !is_expired {
            return Ok(Vec::new());
        }
        let (is_left_without, update) = self.change(store, |mls, saved| {
            delete_start(mls, saved)?;
            saved.starting = false;
            Ok((saved.current.is_none(), saved.rekeying.clone()))
        })?;
        let message = "your start command has expired, because your peer has not answered for 12 \
                       weeks. You and your peer must both run start again";
        let mut effects = vec![Effect::Confirmed];
        // The old session goes on, and with it the update that was set aside (SES-26).
        effects.extend(update.map(Effect::Repeat));
        effects.push(Effect::Tell(Event::warning(Code::Expired, message)));
        effects.push(Effect::Tell(self.status(store)?));
        // With the old session, it is sent there.
        if is_left_without {
            effects.push(Effect::RefuseChat(
                "the start has expired without a session",
            ));
        }
        Ok(effects)
    }

    /// The user agrees to one new session.
    pub fn start(&mut self, store: &mut Store, now: Now) -> Result<Vec<Effect>, Failure> {
        let Some(peer) = self.peer else {
            let message = "pin your peer's fingerprint before you start a session";
            return Ok(vec![warning(Failure::new(Code::Refused, message))]);
        };
        let mut effects = self.expire(store, now)?;
        let started = match peer.role {
            Role::A => self.start_a(store, peer, now),
            Role::B => self.start_b(store, peer, now),
        };
        match started {
            Ok(more) => effects.extend(more),
            Err(Stop::Refused(failure)) => effects.push(warning(failure)),
            Err(Stop::Fatal(failure)) => return Err(failure),
        }
        effects.push(Effect::Tell(self.status(store)?));
        Ok(effects)
    }

    fn start_a(&mut self, store: &mut Store, peer: Peer, now: Now) -> Result<Vec<Effect>, Stop> {
        let psk = self.psk()?;
        let saved = self.saved(store)?;
        if let (Some(welcome), Some(offer)) = (saved.control, saved.answered_offer) {
            // With a wrong date or another key, B can never accept this Welcome (SES-27).
            return if is_too_far_ahead(welcome.date, now.date)
                || saved.psk_used != psk.as_ref().map(Psk::digest)
            {
                self.answer(store, peer, &offer, now)
            } else {
                Ok(vec![Effect::Repeat(welcome.message)])
            };
        }
        let mut effects = Vec::new();
        if let Some(offer) = self.heard.take() {
            match self.answer(store, peer, &offer.message, now) {
                // It is perhaps too old by now. The user has agreed all the same.
                Err(Stop::Refused(failure)) => effects.push(warning(failure)),
                result => return result,
            }
        }
        let sets_update_aside = self.change(store, |_, saved| {
            let was_open = std::mem::replace(&mut saved.starting, true);
            saved.peer = Some(*peer.fingerprint.as_bytes());
            Ok(!was_open && saved.rekeying.is_some())
        })?;
        if sets_update_aside {
            effects.push(Effect::Confirmed);
        }
        Ok(effects)
    }

    fn start_b(&mut self, store: &mut Store, peer: Peer, now: Now) -> Result<Vec<Effect>, Stop> {
        // It is needed only later, but the user should not have to wait for the error.
        self.psk()?;
        if let Some(offer) = self.saved(store)?.control
            && !is_too_far_ahead(offer.date, now.date)
            && now.date.saturating_sub(offer.date) <= OFFER_PERIOD
        {
            return Ok(vec![Effect::Repeat(offer.message)]);
        }
        let offer = self.change(store, |mls, saved| {
            delete_start(mls, saved)?;
            let date = next_date(saved.newest_offer, now.date);
            let message = mls.make_offer(date)?;
            saved.peer = Some(*peer.fingerprint.as_bytes());
            saved.starting = true;
            saved.newest_offer = Some(date);
            saved.control = Some(Control {
                message: message.clone(),
                date,
            });
            Ok(message)
        })?;
        Ok(vec![Effect::Repeat(offer)])
    }

    /// A: answers an offer, instead of the one before. The user must have agreed.
    fn answer(
        &mut self,
        store: &mut Store,
        peer: Peer,
        message: &[u8],
        now: Now,
    ) -> Result<Vec<Effect>, Stop> {
        let Message::Offer(offer) = mls::read(message)? else {
            return Err(Stop::Fatal(not_saved("a saved offer is not one")));
        };
        let psk = self.psk()?;
        let welcome = self.change(store, |mls, saved| {
            let offer = mls.check_offer(*offer, peer.fingerprint, now.date)?;
            delete_start(mls, saved)?;
            let (session, welcome) = mls.answer(&offer, psk.as_ref(), now.date)?;
            saved.peer = Some(*peer.fingerprint.as_bytes());
            saved.starting = true;
            saved.next = Some(session);
            saved.newest_offer = Some(offer.created());
            saved.answered_offer = Some(message.to_vec());
            saved.psk_used = psk.as_ref().map(Psk::digest);
            saved.control = Some(Control {
                message: welcome.clone(),
                date: now.date,
            });
            Ok(welcome)
        })?;
        self.heard = None;
        Ok(vec![Effect::Repeat(welcome)])
    }

    /// Replaces the keys of the session: on B those of both sides, on A only its own.
    pub fn rekey(&mut self, store: &mut Store, now: Now) -> Result<Vec<Effect>, Failure> {
        let mut effects = self.expire(store, now)?;
        match self.begin_update(store) {
            Ok(message) => {
                effects.push(Effect::Repeat(message));
                effects.push(Effect::Tell(self.status(store)?));
            }
            Err(Stop::Refused(failure)) => effects.push(warning(failure)),
            Err(Stop::Fatal(failure)) => return Err(failure),
        }
        Ok(effects)
    }

    fn begin_update(&self, store: &mut Store) -> Result<Vec<u8>, Stop> {
        let refused = |reason| Err(Stop::Refused(Failure::new(Code::Refused, reason)));
        let saved = self.saved(store)?;
        if saved.starting {
            return refused("the keys cannot be replaced while your start command is open");
        }
        let (Some(peer), Some(session)) = (self.peer, saved.current) else {
            return refused("there is no session. You and your peer must both run start");
        };
        if saved.rekeying.is_some() {
            return refused("an update of the keys is already in progress");
        }
        self.change(store, |mls, saved| {
            let message = match peer.role {
                Role::A => mls.commit(session)?,
                Role::B => mls.propose_update(session)?,
            };
            saved.rekeying = Some(message.clone());
            Ok(message)
        })
    }

    /// B: when its keys were last replaced, if that can be done now. None on A, which does it
    /// only for B or its own user.
    pub fn replaceable_since(&self, store: &Store) -> Result<Option<u64>, Failure> {
        let saved = self.saved(store)?;
        Ok(saved.rekeyed.filter(|_| !saved.holds_chat_back()))
    }

    /// Whether chat can be sent.
    pub fn chat_state(&self, store: &Store) -> Result<ChatState, Failure> {
        let saved = self.saved(store)?;
        Ok(if saved.starting {
            ChatState::Starting
        } else if saved.rekeying.is_some() {
            ChatState::Updating
        } else if saved.current.is_some() {
            ChatState::Possible
        } else {
            ChatState::Impossible
        })
    }

    /// Encrypts one text for the peer. A text that is not sent uses up neither a key nor a
    /// number, so the peer sees no gap (WIRE-4).
    pub fn send(&self, store: &mut Store, text: &Text, room: Room) -> Result<Sent, Failure> {
        let saved = self.saved(store)?;
        // Chat in the old session would come after the offer or Welcome (SES-11), and with new
        // keys before the peer has them (SES-15).
        let Some(session) = saved.current.filter(|_| !saved.holds_chat_back()) else {
            return Ok(Sent::Waits);
        };
        let result = self.try_change(store, |mls, saved| {
            let number = saved.chat_sent.checked_add(1);
            let number =
                number.ok_or_else(|| Unsent::Stopped(Stop::Fatal(not_saved("too much chat"))))?;
            let message = mls.encrypt_chat(session, number, text)?;
            if frame::split(&message, room).is_none() {
                return Err(Unsent::TooManyLines);
            }
            saved.chat_sent = number;
            Ok(message)
        });
        match result {
            Ok(message) => Ok(Sent::Message(message)),
            Err(Unsent::TooManyLines) => Ok(Sent::TooManyLines),
            Err(Unsent::Stopped(Stop::Refused(failure))) => Ok(Sent::Failed(failure)),
            Err(Unsent::Stopped(Stop::Fatal(failure))) => Err(failure),
        }
    }

    /// Handles a complete message from the network.
    pub fn receive(
        &mut self,
        store: &mut Store,
        message: &[u8],
        now: Now,
    ) -> Result<Vec<Effect>, Failure> {
        let mut effects = self.expire(store, now)?;
        let before = self.status(store)?;
        match self.accept(store, message, now) {
            Ok(more) => effects.extend(more),
            Err(Stop::Refused(failure)) => effects.push(Effect::Refuse(failure)),
            Err(Stop::Fatal(failure)) => return Err(failure),
        }
        let after = self.status(store)?;
        if after != before {
            // Chat can confirm the new session, and then the user has to see that first.
            let is_chat = |effect: &Effect| {
                matches!(effect, Effect::Tell(Event::Gap { .. } | Event::Chat { .. }))
            };
            let end = effects.len();
            let at = effects.iter().position(is_chat).unwrap_or(end);
            effects.insert(at, Effect::Tell(after));
        }
        Ok(effects)
    }

    fn accept(&mut self, store: &mut Store, message: &[u8], now: Now) -> Result<Vec<Effect>, Stop> {
        let peer = self.peer.ok_or(Refusal::UnknownSession)?;
        let saved = self.saved(store)?;
        let hash = Sha256::digest(message).into();
        if saved.accepted == Some(hash) {
            return Ok(self.acknowledge_again(saved, now));
        }
        match mls::read(message)? {
            Message::Encrypted(encrypted) if encrypted.kind() == Kind::Content => {
                self.decrypt(store, peer, *encrypted, hash)
            }
            Message::Encrypted(encrypted) => {
                self.update(store, peer, &saved, *encrypted, hash, now)
            }
            Message::Welcome(welcome) if peer.role == Role::B && saved.starting => {
                self.join(store, peer, welcome, hash, now)
            }
            Message::Welcome(_) => {
                Err(Refusal::Invalid("a Welcome does not answer your waiting offer").into())
            }
            Message::Offer(_) if saved.next.is_some() && saved.answers(message) => Ok(Vec::new()),
            Message::Offer(offer) => {
                let created = self
                    .read(store, |mls| {
                        Ok(mls.check_offer(*offer, peer.fingerprint, now.date)?)
                    })?
                    .created();
                if peer.role == Role::B {
                    return Err(Refusal::Invalid("offers are made by your side only").into());
                }
                let message = message.to_vec();
                self.hear(store, peer, saved, Heard { message, created }, now)
            }
        }
    }

    /// Handles a proposal or a commit.
    fn update(
        &mut self,
        store: &mut Store,
        peer: Peer,
        saved: &Saved,
        message: Encrypted,
        hash: [u8; 32],
        now: Now,
    ) -> Result<Vec<Effect>, Stop> {
        let Some(session) = message.session().filter(|id| saved.current == Some(*id)) else {
            // A: B already has the new session. Its acknowledgement was lost and comes again.
            return if saved.next.is_some() && message.session() == saved.next {
                Ok(Vec::new())
            } else {
                Err(Refusal::UnknownSession.into())
            };
        };
        match (peer.role, message.kind()) {
            (Role::A, Kind::Proposal) | (Role::B, Kind::Commit) => {}
            _ => {
                let reason = "updates are committed or proposed by your side only";
                return Err(Refusal::Invalid(reason).into());
            }
        }
        // The peer sends it until it knows better, so late ones are normal (SES-11, SES-18).
        // Anyone can change the epoch, but only in a message that is dropped for it.
        let epoch = self.read(store, |mls| mls.epoch(session))?;
        if saved.starting || message.epoch() < epoch {
            return Ok(Vec::new());
        }
        match peer.role {
            Role::A => self.commit(store, peer, message, epoch),
            Role::B => self.apply(store, peer, session, message, hash, now),
        }
    }

    /// A: answers a proposal of B.
    fn commit(
        &self,
        store: &mut Store,
        peer: Peer,
        proposal: Encrypted,
        epoch: u64,
    ) -> Result<Vec<Effect>, Stop> {
        self.change(store, |mls, saved| {
            let commit = mls.commit_update(proposal, peer.fingerprint)?;
            let mut effects = Vec::new();
            // B has made the proposal with the keys of the commit that was waiting.
            if saved.rekeying.replace(commit.clone()).is_some() {
                effects.push(Effect::Confirmed);
                effects.push(Effect::Tell(Event::Updated { epoch }));
            }
            effects.push(Effect::Repeat(commit));
            Ok(effects)
        })
    }

    /// B: applies a commit of A.
    fn apply(
        &mut self,
        store: &mut Store,
        peer: Peer,
        session: SessionId,
        commit: Encrypted,
        hash: [u8; 32],
        now: Now,
    ) -> Result<Vec<Effect>, Stop> {
        let effects = self.change(store, |mls, saved| {
            let has_proposal = mls.apply(commit, peer.fingerprint)?;
            let epoch = mls.epoch(session)?;
            // Afterwards B may not be able to encrypt.
            let ack = mls.acknowledge(session)?;
            saved.accepted = Some(hash);
            saved.ack = Some(ack.clone());
            if has_proposal {
                saved.rekeyed = Some(now.date);
            }
            let was_waiting = saved.rekeying.take().is_some();
            // A committed on its own before it saw the proposal, which is of no use now.
            let again = (was_waiting && !has_proposal)
                .then(|| mls.propose_update(session))
                .transpose()?;
            saved.rekeying.clone_from(&again);
            let confirmed = was_waiting.then_some(Effect::Confirmed);
            let mut effects: Vec<Effect> = confirmed.into_iter().collect();
            effects.push(Effect::Once(ack));
            effects.push(Effect::Tell(Event::Updated { epoch }));
            effects.extend(again.map(Effect::Repeat));
            Ok(effects)
        })?;
        self.ack_sent = Some(now.instant);
        Ok(effects)
    }

    /// B: the peer sends the accepted Welcome or commit again if it did not get our answer.
    fn acknowledge_again(&mut self, saved: Saved, now: Now) -> Vec<Effect> {
        let is_early = self
            .ack_sent
            .is_some_and(|sent| now.instant < sent + ACK_PERIOD);
        match saved.ack {
            // After starting again, the old session is of no use to the peer.
            Some(ack) if !saved.starting && !is_early => {
                self.ack_sent = Some(now.instant);
                vec![Effect::Once(ack)]
            }
            _ => Vec::new(),
        }
    }

    /// A: answers a valid offer if the user has agreed, or tells the user about it.
    fn hear(
        &mut self,
        store: &mut Store,
        peer: Peer,
        saved: Saved,
        offer: Heard,
        now: Now,
    ) -> Result<Vec<Effect>, Stop> {
        let is_newer = saved.newest_offer.is_none_or(|last| last < offer.created);
        // The answer to this one has expired, or it would have been ignored before.
        if !is_newer && !saved.answers(&offer.message) {
            let reason = "your peer's offer is older than one that you have already answered";
            return Err(Refusal::Invalid(reason).into());
        }
        if saved.starting {
            let result = self.answer(store, peer, &offer.message, now);
            if result.is_err() {
                // Perhaps only the user's pre-shared key has to be corrected.
                self.heard = Some(offer);
            }
            return result;
        }
        let is_known = |heard: &Heard| heard.created >= offer.created;
        if self.heard.as_ref().is_some_and(is_known) {
            return Ok(Vec::new());
        }
        let event = Event::Offer {
            fingerprint: peer.fingerprint,
            created: offer.created,
        };
        self.heard = Some(offer);
        Ok(vec![Effect::Tell(event)])
    }

    /// B: installs the session of a Welcome.
    fn join(
        &mut self,
        store: &mut Store,
        peer: Peer,
        welcome: UncheckedWelcome,
        hash: [u8; 32],
        now: Now,
    ) -> Result<Vec<Effect>, Stop> {
        let psk = self.psk()?;
        let ack = self.change(store, |mls, saved| {
            let session = mls.join(welcome, peer.fingerprint, psk.as_ref(), now.date)?;
            let ack = mls.acknowledge(session)?;
            if let Some(old) = saved.install(session) {
                mls.delete_session(old)?;
            }
            saved.starting = false;
            // Joining has deleted the keys of the offer.
            saved.control = None;
            saved.accepted = Some(hash);
            saved.ack = Some(ack.clone());
            saved.rekeyed = Some(now.date);
            Ok(ack)
        })?;
        self.ack_sent = Some(now.instant);
        Ok(vec![Effect::Confirmed, Effect::Once(ack)])
    }

    fn decrypt(
        &mut self,
        store: &mut Store,
        peer: Peer,
        message: Encrypted,
        hash: [u8; 32],
    ) -> Result<Vec<Effect>, Stop> {
        let session = message.session().ok_or(Refusal::UnknownSession)?;
        self.change(store, |mls, saved| {
            let confirms = saved.next == Some(session);
            if !confirms && saved.current != Some(session) {
                return Err(Refusal::UnknownSession.into());
            }
            let epoch = message.epoch();
            let content = mls.decrypt(message)?;
            // Only the peer can have sent it, so from here on its key counts as used, even
            // if the content is wrong.
            let mut effects = Vec::new();
            if confirms {
                if let Some(old) = saved.install(session) {
                    mls.delete_session(old)?;
                }
                saved.next = None;
                saved.starting = false;
                saved.control = None;
                saved.psk_used = None;
                saved.answered_offer = None;
                saved.accepted = Some(hash);
                effects.push(Effect::Confirmed);
            } else if peer.role == Role::A
                && saved.rekeying.is_some()
                // Late chat of the epoch before does not show that B has the commit.
                && epoch == mls.epoch(session)?
            {
                saved.rekeying = None;
                saved.accepted = Some(hash);
                // While a start command is open, something else is being sent.
                if !saved.starting {
                    effects.push(Effect::Confirmed);
                }
                effects.push(Effect::Tell(Event::Updated { epoch }));
            }
            match content {
                Content::Acknowledgement if peer.role == Role::A => saved.accepted = Some(hash),
                Content::Acknowledgement => effects.push(refuse(Refusal::Invalid(
                    "an acknowledgement comes from the side that does not send any",
                ))),
                Content::Chat { number, text } => {
                    effects.extend(receive_chat(saved, number, text));
                }
                Content::Invalid(refusal) => effects.push(refuse(refusal)),
            }
            Ok(effects)
        })
    }

    /// Trusts another peer. The session belongs to the old one, so it is deleted first.
    pub fn pin(
        &mut self,
        store: &mut Store,
        fingerprint: Fingerprint,
    ) -> Result<Vec<Effect>, Failure> {
        let Some(role) = Role::of(self.identity.fingerprint(), fingerprint) else {
            let message = "this is your own fingerprint; pin your peer's";
            return Ok(vec![warning(Failure::new(Code::Refused, message))]);
        };
        let pinned = Effect::Tell(Event::Pinned { fingerprint, role });
        let peer = Some(Peer { fingerprint, role });
        if self.peer == peer {
            return Ok(vec![pinned]);
        }
        let before = self.status(store)?;
        self.change(store, |mls, saved| {
            delete_start(mls, saved)?;
            if let Some(session) = saved.current {
                mls.delete_session(session)?;
            }
            *saved = Saved::default();
            Ok(())
        })?;
        pin::save(&self.dir, fingerprint).map_err(not_saved)?;
        self.peer = peer;
        self.heard = None;
        self.ack_sent = None;
        // What waits was meant for the old peer.
        let mut effects = vec![
            Effect::SendNothing,
            Effect::RefuseChat("you have pinned another peer"),
            pinned,
        ];
        let after = self.status(store)?;
        if after != before {
            effects.push(Effect::Tell(after));
        }
        Ok(effects)
    }
}

/// Whether exactly this update can be waiting in a session. B still has the epoch in which it
/// made its proposal, and A has already left the one that its commit ends.
fn is_waiting(
    mls: &Mls<'_>,
    session: SessionId,
    role: Role,
    update: Option<&[u8]>,
) -> Result<bool, mls::Error> {
    let epoch = mls.epoch(session)?;
    let has_proposal = mls.has_proposal(session)?;
    let Some(update) = update else {
        return Ok(!has_proposal);
    };
    let Ok(Message::Encrypted(update)) = mls::read(update) else {
        return Ok(false);
    };
    let expected = match role {
        Role::A => (Kind::Commit, update.epoch().checked_add(1), false),
        Role::B => (Kind::Proposal, Some(update.epoch()), true),
    };
    Ok(update.session() == Some(session) && expected == (update.kind(), Some(epoch), has_proposal))
}

fn refuse(refusal: Refusal) -> Effect {
    Effect::Refuse(Failure::new(refusal.code(), refusal))
}

/// Compares the number of the peer's chat with the highest one so far. Each message is
/// decrypted only once, so a lower number is a late message and never a repeated one.
fn receive_chat(saved: &mut Saved, number: u64, text: Text) -> Vec<Effect> {
    let newest = saved.chat_received;
    if number == newest {
        let reason = "chat has the number of the newest message";
        return vec![refuse(Refusal::Invalid(reason))];
    }
    saved.chat_received = newest.max(number);
    let missing = number.saturating_sub(newest).saturating_sub(1);
    let gap = (missing > 0).then_some(Event::Gap { count: missing });
    let chat = Event::Chat {
        seq: number,
        text,
        late: number < newest,
    };
    gap.into_iter().chain([chat]).map(Effect::Tell).collect()
}

/// Deletes the waiting offer or Welcome and its keys.
fn delete_start(mls: &Mls<'_>, saved: &mut Saved) -> Result<(), Stop> {
    match (saved.next.take(), saved.control.take()) {
        (Some(session), _) => mls.delete_session(session)?,
        (None, Some(offer)) => mls.delete_offer(&offer.message)?,
        (None, None) => {}
    }
    saved.psk_used = None;
    Ok(())
}

#[cfg(test)]
mod tests;
