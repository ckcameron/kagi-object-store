// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Copyright (c) 2026 CK Cameron. Licensed under CC BY-NC-SA 4.0.
//! Authenticated operations console adapters and bounded, node-local task telemetry.
use crate::*;
use axum::http::HeaderMap;
use std::collections::VecDeque;
use std::sync::Mutex;

const HISTORY: usize = 64;
const MAX_MANUAL: usize = 4;

#[derive(Clone, Serialize)]
pub(crate) struct TaskRecord {
    id: String,
    kind: &'static str,
    state: &'static str,
    source: &'static str,
    target: String,
    queued_at_unix_ms: u128,
    started_at_unix_ms: Option<u128>,
    finished_at_unix_ms: Option<u128>,
    completed_units: u64,
    total_units: u64,
    unit: &'static str,
    message: String,
}

#[derive(Clone, Default)]
pub(crate) struct TaskTracker(Arc<Mutex<VecDeque<TaskRecord>>>);

impl TaskTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<TaskRecord>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn snapshot(&self) -> serde_json::Value {
        let entries = self.lock();
        let select = |state: &str| -> Vec<_> {
            entries
                .iter()
                .filter(|t| t.state == state)
                .cloned()
                .collect()
        };
        let recent: Vec<_> = entries
            .iter()
            .rev()
            .filter(|t| terminal(t))
            .take(HISTORY)
            .cloned()
            .collect();
        serde_json::json!({"queued":select("queued"),"running":select("running"),"recent":recent,
            "scope":"local coordinator; volatile since process start"})
    }

    pub(crate) fn begin(
        &self,
        kind: &'static str,
        target: String,
        total: u64,
        unit: &'static str,
    ) -> TaskGuard {
        // Background controllers own their concurrency; always retain their live records.
        self.enqueue(kind, target, total, unit, "background")
            .expect("background enqueue cannot be rejected")
            .0
    }

    fn enqueue(
        &self,
        kind: &'static str,
        target: String,
        total: u64,
        unit: &'static str,
        source: &'static str,
    ) -> std::result::Result<(TaskGuard, TaskRecord), &'static str> {
        let mut entries = self.lock();
        if source == "manual" {
            if entries
                .iter()
                .filter(|t| !terminal(t) && t.source == "manual")
                .count()
                >= MAX_MANUAL
            {
                return Err("manual task queue is full");
            }
            if entries
                .iter()
                .any(|t| !terminal(t) && t.kind == kind && t.target == target)
            {
                return Err("matching operation already queued or running");
            }
        }
        let record = TaskRecord {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            state: "queued",
            source,
            target,
            queued_at_unix_ms: now_ms(),
            started_at_unix_ms: None,
            finished_at_unix_ms: None,
            completed_units: 0,
            total_units: total,
            unit,
            message: String::new(),
        };
        entries.push_back(record.clone());
        Ok((
            TaskGuard {
                tracker: self.clone(),
                id: record.id.clone(),
                finished: false,
            },
            record,
        ))
    }
}

fn terminal(t: &TaskRecord) -> bool {
    matches!(t.state, "completed" | "failed")
}

pub(crate) struct TaskGuard {
    tracker: TaskTracker,
    id: String,
    finished: bool,
}
impl TaskGuard {
    fn update(&self, f: impl FnOnce(&mut TaskRecord)) {
        let mut e = self.tracker.lock();
        if let Some(t) = e.iter_mut().find(|t| t.id == self.id) {
            f(t);
        }
    }

    pub(crate) fn queued(&self) {
        self.update(|t| t.state = "queued");
    }
    pub(crate) fn start(&self) {
        self.update(|t| {
            t.state = "running";
            t.started_at_unix_ms.get_or_insert_with(now_ms);
        });
    }
    pub(crate) fn advance(&self) {
        self.update(|t| t.completed_units = t.completed_units.saturating_add(1).min(t.total_units));
    }
    pub(crate) fn finish(mut self, successful: bool, message: impl Into<String>) {
        self.finish_inner(successful, message.into());
    }

