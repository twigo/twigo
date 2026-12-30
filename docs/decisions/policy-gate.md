# Every way to reach a cluster passes one gate, and one table says what it does

Decided 2026-11-07.

## Decision

- Every kube client is built with its actor's gate, so nothing reaches a cluster around it: `Clients::new` takes one, and `Gate::unrestricted()` and `Policy::open()` are for tests and tools that own their clusters, and exist only under `twigo-policy`'s `test-util` feature.
- The UI's own clients send no write or exec, in any mode: the command bus gives each plan's run clients whose gate passes exactly the writes the plan listed, still under the mode (`Clients::planned`), and only the policy mints what lets them through (`Steward::planned`) (decided 2026-12-02).
  The one exception is a dry run that the gate takes for a write, of an apply's preview or of an extension's action as it is planned, as to a group another server serves or to `/status`: the bus gives clients that pass that dry run alone, still under the mode (`Bus::previewing`).
- A way to change a cluster adds its row to the table in `crates/twigo-policy/tests/policy/gate.rs`: the request it sends, its class, and what each mode answers.
- A test that says a thing was blocked proves that the request did not leave the process, by what the server saw, and not only that an error came back.
- What the classifier cannot read as harmless is the stricter class.

## Why

The gate is the one thing between a person's mistake and production, so what it does has to be read in one place and cannot drift with each new action.
An error from the layer says nothing of whether the request also went out; a count at the server does.
A person confirms the writes a plan shows, so a run that sends another writes what nobody saw: a drain evicted the pods that came on its node after its plan, and a check in each action would drift as actions come.
The cases that matter are the unusual ones: `kubectl --sort-by` asks for whole Secrets through a Table, `nodes/*/proxy` reaches the kubelet's exec, and a `%2F` in a name routes to `exec` on the server.
