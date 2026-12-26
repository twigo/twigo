import { TriangleAlert } from "lucide-react";
import { createElement } from "react";
import {
  isHelmList,
  lowerAscii,
  listQuery,
  showsRows,
  toIpcError,
  type Attention,
  type Backend,
  type Cause,
  type Column,
  type Gvr,
  type ListedRows,
  type ListQuery,
  type ObjectRef,
  type Resource,
  type Row,
} from "@twigo/protocol";
import { fuzzyMatch, type TextRange } from "@twigo/ui";
import { HELM_RESOURCE } from "./helm/status";
import {
  ALL_NAMESPACES,
  Changes,
  clusterTrouble,
  filtered,
  isClusterFailure,
  isRefusal,
  NAMESPACE,
  problemRow,
  scopeNames,
  type QuickAccessContext,
  type QuickAccessProvider,
  type QuickPickItem,
  type RecentEditor,
  type Workbench,
} from "@twigo/workbench";
import { cellTone, IN_FLIGHT, wordColumn } from "./columns";
import { sameGvr, type Discovery } from "./discovery";
import type { UserExtensions } from "./extensions/service";
import {
  NOT_LISTED_YET,
  podsUnread,
  STILL_LISTING,
  unreadLead,
} from "./home/attention";
import { DEPLOYMENTS, EVENTS, kindIcon, NODES, PODS } from "./kinds";
import { namespaceWords } from "./list/scope";
import { refResource, refUri } from "./object/useObject";
import type { ListServices } from "./services";
import { listUri, parseListUri, parseObjectUri } from "./uri";
import { viewProblem } from "./viewProblem";

/** A `:` query in k9s's grammar: `po payments /api app=web @prod-eu`. */
interface K9sQuery {
  readonly resource: string;
  readonly namespace?: string;
  readonly text?: string;
  readonly labels?: string;
  readonly context?: string;
}

function parseK9s(input: string): K9sQuery | undefined {
  const [resource, ...rest] = input.trim().split(/\s+/).filter(Boolean);
  if (!resource) return undefined;
  const labels: string[] = [];
  let query: K9sQuery = { resource };
  for (const token of rest) {
    if (token.startsWith("/")) query = { ...query, text: token.slice(1) };
    else if (token.startsWith("@"))
      query = { ...query, context: token.slice(1) };
    else if (token.includes("=")) labels.push(token);
    else query = { ...query, namespace: token };
  }
  return labels.length > 0 ? { ...query, labels: labels.join(",") } : query;
}

/**
 * The namespaces a `:` query's bare word names: none for `all`, which stands
 * alone, else each name between its commas as typed; undefined where the word
 * is no list of namespaces.
 */
export function namespacesOf(word: string): readonly string[] | undefined {
  if (word === "all") return [];
  const names = word.split(",").filter(Boolean);
  return names.length > 0 &&
    names.every((name) => name !== "all" && NAMESPACE.test(name))
    ? names
    : undefined;
}

/**
 * The resource a name means, as kubectl resolves it: plural, singular, short
 * name or kind, and past those the title it shows. Discovery lists the core
 * group first, so `events` is core.
 */
function resolveResource(
  resources: readonly Resource[],
  extensions: UserExtensions,
  name: string,
): Resource | undefined {
  const wanted = name.toLowerCase();
  return (
    resources.find(
      (resource) =>
        resource.gvr.resource === wanted ||
        resource.singular === wanted ||
        resource.kind.toLowerCase() === wanted ||
        resource.shortNames.includes(wanted),
    ) ??
    resources.find(
      (resource) =>
        extensions.title(resource.gvr, resource.kind).toLowerCase() === wanted,
    )
  );
}

function gvrId({ gvr }: Resource): string {
  return `${gvr.group}/${gvr.version}/${gvr.resource}`;
}

function names(resource: Resource): string {
  return [...resource.shortNames, resource.gvr.resource].join(" · ");
}

/** Why nothing of `space` can be searched: it was never read, and what keeps it from being read is known. */
function nothingOf(
  workbench: Workbench,
  discovery: Discovery,
  space: string,
): QuickPickItem | undefined {
  const trouble = clusterTrouble(workbench, space);
  if (!trouble || discovery.last(space)?.state === "ready") return undefined;
  const label = `${trouble.brief} There is nothing to search yet.`;
  const group = workbench.spaces.get(space)?.name ?? "";
  return trouble.error
    ? problemRow("cluster", { code: trouble.error.code, message: label }, group)
    : { ...notice("cluster", label), group };
}

