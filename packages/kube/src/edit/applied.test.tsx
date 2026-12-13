import { act, cleanup, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  context,
  createFake,
  objectBatch,
  OBJECTS,
  plan,
} from "@twigo/protocol/testing";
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

test("an applied edit never shows the object as it was, though the object comes after the plan is done", async () => {
  const fake = createFake();
  fake.contexts(context("dev"));
  fake.reply("apply_preview", ready());
  fake.reply("schema_get", "{}");
  fake.action(plan({ friction: { kind: "atOnce" } }));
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
  const { overview, manifest } = OBJECTS.configmap;
  act(() => {
    object.push(objectBatch({ overview, manifest }));
  });
  await settle();
  act(() => {
    within(screen.getByRole("tablist", { name: "Views of the object" }))
      .getByRole("tab", { name: "YAML" })
      .click();
  });
  await settle();
  const old = screen.getByTestId("yaml").textContent;
  expect(old).toContain("mode: fast");
  if (!yaml.change) throw new Error("the editor was not shown");

  act(() => {
    yaml.change?.(old.replace("mode: fast", "mode: slow"));
  });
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
        manifest: manifest
          .replace('"mode":"fast"', '"mode":"slow"')
          .replace(
            /"resourceVersion":"(\d+)"/,
            (_, version: string) =>
              `"resourceVersion":"${String(Number(version) + 1)}"`,
          ),
      }),
    );
  });
  await settle();
  const now = screen.getByTestId("yaml").textContent;
  expect(now).toContain("mode: slow");
  expect(now).not.toBe(old.replace("mode: fast", "mode: slow"));
  expect(yaml.texts.length).toBeGreaterThan(0);
  expect(yaml.texts.filter((text) => text.includes("mode: fast"))).toEqual([]);
});
