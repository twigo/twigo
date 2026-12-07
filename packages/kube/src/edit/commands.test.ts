import { expect, test, vi } from "vitest";
import type { Plan } from "@twigo/protocol";
import { context, createFake, plan } from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import { diffUri } from "../uri";
import { editLookup } from "./services";
import {
  ANSWERS,
  BARE,
  base,
  EDITED,
  POLICY_LOCK,
  ready,
} from "../../test/edits";
import { setupEdit, setupManifest } from "../../test/fake";

function editing(friction: Plan["friction"] = { kind: "atOnce" }) {
  const fake = createFake();
  fake.contexts(context("dev"), context("staging"));
  fake.action(plan({ friction }));
  return fake;
}

test("Apply… dry-runs the edit and opens its diff, and Apply applies it and ends the edit", async () => {
  const fake = createFake();
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const { edits, open, close, uri, run } = await setupEdit(fake);
  await run("k8s.edit.apply");
  expect(edits.previews.get(uri)).toMatchObject({
    state: "answered",
    answer: { state: "ready" },
  });
  expect(open).toHaveBeenCalledWith(diffUri({ kind: "apply", editor: uri }), {
    preserveFocus: true,
  });
  expect(edits.copies.get(uri)).toBeDefined();

  await run("k8s.edit.confirm");
  await vi.waitFor(() => {
    expect(edits.copies.get(uri)).toBeUndefined();
  });
  expect(fake.requests("command_plan")).toMatchObject([
    { action: "apply", space: "dev" },
  ]);
  expect(fake.requests("command_execute")).toEqual([{ plan: 1, typed: null }]);
  expect(edits.copies.held(uri)).toBe(EDITED);
  expect(edits.previews.get(uri)).toBeUndefined();
  expect(close).toHaveBeenCalledWith(diffUri({ kind: "apply", editor: uri }));
});

test("in read-only the dry run and the diff work and Apply is refused by the gate, so the edit stays", async () => {
  const fake = editing();
  fake.refuse("command_plan", "policy.blocked", "prod-eu is read-only", {
    blocked: {
      context: "prod-eu",
      mode: "read-only",
      source: { kind: "environment", environment: "production" },
      class: "write",
      reason: "mode",
      verb: "patch",
      target: "configmaps/settings in default",
    },
  });
  const { workbench, edits, uri, run } = await setupEdit(fake, "prod-eu");
  await run("k8s.edit.apply");
  expect(fake.requests("apply_preview")).toHaveLength(1);
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "ready" },
  });

  const operation = vi.spyOn(workbench.operations, "run");
  await run("k8s.edit.confirm");
  expect(await operation.mock.results[0]?.value).toEqual({
    state: "refused",
  });
  expect(edits.copies.get(uri)).toBeDefined();
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "ready" },
  });
  expect(
    editLookup(edits, uri, workbench.keys.lookup(null))("edit.applicable"),
  ).toBe(true);
});

test("a second Apply while the plan of a preview runs plans nothing, and the preview can be planned again once the gate refuses it", async () => {
  const { workbench, edits, uri, run } = await setupEdit(
    editing({ kind: "confirm" }),
    "staging",
  );
  const keys = () => editLookup(edits, uri, workbench.keys.lookup(null));
  await run("k8s.edit.apply");
  const operation = vi.spyOn(workbench.operations, "run");
  const first = run("k8s.edit.confirm");
  await vi.waitFor(() => {
    expect(workbench.operations.asking).toBeDefined();
  });
  expect(keys()("edit.applicable")).toBe(false);
  expect(
    workbench
      .actions("edit/diff", keys(), { uri })
      .flat()
      .find(({ id }) => id === "k8s.edit.confirm")?.disabled,
  ).toBe(true);
  await run("k8s.edit.confirm");
  expect(operation).toHaveBeenCalledTimes(1);

  workbench.operations.asking?.confirm(undefined);
  await first;
  await vi.waitFor(() => {
    expect(edits.copies.get(uri)).toBeUndefined();
  });
  expect(operation).toHaveBeenCalledTimes(1);
});

