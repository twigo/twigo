import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Extension, OfferedExtension } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../../test/cluster";
import {
  installing,
  mountKube,
  offered,
  openList,
  spoken,
  used,
} from "../../test/fake";
import { settle } from "../../test/workbench";

const layout = withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  Reflect.deleteProperty(HTMLElement.prototype, "offsetWidth");
});

const STAGES_LIST = "twigo://prod-eu/list/kwok.x-k8s.io/v1alpha1/stages";
const STAGE = spoken("kwok.x-k8s.io", "Stage", "stages");
const STAGES = offered("stages", [STAGE], { title: "Stage reader" });
const PODS = offered("pod-notes", [spoken("", "Pod", "pods")]);
const NOTE = "Extension for Stage reader";

const listing = (
  installed: readonly Extension[] = [],
  store: readonly OfferedExtension[] = [STAGES],
) => installing(installed, serving(createFake()), store);

const note = () => screen.queryByRole("button", { name: NOTE });

const stored = (fake: FakeBackend) =>
  fake
    .requests("state_set")
    .flat()
    .filter(({ key }) => key === "extensions/noted")
    .map(({ value }) => value);

test("a list of a custom kind that nothing installed describes reads the store and notes what it offers for the kind", async () => {
  const fake = listing();
  await openList(fake, STAGES_LIST);
  expect(fake.requests("extensions_refresh")).toHaveLength(1);
  expect(note()).not.toBeNull();
});

test("a press of the note opens the Extensions page, and no list notes that extension again, after a restart too", async () => {
  const fake = listing();
  fake.reply("extension_preview", null);
  const workbench = await openList(fake, STAGES_LIST);
  const press = note();
  if (!press) throw new Error("no note");
  fireEvent.click(press);
  await settle();
  expect(screen.getByRole("heading", { name: "Extensions" })).toBeDefined();
  expect(stored(fake)).toEqual([
    JSON.stringify({ version: 1, value: ["stages"] }),
  ]);
  act(() => {
    workbench.editors.open(STAGES_LIST);
  });
  await settle();
  expect(screen.getByRole("grid")).toBeDefined();
  expect(note()).toBeNull();

  cleanup();
  const restarted = listing();
  restarted.reply("state_load", {
    app: {
      "extensions/noted": JSON.stringify({ version: 1, value: ["stages"] }),
    },
    spaces: {},
  });
  await openList(restarted, STAGES_LIST);
  expect(screen.getByRole("grid")).toBeDefined();
  expect(note()).toBeNull();
});

test("a kind that something installed describes, or one built into Twigo, is neither noted nor read about", async () => {
  const described = listing([used("mine", [STAGE], { own: true })]);
  await openList(described, STAGES_LIST);
  expect(described.requests("extensions_refresh")).toEqual([]);
  expect(note()).toBeNull();

  cleanup();
  const pods = listing([], [PODS]);
  await openList(pods);
  expect(screen.getByRole("grid")).toBeDefined();
  expect(pods.requests("extensions_refresh")).toEqual([]);
  expect(screen.queryByRole("button", { name: /^Extension for/ })).toBeNull();
});

test("an extension installed under the offered one's name is not noted, even where its file is not used", async () => {
  await openList(
    listing([
      {
        name: "stages",
        icon: null,
        own: true,
        file: { state: "refused", at: null, message: "unreadable" },
      },
    ]),
    STAGES_LIST,
  );
  expect(screen.getByRole("grid")).toBeDefined();
  expect(note()).toBeNull();
});

test("a read of the store that fails over a list says nothing", async () => {
  const fake = listing([], []);
  fake.refuse("extensions_refresh", "extensions.unreachable");
  const workbench = await mountKube(fake);
  const report = vi.spyOn(workbench, "report");
  act(() => {
    workbench.editors.open(STAGES_LIST);
  });
  await settle();
  expect(fake.requests("extensions_refresh")).toHaveLength(1);
  expect(report).not.toHaveBeenCalled();
});

const actions = () => {
  const row = screen.getByRole("button", {
    name: /to the side bar$/,
  }).parentElement;
  if (!row) throw new Error("no actions");
  return row;
};

const isNotes = (element: Element) =>
  element.parentElement?.hasAttribute("inert") === true ||
  element.nextElementSibling?.hasAttribute("inert") === true;

test("the note gives its room before the filter's key hint does, and takes it back", async () => {
  const taken = (notes: Element) =>
    notes.textContent.includes(NOTE) ? 150 : 40;
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement): number {
      if (isNotes(this)) return taken(this);
      const [notes] = this.children;
      if (!notes || !isNotes(notes)) return 0;
      return (this.querySelector("kbd") ? 450 : 410) + 8 + taken(notes);
    },
  });
  await openList(listing(), STAGES_LIST);
  const strip = document.querySelector<HTMLElement>(
    ".dv-tabs-and-actions-container",
  );
  if (!strip) throw new Error("no strip");
  const seen = [700, 607, 497, 700].map((room) => {
    layout.resize(strip, room + 80);
    return [note() !== null, actions().querySelector("kbd") !== null];
  });
  expect(seen).toEqual([
    [true, true],
    [false, true],
    [false, false],
    [true, true],
  ]);
});
