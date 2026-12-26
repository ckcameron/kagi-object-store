// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Copyright (c) 2026 CK Cameron. Licensed under CC BY-NC-SA 4.0.
//! Kagi node operations-console support.
//!
//! The console uses a local Argon2id user database, role checks, lightweight host telemetry,
//! bounded log tailing, and an embedded dark browser UI. Cluster-wide views are assembled by
//! the daemon through authenticated internal endpoints; this module deliberately keeps local
//! authentication and presentation helpers independent of Raft/data-path state.

use anyhow::{bail, Context, Result};
use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
/// Browser operations-console configuration.
pub struct WebConsoleConfig {
    /// Enable console routes. Default: true.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Local Argon2 user database. Default: /etc/kagi/users.yaml.
    #[serde(default = "default_userdb")]
    pub userdb: PathBuf,
    /// Log file exposed by the authenticated console. Default: /var/log/kagi/kagi.log.
    #[serde(default = "default_log_path")]
    pub log_path: PathBuf,
    /// Maximum log lines returned per request. Default: 500.
    #[serde(default = "default_log_lines")]
    pub max_log_lines: usize,
    /// Optional explicit bindings of authenticated console accounts to native ACL identities.
    /// Unmapped accounts have only their server-derived console principal and EVERYONE@.
    #[serde(default)]
    pub object_unix_identities: BTreeMap<String, ConsoleUnixIdentity>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleUnixIdentity {
    pub uid: u32,
    #[serde(default)]
    pub gids: Vec<u32>,
}

fn default_enabled() -> bool {
    true
}

fn default_userdb() -> PathBuf {
    PathBuf::from("/etc/kagi/users.yaml")
}

fn default_log_path() -> PathBuf {
    PathBuf::from("/var/log/kagi/kagi.log")
}

fn default_log_lines() -> usize {
    500
}
impl Default for WebConsoleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            userdb: default_userdb(),
            log_path: default_log_path(),
            max_log_lines: default_log_lines(),
            object_unix_identities: BTreeMap::new(),
        }
    }
}
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// Local operations-console authorization level.
pub enum ConsoleRole {
    Viewer,
    Admin,
}
impl ConsoleRole {
    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin)
    }
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ConsoleUser {
    pub username: String,
    pub password_hash: String,
    pub role: ConsoleRole,
}
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ConsoleUserDb {
    #[serde(default)]
    pub users: Vec<ConsoleUser>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ConsoleIdentity {
    pub username: String,
}

pub fn load_userdb(path: &Path) -> Result<ConsoleUserDb> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(serde_saphyr::from_str(&s).context("parse Kagi console userdb")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ConsoleUserDb::default()),
        Err(e) => Err(e.into()),
    }
}

/// Hash the password with a fresh salt and replace the user database by renaming a
/// temporary file.
pub fn upsert_user(path: &Path, username: &str, password: &str, role: ConsoleRole) -> Result<()> {
    if username.trim().is_empty() {
        bail!("username must not be empty")
    }
    let mut db = load_userdb(path)?;
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| anyhow::anyhow!("salt: {e}"))?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("argon2: {e}"))?
        .to_string();
    if let Some(u) = db.users.iter_mut().find(|u| u.username == username) {
        u.password_hash = hash;
        u.role = role;
    } else {
        db.users.push(ConsoleUser {
            username: username.into(),
            password_hash: hash,
            role,
        });
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_saphyr::to_string(&db)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

/// Return the configured identity only after password verification and any required
/// administrator check.
pub fn authenticate_basic(
    headers: &axum::http::HeaderMap,
    userdb: &Path,
    admin: bool,
) -> Option<ConsoleIdentity> {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let enc = auth.strip_prefix("Basic ")?;
    let raw = B64.decode(enc).ok()?;
    let pair = String::from_utf8(raw).ok()?;
    let (username, password) = pair.split_once(':')?;
    let db = load_userdb(userdb).ok()?;
    let user = db.users.into_iter().find(|u| u.username == username)?;
    let parsed = PasswordHash::new(&user.password_hash).ok()?;
    if Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_err()
    {
        return None;
    }
    if admin && !user.role.is_admin() {
        return None;
    }
    Some(ConsoleIdentity {
        username: user.username,
    })
}

pub fn unauthorized() -> axum::response::Response {
    use axum::response::IntoResponse;
    let mut r = (
        axum::http::StatusCode::UNAUTHORIZED,
        "Kagi console authentication required",
    )
        .into_response();
    r.headers_mut().insert(
        axum::http::header::WWW_AUTHENTICATE,
        axum::http::HeaderValue::from_static("Basic realm=\"Kagi\", charset=\"UTF-8\""),
    );
    r
}

pub fn append_log(path: &Path, node: &str, message: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(f, "{ts} [{node}] {message}");
    }
}