const TRYING = "trying";

/**
 * Tells that the active space can be searched, or no more, or why not. A try
 * of other credentials tells nothing until the cluster answers it: what a
 * provider then asked would run the credential plugin, and what that gives is
 * tried in its turn.
 */
export function searchChanges(
  workbench: Workbench,
  discovery: Discovery,
): Changes {
  const { spaces, credentials, spaceStatus } = workbench;
  const changes = new Changes();
  /** What keeps the active space from being searched, if anything does. */
  const now = (): string | undefined => {
    if (!spaces.active) return undefined;
    const { id } = spaces.active;
    const nothing = nothingOf(workbench, discovery, id);
    if (nothing) return nothing.label;
    const last = discovery.last(id);
    if (last?.state === "ready") return undefined;
    const code = last?.state === "failed" ? last.error.code : undefined;
    return code === undefined || isRefusal(code) ? TRYING : code;
  };
  let was: string | undefined;
  let tried = false;
  for (const source of [
    credentials.changes,
    spaceStatus.changes,
    discovery.changes,
  ])
    source.subscribe(() => {
      const next = now();
      if (next === TRYING) {
        tried = true;
        return;
      }
      // What a palette asked meanwhile was refused too.
      const same = next === was && !(tried && next !== undefined);
      was = next;
      tried = false;
      if (!same) changes.emit();
    });
  return changes;
}

/** `:`: opens or focuses a resource list, k9s style (ARCHITECTURE 4.5). */
export function listProvider(
  workbench: Workbench,
  { discovery, extensions }: Pick<ListServices, "discovery" | "extensions">,
  changes: Changes,
): QuickAccessProvider {
  const { spaces, editors, catalog, colors } = workbench;
  const titled = (
    resource: Resource,
    extra?: string,
    search?: string,
  ): QuickPickItem => {
    const label = extensions.title(resource.gvr, resource.kind);
    const match = search === undefined ? undefined : fuzzyMatch(label, search);
    return {
      id: gvrId(resource),
      label,
      ...(match && { matches: match.ranges }),
      description: extra ?? names(resource),
      icon: kindIcon(resource.gvr),
    };
  };
  return {
    prefix: ":",
    changes,
    placeholder:
      "A resource, then a namespace, /filter, label=value or @context",
    help: "Open a resource list, k9s style",
    hint: "Lists",
    toSide: true,
    async items(filter) {
      const space = spaces.active;
      if (!space) return [];
      const nothing = nothingOf(workbench, discovery, space.id);
      if (nothing) return [nothing];
      const resources = [
        ...(await discovery.resources(space.id)),
        HELM_RESOURCE,
      ];
      const query = parseK9s(filter);
      if (!query) {
        return resources.map((resource) => titled(resource));
      }
      if (!/\s/.test(filter.trim())) {
        return resources
          .map((resource) => ({
            resource,
            score: Math.max(
              ...[
                ...resource.shortNames,
                resource.gvr.resource,
                resource.kind,
                extensions.title(resource.gvr, resource.kind),
              ].map((name) => fuzzyMatch(name, query.resource)?.score ?? 0),
            ),
          }))
          .filter(({ score }) => score > 0)
          .sort((a, b) => b.score - a.score)
          .map(({ resource }) => titled(resource, undefined, query.resource));
      }
      const resource = resolveResource(resources, extensions, query.resource);
      if (!resource) return [];
      // A release has no labels of its own to select by.
      if (isHelmList(resource.gvr) && query.labels !== undefined) return [];
      const namespaces =
        query.namespace === undefined
          ? undefined
          : namespacesOf(query.namespace);
      if (query.namespace !== undefined && namespaces === undefined) return [];
      const parts = [
        namespaces &&
          `in ${namespaces.length === 0 ? "all" : namespaces.join(", ")}`,
        query.text && `/${query.text}`,
        query.labels,
        query.context && `@${query.context}`,
      ].filter(Boolean);
      const row = titled(resource, parts.join(" "));
      const elsewhere =
        query.context !== undefined &&
        catalog.find(query.context) !== undefined &&
        !(space.contexts.length === 1 && space.contexts[0] === query.context);
      return [
        elsewhere
          ? {
              ...row,
              tile: {
                name: query.context,
                color: colors.of(query.context),
              },
            }
          : row,
      ];
    },
    async accept(item, filter, _context, options) {
      const space = spaces.active;
      if (!space) return;
      const resources = [
        ...(await discovery.resources(space.id)),
        HELM_RESOURCE,
      ];
      const query = parseK9s(filter);
      const typed = query && /\s/.test(filter.trim()) ? query : undefined;
      const resource = typed
        ? resolveResource(resources, extensions, typed.resource)
        : resources.find((candidate) => gvrId(candidate) === item.id);
      if (!resource) return;
      const namespaces =
        typed?.namespace === undefined
          ? undefined
          : namespacesOf(typed.namespace);
      const target = typed?.context ? await spaces.open(typed.context) : space;
      editors.open(
        listUri({
          space: target.id,
          gvr: resource.gvr,
          ...(namespaces && namespaces.length > 0 && { namespaces }),
          ...(typed?.text && { text: typed.text }),
          ...(typed?.labels && { labels: typed.labels }),
        }),
        { side: options?.side ?? false },
      );
    },
  };
}

