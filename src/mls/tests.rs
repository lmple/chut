use super::*;
use crate::frame::{self, Room};
use crate::store::{FILE, Store};
use openmls::prelude::{
    ApplicationIdExtension, Extension, ExtensionType, Extensions, GroupContext,
    RequiredCapabilitiesExtension,
};
use proptest::prelude::*;
use std::fs;
use std::mem;
use std::ops::{Range, RangeInclusive};
use tempfile::TempDir;

mod updates;

const NOW: u64 = 2_000_000_000;
const PSK: [u8; 32] = [
    201, 17, 88, 254, 3, 140, 77, 62, 199, 21, 90, 8, 233, 101, 180, 46, 12, 250, 66, 137, 31, 74,
    209, 5, 118, 93, 240, 27, 160, 55, 222, 149,
];
const OTHER_SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

/// One user with a throwaway identity.
struct Side {
    dir: TempDir,
    store: Store,
    identity: Identity,
}

impl Side {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Store::create(dir.path()).unwrap();
        Self {
            store: Store::open(dir.path()).unwrap(),
            dir,
            identity: Identity::generate().unwrap(),
        }
    }

    fn fingerprint(&self) -> Fingerprint {
        self.identity.fingerprint()
    }

    fn run<T>(&mut self, act: impl FnOnce(&Mls) -> Result<T, Error>) -> Result<T, Error> {
        let identity = &self.identity;
        self.store
            .save(|connection| act(&Mls::new(connection, identity)?))
    }

    fn file(&self) -> Vec<u8> {
        fs::read(self.dir.path().join(FILE)).unwrap()
    }

    fn offer(&mut self, created: u64) -> Vec<u8> {
        self.run(|mls| mls.make_offer(created)).unwrap()
    }

    fn check(&mut self, offer: &[u8], peer: Fingerprint, now: u64) -> Result<Offer, Refusal> {
        let Message::Offer(offer) = read(offer)? else {
            panic!("not an offer");
        };
        let result = self.run(|mls| Ok(mls.check_offer(*offer, peer, now)?));
        refusal(result)
    }

    fn answer(
        &mut self,
        offer: &[u8],
        peer: Fingerprint,
        psk: Option<[u8; 32]>,
        now: u64,
    ) -> (SessionId, Vec<u8>) {
        let offer = self.check(offer, peer, now).unwrap();
        self.run(|mls| mls.answer(&offer, psk.map(Psk::new).as_ref(), now))
            .unwrap()
    }

    fn join(
        &mut self,
        welcome: &[u8],
        peer: Fingerprint,
        psk: Option<[u8; 32]>,
        now: u64,
    ) -> Result<SessionId, Refusal> {
        let Message::Welcome(welcome) = read(welcome)? else {
            return Err(Refusal::Invalid("not a Welcome"));
        };
        refusal(self.run(|mls| mls.join(welcome, peer, psk.map(Psk::new).as_ref(), now)))
    }

    fn decrypt(&mut self, message: &[u8]) -> Result<Content, Refusal> {
        let Message::Encrypted(message) = read(message)? else {
            return Err(Refusal::Invalid("not encrypted"));
        };
        refusal(self.run(|mls| mls.decrypt(*message)))
    }
}

/// None of these tests may see a failure of ours.
fn refusal<T>(result: Result<T, Error>) -> Result<T, Refusal> {
    result.map_err(|error| match error {
        Error::Refused(refusal) => refusal,
        Error::NotEncrypted(error) | Error::Failed(error) => panic!("{error}"),
    })
}

/// Two sides, and the offer of the second.
fn two_sides() -> (Side, Side, Vec<u8>) {
    let (a, mut b) = (Side::new(), Side::new());
    let offer = b.offer(NOW);
    (a, b, offer)
}

/// A session between two sides that B has not acknowledged yet.
fn session(psk: Option<[u8; 32]>) -> (Side, Side, SessionId) {
    let (mut a, mut b, offer) = two_sides();
    let (id, welcome) = a.answer(&offer, b.fingerprint(), psk, NOW);
    assert_eq!(b.join(&welcome, a.fingerprint(), psk, NOW), Ok(id));
    (a, b, id)
}

fn encrypt(side: &mut Side, session: SessionId, content: &[u8]) -> Vec<u8> {
    side.run(|mls| {
        mls.load(session)?
            .unwrap()
            .create_message(&mls.provider, &mls.signer, content)
            .map_err(failed)?
            .tls_serialize_detached()
            .map_err(failed)
    })
    .unwrap()
}

