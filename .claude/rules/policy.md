---
paths:
  - "crates/twigo-policy/**"
  - "crates/twigo-kube/src/client/**"
  - "crates/twigo-core/**"
---

# The gate

- A new way to change a cluster adds its row to the table in `crates/twigo-policy/tests/policy/gate.rs`: the request, its class, and each mode's answer ([decision](../../docs/decisions/policy-gate.md)).
- The policy names only the actors and locks that exist: a new principal comes with its rule and its rows in that table, and a provider's lock gets code when a provider lists contexts ([decision](../../docs/decisions/policy-names-what-exists.md)).
- A test that says a thing was blocked proves it by what the server saw.
- What the classifier cannot read as harmless is the stricter class.
- A test or tool writes only to `kind-*` and `kwok-*` contexts, and `Gate::unrestricted()` and `Policy::open()` are only for those: they exist only under `twigo-policy`'s `test-util` feature, which the tests, the examples and the bench harness turn on, so the app's own build (`pnpm tauri build`, CI's `app` job) cannot call them; a command run for the whole workspace builds the app with the feature, as the bench harness is one of its members.
- Clippy refuses `kube::Config::infer`, `Client::try_default` and the other calls that read the person's kubeconfig or the in-cluster account (`clippy.toml`): a test or tool builds its `Config` from `TWIGO_TEST_KUBECONFIG`.
- A new kind of audit line is a recorder of `Audit` that its producer calls: nothing outside `twigo-policy` builds a line ([ARCHITECTURE 6.4](../../docs/ARCHITECTURE.md#64-read-only-enforcement-twigo-policy)).
- The UI's own clients send no write or exec: a write goes out only as a plan runs, with the clients the bus makes for the plan's writes (`Clients::planned`), but for a dry run that the gate takes for a write, of an apply's preview or an extension's action, which the clients the bus makes for it pass alone (`Bus::previewing`); a test that writes as the UI takes such clients, or `Gate::unrestricted()` where it owns the cluster ([decision](../../docs/decisions/policy-gate.md)).
- What changes the policy as a person would, or mints an approval, the gate of a plan's clients included (`Steward::planned`), is a method of the `Steward` that `Policy::new` hands out, which only the core's command bus, its approval broker and an agent's reads hold; a test takes the one its `Policy::new` returned, or `Steward::of` under `test-util`, and reads a core's policy through `Core::policy`, also under `test-util`.
  An agent's reads (`crates/twigo-core/src/agent.rs`) take it from `Bus::steward` only to mint `Steward::masked`, which lets one `get` or `list` of Secrets out through the MCP client's own gate, whose rule refuses `SecretRead` in every mode, once the client's grant covers it, and which weighs that read before anything is sent (`Gate::weigh`).
  That read is safe to let out because the core masks every value of what it answers before the agent sees it (`twigo_redact::for_agent`, a Helm release's masked values and the objects of its manifest by name), and the agent's clients never read a Secret any other way.
