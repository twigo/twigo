/**
 * Monaco's stand-in for the tests of the editors that draw through
 * `useTextView`: a test mocks its editor's `monaco` module with `monaco()`,
 * adds what is its own, and reads the models and views the editors made from
 * here.
 */

export interface StandInModel {
  value: string;
  version: number;
  disposed: boolean;
  readonly uri: string;
  readonly listeners: Set<() => void>;
  readonly disposing: Set<() => void>;
  getValue(): string;
  getVersionId(): number;
  edit(text: string): void;
  setValue(text: string): void;
  getPositionAt(offset: number): { lineNumber: number; column: number };
  getLineMaxColumn(line: number): number;
  getValueInRange(range: {
    startLineNumber: number;
    endColumn: number;
  }): string;
  onDidChangeContent(listener: () => void): { dispose(): void };
  onWillDispose(listener: () => void): { dispose(): void };
  dispose(): void;
}

export interface StandInView {
  readonly model: StandInModel;
  cursor: number;
  disposed: boolean;
  focused: boolean;
  focus(): void;
  saveViewState(): { cursor: number };
  restoreViewState(state: { cursor: number }): void;
  dispose(): void;
}

export const models: StandInModel[] = [];
export const views: StandInView[] = [];
export const options: object[] = [];

export function reset(): void {
  models.length = 0;
  views.length = 0;
  options.length = 0;
}

/** As Monaco's `type`: the text goes to the first view that says it has the focus. */
export function type(text: string): void {
  const view = views.find(({ disposed, focused }) => focused && !disposed);
  if (view) view.model.value += text;
}

function createModel(
  value: string,
  _language: string,
  uri: string,
): StandInModel {
  const model: StandInModel = {
    value,
    version: 1,
    disposed: false,
    uri,
    listeners: new Set(),
    disposing: new Set(),
    getValue() {
      return this.value;
    },
    getVersionId() {
      return this.version;
    },
    edit(text) {
      this.value = text;
      this.version++;
      for (const listener of [...this.listeners]) listener();
    },
    setValue(text) {
      this.edit(text);
      for (const view of views) {
        if (view.model === this) view.cursor = 0;
      }
    },
    getPositionAt(offset) {
      const before = this.value.slice(0, offset).split("\n");
      return {
        lineNumber: before.length,
        column: (before[before.length - 1]?.length ?? 0) + 1,
      };
    },
    getLineMaxColumn(line) {
      return (this.value.split("\n")[line - 1]?.length ?? 0) + 1;
    },
    getValueInRange({ startLineNumber, endColumn }) {
      const line = this.value.split("\n")[startLineNumber - 1] ?? "";
      return line.slice(0, endColumn - 1);
    },
    onDidChangeContent(listener) {
      this.listeners.add(listener);
      return { dispose: () => this.listeners.delete(listener) };
    },
    onWillDispose(listener) {
      this.disposing.add(listener);
      return { dispose: () => this.disposing.delete(listener) };
    },
    dispose() {
      for (const listener of [...this.disposing]) listener();
      this.disposed = true;
    },
  };
  models.push(model);
  return model;
}

export function create(
  host: HTMLElement,
  made: { model: StandInModel },
): StandInView {
  options.push(made);
  const input = document.createElement("textarea");
  host.append(input);
  const view: StandInView = {
    model: made.model,
    cursor: 0,
    disposed: false,
    focused: false,
    focus() {
      this.focused = true;
      input.focus();
    },
    saveViewState() {
      return { cursor: this.cursor };
    },
    restoreViewState(state) {
      this.cursor = state.cursor;
    },
    dispose() {
      this.disposed = true;
      input.remove();
    },
  };
  views.push(view);
  return view;
}

export function monaco() {
  return {
    MarkerSeverity: { Error: 8 },
    KeyCode: {},
    Uri: { from: ({ path }: { path: string }) => path },
    textOptions: () => ({}),
    editor: {
      setModelMarkers: () => undefined,
      createModel,
      create,
    },
  };
}
