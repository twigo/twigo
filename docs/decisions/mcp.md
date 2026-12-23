# Agents read through `twigo mcp` only what the person granted, change nothing and never wait for them

Decided with the owner on 2026-12-04 (ARCHITECTURE 0.1 D15, 4.7, 4.8, 6.4, 6.6).

## Context

D5 makes the core an MCP server, and D15 says that agents read and propose while the person applies.
Neither said who an agent is on the stdio pipe an agent starts, what a grant holds and how long, what an agent sees of a Secret or of a Helm release, what a call answers where nothing is granted or where Twigo is not running, or how the window asks the person.
The section of ARCHITECTURE that came before planned a Streamable HTTP endpoint with pairing tokens, grants of `read + approved writes` capped by the context's mode, and approvals in Twigo's window, which D15 had already set aside.

## Decision

1. **Identity.**
   Connect an Agent… makes a client: an id that Twigo makes and writes into the agent's launch command, `twigo mcp --client <id>`.
   Grants are given to the id, and the name the agent gives itself is a label only.
   The documents and the dialog say plainly that this is no boundary against code that runs as the person.
2. **Secrets.**
   An agent sees a Secret's name, type, keys and the size of each value, never a value.
   Its gate refuses reads of Secrets in every mode, and Twigo makes the masked view itself, of the read it makes, and audits it.
   Restated on 2026-12-05: masking keeps values out of the model's context, its provider and the agent's transcripts, and is no boundary, as an agent with a shell and the person's kubeconfig reads them itself; the grant and the person's RBAC are the boundary.
   Guaranteed, held by a test and a bug where broken: a Secret in every shape, read directly or inside another object, a Helm release's storage, the copies of an object in its annotations, last-applied and the known others, and what `describe` says.
   Best effort, and said so: the values inside other kinds, by the rule of field names and the table of known controllers, where a controller found later is a new row, not a release blocker.
   A scan of the credential formats whose false positives are rare, over every text an agent receives, is a net under both.
   The documents name the bypass, the agent's own shell and kubeconfig, and the hard limit, a context whose credential is bound to `view`.
3. **Grants.**
   A grant is a client's on one context: the namespaces it reads, a list or all, and whether it reads the pods' logs; `events` and `describe` are reads under it.
   Only Twigo's window gives one, and a withdrawal acts at once.
   It holds while the context names the cluster it was given on, by a digest of the server and the certificates it is trusted with.
   It has no expiry, the list of grants shows when each was last used, and the context's mode no longer caps it.
4. **No grant.**
   A call on a context with no grant answers at once, `no grant for <context>; the person grants it in Twigo`, and the audit log notes it.
   The window shows a quiet notice that opens the grant sheet.
   An agent's call never waits for the person, and nothing of it is modal.
5. **A context on every call.**
   Every tool but `contexts` requires `context`, and no session keeps one.
6. **The tools.**
   Ten: `contexts`, `list`, `get` with `fields`, `describe`, `events`, `logs` of a pod or of a workload with a start, a filter, a level and `truncated`, `schema`, `access`, `open_in_twigo` and `diff`; Helm releases are a kind that `list` and `get` read.
   No metrics tool and no MCP prompts.
7. **Two steps.**
   The nine read-only tools come first, and `diff` and drafts after them.
8. **Twigo not running.**
   `twigo mcp` stays up, answers the protocol and the tool list itself, and each call says that Twigo is not running.
   The next call after Twigo starts goes through, and nothing launches Twigo.
9. **Platforms.**
   macOS and Linux now; on Windows `twigo mcp` says that MCP is not available yet.

Taken as proposed, without a question of their own:

