import { afterEach, expect, test, vi } from "vitest";
import german from "../../../../crates/twigo-keyboard/layouts/german.json";
import { Commands } from "../commands/registry";
import { ContextKeyRegistry } from "../contextkey/registry";
import { WORKBENCH_KEYS } from "../contextkey/keys";
import { ContextKeys } from "../contextkey/service";
import { Keybindings } from "./service";

afterEach(() => {
  document.body.replaceChildren();
});

function setup() {
  const onError = vi.fn();
  const commands = new Commands(onError);
  const keys = new ContextKeys(new ContextKeyRegistry(true));
  keys.registry.register(WORKBENCH_KEYS);
  const keybindings = new Keybindings(
    commands,
    keys,
    { id: "us", keys: {} },
    "mac",
  );
  const ran: string[] = [];
  for (const id of ["palette", "keybindings", "logs", "fails"]) {
    commands.register({
      id,
      title: id,
      category: "Test",
      run: () => {
        if (id === "fails") throw new Error("boom");
        ran.push(id);
      },
    });
  }
  keybindings.register("core", [
    { key: "mod+shift+p", command: "palette" },
    { key: "mod+k mod+s", command: "keybindings" },
    { key: "l", command: "logs" },
    { key: "mod+e", command: "fails" },
  ]);
  return { commands, keys, keybindings, ran, onError };
}

function key(
  code: string,
  init: KeyboardEventInit = {},
  target: Element = document.body,
) {
  const event = new KeyboardEvent("keydown", {
    code,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  target.dispatchEvent(event);
  return event;
}

function byId(id: string) {
  const element = document.getElementById(id);
  if (!element) throw new Error(`no #${id}`);
  return element;
}

async function settle() {
  await Promise.resolve();
}

test("a bound key runs its command and is consumed", async () => {
  const { keybindings, ran } = setup();
  document.addEventListener("keydown", (event) => keybindings.dispatch(event), {
    once: true,
  });
  const event = key("KeyP", { metaKey: true, shiftKey: true });
  await settle();
  expect(ran).toEqual(["palette"]);
  expect(event.defaultPrevented).toBe(true);
});

test("an unbound key passes through", () => {
  const { keybindings } = setup();
  const event = new KeyboardEvent("keydown", {
    code: "KeyP",
    metaKey: true,
    cancelable: true,
  });
  expect(keybindings.dispatch(event)).toBe(false);
  expect(event.defaultPrevented).toBe(false);
});

test("a command's keys for a control are those of its binding as printed and as aria-keyshortcuts says them, from the same binding, and none while it has no binding", () => {
  const { keybindings } = setup();
  expect(keybindings.keysOf("palette")).toEqual({
    label: "⇧⌘P",
    shortcut: "Shift+Meta+P",
  });
  expect(keybindings.keysOf("keybindings")).toEqual({
    label: "⌘K ⌘S",
    shortcut: undefined,
  });
  expect(keybindings.keysOf("unbound")).toBeUndefined();
});

test("a chord waits, shows as pending, then runs", async () => {
  const { keybindings, ran } = setup();
  const changes = vi.fn();
  keybindings.changes.subscribe(changes);
  const first = new KeyboardEvent("keydown", {
    code: "KeyK",
    metaKey: true,
    cancelable: true,
  });
  expect(keybindings.dispatch(first)).toBe(true);
  expect(keybindings.label(keybindings.pending)).toBe("⌘K");
  const second = new KeyboardEvent("keydown", {
    code: "KeyS",
    metaKey: true,
    cancelable: true,
  });
  expect(keybindings.dispatch(second)).toBe(true);
  await settle();
  expect(ran).toEqual(["keybindings"]);
  expect(keybindings.pending).toEqual([]);
  expect(changes).toHaveBeenCalledTimes(2);
});

test("a key that continues no chord ends it and is swallowed", () => {
  const { keybindings, ran } = setup();
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyK", metaKey: true }),
  );
  const stray = new KeyboardEvent("keydown", {
    code: "KeyX",
    cancelable: true,
  });
  expect(keybindings.dispatch(stray)).toBe(true);
  expect(stray.defaultPrevented).toBe(true);
  expect(keybindings.pending).toEqual([]);
  expect(ran).toEqual([]);
});

test("modifier presses do not break a chord", async () => {
  const { keybindings, ran } = setup();
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyK", metaKey: true }),
  );
  expect(
    keybindings.dispatch(
      new KeyboardEvent("keydown", { code: "MetaLeft", metaKey: true }),
    ),
  ).toBe(false);
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyS", metaKey: true }),
  );
  await settle();
  expect(ran).toEqual(["keybindings"]);
});

