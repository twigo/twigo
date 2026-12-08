---
paths:
  - "crates/twigo-core/src/settings.rs"
  - "crates/twigo-core/src/settings/**"
  - "crates/twigo-core/tests/cases/settings-cases.json"
  - "crates/twigo-ipc/src/settings.rs"
  - "crates/twigo-ipc/tests/ipc/settings.rs"
  - "crates/twigo-kube/src/files.rs"
  - "crates/twigo-kube/src/files/**"
  - "crates/twigo-policy/src/context_glob.rs"
---

# The settings files

- `settings.json` and `keybindings.json` are the person's: Twigo writes one only when the person saves it from its editor, and only that text, and never moves one aside, migrates, formats or normalizes it ([decision](../../docs/decisions/settings-files.md)).
  They are no kept files: no version and no fixture, while `crates/twigo-ipc/tests/ipc/settings.rs` pins every key, and a key a release has shipped is never renamed or removed.
- A setting is a field of `Settings`, or of `ContextSettings` where a `[context:<glob>]` section may set it, declared once with its default and its doc, which the schema takes as its description in Markdown, and the doc of each of its values as that value's; the reader, the schema and the webview's types all come from it.
  A doc holds nothing that Monaco's own `marked` reads as raw HTML, as a `<word>` outside a code span, which a hover drops without a word; `packages/workbench/src/userfiles/schemas.test.ts` lexes every description with that `marked` and fails on any.
- `settings.json` is read key by key: a value that does not fit leaves its key at the default, and a file that cannot be read keeps the values last read.
  A new key that tightens what Twigo lets through reads closed where its value cannot be read, as `terminal.usePolicyProxy` does, and comes after the policy file and the mode where both speak.
- Both files go through the one JSONC reader (`settings/jsonc.rs`): comments and trailing commas, nothing looser; places reach the wire in UTF-16 code units.
- A text the reader and the schema judge goes into `crates/twigo-core/tests/cases/settings-cases.json`, and the two agree on it, unless `readerAlone` says why the reader alone refuses it.
- A file a person or a tool writes is watched and written through `twigo_kube::files` (`Watch`, `replace`, `linked_end`), never a watcher or an atomic write of its own.
- The settings' problems go to `problems_watch` (`settings.unreadable`, `settings.invalid`), in words that give the place's kind, line and column and never a word of the file; the keybindings' go with the rules in `keybindings_watch`, never to `problems_watch`.
- Values follow from the watch reading the file, never from a save's request.
