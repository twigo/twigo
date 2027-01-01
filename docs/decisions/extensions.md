# An extension is data that the core evaluates

Decided 2026-12-26 (ARCHITECTURE 0.1, D4, D11 and D14; 5.3 and 5.4).

## Context

The plan was four tiers: manifests, WASM components in the core, sandboxed frames in the webview and native processes, with a capability system over them, last on the roadmap.
None of it was built.

What a product needs from a client like Twigo is mostly said about its objects: where its kinds stand, whether one is well, what is wrong with it and what it consists of.
Those are facts to compute from objects the core has read already.

## Decision

- **An extension is one file of declarations**, `extension.yaml`, in a folder of its own, with an optional logo.
  What it has to compute is a [CEL](https://cel.dev) expression.
- **It runs no code and does no I/O.**
  The core makes every read and every write, words every line and draws every part.
- **An extension that is there is in use**, in the person's folder or installed from [the store](extension-store.md); there is no switch.
  Its name is its folder's name, so the file does not repeat it.
- **What an extension cannot say is missing from the format**, and is added there for everyone, not opened to code.
- **A kind is named by its group and resource**, and an extension may speak of one that Twigo or another extension describes.
  Lists add up; for what has one answer Twigo's comes first and then the first extension's by name.
- **What a kind owns is declared** (`owns`, 2026-12-27), a list of kinds by group and kind, at every served version of the owner.
  The core finds each in the context's discovery and follows owner references itself, in an object's Tree tab and in a delete's and a recreate's plan.
  It may name Secrets: the core reads their metadata for the person, and no expression sees them.
  A scale and a rollout ask only what Kubernetes' own controllers make.
- **What a person can do is declared too** (`actions`, 2026-12-31): one write, computed by expressions, a merge patch of the object or one new object of a kind written out in the file.
  The core plans it with the API server's dry run, asks, sends and follows it.
  - Every action asks in a dialog that shows what the dry run changes, and `destructive` only adds a name to type.
  - One that writes to `rbac.authorization.k8s.io`, `admissionregistration.k8s.io`, `apiextensions.k8s.io` or `apiregistration.k8s.io` takes a typed name whatever its author says of it.
  - What the dialog showed is what goes out, or nothing does ([decision](command-bus.md)).
  - A patch holds no `apiVersion` or `kind`, of `metadata` only labels and annotations, and `status` alone or not at all.
    Finalizers are left out because a patch that takes the last one off an object being deleted deletes it for good, which no line of the dialog says.
  - Whatever it writes stands in the dialog: a new object's `metadata` holds only what an author writes there and not what is the server's to set.
  - None touches a Secret, or a ConfigMap that Helm keeps a release in before the write or after it, since Twigo shows a release only by its size.
  - None has an undo or a key binding from its file, and an agent gets none.
- **A file is used whole or not at all**: whatever can be checked without an object is checked as it is read, each expression and each name in it.
  What fails on an object fails in its place and says so there.
- **An extension's words are its author's, its failures are shown as such**, so a wrong rule is never taken for the cluster's state.
  An action's `note` stands in the dialog among what Twigo itself says of the plan, so it is signed: `Widgets extension: …`.
- **The example in this repository is Cluster API's**, evaluated in the crate's tests over objects recorded from a live cluster.

## Why

- **Code needs a boundary that data does not.**
  VS Code's extension host has the same permissions as VS Code itself ([extension-runtime-security.md](https://github.com/microsoft/vscode-docs/blob/98fd20ed40dfda56a143a4f10fa7f244e70ad07a/docs/configure/extensions/extension-runtime-security.md)), and in a Kubernetes client that is every kubeconfig of the person.
  A WASM component with no ambient rights would be safe only behind grants that a person has to read and judge, and a runtime that has to be kept: wasmtime published 94 security advisories in 2026 up to 2026-12-26, 7 of them critical (`gh api repos/bytecodealliance/wasmtime/security-advisories`).
- **Data is readable.**
  What an extension does stands in its file, for a person before they put it in the folder and for a program that compares two versions.
- **Ownership is a list of kinds, not an expression.**
  Which object owns which is in the owner references, which the garbage collector acts on, so the one thing the core lacks is which kinds to read.
  An expression that named the owned objects could claim one the collector leaves or miss one it takes, and would need the objects of every kind, Secrets among them, before it could be asked.
  A scale to zero stops pods, which is less than what would go with a delete of the object.
- **An action is a write to one object because that is how an operator is asked.**
  A controller acts on what an object says, so a field, an annotation, a `status` it reads or a new object is enough, and a command that a product's own tool runs mostly writes the same.
  One write has one dry run to show and one end to follow; two would need an answer for the first having gone out and the second not.
- **It always asks because its words are an author's.**
  Twigo knows what its own scale or restart does and can let it go at once with an undo; of an extension's it knows only what the server makes of the write.
- **A grant takes a typed name because its lines do not say what it opens.**
  A role binding, a webhook, a kind with a conversion of its own or an API service is a few harmless lines, and what follows from it is what someone else may do, or which server sees and answers other requests, long after the action is done.
  The groups are Kubernetes' own, so the rule is the core's and speaks of no extension.
- **`when` is asked of the object, not of a list's row**, which holds only what the server prints, so an object's page says which actions hold now, and a list offers each and the form says where one does not.
- **CEL is Kubernetes's own expression language**, in CRD validation rules and admission policies, so an operator's author knows it already, and it always ends.
- **Every place it says something is the core's already**: the health rule of a list, the needs and sections of a describer, the rows of the side bar.
  An extension fills them as Twigo's own kinds do, so the window, an agent and the checker give one answer.

## What it costs

- An author cannot do what the core has no contribution for: a tool's own API, a relation that no owner reference says, a drawing that is none of the page's blocks.
  A second key beside `kinds` could still bring code later without changing any extension written before.
- `cel` 0.16.1 bounds an expression's time and iterations, not its memory, and nothing stops an expression with no iteration once it runs: a page whose variables each hold the one before four times was stopped at the tenth by the page's 100 ms, after 0.4 s and with 4.66 GB resident (a test build, an Apple M4 Max, 2026-12-31).
  Such a file can slow Twigo down or end it while its object is open, and can do nothing else.
  Of marked rows the form computes one at a time, and the write and the follow eight; what each gives, its inputs and its write, is kept until the last.
- An action cannot call a product's API, write two objects, or ask for something to be looked up while the person types; and a file that is there can offer a person a write that is wrong for their cluster, which the dialog's dry run, the friction and the context's mode stand before.
- A title can say another thing than the action does, or look like `Cancel` in letters of another alphabet: the rule on that word only keeps an honest author's from saying what the dialog's other button says.
  What stands before such a file is the store's review, and the lines of the write in the dialog.
- A follow trusts its author's `done`: one that is true too early ends the run too early, and one that is never true goes on until the person stops it.
- The run holds the plan's lists as they were read, so it does not see another object that changed between the dialog and the write, and a follow, which would wait for one in vain, reads none.
- A `note` that quotes a status its controller keeps writing costs the person a refusal, since what they confirmed has to hold as the write goes out.
- A list's rule sees only what the server prints, since lists are kept as Table rows (ARCHITECTURE 3.3), so what an operator does not print cannot be a row's health.

## What it replaces

- Tiers 1 to 3 of ARCHITECTURE 5.3, the WIT package, the grants, the registry of built packages, the MCP gateway for servers that extensions contribute, and actions as shell commands.
- The IPC bench (`bench/ipc`) and its weekly workflow, which held that a sandboxed frame reaches no command: no frame is planned.
  What they measured stays in the [spike](../spikes/tauri-isolation.md).
- The weights that an extension's and a built-in extension's key bindings would have had.
- D1's NATS extension: an extension speaks of kinds that a cluster serves.

## Where it is implemented

- `crates/twigo-extension`: the format, its schema, its evaluation and the checker.
- `crates/twigo-core/src/extensions.rs`: the person's folder, its watch and the set in use.
- `crates/twigo-core/src/actions/extension.rs`: an action's form, its plan, its run and its follow.
- `crates/twigo-core/src/owned.rs`: which kinds a kind may own, from Twigo's table, the set and what the cluster serves.
- The health rule in `crates/twigo-cache/src/view/health.rs`, the page in `crates/twigo-describe/src/extension.rs`, and the side bar, titles and the Extensions page in `packages/kube/src/extensions`.
- [Writing an extension](../extensions.md) is the author's reference, and [`.claude/rules/extensions.md`](../../.claude/rules/extensions.md) the rule.
