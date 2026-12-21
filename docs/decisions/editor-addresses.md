# Editor addresses are one scheme, `twigo://<space>/<kind>/<rest>`, and each kind is a row of one table

Decided 2026-12-01 (ARCHITECTURE 4.3).

## Context

Editors had ten schemes: `k8s`, `k8s-list`, `helm-list`, `helm`, `logs`, `exec`, `terminal`, `pf`, `diff` and `untitled`.
Each had a format and a parse written by hand in `packages/kube/src/uri.ts`, and their shapes differed: `diff://edit/apply?editor=<uri>` had no space in its authority, `exec://` named a pod and a container with no resource where `logs://` named one.
The workbench's resolver found a provider by scheme, every provider said which space its URIs were of by parsing its own, `edit/services.ts` told an object's editor from a new manifest's by the start of the string, and Rust read three of them by hand for the problem report, which hides the names they carry.

The owner plans to share links to what Twigo shows, and a link has to be recognised by one scheme and split in one way.

## Decision

- **One scheme and one shape.**
  An address bound to a space is `twigo://<space>/<kind>/<rest>`, the space's id percent-encoded in the authority (`encodeURIComponent`: a context named like an EKS ARN has `:` and `/`).
  The workbench owns it: one function formats an address and one parses it into its space, kind and rest, and the workbench knows no kind of its own.
  Providers register a `kind`; the resolver, `lastClosed` and `reopen` go by it, and the space an editor belongs to is the address's own.
- **A rest never depends on the space.**
  The space is in the authority and in no rest; a diff's nested editors are full addresses.
- **A list without `ns` follows the scope of the space it opens in.**
  So a list's or a Helm list's rest with no `ns` is not the same view in another space, the one shareable kind whose rest's meaning depends on the space.
  A shared link will carry the sender's scope in `ns`, which the table's Shared column marks.
- **An address of no space has an empty authority**, and its first segment is a fixed list the workbench owns: the app's pages `agents`, `settings`, `keybindings` and `extension` (`twigo:///extension/<id>`; `agents`, `settings` and `keybindings` are built), and `share`.
  No kind is named `share` or as a page, and `twigo:///<kind>/…` of any other kind does not parse.
- **A shared link is `twigo:///share/<kind>/<rest>?cluster=<API server>&context=<hint>`.**
  Its rest is a space-bound kind's `<kind>/<rest>`, a list's with the sender's scope written into `ns`, with the kind's own query first; the cluster is the API server where a space stood, and the context is a hint.
  No kind uses the query keys `cluster` and `context`.
  Twigo is to bind such a link to one of the person's spaces when it opens it; nothing does yet, and the resolver gives a shared link no editor.
- **Links that come from outside the app are accepted only in the `share/` form, and open views only.**
  So each kind says whether it can be shared: an object, a list with its filters, a Helm release and the Helm list, and logs can; a terminal, a port-forward, the list of them (they run on the sender's machine), a shell (it would start a session), a new manifest (the person's own text), an agent's draft (a proposal that only this window holds), the diffs and a space's home (the first tab of its own space) are local, and the table refuses a `share/` address of one of them.
- **One table of kinds**, in `packages/kube/src/uri.ts`: per kind its name, the format and parse of its rest, and whether it can be shared.
  Kinds are named by what they open: `object`, `list`, `helm`, `helm-list`, `logs`, `exec`, `terminal`, `forward`, `forwards`, `diff`, `manifest`, `draft` and `home`.
  A new kind is a row of the table and cases in `packages/protocol/src/address-cases.json`.
- **A case file that TypeScript and Rust both run.**
  Each case is an address and what it parses to (space or none, kind, the kind's fields, and for a shared link its cluster and context), and the file lists addresses that must not parse.
  The table of kinds runs every case both ways; Rust's `object_of`, `compared` and `list_scope`, which read the names of a person's recent editors for the problem report, run the ones that concern them, and the wire's `Opening`, which tells a page what an MCP client opens in Twigo's window as the kind and the fields of its editor, reads and writes the fields of every case bound to a space of the kinds an agent opens, and the table writes the address of each from them.
- **Monaco's URIs are no editor addresses** and have schemes of their own: `twigo-edit:` for the YAML editor's texts, `twigo-helm:` for a release's texts and `twigo-schema:` for the schemas the YAML editor validates by; a diff's models get none, and Monaco names them.

## Why

- One scheme gives a shared link one thing to recognise, and one function that splits an address means the workbench resolves by kind and takes the space from the address, where each provider parsed its own URI to say it.
- A fixed first segment for an address of no space keeps a link from outside to a short list of views: a bare `twigo:///<kind>/…` would let any kind open, a terminal that starts a session among them, and `share/` is where a cluster, which Twigo has no space for yet, is named.
- A rest that holds no space can be moved between people and machines unchanged.
- Three readers of the same shape, the table in TypeScript and three functions in Rust, drift when each has its own tests; one file of cases makes each answer the same addresses the same way.
- A manifest's rest is its number, as a terminal's is: the kind says it is a manifest, so `manifest-<n>` repeated it.
- The page alone writes an address: what an agent opens reaches it as the kind and the fields of the editor, so Rust holds no second copy of the table to keep in step with the first.

## Consequences

- Before users exist there is no import: what earlier builds stored under the old schemes no longer reads.
  A saved layout is read without a panel whose address does not parse, a recent editor or a pinned list whose address does not parse is not listed, and an unsaved edit backed up under an old address is no editor's.
- A diff of an apply or of the server's object takes the space of the editor it follows, and its address is bound to that space.
- `list_scope` of the problem report reads a Helm list's namespaces too, which it did not.

## Where it is implemented

- `packages/workbench/src/editors/address.ts`, and the registry in `packages/workbench/src/editors/registry.ts`.
- `packages/kube/src/uri.ts`, the table of kinds, and `packages/protocol/src/address-cases.json`, the cases.
- `crates/twigo-core/src/state.rs` (`object_of`, `compared`, `list_scope`) and their test over the cases, `crates/twigo-core/src/state/addresses.rs`.
- `crates/twigo-ipc/src/grants.rs` (`Opening`) and its test over the cases, `crates/twigo-ipc/tests/ipc/opening.rs`; `openedUri` in `packages/kube/src/uri.ts`, which `packages/kube/src/register.tsx` gives the workbench's `AgentOpens`.
