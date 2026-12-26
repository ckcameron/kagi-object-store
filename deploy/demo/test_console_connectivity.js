// SPDX-License-Identifier: CC-BY-NC-SA-4.0
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const {request,singleFlight} = require('../../src/webui_client.js');

test('a hung response body is aborted and a mutation timeout reports uncertain outcome', async () => {
  const original = global.fetch;
  try {
    global.fetch = async (_url, options) => ({
      ok:true,
      text:()=>new Promise((_,reject)=>options.signal.addEventListener('abort',()=>reject(new Error('aborted')), {once:true}))
    });
    await assert.rejects(request('/ui/api/cluster',{timeoutMs:10},r=>r.text()),/Request timed out.*Check the node/);
    await assert.rejects(request('/ui/api/cluster/repair',{method:'POST',timeoutMs:10},r=>r.text()),/may have completed.*before retrying/);
  } finally {global.fetch=original;}
});

test('authentication errors are immediate and transport never follows redirects or sends cross-origin credentials', async () => {
  const original=global.fetch;let calls=0;
  try {
    global.fetch=async (_url,options)=>{
      calls++;
      assert.equal(options.credentials,'same-origin');
      assert.equal(options.redirect,'error');
      return {ok:false,status:401,text:async()=> 'auth required'};
    };
    await assert.rejects(request('/ui/api/summary',{credentials:'include',redirect:'follow'}),/HTTP 401.*sign in/);
    await assert.rejects(request('//other.invalid/ui'),/same-origin path/);
    await assert.rejects(request('/\\other.invalid/ui'),/same-origin path/);
    assert.equal(calls,1);
  } finally {global.fetch=original;}
});

test('slow polls are single-flight and recover after an error', async () => {
  let release,calls=0;
  const work=singleFlight(()=>{calls++;return new Promise((_,reject)=>{release=reject;});});
  const first=work(),second=work();
  assert.equal(first,second);
  await Promise.resolve();
  assert.equal(calls,1);
  release(new Error('offline'));
  await assert.rejects(first,/offline/);
  const third=work();
  await Promise.resolve(); assert.equal(calls,2);
  release(new Error('still offline'));
  await assert.rejects(third,/offline/);
});

function assembledPage() {
  const root=path.join(__dirname,'../../src');
  const rs=fs.readFileSync(path.join(root,'webui.rs'),'utf8');
  const concat=rs.split('pub const INDEX_HTML: &str = concat!(')[1].split(');\n#[cfg(test)]')[0];
  return Array.from(concat.matchAll(/r###"([\s\S]*?)"###|include_str!\("([^"]+)"\)/g),m=>m[1]??fs.readFileSync(path.join(root,m[2]),'utf8')).join('');
}

function fakeElement(dataset={}) {
  const el={dataset,textContent:'',innerHTML:'',style:{},listeners:{},children:[],attributes:{},
    setAttribute(name,value){this.attributes[name]=value},
    classList:{values:new Set(),add(x){this.values.add(x)},remove(x){this.values.delete(x)},contains(x){return this.values.has(x)},toggle(x,on){if(on)this.add(x);else this.remove(x);}},
    addEventListener(type,fn){(this.listeners[type]??=[]).push(fn)},
    append(...nodes){this.children.push(...nodes)},replaceChildren(...nodes){this.children=nodes},
    insertRow(){const x=fakeElement();this.append(x);return x},
    insertCell(){const x=fakeElement();this.append(x);return x},
    click(){for(const fn of this.listeners.click||[])fn({})}
  };
  return el;
}

test('complete embedded console boots and binds navigation even if EventSource throws', async () => {
  const html=assembledPage();
  const script=html.match(/<script>([\s\S]*?)<\/script>/)[1];
  const elements=new Map(Array.from(html.matchAll(/id="([^"]+)"/g),m=>[m[1],fakeElement()]));
  const tabs=Array.from(html.matchAll(/data-tab="([^"]+)"/g),m=>fakeElement({tab:m[1]}));
  const sections=new Map(Array.from(html.matchAll(/data-page="([^"]+)"/g),m=>[m[1],fakeElement()]));
  const document={
    getElementById:id=>elements.get(id)||null,
    querySelector(selector){if(selector.startsWith('#'))return elements.get(selector.slice(1))||null;
      const match=selector.match(/\[data-page="([^"]+)"\]/);return match?sections.get(match[1]):null},
    querySelectorAll(selector){if(selector==='.tab')return tabs;if(selector==='section[data-page]')return [...sections.values()];
      if(selector.includes('data-tab'))return tabs.filter(x=>['cluster','tasks'].includes(x.dataset.tab));return []},
    createElement:()=>fakeElement(),
  };
  const calls=[];
  const fetch=async url=>{
    calls.push(url);
    const value=url==='/ui/api/summary'?{local:{node_id:'node1',role:'leader',site:'site1',rack:'rack1'},nodes:[],cluster:{objects:1},protection:{warnings:[]}}:[];
    return {ok:true,text:async()=>JSON.stringify(value)};
  };
  const context=vm.createContext({document,fetch,AbortController,TextEncoder,Node:class{},setTimeout,clearTimeout,
    setInterval:()=>0,EventSource:class{constructor(){throw new Error('stream blocked')}},console});
  // Execute the entire emitted script, including both the dashboard and cluster mount paths.
  assert.doesNotThrow(()=>vm.runInContext(script,context));
  await new Promise(setImmediate);
  assert.equal(elements.get('status').textContent,'online');
  assert.match(elements.get('eventsConnection').textContent,/stream blocked/);
  assert.equal(elements.get('putObject').listeners.click.length,1);
  assert.equal(elements.get('clusterRefresh').listeners.click.length,1);
  assert.equal(calls.filter(x=>x==='/ui/api/summary').length,1);
  assert.ok(!calls.includes('/v1/monitor/status'),'protection is already in summary; no redundant polling');
  tabs.find(t=>t.dataset.tab==='objects').click();
  await new Promise(setImmediate);
  assert.equal(sections.get('objects').classList.contains('active'),true);
  assert.equal(tabs.find(t=>t.dataset.tab==='objects').attributes['aria-pressed'],'true');
  assert.equal(tabs.find(t=>t.dataset.tab==='overview').attributes['aria-pressed'],'false');
  assert.ok(calls.some(x=>x.startsWith('/ui/api/objects')));
});
