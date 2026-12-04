import type { McpClient, McpGrant } from "@twigo/protocol";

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