    fn finish_inner(&mut self, successful: bool, message: String) {
        self.update(|t| {
            t.state = if successful { "completed" } else { "failed" };
            t.finished_at_unix_ms = Some(now_ms());
            t.message = message;
        });
        self.finished = true;
        let mut e = self.tracker.lock();
        while e.iter().filter(|t| terminal(t)).count() > HISTORY {
            if let Some(i) = e.iter().position(terminal) {
                e.remove(i);
            } else {
                break;
            }
        }
    }
}
impl Drop for TaskGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.finish_inner(false, "operation ended before confirmation".into());
        }
    }
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({"error":message.into()}))).into_response()
}

fn authorize(
    st: &V6State,
    h: &HeaderMap,
    admin: bool,
    policy: &str,
    operation: u32,
) -> std::result::Result<(), Box<Response>> {
    if !st.web_console.enabled {
        return Err(Box::new(StatusCode::NOT_FOUND.into_response()));
    }
    if console_auth(st, h, admin).is_none() {
        return Err(Box::new(webui::unauthorized()));
    }
    if !st.security.check(policy, operation, true) {
        return Err(Box::new(error(
            StatusCode::FORBIDDEN,
            "Kagi policy denied operation",
        )));
    }
    Ok(())
}

async fn leader(st: &V6State) -> std::result::Result<raftmeta::RaftStatus, Box<Response>> {
    let s = st.meta.status().await;
    if !st.meta.is_leader().await {
        return Err(Box::new(
            (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error":"submit this operation to the metadata leader", "leader":s.leader
                })),
            )
                .into_response(),
        ));
    }
    Ok(s)
}

