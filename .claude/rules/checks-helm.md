---
paths:
  - "crates/twigo-helm/**"
  - "packages/protocol/src/testing/fixtures/helm.json"
  - "packages/protocol/src/testing/fixtures/helm-revealed.json"
---

# Checks and gotchas: twigo-helm

## Commands

- The Helm releases the webview's tests read: `TWIGO_UPDATE_HELM=1 cargo test -p twigo-helm --test helm fixtures` reads the release Secrets of `crates/twigo-helm/tests/fixtures` as the core reads them and writes `packages/protocol/src/testing/fixtures/helm.json`, for the list and a release's editor, and `helm-revealed.json`, what each Reveal answers; without the variable it compares them and checks that `helm.json` holds no value of a Secret, in clear or as base64, and that every string and number of the values it shows is a mask.
  The webview's Helm tests read them as `HELM` and `HELM_REVEALED` of `@twigo/protocol/testing`, with the namespaces `fmt-a`, `fmt-b` and `fmt-d` renamed to `payments`, `default` and `auth` by `packages/kube/test/helm.ts`.
  The failed upgrade among those Secrets comes from `crates/twigo-helm/tests/fixtures/record-failed.sh <helm> <kind kubeconfig> <kind context>`, on a fresh cluster of `bench/cluster.sh up <name> 1.37`, with helm v4.3.2; the fixtures' README says how the others were made.
- What decoding a Helm release near Kubernetes' 1 MiB limit for a Secret costs in heap, for a list row and for an editor: `cargo run --release -p twigo-helm --example helm_memory`, with no cluster; it generates the release, a chart of dashboards stored in its files and its manifest, as Helm encodes it.

## Gotchas

- `packages/protocol/src/testing/fixtures/helm.json` and `helm-revealed.json` are written by `twigo-helm`'s `fixtures` test from the recorded releases: never edit them by hand.
