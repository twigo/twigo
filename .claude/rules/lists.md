---
paths:
  - "crates/twigo-cache/src/view/**"
  - "crates/twigo-cache/src/view.rs"
  - "crates/twigo-cache/src/owners.rs"
  - "crates/twigo-cache/src/reasons.rs"
  - "crates/twigo-core/src/attention/**"
  - "packages/kube/src/list/**"
  - "packages/kube/src/columns.ts"
  - "packages/ui/src/grid/**"
---

# Lists

- What a row's health is, the core says, in the Health column, for every kind; the webview draws its tone and keeps no rule of its own ([decision](../../docs/decisions/lists-by-workload.md)).
- A list's sequence is the core's: rows, headers and captions are items of one window, and `runs` say every item's kind and whether it is lined, so a height is known before its row loads.
  A new kind of item, or one of another height, starts in `runs`, never as a measure of what was drawn.
- A list without a sort stands in its own order, worst first where its rows have a health; an order that a list needs by default is the core's or `ownSort`'s, never a sort put into the person's state.
- A row says why it fails or waits once: on its second line, or its workload's.
  A new reason is a case of `twigo_cache::reasons`, read by the home's reader for rows in sight, and never while nobody sees the list.
- A workload's row stands for its object: what acts on a selected row takes its object from `objectOf`, never from the row's ID or the list's resource.
  A row that stands for no object has no menu and takes no key, and the row drawn as chosen is always the one the keys act on.
- Names start at one place whichever way a list is grouped: what opens or marks a row stands in the column before the first, never in the name's cell.
- How pods stand is drawn by `Pods` (`list/cells.tsx`) with its number beside the shares, in every list that has it.
- A change to the order, the groups, the captions or the filter adds a case to `crates/twigo-cache/tests/cases/query-cases.json`.
