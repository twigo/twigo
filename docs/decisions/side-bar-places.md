# The side bar is one list of places, and nothing on top of it switches what it shows

Decided 2026-12-21 with the owner, from three variants on a live cluster (ARCHITECTURE 3.2, 4.1, 4.2).

## Context

The window's left side was three things: a rail of two-letter tiles for the clusters, a side bar beside it, and on top of that a row of plates that switched between the Explorer and the Port forwards.
A switcher holds two or three things: each next one, agents, access, charts or an extension's view, would have been a plate more, then a More menu, and what it opened would have had 170 to 300 px to show itself in.
The tiles told clusters apart by two letters and a colour, and a kind said how many objects it had only while its list was open.

## Decision

- **One bar as tall as the window**: the opened clusters by name, then one list of places for the active one.
  Go to stands over them, and what waits for the person under them, while there is any ([decision](window-top-row.md)).
- **A place is a row that opens an editor.**
  A feature with more to go to adds a row and a page, never a second view of the side bar: port-forwards became a page, and an extension's views will be pages with rows of their own.
- **Places are data** (`PlaceSource`, `packages/workbench/src/views/registry.ts`): a hook that answers with groups of places for a space.
  The workbench joins the sources into one tree, keeps the folds, draws the rows and knows no kind; a source draws no row.
- **A row says how many and how many fail.**
  - What may fail is watched: pods and nodes while the side bar shows, Deployments, StatefulSets, DaemonSets and Jobs while Workloads is open, and a list of any kind that the person pinned, each as a list view with no window (ARCHITECTURE 3.4), by the rule that their lists count by.
    A caption that is folded says each trouble once, Workloads by its pods and Cluster by its nodes, since a Deployment that is short and its pods that fail are one trouble.
  - Every other kind is counted by `kinds_count`, a list of one object whose answer says how many remain, for the groups that are open.
    A cluster is asked one turn at a time, and the next comes a minute after the last one's answer, or at once for a new scope.
    A list has five seconds to answer, so that one the server holds costs its own number and no other's.
  - Secrets and Helm releases, which are Secrets, are never counted in the background: a list of Secrets a minute from every open Twigo is noise in a cluster's audit log, where a read of Secrets is what people look for.
    They say their number while their list is open.
  - Numbers stop where they would cost a request per namespace of a large set: they are for up to 10 named namespaces, or for all of them where the person may list the kind across the cluster.
    A kind that is not namespaced, as nodes, costs one request in any scope and keeps its number.
  - A number is of one scope and one cluster: it dims once the scope has changed and the new one is late, and goes once the context reaches another cluster.
- **A row never leaves under the pointer.**
  Kinds with no object wait behind `N empty`, but a kind that falls to zero keeps its row until the scope changes, its source loads anew, the space is shown again or the person hides the empty ones.
  A kind that showed before its first number came, and has none, goes behind `N empty` with it, or once the pointer leaves the list.
- **Whether the side bar shows is the app's**, and hidden it is not mounted, so nothing counts for it.
  The cluster, its mode, its colour and its namespaces are then at the start of the window's top row, and in one place at a time: while the side bar shows, the row says none of them ([decision](window-top-row.md)).
- **A person reads "cluster"** where the code, the kept state and the context keys say space.

## Why

A list grows by a row, which needs no new place, no icon that must explain itself and no choice of what to hide; and a page has the width a table needs, with the tabs, splits and history every other page has.

The numbers are cheap for what they save.
On a kind cluster of 20,352 objects in 78 kinds, 5,031 of them pods, one object of each kind took 31 to 34 ms, 138 KiB and 48 to 148 ms of the API server's CPU, where the pods alone as Table cells took 92 to 134 ms, 766 KiB and 208 to 326 ms (Kubernetes 1.37, the median time and the mean CPU of 5 runs, three times over, by a script that is not in the repository and sends the 78 requests at once, on an Apple M4 Max at a load average of about 9, 2026-12-22).
What the watched kinds hold of the core's memory there is 6.2 MiB for the pods, 1.2 MiB for 1,000 Jobs, 0.6 MiB for 504 Deployments, 0.2 MiB each for 100 StatefulSets and for 11 nodes and 0.1 MiB for 32 DaemonSets (live heap by dhat over the hub, the same cluster and day).
The list view of the Deployments reads the ReplicaSets too, 6.1 MiB for 5,005 of them there, to tell a pod that a newer one replaced (ARCHITECTURE 3.4).
They have a total and no red number of their own, since a ReplicaSet that is short is its Deployment's trouble.

The core as a whole takes no more than it took before the side bar, by its physical footprint in MB:

| Pods   | What is open                                                          | Before  | With it |
| ------ | --------------------------------------------------------------------- | ------- | ------- |
| 5,000  | The pod list, opened as the core starts                               | 57–58   | 55–57   |
| 20,000 | The same                                                              | 95–98   | 90–92   |
| 20,000 | The home, 11 s after the start                                        | 104–105 | 83–84   |
| 20,000 | The pod list opened over that home, while the home's upstreams linger | 106     | 91–92   |

On the home it takes less, since a view that only counts now keeps no order of its rows (ARCHITECTURE 3.4).
The home also counts the cluster's events, and with the 26,505 that resizing the fixture leaves for an hour the three rows at 20,000 pods read 124–130 and 125–128, 155–156 and 115–116, and 116–117 and 124–125.
Measured on the development host at opt-level 3, on a kind cluster of kwok nodes with 5,688 Deployments at 20,000 pods and 100 pods changing a second, three runs of each build in turn for the first two rows and two for the others (Kubernetes 1.37, an Apple M4 Max, 2026-12-22).

The API server says how many objects a list leaves out in `metadata.remainingItemCount`, which is meant for estimating a collection's size and is unset where the list has a selector ([`types.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/staging/src/k8s.io/apimachinery/pkg/apis/meta/v1/types.go#L84-L94)), so one object is enough to count a kind.
An aggregated API may pass over the limit and send every object, which `kinds_count` reports, so that such a kind is asked once.

## Enforcement

- The contract's types: a source says places, their numbers and at most one notice under the rows, and has no way to draw a row.
- The rule file `.claude/rules/side-bar.md`.
