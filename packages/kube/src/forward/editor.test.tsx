import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type Forward,
  type ForwardStarted,
  type ForwardTarget,
} from "@twigo/protocol";
import { context, createFake, type FakeBackend } from "@twigo/protocol/testing";
import { WorkbenchView, type Workbench } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { carriesCode, tabsIn } from "@twigo/workbench/testing";
import {
  forward,
  forwarding,
  PODS,
  refused,
  restored,
  SERVICES,
  stopped,
} from "../../test/forward";
import { bareTabPaths, settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { OBJECT_KIND, objectUri, parseObjectUri, forwardUri } from "../uri";
import { registerForwards } from "./register";
import { Forwards } from "./service";

withScreenSize(1400);

const NAMESPACE = "auth";
const API: ForwardTarget = {
  space: "qa",
  gvr: SERVICES,
  namespace: NAMESPACE,
  name: "auth-api",
};
const GATEWAY: ForwardTarget = { ...API, name: "auth-gateway" };
const POD = "auth-api-6d8b9c7f5-4tkzn";
const POLICY_FILE = "/Library/Application Support/Twigo/policy.json";
const BLOCKED =
  "qa is read-only by qa in /Library/Application Support/Twigo/policy.json, so Twigo did not send get pods/portforward in auth";

const metrics = () =>
  forward({
    target: GATEWAY,
    port: 9090,
    portName: "metrics",
    appProtocol: "http",
    local: 9090,
  });

const blocked = () =>
  refused(
    "qa",
    NAMESPACE,
    { kind: "policyFile", file: POLICY_FILE, pattern: "qa" },
    BLOCKED,
  );

const failed = (error: IpcError): Forward["state"] => ({
  state: "failed",
  error,
});

const refusedByTarget = new IpcError(
  "forward.port-refused",
  `pod ${POD} refused the connection to port 8080: nothing listens on it`,
);

function resuming(fake: FakeBackend, core: ReturnType<typeof forwarding>) {
  fake.reply("forward_resume", ({ id, local }): ForwardStarted => {
    const stopped = core.get(id);
    if (!stopped) throw new IpcError("forward.not-found", "no such forward");
    return {
      outcome: "started",
      forward: core.told({
        ...stopped,
        local: local ?? stopped.local,
        state: { state: "ready" },
        addresses: ["127.0.0.1", "::1"],
        pod: POD,
        podPort: 8080,
      }),
    };
  });
}

const BUSY: ForwardStarted = {
  outcome: "busy",
  local: 8080,
  why: "inUse",
  free: 8081,
};

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllTimers();
  vi.useRealTimers();
});

interface Mounted {
  readonly workbench: Workbench;
  readonly forwards: Forwards;
  readonly fake: FakeBackend;
  readonly core: ReturnType<typeof forwarding>;
  readonly open: (forward: Forward) => Promise<string>;
}

async function mounted(
  initial: readonly Forward[] = [],
  space = "qa",
  script?: (fake: FakeBackend, core: ReturnType<typeof forwarding>) => void,
): Promise<Mounted> {
  const fake = createFake();
  fake.contexts(context("qa"));
  const core = forwarding(fake, initial);
  script?.(fake, core);
  const workbench = await testWorkbench(fake);
  const forwards = new Forwards(fake);
  registerForwards(workbench, forwards, bareTabPaths(workbench));
  await act(() => workbench.spaces.open(space));
  act(() => {
    workbench.spaces.select(space);
  });
  render(<WorkbenchView workbench={workbench} />);
  await settle();
  return {
    workbench,
    forwards,
    fake,
    core,
    open: async ({ id, target }) => {
      const uri = forwardUri({ space: target.space, id });
      act(() => {
        workbench.editors.open(uri);
      });
      await settle(6);
      return uri;
    },
  };
}

async function later(ms: number) {
  await act(() => vi.advanceTimersByTimeAsync(ms));
}

const button = (name: string | RegExp) => screen.getByRole("button", { name });
const absent = (name: string) =>
  expect(screen.queryByRole("button", { name })).toBeNull();