/** The namespaces of a space, or none when the person may not list them. */
async function listNamespaces(
  backend: Backend,
  space: string,
): Promise<readonly string[] | undefined> {
  try {
    return await backend.invoke("namespaces_list", space);
  } catch (error) {
    if (toIpcError(error).code === "server.forbidden") return undefined;
    throw error;
  }
}

/** What one opening of `ns ` asked once: the scope it opened on, and the namespaces the cluster lists. */
interface Opening {
  readonly current: readonly string[];
  readonly listed: Promise<readonly string[] | undefined>;
}

const ALL = "all namespaces";

const namespaceCount = (count: number) =>
  count === 0 ? "all namespaces" : namespaceWords(count);

/**
 * `ns `: the active space's namespace scope (ARCHITECTURE 4.2): the current
 * namespaces ticked, then the others, and several may be ticked. Whoever may
 * not list namespaces types one in.
 */
export function namespaceProvider(
  workbench: Workbench,
  discovery: Discovery,
  changes: Changes,
): QuickAccessProvider {
  const { spaces, backend } = workbench;
  const openings = new WeakMap<QuickAccessContext, Opening>();
  const opening = (space: string, context: QuickAccessContext): Opening => {
    let found = openings.get(context);
    if (!found) {
      const listed = listNamespaces(backend, space);
      void listed.catch(() => openings.delete(context));
      found = { current: spaces.state(space).namespaces, listed };
      openings.set(context, found);
    }
    return found;
  };
  const scope = (namespaces: readonly string[]) => {
    const space = spaces.active;
    if (!space) return;
    spaces.update(space.id, (state) => ({
      ...state,
      namespaces: scopeNames(namespaces),
    }));
  };
  return {
    prefix: "ns ",
    changes,
    placeholder: "Scope the cluster to namespaces",
    help: "Set the namespace scope",
    acceptLabel: "Select",
    acceptAloneLabel: "Only this",
    checkedWords: namespaceCount,
    async items(filter, context) {
      const space = spaces.active;
      if (!space) return [];
      const nothing = nothingOf(workbench, discovery, space.id);
      if (nothing) return [nothing];
      const { current, listed } = opening(space.id, context);
      const names = await listed;
      const search = filter.trim();
      const typed =
        names === undefined && NAMESPACE.test(search) ? [search] : [];
      const row = (name: string, extra: Partial<QuickPickItem>) => ({
        id: name,
        label: name,
        ...extra,
      });
      const all: QuickPickItem = {
        id: ALL,
        label: ALL_NAMESPACES,
        description: current.length === 0 ? "current" : "new namespaces join",
      };
      const selected = current.map((name) =>
        row(name, { checked: true, group: "Selected" }),
      );
      const others = (names ?? typed)
        .filter((name) => !current.includes(name))
        .map((name) =>
          row(name, {
            checked: false,
            group: "Namespaces",
            ...(names === undefined && {
              description: "you may not list namespaces",
            }),
          }),
        );
      if (search === "") return [all, ...selected, ...others];
      // A filter puts the cursor on the first row, which is to be the best
      // namespace, ticked or not. The widget gathers rows by group, so the
      // ranked rows keep none.
      return [
        ...filtered([...selected, ...others], search).map(
          ({ group, ...rest }) => rest,
        ),
        ...filtered([all], search),
      ];
    },
    accept(item) {
      scope(item.id === ALL ? [] : [item.id]);
    },
    acceptChecked(ids) {
      scope(ids);
    },
  };
}

