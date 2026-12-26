/**
 * The address of an editor (ARCHITECTURE 4.3): `twigo://<space>/<kind>/<rest>`,
 * the space's id percent-encoded in the authority, or, for an editor of no
 * space, an empty authority. The workbench owns this shape and nothing of a
 * kind's own; each kind's package says what its rest holds, and whether it
 * can be shared.
 *
 * With an empty authority the first segment is one of the app's pages, or
 * `share`, a link from outside whose rest is a kind's `<kind>/<rest>` and
 * whose query adds the cluster it was made on:
 * `twigo:///share/<kind>/<rest>?cluster=<API server>&context=<hint>`.
 */

/** The pages of the app itself, which are bound to no space. */
export const PAGES = [
  "settings",
  "keybindings",
  "extensions",
  "agents",
] as const;

export type Page = (typeof PAGES)[number];

export const SHARE = "share";

/** The query keys a link from outside adds to its kind's own. */
const SHARE_KEYS = ["cluster", "context"];

const PREFIX = "twigo://";

/** A kind is lower case, with single hyphens between its words. */
export const KIND = /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/;

const AUTHORITY = /^[\w\-.!~*'()%]*$/;

/** What an address says after its kind: its path segments, decoded, and its query. */
export interface Rest {
  /** An empty segment stays one, as a core group's does. */
  readonly path: readonly string[];
  readonly query: URLSearchParams;
}

/** Where a shared link was made, which stands where a space does until the link is opened. */
export interface Shared {
  readonly cluster: string;
  readonly context?: string;
}

export type Address =
  | {
      readonly space: string;
      readonly kind: string;
      readonly rest: Rest;
      readonly shared?: undefined;
    }
  | {
      readonly space?: undefined;
      readonly kind: Page;
      readonly rest: Rest;
      readonly shared?: undefined;
    }
  | {
      readonly space?: undefined;
      readonly kind: string;
      readonly rest: Rest;
      readonly shared: Shared;
    };

export function formatAddress({ space, kind, rest, shared }: Address): string {
  const query = new URLSearchParams(rest.query);
  if (shared) {
    query.set("cluster", shared.cluster);
    if (shared.context) query.set("context", shared.context);
  }
  const path = [...(shared ? [SHARE] : []), kind, ...rest.path]
    .map(encodeURIComponent)
    .join("/");
  const search = query.toString();
  const authority = space === undefined ? "" : encodeURIComponent(space);
  return `${PREFIX}${authority}/${path}${search ? `?${search}` : ""}`;
}

export function pageAddress(kind: Page): string {
  return formatAddress({
    kind,
    rest: { path: [], query: new URLSearchParams() },
  });
}

export function parseAddress(text: string): Address | undefined {
  if (!text.startsWith(PREFIX) || text.includes("#")) return undefined;
  const afterScheme = text.slice(PREFIX.length);
  const slash = afterScheme.indexOf("/");
  if (slash < 0) return undefined;
  const authority = afterScheme.slice(0, slash);
  const tail = afterScheme.slice(slash + 1);
  const mark = tail.indexOf("?");
  const query = new URLSearchParams(mark < 0 ? "" : tail.slice(mark + 1));
  const pathText = mark < 0 ? tail : tail.slice(0, mark);
  if (!AUTHORITY.test(authority)) return undefined;
  let space: string | undefined;
  let segments: string[];
  try {
    space = authority === "" ? undefined : decodeURIComponent(authority);
    segments = pathText.split("/").map(decodeURIComponent);
  } catch {
    return undefined;
  }
  const [kind = "", ...path] = segments;
  if (!KIND.test(kind)) return undefined;
  if (space !== undefined) {
    return isReserved(kind)
      ? undefined
      : { space, kind, rest: { path, query } };
  }
  if (isPage(kind)) return { kind, rest: { path, query } };
  if (kind !== SHARE) return undefined;
  const [inner = "", ...innerPath] = path;
  const cluster = query.get("cluster");
  if (!cluster || !KIND.test(inner) || isReserved(inner)) return undefined;
  const context = query.get("context");
  for (const key of SHARE_KEYS) query.delete(key);
  return {
    kind: inner,
    rest: { path: innerPath, query },
    shared: { cluster, ...(context && { context }) },
  };
}

function isPage(kind: string): kind is Page {
  return PAGES.some((page) => page === kind);
}

function isReserved(kind: string): boolean {
  return kind === SHARE || isPage(kind);
}