#[test]
fn two_sides_start_a_session() {
    for psk in [None, Some(PSK)] {
        let (mut a, mut b, id) = session(psk);
        let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
        assert_eq!(a.decrypt(&ack), Ok(Content::Acknowledgement));
        // And the other direction.
        let message = a.run(|mls| mls.acknowledge(id)).unwrap();
        assert_eq!(b.decrypt(&message), Ok(Content::Acknowledgement));
    }
}

#[test]
fn the_date_of_an_offer_is_the_one_given() {
    let (mut a, b, offer) = two_sides();
    let offer = a.check(&offer, b.fingerprint(), NOW + 100).unwrap();
    assert_eq!(offer.created(), NOW);
}

/// Checks an offer that is wrong in one way, and that nothing is changed by it.
fn assert_offer_refused(
    what: &str,
    side: &mut Side,
    offer: &[u8],
    peer: Fingerprint,
    why: Refusal,
) {
    let before = side.file();
    let result = side.check(offer, peer, NOW).map(|offer| offer.created());
    assert_eq!(result, Err(why), "{what}");
    assert_eq!(side.file(), before, "{what}");
}

/// What can be wrong with a key package that the pinned key has signed.
struct Odd {
    suite: Ciphersuite,
    lifetime: Lifetime,
    credential: Credential,
    /// The extensions it claims to support.
    supported: Vec<ExtensionType>,
    package_extensions: Extensions<KeyPackage>,
    leaf_extensions: Extensions<LeafNode>,
}

fn odd_offer(side: &mut Side, change: impl FnOnce(&mut Odd)) -> Vec<u8> {
    let mut odd = Odd {
        suite: SUITE,
        lifetime: lifetime(NOW),
        credential: credential(side.fingerprint()),
        supported: vec![],
        package_extensions: Extensions::empty(),
        leaf_extensions: Extensions::empty(),
    };
    change(&mut odd);
    side.run(|mls| {
        let capabilities = Capabilities::builder()
            .versions(vec![ProtocolVersion::Mls10])
            .ciphersuites(vec![odd.suite])
            .credentials(vec![CredentialType::Basic])
            .extensions(odd.supported)
            .proposals(vec![])
            .build();
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(capabilities)
            .key_package_lifetime(odd.lifetime)
            .key_package_extensions(odd.package_extensions)
            .leaf_node_extensions(odd.leaf_extensions)
            .build(
                odd.suite,
                &mls.provider,
                &mls.signer,
                CredentialWithKey {
                    credential: odd.credential,
                    signature_key: mls.signer.public().into(),
                },
            )
            .map_err(failed)?;
        MlsMessageOut::from(bundle.key_package().clone())
            .tls_serialize_detached()
            .map_err(failed)
    })
    .unwrap()
}

fn application_id() -> Extension {
    Extension::ApplicationId(ApplicationIdExtension::new(b"x"))
}

#[test]
fn an_offer_made_like_ours_is_accepted() {
    let (mut a, mut b) = (Side::new(), Side::new());
    let offer = odd_offer(&mut b, |_| {});
    assert!(a.check(&offer, b.fingerprint(), NOW).is_ok());
}

#[test]
fn an_offer_with_one_thing_wrong_is_refused() {
    let (mut a, mut b, good) = two_sides();
    let peer = b.fingerprint();

    let suite = odd_offer(&mut b, |odd| odd.suite = OTHER_SUITE);
    assert_offer_refused("suite", &mut a, &suite, peer, Refusal::Suite(0x0001));
    let mut unknown = good.clone();
    unknown[6..8].copy_from_slice(&[0x99, 0x99]);
    assert_offer_refused("unknown", &mut a, &unknown, peer, Refusal::Suite(0x9999));

    let mut stranger = Side::new();
    let theirs = stranger.offer(NOW);
    let unpinned = Refusal::Unpinned(stranger.fingerprint());
    assert_offer_refused("another key", &mut a, &theirs, peer, unpinned);

    let name = odd_offer(&mut b, |odd| {
        odd.credential = credential(stranger.fingerprint());
    });
    let why = Refusal::Invalid("its name is not the fingerprint of its key");
    assert_offer_refused("credential", &mut a, &name, peer, why);

    let mut forged = good.clone();
    *forged.last_mut().unwrap() ^= 1;
    let why = Refusal::Invalid("an offer is damaged or its signature is wrong");
    assert_offer_refused("signature", &mut a, &forged, peer, why);

    let extended = odd_offer(&mut b, |odd| {
        // Without this OpenMLS refuses it already.
        odd.supported = vec![ExtensionType::LastResort];
        odd.package_extensions =
            Extensions::single(Extension::LastResort(Default::default())).unwrap();
    });
    let why = Refusal::Invalid("it has an extension that chut does not use");
    assert_offer_refused("extension", &mut a, &extended, peer, why);
    let extended = odd_offer(&mut b, |odd| {
        odd.leaf_extensions = Extensions::single(application_id()).unwrap();
    });
    assert_offer_refused("leaf extension", &mut a, &extended, peer, why);

    for range in [
        0,
        VALID_FOR,
        VALID_FOR + CLOCK_DIFFERENCE + 1,
        10 * VALID_FOR,
    ] {
        let dated = odd_offer(&mut b, |odd| {
            odd.lifetime = Lifetime::init(NOW, NOW + range)
        });
        let why = Refusal::Invalid("its dates are not 12 weeks apart");
        assert_offer_refused("range", &mut a, &dated, peer, why);
    }
    let backwards = odd_offer(&mut b, |odd| odd.lifetime = Lifetime::init(NOW, NOW - 1));
    let why = Refusal::Invalid("its dates are not 12 weeks apart");
    assert_offer_refused("backwards", &mut a, &backwards, peer, why);

    assert!(a.check(&good, peer, NOW).is_ok());
}

