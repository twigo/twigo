import { act, cleanup, render } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { EditorShownContext } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import * as stand from "../../../workbench/test/monaco";
import type { StandInModel, StandInView } from "../../../workbench/test/monaco";
import YamlEditor from "./YamlEditor";

interface Decoration {
  readonly range: {
    readonly startLineNumber: number;
    readonly startColumn: number;
    readonly endLineNumber: number;
    readonly endColumn: number;
  };
  readonly options: { readonly inlineClassName: string };
}

interface YamlView extends StandInView {
  readonly decorations: Decoration[][];
  line: number;
  moved: (() => void) | undefined;
}

const views = () => stand.views as YamlView[];

const monaco = vi.hoisted(() => async () => {
  const standing = await import("../../../workbench/test/monaco");
  const dispose = () => ({ dispose: () => undefined });
  const made = standing.monaco();
  return {
    ...made,
    setSchema: () => Promise.resolve(undefined),
    editor: {
      ...made.editor,
      create: (host: HTMLElement, options: { model: StandInModel }) =>
        Object.assign(standing.create(host, options), {
          line: 1,
          moved: undefined as (() => void) | undefined,
          decorations: [] as Decoration[][],
          updateOptions: () => undefined,
          createDecorationsCollection(initial: Decoration[]) {
            this.decorations.push(initial);
            return {
              set: (next: Decoration[]) => this.decorations.push(next),
            };
          },
          getPosition() {
            return { lineNumber: this.line, column: 1 };
          },
          onDidChangeCursorPosition(listener: () => void) {
            this.moved = listener;
            return dispose();
          },
          onKeyDown: dispose,
          onDidCompositionStart: dispose,
          onDidCompositionEnd: dispose,
        }),
    },
  };
});

vi.mock("./monaco", monaco);
vi.mock("@twigo/workbench/monaco", monaco);

afterEach(() => {
  cleanup();
  stand.reset();
});

const URI = "twigo://dev/object//v1/configmaps/default/settings";

async function editorBuffers() {
  const workbench = await testWorkbench();
  return workbench.buffers;
}

test("the model and the view's state outlive the view that shows them, until the editor closes", async () => {
  const buffers = await editorBuffers();
  const first = render(<YamlEditor uri={URI} text="a: 1" buffers={buffers} />);
  const [model] = stand.models;
  const [shown] = views();
  if (!model || !shown) throw new Error("no editor was made");
  shown.cursor = 42;
  first.unmount();
  expect(shown.disposed).toBe(true);
  expect(model.disposed).toBe(false);

  render(<YamlEditor uri={URI} text="a: 1" buffers={buffers} />);
  expect(stand.models).toHaveLength(1);
  expect(views()[1]?.model).toBe(model);
  expect(views()[1]?.cursor).toBe(42);

  buffers.closed(URI);
  expect(model.disposed).toBe(true);
});

test("completion rises as a key is typed, which YAML tokenizes as a string, and offers no words of the document", () => {
  render(<YamlEditor uri="details:1" text="a: 1" readOnly />);
  expect(stand.options[0]).toMatchObject({
    quickSuggestions: { strings: true },
    wordBasedSuggestions: "off",
  });
});

test("a viewer without buffers keeps nothing of its own", () => {
  render(<YamlEditor uri="details:1" text="a: 1" readOnly />).unmount();
  expect(stand.models.map(({ disposed }) => disposed)).toEqual([true]);
});

test("a text that comes from outside replaces the model's and leaves the cursor where it was", async () => {
  const buffers = await editorBuffers();
  const view = render(<YamlEditor uri={URI} text="a: 1" buffers={buffers} />);
  const [shown] = views();
  if (!shown) throw new Error("no editor was made");
  shown.cursor = 7;
  view.rerender(<YamlEditor uri={URI} text="a: 2" buffers={buffers} />);
  expect(stand.models[0]?.value).toBe("a: 2");
  expect(shown.cursor).toBe(7);
});

