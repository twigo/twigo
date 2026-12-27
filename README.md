<h1 align="center">Twigo</h1>

<p align="center"><b>A desktop IDE for Kubernetes — fast, keyboard-first, and open source.</b></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/twigo/.github/main/profile/images/workbench-dark.webp">
    <img src="https://raw.githubusercontent.com/twigo/.github/main/profile/images/workbench-light.webp" alt="Twigo with the deployments of a cluster, the logs of a three-pod deployment and the logs of a crashing pod side by side">
  </picture>
</p>

Twigo opens the clusters in your kubeconfig and shows what needs attention first: the pods that fail, why they fail in plain words, and the logs of the container that crashed.
It reads the kubeconfig kubectl already uses, so contexts never live in two places.
A native app built with Rust and Tauri, with no account and no telemetry.

## Who makes it

Twigo's maintainer also builds [Segla](https://segla.io), a commercial Kubernetes platform, and [Lodia](https://lodia.io), an open-source operator for hosted control planes.
What they get from Twigo is that more people come to know them.
Their clusters open here as anyone's do, and [CI fails a change](docs/decisions/neutral-core.md) that brings either name into the code.

Twigo will never:

- ask for an account;
- charge for what is free today;
- put a server of its own between you and your clusters;
- carry code for one vendor in its core, the maintainer's products included.

The name, the domain and the keys that sign releases are the maintainer's own, not a company's.

## Status

Twigo is in early development and has no release yet, so you build it from source.
Reading clusters works today: lists of every kind, custom resources included; overviews that put problems first; logs of a whole workload; sign-in through exec plugins and OIDC.
Working on them does too: edits applied through a dry-run diff; delete, scale, restart, roll back and drain with confirmations sized to the risk; a shell in a pod, a terminal pinned to its context, port-forwards, and Helm releases, read-only.
AI agents such as Claude Code, Codex and Cursor read through Twigo's MCP server only the contexts and namespaces you grant them, never a Secret's values, and change nothing: a change they propose is a draft that you apply.
Settings and keybindings are files, `settings.json` and `keybindings.json`, that Twigo's editor completes and checks.
An extension, one file of data from [the store](https://github.com/twigo/extensions) or your own folder, tells Twigo about a product's kinds: their place in the side bar, their health and what their pages say.
Next come signed releases that update themselves.
The first beta ships for macOS and Linux, and Windows follows right after.
It supports Kubernetes 1.33 and later, and on Linux WebKitGTK 2.50 and later.
If its window stays blank on Linux, quit it and run `twigo --safe-rendering`, which renders without the GPU.

## Build from source

You need Rust through rustup, pnpm 12, and on Linux the [Tauri system libraries](https://v2.tauri.app/start/prerequisites/#linux).

```bash
pnpm install
pnpm tauri dev
```

## Learn more

- [Contributing](CONTRIBUTING.md): the setup and the checks before a pull request.
- [Writing an extension](docs/extensions.md): what an extension can say, and how to check one.
- [Architecture](docs/ARCHITECTURE.md): the design and the decisions behind it.
- [Performance budgets](docs/bench.md): what is measured at 5,000, 20,000 and 50,000 pods, and the latest results.
- [Security policy](SECURITY.md): how to report a vulnerability.

## License

[Apache-2.0](LICENSE).
