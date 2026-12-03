---
paths:
  - "crates/twigo-helm/**"
  - "packages/protocol/src/mock/helm.ts"
  - "packages/protocol/src/testing/fixtures/helm.json"
  - "packages/protocol/src/testing/fixtures/helm-revealed.json"
---

# Checks and gotchas: twigo-helm

## Commands

- The Helm releases the webview's tests read: `TWIGO_UPDATE_HELM=1 cargo test -p twigo-helm --test helm fixtures` reads the release Secrets of `crates/twigo-helm/tests/fixtures` as the core reads them and writes `packages/protocol/src/testing/fixtures/helm.json`, for the list and a release's editor, and `helm-revealed.json`, what each Reveal answers; without the variable it compares them and checks that `helm.json` holds no value of a Secret, in clear or as base64, and that every string and number of the values it shows is a mask.
  The mock serves them to every context's spaces as `helm_list_subscribe`, `helm_release_open`, `helm_compare` and a Reveal through the bus (`packages/protocol/src/mock/helm.ts`): `alpha` and `epsilon` (a failed upgrade, revision 1 still deployed) in `payments`, `alpha` and `beta` (uninstalled, history kept) in `default`, `stuck` (`pending-upgrade`) and `trunc` (a Secret that cannot be read: `helm.truncated`) in `auth`, the namespaces `fmt-a`, `fmt-b` and `fmt-d` renamed in every text, so that `rbacNamespaces` (reads `default`) and `rbacTypedNamespaces` (`default` and `payments`) show some releases and refuse the rest, naming Secrets; the list's other scenarios, the pinned states and `listPanicked` among them, apply as to any list, and a release's editor follows them for its namespace: it sends no part and says why where the list is refused (a namespace `rbacNamespaces` leaves out included), and `objectPanicked` ends it on an internal error with what it showed kept.
  The failed upgrade among those Secrets comes from `crates/twigo-helm/tests/fixtures/record-failed.sh <helm> <kind kubeconfig> <kind context>`, on a fresh cluster of `bench/cluster.sh up <name> 1.37`, with helm v4.3.2; the fixtures' README says how the others were made.
- What decoding a Helm release near Kubernetes' 1 MiB limit for a Secret costs in heap, for a list row and for an editor: `cargo run --release -p twigo-helm --example helm_memory`, with no cluster; it generates the release, a chart of dashboards stored in its files and its manifest, as Helm encodes it.

## Gotchas

- `packages/protocol/src/testing/fixtures/helm.json` and `helm-revealed.json` are written by `twigo-helm`'s `fixtures` test from the recorded releases: never edit them by hand.
