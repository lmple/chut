//! The only module that calls OpenMLS: offers, Welcomes and encrypted messages.
//!
//! Everything works inside the caller's transaction. After an error the caller must
//! roll it back, because OpenMLS may have changed something already.

use crate::chat::Text;
use crate::error::Code;
use crate::identity::{Fingerprint, Identity};
use crate::psk::Psk;
use crate::store::Json;
use openmls::framing::errors::MessageDecryptionError;
use openmls::group::{JoinBuilder, LeafNodeLifetimePolicy, ProcessedWelcome};
use openmls::messages::group_info::GroupInfoError;
use openmls::prelude::tls_codec::{DeserializeBytes, Serialize as _};
use openmls::prelude::{
    BasicCredential, Capabilities, Ciphersuite, CreateMessageError, CreationFromExternalError,
    Credential, CredentialType, CredentialWithKey, Extension, GroupId, KeyPackage, KeyPackageIn,
    KeyPackageRef, LeafNode, Lifetime, MlsGroup, MlsGroupCreateConfig, MlsGroupJoinConfig,
    MlsMessageBodyIn, MlsMessageIn, MlsMessageOut, OpenMlsProvider, OpenMlsRand,
    PURE_CIPHERTEXT_WIRE_FORMAT_POLICY, PreSharedKeyId, ProcessMessageError,
    ProcessedMessageContent, ProtocolMessage, ProtocolVersion, Psk as PskId,
    SenderRatchetConfiguration, SignatureScheme, ValidationError, Welcome, WelcomeError,
};
use openmls::schedule::errors::PskError;
use openmls::storage::StorageProvider;
use openmls::treesync::LeafNodeSource;
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::CryptoProvider;
use openmls_sqlite_storage::SqliteStorageProvider;
use rusqlite::Connection;
use std::fmt;

/// The only ciphersuite (SES-4).
const SUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_AES256GCM_SHA384_Ed25519;

/// How long an offer or Welcome is valid, in seconds (SES-26).
pub const VALID_FOR: u64 = 12 * 7 * 24 * 3600;
/// How far the clock of the other side may be ahead, in seconds (SES-26).
pub const CLOCK_DIFFERENCE: u64 = 3600;

/// The public name of the pre-shared key. A fixed one says nothing about the key.
const PSK_ID: &[u8] = b"chut";

/// The ID of a session, which is the MLS group ID.
pub type SessionId = [u8; 16];

/// Why the two sides do not agree about the pre-shared key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PskMismatch {
    /// The peer uses one, but this side has none.
    MissingHere,
    /// This side has one, but the peer did not use it.
    MissingThere,
    /// Both have one, and probably not the same.
    Different,
}

/// Why a message is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It is for another ciphersuite.
    Suite(u16),
    /// It is signed by another key than the pinned one.
    Unpinned(Fingerprint),
    /// The pre-shared keys do not match.
    Psk(PskMismatch),
    /// It was made more than 12 weeks ago.
    Expired,
    /// It is dated this many seconds ahead of our clock.
    Ahead(u64),
    /// It belongs to no session of ours.
    UnknownSession,
    /// It skips more messages than the keys can be calculated for.
    TooManyLost,
    /// It is really from the peer, but its content is wrong.
    Content {
        /// What is wrong.
        reason: &'static str,
        /// How many bytes the content has.
        length: usize,
    },
    /// Anything else that is wrong with it.
    Invalid(&'static str),
}

