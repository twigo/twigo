---
paths:
  - "packages/kube/src/uri.ts"
  - "packages/kube/src/uri.test.ts"
  - "packages/workbench/src/editors/address.ts"
  - "packages/workbench/src/editors/registry.ts"
  - "packages/protocol/src/address-cases.json"
  - "crates/twigo-core/src/state.rs"
  - "crates/twigo-core/src/state/addresses.rs"
  - "crates/twigo-ipc/src/grants.rs"
---

# Editor addresses

- An editor's address is `twigo://<space>/<kind>/<rest>`, and one of no space has an empty authority and a first segment that is an app page or `share` ([decision](../../docs/decisions/editor-addresses.md)).
  The workbench owns that shape and knows no kind; code never builds or splits an address by string operations outside `address.ts`, the table and Rust's three readers, and a test may write one out.
  What an agent opens reaches the page as the kind and the fields of its editor (`Opening` in `crates/twigo-ipc/src/grants.rs`), and the page writes the address through the table (`openedUri`), so Rust writes none.
- A new kind is a row of the table in `packages/kube/src/uri.ts`, with its name, the format and parse of its rest and whether it can be shared, and cases for it in `packages/protocol/src/address-cases.json`, which a test fails without.
- A rest never holds the space, and no rest uses the query keys `cluster` and `context`; a nested editor is a full address.
- No kind is named `share` or as an app page, and a kind is lower case with single hyphens between its words (`KIND` in `address.ts`, which `Editors.register` holds).
- A kind can be shared only where it shows what the cluster holds: never a session that would start, a text the person is writing, or a comparison of local things.
- A change of what Rust reads from an address (`object_of`, `compared`, `list_scope`) or of the fields an `Opening` carries adds a case, which Rust and the table both run.
