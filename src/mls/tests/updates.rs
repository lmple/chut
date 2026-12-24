//! New keys in a session (SES-12, SES-13).

use super::*;
use openmls::prelude::{LeafNodeIndex, NewSignerBundle, ReInitProposal};

fn encrypted(message: &[u8]) -> Encrypted {
    match read(message) {
        Ok(Message::Encrypted(message)) => *message,
        _ => panic!("not encrypted"),
    }
}

impl Side {
    /// B: makes a proposal.
    fn propose(&mut self, id: SessionId) -> Vec<u8> {
        self.run(|mls| mls.propose_update(id)).unwrap()
    }

    /// A: replaces only its own keys.
    fn commit(&mut self, id: SessionId) -> Vec<u8> {
        self.run(|mls| mls.commit(id)).unwrap()
    }

    /// A: answers a proposal.
    fn renew(&mut self, proposal: &[u8], peer: Fingerprint) -> Result<Vec<u8>, Refusal> {
        refusal(self.run(|mls| mls.commit_update(encrypted(proposal), peer)))
    }

    /// B: applies a commit.
    fn apply(&mut self, commit: &[u8], peer: Fingerprint) -> Result<bool, Refusal> {
        refusal(self.run(|mls| mls.apply(encrypted(commit), peer)))
    }

    fn epoch(&mut self, id: SessionId) -> u64 {
        self.run(|mls| mls.epoch(id)).unwrap()
    }

    /// The public encryption keys of A and B, and a secret of the epoch.
    fn keys(&mut self, id: SessionId) -> ([Vec<u8>; 2], Vec<u8>) {
        self.run(|mls| {
            let group = mls.open(id)?;
            let mut keys = group.members().map(|member| member.encryption_key);
            let secret = group
                .export_secret(mls.provider.crypto(), "test", &[], 32)
                .map_err(failed)?;
            let secret = secret.as_slice().to_vec();
            Ok(([keys.next().unwrap(), keys.next().unwrap()], secret))
        })
        .unwrap()
    }

    /// Makes a message with OpenMLS that chut would not make, and then undoes everything.
    fn forge(
        &mut self,
        id: SessionId,
        make: impl FnOnce(&Mls, &mut MlsGroup) -> MlsMessageOut,
    ) -> Vec<u8> {
        let mut forged = None;
        let undone: Result<(), Error> = self.run(|mls| {
            let message = make(mls, &mut mls.open(id)?);
            forged = Some(message.tls_serialize_detached().unwrap());
            Err(failed("undo"))
        });
        assert!(undone.is_err());
        forged.unwrap()
    }
}

/// A complete update with the keys of both sides.
fn update(a: &mut Side, b: &mut Side, id: SessionId) {
    let proposal = b.propose(id);
    let commit = a.renew(&proposal, b.fingerprint()).unwrap();
    assert_eq!(b.apply(&commit, a.fingerprint()), Ok(true));
}

/// Both sides can read each other.
fn assert_in_touch(a: &mut Side, b: &mut Side, id: SessionId) {
    let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
    assert_eq!(a.decrypt(&ack), Ok(Content::Acknowledgement));
    let messages = chat(a, id, 7..=7);
    assert_eq!(number(b.decrypt(&messages[0])), Ok(7));
}

#[test]
fn an_update_of_b_replaces_the_keys_of_both() {
    let (mut a, mut b, id) = session(None);
    for epoch in 1..4 {
        let before = a.keys(id);
        assert_eq!(b.keys(id), before);
        assert_eq!((a.epoch(id), b.epoch(id)), (epoch, epoch));

        update(&mut a, &mut b, id);

        let after = a.keys(id);
        assert_eq!(b.keys(id), after);
        assert_eq!((a.epoch(id), b.epoch(id)), (epoch + 1, epoch + 1));
        assert_ne!(after.0[0], before.0[0]);
        assert_ne!(after.0[1], before.0[1]);
        assert_ne!(after.1, before.1);
        assert_in_touch(&mut a, &mut b, id);
    }
}