impl Refusal {
    /// The code with which the user is told.
    pub fn code(self) -> Code {
        match self {
            Self::Suite(_) => Code::UnsupportedSuite,
            Self::Unpinned(_) => Code::UnpinnedIdentity,
            Self::Psk(_) => Code::PskMismatch,
            Self::UnknownSession => Code::UnknownSession,
            Self::Expired
            | Self::Ahead(_)
            | Self::TooManyLost
            | Self::Content { .. }
            | Self::Invalid(_) => Code::RejectedMessage,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Suite(suite) => write!(
                formatter,
                "a message uses the ciphersuite 0x{suite:04x}, and chut only 0x{:04x}",
                u16::from(SUITE)
            ),
            Self::Unpinned(fingerprint) => write!(
                formatter,
                "a message is signed by the key {fingerprint}, which you have not pinned. \
                 Compare it with your peer over another channel before you pin it"
            ),
            Self::Psk(PskMismatch::MissingHere) => formatter.write_str(
                "your peer uses a pre-shared key, and you have none: create the file psk",
            ),
            Self::Psk(PskMismatch::MissingThere) => formatter.write_str(
                "you have a pre-shared key, and your peer did not use one: your peer must \
                 create the file psk and run start again",
            ),
            Self::Psk(PskMismatch::Different) => formatter.write_str(
                "your pre-shared key is probably not the same as your peer's: compare the two \
                 files psk",
            ),
            Self::Expired => formatter.write_str("a message to start a session is too old"),
            Self::Ahead(seconds) => write!(
                formatter,
                "a message to start a session is dated {} minutes ahead of your clock. One of \
                 the two clocks is wrong",
                seconds.div_ceil(60)
            ),
            Self::UnknownSession => formatter.write_str(
                "a message arrived for a session that does not exist here. If messages do not \
                 get through, you and your peer must both run start",
            ),
            Self::TooManyLost => write!(
                formatter,
                "more than {MAX_SKIPPED} messages in a row were lost, so new ones cannot be \
                 read. You and your peer must both run start"
            ),
            Self::Content { reason, length } => write!(
                formatter,
                "a message was refused: {reason} ({length} bytes)"
            ),
            Self::Invalid(reason) => write!(formatter, "a message was refused: {reason}"),
        }
    }
}

/// Why something was not done.
#[derive(Debug)]
pub enum Error {
    /// The received message is not acceptable.
    Refused(Refusal),
    /// OpenMLS does not encrypt in the present state of the session.
    NotEncrypted(String),
    /// The state could not be read or changed.
    Failed(String),
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        failed(error)
    }
}

fn failed(error: impl fmt::Display) -> Error {
    Error::Failed(error.to_string())
}

/// A complete message from the network that has the right form, and nothing more.
pub enum Message {
    /// Perhaps an offer.
    Offer(Box<UncheckedOffer>),
    /// Perhaps the answer to our offer.
    Welcome(UncheckedWelcome),
    /// Perhaps a message in a session of ours.
    Encrypted(Box<Encrypted>),
}

/// See [`Mls::check_offer`].
pub struct UncheckedOffer(KeyPackageIn);

/// See [`Mls::join`].
pub struct UncheckedWelcome(Welcome);

/// See [`Mls::decrypt`].
pub struct Encrypted(ProtocolMessage);

impl Encrypted {
    /// The session it claims to belong to, if the ID has the form of ours.
    pub fn session(&self) -> Option<SessionId> {
        self.0.group_id().as_slice().try_into().ok()
    }
}

/// Reads a complete message.
pub fn read(message: &[u8]) -> Result<Message, Refusal> {
    const INVALID: Refusal = Refusal::Invalid("it is not a message that chut uses");
    // OpenMLS cannot read a message of a suite it does not know, so its error would
    // not say which one it is.
    if let Some(suite) = suite(message).filter(|suite| *suite != u16::from(SUITE)) {
        return Err(Refusal::Suite(suite));
    }
    let message = MlsMessageIn::tls_deserialize_exact_bytes(message).map_err(|_| INVALID)?;
    match message.extract() {
        MlsMessageBodyIn::KeyPackage(offer) => Ok(Message::Offer(Box::new(UncheckedOffer(offer)))),
        MlsMessageBodyIn::Welcome(welcome) => Ok(Message::Welcome(UncheckedWelcome(welcome))),
        MlsMessageBodyIn::PrivateMessage(message) => {
            Ok(Message::Encrypted(Box::new(Encrypted(message.into()))))
        }
        _ => Err(INVALID),
    }
}