/// Dates seen from a clock that shows NOW, and what must come of them.
const DATES: [(u64, Result<(), Refusal>); 8] = [
    (NOW - VALID_FOR + 1, Ok(())),
    (NOW, Ok(())),
    (NOW + 59 * 60, Ok(())),
    (NOW + CLOCK_DIFFERENCE, Ok(())),
    (
        NOW + CLOCK_DIFFERENCE + 1,
        Err(Refusal::Ahead(CLOCK_DIFFERENCE + 1)),
    ),
    (NOW + 7200, Err(Refusal::Ahead(7200))),
    (NOW - VALID_FOR, Err(Refusal::Expired)),
    (NOW - VALID_FOR - 7 * 24 * 3600, Err(Refusal::Expired)),
];

#[test]
fn offers_and_welcomes_have_the_same_limits_on_their_dates() {
    for (created, expected) in DATES {
        let (mut a, mut b) = (Side::new(), Side::new());
        let peer = b.fingerprint();
        let offer = b.offer(created);
        let result = a.check(&offer, peer, NOW).map(|_| ());
        assert_eq!(result, expected, "offer {created}");

        // A's clock shows another time than B's.
        let (mut a, mut b, _) = two_sides();
        let offer = b.offer(created);
        let (_, welcome) = a.answer(&offer, b.fingerprint(), None, created);
        let result = b.join(&welcome, a.fingerprint(), None, NOW).map(|_| ());
        assert_eq!(result, expected, "Welcome {created}");
    }
}

#[test]
fn the_limits_hold_at_the_ends_of_time() {
    assert_eq!(check_age(u64::MAX, 0), Err(Refusal::Ahead(u64::MAX)));
    assert_eq!(check_age(u64::MAX, u64::MAX), Ok(()));
    assert_eq!(check_age(0, u64::MAX), Err(Refusal::Expired));
    let message = Refusal::Ahead(7200).to_string();
    assert!(message.contains("120 minutes ahead"), "{message}");
}

#[test]
fn an_offer_that_waited_too_long_is_not_answered() {
    let (mut a, b, offer) = two_sides();
    let offer = a.check(&offer, b.fingerprint(), NOW).unwrap();
    let late = refusal(a.run(|mls| mls.answer(&offer, None, NOW + VALID_FOR)));
    assert_eq!(late, Err(Refusal::Expired));
}

/// What can be wrong with a Welcome that the pinned key has signed.
struct Hostile<'a> {
    id: Vec<u8>,
    lifetime: Lifetime,
    credential: Credential,
    context_extensions: Extensions<GroupContext>,
    leaf_extensions: Extensions<LeafNode>,
    /// More members than B.
    others: Vec<&'a [u8]>,
    /// The IDs of the pre-shared keys, whose value is always `PSK`.
    psks: Vec<&'a [u8]>,
    /// Whether A replaces its own keys in the first commit, which removes its date.
    update: bool,
}

