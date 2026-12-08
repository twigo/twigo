---
paths:
  - "packages/workbench/src/contextkey/**"
  - "packages/workbench/src/keybindings/**"
  - "packages/workbench/src/commands/**"
  - "packages/workbench/src/views/registry.ts"
  - "packages/workbench/src/editors/registry.ts"
  - "packages/workbench/src/core.ts"
  - "packages/workbench/src/*/commands.ts"
  - "packages/workbench/src/*/register.tsx"
  - "packages/workbench/src/spaces/modeCommands.ts"
  - "packages/workbench/src/spaces/colorCommand.ts"
  - "packages/kube/src/contextKeys.ts"
  - "packages/kube/src/register.tsx"
  - "packages/kube/src/resourceActions.ts"
  - "packages/kube/src/*/commands.ts"
  - "packages/kube/src/*/actions.ts"
  - "packages/kube/src/*/register.tsx"
  - "packages/kube/src/*/keys.ts"
  - "packages/kube/src/edit/services.ts"
  - "packages/kube/src/xterm/picks.tsx"
  - "packages/kube/src/completeness.test.ts"
---

# Commands, context keys and keybindings

- A command id and a context key are dotted camelCase (`k8s.resource.delete`, `resource.capability.patch`), an editor's `editor.type` is its address kind and a view's id a lower-case name ([decision](../../docs/decisions/context-keys-and-commands.md)).
  A person's `keybindings.json` names them, so a rename changes every use at once and keeps no alias.
- A context key is a `ContextKeyDescriptor` (one line of description, `internal` where it is plumbing or only a menu's lookup answers it) registered where its feature registers its commands, never set or read unregistered; the workbench's are in `contextkey/keys.ts`, kube's beside their features.
  A family is one entry ending in `.*`.
- A new public key is named in ARCHITECTURE 5.1, which `packages/kube/src/completeness.test.ts` holds; an internal one is named in the list before it, never in the public one.
- A command that acts on what its caller names in its arguments is `internal: true`; one that acts on what is in hand (`object.subject`, `forward.id`) is public, enabled by the keys that say one is in hand, which is all the palette offers it by.
- An editor registers what takes its focus while it draws it (`Editors.focus`, ARCHITECTURE 4.3; `useFocusTarget` for the element its scope sits on), and that element has `tabIndex={-1}`, so a press inside the editor keeps the scope's keys; `packages/kube/src/editorFocus.test.tsx` holds each editor to both, with a fixture for a new one.
- A rule of `keybindings.json` is read on its own: one that does not parse or names something that does not exist is left out and reported with its place, and the others apply.
  A core or built-in rule that cannot be taken throws where the registry is strict.
- A key in a built-in rule that must stay on one physical key on every layout is written `[Code]`, as the terminal's `ctrl+[Backquote]`; a character follows the layout.
  A platform's rule says so in its `when`, `platform == mac`.
- A change of the grammar of a key or a `when` adds a case to `key-cases.json` or `when-cases.json` beside its parser, which the tests run.
