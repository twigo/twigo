# kuberc's credential plugin policy binds Twigo's plugins, a kuberc that cannot be used denies, and trust covers the program a command resolves to

Decided 2026-12-08; `v1` and the end of `KUBECTL_KUBERC` with kubectl 1.38 on 2026-12-25 (ARCHITECTURE 4.10, 6.2, 6.4).

## Context

kubectl 1.37 reads a policy for exec credential plugins from its kuberc: `credentialPluginPolicy` is `AllowAll`, `DenyAll` or `Allowlist`, and `credentialPluginAllowlist` lists the commands an allowlist lets run ([`LoadKuberc`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L357-L377), [`decodePreference`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/marshal.go#L40-L105), [the `v1beta1` Preference](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/config/v1beta1/types.go#L76-L133)).
client-go checks it right before each run of a plugin, and matches an allowlist against the command and the program it resolves to ([exec.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/plugin/pkg/client/auth/exec/exec.go#L581-L703)).
Twigo ran its plugins without reading kuberc, so a person or an organisation that denied a plugin to kubectl still had it run by Twigo.

Twigo ran a bare command, such as `aws`, through the child's `PATH`: the entry's `PATH` where its `env` set one, else the login shell's.
client-go looks it up on kubectl's own `PATH` and ignores the entry's.
Trust covered the command as written, so trusting `aws` trusted whatever `aws` a `PATH` found at each run.

kubectl is lenient only with a default file it cannot read or find a usable Preference in: it warns and runs every plugin, while the same in a file that `KUBERC` or `--kuberc` names fails kubectl ([`DefaultGetPreferences`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L385-L418)).
A Preference it reads is validated whichever file it came from, and an invalid policy, alias name or option name fails kubectl ([`Apply`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L96-L132), [`validate`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L502-L538), [`ValidatePluginPolicy`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/plugin/pkg/client/auth/exec/exec.go#L661-L674), [the exit](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/cmd/cmd.go#L375-L379)).

## Decision

- **Twigo checks kuberc's policy as client-go does**, right before each run and before it hands out a kept credential, with client-go's validation, matching order and words, and the kuberc's path in front of them.
  It finds the file from the login shell's environment, in kubectl's order: `KUBERC=off` turns it off, a `KUBERC` that is set names it, and else it is `$HOME/.kube/kuberc`.
  `KUBECTL_KUBERC=false` turned it off too up to kubectl 1.37, and 1.38 has no such gate ([1.37's](https://github.com/kubernetes/kubernetes/blob/v1.37.4/staging/src/k8s.io/kubectl/pkg/cmd/util/helpers.go#L433), [1.38's](https://github.com/kubernetes/kubernetes/blob/v1.38.0/staging/src/k8s.io/kubectl/pkg/cmd/util/helpers.go#L426-L440)).
  Twigo does not read it: it cannot tell which kubectl a person runs, and a policy that denies must not be passed over by a variable the latest one ignores.
  It reads the first document that is a Preference of `v1`, `v1beta1` or `v1alpha1` and decodes, as kubectl does, and only the policy's fields: the others count only for their types, which decide whether a document is one.
  A `v1alpha1` Preference has no policy and allows every plugin, as in kubectl.
  `v1`, which kubectl 1.38 writes ([`SavePreference`](https://github.com/kubernetes/kubernetes/blob/v1.38.0/staging/src/k8s.io/kubectl/pkg/kuberc/marshal.go#L127)), is `v1beta1` without the deprecated `name` of an allowlist's entry, so an entry that has only a `name` there names no command, and the policy is invalid.
- **A kuberc that cannot be used denies every plugin** and raises `kuberc.unreadable` in the problems list: a file that exists but cannot be read, such as a kuberc that is itself a link whose end is missing, a file with a document separator that apimachinery's [`YAMLReader`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/util/yaml/decoder.go#L403-L439) refuses anywhere in it, one with no usable Preference, an invalid policy, or a file `KUBERC` names that is not there.
  No file at the default place allows, as in kubectl, and a `~/.kube` that is a link whose end is missing reads as no file, as kubectl reads it.
  kubectl reads the documents one by one, each with the line that ends it, and stops at the first usable Preference, so a separator it refuses fails its read where it comes before that Preference or ends it, and is never read after that, where Twigo denies.
  This is stricter than kubectl for a default file it cannot read or find a usable Preference in, since the policy is a security knob, as client-go's own comment on a misspelt allowlist says: a mistake must not let a plugin run that the person meant to deny.
- **The core reads the kuberc at each change its watch sees and at a tick every 2 s**, whether the watch runs or not.
  The watch only makes a change seen sooner; the tick makes sure it is seen, as where the watch could not start or the OS will not watch a directory on the file's way, which each tick tries again.
  Reading one small file every 2 s costs nothing worth measuring.
- **A read that has not answered in 5 s denies every plugin**, as a kuberc that cannot be used does, until it answers: a file system that hangs, such as a dead network mount, would hang kubectl too, which then runs no plugin.
  The reads and the starts of the watch run on the blocking pool, one at a time, so that such a file system holds up neither the runtime nor a move to another place.
- **A read that loosens the policy in force waits to be read again.**
  A read that lets no plugin run that the policy in force does not is taken at once, and one that lets more run once the file has read the same for 200 ms, or for 2 s where the read finds no file, so that a write caught halfway or a file deleted to be written again loosens nothing.
  The count starts when the first such read has returned, and other bytes, or a read that is taken, start it again.
  A follow of a new place loosens from the policy in force at the old one.
  Only the first read while no policy is in force takes a file that is not there at once, so a person with no kuberc does not wait for the first plugin.
- **A policy that starts denying drops the credentials its plugins keep at once**, and a denied plugin is shown apart in the first start's review, with kuberc's reason and nothing to trust.
  A denial is `credentials.plugin-denied`, which no request retries.
- **A bare command resolves on the login shell's `PATH` by Go's `LookPath` rules**, ignoring a `PATH` in the entry's `env`, as client-go resolves it on kubectl's: an empty element is the current directory, a program found through a relative one is refused, and the file must be executable.
  The runner spawns the resolved program with the command as its `argv[0]`, which is client-go's argv, so the program the allowlist checked is the one that runs.
  A bare command that does not resolve says `credentials.plugin-missing`, with the kubeconfig's install hint, before trust is asked.
  kuberc's policy comes first: under an `Allowlist` that does not list the command as written, client-go's check cannot resolve it either, so it says `credentials.plugin-denied`, in client-go's words (`plugin path "aws" cannot be resolved for credential plugin allowlist check`), with no install hint.
- **Trust covers the command as written and the program it resolves to**, with its arguments and environment.
  A change of the login shell's `PATH` that resolves the command elsewhere asks again.
  `trust.json`'s format stays, and the digests of the trust it held before stop matching once, which no release has shipped.
- **A plugin runs only when kuberc allows it and the person trusts it.**

## Consequences

- An allowlist resolves its bare entries afresh at each check, where client-go keeps what one resolved for the authenticator's life: kubectl's process is short, and Twigo's runs for days.
- A context whose plugin is missing or denied looks again every 2 s while a page follows it, since an allowlist's entries and the command resolve on programs that may be installed later, and nothing tells Twigo.
- A login shell with no `HOME` has no kuberc, where kubectl would read `.kube/kuberc` below its working directory.
- While the login shell's environment fails, Twigo follows the kuberc of its own environment, as it does for `PATH`, `HOME` and `KUBECONFIG`: a `KUBERC` set only in the shell's rc file is not seen until Retry succeeds, and trust still holds.
- kubectl in a terminal reads kuberc itself, and the credential Twigo's policy proxy sends upstream comes through the same runner, so the policy holds there too.
- Only Unix's `LookPath` is mirrored; Windows is not.
