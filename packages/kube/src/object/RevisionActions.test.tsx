import { act, cleanup, fireEvent, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Block, History, Overview } from "@twigo/protocol";
import { createFake, objectBatch, OBJECTS } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../../test/cluster";
import { mountKube } from "../../test/fake";
import { settle } from "../../test/workbench";
import { diffUri } from "../uri";

vi.mock("../edit/YamlEditor", () => ({ default: () => <div /> }));

withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const DEPLOYMENT = "twigo://prod-eu/object/apps/v1/deployments/overview/web";

const REVISIONS = OBJECTS.deployment.overview.sections
  .flatMap((section) => section.blocks)
  .find((block): block is Extract<Block, { type: "revisions" }> => {
    return block.type === "revisions";
  });

async function open(overview: Overview = OBJECTS.deployment.overview) {
  const fake = serving(createFake());
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(DEPLOYMENT);
  });
  await settle(6);
  act(() => {
    fake.stream("object_open").push(objectBatch({ overview }));
  });
  await settle(3);
  return { fake, workbench };
}

const changes = () => {
  const section = document.querySelector<HTMLElement>(
    '[data-section="core.changes"]',
  );
  if (!section) throw new Error("no What changed");
  return within(section);
};
const COMPARE = { name: "Compare with Previous" };
const ROLL_BACK = { name: "Roll Back…" };

test("What changed offers to compare the newest revision with the one before it, and opens the diff of their ReplicaSets, older on the left", async () => {
  const { workbench } = await open();
  if (!REVISIONS) throw new Error("the fixture's Deployment has two revisions");
  const opened = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  fireEvent.click(changes().getByRole("button", COMPARE));
  await settle(2);
  expect(opened).toHaveBeenCalledWith(
    diffUri({
      kind: "revisions",
      editor: DEPLOYMENT,
      from: REVISIONS.previous.name,
      to: REVISIONS.current.name,
    }),
  );
});

test("What changed offers the workload's own Roll Back…, whose list starts on the previous revision", async () => {
  const { fake, workbench } = await open();
  if (!REVISIONS) throw new Error("the fixture's Deployment has two revisions");
  const history: History = {
    revisions: [REVISIONS.current, REVISIONS.previous].map(
      (replicaSet, at) => ({
        name: replicaSet.name,
        uid: replicaSet.name,
        number: 2 - at,
        earlier: [],
        created: "2026-11-17T21:08:31Z",
        images: [],
        restart: false,
        cause: null,
        current: at === 0,
        pods: null,
      }),
    ),
    problem: null,
  };
  fake.reply("revisions_get", history);
  fireEvent.click(changes().getByRole("button", ROLL_BACK));
  await settle(3);
  expect(fake.requests("revisions_get")).toHaveLength(1);
  expect(workbench.quickAccess.session?.pick?.cursor).toBe(
    REVISIONS.previous.name,
  );
});

test("a Deployment with no revision before its newest has neither action", async () => {
  const lone: Overview = {
    ...OBJECTS.deployment.overview,
    sections: OBJECTS.deployment.overview.sections.map((section) => ({
      ...section,
      blocks: section.blocks.filter((block) => block.type !== "revisions"),
    })),
  };
  await open(lone);
  expect(changes().queryByRole("button", COMPARE)).toBeNull();
  expect(changes().queryByRole("button", ROLL_BACK)).toBeNull();
});
