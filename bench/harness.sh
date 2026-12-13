#!/usr/bin/env bash
# Usage: bench/harness.sh [--pods 5000|20000|50000] [kubeconfig]
#
# ARCHITECTURE 3.8's metrics at 5,000 pods (the default), 20,000 or 50,000, on macOS. Builds the
# app's bench mode in release, runs the churn generator at 100 changes/s on the fixture's 5,000 hot
# pods against a kwok cluster, launches the app with TWIGO_BENCH and the cluster's kubeconfig as
# TWIGO_KUBECONFIG, and samples its memory with the pod list open and its CPU with the window on
# screen and hidden. The window is then shown again for the keys and filters, which come after
# every judged measure. At 5,000 pods, then, with a shell in a pod, a port-forward and a terminal
# open, which the app opens through its own commands, it samples the core's CPU while the terminal
# watches the pods through the policy proxy and straight to the cluster, and the sessions again
# once that watch is stopped. At 20,000 and 50,000 it stops the churn instead and runs the cases,
# each a fresh launch of the app with TWIGO_BENCH_CASE: five, the admin's list of five
# namespaces, reader-30, reader-100 and reader-300, the list of a ServiceAccount that may read
# that many, deployments, the admin's Deployments list of every namespace, home, the admin's
# space with its home held for a minute, and background, a copy of the admin's context opened as a
# space and left behind the first's home while the window is hidden for 3 minutes, and palette,
# ⌘P opened on the home twice; the report shows them and never judges them. Last it reads WebKit's
# own record of the full run's page, each change of its activity state, from the unified log into
# activity.ndjson, which the report reads how long the page was visually idle from, and prints the
# report. Without a kubeconfig it creates the cluster (bench/cluster.sh up bench with the nodes the
# count needs, then twigo-bench fixture apply) and deletes it at the end; a given one must be the
# fixture for the count already, which twigo-bench fixture check says first. The terminal runs the
# kubectl of PATH. report.json and the files it is built from land in $TWIGO_BENCH_DIR/harness.
set -euo pipefail

RATE=100
SETTLE=10
MEMORY_SAMPLES=5
MEMORY_EVERY=2
VISIBLE_SETTLE=5
VISIBLE_SAMPLE=20
IDLE_SETTLE=5
IDLE_SAMPLE=30
# As many as the driver's HIDDEN_S (apps/desktop/bench/background.ts) less IDLE_SETTLE and the time
# the samples take.
BACKGROUND_SAMPLE=180
# As the driver's BACKGROUND_SUFFIX.
BACKGROUND_SUFFIX=-background
# As many as the driver's WATCHES (apps/desktop/bench/sessions.ts).
WINDOWS=4
SESSIONS_NAMESPACE=bench-sessions
FORWARD_PORT=8080
# As many as the driver's CASES (apps/desktop/bench/case.ts).
CASES="five reader-30 reader-100 reader-300 deployments home background palette"
READERS_NAMESPACE=bench-readers

usage() {
  echo "usage: $0 [--pods 5000|20000|50000] [kubeconfig]" >&2
  exit 2
}

pods=5000
given=
while [ $# -gt 0 ]; do
  case $1 in
    --pods)
      [ $# -ge 2 ] || usage
      pods=$2
      shift 2
      ;;
    -*) usage ;;
    *)
      [ -z "$given" ] || usage
      given=$1
      shift
      ;;
  esac
done
case $pods in
  5000 | 20000 | 50000) ;;
  *)
    echo "the report has a column for 5000, 20000 and 50000 pods, not for $pods" >&2
    exit 2
    ;;