test("under a policy file's lock Apply is not offered, and the diff says why in the chip's words, while a session's read-only still offers it", async () => {
  const locked = editing();
  locked.contexts(context("prod-eu", { access: POLICY_LOCK }));
  const { workbench, edits, uri, run } = await setupEdit(locked, "prod-eu");
  await run("k8s.edit.apply");
  const keys = editLookup(edits, uri, workbench.keys.lookup(null));
  expect(keys("edit.ready")).toBe(true);
  expect(keys("edit.policyLocked")).toBe(true);
  expect(keys("edit.applicable")).toBe(false);
  const offered = (menu: "edit/diff" | "commandPalette") =>
    workbench
      .actions(menu, keys, { uri })
      .flat()
      .map(({ id }) => id);
  expect(offered("edit/diff")).not.toContain("k8s.edit.confirm");
  expect(offered("commandPalette")).not.toContain("k8s.edit.confirm");
  const operation = vi.spyOn(workbench.operations, "run");
  await run("k8s.edit.confirm");
  expect(operation).not.toHaveBeenCalled();

  const session = await setupEdit(editing(), "prod-eu");
  await session.run("k8s.edit.apply");
  const open = editLookup(
    session.edits,
    session.uri,
    session.workbench.keys.lookup(null),
  );
  expect(open("edit.policyLocked")).toBe(false);
  expect(
    session.workbench
      .actions("edit/diff", open, { uri: session.uri })
      .flat()
      .map(({ id }) => id),
  ).toContain("k8s.edit.confirm");
});

test("a text that does not parse stays in the editor, with no diff and nothing sent", async () => {
  const { fake, edits, open, uri, run } = await setupEdit(editing());
  edits.copies.edit(uri, "data:\n  a: [1, 2\n", {
    space: "dev",
    base: JSON.stringify(base),
    lock: "7",
  });
  await run("k8s.edit.apply");
  expect(edits.previews.get(uri)).toMatchObject({
    state: "failed",
    at: { line: 3 },
  });
  expect(fake.requests("apply_preview")).toEqual([]);
  expect(open.mock.calls.map(([opened]) => opened)).not.toContain(
    diffUri({ kind: "apply", editor: uri }),
  );
  expect(edits.copies.get(uri)?.text).toBe("data:\n  a: [1, 2\n");
});

test("a manifest of two documents stays in the editor, with the line of the second and nothing sent", async () => {
  const { fake, edits, open, uri, run } = await setupEdit(editing());
  const text = `${EDITED}---\n${EDITED}`;
  edits.copies.edit(uri, text, {
    space: "dev",
    base: JSON.stringify(base),
    lock: "7",
  });
  await run("k8s.edit.apply");
  expect(edits.previews.get(uri)).toMatchObject({
    state: "failed",
    at: { line: 8 },
  });
  expect(fake.requests("apply_preview")).toEqual([]);
  expect(open.mock.calls.map(([opened]) => opened)).not.toContain(
    diffUri({ kind: "apply", editor: uri }),
  );
  expect(edits.copies.get(uri)?.text).toBe(text);
});

test("Keep mine sends the old base, the new lock and the object at that lock", async () => {
  const { fake, edits, uri, run } = await setupEdit(editing());
  fake.reply("apply_preview", ({ opened }) =>
    opened?.locked === undefined ? ANSWERS.stale : ready(),
  );
  const theirs = {
    ...base,
    metadata: { ...base.metadata, resourceVersion: "9" },
    data: { a: "0", b: "theirs" },
  };
  edits.copies.see(uri, JSON.stringify(theirs), false);
  expect(edits.copies.serverChanged(uri)).toBe(true);

  await run("k8s.edit.apply");
  expect(edits.previews.get(uri)).toMatchObject({ answer: { state: "stale" } });
  const sent = () => fake.requests("apply_preview");
  expect(sent()[0]?.opened).toMatchObject({ lock: "7", base });
  expect(sent()[0]?.opened?.locked).toBeUndefined();

  await run("k8s.edit.keepMine");
  expect(sent()).toHaveLength(2);
  expect(sent()[1]?.opened).toMatchObject({
    lock: "9",
    base,
    locked: theirs,
  });
  expect(edits.copies.get(uri)?.text).toBe(EDITED);
  expect(edits.copies.serverChanged(uri)).toBe(false);
});