const live = () =>
  [
    ...document.querySelectorAll<HTMLElement>(
      '[data-sonner-toast][data-removed="false"]',
    ),
  ].map((toast) => toast.textContent);

const toastButton = (name: string) => {
  const toast = document.querySelector<HTMLElement>(
    '[data-sonner-toast][data-removed="false"]',
  );
  if (!toast) throw new Error("no toast");
  return within(toast).getByRole("button", { name });
};

test("a ready forward's tab is titled by its target and ports, and says where it goes and how it is used", async () => {
  const { workbench, open } = await mounted([forward()]);
  const uri = await open(forward());
  expect(tabsIn("editor")).toEqual([uri]);
  expect(workbench.editors.title(uri)).toBe("auth-api:http → 8080");
  expect(screen.getAllByText("Ready").length).toBeGreaterThan(0);
  screen.getByText("auth/auth-api");
  screen.getByText("http 80");
  screen.getByText("localhost:8080");
  screen.getByText(/127\.0\.0\.1 and ::1/);
  expect(
    screen.getByText("Pod", { selector: "dt" }).nextSibling?.textContent,
  ).toMatch(/^auth-api-\S+ port 8080$/);
  screen.getByText("Connections");
  screen.getByText("Last failure");
  screen.getByText("None");
  expect(
    screen.queryByText(/Waiting for a place among the context's/),
  ).toBeNull();
});

test("a forward's tab tooltip is its target's path from the context down, then the port", async () => {
  const { workbench, open } = await mounted([forward()]);
  const uri = await open(forward());
  expect(workbench.editors.resolve(uri)?.tooltip?.(new URL(uri))).toBe(
    "qa › auth › Service › auth-api › http 80",
  );
  const gone = forwardUri({ space: "qa", id: 41 });
  expect(
    workbench.editors.resolve(gone)?.tooltip?.(new URL(gone)),
  ).toBeUndefined();
});

test("the target and the pod are links to their objects, which open in tabs of their own beside the forward's, which they pin", async () => {
  const { workbench } = await mounted([forward()]);
  workbench.editors.register({
    kind: OBJECT_KIND,
    title: (uri) => parseObjectUri(uri.href)?.name ?? uri.href,
    component: () => null,
  });
  const uri = forwardUri({ space: "qa", id: 1 });
  act(() => {
    workbench.editors.open(uri, { preview: true });
  });
  await settle(6);
  const tabs = () =>
    [...document.querySelectorAll<HTMLElement>(".twigo-tab-title")].map(
      (title) => [title.textContent.trim(), title.dataset.preview] as const,
    );
  expect(tabs()).toEqual([["auth-api:http → 8080", "true"]]);
  fireEvent.click(button("auth/auth-api"));
  await settle(2);
  expect(workbench.editors.active).toBe(
    objectUri({
      space: "qa",
      gvr: SERVICES,
      namespace: NAMESPACE,
      name: "auth-api",
    }),
  );
  expect(tabs()).toEqual([
    ["auth-api:http → 8080", "false"],
    ["auth-api", "false"],
  ]);
  act(() => {
    workbench.editors.open(uri);
  });
  await settle(2);
  fireEvent.click(button(/^auth-api-[a-z0-9]+-[a-z0-9]+$/));
  await settle(2);
  expect(workbench.editors.active).toMatch(
    /^twigo:\/\/qa\/object\/\/v1\/pods\/auth\/auth-api-/,
  );
  expect(tabs()).toEqual([
    ["auth-api:http → 8080", "false"],
    ["auth-api", "false"],
    [expect.stringMatching(/^auth-api-/), "false"],
  ]);
});

test("a forward to a pod has one row for it, which carries the port it reaches, and the pod opens from it", async () => {
  const toPod = forward({
    target: { ...API, gvr: PODS, name: POD },
    kind: "Pod",
    port: 8080,
    portName: null,
    local: 8081,
  });
  const { workbench, open } = await mounted([toPod]);
  await open(toPod);
  const rows = screen.getAllByText("Pod", { selector: "dt" });
  expect(rows).toHaveLength(1);
  expect(rows[0]?.nextSibling?.textContent).toBe(`auth/${POD} port 8080`);
  const opened = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  fireEvent.click(button(`auth/${POD}`));
  expect(opened).toHaveBeenLastCalledWith(
    objectUri({ space: "qa", gvr: PODS, namespace: NAMESPACE, name: POD }),
  );
});

test("a forward that loses its pod says it is reconnecting, why, and then shows the other pod", async () => {
  const { core, open } = await mounted([forward()]);
  const ready = forward();
  await open(ready);
  const first = screen.getByText("Pod", { selector: "dt" }).nextSibling
    ?.textContent;
  core.told({
    ...ready,
    state: {
      state: "reconnecting",
      reason: new IpcError(
        "forward.no-ready-pod",
        `pod ${POD} is gone; waiting for another ready pod`,
      ),
    },
    pod: null,
    podPort: null,
  });
  await settle(2);
  expect(screen.getAllByText("Reconnecting").length).toBeGreaterThan(0);
  screen.getByText(/ is gone; waiting for another ready pod$/);
  screen.getByText(
    "It looks again while it has connections, and at its next one.",
  );
  expect(
    screen.getByText("Pod", { selector: "dt" }).nextSibling?.textContent,
  ).toBe("None to go to");
  core.told({ ...ready, pod: "auth-api-6d8b9c7f5-q8wxm" });
  await settle(2);
  expect(screen.queryByText("Reconnecting")).toBeNull();
  const second = screen.getByText("Pod", { selector: "dt" }).nextSibling
    ?.textContent;
  expect(second).not.toBe(first);
  expect(second).toMatch(/port 8080$/);
});

test("a forward that failed says the target's own failure, that it still listens and that Start tries again, and no claim about its connections", async () => {
  const refusing = forward({ state: failed(refusedByTarget) });
  const { open } = await mounted([refusing]);
  await open(refusing);
  expect(screen.getAllByText("Failed").length).toBeGreaterThan(0);
  screen.getByText(
    /refused the connection to port 8080: nothing listens on it$/,
  );
  screen.getByText("It still listens on localhost:8080. Start tries it again.");
  expect(screen.queryByText(/closes every connection/)).toBeNull();
});

test("restored, stopped and failed forwards of an earlier run say so, each in its words", async () => {
  const { forwards, workbench } = await mounted(restored(), "prod-eu");
  const tab = async (id: number) => {
    act(() => {
      workbench.editors.open(forwardUri({ space: "prod-eu", id }));
    });
    await settle(6);
  };
  const pod = () =>
    screen.getByText("Pod", { selector: "dt" }).nextSibling?.textContent;
  expect(forwards.ofSpace("prod-eu").map(({ id }) => id)).toEqual([1, 2, 3]);

  await tab(1);
  screen.getByText("Restored.");
  screen.getByText(
    /asks its cluster at the first connection, or when its cluster connects\./,
  );
  expect(screen.getAllByText("Restored").length).toBeGreaterThan(0);
  expect(pod()).toBe("Not chosen yet");

  await tab(2);
  screen.getByText("Stopped.");
  screen.getByText(/Nothing listens on localhost:9090; Start brings it back\./);
  expect(pod()).toBe("None while stopped");

  await tab(3);
  screen.getByText("Deployment payments-legacy is gone");
  expect(pod()).toBe("None");
});

test("connections that wait for a session say that the context's are all taken", async () => {
  const queued = forward({ connections: 66, queued: 2 });
  const { open } = await mounted([queued]);
  await open(queued);
  screen.getByText("Waiting for a place among the context's 64 sessions.");
  screen.getByText("Close a shell or another connection to free one.");
  expect(screen.getByText("Connections").nextSibling?.textContent).toBe(
    "66, 2 waiting",
  );
  expect(screen.getAllByText("Ready · 2 waiting").length).toBeGreaterThan(0);
});

test("a tab a restored layout brings back for a forward the core lacks says so and offers to close, and one the core removes while it shows does the same", async () => {
  const { workbench, open, core } = await mounted([forward()]);
  const gone = forwardUri({ space: "qa", id: 41 });
  act(() => {
    workbench.editors.open(gone);
  });
  await settle(6);
  screen.getByText("Port-forward not found");
  screen.getByText("It was not found, so there is nothing to show.");
  expect(screen.queryByText(/removed/)).toBeNull();
  fireEvent.click(button("Close"));
  await settle(4);
  expect(tabsIn("editor")).toEqual([]);

  const uri = await open(forward());
  screen.getByText("auth-api:http → 8080", { selector: "h2" });
  core.removed(1);
  await settle(4);
  screen.getByText("Port-forward not found");
  expect(tabsIn("editor")).toEqual([uri]);
});

test("a tab a restored layout brings back with a stale title is retitled by its forward", async () => {
  const { workbench, open } = await mounted([forward()]);
  const uri = await open(forward());
  cleanup();
  const layout = structuredClone(workbench.spaces.state("qa").editors);
  const panel = layout?.panels[uri];
  if (!layout || !panel) throw new Error("the layout was not saved");
  layout.panels[uri] = { ...panel, title: "Port forward" };
  workbench.spaces.update("qa", (state) => ({ ...state, editors: layout }));
  render(<WorkbenchView workbench={workbench} />);
  await settle(6);
  expect(workbench.editors.title(uri)).toBe("auth-api:http → 8080");
});

test("the actions follow the state: a ready http forward can be opened, copied, stopped, moved and removed, not started", async () => {
  const { open } = await mounted([forward()]);
  await open(forward());
  for (const name of [
    "Open in Browser",
    "Copy Address",
    "Stop",
    "Change Local Port…",
    "Remove",
  ]) {
    button(name);
  }
  absent("Start");
});

test("a stopped forward offers Start and no Stop, and a failed one both", async () => {
  const stopped = await mounted(restored(), "prod-eu");
  act(() => {
    stopped.workbench.editors.open(forwardUri({ space: "prod-eu", id: 2 }));
  });
  await settle(6);
  button("Start");
  absent("Stop");
  button("Remove");
  cleanup();

  const failedOne = await mounted(restored(), "prod-eu");
  act(() => {
    failedOne.workbench.editors.open(forwardUri({ space: "prod-eu", id: 3 }));
  });
  await settle(6);
  button("Start");
  button("Stop");
});

test("a port that does not say HTTP has no Open in Browser", async () => {
  const grpc = forward({
    target: GATEWAY,
    port: 9000,
    portName: "grpc",
    appProtocol: "grpc",
    local: 9000,
  });
  const { open } = await mounted([grpc]);
  await open(grpc);
  screen.getByText("grpc 9000");
  absent("Open in Browser");
  button("Copy Address");
});

test("Open in Browser reads the forward's own appProtocol: a port named metrics that declares http opens, with nothing asked of the core", async () => {
  const { open, fake } = await mounted([metrics()]);
  fake.reply("url_open", null);
  await open(metrics());
  fireEvent.click(button("Open in Browser"));
  await settle(4);
  expect(fake.requests("url_open")).toEqual(["http://localhost:9090"]);
  expect(fake.requests("forward_ports")).toEqual([]);
});

test("Open in Browser asks the core to open the local address, Copy Address copies it", async () => {
  const { open, fake } = await mounted([forward()]);
  fake.reply("url_open", null);
  const write = vi.fn(() => Promise.resolve());
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: write },
  });
  await open(forward());
  fireEvent.click(button("Open in Browser"));
  await settle(4);
  expect(fake.requests("url_open")).toEqual(["http://localhost:8080"]);
  fireEvent.click(button("Copy Address"));
  await settle(2);
  expect(write).toHaveBeenCalledWith("localhost:8080");
});