- The shim passes the agent's lines, and rmcp, the grants, the policy, the masking and the audit live in the app; the shim answers on its own only while no app serves its socket (8).
- A socket per user in each platform's place, in a directory of mode 0700, with each end checking the user of the other.
- `TWIGO_MCP_SOCKET` names another socket in debug and bench builds only.
- rmcp pinned at `=3.15.0`, serving both eras of the protocol, with its own logging never at `debug`, which a test holds.
- A result is structured content and the same JSON as text, cut at 40,000 characters with a structured `truncated`; `logs` reads 100 lines unless asked for more.
- A session is one `twigo mcp`; drafts get ids Twigo makes, bound to the client.
- `readOnlyHint` on every tool, a rate limit per client, an audit line per call and per refusal, written at once, and an exact snippet for each agent, each tried in its agent before a release.

The window, chosen with the owner on live variants of it:

- The agents live on their page, `twigo:///agents`, and no quick input lists them.
- An agent's ask is one of the things that wait quietly at the side bar's foot ([no status bar](no-status-bar.md)), not a toast, and one ask opens the same menu as several: Grant… and Not now.
- The page's columns line up across the clients' cards.

## Why

- An id in the launch command is what Twigo can bind a grant to on a stdio pipe: the name an agent gives itself is its own word, and a process of the person's says nothing about itself that another of their processes cannot say too.
  Anything that runs as the person reads `~/.kube/config` already, so the socket keeps out other users, and a grant per client bounds what an agent reads by mistake, not what code running as the person can do.
- An agent's answer can go wherever its other tools reach, so a Secret's value never enters one; keys and sizes are enough to reason about a workload's configuration.
  Twigo masks by what an object is and where it keeps values, a Secret with its annotations, a release and the Helm values of a controller's object, as the window masks Secrets and releases, since masking by the patterns of a value misses what no pattern names ([decision](helm-release-masking.md)).
  A pattern does name a credential of a known format in any text, a ConfigMap's, an event's or a log line's, so a scan of those formats catches what the masking by shape cannot reach; it keeps to formats whose false positives are rare, as a mask on a name or a digest would cost the agent the object (ARCHITECTURE 6.6).
- Masking is no boundary: an agent whose client runs a shell reads with kubectl whatever the person's credential reads, and RBAC names kinds, not fields, so `view` keeps Secrets out but lets a custom resource's values in.
  What masking does is keep values out of what the model, its provider and the transcripts hold for what goes through Twigo, which is why the documents say where it stops.
  Of a release's manifest an agent reads only which objects it makes: a chart may render any value into any object, so no scrub of its text holds them all, and the objects themselves are reads under the grant.
- No list of kinds holds every controller that keeps Helm values, so an object whose group is not Kubernetes's own has each field named `values` or `valuesContent` under its `spec` masked, and a table names where known controllers keep them elsewhere (ARCHITECTURE 6.6).
  That masks fields of those names that hold no Helm values too, such as the `values` that an Argo CD `ApplicationSet`'s generators pass to its template ([applicationset_types.go](https://github.com/argoproj/argo-cd/blob/v3.6.4/pkg/apis/application/v1alpha1/applicationset_types.go#L396-L397)): a name cannot tell them apart, a value let out costs more than a field an agent cannot read, and the person sees every object as stored in Twigo.
- A context's name can move to another cluster with an edit of a kubeconfig, and a grant given on a staging cluster must not read production by its name.
- Every mode lets reads through, so a mode that capped a grant that only reads would say nothing.
- An agent's call that waited for the person would hang while nobody looks at the window; a refusal at once in words lets the agent tell the person, and the quiet entry puts the grant one click away without taking their attention from what they do.
- A call that names its context says which cluster it read in its answer, its refusal and its audit line, where a context kept by a session would read wherever the session last pointed.
- Agents start their servers as they start, often before Twigo: a `twigo mcp` that answers the tool list and says that Twigo is not running keeps an agent's configuration working, and one that launched Twigo would open it for every agent that starts.
- rmcp 3.15.0 logs each request's arguments and each result at `trace` ([`received request payload`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2125), [`response message payload`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2185)), which would put what an agent read in the log, so its target is capped and its version pinned, and an upgrade is a change that reads what it logs.
- A loop that calls a tool again at once would turn each call into requests to the cluster, which the rate limit stops before any is sent, while each call it refuses is still a line of the audit log, so the log shows the loop.

