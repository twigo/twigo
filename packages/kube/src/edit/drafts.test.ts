import { expect, test, vi } from "vitest";
import type { DraftId, DraftOpened } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { base } from "../../test/edits";
import { createEdits } from "./services";

const ID: DraftId = "0123456789abcdef0123456789abcdef";
const OTHER: DraftId = "fedcba9876543210fedcba9876543210";
const uri = (id: DraftId) => `twigo://dev/draft/${id}`;

const OPENED: DraftOpened = {
  space: "dev",
  opened: {
    target: {
      gvr: { group: "", version: "v1", resource: "configmaps" },
      namespaced: true,
      namespace: "default",
      name: "settings",
    },
    base,
    lock: "7",
  },
  edited: { ...base, data: { a: "1" } },
  label: "Claude Code",
};

async function services() {
  const fake = createFake();
  fake.reply("draft_open", OPENED);
  const workbench = await testWorkbench(fake);
  const onClose = vi.spyOn(workbench.editors, "onClose");
  const edits = createEdits(workbench);
  const close = (editor: string) => {
    for (const [listener] of onClose.mock.calls) listener(editor);
  };
  return { fake, workbench, edits, close };
}

test("a draft is asked of the core once while the window keeps it, and its copy is the edit the core opened it with", async () => {
  const { fake, edits } = await services();
  await Promise.all([edits.drafts.open(uri(ID)), edits.drafts.open(uri(ID))]);
  await edits.drafts.open(uri(ID));
  expect(fake.requests("draft_open")).toEqual([ID]);
  expect(edits.drafts.proposal(uri(ID))).toMatchObject({
    label: "Claude Code",
    name: "settings",
    ended: false,
  });
  expect(edits.copies.get(uri(ID))).toMatchObject({
    space: "dev",
    base: JSON.stringify(base),
    lock: "7",
  });
});

test("an end marks only the editors of that draft, and an ended draft's preview comes no more", async () => {
  const { edits } = await services();
  await edits.drafts.open(uri(ID));
  await edits.drafts.open(uri(OTHER));
  expect(edits.drafts.takePreview(uri(ID))).toBe(true);
  expect(edits.drafts.takePreview(uri(ID))).toBe(false);
  expect(edits.drafts.editorsOf(ID)).toEqual([uri(ID)]);

  edits.drafts.end(uri(ID));
  expect(edits.drafts.proposal(uri(ID))?.ended).toBe(true);
  expect(edits.drafts.proposal(uri(OTHER))?.ended).toBe(false);
  edits.drafts.end(uri(OTHER));
  expect(edits.drafts.takePreview(uri(OTHER))).toBe(false);
});

test("closing the editor of an ended draft lets go of its text, and closing one that is open keeps it", async () => {
  const { edits, close } = await services();
  await edits.drafts.open(uri(ID));
  await edits.drafts.open(uri(OTHER));
  edits.drafts.end(uri(ID));

  close(uri(OTHER));
  expect(edits.copies.get(uri(OTHER))).toBeDefined();
  expect(edits.drafts.proposal(uri(OTHER))).toBeDefined();
  close(uri(ID));
  expect(edits.copies.get(uri(ID))).toBeUndefined();
  expect(edits.drafts.get(uri(ID))).toBeUndefined();
});

test("an end that comes while draft_open is in flight opens the draft as ended, with its text to read and no preview", async () => {
  const { fake, edits } = await services();
  const asking = fake.hold("draft_open");
  const opening = edits.drafts.open(uri(ID));
  expect(edits.drafts.editorsOf(ID)).toEqual([uri(ID)]);
  edits.drafts.end(uri(ID));
  asking.release(OPENED);
  await opening;

  expect(edits.drafts.proposal(uri(ID))?.ended).toBe(true);
  expect(edits.copies.get(uri(ID))).toMatchObject({ space: "dev" });
  expect(edits.drafts.takePreview(uri(ID))).toBe(false);
});

