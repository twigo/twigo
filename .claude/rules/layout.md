---
paths:
  - "packages/ui/**"
  - "packages/workbench/**"
  - "packages/kube/**"
---

# Giving way

- A part that can be too narrow gives way in a fixed order of stages, kept in one place beside it, and takes the fullest that fits ([decision](../../docs/decisions/parts-give-way-by-width.md)).
  Decide the stage in code, and let CSS cut no more than a text within its stage.
  The terminal's chip in the panel's strip is the one part that still gives way by CSS alone.
- Decide a stage by widths the stage cannot change: what each stage takes at its natural size, from hidden copies (`ActionRow`, `MarkedBar`, the start and the end of the window's top row, `TabBar`, an object's header lines and vitals, what a list says of itself), from a row that never shrinks, read at that stage against a room it does not move (a list's actions), or from the widths in effect (a list editor's columns); never from a part that its stage squeezed or cut.
- Where a width on a boundary could flip a stage or cut a text, hold a margin: 16 px before a fuller stage comes back, and half a pixel for each rounded width compared.
  An object's header lines hold it between reads of one object and drop it for another (its URI or its `created`) and for a copy whose cut has not read its font, so the same room gives the same stage whichever object came before.
- An object page's parts (the header's lines, the vitals, the containers and the full page), the window's top row and `MarkedBar` read their widths with `useClientWidth` and `useStage` (`packages/ui/src/lib/stage.ts`), which report a resize at the start of the next frame, `requestAnimationFrame(() => flushSync(redraw))`, never through a store change inside an observer's delivery, which takes `useWidth`'s pending updates along and raises Chrome's "ResizeObserver loop" error.
  `ActionRow`, `TabBar`, a list's actions, an embedded list and the page's filter row read theirs with `useWidth` (`packages/ui/src/lib/useWidth.ts`), which sets its state in the observer's callback.
  A width that narrows at once paints one frame at the old stage in the header's lines, and none in the window's top row as the side bar goes and comes, since `Shell` lays the docks out in the commit that moves them (`Docks`, `dockTop.ts`): a part that changes a dock's size in a commit of its own does the same; what `useWidth` sets renders in a task of React's scheduler after the frame that reported, and its frames at the old stage are not measured (the decision has the numbers).
- An age in a part that has stages keeps the room of the widest age of its range (`widestDuration`), so that a tick moves no width.
- Fold before cutting text; a text whose end tells things apart is cut in the middle, with a floor, by `CutInTheMiddle` (`packages/ui`): an editor tab whose registration says `titleEndTells` or whose list has namespaces of its own, a cluster's name, a namespace.
  The header's two lines are facts, not controls: they cut before they drop, the first line's name giving up its generated part first, as a list row's does, the age never leaving, and a text a cut cannot shorten keeps its whole width in the stage's count.
- A strip's tabs come first: a group's actions get what the strip leaves beside its tabs, the space before and between them, the overflow button and the space after the actions, and in the window's top row what it starts and ends with and the room to drag the window by (`strip.ts`), and a constant there moves with the tab's CSS in `styles.css`.
- Measure once per part, never per row, and read a stage that moves what is around it before paint: in a layout effect (a list's actions, `TabBar`, the page's filter row), or as the element attaches, in the render that follows (`stage.ts`).
- Test stages with the one stand-in for `ResizeObserver` (`@twigo/ui/testing`: `resize`, `withScreenSize`), which the setup of `ui`, `workbench` and `kube` installs: jsdom lays nothing out, so look at what is drawn in a browser.
  A test that has to deliver an observer's report itself, with sizes or at a time it chooses, installs a class of its own for that test and restores the setup's after it.
