// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Copyright (c) 2026 CK Cameron. Licensed under CC BY-NC-SA 4.0.
//! Kagi distributed object data plane.
//!
//! This module owns immutable object versions, fragment placement, checksums, metadata
//! encryption, replicated and erasure-coded writes, reads, repair, and peer fragment RPC.
//! Placement is deterministic for a fixed topology and health view. The data plane
//! stages fragments and produces manifests that the cluster daemon publishes through Raft.

use crate::erasure::{ErasureBackend, ErasureConfig, ErasureLayout, ErasureScheme, RepairFetch};
use crate::filesystem::FsMetadata;
use crate::pq::{LocalPqIdentity, RuntimeKeyring};
use crate::recovery::HealthMap;
use crate::storage::StorageKind;
use anyhow::{bail, Context, Result};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{post, put},
    Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use blake3::Hasher;
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use kagi_object_store::placement::{mask_position, PlacementPlan, ProtectionLayout};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::RwLock,
};
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
/// Ordered high-throughput transport policy. HTTPS remains the universal fallback.
/// Data-plane transport policy for fragment movement between Kagi peers.
///
/// The control plane remains authenticated independently of the selected data transport.
/// QUIC is optional at compile time and falls back to HTTPS when unavailable. RDMA fields
/// reserve the 0.0.2 policy surface; an advertised RDMA endpoint is not an availability claim.
pub struct DataTransportConfig {
    /// Prefer QUIC for eligible fragment traffic. Default: true.
    #[serde(default = "default_true")]
    pub prefer_quic: bool,
    /// Minimum payload size, in bytes, for QUIC preference. Default: 65,536.
    #[serde(default = "default_quic_min_bytes")]
    pub quic_min_bytes: usize,
    /// Maximum request/response body accepted by the framed transport. Default: 256 MiB.
    #[serde(default = "default_transport_frame_bytes")]
    pub max_frame_bytes: usize,
    /// Prefer RDMA when a functional backend is available. Default: true.
    #[serde(default = "default_true")]
    pub prefer_rdma: bool,
    /// Minimum payload size, in bytes, intended for RDMA selection. Default: 256 KiB.
    #[serde(default = "default_rdma_min_bytes")]
    pub rdma_min_bytes: usize,
}

