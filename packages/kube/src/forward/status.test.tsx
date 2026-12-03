import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError, type Forward } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import {
  forward,
  forwarding,
  refused,
  restored,
  SERVICES,
} from "../../test/forward";
import { mountKube } from "../../test/fake";
import { settle } from "../../test/workbench";

withScreenSize(1400);

const payments = (name: string, rest: Partial<Forward> = {}) =>
  forward({
    target: { space: "prod-eu", gvr: SERVICES, namespace: "payments", name },
    ...rest,
  });

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllTimers();
  vi.useRealTimers();
});

async function mounted(initial: readonly Forward[] = []) {
  const fake = createFake();
  const core = forwarding(fake, initial);
  const workbench = await mountKube(fake);
  return { workbench, fake, core };
}

const entry = () =>
  document.querySelector<HTMLElement>('button[title^="Port forwards:"]');
const tooltip = () => entry()?.getAttribute("title");
const warns = (button: HTMLElement | null) =>
  button?.querySelector('span[class*="var(--warn)"]') != null;

test("with no forward running the status bar has no entry", async () => {
  await mounted();
  expect(entry()).toBeNull();
  expect(screen.queryByText(/\d+ forwards?$/)).toBeNull();
});

test("one entry counts the space's running core, a stopped one not, a failed one still, and names them", async () => {
  await mounted(restored());
  const button = entry();
  expect(button?.textContent).toBe("2 forwards");
  expect(button?.getAttribute("title")).toBe(
    "Port forwards: payments-api:http → 8081, payments-legacy:http → 8082 (failed)",
  );
  expect(
    document.querySelectorAll('button[title^="Port forwards:"]'),
  ).toHaveLength(1);
});

const holdsNothing = (name: string) =>
  restored().map((each) =>
    each.target.name === name && each.state.state === "failed"
      ? { ...each, addresses: [] }
      : each,
  );

test("a failed forward that listens nowhere is not counted, and still warns and is named as not listening", async () => {
  await mounted(holdsNothing("payments-legacy"));
  expect(entry()?.textContent).toBe("1 forward");
  expect(warns(entry())).toBe(true);
  expect(tooltip()).toBe(
    "Port forwards: payments-api:http → 8081, payments-legacy:http → 8082 (failed, not listening)",
  );
});

test("with nothing else listening the entry counts none, warns, and names the forward that listens nowhere", async () => {
  const { fake } = await mounted(holdsNothing("payments-legacy"));
  await act(() => fake.invoke("forward_stop", 1));
  await settle(4);
  expect(entry()?.textContent).toBe("0 forwards");
  expect(warns(entry())).toBe(true);
  expect(tooltip()).toBe(
    "Port forwards: payments-legacy:http → 8082 (failed, not listening)",
  );
});

test("the entry warns while a forward fails, and not once nothing does", async () => {
  const { fake } = await mounted(restored());
  expect(warns(entry())).toBe(true);
  await act(() => fake.invoke("forward_remove", 3));
  await settle(4);
  expect(entry()?.textContent).toBe("1 forward");
  expect(warns(entry())).toBe(false);
});

test("a forward that reconnects makes the entry warn for as long as it waits", async () => {
  const { core } = await mounted();
  const api = core.told(
    payments("payments-api", { portName: "http", local: 8080 }),
  );
  await settle(2);
  expect(entry()?.textContent).toBe("1 forward");
  expect(warns(entry())).toBe(false);
  expect(tooltip()).toBe("Port forwards: payments-api:http → 8080");

  core.told({
    ...api,
    state: {
      state: "reconnecting",
      reason: new IpcError(
        "forward.no-ready-pod",
        "pod payments-api-6d8b9c7f5-4tkzn is gone; waiting for another ready pod",
      ),
    },
    pod: null,
    podPort: null,
  });
  await settle(2);
  expect(warns(entry())).toBe(true);
  expect(tooltip()).toBe(
    "Port forwards: payments-api:http → 8080 (reconnecting)",
  );

  core.told({ ...api, pod: "payments-api-6d8b9c7f5-q8wxm" });
  await settle(2);
  expect(warns(entry())).toBe(false);
});

test("the forwards of other spaces are not counted", async () => {
  const { core } = await mounted();
  core.told(forward({ target: { ...forward().target, space: "qa" } }));
  await settle(4);
  expect(entry()).toBeNull();
});

test("a click on the entry shows the Port forwards in the side bar", async () => {
  const { workbench } = await mounted(restored());
  expect(screen.queryByRole("grid", { name: "Port forwards" })).toBeNull();
  const button = entry();
  if (!button) throw new Error("no entry");
  fireEvent.click(button);
  await settle(6);
  screen.getByRole("grid", { name: "Port forwards" });
  expect(workbench.spaces.state("prod-eu").parts.sidebar.container).toBe(
    "kube.forwards",
  );
});

test("stopping the last running forward takes the entry away", async () => {
  const { fake } = await mounted(restored());
  await act(() => fake.invoke("forward_stop", 1));
  await act(() => fake.invoke("forward_stop", 3));
  await settle(4);
  expect(entry()).toBeNull();
});

test("a forward the mode refuses makes the entry warn and names it by the mode", async () => {
  const { core } = await mounted();
  core.told(
    payments("payments-api", {
      local: 8080,
      state: {
        state: "failed",
        error: refused("prod-eu", "payments", {
          kind: "policyFile",
          file: "/Library/Application Support/Twigo/policy.json",
          pattern: "prod-*",
        }),
      },
    }),
  );
  await settle(2);
  expect(warns(entry())).toBe(true);
  expect(tooltip()).toBe("Port forwards: payments-api:http → 8080 (read-only)");
});
