import { Bot, FileCode, FolderTree, GitCompare, ShipWheel } from "lucide-react";
import { Changes, errorOneLine, type Workbench } from "@twigo/workbench";
import { RequestDetail } from "./approvals/RequestDetail";
import { KUBE_KEYS } from "./contextKeys";
import { Explorer, EXPLORER_VIEW } from "./explorer/Explorer";
import { registerEdits } from "./edit/commands";
import { DiffEditor } from "./edit/DiffEditors";
import { DraftEditor } from "./edit/DraftEditor";
import { ManifestEditor } from "./edit/ManifestEditor";
import { registerHelm } from "./helm/commands";
import { ReleaseEditor } from "./helm/ReleaseEditor";
import { Home } from "./home/Home";
import { ListIcon, ObjectIcon } from "./KindIcon";
import { ListActions } from "./list/ListActions";
import { ListEditor } from "./list/ListEditor";
import { clusterEntries, listEntries } from "./list/statusEntries";
import { ObjectEditor } from "./object/ObjectEditor";
import { OverviewStates } from "./object/overviewStates";
import { OBJECT_FILTERED, OBJECT_URI } from "./object/pageStates";
import { ObjectTabs } from "./object/tabs";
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
  LIST_KIND,
  parseHelmUri,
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
  const { views, editors, commands, keybindings, quickAccess, menus } =
    workbench;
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

  views.registerContainer({
    id: "kube.explorer",
    title: "Explorer",
    icon: FolderTree,
    location: "sidebar",
    order: 0,
  });
  views.registerView({
    id: EXPLORER_VIEW,
    title: "Resources",
    container: "kube.explorer",
    component: ({ space }) => <Explorer services={services} space={space} />,
  });
  views.registerStatusBarItem({
    id: "kube.cluster",
    alignment: "left",
    priority: 900,
    useEntries: clusterEntries(services.statuses, services.discovery),
  });
  views.registerStatusBarItem({
    id: "kube.list",
    alignment: "right",
    priority: 100,
    useEntries: listEntries(services),
  });
  registerSpaceStatus(workbench, services);
  views.registerWatermark({
    id: "kube.home",
    when: "!space.multiContext",
    component: ({ space }) => <Home space={space} services={services} />,
  });

  editors.register({
    id: LIST_KIND,
    kind: LIST_KIND,
    title: (uri) => {
      const resource = parseListUri(uri.href)?.gvr.resource ?? uri.href;
      return resource.charAt(0).toUpperCase() + resource.slice(1);
    },
    tooltip: (uri) => paths.list(uri.href),
    icon: ListIcon,
    component: ({ uri }) => <ListEditor uri={uri} services={services} />,
    actions: ({ uri }) => <ListActions uri={uri} services={services} />,
    focus: (uri) => {
      services.grids.focus(uri);
    },
  });
  editors.register({
    id: HELM_LIST_KIND,
    kind: HELM_LIST_KIND,
    title: () => "Helm Releases",
    tooltip: (uri) => paths.list(uri.href),
    icon: ListIcon,
    component: ({ uri }) => <ListEditor uri={uri} services={services} />,
    actions: ({ uri }) => <ListActions uri={uri} services={services} />,
    focus: (uri) => {
      services.grids.focus(uri);
    },
  });
  editors.register({
    id: HELM_KIND,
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
    id: OBJECT_KIND,
    kind: OBJECT_KIND,
    title: (uri) => parseObjectUri(uri.href)?.name ?? uri.href,
    titleEndTells: true,
    tooltip: (uri) => paths.object(uri.href),
    icon: ObjectIcon,
    component: ({ uri }) => (
      <ObjectEditor
        uri={uri}
        discovery={services.discovery}
        overviews={services.overviews}
        pages={services.pages}
        tabs={objectTabs}
        edits={services.edits}
        marks={services.marks}
        capabilities={services.capabilities}
        fullPages={fullPages}
      />
    ),
    focus: (uri) => {
      const tab = objectTabs.get(uri);
      if (tab === "yaml") services.edits.copies.focus(uri);
      else if (tab === "overview") services.pages.focusPageOnceDrawn(uri);
    },
  });

  const draftName = (uri: string) =>
    services.edits.drafts.proposal(uri)?.name ??
    workbench.agents.draft(parseDraftUri(uri)?.id ?? "")?.name ??
    "Proposal";
  editors.register({
    id: DRAFT_KIND,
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
    focus: (uri) => {
      services.edits.copies.focus(uri);
    },
  });

  editors.register({
    id: DIFF_KIND,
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
    id: MANIFEST_KIND,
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
    focus: (uri) => {
      services.edits.copies.focus(uri);
    },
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
  menus.append("commandPalette", {
    command: "k8s.object.filter",
    when: OBJECT_URI,
  });
  menus.append("commandPalette", {
    command: "k8s.object.filter.clear",
    when: OBJECT_FILTERED,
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
 * Each space's connection on its rail tile (ARCHITECTURE 4.2), as
 * discovery last answered: Rust follows the active space only, so a space
 * left behind shows idle until it is active again, or the failure it had.
 * A one-context space's Kubernetes version comes once it first connects.
 */
function registerSpaceStatus(
  workbench: Workbench,
  { discovery }: ListServices,
): void {
  const changes = new Changes();
  const versions = new Map<string, string>();
  const asked = new Set<string>();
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
      asked.add(space.id);
      discovery.version(only).then(
        (version) => {
          versions.set(space.id, version);
          changes.emit();
        },
        () => {
          asked.delete(space.id);
        },
      );
    }
    changes.emit();
  });
  workbench.spaces.changes.subscribe(() => {
    changes.emit();
  });
  workbench.spaceStatus.register({
    changes,
    status: (space) => {
      const last = discovery.last(space);
      const active = workbench.spaces.active?.id === space;
      const version = versions.get(space);
      const known = version === undefined ? {} : { version };
      if (last?.state === "failed")
        return { tone: "error", label: errorOneLine(last.error), ...known };
      if (!active)
        return {
          tone: "idle",
          label: last ? "In the background" : "Not connected yet",
          ...known,
        };
      return last?.state === "ready"
        ? { tone: "ok", label: "Connected", ...known }
        : { tone: "warn", label: "Connecting", ...known };
    },
  });
}
