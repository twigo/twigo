---
paths:
  - "apps/**"
  - "packages/**"
---

# Accessible names

- A control that shows text takes its name from that text, never an `aria-label` that words it otherwise ([decision](../../docs/decisions/accessible-names.md)).
  Its keycaps are `Kbd` with `aria-hidden`, and its key goes in `aria-keyshortcuts`, taken with the printed keys from one binding (`Keybindings.keysOf`, `Action.shortcut`).
- An icon or a tile's letters that are all a control shows are `role="img"` named by what they stand for; an `IconButton` and a trigger with no text keep their `aria-label`.
- A menu that shows its choice passes it to `ActionDropdown` as `choice`: the name is `label: choice`, and the trigger draws the same words.
- A name that sums up what a control shows holds the words it shows, in order.
- Text in separate flex items needs a space between them in the DOM.
- The smoke's `KNOWN_VIOLATIONS` holds what is not fixed, each entry with its reason.