fn hostile_welcome<'a>(
    a: &mut Side,
    offer: &[u8],
    change: impl FnOnce(&mut Hostile<'a>),
) -> Vec<u8> {
    let mut hostile = Hostile {
        id: vec![5; 16],
        lifetime: lifetime(NOW),
        credential: credential(a.fingerprint()),
        context_extensions: Extensions::empty(),
        leaf_extensions: Extensions::empty(),
        others: vec![],
        psks: vec![],
        update: false,
    };
    change(&mut hostile);
    a.run(|mls| {
        let members: Vec<KeyPackage> = hostile
            .others
            .iter()
            .copied()
            .chain([offer])
            .map(|offer| match read(offer) {
                Ok(Message::Offer(offer)) => mls.validate(*offer).unwrap(),
                _ => panic!("not an offer"),
            })
            .collect();
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(SUITE)
            .capabilities(capabilities())
            .lifetime(hostile.lifetime)
            .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .use_ratchet_tree_extension(true)
            .with_group_context_extensions(hostile.context_extensions)
            .with_leaf_node_extensions(hostile.leaf_extensions)
            .unwrap()
            .build();
        let mut group = MlsGroup::new_with_group_id(
            &mls.provider,
            &mls.signer,
            &config,
            GroupId::from_slice(&hostile.id),
            CredentialWithKey {
                credential: hostile.credential,
                signature_key: mls.signer.public().into(),
            },
        )
        .map_err(failed)?;
        let psks: Vec<PreSharedKeyId> = hostile
            .psks
            .iter()
            .map(|id| {
                let nonce = mls.provider.rand().random_vec(SUITE.hash_length()).unwrap();
                let id = PreSharedKeyId::external(id.to_vec(), nonce);
                id.store(&mls.provider, &PSK).unwrap();
                id
            })
            .collect();
        let welcome = group
            .commit_builder()
            .force_self_update(hostile.update)
            .leaf_node_lifetime_policy(LeafNodeLifetimePolicy::Skip)
            .propose_adds(members)
            .propose_psks(psks)
            .map_err(failed)?
            .load_psks(mls.provider.storage())
            .map_err(failed)?
            .build(
                mls.provider.rand(),
                mls.provider.crypto(),
                &mls.signer,
                |_| true,
            )
            .map_err(failed)?
            .stage_commit(&mls.provider)
            .map_err(failed)?
            .into_welcome_msg()
            .unwrap()
            .tls_serialize_detached()
            .map_err(failed)?;
        // So that A can use the ID again.
        group.delete(mls.provider.storage()).map_err(failed)?;
        Ok(welcome)
    })
    .unwrap()
}

#[test]
fn a_welcome_with_one_thing_wrong_is_refused() {
    let (mut a, mut b, offer) = two_sides();
    let peer = a.fingerprint();
    let (mut stranger, mut third) = (Side::new(), Side::new());
    let third_offer = third.offer(NOW);

    let mut refused = |what: &str, welcome: Vec<u8>, psk: Option<[u8; 32]>, why: Refusal| {
        let before = b.file();
        assert_eq!(b.join(&welcome, peer, psk, NOW), Err(why), "{what}");
        assert_eq!(b.file(), before, "{what}");
    };

    let theirs = hostile_welcome(&mut stranger, &offer, |_| {});
    let why = Refusal::Unpinned(stranger.fingerprint());
    refused("signed by a stranger", theirs, None, why);

    let named = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.credential = credential(stranger.fingerprint());
    });
    let why = Refusal::Invalid("its name is not the fingerprint of its key");
    refused("credential", named, None, why);

    let crowd = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.others = vec![&third_offer]
    });
    let why = Refusal::Invalid("a Welcome is for a session of more than two");
    refused("third member", crowd, None, why);

    let why = Refusal::Invalid("it has an extension that chut does not use");
    let extended = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.context_extensions = Extensions::single(Extension::RequiredCapabilities(
            RequiredCapabilitiesExtension::default(),
        ))
        .unwrap();
    });
    refused("extension", extended, None, why);
    let extended = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.leaf_extensions = Extensions::single(application_id()).unwrap();
    });
    refused("leaf extension", extended, None, why);

    let undated = hostile_welcome(&mut a, &offer, |hostile| hostile.update = true);
    refused("no date", undated, None, Refusal::Invalid("it has no date"));
    let dated = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.lifetime = Lifetime::init(NOW, NOW + 10 * VALID_FOR);
    });
    let why = Refusal::Invalid("its dates are not 12 weeks apart");
    refused("range", dated, None, why);

    let id = hostile_welcome(&mut a, &offer, |hostile| hostile.id = vec![5; 17]);
    let why = Refusal::Invalid("a Welcome has a session ID of another form");
    refused("ID", id, None, why);

    let twice = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.psks = vec![PSK_ID, PSK_ID]
    });
    let why = Refusal::Invalid("a Welcome uses more than one pre-shared key");
    refused("PSK used twice", twice, Some(PSK), why);
    let other = hostile_welcome(&mut a, &offer, |hostile| {
        hostile.psks = vec![PSK_ID, b"more"]
    });
    let why = Refusal::Invalid("a Welcome is damaged or not valid");
    refused("unknown PSK", other, Some(PSK), why);

    let mut suite = hostile_welcome(&mut a, &offer, |_| {});
    suite[4..6].copy_from_slice(&[0, 1]);
    refused("suite", suite, None, Refusal::Suite(0x0001));

    let elsewhere = hostile_welcome(&mut a, &third_offer, |_| {});
    let why = Refusal::Invalid("a Welcome does not answer your waiting offer");
    refused("answers another offer", elsewhere, None, why);

    let good = hostile_welcome(&mut a, &offer, |_| {});
    assert_eq!(b.join(&good, peer, None, NOW), Ok([5; 16]));
}