/// The suite of an offer (wire format 5) or a Welcome (3) of MLS 1.0.
fn suite(message: &[u8]) -> Option<u16> {
    match message {
        [0, 1, 0, 5, 0, 1, high, low, ..] | [0, 1, 0, 3, high, low, ..] => {
            Some(u16::from_be_bytes([*high, *low]))
        }
        _ => None,
    }
}

/// An offer from the pinned peer that A can answer.
#[derive(Debug, Clone)]
pub struct Offer {
    key_package: KeyPackage,
    created: u64,
}

impl Offer {
    /// When it was made, in seconds since 1970.
    pub fn created(&self) -> u64 {
        self.created
    }
}

/// What an encrypted message says (WIRE-10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// B has the session.
    Acknowledgement,
    /// Chat of the peer.
    Chat {
        /// Its place among all chat of the peer in this session, from 1.
        number: u64,
        /// The chat.
        text: Text,
    },
    /// The peer sent something that is not valid, and nobody else can have done it.
    Invalid(Refusal),
}

impl Content {
    const ACKNOWLEDGEMENT: u8 = 1;
    const CHAT: u8 = 2;

    fn parse(bytes: &[u8]) -> Self {
        match bytes {
            [Self::ACKNOWLEDGEMENT] => Ok(Self::Acknowledgement),
            [Self::ACKNOWLEDGEMENT, ..] => Err("an acknowledgement says something else"),
            [Self::CHAT, chat @ ..] => Self::parse_chat(chat),
            _ => Err("this version of chut does not know its kind"),
        }
        .unwrap_or_else(|reason| {
            let length = bytes.len();
            Self::Invalid(Refusal::Content { reason, length })
        })
    }

    fn parse_chat(bytes: &[u8]) -> Result<Self, &'static str> {
        let (number, text) = bytes
            .split_first_chunk()
            .ok_or("chat has no complete number")?;
        let number = u64::from_be_bytes(*number);
        if number == 0 {
            return Err("chat has the number 0");
        }
        let text = str::from_utf8(text).map_err(|_| "chat is not UTF-8")?;
        let text = Text::new(text.to_owned()).ok_or("chat is empty or too long")?;
        Ok(Self::Chat { number, text })
    }
}

/// Whether something made at `created` can be used at `now` (SES-26).
pub fn check_age(created: u64, now: u64) -> Result<(), Refusal> {
    if created > now.saturating_add(CLOCK_DIFFERENCE) {
        Err(Refusal::Ahead(created - now))
    } else if now.saturating_sub(created) >= VALID_FOR {
        Err(Refusal::Expired)
    } else {
        Ok(())
    }
}

fn lifetime(created: u64) -> Lifetime {
    // One hour more, because OpenMLS would compare the end with a clock that is ahead.
    // It is also the longest range that OpenMLS accepts.
    let end = created.saturating_add(VALID_FOR + CLOCK_DIFFERENCE);
    Lifetime::init(created, end)
}

/// Returns the date.
fn check_dates(leaf: &LeafNode, now: u64) -> Result<u64, Refusal> {
    let LeafNodeSource::KeyPackage(lifetime) = leaf.leaf_node_source() else {
        return Err(Refusal::Invalid("it has no date"));
    };
    let created = lifetime.not_before();
    if lifetime.not_after().checked_sub(created) != Some(VALID_FOR + CLOCK_DIFFERENCE) {
        return Err(Refusal::Invalid("its dates are not 12 weeks apart"));
    }
    check_age(created, now)?;
    Ok(created)
}

