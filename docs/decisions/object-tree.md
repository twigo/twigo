# An object's Tree view draws all it owns, on React Flow, placed by dagre

Decided 2026-12-27 with the owner, from a study of Argo CD's tree, and built 2026-12-28 (ARCHITECTURE 4.3 and 5.3).

## Context

An object's page had a Related view: its owners, and what it owned one level down, as rows.
What a person asks of a Deployment, or of a custom resource, is what it consists of down to the pods, and which of that is not well.
An extension says what a custom kind owns (`owns`), so the objects of a product can be followed to any depth.

## Decision

- **A Tree view replaces Related**: the open object's owners, the object, and all it owns at every depth, each with the state that its own list shows.
  The open object and its owners carry none: the object's is in the header above, and an owner is known by its reference alone.
- **The core makes the tree** (`objects/tree.rs`); an extension gives kinds only, and cannot shape or colour a card.
- **React Flow draws the canvas and dagre places the cards**, both in a chunk of their own that loads as a canvas is first drawn.
- **A card says its object's whole kind**, under the name, with the age and the state at its right end, by the owner's choice of 2026-12-28.
  Argo CD puts it under the icon, by a table of short names, else whole in lower case ([`ResourceLabel`](https://github.com/argoproj/argo-cd/blob/v3.6.7/ui/src/app/applications/components/resource-label.ts)), and a column that narrow leaves of a custom kind its start or a code, such as `kcp`.
  Without that column a card is 256 by 52 with 56 between columns, where Argo CD has 282 by 52 with 80 ([`NODE_WIDTH`](https://github.com/argoproj/argo-cd/blob/v3.6.7/ui/src/app/applications/components/application-resource-tree/application-resource-tree.tsx#L127-L128), [`setGraph`](https://github.com/argoproj/argo-cd/blob/v3.6.7/ui/src/app/applications/components/application-resource-tree/application-resource-tree.tsx#L1045)), and 25 between cards as there.
- **The canvas is dotted, and a card stands off it**, at the owner's word of 2026-12-28 that the first, plain look be made nicer.
  The dots are React Flow's `Background`, so they move and scale with the cards, and a pan shows on an empty part of the canvas too.
  A card has a slight shadow and its icon on a tile.
  The open object's is tinted in the brand, which was a grey fill, and its edge is weaker than the focus ring, which is blue too.
  A card whose object fails or waits has its row's band (`--band-error`, `--band-warn`) and an edge in the tone, so that it is found in a large tree at a zoom where its words do not read.
  A pan of the 39 cards of a Cluster API cluster keeps 60 frames a second with the dots and without (p95 18 ms in each, Playwright's WebKit 2388 and Google Chrome 159 headless at twice the pixels, an Apple M4 Max, 2026-12-28).
- **Cards keep the core's order.**
  dagre's order heuristic is off ([`disableOptimalOrderHeuristic`](https://github.com/dagrejs/dagre/blob/v3.1.5/lib/order/index.ts#L41)), which would move them to cross fewer edges as others come and go.
- **The view is the person's.**
  It opens on the whole tree where its text stays readable, else on the open object, and until the person moves it follows the cards while they are first read and the size of the tab.
  No change after the first reading moves it, and a card that folds or opens stays where it is.
- **Alike objects are a stack**, by the owner's choice of 2026-12-29.
  Past five childless objects of one kind that one object alone owns, those that are well are one card with their number, which a click opens and folds.
  Those that fail or wait are what a person looks for, so they stand beside it, and past five in one state they are a stack of their own, in its tone.
  The five are counted over the kind, so that a pod that fails leaves the others stacked.
  An object with children or a second owner stands alone, for its edges.
  A custom resource that owns 26 Secrets and 7 NetworkPolicies among the rest has 33 cards so, and had 64 (kind, 2026-12-28).
  Argo CD does so from two objects on, where the person asks for it ([`groupNodes`](https://github.com/argoproj/argo-cd/blob/v3.6.7/ui/src/app/applications/components/application-resource-tree/application-resource-tree.tsx#L158-L252)), and shows what a group holds as a list in a panel.
- **The details beside a list draw the tree as branches, the object's own tab as a canvas**, by the owner's choice of 2026-12-29, which revises the one of the day before, a canvas in both and a button for rows.
  The place decides, so there is no button and no kept choice.
  A column of cards takes 312 px of the 470 px that the details have at first, while a level of branches takes 18 px and an object a line of 28 px.
  Of the 1,164 objects of three clusters that have an owner or own something, none has a tree that is whole at 470 px as cards, and 98 % have one that is as branches; in a tab of 1,404 px 99 % are whole as cards (calculated from the sizes of cards and rows, the cards at a zoom of 0.9 or more, 2026-12-29).
- **A branch is a row under its owner**: what a card says, with the kind, the state and, from 360 px, the age, and the same folds.
  An object with several owners stands once, under the first of its references that the core has before it, and the open object under the last of its owners; the canvas shows the others.
  So a second owner keeps no object out of a stack here, as it does on the canvas.
  The name gives way first, cut in its middle, and then the kind.
- **What the details show opens in the tab**: the icon in their header, a double-click and ⌘Enter open the object on the details' view, so that the tree goes from the branches to the canvas in one step.
  With the details closed the tab keeps its own view.
- **No menu on a card, no selection, no dragging, no minimap**: a click opens the object.
- **No listener for a pinch.**
  WKWebView sends one both as WebKit's gesture events and as wheel events with `ctrlKey`, which React Flow zooms by, and a `preventDefault` on a gesture event takes the wheel's away (synthesized magnify events in a WKWebView, macOS 27.3, 2026-12-28).
- **React Flow's own label is hidden** (`proOptions.hideAttribution`), the owner's choice, which its MIT licence allows.
  Its authors ask that only subscribers of React Flow Pro hide it, and a development build says so in the console ([`attribution.ts`](https://github.com/xyflow/xyflow/blob/@xyflow/system@1.0.2/packages/system/src/utils/attribution.ts)).

## Why

- **More than one level.**
  One level cannot show a Deployment's pods under their ReplicaSets, or what a controller made under what it made first.
- **A graph, where there is room for one.**
  An object with two owners is one card with two edges, and owner references may form a loop, which dagre breaks before it ranks the cards ([`layout.ts`](https://github.com/dagrejs/dagre/blob/v3.1.5/lib/layout.ts#L371)).
- **Not a drawing of our own.**
  The canvas needs a pan, a zoom by wheel and pinch, routed edges and a way to bring a card into view, which React Flow has; drawn here, they would be that code again.
- **Only what changed is drawn again.**
  React Flow keeps its node for a node object it has seen ([`adoptUserNodes`](https://github.com/xyflow/xyflow/blob/@xyflow/system@1.0.2/packages/system/src/utils/store.ts#L195-L196)), so the canvas keeps the object of each card that reads the same.

## Measurements

| Cards | Engine | First drawing | One card's state changes | One card is added |
| ----- | ------ | ------------- | ------------------------ | ----------------- |
| 501   | WebKit | 520 ms        | 12 ms (56 ms)            | 49 ms (80 ms)     |
| 501   | Chrome | 476 ms        | 7 ms (47 ms)             | 39 ms (75 ms)     |
| 1,501 | WebKit | 831 ms        | 27 ms (166 ms)           | 123 ms (249 ms)   |
| 1,501 | Chrome | 728 ms        | 17 ms (150 ms)           | 102 ms (219 ms)   |

In brackets, the same with every node object made anew.
The card had its first form then, 282 wide with the short kind under the icon.
The present one cost the same beside it on a busier machine, 501 cards in WebKit: 535, 36 and 79 ms against 534, 35 and 83 ms.

The same trees as branches, every stack open:

| Rows  | Engine | First drawing | One row's state changes | One row is added |
| ----- | ------ | ------------- | ----------------------- | ---------------- |
| 511   | WebKit | 159 ms        | 18 ms                   | 22 ms            |
| 511   | Chrome | 83 ms         | 21 ms                   | 19 ms            |
| 1,531 | WebKit | 408 ms        | 55 ms                   | 70 ms            |
| 1,531 | Chrome | 208 ms        | 37 ms                   | 38 ms            |

The runs are of a production build (Vite) of a page that draws the Tree view over made-up objects, 5 or 15 ReplicaSets of 99 pods each, all open, in a window of 1140 by 700 at twice the pixels, the median of 5: Playwright 1.66.1's WebKit 2388 and Google Chrome 159.0.8154.113 headless, an Apple M4 Max, macOS 27.3, 2026-12-28, the branches 2026-12-29.
The page was made for the runs and is not kept.
A time ends at the first task after the frame that holds the change, and the first drawing includes the load of the chunk from a local server.

A Deployment of 5,000 pods eight minutes old, whose ages tick each second, was also run in the browser mode on kind 1.37.0 with the same Chrome, 2026-12-28.
Drawing its 5,000 cards took 3.4 s, and those, at rest, took 10 tasks over 50 ms in 10 s, the longest 165 ms.
The branches were not measured with so many.

The chunk of the canvas is 302 kB of JavaScript, 103 kB gzipped, and 12 kB of CSS, 2 kB gzipped (`pnpm --filter @twigo/desktop build`, 2026-12-28); the app's entry names it only as a lazy import.

## What it costs

- That chunk.
- Every card is an element of the page: React Flow's `onlyRenderVisibleElements` is off, since the arrow keys move the focus to cards out of sight, so the first drawing grows with the tree.
- The branches are all drawn, as the cards are.
- The zoom stops at 5 %, where the button that fits the tree shows a column of about 170 cards in a window 880 pixels high, and of a longer one its middle.
- Two drawings of one tree, and no way to have the canvas in the details or the branches in the tab.

## What it replaces

The Related view, `ObjectParts::related` and `RelatedObject` on the wire, and the one-level reading in the core.

## Where it is implemented

- `crates/twigo-core/src/objects/tree.rs`: the walk and what it follows.
- `packages/kube/src/object/tree`: the cards and edges (`model.ts`), the places and views (`places.ts`), the canvas and its card (`Canvas.tsx`, `Card.tsx`), the branches (`Branches.tsx`), the view that takes one of them (`TreeTab.tsx`) and what is kept (`states.ts`).
- `packages/ui/src/tree/useTreeCursor.ts`: the cursor and the keys of the branches and of the side bar's places.
