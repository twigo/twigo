# A command that changes a cluster is planned, confirmed and checked in Rust

Decided 2026-11-07 with the command bus (ARCHITECTURE 5.1, 6.4).

## Decision

- A command that changes a cluster or shows secret-grade data is an action of the command bus in `crates/twigo-core/src/actions`.
  Nothing in the webview sends a write; it asks for a plan by resource references and runs the plan by its id.
- An action plans before anything is asked: what it acts on, its writes as the requests that will go out, what it risks, its words, and its kubectl command.
  The policy refuses a blocked write then, and the bus names the friction from the risk and the context's mode (`twigo_policy::friction`).
- The webview draws the friction; Rust checks it before the plan runs: the name typed, the countdown passed.
  The policy checks it for its own plans, a change of protection and a start over, and the bus for every other command, through one check (`twigo_policy::friction::met`).
  A plan runs once, from the page that made it, on the cluster it was planned for, and not when the mode now asks for more than the plan did.
  Only a `Window`, a page the shell opened, plans, runs or cancels one, so that D15's "the person applies" is a type: no page, no run (decided 2026-12-02, [decision](windows.md)).
- The kubectl command a dialog shows does what the action does: `crates/twigo-core/tests/live/bus/` runs each on kind.
- A plan lists the exact objects it acts on and those that follow by reading them, and sends no write before the confirmation (decided 2026-11-08).
  An extension's action is the one whose plan dry-runs its write, a merge patch or a create, so that the dialog shows what the API server makes of it (decided 2026-12-31).
- The run of an extension's action sends what the dialog showed, over the values it showed, or nothing (decided 2026-12-31).
  It reads the object again and computes the write again, with the inputs, the lists, the person and the time of the plan.
  It sends the plan's own bytes, as of that read, only where the object has the plan's uid, the action still holds, the two writes are the same, with the author's `note` and `destructive`, and what stands at each path the patch writes is what stood there at the plan.
  Else it ends with `action.object-changed`; a status that moved on meanwhile costs another try.
- A stop keeps what a run has not sent from being sent, and lets what is under way answer, so the run ends with exactly what it did (decided 2026-12-31).
  The gate holds it, in the clients the run sends with (`Progress::until_stopped`), and no run asks before it sends.
  A run whose writes belong together, as an apply with the patch after it, a rollback or a debug, takes no such clients and goes on to its end.
  An object it did not come to is no failure and is not named, and a refusal from before the stop is told as a failure, which waits to be read.
  Each event of a run says whether a stop still keeps something back or only ends the wait for what was sent, and the button's words follow it.
- Once a run ends, a mark stays only on an object that there is still something to do for: a run that was stopped or partly failed names the objects it is done with, and only those lose theirs (decided 2027-01-01).
- Scale, cordon and suspend end with what reverts them: for 30 s the space's last action can be put back, from its toast or ⌘Z, refused once anyone else changed the object (decided 2026-11-08).
  So does a rollback to a revision: its undo rolls back to the revision the workload ran at the preview, by that revision's object, and is refused where that revision is gone (decided 2026-12-07).
  That undo runs as the rollback does, at once in `read-write`, only while it leaves a Deployment the annotations the rollback's preview read; where it brings back, removes or changes one it names the keys and asks as a lasting change does (decided 2026-12-07).
- The friction table and `covers` are held by `crates/twigo-policy/tests/cases/friction-cases.json` (decided 2026-11-28).
  A rule the webview copies from Rust is held by a case file that both run, and nothing is copied without one ([ARCHITECTURE 2.3](../ARCHITECTURE.md#23-frontend-packages)).
- An action's writes add their rows to the gate's table ([decision](policy-gate.md)).
- A change of a context's protection, the person's mode, its type or an unlock, is a plan too, with no writes and no kubectl command: the policy names its friction from the access before and after, checks it as it makes the change, and the audit log records it (decided 2026-11-19, D16; the rule is in "Changes of protection", [ARCHITECTURE 6.4](../ARCHITECTURE.md#64-read-only-enforcement-twigo-policy)).

## Why

A confirmation drawn only by the webview is a promise: a stale page, a second window or a bug runs a plan nobody confirmed, on whatever cluster the name means by then.
A change of protection guards every other command, so a single unconfirmed call that turned Production `read-write` would undo all of their friction ([review](../reviews/2026-11-fable-strategic-review.md), 2.1.2).
Rust already holds the mode, the context's fingerprint and the objects, so it can name the friction and hold the plan to it.
A kubectl line that only looks like the command teaches people the wrong thing; running it in a test keeps the two the same.

The gate reads no body, so a server dry-run of a DELETE, an eviction or a scale is a write to it: sent before the confirmation it would be logged as one, and a fault in its body would change the cluster unconfirmed.
Reading the objects and what the garbage collector takes with them shows the same list and sends nothing.

What an extension's action writes is an author's, so a person can judge it only by what it comes to: the fields that change, with the server's defaults, its webhooks' changes and its refusal.
That is the dry run's answer, and it stands in the dialog that asks, so it is part of the plan, and there is no preview with an id and a life of its own, which an apply and a rollback have because their diff stands in a tab.
A dry run of a merge patch or a create is one in kube-apiserver, on `/status` too, whose dry run the gate takes for a write only because some subresources ignore `dryRun`, so the bus lets that one request through once the mode lets the write itself through.

The object can change between the plan and the run, and most change every few seconds in a status their controller writes.
Holding the write to the resourceVersion of the plan would refuse nearly every run, and sending the planned bytes to whatever the object holds by then could revert someone's change, since a merge patch replaces a list whole.
Nor does a patch that comes out the same do the same: a literal list replaces whatever list it meets, `null` removes whatever stands there, and a map is merged into one that nobody saw in the dialog.
So the run holds what the patch replaces as well, a parent that was not there told from one that was, and what it does not touch costs only another try.
It holds the values and not the lines of the diff, which come from the whole object drawn as text, while the values are read off the patch's own paths.

A request that is cut short leaves unknown whether the server took it, so a stop waits for the answers under way, eight at most of an extension's action.
Between a run and the socket a request waits for a stream, a credential, a connection or another try, so a run that asked before each send would send after the stop whatever waited there, 32 of a drain's 60 evictions where 28 have a stream.
One word for every run would promise a person who stops a delete's wait that the objects stay, while the server goes on deleting them.
Marks left on everything would have the next run act twice: a second `create` makes a second object, or is refused whole over a name that is there, and a pod that came under a deleted one's name would stand marked for the next Delete.
Marks taken off everything would lose the ones that the run did not come to, which nothing else names.

An undo cannot hold to the resourceVersion its own write left: status moves it within a second (a scale's went 873 to 888 on kind 1.37, 2026-11-08).
The generation moves only when someone changes the spec, so the undo holds to that, or for a node, which has none, to the field it set, and its write carries the resourceVersion it checked.
A rollback's undo writes what kubectl's `--to-revision` writes, so a Deployment takes the annotations of the revision's ReplicaSet, which its controller copied from the Deployment and never takes one off: an annotation removed from the Deployment before the rollback comes back with the undo, a change no diff showed, so the undo asks then (kind 1.37, 2026-12-07).
A rollback's undo holds to the generation the rollback's write answered: the Deployment controller then writes the revision's number to the Deployment through `/status`, which leaves the generation as it was (kind 1.37, 2026-12-07).