#[test]
fn a_session_id_that_is_in_use_is_refused() {
    let (mut a, mut b, id) = session(None);
    let offer = b.offer(NOW + 1);
    // A cannot have two groups with one ID, but can forget the first one.
    a.run(|mls| mls.delete_session(id)).unwrap();
    let welcome = hostile_welcome(&mut a, &offer, |hostile| hostile.id = id.to_vec());
    let before = b.file();
    let why = Refusal::Invalid("a Welcome is damaged or not valid");
    assert_eq!(b.join(&welcome, a.fingerprint(), None, NOW), Err(why));
    assert_eq!(b.file(), before);
}

#[test]
fn both_sides_need_the_same_pre_shared_key() {
    let mut other = PSK;
    other[0] ^= 1;
    for (at_a, at_b, why) in [
        (Some(PSK), None, PskMismatch::MissingHere),
        (None, Some(PSK), PskMismatch::MissingThere),
        (Some(PSK), Some(other), PskMismatch::Different),
    ] {
        let (mut a, mut b, offer) = two_sides();
        let (id, welcome) = a.answer(&offer, b.fingerprint(), at_a, NOW);
        let before = b.file();
        let result = b.join(&welcome, a.fingerprint(), at_b, NOW);
        assert_eq!(result, Err(Refusal::Psk(why)));
        assert_eq!(b.file(), before);
        // Corrected on B's side, the same Welcome is accepted.
        assert_eq!(b.join(&welcome, a.fingerprint(), at_a, NOW), Ok(id));
    }
}

#[test]
fn the_pre_shared_key_is_in_no_file_afterwards() {
    let (a, b, _) = session(Some(PSK));
    let numbers: Vec<String> = PSK.iter().map(u8::to_string).collect();
    let as_saved = numbers.join(",");
    for side in [a, b] {
        let file = side.file();
        for form in [&PSK[..], as_saved.as_bytes()] {
            assert!(!file.windows(form.len()).any(|part| part == form));
        }
    }
}

#[test]
fn the_same_welcome_or_message_is_accepted_only_once() {
    let (mut a, mut b, offer) = two_sides();
    let (id, welcome) = a.answer(&offer, b.fingerprint(), None, NOW);
    b.join(&welcome, a.fingerprint(), None, NOW).unwrap();
    let why = Refusal::Invalid("a Welcome does not answer your waiting offer");
    assert_eq!(b.join(&welcome, a.fingerprint(), None, NOW), Err(why));

    let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
    a.decrypt(&ack).unwrap();
    let before = a.file();
    let why = Refusal::Invalid("it cannot be decrypted, or it arrived before");
    assert_eq!(a.decrypt(&ack), Err(why));
    assert_eq!(a.file(), before);
}

#[test]
fn only_the_exact_acknowledgement_is_one() {
    let (mut a, mut b, id) = session(None);
    for content in [&[][..], &[0], &[2], &[1, 0], &[1, 1], b"text"] {
        let message = encrypt(&mut b, id, content);
        let result = a.decrypt(&message).unwrap();
        assert!(
            matches!(result, Content::Invalid(_)),
            "{content:?}: {result:?}"
        );
    }
    let message = encrypt(&mut b, id, &[1]);
    assert_eq!(a.decrypt(&message), Ok(Content::Acknowledgement));
}

fn text(text: &str) -> Text {
    Text::new(text.to_owned()).unwrap()
}

/// Encrypts chat with these numbers, all in one transaction.
fn chat(side: &mut Side, session: SessionId, numbers: RangeInclusive<u64>) -> Vec<Vec<u8>> {
    side.run(|mls| {
        numbers
            .map(|number| mls.encrypt_chat(session, number, &text("hi")))
            .collect()
    })
    .unwrap()
}

fn number(content: Result<Content, Refusal>) -> Result<u64, Refusal> {
    content.map(|content| match content {
        Content::Chat { number, .. } => number,
        content => panic!("{content:?}"),
    })
}

impl Mls<'_> {
    /// Brings the session into a state in which OpenMLS encrypts nothing.
    pub(crate) fn block(&self, session: SessionId) {
        let mut group = self.load(session).unwrap().unwrap();
        group
            .propose_self_update(&self.provider, &self.signer, Default::default())
            .unwrap();
    }
}

