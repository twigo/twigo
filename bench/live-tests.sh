#!/usr/bin/env bash
# Usage: TWIGO_TEST_KUBECONFIG=<kubeconfig> bench/live-tests.sh [--skip <test>]...
#
# Runs the live tests of the crates that hold them against the cluster the kubeconfig names, and
# fails unless it ran as many as `--list` shows them. Without the `live` feature the cluster tests
# are not built, and an `--ignored` run of what is left still passes.
set -euo pipefail

cd "$(dirname "$0")/.."

listed=$(cargo test -p twigo-cache -p twigo-kube -p twigo-core -p twigo-bench -p twigo-sessions --features live -- --ignored --list "$@" |
  awk '/^[0-9]+ tests?, / { n += $1 } END { print n + 0 }')
ran=$(cargo test -p twigo-cache -p twigo-kube -p twigo-core -p twigo-bench -p twigo-sessions --features live -- --ignored "$@" |
  tee /dev/stderr |
  awk '/^test result: / { n += $4 } END { print n + 0 }')

if [ "$listed" -eq 0 ] || [ "$ran" -ne "$listed" ]; then
  echo "live tests: ran $ran of the $listed that the crates list" >&2
  exit 1
fi
echo "live tests: ran $ran of $listed"
