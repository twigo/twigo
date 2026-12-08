import { act } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ContextAuth, PluginStatus } from "@twigo/protocol";
import { wire, type FakeBackend } from "@twigo/protocol/testing";
import {
  AWS,
  AZURE,
  cancelled,
  credentialed,
  DEVICE_CODE,
  exited,
  OIDC,
  ready,
  review,
  running,
  trusted,
  untrusted,
  using,
} from "./credentials.fake";
import { testWorkbench, threeSpaces } from "./fake";

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  vi.useRealTimers();
});

function digestOf(auth: ContextAuth): string {
  if (auth.state !== "untrusted")
    throw new Error(`not untrusted: ${auth.state}`);
  return auth.plugin.digest;
}

async function select(
  workbench: Awaited<ReturnType<typeof testWorkbench>>,
  space: string,
) {
  act(() => {
    workbench.spaces.select(space);
  });
  await vi.waitFor(() => {
    expect(workbench.credentials.context).toBe(space);
    expect(workbench.credentials.auth.state).not.toBe("none");
  });
}

async function started(fake: FakeBackend) {
  const workbench = await testWorkbench(fake);
  await act(() => workbench.credentials.start());
  await vi.waitFor(() => {
    expect(workbench.credentials.auth.state).not.toBe("none");
  });
  return workbench;
}

function scripted(overrides: Record<string, ContextAuth>) {
  const fake = threeSpaces();
  const auths = { ...trusted(), ...overrides };
  const push = credentialed(fake, auths);
  return { fake, auths, push };
}

test("an untrusted plugin asks when its space opens, and connects once trusted", async () => {
  const { fake, push } = scripted({ "prod-eu": untrusted(AZURE) });
  fake.reply("exec_trust", null);
  fake.reply("context_sign_in", null);
  const { credentials } = await started(fake);
  expect(credentials.context).toBe("prod-eu");
  expect(credentials.auth.state).toBe("untrusted");
  expect(credentials.prompt).toBeDefined();
  const before = credentials.ready;

  await credentials.trust(digestOf(credentials.auth));
  expect(fake.requests("exec_trust")).toEqual([[AZURE.digest]]);
  expect(fake.requests("context_sign_in")).toEqual(["prod-eu"]);
  expect(credentials.prompt).toBeUndefined();
  expect(credentials.panelOpen).toBe(true);
  act(() => {
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
    push("prod-eu", using(AZURE, ready()));
  });
  expect(credentials.auth).toMatchObject({
    state: "plugin",
    status: { state: "ready" },
  });
  expect(credentials.panelOpen).toBe(false);
  expect(credentials.ready).toBe(before + 1);
});

test("the first start's review asks instead of the prompt", async () => {
  const auths = {
    "prod-eu": untrusted(AZURE),
    staging: untrusted(OIDC),
    dev: untrusted(AWS),
  };
  const fake = threeSpaces();
  credentialed(fake, auths);
  review(fake, [
    { plugin: AZURE, contexts: ["prod-eu"] },
    { plugin: OIDC, contexts: ["staging"] },
    { plugin: AWS, contexts: ["dev"] },
  ]);
  fake.reply("exec_trust", null);
  const { credentials } = await started(fake);
  expect(credentials.review.map((p) => p.contexts)).toEqual([
    ["prod-eu"],
    ["staging"],
    ["dev"],
  ]);
  expect(credentials.prompt).toBeUndefined();
  await credentials.answerReview([]);
  expect(fake.requests("exec_trust")).toEqual([[]]);
  expect(credentials.review).toEqual([]);
  expect(credentials.prompt).toBeUndefined();
});

test("a review of the plugins kuberc denies asks instead of the prompt too", async () => {
  const fake = threeSpaces();
  credentialed(fake, { ...trusted(), "prod-eu": untrusted(AZURE) });
  review(
    fake,
    [],
    [
      {
        command: "aws",
        args: [],
        contexts: ["dev"],
        error: wire("credentials.plugin-denied", "denied"),
      },
    ],
  );
  fake.reply("exec_trust", null);
  const { credentials } = await started(fake);
  expect(credentials.denied.map((p) => p.contexts)).toEqual([["dev"]]);
  expect(credentials.prompt).toBeUndefined();
  await credentials.answerReview([]);
  expect(credentials.denied).toEqual([]);
});

