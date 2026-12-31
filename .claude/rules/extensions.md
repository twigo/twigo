---
paths:
  - "crates/twigo-extension/**"
  - "crates/twigo-core/src/extensions.rs"
  - "crates/twigo-core/src/extensions/**"
  - "crates/twigo-core/src/actions/extension.rs"
  - "crates/twigo-core/src/actions/extension/**"
  - "crates/twigo-core/src/owned.rs"
  - "crates/twigo-core/src/objects/tree.rs"
  - "crates/twigo-describe/src/extension.rs"
  - "crates/twigo-cache/src/view/health.rs"
  - "packages/kube/src/extensions/**"
  - "docs/extensions.md"
  - "docs/extension.schema.json"
---

# Extensions

- An extension is data: it runs no code, reads nothing and writes nothing by itself, and what it cannot say becomes a contribution of the format, never a hook ([decision](../../docs/decisions/extensions.md)).
- An action computes one write, and the core does the rest: it dry-runs it, always asks, sends what the dialog showed or nothing, and follows it.
  No word of an extension lowers what is asked, and a write to RBAC, admission, a kind's definition or API registration takes a typed name whatever it says.
- Whatever an action writes stands in its dialog, or the plan is refused: what `sides` leaves out or masks is nothing that a patch or a new object can hold.
  The words before a write show every character, through `crates/twigo-extension/src/words.rs`.
- An action's title is any phrase, so no sentence is built around it: `Stop Sync: widget web in shop`.
- The core never names an extension or a product one speaks of; the example is Cluster API's, and a feature's test is on `example.com`.
- What can be checked without an object is a fault as the file is read, with its place; what fails on an object is shown in its place and leaves the rest.
  Never an empty value for a failure.
- The person's folder is theirs and Twigo writes nothing there; what the store installed is `extensions.json`, which only Twigo writes ([decision](../../docs/decisions/extension-store.md)).
- The store's index holds each extension's own files and nothing derived from them, is read whole and only for the Extensions page or a list of a custom kind that nothing describes, and no request says what a person looks at, installs or runs.
- The set in use is handed down from `twigo_core::extensions`; nothing below the core looks it up, and what holds a part of it follows its changes.
- An expression sees no Secret, and for an agent only what is masked for it; no action writes one, and an agent and a preview get no actions.
  `owns` may name Secrets, since the core reads their metadata for the person and hands an expression nothing of them.
- What `owns` says adds to the Tree tab and to what a delete and a recreate take along, never to the pods of a scale or a rollout.
- A change to the format changes `docs/extensions.md`, the schema (`TWIGO_UPDATE_SCHEMA=1 cargo test -p twigo-extension`) and an example that uses it, in the same PR.
- An example of a real product holds an object recorded from a live cluster, never one written from its types; `example.com`'s are written by hand.
  `cargo run -p twigo-extension -- check --update <folder>` writes what is expected of it, which you then read.