pub fn tail_log(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(mut f) = fs::File::open(path) else {
        return vec![];
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return vec![];
    };
    let take = len.min(1024 * 1024);
    let _ = f.seek(SeekFrom::End(-(take as i64)));
    let mut s = String::new();
    let _ = f.read_to_string(&mut s);
    let mut lines = s.lines().map(str::to_string).collect::<Vec<_>>();
    if lines.len() > max_lines {
        lines.drain(0..lines.len() - max_lines);
    }
    lines
}
#[derive(Debug, Clone, Serialize)]
pub struct SystemStats {
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    pub mem_total_bytes: u64,
    pub mem_available_bytes: u64,
    pub uptime_seconds: f64,
}

pub fn system_stats() -> SystemStats {
    let loads = fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect::<Vec<f64>>();
    let mut total = 0;
    let mut avail = 0;
    for line in fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
    {
        if let Some(v) = line.strip_prefix("MemTotal:") {
            total = v
                .split_whitespace()
                .next()
                .and_then(|x| x.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024;
        }
        if let Some(v) = line.strip_prefix("MemAvailable:") {
            avail = v
                .split_whitespace()
                .next()
                .and_then(|x| x.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024;
        }
    }
    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0);
    SystemStats {
        load1: *loads.first().unwrap_or(&0.0),
        load5: *loads.get(1).unwrap_or(&0.0),
        load15: *loads.get(2).unwrap_or(&0.0),
        mem_total_bytes: total,
        mem_available_bytes: avail,
        uptime_seconds: uptime,
    }
}
pub const INDEX_HTML: &str = concat!(
    r###"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Kagi Console</title>
<style>
"###,
    include_str!("webui.css"),
    r###"
</style>
</head>
<body>
<div class="console-header">
<header>
  <div class="brand"><svg viewBox="0 0 40 40" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 2 36 11v18L20 38 4 29V11z"/><path d="m4 11 16 9 16-9M20 20v18"/><circle cx="20" cy="16" r="4" fill="#09151f"/><path d="M20 20v6"/></svg>KAGI</div>
  <div class="console-title"><b>Distributed Object Storage Console</b><div id="node" class="sub">loading…</div></div>
  <div class="connection"><div id="status" class="badge" data-state="connecting" role="status" aria-live="polite">connecting</div><div id="connectionDetail" class="muted" role="status"></div></div>
</header>
<div id="protectionWarning" class="protection-warning" role="status" hidden></div>
</div>
<noscript><p class="alert">This console requires JavaScript. Enable it and reload the page.</p></noscript>
<main>
<nav class="tabs" aria-label="Console navigation">
  <button class="tab active" data-tab="overview" aria-pressed="true" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/></svg>Overview</button>
  <button class="tab" data-tab="performance" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M3 19V5m0 14h18M5 14l5-5 4 4 6-8"/></svg>Performance</button>
  <button class="tab" data-tab="cluster" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><rect x="9" y="2" width="6" height="5" rx="1"/><rect x="2" y="17" width="6" height="5" rx="1"/><rect x="16" y="17" width="6" height="5" rx="1"/><path d="M12 7v5M5 17v-5h14v5"/></svg>Cluster management</button>
  <button class="tab" data-tab="tasks" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><rect x="4" y="3" width="16" height="18" rx="2"/><path d="m7 8 1 1 2-2m3 2h4m-10 5 1 1 2-2m3 2h4"/></svg>Node tasks</button>
  <button class="tab" data-tab="objects" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="m12 2 10 5-10 5L2 7l10-5zM2 7v10l10 5 10-5V7M12 12v10"/></svg>Objects</button>
  <button class="tab" data-tab="buckets" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v14c0 4 16 4 16 0V5M4 12c0 4 16 4 16 0"/></svg>Buckets & Lifecycle</button>
  <button class="tab" data-tab="logs" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M5 2h10l4 4v16H5zM15 2v5h4M8 11h8m-8 4h8m-8 4h5"/></svg>Logs</button>
  <button class="tab" data-tab="security" aria-pressed="false" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="m12 2 9 4v6c0 5-4 9-9 10-5-1-9-5-9-10V6zM8 12l3 3 5-6"/></svg>Security & Integrity</button>
</nav>

<section data-page="overview" class="active">
  <div id="kpis" class="grid"></div>
  <div class="card"><h2>Cluster nodes</h2><div id="nodes"></div></div>
</section>

<section data-page="performance">
  <div class="card">
    <h2>Live and historical keyspace statistics</h2>
    <div class="row">
      <label>View
        <select id="perfGroup">
          <option value="keyspace">keyspace</option>
          <option value="site">site</option>
          <option value="rack">rack</option>
          <option value="host">host</option>
          <option value="disk">disk</option>
        </select>
      </label>
      <label>History
        <select id="perfWindow">
          <option value="60000">1 minute</option>
          <option value="300000">5 minutes</option>
          <option value="3600000" selected>1 hour</option>
          <option value="21600000">6 hours</option>
          <option value="86400000">24 hours</option>
        </select>
      </label>
      <button id="refreshPerf">Refresh</button>
    </div>
    <div id="perfTable"></div>
  </div>
  <div class="card"><h2>Keyspace throughput history</h2><div class="chart-legend"><span><i aria-hidden="true"></i>Read</span><span><i class="write" aria-hidden="true"></i>Write</span></div><canvas id="perfChart" width="1200" height="220"></canvas></div>
  <div class="card"><h2>Current errors and alerts</h2><div id="perfAlerts" class="muted">No current alerts.</div></div>
</section>

<section data-page="objects">
  <div class="card">
    <h2>Object operations</h2>
    <p class="muted">PUT, GET and DELETE are routed to the elected Raft leader from this console. Writes require an administrator account with the object's native ACL permissions. Transfers are limited to 16 MiB in the browser; use the native client for larger objects.</p>
    <div class="row"><input id="operationKey" class="grow" placeholder="Object key, e.g. demo/example.txt" aria-label="Object key"><input id="uploadFile" type="file" aria-label="Object file"></div>
    <div class="row"><button id="putObject">PUT file (admin)</button><button id="getObject">GET / download</button><button id="deleteObject">DELETE (admin)</button></div>
    <p class="muted">PUT inherits the bucket's WORM default and creates a version. DELETE creates a logical delete marker, not a version purge or governance bypass.</p>
    <p id="operationStatus" role="status" aria-live="polite" style="white-space:pre-wrap"></p>
  </div>
  <div class="card"><h2>Object explorer</h2><div class="row"><input id="prefix" class="grow" placeholder="prefix / bucket / object key"><button id="search">Search</button></div><div id="objects"></div></div>
  <div class="card"><h2>Object detail</h2><div id="objectDetail" class="muted">Select an object.</div></div>
</section>

<section data-page="buckets">
  <div class="grid">
    <div class="card">
      <h2>Create/update bucket</h2>
      <div class="row"><input id="bucketName" placeholder="bucket name" aria-label="Bucket name"><label>Retention mode <select id="wormMode"><option>none</option><option>governance</option><option>compliance</option></select></label></div>
      <div class="row"><label>Retention period <input id="retainAmount" type="number" min="1" max="100000000" step="1" placeholder="number" aria-label="Retention duration" disabled></label>
        <select id="retainUnit" aria-label="Retention unit" disabled><option>minutes</option><option>hours</option><option selected>days</option><option>months</option><option>years</option></select></div>
      <div id="retainPreview" class="muted" role="status">No time-based retention.</div>
      <p class="muted">Periods are converted to an absolute UTC retention deadline at save time; days are 24 hours, months and years are calendar-based and clamp to the last valid day. Bucket defaults apply to new writes and do not remove existing object retention or legal holds.</p>
      <div class="row"><label><input id="legalHold" type="checkbox"> legal hold</label><label><input id="versioning" type="checkbox" checked> versioning</label><button id="saveBucket">Save (admin)</button><button id="resetBucket">New bucket</button></div>
      <p id="bucketStatus" role="status" aria-live="polite"></p>
    </div>
    <div class="card"><h2>Buckets</h2><div id="buckets"></div></div>
  </div>
</section>

<section data-page="logs">
  <div class="card"><h2>Log console</h2><div class="row"><select id="logScope"><option value="local">local</option><option value="cluster">keyspace-wide</option></select><button id="refreshLogs">Refresh</button></div><pre id="logs"></pre></div>
</section>

<section data-page="security">
  <div class="card"><h2>Security and integrity findings</h2><button id="refreshAudit">Refresh</button><div id="auditFindings" class="audit-findings"></div></div>
  <div class="card"><h2>Live node events</h2><p id="eventsConnection" class="muted" role="status">Not connected.</p><pre id="securityEvents"></pre></div>
</section>
"###,
    include_str!("webui_cluster.html"),
    r###"
</main>

<script>
"###,
    include_str!("webui_client.js"),
    r###"
const q=s=>document.querySelector(s);
const fmt=n=>new Intl.NumberFormat().format(n||0);
const bytes=n=>{let x=Number(n||0),u=['B','KiB','MiB','GiB','TiB','PiB'],i=0;while(x>=1024&&i<u.length-1){x/=1024;i++}return x.toFixed(i?1:0)+' '+u[i]};
const rate=n=>bytes(n)+'/s';
async function api(p,o){return KagiConsoleTransport.request(p,o,async r=>{let t=await r.text();return t?JSON.parse(t):null})}

let displayedProtectionWarnings;
function showProtectionWarnings(protection){
  const warnings=protection?.warnings||[], next=JSON.stringify(warnings);
  if(next===displayedProtectionWarnings)return;
  displayedProtectionWarnings=next;
  const banner=q('#protectionWarning');
  banner.hidden=warnings.length===0;
  banner.classList.toggle('critical',warnings.some(w=>w.severity==='critical'));
  banner.replaceChildren(...warnings.map(w=>{
    const row=document.createElement('p');
    row.textContent=(w.severity==='critical'?'DANGER · ':'WARNING · ')+w.message;
    return row;
  }));
}

const overview=KagiConsoleTransport.singleFlight(async function(){
  try{
    let d=await api('/ui/api/summary'),t=d.local.telemetry||{};
    q('#node').textContent=d.local.node_id+' · '+d.local.role+' · '+d.local.site+'/'+d.local.rack;
    showProtectionWarnings(d.protection);
    q('#status').textContent='online';q('#status').dataset.state='online';
    q('#connectionDetail').textContent='';
    startEventStream();
    q('#kpis').replaceChildren(...[
      ['Objects',fmt(d.cluster.objects),'teal'],['Logical data',bytes(d.cluster.logical_bytes),'blue'],
      ['Physical data',bytes(d.cluster.physical_bytes),'violet'],['Capacity',bytes(d.cluster.capacity_bytes),'blue'],
      ['Fragments',fmt(d.cluster.fragments),'violet'],['Healthy resources',fmt(d.cluster.healthy_resources),'green'],
      ['Read',rate(t.total_read_bytes_per_second),'teal'],['Write',rate(t.total_write_bytes_per_second),'blue']
    ].map(([name,value,tone])=>{
      const tile=document.createElement('div'),label=document.createElement('div'),metric=document.createElement('div');
      tile.className='card metric-card tone-'+tone;label.className='muted';label.textContent=name;
      metric.className='kpi';metric.textContent=value;tile.append(label,metric);return tile;
    }));
    const table=document.createElement('table'),head=document.createElement('tr');
    for(const key of ['Node','Role','Site / rack','Read','Write','IOPS','Load']){
      const th=document.createElement('th');th.textContent=key;head.append(th);
    }
    table.append(head);
    for(const n of d.nodes){
      const x=n.telemetry||{},tr=document.createElement('tr');
      for(const value of [n.node_id,n.role,(n.site||'-')+' / '+(n.rack||'-'),
        rate(x.total_read_bytes_per_second),rate(x.total_write_bytes_per_second),
        fmt((x.total_read_iops||0)+(x.total_write_iops||0)),Number(n.system?.load1||0).toFixed(2)]){
        const td=document.createElement('td');td.textContent=String(value);tr.append(td);
      }
      table.append(tr);
    }
    q('#nodes').replaceChildren(table);
  }catch(e){q('#status').textContent='offline / stale';q('#status').dataset.state='offline';q('#connectionDetail').textContent=e.message}
});

function latestSamples(data){
  return data.nodes.map(node=>({node:node.node,samples:node.samples||[],sample:(node.samples||[]).at(-1)})).filter(x=>x.sample);
}

function metricRow(key,samples){
  let disks=samples.flatMap(s=>s.disks||[]),nets=samples.flatMap(s=>s.networks||[]);
  return {
    key,
    read:samples.reduce((a,s)=>a+(s.total_read_bytes_per_second||0),0),
    write:samples.reduce((a,s)=>a+(s.total_write_bytes_per_second||0),0),
    iops:samples.reduce((a,s)=>a+(s.total_read_iops||0)+(s.total_write_iops||0),0),
    queue:disks.reduce((a,d)=>a+(d.queue_depth||0),0),
    latency:disks.length?disks.reduce((a,d)=>a+(d.average_read_latency_ms||0)+(d.average_write_latency_ms||0),0)/(disks.length*2):0,
    rx:nets.reduce((a,n)=>a+(n.rx_bytes_per_second||0),0),
    tx:nets.reduce((a,n)=>a+(n.tx_bytes_per_second||0),0)
  };
}

function groupedRows(latest,group){
  if(group==='disk'){
    return latest.flatMap(x=>(x.sample.disks||[]).map(d=>({
      key:x.node+'/'+d.disk,read:d.read_bytes_per_second||0,write:d.write_bytes_per_second||0,
      iops:(d.read_iops||0)+(d.write_iops||0),queue:d.queue_depth||0,
      latency:((d.average_read_latency_ms||0)+(d.average_write_latency_ms||0))/2,
      rx:0,tx:0,disk:d,node:x.node
    })));
  }
  let groups=new Map();
  for(const x of latest){
    let key=group==='keyspace'?'keyspace':group==='site'?(x.sample.site||'unassigned'):group==='rack'?((x.sample.site||'unassigned')+'/'+(x.sample.rack||'unassigned')):x.node;
    if(!groups.has(key))groups.set(key,[]);
    groups.get(key).push(x.sample);
  }
  return [...groups.entries()].map(([key,samples])=>metricRow(key,samples));
}

function drawPerf(data){
  const canvas=q('#perfChart'),ctx=canvas.getContext('2d');
  ctx.clearRect(0,0,canvas.width,canvas.height);
  let buckets=new Map();
  for(const node of data.nodes){
    for(const s of node.samples||[]){
      let b=Math.floor(Number(s.unix_ms)/5000)*5000;
      let v=buckets.get(b)||[0,0];v[0]+=s.total_read_bytes_per_second||0;v[1]+=s.total_write_bytes_per_second||0;buckets.set(b,v);
    }
  }
  let points=[...buckets.entries()].sort((a,b)=>a[0]-b[0]);
  if(points.length<2)return;
  let max=Math.max(1,...points.flatMap(p=>p[1]));
  const line=(idx,stroke)=>{ctx.beginPath();ctx.strokeStyle=stroke;ctx.lineWidth=2;points.forEach((p,i)=>{let x=i/(points.length-1)*(canvas.width-20)+10,y=canvas.height-10-p[1][idx]/max*(canvas.height-20);i?ctx.lineTo(x,y):ctx.moveTo(x,y)});ctx.stroke()};
  line(0,'#19d3e6');line(1,'#3388ff');
}

async function tuneDisk(node,disk,body){
  if(node!==q('#node').textContent.split(' · ')[0]){alert('Disk controls are available on the node that owns the disk.');return}
  try{await api('/ui/api/disk/'+encodeURIComponent(disk)+'/tune',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(body)});refreshPerformance()}catch(e){alert(e.message)}
}

const refreshPerformance=KagiConsoleTransport.singleFlight(async function(){
  let windowMs=Number(q('#perfWindow').value),after=Date.now()-windowMs;
  try{
    let d=await api('/ui/api/telemetry?after_ms='+after),rows=groupedRows(latestSamples(d),q('#perfGroup').value);
    const tableRows=rows.map(r=>{
      const controls=document.createElement('div');controls.className='row';
      if(r.disk){
        const select=document.createElement('select');
        select.setAttribute('aria-label','Scheduler for '+r.key);
        for(const scheduler of r.disk.available_schedulers||[]){
          const option=document.createElement('option');option.value=scheduler;
          option.textContent=scheduler;option.selected=scheduler===r.disk.scheduler;select.append(option);
        }
        select.addEventListener('change',()=>tuneDisk(r.node,r.disk.disk,{scheduler:select.value}));
        const write=document.createElement('button');write.textContent='write cache';
        write.addEventListener('click',()=>tuneDisk(r.node,r.disk.disk,{write_cache_enabled:!(r.disk.write_cache||'').includes('write back')}));
        const read=document.createElement('button');read.textContent='read cache';
        read.addEventListener('click',()=>tuneDisk(r.node,r.disk.disk,{read_cache_enabled:!(Number(r.disk.read_ahead_kb||0)>0)}));
        controls.append(select,write,read);
      }else controls.textContent='-';
      return [r.key,rate(r.read),rate(r.write),fmt(r.iops.toFixed(0)),fmt(r.queue),r.latency.toFixed(2)+' ms',rate(r.rx)+' / '+rate(r.tx),controls];
    });
    q('#perfTable').replaceChildren(consoleTable(['Scope','Read','Write','IOPS','Queue','Latency','Network RX/TX','Disk controls'],tableRows));
    drawPerf(d);
  }catch(e){q('#perfTable').textContent=e.message}
});

// The explorer uses textContent and DOM nodes for attacker-controlled object keys and bucket names.
function consoleTable(columns,rows){
  const table=document.createElement('table'),header=table.insertRow();
  columns.forEach(name=>{const th=document.createElement('th');th.textContent=name;header.append(th)});
  for(const cells of rows){
    const row=table.insertRow();
    for(const value of cells){
      const cell=row.insertCell();
      if(value instanceof Node)cell.append(value);
      else cell.textContent=String(value??'');
    }
  }
  return table;
}
function objectPath(key,metadata=false){
  if(!key||['.','..','/'].includes(key)||/[\x00-\x1f\x7f]/.test(key)||new TextEncoder().encode(key).length>4096)
    throw new Error('Enter a valid object key (max 4096 UTF-8 bytes).');
  // Encode the whole key, including slashes, to preserve exact object identity
  // without letting the browser normalize path components.
  return (metadata?'/ui/api/object/':'/ui/api/object-data/')+encodeURIComponent(key);
}
async function objects(){
  try{
    const d=await api('/ui/api/objects?prefix='+encodeURIComponent(q('#prefix').value));
    q('#objects').replaceChildren(consoleTable(['Key','Bytes','Version','EC'],d.map(o=>{
      const button=document.createElement('button');button.textContent=o.key;
      button.addEventListener('click',()=>{
        q('#operationKey').value=o.key;
        detail(o.key).catch(e=>q('#objectDetail').textContent=e.message);
      });
      return [button,bytes(o.bytes),o.version,o.erasure_scheme+' '+o.data_shards+'+'+o.parity_shards];
    })));
  }catch(e){q('#objects').textContent=e.message}
}
async function detail(k){
  const d=await api(objectPath(k,true));
  const title=document.createElement('h3'),info=document.createElement('pre');
  title.textContent=d.manifest.key+' · '+d.manifest.erasure_scheme+' · '+bytes(d.manifest.bytes);
  if(d.key_position_hex)d.manifest.key_position=d.key_position_hex;
  if(d.manifest.planned_placement){
    d.manifest.planned_placement.position=d.key_position_hex;
    for(const locations of d.manifest.planned_placement.locations)
      for(const location of locations)location.position=location.position_hex;
  }
  for(const fragment of d.manifest.fragments||[])
    if(fragment.position_hex)fragment.position=fragment.position_hex;
  info.textContent=JSON.stringify(d,null,2);
  q('#objectDetail').replaceChildren(title,info);
}
async function objectOperation(method){
  const status=q('#operationStatus'),key=q('#operationKey').value;
  const controls=['#putObject','#getObject','#deleteObject'].map(q);
  try{
    const path=objectPath(key),file=q('#uploadFile').files[0];
    if(method==='PUT'){
      if(!file)throw new Error('Choose a file to upload.');
      if(file.size>16*1024*1024)throw new Error('Choose a file of 16 MiB or less, or use the native client.');
      if(!confirm('PUT file '+file.name+' to key '+key+'? This creates a new version if the key exists.'))return;
    }
    if(method==='DELETE'&&!confirm('Logically DELETE '+key+'? This creates a delete marker; historical versions and WORM data remain.'))return;
    controls.forEach(button=>button.disabled=true);
    status.textContent=method+' '+key+'…';
    // Do not follow redirects with cached HTTP authentication or submit caller-controlled identity headers.
    const opts={method,credentials:'same-origin',redirect:'error',cache:'no-store'};
    if(method==='PUT'){opts.headers={'content-type':'application/octet-stream'};opts.body=file}
    const data=await KagiConsoleTransport.request(path,{...opts,timeoutMs:60000},response=>method==='GET'?response.blob():response.text());
    if(method==='GET'){
      const blob=data,url=URL.createObjectURL(blob),link=document.createElement('a');
      link.href=url;link.download=key.split('/').filter(Boolean).at(-1)||'object.bin';
      document.body.append(link);link.click();link.remove();setTimeout(()=>URL.revokeObjectURL(url),1000);
      status.textContent='GET '+key+': '+bytes(blob.size)+' downloaded.';
    }else{
      status.textContent=method+' '+key+' succeeded'+(method==='DELETE'?' (logical marker).':'.');
      if(method==='PUT')await detail(key).catch(e=>q('#objectDetail').textContent=e.message);
      else q('#objectDetail').textContent='Object logically deleted; historical versions remain.';
      await objects();
    }
  }catch(e){status.textContent=e.message}
  finally{controls.forEach(button=>button.disabled=false)}
}

// Positive whole units; UTC calendar months/years clamp Jan 31, leap days, etc.
// Pure function separated for direct regression tests.
function retentionDeadline(amount,unit,now=Date.now()){
  if(!Number.isSafeInteger(amount)||amount<=0)throw new Error('Enter a positive whole retention period.');
  let target;
  if(unit==='minutes'||unit==='hours'||unit==='days'){
    target=now+amount*({minutes:60000,hours:3600000,days:86400000}[unit]);
  }else if(unit==='months'||unit==='years'){
    const date=new Date(now),day=date.getUTCDate();
    const months=amount*(unit==='years'?12:1);
    if(!Number.isSafeInteger(months))throw new Error('Retention period is too large.');
    date.setUTCDate(1);
    date.setUTCMonth(date.getUTCMonth()+months);
    const last=new Date(date.getTime());
    last.setUTCMonth(last.getUTCMonth()+1,0);
    date.setUTCDate(Math.min(day,last.getUTCDate()));
    target=date.getTime();
  }else throw new Error('Choose a valid retention unit.');
  if(!Number.isSafeInteger(target)||target<=now||!Number.isFinite(new Date(target).getTime())||
      new Date(target).getUTCFullYear()>9999)throw new Error('Retention deadline exceeds supported date range.');
  return target;
}
let editingBucket=null;
function editBucket(bucket){
  editingBucket=bucket;q('#bucketName').value=bucket.name;
  q('#wormMode').value=bucket.default_worm.mode;q('#retainAmount').value='';
  q('#legalHold').checked=!!bucket.default_worm.legal_hold;
  q('#versioning').checked=!!bucket.versioning;
  updateRetentionPreview();
}
function resetBucket(){
  editingBucket=null;q('#bucketName').value='';q('#wormMode').value='none';
  q('#retainAmount').value='';q('#retainUnit').value='days';q('#legalHold').checked=false;
  q('#versioning').checked=true;q('#bucketStatus').textContent='';updateRetentionPreview();
}
function selectedRetention(){
  const mode=q('#wormMode').value;
  if(mode==='none')return null;
  if(q('#retainAmount').value===''){
    const until=editingBucket?.default_worm?.retain_until_unix_ms;
    if(editingBucket?.name===q('#bucketName').value&&editingBucket.default_worm.mode===mode&&Number(until)>Date.now())
      return Number(until);
    throw new Error('Enter a future retention period.');
  }
  return retentionDeadline(Number(q('#retainAmount').value),q('#retainUnit').value);
}
function updateRetentionPreview(){
  const none=q('#wormMode').value==='none';
  q('#retainAmount').disabled=none;q('#retainUnit').disabled=none;
  try{const until=selectedRetention();q('#retainPreview').textContent=until===null?'No time-based retention.':'Retain until '+new Date(until).toISOString()}
  catch(e){q('#retainPreview').textContent=e.message}
}
async function buckets(){
  try{
    const d=await api('/ui/api/buckets');
    q('#buckets').replaceChildren(consoleTable(['Name','Mode','Retain until UTC','Legal hold','Versioning','Action'],Object.values(d).map(b=>{
      const edit=document.createElement('button');edit.textContent='Edit';edit.addEventListener('click',()=>editBucket(b));
      const until=b.default_worm.retain_until_unix_ms;
      const date=until==null?'-':new Date(Number(until));
      return [b.name,b.default_worm.mode,date==='-'?date:(Number.isFinite(date.getTime())?date.toISOString():'Outside browser date range'),
        b.default_worm.legal_hold?'yes':'no',b.versioning?'yes':'no',edit];
    })));
  }catch(e){q('#buckets').textContent=e.message}
}
async function saveBucket(){
  const status=q('#bucketStatus'),button=q('#saveBucket');
  try{
    const name=q('#bucketName').value,existing=editingBucket?.name===name?editingBucket:null;
    if(!name.trim()||name.includes('/'))throw new Error('Bucket name must be one path segment.');
    const until=selectedRetention();
    if(!confirm('Save bucket defaults for '+name+'? This applies to subsequent writes, not existing object versions.'))return;
    button.disabled=true;
    const body={name,created_at_unix_ms:existing?.created_at_unix_ms||0,
      default_worm:{mode:q('#wormMode').value,retain_until_unix_ms:until,legal_hold:q('#legalHold').checked},
      versioning:q('#versioning').checked,tags:existing?.tags||{}};
    const saved=await api('/ui/api/buckets',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(body)});
    status.textContent='Bucket policy saved.';editBucket(saved);await buckets();
  }catch(e){status.textContent=e.message}
  finally{button.disabled=false}
}
const logs=KagiConsoleTransport.singleFlight(async function(){try{let d=await api('/ui/api/logs?scope='+q('#logScope').value);q('#logs').textContent=d.lines.join('\n')}catch(e){q('#logs').textContent=e.message}});
async function securityAudit(){
  const findings=q('#auditFindings');
  try{
    const d=await api('/v1/monitor/audit');
    if(!d.findings.length){findings.textContent='No findings returned.';return}
    findings.replaceChildren(...d.findings.map(f=>{
      const item=document.createElement('div'),heading=document.createElement('div'),tag=document.createElement('span');
      const message=document.createElement('p'),recommendation=document.createElement('p');
      const severity=String(f.severity||'unknown').toLowerCase();
      item.className='audit-item';item.dataset.severity=['critical','error','warning','info'].includes(severity)?severity:'unknown';
      heading.className='audit-heading';tag.className='state-label';tag.dataset.tone=severity==='critical'||severity==='error'?'bad':severity==='warning'?'warn':'info';
      tag.textContent=severity.toUpperCase();heading.append(tag);
      const resource=document.createElement('strong');resource.textContent=String(f.resource??'');heading.append(resource);
      message.textContent=String(f.message??'');recommendation.className='muted';recommendation.textContent=String(f.recommendation??'');
      item.append(heading,message,recommendation);return item;
    }));
  }catch(e){findings.textContent=e.message}
}