test("Force and Drop my change ask for a new preview with their choice, as the engine answers them, and Dismiss clears the bar", async () => {
  const { fake, edits, uri, run } = await setupEdit(editing());
  fake.reply("apply_preview", ({ force, drop }) =>
    force
      ? ready()
      : drop.length > 0
        ? { state: "unchanged", ignored: [] }
        : ANSWERS.conflicts,
  );
  const sent = () => fake.requests("apply_preview");
  await run("k8s.edit.apply");
  await run("k8s.edit.force");
  expect(sent()[1]).toMatchObject({ force: true, drop: [] });
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "ready" },
    forced: true,
  });

  await run("k8s.edit.apply");
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "conflicts" },
  });
  await run("k8s.edit.dropMine");
  expect(sent()[3]).toMatchObject({
    force: false,
    drop: [".spec.replicas", ".metadata.labels.team"],
  });
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "unchanged" },
    dropped: [".spec.replicas", ".metadata.labels.team"],
  });
  expect(edits.copies.get(uri)?.text).toBe(EDITED);
  await run("k8s.edit.dismiss");
  expect(edits.previews.get(uri)).toBeUndefined();
});

test("Delete and recreate plans by the preview's id and asks first, as it destroys", async () => {
  const fake = createFake();
  fake.action(
    plan({
      friction: { kind: "confirm" },
      destructive: true,
      confirm: "Delete and recreate configmap settings",
    }),
  );
  const { workbench, edits, uri, run } = await setupEdit(fake);
  fake.reply("apply_preview", ANSWERS.recreate);
  await run("k8s.edit.apply");
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "immutable" },
  });
  const done = run("k8s.edit.recreate");
  await vi.waitFor(() => {
    expect(workbench.operations.asking).toBeDefined();
  });
  expect(workbench.operations.asking?.plan).toMatchObject({
    destructive: true,
    confirm: "Delete and recreate configmap settings",
  });
  expect(fake.requests("command_plan")).toEqual([
    { action: "apply", space: "dev", preview: ANSWERS.recreate.recreate },
  ]);
  workbench.operations.asking?.confirm(undefined);
  await done;
  await vi.waitFor(() => {
    expect(edits.copies.get(uri)).toBeUndefined();
  });
  expect(edits.copies.held(uri)).toBe(EDITED);
});

test("Cancel, a failed run and a stopped run clear the preview, which the plan took, and close its diff", async () => {
  const fake = editing({ kind: "confirm" });
  const { workbench, edits, close, uri, run } = await setupEdit(
    fake,
    "staging",
  );
  const diff = diffUri({ kind: "apply", editor: uri });
  await run("k8s.edit.apply");
  const cancelled = run("k8s.edit.confirm");
  await vi.waitFor(() => {
    expect(workbench.operations.asking).toBeDefined();
  });
  workbench.operations.asking?.cancel();
  await cancelled;
  expect(fake.requests("command_cancel")).toEqual([1]);
  expect(edits.previews.get(uri)).toBeUndefined();
  expect(close).toHaveBeenCalledWith(diff);
  expect(edits.copies.get(uri)).toBeDefined();

  for (const state of ["failed", "stopped"] as const) {
    await run("k8s.edit.apply");
    expect(edits.previews.get(uri)).toBeDefined();
    vi.spyOn(workbench.operations, "run").mockResolvedValueOnce({ state });
    await run("k8s.edit.confirm");
    expect(edits.previews.get(uri), state).toBeUndefined();
    expect(edits.copies.get(uri), state).toBeDefined();
  }
});

test("text typed while the plan runs stays, and the copy is not ended as if it was applied", async () => {
  const { workbench, edits, uri, run } = await setupEdit(editing());
  await run("k8s.edit.apply");
  const typed = `${EDITED}# typed after Apply\n`;
  const real = workbench.operations.run.bind(workbench.operations);
  vi.spyOn(workbench.operations, "run").mockImplementation((request, look) => {
    edits.copies.edit(uri, typed, {
      space: "dev",
      base: JSON.stringify(base),
      lock: "7",
    });
    return real(request, look);
  });
  await run("k8s.edit.confirm");
  await vi.waitFor(() => {
    expect(edits.previews.get(uri)).toBeUndefined();
  });
  expect(edits.copies.get(uri)?.text).toBe(typed);
  expect(edits.copies.held(uri)).toBeUndefined();
});

