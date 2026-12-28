//! MLS for standard rooms, matching the web client's `mls-wasm` exactly:
//! OpenMLS 0.9, the RustCrypto provider, suite
//! `MLS_128_MLKEM768X25519_AES128GCM_SHA256_Ed25519` (X-Wing), Basic
//! credentials whose identity is the client id, and leaf capabilities that list
//! Cloche's `latch_host` (0xFF01) and `latch_sframe_profile` (0xFF03).
//!
//! Private keys stay in the provider's memory storage and are dropped with it.
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt;

use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _, VLBytes};
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use zeroize::Zeroizing;

pub const CIPHERSUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_AES128GCM_SHA256_Ed25519;
pub const LATCH_HOST_EXTENSION_TYPE: u16 = 0xFF01;
pub const LATCH_SFRAME_EXTENSION_TYPE: u16 = 0xFF03;
const LEGACY_MEDIA_EXTENSION_TYPE: u16 = 0xFF02;
const SFRAME_PROFILE_BODY: [u8; 2] = [0x00, 0x04];
/// RFC 9605 section 5.2: the epoch's SFrame base key is this MLS export.
const SFRAME_BASE_KEY_LABEL: &str = "SFrame 1.0 Base Key";
const SFRAME_BASE_KEY_LEN: usize = 16;
const HPKE_TRIAL_INFO: &[u8] = b"latch add-member hpke trial v1";
const XWING_MLKEM_KEY_LEN: usize = 1184;
const MLKEM768_T_LEN: usize = 1152;

/// `Guest` errors come from what a joiner sent (a package the host must refuse,
/// guest-coded, as mls-wasm's `AddMemberError::guest`). `Local` errors are ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MlsError {
    Guest(&'static str),
    Local(&'static str),
}

impl fmt::Display for MlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MlsError::Guest(w) => write!(f, "MLS: refused guest package: {w}"),
            MlsError::Local(w) => write!(f, "MLS: {w}"),
        }
    }
}

impl std::error::Error for MlsError {}

fn err<E>(what: &'static str) -> impl FnOnce(E) -> MlsError {
    move |_| MlsError::Local(what)
}

fn guest<E>(what: &'static str) -> impl FnOnce(E) -> MlsError {
    move |_| MlsError::Guest(what)
}

fn lp(out: &mut Vec<u8>, x: &[u8]) {
    out.extend_from_slice(&(x.len() as u16).to_be_bytes());
    out.extend_from_slice(x);
}

/// `latch_host := 0x01 || LP(signature_public_key) || LP(clientId)` (spec 1.10).
pub fn encode_latch_host(signature_key: &[u8], client_id: &[u8]) -> Vec<u8> {
    let mut out = vec![0x01];
    lp(&mut out, signature_key);
    lp(&mut out, client_id);
    out
}

/// Inverse of [`encode_latch_host`]: `(signature_key, client_id)`.
pub fn decode_latch_host(body: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let rest = body.strip_prefix(&[0x01])?;
    let take = |b: &[u8]| -> Option<(Vec<u8>, usize)> {
        let n = u16::from_be_bytes([*b.first()?, *b.get(1)?]) as usize;
        Some((b.get(2..2 + n)?.to_vec(), 2 + n))
    };
    let (key, used) = take(rest)?;
    let (id, _) = take(&rest[used..])?;
    Some((key, id))
}

/// The GroupContext extensions every Cloche group carries (mls-wasm `latch_host_extensions`).
fn latch_host_extensions(
    signature_key: &[u8],
    client_id: &[u8],
) -> Result<Extensions<GroupContext>, MlsError> {
    let host = Extension::Unknown(
        LATCH_HOST_EXTENSION_TYPE,
        UnknownExtension(encode_latch_host(signature_key, client_id)),
    );
    let media = Extension::Unknown(
        LATCH_SFRAME_EXTENSION_TYPE,
        UnknownExtension(SFRAME_PROFILE_BODY.to_vec()),
    );
    let required = Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(
        &[
            ExtensionType::Unknown(LATCH_HOST_EXTENSION_TYPE),
            ExtensionType::Unknown(LATCH_SFRAME_EXTENSION_TYPE),
        ],
        &[],
        &[],
    ));
    Extensions::from_vec(vec![host, media, required]).map_err(err("group extensions"))
}

/// mls-wasm `validate_media_profile`: exactly one `0xFF03` with body `00 04`, listed in
/// required capabilities, and no legacy `0xFF02`.
fn validate_media_profile<'a>(
    extensions: impl Iterator<Item = &'a Extension>,
) -> Result<(), MlsError> {
    let mut bodies: Vec<&[u8]> = Vec::new();
    let mut required_lists_media = false;
    let mut legacy = false;
    for e in extensions {
        match e {
            Extension::Unknown(LATCH_SFRAME_EXTENSION_TYPE, body) => bodies.push(body.0.as_slice()),
            Extension::Unknown(LEGACY_MEDIA_EXTENSION_TYPE, _) => legacy = true,
            Extension::RequiredCapabilities(rc) => {
                let types = rc.extension_types();
                required_lists_media |=
                    types.contains(&ExtensionType::Unknown(LATCH_SFRAME_EXTENSION_TYPE));
                legacy |= types.contains(&ExtensionType::Unknown(LEGACY_MEDIA_EXTENSION_TYPE));
            }
            _ => {}
        }
    }
    if legacy {
        return Err(MlsError::Local(
            "group carries legacy latch_media_profile (0xFF02)",
        ));
    }
    match bodies.as_slice() {
        [body] if *body == SFRAME_PROFILE_BODY.as_slice() => {}
        [] => {
            return Err(MlsError::Local(
                "group has no latch_sframe_profile (0xFF03)",
            ))
        }
        [_] => {
            return Err(MlsError::Local(
                "latch_sframe_profile (0xFF03) body is not 00 04",
            ))
        }
        _ => {
            return Err(MlsError::Local(
                "latch_sframe_profile (0xFF03) appears more than once",
            ))
        }
    }
    if !required_lists_media {
        return Err(MlsError::Local(
            "required_capabilities does not list latch_sframe_profile (0xFF03)",
        ));
    }
    Ok(())
}

/// mls-wasm `trial_hpke_seal` + `trial_xwing_halves` (R3-H1, PQ-01): refuse a
/// package key that validates but cannot really be encrypted to.
fn trial_hpke_seal(provider: &OpenMlsRustCrypto, public_key: &[u8]) -> Result<(), MlsError> {
    let unusable = MlsError::Guest("a key is not a usable HPKE public key");
    provider
        .crypto()
        .hpke_seal(
            CIPHERSUITE.hpke_config(),
            public_key,
            HPKE_TRIAL_INFO,
            &[],
            &[0u8; 32],
        )
        .map_err(|_| unusable.clone())?;
    if CIPHERSUITE.hpke_kem_algorithm() == HpkeKemType::XWingKemDraft6 {
        if public_key.len() != XWING_MLKEM_KEY_LEN + 32 {
            return Err(unusable);
        }
        let (mlkem, x25519) = public_key.split_at(XWING_MLKEM_KEY_LEN);
        if mlkem[..MLKEM768_T_LEN].iter().all(|b| *b == 0) {
            return Err(unusable);
        }
        let classical = HpkeConfig(
            HpkeKemType::DhKem25519,
            HpkeKdfType::HkdfSha256,
            HpkeAeadType::AesGcm128,
        );
        provider
            .crypto()
            .hpke_seal(classical, x25519, HPKE_TRIAL_INFO, &[], &[0u8; 32])
            .map_err(|_| unusable)?;
    }
    Ok(())
}

