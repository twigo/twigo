import { act, render } from "@testing-library/react";
import type { Draft, DraftId, McpClient, McpGrant } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import { ConfirmHost } from "../operations/ConfirmHost";
import { inWorkbench } from "../testing";
import { AgentsHost } from "./AgentsHost";

export function grant(
  context: string,
  rest: Partial<Omit<McpGrant, "context">> = {},
): McpGrant {
  return {
    context,
    namespaces: "all",
    logs: false,
    used: null,
    holds: "holds",
    ...rest,
  };
}

export function client(
  id: string,
  label: string,
  rest: Partial<Omit<McpClient, "id" | "label">> = {},
): McpClient {
  return { id, label, made: 1_000, grants: [], ...rest };
}

export function draftId(n: number): DraftId {
  return n.toString(16).padStart(32, "0");
}

export function draft(n: number, rest: Partial<Omit<Draft, "id">> = {}): Draft {
  return {
    id: draftId(n),
    client: "a1",
    label: "Claude Code",
    context: "prod-eu",
    action: "update",
    gvr: { group: "apps", version: "v1", resource: "deployments" },
    namespace: "payments",
    name: "api",
    at: 1_000 * n,
    ...rest,
  };
}

export async function withAgents(
  clients: readonly McpClient[],
  fake: FakeBackend = createFake(),
) {
  threeSpaces(fake);
  fake.reply("mcp_clients", [...clients]);
  fake.reply("mcp_ask_dismiss", null);
  const workbench = await testWorkbench(fake);
  await act(() => workbench.agents.watch());
  render(
    <>
      <AgentsHost />
      <ConfirmHost />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  return { workbench, fake };
}
