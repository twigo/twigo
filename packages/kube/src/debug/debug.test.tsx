import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ShellEnd, ShellEvent } from "@twigo/protocol";
import { ACCESS, context, createFake } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { WorkbenchView } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { tabsIn } from "@twigo/workbench/testing";
import { CRASHING, debugging, STEADY } from "../../test/debug";
import { CONFIRM } from "../../test/exec";
import { scrollback, withTerminalLayout } from "../../test/terminal";
import { bareTabPaths, settle } from "../../test/workbench";
import { PODS } from "../kinds";
import { debugUri } from "../uri";
import { createDebugTabs, registerDebug } from "./register";

withScreenSize(1400);
withTerminalLayout();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const POD = { space: "qa", namespace: "auth", pod: "api-0" };
const URI = debugUri(POD);
const DEFAULT_IMAGE = "busybox:1.37";

async function mounted(script: Parameters<typeof debugging>[1] = {}) {
  const fake = createFake();
  fake.contexts(
    context("qa", { access: ACCESS.development }),
    context("dev", { access: ACCESS.development }),
  );
  debugging(fake, script);
  const workbench = await testWorkbench(fake);
  const tabs = createDebugTabs(workbench);
  registerDebug(workbench, tabs, bareTabPaths(workbench));
  for (const space of ["qa", "dev"]) {
    await act(() => workbench.spaces.open(space));
  }
  act(() => {
    workbench.spaces.select("qa");
  });
  render(<WorkbenchView workbench={workbench} />);
  await settle();
  const open = async (more: Record<string, unknown> = {}) => {
    const { pod: name, ...rest } = POD;
    const run = workbench.commands.execute(
      "k8s.debug.open",
      workbench.keys.lookup(null),
      { ...rest, gvr: PODS, name, ...more },
    );
    await settle(10);
    await run;
  };
  const start = async () => {
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await settle(10);
  };
  const say = async (...events: ShellEvent[]) => {
    act(() => {
      for (const event of events) fake.stream("shell_open").push(event);
    });
    await settle(4);
  };
  const said = (uri = URI) => {
    const tab = tabs.get(uri);
    if (!tab) throw new Error(`no debug tab ${uri}`);
    return squeezed(scrollback(tab));
  };
  return { fake, workbench, tabs, open, start, say, said };
}

const squeezed = (words: string) => words.replace(/\s/g, "");
const image = () =>
  screen.getByRole<HTMLInputElement>("textbox", { name: "Image" });
const type = (value: string) => {
  fireEvent.change(image(), { target: { value } });
};
const terminal = () => document.querySelector(".xterm-helper-textarea");
const ended = (end: ShellEnd): ShellEvent => ({ state: "ended", end });
const PULLING: ShellEvent = { state: "starting", reason: null, message: null };
const RUNNING: ShellEvent = { state: "running" };

test("a pod's debug tab asks before anything is added: the container, the last image under the focus, and the container's own rights", async () => {
  const { fake, open } = await mounted({ containers: [STEADY, CRASHING] });
  await open();
  expect(tabsIn("panel")).toEqual([URI]);
  expect(fake.requests("debug_containers")).toEqual([POD]);
  expect(fake.requests("command_plan")).toEqual([]);
  screen.getByRole("button", { name: "Container: api" });
  expect(image().value).toBe(DEFAULT_IMAGE);
  expect(document.activeElement).toBe(image());
  screen.getByRole("button", { name: "Same as the container", pressed: true });
});

