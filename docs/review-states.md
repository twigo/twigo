# Review states: recipes for what a plain cluster does not show

Design reviews and UI checkpoints run in the browser mode on the real core against kind, with kwok for 5,000 pods ([decision](decisions/dev-host.md), [ARCHITECTURE 4.9](ARCHITECTURE.md#49-design-language-d8)).
A state the base cluster does not show is reached by one of the recipes below, never by a recorded or scripted page.

The recipes were first run on 2026-12-03 and 2026-12-04 on kind 1.37.0 as `bench/cluster.sh` makes it (kwok 0.8.0, metrics-server 0.9.1), with the page in Google Chrome 158 headless, driven by Playwright 1.65.2 (`channel: "chrome"`), before the host's and the page's start-up changes.
On 2026-12-04 these were run again on a new kind 1.37.0, with the page in Chromium 159.0.8154.6 headless (`channel: "chromium"`): each command and undo from a shell that held only `env.sh`, and the page's text compared with the recipe's.
They are the base's live kubeconfig watch, 5,000 pods, a list still loading, a list that nothing answers, every recipe under Refused and unreachable, Stale and reconnecting, Credential plugins (all but the cases it marks), Modes, an approval from a terminal (`Deny` only), Metrics (forbidden and absent), A panic (`list settle` and `unlock expiry`), and the page without a token, with a wrong one and after the host ends.
After each of them a list of the cluster's objects and of the kubeconfig copy's contexts, users and clusters was the base's.
Apply, Shells, Forwards and A keyboard layout were not run again, nor was any case a recipe marks as not run; the section [Files the host reads at its start](#files-the-host-reads-at-its-start) was run on the same day.
An agent's proposed change was first run on 2026-12-06 on kind 1.37.0, with the page in Chromium 159.0.8154.6 headless in both themes, each step's words compared with the page's.
Rollbacks was first run on 2026-12-07 on kind 1.37.0, with the page in Chromium, all but the pruned history and the admin's policy file.
The settings recipes, from [A settings file that does not parse](#a-settings-file-that-does-not-parse) to [The two settings editors](#the-two-settings-editors), were run again on 2026-12-08 on kind 1.37.0, with the page in Chromium 159.0.8154.6 headless, each step's words compared with the page's.
Later that day the hovers of [A setting whose value does not fit](#a-setting-whose-value-does-not-fit), and the steps of [The two settings editors](#the-two-settings-editors) for `Preferences: Reveal File` and for a save on its way, were run once more on a new kind 1.37.0, with the page in the same Chromium.
The recipes of [The side bar](#the-side-bar), [A server that does not answer yet](#a-server-that-does-not-answer-yet) and a forward to a Service with no ready pod were first run on 2026-12-22 on kind 1.37.0, with the page in Chromium 160.0.8195.19 headless, each step's words compared with the page's.
On 2026-12-23, after the title bar went, the words that had stood in it were compared again where they stand now, on kind 1.37.0 in a cluster with other contexts than the base's, with the page in Chromium 160.0.8195.19 headless: a list of one namespace, the namespaces of the cluster's card, a cluster that stops answering, the sign-ins by a device code and by a browser and the one that failed, an agent's ask and its two drafts, and the forward to a Service with no ready pod.
The debug container's recipes in [Shells](#shells) were first run on 2026-12-24 on kind 1.37.0, with the page in Chromium headless, each step's words compared with the page's.
[An extension](#an-extension) was first run on 2026-12-26 on kind 1.37.0 in a cluster with other objects than the base's, with the page in Google Chrome headless, each step's words compared with the page's.
[The store of extensions](#the-store-of-extensions) was first run on 2026-12-27 on kind 1.37.0, in a cluster without the base's pods, with the page in Google Chrome headless, each step's words compared with the page's, and with it the steps of [An extension](#an-extension) on the Extensions page.
[The Tree view](#the-tree-view) was first run on 2026-12-28 on kind 1.37.0, with the page in Google Chrome 159 headless in the dark theme and Playwright's WebKit 2388 in the light, each step's words compared with the page's, and its undo after them; its fourth step again on 2026-12-29, since pods stand in a stack.
[An extension's actions](#an-extensions-actions) was first run on 2026-12-31 on kind 1.37.0 in a cluster with other objects than the base's, under a group and a namespace of its own, with the page in Chromium headless, each step's words compared with the page's.
[The last section](#states-no-recipe-reaches) lists the states no recipe reaches.

## The base

```sh
export TWIGO_BENCH_DIR=$(mktemp -d)
name=review
kubeconfig=$(bench/cluster.sh up $name 1.37 | tail -1)
bench/pods.sh $kubeconfig 5000
kubectl --kubeconfig $kubeconfig apply -f apps/desktop/smoke/fixtures.yaml
```

The fixtures are the smoke's: in `twigo-smoke` a Deployment `ticker` whose container has a shell, a Pod `web` whose container (CoreDNS) has none, a Service `web` and two ConfigMaps, `settings` and `corefile`.
The 5,000 pods are the Deployment `bench` in the namespace `bench`; with the cluster's own and the fixtures' the home counts 5,033 pods on the fresh cluster (2026-12-04), and 5,034 while a second metrics-server pod runs, as it does after a redeploy of it.

The host serves one kubeconfig, and a recipe changes a copy of it, so that `$kubeconfig` stays the cluster's admin:

```sh
export TWIGO_KUBECONFIG=$TWIGO_BENCH_DIR/work.kubeconfig
cp $kubeconfig $TWIGO_KUBECONFIG
cat > $TWIGO_BENCH_DIR/env.sh <<EOF
export TWIGO_BENCH_DIR=$TWIGO_BENCH_DIR TWIGO_KUBECONFIG=$TWIGO_KUBECONFIG
name=$name kubeconfig=$kubeconfig base=kind-twigo-$name
k() { kubectl --kubeconfig "\$kubeconfig" "\$@"; }
w() { kubectl --kubeconfig "\$TWIGO_KUBECONFIG" "\$@"; }
server=\$(w config view --raw -o jsonpath="{.clusters[?(@.name=='\$base')].cluster.server}")
EOF
. $TWIGO_BENCH_DIR/env.sh
k create namespace review-rbac
pnpm --filter @twigo/desktop browser
```

The last command prints the page's URL: open it in Chrome, or drive it with Playwright as `apps/desktop/smoke/app.ts` does.
The commands that follow run in another shell, which starts with `. $TWIGO_BENCH_DIR/env.sh`: it holds the variables and the functions `k` and `w` above, and the first shell's `echo $TWIGO_BENCH_DIR` names the directory.
`review-rbac` is where the recipes make the service accounts they need.

- **The host watches its kubeconfig.**
  A context added to or removed from the copy appears in the page's "Open a cluster" list at once, with no restart.
- **A run keeps the page's state.**
  The open clusters, tabs and answers stay until the command stops, so a recipe that must start from the first start stops it and runs it again.
  A fresh run opens the first context in alphabetical order, not the kubeconfig's current one: open the one a recipe names from "Open a cluster".
- **Every run is a first start for the credential plugins.**
  The trust file lives in the run's directory, which the host removes at its end.
- **Vite does not reload the page** when an editor or a terminal first opens: with `apps/desktop/node_modules/.vite` removed, the page loaded once through a Deployment's YAML editor and a terminal, and Vite logged no `optimized dependencies changed` (2026-12-04).
- **A page without the host's token**, or with one that is not 64 hex characters (`#token=a+b`, `#token=abc,`, 2026-12-04, Chromium), says `Twigo could not start`, `This page was opened without the development host's token, which the URL carries after its #`, and `internal.ipc`.
  A page with a wrong token, or one opened at `http://localhost:1431` while the host takes the origin `http://127.0.0.1:1431` (its `Origin` is not the page's, `gate.rs`), says `The page could not connect to the development host, which refused it or is not running. …` and `window.gone`; the console logs a handshake that failed with `403`.
  A page the host ends, by SIGTERM to its process, says `The development host closed. Reload the page, and if the host has stopped, start it again with … and open the URL it prints.` and `window.gone` (2026-12-04, Chromium).
- **Both themes** are the OS's setting in Chrome and `colorScheme` in Playwright.
- **Undo** is the last line of a recipe.
  The cluster is left as the base once it has run.

When the reviews are done: stop the command (SIGTERM to its pid, which removes the host's directory) and run `bench/cluster.sh down $name`.

## Lists

### 5,000 pods

Open the cluster `$base`, then quick access (`⌘P`) with `:pods`.
The home shows Pods 5,033 (2026-12-04); CPU and Memory carry the usage that `bench/pods.sh` gives each pod through kwok's annotations, which metrics-server reads.
`:pods bench` narrows it to the Deployment's 5,000: the tab `Pods · bench`, and beside the tabs `All 5,000 · Failing 0 · Pending 0 · Healthy 5,000`.

### A list still loading

A relay that lets the API server's answers through at 100 KB/s holds the first list of 5,033 pods open for about 9 s.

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

Open the cluster `kind-slow` and `:pods`, as a new run: a cluster whose list was loaded before does not load again.
The list says `Loading · 907` before its filter as it opens and `Loading · 4,881` at 5.9 s, over skeleton rows, and shows its rows and `All 5,031` at 6.2 s (polled every 0.25 s from the list's opening, 2.5 s after the cluster's, whose home counts the pods meanwhile; run once, 2026-12-22).
Undo: `kill $relay; w config delete-context kind-slow; w config delete-cluster slow`.

### A list that nothing answers

Pause the control plane before a kind is listed for the first time.

```sh
docker pause twigo-$name-control-plane
```

Open `:services` (any kind the page has not listed).
The list says `Not read yet.` under a line over it, `The cluster does not answer. The connection to 127.0.0.1:<port> was lost.` with `connect.lost` and then `No answer came from 127.0.0.1:<port> in time.` with `connect.timeout`: first seen 37 s and 68 s after the list opened (polled every second; the pause came 2 s before the list opened; run once, 2026-12-26).
The cluster's card says `reconnecting` in the mode's place, as the side bar's lists had connected before.
About 2 s after the undo the line goes.
Undo: `docker unpause twigo-$name-control-plane`.

## The side bar

The base's one cluster shows most of it: every caption, `N empty`, and kwok's twelve custom kinds behind their API group.

### More clusters than it shows

```sh
for n in 1 2 3 4 5 6 7; do w config set-context kind-more-$n --cluster=$base --user=$base; done
```

Open them one after another with the `+` of `Clusters`.
Seven clusters all have a row; with the eighth, the active one, the first six and it do, and `1 more` opens the rest and turns into `Show fewer`.
The caption `Clusters` folds the group to the active one, and unfolds it.
Undo: `for n in 1 2 3 4 5 6 7; do w config unset contexts.kind-more-$n; done`, and their rows go at once.

### What fails

```sh
k -n twigo-smoke create deployment broken --image=registry.example.com/none:1
```

`Pods` and `Deployments` say `1` in red before their number, the cluster's card says `1` with a red part in its bar, and the caption `Workloads`, once folded, says `1`: the pod, and not its Deployment again.
Undo: `k -n twigo-smoke delete deployment broken`.

### A kind that becomes empty

```sh
k -n twigo-smoke create cronjob yearly --image=registry.k8s.io/pause:3.10 --schedule='0 0 1 1 *'
```

Within a minute `Cron Jobs 1` comes from behind `3 empty`, which says `2 empty` then.
`k -n twigo-smoke delete cronjob yearly`, and within a minute the row says `Cron Jobs 0` and stays, until the scope changes, another cluster and then this one are shown, or a click on `2 empty` shows the empty ones and one more hides them.

### Custom kinds by API group

```sh
for group in alpha beta gamma; do for n in 1 2 3 4; do cat <<EOF
apiVersion: apiextensions.k8s.io/v1
kind: CustomResourceDefinition
metadata: { name: thing${n}s.$group.review.example.com }
spec:
  group: $group.review.example.com
  scope: Namespaced
  names: { plural: thing${n}s, singular: thing$n, kind: Thing$n }
  versions: [{ name: v1, served: true, storage: true, schema: { openAPIV3Schema: { type: object } } }]
---
EOF
done; done | k apply -f -
```

Under `Custom Resources` three more API groups join kwok's, each folded, with the first letter of its name for an icon; one that is opened lists its four kinds with `0`.
Undo: `k get crd -o name | grep review.example.com | xargs kubectl --kubeconfig $kubeconfig delete`.
Up to ten custom kinds show as one list, which this base never does, since kwok has twelve of its own.

### A scope with no numbers

```sh
for n in 01 02 03 04 05 06 07 08 09 10 11; do k create namespace review-scope-$n; done
```

In the picker of the namespaces on the cluster's card type `review-scope`, tick ten of them with Space and take them with Enter: `Config Maps 10`, and `Workloads` with `7 empty`.
Tick the eleventh too: every namespaced kind shows, with no number, and only what is not namespaced keeps its own, as `Nodes 11`.
Undo: `All namespaces` in the picker, and `k get namespace -o name | grep review-scope | xargs kubectl --kubeconfig $kubeconfig delete`.

### Numbers of the scope before

In the picker of the namespaces on the cluster's card type `kube-system`, and once it is listed, `docker pause twigo-$name-control-plane` and take it with Enter.
`Pods`, `Deployments` and the other kinds the side bar watches say the numbers of `kube-system` at once, from the rows the core holds; the other namespaced kinds keep those of every namespace and dim after half a second.
Undo: `docker unpause twigo-$name-control-plane`, and their own numbers come undimmed; then `All namespaces` in the picker.

## Refused and unreachable

Each recipe adds a context to the copy and opens its cluster.
On all but `forbidden` a line over the view says why and what to do, with Try again; the home shows its header, its recent editors and the keys, a list says `Not read yet.` under its toolbar, and quick access shows one row with the failure, since discovery fails.
On `forbidden` there is no line: the home says it for each part.

| State                                              | The line, or the home and a list, say                                                                                                                                                    |
| -------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `forbidden`                                        | `Not read: deployments.apps is forbidden…` for each part of the home; a pod list: `Access denied · You may not list pods in every namespace at once.`, `Choose namespaces`               |
| `unauthorized`                                     | `The cluster does not accept your credentials. Put a new token or certificate in <file> and Twigo connects by itself.` with `server.unauthorized`; the card `Not marked · not signed in` |
| a wrong CA                                         | `The cluster's certificate is not trusted. The authority in <file> did not sign it.` with `connect.certificate`; the card `unreachable`                                                  |
| an unreachable server                              | `The cluster does not answer. Nothing listens at 127.0.0.1:1: the VPN or tunnel may be off.` with `connect.refused`; the card `unreachable`                                              |
| a kubeconfig that cannot be read or parsed (below) | `The kubeconfig file could not be read`, the file and why, `kubeconfig.unreadable` or `kubeconfig.unparsable`                                                                            |

### Forbidden

A service account that is bound to nothing: it authenticates and may do nothing.

```sh
k -n review-rbac create serviceaccount nobody
w config set-credentials nobody --token=$(k -n review-rbac create token nobody --duration 8h)
w config set-context kind-forbidden --cluster=$base --user=nobody
```

Undo: `w config delete-context kind-forbidden; w config delete-user nobody; k -n review-rbac delete serviceaccount nobody`.

### Unauthorized

```sh
w config set-credentials unauthorized --token=not-a-token
w config set-context kind-unauthorized --cluster=$base --user=unauthorized
```

Undo: `w config delete-context kind-unauthorized; w config delete-user unauthorized`.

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

### A server that does not answer yet

Pause the control plane before the cluster is opened for the first time.

```sh
w config set-context kind-silent --cluster=$base --user=$base
docker pause twigo-$name-control-plane
```

Open `kind-silent`: its card says `Not marked`, then `Not marked · connecting`, first seen 2.2 s after the pick and still there at 45 s, over the home's skeletons (polled every 0.1 s, run once, 2026-12-22).
Undo: `docker unpause twigo-$name-control-plane`, and the word was gone 0.1 s later; `w config delete-context kind-silent`.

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

The cluster's card says `reconnecting` in the mode's place, `Production · reconnecting`, over a dimmed bar of its pods, and with the side bar hidden the window's top row says it after the cluster's name: first seen 39 s after the pause over a pod list, the home and a pod's page and 44 s after it over another cluster's list (polled every second, run once, 2026-12-22).
The card's tooltip says why, `Reconnecting: Error reading events stream: … · connect.lost`.
The 5,033 rows stay, and CPU and Memory turn to dashes whose headers say `metrics-server does not answer, so there are no CPU or memory figures.`
Undo: `docker unpause twigo-$name-control-plane`; the words were gone 1 s later (polled every 0.5 s, 2026-12-22; the dashes were not checked).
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
Never click `Open the sign-in page` or the link in Details: the host opens it with the OS.

Stop the run and start it again, so that it is a first start.

- **Asked for review.**
  The page opens on `Trust the credential programs in your kubeconfig?`: each program with the contexts that use it, and `Ask me later` and `Trust all`.
- **Untrusted.**
  `Ask me later`, then open the cluster `kind-plugin-ok`: `Run this command for kind-plugin-ok?` with `Not now` and `Trust and connect`, and behind it the line `Let plugin.sh sign you in?` with `Review…`.
- **Device code.**
  `Trust all`, then open `kind-plugin-devicecode`.
  The line over the home says `Finish signing in in your browser. Enter the code ABCD1234 on the sign-in page.` with `Open the sign-in page` and `Cancel`; Details has the command, the link `https://microsoft.com/devicelogin`, `Show output` and the elapsed time.
  The home has only its header, its recent editors and the keys, and the cluster's card says `Not marked · signing in`.
  Open the Port forwards, which read no cluster: the side bar's foot says `Signing in…`, and a click on it opens the home.
- **Browser.**
  `kind-plugin-browser`: `If no browser opened, open the sign-in page.` with the same two buttons, and `http://localhost:8000` in Details.
  A plugin that prints nothing shows `Finish signing in in your browser.` alone; that form was not run.
- **Failed.**
  `kind-plugin-failed`: the line says `The sign-in did not finish. Run aws sso login in a terminal, then try again.` with `Copy command`, `Try again`, `credentials.plugin-failed` and Details, and the card `Not marked · not signed in`.

Undo: `for mode in ok devicecode browser failed; do w config delete-context kind-plugin-$mode; w config delete-user plugin-$mode; done`, stop the run (it ends a plugin still waiting), `rm -r $plugins`, `k delete clusterrolebinding review-admin; k -n review-rbac delete serviceaccount admin`.

## Modes

The mode of a context comes from its kubeconfig and the person's choices ([ARCHITECTURE 6.4](ARCHITECTURE.md#64-read-only-enforcement-twigo-policy)); the admin's policy file is read from [a seed](#the-admins-policy-file).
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

Open each cluster and the chip on its card.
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
Undo, once [the approval recipe](#an-approval-from-a-terminal) is done with `kind-staging`: `for c in staging prod ro; do w config delete-context kind-$c; done`.

## An approval from a terminal

A terminal of a context that is not read-write gets a kubeconfig that goes through the policy proxy, so a write of its `kubectl` asks the window.
Open the cluster `kind-staging` (from [Modes](#modes)), press ``⌃` `` for a terminal and type:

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

## Rollbacks

On 2026-12-07 a run on kind 1.37.0, with the page in Chromium, covered the history, the rollback's tab, a rollback and its undo, marks and Compare, the quick pick, the StatefulSet, the DaemonSet in the inspector, a paused Deployment and the read-only context, and the rows below read as they say.
The writes ran in a context marked Staging, which asks to confirm, so the run on `$base` as Development, which runs at once, has not been run.
The pruned history and the admin's policy file have not been run: their words are what the webview's tests hold and what the controllers' code does, as the rollback's research read it at v1.37.3.
Each recipe starts from what the one before it leaves, and its first line says so.

Give `ticker` three revisions, each a new ReplicaSet, and wait for each to roll out:

```sh
k -n twigo-smoke set env deployment/ticker REVIEW=2
k -n twigo-smoke rollout status deployment/ticker
k -n twigo-smoke set env deployment/ticker REVIEW=3
k -n twigo-smoke rollout status deployment/ticker
```

Open the Deployment (`:deploy twigo-smoke`, its row, "Open in an editor") and its History view: the base's `ticker` was revision 1, so the rows read `3` with the mark `Current`, `2` and `1`.

- **The history.**
  From the rows `3`, `2` and `1`.
  The grid `Revisions` shows the one image on every row, since only the environment changed.
  The menu of the row `3` offers `Compare with Previous` and `Open Revision`, that of `2` also `Roll Back to This Revision…`, and that of `1` only `Roll Back to This Revision…` and `Open Revision`.
  `Open Revision` opens the row's ReplicaSet.
  Mark `3` and `1` (`x`, Mark Row): the bar says `2 marked` with `Compare` and `Clear Marks`, and `Compare` opens a tab named by the two ReplicaSets with the older on the left.
  Escape clears the marks.
  Nothing is written, so the rows are as they were.
- **The rollback's tab.**
  From the rows `3`, `2` and `1`.
  `Roll Back to This Revision…` on the row `2` opens `Roll Back · ticker-<hash>` in front of the page: the bar says `Live against rolling back to revision 2, the result of the dry run on kind-twigo-review`, and the diff shows `REVIEW` at `"3"` against `"2"`.
  Nothing has been written yet.
  Close the tab and use the command: `Roll Back…` in the full page's action row, in the More menu of the inspector (select `ticker` in the Deployments list), or in the row's menu there, asks in quick access for the revision, `3` disabled with `Current` and the cursor on `2`, and opens the same tab.
  Close it: the rows are as they were.
- **A rollback, and its undo.**
  From the rows `3`, `2` and `1`, with the tab of the row `2` open.
  On `$base`, which nobody marked, the first write asks what the context is, `What is kind-twigo-review?`: answer Development.
  `Roll Back` in the tab runs at once, shows a toast with `Undo`, and closes the tab.
  The controller gives the ReplicaSet it returns to the next number and keeps the old one beside it, so the rows now read `4 was 2` with `Current`, `3` and `1`.
  Choose `Undo` in the toast, which rolls back to the revision that was current, `3`, found by its object: the rows read `5 was 3` with `Current`, `4 was 2` and `1`.
  Doing the undo by hand, `k -n twigo-smoke set env deployment/ticker REVIEW=3`, leaves the same rows, since that template is the ReplicaSet `3`'s.
- **Renumbered marks.**
  From the rows `5 was 3`, `4 was 2` and `1`.
  Mark the row `4 was 2`, then roll back to it from its menu: `Roll Back` in the tab runs at once.
  The mark stays on the same ReplicaSet, which now heads the list as `6 was 2, 4` with `Current`, over `5 was 3` and `1`; the bar still says `1 marked`.
  A mark held by number would be gone, since no row reads `4` any more.
- **A read-only context.**
  From the rows `6 was 2, 4`, `5 was 3` and `1`.
  Mark the contexts as [Modes](#modes) does, open `kind-prod`, its `ticker`'s History and the tab of the row `5 was 3` from its menu: the lock banner says that the dry run and the diff work and that `Roll Back` is refused until the context is unlocked, and `Roll Back` is there.
  Pressing it raises the toast of Modes, `policy.blocked` with `Unlock for 15 minutes`, and the tab stays as it was.
  Where the admin's policy file locks the context ([the admin's policy file](#the-admins-policy-file)), the banner says that `Roll Back` is not offered, and the button is not there.
  Nothing is written, so the rows are as they were; the contexts go as [Modes](#modes) says.
- **A paused Deployment.**
  From the same rows, in the cluster `$base`.
  `k -n twigo-smoke rollout pause deployment/ticker`, then open the tab of the row `5 was 3`: the page says `Cannot roll back` with the server's reason and `action.paused`, `Preview Again` and no `Roll Back`.
  `k -n twigo-smoke rollout resume deployment/ticker` before the next recipe, then `Preview Again`: the diff and `Roll Back` show.
- **A pruned history.**
  From the same rows, with `ticker` resumed and the row `6 was 2, 4` still marked: clear the marks (Escape).
  Mark the rows `5 was 3` and `1`, then `k -n twigo-smoke patch deployment ticker -p '{"spec":{"revisionHistoryLimit":1}}'`.
  The Deployment controller deletes the ReplicaSets beyond the limit, the oldest first: the row `1` goes, and the bar says `1 marked`.
- **A StatefulSet and a DaemonSet.**
  From the base, apart from `ticker`: they live in a namespace of their own, so that the base's counts do not change.

```sh
k create namespace review-rollout
k apply -f - <<'EOF'
apiVersion: apps/v1
kind: StatefulSet
metadata: { name: ledger, namespace: review-rollout }
spec:
  serviceName: ledger
  replicas: 1
  selector: { matchLabels: { app: ledger } }
  template:
    metadata: { labels: { app: ledger } }
    spec:
      nodeSelector: { node-role.kubernetes.io/control-plane: "" }
      tolerations: [{ key: node-role.kubernetes.io/control-plane, operator: Exists, effect: NoSchedule }]
      terminationGracePeriodSeconds: 0
      containers:
        - name: ledger
          image: docker.io/kindest/local-path-helper:v20260131-7181c60a
          imagePullPolicy: Never
          command: ["sh", "-c", "coproc S { read; }; while true; do read -t 60 -u \"${S[0]}\"; done"]
---
apiVersion: apps/v1
kind: DaemonSet
metadata: { name: agent, namespace: review-rollout }
spec:
  selector: { matchLabels: { app: agent } }
  template:
    metadata: { labels: { app: agent } }
    spec:
      nodeSelector: { node-role.kubernetes.io/control-plane: "" }
      tolerations: [{ key: node-role.kubernetes.io/control-plane, operator: Exists, effect: NoSchedule }]
      terminationGracePeriodSeconds: 0
      containers:
        - name: agent
          image: docker.io/kindest/local-path-helper:v20260131-7181c60a
          imagePullPolicy: Never
          command: ["sh", "-c", "coproc S { read; }; while true; do read -t 60 -u \"${S[0]}\"; done"]
EOF
k -n review-rollout set env statefulset/ledger REVIEW=2
k -n review-rollout set env daemonset/agent REVIEW=2
```

Open each in an editor: both have History, with two ControllerRevisions, the second `Current` over `1`, and `Open Revision` opens the ControllerRevision's editor.
Roll the StatefulSet back to `1` (it asks in a Staging context): the rows read `3` with `Current` over `2`.
Open the DaemonSet in the inspector (select it in the DaemonSets list, then its History): mark a row and press Escape, which clears it, and the next Escape closes the inspector.
A pod has no History view, and neither has a ReplicaSet or a Job.

Undo, the last line of the section: `k -n twigo-smoke delete deployment ticker`, `k apply -f apps/desktop/smoke/fixtures.yaml` and `k delete namespace review-rollout`.
They bring `ticker` back as the fixtures make it, at its revision 1, with no environment variable and no extra ReplicaSet, and remove the namespace of the StatefulSet and the DaemonSet.

## An agent's proposed change

An agent's `diff` dry-runs a change on the cluster and leaves it in the window as a draft: words at the side bar's foot, a menu with `Open` and `Dismiss`, and an editor that previews the change.
An agent does nothing here that a few lines on the shim's stdin do not, so this recipe is the agent.

In the page, run `Connect an Agent…` from the command palette, keep `Claude Code` and press `Connect`.
The dialog's snippet ends in the launch command after its `--`, the host's binary and the client's id: `<binary> mcp --client <id>`.
Write the handshake and the two calls in the second shell, where `$base` is the cluster's context:

```sh
cat > $TWIGO_BENCH_DIR/draft.jsonl <<EOF
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"review","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"diff","arguments":{"context":"$base","action":"update","kind":"deployments","namespace":"twigo-smoke","name":"ticker","patch":[{"op":"add","path":"/metadata/labels","value":{"tier":"proposed"}}]}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"diff","arguments":{"context":"$base","action":"create","manifest":{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"proposed","namespace":"twigo-smoke"},"data":{"greeting":"hello"}}}}}
EOF
{ cat $TWIGO_BENCH_DIR/draft.jsonl; sleep 5; } | <binary> mcp --client <id>
```

The sleep keeps the shim's stdin open while the dry runs answer.
Nothing is granted yet, so both calls fail and the side bar's foot says `Claude Code asks for kind-twigo-review`.
Open it, choose `Grant…`, keep `Every namespace` and press `Grant`: the plan's confirm asks `Let Claude Code read kind-twigo-review?`, and `Grant` there gives it.
Run the last command again.
Each call now answers with its draft, and the foot says `2 proposed changes`; its tooltip lists both.
A draft ends when the person applies or dismisses it, and a draft of an object the agent already proposed replaces the one before.
A case that needs a draft the steps before have used up runs the shim's command again first, after the Undos of those steps: a patch over an object that already holds it changes nothing and keeps no draft, and a create of an object that exists is refused.

- **The entry and its menu.**
  The menu lists `Claude Code: update deployments ticker` and `Claude Code: create configmaps proposed`, each with its context, its namespace and the time, and `Open` and `Dismiss`.
  The entry is quiet: nothing else on the page moves.
- **The editor.**
  `Open` on the Deployment opens a tab `ticker` in the context's cluster, with the line `Proposed by Claude Code` over the YAML, `tier: proposed` under `labels` in its metadata, and in front of it the tab `Apply · ticker`, which shows the live object against the dry run's result: the same object with the label added.
  Type into the YAML: the line says `Proposed by Claude Code · you changed it` and `Discard Changes`, dimmed beside `Apply…` until then, turns on with nothing in the bar moving; it takes the agent's text back and closes the `Apply` tab.
  `Apply…` previews again, and `Apply` in the diff applies the change as the person's own edit, closes the tab and ends the draft.
  On `$base`, which nobody marked, the first write asks what the context is, `What is kind-twigo-review?`, before `Apply` goes on: answer Development.
  Undo: `k -n twigo-smoke label deployment ticker tier-`.
- **A new object.**
  `Open` on the ConfigMap, whose draft the editor step left, shows `proposed` as a manifest of `twigo-smoke` that asks for no target.
  Undo after an apply: `k -n twigo-smoke delete configmap proposed`.
- **A proposal that ended.**
  Run the shim's command again, after the Undos above, open the Deployment's draft and `Dismiss` it from the menu: the tab keeps its text and says `The proposal by Claude Code ended, so nothing here can be applied`, with no `Apply…`.
- **A change on the server since the agent read it.**
  Run the shim's command again and, before `Open`, run `k -n twigo-smoke scale deployment ticker --replicas=3`: the bar says `The object changed after the agent read it`, and the preview `Changed on the server since the agent read it`, with `Keep mine`, which previews again on the new version, and `Dismiss Proposal`, which ends the draft like `Dismiss` in the menu; `Reload` is not offered.
  Undo: `k -n twigo-smoke scale deployment ticker --replicas=1`.
- **An agent's open.**
  Run the shim's command again and send a shim the handshake and a `tools/call` of `open_in_twigo` with the context, `"view":"draft"` and `"draft":"<id>"`, the id that run answered for the Deployment: it adds the tab and leaves the one in front where it is.

Take the grant back at the end: the Agents page's `Withdraw` and `Forget`.

## Shells

- **A pod with no shell.**
  Open the Pod `web` (`:pods twigo-smoke`, its row, "Open in an editor") and press `Shell`.
  On an unmarked context it first asks what the context is: answer Development.
  The panel opens with a tab `web · dns` marked `ended`, the badge `No shell` and `This container has no shell.`, with the runtime's words `OCI runtime exec failed … exec: "sh": executable file not found in $PATH`.
  Over the terminal stands `This container has no shell. A debug container brings one, with tools, and can see its files.` with `Debug…`.
  The answer marks the context for the run only.
- **A debug container's form.**
  Press that `Debug…`, or ⇧D on the pod's row.
  A tab `web · debug` asks for the container (`dns`), the image and the rights, with the focus on the image and `The shell sees its processes, and its files where the rights allow.` under the container; nothing is added until `Start`.
- **An image that cannot be pulled.**
  In the form give the image `docker.io/library/none:1` and press Enter.
  The tab says `Starting`, then `The node could not pull docker.io/library/none:1. The cluster goes on trying.` with the kubelet's words and `Change…`, which brings the form back.
- **An image with no shell.**
  Give the form `registry.k8s.io/coredns/coredns:v1.14.6`, which the node holds: the form comes back under `registry.k8s.io/coredns/coredns:v1.14.6 has no shell.` and the runtime's words.
- **Rights that do not open the files.**
  Give the form `docker.io/kindest/local-path-helper:v20260131-7181c60a`, which the node holds too: the terminal opens under `The files of dns are in /proc/1/root. Where they are closed to this user, Root opens them. This container ends when its tab closes.`
  CoreDNS has a file capability, so with `Same as the container` `read l < /proc/1/root/etc/passwd` says `Permission denied`; ⇧D on `web` again and `Root` opens `web · debug (2)`, where it reads the file.
  Undo of these four: close the tabs, `k -n twigo-smoke delete pod web` and `k apply -f apps/desktop/smoke/fixtures.yaml`, since a pod lists the containers added to it until it is deleted.
- **A pod that takes no debug container.**
  ⇧D on `etcd-twigo-review-control-plane` (`:pods kube-system`): `No debug container can be added`, `Pod etcd-twigo-review-control-plane is static: only a file on its node changes what runs in it`, `debug.unsupported-pod` and `Retry`.
- **A container that does not stay up.**

```sh
k apply -f - <<'EOF'
apiVersion: v1
kind: Pod
metadata: { name: crashing, namespace: twigo-smoke }
spec:
  nodeSelector: { node-role.kubernetes.io/control-plane: "" }
  tolerations: [{ key: node-role.kubernetes.io/control-plane, operator: Exists, effect: NoSchedule }]
  containers:
    - name: api
      image: docker.io/kindest/local-path-helper:v20260131-7181c60a
      imagePullPolicy: Never
      command: ["bash", "-c", "exit 1"]
      env: [{ name: DATABASE_URL, value: postgres://db.example.com/orders }]
EOF
```

⇧D on it: under the container the form says `It does not stay up, so the shell gets its variables and volumes, not its files.`
Its user is named where the container has run, as here; one that has not, as while its image is pulled, says under the rights `The container's own limits. Its user is not known, so the image's own user runs.`
Started with the image above, the terminal prints the variable: `echo $DATABASE_URL`.
Undo: `k -n twigo-smoke delete pod crashing`.

- **A debug container that ended with its container.**
  Start one with the same image on the pod of `ticker`, whose container stays up, and end that container on its node:

```sh
docker exec twigo-review-control-plane sh -c 'crictl stop -t 0 $(crictl ps -q --name ticker)'
```

The tab says `ended`, `Exit 137`, `Session ended with exit code 137.` and `It is the code of a killed process, as when the debug container ends with a container whose processes it shares, its pod is deleted or it runs out of memory.`
Undo: `k -n twigo-smoke delete pod -l app=ticker`.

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
Undo: `k -n twigo-smoke delete pod finished`.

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

- **A Service with no ready pod.**

```sh
k -n twigo-smoke patch service web -p '{"spec":{"selector":{"app":"nobody"}}}'
```

Open `:services twigo-smoke`, then `Forward` in the menu of `web` and the option `http 80`.
The forward's tab says `Starting` and, 20 s later, `Failed`, `no pod behind Service web is ready` and `forward.no-ready-pod`, and the side bar's Port forwards row a red `1`.
With the side bar hidden (`⌘B`) the window's top row says `Port forward to web:http failed` at its end, with why in the tooltip, and a click on it opens the Port forwards page.
Undo: `k apply -f apps/desktop/smoke/fixtures.yaml`, and stopping the run closes the forward.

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
Undo: `w config delete-context kind-viewer; w config delete-user viewer; k delete clusterrolebinding review-viewer; k delete clusterrole review-nometrics; k -n review-rbac delete serviceaccount viewer`.

- **Absent.**
  Remove the Metrics API's registration:

```sh
k delete apiservice v1beta1.metrics.k8s.io
```

Open `$base` as a new run, `:pods twigo-smoke`: the list has no CPU and Memory columns, and an object's vitals say `No figures yet: the Metrics API has not answered, or is absent.`
Undo: register the APIService again from the manifest `bench/cluster.sh` applied, and nothing else of it:

```sh
python3 - $TWIGO_BENCH_DIR/$name/metrics-server.yaml <<'EOF' | k apply -f -
import sys
print(*[doc for doc in open(sys.argv[1]).read().split("\n---\n") if "kind: APIService" in doc])
EOF
k wait --for=condition=Available apiservice/v1beta1.metrics.k8s.io
```

Applying the whole manifest again would reset the Deployment's arguments, which drops the `--kubelet-insecure-tls` that `bench/cluster.sh` patched in: the new pod cannot scrape the nodes, the old one stays, and the home counts 5,034 pods (2026-12-04).

## A panic

The host builds with the `inject` feature when `TWIGO_DEVHOST_FEATURES` names it, and `TWIGO_PANIC` names the duty or item that panics each time it runs ([panics](decisions/panics.md)):

```sh
TWIGO_DEVHOST_FEATURES=inject TWIGO_PANIC="list settle" pnpm --filter @twigo/desktop browser
```

Cargo builds the host with the feature before it starts.
Every list ends on `Twigo hit an internal error`, `This view stopped.`, `internal.panic`, `Reopen` and `Report…`; the home's counts say the same.
Other item names (`pod shell`, `forward`, `log stream`, `hub upstream`, `plan run`) were not run.
A duty that panics (`TWIGO_PANIC="unlock expiry"`) ends in the fatal path, which the app shows as a sheet on its window: the host has none, so it prints `twigo-devhost cannot go on: unlock expiry cannot go on` and exits with 1 within 2 s of its start, while Vite goes on serving.
The page says `Twigo could not start`, `The page could not connect to the development host, which refused it or is not running. …` and `window.gone`, and the console logs a WebSocket that was refused (2026-12-04, Chromium).
The dialog itself is not reached.

## A keyboard layout

`TWIGO_LAYOUT` takes `us`, `ukrainian`, `german`, `french` or `dvorak` and fixes the layout the host reports for the run:

```sh
TWIGO_LAYOUT=german pnpm --filter @twigo/desktop browser
```

The shortcuts the page prints follow it (2026-12-04).
The filter's key is `/` on `us`, `ukrainian` and `dvorak`, `⇧7` on `german` and `⇧:` on `french`.
New Terminal's key is on the physical key that types the backtick on a US keyboard: ``⌃⇧` `` on `us` and `dvorak`, `⌃⇧<` on `german` and `french` and `⌃⇧'` on `ukrainian` (the mapper on the five recorded layouts, 2026-12-08).

## Files the host reads at its start

The core reads the admin's policy file, the person's `protection.json`, `state.json` and `audit.jsonl` once, as it starts, from the host's directory, which the host makes under a random name as it starts.
It reads the person's `settings.json`, `keybindings.json` and `extensions/` as it starts too, from `data/`, which is the host's configuration directory as well as its data, and then watches them, so an edit of the run's copy takes effect at once.
`TWIGO_DEVHOST_SEED` names a directory whose tree the host copies into its own before the core reads it: `policy.json` at its top, and the core's files in `data/`.
`pnpm --filter @twigo/desktop browser` passes the variable on, so a recipe stops the command and starts it again with the seed; give an absolute path.
The seed is only read: the run writes to its copy, which the host removes as it ends.
A seed that is missing, or holds a symbolic link or anything but files and directories, stops the command with `twigo-devhost exited with code 2 before it listened:` and a line that names the seed; a link to the seed's directory is taken as the directory.
The seed must not change while the host copies it: an entry is checked by the type its directory listed, so a link put in its place after that is followed.
A file the host cannot read cannot be copied, so a recipe makes an unreadable file by text that does not read, or by a directory in its place, which the core cannot read as a file (`is a directory`).
Each recipe makes its seed under `$TWIGO_BENCH_DIR/seeds`, and its undo removes it.
The command runs in the shell that holds only `env.sh`, which has no `seed`, so a recipe's start line names the seed's path in full.
The recipes of this section were run on 2026-12-04 on kind 1.37.0, with the page in Chromium 159.0.8154.6 headless, driven by Playwright 1.65.2 (`channel: "chromium"`); each time the seed was as it was after the run, and the host's directory was gone.
The four settings recipes, from the unreadable file to the editors, were run on 2026-12-08 the same way (kind 1.37.0, Chromium 159.0.8154.6, Playwright 1.65.2), with the page's zoom and its `dark` class read by the driver.

### The admin's policy file

A policy file sets the mode of the contexts its patterns match, whether `read-only` allows a port-forward, and which contexts' terminals go through the policy proxy.
Four contexts of the cluster, which one policy file sets apart:

```sh
seed=$TWIGO_BENCH_DIR/seeds/policy
mkdir -p $seed
cat > $seed/policy.json <<'EOF'
{
  "contexts": {
    "kind-policy-ro": "read-only",
    "kind-policy-guarded": "guarded",
    "kind-policy-proxied": "read-write",
    "kind-policy-direct": "read-write"
  },
  "readOnly": { "allowPortForward": false },
  "terminal": { "usePolicyProxy": ["kind-policy-proxied"] }
}
EOF
for c in ro guarded proxied direct; do w config set-context kind-policy-$c --cluster=$base --user=$base; done
```

Stop the command and start it again as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/policy pnpm --filter @twigo/desktop browser`.
Open each cluster.
The chip says `Read-only`, `Guarded`, `Read-write` and `Read-write`, and `$base` stays `Not marked`.
The chip's popover shows the mode as a word, with no choice, and says `kind-policy-ro in <the run's directory>/policy.json sets this. Twigo cannot change or unlock it.`; a person's choice cannot set a context aside from it.

| Context               | A Scale of the Deployment `ticker`, as in [Modes](#modes)                                                                                                                                                                | Forward on the Pod `web`, port 8080                                                                                                                                                                                                            |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kind-policy-ro`      | a toast: `kind-policy-ro is read-only by kind-policy-ro in <the run's directory>/policy.json, so Twigo did not send patch deployments/ticker/scale in twigo-smoke` and `policy.blocked`, with no `Unlock for 15 minutes` | a toast: `web:web is not forwarded: kind-policy-ro is read-only by kind-policy-ro in <the run's directory>/policy.json, so Twigo did not send get pods/web/portforward in twigo-smoke` and `policy.blocked`, since `allowPortForward` is false |
| `kind-policy-guarded` | `Scale deployment ticker in twigo-smoke to 2 on kind-policy-guarded?`, the `kubectl` it runs and `Type kind-policy-guarded to confirm`; `Cancel` sends nothing                                                           | the forward opens: `web:web → 8080 opened`, `Ready`, `localhost:8080 on 127.0.0.1 and ::1`                                                                                                                                                     |

A write on the two read-write contexts goes through, as on any read-write context; none was sent from them.
Without `allowPortForward: false` a read-only context forwards: `web:web → 8080 opened` and `Ready` on `kind-policy-ro`, with a policy file of the one entry `"kind-policy-ro": "read-only"`.
The forward on `kind-policy-guarded` holds 8080 until the run stops.

A terminal (``⌃` ``) of the two read-write contexts shows where the policy file's `terminal.usePolicyProxy` acts: type `echo $KUBECONFIG`.
On `kind-policy-proxied` it is `<the run's directory>/data/proxy/process-<n>.kubeconfig`, the policy proxy's.
On `kind-policy-direct` it is `<the run's directory>/data/terminals/<n>/kubeconfig`, then a colon and the path of the kubeconfig the host serves: the person's own.
The proxy asks nothing of a read-write context: a `kubectl create namespace` typed in the proxied terminal created the namespace with no question (2026-12-04, then deleted).
Undo: `for c in ro guarded proxied direct; do w config delete-context kind-policy-$c; done; rm -r $seed`.

### An unreadable policy file

A policy file that does not read leaves every context read-only, and every terminal and port-forward as the strictest reading says.
Three files that do not read:

```sh
seed=$TWIGO_BENCH_DIR/seeds/policy-unreadable
mkdir -p $seed
echo '{"contexts": {"kind-*": "readonly"}}' > $seed/policy.json
```

The same seed with `printf '{"contexts": {\n' > $seed/policy.json` is a file that ends too early, and with `rm $seed/policy.json; mkdir $seed/policy.json` a directory in its place.
Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/policy-unreadable pnpm --filter @twigo/desktop browser` and open any cluster.
The chip says `Read-only` on every context, `$base` included, and its popover has no choice and no unlock, only `<the run's directory>/policy.json cannot be read (<why>), so every context is read-only until an admin fixes it and Twigo restarts.`
The why is `it says something the policy file does not at line 1, column 34` for the first file, `it ends too early at line 2, column 0` for the second and `is a directory` for the third; it names no word of the file.
A forward on `web` says `web:web is not forwarded: <the context> is read-only because <the run's directory>/policy.json cannot be read, so Twigo did not send get pods/web/portforward in twigo-smoke` with `policy.blocked`, and a terminal's `$KUBECONFIG` is the proxy's.
Undo: `rm -r $seed`.

### An unreadable protection file, and Start Over…

The person's modes and types are in `protection.json`, which Twigo only writes itself.
One it cannot read keeps `read-only` every context the admin's policy file sets no mode for, and takes no change until the person starts over.

```sh
seed=$TWIGO_BENCH_DIR/seeds/protection-unreadable
mkdir -p $seed/data
echo '{{{' > $seed/data/protection.json
```

Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/protection-unreadable pnpm --filter @twigo/desktop browser`.
The page opens with a notification: `Twigo could not read protection.json, which holds the modes and types you set, so every context an admin's policy file sets no mode for is read-only until you start over, which moves that file aside, or restore it and restart Twigo`, `protection.unreadable`, `Start Over…`, `Reveal Log File` and `Report…`.
The chip of `$base` says `Read-only`; its popover shows Mode and Type as words and says `<the run's directory>/data/protection.json, which holds the modes and types you set, cannot be read (it is not JSON at line 1, column 2), so every context an admin's policy file sets no mode for is read-only until you start over, which moves it aside, or restore it and restart Twigo.`, with a `Start Over…` button.
`{"version": 2, "modes": {}, "environments": {}}` in the file gives `it is of a version this Twigo does not know`, and a directory in its place `is a directory`.
`Start Over…` in the popover asks `Start over without the modes and types you set?`: `It moves <the run's directory>/data/protection.json, which cannot be read (…), to <the run's directory>/data/protection.json.unreadable, in place of any file there.`, `Every context you marked before asks again: one that an admin's policy file or its kubeconfig locks keeps that lock, and any other asks what it is before its first write or exec.` and `Type protection.json to confirm`, with `Cancel` and `Start Over`.
After it a notification says `Started over without the modes and types you set` and the chip says `Not marked`.
The run's `data` holds `protection.json.unreadable`; the seed is as it was.
Undo: `rm -r $seed`.

### A state set aside

```sh
seed=$TWIGO_BENCH_DIR/seeds/state-unreadable
mkdir -p $seed/data
echo '{{{' > $seed/data/state.json
```

Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/state-unreadable pnpm --filter @twigo/desktop browser`.
The page opens with a notification: `Twigo could not read its saved state, so it started without it: the clusters you opened and your forwards are gone`, `state.set-aside`, `Reveal Log File` and `Report…`.
The run's `data` holds `state.json.unreadable` beside a new `state.json`.
Undo: `rm -r $seed`.

### An audit log that cannot open

A directory where the log goes makes the open fail:

```sh
seed=$TWIGO_BENCH_DIR/seeds/audit-unopenable
mkdir -p $seed/data/audit.jsonl
```

Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/audit-unopenable pnpm --filter @twigo/desktop browser`.
The page opens with a notification: `The audit log could not be opened, so Twigo records none of what it sends to a cluster`, `audit.off`, `Reveal Log File` and `Report…`.
Undo: `rm -r $seed`.

### A settings file that does not parse

```sh
seed=$TWIGO_BENCH_DIR/seeds/settings-unreadable
mkdir -p $seed/data
printf '{\n  "list.flash": false\n  "terminal.usePolicyProxy": false\n}\n' > $seed/data/settings.json
```

The comma after `false` is missing.
Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/settings-unreadable pnpm --filter @twigo/desktop browser`.
The page opens with a notification: `settings.json does not parse at line 2, column 22: until it can be read, Twigo keeps the settings it last read, or its defaults, and every new terminal goes through the policy proxy.`, `settings.unreadable`, `Open Settings (JSON)`, `Reveal Log File` and `Report…`; it quotes no word of the file.
Open the cluster `$base` and set its type to Development in the chip's popover, which makes it read-write, then open a terminal (``⌃⇧` ``): the chip says `Proxy · read-write`, its tooltip says `Twigo could not read terminal.usePolicyProxy in your settings for kind-twigo-review (the file, the setting's value or a section that may set it), so this terminal goes through the proxy.`, and `echo $KUBECONFIG` prints `<the run's directory>/data/proxy/process-<n>.kubeconfig`, the policy proxy's.
Press `Open Settings (JSON)` in the notification: a `settings.json` tab opens with one red squiggle under `"terminal.usePolicyProxy"` on line 3, and hovering it says `Expected comma` with its source `json(514)`, the key's words below, and `View Problem (⌥F8)` and `No quick fixes available` at its foot.
Put the comma in `<the run's directory>/data/settings.json`: the notification goes, the squiggle goes, the open tab shows the file's new text, and a new terminal of `$base` says `Your credentials`, while the one open stays as it started.
Undo: `rm -r $seed`.

### A setting whose value does not fit

```sh
seed=$TWIGO_BENCH_DIR/seeds/settings-invalid
mkdir -p $seed/data
printf '{\n  "forwards.onStart": "paused",\n  "terminal.usePolicyProxy": true\n}\n' > $seed/data/settings.json
```

Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/settings-invalid pnpm --filter @twigo/desktop browser`.
The page opens with a notification: `settings.json has a value that does not fit its key at line 2, column 23, which Twigo leaves out.`, `settings.invalid`, `Open Settings (JSON)`, `Reveal Log File` and `Report…`.
`forwards.onStart` stays at its default, `restore`, and `terminal.usePolicyProxy` is read: set the type of `$base` to Development and open a terminal, whose chip says `Proxy · read-write` and whose tooltip says `terminal.usePolicyProxy in your settings sends kind-twigo-review through the proxy.`
Press `Open Settings (JSON)` in the notification: the `settings.json` tab has one yellow squiggle under `"paused"`, and hovering it says `Value is not accepted. Valid values: "restore", "stopped", "none".` with the key's words below, `What the saved forwards of a cluster do when Twigo starts.`, which hovering `"forwards.onStart"` says alone.
Type `"stopped"` over `"paused"`: the squiggle goes, and hovering the value or the key says the key's words and below them `stopped: They come back stopped.`
Undo: `rm -r $seed`.

### A keybindings file with rules Twigo leaves out

```sh
seed=$TWIGO_BENCH_DIR/seeds/keybindings-invalid
mkdir -p $seed/data
cat > $seed/data/keybindings.json <<'JSON'
[
  { "key": "mod+alt+k", "command": "no.such.command" },
  { "key": "mod+alt+l", "command": "workbench.action.zoomIn", "when": "no.such.key" },
  { "key": "mod+++", "command": "workbench.action.zoomIn" },
  { "key": "mod+alt+j", "command": "workbench.action.zoomIn" }
]
JSON
```

Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/keybindings-invalid pnpm --filter @twigo/desktop browser`.
The page opens with a notification: `keybindings.json has 1 rule that Twigo leaves out, and 2 that name a command or a context key Twigo does not have, or a key the keyboard layout cannot type, which it keeps to apply once what they name is there: the others apply.`, `keybindings.invalid`, `Open Keyboard Shortcuts (JSON)`, `Reveal Log File` and `Report…`.
`⌘⌥J` zooms the page in (its CSS `zoom` goes from 1 to 1.1), which the fourth rule binds.
Press `Open Keyboard Shortcuts (JSON)`: a `keybindings.json` tab opens with three squiggles, and none under the fourth rule.
Hovering them, from the top, says `Twigo has no command by this name.` under `"no.such.command"`, `The when expression reads a context key Twigo does not have.` under `"no.such.key"`, and `The key is not a character, a key name or a physical key such as [Backquote].` under `"mod+++"`, each with the field's description below.
Type a character into the file: the squiggles go as the text is no longer the version Rust read, and come back when the text is saved (`⌘S`).
Delete the last `]` in `<the run's directory>/data/keybindings.json`: a notification says `Twigo cannot read keybindings.json, so it keeps the rules it last read, or none, until it can.` with the code `keybindings.unreadable`, and `⌘⌥J` zooms in again, to 1.2.
Undo: `rm -r $seed`.

### The two settings editors

```sh
seed=$TWIGO_BENCH_DIR/seeds/settings-editors
mkdir -p $seed/data
printf '{\n  // the look\n  "workbench.colorTheme": "dark",\n  "list.flash": false\n}\n' > $seed/data/settings.json
printf '[\n  { "key": "mod+alt+j", "command": "workbench.action.zoomIn" }\n]\n' > $seed/data/keybindings.json
```

Start the command as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/settings-editors pnpm --filter @twigo/desktop browser`.
The page opens dark, with no notification.
Run `Open Settings (JSON)` and `Open Keyboard Shortcuts (JSON)` from the command palette (`⌘⇧P`): each opens a tab named for its file, with a line above the text that says when Twigo reads the file and `Reveal File` at its right; `Save` (`⌘S`) and `Discard Changes` join it once the text is not the file's.
With the focus in the text, `⌘⇧P` and `Reveal` list `Preferences: Reveal File` beside `Help: Reveal Log File`; with the focus in the side bar, only the latter.
In `settings.json` put the caret on a new line inside the braces and type `"`: the completion lists `forwards.onStart` and `terminal.usePolicyProxy`, the keys the file does not set yet.
After `"list.flash": ` press `⌃Space`: it lists `false` and `true`.
In `keybindings.json` type `, "when": "edit` after the `command` and press `⌃Space`: the completion lists the public context keys that start so (`edit.answered`, `edit.applicable`, `edit.based`, …); in a `command` it lists the public commands, each also as its removal (`"-workbench.action.zoomIn"`, …).
Type `[{"command": "x"}]` over the whole text: a squiggle says `Missing property "key".` while the text is unsaved, as the core's reader would leave the rule out; `[{"key": "mod+k", "comand": "x"}]` gets two, `Missing property "command".` and `Property comand is not allowed.`, `[{}]` gets `Missing property "command".` and `[1]` `Incorrect type. Expected "object".`
Change `"dark"` to `"light"` in `settings.json` and press `⌘S`: the page turns light (`html` loses its `dark` class) and the file on disk holds the text as typed, comment and all; `"system"` follows the browser's colour scheme (`dark` under a dark one, not under a light one) and `"dark"` turns it dark again.
Type into `keybindings.json`, close the tab (`Close Editor`) and open it again: the text is there, and after a reload of the page too, with `Save` and `Discard Changes` in the line above it.
Write the file from outside (`printf … > <the run's directory>/data/keybindings.json`) while the tab has unsaved text: the tab shows `Changed on disk` with `Reload`, which takes the file's text, and `Keep mine`, which keeps the typed text so that `⌘S` is accepted and the file holds it; with no unsaved text the tab takes the file's text at once.
A save on its way is reached by holding the host's frames for the page (Playwright's `page.routeWebSocket` between the page and the host's socket, forwarding everything else): hold the answer to `user_file_save` and the messages of `settings.json`'s `user_file_watch`, press `⌘S` and type a character, then let the watch's messages through: the text stays unsaved, as typed, with no `Changed on disk`, since the version the watch brought is the save's own write.
Write the file from outside while the answer is still held: `Changed on disk` shows with `Reload` and `Keep mine` disabled, and `Discard Changes` too, so pressing them changes nothing; once the answer comes all three are enabled, the text typed during the save is still there, and `Keep mine` then `⌘S` writes it over the outside text.
Add `{ "key": "mod+alt+s", "command": "workbench.userFile.save" }` to the file from outside and type into `settings.json`: its `Save` shows `⌥⌘S`, which saves nothing while the focus is outside the tab, as on the side bar, and saves the file once it is in the editor.
Undo: `rm -r $seed`.

### An extension

An extension of the person's folder says where a kind stands, how its rows are doing and what its page says first; a second one is refused ([Writing an extension](extensions.md)).

```sh
seed=$TWIGO_BENCH_DIR/seeds/extensions
mkdir -p $seed/data/extensions/widgets $seed/data/extensions/broken
cat > $seed/data/extensions/widgets/extension.yaml <<'EOF'
title: Widgets
version: 0.1.0
twigo: ">=0.1"
summary: Whether each widget runs, and why one does not.
kinds:
  - group: review.example.com
    kind: Widget
    resource: widgets
    versions: [v1]
    place: { group: Widgets, title: My widgets }
    health: "${cells.Phase == 'Running' ? 'healthy' : cells.Phase == 'Starting' ? 'pending' : cells.Phase.lowerAscii()}"
    overview:
      sentence: "It is ${object.status.phase.lowerAscii()}"
      vitals:
        - { label: Gadgets, value: "${object.spec.gadgets}" }
      findings:
        - when: "${object.status.phase == 'Failing'}"
          tone: danger
          title: Its gadgets do not start
          message: "${object.status.message}"
      sections:
        - title: Settings
          fields:
            - { label: Address, value: { code: "${object.spec.address}" } }
EOF
sed 's/^title:/titel:/' $seed/data/extensions/widgets/extension.yaml > $seed/data/extensions/broken/extension.yaml
k apply -f - <<'EOF'
apiVersion: apiextensions.k8s.io/v1
kind: CustomResourceDefinition
metadata: { name: widgets.review.example.com }
spec:
  group: review.example.com
  scope: Namespaced
  names: { plural: widgets, singular: widget, kind: Widget }
  versions:
    - name: v1
      served: true
      storage: true
      schema: { openAPIV3Schema: { type: object, x-kubernetes-preserve-unknown-fields: true } }
      additionalPrinterColumns: [{ name: Phase, type: string, jsonPath: .status.phase }]
EOF
k wait --for=condition=Established crd/widgets.review.example.com
k apply -f - <<'EOF'
apiVersion: v1
kind: List
items:
  - apiVersion: review.example.com/v1
    kind: Widget
    metadata: { name: anvil, namespace: review-rbac }
    spec: { gadgets: 3, address: "anvil:80" }
    status: { phase: Running }
  - apiVersion: review.example.com/v1
    kind: Widget
    metadata: { name: bolt, namespace: review-rbac }
    spec: { gadgets: 2, address: "bolt:80" }
    status: { phase: Starting }
  - apiVersion: review.example.com/v1
    kind: Widget
    metadata: { name: cog, namespace: review-rbac }
    spec: { gadgets: 1 }
    status: { phase: Failing, message: no gadget answered }
  - apiVersion: review.example.com/v1
    kind: Widget
    metadata: { name: dial, namespace: review-rbac }
    spec: { gadgets: 0, address: "dial:80" }
    status: { phase: Lost }
EOF
```

Stop the command and start it again as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/extensions pnpm --filter @twigo/desktop browser`.
Open the cluster `$base`: over `Workloads` the side bar has the caption `Widgets` with `My widgets 4`.
Its list has `cog`, `bolt`, `anvil` and `dial` in this order, `All 4`, `Failing 1`, `Pending 1` and `Healthy 1`, and before them `Health unknown for 1 row`, whose tooltip says `Widgets: "lost" is not failing, pending, healthy or finished`.
A click on `cog` shows `It is failing`, `Gadgets 1`, and in its Diagnostics `Its gadgets do not start` with `no gadget answered`, then `The Widgets extension failed on this object` with `overview.sections[0].fields[0].value.code: No such key: address`; it has no `Settings`, which `anvil` has.
`Extensions` in the commands (`⇧⌘P`) opens the page of the two, under `Installed`: `broken` says `line 1:`, that it does not know the field `titel` and which it does, and `Widgets 0.1.0` the title `My widgets` and `Your own file`.
A click on `Widgets` opens its page: its summary, the first six of its objects from the worst, what `cog`'s page says, and a link `My widgets`.
Write `titel` for `title` on the first line of `<the run's directory>/data/extensions/widgets/extension.yaml`: the caption goes at once, the kind stands under `Custom Resources`, and the open list has no health; put it back, and they come again.
Undo: `k delete crd widgets.review.example.com; rm -r $seed`.

### An extension's actions

What an extension lets a person do with an object: the command on its page, on a row of a table and over marked rows, the dialog that asks, and the toast of a run.
It goes on from [An extension](#an-extension), with its widgets in the cluster and its seed not removed:

```sh
seed=$TWIGO_BENCH_DIR/seeds/actions
mkdir -p $seed/data/extensions
cp -R $TWIGO_BENCH_DIR/seeds/extensions/data/extensions/widgets $seed/data/extensions/
cat >> $seed/data/extensions/widgets/extension.yaml <<'EOF'
        - title: Addresses
          table:
            columns: [Address]
            rows:
              - each: "${object.spec.?addresses.orValue([])}"
                cells: ["${item}"]
                actions: [{ action: move, title: Move Here, inputs: { address: "${item}" } }]
    actions:
      - name: move
        title: Move
        icon: sync
        pinned: true
        many: true
        when: "${!has(object.spec.moving)}"
        inputs:
          - { name: address, title: Address, text: "${object.spec.?address.orValue('')}" }
          - { name: wipe, title: Wipe, flag: false }
        note: "${inputs.wipe ? 'Its gadgets are lost.' : ''}"
        destructive: "${inputs.wipe}"
        patch:
          spec: { address: "${inputs.address}", moving: true, wipe: "${inputs.wipe}" }
        follow:
          running: Waiting for the controller
          done: "${!has(object.spec.moving)}"
EOF
k patch widgets.review.example.com anvil -n review-rbac --type=merge -p '{"spec":{"addresses":["anvil:81"]}}'
```

Stop the browser mode's command and start it again as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/actions pnpm --filter @twigo/desktop browser`.

Open the cluster `$base`, click `My widgets` in the side bar and `anvil` in the list: its details have `Move…` before `More`.
`Move…` asks what the context is, which a fresh host does not know: answer `Development`.
The dialog says `Move: widget anvil in review-rbac on kind-twigo-review`, has `Address` and `Wipe` on the left, `Writes to Widget anvil 2 lines` with `+ moving: true` and `+ wipe: false` on the right, and the kubectl command under them.
Turn `Wipe` on: `+ wipe: true`, `Widgets extension: Its gadgets are lost.` and `Type anvil to confirm` come, and `Move` waits for the name.
Press `Escape`, open `Addresses`, and from the `…` of its row `anvil:81` choose `Move Here…`: the same dialog with `Address` `anvil:81`, and `- address: anvil:80` and `+ address: anvil:81` among its lines.
`Move` runs it: the bottom of the side bar says `Move: widget anvil: Waiting for the controller` and `Move…` leaves the details, until `k patch widgets.review.example.com anvil -n review-rbac --type=merge -p '{"spec":{"moving":null}}'` brings the toast `Move: widget anvil finished` and the button back.
Mark `anvil` and `bolt`: the bar over them has `Move…`, whose dialog says `Move: 2 widgets in review-rbac on kind-twigo-review` and holds the lines of each.
The page of `Widgets` under `Extensions` says `Can change My widgets`, `Move`.
Undo: `rm -r $seed`, and the undo of [An extension](#an-extension).

### The store of extensions

The host reads the store's index from the address in `TWIGO_EXTENSIONS_INDEX`, so a store of two extensions can be served from this machine.
It goes on from [An extension](#an-extension), with its widgets in the cluster and its seed not removed:

```sh
store=$TWIGO_BENCH_DIR/store site=$TWIGO_BENCH_DIR/site
mkdir -p $store/widgets/examples $site
cp $TWIGO_BENCH_DIR/seeds/extensions/data/extensions/widgets/extension.yaml $store/widgets/
cp -R crates/twigo-extension/tests/extensions/cluster-api $store/
cat > $store/widgets/examples/anvil.yaml <<'EOF'
object:
  apiVersion: review.example.com/v1
  kind: Widget
  metadata: { name: anvil, namespace: review-rbac }
  spec: { gadgets: 3, address: "anvil:80" }
  status: { phase: Running }
cells: { Name: anvil, Phase: Running }
EOF
cargo run -p twigo-extension -- check --update $store/widgets
cargo run -p twigo-extension -- index $store > $site/index.json
python3 -m http.server 8099 --bind 127.0.0.1 --directory $site
```

Stop the browser mode's command and start it again as `TWIGO_EXTENSIONS_INDEX=http://127.0.0.1:8099/index.json pnpm --filter @twigo/desktop browser`.

- **The link over a list.**
  Open the cluster `$base` and type `:widgets` in Go to: the list says `Extension for Widgets` before `4 widgets`, and narrowing the window takes the link away first.
  A click on it opens the Extensions page, and the list, opened again, says `4 widgets` alone.
- **The page.**
  Under `For` and the cluster's name stands `Widgets` with its summary, `Install` and `Details`, and beside them `My widgets 4`, `1 failing`, `1 pending` and four rows, `cog` with `It is failing` first; under `For other clusters` stands `Cluster API`.
  `Details` of `Widgets` shows the same objects and what `cog`'s page says; the page of `Cluster API` shows its examples, marked `Example`.
  A text in the search that nothing has says `No extension matches`.
- **Install and Remove.**
  `Install` on the card changes it to `Installed` and `Open My widgets` where it stands, the side bar gets the caption `Widgets`, and `<the run's directory>/data/extensions.json` holds the extension.
  `Remove` on its page takes all of it back.
- **An update.**
  Install `Widgets`, copy `<the run's directory>/data/extensions.json` to `$TWIGO_BENCH_DIR/seeds/store/data/`, write `version: 0.2.0` into `$store/widgets/extension.yaml`, write the index again and start the command again with `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/store` beside the index's variable: under `Installed`, `Widgets 0.1.0` says `0.2.0 is out` with `Update`, which makes it `Widgets 0.2.0`.
- **A store that cannot be read.**
  Stop the server and start the command again: the page says `Twigo could not read the store of extensions:` with the address and `Connection refused`, `extensions.unreachable`, and `Try again`, which offers the two once the server runs again; what is installed stays above it.

Undo: stop the server; `rm -r $TWIGO_BENCH_DIR/store $TWIGO_BENCH_DIR/site $TWIGO_BENCH_DIR/seeds/store`, and the undo of [An extension](#an-extension).

### The Tree view

All an object owns, on a canvas and as branches: alike objects in one stack, an object that two own, a loop of owners, a health that cannot be told and a kind that cannot be read ([ARCHITECTURE 4.3](ARCHITECTURE.md#43-editor-model)).

```sh
seed=$TWIGO_BENCH_DIR/seeds/tree
mkdir -p $seed/data/extensions/parts
cat > $seed/data/extensions/parts/extension.yaml <<'EOF'
title: Parts
version: 0.1.0
twigo: ">=0.1"
summary: What a part is made of.
kinds:
  - group: review.example.com
    kind: Part
    resource: parts
    versions: [v1]
    place: { group: Parts, title: Parts }
    health: "${cells.Size == 7 ? cells.Missing : (cells.Ready == 'True' ? 'healthy' : 'pending')}"
    owns:
      - { group: review.example.com, kind: Part }
      - { group: "", kind: ConfigMap }
EOF
k apply -f - <<'EOF'
apiVersion: apiextensions.k8s.io/v1
kind: CustomResourceDefinition
metadata: { name: parts.review.example.com }
spec:
  group: review.example.com
  scope: Namespaced
  names: { plural: parts, singular: part, kind: Part }
  versions:
    - name: v1
      served: true
      storage: true
      schema: { openAPIV3Schema: { type: object, x-kubernetes-preserve-unknown-fields: true } }
      additionalPrinterColumns:
        - { name: Ready, type: string, jsonPath: .status.ready }
        - { name: Size, type: integer, jsonPath: .spec.size }
EOF
k wait --for=condition=Established crd/parts.review.example.com
for spec in engine:True:1 piston:True:1 valve:False:7 nut:True:1 screw:True:1; do
  IFS=: read -r part ready size <<<"$spec"
  k apply -f - <<EOF
apiVersion: review.example.com/v1
kind: Part
metadata: { name: $part, namespace: review-rbac }
spec: { size: $size }
status: { ready: "$ready" }
EOF
done
k -n review-rbac create configmap seal --from-literal=a=b
by() { printf '{"apiVersion":"review.example.com/v1","kind":"Part","name":"%s","uid":"%s","controller":%s}' $1 $(k -n review-rbac get part $1 -o jsonpath='{.metadata.uid}') $2; }
owned() { k -n review-rbac patch $1 --type=merge -p "{\"metadata\":{\"ownerReferences\":[$2]}}"; }
owned part/piston "$(by engine true)"
owned part/valve "$(by engine true)"
owned configmap/seal "$(by piston true),$(by valve false)"
owned part/nut "$(by screw true)"
owned part/screw "$(by nut true)"
k create clusterrole review-parts --verb=get,list,watch --resource=parts.review.example.com,customresourcedefinitions.apiextensions.k8s.io,namespaces
k create clusterrolebinding review-parts --clusterrole=review-parts --serviceaccount=review-rbac:parts
k -n review-rbac create serviceaccount parts
w config set-credentials parts --token=$(k -n review-rbac create token parts --duration 8h)
w config set-context kind-parts-only --cluster=$base --user=parts
```

Stop the command and start it again as `TWIGO_DEVHOST_SEED=$TWIGO_BENCH_DIR/seeds/tree pnpm --filter @twigo/desktop browser`.
Open the cluster `$base`; its side bar has `Parts`, whose list is `engine`, `nut`, `piston`, `screw` and `valve`.

1. Open `engine`, then `Tree`: the cards `engine`, `piston` with `Healthy`, `valve` and `seal`, the last two with no word, and `seal` once, with a line from `piston` and one from `valve`.
   At the bottom, `Health unknown for 1 part` over `Parts: No such key: Missing`.
2. In the list of `Parts` select `engine` and choose `Tree` in its details: `engine`, under it `piston` with `Healthy` and `valve`, and `seal` under `piston` alone, then the same two lines.
   Right after, the icon `Open in an editor` shows the tab of `engine` on its canvas.
3. Open `nut`, then `Tree`: `screw` with `controller` on the left of `nut`, and `screw` again with `Healthy` on its right.
4. Open the Deployment `bench`, then `Tree`: `bench`, its ReplicaSet with `5000/5000`, and a stack, `5,000 pods`, which a click opens and another folds.
   The details of `bench` have the same three as branches, and a click on the stack opens it there too.
5. Open the cluster `kind-parts-only`, then `engine` from its `Parts`, then `Tree`: no `seal`, and at the bottom `ConfigMap: You may not watch configmaps.` with `server.forbidden` over the health's lines.
   The details say the same under the branches.

Undo: `k delete crd parts.review.example.com; k delete clusterrole review-parts; k delete clusterrolebinding review-parts; k -n review-rbac delete serviceaccount parts; w config delete-context kind-parts-only; w config delete-user parts; rm -r $seed`.
`seal` goes with the parts that own it.

## States no recipe reaches

| State                                | Why, and what it would take                                                                                                                                                                                                                                                                                                                    |
| ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| the panic's dialog                   | It is the app's native sheet, and the host has no window ([A panic](#a-panic)).                                                                                                                                                                                                                                                                |
| a rollback's `unchanged`             | Only an address reaches it, `diff/rollback` for the revision the workload runs: the pick disables the current revision and its row's menu has no `Roll Back to This Revision…`.                                                                                                                                                                |
| `relisting`                          | No recipe found: it follows a watch whose `resourceVersion` the server no longer holds, and a pause and a resume went from `No updates · reconnecting` straight back to a plain list.                                                                                                                                                          |
| `Waiting for a stream slot`          | A context holds 1,000 watches on connections of their own ([ARCHITECTURE 3.2](ARCHITECTURE.md#32-upstreams-what-is-watched)), so the 26 lists that reached it with 24 take 26 of them, by count, not run again; a person allowed about 350 namespaces with the home open would reach it, three kinds of 350 parts each, a setup not built yet. |
| a settings file with no cluster open | `Open Settings (JSON)` and `Open Keyboard Shortcuts (JSON)` warn that the file needs a cluster, since it opens as a tab, and offer to reveal it; `Close Cluster` is off for the last cluster (ARCHITECTURE 4.2) and no other way to leave every cluster was tried, so only the unit tests reach it.                                            |

Not tried yet: a person who may list namespaces and read one (`1 of 12 namespaces`), several approvals at once or one withdrawn, a terminal's offer to move a tool's kubeconfig entries, a login shell whose environment times out, `sh` as the terminal's shell, a forward `reconnecting` behind a Deployment, and a Helm release's states.
