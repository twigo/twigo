# The maintainer's products are named in the README and nowhere else

Decided 2026-12-21 (ARCHITECTURE 0.2, principle 4).

## Decision

- The README says which products Twigo's maintainer works on.
  No other file names them but the dated reviews in `docs/reviews` and the check itself, and CI fails a change that does.
- What one of them needs from Twigo is built as a feature any vendor can use.
  Until extensions come (D14), a platform's clusters reach Twigo as anyone's do, through the kubeconfig and its exec plugin.
- The worked example of a provider (ARCHITECTURE 5.4 and 5.5) and the first consumer of the extension API (7.2) is Cluster API.
- Another vendor's name may stand where Twigo works with that vendor's tool.

## Why

Principle 4 said that the core names no vendor and no cloud, and neither was so.
The example of a provider and the extension API's first consumer were the maintainer's own platform, so the plan read as a client built for one platform.
And the core does name clouds, to work with their tools: which credential plugins never ask a person to sign in (`crates/twigo-kube/src/credentials/sign_in.rs`), which conditions their agents put on a node (`crates/twigo-describe/src/layout.rs`).

A check on every vendor's name would need an exception for each of those places, and would guard against a favour that nobody here has a reason to do.
The one interest that could bend Twigo is its maintainer's, so the check looks for those products alone, and in the documents as well as the code, since the plan is where the favour stood.

Cluster API is a subproject of Kubernetes' SIG Cluster Lifecycle, which nobody sells, and its [contract](https://github.com/kubernetes-sigs/cluster-api/blob/v1.15.1/docs/book/src/developer/providers/contracts/control-plane.md#cluster-kubeconfig-management) has every control plane provider keep a cluster's kubeconfig in the same place.
A provider for local kind clusters would test little: `kind create cluster` writes its context into the kubeconfig ([createcluster.go](https://github.com/kubernetes-sigs/kind/blob/v0.33.0/pkg/cmd/kind/create/cluster/createcluster.go#L88-L93)), which Twigo follows already, and running `kind` takes a native process (tier 3), not a component.

## Consequences

- The maintainer's products do not get what another vendor's tool may, such as a line among the plugins that never ask in `sign_in.rs`: their plugin runs as an unknown one does, only while Twigo's window has the focus.
- The check finds a name, not a favour done without one, which a review has to see.

## Where it is implemented

- The step in the `frontend` job of `.github/workflows/ci.yml`: `main` requires that job on every pull request, while the Rust jobs skip a change to Markdown alone.