test("the form is what is added, and the shell takes the form's place and its focus", async () => {
  const { fake, open, say, said } = await mounted();
  await open();
  type(" registry.example.com/tools:1 ");
  fireEvent.click(screen.getByRole("button", { name: "Root" }));
  const form = image().closest("form");
  if (!form) throw new Error("no form");
  act(() => {
    image().focus();
  });
  fireEvent.submit(form);
  await settle(10);
  expect(fake.requests("command_plan")).toEqual([
    {
      action: "debug",
      target: { ...POD, container: "api" },
      image: "registry.example.com/tools:1",
      rights: "root",
    },
  ]);
  expect(screen.queryByRole("textbox", { name: "Image" })).toBeNull();
  await say(PULLING);
  screen.getByText("Pulling and starting registry.example.com/tools:1…");
  screen.getByText("Starting");
  await say(RUNNING);
  expect(screen.queryByText(/^Pulling and starting/)).toBeNull();
  screen.getByText("Running");
  expect(document.activeElement).toBe(terminal());
  expect(said()).toContain(
    squeezed(
      "The files of api are in /proc/1/root. This container ends when its tab closes.",
    ),
  );
});

test("a container that does not stay up is said to lend its variables and volumes and not its user, and the shell promises no files", async () => {
  const { open, start, say, said } = await mounted({
    containers: [STEADY, CRASHING],
    debug: { container: "debugger-x7k2p", files: null },
  });
  await open();
  screen.getByText(
    "The shell sees its processes, and its files where the rights allow.",
  );
  screen.getByText(
    "The container's own user and limits, usually enough to read its files.",
  );
  await open({ container: "worker" });
  expect(tabsIn("panel")).toEqual([URI]);
  screen.getByRole("button", { name: "Container: worker" });
  screen.getByText(
    "It does not stay up, so the shell gets its variables and volumes, not its files.",
  );
  screen.getByText(
    "The container's own limits. Its user is not known, so the image's own user runs.",
  );
  await start();
  await say(RUNNING);
  expect(said()).toContain(
    squeezed("This container ends when its tab closes."),
  );
  expect(said()).not.toContain(squeezed("The files of"));
});

test("a container that stays up and whose user is not known promises its files to Root alone, and the terminal names Root", async () => {
  const { open, start, say, said } = await mounted({
    containers: [{ ...STEADY, userKnown: false }],
  });
  await open();
  screen.getByText(
    "The container's own limits. Its user is not known, so the image's own user runs, which may not read its files.",
  );
  await start();
  await say(RUNNING);
  expect(said()).toContain(
    squeezed(
      "The files of api are in /proc/1/root. Where they are closed to this user, Root opens them.",
    ),
  );
});

test.each<[ShellEnd, string]>([
  [
    { reason: "noShell", message: "exec: sh: not found" },
    `${DEFAULT_IMAGE} has no shell.`,
  ],
  [
    {
      reason: "failed",
      error: {
        code: "debug.container-ended",
        kind: "unavailable",
        message: "The debug container ended before a shell opened",
      },
    },
    "The debug container ended before a shell opened",
  ],
])(
  "a start that opened no shell, %j, comes back to the form with the reason, and the next start clears it",
  async (end, title) => {
    const { open, start, say } = await mounted();
    await open();
    await start();
    await say(PULLING, ended(end));
    screen.getByText(title);
    expect(image().value).toBe(DEFAULT_IMAGE);
    expect(document.activeElement).toBe(image());

    await start();
    await say(PULLING);
    expect(screen.queryByText(title)).toBeNull();
  },
);

test("an image the node cannot pull is said in the kubelet's words while the cluster goes on trying, and Change… closes the session and asks again", async () => {
  const { fake, open, start, say } = await mounted();
  await open();
  type("registry.example.com/typo:1");
  await start();
  await say({
    state: "starting",
    reason: "ErrImagePull",
    message: "registry.example.com/typo:1: not found",
  });
  screen.getByText("The node could not pull registry.example.com/typo:1.");
  screen.getByText("registry.example.com/typo:1: not found");
  expect(fake.requests("shell_close")).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Change…" }));
  await settle(4);
  expect(fake.requests("shell_close")).toEqual([1]);
  expect(image().value).toBe("registry.example.com/typo:1");
  expect(document.activeElement).toBe(image());
});