esac
[ "$(uname -s)" = Darwin ] || { echo "the harness runs on macOS only so far" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
base=${TWIGO_BENCH_DIR:?set TWIGO_BENCH_DIR to a temporary directory}
out=$base/harness
target=${CARGO_TARGET_DIR:-$root/target}
tool=$target/release/twigo-bench
rm -rf "$out"
mkdir -p "$out"
kubectl_path=$(command -v kubectl) || { echo "the terminal runs kubectl from PATH, and there is none" >&2; exit 2; }
if [ "$pods" = 5000 ]; then
  command -v curl >/dev/null || { echo "the harness reads the forward with curl, and there is none" >&2; exit 2; }
fi

created=
app=
churn=
sessions_kubeconfig=
# The directory the phase that runs writes into and waits on: the run's, or a case's.
work=$out
stop_wait() {
  i=0
  while kill -0 "$1" 2>/dev/null; do
    [ "$i" -ge 15 ] && return 1
    i=$((i + 1))
    sleep 1
  done
}
cleanup() {
  # A background job inherits SIGINT ignored until tokio installs its handler,
  # so a churn stuck before that only stops on SIGTERM.
  if [ -n "$churn" ]; then
    kill -INT "$churn" 2>/dev/null || true
    stop_wait "$churn" || kill -TERM "$churn" 2>/dev/null || true
    wait "$churn" 2>/dev/null || true
  fi
  if [ -n "$app" ]; then kill "$app" 2>/dev/null || true; fi
  rm -f "$work/kubeconfig" "$work/kubeconfig.json"
  if [ -n "$sessions_kubeconfig" ] && [ -z "$created" ]; then
    kubectl --kubeconfig "$sessions_kubeconfig" delete namespace "$SESSIONS_NAMESPACE" \
      --ignore-not-found --timeout=90s >&2 || true
  fi
  if [ -n "$created" ]; then "$root/bench/cluster.sh" down bench >&2 || true; fi
}
trap cleanup EXIT

# The fixture command is part of the tool, so it is built before a cluster is made for it.
echo "building the bench tool in release" >&2
cargo build --manifest-path "$root/Cargo.toml" --release -p twigo-bench >&2

if [ -z "$given" ]; then
  created=1
  # 1,000 pods a node, and a fifth more nodes than the pods need.
  nodes=$(((12 * pods + 9999) / 10000))
  [ "$nodes" -ge 10 ] || nodes=10
  TWIGO_BENCH_NODES=$nodes "$root/bench/cluster.sh" up bench 1.37 >&2
  kubeconfig=$base/bench/kubeconfig
else
  kubeconfig=$given
fi

kubeconfig=$(cd "$(dirname "$kubeconfig")" && pwd)/$(basename "$kubeconfig")
k() { kubectl --kubeconfig "$kubeconfig" "$@"; }

if [ -n "$created" ]; then
  fixture=$("$tool" fixture apply --kubeconfig "$kubeconfig" --pods "$pods") ||
    { echo "twigo-bench fixture apply failed" >&2; exit 1; }
else
  fixture=$("$tool" fixture check --kubeconfig "$kubeconfig" --pods "$pods") ||
    { echo "$kubeconfig is not the fixture for $pods pods: twigo-bench fixture apply makes it so" >&2; exit 1; }
fi

# The sum of a series of the API server's /metrics, which prints large values as 3.4e+09.
apiserver_metric() {
  k get --raw /metrics |
    awk -v name="$1" '$0 ~ ("^" name "[{ ]") { sum += $NF; found = 1 }
      END { if (!found) exit 1; printf "%.0f\n", sum }'
}

# The pod the app opens a shell in runs on kind's node, from the image the node holds, so that
# nothing is pulled: it has bash and no other command, so it sleeps by reading a coprocess that
# never writes (crates/twigo-sessions/tests/live/logs.rs). The forward reaches CoreDNS's health
# port, which answers over HTTP.
# A pod that does not start fails the sessions only, so it is kept for them (`shell_failed`) and the
# budgets are measured all the same.
shell_pod() {
  # A run that was killed, or whose clean-up timed out, leaves the namespace behind.
  k delete namespace "$SESSIONS_NAMESPACE" --ignore-not-found --timeout=120s >&2 || return 1
  k create namespace "$SESSIONS_NAMESPACE" >&2 || return 1
  for _ in $(seq 1 60); do
    k -n "$SESSIONS_NAMESPACE" get serviceaccount default >/dev/null 2>&1 && break
    sleep 1
  done
  k -n "$SESSIONS_NAMESPACE" apply -f - >&2 <<YAML || return 1
apiVersion: v1
kind: Pod
metadata:
  name: shell
spec:
  nodeName: $node
  terminationGracePeriodSeconds: 0
  containers:
    - name: shell
      image: $image
      imagePullPolicy: Never
      command:
        - sh
        - -c
        - 'coproc S { read; }; while :; do read -t 3600 -u "\${S[0]}"; done'
YAML
  k -n "$SESSIONS_NAMESPACE" wait --for=condition=Ready pod/shell --timeout=120s >&2
}
shell_failed=
sessions=
if [ "$pods" = 5000 ]; then
  node=$(k get nodes -l node-role.kubernetes.io/control-plane -o jsonpath='{.items[0].metadata.name}')
  image=$(k get node "$node" -o jsonpath='{.status.images[*].names[*]}' |
    tr ' ' '\n' | grep -m1 '^docker.io/kindest/local-path-helper:')
  [ -n "$image" ] || { echo "$node holds no docker.io/kindest/local-path-helper image" >&2; exit 1; }
  forward_pod=$(k -n kube-system get pods -l k8s-app=kube-dns -o jsonpath='{.items[0].metadata.name}')
  sessions_kubeconfig=$kubeconfig
  shell_pod || shell_failed="the pod shell in $SESSIONS_NAMESPACE was not made ready (kubectl's error is on the harness's stderr)"
  sessions=$(jq -cn --arg namespace "$SESSIONS_NAMESPACE" --arg forward "$forward_pod" \
    --argjson port "$FORWARD_PORT" --arg kubectl "$kubectl_path" --arg kubeconfig "$kubeconfig" \
    '{shell: {namespace: $namespace, pod: "shell", container: "shell"},
      forward: {namespace: "kube-system", pod: $forward, port: $port},
      kubectl: $kubectl, kubeconfig: $kubeconfig}')
fi

if ! (cd "$root" && pnpm tauri build --no-bundle --features bench \
  --config src-tauri/tauri.bench.conf.json) >"$out/build.log" 2>&1; then
  tail -40 "$out/build.log" >&2
  exit 1
fi
if [ "$pods" = 5000 ]; then
  cargo run --manifest-path "$root/Cargo.toml" --release -p twigo-policy --example gate_cost \
    >"$out/gate-cost.json" 2>"$out/gate-cost.log" || { cat "$out/gate-cost.log" >&2; exit 1; }
fi

commit=$(git -C "$root" rev-parse --short HEAD)
git -C "$root" diff --quiet HEAD || commit="$commit, with uncommitted changes"
memory=$(($(sysctl -n hw.memsize) / 1073741824))
cpu=$(sysctl -n machdep.cpu.brand_string)
os_version=$(sw_vers -productVersion)
date=$(date -u +%Y-%m-%dT%H:%MZ)
client=$("$kubectl_path" version --client -o json | jq -r .clientVersion.gitVersion)
storage=$(apiserver_metric apiserver_storage_size_bytes)
resident=$(apiserver_metric process_resident_memory_bytes)
jq -n --arg date "$date" --arg machine "$cpu, $memory GB" --arg os "macOS $os_version" \
  --arg commit "$commit" --arg build release --arg kubectl "$client" --argjson pods "$pods" \
  --argjson fixture "$fixture" --argjson storage "$storage" --argjson resident "$resident" \
  '{date: $date, machine: $machine, os: $os, commit: $commit, build: $build, kubectl: $kubectl,
    pods: $pods, fixture: $fixture, apiserver_storage_size_bytes: $storage,
    apiserver_resident_memory_bytes: $resident}' \
  >"$out/run.json"

