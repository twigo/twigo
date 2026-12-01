import {
  HELM_RELEASES,
  isHelmList,
  type ComparedPart,
  type ForwardId,
  type Gvr,
  type LogTarget,
  type ReleaseRef,
} from "@twigo/protocol";
import { formatAddress, parseAddress, scopeNames } from "@twigo/workbench";
import type { Health } from "./columns";

/**
 * A resource table as an editor (ARCHITECTURE 4.3):
 * `twigo://<space>/list/[<group>/]<version>/<resource>?ns=a,b&q=text&l=selector&h=error`.
 * Without `ns` the table follows the space's namespace scope; `q` and `h`
 * are the filters it opens with.
 */
export interface ListInput {
  readonly space: string;
  readonly gvr: Gvr;
  readonly namespaces?: readonly string[];
  readonly text?: string;
  readonly labels?: string;
  readonly health?: Health;
}

const HEALTHS: readonly Health[] = ["ok", "warn", "error"];

export const LIST_KIND = "list";

/**
 * The Helm releases of a space as a list (ARCHITECTURE 4.4):
 * `twigo://<space>/helm-list?ns=a,b&q=text&h=error`, a list of the same shape
 * as a resource's, whose resource is `HELM_RELEASES`.
 */
export const HELM_LIST_KIND = "helm-list";

export function listUri({
  space,
  gvr,
  namespaces,
  text,
  labels,
  health,
}: ListInput): string {
  const query = new URLSearchParams();
  if (namespaces && namespaces.length > 0)
    query.set("ns", scopeNames(namespaces).join(","));
  if (text) query.set("q", text);
  if (labels) query.set("l", labels);
  if (health) query.set("h", health);
  if (isHelmList(gvr)) {
    return formatAddress({
      space,
      kind: HELM_LIST_KIND,
      rest: { path: [], query },
    });
  }
  const path = [gvr.group, gvr.version, gvr.resource].filter(
    (part) => part !== "",
  );
  return formatAddress({ space, kind: LIST_KIND, rest: { path, query } });
}

export function parseListUri(uri: string): ListInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined) return undefined;
  const { space, kind, rest } = address;
  if (kind === HELM_LIST_KIND) {
    if (rest.path.length !== 0) return undefined;
    return listFilters(rest.query, space, HELM_RELEASES);
  }
  if (kind !== LIST_KIND) return undefined;
  const [group, version, resource] =
    rest.path.length === 2
      ? ["", ...rest.path]
      : rest.path.length === 3
        ? rest.path
        : [];
  if (group === undefined || !version || !resource) return undefined;
  return listFilters(rest.query, space, { group, version, resource });
}

function listFilters(
  query: URLSearchParams,
  space: string,
  gvr: Gvr,
): ListInput {
  const ns = query.get("ns");
  const text = query.get("q");
  const labels = query.get("l");
  const health = HEALTHS.find((h) => h === query.get("h"));
  return {
    space,
    gvr,
    ...(ns && { namespaces: ns.split(",").filter(Boolean) }),
    ...(text && { text }),
    ...(labels && { labels }),
    ...(health && { health }),
  };
}

/**
 * One Helm release as an editor (ARCHITECTURE 4.3):
 * `twigo://<space>/helm/<namespace>/<release>`, `?revision=N` for one that is not
 * the latest.
 */
export interface ReleaseInput {
  readonly space: string;
  readonly namespace: string;
  readonly name: string;
  readonly revision?: number;
}

export const HELM_KIND = "helm";

export function helmUri({
  space,
  namespace,
  name,
  revision,
}: ReleaseInput): string {
  const query = new URLSearchParams();
  if (revision !== undefined) query.set("revision", String(revision));
  return formatAddress({
    space,
    kind: HELM_KIND,
    rest: { path: [namespace, name], query },
  });
}

export function parseHelmUri(uri: string): ReleaseInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== HELM_KIND)
    return undefined;
  const { path, query } = address.rest;
  const [namespace = "", name = ""] = path;
  if (path.length !== 2 || !namespace || !name) return undefined;
  const revision = query.get("revision");
  return {
    space: address.space,
    namespace,
    name,
    ...(revision !== null &&
      /^[1-9]\d*$/.test(revision) && { revision: Number(revision) }),
  };
}

/**
 * One object as an editor (ARCHITECTURE 4.3):
 * `twigo://<space>/object/<group>/<version>/<resource>[/<namespace>]/<name>`,
 * the core group an empty segment, so the path has five segments for an
 * object in a namespace and four for a cluster-scoped one.
 */