test("Stop stops the forward and Start brings it back, from the same tab, which says it ended while it is stopped", async () => {
  const { workbench, open, fake, core } = await mounted(
    [forward()],
    "qa",
    resuming,
  );
  const uri = await open(forward());
  const tabSays = () => workbench.editors.resolve(uri)?.session?.state(uri);
  expect(tabSays()).toBe("running");
  fireEvent.click(button("Stop"));
  await settle(6);
  expect(fake.requests("forward_stop")).toEqual([1]);
  core.stop(1);
  await settle(6);
  expect(screen.getAllByText("Stopped").length).toBeGreaterThan(0);
  button("Start");
  absent("Stop");
  expect(tabSays()).toBe("ended");
  expect(
    document.querySelector(".dv-tab [data-session=ended]")?.textContent,
  ).toContain("ended");

  fireEvent.click(button("Start"));
  await settle(6);
  expect(fake.requests("forward_resume")).toEqual([{ id: 1, local: null }]);
  expect(screen.getAllByText("Ready").length).toBeGreaterThan(0);
  expect(tabSays()).toBe("running");
});

test("a rule on the forward keys holds in a forward's tab and runs on that tab's forward, whichever row the list has selected", async () => {
  const stopped = forward({ id: 2, local: 8081, state: { state: "stopped" } });
  const { workbench, open, fake, forwards } = await mounted(
    [forward(), stopped, forward({ id: 3, local: 8082 })],
    "qa",
    resuming,
  );
  workbench.keybindings.register("user", [
    { key: "mod+alt+s", command: "k8s.forward.stop", when: "forward.running" },
    {
      key: "mod+alt+r",
      command: "k8s.forward.start",
      when: "forward.startable",
    },
  ]);
  forwards.select("qa", 3);
  const uri = await open(forward());
  const second = forwardUri({ space: "qa", id: 2 });
  const activate = async (tab: string) => {
    act(() => {
      workbench.editors.activate(tab);
    });
    await settle(4);
  };
  const press = (code: string) => {
    fireEvent.keyDown(document.activeElement ?? document.body, {
      code,
      key: code.slice(3).toLowerCase(),
      metaKey: true,
      altKey: true,
    });
  };
  await activate(uri);
  press("KeyS");
  await settle(4);
  expect(fake.requests("forward_stop")).toEqual([1]);
  press("KeyR");
  await settle(4);
  expect(fake.requests("forward_resume")).toEqual([]);
  expect(workbench.editors.active).toBe(uri);
  act(() => {
    workbench.editors.open(second);
  });
  await settle(6);
  await activate(second);
  press("KeyS");
  press("KeyR");
  await settle(4);
  expect(fake.requests("forward_stop")).toEqual([1]);
  expect(fake.requests("forward_resume")).toEqual([{ id: 2, local: null }]);
});

