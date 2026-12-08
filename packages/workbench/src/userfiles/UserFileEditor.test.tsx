import { StrictMode } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { IpcError, SETTINGS_SCHEMA, type UserFile } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { testWorkbench } from "../fake";
import type { KeybindingsFile } from "@twigo/protocol";
import { EditorShownContext } from "../react";
import { inWorkbench } from "../testing";
import {
  DISCARD_USER_FILE,
  KEEP_MINE_USER_FILE,
  RELOAD_USER_FILE,
  REVEAL_USER_FILE,
  SAVE_USER_FILE,
} from "./ids";
import { keybindingsSchema } from "./schemas";
import { UserFileEditor } from "./UserFileEditor";

interface FakeModel {
  value: string;
  readonly uri: string;
  listeners: Set<() => void>;
  disposing: Set<() => void>;
  edit(text: string): void;
}

const fake = vi.hoisted(() => ({
  models: [] as FakeModel[],
  markers: [] as { model: FakeModel; owner: string; markers: object[] }[],
  schemas: [] as { uri: string; source: string; schema: object | undefined }[],
  restored: [] as object[],
  providers: [] as {
    provideCompletionItems(
      model: FakeModel,
      position: { lineNumber: number; column: number },
    ): { suggestions: { label: string; range: object }[] };
  }[],
}));

vi.mock("../monaco", () => ({
  MarkerSeverity: { Error: 8 },
  KeyCode: {},
  Uri: { from: ({ path }: { path: string }) => path },
  textOptions: () => ({}),
  setJsonSchema: (model: string, source: string, schema: object | undefined) =>
    fake.schemas.push({ uri: model, source, schema }),
  languages: {
    CompletionItemKind: { Function: 1, Variable: 2 },
    registerCompletionItemProvider: (
      _language: string,
      provider: (typeof fake.providers)[number],
    ) => {
      fake.providers.push(provider);
      return {
        dispose: () =>
          fake.providers.splice(fake.providers.indexOf(provider), 1),
      };
    },
  },
  editor: {
    setModelMarkers: (model: FakeModel, owner: string, markers: object[]) =>
      fake.markers.push({ model, owner, markers }),
    createModel: (value: string, _language: string, uri: string) => {
      const model: FakeModel & Record<string, unknown> = {
        value,
        uri,
        listeners: new Set(),
        disposing: new Set<() => void>(),
        edit(text: string) {
          this.value = text;
          for (const listener of [...this.listeners]) listener();
        },
        getValue() {
          return this.value;
        },
        setValue(text: string) {
          this.edit(text);
        },
        getPositionAt(offset: number) {
          const before = this.value.slice(0, offset).split("\n");
          return {
            lineNumber: before.length,
            column: (before[before.length - 1]?.length ?? 0) + 1,
          };
        },
        getValueInRange(range: { endColumn: number; startLineNumber: number }) {
          const line = this.value.split("\n")[range.startLineNumber - 1] ?? "";
          return line.slice(0, range.endColumn - 1);
        },
        onDidChangeContent(listener: () => void) {
          this.listeners.add(listener);
          return { dispose: () => this.listeners.delete(listener) };
        },
        onWillDispose(listener: () => void) {
          this.disposing.add(listener);
          return { dispose: () => this.disposing.delete(listener) };
        },
        dispose() {
          for (const listener of [...this.disposing]) listener();
        },
      };
      fake.models.push(model);
      return model;
    },
    create: (host: HTMLElement) => {
      const input = document.createElement("textarea");
      host.append(input);
      return {
        saveViewState: () => ({ cursor: "kept" }),
        restoreViewState: (state: object) => fake.restored.push(state),
        focus: () => input.focus(),
        dispose: () => input.remove(),
      };
    },
  },
}));

afterEach(() => {
  cleanup();
  fake.models.length = 0;
  fake.markers.length = 0;
  fake.schemas.length = 0;
  fake.providers.length = 0;
  fake.restored.length = 0;
});

const last = <T,>(items: readonly T[]): T | undefined =>
  items[items.length - 1];

function scripted(
  file: UserFile,
  text: string | null,
  version = "v1",
): FakeBackend {
  const backend = createFake();
  backend.reply("user_file_watch", (_request, stream) => {
    stream.push({ file, text, version: text === null ? null : version });
    return null;
  });
  return backend;
}

