# Review states: recipes for what a plain cluster does not show

Design reviews and UI checkpoints run in the browser mode on the real core against kind, with kwok for 5,000 pods ([decision](decisions/dev-host.md), [ARCHITECTURE 4.9](ARCHITECTURE.md#49-design-language-d8)).
A state the base cluster does not show is reached by one of the recipes below, never by a recorded or scripted page.

Each recipe was run on 2026-12-03 and 2026-12-04 on kind 1.37.0 as `bench/cluster.sh` makes it (kwok 0.8.0, metrics-server 0.9.1), with the page in Google Chrome 158 headless, driven by Playwright 1.65.2 (`channel: "chrome"`), and the state seen as the recipe says.
A recipe that was not run says so in place, and [the last section](#states-no-recipe-reaches) lists the states none reaches.

## The base

```sh
export TWIGO_BENCH_DIR=$(mktemp -d)
name=review
kubeconfig=$(bench/cluster.sh up $name 1.37 | tail -1)
bench/pods.sh $kubeconfig 5000
kubectl --kubeconfig $kubeconfig apply -f apps/desktop/smoke/fixtures.yaml
```

The fixtures are the smoke's: in `twigo-smoke` a Deployment `ticker` whose container has a shell, a Pod `web` whose container (CoreDNS) has none, a Service `web` and two ConfigMaps, `settings` and `corefile`.
The 5,000 pods are the Deployment `bench` in the namespace `bench`; with the cluster's own and the fixtures' the list counted 5,033 on the fresh cluster of 2026-12-03, and 5,034 once metrics-server ran two pods during a redeploy.

The host serves one kubeconfig, and a recipe changes a copy of it, so that `$kubeconfig` stays the cluster's admin:

```sh
k() { kubectl --kubeconfig "$kubeconfig" "$@"; }
export TWIGO_KUBECONFIG=$TWIGO_BENCH_DIR/work.kubeconfig
cp $kubeconfig $TWIGO_KUBECONFIG
w() { kubectl --kubeconfig "$TWIGO_KUBECONFIG" "$@"; }
base=kind-twigo-$name
server=$(w config view --raw -o jsonpath="{.clusters[?(@.name=='$base')].cluster.server}")
k create namespace review-rbac
pnpm --filter @twigo/desktop browser
```

The last command prints the page's URL: open it in Chrome, or drive it with Playwright as `apps/desktop/smoke/app.ts` does.
The commands that follow run in another shell with the same variables.
`review-rbac` is where the recipes make the service accounts they need.

- **The host watches its kubeconfig.**
  A context added to or removed from the copy appears in the page's "Open a space" list at once, with no restart.
- **A run keeps the page's state.**
  The open spaces, tabs and answers stay until the command stops, so a recipe that must start from the first start stops it and runs it again.
  A fresh run opens the first context in alphabetical order, not the kubeconfig's current one: open the one a recipe names from "Open a space".
- **Every run is a first start for the credential plugins.**
  The trust file lives in the run's directory, which the host removes at its end.
- **Vite reloads the page once** when it first optimizes a dependency of the editor or the terminal (`optimized dependencies changed. reloading`, 2026-12-03, a cold `node_modules/.vite`).
  A terminal opened before the reload ends with the old page; open it again.
- **Both themes** are the OS's setting in Chrome and `colorScheme` in Playwright.
- **Undo** is the last line of a recipe.
  The cluster is left as the base once it has run.

When the reviews are done: stop the command (SIGTERM to its pid, which removes the host's directory) and run `bench/cluster.sh down $name`.

## Lists

### 5,000 pods

Open a space on `$base`, then quick access (`⌘P`) with `:pods`.
The home shows Pods 5,034 (2026-12-04) and the status bar `5,034 pods`; CPU and Memory carry the usage that `bench/pods.sh` gives each pod through kwok's annotations, which metrics-server reads.
`:pods bench` narrows it to the Deployment's 5,000: the namespace chip `bench`, the header `All 5,000 · Failing 0 · Pending 0 · Healthy 5,000`, the status bar `5,000 pods`.

### A list still loading

A relay that lets the API server's answers through at 100 KB/s holds the first list of 5,034 pods open for about 8 s.

```sh
cat > $TWIGO_BENCH_DIR/slow.mjs <<'EOF'
import net from "node:net";
const [listen, target, rate] = process.argv.slice(2).map(Number);
net.createServer((client) => {
  const server = net.connect(target, "127.0.0.1");
  client.pipe(server);
  const queue = [];
  server.on("data", (chunk) => queue.push(chunk));
  const timer = setInterval(() => {
    let budget = rate / 10;
    while (queue.length > 0 && budget > 0) {
      const chunk = queue.shift();
      if (chunk.length > budget) queue.unshift(chunk.subarray(budget));
      client.write(chunk.subarray(0, budget));
      budget -= chunk.length;
    }
  }, 100);
  const end = () => { clearInterval(timer); client.destroy(); server.destroy(); };
  client.on("error", end).on("close", end);
  server.on("error", end).on("close", end);
}).listen(listen, "127.0.0.1");
EOF
node $TWIGO_BENCH_DIR/slow.mjs 17001 ${server##*:} 100000 & relay=$!
w config view --raw -o jsonpath="{.clusters[?(@.name=='$base')].cluster.certificate-authority-data}" | base64 -d > $TWIGO_BENCH_DIR/ca.pem
w config set-cluster slow --server=https://127.0.0.1:17001 --certificate-authority=$TWIGO_BENCH_DIR/ca.pem --embed-certs=true
w config set-context kind-slow --cluster=slow --user=$base
```

Open a space on `kind-slow` and `:pods`, as a new run: a space whose list was loaded before does not load again.
The status bar says `Connecting…`, then `Loading · 1,078` at 1 s and `Loading · 3,650` at 5 s, with skeleton rows in the list, and the rows and `5,034 pods` at 8 s (polled every second, 2026-12-04).
Undo: `kill $relay; w config delete-context kind-slow; w config delete-cluster slow`.

### A list connecting: `Connecting · unreachable`, `Connecting · timed out`

Pause the control plane before a kind is listed for the first time.

```sh
docker pause twigo-$name-control-plane
```

Open `:services` (any kind the page has not listed).
The status bar says `Connecting…`, then `Connecting · unreachable` at 45 s and `Connecting · timed out` at 90 s (polled every 3 s, 2026-12-04).
The list shows the same line over no rows.
Undo: `docker unpause twigo-$name-control-plane`.

## Refused and unreachable

Each recipe adds a context to the copy and opens its space.
The home shows the failure on each count and the explorer once.
On all but `forbidden`, quick access shows the failure instead of the kinds, since discovery fails, so the home is where to look.

| State                                              | Home and list say                                                                                                                                       |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `forbidden`                                        | `You may not watch pods.` with `server.forbidden`; a pod list: `Access denied · You may not list pods in every namespace at once.`, `Choose namespaces` |
| `unauthorized`                                     | `Unauthorized` with `server.unauthorized`, on the explorer and each count                                                                               |
| a wrong CA                                         | `The cluster's certificate cannot be verified: UnknownIssuer` with `connect.certificate`                                                                |
| an unreachable server                              | `The cluster refused the connection: Connection refused (os error 61)` with `connect.refused`                                                           |
| a kubeconfig that cannot be read or parsed (below) | `The kubeconfig file could not be read`, the file and why, `kubeconfig.unreadable` or `kubeconfig.unparsable`                                           |

### Forbidden

A service account that is bound to nothing: it authenticates and may do nothing.

```sh
k -n review-rbac create serviceaccount nobody
w config set-credentials nobody --token=$(k -n review-rbac create token nobody --duration 8h)
w config set-context kind-forbidden --cluster=$base --user=nobody
```

Undo: `w config delete-context kind-forbidden`.

### Unauthorized

```sh
w config set-credentials unauthorized --token=not-a-token
w config set-context kind-unauthorized --cluster=$base --user=unauthorized
```

Undo: `w config delete-context kind-unauthorized`.

### A wrong CA

```sh
openssl req -x509 -newkey rsa:2048 -nodes -keyout /dev/null -out $TWIGO_BENCH_DIR/other-ca.pem -days 2 -subj "/CN=not-the-cluster-ca"
w config set-cluster wrong-ca --server=$server --certificate-authority=$TWIGO_BENCH_DIR/other-ca.pem --embed-certs=true
w config set-context kind-wrong-ca --cluster=wrong-ca --user=$base
```

Undo: `w config delete-context kind-wrong-ca; w config delete-cluster wrong-ca`.

### An unreachable server

```sh
w config set-cluster unreachable --server=https://127.0.0.1:1 --insecure-skip-tls-verify=true
w config set-context kind-unreachable --cluster=unreachable --user=$base
```

Undo: `w config delete-context kind-unreachable; w config delete-cluster unreachable`.

### A kubeconfig that cannot be read

The host serves one file, so every context goes, and the page says so while it runs: no reload, no restart.

```sh
cp $TWIGO_KUBECONFIG $TWIGO_KUBECONFIG.good
chmod 000 $TWIGO_KUBECONFIG
```

The page shows `The kubeconfig file could not be read` with the file's path, `The file cannot be read: permission denied` and `kubeconfig.unreadable`, and a notification with the same.
`echo '{{{' > $TWIGO_KUBECONFIG` instead gives `The file cannot be parsed at line 1, column 3` and `kubeconfig.unparsable`.
Undo: `chmod 600 $TWIGO_KUBECONFIG; cp $TWIGO_KUBECONFIG.good $TWIGO_KUBECONFIG; rm $TWIGO_KUBECONFIG.good`.

## Stale and reconnecting

Open `:pods` on `$base` and pause the control plane.
The API server stops answering without closing its connections, so nothing breaks at once.

```sh
docker pause twigo-$name-control-plane
```

By 45 s the status bar says `No updates · reconnecting · connection lost` (polled every 3 s, so the first moment is not measured), the 5,033 rows stay (the cluster of 2026-12-03), and CPU and Memory turn to dashes with an info mark in their headers.
By 90 s the cause is `timed out`.
Undo: `docker unpause twigo-$name-control-plane`; the label and the dashes are gone 3 s later.
`docker stop` instead of `pause`, which refuses the connection at once, was not run.

## Credential plugins

A plugin is a script that prints an `ExecCredential`.
This one hands out the token of a cluster-admin service account and behaves as its first argument says.

```sh
plugins=$(mktemp -d)
k -n review-rbac create serviceaccount admin
k create clusterrolebinding review-admin --clusterrole=cluster-admin --serviceaccount=review-rbac:admin
k -n review-rbac create token admin --duration 8h > $plugins/token
cat > $plugins/plugin.sh <<'EOF'
#!/bin/sh
emit() {
  printf '{"apiVersion":"client.authentication.k8s.io/v1","kind":"ExecCredential","status":{"token":"%s","expirationTimestamp":"%s"}}\n' \
    "$(cat "$(dirname "$0")/token")" "$(date -u -v+2H +%Y-%m-%dT%H:%M:%SZ)"
}
case $1 in
  ok) emit ;;
  devicecode)
    echo "To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code ABCD1234 to authenticate." >&2
    sleep 600; emit ;;
  browser)
    echo "Opening http://localhost:8000 in your default browser." >&2
    sleep 600; emit ;;
  failed)
    echo "error: could not get a token: your session has expired, run aws sso login" >&2
    exit 1 ;;
esac
EOF
chmod +x $plugins/plugin.sh
for mode in ok devicecode browser failed; do
  w config set-credentials plugin-$mode --exec-api-version=client.authentication.k8s.io/v1 --exec-command=$plugins/plugin.sh --exec-arg=$mode --exec-interactive-mode=Never
  w config set-context kind-plugin-$mode --cluster=$base --user=plugin-$mode
done
```

`date -u -v+2H` is BSD's, which is what this Mac has; the GNU form was not run.
Keep the script out of the directory of the kubeconfig: `kubectl config set-credentials` writes a command that lies there as a bare name (`plugin.sh`, 2026-12-04), which the host then spawns through `PATH` and does not find (`exec: executable plugin.sh not found`, `credentials.plugin-missing`; not run).
Never click the link in the sign-in panel: the host opens it with the OS.

Stop the run and start it again, so that it is a first start.

- **Asked for review.**
  The page opens on `Trust the credential programs in your kubeconfig?`: each program with the contexts that use it, and `Ask me later` and `Trust all`.
- **Untrusted.**
  `Ask me later`, then open the space of `kind-plugin-ok`: `Run this command for kind-plugin-ok?` with `Not now` and `Trust and connect`, and the home saying `credentials.untrusted`.
- **Device code.**
  `Trust all`, then open `kind-plugin-devicecode`.
  The sign-in panel opens above the status bar: `Sign in to kind-plugin-devicecode`, `Enter this code on the sign-in page: ABCD1234`, the link `https://microsoft.com/devicelogin`, `Show output`, the elapsed time and `Cancel`; the status bar says `Signing in…`.
- **Browser.**
  `kind-plugin-browser`: `If no browser opened, open this link:` and `http://localhost:8000`, the same status.
  A plugin that prints nothing shows `Finish signing in in your browser.`; that form was not run.
- **Failed.**
  `kind-plugin-failed`: the status bar says `Sign-in failed` and the home `sign in again: exec: executable … failed with exit code 1` with `credentials.plugin-failed`, on the explorer and each count.
  The panel does not open by itself: click `Sign-in failed` in the status bar.
  It says `Could not sign in to kind-plugin-failed`, the same error, `Run aws sso login in a terminal, then try again.`, the plugin's output, `Close` and `Try again`.

Undo: `for mode in ok devicecode browser failed; do w config delete-context kind-plugin-$mode; w config delete-user plugin-$mode; done`, stop the run (it ends a plugin still waiting), `rm -r $plugins`, `k delete clusterrolebinding review-admin`.

## Modes

The mode of a context comes from its kubeconfig and the person's choices ([ARCHITECTURE 6.4](ARCHITECTURE.md#64-read-only-enforcement-twigo-policy)); the admin's policy file is [out of reach](#states-no-recipe-reaches).
A kubeconfig marks a context with a `twigo` extension, which `kubectl config` cannot write, so this helper writes it:

```sh
mark() {
  w config view --raw -o json | python3 -c '
import json, sys
config = json.load(sys.stdin)
name, extension, base, path = sys.argv[1:]
config["contexts"] = [c for c in config["contexts"] if c["name"] != "kind-" + name]
config["contexts"].append({"name": "kind-" + name, "context": {"cluster": base, "user": base,
    "extensions": [{"name": "twigo", "extension": json.loads(extension)}]}})
json.dump(config, open(path, "w"))' "$1" "$2" $base $TWIGO_KUBECONFIG
}
mark staging '{"environment":"Staging"}'
mark prod '{"environment":"Production"}'
mark ro '{"readOnly":true}'
```

Open each space and the chip beside the context's name.
The write below is a Scale of the Deployment `ticker`: `:deploy twigo-smoke`, its row, "Open in an editor", Scale, and `2`.

| Context           | Chip                     | A write                                                                                                                                                                                                                     |
| ----------------- | ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `$base`, unmarked | `Not marked`             | `What is kind-twigo-review?` with Production, Staging, Development and Local: its first write or exec asks what the context is                                                                                              |
| `kind-staging`    | `Staging · guarded`      | `Scale deployment ticker in twigo-smoke to 2 on kind-staging?`, the `kubectl` it runs, and `Type kind-staging to confirm`                                                                                                   |
| `kind-prod`       | `Production · read-only` | a toast: `kind-prod is read-only as Production by default, so Twigo did not send patch deployments/ticker/scale in twigo-smoke`, `policy.blocked` and `Unlock for 15 minutes`                                               |
| `kind-ro`         | `Read-only`              | `kind-ro is read-only by its kubeconfig, so Twigo did not send patch deployments/ticker/scale in twigo-smoke`, `policy.blocked` and `Unlock for 15 minutes`; its popover says `twigo.readOnly in its kubeconfig sets this.` |

The chip's popover has Mode, Type and, on a locked context, `Unlock for 15 minutes`.
A person's choice there goes to `protection.json` in the run's directory (`"environments": {"kind-twigo-review": "development"}` after the answer in [Shells](#shells), 2026-12-04) and lasts until the run ends.
The Scale on `kind-staging` is not confirmed in the recipe, so nothing changes in the cluster.
Choosing Read-write in the popover of `kind-ro` asks `Make kind-ro read-write?`, says `It sets aside the read-only its kubeconfig sets.`, and wants `Type kind-ro to confirm` before `Make read-write` (`Cancel` or `Esc` leaves the chip `Read-only`, 2026-12-04): the friction of setting a lock aside.
Undo: `for c in staging prod ro; do w config delete-context kind-$c; done`.

## An approval from a terminal

A terminal of a context that is not read-write gets a kubeconfig that goes through the policy proxy, so a write of its `kubectl` asks the window.
Open the space of `kind-staging` (from [Modes](#modes)), press ``⌃` `` for a terminal and type:

```sh
kubectl create namespace review-approval
```

The page raises `Allow Terminal 1 to create namespaces/review-approval on kind-staging?` over the whole window, with the client's own words (`kubectl create namespace`), the object against the result of a dry run in a diff, and `Deny`, `Allow once` and `Allow for 15 minutes`.
On `$base`, which nobody marked, the same command raises `What is kind-twigo-review?` with the four types and `Deny`.
Answer `Deny` and nothing is written: `k get namespace review-approval` is `NotFound`.
`Allow once` and `Allow for 15 minutes` were not run; after either, `k delete namespace review-approval` undoes the write.

## Apply

Open the ConfigMap `settings` (`:cm twigo-smoke`, its row, "Open in an editor", the YAML tab).
Monaco draws only the lines in view, so a field far down is reached by scrolling the editor.

- **A dry-run diff.**
  Add a key under `data` (`extra: edited`) and press `Apply…` (`⌘S`): the tab `Apply · settings` shows the live object against the result of the dry run on the context.
  Playwright sees the uncaught `no diff result available` that the smoke lists as known.
- **A conflict with another manager.**
  The fixtures were made by `kubectl apply`, whose client-side manager owns every field it sent.
  Change an existing value, `retries: "3"` to `"9"`, and press `Apply…`: `Other managers own 1 of the fields you changed`, the field `.data.retries`, `Owned by kubectl-client-side-apply`, and `Force`, `Drop my change` and `Dismiss`.
  Nothing is sent until one is chosen.
- **An immutable field.**
  The same edit on a Pod's defaulted field is a conflict first, since the manager above owns what the server defaulted.
  A Pod made by server-side apply has those fields owned by nobody:

```sh
k apply --server-side -f - <<'EOF'
apiVersion: v1
kind: Pod
metadata: { name: owned, namespace: twigo-smoke }
spec:
  nodeSelector: { node-role.kubernetes.io/control-plane: "" }
  tolerations: [{ key: node-role.kubernetes.io/control-plane, operator: Exists, effect: NoSchedule }]
  terminationGracePeriodSeconds: 0
  containers:
    - name: dns
      image: registry.k8s.io/coredns/coredns:v1.14.6
      imagePullPolicy: Never
      args: ["-conf", "/etc/coredns/Corefile"]
      volumeMounts: [{ name: corefile, mountPath: /etc/coredns }]
  volumes: [{ name: corefile, configMap: { name: corefile } }]
EOF
```

Open `owned`, change `restartPolicy: Always` to `Never` and press `Apply…`: `The server refuses to change that field`, the server's `pod updates may not change fields other than …`, and `Delete and recreate`, which asks before it does.
Do not choose it.
Undo: `k delete pod owned`.

None of these writes anything, so there is nothing else to undo.

## Shells

- **A pod with no shell.**
  Open the Pod `web` (`:pods twigo-smoke`, its row, "Open in an editor") and press `Shell`.
  On an unmarked context it first asks what the context is: answer Development.
  The panel opens with a tab `web · dns` marked `ended`, the badge `No shell` and `This container has no shell.`, with the runtime's words `OCI runtime exec failed … exec: "sh": executable file not found in $PATH`.
  The answer marks the context for the run only.
- **A finished pod.**

```sh
k apply -f - <<'EOF'
apiVersion: v1
kind: Pod
metadata: { name: finished, namespace: twigo-smoke }
spec:
  restartPolicy: Never
  nodeSelector: { node-role.kubernetes.io/control-plane: "" }
  tolerations: [{ key: node-role.kubernetes.io/control-plane, operator: Exists, effect: NoSchedule }]
  containers:
    - name: done
      image: docker.io/kindest/local-path-helper:v20260131-7181c60a
      imagePullPolicy: Never
      command: ["bash", "-c", "echo done"]
EOF
```

The pod is `Completed` a few seconds after it is made.
Its object page shows `Completed`, `Finished 23s ago` and the container `Terminated · Completed`, and Shell and Attach are dimmed; the tooltip of Shell says `No container runs`.
Undo: `k delete pod finished`.

## Forwards

Open `web` as above and press `Forward`, then the option `web 8080`.

- **A port that is taken.**
  First hold the port with something else, in another shell:

```sh
python3 -m http.server 8080 --bind 127.0.0.1 & holder=$!
```

The forward does not start: a notification says `8080 is in use by another process or forward, so web:web is not forwarded.` with `Use 8081`.
Undo: `kill $holder`.

- **A pod that went.**
  With the forward `Ready` (`localhost:8080 on 127.0.0.1 and ::1`):

```sh
k -n twigo-smoke delete pod web --wait=false
curl -s -m 5 http://127.0.0.1:8080/health
```

A forward only learns that its pod is gone when a connection comes: the `curl` is that connection.
The forward's tab then says `Failed`, `Pod web is gone`, `target.gone` and `It still listens on localhost:8080. Start tries it again.`; before the `curl` it stays `Ready` for at least 15 s.
Undo: `k apply -f apps/desktop/smoke/fixtures.yaml` makes the pod again, and stopping the run closes the forward.

## Metrics

- **Present.**
  The base: the pod list's CPU and Memory columns, and the vitals of an object page (`web` showed `6m` and `9Mi` 23 s after its pod was made, 2026-12-04).
- **Forbidden.**
  A service account that reads pods but not the Metrics API.
  The role `view` includes the Metrics API, since metrics-server's manifest aggregates its reader role into it, so the role is made here:

```sh
k create clusterrole review-nometrics --verb=get,list,watch --resource='*.,*.apps'
k -n review-rbac create serviceaccount viewer
k create clusterrolebinding review-viewer --clusterrole=review-nometrics --serviceaccount=review-rbac:viewer
w config set-credentials viewer --token=$(k -n review-rbac create token viewer --duration 8h)
w config set-context kind-viewer --cluster=$base --user=viewer
```

Open `kind-viewer` and `:pods twigo-smoke`: the CPU and Memory headers say `You may not read metrics here, so there are no CPU or memory figures.`, the cells are dashes, and so are an object's vitals with the same sentence.
Undo: `w config delete-context kind-viewer; w config delete-user viewer; k delete clusterrolebinding review-viewer; k delete clusterrole review-nometrics`.

- **Absent.**
  Remove the Metrics API's registration:

```sh
k delete apiservice v1beta1.metrics.k8s.io
```

Open `$base` as a new run, `:pods twigo-smoke`: the list has no CPU and Memory columns, and an object's vitals say `No figures yet: the Metrics API has not answered, or is absent.`
Undo: `k apply -f $TWIGO_BENCH_DIR/$name/metrics-server.yaml` and `k wait --for=condition=Available apiservice/v1beta1.metrics.k8s.io`.

## A panic

The host builds with the `inject` feature when `TWIGO_DEVHOST_FEATURES` names it, and `TWIGO_PANIC` names the duty or item that panics each time it runs ([panics](decisions/panics.md)):

```sh
TWIGO_DEVHOST_FEATURES=inject TWIGO_PANIC="list settle" pnpm --filter @twigo/desktop browser
```

Cargo builds the host with the feature before it starts.
Every list ends on `Twigo hit an internal error`, `This view stopped.`, `internal.panic`, `Reopen` and `Report…`; the home's counts say the same, and the status bar says `Error`.
Other item names (`pod shell`, `forward`, `log stream`, `hub upstream`, `plan run`) were not run.
A duty that panics (`TWIGO_PANIC="unlock expiry"`) ends in the fatal path, which the app shows as a sheet on its window: the host has none, so it prints `twigo-devhost cannot go on: unlock expiry cannot go on`, exits with 1, and the page says `Twigo could not start`, `The development host is not reachable at ws://127.0.0.1:<port>, or it refused this page.` and `internal.ipc`.
The dialog itself is not reached.

## A keyboard layout

`TWIGO_LAYOUT` takes `us`, `ukrainian`, `german`, `french` or `dvorak` and fixes the layout the host reports for the run:

```sh
TWIGO_LAYOUT=german pnpm --filter @twigo/desktop browser
```

The shortcuts the page prints follow it (2026-12-04).
The filter's key is `/` on `us`, `ukrainian` and `dvorak`, `⇧7` on `german` and `⇧:` on `french`.
New Terminal's key is ``⌃⇧` `` on `us`, `french` and `dvorak`, `⌃⇧'` on `ukrainian`, and it has none on `german`.

## More lists than the watch budget

A context's API client keeps 24 watches at most ([checks](../.claude/rules/checks.md)), and a list that cannot get one waits.
In one space open lists from quick access one after another, each `:` and a kind: `pods`, `deploy`, `ds`, `sts`, `rs`, `jobs`, `cronjobs`, `cm`, `secrets`, `sa`, `svc`, `ing`, `ep`, `netpol`, `pvc`, `pv`, `sc`, `roles`, `rolebindings`, `clusterroles`, `clusterrolebindings`, `nodes`, `ns`, `events`, `hpa`, `pdb`.
The first 22 lists load, the status bar showing each one's count (a list of 5,034 pods, 6 deployments, and so on); the 23rd, `:ns`, and each after it show `Waiting for a stream slot`, with an empty list that stays so (2026-12-04, with the home's counts and the explorer already open).
Undo: close the tabs.

## States no recipe reaches

| State                                                                                                   | Why, and what it would take                                                                                                                                                                                                                                                                                                                                                                  |
| ------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| a mode from the admin's policy file, its unreadable file, `terminal.usePolicyProxy`, `allowPortForward` | The core reads the file once, in `Core::new`, from `policy.json` in a directory the host makes at its start under a random name, so there is no moment to put one there: a `policy.json` written into the run's directory after it starts is not read (the chip stayed `Not marked`, 2026-12-03). A host that copies a seed directory into its own before it builds the core would reach it. |
| the person's `protection.json` unreadable, and `Start Over…`                                            | The same: the file is read once at the start, from the same directory.                                                                                                                                                                                                                                                                                                                       |
| a state set aside, an audit log that cannot open (`problems`)                                           | The same, for `state.json` and `audit.jsonl`.                                                                                                                                                                                                                                                                                                                                                |
| the panic's dialog                                                                                      | It is the app's native sheet, and the host has no window ([A panic](#a-panic)).                                                                                                                                                                                                                                                                                                              |
| `relisting`                                                                                             | No recipe found: it follows a watch whose `resourceVersion` the server no longer holds, and a pause and a resume went from `No updates · reconnecting` straight back to a plain list.                                                                                                                                                                                                        |

Seen in the mock and not tried: a person who may list namespaces and read one (`1 of 12 namespaces`), several approvals at once or one withdrawn, a terminal's offer to move a tool's kubeconfig entries, a login shell whose environment times out, `sh` as the terminal's shell, a forward `reconnecting` behind a Deployment, and a Helm release's states.
