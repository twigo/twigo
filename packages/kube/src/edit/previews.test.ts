import { expect, test } from "vitest";
import { createFake, type Reply } from "@twigo/protocol/testing";
import { ANSWERS, ready } from "../../test/edits";
import { Previews, type Subject } from "./previews";

const BASE = {
  apiVersion: "v1",
  kind: "ConfigMap",
  metadata: { name: "settings", namespace: "default", resourceVersion: "7" },
  data: { a: "0" },
};

function subject(text: string): Subject {
  return {
    space: "dev",
    opened: {
      target: {
        gvr: { group: "", version: "v1", resource: "configmaps" },
        namespaced: true,
        namespace: "default",
        name: "settings",
      },
      base: BASE,
      lock: "7",
    },
    text,
  };
}

function previewing(answer: Reply<"apply_preview"> = ready()) {
  const fake = createFake();
  fake.reply("apply_preview", answer);
  return { fake, previews: new Previews(fake) };
}

const EDITED =
  "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: settings\n  namespace: default\ndata:\n  a: '1'\n";

test("a text that does not parse stays with where it goes wrong, and nothing is sent", async () => {
  const fake = createFake();
  const previews = new Previews(fake);
  const result = await previews.run(
    "twigo://dev/object//v1/configmaps/default/settings",
    subject("data:\n  a: [1, 2\n"),
  );
  expect(result).toMatchObject({ state: "failed", at: { line: 3 } });
  expect(fake.requests("apply_preview")).toEqual([]);
  expect(
    previews.get("twigo://dev/object//v1/configmaps/default/settings"),
  ).toBe(result);
});

test("a manifest of two documents stays with the line of the second, and nothing is sent", async () => {
  const fake = createFake();
  const previews = new Previews(fake);
  const editor = "twigo://dev/object//v1/configmaps/default/settings";
  const result = await previews.run(
    editor,
    subject("kind: ConfigMap\n---\nkind: ConfigMap\n"),
  );
  expect(result).toMatchObject({
    state: "failed",
    at: { line: 2, column: 1 },
    message: expect.stringContaining("2 documents") as unknown,
  });
  expect(fake.requests("apply_preview")).toEqual([]);
  expect(previews.get(editor)).toBe(result);
});

test("the engine's answer is kept with what it was asked of, and Force and Drop ask again with their choice", async () => {
  const { fake, previews } = previewing(ANSWERS.conflicts);
  const editor = "twigo://dev/object//v1/configmaps/default/settings";
  const first = await previews.run(editor, subject(EDITED));
  expect(first).toMatchObject({
    state: "answered",
    answer: { state: "conflicts" },
    forced: false,
    dropped: [],
  });
  const sent = () => fake.requests("apply_preview");
  expect(sent()[0]).toMatchObject({
    space: "dev",
    force: false,
    drop: [],
    opened: { lock: "7", base: BASE },
    edited: { data: { a: "1" } },
  });

  await previews.again(editor, { force: true });
  expect(sent()[1]).toMatchObject({ force: true, drop: [] });
  await previews.again(editor, { drop: [".spec.replicas"] });
  expect(sent()[2]).toMatchObject({ force: true, drop: [".spec.replicas"] });
});

test("a changed text clears what a bar said, and keeps a ready diff to be read", async () => {
  const { previews } = previewing(ANSWERS.stale);
  await previews.run("a", subject(EDITED));
  previews.edited("a");
  expect(previews.get("a")).toBeUndefined();

  const kept = previewing().previews;
  await kept.run("a", subject(EDITED));
  kept.edited("a");
  expect(kept.get("a")).toMatchObject({ answer: { state: "ready" } });
});

test("an answer that comes after the preview was cleared is dropped", async () => {
  const { previews } = previewing();
  const pending = previews.run("a", subject(EDITED));
  previews.clear("a");
  await expect(pending).resolves.toBeUndefined();
  expect(previews.get("a")).toBeUndefined();
});

test("a preview asked after a clear is not outdated by the answer of one asked before it", async () => {
  const fake = createFake();
  const asking = fake.hold("apply_preview");
  const previews = new Previews(fake);
  const before = previews.run("a", subject(EDITED));
  previews.clear("a");
  const after = previews.run("a", subject(`${EDITED}# after\n`));
  asking.release(ready());
  await expect(before).resolves.toBeUndefined();
  expect(previews.get("a")).toMatchObject({ state: "running" });
  asking.release(ready());
  expect(await after).toBe(previews.get("a"));
  expect(previews.get("a")).toMatchObject({ state: "answered" });
});

test("an answer that a newer preview came before is nothing to show, and the newer one is kept", async () => {
  const { previews } = previewing();
  const older = previews.run("a", subject(EDITED));
  const newer = previews.run("a", subject(`${EDITED}# newer\n`));
  await expect(older).resolves.toBeUndefined();
  expect(await newer).toBe(previews.get("a"));
  expect(previews.get("a")).toMatchObject({
    state: "answered",
    shown: false,
  });
  previews.shown("a");
  expect(previews.get("a")).toMatchObject({ shown: true });
});