#[test]
fn chat_arrives_as_it_was_sent() {
    let (mut a, mut b, id) = session(None);
    let long = "é".repeat(2048);
    for (number, said) in [(1, "hi"), (2, " \r\n\0"), (u64::MAX, &long)] {
        let text = text(said);
        let message = a.run(|mls| mls.encrypt_chat(id, number, &text)).unwrap();
        assert_eq!(b.decrypt(&message), Ok(Content::Chat { number, text }));
        let text = self::text(said);
        let message = b.run(|mls| mls.encrypt_chat(id, number, &text)).unwrap();
        assert_eq!(a.decrypt(&message), Ok(Content::Chat { number, text }));
    }
}

/// The form is also what another program would have to send (WIRE-10).
#[test]
fn chat_has_a_fixed_form() {
    let (mut a, mut b, id) = session(None);
    let message = encrypt(&mut b, id, b"\x02\0\0\0\0\0\0\x01\x02hi");
    let expected = Content::Chat {
        number: 258,
        text: text("hi"),
    };
    assert_eq!(a.decrypt(&message), Ok(expected));
}

#[test]
fn chat_with_one_thing_wrong_is_refused_without_its_content() {
    let (mut a, mut b, id) = session(None);
    let number = [0, 0, 0, 0, 0, 0, 0, 1];
    let chat = |number: &[u8], text: &[u8]| [&[2], number, text].concat();
    let too_long = b"secretword".repeat(410);
    let cases: [(Vec<u8>, &str); 9] = [
        (chat(&[], b""), "chat has no complete number"),
        (chat(&number[1..], b""), "chat has no complete number"),
        (chat(&[0; 8], b"secretword"), "chat has the number 0"),
        (chat(&number, b""), "chat is empty or too long"),
        (
            chat(&number, &too_long[..4097]),
            "chat is empty or too long",
        ),
        (chat(&number, b"secretword\xff"), "chat is not UTF-8"),
        // The first half of a character.
        (chat(&number, b"secretword\xc3"), "chat is not UTF-8"),
        (
            b"\x01secretword".to_vec(),
            "an acknowledgement says something else",
        ),
        (
            b"secretword".to_vec(),
            "this version of chut does not know its kind",
        ),
    ];
    for (content, reason) in cases {
        let message = encrypt(&mut b, id, &content);
        let length = content.len();
        let refusal = Refusal::Content { reason, length };
        assert_eq!(a.decrypt(&message), Ok(Content::Invalid(refusal)));
        assert_eq!(refusal.code(), Code::RejectedMessage);
        let report = refusal.to_string();
        assert!(report.contains(&format!("({length} bytes)")), "{report}");
        assert!(!report.contains("secretword"), "{report}");
    }
}

#[test]
fn up_to_64_messages_behind_the_newest_are_accepted() {
    // B has made its group from the Welcome, so each side has its own settings.
    let (mut from, mut to, id) = session(None);
    for _ in 0..2 {
        for (at, message) in chat(&mut from, id, 1..=65).iter().enumerate().rev() {
            assert_eq!(number(to.decrypt(message)), Ok(at as u64 + 1));
        }
        let messages = chat(&mut from, id, 66..=131);
        let (oldest, others) = messages.split_first().unwrap();
        for message in others.iter().rev() {
            assert!(to.decrypt(message).is_ok());
        }
        let before = to.file();
        let why = Refusal::Invalid("it cannot be decrypted, or it arrived before");
        for message in &messages {
            assert_eq!(to.decrypt(message), Err(why));
        }
        assert_eq!(to.decrypt(oldest), Err(why));
        assert_eq!(to.file(), before);
        mem::swap(&mut from, &mut to);
    }
}

#[test]
fn up_to_1000_messages_may_be_missing() {
    let (mut from, mut to, id) = session(None);
    for _ in 0..2 {
        let messages = chat(&mut from, id, 1..=1002);
        let before = to.file();
        // 1001 are missing before the last one.
        assert_eq!(to.decrypt(&messages[1001]), Err(Refusal::TooManyLost));
        assert_eq!(to.file(), before);
        assert_eq!(number(to.decrypt(&messages[1000])), Ok(1001));
        assert_eq!(number(to.decrypt(&messages[1001])), Ok(1002));
        mem::swap(&mut from, &mut to);
    }
    let message = Refusal::TooManyLost.to_string();
    assert!(message.contains("Run rekey"), "{message}");
}