test("another target context ends the preview and its diff, which named the old one", async () => {
  const { workbench, edits, close } = await setupEdit(editing(), "dev");
  const manifest = "twigo://dev/manifest/7";
  edits.copies.write(
    manifest,
    "dev",
    "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fresh\n  namespace: default\n",
  );
  const pick = vi.spyOn(workbench.quickAccess, "pick");
  const lookup = () => editLookup(edits, manifest, workbench.keys.lookup(null));
  const execute = (id: string) =>
    workbench.commands.execute(id, lookup(), { uri: manifest });
  pick.mockResolvedValueOnce({ id: "dev", label: "dev" });
  await execute("k8s.edit.apply");
  expect(edits.previews.get(manifest)).toMatchObject({
    answer: { state: "ready" },
    subject: { space: "dev" },
  });

  pick.mockResolvedValueOnce({ id: "staging", label: "staging" });
  await execute("k8s.manifest.target");
  expect(edits.copies.get(manifest)?.target).toBe("staging");
  expect(edits.previews.get(manifest)).toBeUndefined();
  expect(close).toHaveBeenCalledWith(
    diffUri({ kind: "apply", editor: manifest }),
  );

  pick.mockResolvedValueOnce({ id: "staging", label: "staging" });
  await execute("k8s.edit.apply");
  pick.mockClear();
  await execute("k8s.manifest.target");
  expect(edits.previews.get(manifest)).toMatchObject({ state: "answered" });
});

test("a new manifest of a namespaced kind takes the one namespace its target shows, in its text and in the preview", async () => {
  const { fake, edits, manifest, execute } = await setupManifest(editing(), [
    "payments",
  ]);
  await execute("k8s.edit.apply");

  const filled = BARE.replace(
    "  name: fresh\n",
    "  name: fresh\n  namespace: payments\n",
  );
  expect(edits.copies.get(manifest)?.text).toBe(filled);
  expect(edits.previews.get(manifest)).toMatchObject({
    state: "answered",
    subject: { space: "dev", text: filled },
    answer: { state: "ready" },
  });
  expect(fake.requests("apply_preview")[0]?.edited).toMatchObject({
    metadata: { name: "fresh", namespace: "payments" },
  });
});

test("a target that shows all the namespaces or several leaves the manifest to the core's refusal", async () => {
  for (const namespaces of [[], ["payments", "search"]]) {
    const fake = editing();
    const { edits, manifest, execute } = await setupManifest(fake, namespaces);
    fake.refuse("apply_preview", "apply.no-namespace");
    await execute("k8s.edit.apply");
    expect(edits.copies.get(manifest)?.text, namespaces.join()).toBe(BARE);
    expect(edits.previews.get(manifest), namespaces.join()).toMatchObject({
      state: "failed",
      error: { code: "apply.no-namespace" },
    });
  }
});

test("a cluster-scoped kind and a kind the target does not list are not filled", async () => {
  const fake = editing();
  const { edits, manifest, execute } = await setupManifest(fake, ["payments"]);
  const scoped = "apiVersion: v1\nkind: Namespace\nmetadata:\n  name: fresh\n";
  edits.copies.write(manifest, "dev", scoped);
  await execute("k8s.edit.apply");
  expect(edits.copies.get(manifest)?.text).toBe(scoped);
  expect(edits.previews.get(manifest)).toMatchObject({
    answer: { state: "ready" },
  });

  const unknown = "apiVersion: v1\nkind: Gadget\nmetadata:\n  name: fresh\n";
  edits.copies.write(manifest, "dev", unknown);
  fake.refuse("apply_preview", "apply.kind-not-served");
  await execute("k8s.edit.apply");
  expect(edits.copies.get(manifest)?.text).toBe(unknown);
  expect(edits.previews.get(manifest)).toMatchObject({
    state: "failed",
    error: { code: "apply.kind-not-served" },
  });
});

