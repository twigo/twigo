import { act, cleanup, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  context,
  createFake,
  objectBatch,
  OBJECTS,
  plan,
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";
import { stored } from "@twigo/workbench/fake";
import { ready } from "../../test/edits";
import { mountKube } from "../../test/fake";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";

const yaml = vi.hoisted(() => ({
  texts: [] as string[],
  change: undefined as ((text: string) => void) | undefined,
}));

vi.mock("./YamlEditor", () => ({
  default: ({
    text,
    onChange,
  }: {
    text: string;
    onChange?: (text: string) => void;
  }) => {
    yaml.texts.push(text);
    yaml.change = onChange;
    return <pre data-testid="yaml">{text}</pre>;
  },
}));

vi.mock("./DiffView", () => ({ default: () => <div /> }));

withScreenSize(1200);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  yaml.texts.length = 0;
  vi.clearAllTimers();
  vi.useRealTimers();
});

const URI = "twigo://dev/object//v1/configmaps/default/settings";

/** The manifest with another `mode` and the next version. */
const changed = (manifest: string, mode: string) =>
  manifest
    .replace('"mode":"fast"', `"mode":"${mode}"`)
    .replace(
      /"resourceVersion":"(\d+)"/,
      (_, version: string) =>
        `"resourceVersion":"${String(Number(version) + 1)}"`,
    );

/** The ConfigMap's editor on its YAML tab once `batch` came of the object. */
async function opened(fake: FakeBackend, batch: Pushed<"object_open">) {
  fake.contexts(context("dev"));
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.select("dev");
  });
  await settle(2);
  act(() => {
    workbench.editors.open(URI);
  });
  await settle();
  const object = fake.stream("object_open");
  act(() => {
    object.push(batch);
  });
  await settle();
  act(() => {
    within(screen.getByRole("tablist", { name: "Views of the object" }))
      .getByRole("tab", { name: "YAML" })
      .click();
  });
  await settle();
  return { workbench, object };
}

const { overview, manifest } = OBJECTS.configmap;
const HERE = objectBatch({ overview, manifest });
const YET_TO_COME = objectBatch({
  status: { state: "connecting" },
  exists: false,
});

/** The ConfigMap's editor with `mode: fast` typed over as `mode: slow`. */
async function typed() {
  const fake = createFake();
  fake.reply("schema_get", "{}");
  const { workbench, object } = await opened(fake, HERE);
  const old = screen.getByTestId("yaml").textContent;
  expect(old).toContain("mode: fast");
  if (!yaml.change) throw new Error("the editor was not shown");

  const edited = old.replace("mode: fast", "mode: slow");
  act(() => {
    yaml.change?.(edited);
  });
  return { fake, workbench, object, edited };
}

test("an edit stays on screen while the object has yet to come from the cluster its context names now", async () => {
  const { object, edited } = await typed();
  act(() => {
    object.push(YET_TO_COME);
  });
  await settle();
  expect(screen.getByTestId("yaml").textContent).toBe(edited);
  expect(screen.queryByText("Changed on server")).toBeNull();

  act(() => {
    object.push(
      objectBatch({
        manifest: changed(manifest, "other"),
      }),
    );
  });
  await settle();
  expect(screen.getByTestId("yaml").textContent).toBe(edited);
  expect(screen.getByText("Changed on server")).toBeTruthy();
});

test("an edit brought back by a restart asks for its schema once the object comes, not of a cluster that does not answer", async () => {
  const { fake: before, edited } = await typed();
  await act(() => vi.advanceTimersByTimeAsync(5000));
  cleanup();

  const fake = createFake();
  fake.reply("state_load", stored(before));
  const { object } = await opened(fake, YET_TO_COME);
  expect(screen.getByTestId("yaml").textContent).toBe(edited);
  expect(fake.requests("schema_get")).toEqual([]);

  fake.reply("schema_get", "{}");
  act(() => {
    object.push(HERE);
  });
  await settle();
  expect(fake.requests("schema_get")).toHaveLength(1);
});

test("an applied edit never shows the object as it was, though the object comes after the plan is done", async () => {
  const { fake, workbench, object, edited } = await typed();
  fake.reply("apply_preview", ready());
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const run = async (id: string) => {
    act(() => {
      void workbench.commands.execute(id, workbench.keys.lookup(null), {
        uri: URI,
      });
    });
    await settle();
  };
  await run("k8s.edit.apply");
  yaml.texts.length = 0;
  act(() => {
    screen.getByRole("button", { name: "Apply" }).click();
  });
  await settle();

  expect(screen.getByTestId("yaml").textContent).toContain("mode: slow");
  act(() => {
    object.push(
      objectBatch({
        manifest: changed(manifest, "slow"),
      }),
    );
  });
  await settle();
  const now = screen.getByTestId("yaml").textContent;
  expect(now).toContain("mode: slow");
  expect(now).not.toBe(edited);
  expect(yaml.texts.length).toBeGreaterThan(0);
  expect(yaml.texts.filter((text) => text.includes("mode: fast"))).toEqual([]);
});
