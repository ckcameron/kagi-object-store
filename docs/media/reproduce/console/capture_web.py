#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Capture actual Kagi console operation on a disposable cluster. No mock responses.
Usage: capture_web.py --url https://127.0.0.1:PORT --ca ca.pem --password-file password --out demo.gif
Requires Playwright+Chromium, Pillow, NSS certutil and FFmpeg.
"""
import argparse, base64, io, json, os, re, shutil, subprocess, tempfile, time, urllib.request, ssl
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import sync_playwright, expect
P=argparse.ArgumentParser()
P.add_argument('--url',required=True); P.add_argument('--ca',required=True,type=Path)
P.add_argument('--password-file',required=True,type=Path);P.add_argument('--out',required=True,type=Path)
P.add_argument('--chromium',default=shutil.which('chromium') or shutil.which('google-chrome')); P.add_argument('--commit',default='')
args=P.parse_args()
if not re.fullmatch(r'https://127\.0\.0\.1:[0-9]{1,5}/?',args.url):
    P.error('capture only supports disposable loopback endpoints')
url=args.url.rstrip('/')
password=args.password_file.read_text().strip()
auth=base64.b64encode(('admin:'+password).encode()).decode()
ssl_ctx=ssl.create_default_context(cafile=str(args.ca)); ssl_ctx.minimum_version=ssl.TLSVersion.TLSv1_3
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl): return None
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPSHandler(context=ssl_ctx),NoRedirect())
def api(path):
    req=urllib.request.Request(url+path,headers={'Authorization':'Basic '+auth})
    with opener.open(req,timeout=30) as res:
        return json.load(res)
before=api('/v1/raft/status'); assert before['leader'] and before['quorum']>0
print('Observed backend:',before['node_id'],before['role'],'leader',before['leader'],'quorum',before['quorum'],'voters',len(before['voters']),flush=True)
report={'commit':args.commit,'before':{k:before.get(k) for k in ('node_id','leader','term','quorum','voters','commit_index')},'events':[]}
with tempfile.TemporaryDirectory(prefix='kagi-record-') as work:
    work=Path(work)
    home=work/'home'; nss=home/'.pki/nssdb'; nss.mkdir(parents=True)
    subprocess.run(['certutil','-N','--empty-password','-d','sql:'+str(nss)],check=True)
    subprocess.run(['certutil','-A','-d','sql:'+str(nss),'-n','Kagi demo CA','-t','C,,','-i',str(args.ca.resolve())],check=True)
    frames=work/'frames';frames.mkdir()
    font=ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf',16)
    bold=ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf',16)
    index=0
    with sync_playwright() as p:
        browser=p.chromium.launch(executable_path=args.chromium,headless=True,args=['--no-sandbox','--disable-dev-shm-usage','--disable-gpu'],env={**os.environ,'HOME':str(home)})
        context=browser.new_context(viewport={'width':1440,'height':860},http_credentials={'username':'admin','password':password,'origin':url},accept_downloads=True)
        page=context.new_page();page.set_default_timeout(40000)
        page.on('dialog',lambda dialog: dialog.accept())
        page.on('pageerror',lambda error: print('Browser:',str(error),flush=True))
        page.goto(url+'/ui',wait_until='domcontentloaded')
        expect(page.locator('#status')).to_have_text('online',timeout=40000)
        def record(label, seconds=1.8):
            global index
            # Actual browser screenshots; presentation strip (outside console) states provenance.
            print('Capture:',label,flush=True)
            report['events'].append(label)
            for _ in range(max(1,round(seconds*4))):
                raw=page.screenshot(animations='disabled',timeout=30000)
                capture=Image.open(io.BytesIO(raw)).convert('RGB').resize((1152,688),Image.Resampling.LANCZOS)
                im=Image.new('RGB',(1152,720),'#071019');im.paste(capture,(0,0));draw=ImageDraw.Draw(im)
                draw.line((0,688,1152,688),fill='#28516a',width=1)
                draw.text((13,695),'KAGI  /  '+label,font=bold,fill='#19d3e6')
                msg='LIVE DISPOSABLE CLUSTER  •  '+str(len(before['voters']))+' Raft voters'
                draw.text((1140-draw.textlength(msg,font=font),695),msg,font=font,fill='#aeeefa')
                im.save(frames/f'{index:05d}.png',compress_level=2);index+=1;page.wait_for_timeout(100)
        def tab(name,ready=None):
            page.locator(f'[data-tab="{name}"]').click();page.evaluate('window.scrollTo(0,0)')
            if ready: expect(page.locator(ready).first).to_be_visible()
            page.wait_for_timeout(450)
        record('Overview / live node and object counters',2)
        tab('performance','#perfTable table');record('Performance / live and historical metrics',2)
        tab('objects','#objects table');record('Object explorer and data operations',1.8)
        file=work/'capture-example.txt'; payload=b'Kagi real demonstration object\n'*32;file.write_bytes(payload)
        key='capture-demo/object.txt'
        page.locator('#operationKey').fill(key);page.locator('#uploadFile').set_input_files(file)
        page.locator('#putObject').click();expect(page.locator('#operationStatus')).to_contain_text('succeeded',timeout=60000)
        record('Object PUT / uploaded and versioned',1.7)
        with page.expect_download(timeout=30000) as download_info:
            page.locator('#getObject').click()
        dl=download_info.value;assert Path(dl.path()).read_bytes()==payload
        expect(page.locator('#operationStatus')).to_contain_text('downloaded')
        record('Object GET / verified exact bytes',1.4)
        tab('buckets','#buckets table');page.locator('#bucketName').fill('capture-demo');page.locator('#wormMode').select_option('compliance');page.locator('#retainAmount').fill('30');page.locator('#retainUnit').select_option('days')
        page.locator('#saveBucket').click();expect(page.locator('#bucketStatus')).to_contain_text('saved',timeout=40000)
        record('Lifecycle / compliance retention saved',2)
        tab('cluster','#clusterRoster table');expect(page.locator('#clusterLiveStatus')).to_contain_text('Live snapshot')
        record('Cluster / membership, quorum and layout',2.2)
        page.locator('#membershipForm').scroll_into_view_if_needed();record('Storage controls / membership, capacity and repair',1.8)
        page.locator('#maintenanceKey').fill(key);page.locator('#scrubSubmit').click()
        expect(page.locator('#clusterResult')).to_contain_text('id',timeout=40000)
        record('Maintenance / scrub submitted',1.4)
        tab('tasks','#tasksSummary .card');record('Node task queues / observed progress',2)
        page.locator('#tasksRecent').scroll_into_view_if_needed();page.wait_for_timeout(2500)
        record('Node tasks / completion history',1.4)
        tab('logs');page.wait_for_timeout(500);record('Logs / authenticated node log console',1.4)
        tab('security');page.wait_for_timeout(500);record('Security / integrity and live events',1.8)
        tab('objects','#objects table');page.locator('#operationKey').fill(key);page.locator('#deleteObject').click();expect(page.locator('#operationStatus')).to_contain_text('succeeded',timeout=40000)
        record('Object DELETE / logical marker, not purge',1.4)
        context.close();browser.close()
    after=api('/v1/raft/status');assert after['commit_index']>before['commit_index'], 'expected actual committed metadata operations'
    report['after']={k:after.get(k) for k in ('node_id','leader','term','quorum','voters','commit_index')};report['download_verified']=True
    # FFmpeg palette sampled only from actual captured frames.
    ff=['ffmpeg','-y','-loglevel','error','-framerate','4','-i',str(frames/'%05d.png')]
    subprocess.run(ff+['-vf','palettegen=max_colors=128:stats_mode=diff',str(work/'palette.png')],check=True)
    subprocess.run(ff+['-i',str(work/'palette.png'),'-lavfi','paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle','-loop','0',str(args.out)],check=True)
    args.out.with_suffix('.json').write_text(json.dumps(report,indent=2))
    print('Saved',args.out,args.out.stat().st_size,'bytes',index/4,'seconds')