#[test]
fn a_can_replace_only_its_own_keys() {
    let (mut a, mut b, id) = session(None);
    let before = a.keys(id);
    let commit = a.commit(id);
    assert_eq!(b.apply(&commit, a.fingerprint()), Ok(false));
    let after = a.keys(id);
    assert_eq!(b.keys(id), after);
    assert_ne!(after.0[0], before.0[0]);
    assert_eq!(after.0[1], before.0[1]);
    assert_ne!(after.1, before.1);
    assert_in_touch(&mut a, &mut b, id);
}

#[test]
fn a_commit_that_crosses_the_proposal_replaces_it() {
    let (mut a, mut b, id) = session(None);
    let waits = |side: &mut Side| side.run(|mls| mls.has_proposal(id)).unwrap();
    let before = b.keys(id);
    assert!(!waits(&mut b));
    let proposal = b.propose(id);
    assert!(waits(&mut b));
    let commit = a.commit(id);
    assert!(a.renew(&proposal, b.fingerprint()).is_err());

    assert_eq!(b.apply(&commit, a.fingerprint()), Ok(false));
    assert!(!waits(&mut b) && !waits(&mut a));
    let between = b.keys(id);
    assert_eq!(between.0[1], before.0[1]);
    // The acknowledgement has to come first, because B cannot encrypt afterwards.
    assert_in_touch(&mut a, &mut b, id);
    update(&mut a, &mut b, id);
    assert_ne!(b.keys(id).0[1], between.0[1]);
    assert_in_touch(&mut a, &mut b, id);
}

#[test]
fn b_cannot_encrypt_while_its_proposal_waits() {
    let (mut a, mut b, id) = session(None);
    b.propose(id);
    let result = b.run(|mls| mls.acknowledge(id));
    assert!(matches!(result, Err(Error::NotEncrypted(_))));
    let messages = chat(&mut a, id, 1..=1);
    assert_eq!(number(b.decrypt(&messages[0])), Ok(1));
}

#[test]
fn the_kind_and_the_epoch_can_be_read_without_a_key() {
    let (mut a, mut b, id) = session(None);
    let says = |message: &[u8]| {
        let message = encrypted(message);
        assert_eq!(message.session(), Some(id));
        (message.kind(), message.epoch())
    };
    let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
    assert_eq!(says(&ack), (Kind::Content, 1));
    let proposal = b.propose(id);
    assert_eq!(says(&proposal), (Kind::Proposal, 1));
    let commit = a.renew(&proposal, b.fingerprint()).unwrap();
    assert_eq!(says(&commit), (Kind::Commit, 1));
    assert_eq!(says(&chat(&mut a, id, 1..=1)[0]), (Kind::Content, 2));
}

/// What a commit or proposal of a peer that is not chut may ask for, all in one place, so
/// that each is tried in both directions.
type Forgery = fn(&Mls, &mut MlsGroup, &KeyPackage, &SignatureKeyPair) -> MlsMessageOut;

fn parameters(mls: &Mls, change: Fingerprint) -> LeafNodeParameters {
    LeafNodeParameters::builder()
        .with_credential_with_key(CredentialWithKey {
            credential: credential(change),
            signature_key: mls.signer.public().into(),
        })
        .build()
}

fn more_capabilities() -> LeafNodeParameters {
    let capabilities = Capabilities::builder()
        .versions(vec![ProtocolVersion::Mls10])
        .ciphersuites(vec![SUITE, OTHER_SUITE])
        .credentials(vec![CredentialType::Basic])
        .build();
    LeafNodeParameters::builder()
        .with_capabilities(capabilities)
        .build()
}

fn extended() -> LeafNodeParameters {
    LeafNodeParameters::builder()
        .with_extensions(Extensions::single(application_id()).unwrap())
        .build()
}

fn new_signer(signer: &SignatureKeyPair) -> NewSignerBundle<'_, SignatureKeyPair> {
    let key: [u8; 32] = signer.public().try_into().unwrap();
    NewSignerBundle {
        signer,
        credential_with_key: CredentialWithKey {
            credential: credential(Fingerprint::of(&key)),
            signature_key: signer.public().into(),
        },
    }
}

