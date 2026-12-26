#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Print only selected non-secret fields from a genuine kagi-config report."""
import pathlib, sys, yaml
p = pathlib.Path(sys.argv[1])
r = yaml.safe_load(p.read_text())
o = r["optimizer"]
policy = r["policies"]["default"]
geometry = policy["selected_protection"]
print(f"Plan format       {r['format_version']}")
print(f"Topology          {len(r['infrastructure']['hosts'])} hosts / {len(r['keyspace']['disks'])} disks")
print(f"Keyspace          {r['keyspace']['bits']} bits / {len(r['keyspace']['host_ranges'])} host ranges")
print(f"Selected policy   default: {' '.join(f'{k}={v}' for k,v in geometry.items())}")
print(f"Protection        {policy['fragments']} fragments | {policy['storage_overhead']:.2f}x nominal overhead")
print(f"Failure budget    tolerance_validated={str(policy['tolerance_validated']).lower()}")
print(f"Optimizer         {o['mc_backend']} | {o['run_mode']} (reduced-confidence preset)")
print(f"Simulation        {o['candidates']:,} candidates | {o['trials_per_candidate']:,} trials/candidate")
print(f"Output            {p.name} ({p.stat().st_size:,} bytes)")
