# A debug container only waits, held by the shell beside it, with the rights of the container it looks into, and a form asks before it is added

Decided 2026-12-24 with the owner, the form from three variants on a live cluster (ARCHITECTURE 4.6, 6.3, 6.4).

## Context

A container built without a shell, as distroless images are, gives Shell nothing to run, and a container that crashes is gone before a shell opens.
Kubernetes answers both with an ephemeral container: one more container in the running pod, which may join another's processes and see its files.
`kubectl debug` adds one, with four things a tool that a person clicks should not pass on:

- It attaches to the container's main process, so what the terminal shows goes to the pod's log, as kubectl itself warns ([`attach.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kubectl/pkg/cmd/attach/attach.go#L327)).
- That process has a terminal, and it runs on after the client is gone: 12 s later it still ran, with `stdinOnce` and without (kind 1.37.0, containerd 2.3.4, 2026-12-24).
- Its default profile adds `SYS_PTRACE` ([`allowProcessTracing`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kubectl/pkg/cmd/debug/profiles.go#L419-L428)), which Pod Security's `baseline` does not allow ([the allowed ones](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/pod-security-admission/policy/check_capabilities_baseline.go#L62)), so a namespace that enforces `baseline` or `restricted` refused it, and in a pod with `runAsNonRoot` an image that runs as root waited in `CreateContainerConfigError` (the same cluster).
- A target that never ran is `unable to find target container` ([`getTargetID`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kuberuntime/kuberuntime_container.go#L128-L136)), said by the kubelet in the container's status, after the container was added.

And a container that was added stays: the API server refuses to remove or change it, and a static pod takes none ([`ValidatePodEphemeralContainersUpdate`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/apis/core/validation/validation.go#L6453-L6486)).

## Decision

- **The main process only waits, and the shell runs beside it.**
  It reads its stdin and prints nothing (`HELD` in `crates/twigo-sessions/src/shell/debug.rs`), the session holds it by an attach, and the terminal is an exec of the same container, so nothing typed or shown reaches the pod's log.
  With `stdinOnce` and no terminal its stdin closes with the attach, so the container ends with its tab, with Twigo or with the connection.
  One that nobody took hold of ends by itself 30 s after it started, as when the tab closed while the image was pulled.
- **By default it has the rights of the container it looks into**: that container's security context, with the user and the group it really runs as, which its status says from 1.33 ([the gate](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/features/kube_features.go#L2216-L2220)) where the container runtime reports it, as containerd does from 2.0.
  A namespace that let that container in lets this one in, and the kernel opens `/proc/1/root` to the same user.
  Root with `SYS_PTRACE` is the other choice, for the files of any user.
- **A container that stays up is looked into; one that does not lends what it starts with.**
  One that does not run, or that restarted in the last ten minutes, would take the debug container with it or never be found, so the debug container stands beside it with its variables and its volumes.
- **It is a plan of the command bus** with a shell's friction (6.4), and `kubectl debug` with the same rights as its command line, where the container stays up.
- **A form asks, in the tab the terminal will take.**
  `Debug…` opens a tab of the panel that says what is added, the container, the image and the rights, with what each choice means, and adds nothing.
  All of it is filled in, with the cluster's last image that ran, and the focus is on the image, so Enter starts.
  A start that opened no shell comes back to the form with the reason, and so does `Change…` while an image is still pulled.
- **It is offered where a shell is missing**: by `Debug…` and ⇧D on a pod, and in a shell's tab that ended for want of a shell.

## Why

The variants were a start at once with the last image, two pickers in quick access for the container and the image, and the form.
A start at once is one press shorter, and what it adds cannot be taken back: the pod lists it until the pod is deleted.
The pickers have no room for the rights, for what a choice means, or for the reason of a start that failed, and the pull of an image is where a debug container fails most.

The image a person last used is kept rather than set: it is a habit, not a policy, and one place that asks needs no second one that is configured.

## Limits

- The container ends together with the one whose processes it shares: within a second of that one's death it was killed, exit 137 (kind 1.37.0, 2026-12-24).
  Its tab names this among the causes of the code, since a deleted pod and a lack of memory give the same one.
- A container that has not run yet, or whose runtime does not report its user, may name no user at all: its image's is not in the pod.
  The debug container then runs as its own image's, which may not open the container's files, and the form and the plan say so.
  Where the pod asks for `runAsNonRoot`, an image that runs as root does not start, and the tab shows the kubelet's reason with `Change…`.
- A container whose binary has file capabilities is not open to its own user, by the kernel's rule (ptrace(2), "Ptrace access mode checking"), so its files need Root: CoreDNS v1.14.6 answered `Permission denied` to its own user and opened to Root (kind 1.37.0, 2026-12-24).
- `edit` and `admin` name `pods/exec` and not `pods/ephemeralcontainers` ([`editRules`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L162-L168)), so a person with either is refused, and the disabled command says it.
- An image with no `sleep` is not ended by itself while nobody holds it.
- A pod on Windows gets none: Twigo opens `sh`.
- A profile for the network (`NET_ADMIN`), a debug copy of a pod and a shell on a node are not built.

## Enforcement

- The live tests in `crates/twigo-core/tests/live/bus/debug.rs` hold the user, the files, an empty log, the end with the tab, a container that does not run, the command line and a role that may not.
- `packages/kube/src/debug/debug.test.tsx` holds the form, the way back to it and the image that is kept.
