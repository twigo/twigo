import {
  IpcError,
  type ApplyPreviewed,
  type ContextAccess,
} from "@twigo/protocol";
import { ACCESS, objectBatch, type FakeBackend } from "@twigo/protocol/testing";

export const base = {
  apiVersion: "v1",
  kind: "ConfigMap",
  metadata: { name: "settings", namespace: "default", resourceVersion: "7" },
  data: { a: "0" },
};
export const EDITED =
  "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: settings\n  namespace: default\ndata:\n  a: '1'\n";

export function ready(
  rest: Partial<Extract<ApplyPreviewed, { state: "ready" }>> = {},
): Extract<ApplyPreviewed, { state: "ready" }> {
  return {
    state: "ready",
    id: 1,
    live: base,
    result: { ...base, data: { a: "1" } },
    warnings: [],
    removals: [],
    ignored: [],
    strategy: "serverSideApply",
    ...rest,
  };
}

export const POLICY_LOCK: ContextAccess = {
  ...ACCESS.production,
  source: {
    kind: "policyFile",
    file: "/Library/Application Support/Twigo/policy.json",
    pattern: "prod-*",
  },
};

/** Opens each object of `manifests`, by its name, with its manifest, and refuses any other as not listed. */
export function serving(
  fake: FakeBackend,
  manifests: Readonly<Record<string, string>>,
): void {
  let opened = 0;
  fake.reply("object_open", ({ object: { name } }, stream) => {
    const manifest = manifests[name];
    if (manifest === undefined) {
      throw new IpcError("object.not-listed", `no object ${name}`);
    }
    // A channel's first batch comes after the open returned: from inside it, the stream is not built yet.
    queueMicrotask(() => {
      stream.push(objectBatch({ manifest }));
    });
    return ++opened;
  });
}

const CONFLICTS = [
  { path: ".spec.replicas", manager: "kube-controller-manager" },
  { path: ".metadata.labels.team", manager: "kubectl-client-side-apply" },
];

export const ANSWERS = {
  unchanged: { state: "unchanged", ignored: [".status"] },
  conflicts: { state: "conflicts", conflicts: CONFLICTS },
  stale: {
    state: "stale",
    message:
      'Operation cannot be fulfilled on configmaps "settings": the object has been modified; please apply your changes to the latest version and try again',
    keepable: true,
  },
  listsMoved: {
    state: "stale",
    message:
      ".spec.template.spec.containers changed on the server since this edit was opened, and the edit sends it whole, so keeping yours would revert that change",
    keepable: false,
  },
  immutable: {
    state: "immutable",
    message:
      'ConfigMap "settings" is invalid: spec.selector: Invalid value: field is immutable',
    recreate: null,
  },
  recreate: {
    state: "immutable",
    message:
      'ConfigMap "settings" is invalid: spec.template: Invalid value: field is immutable',
    recreate: 2,
  },
  removals: ready({
    warnings: ["metadata.annotations: this annotation is deprecated"],
    removals: [".metadata.labels.team"],
    ignored: [".status"],
  }),
  mergePatch: ready({
    removals: [".spec.strategy.rollingUpdate"],
    strategy: "mergePatch",
  }),
} as const satisfies Record<string, ApplyPreviewed>;

export const BARE =
  "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fresh\ndata:\n  a: '1'\n";
