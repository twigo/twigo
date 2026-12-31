---
paths:
  - "crates/twigo-core/src/actions.rs"
  - "crates/twigo-core/src/actions/**"
  - "crates/twigo-core/src/bus.rs"
  - "crates/twigo-core/src/bus/**"
  - "crates/twigo-policy/src/friction.rs"
  - "packages/workbench/src/operations/**"
---

# The command bus

- A command that changes a cluster or shows secret-grade data is an action in `crates/twigo-core/src/actions`, run through the bus; the webview never sends a write ([decision](../../docs/decisions/command-bus.md)).
- So is a change that lowers a context's protection: the person's mode, its type and an unlock are plans whose friction the policy names from the access before and after and checks as it makes them, and the audit log records each.
- An action plans before anything is asked: its writes as the requests that go out, its risk, its words and its kubectl command; the bus names the friction and checks it before the plan runs, through `twigo_policy::friction::met`, the check the policy runs on its own plans.
- It plans with the `PlanCx` the bus gives it: `authorize` the writes it knows of before it reads anything, and read only with its `clients`, whose connection the plan runs on; it never names a connection or asks the core for clients, and the bus decides on the whole list again as it keeps the plan.
  Its run sends with the `RunCx` it gets: `clients(sent)`, refused once the context reaches another cluster, whose gate passes only the writes its plan listed, so a plan lists every write its run may send; and `progress`.
  A run that a stop may cut between two writes sends them with `progress.until_stopped(&clients)`, turns `action.stopped` into its own end, and never asks before a send.
  A run that reads an object, checks it and patches it as of that read goes through `write_as_of`, with its own check of each read and its own words.
- A rule of the bus is tested on `Bus` alone, through the `Kit` of `crates/twigo-core/src/bus/tests.rs`: a policy of its own, its clients over a `Script`, no core; an action is tested end to end over a core.
- Its kubectl command does what it does: `crates/twigo-core/tests/live/bus/` runs it on kind.
- A plan sends no write before the confirmation: the exact objects it lists come from reads, never from a server dry-run of a DELETE, an eviction or a scale, which the gate takes for a write.
  The one dry run a plan sends is of an extension's action, which its dialog shows, with the clients of `PlanCx::previewing` for each and after `authorize`; the run sends the bytes that dry run showed, over the values they replaced there, or nothing.
- An action an undo can put back ends with what reverts it, which holds to the object's generation, or to the field it set where there is none, and never to the resourceVersion of its own write.