const NAME: Refusal = Refusal::Invalid("its name is not the fingerprint of its key");
const EXTENSION: Refusal = Refusal::Invalid("it has an extension that chut does not use");
const CAPABILITIES: Refusal = Refusal::Invalid("an update changes more than keys");

/// Everything that is wrong is refused without a change, and afterwards all goes on.
#[test]
fn a_proposal_that_is_more_than_an_update_is_refused() {
    const OTHER: Refusal = Refusal::Invalid("your peer proposes something other than new keys");
    let (mut a, mut b, id) = session(None);
    let peer = b.fingerprint();
    let mut third = Side::new();
    let offer = third.offer(NOW);
    let third_package = third.check(&offer, third.fingerprint(), NOW).unwrap();
    let stranger = SignatureKeyPair::new(SignatureScheme::ED25519).unwrap();
    let key: [u8; 32] = stranger.public().try_into().unwrap();
    let cases: [(&str, Forgery, Refusal); 9] = [
        (
            "add",
            |mls, group, package, _| {
                let result = group.propose_add_member(&mls.provider, &mls.signer, package);
                result.unwrap().0
            },
            OTHER,
        ),
        (
            "remove",
            |mls, group, _, _| {
                let result =
                    group.propose_remove_member(&mls.provider, &mls.signer, LeafNodeIndex::new(0));
                result.unwrap().0
            },
            OTHER,
        ),
        (
            "group extension",
            |mls, group, _, _| {
                let extensions = Extensions::single(Extension::RequiredCapabilities(
                    RequiredCapabilitiesExtension::default(),
                ));
                let extensions = extensions.unwrap();
                let result =
                    group.propose_group_context_extensions(&mls.provider, extensions, &mls.signer);
                result.unwrap().0
            },
            OTHER,
        ),
        (
            "another suite",
            |mls, group, _, _| {
                let suite = ReInitProposal::new(
                    GroupId::from_slice(&[7; 16]),
                    ProtocolVersion::Mls10,
                    OTHER_SUITE,
                    Extensions::empty(),
                );
                let result = group.propose_reinit(&mls.provider, suite, &mls.signer);
                result.unwrap().0
            },
            OTHER,
        ),
        (
            "pre-shared key",
            |mls, group, _, _| {
                let id = mls.save_psk(&Psk::new(PSK)).unwrap();
                let result = group.propose_pre_shared_key(&mls.provider, &mls.signer, id);
                result.unwrap().0
            },
            OTHER,
        ),
        (
            "signature key",
            |mls, group, _, stranger| {
                let result = group.propose_self_update_with_new_signer(
                    &mls.provider,
                    &mls.signer,
                    new_signer(stranger),
                    LeafNodeParameters::default(),
                );
                result.unwrap().0
            },
            Refusal::Unpinned(Fingerprint::of(&key)),
        ),
        (
            "credential",
            |mls, group, _, _| {
                let other = parameters(mls, Fingerprint::of(&[7; 32]));
                let result = group.propose_self_update(&mls.provider, &mls.signer, other);
                result.unwrap().0
            },
            NAME,
        ),
        (
            "capabilities",
            |mls, group, _, _| {
                let more = more_capabilities();
                let result = group.propose_self_update(&mls.provider, &mls.signer, more);
                result.unwrap().0
            },
            CAPABILITIES,
        ),
        (
            "leaf extension",
            |mls, group, _, _| {
                let result = group.propose_self_update(&mls.provider, &mls.signer, extended());
                result.unwrap().0
            },
            EXTENSION,
        ),
    ];
    for (what, forgery, why) in cases {
        let proposal = b.forge(id, |mls, group| {
            forgery(mls, group, &third_package.key_package, &stranger)
        });
        let before = a.file();
        assert_eq!(a.renew(&proposal, peer), Err(why), "{what}");
        assert!(a.file() == before, "{what}");
    }

    let good = b.propose(id);
    let before = a.file();
    let why = Refusal::Unpinned(peer);
    assert_eq!(a.renew(&good, third.fingerprint()), Err(why));
    assert!(a.file() == before);
    let commit = a.renew(&good, peer).unwrap();
    assert_eq!(b.apply(&commit, a.fingerprint()), Ok(true));
    assert_in_touch(&mut a, &mut b, id);
}