test("Remove removes the forward and closes its tab", async () => {
  const { open, fake, core, forwards } = await mounted([forward()]);
  await open(forward());
  fireEvent.click(button("Remove"));
  await settle(6);
  expect(fake.requests("forward_remove")).toEqual([1]);
  core.removed(1);
  await settle(6);
  expect(forwards.get(1)).toBeUndefined();
  expect(tabsIn("editor")).toEqual([]);
});

test("Change Local Port asks for the port and resumes the forward on it, and the tab follows", async () => {
  const { workbench, open, fake } = await mounted([forward()], "qa", resuming);
  const uri = await open(forward());
  fireEvent.click(button("Change Local Port…"));
  await settle(4);
  const ask = workbench.quickAccess.session?.ask;
  expect(ask?.prompt).toBe("Forward auth-api:http on localhost port");
  expect(ask?.value).toBe("8080");
  expect(ask?.validate("0")).toBe("Type a port from 1 to 65535");
  expect(ask?.validate("70000")).toBe("Type a port from 1 to 65535");
  expect(ask?.validate("http")).toBe("Type a port from 1 to 65535");
  act(() => {
    workbench.quickAccess.setValue("8090");
    workbench.quickAccess.submit();
  });
  await settle(6);
  expect(fake.requests("forward_resume")).toEqual([{ id: 1, local: 8090 }]);
  expect(workbench.editors.title(uri)).toBe("auth-api:http → 8090");
  screen.getByText("localhost:8090");
});

