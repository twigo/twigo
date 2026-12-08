import { ScrollText } from "lucide-react";
import * as v from "valibot";
import type { LogTarget } from "@twigo/protocol";
import {
  flagKey,
  type ContextKeyDescriptor,
  type Workbench,
} from "@twigo/workbench";
import type { TabPaths } from "../tabPaths";
import { LOGS_KIND, logsUri, parseLogsUri } from "../uri";
import { logsKind } from "./entries";
import { LogsEditor } from "./LogsEditor";
import type { LogsTab, LogsTabs } from "./state";

/**
 * Logs in the panel (ARCHITECTURE 4.6): the `logs` editor of `tabs`,
 * opened by `l` on a row, in the details and in an object's editor through
 * `k8s.logs.open`, and the keys of a logs tab.
 */
const LOGS_KEYS: readonly ContextKeyDescriptor[] = [
  flagKey("logsFocus", "The focus is in a logs tab."),
  flagKey("logs.lines", "The focus is in the lines of a logs tab."),
  flagKey("logsReopenable", "A closed logs tab can be reopened."),
];

export function registerLogs(
  workbench: Workbench,
  tabs: LogsTabs,
  paths: TabPaths,
): void {
  const { editors, commands, keybindings, keys, menus, spaces } = workbench;
  keys.registry.register(LOGS_KEYS);
  editors.onClose((uri) => {
    tabs.closed(uri);
  });

  editors.register({
    kind: LOGS_KIND,
    area: "panel",
    title: (uri) => {
      const input = parseLogsUri(uri.href);
      return input
        ? `Logs · ${logsKind(input.gvr) ?? input.gvr.resource} ${input.name}`
        : uri.href;
    },
    titleEndTells: true,
    tooltip: (uri) => paths.logs(uri.href),
    session: tabs,
    icon: ({ className }) => <ScrollText className={className} />,
    component: ({ uri }) => <LogsEditor uri={uri} tabs={tabs} />,
    focus: (uri) => {
      editors.roots.focusOnceDrawn(uri);
    },
    keep: (uri) => {
      const tab = tabs.get(uri);
      return () => {
        tabs.restore(uri, tab);
        editors.open(uri);
      };
    },
  });

  const syncReopenable = () => {
    const space = spaces.active;
    keys.set(
      "logsReopenable",
      space !== undefined &&
        editors.lastClosed(space.id, LOGS_KIND) !== undefined,
    );
  };
  editors.changes.subscribe(syncReopenable);
  spaces.changes.subscribe(syncReopenable);
  commands.register({
    id: "k8s.logs.reopen",
    title: "Reopen Logs",
    category: "Logs",
    icon: ScrollText,
    enablement: "logsReopenable",
    run: () => {
      const space = spaces.active;
      if (space) editors.reopen(space.id, LOGS_KIND);
    },
  });
  menus.append("panel/empty", {
    command: "k8s.logs.reopen",
    order: 1,
    when: "logsReopenable",
  });

  /** Opens or focuses an object's logs, on one container and its previous instance when a finding asks. */
  const open = (
    object: LogTarget,
    choice?: { container: string; previous: boolean },
  ) => {
    const uri = logsUri(object);
    // A finding's instance may have ended long before the tab's 15 minutes.
    if (choice) {
      tabs.setSource(uri, {
        containers: { type: "named", name: choice.container },
        previous: choice.previous,
        since: { type: "start" },
      });
    }
    editors.open(uri);
  };
  commands.register({
    id: "k8s.logs.open",
    internal: true,
    title: "Logs",
    category: "Logs",
    icon: ScrollText,
    run: (args) => {
      const asked = logsRequest(args);
      if (asked) open(asked.object, asked.choice);
    },
  });

  const active = () => editors.activeIn("panel");
  const toggles: readonly {
    id: string;
    title: string;
    key: string;
    field: "follow" | "wrap" | "timestamps";
  }[] = [
    { id: "k8s.logs.toggleFollow", title: "Follow", key: "f", field: "follow" },
    { id: "k8s.logs.toggleWrap", title: "Wrap Lines", key: "w", field: "wrap" },
    {
      id: "k8s.logs.toggleTimestamps",
      title: "Show Timestamps",
      key: "t",
      field: "timestamps",
    },
  ];
  for (const { id, title, field } of toggles) {
    commands.register({
      id,
      title,
      category: "Logs",
      enablement: "logs.lines",
      run: () => {
        const uri = active();
        if (!uri) return;
        const on = !tabs.get(uri)[field];
        if (field === "follow") {
          tabs.follow(uri, on);
          return;
        }
        const change: Partial<LogsTab> = { [field]: on };
        tabs.update(uri, change);
      },
    });
  }
  commands.register({
    id: "k8s.logs.find",
    title: "Find in Logs",
    category: "Logs",
    enablement: "logsFocus",
    run: () => {
      const uri = active();
      if (uri) tabs.focus(uri, "search");
    },
  });
  // Bare keys fire only while the lines have the focus, never in a field.
  keybindings.register("core", [
    ...toggles.map(({ id, key }) => ({ key, command: id, when: "logs.lines" })),
    { key: "mod+f", command: "k8s.logs.find", when: "logsFocus" },
  ]);
}

/** A `k8s.logs.open` request, as a finding's button sends it: a target, and maybe a container and its previous instance. */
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
  previous: v.optional(v.boolean()),
});

function logsRequest(
  args: unknown,
):
  | { object: LogTarget; choice?: { container: string; previous: boolean } }
  | undefined {
  const parsed = v.safeParse(REQUEST, args);
  if (!parsed.success) return undefined;
  const { space, gvr, namespace, name, container, previous } = parsed.output;
  const object = { space, gvr, namespace, name };
  return container === undefined
    ? { object }
    : { object, choice: { container, previous: previous === true } };
}
