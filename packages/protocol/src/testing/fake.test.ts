import { afterEach, expect, test, vi } from "vitest";
import { IpcError } from "../error";
import type { ListBatch, PlanRequest, ShellMessage } from "../generated";
import { listQuery } from "../list";
import {
  catalog,
  context,
  firstBatch,
  listBatch,
  plan,
  podRow,
  POD_COLUMNS,
  space,
} from "./builders";
import { createFake, FakeBackend } from "./fake";

afterEach(() => {
  vi.useRealTimers();
});

const QUERY = listQuery({
  space: "prod-eu",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespaced: true,
});

function listening(fake: FakeBackend) {
  const received: ListBatch[] = [];
  const opened = fake.subscribe("list_subscribe", QUERY, (batch) => {
    received.push(batch);
  });
  return { received, opened };
}

test("a command nobody scripted is refused naming it, and fails the test that sent it when the test ends", async () => {
  const fake = new FakeBackend();
  await expect(fake.invoke("namespaces_list", "prod-eu")).rejects.toThrow(
    "namespaces_list",
  );
  expect(() => {
    fake.dispose();
  }).toThrow("namespaces_list");
});

test("a command that was scripted fails nothing, and the startup set is answered without a script", async () => {
  const fake = new FakeBackend();
  fake.reply("namespaces_list", ["a", "b"]);
  await expect(fake.invoke("namespaces_list", "prod-eu")).resolves.toEqual([
    "a",
    "b",
  ]);
  await expect(fake.invoke("spaces_list", null)).resolves.toEqual([
    { id: "prod-eu", name: "prod-eu", contexts: ["prod-eu"] },
  ]);
  const catalog = await fake.subscribe("contexts_watch", null, () => undefined);
  expect(catalog.contexts.map(({ name }) => name)).toEqual(["prod-eu"]);
  await expect(fake.invoke("state_load", null)).resolves.toEqual({
    app: {},
    spaces: {},
  });
  expect(() => {
    fake.dispose();
  }).not.toThrow();
});

test("a reply is a value or a function of the request", async () => {
  const fake = createFake();
  fake.reply("cluster_version", (name) => ({ gitVersion: `v1.37.0-${name}` }));
  await expect(fake.invoke("cluster_version", "dev")).resolves.toEqual({
    gitVersion: "v1.37.0-dev",
  });
});

test("a held command waits for the test, which answers or refuses its calls, the oldest first", async () => {
  const fake = createFake();
  const names = fake.hold("namespaces_list");
  const answered = vi.fn();
  void fake.invoke("namespaces_list", "dev").then(answered);
  const second = fake.invoke("namespaces_list", "qa");
  await Promise.resolve();
  expect(answered).not.toHaveBeenCalled();
  names.release(["first"]);
  await vi.waitFor(() => {
    expect(answered).toHaveBeenCalledWith(["first"]);
  });

  names.refuse("space.not-found", "gone");
  await expect(second).rejects.toMatchObject({ code: "space.not-found" });
  expect(() => {
    names.release([]);
  }).toThrow("no namespaces_list waits");
});

test("a refused call of a held command fails with the code", async () => {
  const fake = createFake();
  const version = fake.hold("cluster_version");
  const refused = fake.invoke("cluster_version", "dev");
  version.refuse("space.not-found", "gone");
  await expect(refused).rejects.toMatchObject({
    code: "space.not-found",
    message: "gone",
  });
});

test("a refusal is an IpcError of its code, with the kind the table gives it, and a function may refuse too", async () => {
  const fake = createFake();
  fake.refuse("command_plan", "policy.blocked", "no");
  const refused = await fake
    .invoke("command_plan", { action: "startOver" })
    .catch((error: unknown) => error);
  expect(refused).toBeInstanceOf(IpcError);
  expect(refused).toMatchObject({
    code: "policy.blocked",
    kind: "permissions",
    message: "no",
  });

  fake.reply("namespaces_list", (name) => {
    throw new IpcError("space.not-found", name);
  });
  await expect(fake.invoke("namespaces_list", "gone")).rejects.toMatchObject({
    code: "space.not-found",
  });
});