function busy(fake: FakeBackend, core: ReturnType<typeof forwarding>) {
  fake.reply("forward_resume", ({ id, local }): ForwardStarted => {
    const held = core.get(id);
    if (local !== 8081 || !held) return BUSY;
    return { outcome: "started", forward: core.told({ ...held, local }) };
  });
}

test("a local port that is in use starts nothing on another by itself: the next free one is offered, and taken only when the person takes it", async () => {
  const on8085 = forward({ local: 8085 });
  const { workbench, open, fake } = await mounted([on8085], "qa", busy);
  await open(on8085);
  fireEvent.click(button("Change Local Port…"));
  await settle(4);
  act(() => {
    workbench.quickAccess.setValue("8080");
    workbench.quickAccess.submit();
  });
  await settle(6);
  expect(live()).toEqual([
    "QA8080 is in use by another process or forward, so auth-api:http stays on 8085.Use 8081",
  ]);
  await later(5000);
  expect(fake.requests("forward_resume")).toEqual([{ id: 1, local: 8080 }]);
  screen.getByText("localhost:8085");

  fireEvent.click(toastButton("Use 8081"));
  await settle(6);
  expect(fake.requests("forward_resume")).toEqual([
    { id: 1, local: 8080 },
    { id: 1, local: 8081 },
  ]);
});

