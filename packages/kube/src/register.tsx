import { Bot, FileCode, GitCompare, House, ShipWheel } from "lucide-react";
import type { ClusterVersion, Trouble, TroubleQuery } from "@twigo/protocol";
import {
  Changes,
  errorOneLine,
  type ErrorLike,
  type SpaceConnection,
  type SpaceCount,
  type Workbench,
} from "@twigo/workbench";
import { byHealth } from "./columns";
import { listScope, objectScope } from "./editorScope";
import { RequestDetail } from "./approvals/RequestDetail";
import type { Lost } from "./connection";
import { KUBE_KEYS } from "./contextKeys";
import { registerEdits } from "./edit/commands";
import { DiffEditor } from "./edit/DiffEditors";
import { DraftEditor } from "./edit/DraftEditor";
import { ManifestEditor } from "./edit/ManifestEditor";
import { registerHelm } from "./helm/commands";
import { ReleaseEditor } from "./helm/ReleaseEditor";
import { unit } from "./home/attention";
import { Home } from "./home/Home";
import { ListIcon, ObjectIcon } from "./KindIcon";
import { PODS } from "./kinds";
import { ListActions } from "./list/ListActions";
import { ListEditor } from "./list/ListEditor";
import { troubleWords } from "./list/errorWords";
import { ObjectEditor } from "./object/ObjectEditor";
import { OverviewStates } from "./object/overviewStates";
import { OBJECT_FILTERED, OBJECT_URI } from "./object/pageStates";
import { ObjectTabs } from "./object/tabs";
import type { Tally } from "./places/live";
import { shownPods } from "./places/numbers";
import { registerKubePlaces } from "./places/register";
import {
  listProvider,
  namespaceProvider,
  resourceProvider,
} from "./quickaccess";
import { createExecTabs, registerExec } from "./exec/register";
import { registerForwards } from "./forward/register";
import { Forwards } from "./forward/service";
import { registerLogs } from "./logs/register";
import { createTerminalTabs, registerTerminals } from "./terminal/register";
import { LogsTabs } from "./logs/state";
import { registerResourceActions } from "./resourceActions";
import { registerRollout } from "./rollout/commands";
import { registerSessions } from "./sessions";
import { createServices, type ListServices } from "./services";
import { tabPaths } from "./tabPaths";
import {
  DIFF_KIND,
  DRAFT_KIND,
  HELM_LIST_KIND,
  HELM_KIND,
  HOME_KIND,
  LIST_KIND,
  homeUri,
  parseHelmUri,
  parseHomeUri,
  OBJECT_KIND,
  parseDiffUri,
  parseDraftUri,
  parseListUri,
  parseObjectUri,
  parseManifestUri,
  MANIFEST_KIND,
  openedUri,
} from "./uri";

