import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { inWorkbench } from "../testing";
import { AgentsPage } from "./AgentsPage";
import { client, grant, withAgents } from "./fake";
import { OPEN_AGENTS } from "./ids";
import type { AgentVariants } from "./variants";
import { when } from "./words";

afterEach(cleanup);

const CLAUDE = client("a1", "Claude Code", {
  made: Date.UTC(2026, 11, 1, 9, 30),
  grants: [
    grant("prod-eu", {
      namespaces: { only: ["default", "payments"] },
      logs: true,
      used: Date.UTC(2026, 11, 3, 14, 5),
    }),
    grant("staging", { holds: "moved" }),
    grant("dev", { holds: "gone" }),
  ],
});
const CURSOR = client("b2", "Cursor", { made: Date.UTC(2026, 10, 20, 8, 0) });

async function shown(
  clients = [CLAUDE, CURSOR],
  fake: FakeBackend = createFake(),
  variants?: AgentVariants,
) {
  const mounted = await withAgents(clients, fake, variants);
  render(<AgentsPage />, { wrapper: inWorkbench(mounted.workbench) });
  return mounted;
}

function press(name: string, within_: HTMLElement = document.body) {
  fireEvent.click(within(within_).getByRole("button", { name }));
}

const card = (label: string) => screen.getByRole("toolbar", { name: label });

const row = (context: string) =>
  within(screen.getByRole("table", { name: "Claude Code's grants" })).getByRole(
    "row",
    { name: new RegExp(`^${context}`) },
  );

test("each client shows its label, when it was made and its grants with their scope, logs, last use and state", async () => {
  await shown();
  expect(screen.getByRole("heading", { name: "Agents" })).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Claude Code" })).toBeTruthy();
  expect(screen.getByText(`Made ${when(CLAUDE.made)}`)).toBeTruthy();
  const prod = within(row("prod-eu"));
  expect(prod.getByText("default, payments")).toBeTruthy();
  expect(prod.getByText("Yes")).toBeTruthy();
  expect(prod.getByText(when(CLAUDE.grants[0]?.used ?? 0))).toBeTruthy();
  expect(prod.getByText("Holds")).toBeTruthy();
  const staging = within(row("staging"));
  expect(staging.getByText("Every namespace")).toBeTruthy();
  expect(staging.getByText("No")).toBeTruthy();
  expect(staging.getByText("Never")).toBeTruthy();
  expect(staging.getByText("The context moved")).toBeTruthy();
  expect(within(row("dev")).getByText("The context is gone")).toBeTruthy();
  expect(screen.getByText("Cursor reads nothing yet.")).toBeTruthy();
});

test("a client with no grants has no table, and no clients is an empty page that says how to start", async () => {
  await shown([CURSOR]);
  expect(screen.queryByRole("table")).toBeNull();
  cleanup();
  await shown([]);
  expect(screen.getByText("No agent is connected")).toBeTruthy();
  expect(
    screen.getByRole("button", { name: "Connect an Agent…" }),
  ).toBeTruthy();
});

test("Connect an Agent… at the top opens the connect dialog over the page", async () => {
  const { workbench } = await shown();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  await act(async () => {
    press("Connect an Agent…", screen.getByRole("toolbar", { name: "Agents" }));
    await Promise.resolve();
  });
  expect(workbench.agents.connecting).toBeDefined();
  expect(open).toHaveBeenCalledWith("twigo:///agents");
});

test("Withdraw on a grant sends that client and context, and the list follows the core's change", async () => {
  const { fake } = await shown();
  fake.reply("mcp_grant_withdraw", null);
  fake.reply("mcp_clients", [
    {
      ...CLAUDE,
      grants: CLAUDE.grants.filter(({ context }) => context !== "staging"),
    },
    CURSOR,
  ]);
  await act(async () => {
    press(
      "Withdraw",
      screen.getByRole("toolbar", { name: "Claude Code on staging" }),
    );
    await Promise.resolve();
  });
  expect(fake.requests("mcp_grant_withdraw")).toEqual([
    { client: "a1", context: "staging" },
  ]);
  await act(async () => {
    fake.stream("agents_watch").push({ event: "changed" });
    await Promise.resolve();
  });
  expect(
    screen.queryByRole("toolbar", { name: "Claude Code on staging" }),
  ).toBeNull();
  expect(
    screen.getByRole("toolbar", { name: "Claude Code on prod-eu" }),
  ).toBeTruthy();
});

test("Forget sends the client", async () => {
  const { fake } = await shown();
  fake.reply("mcp_client_forget", null);
  await act(async () => {
    press("Forget", card("Cursor"));
    await Promise.resolve();
  });
  expect(fake.requests("mcp_client_forget")).toEqual(["b2"]);
});

test("Grant… on a grant opens the sheet for that context, and on a client asks which context first", async () => {
  const { workbench, fake } = await shown();
  fake.reply("namespaces_list", ["default", "payments"]);
  await act(async () => {
    press(
      "Grant…",
      screen.getByRole("toolbar", { name: "Claude Code on prod-eu" }),
    );
    await Promise.resolve();
  });
  expect(workbench.agents.sheet).toMatchObject({
    client: "a1",
    context: "prod-eu",
  });
  act(() => {
    workbench.agents.closeSheet();
  });
  await act(async () => {
    press("Grant…", card("Cursor"));
    await Promise.resolve();
  });
  const pick = workbench.quickAccess.session?.pick;
  expect(pick?.items.map(({ label }) => label)).toEqual(
    expect.arrayContaining(["prod-eu", "staging", "dev"]),
  );
  await act(async () => {
    await workbench.quickAccess.accept(
      pick?.items.find(({ id }) => id === "dev") ?? { id: "dev", label: "dev" },
    );
  });
  expect(workbench.agents.sheet).toMatchObject({
    client: "b2",
    context: "dev",
  });
});

test("grants the core cannot read show its words and that every change is refused, in place of the clients", async () => {
  const { workbench, fake } = await shown([CLAUDE]);
  fake.refuse(
    "mcp_clients",
    "grants.unreadable",
    "grants.json cannot be read.",
  );
  await act(() => workbench.agents.refresh());
  expect(
    screen.getByText(
      "grants.json cannot be read. Every change is refused until Twigo starts again with a file it can read.",
    ),
  ).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Claude Code" })).toBeNull();
});

test("the palette's Agents opens twigo:///agents, which the editor service resolves to the page", async () => {
  const { workbench } = await shown();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  expect(workbench.editors.resolve("twigo:///agents")?.id).toBe(
    "workbench.agents",
  );
  await workbench.commands.execute(OPEN_AGENTS, workbench.keys.lookup(null));
  expect(open).toHaveBeenCalledWith("twigo:///agents");
  expect(workbench.commands.get(OPEN_AGENTS)?.title).toBe("Agents");
});
