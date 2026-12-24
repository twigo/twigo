import {
  HELM_RELEASES,
  isHelmList,
  type ComparedPart,
  type DraftId,
  type ForwardId,
  type Gvr,
  type LogTarget,
  type Opening,
  type ReleaseRef,
} from "@twigo/protocol";
import {
  formatAddress,
  parseAddress,
  scopeNames,
  type Address,
  type Rest,
} from "@twigo/workbench";
import type { Health } from "./columns";

/**
 * A kind of editor address (ARCHITECTURE 4.3): what its rest holds, as
 * `twigo://<space>/<kind>/<rest>`, and whether a link made from outside the
 * app may carry it. The space is the address's, never part of a rest, and no
 * rest uses the query keys `cluster` and `context`, which a shared link adds.
 */
interface Kind<F> {
  readonly name: string;
  /** A link to what the cluster holds can be shared; one that starts a session, or holds the person's own text, cannot. */
  readonly shareable: boolean;
  format(fields: F): Rest;
  parse(rest: Rest): F | undefined;
}

type Fields<Input> = Omit<Input, "space">;

function path(...segments: string[]): Rest {
  return { path: segments, query: new URLSearchParams() };
}

function formatIn<F>(kind: Kind<F>, space: string, fields: F): string {
  return formatAddress({ space, kind: kind.name, rest: kind.format(fields) });
}

function readIn<F>(
  kind: Kind<F>,
  uri: string,
): ({ space: string } & F) | undefined {
  const address = parseAddress(uri);
  if (address?.space === undefined || address.kind !== kind.name)
    return undefined;
  const fields = kind.parse(address.rest);
  return fields && { space: address.space, ...fields };
}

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

type ListFilters = Omit<ListInput, "space" | "gvr">;

const HEALTHS: readonly Health[] = ["ok", "warn", "error"];

function filterQuery({
  namespaces,
  text,
  labels,
  health,
}: ListFilters): URLSearchParams {
  const query = new URLSearchParams();
  if (namespaces && namespaces.length > 0)
    query.set("ns", scopeNames(namespaces).join(","));
  if (text) query.set("q", text);
  if (labels) query.set("l", labels);
  if (health) query.set("h", health);
  return query;
}

function readFilters(query: URLSearchParams): ListFilters {
  const ns = query.get("ns");
  const text = query.get("q");
  const labels = query.get("l");
  const health = HEALTHS.find((h) => h === query.get("h"));
  return {
    ...(ns && { namespaces: ns.split(",").filter(Boolean) }),
    ...(text && { text }),
    ...(labels && { labels }),
    ...(health && { health }),
  };
}

export const LIST_KIND = "list";

const LIST: Kind<Fields<ListInput>> = {
  name: LIST_KIND,
  shareable: true,
  format: ({ gvr, ...filters }) => ({
    path: [gvr.group, gvr.version, gvr.resource].filter((part) => part !== ""),
    query: filterQuery(filters),
  }),
  parse: ({ path: parts, query }) => {
    const [group, version, resource] =
      parts.length === 2 ? ["", ...parts] : parts.length === 3 ? parts : [];
    if (group === undefined || !version || !resource) return undefined;
    return { gvr: { group, version, resource }, ...readFilters(query) };
  },
};

/**
 * The Helm releases of a space as a list (ARCHITECTURE 4.4):
 * `twigo://<space>/helm-list?ns=a,b&q=text&h=error`, a list of the same shape
 * as a resource's, whose resource is `HELM_RELEASES`.
 */
export const HELM_LIST_KIND = "helm-list";

const HELM_LIST: Kind<ListFilters> = {
  name: HELM_LIST_KIND,
  shareable: true,
  format: (filters) => ({ path: [], query: filterQuery(filters) }),
  parse: ({ path: parts, query }) =>
    parts.length === 0 ? readFilters(query) : undefined,
};

export function listUri({ space, gvr, ...filters }: ListInput): string {
  return isHelmList(gvr)
    ? formatIn(HELM_LIST, space, filters)
    : formatIn(LIST, space, { gvr, ...filters });
}

export function parseListUri(uri: string): ListInput | undefined {
  const helm = readIn(HELM_LIST, uri);
  return helm ? { ...helm, gvr: HELM_RELEASES } : readIn(LIST, uri);
}