"$tool" churn --kubeconfig "$kubeconfig" --rate "$RATE" --log "$out/churn.jsonl" \
  >"$out/churn.json" 2>"$out/churn.log" &
churn=$!

# Once the churn is stopped nothing is left to watch.
churn_alive() {
  [ -n "$churn" ] || return 0
  if ! kill -0 "$churn" 2>/dev/null; then
    tail -20 "$out/churn.log" >&2
    fail "the churn generator exited"
  fi
}

# The driver writes failure.json when a phase the report judges failed, which stops the run whenever
# it comes, and sessions-failure.json when a step of the sessions did. Past the idle sample the judged
# rows are measured and on disk (webview.json is written before the window hides), so a failure of
# the sessions' part is kept in sessions-failure.json and reported with them, where before it stopped
# the run (`tolerate` is `sessions`), and so is a wait for the keys and the filter, which touches.json
# holds: what it finds goes to touches-failure.json for their rows to tell (`tolerate` is `touches`).
# A case is never judged, so its failure, the driver's or the harness's, is kept in its own
# failure.json, which the report shows, and the next case runs (`tolerate` is `case`).
tolerate=

fail() {
  echo "$1" >&2
  local file
  case $tolerate in
    sessions) file=sessions-failure.json ;;
    touches) file=touches-failure.json ;;
    case) file=failure.json ;;
    *) exit 1 ;;
  esac
  [ -e "$work/$file" ] || jq -n --arg message "$1" '{message: $message}' >"$work/$file"
  return 1
}

