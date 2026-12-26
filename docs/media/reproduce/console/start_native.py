#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Use repository demo config/bootstrap, replacing only container paths and bridge endpoints.
Disposable native process harness for the real Kagi demo (loopback and private CA only).
"""
import argparse, importlib.machinery, importlib.util, os, secrets, shutil, signal, socket, subprocess, sys, json, uuid, time
from pathlib import Path
P=argparse.ArgumentParser()
P.add_argument('--repo',type=Path,required=True);P.add_argument('--binary',type=Path,required=True)
P.add_argument('--planner',type=Path,required=True);P.add_argument('--state',type=Path,required=True)
P.add_argument('--capacity-mib',type=int,default=4);P.add_argument('--blake3-path',type=Path,required=True)
args=P.parse_args();state=args.state.resolve();repo=args.repo.resolve();binary=args.binary.resolve()
os.umask(0o077)
state.mkdir(mode=0o700,parents=False,exist_ok=False)
loader=importlib.machinery.SourceFileLoader('kagi_demo',str(repo/'scripts/kagi-demo'))
spec=importlib.util.spec_from_loader(loader.name,loader);demo=importlib.util.module_from_spec(spec);loader.exec_module(demo)
plan=json.loads(subprocess.check_output([str(binary),'inspect-plan','--plan',str(args.planner),'--policy','default']))
hosts=demo.planned_hosts(plan)
project='kagi-native-capture-'+uuid.uuid4().hex[:16]
# Scoped local path and port substitutions; all actual protocol handlers remain unchanged.
sockets=[]
def reserve():
    s=socket.socket();s.bind(('127.0.0.1',0));sockets.append(s);return s.getsockname()[1]
ports={n:reserve() for n in hosts};s3ports={n:reserve() for n in hosts}
for alias,host in hosts.items():
    host['endpoint']=f'https://127.0.0.1:{ports[alias]}'
    for disk in host['disks']:disk['capacity_bytes']=args.capacity_mib*1024**2
# Preserve the repository's bootstrap implementation, substituting cwd and the
# standard BLAKE3 library for the b3sum executable absent on this machine.
b3=state/'b3sum'
b3.write_text('#!'+sys.executable+'\nimport sys,blake3\nprint(blake3.blake3(open(sys.argv[-1],"rb").read()).hexdigest())\n');b3.chmod(0o700)
bootstrap=(repo/'deploy/demo/bootstrap.sh').read_text().replace('cd /demo','cd "$KAGI_NATIVE_STATE"')
env={**os.environ,'PATH':str(state)+':'+str(binary.parent)+':'+os.environ['PATH'],'PYTHONPATH':str(args.blake3_path),'KAGI_NATIVE_STATE':str(state),'TOKIO_WORKER_THREADS':'2','RAYON_NUM_THREADS':'2'}
subprocess.run(['/bin/sh','-s','--',*hosts],input=bootstrap.encode(),env=env,check=True)
b3.unlink()
harness=demo.Demo(state,120)
harness.project=project;harness.plan=plan;harness.hosts=hosts;harness.require_metadata_budget=True
harness.endpoints=lambda port=7400,allow_missing=False:{h['id']:'https://127.0.0.1:'+str((ports if port==7400 else s3ports)[n]) for n,h in hosts.items()}
s3=harness.create_s3_credentials()
join=demo.read_text(state/'join.b64');join_hash=demo.read_text(state/'join.hash');metadata=demo.read_text(state/'metadata.b64')
for node,host in hosts.items():
    directory=state/node
    for disk in host['disks']:(directory/'data'/'disks'/disk['id']).mkdir(parents=True,mode=0o700)
    config=demo.make_config(node,project,join,join_hash,metadata,hosts,plan,s3)
    config['listen']=f'127.0.0.1:{ports[node]}'
    config['s3']['listen']=f'127.0.0.1:{s3ports[node]}'
    config=json.loads(json.dumps(config).replace('/demo/',str(directory)+'/'))
    demo.write_json(directory/'node.yaml',config)
    subprocess.run([str(binary),'--config',str(directory/'node.yaml'),'web-user-add','admin','--role','admin','--password-file',str(directory/'password')],env=env,check=True,stdout=subprocess.DEVNULL)
    (directory/'password').unlink()
for p in ['join.b64','join.hash','metadata.b64']:(state/p).unlink()
for s in sockets:s.close()
processes=[]
try:
    for node in hosts:
        f=open(state/node/'server.log','wb')
        p=subprocess.Popen([str(binary),'--config',str(state/node/'node.yaml'),'serve'],stdout=f,stderr=subprocess.STDOUT,start_new_session=True,env=env,stdin=subprocess.DEVNULL)
        f.close();processes.append(p)
    demo.write_json(state/'processes.json',{node:p.pid for node,p in zip(hosts,processes)})
    leader,endpoints=harness.ready()
    print('Verified stable metadata membership:',len(hosts),'leader',leader,harness.endpoints(),flush=True)
    # Real synthetic objects, verified immediately. Native headers are trusted only
    # because the listeners are restricted to loopback in this disposable lab.
    for key,payload in [('demo/welcome.txt',b'Kagi disposable demonstration\n'*256),('demo/telemetry.json',b'{"example":"Kagi demo"}\n'*100),('demo/sample.bin',bytes(range(256))*16)]:
        m=json.loads(harness.request(endpoints[leader],'/v1/object/'+key,'PUT',payload))
        assert harness.request(endpoints[leader],'/v1/object/'+key)==payload
        assert m['planned_placement'] is not None
        print('Verified real native object:',key,len(payload),'bytes;',m['erasure_scheme'],flush=True)
    m=json.loads(harness.request(endpoints[leader],'/v1/raft/status'))
    demo.write_json(state/'capture-endpoints.json',{'leader':leader,'endpoints':endpoints,'s3_endpoints':harness.endpoints(port=demo.S3_PORT),'quorum':m['quorum'],'voters':m['voters'],'commit_index':m['commit_index'],'logical_disk_capacity_mib':args.capacity_mib})
    print('Native cluster retained for capture:',state/'capture-endpoints.json',flush=True)
    # Parent can reuse this synthetic cluster; use process IDs only to terminate
    # the exact children started by this harness after all captures finish.
except BaseException:
    for p in processes:
        if p.poll() is None:p.terminate()
    for p in processes:
        try:p.wait(timeout=5)
        except subprocess.TimeoutExpired:p.kill();p.wait()
    raise