async function shown(file: UserFile, backend: FakeBackend) {
  await import("./JsonEditor");
  const workbench = await testWorkbench(backend);
  const Wrapper = inWorkbench(workbench);
  render(
    <Wrapper>
      <UserFileEditor file={file} />
    </Wrapper>,
  );
  await waitFor(() => {
    expect(fake.models).toHaveLength(1);
  });
  const model = fake.models[0];
  if (!model) throw new Error("no model");
  return { workbench, model };
}

const type = (model: FakeModel, text: string) => {
  act(() => {
    model.edit(text);
  });
};

test("the editor shows the file's text in a model of its own, checked against Rust's schema for the settings and for the keybindings one built from the commands, again as they change", async () => {
  const { model } = await shown("settings", scripted("settings", '{"a": 1}'));
  expect(model.value).toBe('{"a": 1}');
  expect(model.uri).toBe("/settings.json");
  expect(fake.schemas).toEqual([
    {
      uri: "/settings.json",
      source: "twigo-schema:/settings",
      schema: SETTINGS_SCHEMA,
    },
  ]);
  cleanup();
  expect(fake.schemas).toHaveLength(1);
  fake.schemas.length = 0;

  const rules = scripted("keybindings", "[]");
  const { workbench } = await shown("keybindings", rules);
  expect(fake.schemas).toHaveLength(1);
  expect(last(fake.schemas)?.schema).toEqual(
    keybindingsSchema(workbench.commands.all()),
  );
  expect(JSON.stringify(last(fake.schemas))).not.toContain("test.later");
  act(() => {
    workbench.commands.register({
      id: "test.later",
      title: "Later",
      category: "Test",
      run: () => undefined,
    });
  });
  expect(fake.schemas).toHaveLength(2);
  expect(JSON.stringify(last(fake.schemas)?.schema)).toContain('"-test.later"');
});

test("a view that its tab hides and shows again, or that mounts anew, sends no schema, since each send stops Monaco's JSON worker; a model that is gone is not followed", async () => {
  const workbench = await testWorkbench(scripted("keybindings", "[]"));
  await import("./JsonEditor");
  const Wrapper = inWorkbench(workbench);
  const draw = (shown: boolean) => (
    <Wrapper>
      <EditorShownContext.Provider value={shown}>
        <UserFileEditor file="keybindings" />
      </EditorShownContext.Provider>
    </Wrapper>
  );
  const viewed = () =>
    waitFor(() => {
      expect(document.querySelector("textarea")).not.toBeNull();
    });
  const first = render(draw(true));
  await viewed();
  expect(fake.schemas).toHaveLength(1);

  first.rerender(draw(false));
  expect(document.querySelector("textarea")).toBeNull();
  first.rerender(draw(true));
  await viewed();
  first.unmount();
  render(draw(true));
  await viewed();
  expect(fake.models).toHaveLength(1);
  expect(fake.schemas).toHaveLength(1);

  cleanup();
  workbench.buffers.closed("twigo:///keybindings");
  act(() => {
    workbench.commands.register({
      id: "test.later",
      title: "Later",
      category: "Test",
      run: () => undefined,
    });
  });
  expect(fake.schemas).toHaveLength(1);
});

test("typing makes the toolbar offer Save, which sends the text with the version it was edited from", async () => {
  const backend = scripted("settings", '{"a": 1}');
  backend.reply("user_file_save", { version: "v2" });
  const { workbench, model } = await shown("settings", backend);
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  expect(workbench.editors.isDirty("twigo:///settings")).toBe(false);

  type(model, '{"a": 2}');
  expect(workbench.editors.isDirty("twigo:///settings")).toBe(true);
  await act(async () => {
    screen.getByRole("button", { name: /Save/ }).click();
    await Promise.resolve();
  });
  expect(backend.requests("user_file_save")).toEqual([
    { file: "settings", text: '{"a": 2}', base: "v1" },
  ]);
  expect(workbench.editors.isDirty("twigo:///settings")).toBe(false);
  expect(screen.queryByRole("button", { name: /Save/ })).toBeNull();
});

