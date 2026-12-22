import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Discovered, Trouble } from "@twigo/protocol";
import {
  context,
  createFake,
  objectBatch,
  OBJECTS,
  RESOURCES,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Workbench } from "@twigo/workbench";
import { kubeWorkbench, mountKube } from "../test/fake";
import { settle } from "../test/workbench";
import { diffUri } from "./uri";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const connecting = (...unanswered: string[]) => {
  const fake = createFake();
  fake.contexts(...unanswered.map((name) => context(name)));
  fake.reply("resources_watch", () => null);
  return {
    fake,
    answer: async (space: string, update: Discovered) => {
      act(() => {
        fake.stream("resources_watch", (id) => id === space).push(update);
      });
      await settle(1);
    },
  };
};

const reached = (space: string): Discovered => ({
  state: "ready",
  cluster: `https://${space}.example:6443`,
  resources: [...RESOURCES],
});

const says =
  ({ spaceStatus }: Workbench) =>
  (space: string) => {
    const { tone, label } = spaceStatus.get(space) ?? {};
    return [tone, label];
  };

const select = async ({ spaces }: Workbench, space: string) => {
  act(() => {
    spaces.select(space);
  });
  await settle(1);
};

test("the active cluster's status is what discovery answers, and a cluster left behind idles", async () => {
  const { fake, answer } = connecting("staging", "dev");
  const workbench = await mountKube(fake);
  const status = says(workbench);
  expect(status("prod-eu")).toEqual(["warn", "Connecting"]);
  expect(status("staging")).toEqual(["idle", "Not connected yet"]);
  await answer("prod-eu", reached("prod-eu"));
  expect(status("prod-eu")).toEqual(["ok", "Connected"]);

  await select(workbench, "staging");
  expect(status("staging")).toEqual(["warn", "Connecting"]);
  expect(status("prod-eu")).toEqual(["idle", "In the background"]);
  await answer("staging", reached("staging"));
  expect(status("staging")).toEqual(["ok", "Connected"]);
  expect(status("dev")).toEqual(["idle", "Not connected yet"]);
});

test("a cluster whose discovery failed says why, active or not", async () => {
  const { fake, answer } = connecting("staging");
  const workbench = await mountKube(fake);
  const status = says(workbench);
  await answer("prod-eu", reached("prod-eu"));
  await select(workbench, "staging");
  await answer("staging", {
    state: "failed",
    error: wire("connect.other", "no route"),
  });
  const failed = ["error", "no route · connect.other"];
  expect(status("staging")).toEqual(failed);
  await select(workbench, "prod-eu");
  expect(status("staging")).toEqual(failed);
  expect(status("prod-eu")).toEqual(["ok", "Connected"]);
});

test("a cluster that is not reached says why its pods are not counted and no count it had, and one in the background is reached again once Rust counts them", async () => {
  const { fake, answer } = connecting("staging");
  const workbench = await kubeWorkbench(fake);
  const status = says(workbench);
  const failing = () => workbench.spaceStatus.get("prod-eu")?.failing;
  const count = (trouble: Trouble) => {
    act(() => {
      fake.stream("trouble_watch").push([{ space: "prod-eu", trouble }]);
    });
  };
  const counted: Trouble = { state: "counted", failing: 2, refused: [] };
  const error = wire("connect.other", "no route");
  const unread: Trouble = { state: "failed", error, until: "nextRead" };
  const failed = ["error", "no route · connect.other"];
  const uncounted = "Pods not counted: no route · connect.other";
  await answer("prod-eu", reached("prod-eu"));
  count(counted);
  expect(failing()).toEqual({ count: 2, words: "2 pods failing" });
  await answer("prod-eu", { state: "failed", error });
  expect(status("prod-eu")).toEqual(failed);
  expect(failing()).toBeUndefined();
  count(unread);
  expect(failing()).toEqual({ uncounted });

  await select(workbench, "staging");
  count(unread);
  expect(status("prod-eu")).toEqual(failed);
  expect(failing()).toEqual({ uncounted });
  count(counted);
  expect(status("prod-eu")).toEqual(["idle", "In the background"]);
  expect(failing()).toEqual({ count: 2, words: "2 pods failing" });
});

