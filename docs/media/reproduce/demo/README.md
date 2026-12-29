# Kagi real CI demo replay

[Project home](../../../../README.md) · [Documentation map](../../../../docs/README.md) · [Reproduce](#reproduce)

This is an **actual CI run, condensed replay**, not a video recording of a local
terminal. All displayed output text (apart from the editorial shell prompt,
phase labels and provenance) is drawn from exact selected lines of a verified,
successful hosted job. Original timestamps are shown while playback is
compressed. Omitted intermediate output includes credential file locations,
generated IDs, installation logs, and unrelated commands. No credential values
or authentication headers are rendered.

- Repository: [ckcameron/kagi-object-store](https://github.com/ckcameron/kagi-object-store)
- Main commit: `d20e11a3f1fb11194982f077bc0b39cbe9a0752f`
- Workflow: [disposable-demo run 51953200459](https://github.com/ckcameron/kagi-object-store/actions/runs/51953200459)
- Real successful host job: [docker-demo job 160629494594](https://github.com/ckcameron/kagi-object-store/actions/runs/51953200459/job/160629494594)
- Step: Planner-to-cluster lifecycle (actual seven-host plan, SigV4 and console checks,
  scrub/repair, degraded 5/7 voting agreement, committed metadata operation,
  restored full smoke, teardown).

## Reproduce

Install Pillow in a Python environment and use the DejaVu Sans / DejaVu Sans
Mono fonts installed by the Ubuntu `fonts-dejavu-core` package. Run:

```sh
python3 make_gif.py
```

For independent verification and regeneration from the hosted job, use GitHub CLI
with access to the repo and run:

```sh
./capture_ci.sh 51953200459 160629494594
```

The capture wrapper fetches job metadata and its actual logs into a permission-
restricted temporary directory, verifies that the workflow and job succeeded,
selects only a strict fixed allowlist of operational log messages, then renders
them and removes the temporary raw logs. It deliberately fails if the plan,
test output, or workflow does not match the allowlist, rather than inventing
or reconstructing a successful run. To capture a new actual CI run, pass its
successful disposable-demo run ID and docker-demo job ID.