no_failure() {
  if [ -e "$work/failure.json" ]; then
    cat "$work/failure.json" >&2
    echo >&2
    [ "$tolerate" = case ] || exit 1
    return 1
  fi
  if [ -e "$work/sessions-failure.json" ]; then
    cat "$work/sessions-failure.json" >&2
    echo >&2
    [ -n "$tolerate" ] || exit 1
    return 1
  fi
}

left=30
until [ -s "$out/churn.jsonl" ]; do
  churn_alive
  left=$((left - 1))
  if [ "$left" -le 0 ]; then
    echo "the churn generator logged no change within 30 s" >&2
    exit 1
  fi
  sleep 1
done

# The bench build has an identifier of its own, so its window state and its state start fresh
# here and the user's Twigo keeps its own and its single-instance lock: a pod list the last run
# left open would subscribe before the driver opens it.
bench_data="$HOME/Library/Application Support/io.twigo.ide.bench"
# Starts the app with the environment in "$@", for the phase that writes into $work. The
# webview's variables are not the shell's: a run is what it is told, whatever was exported.
launch_app() {
  rm -f "$bench_data/.window-state.json" "$bench_data/state.json"
  env -u TWIGO_BENCH_CASE -u TWIGO_BENCH_SESSIONS TWIGO_BENCH="$work" "$@" \
    "$tool" launch "$target/release/twigo" >"$work/app.log" 2>&1 &
  app=$!
}
# The terminal's login shell reads no startup file of the person's, which an empty ZDOTDIR gives it,
# so that what it prints and runs is the same on every Mac.
mkdir -p "$out/zdotdir"
full=(TWIGO_KUBECONFIG="$kubeconfig" ZDOTDIR="$out/zdotdir")
[ -z "$sessions" ] || full+=(TWIGO_BENCH_SESSIONS="$sessions")
launch_app "${full[@]}"
full_app=$app

# The webview writes failure.json and then idle-sessions.json, so a failure is checked after the
# file too.
wait_for() {
  local file=$1 left=$2
  while :; do
    if [ -e "$work/$file" ]; then
      no_failure || return 1
      return 0
    fi
    no_failure || return 1
    churn_alive || return 1
    if ! kill -0 "$app" 2>/dev/null; then
      tail -20 "$work/app.log" >&2
      fail "the app quit before writing $file" || return 1
    fi
    left=$((left - 1))
    if [ "$left" -le 0 ]; then
      fail "no $file within $2 s" || return 1
    fi
    sleep 1
  done
}

take() {
  "$tool" sample "$app" >"$work/$1" || fail "the app could not be sampled for $1, it has quit"
}

