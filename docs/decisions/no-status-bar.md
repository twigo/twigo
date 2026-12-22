# The window has no status bar: each thing is said where it belongs, while there is something to say

Decided 2026-12-22 with the owner, from three variants on a live cluster (ARCHITECTURE 4.1, 4.2, 4.4, 6.4).

## Context

A bar of 24 px along the window's bottom said the cluster, its connection and its Kubernetes version, the active list's rows and how many of them fail, the port-forwards, the sessions of a hidden panel, a sign-in, what agents ask and propose, and what waits to be deleted.

Since the side bar became the clusters and one list of places ([decision](side-bar-places.md)), most of that stood twice: the cluster is a card with its mode and its pods, a kind's row counts its objects and how many fail, port-forwards have a row, and a list with a health says its counts above its rows.
What was left were facts of three different things, a cluster, a list and the person's own work, in one row that is the furthest from all of them, and while nothing was wrong it said `Connected`.

The variants were no bar, a footer at the bottom of the side bar, and a capsule floating over the window's lower edge only while it has something to say.

## Decision

- **No status bar and no registry for one.**
  A new thing to say has one of three places, by what it is about:
  - **A cluster**: its card in the side bar, or the title bar's chip while the side bar is hidden.
    A lost connection stands in the mode's place, `Production · reconnecting`, so that no row moves.
  - **A list**: before its filter, `79 config maps`, `Forbidden · 2 of 3 namespaces`, `Loading · 2,625`.
  - **What waits for the person, or runs on wherever they look**: the title bar's right end, only while there is any.
    The first key of a chord and the sessions of a hidden panel stand there on their own.
    All else is a `Wait` of a registered source: credentials that need the person, a login shell's environment that did not load, an agent's ask or draft, what an agent opened, a port-forward that failed while the side bar is hidden, a deletion that waits.
    The first is said in its own words and the rest are counted, so that a new source needs no room of its own.
- **What runs on and has a page** is counted on its row in the side bar, as port-forwards are.
- **Silence means that all is well.**
  Nothing in the window says `Connected` but a tooltip, and the `ctx ` picker until it knows the cluster's version, so every view that reads a cluster has to say that its connection is lost, and says it to one place (`Connections`, `packages/kube/src/connection.ts`), which the card reads.
  A stream that broke off counts before any try has failed: after a sleep or a change of network a try fails only as it times out, and until then the card would be silent over old rows.
  A cluster that takes more than 2 s to answer once its space is shown is said too, rows of the last time or not.
  And what is said must end by itself: the resources, the lists, the usage and the releases that a refused credential stopped go on once the cluster takes one, whoever asked for it (ARCHITECTURE 3.2, 3.6), or the card would say `not signed in` after the person has signed in.
  Getting a credential stays the person's or a view's: with nobody asking, no plugin runs and no token is refreshed, so a plugin that failed for a moment, as before the network is back after a sleep, leaves `not signed in` until a Retry, a Sign In or another view asks.
- **A production context lights the window's top**, over the side bar and the title bar alike, in place of the tinted bar: the second cue of its mode (ARCHITECTURE 6.4) stays on a large surface that is always in sight.

## Why

What a person looks for is beside what they look at: whether these rows are old is asked of the rows' cluster, and how many rows a filter leaves is asked while typing in it.

A footer of the side bar keeps `Connected` in sight, but takes rows from the places, more of them the more there is to say, cuts a long text, and goes with the side bar.
A capsule covers the rows it floats over, which are the ones being read.
The title bar is there in every state of the window and has free room at its right end, and what comes and goes there moves nothing but what else waits.

The list takes one row more.

## Consequences

- A text on the light keeps 4.5:1, which `packages/ui/src/styles/roles.test.ts` holds for every role and all six context colours in both themes: the light is 18 % of the colour at the edge and ends 96 px under it, and support and quiet text on the title bar take `--support-lit` in it.
- The right end gives way before the cluster's mode and the crumbs do, Go to first and what waits last ([decision](parts-give-way-by-width.md)).
- The words of what is wrong with a list outlast its filter's field, which an icon and `/` still open: the bar said them in words at any width, and without them the rows read as all there are.
- With the side bar hidden nothing counts for it, so a lost connection is then heard only from the views on screen: a list, the home, an object's page or a release's.
  A port-forward that reconnects, which goes on by itself, is then said by its tab and its page alone.
- The Statuses behind a list's counts, `CrashLoopBackOff, Error`, which the bar said in a tooltip, are said by the rows alone: a click on a count shows only those.
- The cluster's Kubernetes version is on its home and in its row's tooltip.
- A screen reader still hears what the bar's entries told it, `Connected` included, from a region of its own (`Announcer`, `packages/workbench/src/parts/Announcer.tsx`), and what is wrong with a list from one in the list's strip.

## Enforcement

- There is no part and no registry to put a status entry in; what waits is a `Wait` (`packages/workbench/src/waits/service.ts`), data that the title bar draws.
- The rule files `.claude/rules/side-bar.md` and `.claude/rules/frontend.md`.
