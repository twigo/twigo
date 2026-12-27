---
paths:
  - "crates/twigo-core/src/kept.rs"
  - "crates/twigo-core/src/state.rs"
  - "crates/twigo-core/src/state/**"
  - "crates/twigo-core/src/trust.rs"
  - "crates/twigo-core/src/extensions/store.rs"
  - "crates/twigo-extension/src/index.rs"
  - "crates/twigo-core/src/forward/saved.rs"
  - "crates/twigo-policy/src/grants.rs"
  - "crates/twigo-policy/src/private.rs"
  - "crates/twigo-policy/src/protection.rs"
  - "crates/twigo-ipc/src/access.rs"
  - "crates/twigo-ipc/src/forward.rs"
  - "crates/twigo-ipc/src/list.rs"
  - "crates/*/tests/kept/**"
  - "packages/workbench/src/state/**"
  - "packages/workbench/test/kept/**"
---

# Files Twigo keeps for a person

- Every file Twigo keeps for a person (`state.json`, `trust.json`, `protection.json`, `grants.json`, `extensions.json`) has a `version` and a fixture in `crates/*/tests/kept/` that its test reads to named values and writes back byte for byte ([decision](../../docs/decisions/kept-files.md)).
  The fixtures are hand-written to the writer's bytes, not recorded responses: prettier leaves them alone.
- Before the first release a change of a kept file's format, a wire type it holds included (`Mode`, `Environment`, `ForwardTarget`, `ForwardId`, `Gvr`, `Namespaces`), changes its fixture with it.
- From the first release on a change keeps reading each released version through a migration and that version's own fixture, and only then does a struct for disk split from the wire's.
- The webview's keys in `state.json` have a version too, declared with the key (`packages/workbench/src/state/keys.ts`), and a stored value in `packages/workbench/test/kept/state.json`, which the workbench's and kube's tests read and write back; a new key or a change of one's shape changes the fixture with it.
  An address in either `state.json` fixture is an app page's, which `parseAddress` reads, or one that `parseAddress` and the table of kinds read, which a kube test checks.
- A file that protects reads closed when it cannot be read, is not JSON, has an unknown key, a value that does not read back or an unknown version, and what it may do next goes by what its loss does:
  - `protection.json`, whose loss would loosen protection, makes every context the policy file sets no mode for `read-only` and is never written while it cannot be read, so every change of protection is refused until the person starts over or Twigo starts again; a start over asks for `protection.json` typed, as it is weighed as unmarking every context the file held `read-only`, looks at the file again as it plans and as it runs, is refused where the file reads by then, and moves it aside as `protection.json.unreadable` where it is there, refused with nothing changed where the move fails, so the next choice writes a new file only once the old one is aside;
  - `trust.json`, whose loss only tightens, trusts nothing and may start anew: it moves aside, the next trust writes a new file, and where the move failed that write replaces it, which costs only a plugin asking again.
  - `grants.json`, whose loss only tightens but whose rewrite would drop what a newer build granted, holds no grant and is never written while it cannot be read, so every new MCP client and grant is refused until Twigo starts again with a file it can read.
- `state.json` fails open: it moves aside and the app starts without it, and where the move failed the next save replaces it.
- `extensions.json`, what the person installed from the store, whose loss costs only installing again, moves aside with none of it in use, and where the move failed the next install replaces it.
  An install or a removal holds only once the file holds it, and one that fails to save is refused without a read-back.
- In `protection.json` a choice holds only once the file holds it: write, then hold; after a write that fails, read the file back and refuse what it does not hold.
  In `grants.json` a client made and a grant given hold the same way, while a grant withdrawn and a client forgotten hold at once, whatever the save does, since holding them until the file does would let an agent read what the person took back.
  A trust that fails to save is refused without a read-back, which costs only a plugin asking again.