/// Whether the leaf is the pinned peer's, and says nothing that chut would ignore.
fn check_member(leaf: &LeafNode, peer: Fingerprint) -> Result<(), Refusal> {
    let signer = <[u8; 32]>::try_from(leaf.signature_key().as_slice())
        .map(|key| Fingerprint::of(&key))
        .map_err(|_| Refusal::Invalid("its key has another form"))?;
    if signer != peer {
        return Err(Refusal::Unpinned(signer));
    }
    if *leaf.credential() != credential(peer) {
        return Err(Refusal::Invalid(
            "its name is not the fingerprint of its key",
        ));
    }
    check_extensions(leaf.extensions().iter())
}

fn check_extensions<'e>(
    mut extensions: impl Iterator<Item = &'e Extension>,
) -> Result<(), Refusal> {
    match extensions.next() {
        None => Ok(()),
        Some(_) => Err(Refusal::Invalid(
            "it has an extension that chut does not use",
        )),
    }
}

fn credential(fingerprint: Fingerprint) -> Credential {
    BasicCredential::new(fingerprint.as_bytes().to_vec()).into()
}

fn capabilities() -> Capabilities {
    Capabilities::builder()
        .versions(vec![ProtocolVersion::Mls10])
        .ciphersuites(vec![SUITE])
        .extensions(vec![])
        .proposals(vec![])
        .credentials(vec![CredentialType::Basic])
        .build()
}

/// The encrypted part of a message is a multiple of this, in bytes (WIRE-11).
const PADDING: usize = 64;

/// How many messages of the peer may be missing before one that is accepted (SES-19).
const MAX_SKIPPED: u32 = 1000;

/// OpenMLS does not export the type of this error, so only its text tells it from others.
/// A change of the text would make a test fail.
const TOO_MANY_SKIPPED: &str = "Generation is too far in the future to be processed.";

/// Late messages up to 64 behind the newest are accepted, and at most 1000 may be missing
/// (SES-19).
fn window() -> SenderRatchetConfiguration {
    // OpenMLS counts the newest message too.
    SenderRatchetConfiguration::new(65, MAX_SKIPPED)
}

/// What OpenMLS needs from its surroundings.
pub(crate) struct Provider<'a> {
    crypto: CryptoProvider,
    storage: SqliteStorageProvider<Json, &'a Connection>,
}

impl<'a> Provider<'a> {
    pub(crate) fn new(connection: &'a Connection) -> Result<Self, Error> {
        Ok(Self {
            crypto: CryptoProvider::new().map_err(|error| Error::Failed(format!("{error:?}")))?,
            storage: SqliteStorageProvider::new(connection),
        })
    }
}

impl<'a> OpenMlsProvider for Provider<'a> {
    type CryptoProvider = CryptoProvider;
    type RandProvider = CryptoProvider;
    type StorageProvider = SqliteStorageProvider<Json, &'a Connection>;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &Self::RandProvider {
        &self.crypto
    }
}

// The functions of OpenMLS's storage can only be called through its trait, whose crate is
// not a direct dependency.
fn delete_key_package<S: StorageProvider>(
    storage: &S,
    reference: &KeyPackageRef,
) -> Result<(), S::Error> {
    storage.delete_key_package(reference)
}

fn delete_psk<S: StorageProvider>(storage: &S, id: &PskId) -> Result<(), S::Error> {
    storage.delete_psk(id)
}

/// OpenMLS with our identity, on one transaction.
pub struct Mls<'a> {
    connection: &'a Connection,
    provider: Provider<'a>,
    signer: SignatureKeyPair,
    own: Fingerprint,
}

impl<'a> Mls<'a> {
    /// Uses the transaction that is open on `connection`.
    pub fn new(connection: &'a Connection, identity: &Identity) -> Result<Self, Error> {
        let key = identity.key();
        Ok(Self {
            connection,
            provider: Provider::new(connection)?,
            signer: SignatureKeyPair::from_raw(
                SignatureScheme::ED25519,
                key.as_bytes().to_vec(),
                key.verifying_key().as_bytes().to_vec(),
            ),
            own: identity.fingerprint(),
        })
    }