test("a target whose discovery has no list, as one not shown has none, is not filled and the core answers", async () => {
  const fake = editing();
  const { edits, manifest, execute } = await setupManifest(
    fake,
    ["payments"],
    "staging",
  );
  fake.refuse("apply_preview", "apply.no-namespace");
  await execute("k8s.edit.apply");
  expect(edits.copies.get(manifest)?.text).toBe(BARE);
  expect(edits.previews.get(manifest)).toMatchObject({
    state: "failed",
    error: { code: "apply.no-namespace" },
  });
});

test("a retarget after the fill keeps the namespace written, whatever the new target shows", async () => {
  const { fake, workbench, edits, discovery, manifest, pick, execute } =
    await setupManifest(editing(), ["payments"]);
  await execute("k8s.edit.apply");
  const filled = edits.copies.get(manifest)?.text;
  expect(filled).toContain("namespace: payments\n");

  workbench.spaces.update("staging", (state) => ({
    ...state,
    namespaces: ["search"],
  }));
  workbench.spaces.select("staging");
  await discovery.resources("staging");
  pick.mockResolvedValue({ id: "staging", label: "staging" });
  await execute("k8s.manifest.target");
  await execute("k8s.edit.apply");
  expect(edits.copies.get(manifest)?.text).toBe(filled);
  const sent = fake.requests("apply_preview");
  expect(sent[sent.length - 1]?.edited).toMatchObject({
    metadata: { namespace: "payments" },
  });
});

test("an empty manifest has no target context to change, a manifest with text has", async () => {
  const { workbench, edits } = await setupEdit(editing(), "dev");
  const manifest = "twigo://dev/manifest/8";
  const offered = () =>
    workbench
      .actions(
        "edit/toolbar",
        editLookup(edits, manifest, workbench.keys.lookup(null)),
        { uri: manifest },
      )
      .flat()
      .map(({ id }) => id);
  expect(offered()).not.toContain("k8s.manifest.target");
  edits.copies.write(manifest, "dev", "kind: ConfigMap\n");
  expect(offered()).toContain("k8s.manifest.target");
});

test("New Manifest opens a tab that names the space shown, numbered within it", async () => {
  const { workbench, open } = await setupEdit(editing(), "dev");
  const create = () =>
    workbench.commands.execute("k8s.manifest.new", workbench.keys.lookup(null));
  await create();
  await create();
  workbench.spaces.select("staging");
  await create();
  expect(open.mock.calls.map(([uri]) => uri)).toEqual([
    "twigo://dev/manifest/1",
    "twigo://dev/manifest/2",
    "twigo://staging/manifest/1",
  ]);
});

test("a new manifest has no object on the server to compare with, reload or keep its text against", async () => {
  const { workbench, edits, uri } = await setupEdit(editing(), "dev");
  const manifest = "twigo://dev/manifest/9";
  edits.copies.write(manifest, "dev", "kind: ConfigMap\n");
  const lookup = (editor: string) =>
    editLookup(edits, editor, workbench.keys.lookup(null));
  const offered = (editor: string) =>
    workbench
      .actions("commandPalette", lookup(editor))
      .flat()
      .map(({ id }) => id);
  for (const id of [
    "k8s.edit.compareServer",
    "k8s.edit.reload",
    "k8s.edit.keepMine",
  ]) {
    expect(offered(manifest), id).not.toContain(id);
    expect(offered(uri), id).toContain(id);
    expect(
      await workbench.commands.execute(id, lookup(manifest), {
        uri: manifest,
      }),
      id,
    ).toBe(false);
  }
  expect(edits.copies.get(manifest)?.text).toBe("kind: ConfigMap\n");
});