const MATCHES = 30;

/**
 * The first rows by name of what `where` reads whose names hold `filter`,
 * which Rust filters as the live upstream serves them.
 */
export function firstByName(
  backend: Backend,
  where: Pick<ListQuery, "space" | "gvr" | "namespaced" | "namespaces">,
  filter: string,
): Promise<ListedRows> {
  const text = filter.trim();
  return backend.invoke("list_query", {
    query: listQuery({
      ...where,
      text: text === "" ? null : text,
      nameOnly: true,
      sort: { column: "Name", descending: false },
    }),
    rows: MATCHES,
  });
}

const RECENT = "recent:";
const ATTENTION = "attention:";
const LIST = "list:";

const NEEDS_ATTENTION = "Needs attention";

/** How many causes the empty field shows, each with its pods. */
const CAUSES = 5;

/** How long the empty field waits from its open, for discovery and the totals together: as long as `list_query` waits for a list that has not listed (ARCHITECTURE 4.5). */
const EMPTY_WAIT = 3_000;

const notice = (id: string, label: string): QuickPickItem => ({
  id,
  label,
  icon: TriangleAlert,
  iconTone: "warn",
  group: NEEDS_ATTENTION,
  disabled: true,
});

function podsLeftOut(answered: Attention): QuickPickItem | undefined {
  const joined = podsUnread(answered);
  if (!joined) return undefined;
  const id = `${ATTENTION}pods`;
  const lead = unreadLead(joined);
  return joined.state === "pastShare"
    ? notice(id, lead)
    : problemRow(
        id,
        {
          code: joined.error.code,
          message: `${lead}${joined.error.message}`,
        },
        NEEDS_ATTENTION,
      );
}

function statusLeftOut({
  status,
  causes,
}: Attention): QuickPickItem | undefined {
  const id = `${ATTENTION}status`;
  const problem = viewProblem(status, "what needs attention");
  if (problem?.error) {
    return problemRow(
      id,
      { code: problem.error.code, message: problem.body },
      NEEDS_ATTENTION,
    );
  }
  if (showsRows(status)) return undefined;
  return notice(id, causes.length > 0 ? STILL_LISTING : NOT_LISTED_YET);
}

/**
 * The rows under the causes that say what they leave out, as the home's notes
 * do and in their order: pods not read, then a refusal of the item's own
 * reads, or that it has not listed or still lists. None where everything was
 * read.
 */
function leftOut(answered: Attention): QuickPickItem[] {
  return [podsLeftOut(answered), statusLeftOut(answered)].filter(
    (row) => row !== undefined,
  );
}

/** The lists the home counts, which the empty field shows with their totals. */
const HOME_LISTS: readonly Gvr[] = [NODES, PODS, DEPLOYMENTS, EVENTS];

/**
 * No prefix: with the field empty what needs attention, the causes that
 * Rust folds and their pods, then the space's recent editors, then the lists
 * the home counts with their totals and the word `:` opens each by; with
 * text, the recent editors that match, then the pods by name, filtered in
 * Rust as the live upstream serves them. Picking a pod opens its list with
 * its details shown, without a GET; ⌘↵ opens either to the side.
 */