test("a bare key fires in a focused list and not in its filter input", async () => {
  const { keybindings, keys, ran } = setup();
  document.body.innerHTML = `<div id="list" tabindex="0"><input id="filter" /></div>`;
  const list = byId("list");
  keys.scope(list).set("listFocus", true);
  document.addEventListener("keydown", (event) => keybindings.dispatch(event), {
    once: true,
  });
  key("KeyL", {}, list);
  await settle();
  expect(ran).toEqual(["logs"]);
  const typed = new KeyboardEvent("keydown", {
    code: "KeyL",
    bubbles: true,
    cancelable: true,
  });
  byId("filter").dispatchEvent(typed);
  expect(keybindings.dispatch(typed)).toBe(false);
});

test("an event a component already handled is left alone", () => {
  const { keybindings } = setup();
  const event = new KeyboardEvent("keydown", {
    code: "KeyP",
    metaKey: true,
    shiftKey: true,
    cancelable: true,
  });
  event.preventDefault();
  expect(keybindings.dispatch(event)).toBe(false);
});

test("IME composition is left alone", () => {
  const { keybindings } = setup();
  const event = new KeyboardEvent("keydown", {
    code: "KeyP",
    metaKey: true,
    shiftKey: true,
    isComposing: true,
  });
  expect(keybindings.dispatch(event)).toBe(false);
});

test("a failing command reaches onError", async () => {
  const { keybindings, onError } = setup();
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyE", metaKey: true }),
  );
  await settle();
  await settle();
  expect(onError).toHaveBeenCalledWith("fails", new Error("boom"));
});

test("a user binding added later overrides and can be removed again", async () => {
  const { keybindings, ran } = setup();
  const source = keybindings.register("user", [
    { key: "mod+shift+p", command: "logs" },
  ]);
  keybindings.dispatch(
    new KeyboardEvent("keydown", {
      code: "KeyP",
      metaKey: true,
      shiftKey: true,
    }),
  );
  source.dispose();
  keybindings.dispatch(
    new KeyboardEvent("keydown", {
      code: "KeyP",
      metaKey: true,
      shiftKey: true,
    }),
  );
  await settle();
  expect(ran).toEqual(["logs", "palette"]);
});

test("a new layout moves the bindings", async () => {
  const { keybindings, ran } = setup();
  keybindings.setLayout({
    id: "dvorak",
    keys: {
      KeyR: { value: "p", withShift: "P", withAltGr: "", withShiftAltGr: "" },
    },
  });
  keybindings.dispatch(
    new KeyboardEvent("keydown", {
      code: "KeyR",
      metaKey: true,
      shiftKey: true,
    }),
  );
  await settle();
  expect(ran).toEqual(["palette"]);
  expect(keybindings.label(keybindings.primary("palette")?.presses ?? [])).toBe(
    "⇧⌘P",
  );
});

test("softDispatch says what a key would do without running it", () => {
  const { keybindings, ran } = setup();
  const press = (code: string, init: KeyboardEventInit = {}) =>
    new KeyboardEvent("keydown", { code, cancelable: true, ...init });
  const kind = (code: string, init: KeyboardEventInit = {}) =>
    keybindings.softDispatch(press(code, init))?.resolution.kind;
  const found = keybindings.softDispatch(
    press("KeyP", { metaKey: true, shiftKey: true }),
  );
  expect(found?.resolution).toMatchObject({
    kind: "command",
    binding: { command: "palette" },
  });
  expect(found?.waiting).toBe(false);
  expect(kind("KeyP", { ctrlKey: true })).toBe("none");
  expect(kind("KeyC", { metaKey: true })).toBe("none");
  expect(kind("KeyK", { metaKey: true })).toBe("chord");
  expect(keybindings.softDispatch(press("ShiftLeft", { shiftKey: true }))).toBe(
    undefined,
  );
  expect(ran).toEqual([]);
});