test("a reply that throws what is not an IpcError fails the test that scripted it, naming the command, whether it throws or rejects", async () => {
  const fake = new FakeBackend();
  fake.reply("namespaces_list", () => {
    throw new Error("a slip");
  });
  fake.reply("cluster_version", () => Promise.reject(new Error("a late slip")));
  await expect(fake.invoke("namespaces_list", "dev")).rejects.toThrow("a slip");
  await expect(fake.invoke("cluster_version", "dev")).rejects.toThrow(
    "a late slip",
  );
  expect(() => {
    fake.dispose();
  }).toThrow(
    /namespaces_list: Error: a slip.*cluster_version: Error: a late slip/,
  );
});

test("a rejection the test means is scripted with reject, and fails nothing", async () => {
  const fake = new FakeBackend();
  const denied = new Error("Command namespaces_list not allowed by ACL");
  fake.reject("namespaces_list", denied);
  await expect(fake.invoke("namespaces_list", "dev")).rejects.toBe(denied);
  expect(() => {
    fake.dispose();
  }).not.toThrow();
});

test("the calls are logged in order, subscriptions with them, and a command's requests are listed apart", async () => {
  const fake = createFake();
  await fake.invoke("state_set", []);
  void fake.subscribe("forwards_watch", null, () => undefined);
  await fake.invoke("cluster_version", "a");
  await fake.invoke("cluster_version", "b");
  expect(fake.calls.map(({ command }) => command)).toEqual([
    "state_set",
    "forwards_watch",
    "cluster_version",
    "cluster_version",
  ]);
  expect(fake.requests("cluster_version")).toEqual(["a", "b"]);
});

test("answers come through microtasks: fake timers advance nothing, and none is needed", async () => {
  vi.useFakeTimers();
  const fake = createFake();
  await expect(fake.invoke("cluster_version", "a")).resolves.toEqual({
    gitVersion: "v1.37.0",
  });
  expect(vi.getTimerCount()).toBe(0);
});

test("a disposed fake answers nothing more", async () => {
  const fake = new FakeBackend();
  fake.dispose();
  const answered = vi.fn();
  void fake.invoke("cluster_version", "a").then(answered);
  void fake.subscribe("forwards_watch", null, () => undefined).then(answered);
  await new Promise((resolve) => setTimeout(resolve, 5));
  expect(answered).not.toHaveBeenCalled();
});

test("a stream's batches are numbered from 1, and a list's carry the last view it was asked for", async () => {
  const fake = createFake();
  const { received, opened } = listening(fake);
  const id = await opened;
  const list = fake.stream("list_subscribe");
  expect(list.id).toBe(id);

  list.push(listBatch());
  await fake.invoke("list_set_view", { id, view: 2, ...QUERY });
  list.push(listBatch());
  list.push({ ...listBatch(), view: 1 });
  list.push({ ...listBatch(), seq: 9 });
  list.push(listBatch());
  expect(received.map(({ seq, view }) => [seq, view])).toEqual([
    [1, 0],
    [2, 2],
    [3, 1],
    [9, 2],
    [10, 2],
  ]);
});

test("a list's batches carry the view the core took: not one it refused, not one it has yet to answer", async () => {
  const fake = createFake();
  const { received, opened } = listening(fake);
  const id = await opened;
  const list = fake.stream("list_subscribe");
  const views = () => received.map(({ view }) => view);

  fake.reply("list_set_view", () => {
    throw new IpcError("filter.invalid-regex", "no regex");
  });
  await expect(
    fake.invoke("list_set_view", { id, view: 1, ...QUERY }),
  ).rejects.toMatchObject({ code: "filter.invalid-regex" });
  list.push(listBatch());

  const waiting = fake.hold("list_set_view");
  const asked = fake.invoke("list_set_view", { id, view: 2, ...QUERY });
  list.push(listBatch());
  waiting.release(null);
  await asked;
  list.push(listBatch());
  expect(views()).toEqual([0, 0, 2]);
});

