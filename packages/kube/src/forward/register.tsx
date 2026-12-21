import { ArrowLeftRight } from "lucide-react";
import * as v from "valibot";
import type { Workbench } from "@twigo/workbench";
import { FORWARD_KEYS } from "./keys";
import type { TabPaths } from "../tabPaths";
import { FORWARD_KIND, FORWARDS_KIND, parseForwardUri } from "../uri";
import { registerForwardActions } from "./actions";
import { ForwardActions, ForwardsViewActions } from "./ForwardActions";
import { ForwardEditor } from "./ForwardEditor";
import { ForwardsView } from "./ForwardsView";
import { canForward } from "./kinds";
import { forwardPlaces } from "./places";
import type { Forwards } from "./service";
import { startForward } from "./start";
import { forwardEntries } from "./statusEntries";
import { forwardTitle, sessionOf } from "./words";

/** A `k8s.forward.open` request: a target. */
const REQUEST = v.object({
  space: v.string(),
  gvr: v.object({
    group: v.string(),
    version: v.string(),
    resource: v.string(),
  }),
  namespace: v.string(),
  name: v.string(),
});

/**
 * Port-forwards (ARCHITECTURE 4.6): this window follows the core's, which
 * outlive it, and everything that draws or acts on a forward reads the
 * service. A forward is a `forward` editor in the editor area, with its
 * state and its actions in its title.
 */
export function registerForwards(
  workbench: Workbench,
  forwards: Forwards,
  paths: TabPaths,
): void {
  const { commands, editors, keybindings, keys, spaces, views } = workbench;
  keys.registry.register(FORWARD_KEYS);
  forwards.watch().catch((error: unknown) => {
    workbench.report(error);
  });

  editors.register({
    kind: FORWARD_KIND,
    title: (uri) => {
      const input = parseForwardUri(uri.href);
      const forward = input && forwards.find(input);
      return forward ? forwardTitle(forward) : "Port forward";
    },
    titleEndTells: true,
    tooltip: (uri) => {
      const input = parseForwardUri(uri.href);
      const forward = input && forwards.find(input);
      return forward && paths.forward(forward);
    },
    session: {
      changes: forwards.changes,
      state: (uri) => {
        const input = parseForwardUri(uri);
        const forward = input && forwards.find(input);
        return forward && sessionOf(forward);
      },
    },
    icon: ({ className }) => <ArrowLeftRight className={className} />,
    component: ({ uri }) => <ForwardEditor uri={uri} forwards={forwards} />,
    actions: ({ uri }) => <ForwardActions uri={uri} forwards={forwards} />,
  });
  registerForwardActions(workbench, forwards);

  const start = startForward(workbench, forwards);
  commands.register({
    id: "k8s.forward.open",
    internal: true,
    title: "Forward",
    category: "Port Forward",
    icon: ArrowLeftRight,
    run: async (args) => {
      const parsed = v.safeParse(REQUEST, args);
      if (!parsed.success || !canForward(parsed.output.gvr)) return;
      await start(parsed.output);
    },
  });

  editors.register({
    kind: FORWARDS_KIND,
    title: () => "Port forwards",
    icon: ({ className }) => <ArrowLeftRight className={className} />,
    component: ({ uri }) => <ForwardsView uri={uri} forwards={forwards} />,
    actions: ForwardsViewActions,
  });
  views.registerPlaces({
    id: "kube.forwards",
    order: 200,
    usePlaces: forwardPlaces(forwards),
  });
  views.registerStatusBarItem({
    id: "kube.forwards",
    alignment: "left",
    priority: 160,
    useEntries: forwardEntries(workbench, forwards),
  });
  keybindings.register("core", [
    { key: "enter", command: "k8s.forward.openTab", when: "forwardsFocus" },
    { key: "mod+c", command: "k8s.forward.copyAddress", when: "forwardsFocus" },
    { key: "delete", command: "k8s.forward.remove", when: "forwardsFocus" },
    { key: "backspace", command: "k8s.forward.remove", when: "forwardsFocus" },
  ]);

  const countRunning = () => {
    const space = spaces.active?.id;
    keys.set(
      "forwards.runningCount",
      space === undefined ? 0 : forwards.running(space).length,
    );
  };
  forwards.changes.subscribe(countRunning);
  spaces.changes.subscribe(countRunning);
  countRunning();
}
