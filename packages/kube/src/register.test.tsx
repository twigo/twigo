import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  context,
  createFake,
  objectBatch,
  OBJECTS,
  RESOURCES,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { mountKube } from "../test/fake";
import { settle } from "../test/workbench";
import { diffUri } from "./uri";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const dot = (space: string) => {
  const tile = within(screen.getByRole("navigation", { name: "Spaces" }))
    .getByRole("button", { name: space })
    .querySelector("[aria-hidden].rounded-full");
  if (!tile) return undefined;
  const { className } = tile;
  if (className.includes("bg-error")) return "error";
  if (className.includes("var(--warn)"))
    return className.includes("animate-pulse") ? "warn, pulsing" : "warn";
  if (className.includes("bg-ok")) return "ok";
  if (className.includes("bg-quiet")) return "idle";
  return className;
};

function held(fail?: string) {
  const fake = createFake();
  fake.contexts(context("staging"), context("dev"));
  fake.reply("resources_watch", () => null);
  return {
    fake,
    answer: async (space: string) => {
      act(() => {
        fake
          .stream("resources_watch", (id) => id === space)
          .push(
            space === fail
              ? { state: "failed", error: wire("connect.other", "no route") }
              : {
                  state: "ready",
                  cluster: `https://${space}.example:6443`,
                  resources: [...RESOURCES],
                },
          );
      });
      await settle(1);
    },
  };
}

test("the active space's tile shows its connection from discovery, a space left behind idles", async () => {
  const { fake, answer } = held();
  const workbench = await mountKube(fake);
  expect(dot("prod-eu")).toBe("warn, pulsing");
  expect(dot("staging")).toBe("idle");
  await answer("prod-eu");
  expect(dot("prod-eu")).toBe("ok");

  act(() => {
    workbench.spaces.select("staging");
  });
  await settle(1);
  expect(dot("staging")).toBe("warn, pulsing");
  expect(dot("prod-eu")).toBe("idle");
  await answer("staging");
  expect(dot("staging")).toBe("ok");
  expect(dot("dev")).toBe("idle");
});

test("a space whose discovery failed shows an error dot, active or not", async () => {
  const { fake, answer } = held("staging");
  const workbench = await mountKube(fake);
  await answer("prod-eu");
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle(1);
  await answer("staging");
  expect(dot("staging")).toBe("error");
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  await settle(1);
  expect(dot("staging")).toBe("error");
  expect(dot("prod-eu")).toBe("ok");
});

test("Rust is asked to count the failing pods of the clusters in their scopes, again when the active one changes, and the latest answer is shown, a failed credential's waiting for its cluster to open only in the background", async () => {
  const fake = createFake();
  fake.contexts(context("staging", { namespace: "payments" }));
  const workbench = await mountKube(fake);
  await settle(1);
  const latest = () => fake.stream("trouble_watch").request;
  expect(latest()).toEqual({
    active: "prod-eu",
    spaces: [
      { space: "prod-eu", namespaces: [] },
      { space: "staging", namespaces: ["payments"] },
    ],
  });
  const tile = (name: string) =>
    within(screen.getByRole("navigation", { name: "Spaces" })).getByRole(
      "button",
      { name },
    );
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "staging",
        trouble: {
          state: "counted",
          failing: 2,
          refused: ["ledger", "search"],
        },
      },
      {
        space: "prod-eu",
        trouble: {
          state: "failed",
          error: wire("server.unauthorized", "Unauthorized"),
          until: "nextRead",
        },
      },
    ]);
  });
  fireEvent.focus(tile("staging 2 pods failing"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "2 pods failingPods of ledger, search not counted: you may not list them",
  );
  fireEvent.blur(tile("staging 2 pods failing"));
  fireEvent.focus(tile("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted: Unauthorized · server.unauthorized",
  );
  fireEvent.blur(tile("prod-eu"));

  act(() => {
    workbench.spaces.select("staging");
  });
  await settle(1);
  expect(latest().active).toBe("staging");
  const before = fake.stream(
    "trouble_watch",
    ({ active }) => active === "prod-eu",
  );
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "staging",
        trouble: {
          state: "failed",
          error: wire("server.forbidden", "pods is forbidden"),
          until: "newClients",
        },
      },
      {
        space: "prod-eu",
        trouble: {
          state: "failed",
          error: wire("server.unauthorized", "Unauthorized"),
          until: "opened",
        },
      },
    ]);
    before.push([
      {
        space: "staging",
        trouble: { state: "counted", failing: 7, refused: [] },
      },
    ]);
  });
  fireEvent.focus(tile("staging"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted: you may not list them",
  );
  fireEvent.blur(tile("staging"));
  fireEvent.focus(tile("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted until you open the cluster: Unauthorized · server.unauthorized",
  );
});

