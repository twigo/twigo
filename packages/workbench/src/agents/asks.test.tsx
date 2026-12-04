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
import { notify, Toaster } from "@twigo/ui";
import { StatusBar } from "../parts/StatusBar";
import { inWorkbench } from "../testing";
import { client, grant, withAgents } from "./fake";
import { ASK_LASTS_MS } from "./service";
import type { AgentVariants } from "./variants";
import { when } from "./words";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const STATUS: AgentVariants = { place: "page", notice: "status" };
const TOAST: AgentVariants = { place: "page", notice: "toast" };

const CLAUDE = client("a1", "Claude Code");
const CURSOR = client("b2", "Cursor");

async function shown(variants: AgentVariants) {
  const mounted = await withAgents([CLAUDE, CURSOR], createFake(), variants);
  render(
    <>
      <StatusBar />
      <Toaster />
    </>,
    { wrapper: inWorkbench(mounted.workbench) },
  );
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

function toastOf(text: HTMLElement) {
  const body = text.closest<HTMLElement>("[role=status]");
  if (!body) throw new Error("the text is in no toast");
  return within(body);
}

const entry = (name: string | RegExp) => screen.queryByRole("button", { name });

test("an ask is an entry at the status bar's right in the quiet role, its tooltip says when, and no ask is none", async () => {
  const { fake } = await shown(STATUS);
  expect(entry(/asks/)).toBeNull();
  ask(fake, {});
  const button = screen.getByRole("button", {
    name: "Claude Code asks for prod-eu",
  });
  expect(button.title).toBe(
    `Claude Code asked for prod-eu at ${when(Date.UTC(2026, 11, 4, 14, 32))}`,
  );
  expect(button.className).toContain("text-quiet");
  const bar = screen.getByRole("contentinfo");
  expect(bar.lastElementChild?.contains(button)).toBe(true);
});

test("a click on the entry of one ask opens the sheet for it", async () => {
  const { fake, workbench } = await shown(STATUS);
  ask(fake, {});
  fireEvent.click(
    screen.getByRole("button", { name: "Claude Code asks for prod-eu" }),
  );
  expect(workbench.agents.sheet).toMatchObject({
    client: "a1",
    context: "prod-eu",
  });
  screen.getByRole("dialog", { name: "Let Claude Code read prod-eu?" });
});

test("one client asking for two contexts says so, and two agents say how many ask", async () => {
  const { fake } = await shown(STATUS);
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
  const { fake, workbench } = await shown(STATUS);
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

test("Not now in the menu takes that ask away and leaves the other as the entry", async () => {
  const { fake, workbench } = await shown(STATUS);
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
  expect(workbench.agents.menuOpen).toBe(false);
  screen.getByRole("button", { name: "Claude Code asks for prod-eu" });
});

test("the entry stays until the ask is granted, and goes then", async () => {
  const { fake, workbench } = await shown(STATUS);
  ask(fake, {});
  expect(entry("Claude Code asks for prod-eu")).not.toBeNull();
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
  const { fake } = await shown(STATUS);
  ask(fake, {});
  act(() => {
    vi.advanceTimersByTime(ASK_LASTS_MS - 1000);
  });
  ask(fake, {});
  act(() => {
    vi.advanceTimersByTime(ASK_LASTS_MS - 1000);
  });
  expect(entry("Claude Code asks for prod-eu")).not.toBeNull();
  act(() => {
    vi.advanceTimersByTime(1000);
  });
  expect(entry(/asks/)).toBeNull();
});

test("the toast variant has no entry, and the ask is a toast with Grant… and Not now", async () => {
  const { fake, workbench } = await shown(TOAST);
  ask(fake, {});
  expect(entry(/asks for/)).toBeNull();
  const toast = await screen.findByText("Claude Code asks to read prod-eu");
  fireEvent.click(toastOf(toast).getByRole("button", { name: "Grant…" }));
  expect(workbench.agents.sheet).toMatchObject({
    client: "a1",
    context: "prod-eu",
  });
  expect(workbench.agents.asks).toHaveLength(1);
});

test("a repeat of an ask whose toast shows raises no toast, and each other ask raises its own", async () => {
  const { fake } = await shown(TOAST);
  const raise = vi.spyOn(notify, "choice");
  ask(fake, {});
  await screen.findByText("Claude Code asks to read prod-eu");
  ask(fake, { at: Date.UTC(2026, 11, 4, 14, 33) });
  expect(raise).toHaveBeenCalledTimes(1);
  ask(fake, CURSOR_ASK);
  await screen.findByText("Cursor asks to read dev");
  expect(raise).toHaveBeenCalledTimes(2);
  expect(screen.getAllByRole("status")).toHaveLength(2);
});

test("Not now takes the toast and the ask away, and a granted ask takes its toast", async () => {
  const { fake, workbench } = await shown(TOAST);
  ask(fake, {});
  ask(fake, CURSOR_ASK);
  const toast = await screen.findByText("Cursor asks to read dev");
  fireEvent.click(toastOf(toast).getByRole("button", { name: "Not now" }));
  await vi.waitFor(() => {
    expect(screen.queryByText("Cursor asks to read dev")).toBeNull();
  });
  expect(workbench.agents.asks.map(({ label }) => label)).toEqual([
    "Claude Code",
  ]);
  fake.reply("mcp_clients", [
    client("a1", "Claude Code", { grants: [grant("prod-eu")] }),
    CURSOR,
  ]);
  await act(async () => {
    fake.stream("agents_watch").push({ event: "changed" });
    await Promise.resolve();
  });
  await vi.waitFor(() => {
    expect(screen.queryByText("Claude Code asks to read prod-eu")).toBeNull();
  });
});

test("the status variant shows no toast", async () => {
  const { fake } = await shown(STATUS);
  ask(fake, {});
  expect(screen.queryByText("Claude Code asks to read prod-eu")).toBeNull();
});
