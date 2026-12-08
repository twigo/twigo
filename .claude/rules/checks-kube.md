---
paths:
  - "crates/twigo-apply/**"
  - "crates/twigo-kube/**"
  - "crates/twigo-core/src/trust.rs"
  - "packages/protocol/src/testing/fixtures/resources.json"
---

# Checks and gotchas: twigo-kube

## Commands

- The resources the webview's tests read: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo run -p twigo-kube --example record_discovery` rewrites `packages/protocol/src/testing/fixtures/resources.json` from the cluster's discovery, as `resources_watch` answers it.
- The OpenAPI fixtures: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo run -p twigo-kube --example record_openapi` writes the index and the documents of `apis/apps/v1` and of kwok's group into `crates/twigo-apply/tests/fixtures/openapi`.
  The index lists the hashes of the whole cluster, so it changes with every CRD: commit it only with the documents it was recorded with.
- The objects the apply tests read: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo run -p twigo-kube --example record_apply` applies them in the namespace `record-apply` of a cluster with kwok, and writes their JSON into `crates/twigo-apply/tests/fixtures/apply`.
- What an OpenAPI document costs in resident memory: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo run --release -p twigo-kube --example openapi_memory -- apps/v1 Deployment`, one document per process.

## Gotchas

- Exec plugins run only through `twigo_kube::credentials`, never kube's exec auth, which `Clients::new` strips.
  An unknown command may ask the person to sign in, so it runs only while a window has the focus: tests build their `Registry` with focus on, and the app runs a plugin only once its `HOME`'s `trust.json` lists it, else it starts with the review of untrusted plugins.
  A plugin runs the program its command resolves to on the login shell's `PATH`, never on the entry's, and only while the policy of the kuberc that the login shell's `HOME`, `KUBERC` and `KUBECTL_KUBERC` name allows it ([decision](../../docs/decisions/kuberc-plugin-policy.md)): tests build their `Registry` with a policy, `Policy::AllowAll` unless they test it, and a test's login shell without `HOME` reads no kuberc.
- `packages/protocol/src/testing/fixtures/resources.json` is recorded by the `record_discovery` example from a cluster of `bench/cluster.sh up <name> 1.37`, which installs kwok's CRDs and metrics-server: never edit it by hand.
- `crates/twigo-kube/tests/live/openapi.rs` counts the documents the API server serves by its own `apiserver_request_total` with `subresource="openapi/v3/"`, so its tests take one lock, and a client outside its module fetching OpenAPI documents at that moment would still fail it.
  It creates CRDs of random groups and deletes them.