#[test]
fn a_commit_that_does_more_than_replace_keys_is_refused() {
    const MORE: Refusal = Refusal::Invalid("a commit does more than replace keys");
    const NOT_VALID: Refusal = Refusal::Invalid("a commit is not valid");
    let (mut a, mut b, id) = session(None);
    let peer = a.fingerprint();
    let mut third = Side::new();
    let offer = third.offer(NOW);
    let third_package = third.check(&offer, third.fingerprint(), NOW).unwrap();
    let stranger = SignatureKeyPair::new(SignatureScheme::ED25519).unwrap();
    let key: [u8; 32] = stranger.public().try_into().unwrap();
    let cases: [(&str, Forgery, Refusal); 7] = [
        (
            "add",
            |mls, group, package, _| {
                let builder = group
                    .commit_builder()
                    .leaf_node_lifetime_policy(LeafNodeLifetimePolicy::Skip)
                    .force_self_update(true)
                    .propose_adds([package.clone()]);
                finish(mls, builder)
            },
            MORE,
        ),
        (
            "remove",
            |mls, group, _, _| {
                finish(
                    mls,
                    group
                        .commit_builder()
                        .propose_removals([LeafNodeIndex::new(1)]),
                )
            },
            MORE,
        ),
        (
            "pre-shared key",
            |mls, group, _, _| {
                let id = mls.save_psk(&Psk::new(PSK)).unwrap();
                let builder = group.commit_builder().force_self_update(true);
                finish(mls, builder.propose_psks([id]).unwrap())
            },
            NOT_VALID,
        ),
        (
            "signature key",
            |mls, group, _, stranger| {
                let result = group.self_update_with_new_signer(
                    &mls.provider,
                    &mls.signer,
                    new_signer(stranger),
                    LeafNodeParameters::default(),
                );
                result.unwrap().into_commit()
            },
            Refusal::Unpinned(Fingerprint::of(&key)),
        ),
        (
            "credential",
            |mls, group, _, _| {
                let other = parameters(mls, Fingerprint::of(&[7; 32]));
                let result = group.self_update(&mls.provider, &mls.signer, other);
                result.unwrap().into_commit()
            },
            NAME,
        ),
        (
            "capabilities",
            |mls, group, _, _| {
                let more = more_capabilities();
                let result = group.self_update(&mls.provider, &mls.signer, more);
                result.unwrap().into_commit()
            },
            CAPABILITIES,
        ),
        (
            "leaf extension",
            |mls, group, _, _| {
                let result = group.self_update(&mls.provider, &mls.signer, extended());
                result.unwrap().into_commit()
            },
            EXTENSION,
        ),
    ];
    for (what, forgery, why) in cases {
        let commit = a.forge(id, |mls, group| {
            forgery(mls, group, &third_package.key_package, &stranger)
        });
        let before = b.file();
        assert_eq!(b.apply(&commit, peer), Err(why), "{what}");
        assert!(b.file() == before, "{what}");
    }

    let good = a.commit(id);
    let before = b.file();
    let why = Refusal::Unpinned(peer);
    assert_eq!(b.apply(&good, third.fingerprint()), Err(why));
    assert!(b.file() == before);
    assert_eq!(b.apply(&good, peer), Ok(false));
    assert_in_touch(&mut a, &mut b, id);
}

const INVALID: Refusal = Refusal::Invalid("it cannot be decrypted, or it arrived before");

fn finish(
    mls: &Mls,
    builder: openmls::group::CommitBuilder<'_, openmls::group::Initial>,
) -> MlsMessageOut {
    builder
        .load_psks(mls.provider.storage())
        .unwrap()
        .build(
            mls.provider.rand(),
            mls.provider.crypto(),
            &mls.signer,
            |_| true,
        )
        .unwrap()
        .stage_commit(&mls.provider)
        .unwrap()
        .into_commit()
}