/** Kubernetes in the workbench, through its registries only (ARCHITECTURE 2.3). */
export function registerKube(workbench: Workbench): void {
  workbench.keys.registry.register(KUBE_KEYS);
  const services = createServices(workbench);
  const { editors, commands, keybindings, quickAccess, menus } = workbench;
  const paths = tabPaths(workbench, services.discovery, services.edits.drafts);

  quickAccess.register(listProvider(workbench, services.discovery));
  quickAccess.register(namespaceProvider(workbench));
  quickAccess.register(resourceProvider(workbench, services));
  [
    { id: "k8s.list.open", title: "Open Resource List…", prefix: ":" },
    { id: "k8s.namespace.select", title: "Select Namespace…", prefix: "ns " },
  ].forEach(({ id, title, prefix }, order) => {
    commands.register({
      id,
      title,
      category: "Kubernetes",
      run: () => {
        quickAccess.show(prefix);
      },
    });
    menus.append("menubar/go", { command: id, group: "3_kubernetes", order });
  });

  workbench.approvals.registerDetails({
    component: RequestDetail,
    wide: (detail) => detail.kind === "diff",
  });
  workbench.agentOpens.registerAddress(openedUri);

  registerKubePlaces(workbench, services);
  registerSpaceStatus(workbench, services);

  editors.register({
    kind: HOME_KIND,
    title: () => "Home",
    tooltip: (uri) => {
      const space = parseHomeUri(uri.href)?.space;
      const name = space && workbench.spaces.get(space)?.name;
      return name ? `Home of ${name}` : undefined;
    },
    icon: ({ className }) => <House className={className} />,
    permanent: (space) =>
      workbench.spaces.get(space)?.contexts.length === 1
        ? homeUri({ space })
        : undefined,
    component: ({ uri }) => <Home uri={uri} services={services} />,
  });
  editors.register({
    kind: LIST_KIND,
    title: (uri) => {
      const resource = parseListUri(uri.href)?.gvr.resource ?? uri.href;
      return resource.charAt(0).toUpperCase() + resource.slice(1);
    },
    tooltip: (uri) => paths.list(uri.href),
    scope: (uri) => listScope(services.discovery, uri),
    scopeChanges: services.discovery.changes,
    icon: ListIcon,
    component: ({ uri }) => <ListEditor uri={uri} services={services} />,
    actions: ({ uri }) => <ListActions uri={uri} services={services} />,
  });
  editors.register({
    kind: HELM_LIST_KIND,
    title: () => "Helm Releases",
    tooltip: (uri) => paths.list(uri.href),
    scope: (uri) => listScope(services.discovery, uri),
    scopeChanges: services.discovery.changes,
    icon: ListIcon,
    component: ({ uri }) => <ListEditor uri={uri} services={services} />,
    actions: ({ uri }) => <ListActions uri={uri} services={services} />,
  });
  editors.register({
    kind: HELM_KIND,
    title: (uri) => {
      const input = parseHelmUri(uri.href);
      return input
        ? `${input.name}${input.revision === undefined ? "" : ` r${String(input.revision)}`}`
        : uri.href;
    },
    titleEndTells: true,
    tooltip: (uri) => paths.release(uri.href),
    icon: ({ className }) => <ShipWheel className={className} />,
    component: ({ uri }) => <ReleaseEditor uri={uri} services={services} />,
  });

  const objectTabs = new ObjectTabs();
  const fullPages = new OverviewStates();
  editors.register({
    kind: OBJECT_KIND,
    title: (uri) => parseObjectUri(uri.href)?.name ?? uri.href,
    titleEndTells: true,
    tooltip: (uri) => paths.object(uri.href),
    scope: objectScope,
    icon: ObjectIcon,
    component: ({ uri }) => (
      <ObjectEditor
        uri={uri}
        discovery={services.discovery}
        connections={services.connections}
        overviews={services.overviews}
        pages={services.pages}
        tabs={objectTabs}
        edits={services.edits}
        marks={services.marks}
        capabilities={services.capabilities}
        fullPages={fullPages}
      />
    ),
  });

  const draftName = (uri: string) =>
    services.edits.drafts.proposal(uri)?.name ??
    workbench.agents.draft(parseDraftUri(uri)?.id ?? "")?.name ??
    "Proposal";
  editors.register({
    kind: DRAFT_KIND,
    title: (uri) => draftName(uri.href),
    titleEndTells: true,
    tooltip: (uri) => paths.draft(uri.href),
    icon: ({ className }) => <Bot className={className} />,
    component: ({ uri }) => (
      <DraftEditor
        uri={uri}
        edits={services.edits}
        discovery={services.discovery}
      />
    ),
  });

  editors.register({
    kind: DIFF_KIND,
    title: (uri) => {
      const input = parseDiffUri(uri.href);
      if (!input) return uri.href;
      const name = (editor: string) => {
        const manifest = parseManifestUri(editor);
        return (
          parseObjectUri(editor)?.name ??
          (manifest
            ? `Manifest ${String(manifest.n)}`
            : parseDraftUri(editor)
              ? draftName(editor)
              : editor)
        );
      };
      switch (input.kind) {
        case "apply":
          return `Apply · ${name(input.editor)}`;
        case "server":
          return `Server · ${name(input.editor)}`;
        case "rollback":
          return `Roll Back · ${input.revision}`;
        case "revisions":
          return `${input.from} ↔ ${input.to}`;
        case "objects":
          return `${name(input.left)} ↔ ${name(input.right)}`;
        case "release":
          return `${input.release.name} r${String(input.from)} ↔ r${String(input.to)}`;
      }
    },
    titleEndTells: true,
    tooltip: (uri) => paths.diff(uri.href),
    icon: ({ className }) => <GitCompare className={className} />,
    component: ({ uri }) => (
      <DiffEditor
        uri={uri}
        edits={services.edits}
        discovery={services.discovery}
      />
    ),
  });

  editors.register({
    kind: MANIFEST_KIND,
    title: (uri) => `Manifest ${String(parseManifestUri(uri.href)?.n ?? "")}`,
    tooltip: (uri) => paths.manifest(uri.href),
    icon: ({ className }) => <FileCode className={className} />,
    component: ({ uri }) => (
      <ManifestEditor
        uri={uri}
        edits={services.edits}
        discovery={services.discovery}
      />
    ),
  });

  commands.register({
    id: "k8s.details.close",
    title: "Close Details",
    category: "Resource",
    enablement: "detailsOpen",
    run: () => workbench.lists.focused("close")?.close(),
  });
  commands.register({
    id: "k8s.object.filter",
    title: "Filter This Page",
    category: "Resource",
    enablement: OBJECT_URI,
    run: (_args, lookup) => {
      const uri = lookup(OBJECT_URI);
      if (typeof uri === "string") services.pages.openFilter(uri);
    },
  });
  commands.register({
    id: "k8s.object.filter.clear",
    title: "Clear Page Filter",
    category: "Resource",
    enablement: OBJECT_FILTERED,
    run: (_args, lookup) => {
      const uri = lookup(OBJECT_URI);
      if (typeof uri !== "string") return;
      services.pages.setText(uri, "");
      services.pages.openFilter(uri);
    },
  });
  keybindings.register("core", [
    { key: "escape", command: "k8s.details.close", when: "detailsOpen" },
    {
      key: "escape",
      command: "k8s.object.filter.clear",
      when: `pageFocus && ${OBJECT_FILTERED}`,
    },
    { key: "/", command: "k8s.object.filter", when: "pageFocus" },
  ]);
  const logs = new LogsTabs(workbench.backend, workbench.frames);
  const shells = createExecTabs(workbench);
  const terminals = createTerminalTabs(workbench);
  registerLogs(workbench, logs, paths);
  registerExec(workbench, shells, paths);
  registerTerminals(workbench, terminals, paths);
  registerSessions(workbench, { logs, shells, terminals });
  registerForwards(workbench, new Forwards(workbench.backend), paths);
  registerResourceActions(workbench, services);
  registerHelm(workbench, services);
  registerRollout(workbench, services);
  registerEdits(workbench, {
    discovery: services.discovery,
    edits: services.edits,
    tabs: objectTabs,
  });
}

