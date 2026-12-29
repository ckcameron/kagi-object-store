// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Copyright (c) 2026 CK Cameron. Licensed under CC BY-NC-SA 4.0.
//! Kagi cluster daemon and administrative CLI.
//!
//! This is the runtime composition root. It loads and validates node configuration, starts
//! the Raft metadata service and object data plane, exposes public/admin/internal HTTP routes,
//! runs health and maintenance loops, and hosts the operations console. CLI subcommands use
//! the same state and validation rules as the long-running daemon wherever practical.

// Link native accelerator libraries used by this daemon's embedded erasure module.
#[cfg(any(feature = "cuda", feature = "hip", feature = "opencl"))]
use kagi_object_store as _;

#[path = "../block.rs"]
mod block;
#[path = "../cluster.rs"]
mod cluster;
#[path = "../console_ops.rs"]
mod console_ops;
#[path = "../erasure.rs"]
mod erasure;
#[path = "../filesystem.rs"]
mod filesystem;
#[path = "../identity.rs"]
mod identity;
#[path = "../leader_routing.rs"]
mod leader_routing;
#[path = "../maintenance.rs"]
mod maintenance;
#[path = "../monitoring.rs"]
mod monitoring;
#[path = "../planner_output.rs"]
mod planner_output;
#[path = "../pq.rs"]
mod pq;
#[cfg(feature = "quic")]
#[path = "../quic_transport.rs"]
mod quic_transport;
#[path = "../raftmeta.rs"]
mod raftmeta;
#[path = "../recovery.rs"]
mod recovery;
#[path = "../runtime_security.rs"]
mod runtime_security;
#[path = "../s3.rs"]
mod s3;
#[cfg(any(test, feature = "scsi-target"))]
#[path = "../scsi_pr.rs"]
mod scsi_pr;
#[path = "../security.rs"]
mod security;
#[cfg(all(feature = "ebpf", target_os = "linux"))]
#[path = "../security_ebpf.rs"]
mod security_ebpf;
#[path = "../storage.rs"]
mod storage;
#[path = "../telemetry.rs"]
mod telemetry;
#[path = "../tls.rs"]
mod tls;
#[path = "../webui.rs"]
mod webui;
#[cfg(any(test, feature = "quic"))]
#[path = "../wire.rs"]
mod wire;
use anyhow::{Context, Result};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, put},
    Json, Router,
};
use block::{PrOut, VolumeCreate, VolumeRecord};
use clap::{Parser, Subcommand};
use cluster::*;
use erasure::AdaptiveBackend;
use filesystem::{
    now_ms, reconstruct_bottom_up, Ace, AuthIdentity, ChildRef, FsIndex, FsMetadata, FsObjectType,
    IndexEntry, IndexSnapshot, ObjectAcl,
};
use kagi_object_store::placement::{
    validate_metadata_tolerance, DomainDisk, PlacementPlan, ProtectionLayout, KEYSPACE_BITS,
};
use maintenance::{MaintenanceConfig, MaintenanceManager};
use planner_output::PlannerOutputRef;
use pq::{LocalPqIdentity, RuntimeKeyring, TrustedPqKey};
use raftmeta::{
    AppendRequest, BucketRecord, GarbageRecord, Membership, MetadataCommand, MetadataStore,
    NamespaceMutation, RaftNode, RaftPeer, RaftTiming, SnapshotMode, SnapshotObject,
    SnapshotRecord, VoteRequest,
};
use recovery::{object_risk, HealthMap, Heartbeat, RecoveryConfig};
use serde::Deserialize;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::IsTerminal,
    path::PathBuf,
    sync::Arc,
};
use tokio::{net::TcpListener, sync::RwLock};
use webui::{ConsoleRole, WebConsoleConfig};

