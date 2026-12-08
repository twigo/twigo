import { afterEach, expect, test, vi } from "vitest";
import { EditorFocus } from "./focus";

const URI = "twigo://qa/list/v1/pods";

afterEach(() => {
  document.body.replaceChildren();
});

function element(tag = "div"): HTMLElement {
  const made = document.createElement(tag);
  made.tabIndex = 0;
  document.body.append(made);
  return made;
}

test("a target that is drawn takes the focus at once", () => {
  const focus = new EditorFocus();
  const target = element();
  focus.register(URI, target);
  focus.request(URI);
  expect(document.activeElement).toBe(target);
});

test("an editor asked for the focus before it drew its target gets it when it does", () => {
  const focus = new EditorFocus();
  element().focus();
  focus.request(URI);
  const target = element();
  focus.register(URI, target);
  expect(document.activeElement).toBe(target);
});

test("a target drawn after the focus moved on does not take it", () => {
  const focus = new EditorFocus();
  element().focus();
  focus.request(URI);
  const elsewhere = element("input");
  elsewhere.focus();
  focus.register(URI, element());
  expect(document.activeElement).toBe(elsewhere);
});

test("an editor that closed before it drew its target takes no focus", () => {
  const focus = new EditorFocus();
  element().focus();
  focus.request(URI);
  focus.closed(URI);
  const held = document.activeElement;
  focus.register(URI, element());
  expect(document.activeElement).toBe(held);
});

test("a request is honoured once, not again when the target is drawn anew", () => {
  const focus = new EditorFocus();
  element().focus();
  focus.request(URI);
  const unregister = focus.register(URI, element());
  unregister();
  const elsewhere = element("input");
  elsewhere.focus();
  focus.register(URI, element());
  expect(document.activeElement).toBe(elsewhere);
});

test("a view that takes the place of another is asked for the focus, and the one before leaves it alone as it goes", () => {
  const focus = new EditorFocus();
  const first = { focus: vi.fn() };
  const second = { focus: vi.fn() };
  const leave = focus.register(URI, first);
  focus.register(URI, second);
  leave();
  focus.request(URI);
  expect(first.focus).not.toHaveBeenCalled();
  expect(second.focus).toHaveBeenCalledTimes(1);
});

test("a closed editor's target is not asked for the focus, and the editor that takes its URI takes the focus", () => {
  const focus = new EditorFocus();
  const gone = { focus: vi.fn() };
  focus.register(URI, gone);
  focus.closed(URI);
  element().focus();
  focus.request(URI);
  expect(gone.focus).not.toHaveBeenCalled();
  const target = element();
  focus.register(URI, target);
  expect(document.activeElement).toBe(target);
});

test("a request that finds a target unable to take the focus waits for the next registration that can", () => {
  const focus = new EditorFocus();
  element().focus();
  let ready = true;
  const stale = {
    focus: vi.fn(),
    get ready() {
      return ready;
    },
  };
  focus.register(URI, stale);
  ready = false;
  focus.request(URI);
  expect(stale.focus).not.toHaveBeenCalled();
  const target = element();
  focus.register(URI, target);
  expect(document.activeElement).toBe(target);
});
