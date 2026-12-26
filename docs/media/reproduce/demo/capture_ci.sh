#!/usr/bin/env bash
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# Use after a successful hosted disposable-demo workflow, no local Docker required.
set -euo pipefail
cd "$(dirname "$0")"
run_id="${1:-51953200459}"
job_id="${2:-160629494594}"
repo=ckcameron/kagi-object-store
tmp="$(mktemp -d)"
chmod 700 "$tmp"
trap 'rm -rf "$tmp"' EXIT
gh api "repos/$repo/actions/runs/$run_id" > "$tmp/run.json"
gh api "repos/$repo/actions/jobs/$job_id" > "$tmp/job.json"
gh api "repos/$repo/actions/jobs/$job_id/logs" > "$tmp/job.log"
python3 extract_ci_excerpt.py "$tmp/job.log" --job-meta "$tmp/job.json" --run-meta "$tmp/run.json" --output ci_excerpt.json
python3 make_gif.py --raw-log "$tmp/job.log"
