import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  ACCESS,
  context,
  createFake,
  plan,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { testWorkbench } from "../fake";
import { confirmAsking, inWorkbench } from "../testing";
import { UNLOCK_CONTEXT } from "../spaces/modeCommands";
import { UnlockBanner } from "./UnlockBanner";

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const QUARTER_HOUR = 15 * 60_000;

async function mounted(fake: FakeBackend) {
  fake.contexts(context("dev"));
  const workbench = await testWorkbench(fake);
  render(<UnlockBanner />, { wrapper: inWorkbench(workbench) });
  await act(() => Promise.resolve());
  return workbench;
}

const unlock = (fake: FakeBackend) => {
  act(() => {
    fake.contexts(
      context("prod-eu", { access: unlocked(Date.now() + QUARTER_HOUR) }),
    );
  });
};

test("it shows only while the context is unlocked, counts down and goes when the catalog says it is locked again", async () => {
  const fake = createFake();
  fake.action(plan({ question: "Unlock prod-eu?", confirm: "Unlock" }));
  const workbench = await mounted(fake);
  const { commands, keys } = workbench;
  expect(screen.queryByText(/is unlocked/)).toBeNull();

  const asked = commands.execute(UNLOCK_CONTEXT, keys.lookup(null));
  await confirmAsking(workbench);
  await act(() => asked);
  expect(fake.requests("command_plan")).toEqual([
    { action: "unlock", context: "prod-eu" },
  ]);
  expect(fake.requests("command_execute")).toEqual([{ plan: 1, typed: null }]);
  unlock(fake);
  expect(screen.getByText("prod-eu is unlocked.")).toBeTruthy();
  expect(screen.getByText("15:00")).toBeTruthy();

  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(screen.getByText("14:00")).toBeTruthy();

  act(() => {
    fake.contexts(context("prod-eu", { access: ACCESS.production }));
  });
  expect(screen.queryByText(/is unlocked/)).toBeNull();
});

test("it belongs to the active space, and a new unlock starts its count again", async () => {
  const fake = createFake();
  const { spaces } = await mounted(fake);
  unlock(fake);
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(screen.getByText("14:00")).toBeTruthy();

  act(() => {
    spaces.select("dev");
  });
  expect(screen.queryByText(/is unlocked/)).toBeNull();
  act(() => {
    spaces.select("prod-eu");
  });
  expect(screen.getByText("14:00")).toBeTruthy();

  unlock(fake);
  expect(screen.getByText("15:00")).toBeTruthy();
});

test("Lock now asks Rust to relock the context, and the banner goes when the catalog says it is", async () => {
  const fake = createFake();
  fake.reply("context_relock", () => {
    fake.contexts(context("prod-eu", { access: ACCESS.production }));
    return null;
  });
  await mounted(fake);
  unlock(fake);
  fireEvent.click(screen.getByRole("button", { name: "Lock now" }));
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(fake.requests("context_relock")).toEqual(["prod-eu"]);
  expect(screen.queryByText(/is unlocked/)).toBeNull();
});

test("it leads with the tile of the space it speaks about", async () => {
  const fake = createFake();
  await mounted(fake);
  unlock(fake);
  expect(
    screen.getByText("prod-eu is unlocked.").closest("[data-tone]")
      ?.textContent,
  ).toMatch(/^PEprod-eu is unlocked\./);
});
