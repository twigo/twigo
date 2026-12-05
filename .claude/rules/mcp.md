---
paths:
  - "crates/twigo-mcp/**"
  - "crates/twigo-core/src/agent.rs"
  - "crates/twigo-core/src/agent/**"
  - "crates/twigo-redact/src/gitops.rs"
  - "crates/twigo-redact/src/credentials.rs"
  - "crates/twigo-ipc/src/mcp.rs"
  - "crates/twigo-policy/src/audit.rs"
  - "packages/workbench/src/agents/**"
---

# Agents and the MCP server

- Every read for an agent goes through the client's own clients, which `Agent::reach` makes as `Actor::Mcp` of the context's and whose gate decides each request against the person's grant on the cluster they reach: never the UI's clients, the hub or a read the UI made ([decision](../../docs/decisions/mcp.md)).
  Nothing in an agent's call waits for the person, a sign-in, the approval broker, a dialog or a page: what would wait answers at once in Twigo's words.
- An agent never reads a Secret's values or annotations, a Helm release's values or manifest, the copies of an object its annotations hold (`COPIES` in `crates/twigo-redact/src/lib.rs`), or the Helm values a controller's object carries, which `twigo_redact::gitops` masks by the fields named `values` and `valuesContent` under the `spec` of every object whose group is not Kubernetes's own, and by its table `KNOWN` where a known controller keeps them elsewhere.
  A controller found later to keep values elsewhere is a row of that table, never a check of its own, and the masking of other kinds' values is best effort: such a find is a row to add, not a bug that holds a release back.
  A read of Secrets goes only through `Agent::clients_for`, which checks the grant and gives clients for that one read (`Clients::masked`), an object leaves the core only through `twigo_redact::for_agent`, or `twigo_redact::mask_for_agent` before `describe` builds its overview, and a release only as its summary, its scrubbed notes, its masked values and the objects its manifest makes, by name, in the namespaces the grant reads (`agent/releases.rs`).
  A new tool, or a new kind an agent reads, joins the canary, `a_planted_secret_reaches_no_answer_audit_line_or_log_line` in `crates/twigo-core/tests/core/agent.rs`, which finds its planted value in no answer, no audit line and no log line.
- Each call is one `mcp` line of the audit log, which `Agent::call` writes as the call ends, whatever ends it, a panic or a cancel included, and `Agent::refused` for a call the MCP server refuses before the core: it names kinds, namespaces and names, never an argument's value, a filter, a selector, a field or anything answered.
  A new text field of `McpCall` or `McpTarget` gets a bound of its own in `crates/twigo-policy/src/audit.rs`, as an agent sends texts of any length, and a new list of targets gets a bound on its count, as `NAMESPACES` and `CHECKS` in `twigo_ipc::mcp` bound `list`'s and `access`'s in their schemas and in the core.
  A text of an agent's that Twigo parses gets bounds in its schema and in the core, checked before it is parsed, as `FIELDS`, `FIELD` and `DEPTH` bound `get`'s JSONPath, `FILTER` a filter, whose regex an agent's `logs` builds as a DFA within the bounds of `DfaFilter` (`crates/twigo-cache/src/view/filter.rs`), never as a `regex`, whose search costs what its pattern does, so `open_in_twigo`'s `text`, which the window filters with one, is a substring, and `SELECTOR` and `REQUIREMENTS` `open_in_twigo`'s label selector, whose requirements alone are counted after a parse that its length bounds, and what all of a call's texts say together costs no more than walks of the object, as a field's `Shape` in `crates/twigo-core/src/agent/fields.rs` and the one field of a call that walks each node hold.
- What a call makes of what it reads, the decode of each answer, the parse of `get`'s fields and the build of `logs`' filter, runs as a job of its client's (`Agent`'s `twigo_cache::once::Jobs`, `crates/twigo-core/src/agent/work.rs`) on the blocking pool, one job of a client and two of all clients at once, never on an async worker, which `an_agent_s_slow_work_leaves_another_client_s_call_and_the_window_answering` holds.
  The discovery and OpenAPI documents a call reads come from caches Twigo shares with the window, loaded and parsed on the blocking pool through `twigo_panic::blocking`, outside the client's job.
- A tool only reads, with no write, exec or forward behind it (D15), and stays annotated read-only, not destructive, idempotent and closed-world in the one list of `crates/twigo-mcp/src/tools.rs`.
- A result goes out within 40,000 characters, cut by the read that makes it with `whole`, `first` or `newest` of `crates/twigo-core/src/agent/cap.rs`, so its audit line counts what went out, and a failure says Twigo's own words or its code alone (`said` in `crates/twigo-mcp/src/answer.rs`), never what a server or a webhook wrote.
  Each of the three takes the result as JSON and first masks the credentials in each of its strings (`crates/twigo-core/src/agent/scan.rs`), a list's items from the end it keeps and none past the first that does not fit; a format joins `FORMATS` in `crates/twigo-redact/src/credentials.rs` with its source, and only where its false positives are rare.
- The names, descriptions and input schemas of all the tools stay under the 12,000 bytes that `the_schemas_hold_nothing_a_model_or_a_validator_gains_from_and_what_the_model_reads_stays_short` (`crates/twigo-mcp/tests/mcp/tools.rs`) holds, as an agent pays for them in its model's context: a new tool makes its room by saying less before the bound moves.
- An agent's open moves nothing the person uses while the window has the focus: it adds a tab that is not active (`Editors.add`) and tells of it in the status bar, never by moving the focus and putting it back, which `packages/kube/src/agentOpens.test.tsx` holds with the keys in a real list.
- In the window an agent's ask is the quiet entry of the status bar, never a toast or a dialog, and a grant is given only through the plan `mcpGrant` and its confirm dialog; the grant sheet's sentence (`grantLine` in `packages/workbench/src/agents/words.ts`) repeats the plan's in `crates/twigo-core/src/actions/grant.rs`, so the two change together.
