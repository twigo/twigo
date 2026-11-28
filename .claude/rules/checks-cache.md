---
paths:
  - "crates/twigo-cache/**"
---

# Checks and gotchas: twigo-cache

## Commands

- The Metrics API's fixtures: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo run -p twigo-cache --example record_metrics` makes the namespace `record-metrics` with two kwok pods, waits for their samples, records the lists of that namespace, of `kube-system` and of the nodes, and the group in discovery into `crates/twigo-cache/tests/fixtures/metrics-*.json`, then scales metrics-server to none until discovery says the group is stale, records that and what a list answers then (`503`, a plain-text body), and scales it back: a few minutes on a fresh cluster.
- The hub's live tests sit in the library (`crates/twigo-cache/src/hub/live.rs`) and run with the others under `--ignored`; `crates/twigo-cache/tests/restart_live.rs` restarts the API server of a kind cluster through `docker exec … crictl stop`, so it refuses kwok contexts and waits for the controller manager before it ends.
- The metrics poller's heap at 5,000 pods, with `bench/pods.sh <kubeconfig> 5000` done: `TWIGO_TEST_KUBECONFIG=<kubeconfig> cargo run --release -p twigo-cache --example metrics_memory`, which takes about 80 s: what one answer holds, and what the first poll and each of the next four polls that tell the reader a changed key allocate and hold at most above the heap before them, from one landing to the next.
  A poll that tells no key is counted in the next one's row, and fewer than four telling polls in 90 s print fewer rows.
  On kwok's usage every pod's CPU reads differently at every scrape: a pod annotated `20m` read 19,967,004n and 19,995,862n in two lists 16 s apart, and none of 5,000 pods read the same in both (kind 1.37, 2026-11-26).
  The likely cause is that kwok's `container_cpu_usage_seconds_total` is a cumulative counter, `pod.CumulativeUsage` in its `metrics-usage.yaml`: the expression was read, the cause not verified further.
  What the namespaces' lists, four at a time as the poller sends them, cost against the cluster-wide list (3.6): `cargo run --release -p twigo-cache --example metrics_cost 41` on the same cluster, whose times differed between three runs on a quiet Mac on 2026-11-14 by up to 1.2 times for one row, and by up to 2.3 times on 2026-11-13 while another process loaded it (a load average of about 70), so read the load before the figures.
- The hub's heap at 5,000 pods: `bench/pods.sh <kubeconfig> 5000`, then `TWIGO_TEST_KUBECONFIG=<kubeconfig> cargo run --release -p twigo-cache --example hub_memory`, next to `--example table_memory`.

## Gotchas

- The hub's unit tests run on paused time against `crates/twigo-cache/src/fake.rs`, over `Clients::over` (the `test-util` feature of twigo-kube): a wait without a bound loops forever there, as time jumps to the next idle timer, so every wait goes through `until`, which gives up after ten virtual minutes.
  A state the fake passes through at once cannot be awaited: hold it there, as `hold_initial` holds every streaming list and `hold_paths` those of single paths, whose items `stream_initial` lets out ahead of their end.
  The hub streams a list only where the server answers it gzipped, as 1.37 does (3.2): a fake that streams plain gets its lists in pages, which a test that fills the watch budget with a streaming list notices.
  `twigo_cache::fake` gzips what asks for it, and `Fake::streams` makes a group answer as another release or server does.
- `Clients::over` serves the fake with hyper over an in-memory pipe, under every layer `Clients::new` builds: a request the fake never answers times out at 70 s, a change the fake makes reaches the hub only once the pipe's tasks have run, which `settle` waits for, and a body the fake breaks loses what h2 had not written yet.