## Consequences

- An agent reads nothing until the person grants it a context in the window, and each other context it needs is another grant.
- A context that moved to another cluster leaves its grants on the page as moved, reading nothing until they are given again.
- While `grants.json` cannot be read, no agent reads through Twigo ([decision](kept-files.md)).
- A session is one `twigo mcp` process, whose number each of its connections names, so a `twigo mcp` that reconnects after Twigo restarts goes on in its session.
- Every call is one audit line as it ends: one the agent cancels says `cancelled`, and one the MCP server refuses before the core, of a tool it does not serve, over the rate limit, with arguments that fit no schema, with protocol metadata that rmcp refuses once a session has started, with params that fit no call, or of a client that is no id, says `failed` with its code and names the context its arguments carry, while a call whose params fit one and that rmcp refuses before a session starts leaves no line (ARCHITECTURE 6.6); each text the agent sent is cut to a bound in the line (ARCHITECTURE 6.4), and a line names at most 50 targets, as a `list` names at most 50 namespaces and an `access` asks at most 50 checks.
- The core keeps an agent's ask ten minutes from when it heard it, so a page that starts within them shows it for the rest of them; a Not now on one page, a grant of it, its grant holding again on the cluster its context reaches, or its client forgotten puts it away on every page, as the core alone says when an ask ends.
- A grant on a namespace trusts the agent with what the namespace's objects hold, but for what Twigo masks and the scan finds: a value written into a ConfigMap or a container's `env`, a field of any name of a kind Twigo knows nothing of, a Secret or Helm values written as text, as in a patch, a file a Fleet bundle carries or an `ApplicationSet`'s `templatePatch`, a Helm-based operator's custom resource, whose `spec` is its release's values, and text that a controller writes in a status or a description, such as Helm's error text, which can quote a value, reach the agent as they stand.
- A credential of a format the scan reads reaches the agent as its size in any text of an answer, a header's value only in the shapes ARCHITECTURE 6.6 lists, and a credential of any other format, or a header's value in any other shape, as it stands.
- An agent with a shell reads what Twigo masks through the person's own kubeconfig, unless its client's deny rules or sandbox keep it out; a context whose credential is bound to `view` is the hard limit for Secrets.
- Windows has no MCP until a socket of its own is built for it.
- A test runs the launch command of Claude Code's snippet against the development host; no test runs an agent.

## Where it is implemented

- `crates/twigo-mcp/`: the socket's place (`endpoint.rs`, `directory.rs`), the listener (`listen.rs`, `preamble.rs`), the shim (`shim.rs`, `said.rs`, `away.rs`), the server and its tools (`server.rs`, `tools.rs`, `slim.rs`, `answer.rs`, `limit.rs`), the binary an agent's launch names (`binary.rs`) and the snippets (`snippets.rs`).
- `crates/twigo-core/src/agent.rs` and `crates/twigo-core/src/agent/`: what each tool reads and the cap on its result (`cap.rs`); `grants.rs`, `agents.rs`, `opening.rs` and `actions/grant.rs` beside them.
- `crates/twigo-policy/src/actor.rs`, `grants.rs`, `approval.rs` (`Masked`) and `audit.rs` (`mcp`, `grant`); the MCP client's rows in `crates/twigo-policy/tests/policy/gate.rs`.
- `crates/twigo-redact/src/lib.rs` (`for_agent`), `gitops.rs` and `credentials.rs`, which `crates/twigo-core/src/agent/scan.rs` runs over every text of an answer; `crates/twigo-sessions/src/logs/once.rs`.
- `crates/twigo-ipc/src/mcp.rs` and `grants.rs`; the cap on rmcp's log in `crates/twigo-log/src/lib.rs`.
- `apps/desktop/src-tauri/src/main.rs` and `apps/devhost/src/main.rs`; `packages/workbench/src/agents/`.