test("a sign-in that prints a code shows the panel at once, a silent one after a moment", async () => {
  const printing = await started(
    scripted({ "prod-eu": using(AZURE, running(DEVICE_CODE)) }).fake,
  );
  expect(printing.credentials.panelOpen).toBe(true);

  const silent = await started(
    scripted({ "prod-eu": using(OIDC, running()) }).fake,
  );
  expect(silent.credentials.panelOpen).toBe(false);
  await vi.advanceTimersByTimeAsync(2100);
  expect(silent.credentials.panelOpen).toBe(true);
});

test("a silent sign-in found past its moment shows the panel at once", async () => {
  const { fake, push } = scripted({});
  const { credentials } = await started(fake);
  act(() => {
    push(
      "prod-eu",
      using(
        { ...AZURE, digest: "browser" },
        running("", new Date(Date.now() - 300_000).toISOString()),
      ),
    );
  });
  await vi.advanceTimersByTimeAsync(1);
  expect(credentials.panelOpen).toBe(true);
});

test("a watch waits for the one before it to answer, since Rust keeps the follower that took its turn last", async () => {
  const auths = trusted();
  const fake = threeSpaces();
  const gate: { release?: () => void } = {};
  fake.reply("context_auth_watch", (context) =>
    context === "staging"
      ? new Promise<ContextAuth>((resolve) => {
          gate.release = () => {
            resolve(auths.staging ?? { state: "none" });
          };
        })
      : (auths[context] ?? { state: "none" }),
  );
  const workbench = await started(fake);
  act(() => {
    workbench.spaces.select("staging");
  });
  await vi.waitFor(() => {
    expect(gate.release).toBeDefined();
  });
  act(() => {
    workbench.spaces.select("dev");
  });
  await vi.advanceTimersByTimeAsync(10);
  expect(fake.requests("context_auth_watch")).toEqual(["prod-eu", "staging"]);

  gate.release?.();
  await vi.waitFor(() => {
    expect(workbench.credentials.auth.state).not.toBe("none");
  });
  expect(fake.requests("context_auth_watch")).toEqual([
    "prod-eu",
    "staging",
    "dev",
  ]);
  expect(workbench.credentials.context).toBe("dev");
});

test("a change that arrives before the answer is the newer state of the context", async () => {
  const plugin = (digest: string, status: PluginStatus): ContextAuth => ({
    state: "plugin",
    plugin: {
      command: "kubelogin",
      program: "/opt/homebrew/bin/kubelogin",
      args: [],
      env: [],
      digest,
      signsIn: false,
    },
    status,
  });
  const newer = plugin("newer", { state: "ready", expires: null });
  const older = plugin("older", running());
  const fake = threeSpaces();
  fake.reply("context_auth_watch", (_context, stream) => {
    stream.push(newer);
    return older;
  });
  const { credentials } = await started(fake);
  expect(credentials.auth).toEqual(newer);
});

test("what the watch of a context left sends, before its answer or with it, is not heard", async () => {
  const left: ContextAuth = {
    state: "plugin",
    plugin: {
      command: "kubelogin",
      program: "/opt/homebrew/bin/kubelogin",
      args: [],
      env: [],
      digest: "left",
      signsIn: false,
    },
    status: { state: "ready", expires: null },
  };
  const fake = threeSpaces();
  const gate: { release?: () => void } = {};
  fake.reply(
    "context_auth_watch",
    (context) =>
      new Promise<ContextAuth>((resolve) => {
        if (context === "prod-eu")
          gate.release = () => {
            resolve(left);
          };
      }),
  );
  const workbench = await testWorkbench(fake);
  await act(() => workbench.credentials.start());
  await vi.waitFor(() => {
    expect(gate.release).toBeDefined();
  });
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    fake
      .stream("context_auth_watch", (context) => context === "prod-eu")
      .push(left);
  });
  await act(async () => {
    gate.release?.();
    await vi.advanceTimersByTimeAsync(10);
  });
  expect(workbench.credentials.context).toBe("staging");
  expect(workbench.credentials.auth).toEqual({ state: "none" });
});

