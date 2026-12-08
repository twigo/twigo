# A shell, an attach and a forward ask RBAC for the verbs their release needs, and a refusal says which one is missing

Decided 2026-12-08.

## Decision

- Shell, Attach and Forward need `get` on `pods/exec`, `pods/attach` and `pods/portforward` on Kubernetes 1.33 and 1.34, and `get` and `create` from 1.35.
  Twigo opens each over a WebSocket, which the API server authorizes as `get`, and from 1.35 as `create` too.
- Their commands require both through `access_review`, disabled with the missing verb as the reason; the reason for `get` adds that Twigo needs it where kubectl's SPDY needs only `create`, as the refusal's words do.
  `create` is required only where `cluster.streamNeedsCreate` is true, which the webview sets on a list's and an object page's scope from the context's `cluster_version`, whose `streamNeedsCreate` Rust answers (`twigo_kube::release`, the one place that parses the release), so the webview copies no rule.
  A release that is not known, or not read, requires `get` alone, and a refusal that may come says the rest.
  Forward asks across the row's namespace, as the other keys without a name do.
- A `403` on the upgrade of a shell, an attach or a forward is diagnosed through the session's own clients: a SelfSubjectAccessReview for `get` on `pods/<subresource>` of that pod, then, where the release whose features the cluster runs is 1.35 or later, for `create`: `emulationMajor` and `emulationMinor` of its `/version` where it carries them, else `gitVersion`.
  The first refused ends the stream as `stream.get-refused` or `stream.create-refused`, kind Forbidden, whose words replace the API server's and name the pod, the subresource and the verb, and whose `server` keeps its reason and causes.
  The words can be replaced because the review confirms that the person lacks the verb whatever admission, which runs before the check that refuses, said.
  Both allowed, a release before 1.35 or one that cannot be read, or a review that fails, leave `server.forbidden`.
  The reviews and the read of the release have 5 s together, since the API server's answer has come already and a person's start waits on the diagnosis; past it the refusal stays `server.forbidden`.
- A forward stays transient on a `403`: a system's proof goes `Reconnecting` with the diagnosed words, and a person's start fails the forward with them.
- A role that grants `create` on a subresource and no `get` stays unsupported, since kube-rs has no SPDY, which kubectl falls back to.
  TODO.md keeps the line for an SPDY fallback, should people meet it.

## Why

- Twigo cannot open a stream kubectl opens: kubectl's WebSocket upgrade fails with `get` refused, its handshake error is an upgrade failure, and it opens the same stream over SPDY's `POST`, which needs `create` alone ([`exec.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/kubectl/pkg/cmd/exec/exec.go#L158-L160), [`roundtripper.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/client-go/transport/websocket/roundtripper.go#L128-L156)).
  A person with such a role sees `403` in Twigo and a working shell in kubectl, and the API server's words do not say why, so the disabled verb's reason, which the person meets first, and the refusal that follows say it.
- The second check's refusal carries RBAC's reason, which is empty, so the message is `pods "web-0" is forbidden: ` and says no verb ([`ensureAuthorizedForVerb`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/pkg/registry/core/pod/rest/authorize.go#L31-L63), [`rbac.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/plugin/pkg/auth/authorizer/rbac/rbac.go#L121-L126)).
  The check is in each subresource's `Connect` behind `AuthorizePodWebsocketUpgradeCreatePermission`, Beta and on by default from 1.35 ([`ExecREST.Connect`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/pkg/registry/core/pod/rest/subresources.go#L180-L186), [the gate](https://github.com/kubernetes/kubernetes/blob/v1.35.0/pkg/features/kube_features.go#L1152-L1154)), and v1.37.0 holds it the same ([`kube_features.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/features/kube_features.go#L1370-L1372)).
- A kube-apiserver started with `--emulated-version=1.34` is a 1.35 binary with the gate off, since the gate's first spec is 1.35 ([`featureSpecAtEmulationAndMinCompatVersion`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/component-base/featuregate/feature_gate.go#L882-L901)), and its `/version` keeps the binary's `gitVersion` and adds `emulationMajor` and `emulationMinor` ([`Info`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/component-base/compatibility/version.go#L176-L200)).
  Kind v1.34.11 and v1.37.0 both carried them, equal to their binary's (`kubectl get --raw /version`, 2026-12-08); a server that emulates another release was not run.
- A review before the upgrade turns a `403` into a disabled verb with its reason, and the review after it names what a role lacks where the offer could not know: a cluster whose release is unread, and a rule that lists `resourceNames`, which Forward's offer cannot see.
- A SelfSubjectAccessReview is classed a read, which the gate lets through for the UI and the terminal in every mode (`crates/twigo-policy/tests/policy/gate.rs`, the row "access review"), so the session's clients send it under a read-only context too.
- What each role did, with a kind node of v1.34.11 and v1.37.0 (`cargo test -p twigo-core --features live --test live bus::streams -- --ignored`, 2026-12-08):

  | Role on `pods/exec`, `attach`, `portforward` | 1.34.11              | 1.37.0                  |
  | -------------------------------------------- | -------------------- | ----------------------- |
  | `create`                                     | `stream.get-refused` | `stream.get-refused`    |
  | `get`                                        | opens                | `stream.create-refused` |
  | `get`, `create`                              | opens                | opens                   |

  `access_review` answered each role as the server did, for the three subresources and both verbs.
  A forward whose role lost `get`, or `create` on 1.37, while it ran went `Reconnecting` with the same code.

## Limits

- Forward asks across the row's namespace, so a rule that lists `resourceNames` on `pods/portforward` disables it for every row there, although the server would let the named pod through (not verified on a cluster).
- The extra reviews are not measured: Shell and Attach add four keys of the list's own resource, asked by the row's name, and Forward two, asked across the namespace.
- A gate turned off by a flag (`--feature-gates`) on a release that has it is not seen, since `/version` says nothing of it: the offer keeps Shell, Attach and Forward disabled until `create` is granted, though the server would open them, and the diagnosis tells a `403` of admission to a person who lacks `create` as `stream.create-refused`.
  Whether a managed cluster turns the gate off is not checked.