// CLI, node configuration, and security bootstrap
#[derive(Parser)]
#[command(name = "kagi-cluster-host", version)]
struct Cli {
    /// Node YAML configuration file.
    #[arg(short, long, default_value = "/etc/kagi/node.yaml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
/// Administrative and data-path commands exposed by the cluster-host binary.
enum Cmd {
    /// Run the node API, web console, metadata service and background controllers.
    Serve,
    /// Print the local node/cluster health summary.
    Status,
    /// Validate and print the effective security policy without serving traffic.
    Audit,
    /// Store FILE as the immutable/versioned object KEY.
    Put {
        /// Logical object key.
        key: String,
        /// Local file whose bytes will be stored.
        file: PathBuf,
    },
    /// Retrieve KEY and write its bytes to OUTPUT.
    Get {
        /// Logical object key.
        key: String,
        /// Local output path.
        output: PathBuf,
    },
    /// Repair missing/damaged fragments for KEY using its current protection policy.
    Repair {
        /// Logical object key to repair.
        key: String,
    },
    /// Verify checksums/readability for KEY and report corruption.
    Scrub {
        /// Logical object key to scrub.
        key: String,
    },
    /// Print the current fragment placement/locality for KEY.
    Locate {
        /// Logical object key to locate.
        key: String,
    },
    /// Clear flap/quarantine health state for a resource after operator validation.
    ClearHealth {
        /// Resource identifier understood by the recovery health map.
        resource: String,
    },
    /// Generate a new ML-DSA-87 application identity for this node.
    GeneratePqIdentity {
        /// Destination for the public identity.
        #[arg(long)]
        public: PathBuf,
        /// Destination for the private identity; protect this file as a secret.
        #[arg(long)]
        secret: PathBuf,
    },
    /// Extract and validate one planner deployment as JSON (no credentials required).
    InspectPlan {
        /// Output produced by kagi-config.
        #[arg(long)]
        plan: PathBuf,
        /// Policy to extract from the generated output.
        #[arg(long, default_value = "default")]
        policy: String,
    },
    /// Add/update a local web-console user using a password read from a file.
    WebUserAdd {
        /// Console login name.
        username: String,
        /// Console role. Default: viewer; supported roles: viewer, admin.
        #[arg(long, default_value = "viewer")]
        role: String,
        /// File containing the password; avoids exposing it in process arguments.
        #[arg(long)]
        password_file: PathBuf,
    },
    /// Change Raft membership/failure-domain metadata.
    Membership {
        /// Membership operation accepted by the membership controller.
        action: String,
        /// Failure-domain scope for the operation.
        scope: String,
        /// Node/site/rack identifier affected by the operation.
        id: String,
        /// Optional peer HTTPS endpoint.
        #[arg(long)]
        endpoint: Option<String>,
        /// Optional site label.
        #[arg(long)]
        site: Option<String>,
        /// Optional rack label.
        #[arg(long)]
        rack: Option<String>,
        /// Optional file containing the peer ML-DSA public key.
        #[arg(long)]
        pq_public_key: Option<PathBuf>,
    },
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Complete top-level node configuration. Unknown keys are rejected so typos cannot silently disable policy.
struct NodeConfig {
    #[serde(default)]
    s3: Option<s3::Config>,
    #[serde(default)]
    security: security::Config,
    cluster: ClusterConfig,
    #[serde(default)]
    planner_output: Option<PlannerOutputRef>,
    metadata: MetadataConfig,
    #[serde(default)]
    tls: Option<TlsConfig>,
    #[serde(default)]
    post_quantum: Option<PostQuantumConfig>,
    #[serde(default)]
    recovery: RecoveryConfig,
    #[serde(default)]
    garbage_collection: GarbageCollectionConfig,
    #[serde(default)]
    snapshots: SnapshotConfig,
    #[serde(default)]
    maintenance: MaintenanceConfig,
    #[serde(default)]
    web_console: WebConsoleConfig,
    #[serde(default)]
    telemetry: telemetry::TelemetryConfig,
    local_host: String,
    data_root: PathBuf,
    #[serde(default = "listen")]
    listen: String,
    join_key_b64: String,
}

fn listen() -> String {
    "0.0.0.0:7400".into()
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Raft identity, peer set and timing configuration.
struct MetadataConfig {
    node_id: String,
    peers: Vec<RaftPeer>,
    #[serde(default = "election_min")]
    election_min_ms: u64,
    #[serde(default = "election_max")]
    election_max_ms: u64,
    #[serde(default = "raft_heartbeat")]
    heartbeat_ms: u64,
}

fn election_min() -> u64 {
    1500
}

fn election_max() -> u64 {
    3000
}

fn raft_heartbeat() -> u64 {
    400
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Fenced physical garbage-collection policy.
struct GarbageCollectionConfig {
    #[serde(default = "gc_enabled")]
    enabled: bool,
    #[serde(default = "gc_grace_ms")]
    grace_period_ms: u64,
    #[serde(default = "gc_interval_ms")]
    interval_ms: u64,
    #[serde(default = "gc_batch")]
    max_versions_per_cycle: usize,
}
impl Default for GarbageCollectionConfig {
    fn default() -> Self {
        Self {
            enabled: gc_enabled(),
            grace_period_ms: gc_grace_ms(),
            interval_ms: gc_interval_ms(),
            max_versions_per_cycle: gc_batch(),
        }
    }
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Point-in-time snapshot materialization policy.
struct SnapshotConfig {
    #[serde(default = "snap_enabled")]
    enabled: bool,
    #[serde(default = "snap_interval")]
    check_interval_ms: u64,
    #[serde(default = "snap_delta_bytes")]
    archive_after_delta_bytes: u64,
    #[serde(default = "snap_delta_ratio")]
    archive_after_delta_ratio: f64,
}
impl Default for SnapshotConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_interval_ms: 30000,
            archive_after_delta_bytes: 10 * 1024 * 1024 * 1024,
            archive_after_delta_ratio: 0.50,
        }
    }
}

fn snap_enabled() -> bool {
    true
}

fn snap_interval() -> u64 {
    30000
}

fn snap_delta_bytes() -> u64 {
    10 * 1024 * 1024 * 1024
}

fn snap_delta_ratio() -> f64 {
    0.50
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotCreateRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    prefix: Option<String>,
}

fn gc_enabled() -> bool {
    true
}

fn gc_grace_ms() -> u64 {
    86_400_000
}

fn gc_interval_ms() -> u64 {
    30_000
}

fn gc_batch() -> usize {
    32
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct GcDeleteRequest {
    term: u64,
    leader_id: String,
    garbage_id: String,
    fence_index: u64,
    object_id: String,
    version: u64,
    fragment: u32,
    disk: String,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Native HTTPS/peer TLS identity and compatibility policy.
struct TlsConfig {
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
    /// Compatibility mode. Native Kagi listeners otherwise require TLS 1.3.
    #[serde(default)]
    allow_tls12: bool,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// ML-DSA application identity and peer trust map.
struct PostQuantumConfig {
    #[serde(default = "pq_required")]
    required: bool,
    identity_secret: PathBuf,
    identity_public: PathBuf,
    #[serde(default)]
    peer_public_keys: BTreeMap<String, PathBuf>,
}

fn pq_required() -> bool {
    true
}

fn load(p: &PathBuf) -> Result<NodeConfig> {
    let input = fs::read_to_string(p)?;
    let mut config: NodeConfig = serde_saphyr::from_str(&input)?;
    if let Some(reference) = &config.planner_output {
        anyhow::ensure!(
            config.cluster.placement_plan.is_none(),
            "configure only one of planner_output and cluster.placement_plan"
        );
        let (plan, key_hash) = reference.load(p)?;
        if let Some(configured) = &config.cluster.join_key_hash_hex {
            anyhow::ensure!(
                configured == &key_hash,
                "cluster.join_key_hash_hex conflicts with the planner output"
            );
        }
        config.cluster.join_key_hash_hex = Some(key_hash);
        config.cluster.placement_plan = Some(plan);
    }
    if let Some(plan) = config.cluster.placement_plan.take() {
        let raw: serde_json::Value = serde_saphyr::from_str(&input)?;
        apply_placement_plan(&mut config.cluster, plan, &raw["cluster"])?;
    }
    Ok(config)
}

fn apply_placement_plan(
    cluster: &mut ClusterConfig,
    plan: PlacementPlan,
    specified: &serde_json::Value,
) -> Result<()> {
    plan.validate_tolerance()
        .context("invalid placement plan")?;
    let mut disks = BTreeMap::new();
    let mut hosts = BTreeSet::new();
    for host in &cluster.hosts {
        anyhow::ensure!(hosts.insert(&host.id), "duplicate host {}", host.id);
        for disk in &host.disks {
            let id = (&host.id, &disk.id);
            anyhow::ensure!(
                disks.insert(id, (&host.site, &host.rack)).is_none(),
                "duplicate disk {} on host {}",
                disk.id,
                host.id
            );
        }
    }
    anyhow::ensure!(
        disks.len() == plan.disks.len(),
        "cluster.hosts must list the exact disk set in the placement plan"
    );
    for disk in &plan.disks {
        anyhow::ensure!(
            disks.get(&(&disk.host, &disk.id)) == Some(&(&disk.site, &disk.rack)),
            "host {} disk {} or its site/rack labels differ from the placement plan",
            disk.host,
            disk.id
        );
    }
    let replication = match &plan.protection {
        ProtectionLayout::Replication { copies } => *copies,
        _ => cluster.replication,
    };
    for (name, expected) in [
        ("chunk_replicas", serde_json::json!(plan.chunk_replicas)),
        ("replication", serde_json::json!(replication)),
    ] {
        require_plan_value(specified, name, expected)?;
    }
    cluster.chunk_replicas = plan.chunk_replicas;
    cluster.replication = replication;

    let erasure = specified.get("erasure");
    if let Some(layout) = cluster::planned_erasure_layout(&plan.protection) {
        anyhow::ensure!(
            !erasure.is_some_and(serde_json::Value::is_null),
            "cluster.erasure conflicts with the placement plan"
        );
        if let Some(settings) = erasure {
            for (name, expected) in [
                ("scheme", serde_json::json!(layout.scheme)),
                ("data_shards", serde_json::json!(layout.data_shards)),
                ("parity_shards", serde_json::json!(layout.parity_shards)),
                ("repair_helpers", serde_json::json!(layout.repair_helpers)),
            ] {
                require_plan_value(settings, name, expected)
                    .with_context(|| format!("erasure setting {name}"))?;
            }
        }
        let config = cluster.erasure.get_or_insert_with(Default::default);
        config.scheme = layout.scheme;
        config.data_shards = layout.data_shards;
        config.parity_shards = layout.parity_shards;
        config.repair_helpers = layout.repair_helpers;
    } else {
        anyhow::ensure!(
            cluster.erasure.is_none(),
            "cluster.erasure conflicts with replication protection in the placement plan"
        );
    }
    cluster.placement_plan = Some(plan);
    Ok(())
}

fn require_plan_value(
    specified: &serde_json::Value,
    name: &str,
    expected: serde_json::Value,
) -> Result<()> {
    if let Some(configured) = specified.get(name) {
        anyhow::ensure!(
            configured == &expected,
            "configured {name} conflicts with the placement plan"
        );
    }
    Ok(())
}

fn validate_pq(c: &NodeConfig) -> Result<()> {
    let q = c
        .post_quantum
        .as_ref()
        .context("post_quantum configuration is required in v16")?;
    if q.required {
        if !q.identity_secret.exists() {
            anyhow::bail!("ML-DSA-87 identity secret missing")
        };
        if !q.identity_public.exists() {
            anyhow::bail!("ML-DSA-87 identity public key missing")
        };
        for p in &c.metadata.peers {
            if !q.peer_public_keys.contains_key(&p.id) {
                anyhow::bail!("missing ML-DSA-87 public key for raft peer {}", p.id)
            }
        }
    }
    Ok(())
}

async fn bootstrap_pq(c: &NodeConfig) -> Result<(LocalPqIdentity, RuntimeKeyring)> {
    let q = c.post_quantum.as_ref().context("post_quantum required")?;
    let id = pq::local_identity(
        c.metadata.node_id.clone(),
        &q.identity_public,
        q.identity_secret.clone(),
        c.data_root.join("pq/sender-session.json"),
    )?;
    let ring = RuntimeKeyring::default();
    ring.configure_peer_sessions(c.data_root.join("pq/peer-sessions.json"))
        .await?;
    {
        let mut m = ring.keys.write().await;
        let selfpub = pq::public_key_b64(&q.identity_public)?;
        m.insert(
            id.key_id.clone(),
            TrustedPqKey {
                node_id: c.metadata.node_id.clone(),
                key_id: id.key_id.clone(),
                public_key_b64: selfpub,
                not_before_ms: 0,
                not_after_ms: None,
                revoked: false,
            },
        );
        for (peer, path) in &q.peer_public_keys {
            let pubb = pq::public_key_b64(path)?;
            let kid = pq::key_id_from_public_b64(&pubb)?;
            m.insert(
                kid.clone(),
                TrustedPqKey {
                    node_id: peer.clone(),
                    key_id: kid,
                    public_key_b64: pubb,
                    not_before_ms: 0,
                    not_after_ms: None,
                    revoked: false,
                },
            );
        }
    }
    Ok((id, ring))
}

async fn sync_pq_keyring(st: V6State) {
    let mut t = tokio::time::interval(std::time::Duration::from_millis(500));
    loop {
        t.tick().await;
        let state = st.meta.store.state().await;
        if !state.pq_keys.is_empty() {
            let mut r = st.data.pq_keys.keys.write().await;
            for (k, v) in state.pq_keys {
                r.insert(k, v);
            }
        }
    }
}

type SignedJson = (Vec<u8>, Vec<(&'static str, String)>);
fn signed_json<T: Serialize>(
    st: &ClusterState,
    method: &str,
    path: &str,
    value: &T,
) -> Result<SignedJson> {
    let body = serde_json::to_vec(value)?;
    let id = st.pq_identity.as_ref().context("PQ identity required")?;
    let h = pq::signed_headers(id, method, path, &body)?;
    Ok((body, h))
}

async fn verified_json_signer<T: Serialize>(
    st: &V6State,
    headers: &axum::http::HeaderMap,
    path: &str,
    value: &T,
) -> Option<String> {
    let b = serde_json::to_vec(value).ok()?;
    pq::verify_request(headers, "POST", path, &b, &st.data.pq_keys)
        .await
        .ok()
}

async fn verify_json<T: Serialize>(
    st: &V6State,
    headers: &axum::http::HeaderMap,
    path: &str,
    value: &T,
) -> bool {
    verified_json_signer(st, headers, path, value)
        .await
        .is_some()
}

fn validate_runtime_topology(c: &NodeConfig) -> Result<()> {
    if c.cluster.hosts.len() < 6 {
        anyhow::bail!(
            "Kagi requires at least 6 cluster hosts; configured {}",
            c.cluster.hosts.len()
        );
    }
    for h in &c.cluster.hosts {
        if h.disks.len() < 6 {
            anyhow::bail!(
                "Kagi host {} has {} disks; at least 6 are required",
                h.id,
                h.disks.len()
            );
        }
        for disk in &h.disks {
            anyhow::ensure!(
                cluster::is_path_component(&disk.id),
                "disk ID for host {} must be a single path component",
                h.id
            );
        }
    }
    if !c.cluster.hosts.iter().any(|h| h.id == c.local_host) {
        anyhow::bail!(
            "local_host {} is not present in cluster.hosts",
            c.local_host
        );
    }
    if let Some(ec) = &c.cluster.erasure {
        let layout = erasure::ErasureLayout {
            scheme: ec.scheme,
            data_shards: ec.data_shards,
            parity_shards: ec.parity_shards,
            repair_helpers: ec.repair_helpers,
        };
        layout.validate()?;
        let disks = c.cluster.hosts.iter().map(|h| h.disks.len()).sum::<usize>();
        if layout.n() > disks {
            anyhow::bail!(
                "erasure layout needs {} chunks but topology has only {disks} disks",
                layout.n()
            );
        }
    }
    Ok(())
}

fn validate_join_key(c: &NodeConfig) -> Result<()> {
    use base64::Engine;
    let expected = c
        .cluster
        .join_key_hash_hex
        .as_deref()
        .context("cluster.join_key_hash_hex is required")?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(&c.join_key_b64)
        .context("join_key_b64 must be base64")?;
    if raw.len() != 32 {
        anyhow::bail!("join_key_b64 must decode to 32 bytes");
    }
    if blake3::hash(&raw).to_hex().to_string() != expected {
        anyhow::bail!("join key does not match this keyspace; host admission denied");
    }
    Ok(())
}

fn request_authorized(c: &ClusterConfig, h: &axum::http::HeaderMap) -> bool {
    use base64::Engine;
    let (Some(want), Some(raw)) = (
        c.join_key_hash_hex.as_deref(),
        h.get("x-kagi-join-key").and_then(|x| x.to_str().ok()),
    ) else {
        return false;
    };
    base64::engine::general_purpose::STANDARD
        .decode(raw)
        .ok()
        .map(|v| blake3::hash(&v).to_hex().to_string() == want)
        .unwrap_or(false)
}

fn http_client(c: &NodeConfig) -> Result<reqwest::Client> {
    build_http_client(c, true)
}

fn build_http_client(c: &NodeConfig, internal: bool) -> Result<reqwest::Client> {
    tls::install_pq_provider()?;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-kagi-join-key",
        reqwest::header::HeaderValue::from_str(&c.join_key_b64)?,
    );
    let mut b = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(c.tls.is_some());
    if internal {
        b = b.default_headers(headers);
    } else {
        // Preserve the original signed Host, avoid external proxy servers and
        // never introduce the cluster's private admission credential.
        b = b
            .no_proxy()
            .retry(reqwest::retry::never())
            .http1_only()
            .connect_timeout(std::time::Duration::from_secs(3));
    }
    if let Some(t) = &c.tls {
        b = b
            .min_tls_version(if t.allow_tls12 {
                reqwest::tls::Version::TLS_1_2
            } else {
                reqwest::tls::Version::TLS_1_3
            })
            .max_tls_version(reqwest::tls::Version::TLS_1_3);
    }
    if let Some(t) = &c.tls {
        let ca = reqwest::Certificate::from_pem(&fs::read(&t.ca)?)?;
        let mut pem = fs::read(&t.cert)?;
        pem.extend_from_slice(&fs::read(&t.key)?);
        let id = reqwest::Identity::from_pem(&pem)?;
        if !internal {
            b = b.tls_built_in_root_certs(false);
        }
        b = b.add_root_certificate(ca).identity(id);
    }
    Ok(b.build()?)
}

fn state(
    c: &NodeConfig,
    client: reqwest::Client,
    pq_identity: LocalPqIdentity,
    pq_keys: RuntimeKeyring,
) -> Result<ClusterState> {
    validate_at_rest_keys(&c.cluster)?;
    #[cfg(feature = "quic")]
    let quic = if c.cluster.transport.prefer_quic
        && c.cluster
            .hosts
            .iter()
            .any(|host| host.quic_endpoint.is_some())
    {
        let tls = c
            .tls
            .as_ref()
            .context("QUIC is configured but node TLS/CA configuration is missing")?;
        Some(Arc::new(quic_transport::Client::new(
            &tls.ca,
            c.cluster.transport.max_frame_bytes,
        )?))
    } else {
        None
    };

    Ok(ClusterState {
        cfg: Arc::new(c.cluster.clone()),
        local_host: c.local_host.clone(),
        root: c.data_root.clone(),
        client,
        manifests: Arc::new(RwLock::new(BTreeMap::new())),
        erasure: Arc::new(AdaptiveBackend::new(
            c.cluster.erasure.clone().unwrap_or_default(),
        )),
        pq_identity: Some(pq_identity),
        pq_keys,
        join_key_b64: Some(c.join_key_b64.clone()),
        #[cfg(feature = "quic")]
        quic,
    })
}
#[derive(Clone)]
struct V6State {
    security: security::Security,
    monitor: monitoring::Monitor,
    node_config: Arc<NodeConfig>,
    data: ClusterState,
    meta: RaftNode,
    health: HealthMap,
    recovery: RecoveryConfig,
    gc: GarbageCollectionConfig,
    snapshots: SnapshotConfig,
    maintenance: MaintenanceManager,
    fs_index: FsIndex,
    namespace_lock: Arc<tokio::sync::Mutex<()>>,
    web_console: WebConsoleConfig,
    telemetry: telemetry::TelemetryStore,
    tasks: console_ops::TaskTracker,
    management_lock: Arc<tokio::sync::Mutex<()>>,
    routing_client: reqwest::Client,
    routing_admission: Arc<tokio::sync::Semaphore>,
}

#[derive(Serialize)]
struct ProtectionStatus {
    plan_validated: bool,
    unsafe_two_site: bool,
    keyspace_bits: u8,
    metadata_sites_without_quorum: Vec<String>,
    metadata_budget_validated: Option<bool>,
    metadata_network_paths: Option<&'static str>,
    warnings: Vec<runtime_security::Finding>,
}

/// Raft availability depends on voter placement independently of fragment recovery.
fn protection_status(
    cfg: &NodeConfig,
    membership: Option<&Membership>,
    joint_membership: Option<&raftmeta::JointMembership>,
) -> ProtectionStatus {
    let plan = cfg.cluster.placement_plan.as_ref();
    let unsafe_two_site = plan.is_some_and(PlacementPlan::unsafe_two_site);
    let mut warnings = runtime_security::placement_findings(cfg);
    let fallback =
        Membership::from_local_and_peers(&cfg.metadata.node_id, String::new(), &cfg.metadata.peers);
    let membership = membership.unwrap_or(&fallback);
    let memberships = match joint_membership {
        Some(joint) => vec![&joint.old, &joint.new],
        None => vec![membership],
    };
    let voter_layouts: Vec<_> = memberships
        .into_iter()
        .map(|membership| (membership.quorum(), voter_failure_domains(cfg, membership)))
        .collect();
    let sites: BTreeSet<_> = cfg
        .cluster
        .hosts
        .iter()
        .filter_map(|host| host.site.as_deref())
        .chain(
            voter_layouts
                .iter()
                .flat_map(|(_, voters)| voters.iter().filter_map(|voter| voter.site.as_deref())),
        )
        .collect();
    let mut metadata_sites_without_quorum = Vec::new();
    for site in sites {
        let retains_quorum = voter_layouts.iter().all(|(quorum, voters)| {
            voters
                .iter()
                .filter_map(|voter| voter.site.as_deref())
                .filter(|voter_site| *voter_site != site)
                .count()
                >= *quorum
        });
        if !retains_quorum {
            metadata_sites_without_quorum.push(site.to_string());
        }
    }
    if !metadata_sites_without_quorum.is_empty() {
        warnings.push(runtime_security::finding(
            "integrity.metadata_site_quorum",
            "warning",
            "metadata",
            &format!(
                "Metadata quorum is not guaranteed after losing any of these sites: {}. Objects may become unavailable even when their chunks can be reconstructed.",
                metadata_sites_without_quorum.join(", ")
            ),
            "Place Raft voters in independent failure domains with a surviving majority after each site loss.",
        ));
    }
    let metadata_budget_validated = plan.map(|plan| {
        let mut budget = plan.tolerate.clone();
        budget.disks = 0;
        let result = voter_layouts.iter().try_for_each(|(quorum, voters)| {
            if let Some(voter) = voters.iter().find(|voter| {
                voter.site.is_none()
                    || voter.rack.is_none()
                    || (budget.networks > 0 && voter.networks.is_empty())
            }) {
                anyhow::bail!("Raft voter {} is missing a site, rack, or required modeled network path", voter.id);
            }
            validate_metadata_tolerance(voters, *quorum, &budget)
        });
        if let Err(reason) = result {
            warnings.push(runtime_security::finding(
                "integrity.metadata_failure_budget",
                "warning",
                "metadata",
                &format!("Metadata quorum could not be validated for the plan's concurrent failure budget. {reason:#}"),
                "Review Raft voter placement and network paths against the deployment's site, rack, host, and network failure budget.",
            ));
            false
        } else {
            true
        }
    });
    ProtectionStatus {
        plan_validated: plan.is_some(),
        unsafe_two_site,
        keyspace_bits: if plan.is_some() { KEYSPACE_BITS } else { 64 },
        metadata_sites_without_quorum,
        metadata_budget_validated,
        metadata_network_paths: plan.filter(|plan| plan.tolerate.networks > 0).map(|_| {
            "The check assumes Raft uses the network paths declared in the plan. Live routing and metadata disk failures are outside this check."
        }),
        warnings,
    }
}

fn voter_failure_domains(cfg: &NodeConfig, membership: &Membership) -> Vec<DomainDisk> {
    membership
        .voters
        .values()
        .map(|voter| {
            let host_id = if voter.id == cfg.metadata.node_id {
                cfg.local_host.as_str()
            } else {
                voter.id.as_str()
            };
            let host = cfg.cluster.hosts.iter().find(|host| host.id == host_id);
            let mut network_paths = cfg
                .cluster
                .placement_plan
                .iter()
                .flat_map(|plan| plan.disks.iter())
                .filter(|disk| disk.host == host_id)
                .map(|disk| disk.networks.iter().cloned().collect::<BTreeSet<_>>());
            let networks = network_paths
                .next()
                .map(|paths| {
                    network_paths.fold(paths, |common, paths| {
                        common.intersection(&paths).cloned().collect()
                    })
                })
                .unwrap_or_default()
                .into_iter()
                .collect();
            DomainDisk {
                id: voter.id.clone(),
                host: host_id.into(),
                site: host
                    .and_then(|host| host.site.clone())
                    .or_else(|| voter.site.clone()),
                rack: host
                    .and_then(|host| host.rack.clone())
                    .or_else(|| voter.rack.clone()),
                networks,
            }
        })
        .collect()
}

impl V6State {
    async fn protection_status(&self) -> ProtectionStatus {
        let (membership, joint_membership) = self.meta.store.memberships().await;
        protection_status(
            &self.node_config,
            membership.as_ref(),
            joint_membership.as_ref(),
        )
    }
}

fn print_protection_warnings(status: &ProtectionStatus) {
    for finding in &status.warnings {
        if finding.severity == "critical" && std::io::stderr().is_terminal() {
            eprintln!("\x1b[1;97;41m DANGER \x1b[0m {}", finding.message);
        } else {
            let label = if finding.severity == "critical" {
                "DANGER"
            } else {
                "WARNING"
            };
            eprintln!("{label} {}", finding.message);
        }
    }
}

/// Overlay committed capacity additions on the legacy bootstrap topology.
async fn effective_cluster_config(st: &V6State) -> ClusterConfig {
    let mut c = (*st.data.cfg).clone();
    if c.placement_plan.is_some() {
        return c;
    }
    let ms = st.meta.store.state().await;
    for (host, disks) in ms.capacity_additions {
        if let Some(h) = c.hosts.iter_mut().find(|h| h.id == host) {
            // Older capacity records can contain invalid IDs. Keep them visible
            // through the capacity API and exclude them from active placement.
            for d in disks
                .into_values()
                .filter(|d| cluster::is_path_component(&d.id))
            {
                if let Some(existing) = h.disks.iter_mut().find(|x| x.id == d.id) {
                    *existing = d
                } else {
                    h.disks.push(d)
                }
            }
        }
    }
    c
}

async fn effective_data(st: &V6State) -> ClusterState {
    let mut d = st.data.clone();
    d.cfg = Arc::new(effective_cluster_config(st).await);
    d
}

/// Wait for the Raft proposal and its quorum barrier before acknowledging a mutation.
async fn committed(st: &V6State, cmd: MetadataCommand) -> Result<u64> {
    let i = st.meta.propose(cmd).await?;
    st.meta.linearizable_barrier(i).await?;
    Ok(i)
}

// Filesystem namespace, ACL, and decentralized-index operations
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MkdirRequest {
    #[serde(default)]
    acl: Option<ObjectAcl>,
}

fn default_acl(headers: &axum::http::HeaderMap) -> ObjectAcl {
    let owner = headers
        .get("x-kagi-unix-uid")
        .and_then(|v| v.to_str().ok())
        .map(|v| format!("unix:{v}"))
        .or_else(|| {
            headers
                .get("x-kagi-ad-sid")
                .and_then(|v| v.to_str().ok())
                .map(|v| format!("ad:{v}"))
        })
        .unwrap_or_else(|| "unix:0".into());
    let group = headers
        .get("x-kagi-unix-gids")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| format!("unix-group:{}", v.trim()))
        .or_else(|| {
            headers
                .get("x-kagi-ad-group-sids")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(|v| format!("ad-group:{}", v.trim()))
        })
        .unwrap_or_else(|| "unix-group:0".into());
    acl_for_principals(owner, group)
}

fn acl_for_principals(owner: String, group: String) -> ObjectAcl {
    use std::collections::BTreeSet;
    let all = [
        "read_data",
        "write_data",
        "append_data",
        "read_named_attrs",
        "write_named_attrs",
        "execute",
        "delete_child",
        "read_attributes",
        "write_attributes",
        "delete",
        "read_acl",
        "write_acl",
        "write_owner",
        "synchronize",
    ]
    .into_iter()
    .map(String::from)
    .collect::<BTreeSet<_>>();
    let read = [
        "read_data",
        "read_named_attrs",
        "execute",
        "read_attributes",
        "read_acl",
        "synchronize",
    ]
    .into_iter()
    .map(String::from)
    .collect::<BTreeSet<_>>();
    ObjectAcl {
        owner,
        group,
        entries: vec![
            Ace {
                ace_type: "allow".into(),
                who: "OWNER@".into(),
                permissions: all,
                flags: BTreeSet::new(),
            },
            Ace {
                ace_type: "allow".into(),
                who: "GROUP@".into(),
                permissions: read.clone(),
                flags: BTreeSet::new(),
            },
            Ace {
                ace_type: "allow".into(),
                who: "EVERYONE@".into(),
                permissions: read,
                flags: BTreeSet::new(),
            },
        ],
    }
}

fn parent_key_for(key: &str) -> Option<String> {
    let k = key.trim_matches('/');
    k.rsplit_once('/')
        .map(|(p, _)| p.to_string())
        .filter(|p| !p.is_empty())
        .or_else(|| if k.is_empty() { None } else { Some("/".into()) })
}

fn name_for(key: &str) -> String {
    let k = key.trim_matches('/');
    if k.is_empty() {
        "/".into()
    } else {
        k.rsplit('/').next().unwrap_or(k).to_string()
    }
}

/// Stage a new parent manifest containing the child. The caller publishes both manifests.
async fn prepare_parent_directory(
    st: &V6State,
    child: &ObjectManifest,
) -> Result<Option<ObjectManifest>> {
    let Some(cfs) = &child.fs else {
        return Ok(None);
    };
    let Some(pk) = &cfs.parent_key else {
        return Ok(None);
    };
    let Some(parent) = st.meta.store.get(pk).await else {
        return Ok(None);
    };
    let Some(mut pfs) = parent.fs.clone() else {
        return Ok(None);
    };
    if pfs.object_type != FsObjectType::Directory {
        return Ok(None);
    }
    pfs.children.retain(|c| c.key != child.key);
    pfs.children.push(ChildRef {
        name: cfs.name.clone(),
        object_id: child.object_id.clone(),
        key: child.key.clone(),
        object_type: cfs.object_type.clone(),
    });
    pfs.children.sort_by(|a, b| a.name.cmp(&b.name));
    pfs.contents = pfs.children.iter().map(|c| c.key.clone()).collect();
    Ok(Some(
        put_filesystem_object(
            &st.data,
            pk,
            &[],
            Some(&st.health),
            parent.worm.clone(),
            pfs,
        )
        .await?,
    ))
}

/// Serialize sibling updates while staging and committing the child and parent together.
/// The local search index follows the committed namespace transaction.
async fn commit_child_parent(st: &V6State, child: ObjectManifest) -> Result<u64> {
    let _guard = st.namespace_lock.lock().await;
    let parent = prepare_parent_directory(st, &child).await?;
    let mut mutations = vec![NamespaceMutation::PutManifest {
        key: child.key.clone(),
        manifest: Box::new(child.clone()),
    }];
    if let Some(pm) = parent.clone() {
        mutations.push(NamespaceMutation::PutManifest {
            key: pm.key.clone(),
            manifest: Box::new(pm.clone()),
        });
    }
    let txid = uuid::Uuid::new_v4().to_string();
    let idx = committed(
        st,
        MetadataCommand::NamespaceTransaction { txid, mutations },
    )
    .await?;
    index_manifest(st, &child).await;
    if let Some(pm) = parent {
        index_manifest(st, &pm).await;
    }
    Ok(idx)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SetAclRequest {
    acl: ObjectAcl,
}

async fn fs_set_acl(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<SetAclRequest>,
) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let Some(old) = st.meta.store.get(&key).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(mut fs) = old.fs.clone() else {
        return (StatusCode::CONFLICT, "object has no filesystem metadata").into_response();
    };
    if !AuthIdentity::from_headers(&headers).allows(&fs.acl, "write_acl") {
        return StatusCode::FORBIDDEN.into_response();
    }
    fs.acl = req.acl;
    let data = if fs.object_type == FsObjectType::File {
        match get_object_version(&st.data, &old).await {
            Ok(v) => v,
            Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
        }
    } else {
        vec![]
    };
    match put_filesystem_object(
        &st.data,
        &key,
        &data,
        Some(&st.health),
        old.worm.clone(),
        fs,
    )
    .await
    {
        Ok(m) => match committed(
            &st,
            MetadataCommand::PutManifest {
                key: key.clone(),
                manifest: m.clone(),
            },
        )
        .await
        {
            Ok(_) => {
                index_manifest(&st, &m).await;
                Json(m).into_response()
            }
            Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
        },
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn index_manifest(st: &V6State, m: &ObjectManifest) {
    if let Some(fs) = &m.fs {
        let _ = st
            .fs_index
            .upsert(IndexEntry {
                path: fs.path.clone(),
                key: m.key.clone(),
                object_id: m.object_id.clone(),
                version: m.version,
                object_type: fs.object_type.clone(),
                parent_key: fs.parent_key.clone(),
                acl: fs.acl.clone(),
                updated_ms: now_ms(),
                origin: st.data.local_host.clone(),
            })
            .await;
    }
}

async fn fs_mkdir(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<MkdirRequest>,
) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let acl = req.acl.unwrap_or_else(|| default_acl(&headers));
    let parent_key = parent_key_for(&key);
    let parent = match &parent_key {
        Some(p) => st.meta.store.get(p).await,
        None => None,
    };
    if let Some(p) = &parent {
        if p.fs.as_ref().map(|f| f.object_type.clone()) != Some(FsObjectType::Directory) {
            return (StatusCode::CONFLICT, "parent is not a directory").into_response();
        }
        let id = AuthIdentity::from_headers(&headers);
        if !id.allows(&p.fs.as_ref().unwrap().acl, "write_data")
            && !id.allows(&p.fs.as_ref().unwrap().acl, "append_data")
        {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let old_privileged = st
        .meta
        .store
        .get(&key)
        .await
        .and_then(|m| m.fs)
        .is_some_and(|m| m.privileged);
    let privileged = headers
        .get("x-kagi-privileged")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "true")
        .unwrap_or(old_privileged);
    let fs = FsMetadata {
        privileged,
        object_type: FsObjectType::Directory,
        name: name_for(&key),
        path: format!("/{}", key.trim_matches('/')),
        parent_object_id: parent.as_ref().map(|m| m.object_id.clone()),
        parent_key: parent_key.clone(),
        children: vec![],
        contents: vec![],
        acl,
    };
    match put_filesystem_object(
        &st.data,
        &key,
        &[],
        Some(&st.health),
        WormPolicy::default(),
        fs,
    )
    .await
    {
        Ok(m) => match commit_child_parent(&st, m.clone()).await {
            Ok(_) => (StatusCode::CREATED, Json(m)).into_response(),
            Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
        },
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn fs_index_get(State(st): State<V6State>) -> impl IntoResponse {
    Json(st.fs_index.snapshot().await)
}

async fn fs_index_merge(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Json(snap): Json<IndexSnapshot>,
) -> impl IntoResponse {
    if !verify_json(&st, &headers, "/internal/v1/fs-index/merge", &snap).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !request_authorized(&st.data.cfg, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match st.fs_index.merge(snap).await {
        Ok(n) => Json(serde_json::json!( {
            "merged":n
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn fs_reconstruct(State(st): State<V6State>, Path(key): Path<String>) -> impl IntoResponse {
    let state = st.meta.store.state().await;
    let Some(leaf) = state.manifests.get(&key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match reconstruct_bottom_up(leaf, &state.manifests) {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::CONFLICT, e.to_string()).into_response(),
    }
}

async fn gossip_fs_index(st: V6State) {
    let mut t = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        t.tick().await;
        let snap = st.fs_index.snapshot().await;
        for h in &st.data.cfg.hosts {
            if h.id == st.data.local_host {
                continue;
            }
            if let Ok((body, auth)) =
                signed_json(&st.data, "POST", "/internal/v1/fs-index/merge", &snap)
            {
                let b = st
                    .data
                    .client
                    .post(format!(
                        "{}/internal/v1/fs-index/merge",
                        h.endpoint.trim_end_matches('/')
                    ))
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body);
                let _ = pq::apply_headers(b, auth).send().await;
            }
        }
    }
}
/// Resolve native directory-backed Unix groups and optional AD SID principals.
async fn identity_resolve(Path(user): Path<String>) -> impl IntoResponse {
    match identity::resolve(user).await {
        Ok(identity) => Json(identity).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

// Joint-consensus membership and post-quantum key administration
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MembershipRequest {
    action: String,
    scope: String,
    id: String,
    #[serde(default)]
    members: Vec<RaftPeer>,
}

async fn membership_change(
    State(st): State<V6State>,
    Json(req): Json<MembershipRequest>,
) -> impl IntoResponse {
    let _guard = st.management_lock.lock().await;
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let state = st.meta.store.state().await;
    let mut m = if let Some(x) = state.membership {
        x
    } else {
        let mut voters = BTreeMap::new();
        voters.insert(
            st.data.local_host.clone(),
            RaftPeer {
                id: st.data.local_host.clone(),
                endpoint: String::new(),
                site: None,
                rack: None,
                pq_public_key_b64: None,
            },
        );
        for p in &st.meta.status().await.voters {
            if p != &st.data.local_host {
                if let Some(h) = st.data.cfg.hosts.iter().find(|h| &h.id == p) {
                    voters.insert(
                        p.clone(),
                        RaftPeer {
                            id: p.clone(),
                            endpoint: h.endpoint.clone(),
                            site: h.site.clone(),
                            rack: h.rack.clone(),
                            pq_public_key_b64: None,
                        },
                    );
                }
            }
        }
        Membership { voters }
    };
    let changed: Result<()> = match (req.action.as_str(), req.scope.as_str()) {
        ("add", "node") => for_member_add(&st, &mut m, req.members.into_iter().next()).await,
        ("add", "rack") | ("add", "site") => {
            for x in req.members {
                if let Err(e) = for_member_add(&st, &mut m, Some(x)).await {
                    return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
                }
            }
            Ok(())
        }
        ("remove", "node") => {
            m.voters.remove(&req.id);
            Ok(())
        }
        ("remove", "rack") => {
            m.voters
                .retain(|_, p| p.rack.as_deref() != Some(req.id.as_str()));
            Ok(())
        }
        ("remove", "site") => {
            m.voters
                .retain(|_, p| p.site.as_deref() != Some(req.id.as_str()));
            Ok(())
        }
        _ => Err(anyhow::anyhow!(
            "action must be add/remove and scope node/rack/site"
        )),
    };
    if let Err(e) = changed {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    if m.voters.is_empty() {
        return (StatusCode::BAD_REQUEST, "membership may not be empty").into_response();
    }
    match st.meta.change_membership(m).await {
        Ok((a, b)) => Json(serde_json::json!( {
            "joint_index":a,"final_index":b
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn for_member_add(st: &V6State, m: &mut Membership, member: Option<RaftPeer>) -> Result<()> {
    let p = member.context("member required")?;
    if p.endpoint.is_empty() {
        anyhow::bail!("member endpoint required")
    };
    if let Some(pubk) = &p.pq_public_key_b64 {
        let kid = pq::key_id_from_public_b64(pubk)?;
        let key = TrustedPqKey {
            node_id: p.id.clone(),
            key_id: kid,
            public_key_b64: pubk.clone(),
            not_before_ms: now_ms(),
            not_after_ms: None,
            revoked: false,
        };
        st.meta
            .propose(MetadataCommand::RotatePqKey {
                key,
                retiring: None,
            })
            .await?;
    }
    m.voters.insert(p.id.clone(), p);
    Ok(())
}
#[derive(Debug, Clone, Serialize, Deserialize)] // ML-DSA trust rotation/revocation is committed through Raft so every voter
                                                // evaluates the same active and retiring key set.
struct RotatePqRequest {
    node_id: String,
    public_key_b64: String,
    #[serde(default)]
    retire_key_id: Option<String>,
    #[serde(default = "default_pq_grace")]
    grace_ms: u64,
}

fn default_pq_grace() -> u64 {
    300_000
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RevokePqRequest {
    key_id: String,
}

async fn pq_rotate(
    State(st): State<V6State>,
    Json(req): Json<RotatePqRequest>,
) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let kid = match pq::key_id_from_public_b64(&req.public_key_b64) {
        Ok(x) => x,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let now = now_ms();
    let key = TrustedPqKey {
        node_id: req.node_id,
        key_id: kid.clone(),
        public_key_b64: req.public_key_b64,
        not_before_ms: now,
        not_after_ms: None,
        revoked: false,
    };
    let retire_after = req
        .retire_key_id
        .as_ref()
        .map(|_| now.saturating_add(req.grace_ms as u128));
    let retiring = if let Some(oldid) = &req.retire_key_id {
        let mut old = st.data.pq_keys.keys.read().await.get(oldid).cloned();
        if let Some(ref mut k) = old {
            k.not_after_ms = retire_after;
        }
        old
    } else {
        None
    };
    match st
        .meta
        .propose(MetadataCommand::RotatePqKey { key, retiring })
        .await
    {
        Ok(i) => Json(serde_json::json!( {
            "key_id":kid,"raft_index":i,"old_key_valid_until_ms":retire_after
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn pq_revoke(
    State(st): State<V6State>,
    Json(req): Json<RevokePqRequest>,
) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    match st
        .meta
        .propose(MetadataCommand::RevokePqKey {
            key_id: req.key_id,
            revoked_at_ms: now_ms(),
        })
        .await
    {
        Ok(i) => Json(serde_json::json!( {
            "raft_index":i
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn pq_keys_get(State(st): State<V6State>) -> impl IntoResponse {
    Json(st.meta.store.state().await.pq_keys)
}

async fn raft_vote(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Json(req): Json<VoteRequest>,
) -> impl IntoResponse {
    if headers.get("x-kagi-pq-node").and_then(|v| v.to_str().ok())
        != Some(req.candidate_id.as_str())
        || !verify_json(&st, &headers, "/internal/v1/raft/vote", &req).await
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !request_authorized(&st.data.cfg, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match st.meta.request_vote(req).await {
        Ok(x) => Json(x).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn raft_append(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Json(req): Json<AppendRequest>,
) -> impl IntoResponse {
    if headers.get("x-kagi-pq-node").and_then(|v| v.to_str().ok()) != Some(req.leader_id.as_str())
        || !verify_json(&st, &headers, "/internal/v1/raft/append", &req).await
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !request_authorized(&st.data.cfg, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match st.meta.append_entries(req).await {
        Ok(x) => Json(x).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn raft_status(State(st): State<V6State>) -> impl IntoResponse {
    let mut status = serde_json::json!(st.meta.status().await);
    status["protection"] = serde_json::json!(st.protection_status().await);
    Json(status)
}

async fn meta_get(State(st): State<V6State>, Path(key): Path<String>) -> impl IntoResponse {
    match st.meta.store.get(&key).await {
        Some(m) => Json(m).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn v6_put(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let identity = AuthIdentity::from_headers(&headers);
    let acl = default_acl(&headers);
    v6_put_as(st, key, headers, body, identity, acl, false).await
}

async fn v6_put_as(
    st: V6State,
    key: String,
    headers: axum::http::HeaderMap,
    body: Bytes,
    identity: AuthIdentity,
    acl: ObjectAcl,
    console: bool,
) -> Response {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return (
            StatusCode::TEMPORARY_REDIRECT,
            format!(
                "not raft leader; status={:?}",
                st.meta.status().await.leader
            ),
        )
            .into_response();
    }
    let explicit_worm = headers.contains_key("x-kagi-retention-mode")
        || headers.contains_key("x-kagi-retain-until-ms")
        || headers.contains_key("x-kagi-legal-hold");
    let requested_mode = match headers
        .get("x-kagi-retention-mode")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("none")
    {
        "governance" => RetentionMode::Governance,
        "compliance" => RetentionMode::Compliance,
        _ => RetentionMode::None,
    };
    let requested_until = headers
        .get("x-kagi-retain-until-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u128>().ok());
    let requested_hold = headers
        .get("x-kagi-legal-hold")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on"))
        .unwrap_or(false);
    let bucket_name = key.trim_matches('/').split('/').next().unwrap_or("");
    let bucket_default = st
        .meta
        .store
        .state()
        .await
        .buckets
        .get(bucket_name)
        .map(|b| b.default_worm.clone())
        .unwrap_or_default();
    let worm = if explicit_worm {
        WormPolicy {
            mode: requested_mode,
            retain_until_unix_ms: requested_until,
            legal_hold: requested_hold,
        }
    } else {
        bucket_default
    };
    let parent_key = parent_key_for(&key);
    let parent = match &parent_key {
        Some(p) => st.meta.store.get(p).await,
        None => None,
    };
    if let Some(p) = &parent {
        if let Some(pfs) = &p.fs {
            if !identity.allows(&pfs.acl, "write_data") && !identity.allows(&pfs.acl, "append_data")
            {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }
    let old_fs = st.meta.store.get(&key).await.and_then(|m| m.fs);
    // Console users cannot replace a native ACL or overwrite a namespace directory.
    // Native clients retain their existing gateway-provided identity/header contract.
    if console {
        if let Some(old) = &old_fs {
            if old.object_type != FsObjectType::File {
                return (StatusCode::CONFLICT, "cannot upload over a directory").into_response();
            }
            if !identity.allows(&old.acl, "write_data") {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }
    let old_privileged = old_fs.as_ref().is_some_and(|m| m.privileged);
    let acl = if console {
        old_fs.map(|old| old.acl).unwrap_or(acl)
    } else {
        acl
    };
    let privileged = headers
        .get("x-kagi-privileged")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "true")
        .unwrap_or(old_privileged);
    let fs = FsMetadata {
        privileged,
        object_type: FsObjectType::File,
        name: name_for(&key),
        path: format!("/{}", key.trim_matches('/')),
        parent_object_id: parent.as_ref().map(|m| m.object_id.clone()),
        parent_key,
        children: vec![],
        contents: vec![],
        acl,
    };
    let data = effective_data(&st).await;
    match put_filesystem_object(&data, &key, &body, Some(&st.health), worm, fs).await {
        Ok(m) => match commit_child_parent(&st, m.clone()).await {
            Ok(_) => (StatusCode::OK, Json(m)).into_response(),
            Err(e) => (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("data written but namespace transaction failed: {e}"),
            )
                .into_response(),
        },
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn v6_get(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    v6_get_as(st, key, AuthIdentity::from_headers(&headers), None).await
}

async fn v6_get_as(
    st: V6State,
    key: String,
    identity: AuthIdentity,
    max_bytes: Option<u64>,
) -> Response {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let Some(m) = st.meta.store.get(&key).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(fs) = &m.fs {
        if !identity.allows(&fs.acl, "read_data") {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    if max_bytes.is_some_and(|maximum| m.bytes > maximum) {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "object exceeds console download limit; use the native client",
        )
            .into_response();
    }
    match get_object_version(&st.data, &m).await {
        Ok(bytes) => (StatusCode::OK, bytes).into_response(),
        Err(error) => (StatusCode::NOT_FOUND, error.to_string()).into_response(),
    }
}

async fn v6_get_version(
    State(st): State<V6State>,
    Path((version, key)): Path<(u64, String)>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    match st.meta.store.get_version(&key, version).await {
        Some(m) => match get_object_version(&st.data, &m).await {
            Ok(v) => (StatusCode::OK, v).into_response(),
            Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
        },
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn v6_versions(State(st): State<V6State>, Path(key): Path<String>) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    Json(st.meta.store.versions(&key).await).into_response()
}

async fn v6_delete(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    v6_delete_as(st, key, AuthIdentity::from_headers(&headers), false).await
}

async fn v6_delete_as(st: V6State, key: String, identity: AuthIdentity, console: bool) -> Response {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return leader_routing::not_admitted("Raft leadership changed before DELETE admission");
    }
    if let Some(m) = st.meta.store.get(&key).await {
        if let Some(fs) = &m.fs {
            if console && fs.object_type != FsObjectType::File {
                return (
                    StatusCode::CONFLICT,
                    "cannot delete a directory from the object console",
                )
                    .into_response();
            }
            if !identity.allows(&fs.acl, "delete") {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    } else if console {
        return StatusCode::NOT_FOUND.into_response();
    }
    let v = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    match committed(
        &st,
        MetadataCommand::PutDeleteMarker {
            key,
            version: v,
            created_unix_ms: v as u128 / 1_000_000,
        },
    )
    .await
    {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn v6_delete_version(
    State(st): State<V6State>,
    Path((version, key)): Path<(u64, String)>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let Some(m) = st.meta.store.get_version(&key, version).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let bypass = headers
        .get("x-kagi-bypass-governance")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if m.worm.legal_hold {
        return (StatusCode::LOCKED, "version is under legal hold").into_response();
    }
    if m.worm
        .retain_until_unix_ms
        .map(|x| x > now)
        .unwrap_or(false)
    {
        match m.worm.mode {
            RetentionMode::Compliance => {
                return (StatusCode::LOCKED, "compliance retention is active").into_response()
            }
            RetentionMode::Governance if !bypass => {
                return (
                    StatusCode::LOCKED,
                    "governance retention is active; privileged bypass required",
                )
                    .into_response()
            }
            _ => {}
        }
    }
    let deleted_at = now;
    let eligible_after = deleted_at.saturating_add(st.gc.grace_period_ms as u128);
    match committed(
        &st,
        MetadataCommand::DeleteManifest {
            key,
            version,
            deleted_at_unix_ms: deleted_at,
            eligible_after_unix_ms: eligible_after,
        },
    )
    .await
    {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_list(State(st): State<V6State>) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    Json(st.meta.store.state().await.volumes).into_response()
}

async fn volume_get(State(st): State<V6State>, Path(id): Path<String>) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    match st.meta.store.state().await.volumes.get(&id).cloned() {
        Some(v) => Json(v).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
/// Return the small metadata envelope needed by block frontends without serializing every extent manifest.
async fn volume_info(State(st): State<V6State>, Path(id): Path<String>) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    match st.meta.store.state().await.volumes.get(&id) {
        Some(v) => Json(serde_json::json!({
            "id": v.id,
            "name": v.name,
            "size_bytes": v.size_bytes,
            "logical_block_bytes": v.logical_block_bytes,
            "extent_bytes": v.extent_bytes,
            "generation": v.generation,
            "read_only": v.read_only,
            "thin_provisioned": v.thin_provisioned,
            "allocated_extents": v.extents.len()
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
/// Delete only an empty volume. Extents must be explicitly reclaimed before deleting metadata.
async fn volume_delete(State(st): State<V6State>, Path(id): Path<String>) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let _serial = st.namespace_lock.lock().await;
    let Some(volume) = st.meta.store.state().await.volumes.get(&id).cloned() else {
        return StatusCode::NO_CONTENT.into_response();
    };
    if volume.persistent_reservation.reservation.is_some()
        || !volume.persistent_reservation.registrations.is_empty()
    {
        return (
            StatusCode::CONFLICT,
            "volume is still attached or has persistent-reservation registrations",
        )
            .into_response();
    }
    if !volume.extents.is_empty() {
        return (
            StatusCode::CONFLICT,
            "volume contains allocated extents; reclaim data before deleting the volume",
        )
            .into_response();
    }
    match committed(&st, MetadataCommand::DeleteVolume { id }).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_create(
    State(st): State<V6State>,
    Json(req): Json<VolumeCreate>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    if let Err(e) = block::validate_create(&req) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    // Serialize ID/name uniqueness checks with deletes and block writes.
    let _serial = st.namespace_lock.lock().await;
    let id = req
        .id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let state = st.meta.store.state().await;
    if state.volumes.contains_key(&id) {
        return (StatusCode::CONFLICT, "volume ID already exists").into_response();
    }
    if state
        .volumes
        .values()
        .any(|existing| existing.name == req.name)
    {
        return (StatusCode::CONFLICT, "volume name already exists").into_response();
    }
    drop(state);
    let v = VolumeRecord {
        id: id.clone(),
        name: req.name,
        size_bytes: req.size_bytes,
        logical_block_bytes: req.logical_block_bytes,
        extent_bytes: req.extent_bytes,
        generation: 0,
        created_at_unix_ms: now_ms(),
        read_only: false,
        thin_provisioned: req.thin_provisioned,
        scsi: block::make_scsi_identity(&id),
        presentations: req.presentations,
        extents: BTreeMap::new(),
        persistent_reservation: Default::default(),
    };
    match committed(&st, MetadataCommand::CreateVolume { volume: v.clone() }).await {
        Ok(i) => (
            StatusCode::CREATED,
            Json(serde_json::json!( {
                "volume":v,"raft_index":i
            }
            )),
        )
            .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_read(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Path((id, offset, length)): Path<(String, u64, u64)>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let Some(v) = st.meta.store.state().await.volumes.get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if block::presentation_requires_reservation(&v.presentations)
        && v.persistent_reservation.reservation.is_none()
    {
        return (
            StatusCode::CONFLICT,
            "Kubernetes volume has no active persistent reservation",
        )
            .into_response();
    }
    let initiator = headers
        .get("x-kagi-initiator")
        .and_then(|x| x.to_str().ok());
    if !block::pr_allows_read(&v.persistent_reservation, initiator) {
        return (StatusCode::CONFLICT, "SCSI reservation conflict").into_response();
    }
    let data = effective_data(&st).await;
    match block::read_range(&data, &v, offset, length).await {
        Ok(b) => (StatusCode::OK, b).into_response(),
        Err(e) => (StatusCode::RANGE_NOT_SATISFIABLE, e.to_string()).into_response(),
    }
}

/// Hold the namespace lock from the volume lookup through the extent-map commit. A
/// competing write would otherwise stage from the same generation.
async fn volume_write(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Path((id, offset)): Path<(String, u64)>,
    body: Bytes,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let _serial = st.namespace_lock.lock().await;
    let Some(v) = st.meta.store.state().await.volumes.get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if v.read_only {
        return (StatusCode::FORBIDDEN, "volume is read-only").into_response();
    }
    if block::presentation_requires_reservation(&v.presentations)
        && v.persistent_reservation.reservation.is_none()
    {
        return (
            StatusCode::CONFLICT,
            "Kubernetes volume has no active persistent reservation",
        )
            .into_response();
    }
    let initiator = headers
        .get("x-kagi-initiator")
        .and_then(|x| x.to_str().ok());
    if !block::pr_allows_write(&v.persistent_reservation, initiator) {
        return (StatusCode::CONFLICT, "SCSI reservation conflict").into_response();
    }
    let generation = v.generation.saturating_add(1);
    let data = effective_data(&st).await;
    let extents = match block::stage_write(&data, &v, offset, &body, generation).await {
        Ok(x) => x,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    match committed(
        &st,
        MetadataCommand::CommitVolumeWrite {
            id: id.clone(),
            generation,
            extents,
        },
    )
    .await
    {
        Ok(i) => Json(serde_json::json!( {
            "id":id,"generation":generation,"raft_index":i,"bytes":body.len()
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_readonly(
    State(st): State<V6State>,
    Path(id): Path<String>,
    Json(v): Json<serde_json::Value>,
) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let ro = v.get("read_only").and_then(|x| x.as_bool()).unwrap_or(true);
    match committed(
        &st,
        MetadataCommand::SetVolumeReadOnly { id, read_only: ro },
    )
    .await
    {
        Ok(i) => Json(serde_json::json!( {
            "raft_index":i,"read_only":ro
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_resize(
    State(st): State<V6State>,
    Path(id): Path<String>,
    Json(v): Json<serde_json::Value>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let Some(size) = v.get("size_bytes").and_then(|x| x.as_u64()) else {
        return (StatusCode::BAD_REQUEST, "size_bytes required").into_response();
    };
    let Some(cur) = st.meta.store.state().await.volumes.get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if size < cur.size_bytes {
        return (StatusCode::BAD_REQUEST, "online shrink is not supported").into_response();
    }
    match committed(
        &st,
        MetadataCommand::ResizeVolume {
            id,
            size_bytes: size,
        },
    )
    .await
    {
        Ok(i) => Json(serde_json::json!( {
            "raft_index":i,"size_bytes":size
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_unmap(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Path((id, offset, length)): Path<(String, u64, u64)>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let _serial = st.namespace_lock.lock().await;
    let Some(v) = st.meta.store.state().await.volumes.get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if v.read_only {
        return (StatusCode::FORBIDDEN, "volume is read-only").into_response();
    }
    if block::presentation_requires_reservation(&v.presentations)
        && v.persistent_reservation.reservation.is_none()
    {
        return (
            StatusCode::CONFLICT,
            "Kubernetes volume has no active persistent reservation",
        )
            .into_response();
    }
    let initiator = headers
        .get("x-kagi-initiator")
        .and_then(|x| x.to_str().ok());
    if !block::pr_allows_write(&v.persistent_reservation, initiator) {
        return (StatusCode::CONFLICT, "SCSI reservation conflict").into_response();
    }
    let generation = v.generation.saturating_add(1);
    let data = effective_data(&st).await;
    let (remove, replace) = match block::stage_unmap(&data, &v, offset, length, generation).await {
        Ok(x) => x,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    match committed(
        &st,
        MetadataCommand::UnmapVolume {
            id,
            generation,
            remove,
            replace,
        },
    )
    .await
    {
        Ok(i) => Json(serde_json::json!( {
            "raft_index":i,"generation":generation
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn volume_pr_in(State(st): State<V6State>, Path(id): Path<String>) -> impl IntoResponse {
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    match st.meta.store.state().await.volumes.get(&id).cloned() {
        Some(v) => Json(block::PrIn {
            generation: v.persistent_reservation.generation,
            registrations: v.persistent_reservation.registrations,
            reservation: v.persistent_reservation.reservation,
        })
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn volume_pr_out(
    State(st): State<V6State>,
    Path(id): Path<String>,
    Json(op): Json<PrOut>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let _serial = st.namespace_lock.lock().await;
    let Some(v) = st.meta.store.state().await.volumes.get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut trial = v.persistent_reservation.clone();
    if let Err(e) = block::apply_pr_out(&mut trial, &op) {
        return (StatusCode::CONFLICT, e.to_string()).into_response();
    }
    match committed(
        &st,
        MetadataCommand::PersistentReserveOut {
            id,
            expected_generation: v.persistent_reservation.generation,
            op,
        },
    )
    .await
    {
        Ok(i) => Json(serde_json::json!( {
            "raft_index":i,"pr_generation":trial.generation
        }
        ))
        .into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}
#[cfg(feature = "scsi-target")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrCdbRequest {
    cdb: Vec<u8>,
    #[serde(default)]
    parameters: Vec<u8>,
    initiator: String,
}

/// Administrative target bridge for SCSI PR CDBs. Uses the existing replicated
/// reservation transaction, including conflict checks and generation fencing.
#[cfg(feature = "scsi-target")]
async fn volume_pr_cdb(
    State(st): State<V6State>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<PrCdbRequest>,
) -> Response {
    if console_auth(&st, &headers, true).is_none() {
        return webui::unauthorized();
    }
    if req.initiator.is_empty() || req.initiator.len() > 1024 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match req.cdb.first() {
        Some(&scsi_pr::OP_PERSISTENT_RESERVE_OUT) => {
            match scsi_pr::decode_pr_out(&req.cdb, &req.parameters, &req.initiator) {
                Ok(op) => volume_pr_out(State(st), Path(id), Json(op))
                    .await
                    .into_response(),
                Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
            }
        }
        Some(&scsi_pr::OP_PERSISTENT_RESERVE_IN) => {
            let index = st.meta.status().await.commit_index;
            if st.meta.linearizable_barrier(index).await.is_err() {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            let Some(v) = st.meta.store.state().await.volumes.get(&id).cloned() else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let state = block::PrIn {
                generation: v.persistent_reservation.generation,
                registrations: v.persistent_reservation.registrations,
                reservation: v.persistent_reservation.reservation,
            };
            match scsi_pr::encode_pr_in(&req.cdb, &state) {
                Ok(bytes) => (
                    [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
                    bytes,
                )
                    .into_response(),
                Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
            }
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Select a local replica from the applied fence and build its path from the
/// committed metadata after rechecking retention and live references.
fn gc_delete_path(
    ms: &raftmeta::MetadataState,
    req: &GcDeleteRequest,
    local_host: &str,
    root: &std::path::Path,
    now: u128,
) -> Option<PathBuf> {
    let g = ms.garbage.get(&req.garbage_id)?;
    if req.fence_index == 0
        || ms.applied_index < req.fence_index
        || g.fence_index != req.fence_index
        || g.id != req.garbage_id
        || g.manifest.object_id != req.object_id
        || g.version != req.version
        || g.manifest.version != req.version
        || g.eligible_after_unix_ms > now
        || g.manifest.worm.immutable(now)
    {
        return None;
    }
    let matches =
        |m: &ObjectManifest| m.object_id == g.manifest.object_id && m.version == g.version;
    if ms.manifests.values().any(matches)
        || ms.versions.values().flatten().any(matches)
        || ms
            .s3_uploads
            .values()
            .any(|u| u.parts.values().any(|p| matches(&p.manifest)))
        || ms.snapshots.values().any(|snapshot| {
            snapshot.objects.values().any(|object| {
                ((snapshot.mode != SnapshotMode::Archived || object.archived.is_none())
                    && matches(&object.source))
                    || object.archived.as_ref().is_some_and(matches)
            })
        })
    {
        return None;
    }
    let (chunk, replica) = normalize_chunks(&g.manifest)
        .into_iter()
        .filter(|chunk| chunk.chunk == req.fragment)
        .flat_map(|chunk| {
            chunk
                .replicas
                .into_iter()
                .map(move |replica| (chunk.chunk, replica))
        })
        .find(|(_, replica)| replica.host == local_host && replica.disk == req.disk)?;

    // Check the committed record as well as newly admitted disks. Older state may
    // have been written before disk IDs were required to be single path components.
    let object_id = g.manifest.object_id.as_str();
    if !cluster::is_path_component(&replica.disk)
        || !cluster::is_path_component(object_id)
        || !object_id.get(..2).is_some_and(cluster::is_path_component)
        || !object_id.get(2..4).is_some_and(cluster::is_path_component)
    {
        return None;
    }
    Some(fragment_path(
        root,
        &replica.disk,
        object_id,
        g.version,
        chunk,
    ))
}

async fn gc_delete_in(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Json(req): Json<GcDeleteRequest>,
) -> impl IntoResponse {
    let Some(signer) = verified_json_signer(&st, &headers, "/internal/v1/gc/delete", &req).await
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !request_authorized(&st.data.cfg, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let status = st.meta.status().await;
    if status.term != req.term
        || signer != req.leader_id
        || status.leader.as_deref() != Some(signer.as_str())
    {
        return (StatusCode::CONFLICT, "stale or non-leader GC fence").into_response();
    }
    let ms = st.meta.store.state().await;
    let Some(path) = gc_delete_path(&ms, &req, &st.data.local_host, &st.data.root, now_ms()) else {
        return (
            StatusCode::CONFLICT,
            "GC fence does not authorize this unreferenced, retention-eligible local replica",
        )
            .into_response();
    };
    match tokio::fs::remove_file(path).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn gc_status(State(st): State<V6State>) -> impl IntoResponse {
    let state = st.meta.store.state().await;
    Json(state.garbage).into_response()
}

async fn delete_gc_replica(
    st: &V6State,
    g: &GarbageRecord,
    chunk: u32,
    r: &FragmentReplica,
    term: u64,
) -> Result<()> {
    let req = GcDeleteRequest {
        term,
        leader_id: st.meta.node_id.clone(),
        garbage_id: g.id.clone(),
        fence_index: g.fence_index,
        object_id: g.manifest.object_id.clone(),
        version: g.version,
        fragment: chunk,
        disk: r.disk.clone(),
    };
    if r.host == st.data.local_host {
        let status = st.meta.status().await;
        anyhow::ensure!(
            st.meta.is_leader().await
                && status.term == req.term
                && status.leader.as_deref() == Some(req.leader_id.as_str()),
            "stale or non-leader GC fence"
        );
        let ms = st.meta.store.state().await;
        let path = gc_delete_path(&ms, &req, &st.data.local_host, &st.data.root, now_ms())
            .context("GC fence does not authorize this local replica")?;
        match tokio::fs::remove_file(path).await {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    } else {
        let peer = st
            .data
            .cfg
            .hosts
            .iter()
            .find(|h| h.id == r.host)
            .context("GC replica host missing from topology")?;
        let u = format!(
            "{}/internal/v1/gc/delete",
            peer.endpoint.trim_end_matches('/')
        );
        let (body, auth) = signed_json(&st.data, "POST", "/internal/v1/gc/delete", &req)?;
        let resp = pq::apply_headers(
            st.data
                .client
                .post(u)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body),
            auth,
        )
        .send()
        .await?;
        if resp.status().is_success() {
            Ok(())
        } else {
            anyhow::bail!(
                "GC delete {}/{} chunk {} failed: {}",
                r.host,
                r.disk,
                chunk,
                resp.status()
            )
        }
    }
}

async fn run_garbage_collector(st: V6State) {
    if !st.gc.enabled {
        return;
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(
        st.gc.interval_ms.max(1000),
    ));
    loop {
        tick.tick().await;
        if !st.meta.is_leader().await {
            continue;
        }
        let status = st.meta.status().await;
        let term = status.term;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let ms = st.meta.store.state().await;
        let pinned: std::collections::BTreeSet<(String, u64)> = ms
            .snapshots
            .values()
            .filter(|x| x.mode != SnapshotMode::Archived)
            .flat_map(|x| {
                x.objects
                    .values()
                    .map(|o| (o.source.object_id.clone(), o.version))
            })
            .collect();
        let pending = ms
            .garbage
            .into_values()
            .filter(|g| {
                g.eligible_after_unix_ms <= now
                    && !pinned.contains(&(g.manifest.object_id.clone(), g.version))
            })
            .take(st.gc.max_versions_per_cycle)
            .collect::<Vec<_>>();
        for g in pending {
            let task = st
                .tasks
                .begin("garbage_collection", g.id.clone(), 1, "version");
            let Ok(_permit) = st
                .maintenance
                .acquire("garbage_collection", g.manifest.bytes.min(64 * 1024 * 1024))
                .await
            else {
                task.finish(false, "garbage collection deferred by maintenance policy");
                break;
            };
            task.start();
            let started = std::time::Instant::now();
            st.maintenance.charge_network(g.manifest.bytes).await;
            if !st.meta.is_leader().await || st.meta.status().await.term != term {
                break;
            }
            // Defense in depth: a queued record is never reclaimed while its captured WORM policy is active.
            if g.manifest.worm.immutable(now) {
                task.finish(false, "version still under immutable retention");
                continue;
            }
            // Commit a per-record destructive-operation fence before touching bytes.
            // Followers must have applied this exact authorization index before accepting deletion.
            let fence_index = match st
                .meta
                .propose(MetadataCommand::AuthorizeGarbage { id: g.id.clone() })
                .await
            {
                Ok(i) => i,
                Err(_) => break,
            };
            let mut g = g;
            g.fence_index = fence_index;
            let mut err = None;
            for c in normalize_chunks(&g.manifest) {
                for r in &c.replicas {
                    if let Err(e) = delete_gc_replica(&st, &g, c.chunk, r, term).await {
                        err = Some(e.to_string());
                        break;
                    }
                }
                if err.is_some() {
                    break;
                }
            }
            if !st.meta.is_leader().await || st.meta.status().await.term != term {
                break;
            }
            match err {
                Some(error) => {
                    let _ = st
                        .meta
                        .propose(MetadataCommand::GarbageFailed {
                            id: g.id.clone(),
                            error,
                        })
                        .await;
                    task.finish(false, "fragment reclamation failed");
                }
                None => {
                    let success =
                        committed(&st, MetadataCommand::GarbageCollected { id: g.id.clone() })
                            .await
                            .is_ok();
                    if success {
                        task.advance();
                    }
                    task.finish(
                        success,
                        if success {
                            "garbage collection committed"
                        } else {
                            "garbage collection commit not confirmed"
                        },
                    );
                }
            }
            st.maintenance.cpu_yield(started.elapsed()).await;
        }
    }
}

async fn snapshot_create(
    State(st): State<V6State>,
    Json(req): Json<SnapshotCreateRequest>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "snapshot creation requires Raft leader",
        )
            .into_response();
    }
    let ms = st.meta.store.state().await;
    let id = uuid::Uuid::new_v4().to_string();
    let prefix = req.prefix.clone();
    let mut objects = BTreeMap::new();
    let mut logical = 0u64;
    for (k, m) in ms.manifests.iter() {
        if prefix.as_ref().map(|p| k.starts_with(p)).unwrap_or(true) {
            logical = logical.saturating_add(m.bytes);
            objects.insert(
                k.clone(),
                SnapshotObject {
                    key: k.clone(),
                    version: m.version,
                    source: m.clone(),
                    archived: None,
                },
            );
        }
    }
    let snap = SnapshotRecord {
        id: id.clone(),
        name: req.name.unwrap_or_else(|| id.clone()),
        created_at_unix_ms: now_ms(),
        raft_index: ms.applied_index,
        prefix,
        mode: SnapshotMode::PointInTime,
        objects,
        logical_bytes: logical,
        delta_bytes: 0,
        archived_bytes: 0,
    };
    match committed(
        &st,
        MetadataCommand::CreateSnapshot {
            snapshot: snap.clone(),
        },
    )
    .await
    {
        Ok(_) => (StatusCode::OK, Json(snap)).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn snapshot_list(State(st): State<V6State>) -> impl IntoResponse {
    Json(st.meta.store.state().await.snapshots).into_response()
}

async fn snapshot_get(State(st): State<V6State>, Path(id): Path<String>) -> impl IntoResponse {
    match st.meta.store.state().await.snapshots.get(&id).cloned() {
        Some(x) => Json(x).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn snapshot_object_get(
    State(st): State<V6State>,
    Path((id, key)): Path<(String, String)>,
) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let key = key.trim_start_matches('/');
    let ms = st.meta.store.state().await;
    let Some(s) = ms.snapshots.get(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(o) = s.objects.get(key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let m = o.archived.as_ref().unwrap_or(&o.source);
    match get_object_version(&st.data, m).await {
        Ok(v) => (StatusCode::OK, v).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn materialize_snapshot(st: &V6State, id: &str) -> Result<()> {
    let snap = st
        .meta
        .store
        .state()
        .await
        .snapshots
        .get(id)
        .cloned()
        .context("snapshot not found")?;
    if snap.mode == SnapshotMode::Archived {
        return Ok(());
    }
    st.meta
        .propose(MetadataCommand::BeginSnapshotArchive { id: id.into() })
        .await?;
    for (key, o) in snap.objects {
        if o.archived.is_some() {
            continue;
        }
        let data = get_object_version(&st.data, &o.source).await?;
        let hidden = format!(
            ".kagi/archive/{}/{}",
            id,
            blake3::hash(key.as_bytes()).to_hex()
        );
        let mut m = put_object(&st.data, &hidden, &data).await?;
        m.key = key.clone();
        st.meta
            .propose(MetadataCommand::ArchiveSnapshotObject {
                id: id.into(),
                key,
                manifest: m,
            })
            .await?;
    }
    st.meta
        .propose(MetadataCommand::FinishSnapshotArchive { id: id.into() })
        .await?;
    Ok(())
}

async fn snapshot_archive(State(st): State<V6State>, Path(id): Path<String>) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match materialize_snapshot(&st, &id).await {
        Ok(_) => StatusCode::ACCEPTED.into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn run_snapshot_controller(st: V6State) {
    if !st.snapshots.enabled {
        return;
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(
        st.snapshots.check_interval_ms.max(1000),
    ));
    loop {
        tick.tick().await;
        if !st.meta.is_leader().await {
            continue;
        }
        let ms = st.meta.store.state().await;
        for snap in ms
            .snapshots
            .values()
            .filter(|x| x.mode == SnapshotMode::PointInTime)
        {
            let mut delta = 0u64;
            for (k, o) in &snap.objects {
                if ms.manifests.get(k).map(|m| m.version) != Some(o.version) {
                    delta = delta.saturating_add(o.source.bytes)
                }
            }
            if delta != snap.delta_bytes {
                let _ = st
                    .meta
                    .propose(MetadataCommand::UpdateSnapshotDelta {
                        id: snap.id.clone(),
                        delta_bytes: delta,
                    })
                    .await;
            }
            let ratio = if snap.logical_bytes == 0 {
                0.0
            } else {
                delta as f64 / snap.logical_bytes as f64
            };
            if delta >= st.snapshots.archive_after_delta_bytes
                || ratio >= st.snapshots.archive_after_delta_ratio
            {
                let task = st
                    .tasks
                    .begin("snapshot_archive", snap.id.clone(), 1, "snapshot");
                if let Ok(_permit) = st
                    .maintenance
                    .acquire(
                        "snapshot_archive",
                        snap.logical_bytes.min(256 * 1024 * 1024),
                    )
                    .await
                {
                    task.start();
                    let started = std::time::Instant::now();
                    st.maintenance.charge_network(snap.logical_bytes).await;
                    let success = materialize_snapshot(&st, &snap.id).await.is_ok();
                    if success {
                        task.advance();
                    }
                    task.finish(
                        success,
                        if success {
                            "snapshot archive completed"
                        } else {
                            "snapshot archive not confirmed"
                        },
                    );
                    st.maintenance.cpu_yield(started.elapsed()).await;
                } else {
                    task.finish(false, "snapshot archive deferred by maintenance policy");
                }
            }
        }
    }
}

async fn user_repair(State(st): State<V6State>, Path(key): Path<String>) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    let data = effective_data(&st).await;
    let Some(manifest) = st.meta.store.get(&key).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    data.manifests.write().await.insert(key.clone(), manifest);
    match repair_object_with_health(&data, &key, &st.health).await {
        Ok(m) => match committed(
            &st,
            MetadataCommand::UpdateManifestPlacement {
                manifest: m.clone(),
            },
        )
        .await
        {
            Ok(i) => {
                webui::append_log(
                    &st.web_console.log_path,
                    &st.data.local_host,
                    &format!("repair key={key} raft_index={i}"),
                );
                (StatusCode::OK, Json(m)).into_response()
            }
            Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
        },
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

async fn user_scrub(State(st): State<V6State>, Path(key): Path<String>) -> impl IntoResponse {
    let _foreground = st.maintenance.foreground();
    match scrub_object(&st.data, &key).await {
        Ok(x) => {
            webui::append_log(
                &st.web_console.log_path,
                &st.data.local_host,
                &format!("scrub key={key}"),
            );
            if x.values().any(|ok| !*ok) {
                st.monitor.emit(
                    "error",
                    "integrity",
                    &key,
                    "scrub found an invalid or unavailable fragment",
                );
            }
            Json(x).into_response()
        }
        Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    }
}

async fn maintenance_status(State(st): State<V6State>) -> impl IntoResponse {
    Json(st.maintenance.status())
}

async fn run_background_scrubber(st: V6State) {
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(
        st.maintenance.scrub_interval_ms().max(1000),
    ));
    loop {
        tick.tick().await;
        if !st.meta.is_leader().await || !st.maintenance.allowed_now("scrub") {
            continue;
        }
        let manifests: Vec<_> = st
            .meta
            .store
            .state()
            .await
            .manifests
            .into_values()
            .collect();
        if manifests.is_empty() {
            continue;
        }
        let task = st.tasks.begin(
            "scan",
            "background scrub pass".into(),
            manifests.len() as u64,
            "objects",
        );
        let mut complete = true;
        let mut healthy = true;
        for m in manifests {
            if !st.meta.is_leader().await {
                complete = false;
                break;
            }
            task.queued();
            let Ok(_permit) = st
                .maintenance
                .acquire("scrub", m.bytes.min(256 * 1024 * 1024))
                .await
            else {
                complete = false;
                break;
            };
            task.start();
            let started = std::time::Instant::now();
            st.maintenance.charge_network(m.bytes).await;
            st.data
                .manifests
                .write()
                .await
                .insert(m.key.clone(), m.clone());
            match scrub_object(&st.data, &m.key).await {
                Ok(chunks) if chunks.values().all(|ok| *ok) => {}
                Ok(_) => {
                    healthy = false;
                    st.monitor.emit(
                        "error",
                        "integrity",
                        &m.key,
                        "background scrub found an invalid or unavailable fragment",
                    );
                }
                Err(error) => {
                    healthy = false;
                    st.monitor.emit(
                        "error",
                        "integrity",
                        &m.key,
                        &format!("background scrub failed: {error}"),
                    );
                }
            }
            task.advance();
            st.maintenance.cpu_yield(started.elapsed()).await;
        }
        task.finish(
            complete && healthy,
            if !complete {
                "scan interrupted; leadership or maintenance window changed"
            } else if !healthy {
                "scan completed with invalid or unavailable fragments"
            } else {
                "scan checked all objects"
            },
        );
    }
}
#[derive(Debug, Deserialize)]
struct AddCapacityRequest {
    disk: PeerDisk,
}

async fn capacity_add(
    State(st): State<V6State>,
    Path(host): Path<String>,
    Json(req): Json<AddCapacityRequest>,
) -> Response {
    let _guard = st.management_lock.lock().await;
    capacity_add_unlocked(&st, host, req).await
}

/// Capacity replacements on the legacy native API must not overflow the
/// aggregate byte count (the console itself only admits new disk IDs).
fn capacity_total_fits(config: &ClusterConfig, host: &str, disk: &PeerDisk) -> bool {
    config
        .hosts
        .iter()
        .flat_map(|h| {
            h.disks
                .iter()
                .filter(move |d| h.id != host || d.id != disk.id)
        })
        .try_fold(disk.capacity_bytes, |total, d| {
            total.checked_add(d.capacity_bytes)
        })
        .is_some()
}

async fn capacity_add_unlocked(st: &V6State, host: String, req: AddCapacityRequest) -> Response {
    let _foreground = st.maintenance.foreground();
    if !st.meta.is_leader().await {
        return StatusCode::TEMPORARY_REDIRECT.into_response();
    }
    if st.data.cfg.placement_plan.is_some() {
        return (
            StatusCode::CONFLICT,
            "Adding a disk requires a new placement plan and matching node configurations.",
        )
            .into_response();
    }
    if !st.data.cfg.hosts.iter().any(|h| h.id == host) {
        return (StatusCode::NOT_FOUND, "unknown host").into_response();
    }
    if !cluster::is_path_component(&req.disk.id) {
        return (
            StatusCode::BAD_REQUEST,
            "disk ID must be a single path component",
        )
            .into_response();
    }
    if req.disk.capacity_bytes == 0 || !req.disk.weight.is_finite() || req.disk.weight <= 0.0 {
        return (
            StatusCode::BAD_REQUEST,
            "capacity_bytes and weight must be positive",
        )
            .into_response();
    }
    let effective = effective_cluster_config(st).await;
    if !capacity_total_fits(&effective, &host, &req.disk) {
        return (
            StatusCode::BAD_REQUEST,
            "aggregate storage capacity exceeds the supported byte range",
        )
            .into_response();
    }
    if host == st.data.local_host {
        let dh = storage::probe(
            req.disk.device_path.as_deref(),
            &req.disk.storage_kind,
            req.disk.serial_number.as_deref(),
            req.disk.wwn.as_deref(),
        );
        if !dh.ok {
            return (
                StatusCode::BAD_REQUEST,
                format!(
                    "backend device health/identity check failed: {}",
                    dh.reason.unwrap_or_else(|| "unknown".into())
                ),
            )
                .into_response();
        }
    }
    let Some(epoch) = st.meta.store.state().await.placement_epoch.checked_add(1) else {
        return (StatusCode::CONFLICT, "placement epoch exhausted").into_response();
    };
    match committed(st,MetadataCommand::AddCapacity {
        host:host.clone(),disk:req.disk.clone()
    }
    ).await {
        Ok(_)=>match committed(st,MetadataCommand::SetPlacementEpoch {
            epoch
        }
        ).await {
            Ok(i)=>(StatusCode::OK,Json(serde_json::json!( {
                "host":host,"disk":req.disk,"placement_epoch":epoch,"raft_index":i,"rebalance":"scheduled"
            }
            ))).into_response(),Err(e)=>(StatusCode::SERVICE_UNAVAILABLE,format!("capacity committed; rebalance epoch update not confirmed: {e}. Inspect capacity before retrying.")).into_response()
        },
        Err(e)=>(StatusCode::SERVICE_UNAVAILABLE,e.to_string()).into_response()
    }
}

async fn capacity_get(State(st): State<V6State>) -> impl IntoResponse {
    Json(serde_json::json!( {
        "placement_epoch":st.meta.store.state().await.placement_epoch,"capacity_additions":st.meta.store.state().await.capacity_additions
    }
    ))
}

// Background durability, rebalance, snapshot, GC, and maintenance loops
async fn run_rebalancer(st: V6State) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    let mut completed_epoch = 0u64;
    loop {
        tick.tick().await;
        if !st.meta.is_leader().await {
            continue;
        }
        let ms = st.meta.store.state().await;
        if ms.placement_epoch <= completed_epoch {
            continue;
        }
        let epoch = ms.placement_epoch;
        let manifests: Vec<_> = ms.manifests.values().cloned().collect();
        drop(ms);
        let data = effective_data(&st).await;
        let task = st.tasks.begin(
            "rebalance",
            format!("placement epoch {epoch}"),
            manifests.len() as u64,
            "objects",
        );
        let mut complete = true;
        for old in manifests {
            if !st.meta.is_leader().await {
                complete = false;
                break;
            }
            task.queued();
            let Ok(_permit) = st
                .maintenance
                .acquire("rebalance", old.bytes.min(256 * 1024 * 1024))
                .await
            else {
                complete = false;
                break;
            };
            task.start();
            let started = std::time::Instant::now();
            st.maintenance.charge_network(old.bytes).await;
            data.manifests
                .write()
                .await
                .insert(old.key.clone(), old.clone());
            match repair_object_with_health(&data, &old.key, &st.health).await {
                Ok(new) => match committed(
                    &st,
                    MetadataCommand::UpdateManifestPlacement {
                        manifest: new.clone(),
                    },
                )
                .await
                {
                    Ok(_) => {
                        // In-flight reads can still hold the previous version of
                        // this manifest. Keep old planned copies until they can
                        // be retired through a reference-aware, fenced operation.
                        if old.planned_placement.is_none() && new.planned_placement.is_none() {
                            let _ = cleanup_rebalanced_replicas(&data, &old, &new).await;
                        }
                    }
                    Err(_) => {
                        complete = false;
                        break;
                    }
                },
                Err(_) => {
                    complete = false;
                    break;
                }
            }
            task.advance();
            st.maintenance.cpu_yield(started.elapsed()).await;
        }
        if complete {
            completed_epoch = epoch
        }
        task.finish(
            complete,
            if complete {
                "placement epoch pass completed"
            } else {
                "pass incomplete; controller may retry"
            },
        );
    }
}

async fn run_cluster_controller(st: V6State, cfg: NodeConfig) {
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(
        cfg.recovery.repair_interval_ms,
    ));
    loop {
        tick.tick().await;
        if !st.meta.is_leader().await {
            continue;
        }
        let data = effective_data(&st).await;
        st.health.age(&data.cfg.hosts, &cfg.recovery).await;
        let snap = st.health.snapshot().await;
        for (resource, h) in &snap {
            let _ = st
                .meta
                .propose(MetadataCommand::SetResourceHealth {
                    resource: resource.clone(),
                    health: h.clone(),
                })
                .await;
        }
        let manifests: Vec<_> = st.data.manifests.read().await.values().cloned().collect();
        let mut ranked = Vec::new();
        for m in manifests {
            ranked.push((
                object_risk(&m, &st.health, &data.cfg.hosts).await,
                m.key.clone(),
            ));
        }
        ranked.sort_by_key(|x| x.0);
        for (risk, key) in ranked.into_iter().take(cfg.recovery.max_parallel_repairs) {
            let bytes = st
                .data
                .manifests
                .read()
                .await
                .get(&key)
                .map(|m| m.bytes)
                .unwrap_or(0);
            if !st.meta.is_leader().await {
                break;
            }
            let task = st.tasks.begin(
                if risk == 0 {
                    "repair"
                } else {
                    "proactive_repair"
                },
                key.clone(),
                1,
                "object",
            );
            if risk == 0 {
                /* system-necessary durability repair: never waits on maintenance policy */
                task.start();
                let success = match repair_object_with_health(&data, &key, &st.health).await {
                    Ok(m) => committed(
                        &st,
                        MetadataCommand::UpdateManifestPlacement { manifest: m },
                    )
                    .await
                    .is_ok(),
                    Err(_) => false,
                };
                if success {
                    task.advance();
                }
                task.finish(
                    success,
                    if success {
                        "repair placement committed"
                    } else {
                        "repair placement not confirmed"
                    },
                );
            } else if let Ok(_permit) = st
                .maintenance
                .acquire("proactive_repair", bytes.min(256 * 1024 * 1024))
                .await
            {
                let started = std::time::Instant::now();
                st.maintenance.charge_network(bytes).await;
                task.start();
                let success = match repair_object_with_health(&data, &key, &st.health).await {
                    Ok(m) => committed(
                        &st,
                        MetadataCommand::UpdateManifestPlacement { manifest: m },
                    )
                    .await
                    .is_ok(),
                    Err(_) => false,
                };
                if success {
                    task.advance();
                }
                task.finish(
                    success,
                    if success {
                        "repair placement committed"
                    } else {
                        "repair placement not confirmed"
                    },
                );
                st.maintenance.cpu_yield(started.elapsed()).await;
            } else {
                task.finish(false, "repair deferred by maintenance policy");
            }
        }
    }
}

async fn heartbeat_in(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Json(hb): Json<Heartbeat>,
) -> impl IntoResponse {
    if !verify_json(&st, &headers, "/internal/v1/health/heartbeat", &hb).await {
        return StatusCode::UNAUTHORIZED;
    }
    if !request_authorized(&st.data.cfg, &headers) {
        return StatusCode::UNAUTHORIZED;
    }
    st.health.apply_heartbeat(&hb, &st.recovery).await;
    StatusCode::NO_CONTENT
}

async fn health_clear(
    State(st): State<V6State>,
    Path(resource): Path<String>,
) -> impl IntoResponse {
    let resource = resource.trim_start_matches('/');
    if st.health.clear_flap(resource).await {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn health_get(State(st): State<V6State>) -> impl IntoResponse {
    Json(st.health.snapshot().await)
}

async fn send_heartbeats(st: V6State, cfg: NodeConfig) {
    let period = std::time::Duration::from_millis(cfg.recovery.heartbeat_ms);
    let mut tick = tokio::time::interval(period);
    loop {
        tick.tick().await;
        let mut disks = BTreeMap::new();
        let mut disk_serials = BTreeMap::new();
        let mut disk_media_errors = BTreeMap::new();
        let mut disk_critical_warning = BTreeMap::new();
        let effective = effective_cluster_config(&st).await;
        if let Some(h) = effective.hosts.iter().find(|h| h.id == cfg.local_host) {
            for d in &h.disks {
                let p = cfg.data_root.join("disks").join(&d.id);
                let fs_ok = tokio::fs::create_dir_all(&p).await.is_ok()
                    && tokio::fs::metadata(&p).await.is_ok();
                let dh = storage::probe(
                    d.device_path.as_deref(),
                    &d.storage_kind,
                    d.serial_number.as_deref(),
                    d.wwn.as_deref(),
                );
                disks.insert(d.id.clone(), fs_ok && dh.ok);
                if let Some(x) = dh.serial {
                    disk_serials.insert(d.id.clone(), x);
                }
                disk_media_errors.insert(
                    d.id.clone(),
                    dh.media_errors
                        .saturating_add(dh.pending_sectors)
                        .saturating_add(dh.uncorrectable_sectors),
                );
                disk_critical_warning.insert(
                    d.id.clone(),
                    dh.critical_warning
                        .saturating_add(if dh.smart_passed == Some(false) { 1 } else { 0 }),
                );
            }
        }
        let hb = Heartbeat {
            host: cfg.local_host.clone(),
            boot_id: std::process::id().to_string(),
            disks,
            disk_serials,
            disk_media_errors,
            disk_critical_warning,
            free_bytes: BTreeMap::new(),
            io_pressure: 0.0,
            unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        };
        st.health.apply_heartbeat(&hb, &cfg.recovery).await;
        for h in &cfg.cluster.hosts {
            if h.id == cfg.local_host {
                continue;
            }
            let u = format!(
                "{}/internal/v1/health/heartbeat",
                h.endpoint.trim_end_matches('/')
            );
            if let Ok((body, auth)) =
                signed_json(&st.data, "POST", "/internal/v1/health/heartbeat", &hb)
            {
                let b = st
                    .data
                    .client
                    .post(u)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body);
                let _ = pq::apply_headers(b, auth).send().await;
            }
        }
    }
}

// Kagi web operations console
fn console_auth(
    st: &V6State,
    headers: &axum::http::HeaderMap,
    admin: bool,
) -> Option<webui::ConsoleIdentity> {
    webui::authenticate_basic(headers, &st.web_console.userdb, admin)
}

async fn kagi_root() -> Redirect {
    Redirect::temporary("/ui")
}

async fn kagi_ui(State(st): State<V6State>, headers: axum::http::HeaderMap) -> Response {
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    if console_auth(&st, &headers, false).is_none() {
        return webui::unauthorized();
    }
    Html(webui::INDEX_HTML).into_response()
}

fn host_site_rack(st: &V6State) -> (Option<String>, Option<String>) {
    st.data
        .cfg
        .hosts
        .iter()
        .find(|h| h.id == st.data.local_host)
        .map(|h| (h.site.clone(), h.rack.clone()))
        .unwrap_or_default()
}

async fn local_console_summary(st: &V6State) -> serde_json::Value {
    let ms = st.meta.store.state().await;
    let raft = st.meta.status().await;
    let hs = st.health.snapshot().await;
    let objects = ms.manifests.len();
    let logical_bytes = ms.manifests.values().map(|m| m.bytes).sum::<u64>();
    let fragments = ms
        .manifests
        .values()
        .map(|m| {
            cluster::normalize_chunks(m)
                .iter()
                .map(|c| c.replicas.len())
                .sum::<usize>()
        })
        .sum::<usize>();
    let physical_bytes = ms
        .manifests
        .values()
        .map(|m| {
            cluster::normalize_chunks(m)
                .iter()
                .map(|c| c.bytes.saturating_mul(c.replicas.len() as u64))
                .sum::<u64>()
        })
        .sum::<u64>();
    let healthy = hs
        .values()
        .filter(|x| {
            matches!(
                x.state,
                recovery::ResourceState::Healthy | recovery::ResourceState::Recovering
            )
        })
        .count();
    let capacity = effective_cluster_config(st)
        .await
        .hosts
        .iter()
        .flat_map(|h| h.disks.iter())
        .map(|d| d.capacity_bytes)
        .fold(0u64, u64::saturating_add);
    let (site, rack) = host_site_rack(st);
    serde_json::json!( {
        "node_id":st.data.local_host,"reachable":true,"raft_node_id":raft.node_id,"commit_index":raft.commit_index,"last_applied":raft.last_applied,"last_log_index":raft.last_log_index,"quorum":raft.quorum,"voters":raft.voters,"joint":raft.joint,"tasks":st.tasks.snapshot(),"site":site,"rack":rack,"role":format!("{:?}",raft.role).to_lowercase(),"term":raft.term,"leader":raft.leader,"objects":objects,"logical_bytes":logical_bytes,"physical_bytes":physical_bytes,"fragments":fragments,"healthy_resources":healthy,"capacity_bytes":capacity,"placement_epoch":ms.placement_epoch,"pending_gc":ms.garbage.len(),"snapshots":ms.snapshots.len(),"buckets":ms.buckets.len(),"system":webui::system_stats(),"telemetry":st.telemetry.current(),"maintenance":st.maintenance.status()
    }
    )
}

async fn internal_ui_node(State(st): State<V6State>, headers: axum::http::HeaderMap) -> Response {
    let path = "/internal/v1/ui/node";
    if pq::verify_request(&headers, "GET", path, &[], &st.data.pq_keys)
        .await
        .is_err()
        || !request_authorized(&st.data.cfg, &headers)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(local_console_summary(&st).await).into_response()
}

async fn cluster_console_summaries(st: &V6State) -> Vec<serde_json::Value> {
    let mut out = vec![local_console_summary(st).await];
    let Some(id) = st.data.pq_identity.as_ref() else {
        return out;
    };
    use futures_util::StreamExt;
    let hosts = st
        .data
        .cfg
        .hosts
        .iter()
        .filter(|h| h.id != st.data.local_host)
        .cloned()
        .collect::<Vec<_>>();
    let mut results = futures_util::stream::iter(hosts)
        .map(|h| async move {
            let path = "/internal/v1/ui/node";
            let auth = pq::signed_headers(id, "GET", path, &[]).ok()?;
            let req = st
                .data
                .client
                .get(format!("{}{}", h.endpoint.trim_end_matches('/'), path))
                .timeout(std::time::Duration::from_secs(3));
            let response = pq::apply_headers(req, auth).send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }
            let mut node = response.json::<serde_json::Value>().await.ok()?;
            if node["node_id"] != h.id {
                return None;
            }
            node["reachable"] = serde_json::json!(true);
            Some(node)
        })
        .buffer_unordered(8);
    while let Some(result) = results.next().await {
        if let Some(node) = result {
            out.push(node);
        }
    }
    out
}

async fn ui_summary(State(st): State<V6State>, headers: axum::http::HeaderMap) -> Response {
    if console_auth(&st, &headers, false).is_none() {
        return webui::unauthorized();
    }
    let mut nodes = cluster_console_summaries(&st).await;
    // The general summary is visible to viewer accounts; task targets require
    // separate redaction/policy checks in the operations console endpoint.
    for node in &mut nodes {
        if let Some(object) = node.as_object_mut() {
            object.remove("tasks");
        }
    }
    let objects = nodes
        .iter()
        .map(|n| n["objects"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let logical_bytes = nodes
        .iter()
        .map(|n| n["logical_bytes"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let fragments = nodes
        .iter()
        .map(|n| n["fragments"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let physical_bytes = nodes
        .iter()
        .map(|n| n["physical_bytes"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let capacity_bytes = nodes
        .iter()
        .map(|n| n["capacity_bytes"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let healthy_resources = nodes
        .iter()
        .map(|n| n["healthy_resources"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let local = nodes.first().cloned().unwrap_or_default();
    Json(serde_json::json!( {
        "product":"Kagi","local":local,"nodes":nodes,
        "protection": st.protection_status().await,
        "cluster": {
            "objects":objects,"logical_bytes":logical_bytes,"physical_bytes":physical_bytes,"capacity_bytes":capacity_bytes,"fragments":fragments,"healthy_resources":healthy_resources
        }
    }
    )).into_response()
}

#[derive(Debug, Deserialize, Default)]
struct TelemetryQuery {
    // URL form deserialization does not support u128. Epoch milliseconds fit u64;
    // convert only at the boundary to the internal telemetry timestamp representation.
    #[serde(default)]
    after_ms: u64,
}

/// Periodically sample kernel/device/network state. Sampling stays off the request path so
/// a slow SMART/sysfs device never delays the browser or object I/O.
async fn run_telemetry_sampler(st: V6State) {
    let interval = std::time::Duration::from_millis(st.telemetry.config().sample_interval_ms);
    loop {
        let cfg = effective_cluster_config(&st).await;
        st.telemetry.sample(&cfg, &st.data.local_host);
        tokio::time::sleep(interval).await;
    }
}

/// Internal history endpoint used for authenticated cluster-wide dashboard aggregation.
async fn internal_ui_telemetry(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Query(query): Query<TelemetryQuery>,
) -> Response {
    let path = "/internal/v1/ui/telemetry";
    if pq::verify_request(&headers, "GET", path, &[], &st.data.pq_keys)
        .await
        .is_err()
        || !request_authorized(&st.data.cfg, &headers)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(serde_json::json!({
        "node": st.data.local_host,
        "samples": st.telemetry.history(u128::from(query.after_ms)),
        "erasure_acceleration": st.data.erasure.acceleration_status(),
        "erasure_metrics": st.data.erasure.metrics_snapshot()
    }))
    .into_response()
}

/// Return local and peer telemetry histories.  The hierarchy is explicit in every sample
/// (site/rack/node/disk) so clients can aggregate without guessing topology names.
async fn ui_telemetry(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Query(query): Query<TelemetryQuery>,
) -> Response {
    if console_auth(&st, &headers, false).is_none() {
        return webui::unauthorized();
    }

    let mut nodes = vec![serde_json::json!({
        "node": st.data.local_host,
        "samples": st.telemetry.history(u128::from(query.after_ms)),
        "erasure_acceleration": st.data.erasure.acceleration_status(),
        "erasure_metrics": st.data.erasure.metrics_snapshot()
    })];

    if let Some(identity) = st.data.pq_identity.as_ref() {
        use futures_util::StreamExt;
        let st = &st;
        let after_ms = query.after_ms;
        let mut results = futures_util::stream::iter(
            st.data
                .cfg
                .hosts
                .iter()
                .filter(|peer| peer.id != st.data.local_host)
                .cloned()
                .collect::<Vec<_>>(),
        )
        .map(|peer| async move {
            let path = "/internal/v1/ui/telemetry";
            let auth = pq::signed_headers(identity, "GET", path, &[]).ok()?;
            let url = format!("{}{}", peer.endpoint.trim_end_matches('/'), path);
            let request = st
                .data
                .client
                .get(url)
                .query(&[("after_ms", after_ms.to_string())])
                .timeout(std::time::Duration::from_secs(3));
            let response = pq::apply_headers(request, auth).send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }
            response.json::<serde_json::Value>().await.ok()
        })
        .buffer_unordered(8);
        while let Some(value) = results.next().await {
            if let Some(value) = value {
                nodes.push(value);
            }
        }
    }

    Json(serde_json::json!({
        "after_ms": query.after_ms,
        "nodes": nodes
    }))
    .into_response()
}

/// Change scheduler/cache policy only for a disk configured on this node.  The operation
/// requires an administrator identity and emits a security/operations event for auditability.
async fn ui_disk_tune(
    State(st): State<V6State>,
    Path(disk): Path<String>,
    headers: axum::http::HeaderMap,
    Json(tuning): Json<storage::QueueTuning>,
) -> Response {
    let Some(identity) = console_auth(&st, &headers, true) else {
        return webui::unauthorized();
    };
    let Some(host) = st
        .data
        .cfg
        .hosts
        .iter()
        .find(|host| host.id == st.data.local_host)
    else {
        return (StatusCode::NOT_FOUND, "local host is not in topology").into_response();
    };
    let Some(configured) = host.disks.iter().find(|candidate| candidate.id == disk) else {
        return (StatusCode::NOT_FOUND, "disk is not configured on this node").into_response();
    };
    let Some(device) = configured.device_path.as_deref() else {
        return (StatusCode::BAD_REQUEST, "disk has no block device path").into_response();
    };

    match storage::apply_queue_tuning(device, &tuning) {
        Ok(settings) => {
            st.monitor.emit(
                "info",
                "storage",
                &format!("disk/{disk}"),
                &format!(
                    "administrator {} changed block queue/cache settings",
                    identity.username
                ),
            );
            Json(serde_json::json!({
                "disk": disk,
                "device": device,
                "settings": settings
            }))
            .into_response()
        }
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("unable to change disk settings: {error}"),
        )
            .into_response(),
    }
}

// Console account authentication is distinct from the native gateway header contract.
// Only a trusted, explicit daemon configuration can assert Unix identity for this account.
fn console_object_identity(
    console: &WebConsoleConfig,
    account: &webui::ConsoleIdentity,
) -> (AuthIdentity, ObjectAcl) {
    let principal = format!("console:{}", account.username);
    let group_principal = format!("console-group:{}", account.username);
    let mut principals = BTreeSet::from([
        "EVERYONE@".to_string(),
        principal.clone(),
        group_principal.clone(),
    ]);
    let (owner, group) =
        if let Some(identity) = console.object_unix_identities.get(&account.username) {
            let uid = format!("unix:{}", identity.uid);
            principals.insert(uid.clone());
            for gid in &identity.gids {
                principals.insert(format!("unix-group:{gid}"));
            }
            let group = identity
                .gids
                .first()
                .map(|gid| format!("unix-group:{gid}"))
                .unwrap_or(group_principal);
            (uid, group)
        } else {
            (principal, group_principal)
        };
    (
        AuthIdentity { principals },
        acl_for_principals(owner, group),
    )
}

const CONSOLE_OBJECT_LIMIT: usize = 16 * 1024 * 1024;

fn valid_console_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 4096
        && !key.chars().any(char::is_control)
        && !matches!(key, "." | ".." | "/")
}

fn console_leader_response(response: Response) -> Response {
    if response.status() != StatusCode::TEMPORARY_REDIRECT {
        return response;
    }
    // A leadership change may race an already-admitted local operation. The
    // router handles ordinary follower access transparently; never direct the
    // browser to open a different console or silently replay an ambiguous write.
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::RETRY_AFTER, "1")],
        "Raft leadership changed. Retry this operation in the current console.",
    )
        .into_response()
}

async fn ui_object_data_put(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let Some(account) = console_auth(&st, &headers, true) else {
        return webui::unauthorized();
    };
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !valid_console_key(&key) {
        return (StatusCode::BAD_REQUEST, "invalid object key").into_response();
    }
    if body.len() > CONSOLE_OBJECT_LIMIT {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let (identity, acl) = console_object_identity(&st.web_console, &account);
    // Do not propagate client-supplied privilege, retention override, governance bypass,
    // or identity headers. Inherit the configured bucket WORM policy.
    let mut response = console_leader_response(
        v6_put_as(
            st.clone(),
            key,
            axum::http::HeaderMap::new(),
            body,
            identity,
            acl,
            true,
        )
        .await,
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

async fn ui_object_data_get(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = console_auth(&st, &headers, false) else {
        return webui::unauthorized();
    };
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !valid_console_key(&key) {
        return (StatusCode::BAD_REQUEST, "invalid object key").into_response();
    }
    let (identity, _) = console_object_identity(&st.web_console, &account);
    let mut response = console_leader_response(
        v6_get_as(st.clone(), key, identity, Some(CONSOLE_OBJECT_LIMIT as u64)).await,
    );
    if response.status().is_success() {
        response.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/octet-stream"),
        );
        response.headers_mut().insert(
            axum::http::header::CONTENT_DISPOSITION,
            axum::http::HeaderValue::from_static("attachment"),
        );
        response.headers_mut().insert(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            axum::http::HeaderValue::from_static("nosniff"),
        );
    }
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

async fn ui_object_data_delete(
    State(st): State<V6State>,
    Path(key): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = console_auth(&st, &headers, true) else {
        return webui::unauthorized();
    };
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !valid_console_key(&key) {
        return (StatusCode::BAD_REQUEST, "invalid object key").into_response();
    }
    let (identity, _) = console_object_identity(&st.web_console, &account);
    // Native DELETE creates a logical marker, not a version purge; WORM-protected
    // historical versions, legal holds and their physical data remain intact.
    console_leader_response(v6_delete_as(st.clone(), key, identity, true).await)
}

#[cfg(test)]
mod console_object_tests {
    use super::*;

    #[test]
    fn console_principals_require_explicit_native_binding() {
        let mut cfg = WebConsoleConfig::default();
        let account = webui::ConsoleIdentity {
            username: "admin".into(),
        };
        let (identity, acl) = console_object_identity(&cfg, &account);
        assert_eq!(acl.owner, "console:admin");
        assert!(identity.allows(&acl, "write_data"));
        let native_acl = acl_for_principals("unix:1000".into(), "unix-group:1000".into());
        assert!(!identity.allows(&native_acl, "delete"));
        assert!(identity.allows(&native_acl, "read_data"));
        cfg.object_unix_identities.insert(
            "admin".into(),
            webui::ConsoleUnixIdentity {
                uid: 1000,
                gids: vec![1000],
            },
        );
        let (mapped, created) = console_object_identity(&cfg, &account);
        assert_eq!(created.owner, "unix:1000");
        assert!(mapped.allows(&native_acl, "delete"));
        let viewer = webui::ConsoleIdentity {
            username: "viewer".into(),
        };
        let (other, _) = console_object_identity(&cfg, &viewer);
        assert!(!other.allows(&native_acl, "delete"));
    }
}

#[derive(Deserialize)]
struct PrefixQuery {
    #[serde(default)]
    prefix: String,
}

async fn ui_objects(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Query(q): Query<PrefixQuery>,
) -> Response {
    let Some(account) = console_auth(&st, &headers, false) else {
        return webui::unauthorized();
    };
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (identity, _) = console_object_identity(&st.web_console, &account);
    let ms = st.meta.store.state().await;
    let mut rows = ms
        .manifests
        .values()
        .filter(|m| m.key.starts_with(&q.prefix))
        .filter(|m| {
            m.fs.as_ref()
                .is_none_or(|fs| identity.allows(&fs.acl, "read_attributes"))
        })
        .filter(|m| {
            st.security.check(
                &m.key,
                security::common::OP_GETATTR,
                m.fs.as_ref().is_some_and(|fs| fs.privileged),
            )
        })
        .take(1000)
        .map(|m| {
            serde_json::json!( {
                "key":m.key,
                    "object_id":m.object_id,
                    "version":m.version,
                    "bytes":m.bytes,
                    "erasure_scheme":m.erasure_scheme,
                    "data_shards":m.data_shards,
                    "parity_shards":m.parity_shards,
                    "worm":m.worm
            }
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
    Json(rows).into_response()
}

async fn ui_object(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Path(key): Path<String>,
) -> Response {
    let Some(account) = console_auth(&st, &headers, false) else {
        return webui::unauthorized();
    };
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (identity, _) = console_object_identity(&st.web_console, &account);
    let ms = st.meta.store.state().await;
    let Some(m) = ms.manifests.get(&key).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if m.fs
        .as_ref()
        .is_some_and(|fs| !identity.allows(&fs.acl, "read_attributes"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let hs = st.health.snapshot().await;
    let positions: BTreeMap<_, _> = m
        .fragments
        .iter()
        .filter_map(|fragment| {
            fragment.position.map(|position| {
                (
                    (
                        fragment.fragment,
                        fragment.host.as_str(),
                        fragment.disk.as_str(),
                    ),
                    format!("0x{position:015x}"),
                )
            })
        })
        .collect();
    let chunks = cluster::normalize_chunks(&m)
        .into_iter()
        .map(|c| {
            let reps = c
                .replicas
                .into_iter()
                .map(|r| {
                    let host = st.data.cfg.hosts.iter().find(|h| h.id == r.host);
                    let health = hs
                        .get(&recovery::disk_key(&r.host, &r.disk))
                        .map(|x| format!("{:?}", x.state).to_lowercase())
                        .unwrap_or_else(|| "healthy".into());
                    serde_json::json!( {
                        "host":r.host,
                            "disk":r.disk,
                            "key_position_hex":positions.get(&(c.chunk, r.host.as_str(), r.disk.as_str())),
                            "site":host.and_then(|h|h.site.clone()),
                            "rack":host.and_then(|h|h.rack.clone()),
                            "health":health,
                            "checksum":r.checksum
                    }
                    )
                })
                .collect::<Vec<_>>();
            serde_json::json!( {
                "chunk":c.chunk,"bytes":c.bytes,"checksum":c.checksum,"replicas":reps
            }
            )
        })
        .collect::<Vec<_>>();
    let mut pending = Vec::new();
    for g in ms.garbage.values().filter(|g| g.key == key) {
        pending.push(serde_json::json!( {
            "kind":"garbage_collection","id":g.id,"eligible_after_unix_ms":g.eligible_after_unix_ms,"attempts":g.attempts,"last_error":g.last_error
        }
        ))
    }
    for s in ms.snapshots.values() {
        if matches!(s.mode, SnapshotMode::Archiving) && s.objects.contains_key(&key) {
            pending.push(serde_json::json!( {
                "kind":"snapshot_archive","snapshot":s.id,"archived_bytes":s.archived_bytes,"logical_bytes":s.logical_bytes
            }
            ))
        }
    }
    let durability_margin = object_risk(&m, &st.health, &st.data.cfg.hosts).await;
    if durability_margin == 0 {
        pending.push(serde_json::json!( {
            "kind":"proactive_repair_candidate","reason":"object is at its minimum readable durability margin"
        }
        ))
    }
    let object_position = m
        .planned_placement
        .as_ref()
        .map(|placement| format!("0x{:015x}", placement.position));
    let mut manifest = serde_json::json!(&m);
    let add_hex_position = |item: &mut serde_json::Value| {
        if let Some(position) = item["position"].as_u64() {
            item["position_hex"] = serde_json::json!(format!("0x{position:015x}"));
        }
    };
    if let Some(fragments) = manifest["fragments"].as_array_mut() {
        fragments.iter_mut().for_each(add_hex_position);
    }
    if let Some(planned) = manifest.get_mut("planned_placement") {
        if let Some(chunks) = planned["locations"].as_array_mut() {
            for chunk in chunks {
                if let Some(replicas) = chunk.as_array_mut() {
                    replicas.iter_mut().for_each(add_hex_position);
                }
            }
        }
    }
    Json(serde_json::json!( {
        "manifest":manifest,"key_position_hex":object_position,"chunks":chunks,"durability_margin":durability_margin,"placement_epoch":ms.placement_epoch,"pending_operations":pending
    }
    )).into_response()
}
#[derive(Deserialize)]
struct LogQuery {
    #[serde(default = "log_local")]
    scope: String,
}

fn log_local() -> String {
    "local".into()
}

async fn internal_ui_logs(State(st): State<V6State>, headers: axum::http::HeaderMap) -> Response {
    let path = "/internal/v1/ui/logs";
    if pq::verify_request(&headers, "GET", path, &[], &st.data.pq_keys)
        .await
        .is_err()
        || !request_authorized(&st.data.cfg, &headers)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(serde_json::json!( {
        "node":st.data.local_host,"lines":webui::tail_log(&st.web_console.log_path,st.web_console.max_log_lines)
    }
    )).into_response()
}

async fn ui_logs(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Query(q): Query<LogQuery>,
) -> Response {
    if console_auth(&st, &headers, false).is_none() {
        return webui::unauthorized();
    }
    let mut lines = webui::tail_log(&st.web_console.log_path, st.web_console.max_log_lines);
    if q.scope == "cluster" {
        if let Some(id) = st.data.pq_identity.as_ref() {
            use futures_util::StreamExt;
            let st = &st;
            let mut results = futures_util::stream::iter(
                st.data
                    .cfg
                    .hosts
                    .iter()
                    .filter(|host| host.id != st.data.local_host)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
            .map(|host| async move {
                let path = "/internal/v1/ui/logs";
                let auth = pq::signed_headers(id, "GET", path, &[]).ok()?;
                let request = st
                    .data
                    .client
                    .get(format!("{}{}", host.endpoint.trim_end_matches('/'), path))
                    .timeout(std::time::Duration::from_secs(3));
                let response = pq::apply_headers(request, auth).send().await.ok()?;
                if !response.status().is_success() {
                    return None;
                }
                response.json::<serde_json::Value>().await.ok()
            })
            .buffer_unordered(8);
            while let Some(value) = results.next().await {
                if let Some(value) = value {
                    if let Some(peer_lines) = value["lines"].as_array() {
                        lines.extend(
                            peer_lines
                                .iter()
                                .filter_map(|line| line.as_str().map(str::to_owned)),
                        );
                    }
                }
            }
        }

        lines.sort();
        if lines.len() > st.web_console.max_log_lines {
            lines.drain(0..lines.len() - st.web_console.max_log_lines);
        }
    }
    Json(serde_json::json!( {
        "scope":q.scope,"lines":lines
    }
    ))
    .into_response()
}

async fn ui_buckets(State(st): State<V6State>, headers: axum::http::HeaderMap) -> Response {
    if console_auth(&st, &headers, false).is_none() {
        return webui::unauthorized();
    }
    Json(st.meta.store.state().await.buckets).into_response()
}

async fn ui_bucket_put(
    State(st): State<V6State>,
    headers: axum::http::HeaderMap,
    Json(mut bucket): Json<BucketRecord>,
) -> Response {
    let Some(who) = console_auth(&st, &headers, true) else {
        return webui::unauthorized();
    };
    if !st.web_console.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !st.meta.is_leader().await {
        return console_leader_response(StatusCode::TEMPORARY_REDIRECT.into_response());
    }
    bucket.name = bucket.name.trim_matches('/').to_string();
    if bucket.name.is_empty() || bucket.name.contains('/') {
        return (
            StatusCode::BAD_REQUEST,
            "bucket name must be one path segment",
        )
            .into_response();
    }
    if matches!(
        bucket.default_worm.mode,
        RetentionMode::Governance | RetentionMode::Compliance
    ) && bucket
        .default_worm
        .retain_until_unix_ms
        .is_none_or(|until| until <= now_ms())
    {
        return (
            StatusCode::BAD_REQUEST,
            "retention requires a future deadline",
        )
            .into_response();
    }
    if matches!(bucket.default_worm.mode, RetentionMode::None)
        && bucket.default_worm.retain_until_unix_ms.is_some()
    {
        return (
            StatusCode::BAD_REQUEST,
            "retention mode none cannot have a deadline",
        )
            .into_response();
    }
    if bucket.created_at_unix_ms == 0 {
        bucket.created_at_unix_ms = now_ms()
    }
    match committed(
        &st,
        MetadataCommand::PutBucket {
            bucket: bucket.clone(),
        },
    )
    .await
    {
        Ok(i) => {
            webui::append_log(
                &st.web_console.log_path,
                &st.data.local_host,
                &format!(
                    "admin={} bucket={} updated raft_index={i}",
                    who.username, bucket.name
                ),
            );
            (StatusCode::OK, Json(bucket)).into_response()
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Cmd::GeneratePqIdentity { public, secret } = &cli.command {
        pq::generate_identity(public, secret)?;
        println!("generated ML-DSA-87 identity: {}", public.display());
        return Ok(());
    }
    if let Cmd::InspectPlan { plan, policy } = &cli.command {
        let reference = PlannerOutputRef {
            path: fs::canonicalize(plan)?,
            policy: policy.clone(),
        };
        let (deployment, _) = reference.load(&cli.config)?;
        deployment
            .validate_tolerance()
            .context("invalid placement plan")?;
        println!("{}", serde_json::to_string_pretty(&deployment)?);
        return Ok(());
    }
    let cfg = load(&cli.config)?;
    security::validate(&cfg.security)?;
    if matches!(cli.command, Cmd::Audit) {
        println!(
            "{}",
            serde_json::to_string_pretty(&runtime_security::audit_config(&cfg))?
        );
        return Ok(());
    }
    if let Cmd::WebUserAdd {
        username,
        role,
        password_file,
    } = &cli.command
    {
        let password = fs::read_to_string(password_file)?.trim_end().to_string();
        let role = match role.as_str() {
            "admin" => ConsoleRole::Admin,
            "viewer" => ConsoleRole::Viewer,
            _ => anyhow::bail!("role must be viewer or admin"),
        };
        webui::upsert_user(&cfg.web_console.userdb, username, &password, role)?;
        println!("Kagi console user updated.");
        return Ok(());
    }
    validate_runtime_topology(&cfg)?;
    validate_join_key(&cfg)?;
    validate_pq(&cfg)?;
    let client = http_client(&cfg)?;
    let (pq_identity, pq_keys) = bootstrap_pq(&cfg).await?;
    let st = state(&cfg, client.clone(), pq_identity.clone(), pq_keys.clone())?;
    let mstore = MetadataStore::open(cfg.data_root.join("metadata")).await?;
    let meta = RaftNode::open(
        cfg.metadata.node_id.clone(),
        cfg.metadata.peers.clone(),
        mstore,
        cfg.data_root.join("raft"),
        client,
        RaftTiming {
            election_min_ms: cfg.metadata.election_min_ms,
            election_max_ms: cfg.metadata.election_max_ms,
            heartbeat_ms: cfg.metadata.heartbeat_ms,
        },
        pq_identity,
    )
    .await?;
    let health = HealthMap::default();
    let fs_index = FsIndex::open(cfg.data_root.join("index"), cfg.local_host.clone()).await?;
    let monitor = monitoring::Monitor::new(4096);
    let security = security::Security::new(cfg.security.clone(), monitor.clone())?;
    let telemetry = telemetry::TelemetryStore::new(cfg.telemetry.clone());
    let v6 = V6State {
        security,
        monitor,
        node_config: Arc::new(cfg.clone()),
        data: st.clone(),
        meta,
        health: health.clone(),
        recovery: cfg.recovery.clone(),
        gc: cfg.garbage_collection.clone(),
        snapshots: cfg.snapshots.clone(),
        maintenance: MaintenanceManager::new(cfg.maintenance.clone()),
        fs_index,
        namespace_lock: Arc::new(tokio::sync::Mutex::new(())),
        web_console: cfg.web_console.clone(),
        telemetry,
        tasks: console_ops::TaskTracker::default(),
        management_lock: Arc::new(tokio::sync::Mutex::new(())),
        routing_client: build_http_client(&cfg, false)?,
        routing_admission: Arc::new(tokio::sync::Semaphore::new(16)),
    };
    // Local administrative CLI object operations use the same configured rules.
    let cli_access = match &cli.command {
        Cmd::Put { key, .. } => Some((
            key,
            security::common::OP_WRITE | security::common::OP_CREATE,
        )),
        Cmd::Get { key, .. } => Some((key, security::common::OP_READ)),
        Cmd::Repair { key } => Some((key, security::common::OP_WRITE)),
        Cmd::Scrub { key } => Some((key, security::common::OP_READ)),
        _ => None,
    };
    if let Some((key, operation)) = cli_access {
        let privileged = v6
            .meta
            .store
            .get(key)
            .await
            .and_then(|m| m.fs)
            .is_some_and(|m| m.privileged);
        if !v6.security.check(key, operation, privileged) {
            anyhow::bail!("Kagi object policy denied CLI operation");
        }
    }
    match cli.command {
        Cmd::Audit => unreachable!("handled before runtime startup"),
        Cmd::InspectPlan { .. } => unreachable!("handled before runtime startup"),
        Cmd::Serve => {
            if cfg
                .cluster
                .placement_plan
                .as_ref()
                .is_some_and(PlacementPlan::unsafe_two_site)
            {
                print_protection_warnings(&v6.protection_status().await);
            }
            #[cfg(all(feature = "ebpf", target_os = "linux"))]
            let _kernel_guard = if cfg.security.kernel.enabled {
                Some(security_ebpf::start(v6.security.clone())?)
            } else {
                None
            };
            #[cfg(not(all(feature = "ebpf", target_os = "linux")))]
            if cfg.security.kernel.enabled {
                anyhow::bail!("kernel security requires Linux and --features ebpf");
            }
            tokio::spawn(runtime_security::audit_loop(v6.clone()));
            fs::create_dir_all(&cfg.data_root)?;
            tokio::spawn(v6.meta.clone().run());
            tokio::spawn(run_cluster_controller(v6.clone(), cfg.clone()));
            tokio::spawn(send_heartbeats(v6.clone(), cfg.clone()));
            tokio::spawn(run_garbage_collector(v6.clone()));
            tokio::spawn(run_snapshot_controller(v6.clone()));
            tokio::spawn(run_background_scrubber(v6.clone()));
            tokio::spawn(run_rebalancer(v6.clone()));
            tokio::spawn(gossip_fs_index(v6.clone()));
            tokio::spawn(sync_pq_keyring(v6.clone()));
            if v6.telemetry.config().enabled {
                tokio::spawn(run_telemetry_sampler(v6.clone()));
            }
            #[cfg(feature = "quic")]
            if cfg.cluster.transport.prefer_quic {
                if let Some(endpoint) = cfg
                    .cluster
                    .hosts
                    .iter()
                    .find(|host| host.id == cfg.local_host)
                    .and_then(|host| host.quic_endpoint.as_deref())
                {
                    let address: std::net::SocketAddr = endpoint
                        .parse()
                        .with_context(|| format!("invalid local QUIC endpoint {endpoint}"))?;
                    let tls_config = cfg
                        .tls
                        .as_ref()
                        .context("QUIC listener requires node TLS configuration")?;
                    // QUIC v1 is TLS 1.3 only, regardless of the HTTPS compatibility policy.
                    let server_tls = tls::server_config(&tls_config.cert, &tls_config.key, false)?;
                    let quic_state = v6.data.clone();
                    let log_path = cfg.web_console.log_path.clone();
                    let node = cfg.local_host.clone();
                    tokio::spawn(async move {
                        webui::append_log(
                            &log_path,
                            &node,
                            &format!("Kagi QUIC data plane listening on {address}"),
                        );
                        if let Err(error) =
                            cluster::serve_quic(quic_state, address, server_tls).await
                        {
                            webui::append_log(
                                &log_path,
                                &node,
                                &format!("Kagi QUIC data plane stopped: {error}"),
                            );
                        }
                    });
                }
            }
            if let Some(s3_config) = &cfg.s3 {
                let router = s3::router(v6.clone(), s3_config.clone())?;
                let address: std::net::SocketAddr = s3_config.listen.parse()?;
                if let Some(tls_config) = &cfg.tls {
                    let tls = tls::server_config(
                        &tls_config.cert,
                        &tls_config.key,
                        tls_config.allow_tls12,
                    )?;
                    tokio::spawn(async move {
                        if let Err(error) = axum_server::bind_rustls(
                            address,
                            axum_server::tls_rustls::RustlsConfig::from_config(tls),
                        )
                        .serve(router.into_make_service())
                        .await
                        {
                            eprintln!("S3 listener stopped: {error}");
                        }
                    });
                } else {
                    anyhow::ensure!(
                        address.ip().is_loopback(),
                        "S3 requires TLS unless bound to loopback"
                    );
                    let listener = TcpListener::bind(address).await?;
                    tokio::spawn(async move {
                        if let Err(error) = axum::serve(listener, router).await {
                            eprintln!("S3 listener stopped: {error}");
                        }
                    });
                }
            }
            let public = Router::new()
                .route("/v1/monitor/events", get(runtime_security::history))
                .route("/v1/monitor/stream", get(runtime_security::stream))
                .route("/v1/monitor/status", get(runtime_security::status))
                .route("/v1/monitor/audit", get(runtime_security::audit))
                .route("/v1/monitor/logs", get(ui_logs))
                .route("/v1/object/*key", put(v6_put).get(v6_get).delete(v6_delete))
                .route(
                    "/v1/object-version/:version/*key",
                    get(v6_get_version).delete(v6_delete_version),
                )
                .route("/v1/object-versions/*key", get(v6_versions))
                .route("/v1/metadata/*key", get(meta_get))
                .route("/v1/fs/mkdir/*key", axum::routing::post(fs_mkdir))
                .route("/v1/fs/index", get(fs_index_get))
                .route("/v1/fs/acl/*key", put(fs_set_acl))
                .route("/v1/fs/reconstruct/*key", get(fs_reconstruct))
                .route("/v1/identity/:user", get(identity_resolve))
                .route(
                    "/internal/v1/fs-index/merge",
                    axum::routing::post(fs_index_merge),
                )
                .route("/internal/v1/raft/vote", axum::routing::post(raft_vote))
                .route("/internal/v1/raft/append", axum::routing::post(raft_append))
                .route("/v1/raft/status", get(raft_status))
                .route(
                    "/v1/raft/membership",
                    axum::routing::post(membership_change),
                )
                .route("/v1/pq/keys", get(pq_keys_get))
                .route("/v1/pq/rotate", axum::routing::post(pq_rotate))
                .route("/v1/pq/revoke", axum::routing::post(pq_revoke))
                .route(
                    "/internal/v1/health/heartbeat",
                    axum::routing::post(heartbeat_in),
                )
                .route("/internal/v1/gc/delete", axum::routing::post(gc_delete_in))
                .route("/v1/gc/status", get(gc_status))
                .route("/v1/snapshots", get(snapshot_list).post(snapshot_create))
                .route("/v1/snapshots/:id", get(snapshot_get))
                .route(
                    "/v1/snapshots/:id/archive",
                    axum::routing::post(snapshot_archive),
                )
                .route("/v1/snapshots/:id/object/*key", get(snapshot_object_get))
                .route("/v1/maintenance/status", get(maintenance_status))
                .route("/v1/volumes", get(volume_list).post(volume_create))
                .route("/v1/volumes/:id", get(volume_get).delete(volume_delete))
                .route("/v1/volumes/:id/info", get(volume_info))
                .route("/v1/volumes/:id/data/:offset/:length", get(volume_read))
                .route("/v1/volumes/:id/data/:offset", put(volume_write))
                .route("/v1/volumes/:id/read-only", put(volume_readonly))
                .route("/v1/volumes/:id/resize", put(volume_resize))
                .route("/v1/volumes/:id/unmap/:offset/:length", put(volume_unmap))
                .route("/v1/volumes/:id/pr", get(volume_pr_in).put(volume_pr_out))
                .route("/v1/capacity", get(capacity_get))
                .route("/v1/capacity/:host", axum::routing::post(capacity_add))
                .route("/v1/health", get(health_get))
                .route(
                    "/v1/health/clear/*resource",
                    axum::routing::post(health_clear),
                )
                .route("/", get(kagi_root))
                .route("/ui", get(kagi_ui))
                .route("/ui/api/summary", get(ui_summary))
                .route("/ui/api/cluster", get(console_ops::cluster))
                .route(
                    "/ui/api/cluster/membership",
                    axum::routing::post(console_ops::change_membership),
                )
                .route(
                    "/ui/api/cluster/capacity",
                    axum::routing::post(console_ops::add_capacity),
                )
                .route(
                    "/ui/api/cluster/rebalance",
                    axum::routing::post(console_ops::rebalance),
                )
                .route(
                    "/ui/api/cluster/repair",
                    axum::routing::post(console_ops::repair),
                )
                .route(
                    "/ui/api/cluster/scrub",
                    axum::routing::post(console_ops::scrub),
                )
                .route("/ui/api/telemetry", get(ui_telemetry))
                .route("/ui/api/disk/:disk/tune", axum::routing::post(ui_disk_tune))
                .route("/ui/api/objects", get(ui_objects))
                .route("/ui/api/object/*key", get(ui_object))
                .route(
                    "/ui/api/object-data/*key",
                    get(ui_object_data_get)
                        .put(ui_object_data_put)
                        .delete(ui_object_data_delete)
                        .layer(axum::extract::DefaultBodyLimit::max(CONSOLE_OBJECT_LIMIT)),
                )
                .route("/ui/api/logs", get(ui_logs))
                .route("/ui/api/buckets", get(ui_buckets).post(ui_bucket_put))
                .route("/internal/v1/ui/node", get(internal_ui_node))
                .route("/internal/v1/ui/telemetry", get(internal_ui_telemetry))
                .route("/internal/v1/ui/logs", get(internal_ui_logs))
                .with_state(v6.clone());
            #[cfg(feature = "scsi-target")]
            let public = public.merge(
                Router::new()
                    .route("/v1/volumes/:id/pr/cdb", axum::routing::post(volume_pr_cdb))
                    .with_state(v6.clone()),
            );
            let maintenance = Router::new()
                .route("/v1/repair/*key", put(user_repair))
                .route("/v1/scrub/*key", get(user_scrub))
                .with_state(v6.clone());
            let app = public
                .merge(maintenance)
                .merge(internal_router(st))
                .layer(axum::middleware::from_fn_with_state(
                    v6.clone(),
                    leader_routing::middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    v6.clone(),
                    runtime_security::gate,
                ));
            webui::append_log(
                &cfg.web_console.log_path,
                &cfg.local_host,
                &format!(
                    "Kagi node listening on {}{}",
                    cfg.listen,
                    if cfg.tls.is_some() {
                        " with native TLS"
                    } else {
                        ""
                    }
                ),
            );
            println!(
                "Kagi node {} listening {}{} (console: /ui)",
                cfg.local_host,
                cfg.listen,
                if cfg.tls.is_some() { " TLS" } else { "" }
            );
            if let Some(tls_config) = &cfg.tls {
                let address: std::net::SocketAddr = cfg.listen.parse()?;
                let rustls =
                    tls::server_config(&tls_config.cert, &tls_config.key, tls_config.allow_tls12)?;
                let rustls = axum_server::tls_rustls::RustlsConfig::from_config(rustls);
                axum_server::bind_rustls(address, rustls)
                    .serve(app.into_make_service())
                    .await?;
            } else {
                let listener = TcpListener::bind(&cfg.listen).await?;
                axum::serve(listener, app).await?;
            }
        }
        Cmd::Membership {
            action,
            scope,
            id,
            endpoint,
            site,
            rack,
            pq_public_key,
        } => {
            if !v6.meta.is_leader().await {
                anyhow::bail!("membership changes must be run on the current Raft leader")
            }
            let state = v6.meta.store.state().await;
            let mut m = if let Some(x) = state.membership {
                x
            } else {
                let mut voters = BTreeMap::new();
                voters.insert(
                    cfg.metadata.node_id.clone(),
                    RaftPeer {
                        id: cfg.metadata.node_id.clone(),
                        endpoint: format!("http://{}", cfg.listen),
                        site: None,
                        rack: None,
                        pq_public_key_b64: None,
                    },
                );
                for p in &cfg.metadata.peers {
                    voters.insert(p.id.clone(), p.clone());
                }
                Membership { voters }
            };
            match(action.as_str(),scope.as_str()) {
                ("add","node")=> {
                    let ep=endpoint.context("--endpoint required")? ;
                    let pk=if let Some(path)=pq_public_key {
                        Some(pq::public_key_b64(&path)?)
                    }
                    else {
                        None
                    } ;
                    let peer=RaftPeer {
                        id:id.clone(),endpoint:ep,site,rack,pq_public_key_b64:pk
                    } ;
                    for_member_add(&v6,&mut m,Some(peer)).await? ;
                },
                ("remove","node")=> {
                    m.voters.remove(&id) ;
                },
                ("remove","rack")=>m.voters.retain(|_,p|p.rack.as_deref()!=Some(id.as_str())),
                ("remove","site")=>m.voters.retain(|_,p|p.site.as_deref()!=Some(id.as_str())),
                _=>anyhow::bail!("CLI supports add node, remove node/rack/site; use POST /v1/raft/membership for batched rack/site adds")
            }
            let (joint, final_i) = v6.meta.change_membership(m).await?;
            println!(
                "joint consensus committed at {joint}; stable membership committed at {final_i}"
            );
        }
        Cmd::Status => {
            let protection = v6.protection_status().await;
            print_protection_warnings(&protection);
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "hosts": &cfg.cluster.hosts,
                    "protection": protection,
                    "transport": &cfg.cluster.transport,
                    "join_key_configured": st.join_key_b64.is_some(),
                    "erasure_acceleration": st.erasure.acceleration_status(),
                    "erasure_metrics": st.erasure.metrics_snapshot(),
                    "tls": cfg.tls.as_ref().map(|tls_config| tls::policy_summary(tls_config.allow_tls12)),
                }))?
            )
        }
        Cmd::Put { key, file } => {
            let previous = v6.meta.store.get(&key).await;
            if let Some(previous) = &previous {
                st.manifests
                    .write()
                    .await
                    .insert(key.clone(), previous.clone());
            }
            let body = fs::read(file)?;
            let m = if let Some(previous) = previous {
                if let Some(metadata) = previous.fs {
                    put_filesystem_object(
                        &st,
                        &key,
                        &body,
                        Some(&v6.health),
                        previous.worm,
                        metadata,
                    )
                    .await?
                } else {
                    put_object(&st, &key, &body).await?
                }
            } else {
                put_object(&st, &key, &body).await?
            };
            v6.meta
                .propose(MetadataCommand::PutManifest {
                    key,
                    manifest: m.clone(),
                })
                .await?;
            println!("{}", serde_json::to_string_pretty(&m)?)
        }
        Cmd::Get { key, output } => {
            if let Some(m) = v6.meta.store.get(&key).await {
                st.manifests.write().await.insert(key.clone(), m);
            }
            fs::write(output, get_object(&st, &key).await?)?
        }
        Cmd::Repair { key } => {
            anyhow::ensure!(
                cfg.cluster.placement_plan.is_none(),
                "repair planned objects through PUT /v1/repair/<key> on the active Raft leader so the updated locations are committed"
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&repair_object(&st, &key).await?)?
            );
        }
        Cmd::Scrub { key } => println!(
            "{}",
            serde_json::to_string_pretty(&scrub_object(&st, &key).await?)?
        ),
        Cmd::ClearHealth { resource } => {
            if !v6.health.clear_flap(&resource).await {
                anyhow::bail!("unknown resource {resource}")
            }
            println!("cleared flap quarantine for {resource}");
        }
        Cmd::Locate { key } => {
            if let Some(manifest) = v6.meta.store.get(&key).await {
                st.manifests.write().await.insert(key.clone(), manifest);
            }
            let data = effective_data(&v6).await;
            println!(
                "{}",
                serde_json::to_string_pretty(&cluster::locate_object(&data, &key).await?)?
            );
        }
        Cmd::GeneratePqIdentity { .. } => {
            unreachable!("GeneratePqIdentity is handled before configuration loading")
        }
        Cmd::WebUserAdd { .. } => {
            unreachable!("WebUserAdd is handled immediately after configuration loading")
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../security_integration_tests.rs"]
mod security_integration_tests;

#[cfg(test)]
mod documented_config_tests {
    use super::*;
    use kagi_object_store::placement::FailureBudget;

    fn example_node() -> NodeConfig {
        serde_saphyr::from_str(include_str!("../../examples/node-v6.example.yaml"))
            .expect("examples/node-v6.example.yaml must stay valid")
    }

    fn acknowledged_example_plan(config: &NodeConfig) -> PlacementPlan {
        let disks = config
            .cluster
            .hosts
            .iter()
            .flat_map(|host| {
                host.disks.iter().map(|disk| DomainDisk {
                    id: disk.id.clone(),
                    host: host.id.clone(),
                    rack: host.rack.clone(),
                    site: host.site.clone(),
                    networks: Vec::new(),
                })
            })
            .collect();
        PlacementPlan {
            placement_seed: 56,
            disks,
            protection: ProtectionLayout::ReedSolomon { k: 2, m: 4 },
            chunk_replicas: 1,
            max_fragments_per_host: 1,
            max_fragments_per_disk: 1,
            tolerate: FailureBudget {
                sites: 0,
                racks: 1,
                hosts: 1,
                disks: 1,
                networks: 0,
            },
            acknowledged_unsafe_two_site: true,
        }
    }

    /// The canonical example is executable documentation: every key must remain
    /// accepted by the same deserializer used in production.
    #[test]
    fn canonical_node_example_deserializes() {
        let config = example_node();
        assert_eq!(config.local_host, "host-a1");
        assert_eq!(config.cluster.transport.quic_min_bytes, 65_536);
        assert_eq!(config.telemetry.sample_interval_ms, 1_000);
    }

    /// Unknown top-level keys are rejected rather than silently turning a typo
    /// into an unexpected default.
    #[test]
    fn unknown_node_option_is_rejected() {
        let input = include_str!("../../examples/node-v6.example.yaml");
        let mutated = format!("{input}\nnot_a_kagi_option: true\n");
        assert!(serde_saphyr::from_str::<NodeConfig>(&mutated).is_err());
    }

    #[test]
    fn deployment_loads_exact_geometry_and_warns_about_two_site_loss() -> Result<()> {
        let root = std::env::temp_dir().join(format!("kagi-plan-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        let outcome = (|| {
            let plan = acknowledged_example_plan(&example_node());
            let output = serde_json::json!({
                "policies": {"default": {"deployment": plan}},
                "join_admission": {"key_hash_hex": "example"},
            });
            fs::write(
                root.join("kagi.generated.yaml"),
                serde_saphyr::to_string(&output)?,
            )?;
            let input = include_str!("../../examples/node-v6.example.yaml");
            let mut node: serde_json::Value = serde_saphyr::from_str(input)?;
            node["planner_output"] =
                serde_json::json!({"path": "kagi.generated.yaml", "policy": "default"});
            node["cluster"]["erasure"] = serde_json::json!({"backend": "cpu"});
            node["cluster"]["join_key_hash_hex"] = serde_json::Value::Null;
            let path = root.join("node.yaml");
            fs::write(&path, serde_saphyr::to_string(&node)?)?;
            let loaded = load(&path)?;
            assert_eq!(loaded.cluster.join_key_hash_hex.as_deref(), Some("example"));
            let erasure = loaded.cluster.erasure.as_ref().unwrap();
            assert_eq!(erasure.scheme, erasure::ErasureScheme::ReedSolomon);
            assert_eq!((erasure.data_shards, erasure.parity_shards), (2, 4));
            assert!(matches!(erasure.backend, erasure::BackendKind::Cpu));
            let status = protection_status(&loaded, None, None);
            assert!(status.unsafe_two_site);
            assert_eq!(status.warnings[0].severity, "critical");
            assert_eq!(
                status.metadata_sites_without_quorum,
                vec!["site-a", "site-b"]
            );
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        outcome
    }

    #[test]
    fn rejects_unacknowledged_unsafe_plan_and_runtime_mismatches() {
        let mut config = example_node();
        let plan = acknowledged_example_plan(&config);
        let mut unacknowledged = plan.clone();
        unacknowledged.acknowledged_unsafe_two_site = false;
        let empty = serde_json::json!({});
        assert!(apply_placement_plan(&mut config.cluster, unacknowledged, &empty).is_err());

        let contradictory = serde_json::json!({"erasure": {"data_shards": 9}});
        assert!(apply_placement_plan(&mut config.cluster, plan.clone(), &contradictory).is_err());

        config.cluster.hosts[0].rack = Some("different-rack".into());
        assert!(apply_placement_plan(&mut config.cluster, plan, &empty).is_err());
    }
}

#[cfg(test)]
mod console_telemetry_query_tests {
    use super::*;

    #[tokio::test]
    async fn telemetry_http_query_accepts_epoch_millis_and_checks_wire_bounds() {
        let (mut st, root) = crate::security_integration_tests::fixture().await;
        // The query test exercises the actual handler with local telemetry only;
        // never attempt to contact the example topology's configured peers.
        st.data.pq_identity = None;
        let app = Router::new()
            .route("/ui/api/telemetry", get(ui_telemetry))
            .route("/internal/v1/ui/telemetry", get(internal_ui_telemetry))
            .with_state(st);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        for (query, expected) in [
            ("", 0),
            ("?after_ms=1798243200000", 1_798_243_200_000),
            ("?after_ms=18446744073709551615", u64::MAX),
        ] {
            let response = client
                .get(format!("{base}/ui/api/telemetry{query}"))
                .basic_auth("viewer", Some("test-only-password"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{query}");
            let body: serde_json::Value = response.json().await.unwrap();
            assert_eq!(body["after_ms"].as_u64(), Some(expected));
        }
        for query in [
            "?after_ms=-1",
            "?after_ms=18446744073709551616",
            "?after_ms=not-a-timestamp",
            "?after_ms=1.5",
        ] {
            for endpoint in ["/ui/api/telemetry", "/internal/v1/ui/telemetry"] {
                assert_eq!(
                    client
                        .get(format!("{base}{endpoint}{query}"))
                        .basic_auth("viewer", Some("test-only-password"))
                        .send()
                        .await
                        .unwrap()
                        .status(),
                    StatusCode::BAD_REQUEST,
                    "{endpoint}{query}"
                );
            }
        }
        // A valid internal query reaches the authorization boundary instead of
        // failing query extraction; unsigned peer requests remain unauthorized.
        assert_eq!(
            client
                .get(format!(
                    "{base}/internal/v1/ui/telemetry?after_ms=1798243200000"
                ))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        server.abort();
        let _ = server.await;
        fs::remove_dir_all(root).unwrap();
    }
}
