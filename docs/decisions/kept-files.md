# Every file Twigo keeps for a person has a version and a fixture, and a file that protects reads closed

Decided 2026-11-27 (ARCHITECTURE 4.8, 6.2, 6.4).

## Context

Twigo keeps five files for a person in the app-data directory: `state.json` (what the UI leaves behind, the spaces and their forwards), `trust.json` (the exec plugins the person trusted), `protection.json` (the mode they chose for each context and the type they marked it as), `grants.json` (what each MCP client they made may read, on which contexts) and `extensions.json` (the extensions they installed from the store).
`audit.jsonl` is never read back for a decision, and `cache/`, `proxy/` and `terminals/` can be thrown away.

Wire types go to disk as they are: `protection.json` holds `twigo_ipc::Mode` and `Environment`, and a space's forwards in `state.json` hold `ForwardTarget` and `ForwardId`.
A serde rename made for the webview would change the disk format with no version bump, and no test noticed one.
A second set of structs for disk would catch it too, at the cost of a copy of each type and a conversion for one caller.

The person's modes and types lived under a key of `state.json`, which moves aside whole when it cannot be read, as the UI's values may.
A lost key cost the person their locks: a context they had made `read-only` over a lock that only says `guarded` came back `guarded`.

## Decision

- **A version and a fixture.**
  Every file Twigo keeps for a person has a `version` and a committed fixture under the tests of the crate that owns it, in `crates/*/tests/kept/`: a test reads the fixture to the values it names and writes those values back to the fixture's bytes, so a rename of a type that goes to disk fails it.
  The fixtures are written by hand to match the writer's bytes; they are no recorded server responses, and prettier leaves them as the writer writes them.
- **Before the first release** a change of a file's format changes its fixture with it, and there are no migrations.
- **From the first release on** a change keeps reading each released version through a migration and that version's own fixture, which stays.
  Only then does a struct for disk split from the wire's, where a wire change would otherwise change a released format.
- **The webview's keys in `state.json`** have versions and a fixture as the files do.
  Rust holds each of their values as the JSON it was given; the webview declares each key beside the module that owns it, with its scope, version, schema, default and migrations (`packages/workbench/src/state/keys.ts`), and stores it as `{"version": <n>, "value": <value>}`.
  A value with no version, a version the build does not know or a migration that throws reads as the key's default, so `state.json` still fails open.
  `packages/workbench/test/kept/state.json` holds one stored value of every declared key at its version, hand-written like the Rust fixtures.
  It sits in the workbench because `kube` imports the workbench and so reaches it through `@twigo/workbench/testing`; the workbench's test (`state/kept.test.ts`) and kube's (`kept.test.ts`) read each value of the keys they declare to the value it names and write it back to the same JSON, and fail on a declared key with no value in the fixture, on a value whose version is not its key's, and, in kube's, on a value no key claims.
  Before the first release a change of a key's shape changes its fixture value, and there are no migrations.
  Kube's test also fails on an address that either `state.json` fixture holds, the webview's or Rust's, in a value or in the name of a key, which the workbench's `parseAddress` and kube's table of kinds do not read, so a fixture does not keep an address of a scheme that no longer exists (`docs/decisions/editor-addresses.md`).
- **A file that protects reads closed**: the person's protection, the trust file and the MCP clients' grants.
  A file that cannot be read, is not JSON, has a key nothing reads, holds a value that does not read back or has a version this build does not know gives the strictest reading: `protection.json` makes every context `read-only`, below a policy file's entry, `trust.json` trusts nothing, and `grants.json` grants nothing.
  `state.json` keeps failing open, as it holds only what the UI leaves behind: it moves aside and the app starts without it.
- **What a file that cannot be read may do next goes by what its loss does.**
  `protection.json`, whose loss would loosen protection, is never written while it cannot be read: every change of protection is refused until the person starts over or Twigo starts again, so a newer build's file outlives a downgrade and reads again once that build runs.
  The person may start over instead, a plan of the command bus that asks for `protection.json` typed: it moves the file aside as `protection.json.unreadable` with its bytes, in place of one an earlier start over left, and the policy then holds no choice and reads open, so the next choice writes a new file; where the move fails it is refused and nothing changes.
  It looks at the file again as it plans and as it runs: one removed by hand has nothing to move, and one restored by hand, which reads now, refuses it, since moving it aside would set aside the choices it holds, which Twigo takes from its next start.
  `trust.json`, whose loss only tightens, may start anew: it moves aside as `trust.json.unreadable` with its bytes and takes new trust at once, and where the move fails the next trust writes over it.
  `state.json` moves aside as `state.json.unreadable` in the same way, and the next save starts a new file, or replaces it where the move failed.
  `extensions.json`, whose loss costs only installing again, moves aside as `extensions.json.unreadable` with its bytes, leaves none of its extensions in use and is listed as the problem `extensions.set-aside`; the next install writes a new file, or replaces it where the move failed.
  `grants.json`, whose loss only tightens too, is never written while it cannot be read, like `protection.json`: a new file would drop the grants a newer build wrote, which the person gave one by one, so every new MCP client and grant is refused until Twigo starts again with a file it can read.
