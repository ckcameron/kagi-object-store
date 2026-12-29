# Reproduce the live Kagi web-console tour

[Project home](../../../../README.md) · [Documentation map](../../../../docs/README.md)

Capture provenance: ckcameron/kagi-object-store commit
`d20e11a3f1fb11194982f077bc0b39cbe9a0752f`, real compiled portable
Rust daemon (portable debug build), bundled seven-voter, 42-directory-disk planner output with
RS(2,4) and the validated planned concurrent metadata-quorum budget.
Seven real native node processes, loopback TLS and generated ML-DSA-87
peer identities, no hardware acceleration or physical independence claimed.

`capture_web.py` records real Chromium browser screenshots from a fresh,
disposable demo. It authenticates via the generated administrator password
file, imports the demo CA into an isolated browser trust store, checks the
real Raft API, clicks the console elements, verifies a downloaded object by
exact byte equality, and checks actual metadata commit-index advancement.
It adds a presentation label outside each captured screenshot.

For easiest reproduction, use the repository's official demo launcher:

```sh
python3 scripts/kagi-demo --build-profile portable up
# Set the following based on the actual printed leader console URL and demo state:
STATE="$HOME/.local/state/kagi-demo"
URL=https://127.0.0.1:PORT
python3 docs/media/reproduce/console/capture_web.py --url "$URL" --ca "$STATE/ca.pem" \
  --password-file "$STATE/password" --out kagi-console.gif \
  --commit "$(git rev-parse HEAD)"
python3 scripts/kagi-demo down
```

Dependencies: Python Playwright and Pillow; Chromium with a working
headless executable (pass --chromium if needed); NSS certutil; FFmpeg;
DejaVu Sans fonts. No fixture or interception supplies application responses.
The test modifies and deletes synthetic objects, creates a lifecycle bucket
and schedules an actual scrub. Do not use this on a production cluster.

The optional `start_native.py` harness invokes the same demo's planner
inspection, config generation and bootstrap with explicit loopback address
and local directory-path substitution, for isolated environments lacking a
container engine. It needs the actual compiled daemon, validated planner
YAML, a brand-new state directory and a Python BLAKE3 module. It starts
native children for capture and writes only private state. If running the
native harness, use a fresh temporary state directory and stop only the child
processes recorded in its private processes.json before removing that state.
The official container demo above provides the simplest automatic teardown.

The captured GIF contains no credential material. Security findings and
disabled controls are real and are intentionally not hidden.