test("softDispatch says a chord waits, and what its next key is, bound or not", () => {
  const { keybindings } = setup();
  const press = (code: string, init: KeyboardEventInit = {}) =>
    new KeyboardEvent("keydown", { code, cancelable: true, ...init });
  keybindings.dispatch(press("KeyK", { metaKey: true }));
  const next = keybindings.softDispatch(press("KeyS", { metaKey: true }));
  expect(next?.resolution).toMatchObject({
    kind: "command",
    binding: { command: "keybindings" },
  });
  expect(next?.waiting).toBe(true);
  const broken = keybindings.softDispatch(press("KeyX"));
  expect(broken).toEqual({ resolution: { kind: "none" }, waiting: true });
});

test("a rule that cannot be taken is left out and named by its place, and the rest apply", async () => {
  const { keybindings, ran } = setup();
  const source = keybindings.register("user", [
    { key: "mod+", command: "logs", place: "one" },
    { key: "mod+j", command: "logs", when: "a &&", place: "two" },
    { key: "mod+j", command: "logs", place: "three" },
  ]);
  expect(
    keybindings.problems(source).map(({ place, code }) => [place, code]),
  ).toEqual([
    ["one", "keybindings.key-invalid"],
    ["two", "keybindings.when-invalid"],
  ]);
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyJ", metaKey: true }),
  );
  await settle();
  expect(ran).toEqual(["logs"]);
});

test("replace swaps the rules of a source in one change, and a disposed source cannot be replaced", async () => {
  const { keybindings, ran } = setup();
  const source = keybindings.register("user", [
    { key: "mod+j", command: "logs" },
    { key: "mod+u", command: "logs" },
  ]);
  const changes = vi.fn();
  keybindings.changes.subscribe(changes);
  keybindings.replace(source, [{ key: "mod+i", command: "palette" }]);
  expect(changes).toHaveBeenCalledTimes(1);
  for (const code of ["KeyJ", "KeyU", "KeyI"]) {
    keybindings.dispatch(new KeyboardEvent("keydown", { code, metaKey: true }));
  }
  await settle();
  expect(ran).toEqual(["palette"]);
  source.dispose();
  expect(() => {
    keybindings.replace(source, []);
  }).toThrow("disposed");
});

test("a chord that waits is dropped when the rules change", () => {
  const { keybindings } = setup();
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyK", metaKey: true }),
  );
  expect(keybindings.pending).toHaveLength(1);
  keybindings.register("user", [{ key: "mod+j", command: "logs" }]);
  expect(keybindings.pending).toEqual([]);
});

test("a user rule that names no command is reported until the command exists, and a core rule is not", () => {
  const { keybindings, commands } = setup();
  const user = keybindings.register("user", [
    { key: "mod+j", command: "later", place: "a" },
    { command: "-later", place: "b" },
  ]);
  const core = keybindings.register("core", [
    { key: "mod+u", command: "never" },
  ]);
  const unknown = () =>
    keybindings.problems(user).map(({ place, code }) => [place, code]);
  expect(unknown()).toEqual([
    ["a", "keybindings.unknown-command"],
    ["b", "keybindings.unknown-command"],
  ]);
  expect(keybindings.problems(core)).toEqual([]);
  const changed = vi.fn();
  keybindings.problemsChanged.subscribe(changed);
  commands.register({
    id: "later",
    title: "Later",
    category: "Test",
    run: () => undefined,
  });
  expect(changed).toHaveBeenCalledTimes(1);
  expect(unknown()).toEqual([]);
});