test("a preview that a newer one or a clear replaced while it was asked opens nothing", async () => {
  const { fake, edits, open, uri, run } = await setupEdit(editing());
  const asking = fake.hold("apply_preview");
  const diff = diffUri({ kind: "apply", editor: uri });
  const abandoned = run("k8s.edit.apply");
  await vi.waitFor(() => {
    expect(edits.previews.get(uri)).toMatchObject({ state: "running" });
  });
  open.mockClear();
  edits.previews.clear(uri);
  asking.release(ready());
  await abandoned;
  expect(open).not.toHaveBeenCalled();
  expect(edits.previews.get(uri)).toBeUndefined();

  fake.reply("apply_preview", ready());
  await run("k8s.edit.apply");
  expect(open).toHaveBeenCalledWith(diff, { preserveFocus: true });
});

test("an answer that comes after the person left the space stays with its editor, which offers to show it", async () => {
  const fake = editing();
  const { workbench, edits, open, uri, run } = await setupEdit(fake);
  const asking = fake.hold("apply_preview");
  const diff = diffUri({ kind: "apply", editor: uri });
  const asked = run("k8s.edit.apply");
  await vi.waitFor(() => {
    expect(edits.previews.get(uri)).toMatchObject({ state: "running" });
  });
  workbench.spaces.select("staging");
  open.mockClear();
  asking.release(ready());
  await asked;
  expect(open).not.toHaveBeenCalled();
  expect(edits.previews.get(uri)).toMatchObject({
    answer: { state: "ready" },
    shown: false,
  });

  workbench.spaces.select("dev");
  const keys = editLookup(edits, uri, workbench.keys.lookup(null));
  expect(keys("edit.unshown")).toBe(true);
  expect(keys("edit.applicable")).toBe(false);
  const operation = vi.spyOn(workbench.operations, "run");
  await run("k8s.edit.confirm");
  expect(operation).not.toHaveBeenCalled();
  expect(
    workbench
      .actions("commandPalette", keys)
      .flat()
      .map(({ id }) => id),
  ).not.toContain("k8s.edit.confirm");
  await run("k8s.edit.show");
  expect(open).toHaveBeenCalledWith(diff);
  expect(edits.previews.get(uri)).toMatchObject({ shown: true });
  expect(
    editLookup(edits, uri, workbench.keys.lookup(null))("edit.unshown"),
  ).toBe(false);
  expect(
    editLookup(edits, uri, workbench.keys.lookup(null))("edit.applicable"),
  ).toBe(true);
});

test("a plan done in another space than its editor's ends the copy and opens nothing", async () => {
  const { workbench, edits, open, uri, run } = await setupEdit(
    editing(),
    "dev",
  );
  await run("k8s.edit.apply");
  open.mockClear();
  vi.spyOn(workbench.operations, "run").mockImplementationOnce(() => {
    workbench.spaces.select("staging");
    return Promise.resolve({ state: "done" });
  });
  await run("k8s.edit.confirm");
  expect(edits.copies.get(uri)).toBeUndefined();
  expect(edits.copies.held(uri)).toBe(EDITED);
  expect(open).not.toHaveBeenCalled();
});

const MANIFEST =
  "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fresh\n  namespace: default\ndata:\n  a: '1'\n";

test("a manifest applied to another context stays, and a toast says what was made where and goes there, though the context was not visited", async () => {
  const fake = editing();
  const { workbench, edits, open, close } = await setupEdit(fake, "dev");
  fake.reply("apply_preview", ready({ live: null }));
  const manifest = "twigo://dev/manifest/3";
  edits.copies.write(manifest, "dev", MANIFEST);
  vi.spyOn(workbench.quickAccess, "pick").mockResolvedValue({
    id: "staging",
    label: "staging",
  });
  const toast = vi.spyOn(notify, "success");
  vi.spyOn(workbench.operations, "run").mockResolvedValue({ state: "done" });
  const execute = (id: string) =>
    workbench.commands.execute(
      id,
      editLookup(edits, manifest, workbench.keys.lookup(null)),
      { uri: manifest },
    );
  await execute("k8s.edit.apply");
  expect(edits.previews.get(manifest)).toMatchObject({
    subject: { space: "staging" },
  });
  open.mockClear();
  close.mockClear();
  await execute("k8s.edit.confirm");

  expect(edits.copies.get(manifest)?.text).toBe(MANIFEST);
  expect(close).not.toHaveBeenCalledWith(manifest);
  expect(
    open.mock.calls.some(([opened]) =>
      opened.includes("twigo://staging/object"),
    ),
  ).toBe(false);
  const [message, options] =
    toast.mock.calls[toast.mock.calls.length - 1] ?? [];
  expect(message).toBe("Created ConfigMap default/fresh in staging");
  expect(options?.action?.label).toBe("Open in staging");
  expect(workbench.spaces.active?.id).toBe("dev");
  expect(options?.tile).toMatchObject({
    props: { space: { id: "staging" }, size: "sm" },
  });

  options?.action?.run();
  expect(workbench.spaces.active?.id).toBe("staging");
  await vi.waitFor(() => {
    expect(open).toHaveBeenCalledWith(
      "twigo://staging/object//v1/configmaps/default/fresh",
      { preserveFocus: true },
    );
  });
});