/**
 * One Helm release as an editor (ARCHITECTURE 4.3):
 * `twigo://<space>/helm/<namespace>/<release>`, `?revision=N` for one that is
 * not the latest.
 */
export interface ReleaseInput {
  readonly space: string;
  readonly namespace: string;
  readonly name: string;
  readonly revision?: number;
}

export const HELM_KIND = "helm";

const HELM: Kind<Fields<ReleaseInput>> = {
  name: HELM_KIND,
  shareable: true,
  format: ({ namespace, name, revision }) => ({
    path: [namespace, name],
    query: new URLSearchParams(
      revision === undefined ? {} : { revision: String(revision) },
    ),
  }),
  parse: ({ path: parts, query }) => {
    const [namespace = "", name = ""] = parts;
    if (parts.length !== 2 || !namespace || !name) return undefined;
    const revision = query.get("revision");
    return {
      namespace,
      name,
      ...(revision !== null &&
        /^[1-9]\d*$/.test(revision) && { revision: Number(revision) }),
    };
  },
};

export function helmUri({ space, ...release }: ReleaseInput): string {
  return formatIn(HELM, space, release);
}

export function parseHelmUri(uri: string): ReleaseInput | undefined {
  return readIn(HELM, uri);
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

const OBJECT: Kind<Fields<ObjectInput>> = {
  name: OBJECT_KIND,
  shareable: true,
  format: ({ gvr, namespace, name }) =>
    path(
      gvr.group,
      gvr.version,
      gvr.resource,
      ...(namespace === undefined ? [] : [namespace]),
      name,
    ),
  parse: ({ path: parts }) => {
    if (parts.length !== 4 && parts.length !== 5) return undefined;
    const [group = "", version = "", resource = ""] = parts;
    const name = parts[parts.length - 1] ?? "";
    const namespace = parts.length === 5 ? parts[3] : undefined;
    if (!version || !resource || !name || namespace === "") return undefined;
    return {
      gvr: { group, version, resource },
      ...(namespace !== undefined && { namespace }),
      name,
    };
  },
};

export function objectUri({ space, ...object }: ObjectInput): string {
  return formatIn(OBJECT, space, object);
}

export function parseObjectUri(uri: string): ObjectInput | undefined {
  return readIn(OBJECT, uri);
}

export const LOGS_KIND = "logs";

/**
 * A logs tab in the panel (ARCHITECTURE 4.3, 4.6), which follows a pod or
 * a workload's pods: `twigo://<space>/logs/<group>/<version>/<resource>/<namespace>/<name>`,
 * the core group an empty segment, as in an object's address.
 */
const LOGS: Kind<Fields<LogTarget>> = {
  name: LOGS_KIND,
  shareable: true,
  format: ({ gvr, namespace, name }) =>
    path(gvr.group, gvr.version, gvr.resource, namespace, name),
  parse: ({ path: parts }) => {
    if (parts.length !== 5) return undefined;
    const [group = "", version = "", resource = "", namespace = "", name = ""] =
      parts;
    if (!version || !resource || !namespace || !name) return undefined;
    return { gvr: { group, version, resource }, namespace, name };
  },
};

export function logsUri({ space, ...target }: LogTarget): string {
  return formatIn(LOGS, space, target);
}

export function parseLogsUri(uri: string): LogTarget | undefined {
  return readIn(LOGS, uri);
}

export const DRAFT_KIND = "draft";

/**
 * A change an agent proposed, as an editor (ARCHITECTURE 4.3):
 * `twigo://<space>/draft/<id>`, the 32 hexadecimal digits the core gave it.
 * It holds a proposal, which no link from outside can carry.
 */
export interface DraftInput {
  readonly space: string;
  readonly id: DraftId;
}

const DRAFT: Kind<Fields<DraftInput>> = {
  name: DRAFT_KIND,
  shareable: false,
  format: ({ id }) => path(id),
  parse: ({ path: parts }) => {
    const [id] = parts;
    return parts.length === 1 && id !== undefined && /^[0-9a-f]{32}$/.test(id)
      ? { id }
      : undefined;
  },
};

export function draftUri({ space, ...draft }: DraftInput): string {
  return formatIn(DRAFT, space, draft);
}

export function parseDraftUri(uri: string): DraftInput | undefined {
  return readIn(DRAFT, uri);
}

/** The address of the editor that shows what an agent opens, which the core sends as the kind and fields of the editor. */
export function openedUri(space: string, opening: Opening): string {
  switch (opening.kind) {
    case "object":
      return objectUri({ space, ...opening });
    case "list":
      return listUri({ space, ...opening });
    case "logs":
      return logsUri({ space, ...opening });
    case "helm":
      return helmUri({ space, ...opening });
    case "helm-list":
      return listUri({ space, gvr: HELM_RELEASES, ...opening });
    case "draft":
      return draftUri({ space, ...opening });
  }
}

/** `?n=2`, which tells a second tab on one thing from the first, which has none. */
function numberQuery(n: number | undefined): URLSearchParams {
  const query = new URLSearchParams();
  if (n !== undefined) query.set("n", String(n));
  return query;
}

function readNumber(query: URLSearchParams): { n?: number } {
  const n = query.get("n");
  return n !== null && /^([2-9]|[1-9]\d+)$/.test(n) ? { n: Number(n) } : {};
}

export const EXEC_KIND = "exec";

/**
 * A shell or an attach in a container, a tab of the panel (ARCHITECTURE 4.3,
 * 4.6): `twigo://<space>/exec/<namespace>/<pod>/<container>`, `?n=2` for a
 * second shell on the same container, `?attach=1` for one that joins its main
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

const EXEC: Kind<Fields<ExecInput>> = {
  name: EXEC_KIND,
  shareable: false,
  format: ({ namespace, pod, container, n, attach }) => {
    const query = numberQuery(n);
    if (attach === true) query.set("attach", "1");
    return { path: [namespace, pod, container], query };
  },
  parse: ({ path: parts, query }) => {
    const [namespace = "", pod = "", container = ""] = parts;
    if (parts.length !== 3 || !namespace || !pod || !container)
      return undefined;
    return {
      namespace,
      pod,
      container,
      ...readNumber(query),
      ...(query.get("attach") === "1" && { attach: true }),
    };
  },
};

export function execUri({ space, ...shell }: ExecInput): string {
  return formatIn(EXEC, space, shell);
}

export function parseExecUri(uri: string): ExecInput | undefined {
  return readIn(EXEC, uri);
}

export const DEBUG_KIND = "debug";

/**
 * A debug container of a pod, a tab of the panel (ARCHITECTURE 4.3, 4.6):
 * `twigo://<space>/debug/<namespace>/<pod>`, `?n=2` for a second one. What
 * it runs and which container it looks into are chosen in the tab.
 */
export interface DebugInput {
  readonly space: string;
  readonly namespace: string;
  readonly pod: string;
  /** Which debug tab of the pod: absent for the first, 2 and up for the others. */
  readonly n?: number;
}

const DEBUG: Kind<Fields<DebugInput>> = {
  name: DEBUG_KIND,
  shareable: false,
  format: ({ namespace, pod, n }) => ({
    path: [namespace, pod],
    query: numberQuery(n),
  }),
  parse: ({ path: parts, query }) => {
    const [namespace = "", pod = ""] = parts;
    return parts.length === 2 && namespace && pod
      ? { namespace, pod, ...readNumber(query) }
      : undefined;
  },
};

export function debugUri({ space, ...debug }: DebugInput): string {
  return formatIn(DEBUG, space, debug);
}

export function parseDebugUri(uri: string): DebugInput | undefined {
  return readIn(DEBUG, uri);
}

export const FORWARD_KIND = "forward";

/** A port-forward as an editor (ARCHITECTURE 4.3): `twigo://<space>/forward/<forward-id>`, the id the core gave it. */
interface ForwardInput {
  readonly space: string;
  readonly id: ForwardId;
}

const FORWARD: Kind<Fields<ForwardInput>> = {
  name: FORWARD_KIND,
  shareable: false,
  format: ({ id }) => path(String(id)),
  parse: ({ path: parts }) => {
    const [id] = parts;
    return parts.length === 1 && id !== undefined && /^(0|[1-9]\d*)$/.test(id)
      ? { id: Number(id) }
      : undefined;
  },
};

export function forwardUri({ space, ...forward }: ForwardInput): string {
  return formatIn(FORWARD, space, forward);
}

export function parseForwardUri(uri: string): ForwardInput | undefined {
  return readIn(FORWARD, uri);
}

export const TERMINAL_KIND = "terminal";

/** A terminal on this machine, a tab of the panel (ARCHITECTURE 4.3, 4.6): `twigo://<space>/terminal/<n>`, numbered within its space. */
export interface TerminalInput {
  readonly space: string;
  readonly n: number;
}

function numbered(name: string, shareable: boolean): Kind<{ n: number }> {
  return {
    name,
    shareable,
    format: ({ n }) => path(String(n)),
    parse: ({ path: parts }) => {
      const [n] = parts;
      return parts.length === 1 && n !== undefined && /^[1-9]\d*$/.test(n)
        ? { n: Number(n) }
        : undefined;
    },
  };
}

const TERMINAL = numbered(TERMINAL_KIND, false);

export function terminalUri({ space, ...terminal }: TerminalInput): string {
  return formatIn(TERMINAL, space, terminal);
}

export function parseTerminalUri(uri: string): TerminalInput | undefined {
  return readIn(TERMINAL, uri);
}

export const MANIFEST_KIND = "manifest";

/** A new manifest and the space it was written in (ARCHITECTURE 4.3): `twigo://<space>/manifest/<n>`. */
interface ManifestInput {
  readonly space: string;
  readonly n: number;
}

const MANIFEST = numbered(MANIFEST_KIND, false);

export function manifestUri({ space, ...manifest }: ManifestInput): string {
  return formatIn(MANIFEST, space, manifest);
}

export function parseManifestUri(uri: string): ManifestInput | undefined {
  return readIn(MANIFEST, uri);
}

export const HOME_KIND = "home";

/** A space's home, the first tab of its editor area (ARCHITECTURE 4.1, 4.3): `twigo://<space>/home`, with no rest. It shows the cluster, which no link carries. */
interface HomeInput {
  readonly space: string;
}

const HOME: Kind<object> = {
  name: HOME_KIND,
  shareable: false,
  format: () => path(),
  parse: ({ path: parts }) => (parts.length === 0 ? {} : undefined),
};

export function homeUri({ space }: HomeInput): string {
  return formatIn(HOME, space, {});
}

export function parseHomeUri(uri: string): HomeInput | undefined {
  return readIn(HOME, uri);
}

export const FORWARDS_KIND = "forwards";

/** The Port forwards page of a space (ARCHITECTURE 4.3): `twigo://<space>/forwards`, with no rest. Forwards are this machine's, so no link carries it. */
interface ForwardsInput {
  readonly space: string;
}

const FORWARDS: Kind<object> = {
  name: FORWARDS_KIND,
  shareable: false,
  format: () => path(),
  parse: ({ path: parts }) => (parts.length === 0 ? {} : undefined),
};

export function forwardsUri({ space }: ForwardsInput): string {
  return formatIn(FORWARDS, space, {});
}

export function parseForwardsUri(uri: string): ForwardsInput | undefined {
  return readIn(FORWARDS, uri);
}

export const DIFF_KIND = "diff";

const PARTS: readonly ComparedPart[] = ["values", "defaults", "manifest"];

/**
 * What a `diff` editor compares (ARCHITECTURE 4.3): the dry-run of an
 * edit, an edit's opened object against the server's now, a workload's
 * rollback or two of its revisions, or any two objects, as
 * `twigo://<space>/diff/<kind>?…`. The editors it names are addresses of
 * their own.
 */
type DiffInput =
  | {
      readonly kind: "apply" | "server";
      /** The editor whose edit it is, an object's or a new manifest's. */
      readonly editor: string;
    }
  | {
      /** The dry-run of a workload's rollback to one of its revisions, which a revision's object's name says, never its number. */
      readonly kind: "rollback";
      readonly editor: string;
      readonly revision: string;
    }
  | {
      /** Two revisions of a workload, older first, each by its object's name. */
      readonly kind: "revisions";
      readonly editor: string;
      readonly from: string;
      readonly to: string;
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

type DiffFields =
  | { readonly kind: "apply" | "server"; readonly editor: string }
  | {
      readonly kind: "rollback";
      readonly editor: string;
      readonly revision: string;
    }
  | {
      readonly kind: "revisions";
      readonly editor: string;
      readonly from: string;
      readonly to: string;
    }
  | { readonly kind: "objects"; readonly left: string; readonly right: string }
  | {
      readonly kind: "release";
      readonly namespace: string;
      readonly name: string;
      readonly from: number;
      readonly to: number;
      readonly part: ComparedPart;
    };

function diffQuery(fields: DiffFields): Record<string, string> {
  switch (fields.kind) {
    case "apply":
    case "server":
      return { editor: fields.editor };
    case "rollback":
      return { editor: fields.editor, revision: fields.revision };
    case "revisions":
      return { editor: fields.editor, from: fields.from, to: fields.to };
    case "objects":
      return { left: fields.left, right: fields.right };
    case "release":
      return {
        namespace: fields.namespace,
        name: fields.name,
        from: String(fields.from),
        to: String(fields.to),
        part: fields.part,
      };
  }
}

const DIFF: Kind<DiffFields> = {
  name: DIFF_KIND,
  shareable: false,
  format: (fields) => ({
    path: [fields.kind],
    query: new URLSearchParams(diffQuery(fields)),
  }),
  parse: ({ path: parts, query }) => {
    const [kind = ""] = parts;
    if (parts.length !== 1) return undefined;
    const editor = query.get("editor");
    if ((kind === "apply" || kind === "server") && editor) {
      return { kind, editor };
    }
    const revision = query.get("revision");
    if (kind === "rollback" && editor && revision) {
      return { kind, editor, revision };
    }
    const left = query.get("left");
    const right = query.get("right");
    if (kind === "objects" && left && right) return { kind, left, right };
    const [namespace, name, from, to] = ["namespace", "name", "from", "to"].map(
      (key) => query.get(key),
    );
    if (kind === "revisions" && editor && from && to) {
      return { kind, editor, from, to };
    }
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
        namespace,
        name,
        from: Number(from),
        to: Number(to),
        part,
      };
    }
    return undefined;
  },
};

