import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { editor, Uri } from "monaco-editor/editor";
import { createFake } from "@twigo/protocol/testing";
import { inWorkbench } from "@twigo/workbench/testing";
import { BARE } from "../../test/edits";
import { setupManifest } from "../../test/fake";
import { ManifestEditor } from "./ManifestEditor";

vi.mock("@twigo/workbench/monaco", async () => {
  const monaco = await import("monaco-editor/editor");
  return {
    editor: {
      ...monaco.editor,
      create: (host: HTMLElement, options: object) =>
        monaco.editor.create(host, { ...options, overviewRulerLanes: 0 }),
    },
    KeyCode: monaco.KeyCode,
    MarkerSeverity: monaco.MarkerSeverity,
    Uri: monaco.Uri,
    textOptions: () => ({}),
  };
});

vi.mock("./monaco", async () => ({
  ...(await import("@twigo/workbench/monaco")),
  setSchema: () => Promise.resolve(undefined),
}));

afterEach(cleanup);

function manifesting() {
  const fake = createFake();
  fake.reply("schema_get", "{}");
  return setupManifest(fake, ["payments"]);
}

test("in a mounted editor the fill is one step of undo that leaves the cursor on its text, and the copy holds what the model does", async () => {
  const { workbench, edits, discovery, manifest, execute } =
    await manifesting();
  render(
    <ManifestEditor uri={manifest} edits={edits} discovery={discovery} />,
    {
      wrapper: inWorkbench(workbench),
    },
  );
  const model = await vi.waitFor(() => {
    const found = editor.getModel(
      Uri.from({ scheme: "twigo-edit", path: `/${manifest}` }),
    );
    if (!found) throw new Error("no model yet");
    return found;
  });
  const view = editor
    .getEditors()
    .find((candidate) => candidate.getModel() === model);
  view?.setPosition({ lineNumber: 6, column: 3 });
  expect(model.getValue()).toBe(BARE);

  await execute("k8s.edit.apply");

  const filled = BARE.replace(
    "  name: fresh\n",
    "  name: fresh\n  namespace: payments\n",
  );
  expect(model.getValue()).toBe(filled);
  expect(edits.copies.get(manifest)?.text).toBe(filled);
  expect(view?.getPosition()).toMatchObject({ lineNumber: 7, column: 3 });

  await model.undo();
  expect(model.getValue()).toBe(BARE);
  expect(model.canUndo()).toBe(false);
  expect(edits.copies.get(manifest)?.text).toBe(BARE);
  expect(view?.getPosition()).toMatchObject({ lineNumber: 6, column: 3 });
});

test("an editor that is not mounted takes the fill in its model too, so the view it gets later shows it", async () => {
  const { workbench, edits, manifest, execute } = await manifesting();
  const model = editor.createModel(BARE, "yaml");
  workbench.buffers.buffer(manifest, () => ({ model, view: null }));

  await execute("k8s.edit.apply");

  expect(model.getValue()).toContain("  namespace: payments\n");
  expect(edits.copies.get(manifest)?.text).toBe(model.getValue());
  await model.undo();
  expect(model.getValue()).toBe(BARE);
  workbench.buffers.closed(manifest);
});
