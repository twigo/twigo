import { Bot, Plug, ShieldCheck, Trash2 } from "lucide-react";
import type { McpClient, McpGrant } from "@twigo/protocol";
import type { QuickPickItem } from "../quickaccess/registry";
import type { Workbench } from "../services";
import {
  CONNECT_AGENT,
  FORGET_AGENT,
  GRANT_AGENT,
  WITHDRAW_AGENT_GRANT,
} from "./ids";
import { grantState, scopeLine, unreadableLine, when } from "./words";

const NEW_GRANT = "grant";

function clientItem({ id, label, made, grants }: McpClient): QuickPickItem {
  return {
    id,
    label,
    icon: Bot,
    description: `made ${when(made)} · ${String(grants.length)} ${grants.length === 1 ? "context" : "contexts"}`,
  };
}

function grantItem(grant: McpGrant): QuickPickItem {
  const state = grantState(grant.holds);
  return {
    id: grant.context,
    label: grant.context,
    icon: ShieldCheck,
    description: `${scopeLine(grant.namespaces, grant.logs)} · ${grant.used === null ? "never used" : `used ${when(grant.used)}`}`,
    ...(state && { state: { tone: "warn", label: state } }),
  };
}

export async function pickAgents(workbench: Workbench): Promise<void> {
  const { agents, quickAccess, commands, keys } = workbench;
  const run = (command: string, args: unknown) =>
    commands.execute(command, keys.lookup(null), args);
  if (agents.unreadable) {
    await quickAccess.pick("Agents", [
      {
        id: "unreadable",
        label: unreadableLine(agents.unreadable.message),
        iconTone: "warn",
        disabled: true,
      },
    ]);
    return;
  }
  const clientPick = await quickAccess.pick("Agents", [
    ...agents.clients.map(clientItem),
    { id: CONNECT_AGENT, label: "Connect an Agent…", icon: Plug },
  ]);
  if (!clientPick) return;
  if (clientPick.id === CONNECT_AGENT) {
    await run(CONNECT_AGENT, undefined);
    return;
  }
  const client = agents.clients.find(({ id }) => id === clientPick.id);
  if (!client) return;
  const grantPick = await quickAccess.pick(client.label, [
    ...client.grants.map(grantItem),
    { id: NEW_GRANT, label: "Grant…", icon: ShieldCheck },
    { id: FORGET_AGENT, label: "Forget", icon: Trash2 },
  ]);
  if (!grantPick) return;
  if (grantPick.id === NEW_GRANT) {
    await run(GRANT_AGENT, { client: client.id });
  } else if (grantPick.id === FORGET_AGENT) {
    await run(FORGET_AGENT, { client: client.id });
  } else {
    const context = grantPick.id;
    const action = await quickAccess.pick(`${client.label} on ${context}`, [
      { id: GRANT_AGENT, label: "Grant…", icon: ShieldCheck },
      { id: WITHDRAW_AGENT_GRANT, label: "Withdraw", icon: Trash2 },
    ]);
    if (action) await run(action.id, { client: client.id, context });
  }
}
