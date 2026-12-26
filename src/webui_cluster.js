// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Local console-only client: never send credentials to peer origins, and render
// server-supplied labels/errors as text (not markup).
const KagiClusterConsole = (() => {
  const units = {B: 1, MiB: 1024 ** 2, GiB: 1024 ** 3, TiB: 1024 ** 4};
  const byId = id => document.getElementById(id);
  const asArray = value => Array.isArray(value) ? value : [];
  const nodeId = node => node?.node_id ?? node?.id;
  const label = value => value == null || value === '' ? '—' : String(value);
  const fmtNumber = value => value == null ? '—' : new Intl.NumberFormat().format(value);
  const getRole = snapshot => String(snapshot?.raft?.role ?? '').toLowerCase();
  const voterIds = snapshot => {
    const fromMembership = snapshot?.membership?.voters;
    return fromMembership && typeof fromMembership === 'object' && !Array.isArray(fromMembership)
      ? Object.keys(fromMembership) : asArray(snapshot?.raft?.voters);
  };
  const mayMutate = snapshot => snapshot?.can_admin === true &&
    Boolean(snapshot.raft?.leader) && (getRole(snapshot) === 'follower' ||
    (getRole(snapshot) === 'leader' && snapshot.raft?.leader === snapshot.raft?.node_id)) &&
    snapshot.raft?.joint !== true;
  const capacityBytes = (value, unit) => {
    const amount = Number(value);
    if (!Object.hasOwn(units, unit) || !Number.isSafeInteger(amount) || amount <= 0)
      throw new Error('Capacity must be a positive whole number.');
    const size = amount * units[unit];
    if (!Number.isSafeInteger(size)) throw new Error('Capacity exceeds the safely representable byte range.');
    return size;
  };
  const progressInfo = task => {
    if (!task || task.completed_units == null) return {text: 'Not instrumented', percent: null};
    const done = Number(task.completed_units);
    const total = task.total_units == null ? null : Number(task.total_units);
    if (!Number.isFinite(done) || done < 0) return {text:'Not instrumented',percent:null};
    const unit = task.unit ? ' ' + task.unit : ' units';
    if (total == null || !Number.isFinite(total) || total <= 0)
      return {text: fmtNumber(done) + unit + ' · total unknown', percent:null};
    const percent = Math.min(100, Math.max(0, done / total * 100));
    return {text:fmtNumber(done) + ' / ' + fmtNumber(total) + unit,percent};
  };
  const rosterIds = snapshot => Array.from(new Set([
    ...asArray(snapshot?.nodes).map(nodeId),
    ...asArray(snapshot?.storage_hosts).map(nodeId),
    ...voterIds(snapshot)
  ].filter(x => typeof x === 'string' && x))).sort();
  const localNode = snapshot => snapshot?.raft?.node_id;
  const lookupNode = (snapshot, id) => asArray(snapshot?.nodes).find(n => nodeId(n) === id);
  const isReachable = node => Boolean(node) && node.reachable !== false;
  const create = (tag, value, className) => {
    const el = document.createElement(tag);
    if (value !== undefined) el.textContent = label(value);
    if (className) el.className = className;
    return el;
  };
  const setText = (id, value) => { byId(id).textContent = value; };
  const card = (name, value, tone = 'teal') => {
    const el = create('div', undefined, 'card metric-card tone-' + tone);
    el.append(create('div', name, 'muted'), create('div', value, 'kpi'));
    return el;
  };
  // Color is supplementary: the full textual role/state always remains visible.
  const stateLabel = (value, tone) => {
    const el = create('span', value, 'state-label');
    el.dataset.tone = tone;
    return el;
  };
  const table = (headings, rows) => {
    const t = create('table');
    const thead = create('thead'), header = create('tr');
    headings.forEach(h => {const th = create('th', h); th.scope = 'col'; header.append(th);});
    thead.append(header); t.append(thead);
    const tbody = create('tbody');
    for (const row of rows) {
      const tr = create('tr');
      for (const value of row) {
        const td = create('td');
        if (value instanceof Node) td.append(value); else td.textContent = label(value);
        tr.append(td);
      }
      tbody.append(tr);
    }
    t.append(tbody);
    return t;
  };
  const replaceOptions = (select, values, preferred = null) => {
    // Do not reset a user's selection or an open dropdown on each polling tick.
    const prior = select.value || preferred;
    if (select.options.length === values.length &&
        Array.from(select.options).every((o,i) => o.value === values[i])) return;
    select.replaceChildren(...values.map(v => {
      const option = create('option', v); option.value = v; return option;
    }));
    if (values.includes(prior)) select.value = prior;
  };
  const relativeTime = value => {
    if (value == null) return '—';
    const d = new Date(Number(value));
    return Number.isFinite(d.getTime()) ? d.toLocaleString() : '—';
  };
  const active = page => document.querySelector('[data-page="' + page + '"]')?.classList.contains('active');
  async function request(path, body) {
    const options = {credentials:'same-origin', redirect:'error', cache:'no-store'};
    if (body !== undefined) {
      options.method = 'POST';
      options.headers = {'content-type':'application/json'};
      options.body = JSON.stringify(body);
    }
    return KagiConsoleTransport.request(path,options,async response=>{
      const raw=await response.text();
      if(!raw)return null;
      try{return JSON.parse(raw)}catch{return raw}
    });
  }
  let snapshot = null, loading = false, busy = false, stale = true;
  function disabledReason() {
    if (stale || !snapshot) return 'Cluster status unavailable. Refresh before changing anything.';
    if (snapshot.can_admin !== true) return 'Administrator login required. This console account is read-only.';
    if (snapshot.raft?.joint === true) return 'A joint-consensus membership transition is active. Wait for it to finish.';
    if (!mayMutate(snapshot)) return 'Wait for an elected Raft leader before submitting mutations.';
    if (busy) return 'Wait for the current request to finish.';
    return '';
  }
  function renderControls() {
    const reason = disabledReason();
    const ids = voterIds(snapshot), voters = new Set(ids);
    const candidates = byId('membershipAction').value === 'remove'
      ? ids.filter(id => id !== snapshot?.raft?.leader).sort()
      : asArray(snapshot?.storage_hosts).map(nodeId).filter(id => id && !voters.has(id)).sort();
    replaceOptions(byId('membershipNode'), candidates);
    replaceOptions(byId('capacityHost'), asArray(snapshot?.storage_hosts).map(nodeId).filter(Boolean).sort());
    byId('membershipSubmit').disabled = !!reason || !candidates.length;
    byId('membershipSubmit').dataset.destructive = String(byId('membershipAction').value === 'remove');
    setText('membershipHint', reason || (candidates.length ? 'The server validates current membership, failure budget and quorum before committing.' : 'No eligible nodes for this action.'));
    const layout = snapshot?.layout;
    const canAdd = layout?.can_add_directory_disk === true;
    byId('capacitySubmit').disabled = !!reason || !canAdd || !byId('capacityHost').value;
    setText('layoutConstraint', layout?.constraint || 'Placement information unavailable.');
    byId('repairSubmit').disabled = !!reason;
    byId('scrubSubmit').disabled = !!reason;
    const canRebalance = layout?.can_rebalance === true;
    byId('rebalanceSubmit').disabled = !!reason || !canRebalance;
    setText('maintenanceHint', reason || (canRebalance ? 'Rebalance is available for the legacy placement layout.' : 'Online layout replacement is unavailable for this validated placement plan.'));
  }
  function renderLayoutInventory(data) {
    const hosts = asArray(data?.storage_hosts);
    replaceOptions(byId('layoutInspectHost'), hosts.map(nodeId).filter(Boolean).sort(), localNode(data));
    const host = hosts.find(h => nodeId(h) === byId('layoutInspectHost').value);
    if (!host || !Array.isArray(host.disks)) {
      byId('clusterDisks').replaceChildren(create('p','Disk inventory unavailable.','muted'));
      return;
    }
    byId('clusterDisks').replaceChildren(table(['Disk ID','Backend','Declared capacity (bytes)','Placement weight'],
      host.disks.map(d => [d.id,d.storage_kind,fmtNumber(d.capacity_bytes),d.weight])));
  }
  function renderCluster(data) {
    const raft = data.raft || {}, voters = voterIds(data), reachable = voters.filter(id => isReachable(lookupNode(data,id))).length;
    const summary = [
      ['Leader', label(raft.leader), raft.leader ? 'teal' : 'amber'],
      ['Local node / role', label(raft.node_id) + ' / ' + label(raft.role), 'blue'],
      ['Reachable voter summaries', reachable + ' / ' + voters.length, reachable === voters.length && voters.length ? 'green' : 'amber'],
      ['Votes required', fmtNumber(raft.quorum), 'blue'],
      ['Raft term', fmtNumber(raft.term), 'violet'],
      ['Commit index', fmtNumber(raft.commit_index), 'violet'],
      ['Placement epoch', fmtNumber(data.layout?.placement_epoch), 'teal'],
      ['Membership transition', raft.joint === true ? 'Joint' : 'Stable', raft.joint === true ? 'amber' : 'blue']
    ];
    byId('clusterQuorum').replaceChildren(...summary.map(x => card(...x)));
    const protection = data.protection ?? raft.protection;
    const budget = protection?.metadata_budget_validated;
    const desc = budget === true ? 'Modeled concurrent failure budget: metadata quorum validated.'
      : budget === false ? 'Modeled concurrent failure budget: metadata quorum NOT validated.'
      : 'Modeled concurrent failure budget: not available for this layout.';
    const proof = create('p', desc, budget === false ? 'alert' : 'muted');
    const warnings = asArray(protection?.warnings).filter(w => String(w.resource ?? w.message ?? '').includes('metadata') || String(w.message ?? '').toLowerCase().includes('quorum'));
    byId('clusterProtection').replaceChildren(proof, ...warnings.map(w=>create('p',w.message,'alert')));
    const voteSet = new Set(voters);
    const rows = rosterIds(data).map(id => {
      const n = lookupNode(data,id), host = asArray(data.storage_hosts).find(h => nodeId(h) === id);
      const tasks = create('button','View tasks');
      tasks.type = 'button';
      tasks.addEventListener('click', () => { openNode(id); });
      const reachable = isReachable(n);
      const role = label(n?.role);
      return [id, voteSet.has(id) ? 'Voter' : 'Not a voter',
        stateLabel(reachable ? 'Reachable' : 'Unavailable', reachable ? 'good' : 'bad'),
        stateLabel(role, role === 'leader' ? 'good' : role === 'follower' ? 'info' : 'warn'),
        label(host?.site ?? n?.site) + ' / ' + label(host?.rack ?? n?.rack),
        host ? asArray(host.disks).length : null, tasks];
    });
    byId('clusterRoster').replaceChildren(table(['Node','Metadata','Reachability','Role','Site / rack','Disks','Tasks'],rows));
    renderLayoutInventory(data);
    setText('clusterLiveStatus','Live snapshot · ' + new Date().toLocaleTimeString() + ' · ' +
      (data.can_admin === true ? 'Administrator' : 'Viewer'));
    renderControls();
  }
  function renderTaskRows(id, tasks, empty) {
    const root = byId(id);
    if (!Array.isArray(tasks)) {root.replaceChildren(create('p','Task instrumentation unavailable.','muted')); return;}
    if (!tasks.length) {root.replaceChildren(create('p',empty,'muted')); return;}
    const rows = tasks.map(task => {
      const info = progressInfo(task), progress = create('div');
      progress.append(create('div',info.text));
      if (info.percent != null) {
        const bar = create('progress');
        bar.max = 100; bar.value = info.percent;
        bar.setAttribute('aria-label',info.text);
        progress.append(bar);
      }
      const tone = task.state === 'completed' ? 'good' : task.state === 'failed' ? 'bad' :
        task.state === 'running' ? 'info' : 'warn';
      return [task.kind, stateLabel(task.state, tone), task.source, task.target, progress, relativeTime(task.queued_at_unix_ms ?? task.started_at_unix_ms),
        relativeTime(task.finished_at_unix_ms), task.message ?? task.id];
    });
    root.replaceChildren(table(['Operation','State','Source','Target','Progress','Queued / started','Finished','Detail / task ID'], rows));
  }
  function showUnavailable(message) {
    setText('tasksConnection',message);
    byId('tasksSummary').replaceChildren();
    byId('tasksPolicies').replaceChildren();
    for(const id of ['tasksRunning','tasksQueued','tasksRecent'])
      byId(id).replaceChildren(create('p','Task state unavailable.','muted'));
  }
  function renderTasks(data, selected = null) {
    replaceOptions(byId('tasksNode'), rosterIds(data), selected || localNode(data));
    if (selected && rosterIds(data).includes(selected)) byId('tasksNode').value = selected;
    const id = byId('tasksNode').value, n = lookupNode(data,id);
    if (!isReachable(n)) {showUnavailable(label(id) + ' · node unavailable; queue state unknown. ' + (n?.task_reason||''));return;}
    if (!n.tasks) {showUnavailable(id + ' · task instrumentation not available.');return;}
    const t = n.tasks, m = n.maintenance || {};
    setText('tasksConnection', id + ' · ' + label(n.role) + ' · refreshed ' + new Date().toLocaleTimeString());
    byId('tasksSummary').replaceChildren(
      card('Queued', Array.isArray(t.queued) ? t.queued.length : 'Unknown', 'amber'),
      card('Running', Array.isArray(t.running) ? t.running.length : 'Unknown', 'blue'),
      card('Foreground requests', fmtNumber(m.foreground_active), 'teal'),
      card('Active maintenance permits', fmtNumber(m.maintenance_active), 'violet')
    );
    const policies=Object.entries(m.operations||{});
    byId('tasksPolicies').replaceChildren(policies.length ?
      table(['Maintenance policy','Allowed now (window / policy)'],policies.map(([kind,allowed])=>[kind,allowed===true?'Allowed':allowed===false?'Not allowed now':'Unknown'])) :
      create('p','Maintenance-window state unavailable.','muted'));
    renderTaskRows('tasksRunning', t.running, 'No tracked tasks running.');
    renderTaskRows('tasksQueued', t.queued, 'No tracked tasks queued.');
    renderTaskRows('tasksRecent', t.recent, 'No recorded completed or failed tasks.');
  }
  function openNode(id) {
    // Preserve the target through refresh and switch to the dedicated node view.
    document.querySelector('[data-tab="tasks"]').click();
    if (snapshot) renderTasks(snapshot,id);
  }
  async function refresh() {
    if (loading) return;
    loading = true;
    try {
      const data = await request('/ui/api/cluster');
      snapshot = data;
      stale = false;
      if (active('cluster')) renderCluster(data);
      if (active('tasks')) renderTasks(data);
    } catch(e) {
      stale = true;
      if (active('cluster')) {
        setText('clusterLiveStatus', 'Cluster status unavailable: ' + e.message);
        if (snapshot && !byId('clusterProtection').querySelector('.ops-stale'))
          byId('clusterProtection').prepend(create('p','Displayed status is stale. Actions are disabled.','alert ops-stale'));
        renderControls();
      }
      if (active('tasks')) showUnavailable('Could not refresh node tasks: ' + e.message);
    } finally {loading = false;}
  }
  async function mutate(path, body, question) {
    const reason = disabledReason();
    if (reason) {setText('clusterResult',reason);return;}
    if (!window.confirm(question)) return;
    busy = true; renderControls();
    setText('clusterResult','Submitting operation…');
    try {
      const result = await request('/ui/api/cluster/' + path,body);
      setText('clusterResult',result == null ? 'Operation acknowledged.' : JSON.stringify(result,null,2));
    } catch(e) {setText('clusterResult',e.message);}
    finally {busy=false;renderControls();await refresh();}
  }
  function mount() {
    byId('clusterRefresh').addEventListener('click',refresh);
    byId('tasksRefresh').addEventListener('click',refresh);
    byId('tasksNode').addEventListener('change',()=>{if(snapshot && !stale)renderTasks(snapshot);});
    byId('membershipAction').addEventListener('change',renderControls);
    byId('layoutInspectHost').addEventListener('change',()=>{if(snapshot && !stale)renderLayoutInventory(snapshot);});
    byId('membershipForm').addEventListener('submit',event=>{
      event.preventDefault(); const action=byId('membershipAction').value, id=byId('membershipNode').value;
      if(!id || !['add','remove'].includes(action)) return;
      mutate('membership',{action,id}, action==='remove'?
        'Remove metadata voter ' + id + '? This changes Raft membership, not physical storage.':
        'Add already configured node ' + id + ' as a metadata voter?');
    });
    byId('capacityForm').addEventListener('submit',event=>{
      event.preventDefault();
      try {
        const host=byId('capacityHost').value,id=byId('capacityDisk').value.trim(),weight=Number(byId('capacityWeight').value);
        if(!host || !/^[A-Za-z0-9._-]{1,128}$/.test(id) || id==='.' || id==='..' || !Number.isFinite(weight)||weight<=0)
          throw new Error('Enter a single safe disk ID and positive weight.');
        const capacity_bytes=capacityBytes(byId('capacityValue').value,byId('capacityUnit').value);
        mutate('capacity',{host,disk:{id,capacity_bytes,weight,storage_kind:'directory'}},
          'Add directory-backed disk ' + id + ' on ' + host + ' (' + fmtNumber(capacity_bytes) + ' bytes) and schedule rebalance?');
      } catch(e) {setText('clusterResult',e.message);}
    });
    byId('maintenanceForm').addEventListener('submit',event=>{
      event.preventDefault();
      const kind=event.submitter?.value,key=byId('maintenanceKey').value;
      if(!key || !['repair','scrub'].includes(kind)) return;
      mutate(kind,{key},'Start ' + kind + ' for object ' + key + '?');
    });
    byId('rebalanceSubmit').addEventListener('click',()=>mutate('rebalance',{},'Schedule a background rebalance across the existing legacy storage layout?'));
    document.querySelectorAll('[data-tab="cluster"],[data-tab="tasks"]').forEach(tab=>tab.addEventListener('click',()=>{
      if(!stale && snapshot){if(active('cluster'))renderCluster(snapshot);if(active('tasks'))renderTasks(snapshot);}
      refresh();
    }));
    setInterval(()=>{if(active('cluster')||active('tasks'))refresh();},2500);
  }
  return {mount, capacityBytes, progressInfo, voterIds, mayMutate, rosterIds, isReachable};
})();
if (typeof module !== 'undefined' && module.exports) module.exports = KagiClusterConsole;
else KagiClusterConsole.mount();
