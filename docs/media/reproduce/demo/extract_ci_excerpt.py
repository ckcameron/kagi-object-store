#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Extract a secret-free, chronological excerpt of the real Docker demo job.

This intentionally fails closed if the workflow or expected output changes.
The caller must verify the job succeeded and its run/commit metadata.
"""
from pathlib import Path
import argparse
import json
import re

PLAN_COMMAND = 'python3 scripts/kagi-demo --state-dir "$RUNNER_TEMP/kagi-demo-planned" --build-profile portable --topology deploy/demo/topology.json up'
PATTERNS = [
    ("PLAN & BOOT", re.escape(PLAN_COMMAND)),
    ("PLAN & BOOT", r"Running the Kagi planner \(quick30 confidence preset\)\.\.\."),
    ("PLAN & BOOT", r"Validated planner policy 'default'; 7 hosts\."),
    ("PLAN & BOOT", r"Starting 7 Kagi nodes on a dedicated bridge\.\.\."),
    ("PLAN & BOOT", r"Raft ready: 7 voters, leader demo-host-[1-7]\."),
    ("AUTH & I/O", r"PASS: generated admin credentials and admin-only authorization on all 7 nodes\."),
    ("AUTH & I/O", r"PASS: original SigV4-authenticated S3 PUT/GET/DELETE through follower; leader readback; unsigned request rejected\."),
    ("AUTH & I/O", r"PASS: authenticated console binary PUT/GET/DELETE, native object download, and retained version preservation\."),
    ("AUTH & I/O", r"PASS: authenticated cluster status, per-node scrub/repair task completion and object readback\."),
    ("AUTH & I/O", r"PASS: 7-node Raft; reed_solomon \(2, 4\), 6 fragments; follower-routed PUT/GET byte comparison and retained example object \([0-9]+ bytes\)\."),
    ("DEGRADED QUORUM", r"Observed Raft agreement: 5/7 voters, quorum 4, term [0-9]+\. Run smoke to verify a committed object operation\."),
    ("DEGRADED QUORUM", r"PASS: retained object bytes recovered with the available voters/fragments\."),
    ("DEGRADED QUORUM", r"PASS: degraded metadata quorum commit advanced from [0-9]+ to [0-9]+\."),
    ("RESTORE & CLEANUP", r"PASS: authenticated cluster status, per-node scrub/repair task completion and object readback\."),
    ("RESTORE & CLEANUP", r"PASS: 7-node Raft; reed_solomon \(2, 4\), 6 fragments; follower-routed PUT/GET byte comparison and DELETE/404 \([0-9]+ bytes\)\."),
    ("RESTORE & CLEANUP", r"Demo containers, network, image, data and temporary keys removed\."),
]

def main():
    ap=argparse.ArgumentParser()
    ap.add_argument("raw_log", type=Path)
    ap.add_argument("--job-meta", type=Path, required=True)
    ap.add_argument("--run-meta", type=Path, required=True)
    ap.add_argument("--output", type=Path, default=Path("ci_excerpt.json"))
    a=ap.parse_args()
    job=json.loads(a.job_meta.read_text()); run=json.loads(a.run_meta.read_text())
    if (job["name"] != "docker-demo" or job["conclusion"] != "success"
            or job["run_id"] != run["id"] or run["conclusion"] != "success"
            or run["name"] != "disposable-demo"
            or run["repository"]["full_name"] != "ckcameron/kagi-object-store"):
        raise ValueError("Expected a verified successful Kagi docker-demo job")
    raw=re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", a.raw_log.read_text(errors="replace"))
    rows=[]
    for line in raw.splitlines():
        m=re.fullmatch(r"(20\d{2}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z) (.*)", line)
        if m: rows.append(m.groups())
    pos=0; out=[]
    for phase, pattern in PATTERNS:
        for i in range(pos,len(rows)):
            ts, msg=rows[i]
            if re.fullmatch(pattern,msg):
                out.append({"phase":phase,"timestamp":ts,"message":msg})
                pos=i+1
                break
        else:
            raise ValueError(f"Missing expected {phase} line; no partial or invented replay")
    manifest={"repository":run["repository"]["full_name"],"commit":run["head_sha"],
              "workflow":run["name"],"run_id":run["id"],"job_id":job["id"],
              "conclusion":job["conclusion"],"source":job["html_url"],
              "step":"Planner-to-cluster lifecycle",
              "note":"Allowlisted exact log lines; actual CI run, condensed replay.",
              "entries":out}
    a.output.write_text(json.dumps(manifest,indent=2)+"\n")
if __name__=="__main__":main()