test("each open of a command gets an id of its own, and the acks of a stream are its own", async () => {
  const fake = createFake();
  const first = listening(fake);
  const second = listening(fake);
  const [one, two] = await Promise.all([first.opened, second.opened]);
  expect(one).not.toBe(two);

  const [older, newer] = fake.streams("list_subscribe");
  older?.push(listBatch());
  await fake.invoke("list_ack", { id: two, seq: 1 });
  await fake.invoke("list_ack", { id: one, seq: 1 });
  expect(older?.acks).toEqual([1]);
  expect(newer?.acks).toEqual([1]);
  await fake.invoke("list_ack", { id: one, seq: 2 });
  expect(older?.acks).toEqual([1, 2]);
  expect(newer?.acks).toEqual([1]);
});

test("a stream picked by its request is the newest that fits, and one that was never opened fails the test naming it", () => {
  const fake = createFake();
  void fake.subscribe("list_subscribe", QUERY, () => undefined);
  void fake.subscribe(
    "list_subscribe",
    { ...QUERY, text: "api" },
    () => undefined,
  );
  void fake.subscribe("list_subscribe", QUERY, () => undefined);
  expect(
    fake.stream("list_subscribe", ({ text }) => text === "api").request.text,
  ).toBe("api");
  expect(fake.streams("list_subscribe")).toHaveLength(3);
  expect(() => fake.stream("object_open")).toThrow("object_open");
});

test("a message pushed before the open answers is delivered before the answer", async () => {
  const fake = createFake();
  let answer: (reply: ReturnType<typeof catalog>) => void = () => undefined;
  fake.reply(
    "contexts_watch",
    new Promise<ReturnType<typeof catalog>>((resolve) => {
      answer = resolve;
    }),
  );
  const heard: string[] = [];
  const opened = fake
    .subscribe("contexts_watch", null, () => {
      heard.push("message");
    })
    .then(() => {
      heard.push("answer");
    });
  fake.stream("contexts_watch").push(catalog(context("dev")));
  answer(catalog());
  await opened;
  expect(heard).toEqual(["message", "answer"]);
});

test("a function reply is given the stream it opens, and what it pushes comes with the open", async () => {
  const fake = createFake();
  fake.reply("shell_open", (request, shell) => {
    shell.push({ state: "running" });
    shell.push(`output of ${String(request.id)}`);
    return null;
  });
  const messages: ShellMessage[] = [];
  await fake.subscribe(
    "shell_open",
    { id: 7, cols: 80, rows: 24 },
    (message) => {
      messages.push(message);
    },
  );
  expect(messages[0]).toEqual({ state: "running" });
  expect(new TextDecoder().decode(messages[1] as ArrayBuffer)).toBe(
    "output of 7",
  );
});

test("a terminal's acks are the bytes the webview acknowledged, by the session it opened", async () => {
  const fake = createFake();
  await fake.subscribe("shell_open", { id: 7, cols: 80, rows: 24 }, () => {
    return undefined;
  });
  await fake.invoke("shell_ack", { id: 7, bytes: 5 });
  await fake.invoke("shell_ack", { id: 7, bytes: 9 });
  await fake.invoke("shell_ack", { id: 8, bytes: 1 });
  expect(fake.stream("shell_open").acks).toEqual([5, 9]);
});

test("an ended channel hears nothing more, and a push after it is a mistake of the test", async () => {
  const fake = createFake();
  const { received, opened } = listening(fake);
  await opened;
  const list = fake.stream("list_subscribe");
  list.push(listBatch());
  list.end();
  expect(() => {
    list.push(listBatch());
  }).toThrow("list_subscribe");
  expect(received).toHaveLength(1);
});

function holding() {
  const fake = createFake();
  const { received, opened } = listening(fake);
  const list = fake.stream("list_subscribe");
  list.holdUnacked();
  const texts = () =>
    received.map(({ seq, total }) => `${String(seq)}:${String(total)}`);
  return { fake, list, opened, texts };
}