fn hpke_public_key_bytes(
    key: &impl openmls::prelude::tls_codec::Serialize,
) -> Result<Vec<u8>, MlsError> {
    let encoded = key.tls_serialize_detached().map_err(err("encode key"))?;
    let raw = VLBytes::tls_deserialize_exact(encoded).map_err(err("decode key"))?;
    Ok(raw.as_slice().to_vec())
}

/// A host's add: broadcast `commit`, send `welcome` to the guest only.
pub struct Added {
    pub commit: Vec<u8>,
    pub welcome: Vec<u8>,
}

/// What a joiner reads from the group it just joined, for the post-join checks.
pub struct Joined {
    pub group_id: Vec<u8>,
    /// The signature key the group's `latch_host` extension names.
    pub latch_host_key: Vec<u8>,
    pub latch_host_client_id: Vec<u8>,
    /// Every member's leaf signature key.
    pub member_signature_keys: Vec<Vec<u8>>,
}

/// Who sent a message, resolved against the tree before any merge (spec 5.5).
/// Only `Member` resolves to a leaf; the rest carry no key and so can never
/// match the host (deny by default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderKind {
    Member,
    External,
    NewMemberProposal,
    NewMemberCommit,
}

#[derive(Debug, Clone)]
pub struct SenderInfo {
    pub kind: SenderKind,
    pub leaf_index: Option<u32>,
    pub identity: Option<Vec<u8>>,
    pub signature_key: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub index: u32,
    pub identity: Vec<u8>,
    pub signature_key: Vec<u8>,
}

/// A commit's resolved proposal queue (mls-wasm `ProposalsInfo`, spec 5.6).
#[derive(Debug, Clone, Default)]
pub struct Proposals {
    /// Added members' `(identity, signature key)`.
    pub add: Vec<(Vec<u8>, Vec<u8>)>,
    /// Update proposals present (Cloche has no legitimate Update).
    pub update: u32,
    pub remove: Vec<u32>,
    pub self_remove: Vec<u32>,
    /// The `latch_host` a GroupContextExtensions proposal carries: `(key, client id)`.
    pub group_context_extensions: Option<(Vec<u8>, Vec<u8>)>,
    /// How many GroupContextExtensions proposals, whatever they contain.
    pub group_context_extensions_count: u32,
    pub psk: u32,
    pub other: u32,
}

/// A commit staged (never merged) until the policy rules on it (spec 5.7).
#[derive(Debug, Clone)]
pub struct StagedCommitInfo {
    pub sender: SenderInfo,
    pub proposals: Proposals,
    pub self_removed: bool,
    pub removed: bool,
    /// The epoch before this commit.
    pub epoch: u64,
}

/// How `apply_commit` ruled on a relayed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// Nothing to merge: an own commit, a proposal, an application message.
    /// The epoch did not move.
    Done,
    /// Another member's commit, merged: the group is at a new epoch, whose
    /// media key must be installed. `removal` when it removed someone, so the
    /// old epochs' keys must go with it.
    Merged { removal: bool },
    /// The policy refused it; the group stays at the honest epoch. Its author
    /// merged it on its own side, so it is forked from here on.
    Refused(&'static str),
    /// It removed this client: the group and its secrets are gone.
    Removed,
}

/// What `process_message` found.
#[derive(Debug)]
pub enum Processed {
    /// This client's own commit coming back: merged.
    OwnCommit,
    /// Someone else's commit: staged. Call `commit_verdict`, then accept or reject.
    Commit(StagedCommitInfo),
    /// A relayed proposal: classified and discarded, never stored (spec 5.10).
    Proposal(&'static str),
    /// An application message's plaintext and sender.
    App(Vec<u8>, SenderInfo),
}

fn resolve_sender(group: &MlsGroup, sender: &Sender) -> SenderInfo {
    match sender {
        Sender::Member(leaf) => {
            let idx = leaf.u32();
            match group.members().find(|m| m.index.u32() == idx) {
                Some(m) => SenderInfo {
                    kind: SenderKind::Member,
                    leaf_index: Some(idx),
                    identity: Some(m.credential.serialized_content().to_vec()),
                    signature_key: Some(m.signature_key.clone()),
                },
                None => SenderInfo {
                    kind: SenderKind::Member,
                    leaf_index: Some(idx),
                    identity: None,
                    signature_key: None,
                },
            }
        }
        Sender::External(_) => SenderInfo {
            kind: SenderKind::External,
            leaf_index: None,
            identity: None,
            signature_key: None,
        },
        Sender::NewMemberProposal => SenderInfo {
            kind: SenderKind::NewMemberProposal,
            leaf_index: None,
            identity: None,
            signature_key: None,
        },
        Sender::NewMemberCommit => SenderInfo {
            kind: SenderKind::NewMemberCommit,
            leaf_index: None,
            identity: None,
            signature_key: None,
        },
    }
}

fn resolve_proposals(staged: &StagedCommit) -> Result<Proposals, MlsError> {
    let mut info = Proposals::default();
    for queued in staged.queued_proposals() {
        match queued.proposal() {
            Proposal::Add(add) => {
                let leaf = add.key_package().leaf_node();
                info.add.push((
                    leaf.credential().serialized_content().to_vec(),
                    leaf.signature_key().as_slice().to_vec(),
                ));
            }
            Proposal::Update(_) => info.update += 1,
            Proposal::Remove(r) => info.remove.push(r.removed().u32()),
            Proposal::SelfRemove => match queued.sender() {
                Sender::Member(leaf) => info.self_remove.push(leaf.u32()),
                _ => info.other += 1,
            },
            Proposal::GroupContextExtensions(gce) => {
                info.group_context_extensions_count += 1;
                if let Some(unknown) = gce.extensions().unknown(LATCH_HOST_EXTENSION_TYPE) {
                    info.group_context_extensions = Some(
                        decode_latch_host(&unknown.0)
                            .ok_or(MlsError::Local("latch_host does not parse"))?,
                    );
                }
            }
            Proposal::PreSharedKey(_) => info.psk += 1,
            _ => info.other += 1,
        }
    }
    Ok(info)
}

fn proposal_kind(p: &Proposal) -> &'static str {
    match p {
        Proposal::Add(_) => "add",
        Proposal::Update(_) => "update",
        Proposal::Remove(_) => "remove",
        Proposal::SelfRemove => "selfRemove",
        Proposal::GroupContextExtensions(_) => "groupContextExtensions",
        Proposal::PreSharedKey(_) => "psk",
        _ => "other",
    }
}

