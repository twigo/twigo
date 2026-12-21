import { act, cleanup } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import {
  createFake,
  plan,
  REPORT,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { ResponseOf } from "@twigo/protocol";
import { notify } from "@twigo/ui";
import { testWorkbench } from "../fake";
import { toastWords } from "../testing";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const SET_ASIDE = wire(
  "state.set-aside",
  "Twigo could not read its saved state, so it started without it: the clusters you opened and your forwards are gone",
);

const AUDIT_OFF = wire(
  "audit.off",
  "The audit log could not be opened, so Twigo records none of what it sends to a cluster",
);

const PROTECTION_UNREADABLE = wire(
  "protection.unreadable",
  "Twigo could not read protection.json, which holds the modes and types you set, so every context an admin's policy file sets no mode for is read-only until you start over, which moves that file aside, or restore it and restart Twigo",
);

function listing(...problems: ResponseOf<"problems_watch">): FakeBackend {
  const fake = createFake();
  fake.reply("problems_watch", problems);
  return fake;
}

test("each problem raises one warning, in Rust's words, keyed by its code, with Reveal Log File and Report…", async () => {
  const warning = vi.spyOn(notify, "warning");
  const workbench = await testWorkbench(listing(SET_ASIDE, AUDIT_OFF));
  await act(() => workbench.problems.watch());
  expect(warning).toHaveBeenCalledTimes(2);
  const [message, options] = warning.mock.calls[0] ?? [];
  expect(toastWords(message)).toContain("could not read its saved state");
  expect(options?.key).toBe("problem:state.set-aside");
  expect(warning.mock.calls[1]?.[1]?.key).toBe("problem:audit.off");
  for (const [, offered] of warning.mock.calls) {
    expect(offered?.action?.label).toBe("Reveal Log File");
    expect(offered?.more?.map(({ label }) => label)).toEqual(["Report…"]);
  }
});

test("the problem of a protection file that cannot be read offers Start Over…, which plans one, with Reveal Log File and Report… under more", async () => {
  const warning = vi.spyOn(notify, "warning");
  const fake = listing(PROTECTION_UNREADABLE);
  fake.action(plan({ question: "Start over?", confirm: "Start over" }));
  const workbench = await testWorkbench(fake);
  await act(() => workbench.problems.watch());
  expect(warning).toHaveBeenCalledTimes(1);
  const options = warning.mock.calls[0]?.[1];
  expect(options?.key).toBe("problem:protection.unreadable");
  expect(options?.action?.label).toBe("Start Over…");
  expect(options?.more?.map(({ label }) => label)).toEqual([
    "Reveal Log File",
    "Report…",
  ]);
  await act(async () => {
    options?.action?.run();
    await Promise.resolve();
  });
  expect(fake.requests("command_plan")).toEqual([{ action: "startOver" }]);
});

test("the problems of a settings or keybindings file that cannot be read offer to open it, in the editor, with Reveal Log File and Report… under more", async () => {
  const warning = vi.spyOn(notify, "warning");
  const fake = listing(
    wire("settings.unreadable", "settings.json does not parse here."),
    wire("settings.invalid", "settings.json has 1 problem."),
    wire("keybindings.unreadable", "keybindings.json does not parse here."),
    wire("keybindings.invalid", "keybindings.json has 1 problem."),
  );
  const workbench = await testWorkbench(fake);
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  await act(() => workbench.problems.watch());
  const labels = warning.mock.calls.map(
    ([, options]) => options?.action?.label,
  );
  expect(labels).toEqual([
    "Open Settings (JSON)",
    "Open Settings (JSON)",
    "Open Keyboard Shortcuts (JSON)",
    "Open Keyboard Shortcuts (JSON)",
  ]);
  for (const [, options] of warning.mock.calls) {
    expect(options?.more?.map(({ label }) => label)).toEqual([
      "Reveal Log File",
      "Report…",
    ]);
  }
  await act(async () => {
    warning.mock.calls[0]?.[1]?.action?.run();
    warning.mock.calls[3]?.[1]?.action?.run();
    await Promise.resolve();
  });
  expect(open.mock.calls).toEqual([
    ["twigo:///settings"],
    ["twigo:///keybindings"],
  ]);
});

test("Report… opens the report and Reveal Log File shows the file", async () => {
  const warning = vi.spyOn(notify, "warning");
  const fake = listing(SET_ASIDE, AUDIT_OFF);
  fake.reply("log_reveal", null);
  fake.reply("report_problem", REPORT);
  const workbench = await testWorkbench(fake);
  await act(() => workbench.problems.watch());
  const options = warning.mock.calls[0]?.[1];
  await act(async () => {
    options?.action?.run();
    options?.more?.[0]?.run();
    await Promise.resolve();
  });
  expect(fake.requests("log_reveal")).toEqual([null]);
  expect(fake.requests("report_problem")).toEqual([null]);
});

test("a problem that Rust clears takes its notice away, and raises it again when it returns", async () => {
  const fake = listing(SET_ASIDE, AUDIT_OFF);
  const warning = vi.spyOn(notify, "warning");
  const dismiss = vi.spyOn(notify, "dismiss");
  const workbench = await testWorkbench(fake);
  await act(() => workbench.problems.watch());
  expect(warning).toHaveBeenCalledTimes(2);

  act(() => {
    fake.stream("problems_watch").push([AUDIT_OFF]);
  });
  expect(dismiss.mock.calls).toEqual([["problem:state.set-aside"]]);

  act(() => {
    fake.stream("problems_watch").push([AUDIT_OFF, SET_ASIDE]);
  });
  expect(warning).toHaveBeenCalledTimes(3);
  expect(warning.mock.calls[2]?.[1]?.key).toBe("problem:state.set-aside");
});

test("a start with no problem raises none", async () => {
  const warning = vi.spyOn(notify, "warning");
  const workbench = await testWorkbench();
  await act(() => workbench.problems.watch());
  expect(warning).not.toHaveBeenCalled();
});