/**
 * Each cluster's connection as the side bar draws it (ARCHITECTURE 4.2), as
 * discovery last answered: Rust follows the active one only, so a cluster
 * left behind shows idle until it is active again, or the failure it had
 * while Rust has no count of its pods. Once discovery has answered, what
 * reads the active one tells when its connection is lost (`Connections`). A
 * one-context cluster's Kubernetes version comes once it first connects, and
 * its count of failing pods once Rust has read it. The active one, while the
 * side bar shows, stands as its row of Pods counts them, and one that
 * discovery failed for has no count, since what it had is old.
 */
function registerSpaceStatus(
  workbench: Workbench,
  services: ListServices,
): void {
  const { discovery, connections, statuses, live } = services;
  const changes = new Changes();
  const versions = new Map<string, string>();
  const asked = new Map<string, Promise<ClusterVersion>>();
  let counts = new Map<string, Trouble>();
  const countAnew = followTrouble(workbench, (next) => {
    counts = next;
    changes.emit();
  });
  const forget = (space: string) => {
    versions.delete(space);
    asked.delete(space);
    counts.delete(space);
    changes.emit();
  };
  workbench.spaces.onClose(forget);
  discovery.onMoved((space) => {
    forget(space);
    countAnew();
  });
  discovery.changes.subscribe(() => {
    const space = workbench.spaces.active;
    const [only, ...more] = space?.contexts ?? [];
    if (
      space &&
      only !== undefined &&
      more.length === 0 &&
      !asked.has(space.id) &&
      discovery.last(space.id)?.state === "ready"
    ) {
      const version = discovery.version(only);
      asked.set(space.id, version);
      const current = () => asked.get(space.id) === version;
      version.then(
        ({ gitVersion }) => {
          if (!current()) return;
          versions.set(space.id, gitVersion);
          changes.emit();
        },
        () => {
          if (current()) asked.delete(space.id);
        },
      );
    }
    changes.emit();
  });
  for (const source of [
    workbench.spaces.changes,
    workbench.sideBar.changes,
    connections.changes,
    statuses.changes,
    live.changes,
  ])
    source.subscribe(() => {
      changes.emit();
    });
  workbench.spaceStatus.register({
    changes,
    status: (space) => {
      const last = discovery.last(space);
      const active = workbench.spaces.active?.id === space;
      const version = versions.get(space);
      const trouble = counts.get(space);
      const counted = trouble?.state === "counted";
      const failure =
        last?.state === "failed" && (active || !counted)
          ? last.error
          : undefined;
      const pods = failure ? undefined : shownPods(workbench, services, space);
      const unread =
        trouble?.state === "failed" && trouble.until === "nextRead";
      const failing =
        failure && (counted || unread) ? undefined : failingOf(trouble);
      const known = {
        ...(version !== undefined && { version }),
        ...(pods ? podsStand(pods, trouble) : failing && { failing }),
      };
      if (failure) return { ...unreached(failure), ...known };
      if (!active)
        return {
          tone: "idle",
          label: last ? "In the background" : "Not connected yet",
          ...known,
        };
      if (last?.state !== "ready")
        return {
          tone: "warn",
          label: "Connecting",
          ...(discovery.slow(space) && { trouble: "connecting" }),
          ...known,
        };
      const lost = connections.lost(space);
      return lost
        ? { ...lostWords(lost), ...known }
        : { tone: "ok", label: "Connected", ...known };
    },
  });
}