test("a cancelled sign-in stays on screen with its failure", async () => {
  const { fake, push } = scripted({
    "prod-eu": using(AZURE, running(DEVICE_CODE)),
  });
  fake.reply("context_sign_in_cancel", (context) => {
    push(context, using(AZURE, cancelled(AZURE, DEVICE_CODE)));
    return null;
  });
  const { credentials } = await started(fake);
  await credentials.cancel();
  await vi.advanceTimersByTimeAsync(10);
  expect(fake.requests("context_sign_in_cancel")).toEqual(["prod-eu"]);
  expect(credentials.auth).toMatchObject({
    state: "plugin",
    status: {
      state: "failed",
      error: {
        code: "credentials.plugin-cancelled",
        message: "exec: kubelogin was cancelled",
      },
    },
  });
  expect(credentials.panelOpen).toBe(true);
});

test("a prompt whose plugin changed since trusts nothing", async () => {
  const { fake } = scripted({ "prod-eu": untrusted(AZURE) });
  const { credentials } = await started(fake);
  await credentials.trust("a digest the prompt never showed");
  expect(fake.requests("exec_trust")).toEqual([]);
  expect(credentials.auth.state).toBe("untrusted");
  expect(credentials.prompt).toBeDefined();
});

test("trusting the active space's plugin in the review signs in with it", async () => {
  const auths = { ...trusted(), "prod-eu": untrusted(AZURE) };
  const fake = threeSpaces();
  const push = credentialed(fake, auths);
  review(fake, [{ plugin: AZURE, contexts: ["prod-eu"] }]);
  fake.reply("exec_trust", null);
  fake.reply("context_sign_in", null);
  const { credentials } = await started(fake);
  await credentials.answerReview(
    credentials.review.map(({ plugin }) => plugin.digest),
  );
  expect(fake.requests("exec_trust")).toEqual([[AZURE.digest]]);
  expect(fake.requests("context_sign_in")).toEqual(["prod-eu"]);
  act(() => {
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
  });
  expect(credentials.auth).toMatchObject({
    state: "plugin",
    status: { state: "running" },
  });
  expect(credentials.panelOpen).toBe(true);
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  expect(credentials.ready).toBe(1);
});

test("switching spaces drops the old space's messages and its panel", async () => {
  const { fake, push } = scripted({
    "prod-eu": using(AZURE, running(DEVICE_CODE)),
  });
  const workbench = await started(fake);
  const { credentials } = workbench;
  expect(credentials.panelOpen).toBe(true);
  await select(workbench, "staging");
  expect(credentials.panelOpen).toBe(false);
  act(() => {
    push("prod-eu", using(AZURE, cancelled(AZURE)));
  });
  expect(credentials.auth).toMatchObject({
    state: "plugin",
    plugin: { digest: "oidc-staging" },
    status: { state: "ready" },
  });
  expect(credentials.panelOpen).toBe(false);
});

test("the trust prompt opens again when its space opens again", async () => {
  const { fake } = scripted({ "prod-eu": untrusted(AZURE) });
  const workbench = await started(fake);
  workbench.credentials.setTrustOpen(false);
  await select(workbench, "staging");
  await select(workbench, "prod-eu");
  expect(workbench.credentials.prompt).toBeDefined();
});

test("a panel the person closed stays closed for that run, and a failure shows anyway", async () => {
  const { fake } = scripted({ "prod-eu": using(OIDC, running()) });
  const { credentials } = await started(fake);
  credentials.setPanelOpen(false);
  await vi.advanceTimersByTimeAsync(2100);
  expect(credentials.panelOpen).toBe(false);

  const quiet = scripted({ "prod-eu": using(OIDC, running()) });
  quiet.fake.reply("context_sign_in_cancel", (context) => {
    quiet.push(context, using(OIDC, cancelled(OIDC)));
    return null;
  });
  const workbench = await started(quiet.fake);
  expect(workbench.credentials.panelOpen).toBe(false);
  await workbench.credentials.cancel();
  await vi.advanceTimersByTimeAsync(10);
  expect(workbench.credentials.panelOpen).toBe(true);
});