    fn credential(&self) -> CredentialWithKey {
        CredentialWithKey {
            credential: credential(self.own),
            signature_key: self.signer.public().into(),
        }
    }

    /// B: makes an offer dated `created`, and saves its private keys.
    pub fn make_offer(&self, created: u64) -> Result<Vec<u8>, Error> {
        let offer = KeyPackage::builder()
            .leaf_node_capabilities(capabilities())
            .key_package_lifetime(lifetime(created))
            .build(SUITE, &self.provider, &self.signer, self.credential())
            .map_err(failed)?;
        MlsMessageOut::from(offer.key_package().clone())
            .tls_serialize_detached()
            .map_err(failed)
    }

    /// B: deletes the private keys of an offer of ours.
    pub fn delete_offer(&self, offer: &[u8]) -> Result<(), Error> {
        let Ok(Message::Offer(offer)) = read(offer) else {
            return Err(Error::Failed("the saved offer cannot be read".to_owned()));
        };
        let reference = self
            .validate(*offer)
            .map_err(failed)?
            .hash_ref(self.provider.crypto())
            .map_err(failed)?;
        delete_key_package(self.provider.storage(), &reference).map_err(failed)
    }

    fn validate(&self, offer: UncheckedOffer) -> Result<KeyPackage, Refusal> {
        // The dates are checked by chut, which has to tell the user by how much the
        // clocks differ.
        offer
            .0
            .validate_with_lifetime_policy(
                self.provider.crypto(),
                ProtocolVersion::Mls10,
                LeafNodeLifetimePolicy::Skip,
            )
            .map_err(|_| Refusal::Invalid("an offer is damaged or its signature is wrong"))
    }

    /// A: checks everything about an offer except whether it is newer than others.
    pub fn check_offer(
        &self,
        offer: UncheckedOffer,
        peer: Fingerprint,
        now: u64,
    ) -> Result<Offer, Refusal> {
        let key_package = self.validate(offer)?;
        check_member(key_package.leaf_node(), peer).map_err(|refusal| {
            if refusal == Refusal::Unpinned(self.own) {
                Refusal::Invalid("it is an offer of your own that came back")
            } else {
                refusal
            }
        })?;
        check_extensions(key_package.extensions().iter())?;
        let created = check_dates(key_package.leaf_node(), now)?;
        Ok(Offer {
            key_package,
            created,
        })
    }