test("a count of none draws no mark and no words, and only the namespaces it leaves out when there are some", async () => {
  const fake = createFake();
  fake.contexts(context("staging", { namespace: "payments" }));
  await mountKube(fake);
  await settle(1);
  const tile = (name: string) =>
    within(screen.getByRole("navigation", { name: "Spaces" })).getByRole(
      "button",
      { name },
    );
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "prod-eu",
        trouble: { state: "counted", failing: 0, refused: [] },
      },
      {
        space: "staging",
        trouble: { state: "counted", failing: 0, refused: ["ledger"] },
      },
    ]);
  });
  expect(
    within(tile("prod-eu")).queryByRole("img", { name: /failing/ }),
  ).toBeNull();
  fireEvent.focus(tile("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).not.toContain("not counted");
  expect(screen.getByRole("tooltip").textContent).not.toContain("failing");
  fireEvent.blur(tile("prod-eu"));
  expect(
    within(tile("staging")).queryByRole("img", { name: /failing/ }),
  ).toBeNull();
  fireEvent.focus(tile("staging"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods of ledger not counted: you may not list them",
  );
  expect(screen.getByRole("tooltip").textContent).not.toContain("failing");
});

test("a failed count says what the core says it waits for, a plugin's timeout the opening of the space and a panic the next read", async () => {
  const fake = createFake();
  fake.contexts(context("staging", { namespace: "payments" }));
  await mountKube(fake);
  await settle(1);
  const tile = (name: string) =>
    within(screen.getByRole("navigation", { name: "Spaces" })).getByRole(
      "button",
      { name },
    );
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "prod-eu",
        trouble: {
          state: "failed",
          error: wire("internal.panic", "Twigo stopped this read"),
          until: "nextRead",
        },
      },
      {
        space: "staging",
        trouble: {
          state: "failed",
          error: wire("credentials.plugin-timeout", "the plugin timed out"),
          until: "opened",
        },
      },
    ]);
  });
  fireEvent.focus(tile("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted: Twigo stopped this read · internal.panic",
  );
  fireEvent.blur(tile("prod-eu"));
  fireEvent.focus(tile("staging"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted until you open the cluster: the plugin timed out · credentials.plugin-timeout",
  );
});

test("a cluster not read for the namespaces it would have to be read in says how many, and whose they are", async () => {
  const fake = createFake();
  fake.contexts(context("staging", { namespace: "payments" }));
  await mountKube(fake);
  await settle(1);
  const tile = (name: string) =>
    within(screen.getByRole("navigation", { name: "Spaces" })).getByRole(
      "button",
      { name },
    );
  act(() => {
    fake.stream("trouble_watch").push([
      {
        space: "prod-eu",
        trouble: {
          state: "tooManyNamespaces",
          namespaces: 41,
          limit: 30,
          allowed: false,
        },
      },
      {
        space: "staging",
        trouble: {
          state: "tooManyNamespaces",
          namespaces: 1234,
          limit: 30,
          allowed: true,
        },
      },
    ]);
  });
  fireEvent.focus(tile("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted: the cluster names 41 namespaces, more than the 30 counted",
  );
  fireEvent.blur(tile("prod-eu"));
  fireEvent.focus(tile("staging"));
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Pods not counted: you may list pods in 1,234 namespaces, more than the 30 counted",
  );
});

test("a change of the clusters that leaves the query of their counts as it was asks for no new count", async () => {
  const fake = createFake();
  const workbench = await mountKube(fake);
  await settle(1);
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