# Five samples of the app once it has settled, into $1-1.json to $1-5.json. The steps of this
# function and of cpu_sample end in `|| return 1` since bash runs a function that an `||` list
# calls with errexit off.
memory_samples() {
  local n
  sleep "$SETTLE"
  for n in $(seq 1 "$MEMORY_SAMPLES"); do
    [ "$n" -eq 1 ] || sleep "$MEMORY_EVERY"
    no_failure || return 1
    take "$1-$n.json" || return 1
  done
}

# Two samples of the app, the first $1 s after the call and the second $2 s later: $3-start.json
# and $3-end.json, and with a $4 the API server's /metrics beside each, $4-start.txt and
# $4-end.txt.
cpu_sample() {
  sleep "$1"
  [ -z "${4:-}" ] || metrics "$4-start" || return 1
  take "$3-start.json" || return 1
  sleep "$2"
  take "$3-end.json" || return 1
  [ -z "${4:-}" ] || metrics "$4-end" || return 1
}

# The API server's /metrics into $work/$1.txt.
metrics() {
  k get --raw /metrics >"$work/$1.txt" || fail "the API server's metrics could not be read"
}

echo "app running, its window at the screen's left edge; keep the screen unlocked" >&2
# What the API server has counted, for the gate's share of the core's CPU over the steady phase,
# which only a run of 5,000 pods has.
snapshot() {
  [ "$pods" = 5000 ] || return 0
  "$tool" sample "$app" >"$out/steady-$1.json"
  k get --raw /metrics >"$out/apiserver-$1.txt"
}
wait_for steady.json 180
snapshot start
memory_samples memory
wait_for visible.json 120
snapshot end
cpu_sample "$VISIBLE_SETTLE" "$VISIBLE_SAMPLE" visible
[ ! -e "$out/idle.json" ] || fail "the window hid before the visible sample ended"
wait_for idle.json 180
cpu_sample "$IDLE_SETTLE" "$IDLE_SAMPLE" idle
churn_alive
# A page that never turned hidden is reported 90 s after the hide, and that stops the run.
wait_for hidden.json 120
# The window is shown again after the idle sample, still under churn, and the driver presses its
# keys and filters and writes touches.json. The run goes on without it, at every size: what the wait
# finds is kept for the report's rows of the keys and the filter, and an app that is still there is
# stopped below.
tolerate=touches
wait_for touches.json 120 || true
tolerate=

sessions_phase() {
  local port status n
  [ -z "$shell_failed" ] || { fail "$shell_failed" || return 1; }
  echo "the window is back; the app opens a shell, a port-forward and a terminal" >&2
  wait_for sessions.json 180 || return 1
  port=$(jq -r .forward.local "$out/sessions.json") || return 1
  status=$(curl -sS --max-time 10 -o "$out/forward-read.body" -w '%{http_code}' \
    "http://127.0.0.1:$port/health") || {
    fail "the forward on localhost:$port does not answer" || return 1
  }
  [ "$status" = 200 ] || { fail "the forward answers HTTP $status, not 200" || return 1; }
  jq -n --argjson status "$status" --argjson bytes "$(wc -c <"$out/forward-read.body")" \
    '{status: $status, bytes: $bytes}' >"$out/forward-read.json" || return 1
  for n in $(seq 1 "$WINDOWS"); do
    wait_for "watch-$n.json" 120 || return 1
    cpu_sample "$VISIBLE_SETTLE" "$VISIBLE_SAMPLE" "window-$n" || return 1
    if [ -e "$out/watched-$n.json" ]; then
      fail "watch window $n ended before its sample did" || return 1
    fi
  done
  # The sessions' rows are sampled once the driver has stopped the watch and the shell is back at
  # its prompt: nothing runs in them.
  wait_for stopped.json 60 || return 1
  memory_samples sessions-memory || return 1
  cpu_sample "$VISIBLE_SETTLE" "$VISIBLE_SAMPLE" sessions-visible || return 1
  [ ! -e "$out/idle-sessions.json" ] ||
    fail "the window hid before the sessions' visible sample ended" || return 1
  wait_for idle-sessions.json 180 || return 1
  cpu_sample "$IDLE_SETTLE" "$IDLE_SAMPLE" idle-sessions || return 1
}