/// The commit is right in itself, but B has proposed something that chut never does.
#[test]
fn a_commit_with_another_proposal_of_b_is_refused() {
    let (mut a, mut b, id) = session(None);
    let proposal = b
        .run(|mls| {
            let mut group = mls.open(id)?;
            let extensions = Extensions::single(Extension::RequiredCapabilities(
                RequiredCapabilitiesExtension::default(),
            ));
            let extensions = extensions.unwrap();
            let (proposal, _) = group
                .propose_group_context_extensions(&mls.provider, extensions, &mls.signer)
                .map_err(failed)?;
            proposal.tls_serialize_detached().map_err(failed)
        })
        .unwrap();
    let commit = a.forge(id, |mls, group| {
        let message = group
            .process_message(&mls.provider, encrypted(&proposal).0)
            .unwrap();
        let ProcessedMessageContent::ProposalMessage(proposal) = message.into_content() else {
            panic!("not a proposal");
        };
        group
            .store_pending_proposal(mls.provider.storage(), *proposal)
            .unwrap();
        finish(mls, group.commit_builder().force_self_update(true))
    });
    let before = b.file();
    let why = Refusal::Invalid("a commit does more than replace keys");
    assert_eq!(b.apply(&commit, a.fingerprint()), Err(why));
    assert!(b.file() == before);
}

#[test]
fn a_message_of_another_kind_is_refused() {
    let (mut a, mut b, id) = session(None);
    let (of_a, of_b) = (a.fingerprint(), b.fingerprint());
    let from_b = b.forge(id, |mls, group| {
        finish(mls, group.commit_builder().force_self_update(true))
    });
    let from_a = a.forge(id, |mls, group| {
        let result = group.propose_self_update(&mls.provider, &mls.signer, Default::default());
        result.unwrap().0
    });
    let ack = b.run(|mls| mls.acknowledge(id)).unwrap();
    let said = chat(&mut a, id, 1..=1).remove(0);
    let (_c, mut d, other) = session(None);
    let theirs = d.propose(other);

    let before = a.file();
    let why = Refusal::Invalid("your peer proposes something other than new keys");
    for message in [&from_b, &ack, &from_a] {
        assert_eq!(a.renew(message, of_b), Err(why));
    }
    assert_eq!(a.renew(&theirs, of_b), Err(Refusal::UnknownSession));
    assert!(a.file() == before);

    let before = b.file();
    let why = Refusal::Invalid("it is not a commit of your peer");
    for message in [&from_a, &said, &from_b] {
        assert_eq!(b.apply(message, of_a), Err(why));
    }
    assert_eq!(b.apply(&theirs, of_a), Err(Refusal::UnknownSession));
    assert!(b.file() == before);
}

#[test]
fn a_proposal_and_a_commit_are_used_only_once() {
    let (mut a, mut b, id) = session(None);
    let (of_a, of_b) = (a.fingerprint(), b.fingerprint());
    let proposal = b.propose(id);
    let commit = a.renew(&proposal, of_b).unwrap();
    let before = a.file();
    assert_eq!(a.renew(&proposal, of_b), Err(INVALID));
    assert!(a.file() == before);
    assert_eq!(b.apply(&commit, of_a), Ok(true));
    let before = b.file();
    assert_eq!(b.apply(&commit, of_a), Err(INVALID));
    assert!(b.file() == before);
}

#[test]
fn late_chat_of_one_epoch_before_is_accepted_and_of_two_is_not() {
    let (mut a, mut b, id) = session(None);
    let (late_a, late_b) = (chat(&mut a, id, 1..=3), chat(&mut b, id, 1..=3));
    assert_eq!(number(b.decrypt(&late_a[1])), Ok(2));
    update(&mut a, &mut b, id);
    for (side, late) in [(&mut b, &late_a), (&mut a, &late_b)] {
        assert_eq!(number(side.decrypt(&late[0])), Ok(1));
        let before = side.file();
        assert_eq!(side.decrypt(&late[0]), Err(INVALID), "again");
        assert!(side.file() == before);
    }
    assert_eq!(
        b.decrypt(&late_a[1]),
        Err(INVALID),
        "read before the update"
    );
    update(&mut a, &mut b, id);
    for (side, late) in [(&mut b, &late_a), (&mut a, &late_b)] {
        let before = side.file();
        assert_eq!(side.decrypt(&late[2]), Err(INVALID));
        assert!(side.file() == before);
    }
}

