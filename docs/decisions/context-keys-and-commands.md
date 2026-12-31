# Commands, context keys and editor ids have one shape each, every key is registered, and what only a caller can name is internal

Decided 2026-12-08 (ARCHITECTURE 5.1, 5.2).

## Context

A person's `keybindings.json` names a command by its id and reads context keys in a `when`: `editor.type == diff`, `forwardsFocus`, `resource.kind == Pod`.
Each of those names is typed once in a file Twigo does not own, so a name that changes later orphans a rule with no error.
Until now each feature named its commands and keys as it liked: `helm.list.open` beside `k8s.resource.delete`, `execOpen` and `logLines` where the other keys had dots, a provider id `workbench.agents` for the kind `agents`, and nothing said which keys exist.
A key a `when` read but nobody set held false for ever, and a key set but read by nothing stayed unseen.
Commands that act on what their caller names, a row's menu on the row it was built for, were kept out of the palette by a menu item whose `when` was `false`.

## Decision

- **A command id is dotted camelCase** of at least two segments, `workbench.action.quickOpen`, `k8s.resource.delete`: each segment starts with a lower-case letter and holds letters and digits.
  The first segment says who owns it, `workbench` for the workbench's own, `k8s` for kube's, and `list` and `quickInput` for the list's and quick access's, named as VS Code names its own.
  An extension brings no keys and no code of its own ([decision](extensions.md)).
  The window makes one command of each action it declares, `k8s.extension.<extension>.<action>.<resource>[.<group>]`, of the names as the file and discovery have them, so a segment of it alone may hold a hyphen, and a second, with `.marked` at its end, of one that takes several objects.
- **A context key has the same shape**, `listFocus`, `resource.capability.patch`, and a family is an entry whose last segment is `*`: `capability.*`.
  A flag is named for the state it is in, `edit.dirty`, with no `is` or `has` before it.
  A key that holds a value takes the kind's own word, `editor.type`, `helm.tab`.
- **An editor provider has no id beside its address kind**, and `editor.type` is that kind, lower case with hyphens between words, `diff`, `list`, `helm-list`, so `editor.type == diff` is what a person writes (`docs/decisions/editor-addresses.md`).
  An app page's kind is the page's name, `agents`.
- **Every context key is registered**, in the workbench's registry, with a line of description and whether it is internal.
  A key that is set, scoped or answered without being registered throws in tests and in the development build.
  A key registered twice is refused.
- **A key is public or internal.**
  A public key is what a person writes: completion and the schema of `keybindings.json` offer it and ARCHITECTURE 5.1 lists it, which a test holds.
  An internal key is plumbing, an address, a JSON string, a family answered from a request or a key that only a menu's lookup answers, which no keybinding's lookup holds, and a `when` may still read it.
- **A command is internal** where it acts on what its caller names and no person can run it from a list: the palette, completion and the schema leave it out, and a user rule that names it still binds it, as VS Code's `_` commands do.
  It is a flag on the command, never a menu item hidden by a `when` that is `false`.
- **A `when` in a person's rule that reads a key nobody registered** leaves the rule out and is reported as `keybindings.unknown-context-key`, as a command that does not exist is as `keybindings.unknown-command`.
- **State that holds an id is read as it is**: the command history keeps an id that no longer resolves, and its reader ignores it, as the palette ranks only the commands it lists.
  A rename keeps no alias for the old name.
- **Before the first release** a rename changes every use of the name at once and writes no migration (`docs/decisions/kept-files.md`).
  From the first release on, a command id and a public key are what people's files name, so one is renamed or removed only on purpose and with the person's file in mind.
- **A completeness test holds all of it**, `packages/kube/src/completeness.test.ts`, over the workbench and kube registered as the app registers them: every key a built-in `when` reads or a family answers is registered, every built-in binding and menu item names a registered command, every command id has its shape, and ARCHITECTURE 5.1's list of public keys names every public key and no internal one.

## Why

- A name that a person's file holds is an API: it needs one shape that can be read off, so a person can guess `k8s.helm.revision.open` and a check can tell a typo from a name.
- A registry makes a key a thing that exists: the schema and completion have a list to offer, the docs have one to hold the page to, and a typo in a built-in `when` fails a test where it used to hold false in silence.
- Throwing only where `strict` keeps the release build from failing in front of a person for a key a feature forgot, while every test and every run of the development build meets it.
- An internal flag says once, on the command, what a hidden menu item said by a side effect, and the rest of the surfaces follow it without each adding its own hide.
- A provider with no id of its own removes a second vocabulary: the `editor.type` a person writes is the address's own kind.

## Where it is implemented

- `packages/workbench/src/contextkey/registry.ts`, the registry, `packages/workbench/src/contextkey/keys.ts`, the workbench's keys, and `packages/kube/src/contextKeys.ts` with the descriptors beside each kube feature (`edit/services.ts`, `rollout/keys.ts`, `forward/keys.ts`, `helm/keys.ts`, `logs/register.tsx`, `exec/register.tsx`, `terminal/register.tsx`), each registered where its feature registers its commands.
- `packages/workbench/src/commands/registry.ts` (`internal`) and `packages/workbench/src/keybindings/service.ts` (`problems`).
- `packages/kube/src/completeness.test.ts`.
