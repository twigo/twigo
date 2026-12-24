import { Bug, RotateCcw } from "lucide-react";
import * as v from "valibot";
import {
  spaceKey,
  type ContextKeyDescriptor,
  type Workbench,
} from "@twigo/workbench";
import { canShell } from "../exec/kinds";
import type { TabPaths } from "../tabPaths";
import { DEBUG_KIND, debugUri, parseDebugUri, type DebugInput } from "../uri";
import { watchClose } from "../xterm/closed";
import { terminalOptions } from "../xterm/options";
import { registerPicks } from "../xterm/picks";
import { DebugActions } from "./DebugActions";
import { DebugEditor, START_DEBUG } from "./DebugEditor";
import { DebugTabs } from "./tabs";
import { debugTitle } from "./words";

/** The image of a space's last debug container that ran; busybox has a shell and the usual tools in 2 MB. */
const IMAGE = spaceKey<string>("debug/image", {
  version: 1,
  schema: v.pipe(v.string(), v.nonEmpty()),
  fallback: "busybox:1.37",
});

export function createDebugTabs(workbench: Workbench): DebugTabs {
  const { state } = workbench;
  return new DebugTabs(terminalOptions(workbench), {
    last: (space) => state.get(space, IMAGE),
    ran: (space, image) => {
      state.set(space, IMAGE, image);
    },
  });
}

/** A `k8s.debug.open` request: a pod, and maybe the container to look into. */
const REQUEST = v.object({
  space: v.string(),
  gvr: v.object({
    group: v.string(),
    version: v.string(),
    resource: v.string(),
  }),
  namespace: v.string(),
  name: v.string(),
  container: v.optional(v.string()),
});

const URI_ARGUMENT = v.object({ uri: v.string() });

const DEBUG_KEYS: readonly ContextKeyDescriptor[] = [
  { key: "debug.open", description: "A debug container's tab is open." },
  {
    key: "debug.ended",
    description: "Nothing runs in the active debug container's tab.",
  },
];

/**
 * Debug containers in the panel (ARCHITECTURE 4.6): the `debug` editor of
 * `tabs`, opened on a pod through `k8s.debug.open`, whose form adds one to
 * the pod through the command bus.
 */
export function registerDebug(
  workbench: Workbench,
  tabs: DebugTabs,
  paths: TabPaths,
): void {
  const { backend, commands, editors, keys, menus, operations } = workbench;
  keys.registry.register(DEBUG_KEYS);
  editors.onClose((uri) => {
    tabs.closed(uri);
  });
  editors.register({
    kind: DEBUG_KIND,
    area: "panel",
    title: (uri) => {
      const input = parseDebugUri(uri.href);
      return input ? debugTitle(input) : uri.href;
    },
    titleEndTells: true,
    tooltip: (uri) => paths.debug(uri.href),
    session: tabs,
    icon: ({ className }) => <Bug className={className} />,
    component: ({ uri }) => <DebugEditor uri={uri} tabs={tabs} />,
    actions: ({ uri }) => <DebugActions uri={uri} tabs={tabs} />,
  });

  /** Plans the container the tab's form asks for, and starts the tab with the session the run answers with. */
  const start = async (uri: string, input: DebugInput): Promise<void> => {
    const tab = tabs.tab(uri, input);
    const { container, rights } = tab.choice;
    const image = tab.choice.image.trim();
    if (container === undefined || image === "" || tab.planning) return;
    const { space, namespace, pod } = input;
    const watch = watchClose(workbench, uri);
    tab.setPlanning(true);
    let outcome;
    try {
      outcome = await operations.run(
        {
          action: "debug",
          target: { space, namespace, pod, container },
          image,
          rights,
        },
        { icon: Bug },
      );
    } finally {
      watch.stop();
      tab.setPlanning(false);
    }
    if (outcome.state !== "session" || outcome.debug === null) return;
    const { id, tty, stdin, debug } = outcome;
    if (watch.closed) {
      backend.invoke("shell_close", id).catch((error: unknown) => {
        workbench.report(error);
      });
      return;
    }
    tab.choose({ container, image, rights });
    tabs.start(uri, input, { id, tty, stdin, debug });
    editors.open(uri);
  };

  /** The pod's first debug tab that asks, or the first URI that no tab has. */
  const free = (pod: DebugInput): DebugInput => {
    for (let n = 1; ; n++) {
      const candidate = n === 1 ? pod : { ...pod, n };
      const uri = debugUri(candidate);
      const tab = tabs.get(uri);
      if (tab ? tab.asks && !tab.planning : editors.title(uri) === undefined) {
        return candidate;
      }
    }
  };

  commands.register({
    id: "k8s.debug.open",
    internal: true,
    title: "Debug…",
    category: "Debug Container",
    icon: Bug,
    run: (args) => {
      const parsed = v.safeParse(REQUEST, args);
      if (!parsed.success || !canShell(parsed.output.gvr)) return;
      const { space, namespace, name, container } = parsed.output;
      const input = free({ space, namespace, pod: name });
      const uri = debugUri(input);
      const tab = tabs.tab(uri, input);
      if (container !== undefined) tab.choose({ container });
      editors.open(uri);
    },
  });

  commands.register({
    id: START_DEBUG,
    title: "Restart Debug Container",
    category: "Debug Container",
    icon: RotateCcw,
    enablement: "debug.ended",
    sends: "write",
    run: async (args) => {
      const parsed = v.safeParse(URI_ARGUMENT, args);
      const uri = parsed.success
        ? parsed.output.uri
        : editors.activeIn("panel");
      const input = uri === undefined ? undefined : parseDebugUri(uri);
      if (uri !== undefined && input) await start(uri, input);
    },
  });
  menus.append("editor/title", {
    command: START_DEBUG,
    group: "navigation",
    order: 2,
    when: "debug.ended",
  });

  registerPicks(workbench, tabs, {
    noun: "Debug Container",
    prefix: "k8s.debug",
    key: "debug.open",
    icon: Bug,
    row: (tab) => ({
      label: debugTitle(tab.input),
      description: tab.input.namespace,
    }),
  });
}