test("a change on disk while the text is clean replaces the text, and one under unsaved text says so with Reload and Keep mine", async () => {
  const backend = scripted("settings", '{"a": 1}');
  const { model } = await shown("settings", backend);
  const push = (text: string, version: string) => {
    act(() => {
      backend
        .stream("user_file_watch")
        .push({ file: "settings", text, version });
    });
  };
  push('{"a": 2}', "v2");
  expect(model.value).toBe('{"a": 2}');
  expect(screen.queryByText("Changed on disk")).toBeNull();

  type(model, '{"a": 5}');
  push('{"a": 3}', "v3");
  expect(model.value).toBe('{"a": 5}');
  expect(screen.getByText("Changed on disk")).toBeDefined();
  act(() => {
    screen.getByRole("button", { name: "Reload" }).click();
  });
  expect(model.value).toBe('{"a": 3}');
  expect(screen.queryByText("Changed on disk")).toBeNull();
});

test("a text that changes on disk goes into the model with the cursor and scroll where they were", async () => {
  const backend = scripted("settings", '{"a": 1}');
  const { model } = await shown("settings", backend);
  expect(fake.restored).toEqual([]);
  act(() => {
    backend
      .stream("user_file_watch")
      .push({ file: "settings", text: '{"a": 2}', version: "v2" });
  });
  expect(model.value).toBe('{"a": 2}');
  expect(fake.restored).toEqual([{ cursor: "kept" }]);
});

test("Keep mine keeps the text and takes the file's version as the base of the next save", async () => {
  const backend = scripted("settings", '{"a": 1}');
  backend.reply("user_file_save", { version: "v4" });
  const { model } = await shown("settings", backend);
  type(model, '{"a": 5}');
  act(() => {
    backend
      .stream("user_file_watch")
      .push({ file: "settings", text: '{"a": 3}', version: "v3" });
  });
  act(() => {
    screen.getByRole("button", { name: "Keep mine" }).click();
  });
  expect(screen.queryByText("Changed on disk")).toBeNull();
  await act(async () => {
    screen.getByRole("button", { name: /Save/ }).click();
    await Promise.resolve();
  });
  expect(backend.requests("user_file_save")).toEqual([
    { file: "settings", text: '{"a": 5}', base: "v3" },
  ]);
});

test.each([
  [DISCARD_USER_FILE, "Discard Changes"],
  [RELOAD_USER_FILE, "Reload"],
  [KEEP_MINE_USER_FILE, "Keep mine"],
])(
  "%s is not offered while a save is on its way, by its button or from the tab, so the saved text and the version the watch brought meanwhile stand when the answer comes",
  async (command, label) => {
    const backend = scripted("settings", '{"a": 1}');
    const held = backend.hold("user_file_save");
    const { workbench, model } = await shown("settings", backend);
    type(model, '{"a": 5}');
    act(() => {
      screen.getByRole("button", { name: /Save/ }).click();
    });
    act(() => {
      backend
        .stream("user_file_watch")
        .push({ file: "settings", text: '{"outside": 1}', version: "v2" });
    });
    expect(screen.getByText("Changed on disk")).toBeDefined();

    const button = screen.getByRole<HTMLButtonElement>("button", {
      name: label,
    });
    expect(button.disabled).toBe(true);
    act(() => {
      button.click();
    });
    const editor = document.querySelector("textarea");
    expect(
      await act(() =>
        workbench.commands.execute(command, workbench.keys.lookup(editor)),
      ),
    ).toBe(false);
    expect(model.value).toBe('{"a": 5}');
    expect(screen.getByText("Changed on disk")).toBeDefined();

    await act(async () => {
      held.release({ version: "v-saved" });
      await Promise.resolve();
    });
    expect(model.value).toBe('{"outside": 1}');
    expect(workbench.editors.isDirty("twigo:///settings")).toBe(false);
    expect(screen.queryByText("Changed on disk")).toBeNull();
  },
);

