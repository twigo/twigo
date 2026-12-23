# The bench harness

M0 step 7, 2026-11-01; on the Rust list path since M1 step 7, 2026-11-02.
The harness measures the six budgets of [ARCHITECTURE 3.8](ARCHITECTURE.md#38-performance-budgets-and-the-benchmark) at 5,000, 20,000 and 50,000 pods in the real Tauri app, the cluster's pods coming through the watch hub, the query view and the batcher ([the fixture](#the-fixture), [the results](#results-on-the-fixture)).
At 20,000 and 50,000 pods it runs eight cases of what a view reads in place of the sessions ([the cases](#the-cases)).

- Run: `export TWIGO_BENCH_DIR=$(mktemp -d)`, then `bench/harness.sh [--pods 5000|20000|50000] [kubeconfig]` on macOS, with the screen unlocked, Low Power Mode off and `kubectl` on `PATH`.
  It reads WebKit's record of the page with `log show`, as an account in the `admin` group in every run so far; whether an account outside it may read those entries was not tried ([the window](#the-window)).
  `--pods` is 5,000 where it is left out; any other count exits 2.
  The app asks for no focus and its window stays behind others, so the desktop stays in use; the bench app came to the front at each launch all the same, and WebKit counts the window active at the start, so the bench keeps the page from napping once another app is activated ([the window](#the-window)).
  Without a kubeconfig the harness builds `twigo-bench`, creates a kind 1.37 cluster with kwok (`bench/cluster.sh up bench 1.37`), makes [the fixture](#the-fixture) on it (`twigo-bench fixture apply --pods N`) and deletes the cluster at the end.
  `bench/cluster.sh` gives each kwok node room for 1,000 pods, and the harness asks for a fifth more nodes than the pods need, never fewer than 10: 10, 24 and 60 nodes at 5,000, 20,000 and 50,000 pods (`nodes=$(((12 * pods + 9999) / 10000))` in `bench/harness.sh`).
  Given a kubeconfig it uses that cluster and makes nothing in it but the churn's patches and, at 5,000 pods, the namespace `bench-sessions`.
  It runs `twigo-bench fixture check --pods N` first, and stops with `<kubeconfig> is not the fixture for N pods: twigo-bench fixture apply makes it so` where the cluster is not that shape, as one that `bench/pods.sh` scaled is not.
- Output: the report table on stdout; `report.json` and every file it is built from in `$TWIGO_BENCH_DIR/harness`.
  The table's first line names the machine, macOS, the build, the commit and the version of the `kubectl` the terminal runs (`kubectl version --client`), which the proxy rows depend on.
  Its second line names the pods, the namespaces, the churned pods, the Deployments and the kwok nodes that the fixture command printed, and the API server's resident memory and etcd storage size, summed from its `/metrics` before the churn starts.
- Code: `bench/harness.sh`; `bench/cluster.sh`; `bench/harness`, the `twigo-bench` tool with `fixture`, `churn`, `launch`, `sample` and `report`, where `src/fixture` holds the fixture's shape (`shape.rs`) and its objects (`manifests.rs`), `src/report/cases.rs` the cases' rows, with a module beside it for each case whose rows are not a pod list's and `src/report/activity.rs` the page's activity record; `crates/twigo-policy/examples/gate_cost.rs`; `apps/desktop/bench`, the webview's entry and driver, with `case.ts` for the cases; `apps/desktop/src-tauri/src/bench.rs`, the app's bench commands.

## A run

Steps 1 to 7 run at every size, where their notes do not say otherwise.
Steps 8 to 10, the sessions, run at 5,000 pods only, and step 11 runs the cases at 20,000 and 50,000 pods only.

1. The harness builds `twigo-bench` in release first, since the fixture command is part of it, then makes the cluster and its fixture, or checks the one it was given (above).
   Before the app's build, at 5,000 pods only, it makes the namespace `bench-sessions` with the pod `shell` on kind's node ([the sessions](#the-sessions)), deleting one that an earlier run left behind first, and deletes the namespace at the end of a run on a given cluster.
   A failure there, or a pod that is not Ready within 120 s, does not stop the run: the harness keeps it for the sessions' part.
   Then `pnpm tauri build --no-bundle --features bench --config src-tauri/tauri.bench.conf.json`: a release build, since a debug core's CPU and memory say nothing about the budgets.
   At 5,000 pods `cargo run --release -p twigo-policy --example gate_cost` follows, which writes `gate-cost.json` while nothing else runs.
   The harness then writes `run.json`, with the date, the machine, the commit, the fixture's counts and what the API server holds.
2. `twigo-bench churn` starts against the cluster at 100 changes/s and runs until the app is done, on the pods labelled `bench.twigo.io/churn=true`: the fixture's 5,000 hot pods, whatever the size ([the churn generator](#the-churn-generator)).
   The harness waits for its first logged change ([what a failure does](#what-a-failure-does)).
3. `twigo-bench launch target/release/twigo` starts the app with `TWIGO_BENCH=$TWIGO_BENCH_DIR/harness`, `TWIGO_BENCH_SESSIONS` naming what the driver opens in step 7 (at 5,000 pods only), an empty `ZDOTDIR`, and the cluster's kubeconfig as `TWIGO_KUBECONFIG`, so the catalog lists that one context.
4. The webview's driver opens the context's space and its pod list across every namespace, waits for the first rows, scrolls for 5 s, sorts eight times and then watches the Restarts cells on screen change for 60 s.
   When it starts watching it writes `steady.json`; at 5,000 pods the harness samples the app and reads the API server's `/metrics` (`steady-start.json`, `apiserver-start.txt`), and at every size, 10 s later, it samples memory five times, 2 s apart, and the report takes the median of each value.
5. The driver writes `visible.json` and sleeps for 30 s, the list still sorted by Restarts descending.
   At 5,000 pods the harness takes the same two files at the steady phase's end (`steady-end.json`, `apiserver-end.txt`).
   At every size it waits 5 s, then samples CPU time at the start and the end of 20 s.
6. The driver writes `webview.json`, which holds everything the judged rows and the frames need, and calls `idle`: the app hides its window, writes `idle.json` and shows the window again 45 s later.
   The harness waits 5 s, then samples CPU time at the start and the end of 30 s.
   The report fails the row when the window was shown again before that sample ended, which `idle.json`'s time and the 45 s tell, and says how long before the window's return the sample ended: 8.9 to 9.9 s in the four runs of 2026-11-26 (the sample ended 35.06 to 36.06 s after the hide).
7. The driver, with the window on screen again, presses End and Home on the list ten times each, in turn, and filters it by one namespace's name (`scale-000`, a big namespace of the fixture at every size) and clears the filter three times, each timed to the rows painted, then empties the filter, gives the focus back to where it was and writes `touches.json`.
   They come after every judged measure since they leave a row with the cursor in the list.
   The harness waits for that file for 120 s and goes on without it ([what a failure does](#what-a-failure-does)).
   Where `TWIGO_BENCH_SESSIONS` is not set, as at 20,000 and 50,000 pods, the app quits there.
   Otherwise the driver opens a shell, a port-forward and a terminal, and has the terminal run `kubectl get pods -A -w` through the policy proxy.
   It writes `sessions.json` and sleeps for 30 s.
   The harness reads the forward once through its local port (`forward-read.json`).
8. Four windows follow, in the order proxy, direct, direct, proxy, so that a drift of the cluster or of the page over them cancels between the two kinds.
   For each the driver has the terminal's watch run as the window says, writes `watch-N.json`, and keeps it for 35 s by the clock; the harness waits 5 s and samples CPU time at the start and the end of 20 s (`window-N-start.json`, `window-N-end.json`), and the driver writes `watched-N.json` when the window is over, with the bytes the terminal had received at each tick of 250 ms, from which the report reads what it received between the harness's two samples, not over the driver's 35 s.
   The page's timers may fire late: in two runs on 2026-11-26 the ticks came 1,000 ms apart in four of the six windows that ended, from about 3 s or 18 to 19 s into the window on, which a window counted in ticks stretched to 83 to 132 s; why WebKit delays them there was not looked into.
9. The driver stops the watch with Ctrl-C, types a command whose output only a shell at its prompt prints (`printf 'at-prompt-%s\n' 42`: the terminal echoes `at-prompt-%s`, so `at-prompt-42` is the shell's), waits for that output and for the terminal to go quiet for 1 s, and writes `stopped.json`.
   The harness waits 10 s and samples memory five times, 2 s apart (`sessions-memory-N.json`), waits 5 s and samples CPU time at the start and the end of 20 s with the window on screen (`sessions-visible-start.json`, `sessions-visible-end.json`).
   The driver sleeps for 55 s and fails the sessions' part if the terminal printed more than 1,024 bytes meanwhile, a prompt redrawn at most; the harness fails it if the window hid before the sessions' visible sample ended.
10. The driver calls `idle` again, which writes `idle-sessions.json` and quits the app 45 s later.
    The harness waits 5 s, then samples CPU time at the start and the end of 30 s.
11. The harness stops the churn once the app has quit.
    At 20,000 and 50,000 pods it then runs the eight cases one after another, with the churn stopped ([the cases](#the-cases)).
    Last, at every size, it reads WebKit's record of the full run's page into `activity.ndjson` ([the window](#the-window)) and runs `twigo-bench report`.

### What a failure does

The judged rows are all measured once the idle sample is taken, and `webview.json`, which holds them, is written before the window hides, so where a failure happens decides whether the run goes on.

- **Until the idle sample is taken, or in a phase the report judges, a failure stops the run.**
  The harness prints what failed and exits 1, with no report.
  The driver writes `failure.json` when the pod list's first paint, scroll, sorts or changes fail, or the hide for the judged idle sample, and then calls `idle` all the same, so the harness checks for the file after every wait, whenever it comes.
  A page that never turns hidden for that sample is one of them: the driver reports it 90 s after the hide, 55 s after the harness's sample ended.
  So is Low Power Mode: the driver asks the app before it measures anything, and again once the visible sample is over, before it writes `webview.json`, and writes `failure.json` with the reason that Low Power Mode is on and WebKit then draws every page at half speed ([the window](#the-window)).
  The harness waits for `hidden.json`, which the page writes as the document turns hidden, before it starts on the sessions, so the run stops then rather than judge the row on a sample nothing showed was hidden, whatever the sessions' part does meanwhile.
  The churn exiting, the app quitting, a wait that times out and the window hiding before the visible sample ended stop the run the same way before that sample has ended.
- **After it, a failure of the sessions' part leaves the sessions' rows unmeasured and the run goes on.**
  These are the driver's steps (the window coming back after the judged idle sample, opening a shell, a forward or a terminal, a watch window, the check that the terminal printed no more than a prompt) and the harness's own there: a forward that does not answer, a window that ended before its sample did, the window hiding before the sessions' visible sample ended, the app quitting, a wait that times out, and the pod `shell` that was not made ready at the start.
  The driver writes its failure to `sessions-failure.json`, the harness its own to the same file, and the harness stops the app and reports.
  The sessions' rows read `not measured` with what failed, the gate's row is built on its own files, and the harness exits as the judged rows say, so a run whose sessions failed exits 0 when they pass; the table and stderr say what failed.
- **The keys and the filter, which come after the idle sample, never stop the run.**
  The harness waits 120 s for `touches.json`, at every size, and goes on without it, which leaves the app, if it is still there, to be stopped.
  Where the wait ends because none came within it, the app quit or the churn exited, the harness writes `touches-failure.json` with which, and the four rows of the keys and the filter read `not measured` with that; with neither file they read that there is no `touches.json`.
  A key or filter step that fails inside the driver is in its row, with what the steps before it measured.
  A window that does not come back within 90 s of the hide leaves the keys and the filter unmeasured, and at 5,000 pods the sessions too, each row saying the same cause: the document did not turn visible within 90000 ms.
- **WebKit's record of the page** never fails the run.
  A `log show` that fails leaves no `activity.ndjson`, and the harness says so on stderr; one that prints no transition leaves a file without one, and the harness says nothing.
  Either way the row of the change window's frames says that the record was not read ([the window](#the-window)).
  So does a record that is not whole, whose lines are out of order or do not follow one from another.
- **The churn exiting after it** fails the run: the harness prints the report of the judged rows, which are on disk, and exits 1.
  Where it exits while the harness waits for a file of the sessions' part or of the keys and the filter, that part's rows say so; one that exits later is told on stderr alone.
- **The app exiting with a failure of its own after it** fails the run too, wherever it falls: in the sessions' part, in the keys and the filter, or once they are done.
  The harness prints the report, and runs the cases at 20,000 and 50,000 pods, then exits 1.
  An app that the harness stopped, after a failure of those parts, left no status of its own.
- **A judged row over its target** exits 1 after the report.

## The fixture

`twigo-bench fixture apply|check --kubeconfig PATH --pods 5000|20000|50000` brings a kwok cluster to the shape below, or checks that it has exactly that, and prints its counts as one JSON line (`bench/harness/src/main.rs`).
The shape is a pure function of the pod count (`Shape::new` in `bench/harness/src/fixture/shape.rs`), and any other count is refused.
It is one shape resized in place: the Deployments of 20,000 pods are among those of 50,000 under the same names and templates, and the 5,000 hot ones are among both, so a resize between 20,000 and 50,000 changes replicas and nothing else, one to or from 5,000 creates or deletes the cold Deployments besides, and no pod is replaced (`deployment` in `manifests.rs`; the tests `resizing_leaves_every_template_and_selector_as_it_was` and `a_cold_deployment_of_20000_is_one_of_50000_with_the_same_place`).

### Its shape

- **Namespaces.**
  400 namespaces, `scale-000` to `scale-399`, in three size classes by their number: 8 big (`scale-000` to `scale-007`), 32 medium (`scale-008` to `scale-039`) and 360 small (`scale-040` to `scale-399`).
  A 401st, `bench-readers`, holds the readers' ServiceAccounts.
  At 5,000 pods the 392 medium and small namespaces exist and hold no pod.
- **The hot set.**
  5,000 pods at every size (`HOT`): eight Deployments, `hot-0` to `hot-7`, of 625 replicas each, one in each big namespace.
  Their pods carry the label `bench.twigo.io/churn=true`, which is what `twigo-bench churn` restarts, at 100 changes/s at every size.
  The churn is the same at every size: 100 changes/s over the same 5,000 pods, so each pod changes about once in 50 s.
  What a larger size adds is cold pods, which nothing changes.
- **The cold Deployments.**
  Above 5,000 pods the other pods, `pods - 5,000`, are cold.
  They divide among the big, medium and small namespaces as 19 : 16 : 10 (`SPLIT`), each class's share evenly among its namespaces, to a pod.
  A namespace's cold pods divide into Deployments `cold-<index>-<n>`, the namespace's three digits and a number, such as `cold-000-0`, as they do at 50,000: a quarter of them in Deployments of up to 250 pods, a quarter in Deployments of up to 30, and the rest in Deployments of 5 (`deployment_sizes`).
  At a smaller size each of those Deployments keeps its name and holds at least one replica, and the namespace's other cold pods are shared among them in proportion to what each holds at 50,000 beyond that one (`apportion`).
  That is the split of the pods of a namespace in the load test of clusterloader2, a quarter in groups of 250, a quarter in groups of 30 and half in groups of 5 ([`load/config.yaml`](https://github.com/kubernetes/perf-tests/blob/cde335be71c8f2df47e8dbad9ee0fac76f0913d0/clusterloader2/testing/load/config.yaml#L16-L18), [L32-L37](https://github.com/kubernetes/perf-tests/blob/cde335be71c8f2df47e8dbad9ee0fac76f0913d0/clusterloader2/testing/load/config.yaml#L32-L37)).
  A test holds that no namespace passes 3,000 pods, which is the per-namespace threshold of SIG Scalability's list ([thresholds.md](https://github.com/kubernetes/community/blob/a049723a0d247dbb5cdc461d92bc929eb0380f01/sig-scalability/configs-and-limits/thresholds.md?plain=1#L62)): a big namespace holds exactly 3,000 at 50,000 pods.
  By `Shape::new` (computed on 2026-12-09, not read from a cluster), 20,000 and 50,000 pods both come to 5,688 Deployments, 8 hot and 5,680 cold; a big namespace holds 1,416 or 1,417 pods at 20,000 and 3,000 at 50,000, a medium one 166 or 167 and 500, a small one 9 or 10 and 27 or 28.
- **What every Deployment is.**
  Each pod runs a container `app` of the image `fake-image` on a node labelled `type=kwok`, which its toleration of kwok's taint allows.
  The pods carry the six `app.kubernetes.io` labels, `team` and `env`, which step with the Deployment's place among the 5,688 so that a sort or a filter has values to tell apart.
  They carry the annotations `kwok.x-k8s.io/usage-cpu` and `usage-memory` too, which kwok's simulated usage and so metrics-server read, stepping with the place as well: a Deployment's pods report the same usage, where `bench/pods.sh` gives each pod its own.
- **The readers.**
  Three ServiceAccounts in `bench-readers`, `reader-30`, `reader-100` and `reader-300`, which the harness lets read 30, 100 and 300 of the 400 namespaces (`READERS`).
  A RoleBinding named `bench-readers` in each namespace of a reader's set gives it the ClusterRole `view`, which aggregates the rules of `system:aggregate-to-view`, among them the read verbs on pods ([`view`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L410-L418), [`viewRules`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L113-L116)).
  There are 300 such RoleBindings, one for each namespace of the largest set, at every size.
  The three sets are nested, each a prefix of one order of the namespaces that goes in blocks of 50, each block one big namespace, four medium and 45 small (`interleaved`), so `reader-30` holds 1 big, 3 medium and 26 small namespaces, `reader-100` 2, 8 and 90, and `reader-300` 6, 24 and 270 (the last held by the test `the_largest_reader_set_has_6_big_24_medium_and_270_small_namespaces`).
  By `Shape::new` (computed on 2026-12-09), they read 2,178, 5,070 and 15,030 pods at 20,000 and 5,228, 12,520 and 37,560 at 50,000.
  A ClusterRole `bench-readers-namespaces`, bound to the three, lets them get, list and watch namespaces: a list of every namespace first asks whether the person may list pods cluster-wide, then reads the context's namespaces and asks one access review for each (`ask` in `crates/twigo-cache/src/hub/access.rs`), a review that every authenticated user may create ([`system:basic-user`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L370-L373)).
- **The labels.**
  `bench.twigo.io/fixture=true` is on the namespaces, on the Deployments and on every pod: it says what the fixture's own is.
  `fixture apply` deletes by it, and `fixture check` sorts the running pods of one list by it.
  `bench.twigo.io/churn=true` is on the hot pods alone: `twigo-bench churn` selects the pods it restarts by it in every namespace, and `fixture check` counts the running pods that carry it.
  `bench.twigo.io/tier`, `big`, `medium` or `small`, is on the namespaces and the pods, and no code of the harness selects by it.
  The Deployments carry the fixture label alone; both pod labels are on their pod templates.

### fixture apply

- **What it writes.**
  Every object of the shape, whether or not it exists: server-side apply as the field manager `twigo-bench`, with conflicts forced, 64 requests at a time, in two stages.
  The first stage is the 401 namespaces; the second is everything in them, the ServiceAccounts, the ClusterRole and ClusterRoleBinding, the 300 RoleBindings and the Deployments.
- **What it deletes.**
  Only Deployments of the 400 `scale-` namespaces that the shape does not have and that carry the fixture label, with background propagation.
  Going from 50,000 to 5,000 pods removes the cold Deployments; resizing between 20,000 and 50,000 removes none, since both hold the same Deployments.
- **What it never deletes.**
  Namespaces, ServiceAccounts, RBAC objects, pods, a Deployment without the fixture label, and anything outside the 401 namespaces.
  What the shape cannot do without one of these is left for a person ([`fixture check`](#fixture-check) names them).
- **When it fails before it writes.**
  Where the nodes labelled `type=kwok` have room, by their allocatable `pods`, for fewer pods than asked: the message names `bench/cluster.sh up` and `TWIGO_BENCH_NODES`.
- **When it ends.**
  Once the cluster is the shape in every way `check` tests: it compares every 5 s, and returns at the first comparison with no difference, so every Deployment of the shape has all its replicas available and exactly as many fixture pods run as the size asks.
  `fixture check` therefore passes at once after `apply` returns.
- **When it fails after it wrote.**
  At the first comparison that finds a difference only a person can remove ([`fixture check`](#fixture-check)), whatever else is under way: these are found after the writes, not before.
  And when it has come no closer to the shape for 120 s, the stall rule: each comparison sums, over the differences, how far each is, in pods for a Deployment's replicas and availability, for the running pods and for those with the churn label, and one for each other difference, and the sum must fall below its lowest so far at least once in 120 s.
  A cluster that comes closer, however slowly, is waited for, so there is no limit on the whole.
  Either error lists the first 20 differences and how many more there are.
- **What it prints.**
  On stderr, how many Deployments it removes, how many objects each stage applies, a line every 5 s with how many pods run and how many differences are left, and the seconds it took.
  On stdout, the JSON line of [`fixture check`](#fixture-check).

### fixture check

It writes nothing.
It lists the cluster and fails with the first 20 of what differs from the shape, `the cluster is not the shape for N pods`, and how many more there are, when any of these holds:

1. The nodes labelled `type=kwok` have room, by their allocatable `pods`, for fewer pods than asked.
2. One of the 401 namespaces is missing.
3. A reader's ServiceAccount is missing, a RoleBinding `bench-readers` of the shape is missing or names other subjects than the readers whose set holds its namespace, or the ClusterRoleBinding `bench-readers-namespaces` is missing or names other subjects than the three readers.
   It compares subjects only: a changed `roleRef`, or a ClusterRole whose rules were edited, is not seen.
4. A Deployment of the shape is missing, has other replicas than the shape, or has another number of available replicas than of replicas.
5. A Deployment in one of the 400 namespaces is not in the shape.
6. The running pods that carry the fixture label are not as many as the size.
7. The running pods that carry the churn label are not 5,000.
8. A running pod without the fixture label carries the churn label: the churn restarts it too.
9. A running pod without the fixture label stands in a namespace that is not `kube-system`, `local-path-storage` or `bench-sessions`, which the cluster and the harness keep for themselves: a list of every namespace shows it too.
10. A RoleBinding that the shape does not have stands in one of the 401 namespaces, whatever its name.

The pods are counted from their metadata by `status.phase=Running`, so a pod that is not running counts as missing.

`apply` writes what 2, 3 and 4 find, deletes the Deployments of 5 that carry the fixture label, and waits for the pods of 4, 6 and 7 to come.
A person must remove by hand a Deployment of 5 that lacks the fixture label, the RoleBinding of 10, and the pods of 8 and 9, and the message of each says `remove it by hand` or `remove them by hand`; `apply` stops at once on them.
Nodes are 1's: `apply` refuses to start on it, and only a cluster made with more of them helps.

On success `check` prints one JSON line, `{"pods":…,"hot":…,"namespaces":…,"deployments":…,"nodes":…}`: the size, the hot set (always 5,000), the namespaces (always 400), how many Deployments the shape has and how many kwok nodes the cluster has.
At 50,000 pods on 60 nodes the shape's arithmetic gives `{"pods":50000,"hot":5000,"namespaces":400,"deployments":5688,"nodes":60}`; the line is not copied from a run.
The harness writes it into `run.json` as `fixture`, and the report prints its counts on the table's second line.

A cluster that `bench/pods.sh` scaled fails it on 2, 3, 4, 6 and 7, and on 8: its pods carry the churn label and not the fixture's, so the churn would restart them too, which only a person removes.
That is why the harness refuses it.

### The etcd quota

`bench/cluster.sh up` gives the cluster's etcd a `quota-backend-bytes` of 8,589,934,592, 8 GiB, through the `etcd.local.extraArgs` of kubeadm's configuration, written in the form of each of the two versions of it the script knows, `v1beta3` as a map and `v1beta4` as a list of names and values.
Without it etcd takes 2 GiB: the flag is "the maximum size (in bytes) that the etcd backend database may consume", `0` means 2 GiB, and passing the quota raises an alarm and puts etcd in read-only mode ([help.go](https://github.com/etcd-io/etcd/blob/v3.7.0/server/etcdmain/help.go#L83-L84), [quota.go](https://github.com/etcd-io/etcd/blob/v3.7.0/server/storage/quota.go#L28-L33)).
8 GiB is `MaxQuotaBytes`, the most etcd suggests, and etcd warns only above it ([quota.go](https://github.com/etcd-io/etcd/blob/v3.7.0/server/storage/quota.go#L106-L115)).
The quota is compared with the database file's size as allocated, which is what the API server reports: a put, a transaction or a lease grant is refused where `Backend.Size()` plus its cost is not below the quota ([quota.go](https://github.com/etcd-io/etcd/blob/v3.7.0/server/storage/quota.go#L126-L134)), the status call's `DbSize` is that size ([maintenance.go](https://github.com/etcd-io/etcd/blob/v3.7.0/server/etcdserver/api/v3rpc/maintenance.go#L271)), and `apiserver_storage_size_bytes` is that `DbSize` ([etcd3.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/storage/storagebackend/factory/etcd3.go#L271-L284)).
The first request refused raises the NOSPACE alarm ([quota.go](https://github.com/etcd-io/etcd/blob/v3.7.0/server/etcdserver/api/v3rpc/quota.go#L38-L51)).
kubeadm puts `extraArgs` on etcd's command line ([local.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/cmd/kubeadm/app/phases/etcd/local.go#L283)), and its default etcd for 1.37 is 3.7.0 ([constants.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/cmd/kubeadm/app/constants/constants.go#L329-L330)), the version of the etcd files above; that the kind node image runs that etcd was not looked at, and the etcd of the other releases was not read.
The reason is in the sizes of the cluster ([what it costs](#what-it-costs)): etcd's storage at 50,000 pods is 754 MiB on a fresh cluster and was 1,287 MiB on one that had been resized, against the 2 GiB that etcd takes by default, and the churn keeps writing 100 patches a second while the API server asks etcd to compact only every 5 minutes by default ([config.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/storage/storagebackend/config.go#L38), [etcd.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/server/options/etcd.go#L192-L193)).
A cluster over its quota would turn read-only in the middle of a run.
How large etcd gets over a run was not measured: `run.json` holds its size at the start.

### What it costs

On 2026-12-09, on an Apple M4 Max (16 cores, 48 GB) with Docker at 16 CPUs and 15.6 GiB, on kind 1.37 with 60 kwok nodes made by `bench/cluster.sh up`:

- The cluster came up in 86 s.
- `twigo-bench fixture apply --pods 50000` from the empty cluster took 167 s, and `fixture check --pods 50000` right after it passed.
- Four minutes later the control plane's container held 10.1 GiB, of which kube-apiserver 4.6 GiB resident, and etcd's storage was 754 MiB.
- On a cluster made the same way the day before, with etcd's default quota, which had first held 50,000 pods of one Deployment in one namespace (`bench/pods.sh`) and then this fixture at 20,000 and at 50,000: the container held 10.7 GiB and etcd's storage was 1,088 MiB; `fixture apply --pods 20000` took 125 s and left the storage as it was, and `--pods 50000` again took 129 s, after which the storage was 1,287 MiB and the container 12.3 GiB.
  So sizes are measured in rising order on a fresh cluster, and a 50,000-pod cluster takes most of a Docker VM of 15.6 GiB.
- On kind 1.33 with 10 nodes, on the same machine and day, `fixture apply --pods 5000` took 11 s.

The container's memory is `docker stats --no-stream` of the control plane's container, kube-apiserver's resident size `ps -eo rss,comm` inside it, and etcd's storage the API server's `apiserver_storage_size_bytes` in its `/metrics`.

## The cases

At 20,000 and 50,000 pods the harness runs eight cases after the main run, with the churn stopped, and the report prints them in tables of their own under the main one: "shown, never judged".
A case is a fresh launch of the app that opens one list and holds it for the harness to sample.
`five` and the readers ask what a list of a few namespaces and a list of a reader's namespaces cost the API server and the app on a cluster of that size, `deployments` what the Deployments list does, `home` what the space's home does, `background` what a space costs that is left in the background, and `palette` what ⌘P costs.
The four pod lists' results of 2026-12-09 are in [the results](#the-cases-at-20000-and-50000-pods); `deployments`, `home`, `background` and `palette` have none yet.

The side bar shows in every case, so the active space's pods, nodes, Deployments, StatefulSets, DaemonSets and Jobs are watched for its numbers, the ReplicaSets with the Deployments, and one object of every other kind of an open caption is listed a minute at most ([ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched)); a build from before 2026-12-22 has none of that.
Its count of failing pods may read in every case ([ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched), 4.2): once a minute it counts the pods of each space on it whose context has its clients, from the rows the hub holds where a ready upstream of the hub covers the space's scope, and else by reading them in pages of 500 as a Table without objects, which at 20,131 pods are 41 paged LIST requests of pods for each such space.
The API server's metrics carry no label for who asked, so its pod rows count them with the case's own reads: every case's paged LIST requests of pods may hold the active space's count where no ready upstream of the hub covers its scope, as before the home's pods have listed, and `background`'s the copy's as well.
Whether a read falls in a case's snapshots depends on when the follower's first round meets built clients, since a round that finds none waits 60 s (`trouble_round` in `crates/twigo-core/src/trouble.rs`); no run has shown which.
A build from before the count has no such reads, so a comparison with it holds them against the build that has them.

- **`five`**: the admin's list of `scale-008` to `scale-012`, the first five medium namespaces, which hold 835 pods at 20,000 and 2,500 at 50,000 (by `Shape::new`, computed on 2026-12-09).
  Five namespaces are within a list's share of its context's watches, a quarter of them, which is 250 with the default budget, before a watch connection says what its server allows and after it where that is 43 streams or more, so the hub sends no access review and leaves each namespace to an upstream of its own (`SHARE` in `crates/twigo-cache/src/hub.rs`, [ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched), `settling` in `crates/twigo-cache/src/hub/subscription.rs`).
  The space's home and the side bar count the pods of every namespace, for the admin through one cluster-wide upstream, which the side bar holds for as long as it shows.
  The list borrows it, as the hysteresis of [ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched) says, so `five` shows one cluster-wide watch and its list, one part, and a core that holds every pod of the cluster, not what five namespace-scope watches cost.
  It is the only case that filters its list, by `scale-010`, which gives the two filter rows.
- **`reader-30`, `reader-100` and `reader-300`**: the pod list of the context of a kubeconfig made from the token of the ServiceAccount of that name ([the fixture](#the-fixture)), on the context's own scope, every namespace of it.
  These readers may not list pods cluster-wide, so the hub asks which namespaces they may list pods in and holds one part, one upstream, for each of them, in place of one cluster-wide upstream (`settling`, `ask`).
  The parts take watches from the context's watch budget, 1,000 by default, or fewer where its servers allow fewer (`Budgets::default` in `crates/twigo-kube/src/client/counter.rs`, [ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched)), and a part that finds none waits as `queued` ([ARCHITECTURE 3.7](ARCHITECTURE.md#37-view-states)).
  So they ask how many watches a reader's list holds against the budget, and how long a list of 30, 100 or 300 parts takes to be ready.
- **`deployments`**: the admin's Deployments list of every namespace of the space's scope, opened as the first list of the launch.
  It asks what the Deployments list reads of the API server and what it holds: the Deployments, and any other resource it comes to read, the pods and the ReplicaSets of its scope among them, shows in the rows of those resources and in the core's footprint.
  The space's home is its permanent first tab and cannot be closed (`close` in `packages/workbench/src/editors/registry.ts`), so it shows from the space's opening until the list is opened and tallies nodes, pods, Deployments and events meanwhile (`packages/kube/src/home/Home.tsx`).
  Once the list has taken its place the home's upstreams are held 60 s more (`LINGER` in `crates/twigo-cache/src/hub.rs`), the Deployments tally's presumably the list's own, which the list then holds on.
  So the driver writes `steady.json` 65 s after the click, 5 s over `LINGER`, and the memory is sampled once what the home alone holds is gone, which leaves the list's own and what the side bar watches.
  The snapshots of the API server still span the whole launch, so the home's reads of its first seconds and any read of the side bar's count of the space are in them, before a change and after it alike.
- **`home`**: the admin's space with nothing open but its home, which the space shows when it opens, held for 70 s.
  It asks how long the home's Needs attention takes to paint, whatever it shows, what the home and the side bar hold of the core's memory once they have settled, and what they read of the API server over those 70 s: the pods, ReplicaSets, Deployments, nodes and events, each by its streaming lists, paged LIST requests and WATCHes held at the end by scope, the paged LIST requests of pods holding the side bar's count of the space where its read falls in them.
  The driver times the opening from just before it asks the app to open the space to the first frame in which the section named Needs attention holds a row or says `Nothing needs attention` or that failed pods were replaced by their ReplicaSets, the one other end it can reach once the pods are read.
  The paged LIST requests of Deployments there include the home's two reads of the last hour's writes (ARCHITECTURE 3.2), as it opens and a minute later, as Metadata in pages of 500, and no row counts the StatefulSets' and DaemonSets' pages of those reads.
  The harness's first memory sample falls 45 s after the space opened and its last about 55 s, and the second snapshot of the API server 70 s after, since the driver writes `steady.json` 35 s and `visible.json` 70 s after the opening; the first snapshot is taken before the app starts, so the window is the app's start, about a second, and the 70 s.
- **`background`**: a second context of the cluster, a copy of the admin's under the name of the admin's and `-background`, opened as a space and left in the background for 3 minutes while the first space's home shows.
  The driver waits for the first space's home, opens the copy with `spaces.open`, which makes its space the active one and shows its home, waits for that home's Needs attention to paint, and goes back to the first space with `workbench.action.selectSpace1`, which ⌘1 runs, and waits for its home again.
  It then writes `steady.json`, and the app hides the window for 195 s, in which the harness samples the core's CPU and reads the API server's `/metrics` at the start and the end of 180 s, 5 s after the hide.
  It asks what a space that is left behind costs, in the lists the API server counts and in the core's CPU, with nothing on screen to explain either.
  By the hub's rules (ARCHITECTURE 3.2, 4.2) a space whose views are all hidden holds no upstream once they have lingered out, so its views cost the API server no list.
  The side bar counts no space's failing pods while the window is hidden, so the copy is expected to cost no paged LIST request of pods in the window, where a build from before 2026-12-22 reads it once a minute, 41 requests at 20,131 pods; nothing has measured either yet.
  A space that is read in the background shows as paged LIST requests of pods at the interval it is read at.
- **`palette`**: ⌘P opened on the space's home, the first open of the launch and again 5 s after its rows.
  It asks how long quick access takes to draw its first rows with an empty filter, which is what it shows before anything is typed, how many rows that is, and what the two opens asked of the API server.
  The driver waits for the home's Needs attention to paint, which is the space connected and its first tallies counted, writes `steady.json`, and 3 s later, once the harness has read `/metrics` into `apiserver-steady.txt`, presses the key that `workbench.action.quickOpen` is bound to as the shell's listener takes it, a `keydown` on the focused element, with the press of the binding that `Keybindings.primary` gives.
  It times that press to the first frame in which the widget's list holds a row, closes the widget with Escape in its field, and 5 s after those rows does it all again.
  The API server's reads are the window from `steady.json` to `visible.json`, which the second open ends well before.
  A home that took more than about 23 s to paint reads the last hour's writes again (ARCHITECTURE 3.2) within that window.
  The home is open under the palette, so its upstreams are held: an open that reads what the home holds already asks the API server for nothing, and the case does not show what an open costs on a space whose home has lingered out, which a person sees who comes back to a space from an object page.
  What a cold open would read is the events' upstream for the totals, and while the side bar is hidden the nodes' too, with the Deployments', the ReplicaSets' and the pods' for the causes, each lingering 60 s.
  The fixture makes no Event itself, but a resize from 5,000 to 20,000 pods left 26,505, one from the scheduler for each new pod and the others from the controllers of its ReplicaSets and Deployments, which the API server keeps an hour (`--event-ttl`).
  With them the core's footprint on the home was 115 to 116 MB, and 83 to 84 without them (two runs each, the development host at opt-level 3, kind 1.37, 2026-12-22), so two runs compare only with as many events behind them.

### How a case runs

`case_phase` in `bench/harness.sh` runs one case at a time, in the order `five`, `reader-30`, `reader-100`, `reader-300`, `deployments`, `home`, `background`, `palette`, each in `cases/<name>` of the run's directory.

1. For a reader it makes the token with `kubectl create token reader-K --duration 2h` in `bench-readers` and writes a kubeconfig of its own: the admin's server and certificate authority, the token as the user, and one context named after the admin's context and `-reader-K`.
   The name keeps the `kind-` or `kwok-` that a bench build requires of a context to list it, and the app lists that context alone.
   The harness deletes the file when the case ends.
   `five`, `deployments`, `home` and `palette` take the admin's kubeconfig, and `background` the admin's with a second context, a copy of the first under the name `-background` after it, which the bench build lists because it starts with `kind-` or `kwok-`.
2. It reads the API server's `/metrics` into `apiserver-before.txt`, and again into `apiserver-steady.txt` once `steady.json` is there.
3. It starts the app on clean app data (the bench app's window state and `state.json` deleted) with `TWIGO_BENCH_CASE` naming the case and no `TWIGO_BENCH_SESSIONS`, and waits up to 240 s for `steady.json`.
4. The driver (`apps/desktop/bench/case.ts`) asks the app whether Low Power Mode is on and fails the case where it is ([the window](#the-window)), then opens the list: of the five namespaces for `five`, of the context's own scope for a reader, and the Deployments list of the context's own scope for `deployments`; `home` opens none.
   It times the first rows, then waits for the list to be ready with every part, at most 120 s counted from the click (`READY_CAP_MS`), and reads the rows and the parts.
   `five` then filters the list by `scale-010` and clears it, three times, and `deployments` waits until 65 s after its click.
   `home` opens nothing: its driver times the home that shows, and holds it until 35 s after the space was asked to open.
   `palette` opens nothing: its driver waits for the home and presses the key.
   `background` opens the copy of the context, as above, and then writes `steady.json` and returns: it writes `case.json` and hides the window for 195 s, which the app's `idle` command takes as a number of seconds where the other cases leave it at 45.
   The driver writes `steady.json`, sleeps 25 s, or 35 s for `home`, writes `visible.json`, sleeps 30 s and writes `case.json`, and then calls `idle`, which hides the window, writes `idle.json` and has the app quit 45 s later.
5. When `steady.json` is there, the harness counts the app's established TCP connections to the API server's port (`connections.json`), waits 10 s and samples the app's memory five times, 2 s apart.
   When `visible.json` is there, it reads `/metrics` into `apiserver-after.txt`, waits 5 s and samples CPU time at the start and the end of 20 s with the window on screen, waits for `idle.json`, 5 s, and samples it again over 30 s with the window hidden.
   Then it waits for `hidden.json` and for the app to quit.
   `background` takes none of the samples above but the idle one: when `idle.json` is there it waits 5 s and samples CPU time at the start and the end of 180 s, with `/metrics` read into `apiserver-idle-start.txt` and `apiserver-idle-end.txt` beside them, and then waits for `hidden.json` and for the app to quit.
6. A step that fails, the driver's or the harness's, ends the case with its reason in the case's `failure.json`, and the next case runs.
   The report then prints `not measured: the run stopped: <reason>` in that case's first row and `-` in the others, whatever else the case left; a case whose files are not all there reads `not measured:` and what could not be read.
   A case the harness never reached has no column.

The cases add to the harness's run: a pod list's case lives about 105 s from its launch to the app's quit, the driver's sleeps of 25 s and 30 s, the hidden 45 s and about 5 s to open and settle, `deployments` about 170 s, its wait of 65 s over the others', `home` about 145 s: 35 s to `steady.json`, 35 s and 30 s more, and the hidden 45 s, and `background` about 205 s: about 10 s to open the two spaces, and the hidden 195 s, and `palette` about 120 s: 37 s from `steady.json` to the end of the second open and the sleeps that follow, 30 s more, and the hidden 45 s.
Together the four new cases add about 640 s, a little over 10 minutes, to a run at 20,000 or 50,000 pods, where the four pod lists' cases take about 7 minutes (4 × 105 s) of the 17 that [a comparison](decisions/bench-comparisons.md) counts for a run at 50,000 pods, so that a comparison of eleven runs there takes about two hours longer.
These are estimates from the steps above, not timed.

### The rows

| Row                                                                                                          | What it measures                                                                                                                                                                                                                                                      | From                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | What it does not mean                                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Rows                                                                                                         | The rows the list held when the wait for its parts ended                                                                                                                                                                                                              | `case.json`, `rows`: the list's total as the webview's probe read it                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Not the pods of the namespaces: a part that was not ready at the cap adds none.                                                                                                                                                                                                                                                                                                                                         |
| Parts                                                                                                        | How many parts the list had, and how many namespaces it left out because the person may not list pods there: `N parts, M omitted`                                                                                                                                     | `case.json`, `parts`: `count` and `omitted` of the last batch that named them (`Parts` in `crates/twigo-ipc/src/list.rs`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `omitted` is 0 for a selection and for a cluster-wide part, so `five`, which gets a part for each of its namespaces, shows `5 parts, 0 omitted`.                                                                                                                                                                                                                                                                        |
| Launch → first rows                                                                                          | From just before `twigo-bench launch` starts the app to the list's first rows painted: the app's start, its window, the space's discovery and the list                                                                                                                | `launch.json`, `spawnedAtMs`, which `twigo-bench launch` writes, and `case.json`, `firstRowsAt`, `performance.timeOrigin` plus the frame's end, both in Unix ms                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | Not First paint, which starts at the click and leaves the app's start out.                                                                                                                                                                                                                                                                                                                                              |
| First paint                                                                                                  | From the click that opens the list to its first rows painted, as the judged row of the main run                                                                                                                                                                       | `case.json`, `firstPaintMs`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | In a list of parts, the first rows are those of the part that lists first, which says nothing of the others.                                                                                                                                                                                                                                                                                                            |
| All parts ready                                                                                              | From the click to the first batch that says the list is ready with at least one part and none unready, or `not within 120 s: N ready`, then a count for each state of the others, such as `3 queued`, as the list stood when the last batch that named its parts came | `case.json`, `readyMs` and `parts` (`allReady` in `case.ts`, `ListProbe.readyAt` in `probe.ts`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | The 120 s is this wait's cap, counted from the click, and not a limit on the case, whose own wait is the harness's 240 s for `steady.json`. A time to ready is not a time to rows.                                                                                                                                                                                                                                      |
| Pod WATCHes held, namespace scope and Pod WATCHes held, cluster scope                                        | The WATCH requests for core pods of that scope that were open at the second snapshot, less those open at the first                                                                                                                                                    | `apiserver_longrunning_requests` with `verb="WATCH"`, `group=""`, `resource="pods"` and the scope, in `apiserver-before.txt` and `apiserver-after.txt`: a gauge raised while a long-running request is served ([the gauge](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L85-L93), [its use](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L537-L560)) with the scope of the request's namespace ([`CleanScope`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L662-L674)), set by the watch handler ([get.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/get.go#L295-L302)); a streaming list is a watch that sends initial events ([`isListWatchRequest`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/get.go#L328-L331)), and counts as one while it is open | A gauge read at two moments gives what is open at the second less what was open at the first, whoever opened it: another client's watch of core pods that opened or closed between them is in it. A part that waits as `queued` for a free place in the app's budget holds none, so a reader's count shows how many watches the app held, not how many it wanted. Not the connections: the next row.                    |
| Connections to the API server                                                                                | The app's established TCP connections to the port of the API server, counted once `steady.json` was written                                                                                                                                                           | `connections.json`, from `lsof -nP -a -p <pid> -iTCP:<port> -sTCP:ESTABLISHED` (`connections` in `bench/harness.sh`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Not the number of watches: an actor's requests, watches and followed logs share one HTTP/2 connection where the server negotiates it (`Clients::api` in `crates/twigo-kube/src/client.rs`).                                                                                                                                                                                                                             |
| Core footprint                                                                                               | The physical footprint of the app process, the median of five samples                                                                                                                                                                                                 | `memory-1.json` to `memory-5.json`, `twigo-bench sample` as in the main run                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | Five samples of one launch, not of five, the first 10 s after `steady.json` was written.                                                                                                                                                                                                                                                                                                                                |
| Core CPU at rest, window on screen                                                                           | The app process's CPU time over 20 s with the window on screen, as a share of one core                                                                                                                                                                                | `visible-start.json` and `visible-end.json`, through `core_percent` in `bench/harness/src/sessions.rs`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | The app alone: the WebKit processes are in the next row and not in this one.                                                                                                                                                                                                                                                                                                                                            |
| Idle CPU, window hidden                                                                                      | The CPU time of the app and its WebKit processes over 30 s with the window hidden, as a share of one core                                                                                                                                                             | `idle-start.json` and `idle-end.json`, through `cpu_percent` in `bench/harness/src/report.rs`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | Not the row above plus a hidden window: it counts other processes. Unlike the judged row, it is not voided when the window came back before the sample ended, since the app quits after the idle sample and does not show the window.                                                                                                                                                                                   |
| Pod lists, namespace scope: streaming lists; paged LIST requests, one a page, and the same for cluster scope | `N streaming; M paged LIST requests, X MB after compression`: the lists of core pods that the API server counted in that scope, streaming lists and paged LIST requests apart, and the bytes of the paged responses                                                   | Streaming: growth of `apiserver_watch_list_duration_seconds_count`, which the watch handler observes when a streaming list's initial events end, with the WatchList gate on ([metric](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L271-L284), [handler](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L443-L466), [gate](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L565-L579)). Paged: growth of `apiserver_request_total` and `apiserver_response_sizes_sum` with `verb="LIST"`, the sizes observed for read requests from what the response writer was handed ([`MonitorRequest`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L603-L606), [the writer](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L836-L851))                        | The two are never added: a streaming list is no LIST request, and `apiserver_request_total` counts a watch only when it ends, after the second snapshot ([`InstrumentRouteFunc`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L611-L627)). A streaming list has no size here. One LIST request is one page of 500.                               |
| Pod events sent, to every watcher of pods                                                                    | `N events, X MB before compression`: the events the API server wrote to watchers of core pods, and their bytes; then, where the cluster-wide streaming lists outnumber the watches held, that the events may not be the case's alone                                  | Growth of `apiserver_watch_events_total` and `apiserver_watch_events_sizes_sum`: one count for each event written to each watcher, and its bytes counted as the handler's framer writes them, before the stream's compression ([the recorder](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L220-L241), [its use](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L412-L450), [the compression](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L334-L346))                                                                                                                                                                                                                                                                                                                                                                                                                                        | Not the bytes on the wire, and not comparable with the paged lists' bytes, which are after compression. A streaming list's initial events pass through the same writer and count as events, a paged list's items none. The churn is stopped, but only a cluster-wide list that is no watch the case holds gets the note: a client that changed a pod, whose watch stayed open or one that read a namespace is not told. |
| Filter → painted and Filter cleared → painted                                                                | The median of three repeats, from the filter text typed, and from the filter cleared, to the rows painted                                                                                                                                                             | `case.json`, `filter`, as the main run's `touches.json` holds it; `five` filters by `scale-010`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `-` in the readers' cases, which do not filter. A step that failed reads `failed: <reason>`.                                                                                                                                                                                                                                                                                                                            |

`deployments` and `home` have rows of their own, each in a table of its own under the pod lists'.
The sample files and the snapshots are the pod lists' above.

| Row                                                                                   | What it measures                                                                                                                                                                                                                                              | From                                                                                                                   | What it does not mean                                                                                                                                                                                                                                                           |
| ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Rows, First paint and All parts ready                                                 | As the pod lists' rows of the same names, for the Deployments list                                                                                                                                                                                            | `case.json`                                                                                                            | Whether the list borrows the home's Deployments upstream, which would shorten its first paint, was not checked.                                                                                                                                                                 |
| Core footprint, and resident size                                                     | The median of five samples of the app process's physical footprint and of its resident size, taken from 75 s after the click                                                                                                                                  | `memory-1.json` to `memory-5.json`                                                                                     | Footprint is what the budgets judge; resident size is shown beside it, and the two differ by what the allocator keeps and what the system compresses. Whether the footprint falls back after an upstream is dropped, a pod upstream of the home's among them, was not measured. |
| Pods, ReplicaSets and Deployments: streaming lists; paged LIST requests; WATCHes held | `N streaming; M paged LIST requests, X MB after compression; K WATCHes held at cluster scope, L at namespace scope` for the resource, over the launch: the pod lists' list row, for each of the three resources, with the WATCHes held at the second snapshot | `apiserver-before.txt` and `apiserver-after.txt`, the series of the pod lists' rows with the resource's group and name | All the API server's clients are in it, kwok's among them, and the snapshots span the launch, the home's first reads included. The metrics carry no label for who sent a request.                                                                                               |
| Core CPU at rest, window on screen and Idle CPU, window hidden                        | As the pod lists' rows of the same names, with the Deployments list on screen and hidden                                                                                                                                                                      | `visible-start.json` to `idle-end.json`                                                                                | Taken after the memory, so with the home's upstreams gone.                                                                                                                                                                                                                      |

The rows of `home`, the files being the same:

| Row                                                                                                  | What it measures                                                                                                                                   | From                                                                                                                            | What it does not mean                                                                                                                                                                                                                                                                                       |
| ---------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Space opened → Needs attention painted                                                               | `N ms`, then what the section drew: `its words that nothing needs attention`, or `N rows`                                                          | `case.json`, `attentionMs` and `items`: `performance.now()` just before the app was asked to open the space, to the frame's end | The first frame with a row or those words, so a section that draws its rows one tally after the other is timed at the first. The section is found by its label, `Needs attention` (`packages/kube/src/home/NeedsAttention.tsx`), and a change of its label or its words reads as a case that never painted. |
| Core footprint, 45 to 60 s after the space opened                                                    | The median of five samples of the app process's physical footprint                                                                                 | `memory-1.json` to `memory-5.json`                                                                                              | The home alone, once its tallies have counted: no list is open.                                                                                                                                                                                                                                             |
| Pods, ReplicaSets, Deployments, nodes and events: streaming lists; paged LIST requests; WATCHes held | As the `deployments` rows, over the 70 s: what the API server counted of each resource, whoever asked, and the WATCHes it held at its end by scope | `apiserver-before.txt` and `apiserver-after.txt`                                                                                | Nodes and events are read by other clients too (kwok, metrics-server), so their counts are the cluster's. The events are the core group's, not `events.k8s.io`'s.                                                                                                                                           |

The rows of `background`; its files are `case.json`, `idle-start.json` and `idle-end.json`, and the two snapshots of the window:

| Row                                             | What it measures                                                                                                                                                        | From                                                                                                                                    | What it does not mean                                                                                                                                                                                                                                           |
| ----------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Background space's home painted                 | From asking the app to open the copy of the context to its home's Needs attention painted                                                                               | `case.json`, `homeMs`                                                                                                                   | It proves that the space was opened and counted before it was left, nothing of what it does after.                                                                                                                                                              |
| Pod lists over the hidden window, whoever asked | `N paged LIST requests in S s, M a minute, X MB after compression; K streaming`, of core pods in every scope, and the streaming lists as the pod lists' rows count them | `apiserver-idle-start.txt` and `apiserver-idle-end.txt`, taken beside the two samples of CPU, 5 s and 185 s after the window was hidden | Every client's, kwok's, the first space's and the copy's alike ([the limits](#the-limits-of-the-cases)); the minute's rate is the whole window's count over its seconds, so a read once a minute reads as that, and a count under one read reads as a fraction. |
| Core CPU over the hidden window                 | The app process's CPU time between the two samples, as a share of one core, and the seconds between them                                                                | `idle-start.json` and `idle-end.json`, through `core_percent`                                                                           | The app alone, not the WebKit processes, which the idle row of the pod lists adds; the first space's home and the side bar's numbers are its page's only work.                                                                                                  |

The rows of `palette`; its files are `case.json` and the snapshots `apiserver-steady.txt` and `apiserver-after.txt`:

| Row                                                                                   | What it measures                                                                                                                                  | From                                                                                                                                                               | What it does not mean                                                                                                                                                                                              |
| ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| ⌘P cold → first rows painted and ⌘P warm → first rows painted                         | `N ms, M rows`: from the key's `keydown` to the end of the first frame in which the widget's list holds a row, and the rows it held in that frame | `case.json`, `cold` and `warm`: `performance.now()` before the event is dispatched and the frame's end; the rows are the `option`s of the list named `Suggestions` | Rows that come after the first frame are not counted, and a widget that draws a heading or a hint as an option reads as rows. The first open is a first of the launch, not of an app that has been used for hours. |
| Pods, ReplicaSets and Deployments: streaming lists; paged LIST requests; WATCHes held | As the `deployments` rows, over the window from `steady.json` to `visible.json`, the two opens and the 25 s after them                            | `apiserver-steady.txt` and `apiserver-after.txt`                                                                                                                   | Everything that asked in the window, the home's own reads and the side bar's count among them; a read the home already holds is no read.                                                                           |

### The limits of the cases

- **A streaming list is a watch.**
  Where the server streams lists and compresses them, which 1.37 does by default ([`WatchList`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/features/kube_features.go#L487-L493) and [`WatchListCompression`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/features/kube_features.go#L495-L497), whose gate [the watch handler asks](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L386) with the client's `Accept-Encoding`, [compression.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/responsewriters/compression.go#L57-L67)), the app streams its first list, and no LIST counter moves.
  Where the server streams without compressing, as a comment in `crates/twigo-cache/src/upstream.rs` says 1.34 to 1.36 do, the app reads pages instead, and the `WatchList` gate is off by default at 1.33 ([`WatchList` at 1.33.12](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/features/kube_features.go#L415-L419)), where the app pages too.
  Pages are LIST requests, one a page of 500 pods, and what they carry is counted after compression.
  Only 1.33 and 1.37 were read for this, and no case has run on 1.34 to 1.36.
- **Bytes are counted at different places.**
  A paged response is compressed only where its first write is over 128 KiB ([writers.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/responsewriters/writers.go#L152-L155), [L238-L246](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/responsewriters/writers.go#L238-L246)), and its size is what the writer was handed after that, so a small page is plain.
  An event's size is before the stream's compression.
  The two never stand together in one cell, and the row says which each is.
- **Events are counted for every watcher.**
  `apiserver_watch_events_total` counts an event once for each watcher it is written to, the app's and any other client's.
  The harness stops the churn so that nothing else changes a pod, and does not check that no other client watches pods; the events cell says that they may not be the case's alone only where a cluster-wide streaming list is more than the watches held (below).
- **kwok reads every pod again every few minutes.**
  kwok's controller opens its watch of the pods of every namespace at resource version 0, and when the watch's timeout ends it opens the next one at 0 again, so the API server sends it every pod once more: `GET /api/v1/pods?allowWatchBookmarks=true&fieldSelector=spec.nodeName!=&resourceVersion=0&watch=true` from `kwok/v0.8.0`, with timeouts of 435, 309 and 397 s in the three seen.
  The API server counts those pods as events and the watch as one more streaming list at cluster scope.
  Seen on 2026-12-09 on kind 1.37.0 with 50,131 pods, with an audit policy that logs every list and watch of pods: across two reads of `/metrics` 10 s apart the pod events grew by 50,135 and the cluster-scope streaming lists by one, and kwok's request, at 12:51:32 UTC, was the only request for the pods of every namespace between them; requests for one namespace's pods were not read from that record.
  So a case whose two snapshots have such a watch between them reads about as many events more as the cluster has pods, and one more streaming list at cluster scope, which no reader can make and `five`'s home makes once.
  The report marks such a case's events cell after its numbers, where its snapshots show more streaming lists at cluster scope than watches of pods held there, a count of watches that fell taken as none: `five` holds the home's one cluster-wide watch and lists once, a reader holds none and lists none, so a list more is a mark.
  The mark says that there are more cluster-wide streaming lists than watches held, so the events may not be the case's alone, and names no client: an app that listed twice reads the same, with events that are its own.
  `twigo-bench report` on copies of the ten runs at 20,000 and 50,000 pods of 2026-12-09 marked 14 of the 40 launches, 12 of the 30 readers' and 2 of the 10 of `five`, the counts of [the results](#the-cases-at-20000-and-50000-pods).
  It does not mark the first `five` after the resize to 20,000 pods, whose 9,955 more events came with no list more, nor a client whose watch stayed open, nor a list in a namespace.
  Why kwok's watch starts at 0 each time was not looked into.
  What else it cannot tell:
  - It compares a counter with the growth of a gauge, so a cluster-wide watch of another client that opened or closed between the snapshots moves the comparison either way.
    A watch that closed and one that opened between them cancel, as kwok's own do.
    In the 40 launches of 2026-12-09 the gauge `apiserver_longrunning_requests` of cluster-scope pod watches grew by what the case holds, 7 → 8 in all 10 of `five` and 7 → 7 in all 30 readers'.
  - It needs the server to count streaming lists, as on 1.37.
    At 1.33 the `WatchList` gate is off by default ([kube_features.go](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/features/kube_features.go#L415-L419)) and `shouldRecordWatchListLatency` then returns false ([watch.go](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L372-L375)), so the watch handler observes no `apiserver_watch_list_duration_seconds`, whose one caller in `k8s.io/apiserver` v0.33.12 is there ([L275](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L275), [L286-L288](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L286-L288)), and nothing is marked there.
- **What 1.33 reports.**
  Its events' series are labelled by `kind`, where 1.37's are by `resource` ([`WatchEvents` at 1.33.12](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L172-L190)), which the harness reads by either label; the other series are labelled as 1.37's.
  It counts the event once for each watcher ([watch.go](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L274)), and observes the size of the object's bytes when it is serialized, once for each serialization that the watchers share ([response.go](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/response.go#L206), [caching_object.go](https://github.com/kubernetes/kubernetes/blob/v1.33.12/staging/src/k8s.io/apiserver/pkg/storage/cacher/caching_object.go#L136-L146)).
  So the row prints the events and `this server does not count their bytes for each watcher`.
  The first patches of 1.34 and 1.35 already label the series by `resource` and still observe the size that way: `watch.go` has no recorder at v1.34.3 and v1.35.0 and has it at v1.34.4, v1.35.1 and v1.36.0 ([response.go at v1.34.3](https://github.com/kubernetes/kubernetes/blob/v1.34.3/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/response.go#L196), [watch.go at v1.34.4](https://github.com/kubernetes/kubernetes/blob/v1.34.4/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go)).
  The harness does not tell those patches apart, so on them the row's bytes are of the older kind; the images `bench/cluster.sh` pins are all later.
- **The copy is the admin.**
  The copy of the context under another name has the admin's credentials, and the app's `User-Agent` names its version and the actor, not the context (`crates/twigo-kube/src/client/user_agent.rs`), so neither the API server's metrics, which carry no label for a client, nor its audit log, which names the user and the user agent, could tell the copy's reads from the first space's.
  `background` counts the pod lists of every client in the window, kwok's among them; the first space's home reads by streaming lists, which have a row of their own in the same cell.
- **A reader whose parts are not its namespaces.**
  A reader's list has a part for each namespace it may read, as many as its name says.
  With another number the case measured another list, and the cell says `not the fixture's case: it lets this reader read K namespaces`.
  That is so where the cluster grants the reader something else, which `fixture check` cannot see in every form (it compares subjects only), or where an access review failed: the hub keeps a namespace whose review gave no answer as a part (`ask` in `crates/twigo-cache/src/hub/access.rs`).
- **The snapshots.**
  The API server's rows are the difference of two snapshots of `/metrics`, the second taken when `visible.json` is written, about 25 s after `steady.json`: they count whatever any client did between them, and nothing that came after.
  The metrics carry no label for who sent a request.
  If `process_start_time_seconds` differs between the two, the API server restarted, its counters began again, and the five rows from it read `not comparable: the API server restarted between the snapshots`.
- **Shown, never judged.**
  A case has no target and fails nothing: one that did not finish reads `not measured` and the next one runs.
  The numbers of one case are one launch's, but for the memory's median of five and the filters' of three.

## The bench mode

Nothing of it ships.

- **Rust.**
  The `bench` feature of `apps/desktop/src-tauri` adds an inlined plugin, `twigo-bench`, with five commands: `write` stores one JSON file in `$TWIGO_BENCH`, `setup` hands the driver the case `TWIGO_BENCH_CASE` names and the JSON of `TWIGO_BENCH_SESSIONS`, `idle` hides the window, writes the marker it is named by, and after 45 s, or the seconds the case gives it, quits or shows the window again, `low_power_mode` says whether Low Power Mode is on, and `quit` ends the run.
  tauri-build writes an inlined plugin's permissions into `OUT_DIR`, not into the source tree, and the plugin adds its capability at runtime, so a build without the feature has neither the commands nor their grants: on 2026-11-01 `strings` found no `twigo-bench` in the default debug binary and 3 in the bench release binary.
  A bench build refuses to start without `TWIGO_BENCH`, and its driver opens the sessions only where `TWIGO_BENCH_SESSIONS` is set.
- **The webview.**
  `vite build --mode bench` builds `apps/desktop/bench`, an entry of its own, into `apps/desktop/dist-bench`; the shipping build never sees it.
  It boots the workbench as `src/main.tsx` does, on `createTauriBackend()`, through a probe that stamps every list batch with `performance.now()` on arrival, before the view applies it.
  Until M1 step 7 it ran on the mock backend, whose numbers the [first results](#results-at-5k-pods-on-the-mock) keep.
- **The configuration.**
  `src-tauri/tauri.bench.conf.json` points the build at that entry and gives the app the identifier `io.twigo.ide.bench`, so a run neither hands over to the user's Twigo through the single-instance lock nor reads or writes its window state; the harness deletes the bench app's window state before each run.
  It also places [the window](#the-window).
- **The commands stay out of `twigo-ipc`.**
  The IPC types are the app's protocol; the bench's five commands are not part of it, so the bench entry calls them through `invoke` directly.

## The window

A run leaves the desktop alone, and its numbers do not depend on what the desktop does.

- The window has 40 pt on screen, at the screen's left edge, behind other windows: `x` and `focus` in `src-tauri/tauri.bench.conf.json`.
- The app asks for no focus: `activate_ignoring_other_apps(false)` and the `Accessory` activation policy, so it has no Dock icon either.
  In the runs [below](#webkits-record-of-the-page) WebKit counted the window active as soon as the view had one, 30 to 94 ms later at every launch, all the same, and in the attended one the bench app was the front app by then; why is not known.
- WebKit pauses a page in a window it counts as covered, so the bench turns that off with `_setWindowOcclusionDetectionEnabled:` ([WKWebViewPrivate.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/API/Cocoa/WKWebViewPrivate.h#L876)).
  That setter only stores its flag ([WebViewImpl.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/mac/WebViewImpl.h#L438)), and the page stayed `hidden` until the view was hidden and shown once, as the page starts.
- A process activity keeps App Nap away from the app's process only.
  The page's WebContent process has a guard of its own, which WebKit stops 5 s after the page turns visually idle in a window that is not key.
  The window server reports that the app's windows stopped changing ([PageClientImplMac.mm](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/mac/PageClientImplMac.mm#L257-L260), [WindowServerConnection.mm](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/mac/WindowServerConnection.mm#L85-L105)), and the page's activity ends after a hysteresis ([WebPage.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/WebProcess/WebPage/WebPage.cpp#L1603-L1627), [HysteresisActivity.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/PAL/pal/HysteresisActivity.h#L35)).
  A napped page draws late: in three instrumented runs on 2026-11-15 (`bench/harness.sh` on kind 1.37 with 5,000 pods) its frames came 31–32 ms apart at the median after the nap and up to 149 ms apart, and a batch's acknowledgement rides on a frame, so "Change → painted cell, p95" read 105–280 ms in 12 of 31 runs on main and on an unmerged UI branch alike, and 60–68 ms in the rest.
- The bench turns the page's process suppression off with `_setPageVisibilityBasedProcessSuppressionEnabled:` as the page starts, which keeps that guard, and on again as `idle` hides the window, so the idle row measures a page WebKit may nap, as before.
  The setter is private ([WKPreferencesPrivate.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/API/Cocoa/WKPreferencesPrivate.h#L104)); it is set on `[view configuration]`'s preferences, which are the page's own, since the configuration is a copy that shares them ([WKWebView.mm](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/API/Cocoa/WKWebView.mm#L614-L616), [APIPageConfiguration.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/API/APIPageConfiguration.h#L502-L517)).

Limits:

- The two setters are private; checked on macOS 27.2 only, and a macOS without one stops the app with an unrecognized selector.
- A display to the left of the main one shows the window whole, as `x` then lies on it; not tried.
- One run with the window fully off the screen read 14.8 % by Name, as at the edge, which is where the numbers below were taken.
- WebKit still paints nothing behind a locked screen.
- WebKit draws a page it counts visually idle at half speed, a 30 ms frame interval ([AnimationFrameRate.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/graphics/AnimationFrameRate.cpp#L33), [AnimationFrameRate.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/graphics/AnimationFrameRate.h#L52)); at this tag no preference turns that off, since `Page::setActivityState` applies it with no setting in between ([Page.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/page/Page.cpp#L3408-L3409)).
  The half-speed drawing came 21.7–70.4 s into the change window in each of the 23 runs of 2026-11-15 where it came, so after the scroll and the sorts, and the change row read 64–72 ms in the five of them with App Nap off.
  The report's row of the change window's frames reads slow frames by [WebKit's own record of the page](#webkits-record-of-the-page).
- Low Power Mode draws a page at half speed too, and WebKit's record of the page does not show it.
  `halfSpeedThrottlingReasons` holds `LowPowerMode` beside `VisuallyIdle`, and a page at the full frame rate gets the half-speed one for any of them ([AnimationFrameRate.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/graphics/AnimationFrameRate.cpp#L33), [L52-L55](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/graphics/AnimationFrameRate.cpp#L52-L55)).
  Cocoa platforms have it ([PlatformHave.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WTF/wtf/PlatformHave.h#L790-L792)), and a page takes the reason from `NSProcessInfo`'s `lowPowerModeEnabled` when it is made and again on each change of the power state ([Page.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/page/Page.cpp#L544-L545), [L2807-L2815](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/page/Page.cpp#L2807-L2815), [LowPowerModeNotifier.mm](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/cocoa/LowPowerModeNotifier.mm#L50), [L72](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/cocoa/LowPowerModeNotifier.mm#L72)).
  `Page::handleLowPowerModeChange` changes the throttling reasons and not the activity state, so `activity.ndjson` shows nothing of it, and a run under it would read slow frames as the app's own.
  So the driver asks the app, which reads the same property (`low_power_mode` in `src-tauri/src/bench.rs`; `isLowPowerModeEnabled` is the property's getter in `NSProcessInfo.h`, macOS 12.0 and later), before it measures anything, in the full run and in every case, and in the full run again once the visible sample is over, before the judged rows are written, and fails the run where it is on, with the reason that WebKit then draws every page at half speed ([what a failure does](#what-a-failure-does)).
  A Low Power Mode that came on and went off between the two asks is not seen.
  No run was made with it on: this Mac showed `powermode 0` in `pmset -g` on 2026-12-09, and turning it on takes an administrator's password.
  The tests of the full run's order and of the cases hold the asks and the failure with the app's answer faked, and a program that made the same call printed `false` on this Mac on 2026-12-09, with the mode off.
  `AggressiveThermalMitigation`, the list's last, comes from thermal mitigation, which is for iOS and visionOS only at this tag: `HAVE_APPLE_THERMAL_MITIGATION_SUPPORT` is defined for them ([PlatformHave.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WTF/wtf/PlatformHave.h#L1391-L1393)), and without it the notifier answers `false` ([ThermalMitigationNotifier.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/platform/ThermalMitigationNotifier.cpp#L37-L50)).
  The reason for a cross-origin frame that the person has not interacted with was not looked into.

### WebKit's record of the page

WebKit writes each change of a page's activity state to the unified log itself: `WebPageProxy::dispatchActivityStateChange: state changed from %d to %d`, category `ActivityState` of the subsystem `com.apple.WebKit`, at the default level, logged by the app's process ([WebPageProxy.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/UIProcess/WebPageProxy.cpp#L3619)).
The two numbers are the state before and after, bits of `ActivityState` ([ActivityState.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/page/ActivityState.h#L39-L48)): `WindowIsActive` is `1 << 0`, `IsFocused` `1 << 1`, `IsVisible` `1 << 2`, `IsVisibleOrOccluded` `1 << 3`, `IsInWindow` `1 << 4`, `IsVisuallyIdle` `1 << 5` and `IsLoading` `1 << 7`.

- **The record.**
  `bench/harness.sh` takes it into `activity.ndjson` of the run's directory with `log show --start <the full run's launch> --style ndjson --predicate 'processID == <its pid> AND subsystem == "com.apple.WebKit" AND category == "ActivityState" AND eventMessage CONTAINS "state changed from"'`.
  It takes it at every size once the app of the full run is gone and before the report, so no wait, sleep or sample of the run moves; entries of 01:27 were still readable at 09:35 of the same day (2026-12-09), so the end of the run is early enough.
  The process is the full run's app by its pid and the time is its launch's, from `launch.json`, so another Twigo on the machine and an earlier process with the same pid are not read.
  The cases' launches are not recorded, since only the full run has a change window.
  The account of the runs below is in the `admin` group; whether `log show` gives these entries to an account outside it was not tried.
  A `log show` that fails or prints nothing fails nothing: the file is then absent or holds no transition.
- **The report.**
  For the change window, `changes.from` to `changes.to` of `webview.json` in Unix milliseconds, `twigo-bench report` adds up how long the page was visually idle: from each transition whose new state has the bit to the next whose new state has not, cut to the window, the state before the first transition being that line's `from`.
  A line counts only when it is a transition, by its `formatString` or by the message's text where it has none, and parses; the trailer that `log show` ends with and anything else are skipped.
  A record is whole only when each line's `from` is the `to` of the line before it and no line is earlier than that one, since every line carries the state before it; with a line out of order the sum can be negative, and with one missing it can miss the flag.
  The 15 unattended runs of 2026-12-09 and the attended one read whole through `twigo-bench report`, on copies, on 2026-12-09.
  The row's value then ends with `, visually idle X s`, which a run without the record leaves out.
  Its text says one of
  - WebKit never held the page visually idle in the window;
  - WebKit held the page visually idle for X s of it;
  - WebKit's record of the page was not read, which a record with no transition at all is;
    a record whose transitions all lie after the window says what held in it by the first line's `from`;
  - WebKit's record of the page was not read whole: its lines are out of order, or do not follow one from another.

  and then one of
  - the page drew at full speed;
  - slow frames with the page held visually idle: re-run, and do not count this run;
  - slow frames with the page never held visually idle: the app's own slow frames;
  - slow frames without the record, which one that was not read whole is too: it cannot tell WebKit's throttle from the app's own slow frames.

Measured in one run of the harness at 50,000 pods on kind 1.37.0 on 2026-12-09, with a person at the Mac, whose five launches were the full run's and the four cases':

- The window was active within about a second of each launch: the bench app was the front app within about a second of its spawn, and WebKit's state held `WindowIsActive` about 80 ms after the view was in a window.
  The person switched to another app after each launch, to Terminal four times and to another app once, and `WindowIsActive` cleared 1.2 to 12.1 s after it was set.
- `IsVisuallyIdle` was set 34.9, 37.1, 22.4 and 52.5 s after the window stopped being active in four of the launches, each time at second 18 or 48 of a minute.
  In the other, the case `five`, the window was hidden 57.1 s after it stopped being active, before the flag was set.
- In the full run `IsVisuallyIdle` was set in second 26 of the change window, and half speed began in the same second: seconds 0 to 25 drew 59 to 61 frames with a 17 ms median, seconds 26 to 59 drew 28 to 35 frames with a 33 ms median, 34 of 60 s at half speed.
- When the full run's window was hidden the state went from 62 to 50, and when it was shown again from 50 to 28, the flag clear.

In the fifteen runs of the same day ([the results](#results-on-the-fixture)), read from each run's `activity.ndjson`, the record of its full run, during which nobody was at the Mac:

- The full run's window was active 0.9 to 1.0 s after the launch, and 3.8 s after it in the one run whose launch was slow, and stayed active until the window was hidden for the idle sample, 100.3 to 103.4 s later.
  The change window lies inside that time, and the page was never visually idle in it.
- Shown again 45 s later, the window was not active: the state went from 50 to 28, in nine of the runs through 60 for 6 to 44 ms.
  In the five runs at 5,000 pods it then stayed on screen and not active for 242 s, through the sessions' part, and `IsVisuallyIdle` was not set again until the window was hidden.

In all 55 launches of those runs, the cases' among them, read from the same log for each bench app, the window was active 30 to 94 ms after the view was in a window, and the page was visually idle on screen only for 6 to 44 ms as the window was shown again.
In 54 of them the window stayed active for 58 to 175 s, until it was hidden.
In the other, the `reader-100` case of the fifth run at 20,000 pods, a person moved the pointer, clicked into Terminal, pressed two keys there and, 2.7 s after the first click, clicked into the bench window (the window server's log, the clicks at 11:02:33.6 and 11:02:36.3 UTC): the window was active for 86.4 s, not active for 2.75 s, and active again for 86.1 s.
That log holds no other input of the trackpad or the keyboard from 08:59 to 12:35 UTC.

So a window that is not active does not make its page visually idle by itself, and no page turned visually idle in a window that stayed active, for as long as 175 s.
In the attended run the flag came 22 to 53 s after the person switched to another app; in the unattended ones no other app was switched to but for those 2.75 s, and the flag did not come.
Not known: what sets the flag after such a switch, and whether anything but a switch does.

## How each metric is measured

"Painted" means the end of the frame in which the DOM first shows the value: the driver checks the DOM in a `requestAnimationFrame` callback and, once it holds, posts a `MessageChannel` message, whose handler runs after that frame is rendered.

| Metric                                 | How                                                                                                                                                                                                                                                                                                           |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| First paint after the space connects   | From opening the pod list in the space the driver opened to its first rows painted: the list waits for the space's discovery, which starts as the space opens, before the list, then Rust lists every pod                                                                                                     |
| Launch → first rows                    | From `twigo-bench launch` about to start the app to the pod list's first rows painted: the app's start, its window, the space's discovery and the list; `launch.json`'s Unix ms against the driver's (`performance.timeOrigin` plus the frame's end); shown, never judged                                     |
| Change → painted cell, p95             | The churn's log (pod, restart count, patch sent in Unix ms) joined by pod and count with the driver's paints of the Restarts cells on screen (pod, count, painted in Unix ms, `performance.timeOrigin` plus the frame's end); a count painted that the log lacks, as one a failed patch set, is counted apart |
| Frames of the change window            | The `requestAnimationFrame` intervals over the 60 s of the row above: a second whose median interval is 25 ms or more is half-speed drawing, a gap of 100 ms or more a nap, beside how long WebKit held the page visually idle in it, from `activity.ndjson` ([the window](#the-window)); shown, never judged |
| Scroll                                 | Mean fps from `requestAnimationFrame` over 5 s of scrolling at 4,000 px/s; passes at 57 fps, 95 % of 60, since frames jitter                                                                                                                                                                                  |
| Sort                                   | Header click → the new order's first 10 rows painted, once a batch naming the click's view has them, eight clicks over Age, Namespace, Name and Restarts, each ascending then descending, so that every click changes those rows on kwok's pods, and the last leaves pods the churn changes on screen; p95    |
| Key → painted: End and Home            | `list.focusLast` and `list.focusFirst`, each run as a command with the list focused, to the row with the cursor painted: ten presses each, in turn; the median, maximum and count, after every judged measure ([A run](#a-run), step 7); shown, never judged                                                  |
| Filter and clear → painted             | `list.find`'s field given the name of one namespace, `scale-000`, then emptied, three times each, to the rows of the view that answers painted, after the change window; the median, with the maximum and the count; shown, never judged                                                                      |
| Core footprint                         | Physical footprint of the app process under churn, with the list open; its resident size has a row of its own, never judged ([why](#why-the-targets-moved))                                                                                                                                                   |
| Webview memory                         | Resident size summed over the `com.apple.WebKit.*` processes the app is responsible for but the GPU process; their physical footprint and the GPU process's each have a row of their own, never judged                                                                                                        |
| Total memory                           | The physical footprint of the app and of every WebKit process it is responsible for, the GPU process included, the median of the same five samples; nothing judges it                                                                                                                                         |
| Visible CPU                            | CPU time of the app and its WebKit processes over 20 s with the window on screen, sorted by Restarts descending, while the driver sleeps; shown, never judged ([why](#the-visible-window))                                                                                                                    |
| Idle CPU                               | CPU time of the app and its WebKit processes over 30 s with the window hidden, as a share of one core; hidden, the list acknowledges no batch, so Rust coalesces the churn and sends nothing                                                                                                                  |
| Core footprint, sessions open          | The same as Core footprint, with [the three sessions](#the-sessions) open, the terminal's watch stopped and its shell at the prompt; shown, never judged, with its difference from the row of the list alone                                                                                                  |
| Webview memory, sessions open          | The same as Webview memory, with the sessions open; shown, never judged, with its difference from the row of the list alone                                                                                                                                                                                   |
| Visible CPU, sessions open             | CPU time of the app and its WebKit processes over 20 s with the window on screen, the sessions open, the terminal's watch stopped and its shell at the prompt; shown, never judged                                                                                                                            |
| Idle CPU, sessions open                | CPU time of the app and its WebKit processes over 30 s with the window hidden, the sessions open, the terminal's watch stopped and its shell at the prompt; shown, never judged                                                                                                                               |
| Terminal watch through the proxy       | CPU time of the app process alone over 20 s while the terminal's `kubectl get pods -A -w` runs through the policy proxy, the mean of the two proxy windows, as a share of one core                                                                                                                            |
| The same watch straight to the cluster | The same, with the cluster's own kubeconfig named on the command line, in the same terminal, the mean of the two direct windows                                                                                                                                                                               |
| Gate, share of the core's CPU          | An estimate ([how](#what-the-gate-takes)); shown, never judged                                                                                                                                                                                                                                                |

`twigo-bench report`, and so the harness, exits 1 when a judged row misses its target.
Each size has its column of targets (`Pods::targets` in `bench/harness/src/report.rs`, [the targets](#the-targets)): first paint, sort and core footprint grow with the pod count, and the other four are the same at every size.
The fixture's pods all run, which `fixture check` requires, so a Status sort would leave the first rows in the order of their ids either way, and the driver stops when a click leaves them as they were: the sort sequence is Status-free.

## The sessions

The rows after Idle CPU measure the app with M2's three sessions open, under the same churn: a shell in a pod, a port-forward and a terminal ([ARCHITECTURE 4.6](ARCHITECTURE.md#46-logs-terminal-and-editors)).
They are shown and never judged, since 3.8 has no budget for them, and a budget comes only once the code it should fail on has run against it.
The sessions open after every phase above, so those rows keep their meaning.

How each is opened, as a person opens it, through the app's own commands and its friction ([ARCHITECTURE 6.4](ARCHITECTURE.md#64-read-only-enforcement-twigo-policy)); nothing goes around the gate, and nothing changes what the policy asks.

- **The context's type.**
  The bench's context is one nobody marked, which is `guarded` until someone says what it is, and which asks what it is before its first shell.
  The driver sets it as the chip's choices do, with `workbench.action.setContextEnvironment` and Staging, which runs at once for a context nobody marked.
  Staging keeps the mode `guarded`, so the shell asks in a dialog and the terminal goes through the policy proxy; Development would give the terminal the person's own credentials, and Production refuses a shell.
- **The shell.**
  `k8s.shell.open` on the pod `shell` of the namespace `bench-sessions`, which the harness makes on kind's node from the image the node holds, `docker.io/kindest/local-path-helper` with `imagePullPolicy: Never`, so nothing is pulled; the live tests run their pods the same way (`crates/twigo-sessions/tests/live/logs.rs`).
  It sleeps by reading a coprocess that never writes, so the shell in it is idle.
  The command plans `shell`, whose friction in `guarded` is a dialog, and the driver answers it through the dialog's own callback, `operations.asking.confirm`, with the context's name typed where the friction asks for it; a shell that opens with no dialog fails the sessions' part, since its context is then not guarded.
- **The port-forward.**
  `k8s.forward.open` on a CoreDNS pod of `kube-system`, its pick of ports answered with 8080, the port `health` listens on (`liveness-probe` in the pod's spec) through `quickAccess.accept`.
  The forward takes local port 8080, which must be free on the Mac, else the forward does not start, which fails the sessions' part and says so.
  The harness reads `/health` once through it, which fails the sessions' part unless it answers 200, so the forward is known to work.
- **The terminal.**
  `k8s.terminal.new`, and the sessions' part fails unless `terminal_create` answers the proxy's kind.
  Its shell is the login shell, which reads no startup file of the person's: the harness gives the app an empty `ZDOTDIR`, which the terminal hands its zsh, so what it prints and runs is the same on every Mac.
  The driver types into it with `shell_input`, the command the terminal sends for the keys a person types, and the harness has checked for `kubectl` on `PATH` and gives the driver its path.
  The terminal runs `kubectl get pods -A -w`, and the first list of every pod has to come through whole, counted by its lines (a row for each of the list's pods, the command's echo and the table's header), else the sessions' part fails with the end of what the terminal printed.
  Counted by bytes, at 60 a row, the wait ended at 302 KB of a list of 525 KB, and the marker of the fourth window came at 481 KB in run 0 and 459 KB in run 3 of 2026-11-26, 44 and 66 KB before the list's end.

The pod list goes back on screen in the editor area once the sessions are open, so the window shows the list and the terminal, and the visible row is measured with both.
That the list keeps the order the earlier phases left, sorted by Restarts descending, once it is opened again was not looked at.

The policy proxy's cost is the core's CPU over a window in which the terminal's watch goes through the proxy against a window in which the same watch, typed in the same terminal, names the cluster's own kubeconfig (`--kubeconfig`) and goes straight to the cluster.
The terminal's output, which the core reads from the pty and frames, is the same in both, so the difference is what the proxy adds.
The row counts the app process alone, not its WebKit processes, whose work is the terminal's output.
A `sample` of the app at 1 ms over 20 s of the first proxy window of one run (2026-11-26) took 2,142 active samples, of which 30 had `twigo_core::proxy` frames, 1.4 %, and 94 and 91 hyper's and rustls's, which the app's own connection to the API server shares.
The harness read 7.9 % of a core for that window, against 10.8 % in the runs without a sample, so the share is of what the sample saw, not of those runs.
A person's `--kubeconfig` goes around the proxy, which guards against accidents, not against a determined process ([ARCHITECTURE 6.4](ARCHITECTURE.md#64-read-only-enforcement-twigo-policy)); here it is the comparison.

The memory and CPU rows with the sessions open measure the sessions idle, not a terminal printing a 5,000-pod watch.
The terminal's scrollback of 5,000 lines (`SCROLLBACK` in `packages/kube/src/xterm/terminal.ts`) is full of what the last window printed at that point, which the memory rows count.
The hidden idle sample is not checked for output itself: the shell at its prompt prints nothing, and the check before it covers 55 s.

A hidden window still takes a terminal's output, which is a finding, not a row.
The four runs of 2026-11-26 (`bench/harness.sh` on kind 1.37 with kwok and 5,000 pods, an Apple M4 Max, macOS 27.2.1, the Mac's screen locked) sampled the idle row with the watch still printing about 11 KB a second: the app read 7.15 to 7.61 % of a core and WebContent 5.94 to 6.28 %, 13.16 to 13.97 % with the other processes, against 0.78 to 1.07 % and 0.02 to 0.14 % hidden with the list alone.
With the window on screen the same watch took 10.1 to 11.2 % of the app, 14.8 to 16.7 % of WebContent and 5.0 to 6.7 % of the GPU process in 15 of the 16 windows (the first of run 3 had `sample` beside it), through the proxy or straight to the cluster.

Limits:

- The sessions open after the window was hidden and shown once for the row of the list alone, so the memory rows with sessions differ from those of the list alone by that cycle as well as by the sessions.
- The window is shown again with `orderFront:` and never made key, as tao shows an unfocused window at launch ([window.rs](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/macos/window.rs#L605-L612)); that it stays behind the windows of the app in use was not looked at.

### What the gate takes

The gate checks a request as it leaves and again above the socket; the events of a watch and the batches of a list pass none.
So its share of the core's CPU in the steady phase is the requests the app sends there times what the gate costs one, over the core's CPU time in the phase.
The row is an estimate, not a bound: neither factor is exact.

- **The cost of a request** is `cargo run --release -p twigo-policy --example gate_cost`: the UI's gate on a guarded context, both its layers, over a service that answers at once, against that service alone, for six kinds of request the app sends: a list, a watch, the metrics list, discovery and an access review through the gate of the UI's own clients, and a patch through the gate of a run's clients whose plan lists it, as the UI's own send no write.
  Each is timed twice: 1,000,000 calls in a loop, with the code and the policy's data in the cache, and 1,000 calls one at a time, gated and bare in turn, with a 64 MiB buffer written before each call, which a request that comes seconds apart in the app meets.
  The cold figure is the mean, since the share is a sum over requests.
  Whether the buffer evicts the system-level cache as well as the core's own was not checked.
  Two runs of 2026-11-26 (Apple M4 Max, macOS 27.2.1, release build of this branch, load average 5 to 12) read 228 to 468 ns hot and 1,226 to 2,357 ns cold, 3.6 to 6.2 times; four earlier runs of that day read 220 to 496 ns hot.
  The row prices every request at the higher of the two figures of the dearest class but the patch, the cold one in the two runs above, and prints both figures of that class.
- **The requests** are counted by the API server's `apiserver_request_total`, which has no label for who sent them, and counts none to an aggregated API, so none of the metrics API's, which the app polls every 15 s: its output held no series of the group `metrics.k8s.io` in three runs of 2026-11-26.
  Of the 6,324 to 6,331 requests it counted over 61 s of the steady phase in them, 6,060 to 6,064 were patches of `pods/status`, the churn's, and 264 to 268 were not (leases, probes, discovery).
  The app sends no patch in the phase, so the row takes the requests that were not patches, whoever sent them, and the polls of 61 s, 5.
  Those 264 to 268 are mostly other clients' (run 1's held 132 lease updates, 60 `/readyz` and 13 `openapi/v3`), so they overcount the app's requests.
  Run 1's 264 requests and 5 polls at the cold 1,786 ns of the first run above, over its 2,530 ms of the core's CPU, come to 1.9e-2 %, where the hot loop's 474 ns gave 5.0e-3 %.
  A watch the app starts in the phase and leaves open at its end may not be in the count either, if the server adds a watch once it ends; how it records one was not checked against its source.
- **A `sample` counted by frames** shows what ran, and the release build keeps symbols for it: `nm target/release/twigo` lists 1,106 `twigo_policy` symbols (2026-11-26, a build of this branch).
  It cannot show a share this small.
  `sample` at 1 ms over 20 s of the visible phase's sleep in one run of 2026-11-26 took 598 active samples of the app, 3.0 % of a core, and none had a `twigo_policy` frame; at the estimate of 1.9e-2 % of the core's CPU, one active sample in about 5,300 would.

## Which WebKit processes are the app's

WKWebView runs pages, networking and GPU work in the XPC services `com.apple.WebKit.WebContent`, `.Networking` and `.GPU`.
launchd starts them, so their parent is pid 1, and other apps run their own: during this step a `com.apple.WebKit.Networking` belonged to Spotify.
Summing every WebKit process would count them; summing the app's children would count none.

- macOS records each process's responsible process, the one that asked for it.
  `twigo-bench sample` reads it through libsystem's `responsibility_get_pid_responsible_for_pid`, found with `dlsym`, and counts the WebKit processes whose responsible process is the app.
- A process started from a terminal inherits the terminal as its responsible process.
  Started from Terminal, the bench app and its three WebKit processes all named Terminal (pid 2623) on 2026-11-01, so they could not be told apart from anything else started there.
- `twigo-bench launch` therefore replaces itself with the app through `posix_spawn` with `POSIX_SPAWN_SETEXEC` and `responsibility_spawnattrs_setdisclaim`: the pid stays, and the app is responsible for itself, as when launchd starts it.
  Started so, the app's WebContent, GPU and Networking processes named the app, and Spotify's Networking process was left out.
- `sample` refuses an app that is not responsible for itself, rather than report an empty sum.

Limits:

- Both functions are undocumented.
  They are found at run time, and a macOS without them makes `sample` and `launch` fail with the missing name; checked on macOS 27.0 only.
- Memory is the resident size (`ri_resident_size` of `proc_pid_rusage`), which counts the pages the processes share more than once; the footprint row is `ri_phys_footprint`.
- A WebKit process that ends between the two CPU samples loses its CPU time; one that starts in between counts whole.
- CPU times of `proc_pid_rusage` are mach absolute time units, converted with `mach_timebase_info`; on 2026-11-01 they matched `ps` to 0.01 s (Spotify 163:15.00, its Networking process 0:06.97).
- On Linux, WebKitGTK's processes are the app's children, so the sampler needs a branch of its own there; not written.

## The churn generator

`twigo-bench churn [--kubeconfig PATH] [--rate 100] [--seconds S] [--bare] --log FILE` restarts random pods that carry the label `bench.twigo.io/churn=true`, in whatever namespace, through the status subresource: a JSON patch that tests that the first container is `app`, replaces its `restartCount` and sets its `lastState` to a crash that finished as the patch is sent.
It lists those pods once, when it starts, with that selector across every namespace in pages of 500, keeps the ones that have a container named `app`, and patches each in its own namespace.
Where none are left it fails, naming `bench/pods.sh` and `twigo-bench fixture apply`, which make pods that carry the label.
On the fixture they are the 5,000 hot pods ([the fixture](#the-fixture)), whatever the size, and `bench/pods.sh`'s carry the label too.
The API server prints a restart count with how long ago it was only when the container's `lastState.terminated` is set (`3 (5s ago)`, [printers.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L1066-L1070)), so without the crash the Restarts cells would print a bare count and the list would draw no age.
`--bare` leaves the crash out, for `bench/harness/tests/live/view.rs`: it compares the list's windows with a fresh list cell by cell, and a fresh list prints every age anew and orders equal counts by moments the two lists date up to a second apart.
It paces patches on a fixed interval and skips the ticks it misses, so after a stall it resumes at its rate instead of sending the backlog at once, with at most 64 in flight and never two for one pod, until `--seconds` pass or SIGINT.
At that bound, or once every pod has a patch in flight, it waits for an answer, still watching for the deadline and SIGINT; the API client has no read timeout, so a patch unanswered after 10 s is logged as an error.
On stop it logs the answers of the patches still in flight.
Each change is a JSON line with the pod, the new count, and when it was sent and answered, in Unix milliseconds, for M1 to join with the webview's paints; the summary goes to stdout.
The client comes from `twigo_kube::client::Clients`, the kubeconfig from `--kubeconfig` or `TWIGO_TEST_KUBECONFIG`, and contexts other than `kind-*` and `kwok-*` are refused.

Measured on 2026-11-01 on an Apple M4 Max (16 cores, 48 GB), macOS 27.0, Docker 29.1.3 with 16 CPUs, kind 1.37 with kwok v0.8.0 and 10 nodes (`bench/cluster.sh up churn`, `bench/pods.sh <kubeconfig> 5000`), release build:

| Run                       | Changes | Errors | Changes/s | Patch p50 | p95    | Max   |
| ------------------------- | ------- | ------ | --------- | --------- | ------ | ----- |
| `--rate 100 --seconds 60` | 6,000   | 0      | 99.996    | 2.5 ms    | 3.6 ms | 25 ms |
| `--rate 500 --seconds 10` | 5,000   | 0      | 499.96    | 2.0 ms    | 3.6 ms | 26 ms |

- kwok keeps the field: 30 s after the 60 s run, each of the 3,746 changed pods held the last count logged for it, no other pod had a non-zero one, and `kubectl get pods` showed the counts under RESTARTS.
- SIGINT after 3 s stopped with 278 changes logged and the summary printed, exit 0.
- A copy of the kubeconfig with its context renamed `prod-eu` was refused, exit 1.

## Results on the fixture

`bench/harness.sh --pods N <kubeconfig>` five times in turn at 5,000 pods, then at 20,000, then at 50,000, on 2026-12-09 from 08:59 to 12:34 UTC, on commit 7ddee85c with nothing uncommitted.
The cluster was one kind 1.37 cluster with 60 kwok nodes that `bench/cluster.sh up` made and `twigo-bench fixture apply` brought to each size in turn ([the fixture](#the-fixture)), on an Apple M4 Max (48 GB, macOS 27.2.1) with the screen unlocked.
Nobody was at the Mac during a full run; a person clicked twice within 3 s during one case launch ([the cases](#the-cases-at-20000-and-50000-pods)).

All fifteen ended with their report.
Judged again by `twigo-bench report` over the fifteen directories with [the targets](#the-targets) below, which these runs set for 20,000 and 50,000 pods, every judged row of every run passes.
In each, the change window's 60 s drew at full speed, its longest frame 20 to 24 ms, and WebKit never held the page visually idle ([WebKit's record of the page](#webkits-record-of-the-page)).

Each cell is the range of the five runs.

| Metric                               | 5,000 pods   | Target   | 20,000 pods   | Target   | 50,000 pods    | Target   |
| ------------------------------------ | ------------ | -------- | ------------- | -------- | -------------- | -------- |
| First paint after the space connects | 343–544 ms   | < 1 s    | 969–1,297 ms  | < 1.5 s  | 2,404–2,864 ms | < 3.5 s  |
| Launch → first rows                  | 1.47–1.64 s  | -        | 2.08–5.27 s   | -        | 3.61–3.97 s    | -        |
| Change → painted cell, p95           | 61.7–75.8 ms | < 150 ms | 60.3–66.9 ms  | < 150 ms | 61.6–68.9 ms   | < 150 ms |
| Scroll                               | 60.0 fps     | 60 fps   | 60.0–60.1 fps | 60 fps   | 59.3–60.0 fps  | 60 fps   |
| Sort, p95                            | 23–29 ms     | < 50 ms  | 55–61 ms      | < 70 ms  | 122–127 ms     | < 150 ms |
| Key → painted: End, p50              | 54–63 ms     | -        | 64–66 ms      | -        | 64–65 ms       | -        |
| Key → painted: Home, p50             | 56–65 ms     | -        | 63–65 ms      | -        | 63–66 ms       | -        |
| Filter → painted, p50                | 20–24 ms     | -        | 31–35 ms      | -        | 50–54 ms       | -        |
| Filter cleared → painted, p50        | 23–32 ms     | -        | 64–71 ms      | -        | 145–150 ms     | -        |
| Core footprint                       | 58–61 MB     | < 70 MB  | 117–119 MB    | < 140 MB | 225–231 MB     | < 270 MB |
| Its resident size                    | 132–155 MB   | -        | 211–214 MB    | -        | 319–326 MB     | -        |
| Webview memory                       | 198–275 MB   | < 300 MB | 222–256 MB    | < 300 MB | 231–261 MB     | < 300 MB |
| Its physical footprint               | 251–289 MB   | -        | 164–235 MB    | -        | 180–230 MB     | -        |
| GPU process                          | 263–267 MB   | -        | 263–264 MB    | -        | 263–264 MB     | -        |
| Total memory                         | 576–616 MB   | -        | 547–617 MB    | -        | 675–726 MB     | -        |
| Visible CPU                          | 4.87–5.62 %  | -        | 5.41–7.36 %   | -        | 4.94–6.65 %    | -        |
| Idle CPU                             | 0.77–0.95 %  | < 2 %    | 0.65–0.92 %   | < 2 %    | 0.61–0.91 %    | < 2 %    |

With the sessions open, at 5,000 pods: core footprint 63 to 67 MB, webview memory 263 to 351 MB, visible CPU 3.31 to 5.07 %, idle CPU 0.69 to 0.82 %, the terminal's watch 7.59 to 11.97 % of a core through the policy proxy and 6.70 to 11.54 % straight to the cluster, the proxy's share −0.69 to +1.36 %, and the gate's about 0.06 to 0.09 %.

- **The first run of a size reads apart.**
  The first run after each `fixture apply` read the lowest first paint of its five: 343, 969 and 2,404 ms, against 480 to 544, 1,026 to 1,297 and 2,810 to 2,864 ms in the four after it.
  Why was not looked into; a comparison leaves that run out ([decision](decisions/bench-comparisons.md)).
- **One slow launch.**
  Launch → first rows read 5,270 ms in the second run at 20,000 pods and 2,078 to 2,339 ms in the other four.
  WebKit's first line about the page came 3.7 s after the launch in that run and 0.8 to 0.9 s after it in the runs before and after, so the time went before the page was in a window, and that run's first paint, which starts at the click, read 1,297 ms.
  What held the launch was not looked into.
- **Against the runs before the fixture.**
  First paint at 5,000 pods read 255 to 262 ms, and twice 416 ms, in the thirteen runs of 2026-11-26 on clusters that `bench/pods.sh` scaled ([run to run](#run-to-run)).
  The app's code and the cluster's shape both changed since, and which of them moved the row was not measured.
- **What it took.**
  The cluster came up in 87 s; `fixture apply` took 11 s from the empty cluster to 5,000 pods, 65 s from there to 20,000 and 98 s from there to 50,000, and right after each the control plane's container held 1.8, 5.6 and 11.1 GiB of the 15.6 GiB given to Docker (`docker stats --no-stream`).
  A run took 524 to 537 s at 5,000 pods, 998 to 1,003 s at 20,000 and 1,005 to 1,009 s at 50,000.

### The targets

The 5,000 column is [ARCHITECTURE 3.8](ARCHITECTURE.md#38-performance-budgets-and-the-benchmark)'s as it stood.
The 20,000 and 50,000 columns were set from the runs above ([decision](decisions/bench-comparisons.md)): a round number with room above the largest value of the five.
The column of 50,000 pods that 3.8 carried before was never measured, and these replace it.

| Target         | 20,000 pods | Room | 50,000 pods | Room | A regression it still catches                                                                                                                                                 |
| -------------- | ----------- | ---- | ----------- | ---- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| First paint    | < 1.5 s     | 16 % | < 3.5 s     | 22 % | First rows 0.2 s later at 20,000 pods, or 0.65 s later at 50,000, than the slowest of the five                                                                                |
| Sort, p95      | < 70 ms     | 15 % | < 150 ms    | 18 % | A sort a fifth slower; one that built a view's rows twice read 44 to 52 ms against 22 to 30 ms at 5,000 pods ([what moved them](#what-moved-them))                            |
| Core footprint | < 140 MB    | 18 % | < 270 MB    | 17 % | 1 KB more for each pod at 20,000 pods, or 0.8 KB at 50,000, where a cold pod costs the core 3.5 to 3.8 KB (the difference of the two sizes over the 30,000 pods between them) |

First paint at 50,000 pods has more room than the others because 3 s, the round number below, would leave 5 %.
Change → painted cell, scroll, webview memory and idle CPU did not grow with the pod count, so each keeps the one target it had.
The hot set is 5,000 pods and the churn 100 changes/s whatever the size, and the webview is sent the rows of its window, not of the list ([ARCHITECTURE 3.4](ARCHITECTURE.md#34-query-views-rust-sorts-filters-and-windows)).

What the targets let through: a regression inside the room, and anything in a row that is shown and not judged, the filter rows among them, where clearing the filter read 145 to 150 ms at 50,000 pods.

### The cases at 20,000 and 50,000 pods

The four [cases](#the-cases) of each of the ten runs at those sizes, each cell the range of five launches but for what the notes under the tables leave out; nothing judges them.

At 20,000 pods:

| Row                                | `five`            | `reader-30`            | `reader-100`            | `reader-300`             |
| ---------------------------------- | ----------------- | ---------------------- | ----------------------- | ------------------------ |
| Rows                               | 835               | 2,118                  | 4,310                   | 11,507–11,508            |
| Parts                              | 1 part, 0 omitted | 30 parts, 376 omitted  | 100 parts, 306 omitted  | 300 parts, 106 omitted   |
| Launch → first rows                | 1,280–1,334 ms    | 534–590 ms             | 532–542 ms              | 527–597 ms               |
| First paint                        | 891–947 ms        | 165–219 ms             | 163–172 ms              | 164–219 ms               |
| All parts ready                    | 0.9 s             | no: 24 ready, 6 queued | no: 24 ready, 76 queued | no: 24 ready, 276 queued |
| Pod WATCHes held, namespace scope  | 0                 | 24                     | 24                      | 24                       |
| Pod WATCHes held, cluster scope    | 1                 | 0                      | 0                       | 0                        |
| Connections to the API server      | 1                 | 1                      | 1                       | 1                        |
| Core footprint                     | 83–84 MB          | 43–45 MB               | 51–53 MB                | 79–84 MB                 |
| Core CPU at rest, window on screen | 0.20–0.47 %       | 0.28–0.39 %            | 0.33–0.35 %             | 0.46–0.52 %              |
| Idle CPU, window hidden            | 0.13–0.20 %       | 0.17–0.22 %            | 0.24–0.26 %             | 0.38–0.42 %              |
| Streaming lists of pods            | 1 cluster-wide    | 24 in namespaces       | 24 in namespaces        | 24 in namespaces         |
| Pod events sent                    | 20,133–20,136     | 2,226–2,232            | 4,401–4,419             | 11,597–11,621            |
| Their bytes before compression     | 61.4 MB           | 6.6 MB                 | 13.3 MB                 | 35.3–35.4 MB             |
| Filter → painted                   | 22–25 ms          | -                      | -                       | -                        |
| Filter cleared → painted           | 22–25 ms          | -                      | -                       | -                        |

At 50,000 pods:

| Row                                | `five`            | `reader-30`            | `reader-100`            | `reader-300`             |
| ---------------------------------- | ----------------- | ---------------------- | ----------------------- | ------------------------ |
| Rows                               | 2,500             | 5,060                  | 10,392                  | 27,000                   |
| Parts                              | 1 part, 0 omitted | 30 parts, 376 omitted  | 100 parts, 306 omitted  | 300 parts, 106 omitted   |
| Launch → first rows                | 2,373–2,480 ms    | 538–651 ms             | 541–620 ms              | 540–674 ms               |
| First paint                        | 2,023–2,077 ms    | 167–274 ms             | 165–222 ms              | 159–224 ms               |
| All parts ready                    | 2.0–2.1 s         | no: 24 ready, 6 queued | no: 24 ready, 76 queued | no: 24 ready, 276 queued |
| Pod WATCHes held, namespace scope  | 0                 | 24                     | 24                      | 24                       |
| Pod WATCHes held, cluster scope    | 1                 | 0                      | 0                       | 0                        |
| Connections to the API server      | 1                 | 1                      | 1                       | 1                        |
| Core footprint                     | 148–150 MB        | 54–58 MB               | 72–79 MB                | 127–136 MB               |
| Core CPU at rest, window on screen | 0.22–0.37 %       | 0.35–0.42 %            | 0.41–0.43 %             | 0.55–0.57 %              |
| Idle CPU, window hidden            | 0.12–0.13 %       | 0.17–0.21 %            | 0.24–0.26 %             | 0.37–0.41 %              |
| Streaming lists of pods            | 1 cluster-wide    | 24 in namespaces       | 24 in namespaces        | 24 in namespaces         |
| Pod events sent                    | 50,135–50,138     | 5,150–5,171            | 10,482–10,498           | 27,087–27,112            |
| Their bytes before compression     | 151.3 MB          | 15.4 MB                | 31.5 MB                 | 81.8 MB                  |
| Filter → painted                   | 23–25 ms          | -                      | -                       | -                        |
| Filter cleared → painted           | 25–29 ms          | -                      | -                       | -                        |

"No" under All parts ready is the report's `not within 120 s`.
No case sent a paged LIST request: 1.37 streams its lists.
The streaming lists, the events and their bytes are those of the launches whose snapshots show no list at cluster scope beyond the case's own: 14 of the 40 launches had one more, 12 of the 30 readers' and 2 of the 10 of `five`, and each read 20,108 to 20,159 or 50,114 to 50,163 events more than the launches without one.
That is what a watch of kwok's adds ([the limits](#the-limits-of-the-cases)); the runs did not record who made each list.
The first `five` after the resize to 20,000 pods is left out of the same cells too: it read 30,089 events, 9,955 more than the other four, and 96.0 MB, with no list more, and what sent them is not known.
The `reader-100` column at 20,000 pods is of four launches: a person clicked into the bench window during the fifth ([WebKit's record of the page](#webkits-record-of-the-page)), 61 s before its sample of the core's CPU began, and that launch is left out.
It read 0.45 % and 0.32 % in the two CPU rows, the highest of the five; whether the click raised them is not known.

- **A reader's list stopped at 24 watches.**
  At both sizes and for each reader the app held 24 watches of pods on one connection, the budget a context had before its watch connections ([ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched)), and the other parts were still queued when the wait ended: 6, 76 and 276 of them.
  So the rows of a reader's case are those of 24 namespaces, and its footprint and events are what 24 parts cost, not what the reader's namespaces would.
- **In these runs, before a list's share, `five` read the cluster to show five namespaces.**
  Its one cluster-wide list sent 20,133 to 20,136 events at 20,000 pods and 50,135 to 50,138 at 50,000, for 835 and 2,500 rows, and its core footprint read 83 to 84 MB and 148 to 150 MB, against 43 to 45 MB and 54 to 58 MB for `reader-30`'s 24 namespaces with 2,118 and 5,060 rows.

### Watch connections and a list's share, before and after

`bench/harness.sh --pods N <kubeconfig>` from each side's checkout in turn, five counted runs a side ([decision](decisions/bench-comparisons.md)), on one kind 1.37 cluster with 60 kwok nodes that `bench/cluster.sh up` made on 2026-12-11 at 17:13 UTC and `twigo-bench fixture apply` brought to 5,000 and then 20,000 pods, on an Apple M4 Max (48 GB, macOS 27.2.1) with the screen unlocked.
The sides were release builds of three commits:

- **before**: 08a4b376, the head of #126, whose context held 24 watches of pods on one connection;
- **after**: b7b7f52d, the code #127 merged, which differs from its head a89a4cb8 in `docs/bench.md` and `TODO.md` alone: watches on connections of their own, sized to what the server allows ([ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched));
- **share**: b3443967, the code #128 merged, which differs from its head 97f51b2b in `docs/bench.md` alone: a list of several namespaces takes an upstream for each within its share of its context's watches.

`share` ran at 20,000 pods only, where the cases run, since its change shows only in them.
At 5,000 pods the runs went from 17:17 to 18:52 UTC on 2026-12-11.
At 20,000 they went from 18:53 to 20:52 UTC that day, stopped, and went on on 2026-12-12 from 17:42 to 19:36 UTC on the same cluster, after a `fixture apply` at 20,000 that changed nothing and one more run left out.

Left out: the first run after each of the three `fixture apply`, and the third run of `after` at 20,000 pods, during which the window server's log shows the built-in trackpad and keyboard in use at 20:44 UTC and from 20:50 to 20:52 UTC; a sixth run of `after` took its place.
Every run counted ended with its report, and its change window drew at full speed, its longest frame 23 to 54 ms, the page never visually idle.
The harness exited 1 in 8 of the 15 counted runs at 20,000 pods, each on a target it missed (below), and in none at 5,000; a run counts by its report and its frames.

Each cell is the range of a side's five counted runs.

| Metric                               | 5,000 before   | 5,000 after    | 20,000 before  | 20,000 after   | 20,000 share   |
| ------------------------------------ | -------------- | -------------- | -------------- | -------------- | -------------- |
| First paint after the space connects | 468–475 ms     | 421–475 ms     | 1,008–1,180 ms | 1,124–1,177 ms | 1,116–1,187 ms |
| Launch → first rows                  | 1,504–1,590 ms | 1,501–1,613 ms | 2,125–2,293 ms | 2,214–2,282 ms | 2,196–2,295 ms |
| Change → painted cell, p95           | 65.3–69.7 ms   | 65.0–67.4 ms   | 61.7–74.8 ms   | 61.6–72.3 ms   | 66.2–74.0 ms   |
| Scroll                               | 59.9–60.0 fps  | 59.9–60.0 fps  | 59.9–60.2 fps  | 59.3–60.0 fps  | 59.9–60.1 fps  |
| Sort, p95                            | 36–38 ms       | 37–43 ms       | 64–71 ms       | 66–71 ms       | 66–71 ms       |
| Key → painted: End, p50              | 72–74 ms       | 72–74 ms       | 72–74 ms       | 70–73 ms       | 72–75 ms       |
| Key → painted: Home, p50             | 66–73 ms       | 65–68 ms       | 63–68 ms       | 64–66 ms       | 64–66 ms       |
| Filter → painted, p50                | 29–34 ms       | 26–33 ms       | 39–46 ms       | 40–45 ms       | 41–46 ms       |
| Filter cleared → painted, p50        | 30–37 ms       | 32–36 ms       | 74–78 ms       | 73–76 ms       | 76–78 ms       |
| Core footprint                       | 57–68 MB       | 61–68 MB       | 119–149 MB     | 121–148 MB     | 118–150 MB     |
| Webview memory                       | 255–275 MB     | 268–271 MB     | 221–254 MB     | 222–255 MB     | 222–259 MB     |
| Total memory                         | 553–589 MB     | 568–592 MB     | 577–628 MB     | 579–648 MB     | 576–671 MB     |
| Visible CPU                          | 6.63–10.14 %   | 6.82–9.31 %    | 6.94–8.94 %    | 6.87–8.90 %    | 7.03–8.84 %    |
| Idle CPU                             | 0.81–1.21 %    | 0.99–1.21 %    | 0.98–1.25 %    | 1.01–1.03 %    | 0.97–1.29 %    |

No row differs between the sides at either size: every pair of ranges overlaps.

- **The core's footprint at 20,000 pods read two levels, by time, not by side.**
  It read 148 to 150 MB in the first four runs after the resize, two of `before` and one each of `after` and `share` (2026-12-11, 19:11 to 20:04 UTC), and 118 to 126 MB in the eleven after them.
  Those four missed the target of < 140 MB.
  What the core held more in the first hour after the resize was not looked into.
  The events that a resize leaves, which the API server keeps an hour, are one candidate: the home counts them, the harness samples the memory while its upstreams still linger, 21 to 29 s after the first rows in one run of 2026-12-22, and on the development host the list of 20,000 pods opened as the core started took 124 to 130 MB with them and 95 to 98 without them (three runs each of dc05da9b, kind 1.37, 2026-12-22).
  Yet [the runs of 2026-12-09](#results-on-the-fixture) began right after their resize too and read 117 to 119 MB.
- **Sort read slower than on 2026-12-09, on every side.**
  At 20,000 pods it read 64 to 71 ms, against 55 to 61 ms in [the runs above](#results-on-the-fixture), and missed the target of < 70 ms in five of the fifteen runs, two of `before`, one of `after` and two of `share`; at 5,000 it read 36 to 43 ms against 23 to 29 ms, under its target of < 50 ms.
  Whether the machine, the cluster or the commits between 7ddee85c and 08a4b376 moved the row was not measured.
- **A reader's list now finishes.**
  `before` held 24 watches of pods on one connection, as the runs above did, and 6, 76 and 276 parts were still queued at 120 s.
  `after` and `share` held 30, 100 and 300 watches at namespace scope over 2, 3 and 5 connections to the API server, and every part was ready within 0.8 s.
  The core's footprint grew with the rows it now holds.
- **`five` showed no change**, on any side: the home's cluster-wide upstream, which `five`'s list borrows ([the cases](#the-cases)), held its one watch at cluster scope.

The cases at 20,000 pods, each cell the range of five launches, the events' cells but for the launches whose snapshots show a list at cluster scope beyond the case's own ([the limits](#the-limits-of-the-cases)):

| `reader-30`                        | before                 | after       | share       |
| ---------------------------------- | ---------------------- | ----------- | ----------- |
| Rows                               | 2,118                  | 2,178       | 2,178       |
| All parts ready                    | no: 24 ready, 6 queued | 0.2–0.3 s   | 0.2–0.3 s   |
| Pod WATCHes held, namespace scope  | 24                     | 30          | 30          |
| Connections to the API server      | 1                      | 2           | 2           |
| First paint                        | 155–204 ms             | 197–247 ms  | 196–203 ms  |
| Core footprint                     | 44–46 MB               | 50–53 MB    | 50–52 MB    |
| Core CPU at rest, window on screen | 0.41–0.45 %            | 0.40–0.52 % | 0.40–0.45 % |
| Idle CPU, window hidden            | 0.33–0.35 %            | 0.32–0.34 % | 0.33–0.36 % |
| Pod events sent                    | 2,210, two launches    | 2,210–2,213 | 2,211–2,216 |
| Their bytes before compression     | 6.6 MB                 | 6.8 MB      | 6.8 MB      |

| `reader-100`                       | before                  | after       | share       |
| ---------------------------------- | ----------------------- | ----------- | ----------- |
| Rows                               | 4,310                   | 5,070       | 5,070       |
| All parts ready                    | no: 24 ready, 76 queued | 0.3–0.5 s   | 0.3–0.5 s   |
| Pod WATCHes held, namespace scope  | 24                      | 100         | 100         |
| Connections to the API server      | 1                       | 3           | 3           |
| First paint                        | 158–204 ms              | 200–252 ms  | 158–217 ms  |
| Core footprint                     | 54–56 MB                | 67–71 MB    | 68–70 MB    |
| Core CPU at rest, window on screen | 0.52–0.59 %             | 0.47–0.52 % | 0.47–0.52 % |
| Idle CPU, window hidden            | 0.44–0.51 %             | 0.39–0.51 % | 0.37–0.44 % |
| Pod events sent                    | 4,400–4,411             | 5,173–5,274 | 5,172–5,272 |
| Their bytes before compression     | 13.3 MB                 | 15.8 MB     | 15.8 MB     |

| `reader-300`                       | before                   | after                        | share         |
| ---------------------------------- | ------------------------ | ---------------------------- | ------------- |
| Rows                               | 11,507–11,508            | 15,030                       | 15,030        |
| All parts ready                    | no: 24 ready, 276 queued | 0.6–0.7 s                    | 0.6–0.8 s     |
| Pod WATCHes held, namespace scope  | 24                       | 300                          | 300           |
| Connections to the API server      | 1                        | 5                            | 5             |
| First paint                        | 200–263 ms               | 199–206 ms                   | 200–207 ms    |
| Core footprint                     | 82–86 MB                 | 132–139 MB                   | 130–144 MB    |
| Core CPU at rest, window on screen | 0.81–0.89 %              | 0.67–0.94 %                  | 0.66–0.73 %   |
| Idle CPU, window hidden            | 0.68–0.75 %              | 0.57–0.62 %                  | 0.59–0.86 %   |
| Pod events sent                    | 11,597–11,621            | 15,335–15,551, four launches | 15,362–15,626 |
| Their bytes before compression     | 35.3–35.4 MB             | 46.8–46.9 MB                 | 46.9–47.0 MB  |

| `five`                          | before        | after         | share         |
| ------------------------------- | ------------- | ------------- | ------------- |
| Rows                            | 835           | 835           | 835           |
| All parts ready                 | 0.8–0.9 s     | 0.8–0.9 s     | 0.8 s         |
| Pod WATCHes held, cluster scope | 1             | 1             | 1             |
| Connections to the API server   | 1             | 2             | 2             |
| First paint                     | 830–902 ms    | 825–884 ms    | 829–873 ms    |
| Core footprint                  | 83–115 MB     | 88–116 MB     | 88–116 MB     |
| Pod events sent                 | 20,135–20,140 | 20,134–20,138 | 20,134–20,137 |
| Their bytes before compression  | 61.4 MB       | 61.4 MB       | 61.4 MB       |

`before`'s `reader-30` read 22,341 to 22,351 events in three launches with a list at cluster scope beyond its own, and `after`'s `reader-300` 35,762 in one; neither case makes such a list ([the limits](#the-limits-of-the-cases)).
`five`'s footprint read 115 and 116 MB in one launch of each side, each among the first four runs after the resize, and 83 to 90 MB in the others.

## Results at 5k pods

These are runs before [the fixture](#the-fixture), on a cluster that `bench/pods.sh` scaled: the pods of one Deployment in one namespace.

`bench/harness.sh` without an argument, three times in turn on 2026-11-26, at 18:53, 19:03 and 19:13 UTC, on commit e18c118b with nothing uncommitted, each on a kind 1.37 cluster with kwok that it created and deleted, with the screen unlocked; all three exited 0.
The first run's report:

2026-11-26T18:56Z, Apple M4 Max, 48 GB, macOS 27.2.1, release build, e18c118b, kubectl v1.34.1
Churn on kwok: 100.0 changes/s over 5000 pods for 425 s, 0 errors, patch p95 3.7 ms

| Metric                                            | Value        | Target   | Status            | What it measured                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ------------------------------------------------- | ------------ | -------- | ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| First paint after the space connects              | 261 ms       | < 1 s    | pass              | the pod list opened in the bench's space → its first rows painted: what remains of the space's discovery, which starts as the space opens, and the list of 5032 pods                                                                                                                                                                                                                                                                                                                                                                                                   |
| Change → painted cell, p95                        | 65.6 ms      | < 150 ms | pass              | the churn's patch sent → the new Restarts count painted, for rows on screen over 60 s, joined by pod and count through Unix ms; p50 43.5 ms, max 68.4 ms, n = 77; 0 paints not in the churn's log; 63 offscreen, 0 superseded, 0 timed out                                                                                                                                                                                                                                                                                                                             |
| Scroll and sort: scroll                           | 60.0 fps     | 60 fps   | pass              | requestAnimationFrame over 5 s of programmatic scroll at 4000 px/s; frame p95 17.0 ms, display frame 17.0 ms; rows awaiting data in 0 of 300 frames                                                                                                                                                                                                                                                                                                                                                                                                                    |
| Scroll and sort: sort                             | p95 30.0 ms  | < 50 ms  | pass              | header click → resorted rows painted, Age↑ Age↓ Namespace↑ Namespace↓ Name↑ Name↓ Restarts↑ Restarts↓; p50 27.0 ms, max 30.0 ms, n = 8                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Core footprint with the pod list open             | 60 MB        | < 70 MB  | pass              | physical footprint of twigo (pid 63924) under churn with the list open, its row store, query view and batcher included, the median of 5 samples                                                                                                                                                                                                                                                                                                                                                                                                                        |
| Resident size                                     | 154 MB       | -        | shown, not judged | the same process's resident size, the median of 5 samples; it adds clean pages of the binary, the frameworks and mapped files, which macOS takes back when it wants, so it swings between runs (docs/bench.md)                                                                                                                                                                                                                                                                                                                                                         |
| Webview memory with the pod list open             | 266 MB       | < 300 MB | pass              | resident size of the WebKit processes the app is responsible for but the GPU process (Networking 15 MB, WebContent 251 MB), under churn, the median of 5 samples; 3 other WebKit processes left out                                                                                                                                                                                                                                                                                                                                                                    |
| Physical footprint                                | 251 MB       | -        | shown, not judged | the same processes' physical footprint (Networking 6 MB, WebContent 245 MB), the median of 5 samples; it leaves out pages WebKit reused and counts graphics that resident size does not, so it swings between runs (docs/bench.md)                                                                                                                                                                                                                                                                                                                                     |
| GPU process                                       | 264 MB       | -        | shown, not judged | physical footprint of the app's WebKit GPU process, the median of 5 samples; any page that repaints holds about 260 MB there, WebKit's pool of IOSurfaces, so it stays out of the budget (docs/bench.md)                                                                                                                                                                                                                                                                                                                                                               |
| Visible CPU, 100 changes/s, window on screen      | 8.38 %       | -        | shown, not judged | CPU time of the app and its 3 WebKit processes over 20 s, as a share of one core; sorted by Restarts descending, the rows the churn changes on screen, while the driver sleeps; it swings between runs, so nothing judges it (docs/bench.md)                                                                                                                                                                                                                                                                                                                           |
| Idle CPU, 100 changes/s, window hidden            | 1.00 %       | < 2 %    | pass              | CPU time of the app and its 3 WebKit processes over 30 s, as a share of one core; document hidden; hidden, the webview acknowledges no batch, so Rust coalesces the churn and sends nothing; the sample ended 9.2 s before the window was shown again                                                                                                                                                                                                                                                                                                                  |
| Core footprint, sessions open                     | 59 MB        | -        | shown, not judged | physical footprint of twigo under churn with the pod list and a shell in pod shell (asked in a dialog: "Open a shell in container shell of pod shell in bench-sessions on kind-twigo-bench?"), a port-forward of coredns-559f6c778d-8vtzh:8080 on localhost:8080 (read once: HTTP 200, 2 bytes), and a zsh terminal (proxy); taken after the window was hidden and shown again and after the four watch windows, once the terminal's watch was stopped with Ctrl-C and its shell was at the prompt; the median of 5 samples; -1 MB against the row with the list alone |
| Webview memory, sessions open                     | 278 MB       | -        | shown, not judged | resident size of the WebKit processes but the GPU process, the same samples; +12 MB against the row with the list alone                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| Visible CPU, sessions open, window on screen      | 3.86 %       | -        | shown, not judged | CPU time of the app and its 3 WebKit processes over 20 s, as a share of one core, with the window on screen, the terminal's watch stopped and its shell at the prompt, 100 changes/s; it swings between runs, so nothing judges it (docs/bench.md)                                                                                                                                                                                                                                                                                                                     |
| Idle CPU, sessions open, window hidden            | 0.90 %       | -        | shown, not judged | CPU time of the app and its 3 WebKit processes over 30 s, as a share of one core, of which the app process 0.67 %; document hidden; the terminal's watch stopped and its shell at the prompt                                                                                                                                                                                                                                                                                                                                                                           |
| Terminal watch through the policy proxy: core CPU | 9.96 %       | -        | shown, not judged | CPU time of the app process over 20 s, as a share of one core, while the terminal runs `kubectl get pods -A -w` through the policy proxy, window on screen; 2 windows: 13.55, 6.38 %; the terminal received 11.40, 11.39 KB/s over the sample                                                                                                                                                                                                                                                                                                                          |
| The same watch straight to the cluster            | 9.37 %       | -        | shown, not judged | the same, with the cluster's own kubeconfig named on the command line, in the same terminal; 2 windows: 12.60, 6.15 %; the terminal received 11.40, 11.34 KB/s over the sample                                                                                                                                                                                                                                                                                                                                                                                         |
| The policy proxy's share                          | +0.59 %      | -        | shown, not judged | the two rows above subtracted: what the proxy adds to the core, the terminal's output being the same; windows in the order proxy, direct, direct, proxy, so that a drift of the cluster or the page cancels; run to run it swings, so nothing judges it (docs/bench.md)                                                                                                                                                                                                                                                                                                |
| Gate, share of the core's CPU, steady phase       | about 0.01 % | -        | shown, not judged | an estimate, not a bound: the 241 requests that were not patches which the API server counted in 61 s, whoever sent them, and the 5 polls of the metrics API that it does not count, each at 2013 ns, the higher of the two figures of the dearest class in gate_cost (2013 ns with the caches evicted before the call, 299 ns in a hot loop; both layers, a guarded context, the UI), over the core's 4025 ms of CPU; the churn's patches are the only ones, and the app sends none (docs/bench.md)                                                                   |

The other two: first paint 261 and 258 ms, change → painted cell p95 65.9 and 65.0 ms, scroll 60.0 and 59.8 fps, sort p95 22 and 29 ms, core footprint 58 and 60 MB with resident size 153 and 149 MB, webview memory 259 and 227 MB with footprint 250 and 195 MB, GPU process 264 and 265 MB, visible CPU 4.65 and 5.32 %, idle CPU 0.89 and 1.27 %; with the sessions open, core footprint 62 and 55 MB, webview memory 259 MB in both, visible CPU 2.97 and 6.10 %, idle CPU 0.68 and 1.05 %, the proxy's share +1.71 and −0.66 %, and the gate's about 0.03 and 0.02 %.

The same app at 2ca95ffa, three runs at 08:49, 08:59 and 09:09 UTC that day, judged the core by resident size, and two of them exited 1 on it, at 153 and 151 MB, with footprints of 59 MB ([why the targets moved](#why-the-targets-moved)).

### At M1's close

`bench/harness.sh` without an argument, four times on 2026-11-07, at 18:08, 18:12, 18:16 and 18:20 UTC, on commit 48bffdd with nothing uncommitted, each on a fresh cluster: the first three exited 0 and the fourth exited 1, with core RSS at 153 MB.
They read first paint 292, 293, 242 and 295 ms, change → painted cell p95 66.4, 65.3, 63.7 and 65.5 ms, scroll 60.0 fps, sort p95 34, 38, 32 and 33 ms, core RSS 146, 147, 144 and 153 MB, webview memory 245, 249, 244 and 246 MB, footprint 262, 251, 194 and 196 MB, GPU process 263, 263, 264 and 264 MB, visible CPU 10.86, 12.11, 12.39 and 12.07 %, idle CPU 1.01, 1.37, 1.45 and 1.45 %.

On b5aa3f8, with kube 4.2 and the window on top of the desktop, three runs at 13:32, 13:35 and 13:39 UTC exited 0: first paint 292, 244 and 242 ms, change → painted cell p95 63.9, 62.4 and 62.1 ms, scroll 60.0, 60.1 and 60.0 fps, sort p95 33, 33 and 34 ms, core RSS 141, 144 and 142 MB, webview memory 246, 273 and 253 MB, footprint 220, 250 and 180 MB, GPU process 262, 263 and 262 MB, idle CPU 1.30, 1.69 and 1.31 %.

### Run to run

At M2's close, thirteen runs on 2026-11-26 of the code since the sort's, the grid's and the metrics poll's fixes, on fresh clusters and on a kept one: first paint 255 to 262 ms and twice 416 ms, sort p95 22 to 31 ms, core footprint 51 to 60 MB with resident size 142 to 154 MB, webview memory 224 to 270 MB, idle CPU 0.89 to 1.58 %, and in the seven runs that measured it the proxy's share −2.04 to +2.45 %.

At M1's close, ten runs on b5aa3f8's day before the visible window's work: those three, and seven on the code before the batcher's and the decoder's last fixes, at e795d43, four of those with a driver patch that does nothing unless a build variable asks.

- **Idle CPU:** 0.97 to 1.71 %.
  In the six runs whose split was kept, the app took 0.96 to 1.36 %, WebContent 0.10 to 0.42 % and the GPU process 0.05 to 0.16 %.
- **Sort p95:** 32 to 35 ms.
- **Webview memory:** nine runs between 246 and about 287 MB, one about 375 MB, with WebContent at 343 MiB and its footprint down to 167 MiB by the last sample; resident size is a high-water mark, so that is a higher peak, whose cause was not measured.
  The seven earlier runs kept WebContent's resident size only, so their sums add the 15 MB of the Networking process.
- **Footprint:** 180 to 404 MB, the 404 MB with 235 MiB resident; that state did not come back in the runs that recorded `footprint -p`, so what it held is not known.
- **Core RSS:** on kube 5, in the fifteen harness runs on fresh clusters of [the visible window's work](#the-visible-window), 140 to 147 MB and once 153 MB, against 141 to 144 MB in those three on kube 4.2; whether kube 5 moved it was not measured.
- The driver stopped one run in about forty with `no rows sorted by Restarts descending`, in a build whose clock of ages was switched off for a measurement; not investigated.

### What moved them

Each from runs of that day, before and after on the same machine.
M2's close, the last five rows, compares `4d348ea1` with the step's fixes: five harness runs of it on 2026-11-25 and three of e18c118b on 2026-11-26, on fresh clusters; and on 2026-11-26 three runs each of `--example metrics_memory` on one cluster with 5,000 pods, and two scroll profiles each on the mock.

| Change                                               | Row                                | Before        | After         |
| ---------------------------------------------------- | ---------------------------------- | ------------- | ------------- |
| The clock of ages stops while hidden                 | Idle CPU                           | 4.41, 4.44 %  | 1.33, 1.32 %  |
| The same                                             | WebContent, idle                   | 2.00, 2.14 %  | 0.12, 0.13 %  |
| `natural` compares without allocating                | The first apply of a sort, in Rust | 12.5–17.2 ms  | 7.4–11.0 ms   |
| A row mounts its actions only when they can be used  | Sort p95                           | 45–54 ms      | 32–35 ms      |
| The same                                             | WebContent's resident size         | 376–707 MiB   | 221–343 MiB   |
| The same, on the mock in Chromium, over the scroll   | JS allocated                       | 2,616 MB      | 368 MB        |
| A table's watch event reads in one pass, on a P-core | A line's decoding                  | 9.3 µs        | 2.75 µs       |
| A sort changes the view it has, its rows built once  | Sort p95                           | 44–52 ms      | 22–30 ms      |
| A grid row renders when its data or state changes    | Webview memory                     | 307–351 MB    | 227–266 MB    |
| The same, on the mock in Chromium                    | JS allocated per scroll frame      | 2.12–2.14 MB  | 1.16 MB       |
| A metrics poll parses without a list of every item   | A poll's allocations               | 7.23–7.38 MiB | 4.02–4.18 MiB |
| The three together                                   | Core footprint                     | 66–77 MB      | 58–60 MB      |

The batcher and the kubeconfig debouncer stopped waking without work: 6 and 7 active samples each in 79 and 86 before, 0 and 1 in 75 after, in 6 s of `sample` at 1 ms; the idle row is too noisy to show it.

A bisect over M2's merges, two harness runs of each on one kept cluster on the night of 2026-11-25, found where the misses came from.
The metrics step (#45) added about 12 ms to every sort and 15 MB to the core's resident size: each new view built its rows twice, in `apply` and again when `set_api` found the Metrics API served.
The Helm step (#76) added about 55 MB to the webview, as the grid rendered every row of its window on every scroll frame and the step gave each cell more to do.
No CI job runs the harness ([what is left](#what-is-left)), so the budgets missed through every merge from the one to the other before a run by hand saw them.

### Why the targets moved

Serhii decided on 2026-11-07, once the waste above was gone:

- **Idle CPU, 1 % to 2 %.**
  Ten runs of one code spread from 0.97 to 1.71 %, so 1 % judged noise.
  In 70 s of `sample` at 1 ms on three runs, 2,920 active samples of the hidden app before the decoder's fix: the HTTP/2 task 33 %, with `recvfrom` 13 %; the upstream task 42 %, with decoding 26 %; tokio parking 18 %; no function stands out.
  Each change is one watch event of 2,373 bytes at the median, 1,680 of them `managedFields`, and a Table comes as JSON or YAML only ([rest.go at v1.37.0](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/rest.go#L144-L150)).
  Going lower takes closing watches while hidden, a product decision, or reading the socket in bursts, which no HTTP/2 client we found ships.
- **Webview memory, from footprint to resident size**, for the reasons [below](#on-the-rust-path).

And on 2026-11-26, at M2's close, once the sort's double build, the grid's renders per scroll frame and the metrics poll's allocations were gone:

- **Core memory, from resident size under 150 MB to footprint under 70 MB.**
  Resident size reads 89 to 99 MB above the footprint in every run, clean pages of the binary, the frameworks and mapped files (`vmmap -summary`), which macOS takes back when it wants: in one run it fell from 140 to 115 MiB within two seconds while the footprint did not move.
  So one code read 142 to 153 MB in ten runs, on 2026-11-26, against the 150 MB the budget allowed; two commits of the same app code, on one cluster six hours apart, read 142 to 144 and 148 to 151 MB.
  Its footprint read 51 to 59 MB in those ten runs and 66 to 77 MB in seven runs of `4d348ea1`, before the fixes, on 2026-11-25 (`bench/harness.sh`, kind 1.37 clusters with kwok and 5,000 pods, fresh and kept).
  70 MB leaves about 11 MB above the highest of the ten and fails two of the seven: a regression the size of the metrics step's, 10 to 15 MB, shows on the code of the ten only in part.
  The webview keeps resident size for the opposite reason: its allocator leaves pages it reused off the footprint ([below](#on-the-rust-path)).

The app's share is not a regression of M1's later steps: 50d1f8f, before them, took 1.25 % in two runs that day, against 0.68 to 0.75 % on 2026-11-02 on macOS 27.0, on PR #21's code.
macOS 27.2 and the state of the machine were not told apart.

### The visible window

Measured on 2026-11-07 on an Apple M4 Max with macOS 27.2, as a share of one core, the app and its WebKit processes together, on a kind 1.37 cluster with kwok and 5,000 pods.

First with a driver patch, not committed, that opened the pod list and slept, on one cluster, the page a few seconds old, at 100 changes/s or with the churn stopped by SIGSTOP, in 20 s windows:

| Build                                  | By Name, 100 changes/s | No changes | Runs |
| -------------------------------------- | ---------------------- | ---------- | ---- |
| 673d868                                | 12.5–14.5 %            | 1.4–2.5 %  | 3    |
| 673d868 without the flash              | 5.6–6.2 %              | 1.5–2.2 %  | 2    |
| 067d5f4, the flash on the compositor   | 5.4–7.0 %              | 1.7–2.4 %  | 4    |
| 067d5f4 without the clock of ages      | 5.4–7.6 %              | 0.5–0.7 %  | 2    |
| 3237f23, also only an age on the clock | 6.6–7.3 %              | 0.7–1.4 %  | 4    |

Then with the harness, which samples this for 20 s after its driver has run for over two minutes, on a fresh cluster each, between 17:10 and 18:20 UTC, on this branch's commits up to 48bffdd; the old flash at 17:22, 17:39 and 17:59, reverted on top of them:

| Flash                                 | By Restarts, 100 changes/s                               | By Name, 100 changes/s |
| ------------------------------------- | -------------------------------------------------------- | ---------------------- |
| On the compositor                     | 5.8, 8.4, 9.2, 9.4, 10.9, 12.1, 12.1, 12.2, 12.4, 13.7 % | 4.6, 4.8 %             |
| 673d868's, on the same code otherwise | 18.4, 26.1 %                                             | 7.2 %                  |

- **The flash.**
  A `background-color` keyframe repaints the page on every frame of the second after a change, so one change a second kept the whole pipeline at the display's rate.
  By Name, in one run, by thread through `proc_pidinfo`: WebContent's main thread 6.6 %, the GPU process's 1.6 % and the app's 1.5 %.
  With `opacity` on a layer behind the text, which runs on the compositor, in one run of 3237f23: 2.1, 0.3 and 0.5 %.
  It looks the same: the tint within 1 of 255 per channel at six times of the animation, in Chromium and Playwright's WebKit, in both themes, with the pill's bottom edge one device pixel apart in WebKit; a capture of the bench window shows it in a real WKWebView.
- **The clock.**
  With no changes, the clock of ages was what woke the page: every list rendered its whole window each second for its Age column.
  Only the cells that count time hold the clock now, on one timer for the page: an Age draws every second, and a duration the server printed, as a Restarts cell's age, draws again only when its text or its tone changes ([decision](decisions/printed-durations.md)); what that costs in this window is in [`TODO.md`](../TODO.md).
- **By Restarts the numbers depend on the cluster.**
  Three runs of 673d868 on one cluster read 26.4, 23.9 and 20.4 % over ten minutes, falling as it aged, which fits fewer rows changing places once the top counts are high; not proven.
  So the first table leaves that order out: its builds ran on a cluster of different ages.
- **Why nothing judges the row.**
  No limit tells the two rows of the second table apart with room for their noise, by Restarts or by Name, so the report shows the number.
  A test holds each cause instead, in CI, where the bench does not run: `theme.test.ts` that the flash animates only opacity, `seconds passing render the ages and not the grid` and `a restart's age and the end of its warning come in its cell, not in the grid` that the list leaves the clock alone.
- **What is left.**
  By Name, in that run of 3237f23: the app's tokio workers 1.6 %, as hidden, WebContent's main thread 2.1 % and its JIT 0.7 %.
  `sample` counted JavaScript in 36 of that thread's 66 active samples by Name and 50 of 116 by Restarts, so a row memo in `DataGrid` could take at most about half of it; not tried.
- **`sample` undercounts.**
  It found WebContent's main thread active in 2.1 % of its samples where `proc_pidinfo` read 6.6 %, so its counts only split a thread's work.
- **The first measurement.**
  On e795d43, one run each, the window on top of a desktop in use, it read 21.7 and 3.9 %, and 8.0 and 9.9 % with no changes as the flash and the clock were switched off.
  The table's runs do not repeat that rise; the desktop in use is the likely cause, not proven.

### The first runs on the Rust path

On 2026-11-02, on macOS 27.0, on PR #21's code, the same harness gave first paint 231 and 331 ms, change → painted cell p95 62.6 and 59.1 ms, sort p95 34 ms, core RSS 136 and 137 MB, webview footprint 175 and 388 MB, and idle CPU 1.47 and 1.38 %.

Earlier runs that day, before the review's fixes, at 17:49 and 17:57 UTC on 967df1f with uncommitted changes, also missed sort (p95 71 and 59 ms) and webview footprint (400 and 435 MB); whether the batcher's holding its first batch for the first window is why sort passed since was not measured.
The 17:49 run sorted by Name descending last, which put the cluster's own pods on screen, so no change the churn made was there to be painted and the change row had no samples.
A run between them hung: the bench app had kept the first run's pod list open in its state, so the list subscribed before the driver opened it and the driver waited for a subscription that never came; the harness now deletes the bench app's state before each run, and the driver's waits time out with what they waited for.

## Results at 5k pods on the mock

The webview on the mock backend, before M1 step 7: `bench/harness.sh` without a kubeconfig, with the screen unlocked, on 2026-11-01 at 12:25 UTC.
The report then judged nothing measured on the mock, and showed the webview halves of first paint and change → painted cell apart:

2026-11-01T12:25Z, Apple M4 Max, 48 GB, macOS 27.0, release build, 47623ef, with uncommitted changes
Churn on kwok: 100.0 changes/s over 5000 pods for 118 s, 0 errors, patch p95 3.6 ms

| Metric                                 | Value       | Target   | Status                            | What it measured                                                                                                                                                                                                                                                                                                            |
| -------------------------------------- | ----------- | -------- | --------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| First paint after the space connects   | -           | < 1 s    | not measurable before M1          | needs the Rust list path: watch hub, row store, query view and batcher (M1)                                                                                                                                                                                                                                                 |
| ↳ webview half                         | 19.0 ms     | -        | mock half, not judged             | first batch with rows received → rows painted; 5000 rows from the mock backend, in the webview                                                                                                                                                                                                                              |
| Change → painted cell, p95             | -           | < 150 ms | not measurable before M1          | needs the cluster's changes to reach the webview through Rust (M1)                                                                                                                                                                                                                                                          |
| ↳ webview half                         | 12.0 ms     | -        | mock half, not judged             | batch received → changed cell painted, on screen; p50 7.0 ms, max 13.0 ms, n = 41; 64 offscreen, 0 superseded, 0 timed out; 100 changes/s for 60 s; 5000 rows from the mock backend, in the webview                                                                                                                         |
| Scroll and sort: scroll                | 59.9 fps    | 60 fps   | on the mock, not judged before M1 | requestAnimationFrame over 5 s of programmatic scroll at 4000 px/s; frame p95 18.0 ms, display frame 17.0 ms; rows awaiting data in 0 of 300 frames; 5000 rows from the mock backend, in the webview, which serves each window from JS and reruns the query over every pod on each churn tick, on the webview's main thread |
| Scroll and sort: sort                  | p95 21.0 ms | < 50 ms  | on the mock, not judged before M1 | header click → resorted rows painted, Status↑ Status↓ Age↑ Age↓ Restarts↑ Restarts↓ Namespace↑ Namespace↓ Name↑ Name↓; p50 17.0 ms, max 21.0 ms, n = 10; 5000 rows from the mock backend, in the webview, which sorts every pod in JS on the webview's main thread, unlike Rust's incremental index                         |
| Core RSS with the pod list open        | 117 MB      | < 150 MB | on the mock, not judged before M1 | resident size of twigo (pid 8456) under churn, the median of 5 samples; M0's core holds no watch cache yet, and the list lives in the webview's mock                                                                                                                                                                        |
| Webview memory with the pod list open  | 687 MB      | < 300 MB | on the mock, not judged before M1 | physical footprint of the WebKit processes the app is responsible for (Networking 6 MB, WebContent 418 MB, GPU 262 MB), under churn, the median of 5 samples; their RSS adds up to 526 MB; 1 other WebKit processes left out; the webview holds the mock's 5000 pods, which Rust holds from M1                              |
| Idle CPU, 100 changes/s, window hidden | 0.86 %      | < 1 %    | on the mock, not judged before M1 | CPU time of the app and its 3 WebKit processes over 30 s, as a share of one core; document hidden; hidden, the webview stops acknowledging batches, so this counts the mock's 100 changes/s timer in the webview, and the cluster's churn reaches nothing before M1                                                         |

The five memory samples of the webview ran from 676 to 696 MB.
The first run, at 11:35 UTC, took one sample: 640 MB, WebContent 368 MB and GPU 265 MB.

"With uncommitted changes" was the five memory samples of the commit that adds this run, and a local edit to `apps/desktop/src/main.tsx`, the app's own entry, which the bench build does not load.
Nothing in the table is judged: every value comes from the mock in the webview, so it bounds only the webview's share of each target.
Webview memory is over the whole budget of 3.8 with the mock's 5000 pods in it; [where it goes](#where-the-webviews-memory-goes) is measured below.

A run before the first one failed 55 s into the measurements: Terminal came to the front and covered the bench window, whose document then turned `hidden`.
The bench window then stayed above other windows; since 2026-11-07 [a covered window paints](#the-window).

Earlier the same day the screen was locked while this step ran, so nothing painted.
What ran then: `bench/harness.sh <kubeconfig>` against the churn cluster, and `bench/harness.sh` without a kubeconfig under macOS's bash 3.2, up to the visibility failure and through the clean-up; and the driver end to end in headless Chrome with a stand-in for Tauri's IPC, whose Chromium timings are not results.

## Where the webview's memory goes

The first run's 640 MB was over the 300 MB budget, so on 2026-11-01 the webview was measured in nine states, on the machine above with WebKit 22625.1.29.
Each state was a temporary edit of `apps/desktop/bench/main.tsx`, not committed, in the release bench build.
The window stayed visible and on top, and 10 s after the page settled `twigo-bench sample` read the footprint five times, 2 s apart.
The values are medians in MB; Networking was 6–7 MB in every state.

| State                                                      | WebContent | GPU |
| ---------------------------------------------------------- | ---------- | --- |
| Blank page                                                 | 41         | 11  |
| Blank page with one number updated 10 times a second       | 59         | 256 |
| Workbench without an editor                                | 55         | 15  |
| Pod list, 5000 pods, no churn                              | 101        | 16  |
| Pod list, 10 changes/s                                     | 235        | 260 |
| Pod list, 100 changes/s                                    | 325        | 325 |
| Pod list, 100 changes/s, after 5 s of scroll               | 359        | 262 |
| Pod list, 100 changes/s, grid `display: none`              | 93         | 261 |
| Pod list, 100 changes/s, the whole `#root` `display: none` | 104        | 15  |

- **GPU.**
  Any page that repaints, even one number on a blank page, takes about 260 MB, and a page that does not repaint stays at 11–16 MB.
  Hiding the grid, the tab strip, the editor content or the status bar left it at 260–320 MB.
  So it is not the list's layers: it matches WebKit's pool of IOSurfaces, whose cap on the Mac is 256 MB (`defaultMaximumBytesCached` in `Source/WebCore/platform/graphics/cg/IOSurfacePool.h` on WebKit's main branch, read the same day, not the shipped release's source).
  That header says pooled surfaces are marked volatile, but `footprint` counted 227–286 MB of the GPU process as dirty graphics memory; whether macOS reclaims it under memory pressure was not checked.
- **WebContent.**
  The list of 5000 mock pods adds 46 MB over the workbench at rest.
  The mock's churn adds 130–220 MB more, much of it WebKit Malloc that `footprint` shows as reclaimable.
  The mock reran the query over every pod on each change in JS, which looked like the cause, but on the Rust path, where the webview gets only patches, it was the [scroll](#on-the-rust-path).
- **Not a cache.**
  `vmmap -summary` of the GPU process, with the pod list under churn, showed its 227 MB of owned graphics memory dirty, with 0 K volatile: the kernel cannot drop it, so it is the system's real cost, not a cache.
  `memory_pressure -S`, which would have simulated the system's pressure notification, needs root and changed nothing.
- **The budget.**
  3.8's 300 MB counted every WebKit process, so the GPU pool alone took most of it on any live page.
  From 2026-11-01 the budget counts the WebKit processes but the GPU process, and the report shows the GPU process on a row of its own, never judged: re-reported with that split, the 12:25 run's webview memory is 425 MB, and its GPU process 262 MB.

### On the Rust path

Measured on 2026-11-07 with WebKit 22625.2.8.11.9, on the commits before a row's actions mounted lazily, in one run each of the driver cut down, WebContent only, in MiB: footprint and resident size from `twigo-bench sample` every second, every fourth kept, allocated from the `WebKit Malloc` zone in `vmmap -summary`, about 20 s into the steady phase and 37 s after hiding.

| Driver                 | Highest footprint | Resident | Allocated, steady | Allocated, hidden |
| ---------------------- | ----------------- | -------- | ----------------- | ----------------- |
| Open, churn only, 60 s | 189               | 213      | 125               | 66                |
| Eight sorts            | 338               | 360      | 97                | 81                |
| Scroll, 5 s            | 607               | 457      | 340               | 101               |
| Scroll and sorts       | 584               | 468      | 104               | 99                |

- **What holds it.**
  Churn does not: the scroll does, with footprint up by 300 to 440 MiB in its first 2 s.
  `heap` after the scroll: 18,011 blocks of 16 KB, 281 MiB of the zone's 340 MiB, are JavaScriptCore's heap; 2,963 of them, 46 MiB, 37 s after hiding.
  Everything native is small, such as `WebCore::RenderBlockFlow` at 126 KB.
- **What allocated it.**
  `HeapProfiler.startSampling` in headless Chromium, on the mock's 5,000 pods, counting collected objects: 8.7 MB a frame in the scroll, in Radix's Tooltip, Slot and Presence and in Lucide's icons, as every row of the window mounted a menu and one Tooltip per inline action on every frame.
  A row now mounts them only when they can be reached: 1.2 MB a frame, and WebContent's zone holds 75 to 143 MiB in the steady phase.
- **Why it stays.**
  On 16 GB or more, JavaScriptCore lets the heap grow by `3e^(-2x)+1`, about 4× for a small heap ([Heap.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/JavaScriptCore/heap/Heap.cpp#L180-L197), [OptionsList.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/JavaScriptCore/runtime/OptionsList.h#L223-L224)).
  That fits what was measured, not proven: 340 MiB stayed allocated for 60 s after the scroll under slow churn, and 101 MiB remained after hiding.
- **Why footprint misleads.**
  libpas marks freed pages with `MADV_FREE_REUSABLE` and never calls `MADV_FREE_REUSE` ([pas_page_malloc.c](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/bmalloc/libpas/src/libpas/pas_page_malloc.c#L458-L505)), which should leave pages written again off the ledger; the kernel of macOS 27.2 is not published, so that step is not verified.
  What was measured: one run read a footprint of 207 MiB with 327 MiB allocated in the zone, while dirty plus reclaimable stays constant within a process as the split moves, 578+91 MiB in the steady phase and 133+539 MiB after hiding.
  It also counts graphics that resident size does not: 36 to 71 MiB dirty of `Owned physical footprint (unmapped) (graphics)`.
- **From 2026-11-07 the budget judges resident size**, and the report shows footprint on a row of its own, never judged.
  Resident size is the high-water mark of what the page touched, so it follows the allocations above, and it does not depend on when the allocator last returned pages.

## What is left

- **The cases at 50,000 pods past 24 watches**, and a target for any case: [before and after](#watch-connections-and-a-lists-share-before-and-after) ran the readers at 20,000 pods only, and nothing judges a case.
- **Sort and the core's footprint at 20,000 pods against their targets.**
  In [before and after](#watch-connections-and-a-lists-share-before-and-after) both missed their targets in runs of every side, sort read slower than when the targets were set, and the footprint read 148 to 150 MB in the first hour after the resize against 118 to 126 MB after it; neither cause was looked into, and the targets stay as set.
- **The cases on 1.33 to 1.36**, where the app pages its lists: no case has run there ([the limits](#the-limits-of-the-cases)).
- **The replays of other clients' failures** that [ARCHITECTURE 3.8](ARCHITECTURE.md#38-performance-budgets-and-the-benchmark) lists, a ConfigMap with 2,000 keys and packet loss on the one HTTP/2 connection: neither is built.
- **What the runs on the fixture left open and what the bench does not measure**, 200,000 pods, a WAN, a Linux desktop, a slower machine and a 120 Hz display: each with its reason in [TODO](../TODO.md).
- **CI, with the release work.**
  The harness needs a logged-in, unlocked GUI session; whether GitHub's macOS runners give one is not verified.
  Linux needs the sampler's WebKitGTK branch and a display, as `bench/ipc/linux.sh` gets from Xvfb in Docker, whose numbers say nothing about a Linux desktop.
  A workflow would build once, run the harness per pod count, fail when it fails, and keep `report.json` as an artifact.