export function resourceProvider(
  workbench: Workbench,
  {
    selection,
    discovery,
    extensions,
  }: Pick<ListServices, "selection" | "discovery" | "extensions">,
  changes: Changes,
): QuickAccessProvider {
  const { spaces, backend, editors, recent } = workbench;
  const picks = new WeakMap<
    QuickPickItem,
    { space: string; columns: readonly Column[]; row: Row }
  >();
  const objects = new WeakMap<
    QuickPickItem,
    { space: string; target: ObjectRef }
  >();
  const lists = new WeakMap<QuickPickItem, { space: string; gvr: Gvr }>();

  const discovered = (
    space: string,
    expired: Promise<undefined>,
  ): Promise<readonly Resource[]> =>
    Promise.race([
      discovery.resources(space).catch((): readonly Resource[] => []),
      expired.then((): readonly Resource[] => []),
    ]);

  /** A row that says again what keeps every request from the cluster, while a line on screen says it. */
  const saidAlready = ({ code }: QuickPickItem) =>
    code !== undefined &&
    isClusterFailure(code) &&
    workbench.spaceStatus.line !== undefined;

  const needingAttention = async (
    space: string,
    known: Promise<readonly Resource[]>,
  ): Promise<QuickPickItem[]> => {
    let answered;
    try {
      answered = await backend.invoke("attention_query", {
        space,
        namespaces: [...spaces.state(space).namespaces],
      });
    } catch (error) {
      return [
        problemRow("attention:refused", toIpcError(error), NEEDS_ATTENTION),
      ].filter((row) => !saidAlready(row));
    }
    const resources = await known;
    const icon = (target: ObjectRef) => {
      const resource = refResource(resources, target);
      return resource && kindIcon(resource.gvr);
    };
    const row = (
      id: string,
      target: ObjectRef,
      label: string,
      rest: Partial<QuickPickItem>,
    ): QuickPickItem => {
      const item: QuickPickItem = {
        id: `${ATTENTION}${id}`,
        label,
        ...(target.namespace && { description: target.namespace }),
        kind: target.kind,
        group: NEEDS_ATTENTION,
        ...rest,
      };
      objects.set(item, { space, target });
      return item;
    };
    const causes = answered.causes.slice(0, CAUSES).flatMap((cause: Cause) => {
      const { uid, workload, finding, failing, pods } = cause;
      const shown = icon(workload);
      return [
        row(uid, workload, finding.title, {
          ...(shown && { icon: shown }),
          ...(failing > 0
            ? {
                state: {
                  tone: "error" as const,
                  label: `${String(failing)} failing`,
                },
              }
            : { iconTone: "warn" as const }),
        }),
        ...pods.map((pod) =>
          row(`${uid}/${pod.name}`, pod, pod.name, { icon: kindIcon(PODS) }),
        ),
      ];
    });
    return [...causes, ...leftOut(answered).filter((row) => !saidAlready(row))];
  };

  const homeLists = async (
    space: string,
    known: Promise<readonly Resource[]>,
    expired: Promise<undefined>,
  ): Promise<QuickPickItem[]> => {
    const resources = await known;
    const namespaces = [...spaces.state(space).namespaces];
    const served = HOME_LISTS.flatMap((gvr) =>
      resources.filter((resource) => sameGvr(resource.gvr, gvr)),
    );
    return Promise.all(
      served.map(async (resource) => {
        const total = await Promise.race([
          backend
            .invoke("list_query", {
              query: listQuery({
                space,
                gvr: resource.gvr,
                namespaced: resource.namespaced,
                namespaces,
              }),
              rows: 0,
            })
            .then(
              (listed) => (showsRows(listed.status) ? listed.total : undefined),
              () => undefined,
            ),
          expired,
        ]);
        const item: QuickPickItem = {
          id: `${LIST}${gvrId(resource)}`,
          label: extensions.title(resource.gvr, resource.kind),
          description: [
            total?.toLocaleString("en"),
            `:${resource.shortNames[0] ?? resource.gvr.resource}`,
          ]
            .filter(Boolean)
            .join(" · "),
          icon: kindIcon(resource.gvr),
          group: "Lists",
        };
        lists.set(item, { space, gvr: resource.gvr });
        return item;
      }),
    );
  };

  return {
    prefix: "",
    changes,
    placeholder: "Go to a recent editor or a pod by name",
    help: "Go to a resource",
    tip: "Type to find a pod by name; /regex/ and !name work too.",
    toSide: true,
    async items(filter) {
      const space = spaces.active;
      if (!space) return [];
      const recentFor = (resources: readonly Resource[]) =>
        filtered(
          recent
            .list(space.id)
            .map((entry) => recentItem(entry, resources, extensions, editors)),
          filter,
        );
      const nothing = nothingOf(workbench, discovery, space.id);
      if (nothing) return [...recentFor([]), nothing];
      if (filter.trim() === "") {
        let timer: ReturnType<typeof setTimeout> | undefined;
        const expired = new Promise<undefined>((resolve) => {
          timer = setTimeout(resolve, EMPTY_WAIT, undefined);
        });
        try {
          const known = discovered(space.id, expired);
          const [attention, resources, home] = await Promise.all([
            needingAttention(space.id, known),
            known,
            homeLists(space.id, known, expired),
          ]);
          return [...attention, ...recentFor(resources), ...home];
        } finally {
          clearTimeout(timer);
        }
      }
      const served = discovery.last(space.id);
      const resources = served?.state === "ready" ? served.value : [];
      const recents = recentFor(resources);
      let snapshot: ListedRows;
      try {
        snapshot = await firstByName(
          backend,
          {
            space: space.id,
            gvr: PODS,
            namespaced: true,
            namespaces: [...spaces.state(space.id).namespaces],
          },
          filter,
        );
      } catch (error) {
        return [
          ...recents,
          problemRow("pods:refused", toIpcError(error), "Pods"),
        ];
      }
      const at = (column: string | undefined) =>
        snapshot.columns.findIndex((candidate) => candidate.name === column);
      const name = at("Name");
      const namespace = at("Namespace");
      const status = wordColumn(PODS);
      const statusAt = at(status);
      const pods = snapshot.rows.map((row) => {
        const { id } = row;
        const label = String(row.cells[name] ?? id);
        const text = statusAt < 0 ? "" : String(row.cells[statusAt] ?? "");
        const tone = status && cellTone(PODS, status, text);
        const item: QuickPickItem = {
          id,
          label,
          matches: substring(label, filter),
          icon: kindIcon(PODS),
          ...(namespace >= 0 && {
            description: String(row.cells[namespace] ?? ""),
          }),
          ...(tone && {
            state: { tone, label: text, pulse: IN_FLIGHT.test(text) },
          }),
          kind: "Pod",
          group: "Pods",
        };
        picks.set(item, { space: space.id, columns: snapshot.columns, row });
        return item;
      });
      return [...recents, ...pods];
    },
    async accept(item, _filter, _context, options) {
      const side = options?.side ?? false;
      if (item.id.startsWith(RECENT)) {
        editors.open(item.id.slice(RECENT.length), { side });
        return;
      }
      const list = lists.get(item);
      if (list) {
        editors.open(listUri({ space: list.space, gvr: list.gvr }), { side });
        return;
      }
      const object = objects.get(item);
      if (object) {
        const known = await discovery.resources(object.space);
        const uri = refUri(object.space, known, object.target);
        if (uri) editors.open(uri, { side });
        return;
      }
      const pick = picks.get(item);
      if (!pick) return;
      const uri = listUri({ space: pick.space, gvr: PODS, text: item.label });
      selection.set(uri, {
        gvr: PODS,
        kind: "Pod",
        namespaced: true,
        columns: pick.columns,
        row: pick.row,
        reveal: true,
        sought: true,
      });
      editors.open(uri, { preview: true, side });
    },
  };
}