test("the file's keys hold in its tab alone: a person's rule on its commands acts there and nowhere else, and so does Save on mod+s", async () => {
  const backend = scripted("settings", '{"a": 1}');
  backend.reply("user_file_save", { version: "v2" });
  backend.reply("user_file_reveal", null);
  const { workbench, model } = await shown("settings", backend);
  const { keybindings, keys, quickAccess, userFiles, editors } = workbench;
  vi.spyOn(editors, "active", "get").mockReturnValue("twigo:///settings");
  act(() => {
    editors.changes.emit();
  });
  keybindings.register("user", [
    { key: "mod+alt+d", command: DISCARD_USER_FILE },
    { key: "mod+alt+r", command: RELOAD_USER_FILE },
    { key: "mod+alt+k", command: KEEP_MINE_USER_FILE },
    { key: "mod+alt+v", command: REVEAL_USER_FILE },
  ]);
  keys.set("editorFocus", true);
  const dispatch = (event: KeyboardEvent) => {
    keybindings.dispatch(event);
  };
  window.addEventListener("keydown", dispatch);
  const sidebar = document.body.appendChild(document.createElement("div"));
  const editor = document.querySelector("textarea");
  if (!editor) throw new Error("no editor");
  const press = async (target: Element, letter: string, alt = true) => {
    await act(async () => {
      fireEvent.keyDown(target, {
        code: `Key${letter.toUpperCase()}`,
        key: letter,
        metaKey: true,
        altKey: alt,
      });
      await Promise.resolve();
    });
  };
  const palette = async (target: Element) => {
    const offered = await quickAccess
      .resolve(">")
      ?.provider.items("", { lookup: keys.lookup(target) });
    return (offered ?? [])
      .map(({ id }) => id)
      .filter((id) => id.startsWith("workbench.userFile."))
      .sort();
  };

  expect(await palette(editor)).toEqual([REVEAL_USER_FILE]);
  expect(await palette(sidebar)).toEqual([]);
  await press(sidebar, "v");
  expect(backend.requests("user_file_reveal")).toEqual([]);
  await press(editor, "v");
  expect(backend.requests("user_file_reveal")).toEqual(["settings"]);

  type(model, '{"a": 2}');
  expect(await palette(editor)).toEqual(
    [SAVE_USER_FILE, DISCARD_USER_FILE, REVEAL_USER_FILE].sort(),
  );
  expect(await palette(sidebar)).toEqual([]);
  await press(sidebar, "d");
  expect(userFiles.dirty("settings")).toBe(true);
  await press(editor, "d");
  expect(userFiles.dirty("settings")).toBe(false);
  expect(model.value).toBe('{"a": 1}');

  type(model, '{"a": 5}');
  act(() => {
    backend
      .stream("user_file_watch")
      .push({ file: "settings", text: '{"a": 3}', version: "v3" });
  });
  expect(await palette(editor)).toEqual(
    [
      SAVE_USER_FILE,
      DISCARD_USER_FILE,
      RELOAD_USER_FILE,
      KEEP_MINE_USER_FILE,
      REVEAL_USER_FILE,
    ].sort(),
  );
  expect(await palette(sidebar)).toEqual([]);
  await press(sidebar, "k");
  await press(sidebar, "r");
  expect(userFiles.changed("settings")).toBe(true);
  await press(editor, "k");
  expect(userFiles.changed("settings")).toBe(false);

  await press(sidebar, "s", false);
  expect(backend.requests("user_file_save")).toEqual([]);
  await press(editor, "s", false);
  expect(backend.requests("user_file_save")).toEqual([
    { file: "settings", text: '{"a": 5}', base: "v3" },
  ]);
  window.removeEventListener("keydown", dispatch);
  sidebar.remove();
});

const RULE_FILE = '[\n  { "key": "mod+k", "command": "no.such" }\n]';

function problemsOf(version: string): KeybindingsFile {
  return {
    version,
    rules: [
      {
        span: { start: 4, end: 40 },
        key: { value: "mod+k", span: { start: 13, end: 20 } },
        command: {
          value: "no.such",
          span: {
            start: RULE_FILE.indexOf('"no.such"'),
            end: RULE_FILE.indexOf('"no.such"') + '"no.such"'.length,
          },
        },
        when: null,
        args: null,
      },
    ],
    problems: [],
    leftOut: 0,
  };
}

