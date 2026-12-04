import { Bot, Plug, ShieldCheck, ShieldOff, Trash2 } from "lucide-react";
import { pageAddress } from "../editors/address";
import type { QuickPickItem } from "../quickaccess/registry";
import type { Workbench } from "../services";
import {
  CONNECT_AGENT,
  DISMISS_AGENT_ASK,
  FORGET_AGENT,
  GRANT_AGENT,
  OPEN_AGENTS,
  WITHDRAW_AGENT_GRANT,
  type AgentTarget,
} from "./ids";
import { AgentsPage } from "./AgentsPage";
import { useAskEntries } from "./entries";
import { pickAgents } from "./pick";
import { presentAsks } from "./toasts";

function target(args: unknown): AgentTarget {
  if (typeof args === "object" && args !== null && "client" in args) {
    const { client } = args;
    const context = "context" in args ? args.context : undefined;
    if (typeof client === "string") {
      if (context === undefined) return { client };
      if (typeof context === "string") return { client, context };
    }
  }
  throw new Error("the command needs an agent's client");
}

function contexts(workbench: Workbench): readonly QuickPickItem[] {
  return (workbench.catalog.list ?? []).map(({ name }) => ({
    id: name,
    label: name,
  }));
}

export function registerAgents(workbench: Workbench): void {
  const { commands, menus, editors, agents, quickAccess, views } = workbench;
  const page = agents.variants.place === "page";
  if (page) {
    editors.register({
      id: "workbench.agents",
      kind: "agents",
      title: () => "Agents",
      icon: ({ className }) => <Bot className={className} />,
      component: () => <AgentsPage />,
    });
  }
  commands.register({
    id: OPEN_AGENTS,
    title: page ? "Agents" : "Agents…",
    category: "Agents",
    icon: Bot,
    run: async () => {
      if (page) editors.open(pageAddress("agents"));
      else await pickAgents(workbench);
    },
  });
  commands.register({
    id: CONNECT_AGENT,
    title: "Connect an Agent…",
    category: "Agents",
    icon: Plug,
    run: () => {
      agents.connect();
      if (page) editors.open(pageAddress("agents"));
    },
  });
  commands.register({
    id: GRANT_AGENT,
    title: "Grant…",
    category: "Agents",
    icon: ShieldCheck,
    run: async (args) => {
      const { client, context } = target(args);
      const picked =
        context ??
        (await quickAccess.pick("Context for it to read", contexts(workbench)))
          ?.id;
      if (picked !== undefined) agents.openSheet(client, picked);
    },
  });
  commands.register({
    id: WITHDRAW_AGENT_GRANT,
    title: "Withdraw",
    category: "Agents",
    icon: ShieldOff,
    run: async (args) => {
      const { client, context } = target(args);
      if (context === undefined) throw new Error("a grant names its context");
      await agents.withdraw(client, context);
    },
  });
  commands.register({
    id: FORGET_AGENT,
    title: "Forget",
    category: "Agents",
    icon: Trash2,
    danger: true,
    run: async (args) => {
      await agents.forget(target(args).client);
    },
  });
  commands.register({
    id: DISMISS_AGENT_ASK,
    title: "Not now",
    category: "Agents",
    run: (args) => {
      const { client, context } = target(args);
      if (context === undefined) throw new Error("an ask names its context");
      agents.dismiss({ client, context });
    },
  });
  for (const command of [
    GRANT_AGENT,
    WITHDRAW_AGENT_GRANT,
    FORGET_AGENT,
    DISMISS_AGENT_ASK,
  ]) {
    menus.append("commandPalette", { command, when: "false" });
  }
  menus.append("agents/page", { command: CONNECT_AGENT, group: "navigation" });
  menus.append("agents/client", { command: GRANT_AGENT, group: "1_grant" });
  menus.append("agents/client", { command: FORGET_AGENT, group: "2_forget" });
  menus.append("agents/grant", { command: GRANT_AGENT, group: "1_grant" });
  menus.append("agents/grant", {
    command: WITHDRAW_AGENT_GRANT,
    group: "1_grant",
    order: 1,
  });
  menus.append("agents/ask", { command: GRANT_AGENT, group: "1_ask" });
  menus.append("agents/ask", {
    command: DISMISS_AGENT_ASK,
    group: "1_ask",
    order: 1,
  });
  if (agents.variants.notice === "toast") presentAsks(workbench);
  else {
    views.registerStatusBarItem({
      id: "agents.asks",
      alignment: "right",
      priority: 200,
      useEntries: useAskEntries,
    });
  }
}
