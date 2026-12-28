import { Bot, FileCode, GitCompare, House, ShipWheel } from "lucide-react";
import type { IpcError, Trouble, TroubleQuery } from "@twigo/protocol";
import {
  Changes,
  ClusterLine,
  errorOneLine,
  isRefusal,
  settlesIn,
  type ErrorLike,
  type SpaceConnection,
  type SpaceCount,
  type Workbench,
} from "@twigo/workbench";
import { byHealth } from "./columns";
import { listScope } from "./editorScope";
import { RequestDetail } from "./approvals/RequestDetail";
import type { Lost } from "./connection";
import { KUBE_KEYS } from "./contextKeys";
import { createDebugTabs, registerDebug } from "./debug/register";
import type { Loaded } from "./discovery";
import { registerEdits } from "./edit/commands";
import { DiffEditor } from "./edit/DiffEditors";
import { DraftEditor } from "./edit/DraftEditor";
import { ManifestEditor } from "./edit/ManifestEditor";
import { registerHelm } from "./helm/commands";
import { ReleaseEditor } from "./helm/ReleaseEditor";
import { unit } from "./home/attention";
import { Home } from "./home/Home";
import { ListIcon, ObjectIcon } from "./KindIcon";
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
  searchChanges,
} from "./quickaccess";
import { createExecTabs, registerExec } from "./exec/register";
import { registerExtensions } from "./extensions/register";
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

  const { discovery } = services;
  const searchable = searchChanges(workbench, discovery);
  services.extensions.changes.subscribe(() => {
    searchable.emit();
  });
  quickAccess.register(listProvider(workbench, services, searchable));
  quickAccess.register(namespaceProvider(workbench, discovery, searchable));
  quickAccess.register(resourceProvider(workbench, services, searchable));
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
  registerExtensions(workbench, services);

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
    component: ({ uri }) => (
      <ClusterLine uri={uri}>
        <Home uri={uri} services={services} />
      </ClusterLine>
    ),
  });
  editors.register({
    kind: LIST_KIND,
    title: ({ href }) => {
      const input = parseListUri(href);
      if (!input) return href;
      const { gvr, space } = input;
      const found = services.discovery.last(space);
      return services.extensions.listTitle(
        gvr,
        found?.state === "ready" ? found.value : [],
        gvr.resource.charAt(0).toUpperCase() + gvr.resource.slice(1),
      );
    },
    tooltip: (uri) => paths.list(uri.href),
    scope: (uri) => listScope(services.discovery, uri),
    scopeChanges: services.discovery.changes,
    icon: ListIcon,
    component: ({ uri }) => (
      <ClusterLine uri={uri}>
        <ListEditor uri={uri} services={services} />
      </ClusterLine>
    ),
    actions: ({ uri }) => <ListActions uri={uri} services={services} />,
  });
  editors.register({
    kind: HELM_LIST_KIND,
    title: () => "Helm Releases",
    tooltip: (uri) => paths.list(uri.href),
    scope: (uri) => listScope(services.discovery, uri),
    scopeChanges: services.discovery.changes,
    icon: ListIcon,
    component: ({ uri }) => (
      <ClusterLine uri={uri}>
        <ListEditor uri={uri} services={services} />
      </ClusterLine>
    ),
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
    component: ({ uri }) => (
      <ClusterLine uri={uri}>
        <ReleaseEditor uri={uri} services={services} />
      </ClusterLine>
    ),
  });

  const objectTabs = new ObjectTabs();
  const fullPages = new OverviewStates();
  editors.register({
    kind: OBJECT_KIND,
    title: (uri) => parseObjectUri(uri.href)?.name ?? uri.href,
    titleEndTells: true,
    tooltip: (uri) => paths.object(uri.href),
    icon: ObjectIcon,
    component: ({ uri }) => (
      <ClusterLine uri={uri}>
        <ObjectEditor
          uri={uri}
          discovery={services.discovery}
          connections={services.connections}
          overviews={services.overviews}
          pages={services.pages}
          trees={services.trees}
          tabs={objectTabs}
          edits={services.edits}
          marks={services.marks}
          capabilities={services.capabilities}
          fullPages={fullPages}
        />
      </ClusterLine>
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
  const debugs = createDebugTabs(workbench);
  const terminals = createTerminalTabs(workbench);
  registerLogs(workbench, logs, paths);
  registerExec(workbench, shells, paths);
  registerDebug(workbench, debugs, paths);
  registerTerminals(workbench, terminals, paths);
  registerSessions(workbench, { logs, shells, debugs, terminals });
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
 * while Rust has no count of its pods. What reads the active one tells when
 * its connection is lost (`Connections`). A cluster's count of failing pods
 * comes once Rust has read it. The active one, while the side bar shows,
 * stands as its row of Pods counts them, and one that discovery failed for
 * has no count, since what it had is old.
 */
function registerSpaceStatus(
  workbench: Workbench,
  services: ListServices,
): void {
  const { discovery, connections, statuses, live } = services;
  const changes = new Changes();
  let counts = new Map<string, Trouble>();
  const countAnew = followTrouble(workbench, (next) => {
    counts = next;
    settle();
    changes.emit();
  });
  const outages = new Map<string, { lostAt: number; since: number }>();
  const forget = (space: string) => {
    outages.delete(space);
    counts.delete(space);
    if (said?.space === space) said = undefined;
    changes.emit();
  };
  // Marks when the active cluster was first lost, and when the last of what
  // was read of it stopped being newer, until nothing is lost and a view says
  // that what it holds still comes.
  const mark = () => {
    const space = workbench.spaces.active?.id;
    if (space === undefined) return;
    if (failureOf(discovery.last(space)) || connections.lost(space)) {
      const lostAt = outages.get(space)?.lostAt ?? Date.now();
      const since = Math.max(lostAt, connections.stopped(space) ?? 0);
      outages.set(space, { lostAt, since });
    } else if (connections.comes(space)) outages.delete(space);
  };
  workbench.spaces.onClose(forget);
  discovery.onMoved((space) => {
    forget(space);
    countAnew();
  });
  const stands = (space: string): SpaceConnection => {
    const last = discovery.last(space);
    const active = workbench.spaces.active?.id === space;
    const version = discovery.version(space)?.gitVersion;
    const trouble = counts.get(space);
    const counted = trouble?.state === "counted";
    const failed = failureOf(last);
    const failure = failed && (active || !counted) ? failed : undefined;
    const pods = failure ? undefined : shownPods(workbench, services, space);
    const unread = trouble?.state === "failed" && trouble.until === "nextRead";
    const failing =
      failure && (counted || unread) ? undefined : failingOf(trouble);
    const known = {
      ...(version !== undefined && { version }),
      ...(pods ? podsStand(pods, trouble) : failing && { failing }),
    };
    if (!active) {
      if (failure) return { ...unreached(failure), ...known };
      return {
        tone: "idle",
        label: last ? "In the background" : "Not connected yet",
        ...known,
      };
    }
    const lost = connections.lost(space);
    const cause = failure ?? lost?.error;
    const reached = {
      ...known,
      ...(cause && { failure: cause }),
      ...outages.get(space),
    };
    const { context, auth, asking } = workbench.credentials;
    if (
      // Those of the cluster left are followed for a moment more.
      context === workbench.spaces.active.contexts[0] &&
      asking &&
      auth.state === "plugin" &&
      auth.plugin.signsIn &&
      auth.status.state === "running"
    )
      return {
        tone: "warn",
        label: "Signing in",
        trouble: SIGNING_IN,
        ...reached,
      };
    if (failure) return { ...unreached(failure), ...reached };
    if (lost) return { ...lostWords(lost), ...reached };
    const slow = discovery.slow(space);
    if (last?.state !== "ready" || slow)
      return {
        tone: "warn",
        label: "Connecting",
        ...(slow && { trouble: "connecting" }),
        ...reached,
      };
    return { tone: "ok", label: "Connected", ...reached };
  };
  const troubled = () => {
    const space = workbench.spaces.active?.id;
    if (space === undefined) return undefined;
    const { failure, lostAt, since, ...card } = stands(space);
    if (card.trouble === undefined) return undefined;
    const code = card.trouble === SIGNING_IN ? undefined : failure?.code;
    return { space, card, code };
  };
  const wordsOf = (at: ReturnType<typeof troubled>) =>
    at && JSON.stringify([at.card.tone, at.card.label, at.card.trouble]);
  // The active one's card while it says a trouble, which goes, or gives way to
  // another, only once that has stood for a while: each try of credentials the
  // cluster refuses takes the refusal back until the cluster answers.
  let said: ReturnType<typeof troubled>;
  let settling:
    { wait: number; timer: ReturnType<typeof setTimeout> } | undefined;
  const settle = () => {
    const now = troubled();
    const space = workbench.spaces.active?.id;
    if (
      space === undefined ||
      said?.space !== space ||
      wordsOf(said) === wordsOf(now)
    ) {
      clearTimeout(settling?.timer);
      settling = undefined;
      said = now;
      return;
    }
    // A list that tries other credentials reconnects, with no word of why.
    const says = now?.code !== undefined || now?.card.trouble === SIGNING_IN;
    const wait = settlesIn(says, isRefusal(said.code) && outages.has(space));
    if (settling?.wait === wait) return;
    clearTimeout(settling?.timer);
    settling = {
      wait,
      timer: setTimeout(() => {
        settling = undefined;
        said = troubled();
        changes.emit();
      }, wait),
    };
  };
  for (const source of [
    workbench.spaces.changes,
    workbench.sideBar.changes,
    discovery.changes,
    connections.changes,
    statuses.changes,
    live.changes,
    workbench.credentials.changes,
  ])
    source.subscribe(() => {
      mark();
      settle();
      changes.emit();
    });
  workbench.spaceStatus.register({
    changes,
    status: (space) => {
      const now = stands(space);
      if (!settling || said?.space !== space) return now;
      const { failure } = now;
      return {
        ...said.card,
        ...(failure && { failure }),
        ...outages.get(space),
      };
    },
  });
}

const SIGNING_IN = "signing in";

/** Why discovery failed last, whether or not resources from before stand. */
function failureOf(loaded: Loaded<unknown> | undefined): IpcError | undefined {
  if (loaded?.state === "failed") return loaded.error;
  return loaded?.state === "ready" ? loaded.failure : undefined;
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
  const { error, warn } = byHealth(counts);
  const words = [
    `${total.toLocaleString("en")} ${unit(total, "pod", "pods")}`,
    error > 0 && `${error.toLocaleString("en")} failing`,
    warn > 0 && `${warn.toLocaleString("en")} pending`,
  ];
  const failing = failingOf({
    state: "counted",
    failing: error,
    refused: trouble?.state === "counted" ? trouble.refused : [],
  });
  return {
    health: {
      failing: error,
      pending: warn,
      healthy: total - error - warn,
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
