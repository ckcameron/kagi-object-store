#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Record real kagi-config PTY output and render a compact README GIF.
Dependencies: Pillow, pyte, PyYAML. Run in an isolated directory containing
topology.json and summarize_plan.py, with compiled Kagi binaries on PATH.
No credentials are printed or included in the recording.
"""
import codecs, fcntl, json, os, pathlib, pty, select, shlex, struct, subprocess, termios, time
from PIL import Image, ImageDraw, ImageFont
import pyte

ROOT = pathlib.Path(__file__).resolve().parent
os.chdir(ROOT)
os.umask(0o077)
COLS, ROWS = 126, 17
FONT = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 15)
BOLD = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", 15)
LABEL = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", 12)
DX=10
WIDTH, HEIGHT = 1320, 425
COMMAND = [
    "kagi-config", "--config", "topology.json", "--output", "planner.yaml",
    "--join-key-output", "planner.join.key", "--run-mode", "quick30",
    "--mc-backend", "cpu", "--progress-interval-ms", "50",
]
prompt = "$ kagi-config --config topology.json --output planner.yaml \\\r\n"
prompt += "    --join-key-output planner.join.key --run-mode quick30 \\\r\n"
prompt += "    --mc-backend cpu --progress-interval-ms 50 > planner-stdout.yaml\r\n\r\n"
screen = pyte.Screen(COLS, ROWS)
stream = pyte.Stream(screen)
stream.feed(prompt)
snapshots = [(0.0, list(screen.display))]
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
decoder=codecs.getincrementaldecoder("utf-8")(errors="replace")
start=time.monotonic()
raw=bytearray()
with open("planner-stdout.yaml", "wb") as output:
    proc = subprocess.Popen(COMMAND, stdin=subprocess.DEVNULL, stdout=output, stderr=slave)
    os.close(slave)
    last_frame=0.0
    while True:
        ready,_,_=select.select([master],[],[],0.10)
        if ready:
            try: data=os.read(master,65536)
            except OSError: break
            if not data: break
            raw.extend(data)
            stream.feed(decoder.decode(data))
        elapsed=time.monotonic()-start
        if elapsed-last_frame>=0.08:
            frame=list(screen.display)
            if frame!=snapshots[-1][1]:
                snapshots.append((elapsed,frame))
            last_frame=elapsed
        if proc.poll() is not None and not ready: break
    os.close(master)
    code=proc.wait()
elapsed=time.monotonic()-start
snapshots.append((elapsed,list(screen.display)))
pathlib.Path("planner-stderr.ansi").write_bytes(raw)
if code:
    raise SystemExit(f"kagi-config failed: exit={code}; see planner-stderr.ansi")
# Validate real output through the daemon's own plan inspection entry point.
with open("inspect-plan.json","wb") as output:
    subprocess.run(["kagi-cluster-host","inspect-plan","--plan","planner.yaml","--policy","default"],stdout=output,check=True)
summary=subprocess.check_output(["python3","summarize_plan.py","planner.yaml"],text=True)
final_lines=["$ kagi-cluster-host inspect-plan --plan planner.yaml --policy default > inspect-plan.json",
             "[exit status 0]", "", "$ python3 summarize_plan.py planner.yaml", "",
             *summary.rstrip().splitlines()]
# Actual command execution and validation completed; these lines are drawn from
# the summary subprocess above, with exit status from check=True.
metadata={"command": COMMAND, "exit_code": code, "elapsed_seconds":elapsed,
          "progress_snapshots":len(snapshots), "summary":summary}
pathlib.Path("capture-metadata.json").write_text(json.dumps(metadata,indent=2)+"\n")

def render(lines, stage):
    image=Image.new("RGB",(WIDTH,HEIGHT),"#08131d")
    d=ImageDraw.Draw(image)
    d.rounded_rectangle((5,5,WIDTH-6,HEIGHT-6),radius=14,fill="#0b1823",outline="#284859",width=1)
    d.rounded_rectangle((6,6,WIDTH-7,42),radius=13,fill="#102536")
    for x,color in [(26,"#ff6978"),(45,"#ffca61"),(64,"#51deac")]:
        d.ellipse((x,19,x+9,28),fill=color)
    d.text((88,16),"KAGI  /  CONFIGURATION & PLACEMENT PLANNER",font=LABEL,fill="#d4ebf7")
    d.text((WIDTH-335,16),"ACTUAL CPU RUN  ·  SAMPLE TOPOLOGY",font=LABEL,fill="#9bb8c6")
    for i,line in enumerate(lines[:ROWS]):
        line=line.rstrip()
        color="#dcecf3"
        font=FONT
        if line.startswith("$ "):
            color="#51e4db";font=BOLD
        elif line.startswith("Kagi Monte Carlo"):
            color="#51e4db";font=BOLD
        elif line.startswith(("Overall","Current")):
            color="#b9f7f1"
        elif "tolerance_validated=true" in line or line=="[exit status 0]":
            color="#77e6aa";font=BOLD
        d.text((24,54+i*20),line,font=font,fill=color)
    d.line((18,HEIGHT-27,WIDTH-18,HEIGHT-27),fill="#1f4152",width=1)
    d.text((24,HEIGHT-21),stage,font=LABEL,fill="#9bb8c6")
    return image

# Time-compressed, chronological selection of actual snapshots; no invented
# intermediate states. Give the final verified report time to read.
frames=[render(snapshots[0][1],"COMMAND  ·  actual invocation")]
durations=[1200]
progress=snapshots[1:]
if len(progress)>48:
    indexes=sorted({round(i*(len(progress)-1)/47) for i in range(48)})
    progress=[progress[i] for i in indexes]
for t,lines in progress:
    frames.append(render(lines,f"PLANNER PROGRESS  ·  elapsed {t:.1f}s  ·  sampled actual terminal output"))
    durations.append(max(130,int(10000/max(1,len(progress)))))
frames.append(render(final_lines,"VERIFIED OUTPUT  ·  inspect-plan exit status 0  ·  no credentials shown"))
durations.append(4800)
frames[0].save("kagi-config-planner.gif",save_all=True,append_images=frames[1:],duration=durations,loop=0,optimize=True,disposal=1)
print(summary,end="")
print(f"Planner exit={code}, inspect-plan exit=0; actual runtime {elapsed:.2f}s; {len(snapshots)} captured states")