test("the toast of a manifest says it updated an object that existed, and names a kind the context does not serve instead of opening it", async () => {
  const fake = editing();
  const { workbench, edits, discovery, open } = await setupEdit(
    fake,
    "staging",
  );
  const answers = [
    ready({ live: null }),
    ready({ live: { data: { a: "1" } } }),
    ready({ live: null }),
  ];
  fake.reply("apply_preview", () => answers.shift() ?? ready());
  const manifest = "twigo://staging/manifest/5";
  edits.copies.write(manifest, "staging", MANIFEST);
  vi.spyOn(workbench.quickAccess, "pick").mockResolvedValue({
    id: "dev",
    label: "dev",
  });
  const toast = vi.spyOn(notify, "success");
  const execute = (id: string) =>
    workbench.commands.execute(
      id,
      editLookup(edits, manifest, workbench.keys.lookup(null)),
      { uri: manifest },
    );
  const said = () => toast.mock.calls[toast.mock.calls.length - 1]?.[0];
  await execute("k8s.edit.apply");
  await execute("k8s.edit.confirm");
  expect(said()).toBe("Created ConfigMap default/fresh in dev");
  await execute("k8s.edit.apply");
  expect(edits.previews.get(manifest)).toMatchObject({
    answer: { state: "ready", live: { data: { a: "1" } } },
  });
  await execute("k8s.edit.confirm");
  expect(said()).toBe("Updated ConfigMap default/fresh in dev");
  expect(edits.copies.get(manifest)?.text).toBe(MANIFEST);

  const lease =
    "apiVersion: coordination.k8s.io/v1\nkind: Lease\nmetadata:\n  name: w\n  namespace: default\n";
  edits.copies.write(manifest, "staging", lease);
  await execute("k8s.edit.apply");
  await execute("k8s.edit.confirm");
  const [message, options] =
    toast.mock.calls[toast.mock.calls.length - 1] ?? [];
  expect(message).toBe("Created Lease default/w in dev");
  const warning = vi.spyOn(notify, "warning");
  vi.spyOn(discovery, "resources").mockResolvedValue([]);
  open.mockClear();
  options?.action?.run();
  await vi.waitFor(() => {
    expect(warning).toHaveBeenCalledWith(
      "dev does not serve Lease",
      expect.anything(),
    );
  });
  expect(warning.mock.lastCall?.[1]?.tile).toMatchObject({
    props: { space: { id: "dev" } },
  });
  expect(open).not.toHaveBeenCalled();
});

test("a manifest whose plan ended after the person left its space opens the object it made there, and closes its tabs for that space", async () => {
  const { workbench, edits, discovery, open, close } = await setupEdit(
    editing(),
    "dev",
  );
  await discovery.resources("dev");
  const manifest = "twigo://dev/manifest/6";
  edits.copies.write(manifest, "dev", MANIFEST);
  vi.spyOn(workbench.quickAccess, "pick").mockResolvedValue({
    id: "dev",
    label: "dev",
  });
  const execute = (id: string) =>
    workbench.commands.execute(
      id,
      editLookup(edits, manifest, workbench.keys.lookup(null)),
      { uri: manifest },
    );
  await execute("k8s.edit.apply");
  open.mockClear();
  close.mockClear();
  vi.spyOn(workbench.operations, "run").mockImplementationOnce(() => {
    workbench.spaces.select("staging");
    return Promise.resolve({ state: "done" });
  });
  await execute("k8s.edit.confirm");

  expect(edits.copies.get(manifest)).toBeUndefined();
  expect(close).toHaveBeenCalledWith(
    diffUri({ kind: "apply", editor: manifest }),
  );
  await vi.waitFor(() => {
    expect(open).toHaveBeenCalledWith(
      "twigo://dev/object//v1/configmaps/default/fresh",
      { preserveFocus: true },
    );
  });
  expect(close).toHaveBeenCalledWith(manifest);
});