/// The lengths of messages, as in D5 of the change chat.
#[test]
fn the_length_shows_a_text_only_in_steps_of_64_bytes() {
    // Before the encrypted part: version, format, session, epoch, kind, two lengths, the
    // encrypted sender and one more length.
    const BEFORE: usize = 62;
    let (mut a, mut b, id) = session(None);
    for side in [&mut a, &mut b] {
        let ack = side.run(|mls| mls.acknowledge(id)).unwrap();
        assert_eq!(ack.len(), 190);
        let length = |side: &mut Side, bytes: usize| {
            let text = text(&"a".repeat(bytes));
            side.run(|mls| mls.encrypt_chat(id, 1, &text))
                .unwrap()
                .len()
        };
        for bytes in 1..=300 {
            let length = length(side, bytes);
            assert_eq!((length - BEFORE) % 64, 0, "{bytes}");
            assert!(length >= bytes, "{bytes}");
        }
        for (bytes, expected) in [(1, 190), (36, 190), (37, 254), (99, 254), (100, 318)] {
            assert_eq!(length(side, bytes), expected, "{bytes}");
        }
        assert_eq!(length(side, 4096), 4286);
    }
}

#[test]
fn ordinary_text_fits_in_one_line() {
    let (mut a, _, id) = session(None);
    // The longest prefix is assumed.
    let room = Room::new(None, "nine_char").unwrap();
    let mut lines = |bytes: usize| {
        let text = text(&"a".repeat(bytes));
        let message = a.run(|mls| mls.encrypt_chat(id, 1, &text)).unwrap();
        frame::split(&message, room).unwrap().len()
    };
    assert_eq!([1, 90, 99, 100, 4096].map(&mut lines), [1, 1, 1, 2, 17]);
}

#[test]
fn messages_that_are_not_for_this_session_are_refused() {
    let (mut a, mut b, id) = session(None);
    let (_c, mut d, other) = session(None);
    let theirs = d.run(|mls| mls.acknowledge(other)).unwrap();
    let ours = a.run(|mls| mls.acknowledge(id)).unwrap();
    let commit = b
        .run(|mls| {
            let mut group = mls.load(id)?.unwrap();
            group
                .self_update(&mls.provider, &mls.signer, Default::default())
                .map_err(failed)?
                .into_commit()
                .tls_serialize_detached()
                .map_err(failed)
        })
        .unwrap();
    let unknown = Refusal::Invalid("this version of chut does not know its kind");
    let before = a.file();
    assert_eq!(a.decrypt(&theirs), Err(Refusal::UnknownSession));
    assert_eq!(a.decrypt(&ours), Err(unknown), "our own message");
    assert_eq!(a.decrypt(&commit), Err(unknown), "a commit");
    assert_eq!(a.file(), before);
}

/// How many rows OpenMLS has in the database.
fn rows(side: &Side) -> i64 {
    let connection = Connection::open(side.dir.path().join(FILE)).unwrap();
    let tables: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name LIKE 'openmls%'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        // The history of its tables, which is always there.
        .filter(|table: &String| !table.contains("migration") && !table.contains("refinery"))
        .collect();
    assert!(tables.len() > 5, "{tables:?}");
    tables
        .iter()
        .map(|table| {
            connection
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        })
        .sum()
}

#[test]
fn deleting_leaves_no_row_behind() {
    let (mut a, mut b, id) = session(Some(PSK));
    for side in [&mut a, &mut b] {
        assert!(rows(side) > 0);
        side.run(|mls| mls.delete_session(id)).unwrap();
        assert_eq!(rows(side), 0);
    }
    let offer = b.offer(NOW);
    assert!(rows(&b) > 0);
    b.run(|mls| mls.delete_offer(&offer)).unwrap();
    assert_eq!(rows(&b), 0);
}

#[test]
fn deleting_leaves_only_what_is_still_needed() {
    let (mut a, mut b, id) = session(None);
    let offer = b.offer(NOW + 1);
    let (new, welcome) = a.answer(&offer, b.fingerprint(), None, NOW + 1);
    a.run(|mls| mls.delete_session(id)).unwrap();
    let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
    assert_eq!(a.decrypt(&ack), Err(Refusal::UnknownSession));

    let withdrawn = b.offer(NOW + 2);
    let (_, late) = a.answer(&withdrawn, b.fingerprint(), None, NOW + 2);
    b.run(|mls| mls.delete_offer(&withdrawn)).unwrap();
    let why = Refusal::Invalid("a Welcome does not answer your waiting offer");
    assert_eq!(b.join(&late, a.fingerprint(), None, NOW + 2), Err(why));

    assert_eq!(b.join(&welcome, a.fingerprint(), None, NOW + 1), Ok(new));
    let ack = b.run(|mls| mls.acknowledge(new)).unwrap();
    assert_eq!(a.decrypt(&ack), Ok(Content::Acknowledgement));
}