test("a failure seen live opens the panel once; one found on a space's return does not", async () => {
  const { fake, push } = scripted({ "prod-eu": using(OIDC, running()) });
  fake.reply("context_sign_in_cancel", (context) => {
    push(context, using(OIDC, cancelled(OIDC)));
    return null;
  });
  const workbench = await started(fake);
  const { credentials } = workbench;
  await credentials.cancel();
  await vi.advanceTimersByTimeAsync(10);
  expect(credentials.panelOpen).toBe(true);
  credentials.setPanelOpen(false);
  await select(workbench, "staging");
  await select(workbench, "prod-eu");
  expect(credentials.auth).toMatchObject({ status: { state: "failed" } });
  expect(credentials.panelOpen).toBe(false);
});

test("a panel closed for a run stays closed when its space comes back", async () => {
  const { fake } = scripted({ "prod-eu": using(AZURE, running(DEVICE_CODE)) });
  const workbench = await started(fake);
  workbench.credentials.setPanelOpen(false);
  await select(workbench, "staging");
  await select(workbench, "prod-eu");
  expect(workbench.credentials.auth).toMatchObject({
    status: { state: "running" },
  });
  expect(workbench.credentials.panelOpen).toBe(false);
});

test("the panel's timer belongs to the space it started in", async () => {
  const { fake } = scripted({ "prod-eu": using(OIDC, running()) });
  const workbench = await started(fake);
  await select(workbench, "staging");
  await vi.advanceTimersByTimeAsync(2100);
  expect(workbench.credentials.panelOpen).toBe(false);
});

test("a prompt whose plugin the kubeconfig changes closes", async () => {
  const { fake, push } = scripted({ "prod-eu": untrusted(AZURE) });
  fake.reply("exec_trust", null);
  const { credentials } = await started(fake);
  const shown = credentials.prompt;
  if (!shown) throw new Error("no prompt");
  act(() => {
    push("prod-eu", {
      state: "untrusted",
      plugin: {
        ...shown,
        args: [...shown.args, "--login", "interactive"],
        digest: "changed",
      },
    });
  });
  expect(credentials.prompt).toBeUndefined();
  await credentials.trust(shown.digest);
  expect(fake.requests("exec_trust")).toEqual([]);
  expect(credentials.auth.state).toBe("untrusted");
});

test("a failed trust is reported", async () => {
  const { fake } = scripted({ "prod-eu": untrusted(AZURE) });
  fake.reject("exec_trust", new Error("disk full"));
  const workbench = await started(fake);
  const report = vi.spyOn(workbench, "report");
  await workbench.credentials.trust(digestOf(workbench.credentials.auth));
  expect(report).toHaveBeenCalledWith(new Error("disk full"));
});

test("trusting signs in for the space the prompt was shown in", async () => {
  const { fake } = scripted({ "prod-eu": untrusted(AZURE) });
  fake.reply("exec_trust", null);
  fake.reply("context_sign_in", null);
  const workbench = await started(fake);
  const trusting = workbench.credentials.trust(
    digestOf(workbench.credentials.auth),
  );
  act(() => {
    workbench.spaces.select("staging");
  });
  await trusting;
  expect(fake.requests("context_sign_in")).toEqual(["prod-eu"]);
});

test("a sign-in that cannot start closes its panel and is reported", async () => {
  const { fake } = scripted({ "prod-eu": using(AWS, exited) });
  fake.reject("context_sign_in", new Error("no plugin"));
  const workbench = await started(fake);
  const report = vi.spyOn(workbench, "report");
  await workbench.credentials.signIn();
  expect(workbench.credentials.panelOpen).toBe(false);
  expect(report).toHaveBeenCalledWith(new Error("no plugin"));
});

test("a link Rust refuses to open is reported", async () => {
  const { fake } = scripted({ "prod-eu": using(AZURE, running(DEVICE_CODE)) });
  fake.refuse("url_open", "link.refused");
  const workbench = await started(fake);
  const report = vi.spyOn(workbench, "report");
  workbench.openUrl("http://example.com/login");
  await vi.waitFor(() => {
    expect(report).toHaveBeenCalled();
  });
  expect(fake.requests("url_open")).toEqual(["http://example.com/login"]);
});