    /// A: makes a new session with the peer and returns its ID and the Welcome.
    pub fn answer(
        &self,
        offer: &Offer,
        psk: Option<&Psk>,
        now: u64,
    ) -> Result<(SessionId, Vec<u8>), Error> {
        // It may have waited for the user.
        check_age(offer.created, now)?;
        let id: SessionId = self.provider.rand().random_array().map_err(failed)?;
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(SUITE)
            .capabilities(capabilities())
            .lifetime(lifetime(now))
            .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .use_ratchet_tree_extension(true)
            .max_past_epochs(1)
            .sender_ratchet_configuration(window())
            .padding_size(PADDING)
            .build();
        let mut group = MlsGroup::new_with_group_id(
            &self.provider,
            &self.signer,
            &config,
            GroupId::from_slice(&id),
            self.credential(),
        )
        .map_err(failed)?;
        let psk_id = psk.map(|psk| self.save_psk(psk)).transpose()?;
        let commit = group
            .commit_builder()
            .leaf_node_lifetime_policy(LeafNodeLifetimePolicy::Skip)
            .propose_adds([offer.key_package.clone()])
            .propose_psks(psk_id.clone())
            .map_err(failed)?
            .load_psks(self.provider.storage())
            .map_err(failed)?
            // This fails if a key in the offer is not usable, which only its sender can cause.
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.signer,
                |_| true,
            )
            .map_err(|_| Refusal::Invalid("an offer cannot be answered"))?
            .stage_commit(&self.provider)
            .map_err(failed)?;
        let welcome = commit
            .into_welcome_msg()
            .ok_or_else(|| failed("OpenMLS made no Welcome"))?
            .tls_serialize_detached()
            .map_err(failed)?;
        group.merge_pending_commit(&self.provider).map_err(failed)?;
        self.delete_psk(psk_id)?;
        Ok((id, welcome))
    }

    /// B: joins the session of a Welcome that answers our offer, whose private keys are
    /// deleted. Returns the ID of the session.
    pub fn join(
        &self,
        welcome: UncheckedWelcome,
        peer: Fingerprint,
        psk: Option<&Psk>,
        now: u64,
    ) -> Result<SessionId, Error> {
        let config = MlsGroupJoinConfig::builder()
            .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .use_ratchet_tree_extension(true)
            .max_past_epochs(1)
            .sender_ratchet_configuration(window())
            .padding_size(PADDING)
            .build();
        let psk_id = psk.map(|psk| self.save_psk(psk)).transpose()?;
        let refused = |error| refused_welcome(error, psk.is_some());
        let welcome = ProcessedWelcome::new_from_welcome(&self.provider, &config, welcome.0)
            .map_err(refused)?;
        let used_psks = welcome.psks().len();
        let welcome = JoinBuilder::new(&self.provider, welcome)
            .leaf_node_lifetime_policy(LeafNodeLifetimePolicy::Skip)
            .build()
            .map_err(refused)?;
        let sender = welcome.welcome_sender().map_err(failed)?;
        check_member(sender, peer)?;
        check_dates(sender, now)?;
        // OpenMLS accepts a Welcome that does not use the key we have.
        match (psk_id.is_some(), used_psks) {
            (true, 0) => return Err(Refusal::Psk(PskMismatch::MissingThere).into()),
            (true, 1) | (false, 0) => {}
            _ => {
                return Err(Refusal::Invalid("a Welcome uses more than one pre-shared key").into());
            }
        }
        if welcome.members().count() != 2 {
            return Err(Refusal::Invalid("a Welcome is for a session of more than two").into());
        }
        check_extensions(welcome.group_context().extensions().iter())?;
        let id = welcome
            .group_context()
            .group_id()
            .as_slice()
            .try_into()
            .map_err(|_| Refusal::Invalid("a Welcome has a session ID of another form"))?;
        welcome.into_group(&self.provider).map_err(refused)?;
        self.delete_psk(psk_id)?;
        Ok(id)
    }

    fn save_psk(&self, psk: &Psk) -> Result<PreSharedKeyId, Error> {
        let nonce = self
            .provider
            .rand()
            .random_vec(SUITE.hash_length())
            .map_err(failed)?;
        let id = PreSharedKeyId::external(PSK_ID.to_vec(), nonce);
        id.store(&self.provider, psk.key()).map_err(failed)?;
        Ok(id)
    }

    /// OpenMLS keeps the key until it is told to forget it.
    fn delete_psk(&self, id: Option<PreSharedKeyId>) -> Result<(), Error> {
        id.map_or(Ok(()), |id| {
            delete_psk(self.provider.storage(), id.psk()).map_err(failed)
        })
    }

    fn load(&self, id: SessionId) -> Result<Option<MlsGroup>, Error> {
        MlsGroup::load(self.provider.storage(), &GroupId::from_slice(&id)).map_err(failed)
    }

    /// The epoch of a session, which must be saved.
    pub fn epoch(&self, session: SessionId) -> Result<u64, Error> {
        self.load(session)?
            .map(|group| group.epoch().as_u64())
            .ok_or_else(|| failed("the session is not saved"))
    }

    /// How many sessions and offers have keys in the database.
    pub fn saved(&self) -> Result<(u32, u32), Error> {
        let sql = "SELECT (SELECT count(DISTINCT group_id) FROM openmls_group_data),
                          (SELECT count(*) FROM openmls_key_packages)";
        Ok(self
            .connection
            .query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?)
    }

    /// B: makes the answer to a Welcome.
    pub fn acknowledge(&self, session: SessionId) -> Result<Vec<u8>, Error> {
        self.encrypt(session, &[Content::ACKNOWLEDGEMENT])
    }

    /// Encrypts chat. Each number may be used only once in a session, from 1.
    pub fn encrypt_chat(
        &self,
        session: SessionId,
        number: u64,
        text: &Text,
    ) -> Result<Vec<u8>, Error> {
        let content = [
            &[Content::CHAT],
            number.to_be_bytes().as_slice(),
            text.as_str().as_bytes(),
        ]
        .concat();
        self.encrypt(session, &content)
    }

    /// Encrypts a message of ours in the session.
    pub(crate) fn encrypt(&self, session: SessionId, content: &[u8]) -> Result<Vec<u8>, Error> {
        self.load(session)?
            .ok_or_else(|| failed("the session is not saved"))?
            .create_message(&self.provider, &self.signer, content)
            .map_err(|error| match error {
                CreateMessageError::GroupStateError(error) => {
                    Error::NotEncrypted(error.to_string())
                }
                // OpenMLS also reports a failed write to the database in this way, and
                // after that nothing may go on (ERR-4).
                error @ CreateMessageError::LibraryError(_) => failed(error),
            })?
            .tls_serialize_detached()
            .map_err(failed)
    }

    /// Decrypts a message of the peer. The same message is accepted only once.
    pub fn decrypt(&self, message: Encrypted) -> Result<Content, Error> {
        let session = message.session().ok_or(Refusal::UnknownSession)?;
        let mut group = self.load(session)?.ok_or(Refusal::UnknownSession)?;
        let message =
            group
                .process_message(&self.provider, message.0)
                .map_err(|error| match error {
                    ProcessMessageError::StorageError(error) => failed(error),
                    ProcessMessageError::ValidationError(ValidationError::UnableToDecrypt(
                        MessageDecryptionError::SecretTreeError(error),
                    )) if error.to_string() == TOO_MANY_SKIPPED => Refusal::TooManyLost.into(),
                    _ => Refusal::Invalid("it cannot be decrypted, or it arrived before").into(),
                })?;
        match message.into_content() {
            ProcessedMessageContent::ApplicationMessage(message) => {
                Ok(Content::parse(&message.into_bytes()))
            }
            _ => Err(Refusal::Invalid("this version of chut does not know its kind").into()),
        }
    }

    /// Deletes a session and its keys.
    pub fn delete_session(&self, session: SessionId) -> Result<(), Error> {
        self.load(session)?
            .ok_or_else(|| failed("the session is not saved"))?
            .delete(self.provider.storage())
            .map_err(failed)
    }
}

/// Tells a failure of ours from a Welcome that is wrong.
fn refused_welcome(error: WelcomeError<rusqlite::Error>, has_psk: bool) -> Error {
    match error {
        WelcomeError::StorageError(error)
        | WelcomeError::PublicGroupError(CreationFromExternalError::WriteToStorageError(error)) => {
            failed(error)
        }
        WelcomeError::Psk(error @ PskError::Storage) => failed(error),
        WelcomeError::NoMatchingKeyPackage => {
            Refusal::Invalid("a Welcome does not answer your waiting offer").into()
        }
        WelcomeError::Psk(PskError::KeyNotFound) if !has_psk => {
            Refusal::Psk(PskMismatch::MissingHere).into()
        }
        // The first part of the Welcome could be opened, but not the one that depends on
        // the pre-shared key.
        WelcomeError::GroupInfo(GroupInfoError::DecryptionFailed) if has_psk => {
            Refusal::Psk(PskMismatch::Different).into()
        }
        _ => Refusal::Invalid("a Welcome is damaged or not valid").into(),
    }
}

#[cfg(test)]
mod tests;
