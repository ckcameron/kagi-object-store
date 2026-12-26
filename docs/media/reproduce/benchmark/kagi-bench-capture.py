#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Bounded synthetic object benchmark for a disposable, loopback-only demo.

Measures client wall-clock PUT and GET throughput, not media or production
performance. Distinct synthetic keys are removed logically after the test.
"""
import argparse, concurrent.futures as futures, hashlib, json, math, os, re
import ssl, statistics, time, urllib.request, urllib.error, uuid
from pathlib import Path

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--endpoint", action="append", required=True)
    p.add_argument("--ca", type=Path)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--topology", type=Path)
    p.add_argument("--profile",choices=("quick","extended"),default="quick")
    p.add_argument("--disposable-demo", action="store_true", required=True)
    a=p.parse_args()
    if len(set(a.endpoint))!=len(a.endpoint) or not 7<=len(a.endpoint)<=12:
        p.error("Seven to twelve distinct loopback endpoints required")
    if not all(re.fullmatch(r"https?://127\.0\.0\.1:\d{1,5}",u) for u in a.endpoint):
        p.error("Only explicit loopback endpoints are accepted")
    if any(u.startswith("https:") for u in a.endpoint):
        assert a.ca and a.ca.is_file(), "Supply the private demo CA for TLS"
    ctx=ssl.create_default_context(cafile=str(a.ca) if a.ca else None)
    ctx.minimum_version=ssl.TLSVersion.TLSv1_3
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self,req,fp,code,msg,headers,newurl): return None
    def req(endpoint,path,method="GET",data=None, expected=None):
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPSHandler(context=ctx),NoRedirect())
        request=urllib.request.Request(endpoint+path,method=method,data=data,
            headers={"x-kagi-unix-uid":"1000","x-kagi-unix-gids":"1000","Content-Type":"application/octet-stream"})
        try:
            with opener.open(request,timeout=45) as r:
                if expected is not None: raise RuntimeError(f"Expected HTTP {expected} but received {r.status}")
                return r.read()
        except urllib.error.HTTPError as e:
            if e.code==expected:return b""
            raise
    def ready():
        statuses=[json.loads(req(u,"/v1/raft/status")) for u in a.endpoint]
        leader=[x for x in statuses if x.get("role")=="leader"]
        assert len(leader)==1
        s=leader[0]; voters=set(s["voters"]); quorum=len(voters)//2+1
        assert len(voters)==len(a.endpoint)==len({x['node_id'] for x in statuses})
        assert all(x["leader"]==s["node_id"] and x["term"]==s["term"] and set(x["voters"])==voters
                   and x["quorum"]==quorum and not x["joint"] for x in statuses)
        return s, statuses
    before,checks=ready(); time.sleep(1); second,_=ready()
    assert second["node_id"]==before["node_id"] and second["term"]==before["term"]
    prefix="docs-bench-"+uuid.uuid4().hex
    result={"voters":len(checks),"quorum":before["quorum"],"leader":before["node_id"],"term":before["term"],
        "commit_before":second["commit_index"],"phases":[],"scope":"local synthetic loopback cluster, directory-backed, client wall-clock test"}
    if a.topology:
        topology=json.loads(a.topology.read_text())["topology"]
        assert set(x["name"] for x in topology["hosts"])==set(x["node_id"] for x in checks)
        result["modeled_topology"]={"hosts":len(topology["hosts"]),"sites":len({x["site"] for x in topology["hosts"]}),
            "racks":len({x["rack"] for x in topology["hosts"]}),"disks":len(topology["disks"]),
            "logical_capacity_bytes":sum(x["capacity_bytes"] for x in topology["disks"])}
    print(f"RAFT: {len(checks)}/{len(checks)} voters agree; quorum {before['quorum']}; term {before['term']}",flush=True)
    cleanup=[]
    try:
        for size,count,workers in ([(4096,32,6),(256*1024,24,6),(1024*1024,12,4)] if a.profile=="extended" else [(4096,16,4),(256*1024,12,4),(1024*1024,6,3)]):
            payloads=[os.urandom(size) for _ in range(count)]
            keys=[prefix+f"-{size}-{idx}" for idx in range(count)]
            cleanup+=keys
            print(f"WORKLOAD: {count} × {size//1024} KiB | concurrency {workers}",flush=True)
            def run(i):
                endpoint=a.endpoint[i%len(a.endpoint)]
                t=time.perf_counter(); manifest=json.loads(req(endpoint,"/v1/object/"+keys[i],"PUT",payloads[i])); put=time.perf_counter()-t
                return put, (manifest.get("data_shards"),manifest.get("parity_shards"))
            with futures.ThreadPoolExecutor(max_workers=workers) as pool:
                t=time.perf_counter(); puts=list(pool.map(run,range(count))); put_seconds=time.perf_counter()-t
            geometries={x[1] for x in puts}; assert len(geometries)==1
            def get(i):
                endpoint=a.endpoint[(i+1)%len(a.endpoint)]
                t=time.perf_counter(); data=req(endpoint,"/v1/object/"+keys[i]); elapsed=time.perf_counter()-t
                assert len(data)==size and hashlib.sha256(data).digest()==hashlib.sha256(payloads[i]).digest()
                return elapsed
            with futures.ThreadPoolExecutor(max_workers=workers) as pool:
                t=time.perf_counter(); gets=list(pool.map(get,range(count))); get_seconds=time.perf_counter()-t
            def stats(values,wall):
                return {"wall_seconds":wall,"mib_per_sec":size*count/(1024**2)/wall,"ops_per_sec":count/wall,
                        "p50_ms":statistics.median(values)*1000,"p95_ms":sorted(values)[math.ceil(.95*len(values))-1]*1000}
            phase={"bytes_per_object":size,"objects":count,"concurrency":workers,"geometry":list(geometries)[0],
                   "put":stats([x[0] for x in puts],put_seconds),"get":stats(gets,get_seconds),"verified":count}
            result["phases"].append(phase)
            for name in ("put","get"):
                v=phase[name];print(f"{name.upper():3} {v['mib_per_sec']:7.2f} MiB/s | {v['ops_per_sec']:7.2f} ops/s | p95 {v['p95_ms']:7.2f} ms",flush=True)
            print(f"VERIFY: {count}/{count} matching SHA-256",flush=True)
        after,_=ready();result["commit_after"]=after["commit_index"];assert after["commit_index"]>result["commit_before"]
    finally:
        def delete(item):
            i,key=item
            try:
                endpoint=a.endpoint[i%len(a.endpoint)]
                req(endpoint,"/v1/object/"+key,"DELETE")
                req(endpoint,"/v1/object/"+key,expected=404)
                return 1
            except Exception as exc:
                print(f"cleanup not confirmed for synthetic key: {type(exc).__name__}",flush=True)
                return 0
        with futures.ThreadPoolExecutor(max_workers=4) as pool:
            deleted=sum(pool.map(delete,enumerate(cleanup)))
        result["deleted"]=deleted; result["generated_keys"]=len(cleanup)
        print(f"CLEANUP: {deleted}/{len(cleanup)} synthetic keys logically deleted",flush=True)
        a.output.write_text(json.dumps(result,indent=2)+"\n")
    assert result["deleted"]==result["generated_keys"]
    print(f"COMMIT: {result['commit_before']} → {result['commit_after']}; PASS",flush=True)

if __name__=="__main__": main()