test("a panel closed for a run stays closed in another space that shares the plugin", async () => {
  const { fake, push } = scripted({});
  const workbench = await started(fake);
  const run: ContextAuth = {
    state: "plugin",
    plugin: {
      command: "kubelogin",
      program: "/opt/homebrew/bin/kubelogin",
      args: [],
      env: [],
      digest: "shared",
      signsIn: true,
    },
    status: {
      state: "running",
      since: "2026-11-02T00:00:00Z",
      output: "enter the code ABC\n",
    },
  };
  act(() => {
    push("prod-eu", run);
  });
  expect(workbench.credentials.panelOpen).toBe(true);
  workbench.credentials.setPanelOpen(false);
  await select(workbench, "staging");
  act(() => {
    push("staging", run);
  });
  expect(workbench.credentials.panelOpen).toBe(false);
});

test("the next run of a plugin opens its panel again, and reopening one clears its dismissal", async () => {
  const { fake, push } = scripted({
    "prod-eu": using(AZURE, running(DEVICE_CODE)),
  });
  fake.reply("context_sign_in_cancel", (context) => {
    push(context, using(AZURE, cancelled(AZURE, DEVICE_CODE)));
    return null;
  });
  const workbench = await started(fake);
  const { credentials } = workbench;
  credentials.setPanelOpen(false);
  credentials.setPanelOpen(true);
  await select(workbench, "staging");
  await select(workbench, "prod-eu");
  expect(credentials.panelOpen).toBe(true);

  credentials.setPanelOpen(false);
  await credentials.cancel();
  await vi.advanceTimersByTimeAsync(10);
  credentials.setPanelOpen(false);
  await vi.advanceTimersByTimeAsync(400);
  act(() => {
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
  });
  expect(credentials.auth).toMatchObject({ status: { state: "running" } });
  expect(credentials.panelOpen).toBe(true);
});

test("a timer armed in one space never opens the panel of another's run", async () => {
  const { fake } = scripted({
    "prod-eu": using(OIDC, running()),
    dev: using(AWS, running()),
  });
  const workbench = await started(fake);
  await vi.advanceTimersByTimeAsync(1500);
  await select(workbench, "dev");
  await vi.advanceTimersByTimeAsync(600);
  expect(workbench.credentials.auth).toMatchObject({
    status: { state: "running" },
  });
  expect(workbench.credentials.panelOpen).toBe(false);
});

test("a failed review or cancel is reported", async () => {
  const auths = { ...trusted(), "prod-eu": untrusted(AZURE) };
  const fake = threeSpaces();
  credentialed(fake, auths);
  review(fake, [{ plugin: AZURE, contexts: ["prod-eu"] }]);
  for (const command of ["exec_trust", "context_sign_in_cancel"] as const) {
    fake.reject(command, new Error(`${command} failed`));
  }
  const workbench = await started(fake);
  const report = vi.spyOn(workbench, "report");
  await workbench.credentials.answerReview([]);
  await workbench.credentials.cancel();
  expect(report).toHaveBeenCalledWith(new Error("exec_trust failed"));
  expect(report).toHaveBeenCalledWith(
    new Error("context_sign_in_cancel failed"),
  );
});

test("a credential comes after none or a failed run, not after a run its own rejection set off", async () => {
  const { fake, push } = scripted({});
  const { credentials } = await started(fake);
  const run = (digest: string, ...statuses: PluginStatus[]) => {
    for (const status of statuses) {
      act(() => {
        push("prod-eu", {
          state: "plugin",
          plugin: {
            command: "aws",
            program: "/opt/homebrew/bin/aws",
            args: [],
            env: [],
            digest,
            signsIn: false,
          },
          status,
        });
      });
    }
  };
  const going = running();
  const done: PluginStatus = { state: "ready", expires: null };
  run("aws", going, done);
  const counted = credentials.ready;

  run("aws", { state: "idle" }, going, done);
  expect(credentials.ready).toBe(counted);
  run(
    "aws",
    going,
    {
      state: "failed",
      error: {
        code: "credentials.plugin-failed",
        kind: "unauthorized",
        message: "exit 255",
      },
      output: "",
      installHint: null,
    },
    going,
    done,
  );
  expect(credentials.ready).toBe(counted + 1);
  run("aws-other-profile", going, done);
  expect(credentials.ready).toBe(counted + 2);
});