/// app.js `commitVerdict`: whether a staged commit may be merged. `host` is the
/// group's current `latch_host` key; `members` the pre-merge tree. Deny by
/// default; the reason is a fixed sentence for the room's log.
pub fn commit_verdict(
    host: &[u8],
    members: &[Member],
    c: &StagedCommitInfo,
) -> Result<(), &'static str> {
    let p = &c.proposals;
    let is_host = matches!(c.sender.kind, SenderKind::Member)
        && c.sender.signature_key.as_deref() == Some(host);
    // No legitimate Update or PSK exists in Cloche: refused whoever sent it (1.10).
    if p.update > 0 {
        return Err("someone tried to rotate a member key");
    }
    if p.psk > 0 {
        return Err(if p.remove.len() + p.self_remove.len() > 0 {
            "someone tried to change the room while removing a member"
        } else {
            "someone tried to restructure the room"
        });
    }
    let leaving = |i: u32| p.remove.contains(&i) || p.self_remove.contains(&i);
    // Host handoff (3.7).
    if p.group_context_extensions_count > 0 {
        if !is_host {
            return Err("someone tried to take over the room");
        }
        if p.group_context_extensions_count > 1 {
            return Err("invalid handoff");
        }
        let Some((key, _)) = &p.group_context_extensions else {
            return Err("the host tried to leave the room with no host");
        };
        if key.as_slice() == host {
            return Err("a handoff must name a different member");
        }
        let Some(leaf) = members.iter().find(|m| &m.signature_key == key) else {
            return Err("a handoff must name a current member");
        };
        if leaving(leaf.index) {
            return Err("a handoff cannot name a member this commit removes");
        }
        return Ok(());
    }
    if is_host {
        return Ok(());
    }
    if !p.add.is_empty() {
        return Err("someone tried to add a guest without the host");
    }
    if p.other > 0 {
        return Err("someone tried to restructure the room");
    }
    if p.remove.len() + p.self_remove.len() == 0 {
        return Ok(());
    }
    // A non-host removal is legal only while the host itself is leaving (3.6).
    if let Some(h) = members.iter().find(|m| m.signature_key == host) {
        if !leaving(h.index) {
            return Err("someone tried to remove a member without the host");
        }
    }
    Ok(())
}

/// The leaf capabilities every Cloche client advertises (mls-wasm `latch_capabilities`).
pub fn latch_capabilities() -> Capabilities {
    Capabilities::new(
        Some(&[ProtocolVersion::Mls10]),
        Some(&[CIPHERSUITE]),
        Some(&[
            ExtensionType::Unknown(LATCH_HOST_EXTENSION_TYPE),
            ExtensionType::Unknown(LATCH_SFRAME_EXTENSION_TYPE),
        ]),
        None,
        Some(&[CredentialType::Basic]),
    )
}

/// One MLS identity for one connection: a fresh Ed25519 key per instance.
pub struct Client {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    credential: CredentialWithKey,
    groups: HashMap<Vec<u8>, MlsGroup>,
    pending_commits: HashMap<Vec<u8>, StagedCommit>,
    /// The next SFrame worker serial. Only `allocate_sender_serial` reads it,
    /// and it never goes back: a serial is never issued twice by this client.
    next_serial: u64,
}

/// One committed epoch, as the media authority installs it (mls-wasm
/// `media_epoch_descriptor`): one coherent snapshot, taken behind the media gate.
pub struct MediaEpoch {
    pub epoch: u64,
    /// SHA-256 of the committed GroupContext's TLS encoding.
    pub context_hash: [u8; 32],
    pub self_leaf: u32,
    /// Every member's leaf index.
    pub roster: Vec<u32>,
    /// `MLS-Exporter("SFrame 1.0 Base Key", "", 16)`.
    pub base_key: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for MediaEpoch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaEpoch")
            .field("epoch", &self.epoch)
            .field("self_leaf", &self.self_leaf)
            .field("roster", &self.roster)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mls::Client(..)")
    }
}