pub(crate) async fn cluster(State(st): State<V6State>, headers: HeaderMap) -> Response {
    if let Err(r) = authorize(
        &st,
        &headers,
        false,
        "@api/v1/raft/status",
        security::common::OP_GETATTR,
    ) {
        return *r;
    }
    if !st
        .security
        .check("@api/v1/capacity", security::common::OP_GETATTR, true)
    {
        return error(
            StatusCode::FORBIDDEN,
            "Kagi policy denied capacity information",
        );
    }
    let can_admin = console_auth(&st, &headers, true).is_some();
    let raft = st.meta.status().await;
    let mut membership = st.meta.membership().await;
    let config = effective_cluster_config(&st).await;
    let mut nodes = cluster_console_summaries(&st).await;
    for h in &config.hosts {
        if let Some(voter) = membership.voters.get_mut(&h.id) {
            if voter.endpoint.is_empty() {
                voter.endpoint = h.endpoint.clone();
            }
            if voter.site.is_none() {
                voter.site = h.site.clone();
            }
            if voter.rack.is_none() {
                voter.rack = h.rack.clone();
            }
        }
        if !nodes.iter().any(|n| n["node_id"] == h.id) {
            nodes.push(serde_json::json!({"node_id":h.id,"site":h.site,"rack":h.rack,"reachable":false,"tasks":null,
                "task_reason":"node summary unavailable"}));
        }
    }
    for id in membership.voters.keys() {
        if !nodes.iter().any(|n| n["node_id"] == id.as_str()) {
            nodes.push(
                serde_json::json!({"node_id":id,"reachable":false,"tasks":null,
                "task_reason":"no configured storage endpoint for this voter"}),
            );
        }
    }
    // Tasks may contain object names. Redact them for all unauthorized keys even on a viewer's node.
    for n in &mut nodes {
        for state in ["queued", "running", "recent"] {
            if let Some(tasks) = n["tasks"].get_mut(state).and_then(|v| v.as_array_mut()) {
                for task in tasks {
                    let target = task["target"].as_str().unwrap_or_default();
                    if matches!(
                        task["kind"].as_str(),
                        Some("repair" | "proactive_repair" | "scrub")
                    ) && (!can_admin
                        || !st
                            .security
                            .check(target, security::common::OP_GETATTR, true))
                    {
                        task["target"] = serde_json::json!("[object hidden]");
                        task["message"] = serde_json::json!("[object-specific detail hidden]");
                    }
                }
            }
        }
    }
    let storage_hosts: Vec<_> = config.hosts.iter().map(|h| serde_json::json!({
        "id":h.id,"site":h.site,"rack":h.rack,"endpoint":h.endpoint,
        "disks": h.disks.iter().map(|d| serde_json::json!({"id":d.id,"capacity_bytes":d.capacity_bytes,"weight":d.weight,"storage_kind":d.storage_kind})).collect::<Vec<_>>()
    })).collect();
    let planned = config.placement_plan.is_some();
    Json(serde_json::json!({
        "can_admin":can_admin,"raft":raft,"membership":membership,"protection":st.protection_status().await,
        "nodes":nodes,"storage_hosts":storage_hosts,
        "layout":{"planned":planned,"placement_epoch":st.meta.store.state().await.placement_epoch,
            "can_add_directory_disk":!planned,"can_rebalance":!planned,"constraint":if planned {"Plan-backed topology requires a new validated plan and matching node configurations."} else {"Only directory-backed capacity on configured storage hosts; metadata membership does not provision or drain storage."}}
    })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MembershipChange {
    action: String,
    id: String,
}

fn has_quorum(m: &Membership, reachable: &BTreeSet<String>) -> bool {
    m.voters.keys().filter(|id| reachable.contains(*id)).count() >= m.quorum()
}

pub(crate) async fn change_membership(
    State(st): State<V6State>,
    headers: HeaderMap,
    Json(req): Json<MembershipChange>,
) -> Response {
    if let Err(r) = authorize(
        &st,
        &headers,
        true,
        "@api/v1/raft/membership",
        security::common::OP_WRITE,
    ) {
        return *r;
    }
    let _guard = st.management_lock.lock().await;
    let s = match leader(&st).await {
        Ok(s) => s,
        Err(r) => return *r,
    };
    if s.joint {
        return error(
            StatusCode::CONFLICT,
            "joint membership transition is already in progress",
        );
    }
    let old = st.meta.membership().await;
    let mut new = old.clone();
    let summaries = cluster_console_summaries(&st).await;
    let ready: BTreeSet<_> = summaries
        .iter()
        .filter_map(|n| {
            let id = n["node_id"].as_str()?;
            let caught_up = n["raft_node_id"] == id
                && n["term"].as_u64() == Some(s.term)
                && n["last_applied"].as_u64() == Some(s.commit_index)
                && n["last_log_index"].as_u64() == Some(s.last_log_index)
                && n["joint"].as_bool() == Some(false)
                && (id == s.node_id || n["leader"].as_str() == Some(s.node_id.as_str()));
            caught_up.then(|| id.to_string())
        })
        .collect();
    match req.action.as_str() {
        "add" => {
            if old.voters.contains_key(&req.id) {
                return error(StatusCode::CONFLICT, "node is already a metadata voter");
            }
            let Some(h) = st.data.cfg.hosts.iter().find(|h| h.id == req.id) else {
                return error(StatusCode::BAD_REQUEST,"configure and start the storage host with trusted identity before adding a voter");
            };
            if !h.endpoint.starts_with("https://") {
                return error(
                    StatusCode::BAD_REQUEST,
                    "metadata voter requires configured HTTPS",
                );
            }
            let now = now_ms();
            if !st.data.pq_keys.keys.read().await.values().any(|k| {
                k.node_id == req.id
                    && !k.revoked
                    && k.not_before_ms <= now
                    && k.not_after_ms.is_none_or(|end| end >= now)
            }) {
                return error(
                    StatusCode::BAD_REQUEST,
                    "candidate needs an active trusted ML-DSA identity",
                );
            }
            if !ready.contains(&req.id) {
                return error(StatusCode::CONFLICT,"candidate is not caught up to the current leader; bootstrap/catch up before admission");
            }
            new.voters.insert(
                req.id.clone(),
                RaftPeer {
                    id: req.id,
                    endpoint: h.endpoint.clone(),
                    site: h.site.clone(),
                    rack: h.rack.clone(),
                    pq_public_key_b64: None,
                },
            );
        }
        "remove" => {
            if req.id == s.node_id {
                return error(
                    StatusCode::CONFLICT,
                    "cannot remove the active leader; transfer leadership first",
                );
            }
            if new.voters.remove(&req.id).is_none() {
                return error(StatusCode::NOT_FOUND, "unknown metadata voter");
            }
            if new.voters.len() < 3 {
                return error(
                    StatusCode::CONFLICT,
                    "retain at least three metadata voters",
                );
            }
        }
        _ => return error(StatusCode::BAD_REQUEST, "action must be add or remove"),
    }
    // Bootstrap membership has an empty endpoint for the issuing node. Persist
    // its configured endpoint so the other voters can elect/replicate to it later.
    for voter in new.voters.values_mut() {
        if let Some(host) = st.data.cfg.hosts.iter().find(|h| h.id == voter.id) {
            if voter.endpoint.is_empty() {
                voter.endpoint = host.endpoint.clone();
            }
            if voter.site.is_none() {
                voter.site = host.site.clone();
            }
            if voter.rack.is_none() {
                voter.rack = host.rack.clone();
            }
        }
        if !voter.endpoint.starts_with("https://") {
            return error(
                StatusCode::CONFLICT,
                "all retained metadata voters need a configured HTTPS endpoint",
            );
        }
    }
    if !has_quorum(&old, &ready) || !has_quorum(&new, &ready) {
        return error(
            StatusCode::CONFLICT,
            "caught-up reachable voters do not satisfy both old and new majorities",
        );
    }
    let before = protection_status(&st.node_config, Some(&old), None);
    let after = protection_status(&st.node_config, Some(&new), None);
    if after.metadata_budget_validated == Some(false)
        || after
            .metadata_sites_without_quorum
            .iter()
            .any(|site| !before.metadata_sites_without_quorum.contains(site))
    {
        return error(
            StatusCode::CONFLICT,
            "change violates metadata failure-domain protection",
        );
    }
    match st.meta.change_membership_from(old,new).await {
        Ok((begin,finish)) => Json(serde_json::json!({"begin_index":begin,"finish_index":finish,"scope":"metadata voter only"})).into_response(),
        Err(e)=> error(StatusCode::SERVICE_UNAVAILABLE,format!("membership transition not confirmed: {e}; inspect Raft status before retrying")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CapacityChange {
    host: String,
    disk: PeerDisk,
}
pub(crate) async fn add_capacity(
    State(st): State<V6State>,
    headers: HeaderMap,
    Json(req): Json<CapacityChange>,
) -> Response {
    if let Err(r) = authorize(
        &st,
        &headers,
        true,
        "@api/v1/capacity",
        security::common::OP_WRITE,
    ) {
        return *r;
    }
    if !st.security.check(
        &format!("@api/v1/capacity/{}", req.host),
        security::common::OP_WRITE,
        true,
    ) {
        return error(StatusCode::FORBIDDEN, "Kagi policy denied this host");
    }
    let _guard = st.management_lock.lock().await;
    if let Err(r) = leader(&st).await {
        return *r;
    }
    let config = effective_cluster_config(&st).await;
    if config.placement_plan.is_some() {
        return error(
            StatusCode::CONFLICT,
            "new validated placement plan and coordinated node configuration required",
        );
    }
    let Some(host) = config.hosts.iter().find(|h| h.id == req.host) else {
        return error(StatusCode::NOT_FOUND, "unknown storage host");
    };
    if host.disks.iter().any(|d| d.id == req.disk.id) {
        return error(StatusCode::CONFLICT, "disk ID already exists");
    }
    let disk = &req.disk;
    if disk.storage_kind != storage::StorageKind::Directory
        || disk.device_path.is_some()
        || disk.serial_number.is_some()
        || disk.wwn.is_some()
        || !cluster::is_path_component(&disk.id)
        || !disk.weight.is_finite()
        || disk.weight <= 0.0
        || disk.capacity_bytes == 0
    {
        return error(StatusCode::BAD_REQUEST,"directory disks only; use a unique safe disk ID, positive capacity and finite positive weight, without device paths or identities");
    }
    if !cluster_console_summaries(&st)
        .await
        .iter()
        .any(|n| n["node_id"] == req.host)
    {
        return error(StatusCode::CONFLICT, "storage host unavailable");
    }
    capacity_add_unlocked(&st, req.host, AddCapacityRequest { disk: req.disk }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RebalanceRequest {}
pub(crate) async fn rebalance(
    State(st): State<V6State>,
    headers: HeaderMap,
    Json(_): Json<RebalanceRequest>,
) -> Response {
    if let Err(r) = authorize(
        &st,
        &headers,
        true,
        "@api/v1/capacity",
        security::common::OP_WRITE,
    ) {
        return *r;
    }
    let _guard = st.management_lock.lock().await;
    if let Err(r) = leader(&st).await {
        return *r;
    }
    if st.data.cfg.placement_plan.is_some() {
        return error(
            StatusCode::CONFLICT,
            "planned placement cannot be changed by a directory-layout rebalance",
        );
    }
    let Some(epoch) = st.meta.store.state().await.placement_epoch.checked_add(1) else {
        return error(StatusCode::CONFLICT, "placement epoch exhausted");
    };
    match committed(&st, MetadataCommand::SetPlacementEpoch { epoch }).await {
        Ok(i) => (
            StatusCode::ACCEPTED,
            Json(
                serde_json::json!({"placement_epoch":epoch,"raft_index":i,"rebalance":"scheduled"}),
            ),
        )
            .into_response(),
        Err(e) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("rebalance not confirmed: {e}"),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObjectTask {
    key: String,
}
pub(crate) async fn repair(
    State(st): State<V6State>,
    headers: HeaderMap,
    Json(req): Json<ObjectTask>,
) -> Response {
    object_task(st, headers, req.key, "repair").await
}
pub(crate) async fn scrub(
    State(st): State<V6State>,
    headers: HeaderMap,
    Json(req): Json<ObjectTask>,
) -> Response {
    object_task(st, headers, req.key, "scrub").await
}
async fn object_task(st: V6State, headers: HeaderMap, key: String, kind: &'static str) -> Response {
    let op = if kind == "repair" {
        security::common::OP_WRITE
    } else {
        security::common::OP_READ
    };
    let policy = if kind == "repair" {
        "@api/v1/repair"
    } else {
        "@api/v1/scrub"
    };
    if let Err(r) = authorize(&st, &headers, true, policy, op) {
        return *r;
    }
    if let Err(r) = leader(&st).await {
        return *r;
    }
    let Some(m) = st.meta.store.get(&key).await else {
        return error(StatusCode::NOT_FOUND, "object not found");
    };
    if !st
        .security
        .check(&key, op, m.fs.is_some_and(|f| f.privileged))
    {
        return error(StatusCode::FORBIDDEN, "Kagi object policy denied operation");
    }
    let (task, record) = match st.tasks.enqueue(kind, key.clone(), 1, "object", "manual") {
        Ok(v) => v,
        Err(e) => return error(StatusCode::CONFLICT, e),
    };
    // Admission only means the task was recorded. Leadership, object identity
    // and policy can change while it waits; recheck state at execution time.
    tokio::spawn(async move {
        let _foreground = st.maintenance.foreground();
        task.start();
        if !st.meta.is_leader().await {
            task.finish(false, "leadership changed before execution");
            return;
        }
        let Some(m) = st.meta.store.get(&key).await else {
            task.finish(false, "object no longer exists");
            return;
        };
        if !st
            .security
            .check(&key, op, m.fs.as_ref().is_some_and(|f| f.privileged))
        {
            task.finish(false, "Kagi object policy denied execution");
            return;
        }
        let data = effective_data(&st).await;
        data.manifests.write().await.insert(key.clone(), m);
        if kind == "repair" {
            match repair_object_with_health(&data, &key, &st.health).await {
                // A locally repaired fragment is not a completed cluster task
                // until its placement update crosses the Raft commit barrier.
                Ok(m) => match committed(
                    &st,
                    MetadataCommand::UpdateManifestPlacement { manifest: m },
                )
                .await
                {
                    Ok(i) => {
                        task.advance();
                        task.finish(true, format!("placement committed at Raft index {i}"));
                    }
                    Err(_) => task.finish(false, "repair placement commit not confirmed"),
                },
                Err(_) => task.finish(false, "repair failed; inspect node logs and storage health"),
            }
        } else {
            match scrub_object(&data, &key).await {
                Ok(chunks) => {
                    let healthy = chunks.values().all(|ok| *ok);
                    if !healthy {
                        st.monitor.emit(
                            "error",
                            "integrity",
                            &key,
                            "console scrub found invalid or unavailable fragments",
                        );
                    }
                    task.advance();
                    task.finish(
                        healthy,
                        format!(
                            "{} fragment checks, {} valid",
                            chunks.len(),
                            chunks.values().filter(|ok| **ok).count()
                        ),
                    );
                }
                Err(_) => task.finish(false, "scrub could not complete"),
            }
        }
    });
    (StatusCode::ACCEPTED, Json(record)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn capacity_admission_cannot_overflow_aggregate_bytes() {
        let (st, root) = crate::security_integration_tests::fixture().await;
        let h = &st.data.cfg.hosts[0];
        let mut extra = h.disks[0].clone();
        extra.id = "overflow-probe".to_string();
        extra.capacity_bytes = u64::MAX;
        assert!(!capacity_total_fits(&st.data.cfg, &h.id, &extra));
        extra.capacity_bytes = 4096;
        assert!(capacity_total_fits(&st.data.cfg, &h.id, &extra));
        drop(st);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn task_records_never_claim_unconfirmed_completion() {
        let tracker = TaskTracker::default();
        let t = tracker.begin("rebalance", "epoch 2".into(), 2, "objects");
        assert_eq!(tracker.snapshot()["queued"].as_array().unwrap().len(), 1);
        t.start();
        t.advance();
        assert_eq!(tracker.snapshot()["running"][0]["completed_units"], 1);
        drop(t);
        assert_eq!(tracker.snapshot()["recent"][0]["state"], "failed");
        assert_eq!(tracker.snapshot()["recent"][0]["completed_units"], 1);
    }
    #[tokio::test]
    async fn cluster_controls_enforce_viewer_and_admin_roles() {
        let (mut st, root) = crate::security_integration_tests::fixture().await;
        let mut cfg = (*st.data.cfg).clone();
        cfg.hosts.retain(|h| h.id == st.data.local_host);
        st.data.cfg = Arc::new(cfg);
        webui::upsert_user(
            &st.web_console.userdb,
            "admin",
            "admin-test-password",
            ConsoleRole::Admin,
        )
        .unwrap();
        let task = st
            .tasks
            .begin("repair", "secret/hidden".into(), 1, "object");
        let app = Router::new()
            .route("/ui/api/cluster", get(cluster))
            .route(
                "/ui/api/cluster/membership",
                axum::routing::post(change_membership),
            )
            .route(
                "/ui/api/cluster/capacity",
                axum::routing::post(add_capacity),
            )
            .route("/ui/api/cluster/rebalance", axum::routing::post(rebalance))
            .route("/ui/api/cluster/repair", axum::routing::post(repair))
            .route("/ui/api/cluster/scrub", axum::routing::post(scrub))
            .with_state(st.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/ui/api/cluster", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();
        assert_eq!(
            client.get(&base).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let view = client
            .get(&base)
            .basic_auth("viewer", Some("test-only-password"))
            .send()
            .await
            .unwrap();
        assert_eq!(view.status(), StatusCode::OK);
        let data: serde_json::Value = view.json().await.unwrap();
        assert_eq!(data["can_admin"], false);
        assert_eq!(data["nodes"][0]["reachable"], true);
        assert_eq!(
            data["nodes"][0]["tasks"]["queued"][0]["target"],
            "[object hidden]"
        );
        for (path, body) in [
            (
                "membership",
                serde_json::json!({"action":"remove","id":"test"}),
            ),
            (
                "capacity",
                serde_json::json!({"host":"test","disk":{"id":"extra","storage_kind":"directory","capacity_bytes":1024}}),
            ),
            ("rebalance", serde_json::json!({})),
            ("repair", serde_json::json!({"key":"ordinary"})),
            ("scrub", serde_json::json!({"key":"ordinary"})),
        ] {
            let url = format!("{base}/{path}");
            assert_eq!(
                client.post(&url).json(&body).send().await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                client
                    .post(&url)
                    .basic_auth("viewer", Some("test-only-password"))
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                client
                    .post(&url)
                    .basic_auth("admin", Some("admin-test-password"))
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::CONFLICT
            );
        }
        server.abort();
        drop(task);
        drop(st);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manual_queue_is_bounded_and_duplicate_safe() {
        let tracker = TaskTracker::default();
        let mut guards = Vec::new();
        for i in 0..MAX_MANUAL {
            guards.push(
                tracker
                    .enqueue("repair", i.to_string(), 1, "object", "manual")
                    .unwrap()
                    .0,
            );
        }
        assert!(tracker
            .enqueue("repair", "next".into(), 1, "object", "manual")
            .is_err());
        guards.pop();
        assert!(tracker
            .enqueue("repair", "0".into(), 1, "object", "manual")
            .is_err());
        assert!(tracker
            .enqueue("repair", "next".into(), 1, "object", "manual")
            .is_ok());
    }
}
