import { act, cleanup } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { createFake } from "@twigo/protocol/testing";
import type { Workbench } from "../services";
import { client, grant, withAgents } from "./fake";
import { OPEN_AGENTS } from "./ids";
import type { AgentVariants } from "./variants";

afterEach(cleanup);

const QUICK: AgentVariants = { place: "quick", notice: "status" };

const CLAUDE = client("a1", "Claude Code", {
  grants: [
    grant("prod-eu", { namespaces: { only: ["payments"] }, logs: true }),
    grant("staging", { holds: "gone" }),
  ],
});
const CURSOR = client("b2", "Cursor");

async function opened(variants = QUICK) {
  const mounted = await withAgents([CLAUDE, CURSOR], createFake(), variants);
  const { workbench } = mounted;
  const done = workbench.commands.execute(
    OPEN_AGENTS,
    workbench.keys.lookup(null),
  );
  return { ...mounted, done };
}

const items = (workbench: Workbench) =>
  workbench.quickAccess.session?.pick?.items ?? [];

async function choose(workbench: Workbench, label: string) {
  const item = await vi.waitFor(() => {
    const found = items(workbench).find(
      (candidate) => candidate.label === label,
    );
    if (!found) throw new Error(`no pick offers ${label}`);
    return found;
  });
  await act(() => workbench.quickAccess.accept(item));
}

test("without a page the palette says Agents… and lists the clients, then Connect an Agent…", async () => {
  const { workbench, done } = await opened();
  expect(workbench.commands.get(OPEN_AGENTS)?.title).toBe("Agents…");
  expect(workbench.editors.resolve("twigo:///agents")).toBeUndefined();
  await vi.waitFor(() => {
    expect(items(workbench).map(({ label }) => label)).toEqual([
      "Claude Code",
      "Cursor",
      "Connect an Agent…",
    ]);
  });
  act(() => {
    workbench.quickAccess.hide();
  });
  await done;
});

test("a client's grants are rows with their scope, use and state, beside Grant… and Forget", async () => {
  const { workbench, done } = await opened();
  await choose(workbench, "Claude Code");
  await vi.waitFor(() => {
    expect(items(workbench).map(({ label }) => label)).toEqual([
      "prod-eu",
      "staging",
      "Grant…",
      "Forget",
    ]);
  });
  const [prod, staging] = items(workbench);
  expect(prod?.description).toContain(
    "the namespace payments, with the pods' logs",
  );
  expect(prod?.description).toContain("never used");
  expect(prod?.state).toBeUndefined();
  expect(staging?.state?.label).toBe("The context is gone");
  act(() => {
    workbench.quickAccess.hide();
  });
  await done;
});

test("a grant's row offers Grant… and Withdraw, and Withdraw sends the client and the context", async () => {
  const { workbench, fake, done } = await opened();
  fake.reply("mcp_grant_withdraw", null);
  await choose(workbench, "Claude Code");
  await choose(workbench, "staging");
  await vi.waitFor(() => {
    expect(items(workbench).map(({ label }) => label)).toEqual([
      "Grant…",
      "Withdraw",
    ]);
  });
  await choose(workbench, "Withdraw");
  await act(() => done);
  expect(fake.requests("mcp_grant_withdraw")).toEqual([
    { client: "a1", context: "staging" },
  ]);
});

test("Forget on a client sends its id", async () => {
  const { workbench, fake, done } = await opened();
  fake.reply("mcp_client_forget", null);
  await choose(workbench, "Cursor");
  await choose(workbench, "Forget");
  await act(() => done);
  expect(fake.requests("mcp_client_forget")).toEqual(["b2"]);
});

test("Grant… on a client asks for the context, and the sheet opens for it", async () => {
  const { workbench, done } = await opened();
  await choose(workbench, "Cursor");
  await choose(workbench, "Grant…");
  await choose(workbench, "dev");
  await act(() => done);
  expect(workbench.agents.sheet).toMatchObject({
    client: "b2",
    context: "dev",
  });
});

test("Connect an Agent… in the list opens the connect dialog", async () => {
  const { workbench, done } = await opened();
  await choose(workbench, "Connect an Agent…");
  await act(() => done);
  expect(workbench.agents.connecting).toBeDefined();
});

test("grants that cannot be read are one row that cannot be chosen, with the problem's words", async () => {
  const { workbench, fake } = await withAgents([CLAUDE], createFake(), QUICK);
  fake.refuse(
    "mcp_clients",
    "grants.unreadable",
    "grants.json cannot be read.",
  );
  await act(() => workbench.agents.refresh());
  const done = workbench.commands.execute(
    OPEN_AGENTS,
    workbench.keys.lookup(null),
  );
  await vi.waitFor(() => {
    expect(items(workbench)).toHaveLength(1);
  });
  const [row] = items(workbench);
  expect(row?.disabled).toBe(true);
  expect(row?.label).toBe(
    "grants.json cannot be read. Every change is refused until Twigo starts again with a file it can read.",
  );
  act(() => {
    workbench.quickAccess.hide();
  });
  await done;
});