if [ "$pods" = 5000 ]; then
  tolerate=sessions
  sessions_phase || true
  tolerate=
fi
# The judged rows are on disk, so the report is printed whatever the app did since. A status the
# app left by itself fails the run after it; one that this script's kill left says nothing.
failed=
if { [ -e "$out/sessions-failure.json" ] || [ -e "$out/touches-failure.json" ]; } &&
  kill "$app" 2>/dev/null; then
  wait "$app" 2>/dev/null || true
elif ! wait "$app"; then
  echo "the app failed after its last sample" >&2
  tail -40 "$out/app.log" >&2 2>/dev/null || true
  failed=1
fi
app=
kill -INT "$churn" 2>/dev/null || true
if ! wait "$churn"; then
  echo "the churn generator failed" >&2
  tail -20 "$out/churn.log" >&2
  # It printed no summary, which the report would read from the empty file.
  rm -f "$out/churn.json"
  failed=1
fi
churn=

connections() {
  lsof -nP -a -p "$app" -iTCP:"$1" -sTCP:ESTABLISHED -Fn 2>/dev/null | grep -c '^n' || true
}

# The kubeconfig of ServiceAccount $1 of the fixture (reader-30, reader-100 or reader-300) in $2:
# its token, the admin's server and CA, and the one context kind-<cluster>-reader-<k>, which is
# all that the bench build counts of it. kubectl turns the JSON into a kubeconfig's YAML.
reader_kubeconfig() {
  local token status=0
  token=$(k -n "$READERS_NAMESPACE" create token "reader-$1" --duration 2h) || return 1
  jq -n --arg name "$admin_context-reader-$1" --arg server "$server" --arg ca "$ca" \
    --arg token "$token" \
    '{apiVersion: "v1", kind: "Config",
      clusters: [{name: $name, cluster: {server: $server, "certificate-authority-data": $ca}}],
      users: [{name: $name, user: {token: $token}}],
      contexts: [{name: $name, context: {cluster: $name, user: $name}}],
      "current-context": $name}' >"$2.json" &&
    kubectl --kubeconfig "$2.json" config view --raw >"$2" || status=1
  rm -f "$2.json"
  [ "$status" -eq 0 ] || rm -f "$2"
  return "$status"
}

# The admin's kubeconfig in $1 with a second context, a copy of its one under another name, which
# the bench build lists as it lists the first (`kind-` or `kwok-` at the start of the name).
background_kubeconfig() {
  local status=0
  jq --arg name "$admin_context$BACKGROUND_SUFFIX" \
    '.contexts += [.contexts[0] | .name = $name]' <<<"$admin" >"$1.json" &&
    kubectl --kubeconfig "$1.json" config view --raw >"$1" || status=1
  rm -f "$1.json"
  [ "$status" -eq 0 ] || rm -f "$1"
  return "$status"
}

# What a case samples once its page is settled: memory, the API server's reads, and the CPU with
# the window on screen and then hidden.
shown_window() {
  memory_samples memory || return 1
  wait_for visible.json 120 || return 1
  k get --raw /metrics >"$work/apiserver-after.txt" ||
    { fail "the API server's metrics could not be read" || return 1; }
  cpu_sample "$VISIBLE_SETTLE" "$VISIBLE_SAMPLE" visible || return 1
  [ ! -e "$work/idle.json" ] ||
    fail "the window hid before the visible sample ended" || return 1
  wait_for idle.json 180 || return 1
  cpu_sample "$IDLE_SETTLE" "$IDLE_SAMPLE" idle || return 1
}

# What `background` samples: its driver hides the window as soon as the first space is back, and the
# core's CPU and the API server's reads are taken over the minutes that it stays hidden.
hidden_window() {
  wait_for idle.json 120 || return 1
  cpu_sample "$IDLE_SETTLE" "$BACKGROUND_SAMPLE" idle apiserver-idle || return 1
}