test("a draft that ends after its editor closed lets go of its entry, its text and its mark on the tab, and one that is open again keeps them", async () => {
  const { workbench, edits, close } = await services();
  await edits.drafts.open(uri(ID));
  await edits.drafts.open(uri(OTHER));
  expect(workbench.editors.isDirty(uri(ID))).toBe(true);

  close(uri(ID));
  close(uri(OTHER));
  await edits.drafts.open(uri(OTHER));
  edits.drafts.end(uri(ID));
  edits.drafts.end(uri(OTHER));

  expect(edits.drafts.get(uri(ID))).toBeUndefined();
  expect(edits.copies.get(uri(ID))).toBeUndefined();
  expect(workbench.editors.isDirty(uri(ID))).toBe(false);
  expect(edits.drafts.proposal(uri(OTHER))?.ended).toBe(true);
  expect(edits.copies.get(uri(OTHER))).toBeDefined();
});

test("a draft that ends and whose editor closes while draft_open is in flight is let go of as it opens", async () => {
  const { fake, workbench, edits, close } = await services();
  const asking = fake.hold("draft_open");
  const opening = edits.drafts.open(uri(ID));
  close(uri(ID));
  edits.drafts.end(uri(ID));
  asking.release(OPENED);
  await opening;

  expect(edits.drafts.get(uri(ID))).toBeUndefined();
  expect(edits.copies.get(uri(ID))).toBeUndefined();
  expect(workbench.editors.isDirty(uri(ID))).toBe(false);
});

test("an editor that opens again while draft_open is in flight asks no second time, though the draft ended while it was closed", async () => {
  const { fake, edits, close } = await services();
  const asking = fake.hold("draft_open");
  const opening = edits.drafts.open(uri(ID));
  close(uri(ID));
  edits.drafts.end(uri(ID));
  const again = edits.drafts.open(uri(ID));
  asking.release(OPENED);
  await opening;

  expect(fake.requests("draft_open")).toHaveLength(1);
  expect(edits.drafts.proposal(uri(ID))?.ended).toBe(true);
  expect(edits.copies.get(uri(ID))).toBeDefined();
  await again;
});

test("a draft that fails to open after its editor closed is let go of as it fails, and the next editor asks again", async () => {
  const { fake, edits, close } = await services();
  const asking = fake.hold("draft_open");
  const opening = edits.drafts.open(uri(ID));
  close(uri(ID));
  asking.refuse("draft.gone");
  await opening;

  expect(edits.drafts.get(uri(ID))).toBeUndefined();
  expect(edits.drafts.editorsOf(ID)).toEqual([]);

  fake.reply("draft_open", OPENED);
  await edits.drafts.open(uri(ID));
  expect(fake.requests("draft_open")).toHaveLength(2);
  expect(edits.drafts.proposal(uri(ID))).toBeDefined();
});

test("a draft that is let go of lets go of the object its editor last saw, and one that is kept keeps it", async () => {
  const { edits, close } = await services();
  await edits.drafts.open(uri(ID));
  await edits.drafts.open(uri(OTHER));
  edits.copies.see(uri(ID), "{}", false);
  edits.copies.see(uri(OTHER), "{}", false);

  close(uri(ID));
  close(uri(OTHER));
  edits.drafts.end(uri(ID));

  expect(edits.copies.live(uri(ID))).toBeUndefined();
  expect(edits.copies.live(uri(OTHER))).toBe("{}");
});

test("a draft that failed to open is asked for again by the next editor, and an end that came before the failure does not carry over", async () => {
  const { fake, edits, close } = await services();
  const asking = fake.hold("draft_open");
  const failing = edits.drafts.open(uri(ID));
  edits.drafts.end(uri(ID));
  asking.refuse("connect.lost");
  await failing;
  expect(edits.drafts.get(uri(ID))).toMatchObject({
    state: "failed",
    error: { code: "connect.lost" },
  });

  close(uri(ID));
  expect(edits.drafts.get(uri(ID))).toBeUndefined();
  fake.reply("draft_open", OPENED);
  await edits.drafts.open(uri(ID));
  expect(fake.requests("draft_open")).toHaveLength(2);
  expect(edits.drafts.proposal(uri(ID))).toMatchObject({ ended: false });
});