export interface ObjectInput {
  readonly space: string;
  readonly gvr: Gvr;
  readonly namespace?: string;
  readonly name: string;
}

export const OBJECT_KIND = "object";

export function objectUri({
  space,
  gvr,
  namespace,
  name,
}: ObjectInput): string {
  const path = [
    gvr.group,
    gvr.version,
    gvr.resource,
    ...(namespace === undefined ? [] : [namespace]),
    name,
  ];
  return formatAddress({
    space,
    kind: OBJECT_KIND,
    rest: { path, query: new URLSearchParams() },
  });
}

export function parseObjectUri(uri: string): ObjectInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== OBJECT_KIND)
    return undefined;
  const parts = address.rest.path;
  if (parts.length !== 4 && parts.length !== 5) return undefined;
  const [group = "", version = "", resource = ""] = parts;
  const name = parts[parts.length - 1] ?? "";
  if (!version || !resource || !name) return undefined;
  return {
    space: address.space,
    gvr: { group, version, resource },
    ...(parts.length === 5 && { namespace: parts[3] }),
    name,
  };
}

export const LOGS_KIND = "logs";

/**
 * A logs tab in the panel (ARCHITECTURE 4.3, 4.6), which follows a pod or
 * a workload's pods: `twigo://<space>/logs/<group>/<version>/<resource>/<namespace>/<name>`,
 * the core group an empty segment, as in an object's address.
 */
export function logsUri({ space, gvr, namespace, name }: LogTarget): string {
  return formatAddress({
    space,
    kind: LOGS_KIND,
    rest: {
      path: [gvr.group, gvr.version, gvr.resource, namespace, name],
      query: new URLSearchParams(),
    },
  });
}

export function parseLogsUri(uri: string): LogTarget | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== LOGS_KIND)
    return undefined;
  const parts = address.rest.path;
  if (parts.length !== 5) return undefined;
  const [group = "", version = "", resource = "", namespace = "", name = ""] =
    parts;
  if (!version || !resource || !namespace || !name) return undefined;
  return {
    space: address.space,
    gvr: { group, version, resource },
    namespace,
    name,
  };
}

export const EXEC_KIND = "exec";

/**
 * A shell or an attach in a container, a tab of the panel (ARCHITECTURE 4.3,
 * 4.6): `twigo://<space>/exec/<namespace>/<pod>/<container>`, `?n=2` for a second
 * shell on the same container, `?attach=1` for one that joins its main
 * process.
 */
export interface ExecInput {
  readonly space: string;
  readonly namespace: string;
  readonly pod: string;
  readonly container: string;
  /** Which shell on the container: absent for the first, 2 and up for the others. */
  readonly n?: number;
  readonly attach?: boolean;
}

export function execUri({
  space,
  namespace,
  pod,
  container,
  n,
  attach,
}: ExecInput): string {
  const query = new URLSearchParams();
  if (n !== undefined) query.set("n", String(n));
  if (attach === true) query.set("attach", "1");
  return formatAddress({
    space,
    kind: EXEC_KIND,
    rest: { path: [namespace, pod, container], query },
  });
}

export function parseExecUri(uri: string): ExecInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== EXEC_KIND)
    return undefined;
  const { path, query } = address.rest;
  const [namespace = "", pod = "", container = ""] = path;
  if (path.length !== 3 || !namespace || !pod || !container) return undefined;
  const n = query.get("n");
  return {
    space: address.space,
    namespace,
    pod,
    container,
    ...(n !== null && /^([2-9]|[1-9]\d+)$/.test(n) && { n: Number(n) }),
    ...(query.get("attach") === "1" && { attach: true }),
  };
}

export const FORWARD_KIND = "forward";

/** A port-forward as an editor (ARCHITECTURE 4.3): `twigo://<space>/forward/<forward-id>`, the id the core gave it. */
interface ForwardInput {
  readonly space: string;
  readonly id: ForwardId;
}

export function forwardUri({ space, id }: ForwardInput): string {
  return formatAddress({
    space,
    kind: FORWARD_KIND,
    rest: { path: [String(id)], query: new URLSearchParams() },
  });
}

export function parseForwardUri(uri: string): ForwardInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== FORWARD_KIND)
    return undefined;
  const found = /^(0|[1-9]\d*)$/.exec(address.rest.path.join("/"));
  return found?.[1] === undefined
    ? undefined
    : { space: address.space, id: Number(found[1]) };
}