# One case, a fresh launch of the app on clean app data, with the API server's /metrics around it
# and at steady.json, and the connections the app held once it settled. A step that fails ends the
# case, and the next one runs.
case_phase() {
  local kubeconfig_of_case=$kubeconfig status=0
  work=$out/cases/$1
  mkdir -p "$work" || return 1
  echo "case $1" >&2
  case $1 in
    reader-*)
      kubeconfig_of_case=$work/kubeconfig
      reader_kubeconfig "${1#reader-}" "$kubeconfig_of_case" ||
        { fail "the kubeconfig of ${1} could not be written (kubectl's error is on the harness's stderr)" || return 1; }
      ;;
    background)
      kubeconfig_of_case=$work/kubeconfig
      background_kubeconfig "$kubeconfig_of_case" ||
        { fail "the kubeconfig of ${1} could not be written (kubectl's error is on the harness's stderr)" || return 1; }
      ;;
  esac
  k get --raw /metrics >"$work/apiserver-before.txt" ||
    { fail "the API server's metrics could not be read" || return 1; }
  launch_app TWIGO_KUBECONFIG="$kubeconfig_of_case" TWIGO_BENCH_CASE="$1"
  wait_for steady.json 240 || return 1
  metrics apiserver-steady || return 1
  jq -n --argjson established "$(connections "$port")" '{established: $established}' \
    >"$work/connections.json" || return 1
  case $1 in
    background) hidden_window || return 1 ;;
    *) shown_window || return 1 ;;
  esac
  wait_for hidden.json 120 || return 1
  wait "$app" || status=$?
  # The wait reaped it, and its pid may be another process's by the time the loop signals it.
  app=
  [ "$status" -eq 0 ] || fail "the app failed after its last sample" || return 1
}

# Every case sees the pods of the fixture as nobody churns them.
if [ "$pods" != 5000 ]; then
  admin=$(k config view --raw --minify --flatten -o json)
  server=$(jq -er '.clusters[0].cluster.server' <<<"$admin")
  ca=$(jq -er '.clusters[0].cluster["certificate-authority-data"]' <<<"$admin")
  admin_context=$(jq -er '.contexts[0].name' <<<"$admin")
  port=${server##*:}
  for name in $CASES; do
    tolerate=case
    case_phase "$name" || true
    tolerate=
    if [ -n "$app" ]; then
      kill "$app" 2>/dev/null || true
      wait "$app" 2>/dev/null || true
      app=
    fi
    [ ! -e "$work/app.log" ] ||
      cp "$HOME/Library/Logs/io.twigo.ide.bench/twigo.log" "$work/twigo.log" 2>/dev/null || true
    rm -f "$work/kubeconfig"
    work=$out
  done
fi

# WebKit's own record of the full run's page, which the report reads how long the page was visually
# idle in the change window from (docs/bench.md, the window). It is taken here, after every wait and
# sample, since the unified log keeps its entries for hours. `log show` ran only as an account in
# the admin group, and was not tried outside it; where it fails or prints nothing the report says
# the record was not read, and a failed one leaves no file, as its lines may stop in the middle of
# the window.
record_activity() {
  local from
  from=$(jq -er '.spawnedAtMs / 1000 | floor' "$out/launch.json") || return 1
  log show --start "$(date -r "$from" '+%Y-%m-%d %H:%M:%S%z')" --style ndjson \
    --predicate "processID == $full_app AND subsystem == \"com.apple.WebKit\" AND category == \"ActivityState\" AND eventMessage CONTAINS \"state changed from\"" \
    >"$out/activity.ndjson" || { rm -f "$out/activity.ndjson"; return 1; }
}
record_activity || echo "WebKit's record of the page could not be read; the report says so" >&2
"$tool" report "$out" || failed=1
echo "$out" >&2
[ -z "$failed" ] || exit 1
