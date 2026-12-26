// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Copyright (c) 2026 CK Cameron. Licensed under CC BY-NC-SA 4.0.
//! Kagi Raft-replicated metadata state machine.
//!
//! The metadata layer serializes namespace mutations, immutable object manifests, bucket
//! policy, snapshots, garbage-collection fences, cluster membership, PQ key state, block
//! volumes, and reservations. Mutations are applied in log order and persisted before they
//! become visible, which keeps every metadata consumer working from the same committed view.

use crate::{
    block::{apply_pr_out, PrOut, VolumeExtent, VolumeRecord},
    cluster::{ObjectManifest, PeerDisk, WormPolicy},
    pq::{LocalPqIdentity, TrustedPqKey},
    recovery::ResourceHealth,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::RwLock;

// Consensus identities, membership, and durable state
pub type NodeId = String;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RaftPeer {
    pub id: NodeId,
    pub endpoint: String,
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub rack: Option<String>,
    #[serde(default)]
    pub pq_public_key_b64: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Membership {
    pub voters: BTreeMap<NodeId, RaftPeer>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JointMembership {
    pub old: Membership,
    pub new: Membership,
}
impl Membership {
    pub fn from_local_and_peers(
        local_id: &str,
        local_endpoint: String,
        peers: &[RaftPeer],
    ) -> Self {
        let mut voters = BTreeMap::new();
        voters.insert(
            local_id.to_string(),
            RaftPeer {
                id: local_id.to_string(),
                endpoint: local_endpoint,
                site: None,
                rack: None,
                pq_public_key_b64: None,
            },
        );
        for p in peers {
            voters.insert(p.id.clone(), p.clone());
        }
        Self { voters }
    }
    pub fn quorum(&self) -> usize {
        self.voters.len() / 2 + 1
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotMode {
    PointInTime,
    Archiving,
    Archived,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotObject {
    pub key: String,
    pub version: u64,
    pub source: ObjectManifest,
    #[serde(default)]
    pub archived: Option<ObjectManifest>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub id: String,
    pub name: String,
    pub created_at_unix_ms: u128,
    pub raft_index: u64,
    pub prefix: Option<String>,
    pub mode: SnapshotMode,
    pub objects: BTreeMap<String, SnapshotObject>,
    pub logical_bytes: u64,
    pub delta_bytes: u64,
    pub archived_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GarbageRecord {
    pub id: String,
    pub key: String,
    pub version: u64,
    pub manifest: ObjectManifest,
    pub deleted_at_unix_ms: u128,
    pub eligible_after_unix_ms: u128,
    #[serde(default)]
    pub attempts: u64,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub fence_index: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BucketRecord {
    pub name: String,
    #[serde(default)]
    pub created_at_unix_ms: u128,
    #[serde(default)]
    pub default_worm: WormPolicy,
    #[serde(default)]
    pub versioning: bool,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum NamespaceMutation {
    PutManifest {
        key: String,
        manifest: Box<ObjectManifest>,
    },
    DeleteManifest {
        key: String,
        version: u64,
        deleted_at_unix_ms: u128,
        eligible_after_unix_ms: u128,
    },
    PutDeleteMarker {
        key: String,
        version: u64,
        created_unix_ms: u128,
    },
}

/// Replicated mutations share a single commit and apply order across the namespace,
/// topology, snapshots, and block-volume metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MetadataCommand {
    /// Establish a committed entry in a newly elected term before reads.
    /// This advances only the applied index, never the object/namespace state.
    Noop,
    S3 {
        mutation: crate::s3::Mutation,
    },
    NamespaceTransaction {
        txid: String,
        mutations: Vec<NamespaceMutation>,
    },
    PutManifest {
        key: String,
        manifest: ObjectManifest,
    },
    UpdateManifestPlacement {
        manifest: ObjectManifest,
    },
    DeleteManifest {
        key: String,
        version: u64,
        deleted_at_unix_ms: u128,
        eligible_after_unix_ms: u128,
    },
    AuthorizeGarbage {
        id: String,
    },
    GarbageCollected {
        id: String,
    },
    GarbageFailed {
        id: String,
        error: String,
    },
    PutDeleteMarker {
        key: String,
        version: u64,
        created_unix_ms: u128,
    },
    SetPlacementEpoch {
        epoch: u64,
    },
    SetResourceHealth {
        resource: String,
        health: ResourceHealth,
    },
    RotatePqKey {
        key: TrustedPqKey,
        retiring: Option<TrustedPqKey>,
    },
    RevokePqKey {
        key_id: String,
        revoked_at_ms: u128,
    },
    BeginJointMembership {
        joint: JointMembership,
    },
    FinalizeMembership {
        membership: Membership,
    },
    CreateSnapshot {
        snapshot: SnapshotRecord,
    },
    UpdateSnapshotDelta {
        id: String,
        delta_bytes: u64,
    },
    BeginSnapshotArchive {
        id: String,
    },
    ArchiveSnapshotObject {
        id: String,
        key: String,
        manifest: ObjectManifest,
    },
    FinishSnapshotArchive {
        id: String,
    },
    AddCapacity {
        host: String,
        disk: PeerDisk,
    },
    CreateVolume {
        volume: VolumeRecord,
    },
    CommitVolumeWrite {
        id: String,
        generation: u64,
        extents: Vec<VolumeExtent>,
    },
    SetVolumeReadOnly {
        id: String,
        read_only: bool,
    },
    ResizeVolume {
        id: String,
        size_bytes: u64,
    },
    UnmapVolume {
        id: String,
        generation: u64,
        remove: Vec<u64>,
        replace: Vec<VolumeExtent>,
    },
    PersistentReserveOut {
        id: String,
        expected_generation: u64,
        op: PrOut,
    },
    DeleteVolume {
        id: String,
    },
    PutBucket {
        bucket: BucketRecord,
    },
    DeleteBucket {
        name: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MetadataState {
    #[serde(default)]
    pub s3_uploads: BTreeMap<String, crate::s3::Upload>,
    #[serde(default)]
    pub s3_attributes: BTreeMap<String, crate::s3::Attributes>,
    pub manifests: BTreeMap<String, ObjectManifest>,
    #[serde(default)]
    pub versions: BTreeMap<String, Vec<ObjectManifest>>,
    #[serde(default)]
    pub delete_markers: BTreeMap<String, u64>,
    #[serde(default)]
    pub garbage: BTreeMap<String, GarbageRecord>,
    pub placement_epoch: u64,
    pub applied_index: u64,
    #[serde(default)]
    pub resources: BTreeMap<String, ResourceHealth>,
    #[serde(default)]
    pub pq_keys: BTreeMap<String, TrustedPqKey>,
    #[serde(default)]
    pub membership: Option<Membership>,
    #[serde(default)]
    pub joint_membership: Option<JointMembership>,
    #[serde(default)]
    pub snapshots: BTreeMap<String, SnapshotRecord>,
    #[serde(default)]
    pub capacity_additions: BTreeMap<String, BTreeMap<String, PeerDisk>>,
    #[serde(default)]
    pub volumes: BTreeMap<String, VolumeRecord>,
    #[serde(default)]
    pub buckets: BTreeMap<String, BucketRecord>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub term: u64,
    pub index: u64,
    pub command: MetadataCommand,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistentRaft {
    current_term: u64,
    voted_for: Option<NodeId>,
    log: Vec<LogEntry>,
    commit_index: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Follower,
    Candidate,
    Leader,
}
#[derive(Debug, Clone, Serialize)]
pub struct RaftStatus {
    pub node_id: String,
    pub role: Role,
    pub term: u64,
    pub leader: Option<String>,
    pub commit_index: u64,
    pub last_applied: u64,
    pub last_log_index: u64,
    pub quorum: usize,
    pub voters: Vec<String>,
    pub joint: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoteRequest {
    pub term: u64,
    pub candidate_id: String,
    pub last_log_index: u64,
    pub last_log_term: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoteResponse {
    pub term: u64,
    pub vote_granted: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppendRequest {
    pub term: u64,
    pub leader_id: String,
    pub prev_log_index: u64,
    pub prev_log_term: u64,
    pub entries: Vec<LogEntry>,
    pub leader_commit: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppendResponse {
    pub term: u64,
    pub success: bool,
    pub match_index: u64,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
#[derive(Clone)]
pub struct MetadataStore {
    root: PathBuf,
    state: Arc<RwLock<MetadataState>>,
}

pub(crate) fn apply_namespace_mutation(s: &mut MetadataState, m: NamespaceMutation) {
    match m {
        NamespaceMutation::PutManifest { key, manifest } => {
            let manifest = *manifest;
            let vs = s.versions.entry(key.clone()).or_default();
            if !vs.iter().any(|m| m.version == manifest.version) {
                vs.push(manifest.clone());
                vs.sort_by_key(|m| m.version);
            }
            s.delete_markers.remove(&key);
            s.manifests.insert(key, manifest);
        }
        NamespaceMutation::DeleteManifest {
            key,
            version,
            deleted_at_unix_ms,
            eligible_after_unix_ms,
        } => {
            let victim = s
                .versions
                .get(&key)
                .and_then(|vs| vs.iter().find(|m| m.version == version).cloned());
            if let Some(m) = victim {
                let id = format!("{}:{}", m.object_id, version);
                s.garbage.entry(id.clone()).or_insert(GarbageRecord {
                    id,
                    key: key.clone(),
                    version,
                    manifest: m,
                    deleted_at_unix_ms,
                    eligible_after_unix_ms,
                    attempts: 0,
                    last_error: None,
                    fence_index: 0,
                });
            }
            if let Some(vs) = s.versions.get_mut(&key) {
                vs.retain(|m| m.version != version);
            }
            if s.manifests.get(&key).map(|m| m.version) == Some(version) {
                s.manifests.remove(&key);
            }
        }
        NamespaceMutation::PutDeleteMarker { key, version, .. } => {
            s.delete_markers.insert(key.clone(), version);
            s.manifests.remove(&key);
        }
    }
}

/// Refresh locations for existing references without recreating a deleted key,
/// replacing a newer head, or modifying a snapshot's selected object version.
fn update_manifest_placement(state: &mut MetadataState, repaired: &ObjectManifest) {
    let refresh = |manifest: &mut ObjectManifest| {
        if manifest.object_id == repaired.object_id
            && manifest.version == repaired.version
            && manifest.checksum == repaired.checksum
            && manifest.bytes == repaired.bytes
        {
            manifest.fragments.clone_from(&repaired.fragments);
            manifest.chunks.clone_from(&repaired.chunks);
            manifest
                .planned_placement
                .clone_from(&repaired.planned_placement);
            manifest
                .protected_metadata
                .clone_from(&repaired.protected_metadata);
        }
    };
    state.manifests.values_mut().for_each(refresh);
    state.versions.values_mut().flatten().for_each(refresh);
    for snapshot in state.snapshots.values_mut() {
        for object in snapshot.objects.values_mut() {
            refresh(&mut object.source);
            if let Some(archived) = &mut object.archived {
                refresh(archived);
            }
        }
    }
    for volume in state.volumes.values_mut() {
        for extent in volume.extents.values_mut() {
            refresh(&mut extent.manifest);
        }
    }
    for upload in state.s3_uploads.values_mut() {
        for part in upload.parts.values_mut() {
            refresh(&mut part.manifest);
        }
    }
}

// Metadata state-machine persistence and ordered application
impl MetadataStore {
    /// Load the applied metadata snapshot. Backfill historical version lists for snapshots
    /// written before they recorded the current manifest as a version.
    pub async fn open(root: PathBuf) -> Result<Self> {
        tokio::fs::create_dir_all(&root).await?;
        let p = root.join("state.json");
        let mut state: MetadataState = match tokio::fs::read(&p).await {
            Ok(v) => serde_json::from_slice(&v)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => MetadataState::default(),
            Err(e) => return Err(e.into()),
        };
        for (k, m) in state.manifests.clone() {
            let v = state.versions.entry(k).or_default();
            if !v.iter().any(|x| x.version == m.version) {
                v.push(m);
            }
        }
        Ok(Self {
            root,
            state: Arc::new(RwLock::new(state)),
        })
    }

    /// Skip an index already applied after restart. Hold the write lock until the new
    /// snapshot has been written, synced, and renamed.
    pub async fn apply(&self, index: u64, cmd: MetadataCommand) -> Result<()> {
        let mut s = self.state.write().await;
        if index <= s.applied_index {
            return Ok(());
        }
        match cmd {
            MetadataCommand::Noop => {}
            MetadataCommand::NamespaceTransaction { txid: _, mutations } => {
                for m in mutations {
                    apply_namespace_mutation(&mut s, m);
                }
            }
            MetadataCommand::PutManifest { key, manifest } => {
                let vs = s.versions.entry(key.clone()).or_default();
                if !vs.iter().any(|m| m.version == manifest.version) {
                    vs.push(manifest.clone());
                    vs.sort_by_key(|m| m.version);
                }
                s.delete_markers.remove(&key);
                s.manifests.insert(key, manifest);
            }
            MetadataCommand::UpdateManifestPlacement { manifest } => {
                update_manifest_placement(&mut s, &manifest);
            }
            MetadataCommand::DeleteManifest {
                key,
                version,
                deleted_at_unix_ms,
                eligible_after_unix_ms,
            } => {
                let victim = s
                    .versions
                    .get(&key)
                    .and_then(|vs| vs.iter().find(|m| m.version == version).cloned());
                if let Some(m) = victim {
                    let id = format!("{}:{}", m.object_id, version);
                    s.garbage.entry(id.clone()).or_insert(GarbageRecord {
                        id,
                        key: key.clone(),
                        version,
                        manifest: m,
                        deleted_at_unix_ms,
                        eligible_after_unix_ms,
                        attempts: 0,
                        last_error: None,
                        fence_index: 0,
                    });
                }
                if let Some(vs) = s.versions.get_mut(&key) {
                    vs.retain(|m| m.version != version);
                }
                if s.manifests.get(&key).map(|m| m.version) == Some(version) {
                    s.manifests.remove(&key);
                }
            }
            MetadataCommand::AuthorizeGarbage { id } => {
                if let Some(g) = s.garbage.get_mut(&id) {
                    g.fence_index = index;
                }
            }
            MetadataCommand::GarbageCollected { id } => {
                s.garbage.remove(&id);
            }
            MetadataCommand::GarbageFailed { id, error } => {
                if let Some(g) = s.garbage.get_mut(&id) {
                    g.attempts = g.attempts.saturating_add(1);
                    g.last_error = Some(error);
                }
            }
            MetadataCommand::PutDeleteMarker { key, version, .. } => {
                s.delete_markers.insert(key.clone(), version);
                s.manifests.remove(&key);
            }
            MetadataCommand::SetPlacementEpoch { epoch } => s.placement_epoch = epoch,
            MetadataCommand::SetResourceHealth { resource, health } => {
                s.resources.insert(resource, health);
            }
            MetadataCommand::RotatePqKey { key, retiring } => {
                if let Some(old) = retiring {
                    s.pq_keys.insert(old.key_id.clone(), old);
                }
                s.pq_keys.insert(key.key_id.clone(), key);
            }
            MetadataCommand::RevokePqKey {
                key_id,
                revoked_at_ms: _,
            } => {
                if let Some(k) = s.pq_keys.get_mut(&key_id) {
                    k.revoked = true;
                }
            }
            MetadataCommand::BeginJointMembership { joint } => {
                s.joint_membership = Some(joint);
            }
            MetadataCommand::FinalizeMembership { membership } => {
                s.membership = Some(membership);
                s.joint_membership = None;
            }
            MetadataCommand::CreateSnapshot { snapshot } => {
                s.snapshots.insert(snapshot.id.clone(), snapshot);
            }
            MetadataCommand::UpdateSnapshotDelta { id, delta_bytes } => {
                if let Some(x) = s.snapshots.get_mut(&id) {
                    x.delta_bytes = delta_bytes;
                }
            }
            MetadataCommand::BeginSnapshotArchive { id } => {
                if let Some(x) = s.snapshots.get_mut(&id) {
                    x.mode = SnapshotMode::Archiving;
                }
            }
            MetadataCommand::ArchiveSnapshotObject { id, key, manifest } => {
                if let Some(x) = s.snapshots.get_mut(&id) {
                    if let Some(o) = x.objects.get_mut(&key) {
                        let previous = o.archived.as_ref().map_or(0, |m| m.bytes);
                        x.archived_bytes = x
                            .archived_bytes
                            .saturating_sub(previous)
                            .saturating_add(manifest.bytes);
                        o.archived = Some(manifest);
                    }
                }
            }
            MetadataCommand::FinishSnapshotArchive { id } => {
                if let Some(x) = s.snapshots.get_mut(&id) {
                    if x.objects.values().all(|o| o.archived.is_some()) {
                        x.mode = SnapshotMode::Archived;
                        x.delta_bytes = 0;
                    }
                }
            }
            MetadataCommand::AddCapacity { host, disk } => {
                s.capacity_additions
                    .entry(host)
                    .or_default()
                    .insert(disk.id.clone(), disk);
            }
            MetadataCommand::CreateVolume { volume } => {
                s.volumes.insert(volume.id.clone(), volume);
            }
            MetadataCommand::CommitVolumeWrite {
                id,
                generation,
                extents,
            } => {
                let accept = s
                    .volumes
                    .get(&id)
                    .map(|v| generation > v.generation)
                    .unwrap_or(false);
                if accept {
                    for e in &extents {
                        let k = e.manifest.key.clone();
                        let m = e.manifest.clone();
                        let vs = s.versions.entry(k.clone()).or_default();
                        if !vs.iter().any(|x| x.version == m.version) {
                            vs.push(m.clone());
                            vs.sort_by_key(|x| x.version);
                        }
                        s.manifests.insert(k, m);
                    }
                    if let Some(v) = s.volumes.get_mut(&id) {
                        for e in extents {
                            v.extents.insert(e.extent, e);
                        }
                        v.generation = generation;
                    }
                }
            }
            MetadataCommand::SetVolumeReadOnly { id, read_only } => {
                if let Some(v) = s.volumes.get_mut(&id) {
                    v.read_only = read_only;
                }
            }
            MetadataCommand::ResizeVolume { id, size_bytes } => {
                if let Some(v) = s.volumes.get_mut(&id) {
                    if size_bytes >= v.size_bytes {
                        v.size_bytes = size_bytes;
                        v.generation = v.generation.saturating_add(1);
                    }
                }
            }
            MetadataCommand::UnmapVolume {
                id,
                generation,
                remove,
                replace,
            } => {
                let accept = s
                    .volumes
                    .get(&id)
                    .map(|v| generation > v.generation)
                    .unwrap_or(false);
                if accept {
                    for e in &replace {
                        let k = e.manifest.key.clone();
                        let m = e.manifest.clone();
                        let vs = s.versions.entry(k.clone()).or_default();
                        if !vs.iter().any(|x| x.version == m.version) {
                            vs.push(m.clone());
                            vs.sort_by_key(|x| x.version);
                        }
                        s.manifests.insert(k, m);
                    }
                    if let Some(v) = s.volumes.get_mut(&id) {
                        for n in remove {
                            v.extents.remove(&n);
                        }
                        for e in replace {
                            v.extents.insert(e.extent, e);
                        }
                        v.generation = generation;
                    }
                }
            }
            MetadataCommand::PersistentReserveOut {
                id,
                expected_generation,
                op,
            } => {
                if let Some(v) = s.volumes.get_mut(&id) {
                    if v.persistent_reservation.generation == expected_generation {
                        apply_pr_out(&mut v.persistent_reservation, &op)?;
                    }
                }
            }
            MetadataCommand::DeleteVolume { id } => {
                s.volumes.remove(&id);
            }
            MetadataCommand::S3 { mutation } => crate::s3::apply(&mut s, mutation),
            MetadataCommand::PutBucket { bucket } => {
                s.buckets.insert(bucket.name.clone(), bucket);
            }
            MetadataCommand::DeleteBucket { name } => {
                s.buckets.remove(&name);
            }
        }
        s.applied_index = index;
        let tmp = self.root.join("state.tmp");
        tokio::fs::write(&tmp, serde_json::to_vec(&*s)?).await?;
        tokio::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .await?
            .sync_all()
            .await?;
        tokio::fs::rename(tmp, self.root.join("state.json")).await?;
        Ok(())
    }
    pub async fn get(&self, key: &str) -> Option<ObjectManifest> {
        self.state.read().await.manifests.get(key).cloned()
    }
    pub async fn get_version(&self, key: &str, version: u64) -> Option<ObjectManifest> {
        self.state
            .read()
            .await
            .versions
            .get(key)
            .and_then(|v| v.iter().find(|m| m.version == version).cloned())
    }
    pub async fn versions(&self, key: &str) -> Vec<ObjectManifest> {
        self.state
            .read()
            .await
            .versions
            .get(key)
            .cloned()
            .unwrap_or_default()
    }
    pub async fn state(&self) -> MetadataState {
        self.state.read().await.clone()
    }
    pub async fn memberships(&self) -> (Option<Membership>, Option<JointMembership>) {
        let state = self.state.read().await;
        (state.membership.clone(), state.joint_membership.clone())
    }
}
#[derive(Debug, Clone, Copy)]
pub struct RaftTiming {
    pub election_min_ms: u64,
    pub election_max_ms: u64,
    pub heartbeat_ms: u64,
}
#[derive(Clone)]
pub struct RaftNode {
    pub node_id: String,
    pub peers: Arc<RwLock<Vec<RaftPeer>>>,
    pub store: MetadataStore,
    root: PathBuf,
    client: reqwest::Client,
    persistent: Arc<RwLock<PersistentRaft>>,
    role: Arc<RwLock<Role>>,
    leader: Arc<RwLock<Option<String>>>,
    last_contact_ms: Arc<RwLock<u128>>,
    election_min_ms: u64,
    election_max_ms: u64,
    heartbeat_ms: u64,
    pq_identity: LocalPqIdentity,
    proposal_lock: Arc<tokio::sync::Mutex<()>>,
    persistence_lock: Arc<tokio::sync::Mutex<()>>,
}

/// Derive a reproducible per-node, per-term election delay across the full
/// configured interval. A single hash byte previously collapsed any larger
/// interval into 256 ms, causing colliding elections on local clusters.
fn election_timeout_ms(node_id: &str, term: u64, min_ms: u64, max_ms: u64) -> u64 {
    let span = max_ms.saturating_sub(min_ms).max(1);
    let digest = blake3::hash(format!("{node_id}:{term}").as_bytes());
    let jitter = u64::from_le_bytes(
        digest.as_bytes()[..8]
            .try_into()
            .expect("eight digest bytes"),
    );
    min_ms.saturating_add(jitter % span)
}

// Raft election, replication, barriers, and joint consensus
impl RaftNode {
    pub async fn open(
        node_id: String,
        peers: Vec<RaftPeer>,
        store: MetadataStore,
        root: PathBuf,
        client: reqwest::Client,
        timing: RaftTiming,
        pq_identity: LocalPqIdentity,
    ) -> Result<Self> {
        tokio::fs::create_dir_all(&root).await?;
        let p = root.join("raft.json");
        let persistent = match tokio::fs::read(&p).await {
            Ok(v) => serde_json::from_slice(&v)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => PersistentRaft::default(),
            Err(e) => return Err(e.into()),
        };
        let n = Self {
            node_id,
            peers: Arc::new(RwLock::new(peers)),
            store,
            root,
            client,
            persistent: Arc::new(RwLock::new(persistent)),
            role: Arc::new(RwLock::new(Role::Follower)),
            leader: Arc::new(RwLock::new(None)),
            last_contact_ms: Arc::new(RwLock::new(now_ms())),
            election_min_ms: timing.election_min_ms,
            election_max_ms: timing.election_max_ms,
            heartbeat_ms: timing.heartbeat_ms,
            pq_identity,
            proposal_lock: Arc::new(tokio::sync::Mutex::new(())),
            persistence_lock: Arc::new(tokio::sync::Mutex::new(())),
        };
        n.apply_committed().await?;
        let state = n.store.state().await;
        if state.membership.is_some() || state.joint_membership.is_some() {
            n.refresh_peers_from_membership(&n.membership().await).await;
        }
        Ok(n)
    }
    pub async fn membership(&self) -> Membership {
        let s = self.store.state().await;
        if let Some(j) = s.joint_membership {
            let mut voters = j.old.voters.clone();
            voters.extend(j.new.voters.clone());
            return Membership { voters };
        }
        if let Some(m) = s.membership {
            return m;
        }
        let peers = self.peers.read().await.clone();
        Membership::from_local_and_peers(&self.node_id, String::new(), &peers)
    }
    async fn joint(&self) -> Option<JointMembership> {
        self.store.state().await.joint_membership
    }
    async fn quorum(&self) -> usize {
        self.membership().await.quorum()
    }
    async fn persist(&self) -> Result<()> {
        let _guard = self.persistence_lock.lock().await;
        let p = self.persistent.read().await.clone();
        let tmp = self.root.join("raft.tmp");
        tokio::fs::write(&tmp, serde_json::to_vec(&p)?).await?;
        tokio::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .await?
            .sync_all()
            .await?;
        tokio::fs::rename(tmp, self.root.join("raft.json")).await?;
        Ok(())
    }

    /// Replay only committed entries, advancing the state machine one log index at a time.
    async fn apply_committed(&self) -> Result<()> {
        let mut membership_changed = false;
        loop {
            let applied = self.store.state().await.applied_index;
            let e = {
                let p = self.persistent.read().await;
                if applied >= p.commit_index {
                    None
                } else {
                    p.log.iter().find(|e| e.index == applied + 1).cloned()
                }
            };
            match e {
                Some(e) => {
                    membership_changed |= matches!(
                        &e.command,
                        MetadataCommand::BeginJointMembership { .. }
                            | MetadataCommand::FinalizeMembership { .. }
                    );
                    self.store.apply(e.index, e.command).await?;
                }
                None => break,
            }
        }
        // Leader keeps the old+new replication targets until finalization
        // heartbeats deliver the commit to removed voters. Followers update
        // their election/replication peers as soon as membership is applied.
        if membership_changed && !self.is_leader().await {
            let members = self.membership().await;
            self.refresh_peers_from_membership(&members).await;
        }
        Ok(())
    }
    pub async fn is_leader(&self) -> bool {
        *self.role.read().await == Role::Leader
    }
    pub async fn status(&self) -> RaftStatus {
        let p = self.persistent.read().await;
        let s = self.store.state().await;
        RaftStatus {
            node_id: self.node_id.clone(),
            role: self.role.read().await.clone(),
            term: p.current_term,
            leader: self.leader.read().await.clone(),
            commit_index: p.commit_index,
            last_applied: s.applied_index,
            last_log_index: p.log.last().map(|x| x.index).unwrap_or(0),
            quorum: self.quorum().await,
            voters: self.membership().await.voters.keys().cloned().collect(),
            joint: self.joint().await.is_some(),
        }
    }
    async fn step_down(&self, term: u64, leader: Option<String>) -> Result<()> {
        let mut p = self.persistent.write().await;
        // A delayed reply from an older RPC cannot erase the current leader or
        // refresh its election clock. A None leader is only used by callers
        // observing a newer term, not to replace a known same-term leader.
        if term < p.current_term || (term == p.current_term && leader.is_none()) {
            return Ok(());
        }
        if term > p.current_term {
            p.current_term = term;
            p.voted_for = None;
        }
        // Term, role, leader and election clock change in this lock order.
        *self.role.write().await = Role::Follower;
        *self.leader.write().await = leader;
        *self.last_contact_ms.write().await = now_ms();
        drop(p);
        self.persist().await
    }
    pub async fn request_vote(&self, r: VoteRequest) -> Result<VoteResponse> {
        let members = self.membership().await;
        if !members.voters.contains_key(&r.candidate_id)
            || !members.voters.contains_key(&self.node_id)
        {
            return Ok(VoteResponse {
                term: self.persistent.read().await.current_term,
                vote_granted: false,
            });
        }
        let mut p = self.persistent.write().await;
        if r.term < p.current_term {
            return Ok(VoteResponse {
                term: p.current_term,
                vote_granted: false,
            });
        }
        if r.term > p.current_term {
            p.current_term = r.term;
            p.voted_for = None;
            *self.role.write().await = Role::Follower;
            *self.leader.write().await = None;
        }
        let li = p.log.last().map(|e| e.index).unwrap_or(0);
        let lt = p.log.last().map(|e| e.term).unwrap_or(0);
        let up_to_date =
            (r.last_log_term > lt) || (r.last_log_term == lt && r.last_log_index >= li);
        let grant = up_to_date
            && (p.voted_for.is_none() || p.voted_for.as_deref() == Some(&r.candidate_id));
        if grant {
            p.voted_for = Some(r.candidate_id);
            *self.last_contact_ms.write().await = now_ms()
        }
        let term = p.current_term;
        drop(p);
        self.persist().await?;
        Ok(VoteResponse {
            term,
            vote_granted: grant,
        })
    }
    pub async fn append_entries(&self, r: AppendRequest) -> Result<AppendResponse> {
        let current = self.persistent.read().await.current_term;
        if r.term < current || !self.membership().await.voters.contains_key(&r.leader_id) {
            return Ok(AppendResponse {
                term: current,
                success: false,
                match_index: 0,
            });
        }
        self.step_down(r.term, Some(r.leader_id)).await?;
        let mut p = self.persistent.write().await;
        // step_down persists before we acquire this log write guard. Another
        // AppendEntries or RequestVote may have advanced the term in between.
        // Check while holding the very guard that protects the mutations below.
        if r.term < p.current_term {
            return Ok(AppendResponse {
                term: p.current_term,
                success: false,
                match_index: p.log.last().map(|e| e.index).unwrap_or(0),
            });
        }
        if r.prev_log_index > 0 {
            match p.log.iter().find(|e| e.index == r.prev_log_index) {
                Some(e) if e.term == r.prev_log_term => {}
                _ => {
                    return Ok(AppendResponse {
                        term: p.current_term,
                        success: false,
                        match_index: p.log.last().map(|e| e.index).unwrap_or(0),
                    });
                }
            }
        }
        for e in r.entries {
            if let Some(pos) = p.log.iter().position(|x| x.index == e.index) {
                if p.log[pos].term != e.term {
                    p.log.truncate(pos);
                    p.log.push(e)
                }
            } else {
                p.log.push(e)
            }
        }
        let last = p.log.last().map(|e| e.index).unwrap_or(0);
        p.commit_index = p.commit_index.max(r.leader_commit.min(last));
        let term = p.current_term;
        drop(p);
        self.persist().await?;
        self.apply_committed().await?;
        Ok(AppendResponse {
            term,
            success: true,
            match_index: last,
        })
    }
    async fn post_json<T: Serialize>(
        &self,
        url: String,
        path: &str,
        value: &T,
    ) -> Result<reqwest::Response> {
        let body = serde_json::to_vec(value)?;
        let auth = crate::pq::signed_headers(&self.pq_identity, "POST", path, &body)?;
        Ok(crate::pq::apply_headers(
            self.client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                // A stalled peer must not defer an election or a commit indefinitely.
                // Bound each request relative to the configured election minimum.
                .timeout(std::time::Duration::from_millis(
                    (self.election_min_ms / 3).clamp(100, 10_000),
                ))
                .body(body),
            auth,
        )
        .send()
        .await?)
    }

    /// Serialize local proposals through replication and application so commit order stays
    /// aligned with log order. Joint membership requires a majority of both voter sets.
    pub async fn propose(&self, cmd: MetadataCommand) -> Result<u64> {
        let _guard = self.proposal_lock.lock().await;
        self.propose_locked(cmd).await
    }

    // Caller must hold proposal_lock. Also used for the lazy, single-per-term
    // read fence below, avoiding reentrancy through the public propose method.
    async fn propose_locked(&self, cmd: MetadataCommand) -> Result<u64> {
        if !self.is_leader().await {
            bail!("not raft leader; leader={:?}", *self.leader.read().await)
        }
        let (entry, prev_i, prev_t) = {
            let mut p = self.persistent.write().await;
            if !self.is_leader().await {
                bail!("leadership changed before proposal");
            }
            if p.log.iter().any(|e| {
                e.index > p.commit_index
                    && matches!(
                        &e.command,
                        MetadataCommand::BeginJointMembership { .. }
                            | MetadataCommand::FinalizeMembership { .. }
                    )
            }) {
                bail!("uncommitted membership transition requires quorum recovery");
            }
            let index = p.log.last().map(|e| e.index + 1).unwrap_or(1);
            let e = LogEntry {
                term: p.current_term,
                index,
                command: cmd,
            };
            let pi = p.log.last().map(|x| x.index).unwrap_or(0);
            let pt = p.log.last().map(|x| x.term).unwrap_or(0);
            p.log.push(e.clone());
            (e, pi, pt)
        };
        self.persist().await?;
        let joint = self.joint().await;
        let members = self.membership().await;
        let peers: Vec<_> = if let Some(j) = &joint {
            let mut m = j.old.voters.clone();
            m.extend(j.new.voters.clone());
            m.remove(&self.node_id);
            m.into_values().collect()
        } else {
            self.peers.read().await.clone()
        };
        let mut acked = std::collections::BTreeSet::new();
        acked.insert(self.node_id.clone());
        let term = entry.term;
        for peer in peers {
            let req = AppendRequest {
                term,
                leader_id: self.node_id.clone(),
                prev_log_index: prev_i,
                prev_log_term: prev_t,
                entries: vec![entry.clone()],
                leader_commit: self.persistent.read().await.commit_index,
            };
            let u = format!(
                "{}/internal/v1/raft/append",
                peer.endpoint.trim_end_matches('/')
            );
            if let Ok(resp) = self.post_json(u, "/internal/v1/raft/append", &req).await {
                if let Ok(ar) = resp.json::<AppendResponse>().await {
                    if ar.term > term {
                        self.step_down(ar.term, None).await?;
                        bail!("higher raft term observed")
                    }
                    if ar.success && ar.match_index >= entry.index {
                        acked.insert(peer.id.clone());
                    }
                }
            }
        }
        let ok = if let Some(j) = joint {
            let oq = j.old.voters.keys().filter(|id| acked.contains(*id)).count();
            let nq = j.new.voters.keys().filter(|id| acked.contains(*id)).count();
            oq >= j.old.quorum() && nq >= j.new.quorum()
        } else {
            members
                .voters
                .keys()
                .filter(|id| acked.contains(*id))
                .count()
                >= members.quorum()
        };
        if !ok {
            bail!("raft quorum unavailable; acknowledgements={:?}", acked)
        }
        {
            let mut p = self.persistent.write().await;
            if p.current_term != term || !self.is_leader().await {
                bail!("leadership changed during proposal")
            }
            p.commit_index = p.commit_index.max(entry.index)
        }
        self.persist().await?;
        self.apply_committed().await?;
        self.send_heartbeat().await;
        Ok(entry.index)
    }

    /// The retained log is the authority for a committed index's term. This
    /// implementation does not yet compact logs into Raft snapshots; a missing
    /// committed entry is invalid, not evidence for a successful read fence.
    fn committed_term(p: &PersistentRaft) -> Result<Option<u64>> {
        if p.commit_index == 0 {
            return Ok(None);
        }
        p.log
            .iter()
            .find(|e| e.index == p.commit_index)
            .map(|e| Some(e.term))
            .context("committed Raft prefix missing from retained log")
    }

    /// Capture stable and joint voter sets from the same metadata snapshot.
    async fn barrier_membership(&self) -> (Membership, Option<JointMembership>) {
        let (stable, joint) = self.store.memberships().await;
        let membership = if let Some(j) = &joint {
            let mut voters = j.old.voters.clone();
            voters.extend(j.new.voters.clone());
            Membership { voters }
        } else if let Some(membership) = stable {
            membership
        } else {
            let peers = self.peers.read().await.clone();
            Membership::from_local_and_peers(&self.node_id, String::new(), &peers)
        };
        (membership, joint)
    }

    /// Confirm current-term leadership and a majority in every active voter
    /// set against a *committed* prefix, then ensure the local state applied it.
    /// A later, unrelated uncommitted proposal must not be required for a read.
    pub async fn linearizable_barrier(&self, index: u64) -> Result<()> {
        let (term, initial_commit, term_fenced) = {
            let p = self.persistent.read().await;
            if !self.is_leader().await {
                bail!("not raft leader");
            }
            if p.commit_index < index {
                bail!("requested barrier index is not committed");
            }
            if index != 0 && !p.log.iter().any(|entry| entry.index == index) {
                bail!("requested committed Raft index missing from retained log");
            }
            (
                p.current_term,
                p.commit_index,
                Self::committed_term(&p)? == Some(p.current_term),
            )
        };

        // A newly elected leader may not know the full committed prefix until
        // it commits an entry in its own term. Do that lazily for read-only
        // bootstraps (including S3 list/create), never for an already fenced
        // term. Recheck while holding the existing proposal serializer so
        // concurrent reads/user writes do not manufacture multiple no-ops.
        if !term_fenced {
            let _guard = self.proposal_lock.lock().await;
            let needs_noop = {
                let p = self.persistent.read().await;
                if p.current_term != term
                    || p.commit_index < initial_commit
                    || !self.is_leader().await
                {
                    bail!("leadership changed before current-term read fence");
                }
                Self::committed_term(&p)? != Some(term)
            };
            if needs_noop {
                self.propose_locked(MetadataCommand::Noop).await?;
            }
        }

        let target = {
            let p = self.persistent.read().await;
            if p.current_term != term || p.commit_index < initial_commit || !self.is_leader().await
            {
                bail!("leadership changed before read barrier");
            }
            if Self::committed_term(&p)? != Some(term) {
                bail!("no committed entry in current Raft term");
            }
            p.commit_index
        };
        // A concurrent proposal can advance the durable commit index before
        // its state-machine application finishes. Do not serve stale metadata.
        if self.store.state().await.applied_index < target {
            self.apply_committed().await?;
            if self.store.state().await.applied_index < target {
                bail!("committed Raft prefix is not locally applied");
            }
        }

        let (members, joint) = self.barrier_membership().await;
        if !members.voters.contains_key(&self.node_id) {
            bail!("local node is not an active metadata voter");
        }
        let peers: Vec<_> = members
            .voters
            .values()
            .filter(|peer| peer.id != self.node_id)
            .cloned()
            .collect();
        let this = self;
        // Each voter proves the exact committed entry, not the leader's
        // potentially unreplicated last log entry. Parallel fan-out bounds
        // latency by the slowest peer timeout rather than all peer timeouts.
        let replies = futures_util::future::join_all(peers.into_iter().map(|peer| async move {
            let req = AppendRequest {
                term,
                leader_id: this.node_id.clone(),
                prev_log_index: target,
                prev_log_term: term,
                entries: vec![],
                leader_commit: target,
            };
            let url = format!(
                "{}/internal/v1/raft/append",
                peer.endpoint.trim_end_matches('/')
            );
            let response = this
                .post_json(url, "/internal/v1/raft/append", &req)
                .await
                .ok()?;
            let reply = response.json::<AppendResponse>().await.ok()?;
            Some((peer.id, reply))
        }))
        .await;
        let mut acked = BTreeSet::from([self.node_id.clone()]);
        let mut higher_term = term;
        for (peer, reply) in replies.into_iter().flatten() {
            higher_term = higher_term.max(reply.term);
            if reply.term == term && reply.success && reply.match_index >= target {
                acked.insert(peer);
            }
        }
        if higher_term > term {
            self.step_down(higher_term, None).await?;
            bail!("higher raft term observed during consistency barrier");
        }

        let ok = if let Some(j) = &joint {
            let oq = j.old.voters.keys().filter(|id| acked.contains(*id)).count();
            let nq = j.new.voters.keys().filter(|id| acked.contains(*id)).count();
            oq >= j.old.quorum() && nq >= j.new.quorum()
        } else {
            members
                .voters
                .keys()
                .filter(|id| acked.contains(*id))
                .count()
                >= members.quorum()
        };
        if !ok {
            bail!(
                "linearizable commit barrier unavailable at index {target}; acknowledgements={:?}",
                acked
            );
        }
        if self.barrier_membership().await != (members, joint) {
            bail!("metadata membership changed during read barrier");
        }
        let p = self.persistent.read().await;
        if p.current_term != term || p.commit_index < target || !self.is_leader().await {
            bail!("leadership changed during read barrier");
        }
        if self.store.state().await.applied_index < target {
            bail!("committed Raft read fence no longer locally applied");
        }
        Ok(())
    }

    async fn send_heartbeat(&self) {
        if !self.is_leader().await {
            return;
        }
        let p = self.persistent.read().await.clone();
        let peers = self.peers.read().await.clone();
        let last = p.log.last().map(|e| e.index).unwrap_or(0);
        let lt = p.log.last().map(|e| e.term).unwrap_or(0);
        // Parallel fan-out prevents a slow or unreachable peer from withholding
        // heartbeats from healthy voters for an entire election window.
        let replies = futures_util::future::join_all(peers.iter().map(|peer| {
            let p = &p;
            async move {
                let req = AppendRequest {
                    term: p.current_term,
                    leader_id: self.node_id.clone(),
                    prev_log_index: last,
                    prev_log_term: lt,
                    entries: vec![],
                    leader_commit: p.commit_index,
                };
                let u = format!(
                    "{}/internal/v1/raft/append",
                    peer.endpoint.trim_end_matches('/')
                );
                let response = self
                    .post_json(u.clone(), "/internal/v1/raft/append", &req)
                    .await
                    .ok()?;
                let ar = response.json::<AppendResponse>().await.ok()?;
                if ar.term > p.current_term || ar.success {
                    return Some(ar.term);
                }
                let from = ar.match_index;
                let prev_term = if from == 0 {
                    0
                } else {
                    p.log
                        .iter()
                        .find(|e| e.index == from)
                        .map(|e| e.term)
                        .unwrap_or(0)
                };
                let entries = p.log.iter().filter(|e| e.index > from).cloned().collect();
                let catch = AppendRequest {
                    term: p.current_term,
                    leader_id: self.node_id.clone(),
                    prev_log_index: from,
                    prev_log_term: prev_term,
                    entries,
                    leader_commit: p.commit_index,
                };
                let response = self
                    .post_json(u, "/internal/v1/raft/append", &catch)
                    .await
                    .ok()?;
                response.json::<AppendResponse>().await.ok().map(|r| r.term)
            }
        }))
        .await;
        if let Some(term) = replies.into_iter().flatten().max() {
            if term > p.current_term {
                let _ = self.step_down(term, None).await;
            }
        }
    }
    pub async fn change_membership(&self, new_membership: Membership) -> Result<(u64, u64)> {
        self.change_membership_checked(None, new_membership).await
    }

    /// Compare-and-change prevents the console's quorum preflight from overwriting a concurrent transition.
    pub async fn change_membership_from(
        &self,
        expected: Membership,
        new_membership: Membership,
    ) -> Result<(u64, u64)> {
        self.change_membership_checked(Some(expected), new_membership)
            .await
    }

    async fn change_membership_checked(
        &self,
        expected: Option<Membership>,
        new_membership: Membership,
    ) -> Result<(u64, u64)> {
        let _guard = self.proposal_lock.lock().await;
        if !self.is_leader().await {
            bail!("not raft leader")
        }
        let state = self.store.state().await;
        if state.joint_membership.is_some() {
            bail!("membership change already in progress")
        }
        let old = if let Some(m) = state.membership {
            m
        } else {
            let peers = self.peers.read().await.clone();
            Membership::from_local_and_peers(&self.node_id, String::new(), &peers)
        };
        if expected.as_ref().is_some_and(|m| m != &old) {
            bail!("membership changed during preflight; refresh cluster state");
        }
        {
            let p = self.persistent.read().await;
            if p.log.last().is_some_and(|e| e.index > p.commit_index) {
                bail!("cannot change membership with an uncommitted Raft log");
            }
        }
        if !new_membership.voters.contains_key(&self.node_id) {
            /* leader may remove itself, but finalization must happen first */
        }
        let joint = JointMembership {
            old: old.clone(),
            new: new_membership.clone(),
        };
        let begin = self
            .propose_membership(
                MetadataCommand::BeginJointMembership {
                    joint: joint.clone(),
                },
                Some(&joint),
            )
            .await?;
        let mut union = joint.old.clone();
        union.voters.extend(joint.new.voters.clone());
        self.refresh_peers_from_membership(&union).await;
        let finish = self
            .propose_membership(
                MetadataCommand::FinalizeMembership {
                    membership: new_membership.clone(),
                },
                Some(&joint),
            )
            .await?;
        self.refresh_peers_from_membership(&new_membership).await;
        Ok((begin, finish))
    }
    async fn refresh_peers_from_membership(&self, m: &Membership) {
        let mut p = self.peers.write().await;
        *p = m
            .voters
            .values()
            .filter(|x| x.id != self.node_id)
            .cloned()
            .collect();
    }
    async fn propose_membership(
        &self,
        cmd: MetadataCommand,
        joint: Option<&JointMembership>,
    ) -> Result<u64> {
        if !self.is_leader().await {
            bail!("not raft leader")
        }
        let (entry, prev_i, prev_t) = {
            let mut p = self.persistent.write().await;
            let index = p.log.last().map(|e| e.index + 1).unwrap_or(1);
            let e = LogEntry {
                term: p.current_term,
                index,
                command: cmd,
            };
            let pi = p.log.last().map(|x| x.index).unwrap_or(0);
            let pt = p.log.last().map(|x| x.term).unwrap_or(0);
            p.log.push(e.clone());
            (e, pi, pt)
        };
        self.persist().await?;
        let peers = if let Some(j) = joint {
            let mut m = j.old.voters.clone();
            m.extend(j.new.voters.clone());
            m.remove(&self.node_id);
            m.into_values().collect()
        } else {
            self.peers.read().await.clone()
        };
        let mut acked = std::collections::BTreeSet::new();
        acked.insert(self.node_id.clone());
        let term = entry.term;
        for peer in peers {
            let req = AppendRequest {
                term,
                leader_id: self.node_id.clone(),
                prev_log_index: prev_i,
                prev_log_term: prev_t,
                entries: vec![entry.clone()],
                leader_commit: self.persistent.read().await.commit_index,
            };
            let u = format!(
                "{}/internal/v1/raft/append",
                peer.endpoint.trim_end_matches('/')
            );
            if let Ok(resp) = self.post_json(u, "/internal/v1/raft/append", &req).await {
                if let Ok(ar) = resp.json::<AppendResponse>().await {
                    if ar.term > term {
                        self.step_down(ar.term, None).await?;
                        bail!("higher raft term observed")
                    }
                    if ar.success && ar.match_index >= entry.index {
                        acked.insert(peer.id.clone());
                    }
                }
            }
        }
        let ok = if let Some(j) = joint {
            let oq = j.old.voters.keys().filter(|id| acked.contains(*id)).count();
            let nq = j.new.voters.keys().filter(|id| acked.contains(*id)).count();
            oq >= j.old.quorum() && nq >= j.new.quorum()
        } else {
            acked.len() >= self.quorum().await
        };
        if !ok {
            bail!(
                "joint-consensus quorum unavailable; acknowledgements={:?}",
                acked
            )
        }
        {
            let mut p = self.persistent.write().await;
            if p.current_term != term || !self.is_leader().await {
                bail!("leadership changed during membership proposal")
            }
            p.commit_index = p.commit_index.max(entry.index)
        }
        self.persist().await?;
        self.apply_committed().await?;
        self.send_heartbeat().await;
        Ok(entry.index)
    }
    pub async fn run(self) {
        loop {
            // Followers poll their wider randomized timeout more frequently than
            // leaders emit heartbeats, so distinct deadlines are not rounded into
            // one common heartbeat tick.
            let delay = if self.is_leader().await {
                self.heartbeat_ms.max(1)
            } else {
                self.heartbeat_ms.clamp(1, 50)
            };
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            if self.is_leader().await {
                self.send_heartbeat().await;
                continue;
            }
            if !self.membership().await.voters.contains_key(&self.node_id) {
                continue;
            }
            let (term, li, lt) = {
                let mut p = self.persistent.write().await;
                // A heartbeat can arrive just before this write lock is
                // acquired, so check the current term and clock under it.
                let elapsed = now_ms().saturating_sub(*self.last_contact_ms.read().await) as u64;
                let timeout = election_timeout_ms(
                    &self.node_id,
                    p.current_term,
                    self.election_min_ms,
                    self.election_max_ms,
                );
                if elapsed < timeout || self.is_leader().await {
                    continue;
                }
                p.current_term += 1;
                p.voted_for = Some(self.node_id.clone());
                *self.role.write().await = Role::Candidate;
                *self.leader.write().await = None;
                *self.last_contact_ms.write().await = now_ms();
                (
                    p.current_term,
                    p.log.last().map(|e| e.index).unwrap_or(0),
                    p.log.last().map(|e| e.term).unwrap_or(0),
                )
            };
            if self.persist().await.is_err() {
                // Do not solicit votes for a term that was not made durable.
                let p = self.persistent.read().await;
                let mut role = self.role.write().await;
                if p.current_term == term && *role == Role::Candidate {
                    *role = Role::Follower;
                }
                continue;
            }
            let mut votes = std::collections::BTreeSet::new();
            votes.insert(self.node_id.clone());
            let peers = self.peers.read().await.clone();
            let this = &self;
            let responses = futures_util::future::join_all(peers.iter().map(|peer| async move {
                let r = VoteRequest {
                    term,
                    candidate_id: this.node_id.clone(),
                    last_log_index: li,
                    last_log_term: lt,
                };
                let response = this
                    .post_json(
                        format!(
                            "{}/internal/v1/raft/vote",
                            peer.endpoint.trim_end_matches('/')
                        ),
                        "/internal/v1/raft/vote",
                        &r,
                    )
                    .await
                    .ok()?;
                response.json::<VoteResponse>().await.ok()
            }))
            .await;
            for (peer, vote) in peers.iter().zip(responses) {
                if let Some(v) = vote {
                    if v.term > term {
                        let current = self.persistent.read().await.current_term;
                        if v.term > current {
                            let _ = self.step_down(v.term, None).await;
                        }
                        break;
                    }
                    if v.vote_granted {
                        votes.insert(peer.id.clone());
                    }
                }
            }
            let election_ok = if let Some(j) = self.joint().await {
                let oq = j.old.voters.keys().filter(|id| votes.contains(*id)).count();
                let nq = j.new.voters.keys().filter(|id| votes.contains(*id)).count();
                oq >= j.old.quorum() && nq >= j.new.quorum()
            } else {
                let membership = self.membership().await;
                membership
                    .voters
                    .keys()
                    .filter(|id| votes.contains(*id))
                    .count()
                    >= membership.quorum()
            };
            // Holding the term guard while updating the role prevents a late
            // election result from becoming leader after a new-term append.
            let mut became_leader = false;
            {
                let p = self.persistent.read().await;
                let mut role = self.role.write().await;
                if p.current_term == term && *role == Role::Candidate {
                    *role = if election_ok {
                        *self.leader.write().await = Some(self.node_id.clone());
                        became_leader = true;
                        Role::Leader
                    } else {
                        Role::Follower
                    };
                }
            }
            if became_leader {
                self.send_heartbeat().await;
            }
        }
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[tokio::test]
    async fn read_barrier_proves_committed_prefix_not_uncommitted_suffix() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let (peer_state, peer_root) = crate::security_integration_tests::fixture().await;
        let node = state.meta;
        let mut peer = peer_state.meta;
        peer.node_id = "prefix-peer".into();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_url = format!("http://{}", listener.local_addr().unwrap());
        *node.peers.write().await = vec![RaftPeer {
            id: peer.node_id.clone(),
            endpoint: peer_url,
            site: None,
            rack: None,
            pq_public_key_b64: None,
        }];
        *peer.peers.write().await = vec![RaftPeer {
            id: node.node_id.clone(),
            endpoint: "http://127.0.0.1:1".into(),
            site: None,
            rack: None,
            pq_public_key_b64: None,
        }];
        let committed = LogEntry {
            term: 2,
            index: 1,
            command: MetadataCommand::Noop,
        };
        let suffix = LogEntry {
            term: 2,
            index: 2,
            command: MetadataCommand::PutBucket {
                bucket: BucketRecord {
                    name: "uncommitted".into(),
                    ..Default::default()
                },
            },
        };
        {
            let mut p = node.persistent.write().await;
            p.current_term = 2;
            p.commit_index = 1;
            p.log = vec![committed.clone(), suffix.clone()];
        }
        {
            let mut p = peer.persistent.write().await;
            p.current_term = 2;
            p.commit_index = 1;
            p.log = vec![committed.clone()];
        }
        node.store.apply(1, MetadataCommand::Noop).await.unwrap();
        peer.store.apply(1, MetadataCommand::Noop).await.unwrap();
        *node.role.write().await = Role::Leader;

        // The real follower append_entries path will only accept a prefix it
        // has, and therefore rejects any request naming the unrelated index 2.
        // Two voters means its acknowledgement is essential to the quorum.
        let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let mode_for_server = mode.clone();
        let peer_for_server = peer.clone();
        let app = axum::Router::new().route(
            "/internal/v1/raft/append",
            axum::routing::post(move |axum::Json(req): axum::Json<AppendRequest>| {
                let mode = mode_for_server.clone();
                let peer = peer_for_server.clone();
                async move {
                    let response = match mode.load(std::sync::atomic::Ordering::SeqCst) {
                        1 => AppendResponse {
                            term: req.term - 1,
                            success: true,
                            match_index: req.prev_log_index,
                        },
                        2 => AppendResponse {
                            term: req.term + 1,
                            success: true,
                            match_index: req.prev_log_index,
                        },
                        _ => peer.append_entries(req).await.unwrap(),
                    };
                    axum::Json(response)
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        assert!(
            node.linearizable_barrier(1).await.is_ok(),
            "the uncommitted suffix must not block a committed read"
        );
        assert_eq!(node.status().await.commit_index, 1);
        assert_eq!(peer.status().await.last_log_index, 1);
        assert!(!node.store.state().await.buckets.contains_key("uncommitted"));
        assert!(
            node.linearizable_barrier(2).await.is_err(),
            "uncommitted requests must still fail"
        );

        // Missing retained prefix on the only other voter: no quorum proof.
        {
            let mut p = peer.persistent.write().await;
            p.log.clear();
            p.commit_index = 0;
        }
        assert!(node.linearizable_barrier(1).await.is_err());
        mode.store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(
            node.linearizable_barrier(1).await.is_err(),
            "lower-term ACK cannot count as a vote"
        );

        // Missing local log at a claimed committed index fails closed even if
        // an upstream responder would otherwise acknowledge it.
        node.persistent.write().await.log = vec![suffix.clone()];
        assert!(node.linearizable_barrier(1).await.is_err());
        node.persistent.write().await.log = vec![committed, suffix];
        mode.store(2, std::sync::atomic::Ordering::SeqCst);
        assert!(node.linearizable_barrier(1).await.is_err());
        assert_eq!(node.status().await.term, 3);
        assert!(
            !node.is_leader().await,
            "higher term must step down the read coordinator"
        );

        server.abort();
        let _ = server.await;
        tokio::fs::remove_dir_all(root).await.unwrap();
        tokio::fs::remove_dir_all(peer_root).await.unwrap();
    }

    #[tokio::test]
    async fn fresh_elected_read_fences_current_term_once_and_coexists_with_writes() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let node = state.meta;
        let election = tokio::spawn(node.clone().run());
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !node.is_leader().await {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(node.status().await.commit_index, 0);
        let (first, second) =
            tokio::join!(node.linearizable_barrier(0), node.linearizable_barrier(0));
        first.unwrap();
        second.unwrap();
        let status = node.status().await;
        assert_eq!(
            status.commit_index, 1,
            "concurrent first reads establish one fence"
        );
        assert_eq!(status.last_applied, 1);
        assert!(
            node.store.state().await.buckets.is_empty(),
            "fence must not mutate namespace"
        );
        {
            let p = node.persistent.read().await;
            assert!(matches!(p.log[0].command, MetadataCommand::Noop));
            assert_eq!(p.log[0].term, p.current_term);
        }
        let (read, write) = tokio::join!(
            node.linearizable_barrier(1),
            node.propose(MetadataCommand::PutBucket {
                bucket: BucketRecord {
                    name: "concurrent-write".into(),
                    ..Default::default()
                }
            })
        );
        read.unwrap();
        let index = write.unwrap();
        node.linearizable_barrier(index).await.unwrap();
        assert!(node
            .store
            .state()
            .await
            .buckets
            .contains_key("concurrent-write"));
        assert_eq!(node.status().await.commit_index, 2);
        assert_eq!(node.status().await.last_applied, 2);

        election.abort();
        let _ = election.await;
        let durable: PersistentRaft =
            serde_json::from_slice(&tokio::fs::read(root.join("raft/raft.json")).await.unwrap())
                .unwrap();
        assert!(matches!(durable.log[0].command, MetadataCommand::Noop));
        assert_eq!(durable.commit_index, 2);
        let reopened = MetadataStore::open(root.join("metadata")).await.unwrap();
        assert_eq!(reopened.state().await.applied_index, 2);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn election_jitter_uses_full_span_and_rotates_on_retry() {
        let values: Vec<_> = (1..=128)
            .map(|term| election_timeout_ms("demo-host-1", term, 3_000, 9_000))
            .collect();
        assert!(values.iter().all(|value| (3_000..9_000).contains(value)));
        assert!(values.iter().any(|value| *value > 8_000));
        assert!(values.iter().any(|value| *value < 4_000));
        assert!(values.windows(2).any(|pair| pair[0] != pair[1]));
        assert_eq!(
            values[0],
            election_timeout_ms("demo-host-1", 1, 3_000, 9_000)
        );
        assert_eq!(election_timeout_ms("node", 1, 100, 100), 100);
    }

    #[tokio::test]
    async fn stale_append_cannot_overwrite_higher_term_or_apply_old_log() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let node = state.meta;
        node.persistent.write().await.current_term = 1;
        // The integrated receiver accepts AppendEntries only from current voters.
        // Configure the authorized old/new leaders in this isolated fixture.
        let mut membership = node.membership().await;
        for id in ["older-leader", "current-leader"] {
            membership.voters.insert(
                id.into(),
                RaftPeer {
                    id: id.into(),
                    endpoint: "https://127.0.0.1:1".into(),
                    site: None,
                    rack: None,
                    pq_public_key_b64: None,
                },
            );
        }
        node.store.state.write().await.membership = Some(membership);

        // Hold persistence so the append accepts term 2, then awaits durability
        // in step_down. Advance to term 3 before that append can touch the log.
        let persist_guard = node.persistence_lock.lock().await;
        let append_node = node.clone();
        let append = tokio::spawn(async move {
            append_node
                .append_entries(AppendRequest {
                    term: 2,
                    leader_id: "older-leader".into(),
                    prev_log_index: 0,
                    prev_log_term: 0,
                    entries: vec![LogEntry {
                        term: 2,
                        index: 1,
                        command: MetadataCommand::PutBucket {
                            bucket: BucketRecord {
                                name: "stale-bucket".into(),
                                ..Default::default()
                            },
                        },
                    }],
                    leader_commit: 1,
                })
                .await
                .unwrap()
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if node.persistent.read().await.current_term == 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("append entered its durability wait");

        let vote_node = node.clone();
        let candidate_id = node.node_id.clone();
        let vote = tokio::spawn(async move {
            vote_node
                .request_vote(VoteRequest {
                    term: 3,
                    candidate_id,
                    last_log_index: 0,
                    last_log_term: 0,
                })
                .await
                .unwrap()
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if node.persistent.read().await.current_term == 3 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("new-term vote entered its durability wait");
        drop(persist_guard);
        assert!(vote.await.unwrap().vote_granted);
        let response = append.await.unwrap();
        assert_eq!(response.term, 3);
        assert!(!response.success);
        let current = node.status().await;
        assert_eq!(current.commit_index, 0);
        assert_eq!(current.last_log_index, 0);
        assert!(!node
            .store
            .state()
            .await
            .buckets
            .contains_key("stale-bucket"));

        *node.leader.write().await = Some("current-leader".into());
        let contact = *node.last_contact_ms.read().await;
        node.step_down(2, Some("older-leader".into()))
            .await
            .unwrap();
        node.step_down(3, None).await.unwrap();
        assert_eq!(
            node.status().await.leader.as_deref(),
            Some("current-leader")
        );
        assert_eq!(*node.last_contact_ms.read().await, contact);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn repair_refreshes_pinned_versions_without_resurrecting_a_head() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let store = state.meta.store;
        let original: ObjectManifest = serde_json::from_value(serde_json::json!({
            "key": "bucket/file", "object_id": "source", "version": 1,
            "bytes": 17, "checksum": "same", "committed_at_unix_ms": 0,
            "fragments": [{"fragment": 0, "host": "old", "disk": "disk-1"}]
        }))
        .unwrap();
        let key = original.key.clone();
        let alias = "bucket/alias".to_string();
        let mut aliased = original.clone();
        aliased.key.clone_from(&alias);
        store
            .apply(
                1,
                MetadataCommand::NamespaceTransaction {
                    txid: "copy".into(),
                    mutations: vec![
                        NamespaceMutation::PutManifest {
                            key: key.clone(),
                            manifest: Box::new(original.clone()),
                        },
                        NamespaceMutation::PutManifest {
                            key: alias.clone(),
                            manifest: Box::new(aliased),
                        },
                    ],
                },
            )
            .await
            .unwrap();
        store
            .apply(
                2,
                MetadataCommand::CreateSnapshot {
                    snapshot: SnapshotRecord {
                        id: "snapshot".into(),
                        name: "snapshot".into(),
                        created_at_unix_ms: 0,
                        raft_index: 1,
                        prefix: None,
                        mode: SnapshotMode::PointInTime,
                        objects: BTreeMap::from([(
                            key.clone(),
                            SnapshotObject {
                                key: key.clone(),
                                version: 1,
                                source: original.clone(),
                                archived: None,
                            },
                        )]),
                        logical_bytes: 17,
                        delta_bytes: 0,
                        archived_bytes: 0,
                    },
                },
            )
            .await
            .unwrap();
        store
            .apply(
                3,
                MetadataCommand::PutDeleteMarker {
                    key: key.clone(),
                    version: 2,
                    created_unix_ms: 0,
                },
            )
            .await
            .unwrap();
        let mut repaired = original;
        repaired.fragments[0].host = "new".into();
        store
            .apply(
                4,
                MetadataCommand::UpdateManifestPlacement { manifest: repaired },
            )
            .await
            .unwrap();
        assert!(store.get(&key).await.is_none());
        assert_eq!(
            store.get_version(&key, 1).await.unwrap().fragments[0].host,
            "new"
        );
        let aliased = store.get(&alias).await.unwrap();
        assert_eq!(aliased.key, alias);
        assert_eq!(aliased.fragments[0].host, "new");
        let persisted = MetadataStore::open(store.root.clone()).await.unwrap();
        let snapshot = &persisted.state().await.snapshots["snapshot"];
        assert_eq!(snapshot.objects[&key].source.fragments[0].host, "new");
        let _ = tokio::fs::remove_dir_all(root).await;
    }

    #[tokio::test]
    async fn archive_replay_and_gc_fence_survive_restart() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let store = state.meta.store;
        let manifest: ObjectManifest = serde_json::from_value(serde_json::json!({
            "key":"bucket/file", "object_id":"source", "version":1,
            "bytes":17, "checksum":"test", "committed_at_unix_ms":0
        }))
        .unwrap();
        store
            .apply(
                1,
                MetadataCommand::PutManifest {
                    key: manifest.key.clone(),
                    manifest: manifest.clone(),
                },
            )
            .await
            .unwrap();
        store
            .apply(
                2,
                MetadataCommand::CreateSnapshot {
                    snapshot: SnapshotRecord {
                        id: "snapshot".into(),
                        name: "snapshot".into(),
                        created_at_unix_ms: 0,
                        raft_index: 1,
                        prefix: None,
                        mode: SnapshotMode::PointInTime,
                        objects: BTreeMap::from([(
                            manifest.key.clone(),
                            SnapshotObject {
                                key: manifest.key.clone(),
                                version: 1,
                                source: manifest.clone(),
                                archived: None,
                            },
                        )]),
                        logical_bytes: 17,
                        delta_bytes: 0,
                        archived_bytes: 0,
                    },
                },
            )
            .await
            .unwrap();
        store
            .apply(
                3,
                MetadataCommand::BeginSnapshotArchive {
                    id: "snapshot".into(),
                },
            )
            .await
            .unwrap();
        store
            .apply(
                4,
                MetadataCommand::FinishSnapshotArchive {
                    id: "snapshot".into(),
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            store.state().await.snapshots["snapshot"].mode,
            SnapshotMode::Archiving
        ));
        let mut archive = manifest.clone();
        archive.object_id = "archive".into();
        for index in [5, 6] {
            store
                .apply(
                    index,
                    MetadataCommand::ArchiveSnapshotObject {
                        id: "snapshot".into(),
                        key: manifest.key.clone(),
                        manifest: archive.clone(),
                    },
                )
                .await
                .unwrap();
        }
        assert_eq!(store.state().await.snapshots["snapshot"].archived_bytes, 17);
        store
            .apply(
                7,
                MetadataCommand::FinishSnapshotArchive {
                    id: "snapshot".into(),
                },
            )
            .await
            .unwrap();
        store
            .apply(
                8,
                MetadataCommand::DeleteManifest {
                    key: manifest.key.clone(),
                    version: 1,
                    deleted_at_unix_ms: 0,
                    eligible_after_unix_ms: 1,
                },
            )
            .await
            .unwrap();
        store
            .apply(
                9,
                MetadataCommand::AuthorizeGarbage {
                    id: "source:1".into(),
                },
            )
            .await
            .unwrap();
        let restored = MetadataStore::open(root.join("metadata"))
            .await
            .unwrap()
            .state()
            .await;
        assert!(matches!(
            restored.snapshots["snapshot"].mode,
            SnapshotMode::Archived
        ));
        assert_eq!(
            restored.snapshots["snapshot"].objects[&manifest.key]
                .archived
                .as_ref()
                .unwrap()
                .object_id,
            "archive"
        );
        assert_eq!(restored.garbage["source:1"].fence_index, 9);
        assert!(restored.manifests.is_empty());
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_proposals_survive_restart_without_lost_buckets() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let node = state.meta;
        *node.role.write().await = Role::Leader;
        node.persistent.write().await.current_term = 1;
        let mut writes = Vec::new();
        for index in 0..12 {
            let node = node.clone();
            writes.push(tokio::spawn(async move {
                node.propose(MetadataCommand::PutBucket {
                    bucket: BucketRecord {
                        name: format!("bucket-{index}"),
                        ..Default::default()
                    },
                })
                .await
                .unwrap()
            }));
        }
        let mut indices = Vec::new();
        for task in writes {
            indices.push(task.await.unwrap());
        }
        indices.sort_unstable();
        assert_eq!(indices, (1..=12).collect::<Vec<_>>());
        let reopened = MetadataStore::open(root.join("metadata")).await.unwrap();
        assert_eq!(reopened.state().await.buckets.len(), 12);
        assert_eq!(node.status().await.commit_index, 12);
        let disk: PersistentRaft =
            serde_json::from_slice(&tokio::fs::read(root.join("raft/raft.json")).await.unwrap())
                .unwrap();
        assert_eq!(disk.commit_index, 12);
        assert_eq!(disk.log.len(), 12);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }
    #[tokio::test]
    async fn failed_membership_transition_cannot_be_committed_by_ordinary_command() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let node = state.meta;
        *node.role.write().await = Role::Leader;
        let old = node.membership().await;
        let mut new = old.clone();
        for id in ["offline-a", "offline-b"] {
            new.voters.insert(
                id.into(),
                RaftPeer {
                    id: id.into(),
                    endpoint: "http://127.0.0.1:1".into(),
                    site: None,
                    rack: None,
                    pq_public_key_b64: None,
                },
            );
        }
        assert!(node.change_membership_from(old, new).await.is_err());
        let status = node.status().await;
        assert_eq!(status.commit_index, 0);
        assert_eq!(status.last_log_index, 1);
        let result = node
            .propose(MetadataCommand::PutBucket {
                bucket: BucketRecord {
                    name: "must-not-commit".into(),
                    ..Default::default()
                },
            })
            .await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("uncommitted membership transition"));
        assert_eq!(node.status().await.commit_index, 0);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn joint_membership_requires_both_majorities() {
        let (state, root) = crate::security_integration_tests::fixture().await;
        let node = state.meta;
        *node.role.write().await = Role::Leader;
        let old = node.membership().await;
        let mut new = old.clone();
        for name in ["offline-a", "offline-b"] {
            new.voters.insert(
                name.into(),
                RaftPeer {
                    id: name.into(),
                    endpoint: "http://127.0.0.1:1".into(),
                    site: None,
                    rack: None,
                    pq_public_key_b64: None,
                },
            );
        }
        node.store
            .apply(
                1,
                MetadataCommand::BeginJointMembership {
                    joint: JointMembership { old, new },
                },
            )
            .await
            .unwrap();
        assert!(node
            .propose(MetadataCommand::PutBucket {
                bucket: BucketRecord {
                    name: "must-not-commit".into(),
                    ..Default::default()
                }
            })
            .await
            .is_err());
        assert!(!node
            .store
            .state()
            .await
            .buckets
            .contains_key("must-not-commit"));
        assert!(node.linearizable_barrier(0).await.is_err());
        tokio::fs::remove_dir_all(root).await.unwrap();
    }
}