const unreached = (error: ErrorLike): SpaceConnection => ({
  tone: "error",
  label: errorOneLine(error),
  trouble: troubleWords(error),
});

function lostWords(lost: Lost): SpaceConnection {
  if (!lost.retried) return unreached(lost.error);
  const why = lost.error ? `: ${errorOneLine(lost.error)}` : "";
  return {
    tone: "warn",
    label: `Reconnecting${why}`,
    trouble: "reconnecting",
  };
}

/**
 * Follows the failing pods of the clusters in their scopes, which Rust
 * reads once a minute for each cluster whose context has connected: the
 * query goes again whenever the spaces, their scopes or the active space
 * change, once the one before has answered, as Rust keeps the page's
 * follow that took its turn last, and only the latest one's counts count.
 * While the side bar or the window is hidden it names no cluster, and the
 * counts stay as they were. What it returns sends the query again as it is,
 * since Rust tells a follow no count that it has told it already.
 */
function followTrouble(
  workbench: Workbench,
  onCounts: (counts: Map<string, Trouble>) => void,
): () => void {
  const { spaces, sideBar, backend } = workbench;
  let sent: string | undefined;
  let latest = 0;
  let following = Promise.resolve();
  const follow = () => {
    const read = sideBar.shown && !document.hidden ? spaces.list : [];
    const query: TroubleQuery = {
      active: spaces.active?.id ?? null,
      spaces: read.map(({ id }) => ({
        space: id,
        namespaces: [...spaces.state(id).namespaces],
      })),
    };
    const key = JSON.stringify(query);
    if (key === sent) return;
    sent = key;
    following = following.then(async () => {
      const mine = ++latest;
      await backend
        .subscribe("trouble_watch", query, (troubles) => {
          if (mine !== latest || read.length === 0) return;
          onCounts(
            new Map(troubles.map(({ space, trouble }) => [space, trouble])),
          );
        })
        .catch((error: unknown) => {
          workbench.report(error);
        });
    });
  };
  spaces.changes.subscribe(follow);
  sideBar.changes.subscribe(follow);
  document.addEventListener("visibilitychange", follow);
  follow();
  return () => {
    sent = undefined;
    follow();
  };
}

/** How the pods stand as the row of Pods counts them, in words, and how many fail, with what the count read for every cluster says it leaves out. */
function podsStand(
  { total, counts }: Tally,
  trouble: Trouble | undefined,
): Pick<SpaceConnection, "health" | "failing"> {
  const { error, warn } = byHealth(PODS, "Status", counts);
  const words = [
    `${total.toLocaleString("en")} ${unit(total, "pod", "pods")}`,
    error.count > 0 && `${error.count.toLocaleString("en")} failing`,
    warn.count > 0 && `${warn.count.toLocaleString("en")} pending`,
  ];
  const failing = failingOf({
    state: "counted",
    failing: error.count,
    refused: trouble?.state === "counted" ? trouble.refused : [],
  });
  return {
    health: {
      failing: error.count,
      pending: warn.count,
      healthy: total - error.count - warn.count,
      words: words.filter(Boolean).join(", "),
    },
    ...(failing && { failing }),
  };
}

/**
 * What the side bar draws of a cluster's count, and the namespaces it leaves
 * out, or why it has none, in words, and what the count waits for as the core
 * decided it: a cluster in the background waits until it is opened.
 */
function failingOf(trouble: Trouble | undefined): SpaceCount | undefined {
  if (!trouble) return undefined;
  if (trouble.state === "counted") {
    const { failing: count, refused } = trouble;
    const uncounted =
      refused.length > 0
        ? `Pods of ${refused.join(", ")} not counted: you may not list them`
        : undefined;
    if (count === 0) return uncounted === undefined ? undefined : { uncounted };
    return {
      count,
      words: `${count.toLocaleString("en")} ${unit(count, "pod", "pods")} failing`,
      ...(uncounted !== undefined && { uncounted }),
    };
  }
  if (trouble.state === "tooManyNamespaces") {
    const { namespaces, limit, allowed } = trouble;
    return {
      uncounted: `Pods not counted: ${allowed ? "you may list pods in" : "the scope names"} ${namespaces.toLocaleString("en")} namespaces, more than the ${limit.toLocaleString("en")} counted`,
    };
  }
  const { error, until } = trouble;
  switch (until) {
    case "opened":
      return {
        uncounted: `Pods not counted until you open the cluster: ${errorOneLine(error)}`,
      };
    case "newClients":
      return { uncounted: "Pods not counted: you may not list them" };
    case "nextRead":
      return { uncounted: `Pods not counted: ${errorOneLine(error)}` };
  }
}