impl Default for DataTransportConfig {
    fn default() -> Self {
        Self {
            prefer_quic: true,
            quic_min_bytes: default_quic_min_bytes(),
            max_frame_bytes: default_transport_frame_bytes(),
            prefer_rdma: true,
            rdma_min_bytes: default_rdma_min_bytes(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_quic_min_bytes() -> usize {
    64 * 1024
}

fn default_rdma_min_bytes() -> usize {
    256 * 1024
}

fn default_transport_frame_bytes() -> usize {
    256 * 1024 * 1024
}

// Cluster topology and immutable object metadata

/// Runtime cluster topology, protection policy and transport configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
    /// Stable cluster identifier shared by every member.
    pub id: String,
    /// Stable salt used by deterministic fragment placement.
    #[serde(default)]
    pub placement_salt: u64,
    /// Validated cluster-wide layout for new writes. An absent plan keeps legacy placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_plan: Option<PlacementPlan>,
    /// Storage hosts eligible for placement.
    pub hosts: Vec<PeerHost>,
    /// Replica count for replication protection. Default: 3.
    #[serde(default = "default_replication")]
    pub replication: usize,
    /// Successful replica acknowledgements required for a write. Default: 2.
    #[serde(default = "default_quorum")]
    pub write_quorum: usize,
    /// Copies retained for each encoded fragment. Default: 1.
    #[serde(default = "one_usize")]
    pub chunk_replicas: usize,
    /// Optional erasure-coding policy; None retains replication-only protection.
    #[serde(default)]
    pub erasure: Option<ErasureConfig>,
    /// Base64 32-byte at-rest root key. Domain-separated subkeys protect metadata and fragments.
    #[serde(default)]
    pub metadata_key_b64: Option<String>,
    /// Active nonzero key generation for new writes. None writes the legacy format.
    #[serde(default)]
    pub active_key_id: Option<u64>,
    /// Retained generation -> base64 32-byte root keys. Distribute before activation.
    #[serde(default)]
    pub at_rest_keys: BTreeMap<u64, String>,
    /// Optional stored verifier/hash representation of the cluster join key.
    #[serde(default)]
    pub join_key_hash_hex: Option<String>,
    /// Fragment data-plane selection and size thresholds.
    #[serde(default)]
    pub transport: DataTransportConfig,
}

fn default_replication() -> usize {
    3
}

fn default_quorum() -> usize {
    2
}

fn one_usize() -> usize {
    1
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
/// One storage host and its advertised control/data-plane endpoints.
pub struct PeerHost {
    /// Stable host identifier used by placement and metadata.
    pub id: String,
    /// HTTPS control-plane and fallback data endpoint.
    pub endpoint: String,
    /// UDP QUIC socket advertised for bulk fragment traffic.
    #[serde(default)]
    pub quic_endpoint: Option<String>,
    /// Certificate name used when authenticating this peer's QUIC listener.
    #[serde(default)]
    pub quic_server_name: Option<String>,
    /// RDMA-CM address advertised when the optional direct-RDMA backend is enabled.
    #[serde(default)]
    pub rdma_endpoint: Option<String>,
    /// Optional site failure-domain label.
    #[serde(default)]
    pub site: Option<String>,
    /// Optional rack failure-domain label.
    #[serde(default)]
    pub rack: Option<String>,
    /// Physical/logical storage devices exposed by this host.
    pub disks: Vec<PeerDisk>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
/// Placement and identity information for one host storage device.
pub struct PeerDisk {
    /// Stable disk identifier.
    pub id: String,
    /// Usable placement capacity in bytes.
    pub capacity_bytes: u64,
    /// Relative placement weight. Default: 1.0.
    #[serde(default = "one")]
    pub weight: f64,
    /// Optional Linux block-device path used for health, identity and queue controls.
    #[serde(default)]
    pub device_path: Option<String>,
    /// Optional expected serial number; a mismatch prevents safe admission.
    #[serde(default)]
    pub serial_number: Option<String>,
    /// Optional expected WWN; a mismatch prevents safe admission.
    #[serde(default)]
    pub wwn: Option<String>,
    /// Expected storage media/transport class. Default: auto.
    #[serde(default)]
    pub storage_kind: StorageKind,
}

fn one() -> f64 {
    1.0
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentHeader {
    pub cluster: String,
    pub object_id: String,
    pub version: u64,
    pub fragment: u32,
    pub total_fragments: u32,
    pub key_position: u64,
    pub checksum: String,
    pub bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentReplica {
    pub host: String,
    pub disk: String,
    #[serde(default)]
    pub checksum: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkMetadata {
    pub chunk: u32,
    pub bytes: u64,
    pub checksum: String,
    pub replicas: Vec<FragmentReplica>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedMetadata {
    /// None identifies legacy ciphertext protected by metadata_key_b64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<u64>,
    pub algorithm: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
    #[serde(default)]
    pub kdf_salt_b64: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RetentionMode {
    #[default]
    None,
    Governance,
    Compliance,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WormPolicy {
    #[serde(default)]
    pub mode: RetentionMode,
    #[serde(default)]
    pub retain_until_unix_ms: Option<u128>,
    #[serde(default)]
    pub legal_hold: bool,
}
impl WormPolicy {
    pub fn immutable(&self, now: u128) -> bool {
        self.legal_hold
            || matches!(
                self.mode,
                RetentionMode::Compliance | RetentionMode::Governance
            ) && self.retain_until_unix_ms.map(|x| x > now).unwrap_or(false)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectedObjectMetadata {
    pub object_id: String,
    pub version: u64,
    pub bytes: u64,
    pub checksum: String,
    pub data_shards: u16,
    pub parity_shards: u16,
    #[serde(default)]
    pub erasure_scheme: ErasureScheme,
    #[serde(default)]
    pub repair_helpers: Option<u16>,
    #[serde(default)]
    pub sub_chunk_no: u32,
    pub chunks: Vec<ChunkMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_placement: Option<PlannedObjectPlacement>,
    #[serde(default)]
    pub worm: WormPolicy,
    #[serde(default)]
    pub fs: Option<FsMetadata>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
/// Metadata for one immutable object version. The persisted layout and checksums
/// determine how this version can be read or repaired after policy changes.
pub struct ObjectManifest {
    pub key: String,
    pub object_id: String,
    pub version: u64,
    pub bytes: u64,
    pub checksum: String,
    #[serde(default)]
    pub worm: WormPolicy,
    #[serde(default)]
    pub fs: Option<FsMetadata>,
    #[serde(default)]
    pub data_shards: u16,
    #[serde(default)]
    pub parity_shards: u16,
    #[serde(default)]
    pub erasure_scheme: ErasureScheme,
    #[serde(default)]
    pub repair_helpers: Option<u16>,
    #[serde(default)]
    pub sub_chunk_no: u32,
    #[serde(default)]
    pub fragments: Vec<FragmentLocation>,
    #[serde(default)]
    pub chunks: Vec<ChunkMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_placement: Option<PlannedObjectPlacement>,
    #[serde(default)]
    pub protected_metadata: Option<EncryptedMetadata>,
    pub committed_at_unix_ms: u128,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FragmentLocation {
    pub fragment: u32,
    pub host: String,
    pub disk: String,
    #[serde(default)]
    pub checksum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u64>,
}
/// Intended destinations for a version, retained when a target is temporarily offline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedObjectPlacement {
    pub position: u64,
    pub locations: Vec<Vec<FragmentLocation>>,
}
#[derive(Clone)]
pub struct ClusterState {
    pub cfg: Arc<ClusterConfig>,
    pub local_host: String,
    pub root: PathBuf,
    pub client: reqwest::Client,
    pub manifests: Arc<RwLock<BTreeMap<String, ObjectManifest>>>,
    pub erasure: Arc<dyn ErasureBackend>,
    pub pq_identity: Option<LocalPqIdentity>,
    pub pq_keys: RuntimeKeyring,
    /// Raw admission material is retained in-memory only so non-HTTP transports can
    /// carry the same admission proof as the existing internal HTTP client.
    pub join_key_b64: Option<String>,
    #[cfg(feature = "quic")]
    pub quic: Option<Arc<crate::quic_transport::Client>>,
}

fn hash64(parts: &[&[u8]]) -> u64 {
    let mut h = Hasher::new();
    for p in parts {
        h.update(p);
    }
    u64::from_le_bytes(h.finalize().as_bytes()[0..8].try_into().unwrap())
}

pub fn planned_erasure_layout(protection: &ProtectionLayout) -> Option<ErasureLayout> {
    protection.erasure_layout().map(|layout| ErasureLayout {
        scheme: match layout.scheme {
            kagi_object_store::erasure::ErasureScheme::ReedSolomon => ErasureScheme::ReedSolomon,
            kagi_object_store::erasure::ErasureScheme::Lrc => ErasureScheme::Lrc,
            kagi_object_store::erasure::ErasureScheme::Msr => ErasureScheme::Msr,
            kagi_object_store::erasure::ErasureScheme::Clay => ErasureScheme::Clay,
        },
        data_shards: layout.data_shards,
        parity_shards: layout.parity_shards,
        repair_helpers: layout.repair_helpers,
    })
}

fn planned_object_placement(plan: &PlacementPlan, pos: u64) -> Result<PlannedObjectPlacement> {
    let position = mask_position(pos);
    let locations = plan
        .locations(position)?
        .into_iter()
        .enumerate()
        .map(|(fragment, targets)| {
            targets
                .into_iter()
                .enumerate()
                .map(|(replica, disk_index)| {
                    let disk = &plan.disks[disk_index];
                    Ok(FragmentLocation {
                        fragment: fragment as u32,
                        host: disk.host.clone(),
                        disk: disk.id.clone(),
                        checksum: None,
                        position: Some(
                            plan.chunk_position(position, fragment, replica, disk_index)?,
                        ),
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(PlannedObjectPlacement {
        position,
        locations,
    })
}

/// Return the manifest's recorded destinations, or the intended layout for a new key.
pub async fn locate_object(st: &ClusterState, key: &str) -> Result<Vec<FragmentLocation>> {
    if let Some(manifest) = st.manifests.read().await.get(key) {
        if !manifest.fragments.is_empty() {
            return Ok(manifest.fragments.clone());
        }
        return Ok(normalize_chunks(manifest)
            .into_iter()
            .flat_map(|chunk| {
                chunk
                    .replicas
                    .into_iter()
                    .map(move |replica| FragmentLocation {
                        fragment: chunk.chunk,
                        host: replica.host,
                        disk: replica.disk,
                        checksum: replica.checksum,
                        position: None,
                    })
            })
            .collect());
    }
    let pos = hash64(&[st.cfg.id.as_bytes(), b"\0", key.as_bytes()]);
    if let Some(plan) = &st.cfg.placement_plan {
        return Ok(planned_object_placement(plan, pos)?
            .locations
            .into_iter()
            .flatten()
            .collect());
    }
    let count = st
        .cfg
        .erasure
        .as_ref()
        .map_or(st.cfg.replication, |layout| {
            layout.data_shards + layout.parity_shards
        });
    Ok(
        placement_health(&st.cfg, pos, count, st.cfg.chunk_replicas.max(1), None)
            .await?
            .into_iter()
            .flatten()
            .collect(),
    )
}

fn score(
    pos: u64,
    frag: u32,
    replica: u32,
    placement_seed: u64,
    h: &PeerHost,
    d: &PeerDisk,
) -> f64 {
    let x = hash64(&[
        &pos.to_le_bytes(),
        &frag.to_le_bytes(),
        &replica.to_le_bytes(),
        &placement_seed.to_le_bytes(),
        h.id.as_bytes(),
        d.id.as_bytes(),
    ]);
    let u = ((x as f64) + 1.0) / ((u64::MAX as f64) + 2.0);
    u.powf(1.0 / (d.capacity_bytes as f64 * d.weight).max(1.0))
}

/// Rank candidates by weighted rendezvous score. Prefer an unused host within the
/// chunk and an unused disk across the object, relaxing those preferences as needed.
async fn placement_health(
    cfg: &ClusterConfig,
    pos: u64,
    chunks: usize,
    reps: usize,
    health: Option<&HealthMap>,
) -> Result<Vec<Vec<FragmentLocation>>> {
    let mut all = Vec::new();
    let mut globally_used = BTreeSet::new();
    for f in 0..chunks {
        let mut rs = Vec::new();
        let mut used_hosts = BTreeSet::new();
        for r in 0..reps {
            let mut c = Vec::new();
            for h in &cfg.hosts {
                for d in &h.disks {
                    if health.map(|_| true).unwrap_or(true) {
                        if let Some(hm) = health {
                            if !hm.usable(h, &d.id).await {
                                continue;
                            }
                        }
                    }
                    c.push((
                        score(pos, f as u32, r as u32, cfg.placement_salt, h, d),
                        h,
                        d,
                    ));
                }
            }
            c.sort_by(|a, b| b.0.total_cmp(&a.0));
            let chosen = c
                .iter()
                .find(|(_, h, d)| {
                    !used_hosts.contains(&h.id)
                        && !globally_used.contains(&(h.id.clone(), d.id.clone()))
                })
                .or_else(|| {
                    c.iter()
                        .find(|(_, _, d)| !rs.iter().any(|x: &FragmentLocation| x.disk == d.id))
                })
                .or_else(|| c.first())
                .context("insufficient healthy placement targets")?;
            used_hosts.insert(chosen.1.id.clone());
            globally_used.insert((chosen.1.id.clone(), chosen.2.id.clone()));
            rs.push(FragmentLocation {
                fragment: f as u32,
                host: chosen.1.id.clone(),
                disk: chosen.2.id.clone(),
                checksum: None,
                position: None,
            });
        }
        all.push(rs);
    }
    Ok(all)
}

fn object_id(cluster: &str, key: &str, version: u64) -> String {
    let mut h = Hasher::new();
    h.update(cluster.as_bytes());
    h.update(key.as_bytes());
    h.update(&version.to_le_bytes());
    h.finalize().to_hex().to_string()
}

/// Disk IDs and fragment path segments must name one directory entry.
pub fn is_path_component(value: &str) -> bool {
    !value.contains(['\\', '\0'])
        && FsPath::new(value)
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            == Some(value)
}

pub fn fragment_path(root: &FsPath, disk: &str, obj: &str, ver: u64, frag: u32) -> PathBuf {
    root.join("disks")
        .join(disk)
        .join("fragments")
        .join(&obj[0..2])
        .join(&obj[2..4])
        .join(format!("{obj}.{ver}.{frag}.frag"))
}

fn manifest_path(root: &FsPath, key: &str) -> PathBuf {
    root.join("manifests")
        .join(format!("{}.json", blake3::hash(key.as_bytes()).to_hex()))
}

fn metadata_key(cfg: &ClusterConfig) -> Result<[u8; 32]> {
    let s = cfg
        .metadata_key_b64
        .as_ref()
        .context("cluster.metadata_key_b64 is required for encrypted metadata and fragments")?;
    let v = B64.decode(s).context("metadata_key_b64 must be base64")?;
    if v.len() != 32 {
        bail!("metadata_key_b64 must decode to exactly 32 bytes")
    }
    Ok(v.try_into().unwrap())
}
/// Select exactly one generation, never trial-decrypt with other keys. The ID is
/// cryptographically bound by domain separation, including when roots are reused.
fn key_generation(cfg: &ClusterConfig, id: Option<u64>) -> Result<ClusterConfig> {
    let mut selected = cfg.clone();
    if let Some(id) = id {
        if id == 0 {
            bail!("at-rest key generation zero is reserved")
        }
        let encoded = cfg
            .at_rest_keys
            .get(&id)
            .context("unknown at-rest key generation")?;
        let root = B64.decode(encoded).context("at-rest key must be base64")?;
        if root.len() != 32 {
            bail!("at-rest key must contain exactly 32 bytes")
        }
        let mut material = root;
        material.extend_from_slice(&id.to_be_bytes());
        selected.metadata_key_b64 = Some(B64.encode(blake3::derive_key(
            "Kagi at-rest key generation v3",
            &material,
        )));
    }
    selected.active_key_id = None;
    Ok(selected)
}

/// Validate configured roots before serving requests. Generation IDs are stable
/// identifiers; historical entries remain available independently of activation.
pub fn validate_at_rest_keys(cfg: &ClusterConfig) -> Result<()> {
    if cfg.metadata_key_b64.is_some() {
        metadata_key(cfg)?;
    }
    for id in cfg.at_rest_keys.keys() {
        key_generation(cfg, Some(*id))?;
    }
    metadata_key(&key_generation(cfg, cfg.active_key_id)?)?;
    Ok(())
}

const GENERATION_MAGIC: &[u8; 8] = b"KAGIFR3\0";
const GENERATION_PREFIX_BYTES: usize = 16;

fn protect_fragment_at_rest(
    cfg: &ClusterConfig,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let selected = key_generation(cfg, cfg.active_key_id)?;
    let mut envelope = Vec::new();
    if let Some(id) = cfg.active_key_id {
        envelope.extend_from_slice(GENERATION_MAGIC);
        envelope.extend_from_slice(&id.to_be_bytes());
    }
    envelope.extend_from_slice(&protect_fragment_generation(
        &selected, object, version, fragment, disk, plaintext,
    )?);
    Ok(envelope)
}

fn unprotect_fragment_at_rest(
    cfg: &ClusterConfig,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
    envelope: &[u8],
) -> Result<Vec<u8>> {
    let (id, offset) = if envelope.starts_with(GENERATION_MAGIC) {
        if envelope.len() < GENERATION_PREFIX_BYTES {
            bail!("truncated key generation")
        }
        (
            Some(u64::from_be_bytes(envelope[8..16].try_into()?)),
            GENERATION_PREFIX_BYTES,
        )
    } else {
        (None, 0)
    };
    unprotect_fragment_generation(
        &key_generation(cfg, id)?,
        object,
        version,
        fragment,
        disk,
        &envelope[offset..],
    )
}

/// Reads only the fixed generation prefix and the existing chunk header.
async fn read_generation_header(
    file: &mut tokio::fs::File,
    cfg: &ClusterConfig,
) -> Result<(ClusterConfig, usize, [u8; FRAGMENT_HEADER_BYTES])> {
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic).await?;
    let (id, offset) = if &magic == GENERATION_MAGIC {
        let mut id = [0u8; 8];
        file.read_exact(&mut id).await?;
        (Some(u64::from_be_bytes(id)), GENERATION_PREFIX_BYTES)
    } else {
        (None, 0)
    };
    file.seek(std::io::SeekFrom::Start(offset as u64)).await?;
    let mut header = [0u8; FRAGMENT_HEADER_BYTES];
    file.read_exact(&mut header).await?;
    Ok((key_generation(cfg, id)?, offset, header))
}

const PQ_METADATA_SUITE: &str = "XChaCha20-Poly1305-PQ128+BLAKE3-KDF+AAD+JSON+base64";
const FRAGMENT_ENVELOPE_MAGIC: &[u8; 8] = b"KAGIFR2\0";
const FRAGMENT_HEADER_BYTES: usize = 8 + 4 + 8 + 16;
const FRAGMENT_NONCE_PREFIX_BYTES: usize = 16;
const FRAGMENT_NONCE_BYTES: usize = 24;
const FRAGMENT_TAG_BYTES: usize = 16;
const FRAGMENT_AEAD_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy)]
struct FragmentEnvelopeHeader {
    chunk_bytes: usize,
    plaintext_bytes: usize,
    nonce_prefix: [u8; FRAGMENT_NONCE_PREFIX_BYTES],
}

#[derive(Debug, Clone, Copy)]
struct FragmentAtRestRef<'a> {
    cfg: &'a ClusterConfig,
    path: &'a FsPath,
    object: &'a str,
    version: u64,
    fragment: u32,
    disk: &'a str,
}

fn fragment_at_rest_key(
    cfg: &ClusterConfig,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
) -> Result<[u8; 32]> {
    let root = metadata_key(cfg)?;
    let mut material = Vec::with_capacity(32 + object.len() + disk.len() + 24);
    material.extend_from_slice(&root);
    material.extend_from_slice(&(object.len() as u64).to_be_bytes());
    material.extend_from_slice(object.as_bytes());
    material.extend_from_slice(&version.to_be_bytes());
    material.extend_from_slice(&fragment.to_be_bytes());
    material.extend_from_slice(&(disk.len() as u64).to_be_bytes());
    material.extend_from_slice(disk.as_bytes());
    Ok(blake3::derive_key(
        "Kagi fragment at-rest chunked XChaCha20-Poly1305 key v2",
        &material,
    ))
}

fn encode_fragment_header(header: FragmentEnvelopeHeader) -> [u8; FRAGMENT_HEADER_BYTES] {
    let mut out = [0u8; FRAGMENT_HEADER_BYTES];
    out[..8].copy_from_slice(FRAGMENT_ENVELOPE_MAGIC);
    out[8..12].copy_from_slice(&(header.chunk_bytes as u32).to_be_bytes());
    out[12..20].copy_from_slice(&(header.plaintext_bytes as u64).to_be_bytes());
    out[20..36].copy_from_slice(&header.nonce_prefix);
    out
}

fn decode_fragment_header(bytes: &[u8]) -> Result<FragmentEnvelopeHeader> {
    if bytes.len() != FRAGMENT_HEADER_BYTES || &bytes[..8] != FRAGMENT_ENVELOPE_MAGIC {
        bail!("fragment is not a Kagi chunked encrypted-at-rest envelope")
    }
    let chunk_bytes = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let plaintext_bytes = usize::try_from(u64::from_be_bytes(bytes[12..20].try_into()?))
        .context("fragment length exceeds address space")?;
    if chunk_bytes == 0 || chunk_bytes > FRAGMENT_AEAD_CHUNK_BYTES {
        bail!("invalid encrypted fragment chunk size")
    }
    let mut nonce_prefix = [0u8; FRAGMENT_NONCE_PREFIX_BYTES];
    nonce_prefix.copy_from_slice(&bytes[20..36]);
    Ok(FragmentEnvelopeHeader {
        chunk_bytes,
        plaintext_bytes,
        nonce_prefix,
    })
}

fn fragment_chunk_count(header: FragmentEnvelopeHeader) -> usize {
    header.plaintext_bytes.div_ceil(header.chunk_bytes).max(1)
}

fn fragment_chunk_plaintext_len(header: FragmentEnvelopeHeader, index: usize) -> Result<usize> {
    if index >= fragment_chunk_count(header) {
        bail!("encrypted fragment chunk index out of range")
    }
    let start = index
        .checked_mul(header.chunk_bytes)
        .context("encrypted fragment offset overflow")?;
    Ok(header
        .plaintext_bytes
        .saturating_sub(start)
        .min(header.chunk_bytes))
}

fn fragment_chunk_nonce(
    prefix: &[u8; FRAGMENT_NONCE_PREFIX_BYTES],
    index: usize,
) -> Result<[u8; FRAGMENT_NONCE_BYTES]> {
    let index = u64::try_from(index).context("encrypted fragment chunk index overflow")?;
    let mut nonce = [0u8; FRAGMENT_NONCE_BYTES];
    nonce[..FRAGMENT_NONCE_PREFIX_BYTES].copy_from_slice(prefix);
    nonce[FRAGMENT_NONCE_PREFIX_BYTES..].copy_from_slice(&index.to_be_bytes());
    Ok(nonce)
}

fn fragment_chunk_aad(
    cfg: &ClusterConfig,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
    header_bytes: &[u8; FRAGMENT_HEADER_BYTES],
    index: usize,
) -> Result<Vec<u8>> {
    let mut aad =
        Vec::with_capacity(32 + cfg.id.len() + object.len() + disk.len() + header_bytes.len());
    aad.extend_from_slice(b"KAGI-FRAGMENT-CHUNK-AEAD-V2\\0");
    aad.extend_from_slice(&(cfg.id.len() as u64).to_be_bytes());
    aad.extend_from_slice(cfg.id.as_bytes());
    aad.extend_from_slice(&(object.len() as u64).to_be_bytes());
    aad.extend_from_slice(object.as_bytes());
    aad.extend_from_slice(&version.to_be_bytes());
    aad.extend_from_slice(&fragment.to_be_bytes());
    aad.extend_from_slice(&(disk.len() as u64).to_be_bytes());
    aad.extend_from_slice(disk.as_bytes());
    aad.extend_from_slice(header_bytes);
    aad.extend_from_slice(
        &u64::try_from(index)
            .context("encrypted fragment chunk index overflow")?
            .to_be_bytes(),
    );
    Ok(aad)
}

fn protect_fragment_generation(
    cfg: &ClusterConfig,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let key = fragment_at_rest_key(cfg, object, version, fragment, disk)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let mut nonce_prefix = [0u8; FRAGMENT_NONCE_PREFIX_BYTES];
    rand::thread_rng().fill_bytes(&mut nonce_prefix);
    let header = FragmentEnvelopeHeader {
        chunk_bytes: FRAGMENT_AEAD_CHUNK_BYTES,
        plaintext_bytes: plaintext.len(),
        nonce_prefix,
    };
    let header_bytes = encode_fragment_header(header);
    let chunks = fragment_chunk_count(header);
    let mut envelope =
        Vec::with_capacity(FRAGMENT_HEADER_BYTES + plaintext.len() + chunks * FRAGMENT_TAG_BYTES);
    envelope.extend_from_slice(&header_bytes);
    for index in 0..chunks {
        let start = index * header.chunk_bytes;
        let len = fragment_chunk_plaintext_len(header, index)?;
        let nonce = fragment_chunk_nonce(&header.nonce_prefix, index)?;
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext[start..start + len],
                    aad: &fragment_chunk_aad(
                        cfg,
                        object,
                        version,
                        fragment,
                        disk,
                        &header_bytes,
                        index,
                    )?,
                },
            )
            .map_err(|_| anyhow::anyhow!("fragment chunk encryption failed"))?;
        envelope.extend_from_slice(&ciphertext);
    }
    Ok(envelope)
}

fn unprotect_fragment_generation(
    cfg: &ClusterConfig,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
    envelope: &[u8],
) -> Result<Vec<u8>> {
    if envelope.len() < FRAGMENT_HEADER_BYTES + FRAGMENT_TAG_BYTES {
        bail!("truncated encrypted fragment")
    }
    let header_bytes: [u8; FRAGMENT_HEADER_BYTES] =
        envelope[..FRAGMENT_HEADER_BYTES].try_into().unwrap();
    let header = decode_fragment_header(&header_bytes)?;
    let chunks = fragment_chunk_count(header);
    let expected = FRAGMENT_HEADER_BYTES
        .checked_add(header.plaintext_bytes)
        .and_then(|value| {
            chunks
                .checked_mul(FRAGMENT_TAG_BYTES)
                .and_then(|tags| value.checked_add(tags))
        })
        .context("encrypted fragment length overflow")?;
    if envelope.len() != expected {
        bail!("encrypted fragment length mismatch")
    }
    let key = fragment_at_rest_key(cfg, object, version, fragment, disk)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let mut plaintext = Vec::with_capacity(header.plaintext_bytes);
    let mut offset = FRAGMENT_HEADER_BYTES;
    for index in 0..chunks {
        let plain_len = fragment_chunk_plaintext_len(header, index)?;
        let cipher_len = plain_len + FRAGMENT_TAG_BYTES;
        let nonce = fragment_chunk_nonce(&header.nonce_prefix, index)?;
        let chunk = cipher
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &envelope[offset..offset + cipher_len],
                    aad: &fragment_chunk_aad(
                        cfg,
                        object,
                        version,
                        fragment,
                        disk,
                        &header_bytes,
                        index,
                    )?,
                },
            )
            .map_err(|_| anyhow::anyhow!("fragment chunk authentication failed"))?;
        plaintext.extend_from_slice(&chunk);
        offset += cipher_len;
    }
    Ok(plaintext)
}

async fn write_fragment_at_rest(
    cfg: &ClusterConfig,
    path: &FsPath,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
    plaintext: &[u8],
) -> Result<()> {
    let envelope = protect_fragment_at_rest(cfg, object, version, fragment, disk, plaintext)?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let temporary = path.with_extension("tmp");
    tokio::fs::write(&temporary, envelope).await?;
    let file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&temporary)
        .await?;
    file.sync_all().await?;
    tokio::fs::rename(&temporary, path).await?;
    Ok(())
}

async fn read_fragment_at_rest(
    cfg: &ClusterConfig,
    path: &FsPath,
    object: &str,
    version: u64,
    fragment: u32,
    disk: &str,
) -> Result<Vec<u8>> {
    let envelope = tokio::fs::read(path).await?;
    unprotect_fragment_at_rest(cfg, object, version, fragment, disk, &envelope)
}

/// Authenticate each intersecting encrypted chunk before copying bytes to the result.
/// The generation header selects the key for fragments written before rotation.
async fn read_fragment_range_at_rest(
    fragment_ref: FragmentAtRestRef<'_>,
    range_start: usize,
    range_len: usize,
) -> Result<Vec<u8>> {
    let FragmentAtRestRef {
        cfg,
        path,
        object,
        version,
        fragment,
        disk,
    } = fragment_ref;
    let mut file = tokio::fs::File::open(path).await?;
    let (selected, envelope_offset, raw_header) = read_generation_header(&mut file, cfg).await?;
    let cfg = &selected;
    let header = decode_fragment_header(&raw_header)?;
    let range_end = range_start
        .checked_add(range_len)
        .context("fragment range overflow")?;
    if range_end > header.plaintext_bytes {
        bail!("fragment plaintext range out of bounds")
    }
    let chunks = fragment_chunk_count(header);
    let expected_file_len = (envelope_offset + FRAGMENT_HEADER_BYTES)
        .checked_add(header.plaintext_bytes)
        .and_then(|value| {
            chunks
                .checked_mul(FRAGMENT_TAG_BYTES)
                .and_then(|tags| value.checked_add(tags))
        })
        .context("encrypted fragment length overflow")?;
    if file.metadata().await?.len() != expected_file_len as u64 {
        bail!("encrypted fragment length mismatch")
    }

    let key = fragment_at_rest_key(cfg, object, version, fragment, disk)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let first_chunk =
        range_start.min(header.plaintext_bytes.saturating_sub(1)) / header.chunk_bytes;
    let last_chunk = range_end.saturating_sub(1) / header.chunk_bytes;
    let mut out = Vec::with_capacity(range_len);

    for index in first_chunk..=last_chunk {
        let plain_len = fragment_chunk_plaintext_len(header, index)?;
        let cipher_offset = envelope_offset
            + FRAGMENT_HEADER_BYTES
            + index
                .checked_mul(header.chunk_bytes + FRAGMENT_TAG_BYTES)
                .context("encrypted fragment offset overflow")?;
        file.seek(std::io::SeekFrom::Start(cipher_offset as u64))
            .await?;
        let mut ciphertext = vec![0u8; plain_len + FRAGMENT_TAG_BYTES];
        file.read_exact(&mut ciphertext).await?;
        let nonce = fragment_chunk_nonce(&header.nonce_prefix, index)?;
        let plaintext = cipher
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: &fragment_chunk_aad(
                        cfg,
                        object,
                        version,
                        fragment,
                        disk,
                        &raw_header,
                        index,
                    )?,
                },
            )
            .map_err(|_| anyhow::anyhow!("fragment chunk authentication failed"))?;
        let chunk_start = index * header.chunk_bytes;
        let copy_start = range_start.saturating_sub(chunk_start);
        let copy_end = plaintext.len().min(range_end - chunk_start);
        out.extend_from_slice(&plaintext[copy_start..copy_end]);
    }
    Ok(out)
}

async fn read_subchunks_at_rest(
    fragment_ref: FragmentAtRestRef<'_>,
    alpha: usize,
    indices: &[usize],
) -> Result<Vec<u8>> {
    if alpha == 0 || indices.is_empty() {
        bail!("subchunk request requires alpha>0 and at least one index")
    }
    let mut file = tokio::fs::File::open(fragment_ref.path).await?;
    let (_, _, raw_header) = read_generation_header(&mut file, fragment_ref.cfg).await?;
    let header = decode_fragment_header(&raw_header)?;
    if header.plaintext_bytes == 0 || !header.plaintext_bytes.is_multiple_of(alpha) {
        bail!(
            "fragment length {} is not divisible by alpha={alpha}",
            header.plaintext_bytes
        )
    }
    drop(file);
    let row_len = header.plaintext_bytes / alpha;
    let mut out = Vec::with_capacity(indices.len() * row_len);
    for &index in indices {
        if index >= alpha {
            bail!("subchunk index {index} out of range for alpha={alpha}")
        }
        out.extend_from_slice(
            &read_fragment_range_at_rest(fragment_ref, index * row_len, row_len).await?,
        );
    }
    Ok(out)
}

// Protected metadata envelopes
fn protect_metadata(cfg: &ClusterConfig, m: &ProtectedObjectMetadata) -> Result<EncryptedMetadata> {
    let root = metadata_key(&key_generation(cfg, cfg.active_key_id)?)?;
    let mut salt = [0u8; 32];
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce);
    // 256-bit symmetric AEAD retains ~128-bit exhaustive-key security against an ideal Grover-capable adversary.
    // A fresh per-object subkey limits key reuse and blast radius; BLAKE3 derives it from the cluster root and random salt.
    let mut material = Vec::with_capacity(64);
    material.extend_from_slice(&root);
    material.extend_from_slice(&salt);
    let key = blake3::derive_key(
        "Kagi distributed storage metadata pq128 subkey v1",
        &material,
    );
    let cipher = XChaCha20Poly1305::new((&key).into());
    let plain = serde_json::to_vec(m)?;
    let salt_b64 = B64.encode(salt);
    let aad = format!("{}:{}", PQ_METADATA_SUITE, salt_b64);
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plain,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| anyhow::anyhow!("metadata encryption failed"))?;
    Ok(EncryptedMetadata {
        key_id: cfg.active_key_id,
        algorithm: PQ_METADATA_SUITE.into(),
        nonce_b64: B64.encode(nonce),
        ciphertext_b64: B64.encode(ct),
        kdf_salt_b64: Some(salt_b64),
    })
}

pub fn unprotect_metadata(
    cfg: &ClusterConfig,
    e: &EncryptedMetadata,
) -> Result<ProtectedObjectMetadata> {
    let root = metadata_key(&key_generation(cfg, e.key_id)?)?;
    let nonce = B64.decode(&e.nonce_b64)?;
    let ct = B64.decode(&e.ciphertext_b64)?;
    if nonce.len() != 24 {
        bail!("invalid metadata nonce")
    };
    if e.algorithm == PQ_METADATA_SUITE {
        let salt = B64.decode(
            e.kdf_salt_b64
                .as_ref()
                .context("missing PQ metadata KDF salt")?,
        )?;
        if salt.len() != 32 {
            bail!("invalid PQ metadata KDF salt")
        };
        let mut material = Vec::with_capacity(64);
        material.extend_from_slice(&root);
        material.extend_from_slice(&salt);
        let key = blake3::derive_key(
            "Kagi distributed storage metadata pq128 subkey v1",
            &material,
        );
        let cipher = XChaCha20Poly1305::new((&key).into());
        // The suite and salt are bound as associated data. Object identity is
        // authenticated inside the ciphertext, not supplied in the AAD; callers
        // reading an object must compare the decoded identity with its manifest.
        let aad = format!("{}:{}", PQ_METADATA_SUITE, e.kdf_salt_b64.as_ref().unwrap());
        // Compatibility with v15 writer AAD is handled below by using envelope AAD for new writes.
        let pt = cipher
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ct,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow::anyhow!("metadata authentication failed"))?;
        return Ok(serde_json::from_slice(&pt)?);
    }
    // v14 and earlier envelope compatibility.
    let cipher = XChaCha20Poly1305::new((&root).into());
    let pt = cipher
        .decrypt(XNonce::from_slice(&nonce), ct.as_ref())
        .map_err(|_| anyhow::anyhow!("metadata authentication failed"))?;
    Ok(serde_json::from_slice(&pt)?)
}

// Authenticated fragment transport
#[cfg(feature = "quic")]
async fn quic_request(
    st: &ClusterState,
    peer: &PeerHost,
    method: &str,
    path: &str,
    body: &[u8],
    extra_headers: &[(&str, String)],
) -> Result<Option<Vec<u8>>> {
    if !st.cfg.transport.prefer_quic {
        return Ok(None);
    }
    let (Some(client), Some(endpoint)) = (st.quic.as_ref(), peer.quic_endpoint.as_deref()) else {
        return Ok(None);
    };
    let Ok(address) = endpoint.parse::<std::net::SocketAddr>() else {
        return Ok(None);
    };
    let id = st.pq_identity.as_ref().context("PQ identity required")?;
    let auth = crate::pq::signed_headers(id, method, path, body)?;
    let mut headers = BTreeMap::new();
    for (name, value) in auth {
        headers.insert(name.to_string(), value);
    }
    if let Some(join_key) = st.join_key_b64.as_ref() {
        headers.insert("x-kagi-join-key".into(), join_key.clone());
    }
    for (name, value) in extra_headers {
        headers.insert((*name).to_string(), value.clone());
    }

    let meta = crate::quic_transport::RequestMeta {
        method: method.into(),
        path: path.into(),
        headers,
    };
    let server_name = peer.quic_server_name.as_deref().unwrap_or(&peer.id);
    match client.request(address, server_name, meta, body).await {
        Ok(response) => Ok(Some(response.ensure_success()?)),
        // QUIC is an acceleration path. A transport/connectivity failure falls back to
        // HTTPS; an authenticated peer application error above does not.
        Err(_) => Ok(None),
    }
}

#[cfg(feature = "quic")]
fn manifest_fragment_bytes(manifest: &ObjectManifest, fragment: u32) -> u64 {
    normalize_chunks(manifest)
        .iter()
        .find(|chunk| chunk.chunk == fragment)
        .map(|chunk| chunk.bytes)
        .unwrap_or(0)
}

async fn rpc_store(
    st: &ClusterState,
    loc: &FragmentLocation,
    h: &FragmentHeader,
    data: &[u8],
) -> Result<()> {
    if loc.host == st.local_host {
        validate_local_fragment_disk(st, &loc.disk).await?;
        let p = fragment_path(&st.root, &loc.disk, &h.object_id, h.version, h.fragment);
        write_fragment_at_rest(
            &st.cfg,
            &p,
            &h.object_id,
            h.version,
            h.fragment,
            &loc.disk,
            data,
        )
        .await?;
        return Ok(());
    }
    let peer = st
        .cfg
        .hosts
        .iter()
        .find(|x| x.id == loc.host)
        .context("peer missing")?;
    let path = format!(
        "/internal/v1/fragment/{}/{}/{}/{}",
        h.object_id, h.version, h.fragment, loc.disk
    );
    #[cfg(feature = "quic")]
    if data.len() >= st.cfg.transport.quic_min_bytes {
        let extra = [
            ("x-kagi-cluster", h.cluster.clone()),
            ("x-kagi-checksum", h.checksum.clone()),
            ("x-kagi-position", h.key_position.to_string()),
        ];
        if quic_request(st, peer, "PUT", &path, data, &extra)
            .await?
            .is_some()
        {
            return Ok(());
        }
    }
    let url = format!(
        "{}/internal/v1/fragment/{}/{}/{}/{}",
        peer.endpoint.trim_end_matches('/'),
        h.object_id,
        h.version,
        h.fragment,
        loc.disk
    );
    let id = st.pq_identity.as_ref().context("PQ identity required")?;
    let auth = crate::pq::signed_headers(id, "PUT", &path, data)?;
    let b = st
        .client
        .put(url)
        .header("x-kagi-cluster", &h.cluster)
        .header("x-kagi-checksum", &h.checksum)
        .header("x-kagi-position", h.key_position.to_string())
        .body(data.to_vec());
    let r = crate::pq::apply_headers(b, auth).send().await?;
    if !r.status().is_success() {
        bail!("peer {} returned {}", peer.id, r.status())
    }
    Ok(())
}

/// When a physical device is declared, do not acknowledge a write into the
/// backing directory after that device is unmounted.
async fn validate_local_fragment_disk(st: &ClusterState, disk_id: &str) -> Result<()> {
    if st.cfg.placement_plan.is_none() {
        return Ok(());
    }
    let disk = st
        .cfg
        .hosts
        .iter()
        .find(|host| host.id == st.local_host)
        .and_then(|host| host.disks.iter().find(|disk| disk.id == disk_id))
        .with_context(|| format!("disk {disk_id} is not configured on {}", st.local_host))?;
    let Some(device) = &disk.device_path else {
        return Ok(());
    };

    let mount = st.root.join("disks").join(disk_id);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};

        let device_metadata = tokio::fs::metadata(device)
            .await
            .with_context(|| format!("configured disk device {device} is unavailable"))?;
        let mount_metadata = tokio::fs::metadata(&mount)
            .await
            .with_context(|| format!("configured disk mount {} is unavailable", mount.display()))?;
        anyhow::ensure!(
            device_metadata.file_type().is_block_device()
                && mount_metadata.is_dir()
                && device_metadata.rdev() == mount_metadata.dev(),
            "configured device {device} is not mounted at {}",
            mount.display()
        );
        if disk.serial_number.is_some() || disk.wwn.is_some() {
            let disk = disk.clone();
            let usable = tokio::task::spawn_blocking(move || {
                crate::storage::probe(
                    disk.device_path.as_deref(),
                    &disk.storage_kind,
                    disk.serial_number.as_deref(),
                    disk.wwn.as_deref(),
                )
                .ok
            })
            .await?;
            anyhow::ensure!(
                usable,
                "configured device {device} failed its storage identity check"
            );
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    bail!(
        "cannot verify configured device {device} is mounted at {} on this platform",
        mount.display()
    )
}

async fn rpc_get(st: &ClusterState, loc: &FragmentLocation, m: &ObjectManifest) -> Result<Vec<u8>> {
    if loc.host == st.local_host {
        let path = fragment_path(&st.root, &loc.disk, &m.object_id, m.version, loc.fragment);
        return read_fragment_at_rest(
            &st.cfg,
            &path,
            &m.object_id,
            m.version,
            loc.fragment,
            &loc.disk,
        )
        .await;
    }
    let peer = st
        .cfg
        .hosts
        .iter()
        .find(|x| x.id == loc.host)
        .context("peer missing")?;
    let path = format!(
        "/internal/v1/fragment/{}/{}/{}/{}",
        m.object_id, m.version, loc.fragment, loc.disk
    );
    #[cfg(feature = "quic")]
    if manifest_fragment_bytes(m, loc.fragment) as usize >= st.cfg.transport.quic_min_bytes {
        if let Some(body) = quic_request(st, peer, "GET", &path, &[], &[]).await? {
            return Ok(body);
        }
    }
    let url = format!(
        "{}/internal/v1/fragment/{}/{}/{}/{}",
        peer.endpoint.trim_end_matches('/'),
        m.object_id,
        m.version,
        loc.fragment,
        loc.disk
    );
    let id = st.pq_identity.as_ref().context("PQ identity required")?;
    let auth = crate::pq::signed_headers(id, "GET", &path, &[])?;
    let r = crate::pq::apply_headers(st.client.get(url), auth)
        .send()
        .await?;
    if !r.status().is_success() {
        bail!("peer read {}", r.status())
    }
    Ok(r.bytes().await?.to_vec())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SubchunkRequest {
    alpha: usize,
    indices: Vec<usize>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProjectionRequest {
    rows: usize,
    coeff_b64: String,
}

/// Read only the CLAY subchunks named by the exact-repair plan. Remote peers
/// receive a signed request and perform positioned reads, so unused subchunks
/// never cross either the disk or network repair path.
async fn rpc_get_subchunks(
    st: &ClusterState,
    loc: &FragmentLocation,
    m: &ObjectManifest,
    alpha: usize,
    indices: &[usize],
) -> Result<Vec<u8>> {
    if loc.host == st.local_host {
        let path = fragment_path(&st.root, &loc.disk, &m.object_id, m.version, loc.fragment);
        return read_subchunks_at_rest(
            FragmentAtRestRef {
                cfg: &st.cfg,
                path: &path,
                object: &m.object_id,
                version: m.version,
                fragment: loc.fragment,
                disk: &loc.disk,
            },
            alpha,
            indices,
        )
        .await;
    }
    let peer = st
        .cfg
        .hosts
        .iter()
        .find(|x| x.id == loc.host)
        .context("peer missing")?;
    let path = format!(
        "/internal/v1/fragment/{}/{}/{}/{}/subchunks",
        m.object_id, m.version, loc.fragment, loc.disk
    );
    let url = format!("{}{}", peer.endpoint.trim_end_matches('/'), path);
    let body = serde_json::to_vec(&SubchunkRequest {
        alpha,
        indices: indices.to_vec(),
    })?;
    #[cfg(feature = "quic")]
    if let Some(output) = quic_request(st, peer, "POST", &path, &body, &[]).await? {
        return Ok(output);
    }
    let id = st.pq_identity.as_ref().context("PQ identity required")?;
    let auth = crate::pq::signed_headers(id, "POST", &path, &body)?;
    let req = st
        .client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body);
    let r = crate::pq::apply_headers(req, auth).send().await?;
    if !r.status().is_success() {
        bail!("peer CLAY subchunk read {}", r.status())
    }
    Ok(r.bytes().await?.to_vec())
}
/// Ask an MSR helper to compute its repair projection locally. With CUDA
/// enabled the helper's GF matrix projection is dispatched through the same
/// GPU engine used for encoding, so only beta rows traverse the network.
async fn rpc_project(
    st: &ClusterState,
    loc: &FragmentLocation,
    m: &ObjectManifest,
    rows: usize,
    coeff: &[u8],
) -> Result<Vec<u8>> {
    if rows == 0 || coeff.is_empty() || !coeff.len().is_multiple_of(rows) {
        bail!("invalid projection matrix")
    }
    if loc.host == st.local_host {
        let path = fragment_path(&st.root, &loc.disk, &m.object_id, m.version, loc.fragment);
        let v = read_fragment_at_rest(
            &st.cfg,
            &path,
            &m.object_id,
            m.version,
            loc.fragment,
            &loc.disk,
        )
        .await?;
        if !v.len().is_multiple_of(rows) {
            bail!("fragment length is not divisible by projection rows")
        }
        return st
            .erasure
            .linear_transform(&v, rows, coeff, coeff.len() / rows, v.len() / rows)
            .await;
    }
    let peer = st
        .cfg
        .hosts
        .iter()
        .find(|x| x.id == loc.host)
        .context("peer missing")?;
    let path = format!(
        "/internal/v1/fragment/{}/{}/{}/{}/project",
        m.object_id, m.version, loc.fragment, loc.disk
    );
    let url = format!("{}{}", peer.endpoint.trim_end_matches('/'), path);
    let body = serde_json::to_vec(&ProjectionRequest {
        rows,
        coeff_b64: B64.encode(coeff),
    })?;
    #[cfg(feature = "quic")]
    if let Some(output) = quic_request(st, peer, "POST", &path, &body, &[]).await? {
        return Ok(output);
    }
    let id = st.pq_identity.as_ref().context("PQ identity required")?;
    let auth = crate::pq::signed_headers(id, "POST", &path, &body)?;
    let req = st
        .client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body);
    let r = crate::pq::apply_headers(req, auth).send().await?;
    if !r.status().is_success() {
        bail!("peer MSR projection {}", r.status())
    }
    Ok(r.bytes().await?.to_vec())
}

// Object create/read/repair/scrub operations
pub async fn put_object(st: &ClusterState, key: &str, data: &[u8]) -> Result<ObjectManifest> {
    put_object_inner(st, key, data, None, WormPolicy::default(), None).await
}

pub async fn put_filesystem_object(
    st: &ClusterState,
    key: &str,
    data: &[u8],
    health: Option<&HealthMap>,
    worm: WormPolicy,
    fs: FsMetadata,
) -> Result<ObjectManifest> {
    put_object_inner(st, key, data, health, worm, Some(fs)).await
}

/// Stage fragments, enforce the data-write quorum, and build a manifest containing
/// only the replicas that acknowledged the write. Cluster API callers commit the
/// authoritative namespace entry through Raft separately.
async fn put_object_inner(
    st: &ClusterState,
    key: &str,
    data: &[u8],
    health: Option<&HealthMap>,
    worm: WormPolicy,
    fs: Option<FsMetadata>,
) -> Result<ObjectManifest> {
    // Hash the namespace key independently of its version. Overwrites keep the
    // same placement origin while allocating a distinct immutable object ID.
    let key_position = hash64(&[st.cfg.id.as_bytes(), b"\0", key.as_bytes()]);
    let version = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
    let object_version_id = object_id(&st.cfg.id, key, version);
    let checksum = blake3::hash(data).to_hex().to_string();
    let plan = st.cfg.placement_plan.as_ref();
    let planned = plan
        .map(|plan| planned_object_placement(plan, key_position))
        .transpose()?;
    // A validated plan is a protection contract, not a placement hint. Do not
    // silently substitute a different failure-domain geometry on a degraded write.
    if let Some(planned) = &planned {
        for target in planned.locations.iter().flatten() {
            if !planned_target_usable(st, target, health).await {
                bail!(
                    "planned fragment destination {}/{} is unavailable",
                    target.host,
                    target.disk
                );
            }
        }
    }
    let (encoded, replication) = match plan.map(|plan| &plan.protection) {
        Some(ProtectionLayout::Replication { copies }) => (None, *copies),
        Some(protection) => {
            let layout =
                planned_erasure_layout(protection).context("expected an erasure layout")?;
            (Some(st.erasure.encode_layout(data, &layout).await?), 0)
        }
        None => {
            let encoded = if let Some(cfg) = &st.cfg.erasure {
                Some(
                    st.erasure
                        .encode(data, cfg.data_shards, cfg.parity_shards)
                        .await?,
                )
            } else {
                None
            };
            (encoded, st.cfg.replication)
        }
    };
    let erasure_coded = encoded.is_some();
    let (payloads, data_shards, parity_shards, scheme, repair_helpers, sub_chunk_no) =
        if let Some(e) = encoded {
            (
                e.shards,
                e.data_shards as usize,
                e.parity_shards as usize,
                e.scheme,
                e.repair_helpers,
                e.sub_chunk_no,
            )
        } else {
            (
                (0..replication).map(|_| data.to_vec()).collect(),
                1,
                0,
                ErasureScheme::ReedSolomon,
                None,
                0,
            )
        };
    let desired = if let Some(planned) = &planned {
        anyhow::ensure!(
            planned.locations.len() == payloads.len(),
            "placement and codec disagree on fragment count"
        );
        planned.locations.clone()
    } else {
        placement_health(
            &st.cfg,
            key_position,
            payloads.len(),
            st.cfg.chunk_replicas.max(1),
            health,
        )
        .await?
    };
    // Count logical chunks, not physical replica acknowledgments. A planned
    // write must record every target; legacy LRC also requires its whole stripe
    // because an arbitrary subset of k LRC fragments need not be full rank.
    let required = if planned.is_some() || scheme == ErasureScheme::Lrc {
        payloads.len()
    } else if erasure_coded {
        data_shards
    } else {
        st.cfg.write_quorum
    };
    let mut chunks = Vec::new();
    let mut stored_locations = Vec::new();
    let mut successful_chunks = 0;
    for (i, payload) in payloads.iter().enumerate() {
        let fragment_checksum = blake3::hash(payload).to_hex().to_string();
        let mut replicas = Vec::new();
        for loc in &desired[i] {
            let hdr = FragmentHeader {
                cluster: st.cfg.id.clone(),
                object_id: object_version_id.clone(),
                version,
                fragment: i as u32,
                total_fragments: payloads.len() as u32,
                key_position: loc.position.unwrap_or(key_position),
                checksum: fragment_checksum.clone(),
                bytes: payload.len() as u64,
            };
            match rpc_store(st, loc, &hdr, payload).await {
                Ok(()) => {
                    replicas.push(FragmentReplica {
                        host: loc.host.clone(),
                        disk: loc.disk.clone(),
                        checksum: Some(fragment_checksum.clone()),
                    });
                    let mut stored = loc.clone();
                    stored.checksum = Some(fragment_checksum.clone());
                    stored_locations.push(stored);
                }
                Err(error) if planned.is_some() => {
                    // The failed RPC may have stored bytes before losing its reply.
                    // Include its destination in the best-effort cleanup.
                    discard_uncommitted_fragments(
                        st,
                        &stored_locations,
                        &object_version_id,
                        version,
                    )
                    .await;
                    let _ = rpc_delete_replica(st, loc, &object_version_id, version).await;
                    return Err(error).with_context(|| {
                        format!("store planned fragment {i} at {}/{}", loc.host, loc.disk)
                    });
                }
                Err(_) => {}
            }
        }
        if !replicas.is_empty() {
            successful_chunks += 1
        }
        chunks.push(ChunkMetadata {
            chunk: i as u32,
            bytes: payload.len() as u64,
            checksum: fragment_checksum,
            replicas,
        });
    }
    if successful_chunks < required {
        bail!("write quorum not reached: {successful_chunks}/{required}")
    }
    // Protect the exact geometry that was stored, including fragment checksums,
    // locations and retention metadata, before publishing a manifest.
    let protected = protect_metadata(
        &st.cfg,
        &ProtectedObjectMetadata {
            object_id: object_version_id.clone(),
            version,
            bytes: data.len() as u64,
            checksum: checksum.clone(),
            data_shards: if erasure_coded { data_shards as u16 } else { 0 },
            parity_shards: parity_shards as u16,
            erasure_scheme: scheme,
            repair_helpers,
            sub_chunk_no,
            chunks: chunks.clone(),
            planned_placement: planned.clone(),
            worm: worm.clone(),
            fs: fs.clone(),
        },
    );
    let protected = match protected {
        Ok(protected) => protected,
        Err(error) => {
            if planned.is_some() {
                discard_uncommitted_fragments(st, &stored_locations, &object_version_id, version)
                    .await;
            }
            return Err(error);
        }
    };
    let manifest = ObjectManifest {
        key: key.into(),
        object_id: object_version_id,
        version,
        bytes: data.len() as u64,
        checksum,
        worm,
        fs,
        data_shards: if erasure_coded { data_shards as u16 } else { 0 },
        parity_shards: parity_shards as u16,
        erasure_scheme: scheme,
        repair_helpers,
        sub_chunk_no,
        fragments: stored_locations,
        chunks,
        planned_placement: planned,
        protected_metadata: Some(protected),
        committed_at_unix_ms: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    };
    if let Err(error) = persist_manifest(&st.root, key, &manifest).await {
        if manifest.planned_placement.is_some() {
            discard_uncommitted_fragments(st, &manifest.fragments, &manifest.object_id, version)
                .await;
        }
        return Err(error);
    }
    // This is a local manifest/cache update. Cluster-facing callers still have
    // to commit the authoritative metadata through Raft before acknowledging
    // the object mutation to the client.
    st.manifests
        .write()
        .await
        .insert(key.into(), manifest.clone());
    Ok(manifest)
}

async fn persist_manifest(root: &FsPath, key: &str, manifest: &ObjectManifest) -> Result<()> {
    let path = manifest_path(root, key);
    tokio::fs::create_dir_all(path.parent().unwrap()).await?;
    let contents = serde_json::to_vec_pretty(manifest)?;
    // Publish only a complete serialization via rename. This protects readers
    // against partial JSON, not against loss of unflushed data after power loss.
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = async {
        tokio::fs::write(&temp, contents).await?;
        tokio::fs::rename(&temp, &path).await
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    result?;
    Ok(())
}

/// Read older manifests with a flat fragment list through the current chunk/replica model.
pub fn normalize_chunks(m: &ObjectManifest) -> Vec<ChunkMetadata> {
    if !m.chunks.is_empty() {
        return m.chunks.clone();
    }
    let mut x: BTreeMap<u32, ChunkMetadata> = BTreeMap::new();
    for f in &m.fragments {
        let e = x.entry(f.fragment).or_insert(ChunkMetadata {
            chunk: f.fragment,
            bytes: 0,
            checksum: f.checksum.clone().unwrap_or_default(),
            replicas: Vec::new(),
        });
        e.replicas.push(FragmentReplica {
            host: f.host.clone(),
            disk: f.disk.clone(),
            checksum: f.checksum.clone(),
        });
    }
    x.into_values().collect()
}

pub async fn get_object(st: &ClusterState, key: &str) -> Result<Vec<u8>> {
    let m = if let Some(x) = st.manifests.read().await.get(key).cloned() {
        x
    } else {
        serde_json::from_slice(&tokio::fs::read(manifest_path(&st.root, key)).await?)?
    };
    read_manifest_object(st, &m).await
}

async fn read_manifest_object(st: &ClusterState, m: &ObjectManifest) -> Result<Vec<u8>> {
    // Validate the protected version identity before trusting the manifest.
    // Envelope authentication alone does not prove it belongs to this version.
    if let Some(env) = &m.protected_metadata {
        let protected = unprotect_metadata(&st.cfg, env)?;
        if protected.object_id != m.object_id
            || protected.version != m.version
            || protected.bytes != m.bytes
            || protected.checksum != m.checksum
            || protected.planned_placement != m.planned_placement
        {
            bail!("protected object metadata does not match manifest identity")
        }
    }
    let chunks = normalize_chunks(m);
    if m.data_shards == 0 {
        // Replication stores complete objects; a single copy is usable only
        // when its plaintext matches the original object checksum.
        for c in &chunks {
            for r in &c.replicas {
                let loc = FragmentLocation {
                    fragment: c.chunk,
                    host: r.host.clone(),
                    disk: r.disk.clone(),
                    checksum: r.checksum.clone(),
                    position: None,
                };
                if let Ok(v) = rpc_get(st, &loc, m).await {
                    if blake3::hash(&v).to_hex().to_string() == m.checksum {
                        return Ok(v);
                    }
                }
            }
        }
        bail!("no readable checksum-valid replica")
    }
    let k = m.data_shards as usize;
    let p = m.parity_shards as usize;
    // A missing or corrupt replica remains an erasure, never a zero-filled
    // shard. Multiple replicas of one chunk contribute a single codec input.
    let mut shards = vec![None; k + p];
    for c in &chunks {
        for r in &c.replicas {
            let loc = FragmentLocation {
                fragment: c.chunk,
                host: r.host.clone(),
                disk: r.disk.clone(),
                checksum: r.checksum.clone(),
                position: None,
            };
            if let Ok(v) = rpc_get(st, &loc, m).await {
                if blake3::hash(&v).to_hex().to_string() == c.checksum {
                    shards[c.chunk as usize] = Some(v);
                    break;
                }
            }
        }
    }
    if shards.iter().filter(|x| x.is_some()).count() < k {
        bail!("insufficient EC shards for reconstruction")
    };
    let layout = ErasureLayout {
        scheme: m.erasure_scheme,
        data_shards: k,
        parity_shards: p,
        repair_helpers: m.repair_helpers.map(|x| x as usize),
    };
    let out = st
        .erasure
        .reconstruct_layout(&mut shards, m.bytes, &layout)
        .await?;
    if blake3::hash(&out).to_hex().to_string() != m.checksum {
        bail!("reconstructed object checksum mismatch")
    }
    Ok(out)
}

pub async fn get_object_version(st: &ClusterState, m: &ObjectManifest) -> Result<Vec<u8>> {
    read_manifest_object(st, m).await
}

pub async fn repair_object(st: &ClusterState, key: &str) -> Result<ObjectManifest> {
    repair_object_inner(st, key, None).await
}

pub async fn repair_object_with_health(
    st: &ClusterState,
    key: &str,
    health: &HealthMap,
) -> Result<ObjectManifest> {
    repair_object_inner(st, key, Some(health)).await
}
/// Return whether a recorded replica is eligible to participate in repair.
/// When no health map is supplied all recorded replicas are candidates; actual
/// I/O errors are still handled by trying another replica of the same chunk.
async fn replica_usable(
    st: &ClusterState,
    r: &FragmentReplica,
    health: Option<&HealthMap>,
) -> bool {
    let Some(hm) = health else { return true };
    let Some(host) = st.cfg.hosts.iter().find(|h| h.id == r.host) else {
        return false;
    };
    hm.usable(host, &r.disk).await
}

async fn planned_target_usable(
    st: &ClusterState,
    target: &FragmentLocation,
    health: Option<&HealthMap>,
) -> bool {
    let Some(host) = st.cfg.hosts.iter().find(|host| host.id == target.host) else {
        return false;
    };
    if !host.disks.iter().any(|disk| disk.id == target.disk) {
        return false;
    }
    match health {
        Some(health) => health.usable(host, &target.disk).await,
        None => true,
    }
}
/// Repair must verify the immutable replica, not infer presence from disk health.
async fn replica_valid(
    st: &ClusterState,
    m: &ObjectManifest,
    c: &ChunkMetadata,
    r: &FragmentReplica,
    health: Option<&HealthMap>,
) -> bool {
    if !replica_usable(st, r, health).await {
        return false;
    }
    let loc = FragmentLocation {
        fragment: c.chunk,
        host: r.host.clone(),
        disk: r.disk.clone(),
        checksum: r.checksum.clone(),
        position: None,
    };
    rpc_get(st, &loc, m)
        .await
        .map(|data| blake3::hash(&data).to_hex().as_str() == c.checksum)
        .unwrap_or(false)
}

/// Try each eligible replica until one matches the manifest's immutable chunk checksum.
async fn read_valid_chunk(
    st: &ClusterState,
    m: &ObjectManifest,
    c: &ChunkMetadata,
    health: Option<&HealthMap>,
) -> Result<Vec<u8>> {
    for r in &c.replicas {
        if !replica_usable(st, r, health).await {
            continue;
        }
        let loc = FragmentLocation {
            fragment: c.chunk,
            host: r.host.clone(),
            disk: r.disk.clone(),
            checksum: r.checksum.clone(),
            position: None,
        };
        if let Ok(v) = rpc_get(st, &loc, m).await {
            if blake3::hash(&v).to_hex().to_string() == c.checksum {
                return Ok(v);
            }
        }
    }
    bail!("no checksum-valid replica for chunk {}", c.chunk)
}
/// Attempt a bandwidth-optimal single-chunk exact repair.  The codec produces
/// the helper request plan; the data plane executes those requests against one
/// healthy replica of each helper chunk and validates the recovered immutable
/// chunk against the manifest checksum before it can be used.
async fn try_exact_repair(
    st: &ClusterState,
    m: &ObjectManifest,
    health: Option<&HealthMap>,
) -> Result<Option<(usize, Vec<u8>)>> {
    if m.data_shards == 0
        || !matches!(
            m.erasure_scheme,
            ErasureScheme::Msr | ErasureScheme::Clay | ErasureScheme::Lrc
        )
    {
        return Ok(None);
    }
    let n = m.data_shards as usize + m.parity_shards as usize;
    let chunks = normalize_chunks(m);
    if chunks.len() != n {
        return Ok(None);
    }
    let mut available = Vec::new();
    let mut missing = Vec::new();
    for i in 0..n {
        let Some(c) = chunks.iter().find(|c| c.chunk as usize == i) else {
            return Ok(None);
        };
        let mut any = false;
        for r in &c.replicas {
            if replica_valid(st, m, c, r, health).await {
                any = true;
                break;
            }
        }
        if any {
            available.push(i)
        } else {
            missing.push(i)
        }
    }
    if missing.len() != 1 {
        return Ok(None);
    }
    let lost = missing[0];
    let c = chunks
        .iter()
        .find(|c| c.chunk as usize == lost)
        .context("lost chunk metadata missing")?;
    let chunk_len = c.bytes as usize;
    if chunk_len == 0 || c.checksum.is_empty() {
        return Ok(None);
    }
    let layout = ErasureLayout {
        scheme: m.erasure_scheme,
        data_shards: m.data_shards as usize,
        parity_shards: m.parity_shards as usize,
        repair_helpers: m.repair_helpers.map(|x| x as usize),
    };
    let Some(plan) = st
        .erasure
        .exact_repair_plan(&available, lost, chunk_len, &layout)?
    else {
        return Ok(None);
    };
    let mut helper_payloads = Vec::with_capacity(plan.fetches.len());
    for fetch in &plan.fetches {
        let helper = chunks
            .iter()
            .find(|c| c.chunk as usize == fetch.shard())
            .context("repair helper metadata missing")?;
        let mut result = None;
        for r in &helper.replicas {
            if !replica_usable(st, r, health).await {
                continue;
            }
            let loc = FragmentLocation {
                fragment: helper.chunk,
                host: r.host.clone(),
                disk: r.disk.clone(),
                checksum: r.checksum.clone(),
                position: None,
            };
            let got = match fetch {
                RepairFetch::SubChunks { alpha, indices, .. } => {
                    rpc_get_subchunks(st, &loc, m, *alpha, indices).await
                }
                RepairFetch::Projection { rows, coeff, .. } => {
                    rpc_project(st, &loc, m, *rows, coeff).await
                }
            };
            if let Ok(v) = got {
                result = Some(v);
                break;
            }
        }
        helper_payloads.push(result.with_context(|| {
            format!(
                "all replicas failed for exact-repair helper chunk {}",
                fetch.shard()
            )
        })?);
    }
    let repaired = st
        .erasure
        .apply_exact_repair(&plan, &helper_payloads)
        .await?;
    if blake3::hash(&repaired).to_hex().to_string() != c.checksum {
        bail!("exact repair checksum mismatch for chunk {lost}")
    }
    Ok(Some((lost, repaired)))
}
/// Rebuild placement without gratuitously decoding and re-encoding every EC
/// object. Existing healthy chunks are copied as encoded chunks; a single lost
/// CLAY/MSR chunk takes the exact-repair path. Multiple losses fall back to
/// full object reconstruction so normal MDS erasure tolerance remains intact.
async fn repair_object_inner(
    st: &ClusterState,
    key: &str,
    health: Option<&HealthMap>,
) -> Result<ObjectManifest> {
    let mut old = st
        .manifests
        .read()
        .await
        .get(key)
        .cloned()
        .context("manifest unavailable")?;
    let pos = hash64(&[st.cfg.id.as_bytes(), b"\0", key.as_bytes()]);
    let old_chunks = normalize_chunks(&old);
    let layout = (old.data_shards > 0).then(|| ErasureLayout {
        scheme: old.erasure_scheme,
        data_shards: old.data_shards as usize,
        parity_shards: old.parity_shards as usize,
        repair_helpers: old.repair_helpers.map(usize::from),
    });
    let total = if let Some(planned) = &old.planned_placement {
        planned.locations.len()
    } else if old.data_shards > 0 {
        old.data_shards as usize + old.parity_shards as usize
    } else if st.cfg.placement_plan.is_some() {
        old_chunks
            .iter()
            .map(|chunk| chunk.chunk as usize + 1)
            .max()
            .unwrap_or(0)
    } else {
        st.cfg.replication
    };
    let planned = if let Some(previous) = &old.planned_placement {
        let protected = old
            .protected_metadata
            .as_ref()
            .context("planned placement has no protected metadata")?;
        anyhow::ensure!(
            unprotect_metadata(&st.cfg, protected)?
                .planned_placement
                .as_ref()
                == Some(previous),
            "planned placement does not match protected metadata"
        );
        if let Some(plan) = st.cfg.placement_plan.as_ref().filter(|plan| {
            plan.protection.fragments() == total
                && planned_erasure_layout(&plan.protection) == layout
        }) {
            Some(planned_object_placement(plan, previous.position)?)
        } else {
            Some(previous.clone())
        }
    } else {
        None
    };
    let desired = if let Some(planned) = &planned {
        planned.locations.clone()
    } else {
        let replicas = if st.cfg.placement_plan.is_some() {
            // Plan-derived settings apply to new versions. Preserve the
            // observed replication level of a pre-plan object version.
            old_chunks
                .iter()
                .map(|chunk| chunk.replicas.len())
                .max()
                .unwrap_or(1)
        } else {
            st.cfg.chunk_replicas
        };
        placement_health(&st.cfg, pos, total, replicas.max(1), health).await?
    };
    let exact = try_exact_repair(st, &old, health).await.ok().flatten();
    let mut payload_cache: Vec<Option<Vec<u8>>> = vec![None; total];
    if let Some((lost, payload)) = exact {
        payload_cache[lost] = Some(payload)
    }
    // If more than one logical EC chunk is unavailable, or the codec has no exact
    // repair plan, reconstruct once and re-encode as the conservative fallback.
    if old.data_shards > 0 {
        let mut unavailable = 0usize;
        for i in 0..total {
            let Some(c) = old_chunks.iter().find(|c| c.chunk as usize == i) else {
                unavailable += 1;
                continue;
            };
            let mut any = false;
            for r in &c.replicas {
                if replica_valid(st, &old, c, r, health).await {
                    any = true;
                    break;
                }
            }
            if !any {
                unavailable += 1
            }
        }
        if unavailable > 0 && payload_cache.iter().all(|x| x.is_none()) {
            let data = get_object(st, key).await?;
            payload_cache = st
                .erasure
                .encode_layout(&data, &layout.expect("encoded object has a layout"))
                .await?
                .shards
                .into_iter()
                .map(Some)
                .collect();
        }
    } else {
        let data = get_object(st, key).await?;
        payload_cache = (0..total).map(|_| Some(data.clone())).collect();
    }
    let mut chunks = Vec::with_capacity(total);
    let mut flat = Vec::new();
    for i in 0..total {
        let oldc = old_chunks.iter().find(|c| c.chunk as usize == i).cloned();
        let mut checksum = oldc
            .as_ref()
            .map(|c| c.checksum.clone())
            .unwrap_or_default();
        let mut bytes = oldc.as_ref().map(|c| c.bytes).unwrap_or(0);
        let mut replicas = Vec::new();
        for target in &desired[i] {
            if planned.is_some() && !planned_target_usable(st, target, health).await {
                continue;
            }
            let existing = oldc.as_ref().and_then(|c| {
                c.replicas
                    .iter()
                    .find(|r| r.host == target.host && r.disk == target.disk)
            });
            let keep = if let Some(r) = existing {
                replica_valid(st, &old, oldc.as_ref().unwrap(), r, health).await
            } else {
                false
            };
            let ok = if keep {
                true
            } else {
                if payload_cache[i].is_none() {
                    let c = oldc
                        .as_ref()
                        .with_context(|| format!("chunk {i} metadata unavailable for rebalance"))?;
                    payload_cache[i] = Some(read_valid_chunk(st, &old, c, health).await?);
                }
                let payload = payload_cache[i].as_ref().unwrap();
                if checksum.is_empty() {
                    checksum = blake3::hash(payload).to_hex().to_string()
                }
                bytes = payload.len() as u64;
                let hdr = FragmentHeader {
                    cluster: st.cfg.id.clone(),
                    object_id: old.object_id.clone(),
                    version: old.version,
                    fragment: i as u32,
                    total_fragments: total as u32,
                    key_position: target.position.unwrap_or(pos),
                    checksum: checksum.clone(),
                    bytes,
                };
                rpc_store(st, target, &hdr, payload).await.is_ok()
            };
            if ok {
                replicas.push(FragmentReplica {
                    host: target.host.clone(),
                    disk: target.disk.clone(),
                    checksum: Some(checksum.clone()),
                });
                let mut stored = target.clone();
                stored.checksum = Some(checksum.clone());
                flat.push(stored);
            }
        }
        if planned.is_none() && replicas.is_empty() {
            bail!("repair left chunk {i} without a replica")
        }
        chunks.push(ChunkMetadata {
            chunk: i as u32,
            bytes,
            checksum,
            replicas,
        });
    }
    let fully_placed = chunks
        .iter()
        .zip(&desired)
        .all(|(chunk, targets)| chunk.replicas.len() == targets.len());
    if !fully_placed {
        // Until every desired destination is verified, preserve the entire old
        // stripe in both planned and legacy layouts. Otherwise a legacy
        // capacity-triggered rebalance could retire old replicas while a
        // destination disk is unavailable.
        for previous_chunk in old_chunks {
            let Some(chunk) = chunks.get_mut(previous_chunk.chunk as usize) else {
                continue;
            };
            for replica in previous_chunk.replicas {
                if chunk
                    .replicas
                    .iter()
                    .any(|r| r.host == replica.host && r.disk == replica.disk)
                {
                    continue;
                }
                let position = old
                    .fragments
                    .iter()
                    .find(|location| {
                        location.fragment == chunk.chunk
                            && location.host == replica.host
                            && location.disk == replica.disk
                    })
                    .and_then(|location| location.position);
                flat.push(FragmentLocation {
                    fragment: chunk.chunk,
                    host: replica.host.clone(),
                    disk: replica.disk.clone(),
                    checksum: replica.checksum.clone(),
                    position,
                });
                chunk.replicas.push(replica);
            }
        }
    } else {
        old.planned_placement = planned;
    }
    old.fragments = flat;
    old.chunks = chunks.clone();
    old.protected_metadata = Some(protect_metadata(
        &st.cfg,
        &ProtectedObjectMetadata {
            object_id: old.object_id.clone(),
            version: old.version,
            bytes: old.bytes,
            checksum: old.checksum.clone(),
            data_shards: old.data_shards,
            parity_shards: old.parity_shards,
            erasure_scheme: old.erasure_scheme,
            repair_helpers: old.repair_helpers,
            sub_chunk_no: old.sub_chunk_no,
            chunks,
            planned_placement: old.planned_placement.clone(),
            worm: old.worm.clone(),
            fs: old.fs.clone(),
        },
    )?);
    persist_manifest(&st.root, key, &old).await?;
    st.manifests.write().await.insert(key.into(), old.clone());
    Ok(old)
}

pub async fn scrub_object(st: &ClusterState, key: &str) -> Result<BTreeMap<String, bool>> {
    let m = st
        .manifests
        .read()
        .await
        .get(key)
        .cloned()
        .context("manifest unavailable")?;
    let mut out = BTreeMap::new();
    for c in normalize_chunks(&m) {
        for r in c.replicas {
            let loc = FragmentLocation {
                fragment: c.chunk,
                host: r.host.clone(),
                disk: r.disk.clone(),
                checksum: r.checksum,
                position: None,
            };
            let good = rpc_get(st, &loc, &m)
                .await
                .map(|v| blake3::hash(&v).to_hex().to_string() == c.checksum)
                .unwrap_or(false);
            out.insert(format!("chunk{}:{}/{}", c.chunk, r.host, r.disk), good);
        }
    }
    Ok(out)
}

// Internal fragment service and authorization
fn join_authorized(cfg: &ClusterConfig, headers: &axum::http::HeaderMap) -> bool {
    let Some(want) = cfg.join_key_hash_hex.as_deref() else {
        return false;
    };
    let Some(raw) = headers
        .get("x-kagi-join-key")
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Ok(bytes) = B64.decode(raw) else {
        return false;
    };
    blake3::hash(&bytes).to_hex().to_string() == want
}

/// Delete one replica after a successful rebalance. Local deletion tolerates
/// already-removed files; remote deletion retains the same ML-DSA/join-key
/// authorization as every other internal fragment operation.
async fn rpc_delete_replica(
    st: &ClusterState,
    loc: &FragmentLocation,
    object: &str,
    version: u64,
) -> Result<()> {
    if loc.host == st.local_host {
        let path = fragment_path(&st.root, &loc.disk, object, version, loc.fragment);
        match tokio::fs::remove_file(path).await {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        return Ok(());
    }

    let peer = st
        .cfg
        .hosts
        .iter()
        .find(|host| host.id == loc.host)
        .context("peer missing")?;
    let path = format!(
        "/internal/v1/fragment/{}/{}/{}/{}",
        object, version, loc.fragment, loc.disk
    );

    #[cfg(feature = "quic")]
    if quic_request(st, peer, "DELETE", &path, &[], &[])
        .await?
        .is_some()
    {
        return Ok(());
    }

    let url = format!("{}{}", peer.endpoint.trim_end_matches('/'), path);
    let identity = st.pq_identity.as_ref().context("PQ identity required")?;
    let auth = crate::pq::signed_headers(identity, "DELETE", &path, &[])?;
    let response = crate::pq::apply_headers(st.client.delete(url), auth)
        .send()
        .await?;
    if !response.status().is_success() && response.status() != reqwest::StatusCode::NOT_FOUND {
        bail!("peer delete {}", response.status());
    }
    Ok(())
}

async fn discard_uncommitted_fragments(
    st: &ClusterState,
    replicas: &[FragmentLocation],
    object: &str,
    version: u64,
) {
    for replica in replicas {
        let _ = rpc_delete_replica(st, replica, object, version).await;
    }
}

/// Remove obsolete physical replicas only after the replacement manifest has
/// been committed. This preserves rebalance safety while allowing retries to be
/// idempotent.
pub async fn cleanup_rebalanced_replicas(
    st: &ClusterState,
    old: &ObjectManifest,
    new: &ObjectManifest,
) -> Result<()> {
    let keep: BTreeSet<_> = new
        .fragments
        .iter()
        .map(|location| {
            (
                location.fragment,
                location.host.clone(),
                location.disk.clone(),
            )
        })
        .collect();
    for location in &old.fragments {
        if !keep.contains(&(
            location.fragment,
            location.host.clone(),
            location.disk.clone(),
        )) {
            rpc_delete_replica(st, location, &old.object_id, old.version).await?;
        }
    }
    Ok(())
}

#[derive(Debug)]
struct InternalFragmentResult {
    status: StatusCode,
    body: Vec<u8>,
}

impl InternalFragmentResult {
    fn new(status: StatusCode, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }

    fn empty(status: StatusCode) -> Self {
        Self {
            status,
            body: Vec::new(),
        }
    }

    fn into_response(self) -> axum::response::Response {
        (self.status, self.body).into_response()
    }
}

fn fragment_route(path: &str) -> Option<(String, u64, u32, String, Option<String>)> {
    let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
    if parts.len() < 7 || parts[0] != "internal" || parts[1] != "v1" || parts[2] != "fragment" {
        return None;
    }
    let version = parts[4].parse().ok()?;
    let fragment = parts[5].parse().ok()?;
    let operation = parts.get(7).map(|value| (*value).to_string());
    if parts.len() > 8 {
        return None;
    }
    Some((
        parts[3].to_string(),
        version,
        fragment,
        parts[6].to_string(),
        operation,
    ))
}

/// Shared fragment operation implementation used by HTTPS and QUIC.
///
/// Authorization happens before any filesystem or erasure-code operation, so adding a
/// faster transport cannot create a path around ML-DSA replay protection or the join key.
async fn dispatch_internal_fragment(
    st: &ClusterState,
    method: &str,
    path: &str,
    headers: &axum::http::HeaderMap,
    body: &[u8],
) -> InternalFragmentResult {
    if crate::pq::verify_request(headers, method, path, body, &st.pq_keys)
        .await
        .is_err()
    {
        return InternalFragmentResult::new(
            StatusCode::UNAUTHORIZED,
            b"invalid ML-DSA envelope".to_vec(),
        );
    }
    if !join_authorized(&st.cfg, headers) {
        return InternalFragmentResult::new(
            StatusCode::UNAUTHORIZED,
            b"invalid cluster join key".to_vec(),
        );
    }

    let Some((object, version, fragment, disk, operation)) = fragment_route(path) else {
        return InternalFragmentResult::new(
            StatusCode::NOT_FOUND,
            b"unknown fragment route".to_vec(),
        );
    };
    let fragment_file = fragment_path(&st.root, &disk, &object, version, fragment);

    match (method, operation.as_deref()) {
        ("PUT", None) => {
            if headers
                .get("x-kagi-cluster")
                .and_then(|value| value.to_str().ok())
                != Some(st.cfg.id.as_str())
            {
                return InternalFragmentResult::new(
                    StatusCode::FORBIDDEN,
                    b"cluster mismatch".to_vec(),
                );
            }
            let checksum = headers
                .get("x-kagi-checksum")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if blake3::hash(body).to_hex().to_string() != checksum {
                return InternalFragmentResult::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    b"checksum mismatch".to_vec(),
                );
            }
            if let Err(error) = validate_local_fragment_disk(st, &disk).await {
                return InternalFragmentResult::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    error.to_string().into_bytes(),
                );
            }
            match write_fragment_at_rest(
                &st.cfg,
                &fragment_file,
                &object,
                version,
                fragment,
                &disk,
                body,
            )
            .await
            {
                Ok(_) => InternalFragmentResult::empty(StatusCode::CREATED),
                Err(_) => InternalFragmentResult::empty(StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
        ("GET", None) => {
            match read_fragment_at_rest(&st.cfg, &fragment_file, &object, version, fragment, &disk)
                .await
            {
                Ok(bytes) => InternalFragmentResult::new(StatusCode::OK, bytes),
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
                {
                    InternalFragmentResult::empty(StatusCode::NOT_FOUND)
                }
                Err(_) => InternalFragmentResult::empty(StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
        ("DELETE", None) => match tokio::fs::remove_file(fragment_file).await {
            Ok(_) => InternalFragmentResult::empty(StatusCode::NO_CONTENT),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                InternalFragmentResult::empty(StatusCode::NOT_FOUND)
            }
            Err(_) => InternalFragmentResult::empty(StatusCode::INTERNAL_SERVER_ERROR),
        },
        ("POST", Some("subchunks")) => {
            let request: SubchunkRequest = match serde_json::from_slice(body) {
                Ok(value) => value,
                Err(_) => {
                    return InternalFragmentResult::new(
                        StatusCode::BAD_REQUEST,
                        b"invalid subchunk request".to_vec(),
                    )
                }
            };
            match read_subchunks_at_rest(
                FragmentAtRestRef {
                    cfg: &st.cfg,
                    path: &fragment_file,
                    object: &object,
                    version,
                    fragment,
                    disk: &disk,
                },
                request.alpha,
                &request.indices,
            )
            .await
            {
                Ok(bytes) => InternalFragmentResult::new(StatusCode::OK, bytes),
                Err(error) => InternalFragmentResult::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    error.to_string().into_bytes(),
                ),
            }
        }
        ("POST", Some("project")) => {
            let request: ProjectionRequest = match serde_json::from_slice(body) {
                Ok(value) => value,
                Err(_) => {
                    return InternalFragmentResult::new(
                        StatusCode::BAD_REQUEST,
                        b"invalid projection request".to_vec(),
                    )
                }
            };
            let coefficient = match B64.decode(&request.coeff_b64) {
                Ok(value) => value,
                Err(_) => {
                    return InternalFragmentResult::new(
                        StatusCode::BAD_REQUEST,
                        b"invalid projection coefficients".to_vec(),
                    )
                }
            };
            if request.rows == 0
                || coefficient.is_empty()
                || !coefficient.len().is_multiple_of(request.rows)
            {
                return InternalFragmentResult::new(
                    StatusCode::BAD_REQUEST,
                    b"invalid projection matrix shape".to_vec(),
                );
            }
            let bytes = match read_fragment_at_rest(
                &st.cfg,
                &fragment_file,
                &object,
                version,
                fragment,
                &disk,
            )
            .await
            {
                Ok(value) => value,
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
                {
                    return InternalFragmentResult::empty(StatusCode::NOT_FOUND)
                }
                Err(_) => return InternalFragmentResult::empty(StatusCode::INTERNAL_SERVER_ERROR),
            };
            if !bytes.len().is_multiple_of(request.rows) {
                return InternalFragmentResult::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    b"fragment/projection row mismatch".to_vec(),
                );
            }
            match st
                .erasure
                .linear_transform(
                    &bytes,
                    request.rows,
                    &coefficient,
                    coefficient.len() / request.rows,
                    bytes.len() / request.rows,
                )
                .await
            {
                Ok(output) => InternalFragmentResult::new(StatusCode::OK, output),
                Err(error) => InternalFragmentResult::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    error.to_string().into_bytes(),
                ),
            }
        }
        _ => InternalFragmentResult::new(
            StatusCode::METHOD_NOT_ALLOWED,
            b"method not allowed".to_vec(),
        ),
    }
}

async fn internal_put(
    State(st): State<ClusterState>,
    Path((object, version, fragment, disk)): Path<(String, u64, u32, String)>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let path = format!("/internal/v1/fragment/{object}/{version}/{fragment}/{disk}");
    dispatch_internal_fragment(&st, "PUT", &path, &headers, &body)
        .await
        .into_response()
}

async fn internal_get(
    State(st): State<ClusterState>,
    Path((object, version, fragment, disk)): Path<(String, u64, u32, String)>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    let path = format!("/internal/v1/fragment/{object}/{version}/{fragment}/{disk}");
    dispatch_internal_fragment(&st, "GET", &path, &headers, &[])
        .await
        .into_response()
}

async fn internal_subchunks(
    State(st): State<ClusterState>,
    Path((object, version, fragment, disk)): Path<(String, u64, u32, String)>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let path = format!("/internal/v1/fragment/{object}/{version}/{fragment}/{disk}/subchunks");
    dispatch_internal_fragment(&st, "POST", &path, &headers, &body)
        .await
        .into_response()
}

async fn internal_project(
    State(st): State<ClusterState>,
    Path((object, version, fragment, disk)): Path<(String, u64, u32, String)>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let path = format!("/internal/v1/fragment/{object}/{version}/{fragment}/{disk}/project");
    dispatch_internal_fragment(&st, "POST", &path, &headers, &body)
        .await
        .into_response()
}

async fn internal_delete(
    State(st): State<ClusterState>,
    Path((object, version, fragment, disk)): Path<(String, u64, u32, String)>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    let path = format!("/internal/v1/fragment/{object}/{version}/{fragment}/{disk}");
    dispatch_internal_fragment(&st, "DELETE", &path, &headers, &[])
        .await
        .into_response()
}

#[cfg(feature = "quic")]
#[derive(Clone)]
struct QuicFragmentHandler {
    state: ClusterState,
}

#[cfg(feature = "quic")]
#[async_trait::async_trait]
impl crate::quic_transport::Handler for QuicFragmentHandler {
    async fn handle(
        &self,
        request: crate::quic_transport::Request,
    ) -> crate::quic_transport::Response {
        let mut headers = axum::http::HeaderMap::new();
        for (name, value) in request.meta.headers {
            let Ok(name) = axum::http::HeaderName::from_bytes(name.as_bytes()) else {
                return crate::quic_transport::Response::error(400, "invalid header name");
            };
            let Ok(value) = axum::http::HeaderValue::from_str(&value) else {
                return crate::quic_transport::Response::error(400, "invalid header value");
            };
            headers.insert(name, value);
        }

        let result = dispatch_internal_fragment(
            &self.state,
            &request.meta.method,
            &request.meta.path,
            &headers,
            &request.body,
        )
        .await;
        crate::quic_transport::Response {
            status: result.status.as_u16(),
            message: result
                .status
                .canonical_reason()
                .unwrap_or("Kagi fragment response")
                .to_string(),
            body: result.body,
        }
    }
}

#[cfg(feature = "quic")]
pub async fn serve_quic(
    st: ClusterState,
    address: std::net::SocketAddr,
    tls: Arc<rustls::ServerConfig>,
) -> Result<()> {
    let (endpoint, max_body_bytes) =
        crate::quic_transport::server_endpoint(address, tls, st.cfg.transport.max_frame_bytes)?;
    crate::quic_transport::serve(
        endpoint,
        max_body_bytes,
        Arc::new(QuicFragmentHandler { state: st }),
    )
    .await
}

/// Direct HTTP/HTTPS internal router. QUIC uses the same dispatcher above.
pub fn internal_router(st: ClusterState) -> Router {
    Router::new()
        .route(
            "/internal/v1/fragment/:obj/:ver/:frag/:disk",
            put(internal_put).get(internal_get).delete(internal_delete),
        )
        .route(
            "/internal/v1/fragment/:obj/:ver/:frag/:disk/subchunks",
            post(internal_subchunks),
        )
        .route(
            "/internal/v1/fragment/:obj/:ver/:frag/:disk/project",
            post(internal_project),
        )
        .with_state(st)
}

#[cfg(test)]
mod at_rest_encryption_tests {
    use super::*;

    fn encrypted_config() -> ClusterConfig {
        ClusterConfig {
            id: "test-cluster".into(),
            placement_salt: 1,
            placement_plan: None,
            hosts: Vec::new(),
            replication: 3,
            write_quorum: 2,
            chunk_replicas: 1,
            erasure: None,
            metadata_key_b64: Some(B64.encode([0x5au8; 32])),
            active_key_id: None,
            at_rest_keys: BTreeMap::new(),
            join_key_hash_hex: None,
            transport: DataTransportConfig::default(),
        }
    }

    #[tokio::test]
    async fn planned_write_locate_and_repair_use_the_same_targets() {
        use crate::recovery::{disk_key, ResourceHealth};
        use kagi_object_store::placement::{DomainDisk, FailureBudget};

        let (mut state, root) = crate::security_integration_tests::fixture().await;
        let mut cfg = (*state.data.cfg).clone();
        let mut listeners = Vec::new();
        for _ in &cfg.hosts {
            listeners.push(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
        }
        for (host, listener) in cfg.hosts.iter_mut().zip(&listeners) {
            host.endpoint = format!("http://{}", listener.local_addr().unwrap());
            for disk in &mut host.disks {
                disk.storage_kind = StorageKind::Directory;
                disk.device_path = None;
                disk.serial_number = None;
            }
        }
        let disks = cfg
            .hosts
            .iter()
            .flat_map(|host| {
                host.disks.iter().map(|disk| DomainDisk {
                    id: disk.id.clone(),
                    host: host.id.clone(),
                    site: host.site.clone(),
                    rack: host.rack.clone(),
                    networks: Vec::new(),
                })
            })
            .collect();
        let plan = PlacementPlan {
            placement_seed: 18,
            disks,
            protection: ProtectionLayout::ReedSolomon { k: 2, m: 4 },
            chunk_replicas: 1,
            max_fragments_per_host: 1,
            max_fragments_per_disk: 1,
            tolerate: FailureBudget {
                racks: 1,
                hosts: 1,
                disks: 1,
                ..Default::default()
            },
            acknowledged_unsafe_two_site: true,
        };
        plan.validate_tolerance().unwrap();
        let raw_join_key = [0x4a; 32];
        cfg.join_key_hash_hex = Some(blake3::hash(&raw_join_key).to_hex().to_string());
        cfg.placement_plan = Some(plan.clone());
        state.data.cfg = Arc::new(cfg);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-kagi-join-key", B64.encode(raw_join_key).parse().unwrap());
        state.data.client = reqwest::Client::builder()
            .default_headers(headers)
            .build()
            .unwrap();
        let identity = state.data.pq_identity.as_ref().unwrap();
        state.data.pq_keys.keys.write().await.insert(
            identity.key_id.clone(),
            crate::pq::TrustedPqKey {
                key_id: identity.key_id.clone(),
                node_id: identity.node_id.clone(),
                public_key_b64: crate::pq::public_key_b64(&root.join("public")).unwrap(),
                not_before_ms: 0,
                not_after_ms: None,
                revoked: false,
            },
        );
        let mut servers = Vec::new();
        for (host, listener) in state.data.cfg.hosts.iter().zip(listeners) {
            if host.id == state.data.local_host {
                continue;
            }
            let mut peer = state.data.clone();
            peer.local_host = host.id.clone();
            peer.root = root.join(&host.id);
            servers.push(tokio::spawn(async move {
                axum::serve(listener, internal_router(peer)).await.unwrap();
            }));
        }

        let key = "planned/test";
        let content = b"one object placed using the validated plan";
        let expected = locate_object(&state.data, key).await.unwrap();
        assert_eq!(expected.len(), 6);
        for target in &expected {
            let disk = plan.disk_at(target.position.unwrap()).unwrap();
            assert_eq!((&disk.host, &disk.id), (&target.host, &target.disk));
        }
        let manifest = put_object(&state.data, key, content).await.unwrap();
        assert_eq!(manifest.erasure_scheme, ErasureScheme::ReedSolomon);
        let actual = locate_object(&state.data, key).await.unwrap();
        assert_eq!(actual, manifest.fragments);
        let planned = manifest.planned_placement.as_ref().unwrap();
        assert_eq!(
            planned
                .locations
                .iter()
                .flatten()
                .cloned()
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(get_object(&state.data, key).await.unwrap(), content);

        let offline = &actual[0];
        let offline_key = disk_key(&offline.host, &offline.disk);
        let failure: ResourceHealth = serde_json::from_value(serde_json::json!({
            "state": "down", "last_seen_ms": 0, "since_ms": 0,
        }))
        .unwrap();
        state
            .health
            .resources
            .write()
            .await
            .insert(offline_key.clone(), failure);
        assert!(put_object_inner(
            &state.data,
            key,
            b"rejected write",
            Some(&state.health),
            WormPolicy::default(),
            None
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("unavailable"));
        assert_eq!(locate_object(&state.data, key).await.unwrap(), actual);

        for victim in [&actual[0], &actual[1]] {
            rpc_delete_replica(&state.data, victim, &manifest.object_id, manifest.version)
                .await
                .unwrap();
        }
        let recovered = repair_object_with_health(&state.data, key, &state.health)
            .await
            .unwrap();
        assert_eq!(recovered.planned_placement, manifest.planned_placement);
        let scrub = scrub_object(&state.data, key).await.unwrap();
        assert!(
            !scrub[&format!(
                "chunk{}:{}/{}",
                offline.fragment, offline.host, offline.disk
            )]
        );
        assert_eq!(scrub.values().filter(|healthy| **healthy).count(), 5);
        assert_eq!(get_object(&state.data, key).await.unwrap(), content);
        state.health.resources.write().await.remove(&offline_key);
        repair_object_with_health(&state.data, key, &state.health)
            .await
            .unwrap();
        assert!(scrub_object(&state.data, key)
            .await
            .unwrap()
            .values()
            .all(|ok| *ok));

        // A renamed/archived alias still addresses the original version's position.
        let position = planned.position;
        let previous = &planned.locations;
        let mut replacement = plan.clone();
        let next = loop {
            replacement.placement_seed += 1;
            let next = planned_object_placement(&replacement, position).unwrap();
            if let Some(target) = next.locations.iter().flatten().find(|target| {
                previous[target.fragment as usize]
                    .iter()
                    .all(|old| old.host != target.host || old.disk != target.disk)
            }) {
                break (next.clone(), disk_key(&target.host, &target.disk));
            }
        };
        let (next, new_offline_key) = next;
        let mut cfg = (*state.data.cfg).clone();
        cfg.placement_plan = Some(replacement);
        state.data.cfg = Arc::new(cfg);
        let alias = "planned/alias";
        let mut renamed = state.data.manifests.read().await.get(key).unwrap().clone();
        renamed.key = alias.to_owned();
        state
            .data
            .manifests
            .write()
            .await
            .insert(alias.to_owned(), renamed.clone());
        let failure: ResourceHealth = serde_json::from_value(serde_json::json!({
            "state": "down", "last_seen_ms": 0, "since_ms": 0,
        }))
        .unwrap();
        state
            .health
            .resources
            .write()
            .await
            .insert(new_offline_key.clone(), failure);
        let partial = repair_object_with_health(&state.data, alias, &state.health)
            .await
            .unwrap();
        assert_eq!(partial.planned_placement, renamed.planned_placement);
        assert!(renamed
            .fragments
            .iter()
            .all(|old| partial.fragments.iter().any(|current| {
                (current.fragment, &current.host, &current.disk)
                    == (old.fragment, &old.host, &old.disk)
            })));
        state
            .health
            .resources
            .write()
            .await
            .remove(&new_offline_key);
        let migrated = repair_object_with_health(&state.data, alias, &state.health)
            .await
            .unwrap();
        assert_eq!(migrated.planned_placement, Some(next));
        assert_eq!(migrated.fragments.len(), expected.len());
        assert_eq!(get_object(&state.data, alias).await.unwrap(), content);

        for server in servers {
            server.abort();
            let _ = server.await;
        }
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn persisted_lrc_object_reads_and_repairs_a_missing_fragment() {
        let (mut state, root) = crate::security_integration_tests::fixture().await;
        let mut cfg = (*state.data.cfg).clone();
        cfg.hosts.truncate(1);
        cfg.hosts[0].id = state.data.local_host.clone();
        let disk = cfg.hosts[0].disks[0].clone();
        cfg.hosts[0].disks = (0..9)
            .map(|i| {
                let mut disk = disk.clone();
                disk.id = format!("disk-{i}");
                disk
            })
            .collect();
        cfg.chunk_replicas = 1;
        let erasure = crate::erasure::ErasureConfig {
            scheme: ErasureScheme::Lrc,
            data_shards: 6,
            parity_shards: 3,
            backend: crate::erasure::BackendKind::Cpu,
            ..Default::default()
        };
        cfg.erasure = Some(erasure.clone());
        state.data.cfg = Arc::new(cfg);
        state.data.erasure = Arc::new(crate::erasure::AdaptiveBackend::new(erasure));
        let data: Vec<_> = (0..131071).map(|i| (i % 251) as u8).collect();
        let manifest = put_object(&state.data, "lrc/test", &data).await.unwrap();
        assert_eq!(manifest.erasure_scheme, ErasureScheme::Lrc);
        let restored: ObjectManifest =
            serde_json::from_slice(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        let victim = &restored.chunks[0];
        let replica = &victim.replicas[0];
        let path = fragment_path(
            &state.data.root,
            &replica.disk,
            &restored.object_id,
            restored.version,
            victim.chunk,
        );
        tokio::fs::remove_file(&path).await.unwrap();
        assert_eq!(
            get_object_version(&state.data, &restored).await.unwrap(),
            data
        );
        let repaired = repair_object(&state.data, "lrc/test").await.unwrap();
        assert_eq!(
            get_object_version(&state.data, &repaired).await.unwrap(),
            data
        );
        assert!(scrub_object(&state.data, "lrc/test")
            .await
            .unwrap()
            .values()
            .all(|ok| *ok));
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn metadata_rotation_binds_generation_and_keeps_legacy_readable() {
        let mut cfg = encrypted_config();
        let metadata: ProtectedObjectMetadata = serde_json::from_value(serde_json::json!({
            "object_id":"test", "version":1, "bytes":0, "checksum":"empty",
            "data_shards":1, "parity_shards":0, "chunks":[]
        }))
        .unwrap();
        let legacy = protect_metadata(&cfg, &metadata).unwrap();
        cfg.at_rest_keys.insert(7, B64.encode([42u8; 32]));
        cfg.active_key_id = Some(7);
        validate_at_rest_keys(&cfg).unwrap();
        let envelope = protect_metadata(&cfg, &metadata).unwrap();
        assert_eq!(envelope.key_id, Some(7));
        assert_eq!(unprotect_metadata(&cfg, &legacy).unwrap().object_id, "test");
        assert_eq!(
            unprotect_metadata(&cfg, &envelope).unwrap().object_id,
            "test"
        );
        let mut tampered = envelope.clone();
        tampered.key_id = None;
        assert!(unprotect_metadata(&cfg, &tampered).is_err());
        cfg.at_rest_keys.insert(8, cfg.at_rest_keys[&7].clone());
        tampered.key_id = Some(8);
        assert!(unprotect_metadata(&cfg, &tampered).is_err());
        cfg.at_rest_keys.remove(&7);
        assert!(validate_at_rest_keys(&cfg).is_err());
        assert!(unprotect_metadata(&cfg, &envelope).is_err());
    }

    #[tokio::test]
    async fn rotation_preserves_legacy_and_authenticated_ranges() {
        let mut cfg = encrypted_config();
        let data = vec![0x37; FRAGMENT_AEAD_CHUNK_BYTES + 31];
        let legacy = protect_fragment_at_rest(&cfg, "o", 1, 0, "d", &data).unwrap();
        cfg.at_rest_keys.insert(1, B64.encode([11u8; 32]));
        cfg.active_key_id = Some(1);
        let first = protect_fragment_at_rest(&cfg, "o", 1, 0, "d", &data).unwrap();
        cfg.at_rest_keys.insert(2, B64.encode([22u8; 32]));
        cfg.active_key_id = Some(2);
        let second = protect_fragment_at_rest(&cfg, "o", 1, 0, "d", &data).unwrap();
        for envelope in [&legacy, &first, &second] {
            assert_eq!(
                unprotect_fragment_at_rest(&cfg, "o", 1, 0, "d", envelope).unwrap(),
                data
            );
            let path = std::env::temp_dir().join(format!("kagi-rotation-{}", uuid::Uuid::new_v4()));
            tokio::fs::write(&path, envelope).await.unwrap();
            let reference = FragmentAtRestRef {
                cfg: &cfg,
                path: &path,
                object: "o",
                version: 1,
                fragment: 0,
                disk: "d",
            };
            let start = FRAGMENT_AEAD_CHUNK_BYTES - 17;
            assert_eq!(
                read_fragment_range_at_rest(reference, start, 32)
                    .await
                    .unwrap(),
                data[start..start + 32]
            );
            assert!(read_fragment_range_at_rest(reference, data.len(), 0)
                .await
                .unwrap()
                .is_empty());
            tokio::fs::remove_file(path).await.unwrap();
        }
        let mut changed_id = first.clone();
        changed_id[15] = 2;
        assert!(unprotect_fragment_at_rest(&cfg, "o", 1, 0, "d", &changed_id).is_err());
        // Reusing key material still cannot make a forged generation authenticate.
        cfg.at_rest_keys.insert(2, cfg.at_rest_keys[&1].clone());
        assert!(unprotect_fragment_at_rest(&cfg, "o", 1, 0, "d", &changed_id).is_err());
        cfg.at_rest_keys.remove(&1);
        assert!(unprotect_fragment_at_rest(&cfg, "o", 1, 0, "d", &first).is_err());
        assert_eq!(
            unprotect_fragment_at_rest(&cfg, "o", 1, 0, "d", &legacy).unwrap(),
            data
        );
        cfg.active_key_id = Some(99);
        assert!(protect_fragment_at_rest(&cfg, "o", 1, 0, "d", &data).is_err());
    }

    #[test]
    fn chunked_fragment_envelope_round_trips_and_rejects_plaintext() {
        let cfg = encrypted_config();
        let mut plaintext = vec![0x41; FRAGMENT_AEAD_CHUNK_BYTES + 137];
        plaintext[FRAGMENT_AEAD_CHUNK_BYTES - 1] = 0x42;
        plaintext[FRAGMENT_AEAD_CHUNK_BYTES] = 0x43;
        let envelope =
            protect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-a", &plaintext).unwrap();

        assert!(envelope.starts_with(FRAGMENT_ENVELOPE_MAGIC));
        assert_ne!(envelope, plaintext);
        assert_eq!(
            unprotect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-a", &envelope).unwrap(),
            plaintext
        );
        assert!(
            unprotect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-a", &plaintext).is_err(),
            "plaintext must never silently bypass at-rest encryption"
        );
    }

    #[test]
    fn chunked_fragment_envelope_authenticates_header_ciphertext_and_identity() {
        let cfg = encrypted_config();
        let envelope =
            protect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-a", b"sensitive").unwrap();

        let mut tampered_header = envelope.clone();
        tampered_header[12] ^= 0x01;
        assert!(
            unprotect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-a", &tampered_header).is_err()
        );

        let mut tampered_ciphertext = envelope.clone();
        let last = tampered_ciphertext.len() - 1;
        tampered_ciphertext[last] ^= 0x80;
        assert!(
            unprotect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-a", &tampered_ciphertext)
                .is_err()
        );

        assert!(
            unprotect_fragment_at_rest(&cfg, "object-a", 7, 2, "disk-b", &envelope).is_err(),
            "ciphertext relocation to another disk identity must fail authentication"
        );
        assert!(
            unprotect_fragment_at_rest(&cfg, "object-a", 8, 2, "disk-a", &envelope).is_err(),
            "ciphertext relocation to another object version must fail authentication"
        );
    }

    #[tokio::test]
    async fn range_read_crosses_aead_chunk_boundary_without_full_fragment_read() {
        let cfg = encrypted_config();
        let mut plaintext = vec![0u8; FRAGMENT_AEAD_CHUNK_BYTES * 2 + 73];
        for (index, byte) in plaintext.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        let path =
            std::env::temp_dir().join(format!("kagi-fragment-aead-{}.frag", uuid::Uuid::new_v4()));
        write_fragment_at_rest(&cfg, &path, "object-a", 7, 2, "disk-a", &plaintext)
            .await
            .unwrap();

        let start = FRAGMENT_AEAD_CHUNK_BYTES - 31;
        let length = 127;
        let range = read_fragment_range_at_rest(
            FragmentAtRestRef {
                cfg: &cfg,
                path: &path,
                object: "object-a",
                version: 7,
                fragment: 2,
                disk: "disk-a",
            },
            start,
            length,
        )
        .await
        .unwrap();
        assert_eq!(range, plaintext[start..start + length]);

        let on_disk = tokio::fs::read(&path).await.unwrap();
        assert_ne!(on_disk, plaintext);
        assert!(on_disk.starts_with(FRAGMENT_ENVELOPE_MAGIC));
        tokio::fs::remove_file(path).await.unwrap();
    }
}