test("a manifest applied to its own context opens the object it made and ends", async () => {
  const { workbench, edits, discovery, open, close } = await setupEdit(
    editing(),
    "dev",
  );
  await discovery.resources("dev");
  const manifest = "twigo://dev/manifest/4";
  edits.copies.write(manifest, "dev", MANIFEST);
  vi.spyOn(workbench.quickAccess, "pick").mockResolvedValue({
    id: "dev",
    label: "dev",
  });
  const execute = (id: string) =>
    workbench.commands.execute(
      id,
      editLookup(edits, manifest, workbench.keys.lookup(null)),
      { uri: manifest },
    );
  await execute("k8s.edit.apply");
  await execute("k8s.edit.confirm");
  expect(edits.copies.get(manifest)).toBeUndefined();
  await vi.waitFor(() => {
    expect(open).toHaveBeenCalledWith(
      "twigo://dev/object//v1/configmaps/default/fresh",
      { preserveFocus: true },
    );
  });
  expect(close).toHaveBeenCalledWith(manifest);
});

test("a diff tab acts on the edit it shows, ⌘S stays off it, and the palette's Apply is there", async () => {
  const { workbench, edits, uri, run } = await setupEdit(editing(), "dev");
  await run("k8s.edit.apply");
  const diff = diffUri({ kind: "apply", editor: uri });
  vi.spyOn(workbench.editors, "active", "get").mockReturnValue(diff);
  workbench.editors.changes.emit();
  const lookup = workbench.keys.lookup(null);
  expect(lookup("edit.applicable")).toBe(true);
  expect(lookup("edit.dirty")).toBe(true);
  const palette = workbench
    .actions("commandPalette", lookup)
    .flat()
    .map(({ id }) => id);
  expect(palette).toContain("k8s.edit.confirm");

  const operation = vi.spyOn(workbench.operations, "run");
  await workbench.commands.execute("k8s.edit.confirm", lookup);
  expect(operation).toHaveBeenCalledTimes(1);
  expect(edits.copies.get(uri)).toBeUndefined();

  expect(
    JSON.stringify(workbench.keybindings.primary("k8s.edit.apply")?.when),
  ).toContain('{"op":"!=","key":"editor.type","value":"kube.diff"}');
});

test("a bar's action gives the focus back to the editor, while an answer and a plan that end come on their own and take it from the page only", async () => {
  const { fake, edits, open, uri, run } = await setupEdit(editing());
  fake.reply("apply_preview", ANSWERS.stale);
  const focus = vi.spyOn(edits.copies, "focus");
  await run("k8s.edit.apply");
  expect(open).toHaveBeenLastCalledWith(uri, { preserveFocus: true });
  expect(focus).not.toHaveBeenCalled();
  await run("k8s.edit.dismiss");
  expect(open).toHaveBeenLastCalledWith(uri, { preserveFocus: false });
  expect(focus).toHaveBeenCalledWith(uri);
  focus.mockClear();
  await run("k8s.edit.discard");
  expect(open).toHaveBeenLastCalledWith(uri, { preserveFocus: false });
  expect(focus).toHaveBeenCalledWith(uri);

  const answered = await setupEdit(editing());
  const afterDiff = vi.spyOn(answered.edits.copies, "focus");
  await answered.run("k8s.edit.apply");
  await answered.run("k8s.edit.confirm");
  expect(answered.open).toHaveBeenLastCalledWith(answered.uri, {
    preserveFocus: true,
  });
  expect(afterDiff).not.toHaveBeenCalled();
});