- **A choice holds only once its file holds it.**
  The policy writes `protection.json` before it holds a change, and refuses one the file does not hold: a write that fails is read back, since its last step, the directory's fsync, comes after the new file is in place.
  So a choice holds where the file holds it as written; the rare write whose read-back fails too is refused though it may be in place, and one held after a directory fsync that failed may not survive a crash.
  `grants.json` holds a client made and a grant given the same way, and a grant withdrawn and a client forgotten at once, whatever the save does: held until the file holds them, they would let an agent read what the person took back, and a save that fails says that the file still names them.
  A grant's last use is written at most once a minute, and a write of it that fails is only logged.
  An install and a removal in `extensions.json` hold once the file holds them, and one that fails to save is refused without a read-back, which costs only asking again.

## Why

- A fixture pins the bytes the reader takes and the writer gives, which is what a released file depends on, with no second type to keep in step until a format has shipped.
- A protective file read open loses protection silently: an unknown key skipped is a lock the writer meant that does not hold, and a value dropped is a context back at a looser default.
  Read closed, the same mistake shows as every context the policy file sets no mode for `read-only`, which the person sees in the popover, the blocked toasts and the problems, and gets out of by restoring or removing the file.
- A `protection.json` rewritten after it could not be read would replace what a newer build wrote with what an older one knows, so a downgrade and an upgrade back would lose the person's choices, and a context they had made stricter than its locks say would come back looser.
- A `trust.json` lost the same way only has each plugin ask again before it runs, so starting it anew leaves nothing looser than the person set, and spares them a file to restore before any plugin can be trusted.
- A choice held before it is written lasts for the run only, and the person believes a lock holds that the next start does not have.
- Starting over spares the person a file manager and a restart to get out of read-only.
  It is weighed as unmarking every context the file held `read-only`, which from there asks for the name typed, here the file's: with their choices gone a context an admin's entry sets keeps that mode, and any other is `read-only` or `guarded` by its kubeconfig or its type there, or unmarked, which asks what it is before its first write or exec, while a port-forward that `read-only` refused under an admin's `readOnly.allowPortForward: false` passes without an answer once the context is unmarked or `guarded`.
  The file moves rather than goes, so what a newer build wrote is still there to restore.

## Consequences

- A person whose `protection.json` cannot be read has every context the policy file sets no mode for `read-only` until they start over, after which a context is what an admin's entry or its locks say, or unmarked, which asks what it is before its first write or exec, or until they restore the file and restart Twigo.
- A change of `Mode`, `Environment`, `ForwardTarget`, `ForwardId` or of a kept file's own structs fails a fixture test, and whoever makes it decides there whether the disk format changes.
- A change of a webview key's schema without a new version, or a key declared without a value in the fixture, fails the same way.
- A `trust.json`, a `state.json` or an `extensions.json` whose move aside fails says so in the log, and the next write replaces it.
- The modes and types that `state.json` kept under `policy/choices` before this change are not read: before users exist there is no import.

## Where it is implemented

- `crates/twigo-policy/src/protection.rs` and `crates/twigo-policy/tests/kept/protection.json`; the start over in `crates/twigo-policy/src/policy.rs` and `crates/twigo-core/src/actions/start_over.rs`.
- `crates/twigo-policy/src/grants.rs` and `crates/twigo-policy/tests/kept/grants.json`.
- `crates/twigo-core/src/trust.rs` and `crates/twigo-core/tests/kept/trust.json`.
- `crates/twigo-core/src/extensions/store.rs` and `crates/twigo-core/tests/kept/extensions.json`, whose entries are `twigo_extension::index::Entry`.
- `crates/twigo-core/src/state.rs`, `crates/twigo-core/src/state/section.rs`, `crates/twigo-core/src/forward/saved.rs` and `crates/twigo-core/tests/kept/state.json`.
- `packages/workbench/src/state/keys.ts`, `packages/workbench/test/kept/state.json` and the tests that read it, `packages/workbench/src/state/kept.test.ts` and `packages/kube/src/kept.test.ts`, which share `checkKeptState` of `packages/workbench/src/state/kept.ts`.
- `crates/twigo-policy/src/private.rs` writes each of the five, and `crates/twigo-core/src/kept.rs` moves `trust.json`, `state.json` or `extensions.json` aside.
