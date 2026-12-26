#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Render a legible time-compressed replay from a completed benchmark JSON."""
from pathlib import Path
import argparse,json
from PIL import Image,ImageDraw,ImageFont
p=argparse.ArgumentParser();p.add_argument('result',type=Path);p.add_argument('output',type=Path);a=p.parse_args()
r=json.loads(a.result.read_text())
assert len(r['phases'])==3 and all(x['verified']==x['objects'] for x in r['phases'])
assert r['commit_after']>r['commit_before'] and r['deleted']==r['generated_keys']
bg='#071119'; panel='#0c1e2a'; teal='#40e1ce'; white='#e1ecf4'; muted='#9aaebc'; amber='#f1c66d'; blue='#6db6ff'
W,H=1080,620
f='/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf'
def font(size,bold=False):return ImageFont.truetype(f.replace('.ttf','-Bold.ttf') if bold else f,size)
def txt(d,xy,s,size=21,fill=white,bold=False):d.text(xy,s,font=font(size,bold),fill=fill)
def frame(stage):
 im=Image.new('RGB',(W,H),bg);d=ImageDraw.Draw(im)
 d.rounded_rectangle((18,18,W-18,H-18),18,fill=panel,outline='#254256',width=2)
 for i,c in enumerate(['#ec6375','#efc260','#48d5be']):d.ellipse((40+i*26,37,54+i*26,51),fill=c)
 txt(d,(140,30),'KAGI | LIVE SYNTHETIC CLUSTER BENCHMARK',26,teal,True)
 txt(d,(42,75),'Portable CPU release  •  recorded results / condensed replay',20,muted)
 txt(d,(42,111),f"{r['voters']} logical hosts  |  {r['voters']}/{r['voters']} voters  |  quorum {r['quorum']}",23,white,True)
 t=r.get("modeled_topology")
 if t:txt(d,(42,143),f"{t['sites']} sites / {t['racks']} racks / {t['disks']} directories   ·   single-machine loopback",18,muted)
 else:txt(d,(42,143),'Single machine / loopback / directory-backed storage',18,muted)
 d.line((42,177,W-42,177),fill='#284758',width=2)
 for x,label in ((42,'OBJECTS'),(280,'WORKERS'),(483,'PUT MiB/s'),(686,'GET MiB/s'),(899,'SHA-256')):
  txt(d,(x,191),label,20,teal,True)
 for i,x in enumerate(r['phases']):
    y=240+i*81
    if stage>=i+1:
      size=x['bytes_per_object']//1024
      txt(d,(42,y),f"{x['objects']:2d} × {size:4d}KiB",23,white,True)
      txt(d,(308,y),f"{x['concurrency']:>3}",23,white)
      txt(d,(483,y),f"{x['put']['mib_per_sec']:>8.2f}",23,blue,True)
      txt(d,(686,y),f"{x['get']['mib_per_sec']:>8.2f}",23,blue,True)
      txt(d,(899,y),f"{x['verified']:>2}/{x['objects']}",23,teal,True)
      txt(d,(42,y+31),f"p95(ms) P {x['put']['p95_ms']:.0f} / G {x['get']['p95_ms']:.0f}  |  ops/s P {x['put']['ops_per_sec']:.2f} / G {x['get']['ops_per_sec']:.2f}  |  RS {x['geometry'][0]}+{x['geometry'][1]}",17,muted)
    else:
      txt(d,(42,y),f"phase {i+1} · awaiting recorded result",20,muted)
 d.line((42,495,W-42,495),fill='#284758',width=2)
 if stage==4:
    txt(d,(42,514),f"PASS · committed index {r['commit_before']} → {r['commit_after']} · {r['deleted']} keys deleted",20,teal,True)
 else:
    txt(d,(42,514),'Correctness checked by client; no production SLA claim.',20,amber)
 txt(d,(42,554),'Throughput is client wall time; these are not physical multi-site results.',16,muted)
 return im
frames=[frame(i) for i in range(5)]
frames[0].save(a.output,save_all=True,append_images=frames[1:],duration=[1800,2200,2200,2200,3400],loop=0,optimize=True,disposal=1)
