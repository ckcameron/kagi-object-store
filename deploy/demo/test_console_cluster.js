// SPDX-License-Identifier: CC-BY-NC-SA-4.0
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {capacityBytes, progressInfo, voterIds, mayMutate, rosterIds, isReachable} = require('../../src/webui_cluster.js');

test('capacity uses safe whole byte arithmetic, with bounded input', () => {
  assert.equal(capacityBytes('4', 'MiB'), 4194304);
  assert.equal(capacityBytes('2', 'GiB'), 2147483648);
  for(const [n,unit] of [[0,'B'],[-1,'B'],[1.5,'GiB'],['NaN','B'],[1,'strange'],[9007199254740991,'TiB']])
    assert.throws(()=>capacityBytes(n,unit));
});

test('mutations require admin and a known leader; followers forward, elections and joint state do not', () => {
  const data = {can_admin:true,raft:{node_id:'one',role:'leader',leader:'one',joint:false}};
  assert.equal(mayMutate(data),true);
  assert.equal(mayMutate({...data,can_admin:false}),false);
  assert.equal(mayMutate({...data,raft:{...data.raft,role:'follower',leader:'two'}}),true);
  assert.equal(mayMutate({...data,raft:{...data.raft,leader:'two'}}),false);
  assert.equal(mayMutate({...data,raft:{...data.raft,role:'candidate'}}),false);
  assert.equal(mayMutate({...data,raft:{...data.raft,role:'follower',leader:null}}),false);
  assert.equal(mayMutate({...data,raft:{...data.raft,joint:true}}),false);
});

test('progress is measured and never manufactures a guessed total', () => {
  assert.deepEqual(progressInfo({completed_units:2,total_units:8,unit:'objects'}),{text:'2 / 8 objects',percent:25});
  assert.equal(progressInfo({completed_units:5,total_units:null,unit:'objects'}).percent,null);
  assert.match(progressInfo({completed_units:5,total_units:null,unit:'objects'}).text,/total unknown/);
  assert.deepEqual(progressInfo({state:'running'}),{text:'Not instrumented',percent:null});
});

test('roster keeps unavailable voters and configured non-voter storage hosts', () => {
  const snapshot = {membership:{voters:{one:{},two:{}}},storage_hosts:[{id:'one'},{id:'three'}],
    nodes:[{node_id:'one',reachable:true},{node_id:'two',reachable:false}]};
  assert.deepEqual(voterIds(snapshot),['one','two']);
  assert.deepEqual(rosterIds(snapshot),['one','three','two']);
  assert.equal(isReachable(snapshot.nodes[0]),true);
  assert.equal(isReachable(snapshot.nodes[1]),false);
  assert.equal(isReachable(undefined),false);
});
