import { Bot, Plug, ShieldCheck, ShieldOff, Trash2 } from "lucide-react";
import type { DraftId } from "@twigo/protocol";
import { pageAddress } from "../editors/address";
import type { QuickPickItem } from "../quickaccess/registry";
import type { Workbench } from "../services";
import {
  CONNECT_AGENT,
  DISMISS_AGENT_ASK,
  DISMISS_AGENT_DRAFT,
  FORGET_AGENT,
  GRANT_AGENT,
  OPEN_AGENT_DRAFT,
  OPEN_AGENTS,
  WITHDRAW_AGENT_GRANT,
  type AgentTarget,
} from "./ids";
import { AgentsPage } from "./AgentsPage";
import { useAskEntries, useDraftEntries, useOpenedEntries } from "./entries";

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

function draftOf(args: unknown): DraftId {
  if (typeof args === "object" && args !== null && "id" in args) {
    const { id } = args;
    if (typeof id === "string") return id;
  }
  throw new Error("the command needs an agent's draft");
}

function contexts(workbench: Workbench): readonly QuickPickItem[] {
  return (workbench.catalog.list ?? []).map(({ name }) => ({
    id: name,
    label: name,
  }));
}

export function registerAgents(workbench: Workbench): void {
  const { commands, menus, editors, agents, agentOpens, quickAccess, views } =
    workbench;
  editors.register({
    id: "workbench.agents",
    kind: "agents",
    title: () => "Agents",
    icon: ({ className }) => <Bot className={className} />,
    component: () => <AgentsPage />,
  });
  commands.register({
    id: OPEN_AGENTS,
    title: "Agents",
    category: "Agents",
    icon: Bot,
    run: () => {
      editors.open(pageAddress("agents"));
    },
  });
  commands.register({
    id: CONNECT_AGENT,
    title: "Connect an Agent…",
    category: "Agents",
    icon: Plug,
    run: () => {
      agents.connect();
      editors.open(pageAddress("agents"));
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
    run: async (args) => {
      const { client, context } = target(args);
      if (context === undefined) throw new Error("an ask names its context");
      await agents.dismiss({ client, context });
    },
  });
  commands.register({
    id: OPEN_AGENT_DRAFT,
    title: "Open",
    category: "Agents",
    run: async (args) => {
      const id = draftOf(args);
      const draft = agents.draft(id);
      if (draft === undefined) return;
      agents.setDraftMenuOpen(false);
      const { space } = await agents.openDraft(id);
      await agentOpens.go(space, draft.context, { kind: "draft", id });
    },
  });
  commands.register({
    id: DISMISS_AGENT_DRAFT,
    title: "Dismiss",
    category: "Agents",
    run: async (args) => {
      await agents.dismissDraft(draftOf(args));
    },
  });
  for (const command of [
    GRANT_AGENT,
    WITHDRAW_AGENT_GRANT,
    FORGET_AGENT,
    DISMISS_AGENT_ASK,
    OPEN_AGENT_DRAFT,
    DISMISS_AGENT_DRAFT,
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
  views.registerStatusBarItem({
    id: "agents.asks",
    alignment: "right",
    priority: 200,
    useEntries: useAskEntries,
  });
  menus.append("agents/draft", { command: OPEN_AGENT_DRAFT, group: "1_draft" });
  menus.append("agents/draft", {
    command: DISMISS_AGENT_DRAFT,
    group: "1_draft",
    order: 1,
  });
  views.registerStatusBarItem({
    id: "agents.drafts",
    alignment: "right",
    priority: 195,
    useEntries: useDraftEntries,
  });
  views.registerStatusBarItem({
    id: "agents.opened",
    alignment: "right",
    priority: 190,
    useEntries: useOpenedEntries,
  });
}
