import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { EditorShownContext } from "@twigo/workbench";
import DiffView from "./DiffView";

interface FakeDiff {
  disposed: boolean;
  restored: unknown;
}

interface FakeViewModel {
  compares: {
    original: { getValue(): string };
    modified: { getValue(): string };
  };
  dispose(): void;
}

interface Options {
  hideUnchangedRegions?: { enabled?: boolean };
  originalAriaLabel?: string;
  modifiedAriaLabel?: string;
}

const fake = vi.hoisted(() => ({
  views: [] as FakeDiff[],
  options: [] as Options[],
  hosts: [] as HTMLElement[],
  content: 0,
  listeners: new Set<() => void>(),
  disposed: [] as string[],
  viewModels: [] as FakeViewModel[],
  given: [] as unknown[],
}));

vi.mock("./monaco", () => ({
  textOptions: () => ({}),
  editor: {
    createModel: (value: string) => ({
      getValue: () => value,
      setValue: () => undefined,
      dispose: () => fake.disposed.push(`model ${value}`),
    }),
    createDiffEditor: (host: HTMLElement, options: Options) => {
      fake.options.push(options);
      fake.hosts.push(host);
      const view = {
        disposed: false,
        restored: undefined as unknown,
        createViewModel: (compares: FakeViewModel["compares"]) => {
          const viewModel = {
            compares,
            dispose: () => fake.disposed.push("view model"),
          };
          fake.viewModels.push(viewModel);
          return viewModel;
        },
        setModel: (model: unknown) => fake.given.push(model),
        saveViewState: () => "where it was",
        restoreViewState(state: unknown) {
          this.restored = state;
        },
        getOriginalEditor: () => ({}),
        getModifiedEditor: () => ({
          getContentHeight: () => fake.content,
          onDidContentSizeChange: (listener: () => void) => {
            fake.listeners.add(listener);
            return { dispose: () => fake.listeners.delete(listener) };
          },
        }),
        dispose() {
          this.disposed = true;
          fake.disposed.push("editor");
        },
      };
      fake.views.push(view);
      return view;
    },
  },
}));

afterEach(() => {
  cleanup();
  fake.views.length = 0;
  fake.options.length = 0;
  fake.hosts.length = 0;
  fake.listeners.clear();
  fake.content = 0;
  fake.disposed.length = 0;
  fake.viewModels.length = 0;
  fake.given.length = 0;
});

const SIDES = { originalLabel: "Before", modifiedLabel: "After" };

const shown = (on: boolean) => (
  <EditorShownContext.Provider value={on}>
    <DiffView {...SIDES} original="a: 1" modified="a: 2" />
  </EditorShownContext.Provider>
);

test("a diff not on screen has no view, and shown again it is where it was", () => {
  const view = render(shown(true));
  view.rerender(shown(false));
  expect(fake.views.map(({ disposed }) => disposed)).toEqual([true]);

  view.rerender(shown(true));
  expect(fake.views).toHaveLength(2);
  expect(fake.views[1]?.restored).toBe("where it was");
});

test("a diff's editor is given the view model made for its texts, not the texts", () => {
  render(<DiffView {...SIDES} original="a: 1" modified="a: 2" />);
  const [viewModel] = fake.viewModels;
  expect(fake.viewModels).toHaveLength(1);
  expect(fake.given).toHaveLength(1);
  expect(fake.given[0]).toBe(viewModel);
  expect(viewModel?.compares.original.getValue()).toBe("a: 1");
  expect(viewModel?.compares.modified.getValue()).toBe("a: 2");
});

test("a diff's view model goes with its editor, before the texts it compares", () => {
  render(<DiffView {...SIDES} original="a: 1" modified="a: 2" />).unmount();
  expect(fake.disposed).toEqual([
    "editor",
    "view model",
    "model a: 1",
    "model a: 2",
  ]);
});

test("a diff names its sides by what its caller says they hold, and anew when that changes", () => {
  const view = render(<DiffView {...SIDES} original="a: 1" modified="a: 2" />);
  view.rerender(
    <DiffView
      original="a: 1"
      modified="a: 2"
      originalLabel="Not on the cluster yet"
      modifiedLabel="After"
    />,
  );
  expect(
    fake.options.map(({ originalAriaLabel, modifiedAriaLabel }) => [
      originalAriaLabel,
      modifiedAriaLabel,
    ]),
  ).toEqual([
    ["Before", "After"],
    ["Not on the cluster yet", "After"],
  ]);
});

test("a diff folds the lines that did not change only when asked to", () => {
  render(<DiffView {...SIDES} original="a: 1" modified="a: 2" />);
  render(
    <DiffView {...SIDES} collapseUnchanged original="a: 1" modified="a: 2" />,
  );
  expect(fake.options.map((options) => options.hideUnchangedRegions)).toEqual([
    { enabled: false },
    { enabled: true },
  ]);
});

test("a diff given a height takes its content's, up to that, and follows the content", () => {
  fake.content = 120;
  const { container, rerender } = render(
    <DiffView {...SIDES} maxHeight={300} original="a: 1" modified="a: 2" />,
  );
  const host = container.firstElementChild as HTMLElement;
  expect(host.style.height).toBe("120px");

  fake.content = 2160;
  for (const listener of fake.listeners) listener();
  expect(host.style.height).toBe("300px");

  fake.content = 54;
  for (const listener of fake.listeners) listener();
  expect(host.style.height).toBe("54px");

  rerender(<DiffView {...SIDES} original="a: 1" modified="a: 2" />);
  expect(fake.listeners.size).toBe(0);
  expect(host.className).toContain("h-full");
  expect(host.style.height).toBe("");
});

test("a diff given no height fills its parent and listens to nothing", () => {
  fake.content = 120;
  const { container } = render(
    <DiffView {...SIDES} original="a: 1" modified="a: 2" />,
  );
  const host = container.firstElementChild as HTMLElement;
  expect(host.style.height).toBe("");
  expect(host.className).toContain("h-full");
  expect(fake.listeners.size).toBe(0);
});