test("an extension's rule that names no command is reported and takes nothing from the rules under it, until the command exists", () => {
  const { keybindings, commands } = setup();
  const extension = keybindings.register("extension", [
    { key: "mod+shift+p", command: "later", place: "a" },
  ]);
  const unknown = () =>
    keybindings.problems(extension).map(({ place, code }) => [place, code]);
  expect(unknown()).toEqual([["a", "keybindings.unknown-command"]]);
  expect(keybindings.keysOf("palette")?.label).toBe("⇧⌘P");
  const changed = vi.fn();
  keybindings.problemsChanged.subscribe(changed);
  commands.register({
    id: "later",
    title: "Later",
    category: "Test",
    run: () => undefined,
  });
  expect(changed).toHaveBeenCalledTimes(1);
  expect(unknown()).toEqual([]);
  expect(keybindings.keysOf("palette")).toBeUndefined();
});

test("a user rule that names no command takes nothing from the rules under it, until the command exists", async () => {
  const { keybindings, commands, ran } = setup();
  const press = () =>
    keybindings.dispatch(
      new KeyboardEvent("keydown", {
        code: "KeyP",
        metaKey: true,
        shiftKey: true,
      }),
    );
  keybindings.register("user", [{ key: "mod+shift+p", command: "later" }]);
  expect(keybindings.keysOf("palette")?.label).toBe("⇧⌘P");
  press();
  await settle();
  expect(ran).toEqual(["palette"]);
  commands.register({
    id: "later",
    title: "Later",
    category: "Test",
    run: () => {
      ran.push("later");
    },
  });
  expect(keybindings.keysOf("palette")).toBeUndefined();
  press();
  await settle();
  expect(ran).toEqual(["palette", "later"]);
});

test("a command that registers late tells what listens to the changes of the keys, which hold the hints", () => {
  const { keybindings, commands } = setup();
  keybindings.register("user", [{ key: "mod+shift+p", command: "later" }]);
  const changed = vi.fn();
  keybindings.changes.subscribe(changed);
  commands.register({
    id: "later",
    title: "Later",
    category: "Test",
    run: () => undefined,
  });
  expect(changed).toHaveBeenCalledTimes(1);
});

test("a context key that registers late tells what listens to the changes of the keys", () => {
  const { keybindings, keys } = setup();
  keybindings.register("user", [
    { key: "mod+shift+p", command: "logs", when: "later" },
  ]);
  const changed = vi.fn();
  keybindings.changes.subscribe(changed);
  keys.registry.register([{ key: "later", description: "Registers late." }]);
  expect(changed).toHaveBeenCalledTimes(1);
});

test("a rule whose key the layout cannot type is reported until a layout can", () => {
  const { keybindings } = setup();
  const source = keybindings.register("core", [
    { key: "mod+ß", command: "logs", place: "a" },
  ]);
  expect(keybindings.problems(source).map(({ code }) => code)).toEqual([
    "keybindings.key-unmapped",
  ]);
  keybindings.setLayout(german);
  expect(keybindings.problems(source)).toEqual([]);
});

test("a command's hint goes where later rules of other commands take its key together", () => {
  const { keybindings, commands } = setup();
  for (const id of ["a", "b", "c"]) {
    commands.register({
      id,
      title: id,
      category: "Test",
      run: () => undefined,
    });
  }
  keybindings.register("core", [
    { key: "mod+u", command: "a", when: "listFocus" },
    { key: "mod+u", command: "b", when: "listFocus && inputFocus" },
  ]);
  expect(keybindings.keysOf("a")?.label).toBe("⌘U");
  keybindings.register("core", [
    { key: "mod+u", command: "c", when: "listFocus && !inputFocus" },
  ]);
  expect(keybindings.keysOf("a")).toBeUndefined();
});

test("a user rule binds an internal command", async () => {
  const { keybindings, commands, ran } = setup();
  commands.register({
    id: "internal",
    title: "Internal",
    category: "Test",
    internal: true,
    run: () => {
      ran.push("internal");
    },
  });
  const source = keybindings.register("user", [
    { key: "mod+j", command: "internal" },
  ]);
  keybindings.dispatch(
    new KeyboardEvent("keydown", { code: "KeyJ", metaKey: true }),
  );
  await settle();
  expect(ran).toEqual(["internal"]);
  expect(keybindings.problems(source)).toEqual([]);
});

