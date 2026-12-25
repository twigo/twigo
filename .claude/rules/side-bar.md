---
paths:
  - "packages/workbench/src/views/**"
  - "packages/workbench/src/parts/**"
  - "packages/workbench/src/cluster/**"
  - "packages/ui/src/tree/**"
  - "packages/kube/src/places/**"
  - "packages/kube/src/forward/**"
  - "packages/kube/src/list/**"
  - "packages/kube/src/connection.ts"
  - "packages/kube/src/register.tsx"
  - "packages/kube/src/ViewStatus.tsx"
  - "crates/twigo-cache/src/totals.rs"
---

# The side bar, and where a thing is said

- The side bar is the clusters and one list of places, with no switcher ([decision](../../docs/decisions/side-bar-places.md)): a feature with more to go to registers a `PlaceSource`, a row that opens a page in the editor area, and never a second view of the side bar.
- A source is data: groups of places with their numbers; the workbench folds, orders and draws them, and `kube` says what they are.
- What fails is watched only for pods, nodes, the pinned lists and, while Workloads is open, Deployments, StatefulSets, DaemonSets and Jobs; every other kind is a total by `kinds_count`, for the open groups, one turn of a cluster at a time and the next a minute after its answer, and no count or access review is asked while the bar or the window is hidden.
- Never count Secrets or Helm releases in the background: they say their number while their list is open.
- A number that could not be read is no number, never 0, and one of the scope before is `stale`.
- A row never leaves under the pointer: a kind that falls to zero keeps its row until the scope changes, its source loads anew, the space is shown again or the person hides the empty ones, and one that showed before its number came until the pointer leaves the list.
- What a space's cluster said, its numbers, its count of failing pods and its version among it, goes as its context reaches another cluster (`Discovery.onMoved`) and, with the space's sessions, as it is closed (`spaces.onClose`).
- There is no title bar ([decision](../../docs/decisions/window-top-row.md)): the tabs are the window's top row, which starts with the cluster, its mode and its namespaces only while the side bar is hidden, and is never tinted.
- There is no status bar ([decision](../../docs/decisions/no-status-bar.md)): what is so of a cluster is said on its card, what is so of a list before its filter (`listNotes`), and what waits for the person at the side bar's foot, or at the end of the window's top row while the bar is hidden, as a `Wait` of a registered source, beside the sessions of a hidden panel, only while there is any.
  A source answers from its `changes` alone, since what it said is kept until one of them moves.
- Why the active cluster is not read, and what to do, is said once, by the line over its views (`ClusterLine`, [decision](../../docs/decisions/cluster-line.md)): a view that reads a cluster stands in one, tells it whether it holds nothing, what it read before or what still comes, and says nothing the line says (`useSaidAbove`).
- A control that comes and goes hands on the focus it holds, which would fall to the page: it stands in `Held`, or `useHandOnFocus` gives its ref in a component that goes with it.
- Nothing in sight says that a cluster is connected, so a view that reads one tells `Connections` when its stream is lost (`useLost`), and only while it hears of the cluster.
- A person reads "cluster" where the code, the kept state and the context keys say space.
