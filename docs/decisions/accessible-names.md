# A control is named by what it shows

Decided 2026-12-04, in the smoke findings pass after P14.

## Decision

- A control that shows its name as text takes its name from that text, with no `aria-label` on it.
  A keycap it shows beside the name is a shortcut, not part of the name: it is `aria-hidden` (`Kbd`), and the control says the key in `aria-keyshortcuts`, in ARIA's syntax (`Meta+K`), where the code knows it as a single press, taken from the same binding that prints the keycap (`Keybindings.keysOf`, `Action.shortcut`).
  A keycap that sits in no control's name is text a screen reader reads: a hint's keys before its words (`KeyHints`, the footer of quick access's keys), the key that focuses a field (`SearchField`) and the keys in a tooltip.
- A control that shows a picture of its name, an icon alone or a space's initials in the rail, shows it as `role="img"` named by what it stands for, and the control takes its name from that content.
- A menu that shows its choice is named by what it sets, then what it shows: `Rows by health: Failing 3`.
  `ActionDropdown` builds that from its `label` and its `choice`, which is the text the trigger draws.
- A link or chip that shows part of what it names has a name whose words hold what it shows, in order: `Select namespace, payments +2` for a crumb that shows `payments` and `+2`.
- Text a control draws in separate flex items has a space between them in the DOM, which the row does not draw, so that text read off the page does not run together.
- The names of a control that has no text on screen, an `IconButton` or a trigger that shows an icon alone, stay `aria-label`s.

## Why

A person who drives the app by speech says what they see.
A name that leaves out a word the control shows, or says it in other words, makes that fail: WCAG 2.5.3 (Label in Name) asks for the visible words to be in the name, and axe's `label-content-name-mismatch` checks it, in the app's smoke (`apps/desktop/smoke`).
axe reads the text on screen, `aria-hidden` text included, and compares the words of the visible text with a contiguous run of the words of the name, so a keycap or a `+2` that the name does not hold fails it however well the control speaks.
Taking the name from the content makes the two agree by construction, and a control whose name needs more than its text says the extra before the words it shows.