/** A recent editor as quick access and the home show it. */
interface RecentRow {
  readonly label: string;
  /** An object's namespace, or a list's scope and filter. */
  readonly description?: string;
  readonly kind?: string;
}

/** A recent editor as a row: an object by its kind and namespace, a list by its scope and filter. */
export function recentRow(
  { uri, title }: RecentEditor,
  resources: readonly Resource[],
  extensions: UserExtensions,
): RecentRow {
  const object = parseObjectUri(uri);
  const list = object ? undefined : parseListUri(uri);
  const kind =
    object && resources.find((resource) => sameGvr(resource.gvr, object.gvr));
  const scope = list && [
    ...(list.namespaces ?? []),
    ...(list.text ? [`/${list.text}`] : []),
  ];
  return {
    label: list ? extensions.listTitle(list.gvr, resources, title) : title,
    ...(object?.namespace && { description: object.namespace }),
    ...(scope && scope.length > 0 && { description: scope.join(" ") }),
    ...(kind ? { kind: kind.kind } : list && { kind: "List" }),
  };
}

function recentItem(
  entry: RecentEditor,
  resources: readonly Resource[],
  extensions: UserExtensions,
  editors: Workbench["editors"],
): QuickPickItem {
  const { uri } = entry;
  const Icon = editors.resolve(uri)?.icon;
  return {
    id: `${RECENT}${uri}`,
    ...recentRow(entry, resources, extensions),
    ...(Icon && {
      icon: ({ className }) => createElement(Icon, { uri, className }),
    }),
    group: "Recent",
  };
}

/**
 * Where the pods' filter found the text in a name: Rust keeps a row whose
 * text holds it as a substring in any case of ASCII letters
 * (twigo-cache's view filter); a negation or a regex marks nothing.
 */
export function substring(label: string, filter: string): TextRange[] {
  const search = lowerAscii(filter.trim());
  const at = search === "" ? -1 : lowerAscii(label).indexOf(search);
  return at < 0 ? [] : [{ start: at, end: at + search.length }];
}