#[test]
fn an_update_helps_after_too_many_lost_messages() {
    for own_only in [true, false] {
        let (mut a, mut b, id) = session(None);
        let (from_a, from_b) = (chat(&mut a, id, 1..=1002), chat(&mut b, id, 1..=1002));
        assert_eq!(b.decrypt(&from_a[1001]), Err(Refusal::TooManyLost));
        assert_eq!(a.decrypt(&from_b[1001]), Err(Refusal::TooManyLost));
        if own_only {
            let commit = a.commit(id);
            assert_eq!(b.apply(&commit, a.fingerprint()), Ok(false));
        } else {
            update(&mut a, &mut b, id);
        }
        assert_in_touch(&mut a, &mut b, id);
    }
}

#[test]
fn updates_have_the_measured_lengths_and_leave_nothing_behind() {
    let (mut a, mut b, id) = session(None);
    let room = Room::new(None, "nine_char").unwrap();
    let lines = |message: &[u8]| frame::split(message, room).unwrap().len();
    let mut rows_after = Vec::new();
    for _ in 0..3 {
        let proposal = b.propose(id);
        let commit = a.renew(&proposal, b.fingerprint()).unwrap();
        b.apply(&commit, a.fingerprint()).unwrap();
        assert_eq!((proposal.len(), lines(&proposal)), (1534, 6));
        assert_eq!((commit.len(), lines(&commit)), (4094, 16));
        let alone = a.commit(id);
        b.apply(&alone, a.fingerprint()).unwrap();
        assert_eq!((alone.len(), lines(&alone)), (4030, 16));
        rows_after.push((rows(&a), rows(&b)));
    }
    // The database does not grow with the number of updates.
    assert!(rows_after.iter().all(|rows| *rows == rows_after[0]));
    b.propose(id);
    for side in [&mut a, &mut b] {
        side.run(|mls| mls.delete_session(id)).unwrap();
        assert_eq!(rows(side), 0);
    }
}

#[test]
fn no_damaged_update_is_accepted_or_changes_anything() {
    let (mut a, mut b, id) = session(None);
    let (of_a, of_b) = (a.fingerprint(), b.fingerprint());
    let proposal = b.propose(id);
    let before = a.file();
    for proposal in damaged(&proposal) {
        if let Ok(Message::Encrypted(proposal)) = read(&proposal) {
            let result = a.run(|mls| mls.commit_update(*proposal, of_b));
            assert!(refusal(result).is_err());
        }
    }
    assert!(a.file() == before);
    let commit = a.renew(&proposal, of_b).unwrap();
    let before = b.file();
    for commit in damaged(&commit) {
        if let Ok(Message::Encrypted(commit)) = read(&commit) {
            let result = b.run(|mls| mls.apply(*commit, of_a));
            assert!(refusal(result).is_err());
        }
    }
    assert!(b.file() == before);
    assert_eq!(b.apply(&commit, of_a), Ok(true));
}

/// A peer with a good signature may still give a key that nothing can be encrypted for.
#[test]
fn an_unusable_key_of_the_peer_is_not_a_failure_of_ours() {
    let (mut a, mut b) = (Side::new(), Side::new());
    let offer = offer_with_unusable_leaf_key(&mut b);
    let (id, _) = a.answer(&offer, b.fingerprint(), None, NOW);
    let before = a.file();
    let why = Refusal::Invalid("no new keys can be made with those of your peer");
    assert_eq!(refusal(a.run(|mls| mls.commit(id))), Err(why));
    assert!(a.file() == before);
}

/// The commit is right, but the database has lost the keys that open it.
#[test]
fn missing_keys_of_ours_are_a_failure_and_not_a_wrong_commit() {
    let (mut a, mut b, id) = session(None);
    b.propose(id);
    let commit = a.commit(id);
    let result = b.run(|mls| {
        let deleted = mls
            .connection
            .execute("DELETE FROM openmls_encryption_keys", [])?;
        assert_eq!(deleted, 1);
        mls.apply(encrypted(&commit), a.fingerprint())
    });
    assert!(matches!(result, Err(Error::Failed(_))), "{result:?}");
}
