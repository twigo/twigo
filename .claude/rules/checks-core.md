---
paths:
  - "crates/twigo-core/**"
  - "crates/twigo-sessions/src/forward/**"
  - "crates/twigo-sessions/tests/live/logs.rs"
  - "packages/protocol/src/testing/fixtures/report.json"
---

# Checks and gotchas: twigo-core

## Commands

- `crates/twigo-core/tests/live/bus/apply.rs` waits for an object's `resourceVersion` to hold still before it previews an edit, since a controller still writing status would answer `Stale`.
- kwok 0.8.0 deletes a pod by name, with no uid, once it sees a deletion timestamp, and the API server writes one even for a graceless delete, so a pod created under that name straight after is deleted too: 95 of 200 replacements on kind 1.35 (2026-11-09).
  A test that recreates a pod under one name gives it a scheduling gate, as `pod` in `live/bus/apply.rs` does, so kwok never holds it.
- `crates/twigo-core/tests/live/bus/` runs the kubectl command of each plan through `sh`, with `KUBECONFIG` set to a copy of the test's kubeconfig, so it needs kubectl on `PATH`, and helm for the helm line of a release's Reveal, which it installs the Helm live test's chart for, with homes of helm's own in a temporary directory.
  Its cordons and drains each take kwok nodes of their own (`kwok-node-5` to `-9`) and uncordon them first, since a run that failed leaves them cordoned.
- The policy proxy's live tests: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo test -p twigo-core --features live --test live proxy:: -- --ignored`.
  They run the kubectl on `PATH`, refuse to start without it, refuse contexts other than `kind-*`, and give kubectl a `KUBECACHEDIR` of their own.
  The helper image below has nothing that listens, so their port-forward reaches the kubelet's healthz (`127.0.0.1:10248`) through a pod on the host's network.
  Their `kubectl run` is `-i`, not `-it`: without a terminal kubectl attaches with `stderr` to a container that has a TTY, which kind 1.37 answers with a `500`, through the proxy or straight (2026-11-10), and kubectl falls back to the pod's logs, where `read` waits forever.
- The Helm live test: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo test -p twigo-core --features live --test live helm:: -- --ignored`, with the `helm` of CI (v4.3.2) on `PATH`, which `bench/test-matrix.sh` runs with the others.
  It refuses to start without `helm`, refuses contexts other than `kind-*`, makes two namespaces of its own for each test and deletes them, and gives `helm` a copy of the kubeconfig and `HELM_CONFIG_HOME`, `HELM_CACHE_HOME` and `HELM_DATA_HOME` in a temporary directory, so it reads none of the person's repositories or plugins.
  Its chart is `crates/twigo-core/tests/helm_chart`: a ConfigMap, a Secret from its values and notes that print the revision, and no pod; and one it writes in that directory, 13 files of dashboards rendered into ConfigMaps, whose release stores about 1 MB.
- The terminal's live tests: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo test -p twigo-core --features live --test live terminal:: -- --ignored`.
  They refuse contexts other than `kind-*`, run `/bin/sh` in place of the login shell (`Core::set_terminal_program`, the `test-util` feature), or `/bin/zsh` under a `.zshrc` that exports `KUBECONFIG`, and the kubectl on `PATH`, give the shell a `HOME`, a `KUBECACHEDIR` and a kubeconfig of their own, which names the kind context twice, and put a fake `aws` first on its `PATH`.
- The port-forwards' live tests: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo test -p twigo-core --features live --test forward_live -- --ignored`, and, for the data path alone, `cargo test -p twigo-sessions --lib forward::live -- --ignored --nocapture`.
  They refuse contexts other than `kind-*`, make a namespace of their own and delete it, and need no kubectl.
  Their pods run CoreDNS from the image kind's node holds (`registry.k8s.io/coredns/coredns:*`, `imagePullPolicy: Never`, `nodeName` set so that kwok's nodes never take them), whose `health :8080` in a Corefile answers HTTP, so nothing is pulled.
  `forward_live` is a test binary of its own, since the policy proxy's live tests forward too and the counts are the API server's, and it takes one lock, since its last test proves that a mode which refuses forwards sent nothing by the API server's `/metrics`: `apiserver_request_total` for `pods/portforward` counts a request once its route function returns, so the test adds the `apiserver_longrunning_requests` gauge, which holds it while its connect handler runs, and compares the sum with the gauge at 1 (one connection open) before the mode turns and at 0 after.
  The sum is the requests that reached the route function: one that the authentication, impersonation or authorization filter refuses is in neither (kube-apiserver v1.37.2, `DefaultBuildHandlerChain`), which the kind admin the tests run as never meets.
  Its clients wait longer than the data path does (45 s), so none leaves while an upgrade is under way, and its restart test reaches the API server through a relay of its own that counts the connections made, watches it for 3 s after the restore, and then has the core's connections say that they had built no clients for the context, which every ask of its cluster needs.
- The logs' live tests (`crates/twigo-sessions/tests/live/logs.rs`) and `live/objects.rs`'s crash loop need a kubelet, so they refuse contexts other than `kind-*`.
  Their pods run on kind's node from its `docker.io/kindest/local-path-helper` image with `imagePullPolicy: Never`, so nothing is pulled; it has bash and no other command, so their scripts sleep by reading a coprocess that never writes, and a forced restart is `crictl stop` through `docker exec`.
- The metrics live tests: `TWIGO_TEST_KUBECONFIG=<kind kubeconfig> cargo test -p twigo-core --features live --test live metrics:: -- --ignored`.
  They read the pods of `kube-system`, whose real containers give metrics-server something to measure and whose kwok pods give it kwok's `1m` and `1Mi`, and wait up to three minutes for the first samples.

## Gotchas

- A test starts its core through `twigo_core::testing::TestCore`, with the kubeconfig text, the marks and the policy file it needs; `serving` builds every context's clients over twigo-kube's in-memory pipe to `twigo_cache::fake` or a `Script`, under every layer the app's clients have, so a test of an action or of the policy proxy opens no socket to a cluster.
- `packages/protocol/src/testing/fixtures/report.json` is what `twigo-core` renders from `crates/twigo-core/src/report/fixtures/twigo.jsonl`, lines shaped as the log writes them: `TWIGO_UPDATE_REPORT=1 cargo test -p twigo-core --lib report::tests::the_report_fixture` rewrites it, and nothing edits it by hand.
