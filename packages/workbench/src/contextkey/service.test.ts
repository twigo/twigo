import { afterEach, expect, test } from "vitest";
import { ContextKeyRegistry } from "./registry";
import { ContextKeys } from "./service";

afterEach(() => {
  document.body.replaceChildren();
});

function keysWith(...names: string[]): ContextKeys {
  const registry = new ContextKeyRegistry(true);
  registry.register(names.map((key) => ({ key, description: "A key." })));
  return new ContextKeys(registry);
}

function tree() {
  document.body.innerHTML = `
    <div id="list"><button id="row"></button><input id="filter" /></div>
    <div id="editor"><button id="tab"></button></div>`;
  const get = (id: string) => {
    const element = document.getElementById(id);
    if (!element) throw new Error(`no #${id}`);
    return element;
  };
  return {
    list: get("list"),
    row: get("row"),
    filter: get("filter"),
    editor: get("editor"),
    tab: get("tab"),
  };
}

test("a scoped key holds only from inside its element", () => {
  const keys = keysWith("listFocus");
  const { list, row, tab } = tree();
  keys.scope(list).set("listFocus", true);
  expect(keys.lookup(row)("listFocus")).toBe(true);
  expect(keys.lookup(list)("listFocus")).toBe(true);
  expect(keys.lookup(tab)("listFocus")).toBeUndefined();
  expect(keys.lookup(null)("listFocus")).toBeUndefined();
});

test("the innermost scope wins over outer scopes and global keys", () => {
  const keys = keysWith("resource.kind");
  const { list, row, tab } = tree();
  keys.set("resource.kind", "Node");
  keys.scope(document.body).set("resource.kind", "Deployment");
  keys.scope(list).set("resource.kind", "Pod");
  expect(keys.lookup(row)("resource.kind")).toBe("Pod");
  expect(keys.lookup(tab)("resource.kind")).toBe("Deployment");
  expect(keys.lookup(null)("resource.kind")).toBe("Node");
});

test("unsetting a scoped key reveals the outer value", () => {
  const keys = keysWith("selection.count");
  const { list, row } = tree();
  keys.set("selection.count", 0);
  const scope = keys.scope(list);
  scope.set("selection.count", 3);
  expect(keys.lookup(row)("selection.count")).toBe(3);
  scope.set("selection.count", undefined);
  expect(keys.lookup(row)("selection.count")).toBe(0);
});

test("a disposed scope stops holding", () => {
  const keys = keysWith("listFocus");
  const { list, row } = tree();
  const scope = keys.scope(list);
  scope.set("listFocus", true);
  scope.dispose();
  expect(keys.lookup(row)("listFocus")).toBeUndefined();
  expect(() => keys.scope(list)).not.toThrow();
});

test("an element takes one scope", () => {
  const keys = keysWith();
  const { list } = tree();
  keys.scope(list);
  expect(() => keys.scope(list)).toThrow();
});

test("inputFocus follows the element, whatever the scopes say", () => {
  const keys = keysWith("inputFocus");
  const { list, row, filter } = tree();
  keys.scope(list).set("inputFocus", true);
  expect(keys.lookup(filter)("inputFocus")).toBe(true);
  expect(keys.lookup(row)("inputFocus")).toBe(false);
});

test("changes notify subscribers and bump the version", () => {
  const keys = keysWith("platform", "listFocus");
  const { list } = tree();
  let calls = 0;
  const unsubscribe = keys.changes.subscribe(() => calls++);
  const before = keys.changes.version;
  keys.set("platform", "mac");
  keys.set("platform", "mac");
  const scope = keys.scope(list);
  scope.set("listFocus", true);
  scope.dispose();
  expect(calls).toBe(3);
  expect(keys.changes.version).toBe(before + 3);
  unsubscribe();
  keys.set("platform", "linux");
  expect(calls).toBe(3);
});

test("a strict registry refuses to set, scope or read a key nobody registered", () => {
  const registry = new ContextKeyRegistry(true);
  registry.register([{ key: "listFocus", description: "The list has focus." }]);
  const keys = new ContextKeys(registry);
  const { list } = tree();
  keys.set("listFocus", true);
  keys.scope(list).set("listFocus", true);
  expect(keys.lookup(list)("listFocus")).toBe(true);
  expect(() => {
    keys.set("typo", true);
  }).toThrow("not registered");
  expect(() => {
    keys.scope(document.body).set("typo", true);
  }).toThrow("not registered");
  expect(() => keys.lookup(list)("typo")).toThrow("not registered");
});

test("an overlay answers its own keys, even with undefined, and passes the others on", () => {
  const registry = new ContextKeyRegistry(true);
  registry.register(
    ["own", "nothing", "base", "other"].map((key) => ({
      key,
      description: "A key.",
    })),
  );
  const keys = new ContextKeys(registry);
  keys.set("base", true);
  const lookup = keys.overlay(keys.lookup(null), {
    own: true,
    nothing: undefined,
    base: false,
  });
  expect(lookup("own")).toBe(true);
  expect(lookup("nothing")).toBeUndefined();
  expect(lookup("base")).toBe(false);
  expect(lookup("other")).toBeUndefined();
});

test.each(["constructor", "toString", "__proto__", "hasOwnProperty"])(
  "%s is no key of an overlay",
  (key) => {
    const keys = new ContextKeys(new ContextKeyRegistry(false));
    keys.set(key, "base");
    const lookup = keys.overlay(keys.lookup(null), { own: true });
    expect(lookup(key)).toBe("base");
  },
);

test("a strict registry refuses an overlay that answers a key nobody registered, where the overlay is built", () => {
  const registry = new ContextKeyRegistry(true);
  registry.register([{ key: "helm.revision", description: "A revision." }]);
  const keys = new ContextKeys(registry);
  const base = keys.lookup(null);
  expect(() => keys.overlay(base, { "helm.revison": true })).toThrow(
    "context key helm.revison is not registered",
  );
  expect(keys.overlay(base, { "helm.revision": true })("helm.revision")).toBe(
    true,
  );
});
