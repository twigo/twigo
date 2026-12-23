# The window has no title bar: the tabs are its top row, and the cluster is said in the side bar

Decided 2026-12-22 with the owner, from three variants on a live cluster, and on 2026-12-23 that no cluster's colour is on the row (ARCHITECTURE 4.1, 4.2, 6.4).

## Context

Two rows lay over the work: a title bar of 36 px, and the tabs under it.
The title bar said a path, the namespaces and the title of the active editor, held Go to and what waits for the person at its right end, and named the cluster while the side bar was hidden.

Since the side bar became the clusters and their places ([decision](side-bar-places.md)) and the status bar went ([decision](no-status-bar.md)), most of that row was empty.
The path repeated the tab under it, and in a window split in two it spoke of one of the two editors.

The variants were one row, the tabs at the window's top; a row for the active editor's name and tools under a row of tabs; and a large title in place of the path, with tabs only from the second editor on.

## Decision

- **The tabs are the window's top row**, 36 px high, and nothing lies over them.
  Each editor group along the top has its tabs there, and beside them what its active editor puts there, as a list its filter.
- **The side bar says where you are, and the rest of the window is what you opened.**
  Over the side bar stand the window's buttons, the button that hides the bar and Go to.
  The active cluster's card holds the namespaces, which every list of the cluster follows and which the side bar counts in.
  What waits for the person and the sessions of a hidden panel stand at its foot, only while there are any.
- **While the side bar is hidden, the row says what the bar would.**
  It starts with the window's buttons, the button that shows the bar, Go to, the cluster, its mode and its namespaces, and ends with the sessions and what waits.
  Its words give way only after the tools between them have ([decision](parts-give-way-by-width.md)).
- **An editor is named by its tab and by itself**, and by no path.
  A list with namespaces of its own says them in its tab, and an object's page says its namespace in its header.
- **An unlock counts down where the mode is said**: on the card with Lock now beside it, or in the mode's words while the side bar is hidden, with Lock now among its choices.
  There is no banner for it.
- **The row drags the window** wherever it holds no control, a group's empty strip among them.
- **The row is never tinted**, whichever cluster is active.
  A cluster's colour is where the cluster is named: its card, or while the side bar is hidden the swatch before its name and the words of its mode.

This revises:

- Go to at the title bar's right end (2026-12-12);
- what waits at the title bar's right end, and the light of a production context along the window's top (2026-12-22, [no status bar](no-status-bar.md));
- the banner that counted an unlock down.

## Why

A row that repeats its neighbour costs a row of every list: the first row of a list now begins 64 px under the window's top, 36 of the tabs and 28 of the column headers, where it began at 96.

- Apple: "If titling a toolbar seems redundant, you can leave the title area empty", and "Elements that let people return to the previous document and show or hide a sidebar appear at the far leading edge" ([Toolbars](https://developer.apple.com/design/human-interface-guidelines/toolbars), read 2026-12-22).
- Microsoft: "If you use tabs as the main element of your app, use the title bar space", and "All empty space in the title bar or space taken up by non-interactive elements like the window title should be draggable" ([Title bar](https://learn.microsoft.com/en-us/windows/apps/design/basics/titlebar-design), read 2026-12-22).

Go to finds places and commands, which are what the side bar lists, so it stands over them: Apple puts a search "at the trailing side of the toolbar for many common uses", and "at the top of the sidebar when filtering content or navigation there" ([Search fields](https://developer.apple.com/design/human-interface-guidelines/search-fields), read 2026-12-22).
The filter of a list, which searches its content, stays at the right, beside the list's tabs.

The namespaces are the cluster's, not the list's: the variant that put them beside one list read as if they were that list's alone.

The foot that the status bar's decision turned down stood there all the time to say `Connected`, a row for each thing it said.
This one is there only while something waits, one row that says the first thing and counts the rest and one for the sessions of a hidden panel.

The owner first chose the light of a production context and, once the tabs stood in it, took it away: the row is the same in every cluster, and a production one is told by its words and its card.

## Consequences

- With the side bar hidden, a production context is told at the window's top by its words, `Production · read-only`, its swatch and the colour of both, and no longer by a surface.
- A group at the window's top is not dragged by its strip in the app, since the press moves the window; a group under it is, and a tab is anywhere.
  Tauri's script takes the press before the browser starts a drag ([`drag.js`](https://github.com/tauri-apps/tauri/blob/tauri-v2.13.1/crates/tauri/src/window/scripts/drag.js#L95-L104) at 2.13.1).
  With that script in the page, a real mouse on the row's empty part asked for the window's drag and began none of dockview's, and on a tab the other way round (Chromium 160.0.8195.19 and WebKit 27.2 of Playwright); in a debug build of the app on macOS, presses made by a script in its page did the same, and a double one maximized the window (both 2026-12-23).
- The more tabs, the less of the row is left to drag the window by.
  A strip keeps 40 px for it, but for one of less than 442 px, whose only tab they would cut; the side bar's top drags the window too.
- The macOS window buttons stand where the row's middle is at a zoom of 100 %, and the interface zoom does not move them, so at 120 % the row's middle is 3.6 px under theirs.
  Tauri takes `trafficLightPosition` as it builds a window and has no call that moves them later (read in the source of 2.13.1).
- On Linux and Windows the window keeps the system's title bar over the row, since `titleBarStyle` and `hiddenTitle` are for macOS alone; that was not looked at.
- Where a part that holds the row crashes, a plain row that still drags the window takes its place.

## Enforcement

- `topGroups` (`packages/workbench/src/parts/dockTop.ts`) reads from the grid which groups stand at the window's top, and what the row starts and ends with, its height and its drag all follow from that, whatever the splits.
- `packages/ui/src/styles/roles.test.ts` holds the contrast of the text on the row and on the card, hovered too, in both themes and every context colour.
- The rule files `.claude/rules/side-bar.md` and `.claude/rules/layout.md`.
