# A cluster that is not read is said once, by a line over the view, and what was read stays

Decided 2026-12-25 with the owner, from three variants on a live cluster (ARCHITECTURE 3.7, 4.1, 4.2, 6.2).

## Context

When a cluster took no request, for its credentials, its credential plugin or its address, the same failure stood in every part of the home, in the middle of a list and under the side bar's places, each with its own words, and nowhere was it said what to do.
What to do stood in a panel of the side bar's foot, a corner of a window whose centre was then empty, and only for a plugin.

A `401` also took away what had been read: the rows of every list and the page of an open object went, though nothing said that they were wrong, only that no newer ones would come.

The variants were a line over the view, a page in the view's place, and a card in the middle of it.

## Decision

- **One line along the top of each view of the active cluster** says why no request reaches it and what to do, with two actions at most: the home, a list, the Helm releases, a release and an object's page (`ClusterLine`, `packages/workbench/src/cluster`).
  It cannot be closed, and goes by itself once the cluster is read again.
- **Nothing under the line repeats it.**
  A view that has read nothing says `Not read yet.`, and the home leaves out its tiles, what needs attention and what changed.
- **What was read stays**, and the line says how old it is: `Not signed in. Nothing here is newer than 21:58.`
  The rows are for the person who reads them: an action, an agent, a log and a port-forward still hear that the credentials were rejected.
  CPU and memory go, since a figure of a minute ago reads as one of now.
- **A connection that failed is said over rows only once it has lasted 5 s**, since most come back by themselves; the cluster's card says it at once.
  Over rows that still come it is not said at all: one list failed, and says so itself.
  Refused credentials are said at once, and so is anything over a view that has read nothing.
- **Try again asks for what the context's lists and its discovery wait for**, at once and with one command (`context_retry`), and says `Tried at 21:59:04, no change.` where the try failed as before.
  Sign in says so too: a plugin that cannot sign in without a terminal fails at once, and a press that shows nothing reads as a dead button.
- **A refusal of one thing is not the line's**: a `403`, and a failure of an API that the cluster's own server does not serve, stay with the view they concern.

This revises:

- the sign-in panel at the side bar's foot (2026-11-01): its code, its link and Cancel are the line's, and the plugin's command and output open from its Details;
- the credentials among what waits at the side bar's foot (2026-12-22, [no status bar](no-status-bar.md)): the foot says them only while no line is on screen, as over Settings, and a click opens the cluster's home;
- `unauthorized` emptying a list that has listed (ARCHITECTURE 3.7).

## Why

- GNOME uses a banner, "a strip along the top of a view", "to communicate persistent states", and not for "short-lived states" ([Banners](https://developer.gnome.org/hig/patterns/feedback/banners.html), read 2026-12-25), which is why a connection that blinks is left to the card.
- Primer: "Don't attempt to render UI that is missing critical information" ([Degraded experiences](https://primer.style/product/ui-patterns/degraded-experiences/), read 2026-12-25), which is why the home has no empty tiles.
- client-go keeps what its reflector holds through a list or a watch that failed, a `401` among them, and replaces it only by a list that succeeded (`reflector.go` at v0.38.0, [the watch's](https://github.com/kubernetes/client-go/blob/v0.38.0/tools/cache/reflector.go#L902) and [the list's](https://github.com/kubernetes/client-go/blob/v0.38.0/tools/cache/reflector.go#L917), read 2026-12-26).
- Rows are never another cluster's: they go as the context comes to reach another one.
  They stay as the same context comes to name another user of the same cluster, until the cluster takes that user's credentials: the same person read them at the same place a moment ago, and the line says how old they are.

A page in the view's place says the same with more room, but takes the rows away, and what a person needs while a cluster is out of reach is often what it last said.

## Consequences

- With the line over an old list, a row's age goes on counting while its other cells stand still.
- The Statuses, the counts and the bar on the cluster's card are as old as the line says, and the card dims the bar.
- A window split in groups has a line in each group whose view reads the cluster.
- A view that reads a cluster has to stand in a `ClusterLine` and tell it whether it holds nothing, what it read before or what still comes (`useClusterLine`), or its failure is said in its own words.

## Enforcement

- `packages/workbench/src/cluster/trouble.test.ts` holds the words and the actions of each state, and `packages/kube/src/clusterLine.test.tsx` that the views under the line do not repeat it.
- The rule file `.claude/rules/side-bar.md`.
