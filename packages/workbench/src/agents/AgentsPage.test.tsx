import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { inWorkbench } from "../testing";
import { AgentsPage } from "./AgentsPage";
import { client, grant, withAgents } from "./fake";
import { OPEN_AGENTS } from "./ids";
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
const CODEX = client("c3", "Codex", {
  grants: [grant("dev"), grant("qa", { namespaces: { only: ["web"] } })],
});

async function shown(
  clients = [CLAUDE, CURSOR],
  fake: FakeBackend = createFake(),
) {
  const mounted = await withAgents(clients, fake);
  render(<AgentsPage uri="twigo:///agents" />, {
    wrapper: inWorkbench(mounted.workbench),
  });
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
  expect(workbench.editors.resolve("twigo:///agents")?.kind).toBe("agents");
  await workbench.commands.execute(OPEN_AGENTS, workbench.keys.lookup(null));
  expect(open).toHaveBeenCalledWith("twigo:///agents");
  expect(workbench.commands.get(OPEN_AGENTS)?.title).toBe("Agents");
});

const headers = (table: HTMLElement) =>
  within(table)
    .getAllByRole("columnheader")
    .map((header) => header.textContent);

const EVERY_COLUMN = [
  "Context",
  "Namespaces",
  "Logs",
  "Last used",
  "State",
  "Actions",
];

test("every card draws the same columns in the same template, whatever its grants hold", async () => {
  await shown([CLAUDE, CODEX]);
  const [first, second] = screen.getAllByRole("table");
  if (!first || !second) throw new Error("a table for each client with grants");
  expect(headers(first)).toEqual(EVERY_COLUMN);
  expect(headers(second)).toEqual(EVERY_COLUMN);
  const template = first.style.getPropertyValue("--columns");
  expect(template).not.toBe("");
  expect(second.style.getPropertyValue("--columns")).toBe(template);
  for (const table of [first, second]) {
    for (const row of within(table).getAllByRole("row")) {
      expect(row.children).toHaveLength(EVERY_COLUMN.length);
    }
  }
});

describe("as the page narrows", () => {
  const layout = withScreenSize(1000);
  const cards = () => {
    const wrapper =
      screen.getAllByRole("table")[0]?.parentElement?.parentElement
        ?.parentElement;
    if (!wrapper) throw new Error("the cards' wrapper");
    return wrapper;
  };
  const columns = () => screen.getAllByRole("table").map(headers);

  test("each card loses the same columns, the last used first, and they come back as it widens", async () => {
    await shown([CLAUDE, CODEX]);
    expect(columns()).toEqual([EVERY_COLUMN, EVERY_COLUMN]);
    const steps: [number, string[]][] = [
      [700, ["Context", "Namespaces", "Logs", "State", "Actions"]],
      [640, ["Context", "Namespaces", "State", "Actions"]],
      [500, ["Context", "Namespaces", "Actions"]],
      [360, ["Context", "Actions"]],
      [200, ["Context", "Actions"]],
    ];
    for (const [width, kept] of steps) {
      layout.resize(cards(), width);
      expect(columns()).toEqual([kept, kept]);
    }
    layout.resize(cards(), 500);
    expect(columns()).toEqual([
      ["Context", "Namespaces", "Actions"],
      ["Context", "Namespaces", "Actions"],
    ]);
    layout.resize(cards(), 1000);
    expect(columns()).toEqual([EVERY_COLUMN, EVERY_COLUMN]);
  });

  test("a row draws a cell for each column its card shows, and the grants keep their words", async () => {
    await shown([CLAUDE]);
    layout.resize(cards(), 500);
    const prod = within(row("prod-eu"));
    expect(prod.getByText("default, payments")).toBeTruthy();
    expect(prod.queryByText("Yes")).toBeNull();
    expect(prod.queryByText("Holds")).toBeNull();
    expect(
      prod.getByRole("toolbar", { name: "Claude Code on prod-eu" }),
    ).toBeTruthy();
  });
});
