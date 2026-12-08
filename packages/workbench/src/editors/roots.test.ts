import { afterEach, expect, test } from "vitest";
import { EditorRoots } from "./roots";

afterEach(() => {
  document.body.replaceChildren();
});

const URI = "twigo://editor/object";

function root(): HTMLElement {
  const element = document.createElement("div");
  element.tabIndex = -1;
  document.body.append(element);
  return element;
}

test("a root asked to take the focus while it is not drawn does not take it when it is drawn later", () => {
  const roots = new EditorRoots();
  roots.focus(URI);
  const element = root();
  roots.attach(URI, element);
  expect(document.activeElement).not.toBe(element);
});

test("an editor that has just come has its root take the focus once it is drawn, and only once", () => {
  const roots = new EditorRoots();
  roots.focusOnceDrawn(URI);
  const first = root();
  const detach = roots.attach(URI, first);
  expect(document.activeElement).toBe(first);
  detach();
  const second = root();
  roots.attach(URI, second);
  expect(document.activeElement).toBe(first);
});

test("a root that is drawn takes the focus at once", () => {
  const roots = new EditorRoots();
  const element = root();
  roots.attach(URI, element);
  roots.focusOnceDrawn(URI);
  expect(document.activeElement).toBe(element);
});

test("an editor that closed before its root was drawn does not take the focus for the next one at its address", () => {
  const roots = new EditorRoots();
  roots.focusOnceDrawn(URI);
  roots.closed(URI);
  const element = root();
  roots.attach(URI, element);
  expect(document.activeElement).not.toBe(element);
});

test("a root that was replaced is not forgotten by the detach of the one before", () => {
  const roots = new EditorRoots();
  const first = root();
  const detach = roots.attach(URI, first);
  const second = root();
  roots.attach(URI, second);
  detach();
  roots.focus(URI);
  expect(document.activeElement).toBe(second);
});