test("a stopped forward that is moved onto a busy port is not forwarded, and says so", async () => {
  const on8085 = forward({ local: 8085 });
  const { workbench, open } = await mounted([stopped(on8085)], "qa", busy);
  await open(on8085);
  fireEvent.click(button("Change Local Port…"));
  await settle(4);
  act(() => {
    workbench.quickAccess.setValue("8080");
    workbench.quickAccess.submit();
  });
  await settle(6);
  expect(live()).toEqual([
    "QA8080 is in use by another process or forward, so auth-api:http is not forwarded.Use 8081",
  ]);
});

test("a start that fails says the target's own failure in a toast, which neither bind answer does, and its tab says failed", async () => {
  const refusing = forward({ state: failed(refusedByTarget) });
  const { workbench, open, core, fake } = await mounted([refusing]);
  const uri = await open(refusing);
  fake.reply("forward_resume", (): ForwardStarted => ({
    outcome: "started",
    forward: core.told({
      ...refusing,
      state: { state: "starting" },
      pod: null,
      podPort: null,
    }),
  }));
  fireEvent.click(button("Start"));
  await settle(6);
  core.told(refusing);
  await settle(6);
  expect(workbench.editors.resolve(uri)?.session?.state(uri)).toBe("failed");
  const [toast] = live();
  expect(toast).toMatch(
    /^QAauth-api:http → 8080 failed: pod \S+ refused the connection to port 8080: nothing listens on it/,
  );
  expect(toast).not.toContain("in use");
  expect(toast).not.toContain("below 1024");
});

test("a tab that opens before the core has answered does not say the forward is not found", async () => {
  const { workbench } = await mounted([], "qa", (fake) => {
    fake.hold("forwards_watch");
  });
  act(() => {
    workbench.editors.open(forwardUri({ space: "qa", id: 1 }));
  });
  await settle(6);
  expect(screen.queryByText("Port-forward not found")).toBeNull();
  expect(document.querySelector("[aria-busy]")).not.toBeNull();
});

test("a busy port's toast that is dismissed moves nothing: the forward stays where it was, and no port is taken", async () => {
  const on8085 = forward({ local: 8085 });
  const { workbench, open, fake, forwards } = await mounted(
    [on8085],
    "qa",
    busy,
  );
  await open(on8085);
  fireEvent.click(button("Change Local Port…"));
  await settle(4);
  act(() => {
    workbench.quickAccess.setValue("8080");
    workbench.quickAccess.submit();
  });
  await settle(6);
  expect(live()).toEqual([
    "QA8080 is in use by another process or forward, so auth-api:http stays on 8085.Use 8081",
  ]);
  fireEvent.click(toastButton("Dismiss"));
  await later(5000);
  expect(fake.requests("forward_resume")).toEqual([{ id: 1, local: 8080 }]);
  expect(forwards.get(1)?.local).toBe(8085);
  expect(live()).toEqual([]);
});

