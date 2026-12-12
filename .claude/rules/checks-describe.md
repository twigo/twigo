---
paths:
  - "crates/twigo-describe/**"
  - "crates/twigo-kinds/src/resource.rs"
  - "crates/twigo-core/examples/record_objects.rs"
  - "packages/protocol/src/testing/fixtures/objects.json"
---

# Checks and gotchas: twigo-describe

## Commands

- The objects the webview's tests read: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo run -p twigo-core --example record_objects` applies an object of each core kind to the namespace `overview` of a kind cluster with kwok, waits for the states it records (a rollout, a crash loop in its back-off, a Deployment whose fourth revision crash-loops on two pods beside three of the third that run, an image that cannot be pulled, a finished Job, a CronJob that ran: a few minutes on a fresh cluster), and records each with its events and what its describer needs, and for a kind that owns pods the pods of the namespace that fail or wait, into `crates/twigo-describe/tests/fixtures`; then `TWIGO_UPDATE_OBJECTS=1 cargo test -p twigo-describe --test overviews` describes them into `packages/protocol/src/testing/fixtures/objects.json`.

## Gotchas

- `packages/protocol/src/testing/fixtures/objects.json` is written by `twigo-describe`'s `overviews` test from the recorded objects: never edit it by hand.
  The same test checks that `objects.json` holds none of a Secret's values.
- kube-apiserver keeps events an hour (`--event-ttl`), so `record_objects` records objects older than that without their events: delete the namespace `overview` first, or record only the fixtures that changed and keep the others.
