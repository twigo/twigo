#!/usr/bin/env bash
# Usage: .github/windows-check.sh <target> >> "$GITHUB_STEP_SUMMARY"
#
# Checks every default member of the workspace for <target>, going on past the ones
# that fail, and prints a Markdown table of each crate with its result and
# the errors the compiler reported in it, counted from cargo's JSON messages
# of level error. The compiler's own text goes to stderr, and the exit status
# is cargo's.
set -euo pipefail

target=${1:?usage: $0 <target>}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

cargo metadata --no-deps --format-version 1 > "$dir/metadata.json"
status=0
cargo check --keep-going --target "$target" --message-format=json > "$dir/messages.json" || status=$?

jq -r 'select(.reason == "compiler-message" and .message.level == "error") | .message.rendered' < "$dir/messages.json" >&2

cat "$dir/metadata.json" "$dir/messages.json" | jq -rs --arg target "$target" --argjson status "$status" '
  def count($id): map(select(.package_id == $id)) | length;
  .[1:] as $messages
  | ([$messages[] | select(.reason == "compiler-message" and .message.level == "error")]) as $errors
  | ([$messages[] | select(.reason == "compiler-artifact" and (.target.kind | index("custom-build") | not))]) as $built
  | (.[0] as $metadata | $metadata.packages | map(select(.id as $id | $metadata.workspace_default_members | index($id)) | {id, name}) | sort_by(.name)) as $crates
  | ($crates | map(.id)) as $ids
  | ($crates | map(. as $crate | {
      name,
      errors: ($errors | count($crate.id)),
      built: (($built | count($crate.id)) > 0)
    })) as $rows
  | ($rows | map(select(.errors > 0)) | length) as $failed
  | ($rows | map(select(.errors == 0 and .built)) | length) as $clean
  | ($rows | map(.errors) | add) as $total
  | "### Windows check: `\($target)`\n",
    "\($clean) of \($rows | length) crates check clean, \($failed) fail with \($total) errors, and the rest were not built, as a crate they depend on or a build script failed (cargo exited with \($status)).\n",
    "| Crate | Result | Errors |",
    "| --- | --- | ---: |",
    ($rows[] | "| \(.name) | \(if .errors > 0 then "failed" elif .built then "ok" else "not built" end) | \(.errors) |"),
    (
      [$errors[] | select(.package_id as $id | $ids | index($id) | not) | .package_id | sub("^.*#"; "")]
      | group_by(.) | map("\(.[0]): \(length)")
      | if length > 0 then "", "Errors in dependencies: " + join(", ") + "." else empty end
    )
'

exit "$status"