test("a resume that fails for another reason than a busy port or the mode is shown as an error in the core's words, from Start and from Change Local Port…", async () => {
  const { workbench, open, fake, forwards } = await mounted([
    stopped(forward()),
  ]);
  await open(forward());

  fake.refuse(
    "forward_resume",
    "forward.cluster-unanswered",
    "the cluster does not answer",
  );
  fireEvent.click(button("Start"));
  await settle(8);
  expect(live().join("\n")).toContain("the cluster does not answer");
  expect(
    document
      .querySelector('[data-sonner-toast] svg[class*="text-"]')
      ?.getAttribute("class"),
  ).toContain("text-error");
  expect(forwards.get(1)?.state.state).toBe("stopped");
  for (const dismiss of document.querySelectorAll<HTMLElement>(
    '[data-sonner-toast] button[aria-label="Dismiss"]',
  ))
    dismiss.click();
  await settle(6);
  expect(live()).toEqual([]);

  fireEvent.click(button("Change Local Port…"));
  await settle(4);
  act(() => {
    workbench.quickAccess.setValue("8090");
    workbench.quickAccess.submit();
  });
  await settle(8);
  expect(live().join("\n")).toContain("the cluster does not answer");
  expect(forwards.get(1)?.local).toBe(8080);
});

test("a forward that a policy file forbids says the mode's words, still listening, not that it failed", async () => {
  const { open, core } = await mounted([forward()]);
  await open(forward());
  expect(screen.getAllByText("Ready").length).toBeGreaterThan(0);
  core.told(forward({ state: failed(blocked()) }));
  await settle(2);
  expect(screen.getAllByText("Read-only").length).toBeGreaterThan(0);
  expect(screen.queryByText("Failed")).toBeNull();
  screen.getByText("qa is read-only");
  screen.getByText(
    new RegExp(`^${BLOCKED.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`),
  );
  screen.getByText(
    "It still listens on localhost:8080 and closes every connection at once, until the mode lets forwards through.",
  );
});

test("a forward that waits after the mode's refusal was lifted does not say it was restored when Twigo started", async () => {
  const { open, core } = await mounted([forward()]);
  await open(forward());
  core.told(forward({ state: failed(blocked()) }));
  await settle(2);
  core.told(forward({ state: { state: "restored" } }));
  await settle(2);
  expect(screen.getAllByText("Restored").length).toBeGreaterThan(0);
  screen.getByText("Restored.");
  expect(screen.queryByText(/when Twigo started/)).toBeNull();
  expect(screen.queryByText("Read-only")).toBeNull();
  button("Remove");
  button("Stop");
  absent("Start");
});

test("a start that the mode refuses says so as a warning in the gate's words, and the forward stays as it was", async () => {
  const { open, fake, forwards } = await mounted([stopped(forward())]);
  await open(forward());
  fake.reply("forward_resume", () => {
    throw blocked();
  });
  fireEvent.click(button("Start"));
  await settle(6);
  expect(fake.requests("forward_resume")).toEqual([{ id: 1, local: null }]);
  const [toast] = live();
  expect(toast).toMatch(
    /^QAauth-api:http is not forwarded: qa is read-only by qa in /,
  );
  expect(toast).not.toContain("failed");
  const icon = document.querySelector(
    '[data-sonner-toast] svg[class*="text-"]',
  );
  expect(icon?.getAttribute("class")).toContain("text-warn");
  expect(forwards.get(1)?.state.state).toBe("stopped");
});

