import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { createFake, wire, type FakeBackend } from "@twigo/protocol/testing";
import type { ShellEnvironment } from "@twigo/protocol";
import { testWorkbench } from "../fake";
import { carriesCode, inWorkbench } from "../testing";
import { useShellEnvironmentEntries } from "./shellEnvironment";
import { SHOW_SHELL_ENVIRONMENT } from "./shellEnvironmentIds";
import { StatusEntries } from "./StatusBar";

afterEach(cleanup);

const TIMED_OUT: ShellEnvironment = {
  state: "failed",
  shell: "/bin/zsh",
  reason: wire("environment.unresolved", "did not answer in 10 s"),
  output: "Loading nvm…\n",
};

async function show(fake: FakeBackend) {
  const workbench = await testWorkbench(fake);
  await act(() => workbench.shellEnvironment.watch());
  render(<StatusEntries useEntries={useShellEnvironmentEntries} />, {
    wrapper: inWorkbench(workbench),
  });
  return workbench;
}

function timingOut(): FakeBackend {
  const fake = createFake();
  fake.reply("shell_environment_watch", TIMED_OUT);
  fake.reply("shell_environment_retry", () => {
    fake.stream("shell_environment_watch").push({ state: "resolving" });
    return null;
  });
  return fake;
}

test("a resolved environment shows nothing and offers no commands", async () => {
  const workbench = await show(createFake());
  expect(document.body.textContent).toBe("");
  expect(
    workbench.commands.enabled(
      SHOW_SHELL_ENVIRONMENT,
      workbench.keys.lookup(null),
    ),
  ).toBe(false);
});

test("a timed-out environment explains itself, shows the shell's output and retries", async () => {
  const fake = timingOut();
  await show(fake);
  fireEvent.click(
    screen.getByRole("button", { name: "Shell environment not loaded" }),
  );
  expect(document.body.textContent).toContain(
    "/bin/zsh did not answer in 10 s",
  );
  expect(carriesCode(document.body, "environment.unresolved")).toBe(true);
  expect(screen.queryByText("Loading nvm…")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show details" }));
  expect(screen.getByText("Loading nvm…")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect((await screen.findByRole("status")).textContent).toBe(
    "Loading shell environment…",
  );
  expect(fake.requests("shell_environment_retry")).toEqual([null]);
  act(() => {
    fake.stream("shell_environment_watch").push(TIMED_OUT);
  });
  expect(
    screen.getByRole("button", { name: "Shell environment not loaded" }),
  ).toBeTruthy();
});

test("the command opens the same details", async () => {
  const workbench = await show(timingOut());
  await act(() =>
    workbench.commands.execute(
      SHOW_SHELL_ENVIRONMENT,
      workbench.keys.lookup(null),
    ),
  );
  expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
});
