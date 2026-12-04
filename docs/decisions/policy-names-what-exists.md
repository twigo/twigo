# The policy names only the actors and locks that exist

Decided 2026-11-28 (ARCHITECTURE 0.1 D15 and D16, 6.4).

## Decision

- The policy, its wire types and their words name only the actors and the locks that something in Twigo produces: the UI, a terminal and an MCP client; the admin's policy file, the person's choices, a kubeconfig's `twigo.readOnly` and its type, and a context nobody marked.
- A new principal, such as the MCP client of M3, comes in the change that first builds it, with its rule and its rows in the gate's table, `crates/twigo-policy/tests/policy/gate.rs` ([decision](policy-gate.md)); the MCP client came so, with D15's rule: no write, exec or forward, and no Secret's value, which `BlockReason::Agent` refuses, and no read that a grant of the person's does not cover, which `BlockReason::NoGrant` refuses ([decision](mcp.md)).
- A provider's lock gets code when a provider lists contexts (ARCHITECTURE 5.5).
  Until then D16's rule that a kubeconfig or a provider can only tighten a context stands in ARCHITECTURE's prose alone.

## Why

The catalog never set a provider's lock, as `Metadata.provider` was always `None`, and nothing outside tests built `Actor::Helm`, `Mcp`, `Extension` or `Agent`.
Yet the policy carried branches for them, the sets of locks a lasting change is weighed under counted a provider's lock, and the wire carried `ModeSource::Provider`, `LockSource::Provider`, `ProxyWhy::Provider` and `BlockReason::NoGrant`, which only an extension without its `secrets` grant produced.
Wire variants freeze with the IPC, and a rule written for an actor nobody builds is tested against no caller, so the first real principal would meet rules guessed before its design.
M3 replaces what the four actors said with D15's rule for the MCP client, and a provider comes only after D14's extensions.
This removes unbuilt surface, not a decision: D3, D4, D14, D15 and D16 stand.

## Where it is implemented

- `crates/twigo-policy/src/actor.rs`, and `Metadata`, `Outlived` and the strictest lock in `crates/twigo-policy/src/policy.rs`.
- `ModeSource`, `LockSource` and `BlockReason` in `crates/twigo-ipc/src/access.rs`, and `ProxyWhy` in `crates/twigo-ipc/src/terminal.rs`.
