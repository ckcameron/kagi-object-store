<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Kagi demo capture notes

[Project home](../../README.md) · [Documentation map](../../docs/README.md) · [Configuration and placement planner](#configuration-and-placement-planner) · [Disposable demo](#disposable-demo) · [Web operations console](#web-operations-console) · [Larger cluster benchmark](#larger-cluster-benchmark)

The clips use the Kagi 0.39.0 source at commit
`d20e11a3f1fb11194982f077bc0b39cbe9a0752f`.
Use only newly created disposable lab state for reproduction. Do not record
production data, secret keys, passwords or signed request headers.

The [still previews](stills/README.md) are original palette PNG frames extracted
from these same GIFs (no restaging or synthetic data). The root README embeds
the looping animations directly; the still gallery remains available for
motion-free viewing.

## Configuration and placement planner

`planner.gif` shows a condensed replay of actual sampled PTY frames and a
verified summary of the generated YAML. The original run used the bundled
seven-host / 42-directory-disk topology and the CPU `quick30` preset.
The final frame was printed by the supplied safe summary script;
`kagi-cluster-host inspect-plan` exited successfully. See
[recorded command and metrics](reproduce/planner/capture-metadata.json).

Reproduce with Python Pillow, pyte, PyYAML and DejaVu Sans Mono fonts,
plus the compiled portable binaries on PATH. Use a new private temporary
directory outside the checkout; the actual planner output and admission
key are private files and must not be committed.

```sh
repo="$(pwd)"
work="$(mktemp -d)"
chmod 700 "$work"
cp "$repo"/docs/media/reproduce/planner/{capture_planner.py,summarize_plan.py} "$work/"
cp "$repo/deploy/demo/topology.json" "$work/topology.json"
(cd "$work" && python3 capture_planner.py)
# Copy only the reviewed GIF to the desired destination, then remove the
# entire private temporary directory, including planner.join.key.
```

## Disposable demo

`demo.gif` is a time-compressed, allowlisted transcript from a successful
[hosted Docker demo job](https://github.com/ckcameron/kagi-object-store/actions/runs/51953200459/job/160629494594). It is not a local video recording.
[Reproduce the exact replay](reproduce/demo/README.md).

## Web operations console

`console.gif` uses actual Chromium screenshots on a portable debug-build
native lab (seven node processes, 42 directory-backed disks); the UI was
not fed mock responses. All eight tabs are covered. The capture scripts add
only the bottom presentation label; the browser-rendered data is real.
[Reproduction and caveats](reproduce/console/README.md) ·
[recorded checks](reproduce/console/capture-metadata.json).

## Larger cluster benchmark

`benchmark.gif` is a time-compressed graphical replay of a measured workload
on the twelve-node maximum-size demo topology. It records exact throughput,
latency, round-trip SHA-256 counts, and cleanup, not simulated results.
[Methodology and reproduction](reproduce/benchmark/README.md) ·
[raw benchmark JSON](reproduce/benchmark/benchmark.json).