test("a cluster's forms start with the image of its last debug container that ran, and no other cluster's do", async () => {
  const { workbench, open, start, say } = await mounted();
  await open();
  type("registry.example.com/typo:1");
  await start();
  await say(ended({ reason: "noShell", message: "no sh" }));
  await open({ name: "api-1" });
  expect(image().value).toBe(DEFAULT_IMAGE);

  type("registry.example.com/tools:1");
  await start();
  await say(RUNNING);
  await open({ name: "api-2" });
  expect(image().value).toBe("registry.example.com/tools:1");

  act(() => {
    workbench.spaces.select("dev");
  });
  await settle();
  await open({ space: "dev" });
  expect(image().value).toBe(DEFAULT_IMAGE);
});

test("a debug container whose shell ends with a killed process's code says when that happens, and Restart adds another as the first was", async () => {
  const { fake, open, start, say, said } = await mounted();
  await open();
  type("registry.example.com/tools:1");
  await start();
  await say(RUNNING, ended({ reason: "exited", code: 137 }));
  expect(said()).toContain(
    squeezed(
      "Session ended with exit code 137. It is the code of a killed process, as when the debug container ends with a container whose processes it shares, its pod is deleted or it runs out of memory.",
    ),
  );
  expect(screen.queryByRole("textbox", { name: "Image" })).toBeNull();
  fireEvent.click(
    screen.getByRole("button", { name: "Restart Debug Container" }),
  );
  await settle(10);
  const [first, second] = fake.requests("command_plan");
  expect(second).toEqual(first);
  expect(tabsIn("panel")).toEqual([URI]);
});

test("a pod that takes no debug container says why in place of the form, and Retry reads it again", async () => {
  const { fake, open } = await mounted();
  fake.refuse(
    "debug_containers",
    "debug.unsupported-pod",
    "Pod api-0 is static: only a file on its node changes what runs in it",
  );
  await open();
  screen.getByText(
    "Pod api-0 is static: only a file on its node changes what runs in it",
  );
  expect(screen.queryByRole("textbox", { name: "Image" })).toBeNull();
  debugging(fake);
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await settle(4);
  expect(image().value).toBe(DEFAULT_IMAGE);
});

test("a cancelled plan leaves the form as it was, and nothing starts", async () => {
  const { fake, open, start } = await mounted({ friction: CONFIRM });
  await open();
  type("registry.example.com/tools:1");
  await start();
  fireEvent.click(
    within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }),
  );
  await settle(4);
  expect(image().value).toBe("registry.example.com/tools:1");
  expect(fake.requests("command_execute")).toEqual([]);
  expect(fake.streams("shell_open")).toEqual([]);
});

test("a tab closed before its plan answered stays closed, and the session it was given is closed", async () => {
  const { fake, workbench, tabs, open } = await mounted();
  await open();
  const original = workbench.operations.run.bind(workbench.operations);
  let answer: () => void = () => undefined;
  const gate = new Promise<void>((resolve) => {
    answer = resolve;
  });
  vi.spyOn(workbench.operations, "run").mockImplementation(
    async (plan, options) => {
      await gate;
      return original(plan, options);
    },
  );
  fireEvent.click(screen.getByRole("button", { name: "Start" }));
  await settle(4);
  act(() => {
    workbench.editors.close(URI);
  });
  answer();
  await settle(10);
  expect(tabsIn("panel")).toEqual([]);
  expect(tabs.has(URI)).toBe(false);
  expect(fake.requests("shell_close")).toEqual([1]);
});

test("a pod's form is taken up again while nothing runs in it, and a debug container that runs leaves its tab to itself", async () => {
  const { fake, workbench, tabs, open, start, say } = await mounted();
  const second = debugUri({ ...POD, n: 2 });
  await open();
  await open();
  expect(tabsIn("panel")).toEqual([URI]);
  expect(tabs.state(URI)).toBeUndefined();
  await start();
  await say(RUNNING);
  expect(tabs.state(URI)).toBe("running");
  await open();
  expect(tabsIn("panel")).toEqual([URI, second]);
  act(() => {
    workbench.editors.close(URI);
  });
  await settle(4);
  expect(fake.requests("shell_close")).toEqual([1]);
});
