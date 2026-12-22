---
paths:
  - "packages/workbench/src/views/**"
  - "packages/workbench/src/parts/**"
  - "packages/ui/src/tree/**"
  - "packages/kube/src/places/**"
  - "packages/kube/src/forward/**"
  - "packages/kube/src/register.tsx"
  - "crates/twigo-cache/src/totals.rs"
---

# The side bar

- The side bar is the clusters and one list of places, with no switcher ([decision](../../docs/decisions/side-bar-places.md)): a feature with more to go to registers a `PlaceSource`, a row that opens a page in the editor area, and never a second view of the side bar.
- A source is data: groups of places with their numbers; the workbench folds, orders and draws them, and `kube` says what they are.
- What fails is watched only for pods, nodes, the pinned lists and, while Workloads is open, Deployments, StatefulSets, DaemonSets and Jobs; every other kind is a total by `kinds_count`, for the open groups, one turn of a cluster at a time and the next a minute after its answer, and no count or access review is asked while the bar or the window is hidden.
- Never count Secrets or Helm releases in the background: they say their number while their list is open.
- A number that could not be read is no number, never 0; one of the scope before is `stale`, and one of the cluster a context reached before goes (`Discovery.onMoved`).
- A row never leaves under the pointer: a kind that falls to zero keeps its row until the scope changes, the space is shown again or the person hides the empty ones, and one that showed before its number came until the pointer leaves the list.
- What belongs to a space goes as it is closed, through `spaces.onClose`: its numbers, its sessions and what the status bar says of it.
- While the side bar shows, the title bar and the status bar say neither the cluster nor its mode or colour, but for the status bar's tint in a production context; while it is hidden they do.
- A person reads "cluster" where the code, the kept state and the context keys say space.
