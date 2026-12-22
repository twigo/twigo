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
import { TitleBarEnd } from "../parts/TitleBarEnd";
import { inWorkbench } from "../testing";
import { client, withAgents } from "./fake";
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
  render(<TitleBarEnd folds={0} />, {
    wrapper: inWorkbench(mounted.workbench),
  });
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
      at: Date.now(),
      ...over,
    });
  });
}

const CURSOR_ASK = { client: "b2", label: "Cursor", context: "dev" };

const entry = (name: string | RegExp) => screen.queryByRole("button", { name });

const PROD_EU = "Claude Code asks for prod-eu";

const told = (button: HTMLElement) => {
  fireEvent.focus(button);
  const said = screen.getByRole("tooltip").textContent;
  fireEvent.blur(button);
  return said;
};

test("the title bar says an ask in its own words, its tooltip when, and says nothing while nobody asks", async () => {
  const { fake } = await shown();
  expect(entry(/asks/)).toBeNull();
  const at = Date.now() - 60_000;
  ask(fake, { at });
  const button = screen.getByRole("button", { name: PROD_EU });
  expect(button.textContent).toBe("Claude Code asks for prod-eu");
  expect(told(button)).toBe(
    `Claude Code asks for prod-eu: asked at ${when(at)}`,
  );
});

test("a click on one ask opens the menu of it, and Grant… there opens the sheet", async () => {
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

test("Not now in the menu of one ask takes the ask, its words and the menu away", async () => {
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
  expect(workbench.waits.open).toBe(false);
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
    name: "Claude Code asks for 2 contexts",
  });
  expect(told(several)).toContain("Claude Code asked for staging at");
  ask(fake, CURSOR_ASK);
  screen.getByRole("button", { name: "2 agents ask" });
});

test("with several asks the click opens a menu of them, each to grant or not now", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  ask(fake, { ...CURSOR_ASK, at: Date.now() - 60_000 });
  fireEvent.click(screen.getByRole("button", { name: "2 agents ask" }));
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
  fireEvent.click(screen.getByRole("button", { name: "2 agents ask" }));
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
  expect(workbench.waits.open).toBe(true);
  expect(
    within(screen.getByRole("list", { name: "Asks" }))
      .getAllByRole("listitem")
      .map((row) => row.textContent),
  ).toEqual([expect.stringContaining("Claude Code asks for prod-eu")]);
  screen.getByRole("button", { name: PROD_EU });
});

test("an ask is said until the core ends it, as a grant does", async () => {
  const { fake, workbench } = await shown();
  ask(fake, {});
  expect(entry(PROD_EU)).not.toBeNull();
  act(() => {
    fake.stream("agents_watch").push({
      event: "dismissed",
      client: "a1",
      context: "prod-eu",
    });
  });
  expect(workbench.agents.asks).toEqual([]);
  expect(entry(/asks/)).toBeNull();
});

test("an ask is said for ten minutes, and a repeat starts them again", async () => {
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