test("a user rule that reads a context key nobody registered is reported and left out until somebody does", async () => {
  const { keybindings, keys, ran } = setup();
  const source = keybindings.register("user", [
    {
      key: "mod+j",
      command: "logs",
      when: "elsewhere && !listFocus",
      place: 1,
    },
    { command: "-palette", when: "elsewhere", place: 2 },
  ]);
  expect(
    keybindings.problems(source).map(({ place, code }) => [place, code]),
  ).toEqual([
    [1, "keybindings.unknown-context-key"],
    [2, "keybindings.unknown-context-key"],
  ]);
  const press = (code: string, init: KeyboardEventInit = {}) =>
    keybindings.dispatch(new KeyboardEvent("keydown", { code, ...init }));
  expect(press("KeyJ", { metaKey: true })).toBe(false);
  expect(press("KeyP", { metaKey: true, shiftKey: true })).toBe(true);
  keys.registry.register([{ key: "elsewhere", description: "Elsewhere." }]);
  keys.set("elsewhere", true);
  expect(keybindings.problems(source)).toEqual([]);
  expect(press("KeyJ", { metaKey: true })).toBe(true);
  await settle();
  expect(ran).toEqual(["palette", "logs"]);
});

test.each([
  ["true by its own negation", "typo || !typo"],
  ["false by a constant", "listFocus && false && typo"],
  ["false by a contradiction", "listFocus && !(typo && !typo)"],
])(
  "a user rule that reads a key nobody registered is reported and left out where the form collapses to %s",
  (_, when) => {
    const { keybindings } = setup();
    const source = keybindings.register("user", [
      { key: "mod+j", command: "logs", when, place: "typo" },
      { command: "-palette", when, place: "removal" },
    ]);
    expect(
      keybindings.problems(source).map(({ place, code }) => [place, code]),
    ).toEqual([
      ["typo", "keybindings.unknown-context-key"],
      ["removal", "keybindings.unknown-context-key"],
    ]);
    const press = (code: string, init: KeyboardEventInit = {}) =>
      keybindings.dispatch(new KeyboardEvent("keydown", { code, ...init }));
    expect(press("KeyJ", { metaKey: true })).toBe(false);
    expect(press("KeyP", { metaKey: true, shiftKey: true })).toBe(true);
  },
);

test("a rule whose when is too large is a problem of its own, and a built-in one throws", () => {
  const { keybindings } = setup();
  const large = Array.from(
    { length: 12 },
    (_, at) => `(k${String(at)}a || k${String(at)}b)`,
  ).join(" && ");
  const source = keybindings.register("user", [
    { key: "mod+j", command: "logs", when: large, place: "wide" },
  ]);
  const [problem] = keybindings.problems(source);
  expect(problem).toMatchObject({
    place: "wide",
    code: "keybindings.when-invalid",
  });
  expect(problem?.message).toContain("too large");
  expect(() =>
    keybindings.register("builtin", [
      { key: "mod+j", command: "logs", when: large },
    ]),
  ).toThrow("when-invalid");
});

test("a when that ends as one term but takes more work than the bound to build is too large, and its problem names the work", () => {
  const { keybindings } = setup();
  const pairs = Array.from(
    { length: 8 },
    (_, at) => `k${String(at)}a && k${String(at)}b`,
  ).join(" || ");
  const source = keybindings.register("user", [
    { key: "mod+j", command: "logs", when: `false && !(${pairs})`, place: "w" },
  ]);
  const [problem] = keybindings.problems(source);
  expect(problem?.message).toContain("building its form takes more work");
});

test("a built-in rule that cannot be taken throws where the registry is strict, and a person's is only reported", () => {
  const commands = new Commands(vi.fn());
  const keys = new ContextKeys(new ContextKeyRegistry(true));
  const keybindings = new Keybindings(
    commands,
    keys,
    { id: "us", keys: {} },
    "mac",
  );
  const bad = [{ key: "mod+", command: "palette" }];
  expect(() => keybindings.register("core", bad)).toThrow("key-invalid");
  expect(() =>
    keybindings.register("builtin", [
      { key: "mod+k", command: "palette", when: "a &&" },
    ]),
  ).toThrow("when-invalid");
  const source = keybindings.register("user", bad);
  expect(keybindings.problems(source).map(({ code }) => code)).toEqual([
    "keybindings.key-invalid",
  ]);
  keybindings.register("extension", bad);
});
