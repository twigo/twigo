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
import { EditorBuffers } from "@twigo/workbench";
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

test("an editor of another space waits for its space instead of opening in the one shown", async () => {
  const fake = createFake();
  fake.contexts(context("staging"));
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open("twigo://staging/list/v1/pods");
  });
  await settle();
  expect(workbench.editors.active).toBeUndefined();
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
  ).toEqual(["api", "Apply · api"]);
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

test("a new manifest, and an object on its YAML tab, ask for the focus of the view they are about to get; an object on another tab asks for none", async () => {
  const focus = vi.spyOn(EditorBuffers.prototype, "focus");
  const fake = createFake();
  const workbench = await mountKube(fake);
  const manifest = "twigo://prod-eu/manifest/1";
  const object = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";
  const asked = () => focus.mock.calls.map(([uri]) => uri);
  act(() => {
    workbench.editors.open(manifest);
  });
  await settle();
  expect(asked()).toEqual([manifest]);

  act(() => {
    workbench.editors.open(object);
  });
  await settle();
  showPod(fake);
  await settle();
  expect(asked()).toEqual([manifest]);

  fireEvent.click(screen.getByRole("tab", { name: "YAML" }));
  act(() => {
    workbench.editors.open(object);
  });
  await settle();
  expect(asked()).toEqual([manifest, object]);
});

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
