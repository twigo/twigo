import { act } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import type { Discovered, Resource } from "@twigo/protocol";
import { context, createFake, RESOURCES } from "@twigo/protocol/testing";
import { Changes } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { Discovery } from "./discovery";

const PODS: readonly Resource[] = RESOURCES.filter(
  (resource) => resource.gvr.resource === "pods",
);

const ready = (space: string): Discovered => ({
  state: "ready",
  cluster: `https://${space}.example:6443`,
  resources: [...RESOURCES],
});

async function following() {
  const fake = createFake();
  fake.contexts(context("staging"), context("dev"));
  const workbench = await testWorkbench(fake);
  const credentials = { changes: new Changes(), ready: 0 };
  const discovery = new Discovery({
    backend: fake,
    spaces: workbench.spaces,
    credentials,
  });
  const watched = () => fake.requests("resources_watch");
  const push = (space: string, next: Discovered) => {
    act(() => {
      fake.stream("resources_watch", (id) => id === space).push(next);
    });
  };
  return { workbench, credentials, discovery, watched, push };
}

test("the active space's resources come, then each change of them", async () => {
  const { discovery, watched, push } = await following();
  expect(watched()).toEqual(["prod-eu"]);
  await expect(discovery.resources("prod-eu")).resolves.toEqual(RESOURCES);

  push("prod-eu", {
    state: "ready",
    cluster: "https://prod-eu.example:6443",
    resources: [...PODS],
  });
  expect(discovery.get("prod-eu")).toEqual({ state: "ready", value: PODS });
});

test("another space is followed once active, and the one before keeps its answer", async () => {
  const { workbench, discovery, watched } = await following();
  await discovery.resources("prod-eu");
  expect(discovery.get("staging").state).toBe("loading");

  act(() => {
    workbench.spaces.select("staging");
  });
  await expect(discovery.resources("staging")).resolves.toEqual(RESOURCES);
  expect(watched()).toEqual(["prod-eu", "staging"]);
  expect(discovery.get("prod-eu").state).toBe("ready");
});

test("the active space is followed again once a credential comes, whatever it answered", async () => {
  const { credentials, discovery, watched, push } = await following();
  await discovery.resources("prod-eu");
  const signedIn = () => {
    credentials.ready++;
    act(() => {
      credentials.changes.emit();
    });
  };

  signedIn();
  await vi.waitFor(() => {
    expect(watched()).toEqual(["prod-eu", "prod-eu"]);
  });
  push("prod-eu", {
    state: "failed",
    error: {
      code: "server.unauthorized",
      kind: "unauthorized",
      message: "no credentials",
    },
  });
  expect(discovery.get("prod-eu")).toMatchObject({
    state: "ready",
    failure: { code: "server.unauthorized" },
  });
  signedIn();
  await vi.waitFor(() => {
    expect(discovery.get("prod-eu")).not.toHaveProperty("failure");
  });
  expect(watched()).toEqual(["prod-eu", "prod-eu", "prod-eu"]);
});

test("a space chosen while a watch is asked is followed after it, and one passed over meanwhile never", async () => {
  const fake = createFake();
  fake.contexts(context("staging"), context("dev"));
  const gate: { open?: () => void } = {};
  fake.reply("resources_watch", (space, stream) => {
    if (space !== "prod-eu") {
      stream.push(ready(space));
      return null;
    }
    return new Promise<null>((resolve) => {
      gate.open = () => {
        stream.push(ready(space));
        resolve(null);
      };
    });
  });
  const watched = () => fake.requests("resources_watch");
  const workbench = await testWorkbench(fake);
  const discovery = new Discovery({
    backend: fake,
    spaces: workbench.spaces,
    credentials: { changes: new Changes(), ready: 0 },
  });
  await vi.waitFor(() => {
    expect(gate.open).toBeDefined();
  });

  act(() => {
    workbench.spaces.select("staging");
    workbench.spaces.select("dev");
  });
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(watched()).toEqual(["prod-eu"]);
  gate.open?.();
  await expect(discovery.resources("dev")).resolves.toEqual(RESOURCES);
  expect(watched()).toEqual(["prod-eu", "dev"]);
  expect(discovery.get("staging").state).toBe("loading");
});

test("a space shown again keeps its resources while its cluster is the same, and waits for them when it changed", async () => {
  const { workbench, discovery, push } = await following();
  await discovery.resources("prod-eu");
  const select = (space: string) => {
    act(() => {
      workbench.spaces.select(space);
    });
  };

  select("staging");
  await discovery.resources("staging");
  select("prod-eu");
  push("prod-eu", {
    state: "pending",
    cluster: "https://prod-eu.example:6443",
  });
  expect(discovery.get("prod-eu")).toEqual({
    state: "ready",
    value: RESOURCES,
  });

  push("prod-eu", { state: "pending", cluster: "https://y.example:6443" });
  expect(discovery.get("prod-eu").state).toBe("loading");
  push("prod-eu", {
    state: "ready",
    cluster: "https://y.example:6443",
    resources: [...PODS],
  });
  expect(discovery.get("prod-eu")).toEqual({ state: "ready", value: PODS });
});

test("a cluster asked anew keeps its resources and drops why a try before it failed", async () => {
  const { discovery, push } = await following();
  await discovery.resources("prod-eu");
  const cluster = "https://prod-eu.example:6443";
  push("prod-eu", ready("prod-eu"));
  push("prod-eu", {
    state: "failed",
    error: {
      code: "connect.refused",
      kind: "unavailable",
      message: "refused",
    },
  });
  expect(discovery.get("prod-eu")).toHaveProperty("failure");
  const heard = vi.fn();
  discovery.changes.subscribe(heard);
  push("prod-eu", { state: "pending", cluster });
  expect(discovery.get("prod-eu")).toEqual({
    state: "ready",
    value: RESOURCES,
  });
  push("prod-eu", { state: "pending", cluster });
  expect(heard).toHaveBeenCalledTimes(1);
});
