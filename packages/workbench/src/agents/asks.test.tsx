import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { FakeBackend } from "@twigo/protocol/testing";
import { StatusBar } from "../parts/StatusBar";
import { inWorkbench } from "../testing";
import { client, grant, withAgents } from "./fake";
import { ASK_LASTS_MS } from "./service";
import { when } from "./words";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const CLAUDE = client("a1", "Claude Code");
const CURSOR = client("b2", "Cursor");

async function shown() {
  const mounted = await withAgents([CLAUDE, CURSOR]);
  render(<StatusBar />, { wrapper: inWorkbench(mounted.workbench) });
  return mounted;
}

function ask(
  fake: FakeBackend,
  over: Partial<{ client: string; label: string; context: string; at: number }>,
) {
  act(() => {
    fake.stream("agents_watch").push({
      event: "asked",
      client: "a1",
      label: "Claude Code",
      context: "prod-eu",
      at: Date.UTC(2026, 11, 4, 14, 32),
      ...over,
    });
  });
}

const CURSOR_ASK = { client: "b2", label: "Cursor", context: "dev" };

const entry = (name: RegExp) => screen.queryByRole("button", { name });

const PROD_EU = /^Claude Code asks for prod-eu/;

test("an ask is an entry at the status bar's right in the quiet role, its tooltip says when, and no ask is none", async () => {
  const { fake } = await shown();
  expect(entry(/asks/)).toBeNull();
  ask(fake, {});
  const button = screen.getByRole("button", { name: PROD_EU });
  expect(button.title).toBe(
    `Claude Code asks for prod-eu: asked at ${when(Date.UTC(2026, 11, 4, 14, 32))}`,
  );
  expect(button.className).toContain("text-quiet");
  const bar = screen.getByRole("contentinfo");
  expect(bar.lastElementChild?.contains(button)).toBe(true);
});

test("a click on the entry of one ask opens the menu of it, and Grant… there opens the sheet", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  fireEvent.click(screen.getByRole("button", { name: PROD_EU }));
  const menu = await screen.findByRole("list", { name: "Asks" });
  expect(workbench.agents.sheet).toBeUndefined();
  await act(async () => {
    fireEvent.click(
      within(
        within(menu).getByRole("toolbar", { name: "Claude Code for prod-eu" }),
      ).getByRole("button", { name: "Grant…" }),
    );
    await Promise.resolve();
  });
  expect(workbench.agents.sheet).toMatchObject({
    client: "a1",
    context: "prod-eu",
  });
  screen.getByRole("dialog", { name: "Let Claude Code read prod-eu?" });
});

test("Not now in the menu of one ask takes the ask and the entry away", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  fireEvent.click(screen.getByRole("button", { name: PROD_EU }));
  const menu = await screen.findByRole("list", { name: "Asks" });
  await act(async () => {
    fireEvent.click(
      within(
        within(menu).getByRole("toolbar", { name: "Claude Code for prod-eu" }),
      ).getByRole("button", { name: "Not now" }),
    );
    await Promise.resolve();
  });
  expect(workbench.agents.asks).toEqual([]);
  expect(workbench.agents.menuOpen).toBe(false);
  expect(entry(/asks/)).toBeNull();
  expect(fake.requests("mcp_ask_dismiss")).toEqual([
    { client: "a1", context: "prod-eu" },
  ]);
});

test("one client asking for two contexts says so, and two agents say how many ask", async () => {
  const { fake } = await shown();
  ask(fake, {});
  ask(fake, { context: "staging" });
  const several = screen.getByRole("button", {
    name: /^Claude Code asks for 2 contexts:/,
  });
  expect(several.textContent).toBe("Claude Code asks for 2 contexts");
  ask(fake, CURSOR_ASK);
  expect(
    screen.getByRole("button", { name: /^2 agents ask:/ }).textContent,
  ).toBe("2 agents ask");
});

test("with several asks the click opens a menu of them, each to grant or not now", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  ask(fake, { ...CURSOR_ASK, at: Date.UTC(2026, 11, 4, 14, 40) });
  const trigger = screen.getByRole("button", { name: /^2 agents ask:/ });
  expect(trigger.title).toContain("Claude Code asked for prod-eu at");
  expect(trigger.title).toContain("Cursor asked for dev at");
  fireEvent.click(trigger);
  const menu = await screen.findByRole("list", { name: "Asks" });
  const rows = within(menu).getAllByRole("listitem");
  expect(rows.map((row) => row.textContent)).toEqual([
    expect.stringContaining("Cursor asks for dev"),
    expect.stringContaining("Claude Code asks for prod-eu"),
  ]);
  await act(async () => {
    fireEvent.click(
      within(
        within(menu).getByRole("toolbar", { name: "Claude Code for prod-eu" }),
      ).getByRole("button", { name: "Grant…" }),
    );
    await Promise.resolve();
  });
  expect(workbench.agents.sheet).toMatchObject({
    client: "a1",
    context: "prod-eu",
  });
});

test("Not now in the menu takes that ask away and leaves the other in the open menu", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  ask(fake, CURSOR_ASK);
  fireEvent.click(screen.getByRole("button", { name: /^2 agents ask:/ }));
  const menu = await screen.findByRole("list", { name: "Asks" });
  await act(async () => {
    fireEvent.click(
      within(
        within(menu).getByRole("toolbar", { name: "Cursor for dev" }),
      ).getByRole("button", { name: "Not now" }),
    );
    await Promise.resolve();
  });
  expect(workbench.agents.asks.map(({ label }) => label)).toEqual([
    "Claude Code",
  ]);
  expect(workbench.agents.menuOpen).toBe(true);
  expect(
    within(screen.getByRole("list", { name: "Asks" }))
      .getAllByRole("listitem")
      .map((row) => row.textContent),
  ).toEqual([expect.stringContaining("Claude Code asks for prod-eu")]);
  screen.getByRole("button", { name: PROD_EU });
});

test("the entry stays until the ask is granted, and goes then", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  expect(entry(PROD_EU)).not.toBeNull();
  fake.reply("mcp_clients", [
    client("a1", "Claude Code", { grants: [grant("prod-eu")] }),
    CURSOR,
  ]);
  await act(async () => {
    fake.stream("agents_watch").push({ event: "changed" });
    await Promise.resolve();
  });
  expect(workbench.agents.asks).toEqual([]);
  expect(entry(/asks/)).toBeNull();
});

test("the entry goes ten minutes after the last ask, and a repeat starts the ten minutes again", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const { fake } = await shown();
  ask(fake, {});
  act(() => {
    vi.advanceTimersByTime(ASK_LASTS_MS - 1000);
  });
  ask(fake, {});
  act(() => {
    vi.advanceTimersByTime(ASK_LASTS_MS - 1000);
  });
  expect(entry(PROD_EU)).not.toBeNull();
  act(() => {
    vi.advanceTimersByTime(1000);
  });
  expect(entry(/asks/)).toBeNull();
});