q('#refreshAudit').addEventListener('click',securityAudit);
q('#refreshPerf').addEventListener('click',refreshPerformance);
q('#perfGroup').addEventListener('change',refreshPerformance);
q('#perfWindow').addEventListener('change',refreshPerformance);
let eventStreamStarted=false;
function startEventStream(){
  if(eventStreamStarted)return;
  eventStreamStarted=true;
  const status=q('#eventsConnection');
  if(typeof EventSource!=='function'){status.textContent='Live event streaming is unavailable in this browser.';return}
  try{
    const eventSource=new EventSource('/v1/monitor/stream');
    status.textContent='Connecting to live events…';
    eventSource.addEventListener('open',()=>{status.textContent='Live events connected.'});
    eventSource.addEventListener('error',()=>{status.textContent='Live events unavailable; browser will reconnect.'});
    eventSource.addEventListener('kagi',e=>{
      let d;try{d=JSON.parse(e.data)}catch{status.textContent='Invalid live event received.';return}
      const el=q('#securityEvents');
      el.textContent=(el.textContent+'\n'+d.severity+' '+d.category+' '+d.resource+' '+d.message).split('\n').slice(-100).join('\n');
      if(['warning','error','critical'].includes(d.severity)){
        const alerts=q('#perfAlerts'),item=document.createElement('div');
        if(alerts.classList.contains('muted')){alerts.classList.remove('muted');alerts.textContent=''}
        item.className='alert';item.dataset.severity=d.severity;
        item.textContent=d.severity.toUpperCase()+' · '+d.category+' · '+d.resource+' · '+d.message;
        alerts.prepend(item);
        if(alerts.childElementCount>100)alerts.lastElementChild.remove();
      }
    });
    eventSource.addEventListener('gap',e=>{q('#securityEvents').textContent+='\nEvent gap: '+e.data});
  }catch(e){status.textContent='Live events unavailable: '+e.message}
}
document.querySelectorAll('.tab').forEach(b=>b.addEventListener('click',()=>{document.querySelectorAll('.tab').forEach(x=>{x.classList.remove('active');x.setAttribute('aria-pressed','false')});document.querySelectorAll('section[data-page]').forEach(x=>x.classList.remove('active'));b.classList.add('active');b.setAttribute('aria-pressed','true');document.querySelector('[data-page="'+b.dataset.tab+'"]').classList.add('active');if(b.dataset.tab==='performance')refreshPerformance();if(b.dataset.tab==='objects')objects();if(b.dataset.tab==='buckets')buckets();if(b.dataset.tab==='logs')logs();if(b.dataset.tab==='security')securityAudit()}));
q('#search').addEventListener('click',objects);
q('#putObject').addEventListener('click',()=>objectOperation('PUT'));
q('#getObject').addEventListener('click',()=>objectOperation('GET'));
q('#deleteObject').addEventListener('click',()=>objectOperation('DELETE'));
q('#saveBucket').addEventListener('click',saveBucket);
q('#resetBucket').addEventListener('click',resetBucket);
['#wormMode','#retainAmount','#retainUnit','#bucketName'].forEach(selector=>q(selector).addEventListener('input',updateRetentionPreview));q('#refreshLogs').addEventListener('click',logs);
overview();setInterval(overview,2000);setInterval(()=>{if(document.querySelector('[data-page="performance"]')?.classList.contains('active'))refreshPerformance();if(document.querySelector('[data-page="logs"]')?.classList.contains('active'))logs()},2000);
"###,
    include_str!("webui_cluster.js"),
    r###"
</script>
</body>
</html>"###
);
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_userdb_hashes_and_authenticates() {
        let p = std::env::temp_dir().join(format!("kagi-userdb-{}.yaml", std::process::id()));
        let _ = fs::remove_file(&p);
        upsert_user(
            &p,
            "alice",
            "correct horse battery staple",
            ConsoleRole::Admin,
        )
        .unwrap();
        let raw = B64.encode("alice:correct horse battery staple");
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            format!("Basic {raw}").parse().unwrap(),
        );
        let id = authenticate_basic(&h, &p, true).unwrap();
        assert_eq!(id.username, "alice");
        let _ = fs::remove_file(&p);
    }
}