/// Signs a part of a message as MLS does. The signature follows it, after its length.
fn sign_again(side: &Side, label: &[u8], message: &mut [u8], part: Range<usize>) {
    use ed25519_dalek::Signer;
    use openmls::prelude::tls_codec::VLBytes;

    let at = part.end + 2;
    let content = (
        VLBytes::from([b"MLS 1.0 ", label].concat()),
        VLBytes::from(message[part].to_vec()),
    );
    let content = content.tls_serialize_detached().unwrap();
    let signature = side.identity.key().sign(&content);
    message[at..at + 64].copy_from_slice(&signature.to_bytes());
}

/// An offer with a key for the Welcome that cannot be used, signed by its owner.
fn unusable_offer(side: &mut Side) -> Vec<u8> {
    // Message header (4 bytes), version, suite, length and key; at the end no
    // extensions and a signature with its length.
    let mut offer = side.offer(NOW);
    assert_eq!(offer[8..10], [0x44, 0xc0]);
    offer[10..10 + 1184].fill(0xff);
    let end = offer.len() - 66;
    sign_again(side, b"KeyPackageTBS", &mut offer, 4..end);
    offer
}

/// The same with the key for updates, which has a signature of its own.
fn offer_with_unusable_leaf_key(side: &mut Side) -> Vec<u8> {
    const LEAF: usize = 10 + 1216;
    let mut offer = side.offer(NOW);
    assert_eq!(offer[LEAF..LEAF + 2], [0x44, 0xc0]);
    offer[LEAF + 2..LEAF + 2 + 1184].fill(0xff);
    // After the leaf's signature come the extensions of the offer, which are none.
    let end = offer.len() - 66;
    sign_again(side, b"LeafNodeTBS", &mut offer, LEAF..end - 1 - 66);
    sign_again(side, b"KeyPackageTBS", &mut offer, 4..end);
    offer
}

#[test]
fn an_offer_with_an_unusable_key_is_refused_and_not_a_failure() {
    let (mut a, mut b) = (Side::new(), Side::new());
    let offer = unusable_offer(&mut b);
    let offer = a.check(&offer, b.fingerprint(), NOW).unwrap();
    let before = a.file();
    let result = refusal(a.run(|mls| mls.answer(&offer, None, NOW)));
    let why = Refusal::Invalid("an offer cannot be answered");
    assert_eq!(result, Err(why));
    assert_eq!(a.file(), before);
}

/// The message with one bit changed at each place, cut at each place, and with one byte more.
fn damaged(message: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    let changed = (0..message.len()).map(|at| {
        let mut message = message.to_vec();
        message[at] ^= 1 << (at % 8);
        message
    });
    let cut = (0..message.len()).map(|end| message[..end].to_vec());
    changed.chain(cut).chain([[message, &[0]].concat()])
}

#[test]
fn no_damaged_message_is_accepted_or_changes_anything() {
    let (mut a, mut b, offer) = two_sides();
    let (at_a, at_b) = (a.fingerprint(), b.fingerprint());

    let before = a.file();
    for offer in damaged(&offer) {
        if let Ok(Message::Offer(offer)) = read(&offer) {
            let result = a.run(|mls| Ok(mls.check_offer(*offer, at_b, NOW)?));
            assert!(refusal(result).is_err());
        }
    }
    assert_eq!(a.file(), before);

    let (id, welcome) = a.answer(&offer, at_b, Some(PSK), NOW);
    let before = b.file();
    for welcome in damaged(&welcome) {
        assert!(b.join(&welcome, at_a, Some(PSK), NOW).is_err());
    }
    assert_eq!(b.file(), before);
    b.join(&welcome, at_a, Some(PSK), NOW).unwrap();

    let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
    let before = a.file();
    for ack in damaged(&ack) {
        assert!(a.decrypt(&ack).is_err());
    }
    assert_eq!(a.file(), before);
    assert_eq!(a.decrypt(&ack), Ok(Content::Acknowledgement));
}

proptest! {
    #[test]
    fn reading_never_panics(start in 0..5_usize, rest in prop::collection::vec(any::<u8>(), 0..300)) {
        let starts: [&[u8]; 5] = [
            &[],
            &[0, 1, 0, 2],
            &[0, 1, 0, 3, 0, 0x11],
            &[0, 1, 0, 5, 0, 1, 0, 0x11],
            &[0, 1, 0, 1],
        ];
        let message = [starts[start], &rest].concat();
        if let Ok(Message::Encrypted(message)) = read(&message) {
            let _ = message.session();
        }
    }
}
