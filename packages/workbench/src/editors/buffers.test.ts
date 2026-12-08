import { expect, test, vi } from "vitest";
import { testWorkbench } from "../fake";
import { EditorBuffers, type EditorBuffer } from "./buffers";
import { Editors } from "./registry";

const EDITOR = "twigo://prod-eu/object/apps/v1/deployments/default/web";

function fakeBuffer() {
  const dispose = vi.fn();
  const buffer: EditorBuffer = {
    model: { dispose } as unknown as EditorBuffer["model"],
    view: null,
  };
  return { buffer, dispose };
}

test("an editor's buffer is made once and kept for as long as the editor lives", () => {
  const buffers = new EditorBuffers();
  const first = fakeBuffer();
  const make = vi.fn(() => first.buffer);
  expect(buffers.buffer(EDITOR, make)).toBe(first.buffer);
  first.buffer.view = {} as EditorBuffer["view"];
  expect(buffers.buffer(EDITOR, make)).toBe(first.buffer);
  expect(buffers.model(EDITOR)).toBe(first.buffer.model);
  expect(make).toHaveBeenCalledTimes(1);
  expect(first.dispose).not.toHaveBeenCalled();

  buffers.closed(EDITOR);
  expect(first.dispose).toHaveBeenCalledTimes(1);
  expect(buffers.model(EDITOR)).toBeUndefined();
  const second = fakeBuffer();
  expect(buffers.buffer(EDITOR, () => second.buffer)).toBe(second.buffer);
  buffers.closed("twigo://prod-eu/object/apps/v1/deployments/default/other");
  expect(second.dispose).not.toHaveBeenCalled();
});

test("a focus asked of an editor without a view waits for its view, and closing the editor forgets it", () => {
  const buffers = new EditorBuffers();
  const { buffer } = fakeBuffer();
  buffers.buffer(EDITOR, () => buffer);
  const focus = vi.fn();
  buffer.focus = focus;
  buffers.focus(EDITOR);
  expect(focus).toHaveBeenCalledTimes(1);
  expect(buffers.takeFocus(EDITOR)).toBe(false);

  buffer.focus = undefined;
  buffers.focus(EDITOR);
  expect(focus).toHaveBeenCalledTimes(1);
  expect(buffers.takeFocus(EDITOR)).toBe(true);
  expect(buffers.takeFocus(EDITOR)).toBe(false);

  buffers.focus(EDITOR);
  buffers.closed(EDITOR);
  expect(buffers.takeFocus(EDITOR)).toBe(false);

  buffers.focus("twigo:///settings");
  expect(buffers.takeFocus("twigo:///settings")).toBe(true);
});

test("the workbench's buffer of an editor goes as the editor closes", async () => {
  const onClose = vi.spyOn(Editors.prototype, "onClose");
  const workbench = await testWorkbench();
  const { buffer, dispose } = fakeBuffer();
  workbench.buffers.buffer(EDITOR, () => buffer);
  for (const [listener] of onClose.mock.calls) listener(EDITOR);
  expect(dispose).toHaveBeenCalledTimes(1);
  expect(workbench.buffers.model(EDITOR)).toBeUndefined();
  onClose.mockRestore();
});