test("an edit in the editor reaches onChange with the text, and a text set from outside does not", async () => {
  const buffers = await editorBuffers();
  const onChange = vi.fn();
  const view = render(
    <YamlEditor uri={URI} text="a: 1" buffers={buffers} onChange={onChange} />,
  );
  const [model] = stand.models;
  if (!model) throw new Error("no editor was made");

  act(() => {
    model.edit("a: 2");
  });
  expect(onChange).toHaveBeenCalledTimes(1);
  expect(onChange).toHaveBeenLastCalledWith("a: 2");

  view.rerender(
    <YamlEditor uri={URI} text="a: 3" buffers={buffers} onChange={onChange} />,
  );
  expect(model.value).toBe("a: 3");
  expect(onChange).toHaveBeenCalledTimes(1);
});

test("a focus asked of the editor goes to its view now, or to the one it gets, and a view replaced while it holds the focus hands it on", async () => {
  const workbench = await testWorkbench();
  const { buffers } = workbench;
  const { focus } = workbench.editors;
  const yaml = (readOnly = false) => (
    <YamlEditor
      uri={URI}
      text="a: 1"
      buffers={buffers}
      focus={focus}
      readOnly={readOnly}
    />
  );
  focus.request(URI);
  const first = render(yaml());
  expect(views()[0]?.focused).toBe(true);
  first.rerender(yaml(true));
  expect(views()[0]?.disposed).toBe(true);
  expect(views()[1]?.focused).toBe(true);

  first.unmount();
  const third = render(yaml());
  expect(views()[2]?.focused).toBe(false);
  focus.request(URI);
  expect(views()[2]?.focused).toBe(true);

  third.unmount();
  render(yaml());
  expect(views()[3]?.focused).toBe(false);
});

test("a viewer with no focus registry is no editor's target", async () => {
  const workbench = await testWorkbench();
  render(<YamlEditor uri={URI} text="a: 1" buffers={workbench.buffers} />);
  workbench.editors.focus.request(URI);
  expect(views()[0]?.focused).toBe(false);
});

test("an editor that is not on screen has no view, so a key typed into the one that is cannot reach its text", async () => {
  const buffers = await editorBuffers();
  const OTHER = "twigo://dev/object//v1/configmaps/default/other";
  const shown = (uri: string, on: boolean) => (
    <EditorShownContext.Provider value={on}>
      <YamlEditor uri={uri} text="a: 1" buffers={buffers} />
    </EditorShownContext.Provider>
  );
  const a = render(shown(URI, true));
  const [view] = views();
  view?.focus();
  a.rerender(shown(URI, false));
  expect(view?.disposed).toBe(true);
  render(shown(OTHER, true));
  views()[1]?.focus();

  stand.type("typed");

  expect(stand.models.map(({ value }) => value)).toEqual(["a: 1", "a: 1typed"]);
  expect(stand.models.map(({ disposed }) => disposed)).toEqual([false, false]);

  a.rerender(shown(URI, true));
  expect(views()[2]?.model).toBe(stand.models[0]);
});

test("the path shows on opening and follows the cursor and an edit, as the decorations do", () => {
  const before = "kind: Pod\nmetadata:\n  name: web\n";
  const after = `${before}  managedFields:\n    - manager: kubectl\nspec:\n  a: 1\n`;
  const { container } = render(
    <YamlEditor uri="details:2" text={before} readOnly />,
  );
  const [model] = stand.models;
  const [view] = views();
  if (!model || !view) throw new Error("no editor was made");
  const landmarks = () =>
    view.decorations[view.decorations.length - 1]?.map(
      ({ range: r, options }) => [
        options.inlineClassName,
        r.startLineNumber,
        r.startColumn,
        r.endLineNumber,
        r.endColumn,
      ],
    );
  const shown = () => container.querySelector("[title]")?.getAttribute("title");

  expect(shown()).toBe("kind");
  expect(landmarks()).toEqual([
    ["twigo-yaml-top-key", 1, 1, 1, 5],
    ["twigo-yaml-top-key", 2, 1, 2, 9],
  ]);
  act(() => {
    view.line = 7;
    view.moved?.();
  });
  expect(shown()).toBe("");

  act(() => {
    model.edit(after);
  });

  expect(landmarks()).toEqual([
    ["twigo-yaml-top-key", 1, 1, 1, 5],
    ["twigo-yaml-top-key", 2, 1, 2, 9],
    ["twigo-yaml-top-key", 6, 1, 6, 5],
    ["twigo-yaml-support", 4, 1, 5, 23],
  ]);
  expect(shown()).toBe("spec › a");
});