async function counting() {
  const fake = createFake();
  fake.contexts(context("staging", { namespace: "payments" }));
  const workbench = await kubeWorkbench(fake);
  const count = (troubles: Readonly<Record<string, Trouble>>) => {
    act(() => {
      fake.stream("trouble_watch").push(
        Object.entries(troubles).map(([space, trouble]) => ({
          space,
          trouble,
        })),
      );
    });
  };
  const failing = (space: string) => workbench.spaceStatus.get(space)?.failing;
  return { fake, workbench, count, failing };
}

test("Rust is asked to count the failing pods of the clusters in their scopes, again when the active one changes, and only the latest answer counts", async () => {
  const { fake, workbench, count, failing } = await counting();
  const latest = () => fake.stream("trouble_watch").request;
  expect(latest()).toEqual({
    active: "prod-eu",
    spaces: [
      { space: "prod-eu", namespaces: [] },
      { space: "staging", namespaces: ["payments"] },
    ],
  });
  count({ staging: { state: "counted", failing: 2, refused: [] } });
  expect(failing("staging")).toEqual({ count: 2, words: "2 pods failing" });

  await select(workbench, "staging");
  expect(latest().active).toBe("staging");
  count({ staging: { state: "counted", failing: 3, refused: [] } });
  act(() => {
    fake
      .stream("trouble_watch", ({ active }) => active === "prod-eu")
      .push([
        {
          space: "staging",
          trouble: { state: "counted", failing: 7, refused: [] },
        },
      ]);
  });
  expect(failing("staging")).toEqual({ count: 3, words: "3 pods failing" });
});

test("a count says the namespaces it leaves out, and a count of none nothing else", async () => {
  const { count, failing } = await counting();
  count({
    "prod-eu": { state: "counted", failing: 0, refused: [] },
    staging: { state: "counted", failing: 2, refused: ["ledger", "search"] },
  });
  expect(failing("prod-eu")).toBeUndefined();
  expect(failing("staging")).toEqual({
    count: 2,
    words: "2 pods failing",
    uncounted: "Pods of ledger, search not counted: you may not list them",
  });
  count({ staging: { state: "counted", failing: 0, refused: ["ledger"] } });
  expect(failing("staging")).toEqual({
    uncounted: "Pods of ledger not counted: you may not list them",
  });
});

test.each<[string, Trouble, string]>([
  [
    "a credential that failed, until its cluster is opened",
    {
      state: "failed",
      error: wire("server.unauthorized", "Unauthorized"),
      until: "opened",
    },
    "Pods not counted until you open the cluster: Unauthorized · server.unauthorized",
  ],
  [
    "a read that failed, until the next one",
    {
      state: "failed",
      error: wire("internal.panic", "Twigo stopped this read"),
      until: "nextRead",
    },
    "Pods not counted: Twigo stopped this read · internal.panic",
  ],
  [
    "pods the person may not list",
    {
      state: "failed",
      error: wire("server.forbidden", "pods is forbidden"),
      until: "newClients",
    },
    "Pods not counted: you may not list them",
  ],
  [
    "a scope of too many namespaces",
    { state: "tooManyNamespaces", namespaces: 41, limit: 30, allowed: false },
    "Pods not counted: the scope names 41 namespaces, more than the 30 counted",
  ],
  [
    "too many namespaces the person may read",
    { state: "tooManyNamespaces", namespaces: 1234, limit: 30, allowed: true },
    "Pods not counted: you may list pods in 1,234 namespaces, more than the 30 counted",
  ],
])("a cluster with no count says why: %s", async (_why, trouble, uncounted) => {
  const { count, failing } = await counting();
  count({ staging: trouble });
  expect(failing("staging")).toEqual({ uncounted });
});

test("a change of the clusters that leaves the query of their counts as it was asks for no new count", async () => {
  const { fake, workbench } = await counting();
  expect(fake.streams("trouble_watch")).toHaveLength(1);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      recent: [{ uri: "twigo://prod-eu/list/v1/pods", title: "Pods" }],
    }));
  });
  await settle(1);
  expect(fake.streams("trouble_watch")).toHaveLength(1);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["payments"],
    }));
  });
  await settle(1);
  expect(fake.streams("trouble_watch")).toHaveLength(2);
});