test("a batch pushed while one waits for its ack is held, a later push replaces it with the batch the core would send, and it goes with the ack", async () => {
  const { fake, list, opened, texts } = holding();
  const id = await opened;
  list.push(listBatch({ total: 1 }));
  list.push(listBatch({ total: 2 }));
  list.push(listBatch({ total: 3 }));
  expect(texts()).toEqual(["1:1"]);
  expect(list.sent).toEqual([1]);

  await fake.invoke("list_ack", { id, seq: 1 });
  expect(texts()).toEqual(["1:1", "2:3"]);
  expect(list.sent).toEqual([1, 2]);
  expect(list.acks).toEqual([1]);
  await fake.invoke("list_ack", { id, seq: 2 });
  expect(texts()).toEqual(["1:1", "2:3"]);

  list.push(listBatch({ total: 4 }));
  expect(texts()).toEqual(["1:1", "2:3", "3:4"]);
});

test("an ack of a seq that is not the waiting one releases nothing", async () => {
  const { fake, list, opened, texts } = holding();
  const id = await opened;
  list.push(listBatch({ total: 1 }));
  list.push(listBatch({ total: 2 }));
  await fake.invoke("list_ack", { id, seq: 7 });
  expect(texts()).toEqual(["1:1"]);
});

test("an ack releases the batch held by the stream it names, not by the newest", async () => {
  const fake = createFake();
  const first = listening(fake);
  const second = listening(fake);
  const [one, two] = await Promise.all([first.opened, second.opened]);
  const [older, newer] = fake.streams("list_subscribe");
  older?.holdUnacked();
  newer?.holdUnacked();
  for (const list of [older, newer]) {
    list?.push(listBatch({ total: 1 }));
    list?.push(listBatch({ total: 2 }));
  }
  expect(first.received).toHaveLength(1);
  expect(second.received).toHaveLength(1);
  await fake.invoke("list_ack", { id: two, seq: 1 });
  expect(first.received).toHaveLength(1);
  expect(second.received).toHaveLength(2);
  await fake.invoke("list_ack", { id: one, seq: 1 });
  expect(first.received).toHaveLength(2);
});

test("a context added to the catalog is a space of its own, and one of a known name replaces it", async () => {
  const fake = createFake();
  fake.contexts(context("dev"), context("prod-eu", { color: "blue" }));
  const names = (await catalogOf(fake)).map(({ name }) => name);
  expect(names).toEqual(["prod-eu", "dev"]);
  expect((await catalogOf(fake))[0]?.color).toBe("blue");
  const spaces = await fake.invoke("spaces_list", null);
  expect(spaces.map(({ id }) => id)).toEqual(["prod-eu", "dev"]);
  await expect(fake.invoke("space_open", "dev")).resolves.toEqual(spaces[1]);
});

test("a space closed or opened leaves or joins the list, which a test may give in place of a space for each context", async () => {
  const fake = createFake();
  fake.contexts(context("dev"), context("qa"));
  const ids = async () =>
    (await fake.invoke("spaces_list", null)).map(({ id }) => id);
  await fake.invoke("space_close", "prod-eu");
  expect(await ids()).toEqual(["dev", "qa"]);
  await fake.invoke("space_open", "prod-eu");
  await fake.invoke("space_open", "dev");
  expect(await ids()).toEqual(["dev", "qa", "prod-eu"]);
  fake.spaces(space("both", ["dev", "qa"]));
  expect(await ids()).toEqual(["both"]);
});

test("a space of a context the catalog the test gave does not list fails the test", async () => {
  const fake = new FakeBackend();
  await expect(fake.invoke("space_open", "gone")).rejects.toThrow("gone");
  expect(() => {
    fake.dispose();
  }).toThrow(/space_open: Error: no context gone is in the catalog/);
});

test("giving up a plan answers null without a script, and the call is logged", async () => {
  const fake = createFake();
  await expect(fake.invoke("command_cancel", 4)).resolves.toBeNull();
  expect(fake.requests("command_cancel")).toEqual([4]);
});

test("a context added while the catalog is watched is told to the watch, and reading the catalog tells nothing", async () => {
  const fake = createFake();
  const told: string[][] = [];
  await fake.subscribe("contexts_watch", null, ({ contexts }) => {
    told.push(contexts.map(({ name }) => name));
  });
  fake.contexts(context("dev"));
  fake.contexts();
  expect(told).toEqual([["prod-eu", "dev"]]);
});