test("a forward that failed on a lock the person may lift keeps Start and Change Local Port…, and one a policy file or an unlisted context locks has neither", async () => {
  const locked = forward({
    state: failed(
      refused("qa", NAMESPACE, {
        kind: "policyFile",
        file: "/etc/twigo/policy.json",
        pattern: null,
      }),
    ),
  });
  const { open } = await mounted([locked]);
  await open(locked);
  expect(screen.getAllByText("qa is read-only").length).toBeGreaterThan(0);
  absent("Start");
  absent("Change Local Port…");
  button("Stop");
  button("Remove");
});

test("a forward that listens nowhere says so: not on an address, and that Change Local Port… and Start are the way out", async () => {
  const nowhere = forward({
    addresses: [],
    state: failed(
      new IpcError(
        "forward.port-in-use",
        "port 8080 is held by another process",
      ),
    ),
  });
  const { open } = await mounted([nowhere]);
  await open(nowhere);
  screen.getByText("port 8080 is held by another process");
  screen.getByText(
    "Nothing listens on localhost:8080. Change Local Port… moves it to another port, and Start tries this one again.",
  );
  expect(screen.queryByText(/still listens/)).toBeNull();
  const address = screen.getByText("Local address", { selector: "dt" })
    .nextSibling?.textContent;
  expect(address).toBe("localhost:8080 not listening");
  button("Start");
  button("Change Local Port…");
});

test("a stopped forward's address line does not contradict its banner, whatever addresses the core still holds", async () => {
  const stopped = forward({
    state: { state: "stopped" },
    addresses: ["127.0.0.1", "::1"],
  });
  const { open } = await mounted([stopped]);
  await open(stopped);
  screen.getByText(/Nothing listens on localhost:8080; Start brings it back\./);
  const address = screen.getByText("Local address", { selector: "dt" })
    .nextSibling?.textContent;
  expect(address).toBe("localhost:8080 not listening");
});

test("the counters say that they count since Twigo started, and each shows its own bytes and the failure its own words", async () => {
  const counted = forward({
    sent: 1536,
    received: 5 * 1024 * 1024,
    failure: new IpcError(
      "forward.port-refused",
      "pod auth-api-1 refused the connection to port 8080",
    ),
  });
  const { open } = await mounted([counted]);
  await open(counted);
  const value = (label: string) =>
    screen.getByText(label, { selector: "dt" }).nextSibling?.textContent;
  expect(value("Sent")).toBe("1.5 KiB since Twigo started");
  expect(value("Received")).toBe("5 MiB since Twigo started");
  expect(value("Last failure")).toContain(
    "pod auth-api-1 refused the connection to port 8080",
  );
  expect(
    carriesCode(
      screen.getByText("Last failure", { selector: "dt" })
        .nextSibling as HTMLElement,
      "forward.port-refused",
    ),
  ).toBe(true);
});

test("a forward that Twigo's own code stopped says so with its code, offers Start and Report…", async () => {
  const panicked = forward({
    state: failed(
      new IpcError(
        "internal.panic",
        "Twigo stopped this forward on an internal error",
      ),
    ),
  });
  const { open } = await mounted([panicked]);
  await open(panicked);
  expect(screen.getByText("Twigo hit an internal error")).toBeTruthy();
  expect(screen.getByText("This forward stopped.")).toBeTruthy();
  expect(document.body.textContent).toContain("Start tries it again.");
  expect(screen.getByRole("button", { name: "Report…" })).toBeTruthy();
});

test("a tab whose address names another space shows nothing of that space's forward", async () => {
  const { workbench } = await mounted([forward()]);
  await act(() => workbench.spaces.open("prod-eu"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  const other = forwardUri({ space: "prod-eu", id: 1 });
  act(() => {
    workbench.editors.open(other);
  });
  await settle(6);
  expect(tabsIn("editor")).toEqual([other]);
  screen.getByText("Port-forward not found");
  expect(
    screen.queryByText("auth-api:http → 8080", { selector: "h2" }),
  ).toBeNull();
  expect(workbench.editors.title(other)).toBe("Port forward");
  absent("Stop");
});