test.each<[string, (workbench: Workbench, shown: boolean) => void]>([
  [
    "the side bar",
    ({ sideBar }, shown) => {
      sideBar.show(shown);
    },
  ],
  [
    "the window",
    (_, shown) => {
      vi.spyOn(document, "hidden", "get").mockReturnValue(!shown);
      document.dispatchEvent(new Event("visibilitychange"));
    },
  ],
])(
  "while %s is hidden no cluster's failing pods are counted, and the last count stays",
  async (_part, show) => {
    const { fake, workbench, count, failing } = await counting();
    const asked = () =>
      fake.stream("trouble_watch").request.spaces.map(({ space }) => space);
    count({ staging: { state: "counted", failing: 2, refused: [] } });

    act(() => {
      show(workbench, false);
    });
    await settle(1);
    expect(asked()).toEqual([]);
    count({});
    expect(failing("staging")).toEqual({ count: 2, words: "2 pods failing" });

    act(() => {
      show(workbench, true);
    });
    await settle(1);
    expect(asked()).toEqual(["prod-eu", "staging"]);
  },
);

test("an editor of another space waits for its space instead of opening in the one shown", async () => {
  const fake = createFake();
  fake.contexts(context("staging"));
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open("twigo://staging/list/v1/pods");
  });
  await settle();
  expect(workbench.editors.active).toBe("twigo://prod-eu/home");
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle();
  expect(workbench.editors.active).toBe("twigo://staging/list/v1/pods");
});

test("the tab of a diff names a new manifest as its own tab does, and an object by its name", async () => {
  const workbench = await mountKube();
  act(() => {
    workbench.editors.open(
      diffUri({ kind: "apply", editor: "twigo://prod-eu/manifest/2" }),
    );
    workbench.editors.open(
      diffUri({
        kind: "server",
        editor: "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk",
      }),
    );
  });
  await settle();
  const titles = [...document.querySelectorAll(".dv-tab")].map(
    (tab) => tab.textContent,
  );
  expect(titles).toEqual([
    "",
    "Apply · Manifest 2",
    "Server · auth-api-1a4uyl1-r2bkk",
  ]);
});

test("the tab of a workload's rollback names the revision it returns to, and of a comparison both revisions", async () => {
  const workbench = await mountKube();
  const editor = "twigo://prod-eu/object/apps/v1/deployments/payments/ticker";
  const title = (uri: string) =>
    workbench.editors.resolve(uri)?.title(new URL(uri));
  expect(
    title(diffUri({ kind: "rollback", editor, revision: "ticker-5d4c7b8f96" })),
  ).toBe("Roll Back · ticker-5d4c7b8f96");
  expect(
    title(
      diffUri({
        kind: "revisions",
        editor,
        from: "ticker-5d4c7b8f96",
        to: "ticker-6b9f7d5c84",
      }),
    ),
  ).toBe("ticker-5d4c7b8f96 ↔ ticker-6b9f7d5c84");
});

test("the tab of a draft and the tab of its diff name the object the agent proposed to change", async () => {
  const id = "0123456789abcdef0123456789abcdef";
  const fake = createFake();
  fake.reply("mcp_clients", []);
  fake.refuse("draft_open", "draft.gone", "no draft by that id");
  const workbench = await mountKube(fake);
  await act(() => workbench.agents.watch());
  act(() => {
    fake.stream("agents_watch").push({
      event: "drafted",
      draft: {
        id,
        label: "Claude Code",
        context: "prod-eu",
        action: "update",
        gvr: { group: "apps", version: "v1", resource: "deployments" },
        namespace: "payments",
        name: "api",
        at: 1,
      },
    });
    workbench.editors.open(`twigo://prod-eu/draft/${id}`);
    workbench.editors.open(
      diffUri({ kind: "apply", editor: `twigo://prod-eu/draft/${id}` }),
    );
  });
  await settle();
  expect(
    [...document.querySelectorAll(".dv-tab")].map((tab) => tab.textContent),
  ).toEqual(["", "api", "Apply · api"]);
});

function showPod(fake: FakeBackend) {
  act(() => {
    fake.stream("object_open").push(
      objectBatch({
        overview: OBJECTS.pod.overview,
        manifest: OBJECTS.pod.manifest,
      }),
    );
  });
}

const OBJECT = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";
const filterField = () =>
  screen.getByRole("textbox", { name: "Filter this page" });
const slash = () => {
  fireEvent.keyDown(document.activeElement ?? document.body, {
    code: "Slash",
    key: "/",
  });
};

test("/ right after an object's editor opens opens the filter of its page", async () => {
  const fake = createFake();
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(OBJECT);
  });
  await settle();
  showPod(fake);
  await settle();
  slash();
  await settle(2);
  expect(document.activeElement).toBe(filterField());
});