impl Client {
    /// `identity` is the client id, UTF-8, as the web passes it.
    pub fn new(identity: &[u8]) -> Result<Self, MlsError> {
        let provider = OpenMlsRustCrypto::default();
        let signer = SignatureKeyPair::new(CIPHERSUITE.signature_algorithm())
            .map_err(err("signature key"))?;
        signer
            .store(provider.storage())
            .map_err(err("key storage"))?;
        let credential = CredentialWithKey {
            credential: BasicCredential::new(identity.to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        Ok(Self {
            provider,
            signer,
            credential,
            groups: HashMap::new(),
            pending_commits: HashMap::new(),
            next_serial: 0,
        })
    }

    /// A fresh KeyPackage, TLS-serialized, for the key-package store.
    pub fn key_package(&self) -> Result<Vec<u8>, MlsError> {
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(latch_capabilities())
            .build(
                CIPHERSUITE,
                &self.provider,
                &self.signer,
                self.credential.clone(),
            )
            .map_err(err("key package"))?;
        bundle
            .key_package()
            .tls_serialize_detached()
            .map_err(err("serialize"))
    }

    pub fn signature_key(&self) -> Vec<u8> {
        self.signer.to_public_vec()
    }

    /// Host: a new group whose id is the room id, naming this client as `latch_host`.
    pub fn create_group(&mut self, group_id: &[u8]) -> Result<(), MlsError> {
        let client_id = self.credential.credential.serialized_content().to_vec();
        let extensions = latch_host_extensions(&self.signer.to_public_vec(), &client_id)?;
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(CIPHERSUITE)
            .use_ratchet_tree_extension(true)
            .capabilities(latch_capabilities())
            .with_group_context_extensions(extensions)
            .build();
        let group = MlsGroup::new_with_group_id(
            &self.provider,
            &self.signer,
            &config,
            GroupId::from_slice(group_id),
            self.credential.clone(),
        )
        .map_err(err("create group"))?;
        self.groups.insert(group_id.to_vec(), group);
        Ok(())
    }

    /// Host: add the guest whose package this is (mls-wasm `add_member_inner`).
    /// The package came through the server, so it is checked to name
    /// `expected_identity`, to be our suite, to advertise `0xFF03`, and to carry
    /// keys that can really be encrypted to, before any commit exists.
    pub fn add_member(
        &mut self,
        group_id: &[u8],
        key_package: &[u8],
        expected_identity: &[u8],
    ) -> Result<Added, MlsError> {
        let group = self
            .groups
            .get_mut(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        let kp = KeyPackageIn::tls_deserialize_exact(key_package)
            .map_err(guest("package does not parse"))?
            .validate(self.provider.crypto(), ProtocolVersion::Mls10)
            .map_err(guest("package does not validate"))?;
        if kp.leaf_node().credential().serialized_content() != expected_identity {
            return Err(MlsError::Guest(
                "package identity does not match the member being added",
            ));
        }
        if kp.ciphersuite() != CIPHERSUITE {
            return Err(MlsError::Guest("package is for another ciphersuite"));
        }
        if !kp
            .leaf_node()
            .capabilities()
            .extensions()
            .contains(&ExtensionType::Unknown(LATCH_SFRAME_EXTENSION_TYPE))
        {
            return Err(MlsError::Guest(
                "package does not advertise latch_sframe_profile (0xFF03)",
            ));
        }
        trial_hpke_seal(&self.provider, kp.hpke_init_key().as_slice())?;
        trial_hpke_seal(
            &self.provider,
            &hpke_public_key_bytes(kp.leaf_node().encryption_key())?,
        )?;
        let bundle = group
            .commit_builder()
            .consume_proposal_store(false)
            .propose_adds([kp])
            .force_self_update(true)
            .load_psks(self.provider.storage())
            .map_err(err("commit"))?
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.signer,
                |_| true,
            )
            .map_err(err("commit"))?
            .stage_commit(&self.provider)
            .map_err(err("commit"))?;
        let welcome: MlsMessageOut = bundle
            .to_welcome_msg()
            .ok_or(MlsError::Local("no welcome produced"))?;
        let (commit, _, _) = bundle.into_contents();
        group
            .merge_pending_commit(&self.provider)
            .map_err(err("merge"))?;
        let welcome_in: MlsMessageIn = welcome.into();
        Ok(Added {
            commit: commit.to_bytes().map_err(err("serialize commit"))?,
            welcome: welcome_in
                .tls_serialize_detached()
                .map_err(err("serialize welcome"))?,
        })
    }

    /// Host: remove these leaves in one commit (mls-wasm `remove_members`). The
    /// commit removes exactly the leaves named, never anything queued in the
    /// local proposal store (spec 5.11). Returns the commit to broadcast.
    pub fn remove_members(
        &mut self,
        group_id: &[u8],
        leaf_indices: &[u32],
    ) -> Result<Vec<u8>, MlsError> {
        if leaf_indices.is_empty() {
            return Err(MlsError::Local("no leaves to remove"));
        }
        let group = self
            .groups
            .get_mut(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        let bundle = group
            .commit_builder()
            .consume_proposal_store(false)
            .propose_removals(leaf_indices.iter().map(|i| LeafNodeIndex::new(*i)))
            .load_psks(self.provider.storage())
            .map_err(err("commit"))?
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.signer,
                |_| true,
            )
            .map_err(err("commit"))?
            .stage_commit(&self.provider)
            .map_err(err("commit"))?;
        let (commit, _, _) = bundle.into_contents();
        group
            .merge_pending_commit(&self.provider)
            .map_err(err("merge"))?;
        commit.to_bytes().map_err(err("serialize commit"))
    }

    /// Guest: join from a Welcome (mls-wasm `join_from_welcome_inner`), refusing a
    /// group without a valid media profile, and read back what the post-join
    /// checks need. The caller decides whether to keep the group.
    pub fn join_from_welcome(&mut self, welcome: &[u8]) -> Result<Joined, MlsError> {
        let msg =
            MlsMessageIn::tls_deserialize_exact(welcome).map_err(err("welcome does not parse"))?;
        let MlsMessageBodyIn::Welcome(welcome) = msg.extract() else {
            return Err(MlsError::Local("message is not a Welcome"));
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        let staged = StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None)
            .map_err(err("welcome"))?;
        validate_media_profile(staged.group_context().extensions().iter())?;
        let group = staged.into_group(&self.provider).map_err(err("join"))?;
        let host = group
            .extensions()
            .unknown(LATCH_HOST_EXTENSION_TYPE)
            .ok_or(MlsError::Local("group has no latch_host"))?;
        let (latch_host_key, latch_host_client_id) =
            decode_latch_host(&host.0).ok_or(MlsError::Local("latch_host does not parse"))?;
        let joined = Joined {
            group_id: group.group_id().as_slice().to_vec(),
            latch_host_key,
            latch_host_client_id,
            member_signature_keys: group.members().map(|m| m.signature_key).collect(),
        };
        self.groups.insert(joined.group_id.clone(), group);
        Ok(joined)
    }

    /// Processes an inbound commit, proposal or application message (mls-wasm
    /// `process_message`). A commit from someone else is staged only after the
    /// media-profile check; nothing is merged until `accept_staged_commit`.
    pub fn process_message(
        &mut self,
        group_id: &[u8],
        message: &[u8],
    ) -> Result<Processed, MlsError> {
        let group = self
            .groups
            .get_mut(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        let msg =
            MlsMessageIn::tls_deserialize_exact(message).map_err(err("message does not parse"))?;
        let pm = msg
            .try_into_protocol_message()
            .map_err(err("not a protocol message"))?;
        let processed = group
            .process_message(&self.provider, pm)
            .map_err(err("process"))?;
        let sender = resolve_sender(group, processed.sender());
        Ok(match processed.into_content() {
            ProcessedMessageContent::OwnPendingCommit => {
                group
                    .merge_pending_commit(&self.provider)
                    .map_err(err("merge"))?;
                Processed::OwnCommit
            }
            ProcessedMessageContent::OwnPrivateMessage => {
                return Err(MlsError::Local("unexpected own private message"))
            }
            ProcessedMessageContent::ApplicationMessage(app) => {
                Processed::App(app.into_bytes(), sender)
            }
            ProcessedMessageContent::ProposalMessage(p) => {
                Processed::Proposal(proposal_kind(p.proposal()))
            }
            ProcessedMessageContent::ExternalJoinProposalMessage(p) => {
                Processed::Proposal(proposal_kind(p.proposal()))
            }
            ProcessedMessageContent::StagedCommitMessage(staged) => {
                let info = StagedCommitInfo {
                    proposals: resolve_proposals(&staged)?,
                    self_removed: staged.self_removed(),
                    removed: false,
                    epoch: group.epoch().as_u64(),
                    sender,
                };
                let info = StagedCommitInfo {
                    removed: !info.proposals.remove.is_empty(),
                    ..info
                };
                // mls-wasm `check_staged_media_profile`: never upgrade a legacy group in
                // place, never leave SFrame invalid.
                validate_media_profile(group.extensions().iter())?;
                validate_media_profile(staged.group_context().extensions().iter())?;
                self.pending_commits.insert(group_id.to_vec(), *staged);
                Processed::Commit(info)
            }
        })
    }

    /// Merges the commit `process_message` staged, after the policy accepted it.
    pub fn accept_staged_commit(&mut self, group_id: &[u8]) -> Result<u64, MlsError> {
        let staged = self
            .pending_commits
            .remove(group_id)
            .ok_or(MlsError::Local("no staged commit"))?;
        let group = self
            .groups
            .get_mut(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        group
            .merge_staged_commit(&self.provider, staged)
            .map_err(err("merge"))?;
        Ok(group.epoch().as_u64())
    }

    /// Drops a staged commit without applying it: the group stays at the honest epoch.
    pub fn reject_staged_commit(&mut self, group_id: &[u8]) -> Result<(), MlsError> {
        self.pending_commits
            .remove(group_id)
            .map(|_| ())
            .ok_or(MlsError::Local("no staged commit"))
    }

    /// The group's current `latch_host`: `(signature key, client id)`.
    pub fn latch_host(&self, group_id: &[u8]) -> Result<(Vec<u8>, Vec<u8>), MlsError> {
        let g = self
            .groups
            .get(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        let ext = g
            .extensions()
            .unknown(LATCH_HOST_EXTENSION_TYPE)
            .ok_or(MlsError::Local("group has no latch_host"))?;
        decode_latch_host(&ext.0).ok_or(MlsError::Local("latch_host does not parse"))
    }

    /// The members of the group as it stands now.
    pub fn members(&self, group_id: &[u8]) -> Result<Vec<Member>, MlsError> {
        let g = self
            .groups
            .get(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        Ok(g.members()
            .map(|m| Member {
                index: m.index.u32(),
                identity: m.credential.serialized_content().to_vec(),
                signature_key: m.signature_key,
            })
            .collect())
    }

    /// Processes a relayed commit end to end with the room policy: stage, rule,
    /// then merge or reject (app.js `applyCommit`).
    pub fn apply_commit(&mut self, group_id: &[u8], message: &[u8]) -> Result<Applied, MlsError> {
        match self.process_message(group_id, message)? {
            Processed::OwnCommit | Processed::Proposal(_) | Processed::App(..) => Ok(Applied::Done),
            Processed::Commit(info) => {
                let (host, _) = self.latch_host(group_id)?;
                let members = self.members(group_id)?;
                if let Err(reason) = commit_verdict(&host, &members, &info) {
                    self.reject_staged_commit(group_id)?;
                    return Ok(Applied::Refused(reason));
                }
                if info.self_removed {
                    self.delete_group(group_id);
                    return Ok(Applied::Removed);
                }
                self.accept_staged_commit(group_id)?;
                Ok(Applied::Merged {
                    removal: info.removed,
                })
            }
        }
    }

    /// Seals one application message at the group's current epoch (mls-wasm
    /// `create_app_message`): the room's chat, hands, reactions and state.
    pub fn create_app_message(
        &mut self,
        group_id: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, MlsError> {
        let group = self
            .groups
            .get_mut(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        let out = group
            .create_message(&self.provider, &self.signer, plaintext)
            .map_err(err("create message"))?;
        out.to_bytes().map_err(err("serialize message"))
    }

    /// Opens one `chat` frame (mls-wasm `open_app_message`). Anything that is
    /// not a PrivateMessage carrying application content at the group's
    /// current epoch is refused before `process_message` runs, so a commit or
    /// proposal put in a chat frame is never decrypted, staged or counted, and
    /// a message from another epoch is refused whatever OpenMLS retains.
    pub fn open_app_message(
        &mut self,
        group_id: &[u8],
        message: &[u8],
    ) -> Result<(Vec<u8>, SenderInfo), MlsError> {
        let group = self
            .groups
            .get_mut(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        let msg =
            MlsMessageIn::tls_deserialize_exact(message).map_err(err("message does not parse"))?;
        let pm = msg
            .try_into_protocol_message()
            .map_err(err("not a protocol message"))?;
        if pm.wire_format() != WireFormat::PrivateMessage
            || pm.content_type() != ContentType::Application
        {
            return Err(MlsError::Local("not an application message"));
        }
        if pm.epoch() != group.epoch() {
            return Err(MlsError::Local("application message from another epoch"));
        }
        let processed = group
            .process_message(&self.provider, pm)
            .map_err(err("process"))?;
        let sender = resolve_sender(group, processed.sender());
        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(app) => Ok((app.into_bytes(), sender)),
            _ => Err(MlsError::Local("not an application message")),
        }
    }

    /// Drops a group and its secrets (a failed post-join check, or leaving).
    pub fn delete_group(&mut self, group_id: &[u8]) {
        self.pending_commits.remove(group_id);
        self.groups.remove(group_id);
    }

    /// The signature key `identity` holds in the room group, if it is a member
    /// other than this client (mls-wasm `room_signature_key`).
    fn room_signature_key(
        &self,
        room_group_id: &[u8],
        identity: &[u8],
    ) -> Result<Vec<u8>, MlsError> {
        if identity == self.credential.credential.serialized_content() {
            return Err(MlsError::Local("a pair needs another member"));
        }
        let room = self
            .groups
            .get(room_group_id)
            .ok_or(MlsError::Local("unknown room group"))?;
        room.members()
            .find(|m| m.credential.serialized_content() == identity)
            .map(|m| m.signature_key)
            .ok_or(MlsError::Guest("peer is not a member of the room group"))
    }

    /// Direct chats (mls-wasm `add_pair_member`): one two-person group per
    /// pair, made on the first message. The creator calls `create_group` with
    /// a fresh random id, then this to add the peer. The package came through
    /// the server, so it must carry the very signature key the peer holds in
    /// the room group, not just its name: a package the server minted under
    /// the peer's name is refused before any commit or Welcome exists. Only a
    /// group holding just this client grows this way, so the room group never
    /// does. Returns the Welcome for the peer; this side is merged and ready.
    pub fn add_pair_member(
        &mut self,
        pair_group_id: &[u8],
        key_package: &[u8],
        room_group_id: &[u8],
        peer_identity: &[u8],
    ) -> Result<Vec<u8>, MlsError> {
        if pair_group_id == room_group_id {
            return Err(MlsError::Local("the room group is not a pair group"));
        }
        let expected_key = self.room_signature_key(room_group_id, peer_identity)?;
        let pair = self
            .groups
            .get(pair_group_id)
            .ok_or(MlsError::Local("unknown pair group"))?;
        if pair.members().count() != 1 {
            return Err(MlsError::Local("a pair group takes one peer, once"));
        }
        let kp = KeyPackageIn::tls_deserialize_exact(key_package)
            .map_err(guest("package does not parse"))?
            .validate(self.provider.crypto(), ProtocolVersion::Mls10)
            .map_err(guest("package does not validate"))?;
        if kp.leaf_node().signature_key().as_slice() != expected_key.as_slice() {
            return Err(MlsError::Guest(
                "package signature key is not the peer's room key",
            ));
        }
        Ok(self
            .add_member(pair_group_id, key_package, peer_identity)?
            .welcome)
    }

    /// The peer's side of [`Client::add_pair_member`] (mls-wasm
    /// `join_pair_from_welcome`). Refused, with nothing kept, unless the group
    /// is new to this client, on our suite and media profile, and holds
    /// exactly two members: this client, and `peer_identity` with the
    /// signature key it holds in the room group. Returns the pair's group id.
    pub fn join_pair_from_welcome(
        &mut self,
        welcome: &[u8],
        room_group_id: &[u8],
        peer_identity: &[u8],
    ) -> Result<Vec<u8>, MlsError> {
        let expected_key = self.room_signature_key(room_group_id, peer_identity)?;
        let msg = MlsMessageIn::tls_deserialize_exact(welcome)
            .map_err(guest("welcome does not parse"))?;
        let MlsMessageBodyIn::Welcome(welcome) = msg.extract() else {
            return Err(MlsError::Guest("message is not a Welcome"));
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        let staged = StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None)
            .map_err(guest("welcome"))?;
        let gid = staged.group_context().group_id().as_slice().to_vec();
        if gid.as_slice() == room_group_id || self.groups.contains_key(&gid) {
            return Err(MlsError::Guest("a pair Welcome must make a new group"));
        }
        if staged.group_context().ciphersuite() != CIPHERSUITE {
            return Err(MlsError::Guest(
                "pair group is not on the pinned ciphersuite",
            ));
        }
        validate_media_profile(staged.group_context().extensions().iter())?;
        let own_key = self.signer.to_public_vec();
        let own_identity = self.credential.credential.serialized_content();
        let is = |m: &openmls::group::Member, identity: &[u8], key: &[u8]| {
            m.credential.serialized_content() == identity && m.signature_key.as_slice() == key
        };
        let members: Vec<openmls::group::Member> = staged.members().collect();
        let holds_self = members.iter().any(|m| is(m, own_identity, &own_key));
        let holds_peer = members.iter().any(|m| is(m, peer_identity, &expected_key));
        if members.len() != 2 || !holds_self || !holds_peer {
            return Err(MlsError::Guest(
                "a pair Welcome must hold exactly this client and the peer",
            ));
        }
        let group = staged.into_group(&self.provider).map_err(err("join"))?;
        self.groups.insert(gid.clone(), group);
        Ok(gid)
    }

    pub fn has_group(&self, group_id: &[u8]) -> bool {
        self.groups.contains_key(group_id)
    }

    /// The group's current epoch.
    pub fn epoch(&self, group_id: &[u8]) -> Option<u64> {
        self.groups.get(group_id).map(|g| g.epoch().as_u64())
    }

    /// The epoch authenticator (RFC 9420 section 8.7): equal on two members
    /// exactly when they hold the same group state.
    pub fn epoch_authenticator(&self, group_id: &[u8]) -> Option<Vec<u8>> {
        self.groups
            .get(group_id)
            .map(|g| g.epoch_authenticator().as_slice().to_vec())
    }

    /// An exporter secret (RFC 9420 section 8.5), e.g. the SFrame base key.
    pub fn export_secret(
        &self,
        group_id: &[u8],
        label: &str,
        len: usize,
    ) -> Result<Vec<u8>, MlsError> {
        let g = self
            .groups
            .get(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        g.export_secret(self.provider.crypto(), label, b"", len)
            .map_err(err("export"))
    }

    /// The one gate for every media export (mls-wasm `media_group`): the group
    /// exists, has no commit staged (ours or a received one), is still active,
    /// sits at the pinned suite and carries a valid SFrame profile.
    fn media_group(&self, group_id: &[u8]) -> Result<&MlsGroup, MlsError> {
        let group = self
            .groups
            .get(group_id)
            .ok_or(MlsError::Local("unknown group"))?;
        if self.pending_commits.contains_key(group_id) || group.pending_commit().is_some() {
            return Err(MlsError::Local(
                "a commit is staged: media keys wait until it is ruled on",
            ));
        }
        if !group.is_active() {
            return Err(MlsError::Local("this client was removed from the group"));
        }
        if group.ciphersuite() != CIPHERSUITE {
            return Err(MlsError::Local("group is not at the pinned suite"));
        }
        validate_media_profile(group.extensions().iter())?;
        Ok(group)
    }

    /// The committed epoch's media descriptor.
    pub fn media_epoch(&self, group_id: &[u8]) -> Result<MediaEpoch, MlsError> {
        let group = self.media_group(group_id)?;
        let context = group
            .public_group()
            .group_context()
            .tls_serialize_detached()
            .map_err(err("serialize group context"))?;
        let hash = self
            .provider
            .crypto()
            .hash(HashType::Sha2_256, &context)
            .map_err(err("hash group context"))?;
        let context_hash = hash
            .try_into()
            .map_err(|_| MlsError::Local("group context hash is not 32 bytes"))?;
        let base_key = Zeroizing::new(
            group
                .export_secret(
                    self.provider.crypto(),
                    SFRAME_BASE_KEY_LABEL,
                    &[],
                    SFRAME_BASE_KEY_LEN,
                )
                .map_err(err("SFrame exporter"))?,
        );
        Ok(MediaEpoch {
            epoch: group.epoch().as_u64(),
            context_hash,
            self_leaf: group.own_leaf_index().u32(),
            roster: group.members().map(|m| m.index.u32()).collect(),
            base_key,
        })
    }

    /// Issues the next SFrame worker serial, behind the media gate. The serial
    /// is consumed before anything else can fail, so it is never issued twice;
    /// past `u32::MAX` the session must end (mls-wasm `allocate_sender_key`).
    pub fn allocate_sender_serial(&mut self, group_id: &[u8]) -> Result<u32, MlsError> {
        self.media_group(group_id)?;
        let serial = u32::try_from(self.next_serial)
            .map_err(|_| MlsError::Local("media sender serials exhausted: rejoin required"))?;
        self.next_serial += 1;
        Ok(serial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_package_validates_with_the_latch_shape() {
        let c = Client::new(b"guest-1").unwrap();
        let bytes = c.key_package().unwrap();
        let kp_in = KeyPackageIn::tls_deserialize_exact(bytes.as_slice()).unwrap();
        let provider = OpenMlsRustCrypto::default();
        let kp = kp_in
            .validate(provider.crypto(), ProtocolVersion::Mls10)
            .unwrap();
        assert_eq!(kp.ciphersuite(), CIPHERSUITE);
        let leaf = kp.leaf_node();
        let caps = leaf.capabilities();
        assert!(caps
            .extensions()
            .contains(&ExtensionType::Unknown(LATCH_HOST_EXTENSION_TYPE)));
        assert!(caps
            .extensions()
            .contains(&ExtensionType::Unknown(LATCH_SFRAME_EXTENSION_TYPE)));
        assert_eq!(caps.ciphersuites(), &[CIPHERSUITE.into()]);
        let cred = BasicCredential::try_from(leaf.credential().clone()).unwrap();
        assert_eq!(cred.identity(), b"guest-1");

        // Each package is fresh: new init key and new bytes.
        assert_ne!(c.key_package().unwrap(), bytes);
    }

    #[test]
    fn latch_host_codec_round_trips_and_refuses_damage() {
        let body = encode_latch_host(&[7u8; 32], b"host-1");
        assert_eq!(
            decode_latch_host(&body),
            Some((vec![7u8; 32], b"host-1".to_vec()))
        );
        assert_eq!(decode_latch_host(&body[..10]), None);
        let mut v2 = body.clone();
        v2[0] = 2;
        assert_eq!(decode_latch_host(&v2), None);
    }

    #[test]
    fn host_adds_guest_and_both_share_the_epoch_secret() {
        let room = b"AbCdEfGhIjKlMnOpQrStUv";
        let mut host = Client::new(b"host-1").unwrap();
        host.create_group(room).unwrap();
        let mut guest = Client::new(b"guest-1").unwrap();
        let kp = guest.key_package().unwrap();

        // A package naming someone else is refused, guest-coded, before any commit.
        assert!(matches!(
            host.add_member(room, &kp, b"mallory"),
            Err(MlsError::Guest(_))
        ));
        assert_eq!(host.epoch(room), Some(0));

        let added = host.add_member(room, &kp, b"guest-1").unwrap();
        let joined = guest.join_from_welcome(&added.welcome).unwrap();
        assert_eq!(joined.group_id, room);
        assert_eq!(joined.latch_host_key, host.signature_key());
        assert_eq!(joined.latch_host_client_id, b"host-1");
        assert!(joined.member_signature_keys.contains(&host.signature_key()));
        assert_eq!(guest.epoch(room), host.epoch(room));
        assert_eq!(
            guest
                .export_secret(room, "SFrame 1.0 Base Key", 16)
                .unwrap(),
            host.export_secret(room, "SFrame 1.0 Base Key", 16).unwrap()
        );
    }

    #[test]
    fn a_welcome_is_not_accepted_twice_and_garbage_is_refused() {
        let room = b"room-2";
        let mut host = Client::new(b"h").unwrap();
        host.create_group(room).unwrap();
        let mut guest = Client::new(b"g").unwrap();
        let added = host
            .add_member(room, &guest.key_package().unwrap(), b"g")
            .unwrap();
        assert!(guest.join_from_welcome(b"not a welcome").is_err());
        assert!(
            guest.join_from_welcome(&added.commit).is_err(),
            "a commit is not a Welcome"
        );
        guest.join_from_welcome(&added.welcome).unwrap();
    }

    #[test]
    fn app_messages_open_only_at_their_own_epoch() {
        let room = b"room-chat";
        let mut host = Client::new(b"host").unwrap();
        host.create_group(room).unwrap();
        let mut a = Client::new(b"a").unwrap();
        let w = host
            .add_member(room, &a.key_package().unwrap(), b"a")
            .unwrap();
        a.join_from_welcome(&w.welcome).unwrap();

        let sealed = a.create_app_message(room, b"hello").unwrap();
        let (data, sender) = host.open_app_message(room, &sealed).unwrap();
        assert_eq!(data, b"hello");
        assert_eq!(sender.kind, SenderKind::Member);
        assert_eq!(sender.identity.as_deref(), Some(&b"a"[..]));
        assert_eq!(sender.signature_key, Some(a.signature_key()));

        // Sealed, then a commit moves the room on: no one can open it.
        let stale = a.create_app_message(room, b"late").unwrap();
        let mut b = Client::new(b"b").unwrap();
        let add_b = host
            .add_member(room, &b.key_package().unwrap(), b"b")
            .unwrap();
        a.apply_commit(room, &add_b.commit).unwrap();
        b.join_from_welcome(&add_b.welcome).unwrap();
        assert!(
            host.open_app_message(room, &stale).is_err(),
            "another epoch"
        );
        assert!(b.open_app_message(room, &stale).is_err());

        // A commit put in a chat frame is never processed as one.
        let mut c = Client::new(b"c").unwrap();
        let add_c = host
            .add_member(room, &c.key_package().unwrap(), b"c")
            .unwrap();
        assert!(a.open_app_message(room, &add_c.commit).is_err());
        assert_eq!(
            a.apply_commit(room, &add_c.commit).unwrap(),
            Applied::Merged { removal: false },
            "the refused frame left the commit unprocessed"
        );
        c.join_from_welcome(&add_c.welcome).unwrap();
        let (data, _) = c
            .open_app_message(room, &a.create_app_message(room, b"hi c").unwrap())
            .unwrap();
        assert_eq!(data, b"hi c");
    }

    /// Host and two guests in one room, every member in step.
    fn room_of_three() -> (Client, Client, Client) {
        let mut host = Client::new(b"host").unwrap();
        host.create_group(b"room").unwrap();
        let mut ama = Client::new(b"ama").unwrap();
        let a = host
            .add_member(b"room", &ama.key_package().unwrap(), b"ama")
            .unwrap();
        ama.join_from_welcome(&a.welcome).unwrap();
        let mut ben = Client::new(b"ben").unwrap();
        let b = host
            .add_member(b"room", &ben.key_package().unwrap(), b"ben")
            .unwrap();
        ben.join_from_welcome(&b.welcome).unwrap();
        ama.apply_commit(b"room", &b.commit).unwrap();
        (host, ama, ben)
    }

    #[test]
    fn two_members_make_a_pair_that_only_they_can_read() {
        let (mut host, mut ama, mut ben) = room_of_three();
        ben.create_group(b"pair").unwrap();
        let welcome = ben
            .add_pair_member(b"pair", &ama.key_package().unwrap(), b"room", b"ama")
            .unwrap();
        assert_eq!(
            ama.join_pair_from_welcome(&welcome, b"room", b"ben")
                .unwrap(),
            b"pair"
        );
        let sealed = ama.create_app_message(b"pair", b"psst").unwrap();
        let (plain, sender) = ben.open_app_message(b"pair", &sealed).unwrap();
        assert_eq!(plain, b"psst");
        assert_eq!(sender.identity.as_deref(), Some(&b"ama"[..]));
        // The host holds the room, not the pair.
        assert!(host.open_app_message(b"room", &sealed).is_err());
        assert!(!host.has_group(b"pair"));
        // A pair takes one peer, once; the room is never one.
        assert!(ben
            .add_pair_member(b"pair", &host.key_package().unwrap(), b"room", b"host")
            .is_err());
        assert!(ben
            .add_pair_member(b"room", &ama.key_package().unwrap(), b"room", b"ama")
            .is_err());
        // The same Welcome twice makes nothing new.
        assert!(ama
            .join_pair_from_welcome(&welcome, b"room", b"ben")
            .is_err());
    }

    #[test]
    fn a_pair_refuses_a_package_or_welcome_that_is_not_the_peers() {
        let (_host, mut ama, mut ben) = room_of_three();
        // The server minting a package under ama's name: another key.
        let forged = Client::new(b"ama").unwrap();
        ben.create_group(b"pair").unwrap();
        assert_eq!(
            ben.add_pair_member(b"pair", &forged.key_package().unwrap(), b"room", b"ama"),
            Err(MlsError::Guest(
                "package signature key is not the peer's room key"
            ))
        );
        // Someone outside the room, and this client itself.
        let stranger = Client::new(b"zed").unwrap();
        assert!(ben
            .add_pair_member(b"pair", &stranger.key_package().unwrap(), b"room", b"zed")
            .is_err());
        assert!(ben
            .add_pair_member(b"pair", &ben.key_package().unwrap(), b"room", b"ben")
            .is_err());
        // A Welcome from someone outside the room, under ben's name.
        let mut fake_ben = Client::new(b"ben").unwrap();
        fake_ben.create_group(b"fake").unwrap();
        let welcome = fake_ben
            .add_member(b"fake", &ama.key_package().unwrap(), b"ama")
            .unwrap()
            .welcome;
        assert!(ama
            .join_pair_from_welcome(&welcome, b"room", b"ben")
            .is_err());
        assert!(!ama.has_group(b"fake"));
    }

    #[test]
    fn members_apply_the_hosts_commit_and_stay_in_step() {
        let room = b"room-3";
        let mut host = Client::new(b"host").unwrap();
        host.create_group(room).unwrap();
        let mut a = Client::new(b"a").unwrap();
        let w = host
            .add_member(room, &a.key_package().unwrap(), b"a")
            .unwrap();
        a.join_from_welcome(&w.welcome).unwrap();

        let mut b = Client::new(b"b").unwrap();
        let add_b = host
            .add_member(room, &b.key_package().unwrap(), b"b")
            .unwrap();
        assert_eq!(
            a.apply_commit(room, &add_b.commit).unwrap(),
            Applied::Merged { removal: false },
            "the host's add is accepted"
        );
        b.join_from_welcome(&add_b.welcome).unwrap();
        let auth = host.epoch_authenticator(room).unwrap();
        assert_eq!(a.epoch_authenticator(room).unwrap(), auth);
        assert_eq!(b.epoch_authenticator(room).unwrap(), auth);
    }

    #[test]
    fn members_share_each_epochs_media_descriptor_behind_the_gate() {
        let room = b"room-6";
        let mut host = Client::new(b"host").unwrap();
        host.create_group(room).unwrap();
        let mut a = Client::new(b"a").unwrap();
        let w = host
            .add_member(room, &a.key_package().unwrap(), b"a")
            .unwrap();
        a.join_from_welcome(&w.welcome).unwrap();

        let h1 = host.media_epoch(room).unwrap();
        let a1 = a.media_epoch(room).unwrap();
        assert_eq!((h1.epoch, a1.epoch), (1, 1));
        assert_eq!(h1.context_hash, a1.context_hash);
        assert_eq!(*h1.base_key, *a1.base_key);
        assert_eq!(
            *a1.base_key,
            a.export_secret(room, SFRAME_BASE_KEY_LABEL, 16).unwrap()
        );
        assert_eq!(h1.roster, a1.roster);
        assert_ne!(h1.self_leaf, a1.self_leaf);
        assert!(a1.roster.contains(&a1.self_leaf));
        assert!(!format!("{a1:?}").contains("base_key"));

        // A staged commit closes the gate until it is ruled on.
        let b = Client::new(b"b").unwrap();
        let add_b = host
            .add_member(room, &b.key_package().unwrap(), b"b")
            .unwrap();
        assert!(matches!(
            a.process_message(room, &add_b.commit).unwrap(),
            Processed::Commit(_)
        ));
        assert!(a.media_epoch(room).is_err());
        assert!(a.allocate_sender_serial(room).is_err());
        a.accept_staged_commit(room).unwrap();

        let a2 = a.media_epoch(room).unwrap();
        assert_eq!(a2.epoch, 2);
        assert_eq!(
            a2.context_hash,
            host.media_epoch(room).unwrap().context_hash
        );
        assert_ne!(a2.context_hash, a1.context_hash);
        assert_ne!(*a2.base_key, *a1.base_key);
        assert!(a.media_epoch(b"no-such-room").is_err());
    }

    #[test]
    fn sender_serials_are_never_issued_twice() {
        let room = b"room-7";
        let mut host = Client::new(b"host").unwrap();
        host.create_group(room).unwrap();
        // A refused gate burns nothing.
        assert!(host.allocate_sender_serial(b"no-such-room").is_err());
        assert_eq!(host.allocate_sender_serial(room).unwrap(), 0);
        assert_eq!(host.allocate_sender_serial(room).unwrap(), 1);
        host.next_serial = u64::from(u32::MAX);
        assert_eq!(host.allocate_sender_serial(room).unwrap(), u32::MAX);
        assert!(host.allocate_sender_serial(room).is_err());
        assert!(
            host.allocate_sender_serial(room).is_err(),
            "and stays exhausted"
        );
    }

    #[test]
    fn a_member_the_host_removes_loses_the_group() {
        let room = b"room-5";
        let mut host = Client::new(b"host").unwrap();
        host.create_group(room).unwrap();
        let mut a = Client::new(b"a").unwrap();
        let w = host
            .add_member(room, &a.key_package().unwrap(), b"a")
            .unwrap();
        a.join_from_welcome(&w.welcome).unwrap();
        let leaf = a
            .members(room)
            .unwrap()
            .into_iter()
            .find(|m| m.identity == b"a")
            .unwrap()
            .index;

        assert!(host.remove_members(room, &[]).is_err());
        let commit = host.remove_members(room, &[leaf]).unwrap();

        assert_eq!(a.apply_commit(room, &commit).unwrap(), Applied::Removed);
        assert!(!a.has_group(room), "the group and its secrets are gone");
    }

    #[test]
    fn a_guest_cannot_add_someone_without_the_host() {
        let room = b"room-4";
        let mut host = Client::new(b"host").unwrap();
        host.create_group(room).unwrap();
        let mut a = Client::new(b"a").unwrap();
        let w = host
            .add_member(room, &a.key_package().unwrap(), b"a")
            .unwrap();
        a.join_from_welcome(&w.welcome).unwrap();
        let mut b = Client::new(b"b").unwrap();
        let w = host
            .add_member(room, &b.key_package().unwrap(), b"b")
            .unwrap();
        a.apply_commit(room, &w.commit).unwrap();
        b.join_from_welcome(&w.welcome).unwrap();

        // Guest A slips in a plant. A real member's commit, signed and valid MLS.
        let plant = Client::new(b"plant").unwrap();
        let rogue = a
            .add_member(room, &plant.key_package().unwrap(), b"plant")
            .unwrap();
        let before = b.epoch(room);
        assert_eq!(
            b.apply_commit(room, &rogue.commit).unwrap(),
            Applied::Refused("someone tried to add a guest without the host")
        );
        assert_eq!(
            b.epoch(room),
            before,
            "the refused commit leaves B at the honest epoch"
        );
        assert_eq!(b.epoch_authenticator(room), host.epoch_authenticator(room));
    }

    #[test]
    fn policy_rules_by_hand() {
        let host = vec![1u8; 32];
        let members = vec![
            Member {
                index: 0,
                identity: b"h".to_vec(),
                signature_key: host.clone(),
            },
            Member {
                index: 1,
                identity: b"a".to_vec(),
                signature_key: vec![2u8; 32],
            },
        ];
        let from = |key: &[u8]| SenderInfo {
            kind: SenderKind::Member,
            leaf_index: Some(0),
            identity: None,
            signature_key: Some(key.to_vec()),
        };
        let commit = |sender: SenderInfo, proposals: Proposals| StagedCommitInfo {
            sender,
            proposals,
            self_removed: false,
            removed: false,
            epoch: 1,
        };
        let add = Proposals {
            add: vec![(b"x".to_vec(), vec![3u8; 32])],
            ..Proposals::default()
        };
        assert_eq!(
            commit_verdict(&host, &members, &commit(from(&host), add.clone())),
            Ok(())
        );
        let external = SenderInfo {
            kind: SenderKind::External,
            leaf_index: None,
            identity: None,
            signature_key: None,
        };
        assert!(
            commit_verdict(&host, &members, &commit(external, add)).is_err(),
            "no key, never the host"
        );
        let update = Proposals {
            update: 1,
            ..Proposals::default()
        };
        assert!(
            commit_verdict(&host, &members, &commit(from(&host), update)).is_err(),
            "not even the host may rotate a key"
        );
        let takeover = Proposals {
            group_context_extensions_count: 1,
            group_context_extensions: Some((vec![2u8; 32], b"a".to_vec())),
            ..Proposals::default()
        };
        assert_eq!(
            commit_verdict(&host, &members, &commit(from(&[2u8; 32]), takeover.clone())),
            Err("someone tried to take over the room")
        );
        assert_eq!(
            commit_verdict(&host, &members, &commit(from(&host), takeover)),
            Ok(()),
            "a proper handoff"
        );
        let strip = Proposals {
            group_context_extensions_count: 1,
            ..Proposals::default()
        };
        assert_eq!(
            commit_verdict(&host, &members, &commit(from(&host), strip)),
            Err("the host tried to leave the room with no host")
        );
        let kick = Proposals {
            remove: vec![1],
            ..Proposals::default()
        };
        assert_eq!(
            commit_verdict(&host, &members, &commit(from(&[2u8; 32]), kick)),
            Err("someone tried to remove a member without the host")
        );
        // app.js 3.6: once the host itself is leaving, a non-host may commit removals
        // (a frozen room must still be able to drop a departed member's key).
        let host_leaving = Proposals {
            remove: vec![0, 1],
            ..Proposals::default()
        };
        assert_eq!(
            commit_verdict(&host, &members, &commit(from(&[2u8; 32]), host_leaving)),
            Ok(())
        );
    }
}