test("the markers of the keybindings are those of the version on screen, placed by the spans, and none for text the person changed", async () => {
  const backend = scripted("keybindings", RULE_FILE, "v1");
  backend.reply("keybindings_watch", (_request, stream) => {
    stream.push(problemsOf("v1"));
    return null;
  });
  const { model } = await shown("keybindings", backend);
  await waitFor(() => {
    expect(last(fake.markers)?.markers).toHaveLength(1);
  });
  expect(last(fake.markers)).toMatchObject({
    owner: "twigo",
    markers: [
      {
        startLineNumber: 2,
        startColumn: 32,
        endLineNumber: 2,
        endColumn: 41,
      },
    ],
  });

  type(model, `${RULE_FILE}\n`);
  expect(last(fake.markers)?.markers).toEqual([]);
});

test("the keybindings editor completes the public context keys in a when, nothing in a command, which its schema offers, and nothing in another model", async () => {
  const backend = scripted("keybindings", "[]");
  const { model } = await shown("keybindings", backend);
  const provider = fake.providers[0];
  if (!provider) throw new Error("no provider");
  const at = (text: string) => {
    act(() => {
      model.edit(text);
    });
    return provider.provideCompletionItems(model, {
      lineNumber: 1,
      column: text.length + 1,
    }).suggestions;
  };
  const keys = at('{ "when": "editorF').map(({ label }) => label);
  expect(keys).toContain("editorFocus");
  expect(keys).not.toContain("userFile.dirty");
  expect(at('{ "when": "editorF')[0]?.range).toMatchObject({
    startColumn: 12,
    endColumn: 19,
  });
  expect(at('{ "key": "mod+')).toEqual([]);
  expect(at('{ "command": "work')).toEqual([]);
  const other: FakeModel = { ...model, uri: "/other.json" };
  expect(
    provider.provideCompletionItems(other, { lineNumber: 1, column: 19 })
      .suggestions,
  ).toEqual([]);

  cleanup();
  expect(fake.providers).toEqual([]);
});

test("a file that cannot be followed is reported, and the editor stays a skeleton", async () => {
  const backend = createFake();
  backend.reply("user_file_watch", () => {
    throw new IpcError("internal.request", "no watch");
  });
  const workbench = await testWorkbench(backend);
  const report = vi.spyOn(workbench, "report");
  const Wrapper = inWorkbench(workbench);
  render(
    <Wrapper>
      <UserFileEditor file="settings" />
    </Wrapper>,
  );
  await waitFor(() => {
    expect(report).toHaveBeenCalledTimes(1);
  });
  expect(report.mock.calls[0]?.[0]).toMatchObject({ code: "internal.request" });
  expect(fake.models).toEqual([]);
});

test("a focus asked for before the editor is on screen goes to it once it is, and one asked for later goes to it at once", async () => {
  const backend = scripted("settings", "{}");
  const workbench = await testWorkbench(backend);
  workbench.editors.focus.request("twigo:///settings");
  const Wrapper = inWorkbench(workbench);
  render(
    <Wrapper>
      <UserFileEditor file="settings" />
    </Wrapper>,
  );
  await waitFor(() => {
    expect(document.activeElement?.tagName).toBe("TEXTAREA");
  });
  (document.activeElement as HTMLElement).blur();
  expect(document.activeElement?.tagName).toBe("BODY");
  act(() => {
    workbench.editors.focus.request("twigo:///settings");
  });
  expect(document.activeElement?.tagName).toBe("TEXTAREA");
});

test("a view that is made again while it holds the focus hands the focus to the next, as a strict effect does", async () => {
  const backend = scripted("settings", "{}");
  const workbench = await testWorkbench(backend);
  workbench.editors.focus.request("twigo:///settings");
  const Wrapper = inWorkbench(workbench);
  render(
    <StrictMode>
      <Wrapper>
        <UserFileEditor file="settings" />
      </Wrapper>
    </StrictMode>,
  );
  await waitFor(() => {
    expect(document.activeElement?.tagName).toBe("TEXTAREA");
  });
  expect(fake.models).toHaveLength(1);
});

test("the settings editor completes nothing of its own", async () => {
  await shown("settings", scripted("settings", "{}"));
  expect(fake.providers).toEqual([]);
  expect(
    within(document.body).queryByRole("button", { name: /Save/ }),
  ).toBeNull();
});