function diffSpace(editor: string): string {
  const space = parseAddress(editor)?.space;
  if (space === undefined) throw new Error(`${editor} has no space`);
  return space;
}

export function diffUri(input: DiffInput): string {
  switch (input.kind) {
    case "apply":
    case "server":
    case "rollback":
    case "revisions":
      return formatIn(DIFF, diffSpace(input.editor), input);
    case "objects": {
      const { space, ...fields } = input;
      return formatIn(DIFF, space, fields);
    }
    case "release": {
      const { release, ...fields } = input;
      return formatIn(DIFF, release.space, {
        ...fields,
        namespace: release.namespace,
        name: release.name,
      });
    }
  }
}

export function parseDiffUri(uri: string): DiffInput | undefined {
  const found = readIn(DIFF, uri);
  if (!found) return undefined;
  switch (found.kind) {
    case "apply":
    case "server":
      return { kind: found.kind, editor: found.editor };
    case "rollback":
      return {
        kind: "rollback",
        editor: found.editor,
        revision: found.revision,
      };
    case "revisions":
      return {
        kind: "revisions",
        editor: found.editor,
        from: found.from,
        to: found.to,
      };
    case "objects":
      return {
        kind: "objects",
        space: found.space,
        left: found.left,
        right: found.right,
      };
    case "release": {
      const { space, namespace, name, ...fields } = found;
      return { ...fields, release: { space, namespace, name } };
    }
  }
}

/** The table's rows, to read an address whatever its kind. */
export const KINDS: readonly {
  readonly name: string;
  readonly shareable: boolean;
  format(fields: never): Rest;
  parse(rest: Rest): unknown;
}[] = [
  OBJECT,
  LIST,
  HELM,
  HELM_LIST,
  LOGS,
  EXEC,
  DEBUG,
  TERMINAL,
  FORWARD,
  FORWARDS,
  MANIFEST,
  HOME,
  DIFF,
  DRAFT,
];

/**
 * What an address of any kind says, through its kind's row: none for an
 * address of no kind, or whose rest the kind refuses, or a shared link to a
 * kind that cannot be shared.
 */
export function readAddress(
  uri: string,
): { readonly address: Address; readonly fields: unknown } | undefined {
  const address = parseAddress(uri);
  const kind = KINDS.find((each) => each.name === address?.kind);
  if (!address || !kind || (address.shared && !kind.shareable))
    return undefined;
  const fields = kind.parse(address.rest);
  return fields === undefined ? undefined : { address, fields };
}