export const TERMINAL_KIND = "terminal";

/** A terminal on this machine, a tab of the panel (ARCHITECTURE 4.3, 4.6): `twigo://<space>/terminal/<n>`, numbered within its space. */
export interface TerminalInput {
  readonly space: string;
  readonly n: number;
}

export function terminalUri({ space, n }: TerminalInput): string {
  return formatAddress({
    space,
    kind: TERMINAL_KIND,
    rest: { path: [String(n)], query: new URLSearchParams() },
  });
}

export function parseTerminalUri(uri: string): TerminalInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== TERMINAL_KIND)
    return undefined;
  const found = /^([1-9]\d*)$/.exec(address.rest.path.join("/"));
  return found?.[1] === undefined
    ? undefined
    : { space: address.space, n: Number(found[1]) };
}

export const MANIFEST_KIND = "manifest";

/** A new manifest and the space it was written in (ARCHITECTURE 4.3): `twigo://<space>/manifest/<n>`. */
interface ManifestInput {
  readonly space: string;
  readonly n: number;
}

export function manifestUri({ space, n }: ManifestInput): string {
  return formatAddress({
    space,
    kind: MANIFEST_KIND,
    rest: { path: [String(n)], query: new URLSearchParams() },
  });
}

export function parseManifestUri(uri: string): ManifestInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== MANIFEST_KIND)
    return undefined;
  const found = /^([1-9]\d*)$/.exec(address.rest.path.join("/"));
  return found?.[1] === undefined
    ? undefined
    : { space: address.space, n: Number(found[1]) };
}

export const DIFF_KIND = "diff";

const PARTS: readonly ComparedPart[] = ["values", "defaults", "manifest"];

/**
 * What a `diff` editor compares (ARCHITECTURE 4.3): the dry-run of an
 * edit, an edit's opened object against the server's now, or any two
 * objects, as `twigo://<space>/diff/<kind>?…`. The editors it names are
 * addresses of their own.
 */
type DiffInput =
  | {
      readonly kind: "apply" | "server";
      /** The editor whose edit it is, an object's or a new manifest's. */
      readonly editor: string;
    }
  | {
      readonly kind: "objects";
      readonly space: string;
      readonly left: string;
      readonly right: string;
    }
  | {
      /** Two revisions of a Helm release, masked, with a masked value that changed marked. */
      readonly kind: "release";
      readonly release: ReleaseRef;
      readonly from: number;
      readonly to: number;
      readonly part: ComparedPart;
    };

function diffSpace(input: DiffInput): string {
  if (input.kind === "objects") return input.space;
  if (input.kind === "release") return input.release.space;
  const space = parseAddress(input.editor)?.space;
  if (space === undefined) throw new Error(`${input.editor} has no space`);
  return space;
}

export function diffUri(input: DiffInput): string {
  const query = new URLSearchParams(
    input.kind === "objects"
      ? { left: input.left, right: input.right }
      : input.kind === "release"
        ? {
            namespace: input.release.namespace,
            name: input.release.name,
            from: String(input.from),
            to: String(input.to),
            part: input.part,
          }
        : { editor: input.editor },
  );
  return formatAddress({
    space: diffSpace(input),
    kind: DIFF_KIND,
    rest: { path: [input.kind], query },
  });
}

export function parseDiffUri(uri: string): DiffInput | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== DIFF_KIND)
    return undefined;
  const { path, query } = address.rest;
  const [kind = ""] = path;
  if (path.length !== 1) return undefined;
  const editor = query.get("editor");
  if ((kind === "apply" || kind === "server") && editor) {
    return { kind, editor };
  }
  const left = query.get("left");
  const right = query.get("right");
  if (kind === "objects" && left && right) {
    return { kind, space: address.space, left, right };
  }
  const [namespace, name, from, to] = ["namespace", "name", "from", "to"].map(
    (key) => query.get(key),
  );
  const part = PARTS.find((each) => each === query.get("part"));
  if (
    kind === "release" &&
    namespace &&
    name &&
    part &&
    /^[1-9]\d*$/.test(from ?? "") &&
    /^[1-9]\d*$/.test(to ?? "")
  ) {
    return {
      kind,
      release: { space: address.space, namespace, name },
      from: Number(from),
      to: Number(to),
      part,
    };
  }
  return undefined;
}
