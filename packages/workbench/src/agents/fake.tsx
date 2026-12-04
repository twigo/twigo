import { act, render } from "@testing-library/react";
import type { McpClient, McpGrant } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import { ConfirmHost } from "../operations/ConfirmHost";
import { inWorkbench } from "../testing";
import { AgentsHost } from "./AgentsHost";
import type { AgentVariants } from "./variants";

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

export async function withAgents(
  clients: readonly McpClient[],
  fake: FakeBackend = createFake(),
  variants?: AgentVariants,
) {
  threeSpaces(fake);
  fake.reply("mcp_clients", [...clients]);
  const workbench = await testWorkbench(fake, "mac", variants);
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