async function catalogOf(fake: FakeBackend) {
  return (await fake.subscribe("contexts_watch", null, () => undefined))
    .contexts;
}

test("an action answers its plan under a new id each time, and running an id it gave sends its events, or refuses", async () => {
  const fake = createFake();
  const scaling = plan({ id: 40, question: "Scale web?" });
  fake.action(
    scaling,
    { refuse: "policy.blocked", message: "no" },
    (request) => request.action === "scale",
  );
  fake.action(plan({ id: 3 }), [
    { state: "running", text: "Deleting", sending: false },
    { state: "done", text: "Deleted", undoUntil: null },
  ]);
  const deleting: PlanRequest = {
    action: "delete",
    space: "prod-eu",
    targets: [],
  };

  const first = await fake.invoke("command_plan", deleting);
  const second = await fake.invoke("command_plan", deleting);
  expect([first.id, second.id]).toEqual([3, 4]);
  expect(first).toEqual(plan({ id: 3 }));
  const scale = await fake.invoke("command_plan", {
    action: "scale",
    space: "prod-eu",
    target: { gvr: QUERY.gvr, namespaced: true, namespace: "a", name: "web" },
    replicas: 2,
  });
  expect(scale).toEqual(scaling);
  expect(scale.id).toBe(40);

  const events: string[] = [];
  await fake.subscribe("command_execute", { plan: 4, typed: null }, (event) => {
    events.push(event.state);
  });
  expect(events).toEqual(["running", "done"]);
  await expect(
    fake.subscribe(
      "command_execute",
      { plan: 40, typed: null },
      () => undefined,
    ),
  ).rejects.toMatchObject({ code: "policy.blocked", message: "no" });
});

test("a plan id given twice, by actions whose ids meet, fails the test as the core never reuses one", async () => {
  const fake = new FakeBackend();
  fake.action(plan({ id: 1 }), [], (request) => request.action === "delete");
  fake.action(plan({ id: 2 }), [], (request) => request.action === "scale");
  const deleting: PlanRequest = {
    action: "delete",
    space: "prod-eu",
    targets: [],
  };
  expect((await fake.invoke("command_plan", deleting)).id).toBe(1);
  expect((await fake.invoke("command_plan", deleting)).id).toBe(2);
  await expect(
    fake.invoke("command_plan", {
      action: "scale",
      space: "prod-eu",
      target: { gvr: QUERY.gvr, namespaced: true, namespace: "a", name: "web" },
      replicas: 2,
    }),
  ).rejects.toThrow("plan 2 was made twice");
  expect(() => {
    fake.dispose();
  }).toThrow(/command_plan: Error: plan 2 was made twice/);
});

test("a plan nobody asked for, and a request no action accepts, fail the test that scripted the action", async () => {
  const fake = new FakeBackend();
  fake.action(plan({ id: 3 }), [], (request) => request.action === "delete");
  await expect(
    fake.subscribe(
      "command_execute",
      { plan: 9, typed: null },
      () => undefined,
    ),
  ).rejects.toThrow("no plan 9 was made");
  await expect(
    fake.invoke("command_plan", { action: "startOver" }),
  ).rejects.toThrow("no action is scripted for a startOver plan");
  expect(() => {
    fake.dispose();
  }).toThrow(/command_execute: Error: no plan 9 was made/);
  expect(() => {
    fake.dispose();
  }).toThrow(/command_plan: Error: no action is scripted/);
});

test("a pods list's first batch holds every row of it in its window", () => {
  const rows = [podRow("api-0"), podRow("api-1", { status: "Pending" })];
  const batch = firstBatch(POD_COLUMNS, rows);
  expect(batch.window).toEqual({
    start: 0,
    items: ["prod-eu/payments/api-0", "prod-eu/payments/api-1"],
  });
  expect(batch.runs).toEqual([{ of: "row", lined: false, count: 2 }]);
  expect(batch.total).toBe(2);
  expect(batch.upserts[1]?.cells[3]).toBe("Pending");
});
