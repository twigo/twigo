import { act } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { McpClient } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { Agents, ASK_LASTS_MS } from "./service";
import { client, grant } from "./fake";

afterEach(() => {
  vi.useRealTimers();
});

const CLAUDE = client("a1", "Claude Code", { made: 2_000 });
const CURSOR = client("b2", "Cursor", { made: 1_000 });

function knowing() {
  const fake = createFake();
  fake.reply("mcp_clients", [CLAUDE, CURSOR]);
  return fake;
}

async function watching(fake: FakeBackend = knowing()) {
  const report = vi.fn();
  const agents = new Agents(fake, { run: vi.fn() }, report, vi.fn());
  await act(() => agents.watch());
  return { agents, fake, report };
}

function ask(
  fake: FakeBackend,
  over: Partial<{ client: string; label: string; context: string; at: number }>,
) {
  act(() => {
    fake.stream("agents_watch").push({
      event: "asked",
      client: "a1",
      label: "Claude Code",
      context: "prod-eu",
      at: Date.now(),
      ...over,
    });
  });
}

function changed(fake: FakeBackend) {
  return act(async () => {
    fake.stream("agents_watch").push({ event: "changed" });
    await Promise.resolve();
  });
}

test("watching opens the follower and lists the clients, the newest first", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", [CURSOR, CLAUDE]);
  const { agents } = await watching(fake);
  expect(fake.requests("agents_watch")).toEqual([null]);
  expect(agents.clients.map(({ label }) => label)).toEqual([
    "Claude Code",
    "Cursor",
  ]);
  expect(agents.unreadable).toBeUndefined();
});

test("an older read that answers last never replaces a newer one", async () => {
  const fake = createFake();
  const answers: ((clients: McpClient[]) => void)[] = [];
  fake.reply(
    "mcp_clients",
    () =>
      new Promise<McpClient[]>((resolve) => {
        answers.push(resolve);
      }),
  );
  const agents = new Agents(fake, { run: vi.fn() }, vi.fn(), vi.fn());
  const first = act(() => agents.refresh());
  const second = act(() => agents.refresh());
  answers[1]?.([CURSOR]);
  await second;
  answers[0]?.([CLAUDE, CURSOR]);
  await first;
  expect(agents.clients).toEqual([CURSOR]);
});

test("a changed event reads the clients again", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", []);
  const { agents } = await watching(fake);
  fake.reply("mcp_clients", [CLAUDE]);
  await changed(fake);
  expect(agents.clients).toEqual([CLAUDE]);
});

test("grants the core cannot read leave no clients, say why, and report nothing", async () => {
  const fake = createFake();
  fake.refuse(
    "mcp_clients",
    "grants.unreadable",
    "grants.json cannot be read, so Twigo changes no grant until it starts again with one it can read",
  );
  const { agents, report } = await watching(fake);
  expect(agents.clients).toEqual([]);
  expect(agents.unreadable?.code).toBe("grants.unreadable");
  expect(agents.unreadable?.message).toContain("changes no grant");
  expect(report).not.toHaveBeenCalled();
});

test("a failure to read the clients that is not an unreadable file is reported and leaves the list", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", [CLAUDE]);
  const { agents, report } = await watching(fake);
  fake.refuse("mcp_clients", "internal.ipc", "the core did not answer");
  await changed(fake);
  expect(report).toHaveBeenCalledOnce();
  expect(agents.clients).toEqual([CLAUDE]);
  expect(agents.unreadable).toBeUndefined();
});

test("make sends the label and answers what the core made; forget and withdraw send the ids", async () => {
  const fake = createFake();
  const made = {
    id: "c3",
    snippets: [
      { agent: "Codex", place: { kind: "terminal" as const }, text: "codex" },
    ],
  };
  fake.reply("mcp_client_make", made);
  fake.reply("mcp_client_forget", null);
  fake.reply("mcp_grant_withdraw", null);
  const { agents } = await watching(fake);
  await expect(agents.make("Codex")).resolves.toEqual(made);
  await agents.forget("a1");
  await agents.withdraw("a1", "prod-eu");
  expect(fake.requests("mcp_client_make")).toEqual([{ label: "Codex" }]);
  expect(fake.requests("mcp_client_forget")).toEqual(["a1"]);
  expect(fake.requests("mcp_grant_withdraw")).toEqual([
    { client: "a1", context: "prod-eu" },
  ]);
});

test("a refused withdrawal rejects with the core's error", async () => {
  const fake = createFake();
  fake.refuse(
    "mcp_grant_withdraw",
    "grants.unsaved",
    "Twigo could not save it",
  );
  const { agents } = await watching(fake);
  await expect(agents.withdraw("a1", "prod-eu")).rejects.toMatchObject({
    code: "grants.unsaved",
  });
});

test("asks come newest first, and a client asks once for a context", async () => {
  const { agents, fake } = await watching();
  const now = Date.now();
  ask(fake, { context: "prod-eu", at: now + 1 });
  ask(fake, { client: "b2", label: "Cursor", context: "staging", at: now + 2 });
  ask(fake, { context: "prod-eu", at: now + 3 });
  expect(
    agents.asks.map(({ label, context, at }) => [label, context, at - now]),
  ).toEqual([
    ["Claude Code", "prod-eu", 3],
    ["Cursor", "staging", 2],
  ]);
});

test("an ask goes ten minutes after the last time its client asked for its context", async () => {
  vi.useFakeTimers();
  const { agents, fake } = await watching();
  ask(fake, {});
  ask(fake, { client: "b2", label: "Cursor", context: "staging" });
  act(() => {
    vi.advanceTimersByTime(ASK_LASTS_MS - 1000);
  });
  ask(fake, {});
  act(() => {
    vi.advanceTimersByTime(1000);
  });
  expect(agents.asks.map(({ label }) => label)).toEqual(["Claude Code"]);
  act(() => {
    vi.advanceTimersByTime(ASK_LASTS_MS - 2000);
  });
  expect(agents.asks).toHaveLength(1);
  act(() => {
    vi.advanceTimersByTime(1000);
  });
  expect(agents.asks).toEqual([]);
});

test("an ask lasts ten minutes from when the core heard it, however late the page hears it", async () => {
  vi.useFakeTimers();
  const { agents, fake } = await watching();
  ask(fake, { at: Date.now() - ASK_LASTS_MS });
  ask(fake, { context: "staging", at: Date.now() - (ASK_LASTS_MS - 1000) });
  expect(agents.asks.map(({ context }) => context)).toEqual(["staging"]);
  act(() => {
    vi.advanceTimersByTime(1000);
  });
  expect(agents.asks).toEqual([]);
});

test("Not now on another page puts the ask away here too, even one still weighed", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", [CLAUDE, CURSOR]);
  const { agents } = await watching(fake);
  ask(fake, {});
  ask(fake, { client: "b2", label: "Cursor", context: "staging" });
  const read = fake.hold("mcp_clients");
  act(() => {
    fake.stream("agents_watch").push({ event: "changed" });
  });
  ask(fake, { context: "dev" });
  act(() => {
    fake.stream("agents_watch").push({
      event: "dismissed",
      client: "a1",
      context: "prod-eu",
    });
    fake.stream("agents_watch").push({
      event: "dismissed",
      client: "a1",
      context: "dev",
    });
  });
  await act(async () => {
    read.release([CLAUDE, CURSOR]);
    await Promise.resolve();
  });
  expect(agents.asks.map(({ context }) => context)).toEqual(["staging"]);
});

test("dismissing an ask takes only it away, tells the core, and the next ask of it comes back", async () => {
  const { agents, fake } = await watching();
  fake.reply("mcp_ask_dismiss", null);
  ask(fake, {});
  ask(fake, { client: "b2", label: "Cursor", context: "staging" });
  await act(() => agents.dismiss({ client: "a1", context: "prod-eu" }));
  expect(agents.asks.map(({ label }) => label)).toEqual(["Cursor"]);
  expect(fake.requests("mcp_ask_dismiss")).toEqual([
    { client: "a1", context: "prod-eu" },
  ]);
  ask(fake, {});
  expect(agents.asks.map(({ label }) => label)).toEqual([
    "Claude Code",
    "Cursor",
  ]);
});

test("a grant that holds answers its ask, one that moved does not, and a client that is gone takes its asks along", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", [CLAUDE, CURSOR]);
  const { agents } = await watching(fake);
  ask(fake, {});
  ask(fake, { context: "staging" });
  ask(fake, { client: "b2", label: "Cursor", context: "dev" });
  fake.reply("mcp_clients", [
    client("a1", "Claude Code", {
      grants: [
        grant("prod-eu", { holds: "holds" }),
        grant("staging", { holds: "moved" }),
      ],
    }),
    CURSOR,
  ]);
  await changed(fake);
  expect(agents.asks.map(({ context }) => context)).toEqual(["dev", "staging"]);
  fake.reply("mcp_clients", [client("a1", "Claude Code")]);
  await changed(fake);
  expect(agents.asks.map(({ context }) => context)).toEqual(["staging"]);
});

test("an ask for a grant that already holds is not kept, and one for a grant that moved is", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", [
    client("a1", "Claude Code", {
      grants: [
        grant("prod-eu", { holds: "holds" }),
        grant("staging", { holds: "moved" }),
      ],
    }),
  ]);
  const { agents } = await watching(fake);
  ask(fake, {});
  ask(fake, { context: "staging" });
  ask(fake, { context: "dev" });
  expect(agents.asks.map(({ context }) => context)).toEqual(["dev", "staging"]);
});

test("an ask told while the clients are read again is weighed by what that read answers", async () => {
  const fake = createFake();
  const holding = (staging: "holds" | "moved") =>
    client("a1", "Claude Code", {
      grants: [
        grant("prod-eu", { holds: "holds" }),
        grant("staging", { holds: staging }),
      ],
    });
  fake.reply("mcp_clients", [holding("holds")]);
  const { agents } = await watching(fake);
  const read = fake.hold("mcp_clients");
  act(() => {
    fake.stream("agents_watch").push({ event: "changed" });
  });
  ask(fake, {});
  ask(fake, { context: "staging" });
  expect(agents.asks).toEqual([]);
  await act(async () => {
    read.release([holding("moved")]);
    await Promise.resolve();
  });
  expect(agents.asks.map(({ context }) => context)).toEqual(["staging"]);
});

test("an ask is kept only for a client the page knows, by the read under way when it is told", async () => {
  const { agents, fake } = await watching();
  ask(fake, { client: "z9", label: "Zed" });
  expect(agents.asks).toEqual([]);
  const read = fake.hold("mcp_clients");
  act(() => {
    fake.stream("agents_watch").push({ event: "changed" });
  });
  ask(fake, {});
  ask(fake, { client: "b2", label: "Cursor", context: "staging" });
  await act(async () => {
    read.release([CURSOR]);
    await Promise.resolve();
  });
  expect(agents.asks.map(({ label }) => label)).toEqual(["Cursor"]);
});

test("the asks the core tells a page as it starts are weighed once the page has read the clients", async () => {
  const fake = createFake();
  fake.reply("mcp_clients", [CLAUDE]);
  fake.reply("agents_watch", (_request, stream) => {
    for (const [id, label] of [
      ["a1", "Claude Code"],
      ["z9", "Zed"],
    ] as const) {
      stream.push({
        event: "asked",
        client: id,
        label,
        context: "prod-eu",
        at: Date.now(),
      });
    }
    return null;
  });
  const { agents } = await watching(fake);
  expect(agents.asks.map(({ label }) => label)).toEqual(["Claude Code"]);
});

const ON_THE_SHEET = { namespaces: { only: ["a", "b"] }, logs: true };

const holding = (rest: Parameters<typeof grant>[1]) =>
  client("a1", "Claude Code", { grants: [grant("prod-eu", rest)] });

async function sheetOn(clients: readonly McpClient[]) {
  const fake = createFake();
  fake.reply("mcp_clients", [...clients]);
  const { agents } = await watching(fake);
  act(() => {
    agents.openSheet("a1", "prod-eu");
  });
  return { agents, fake };
}

test.each([
  ["its client is forgotten", [CURSOR], CLAUDE],
  ["its grant is withdrawn", [CLAUDE], holding(ON_THE_SHEET)],
  [
    "its namespaces narrow",
    [holding({ ...ON_THE_SHEET, namespaces: { only: ["a"] } })],
    holding(ON_THE_SHEET),
  ],
  [
    "its namespaces become every one",
    [holding({ ...ON_THE_SHEET, namespaces: "all" })],
    holding(ON_THE_SHEET),
  ],
  [
    "its logs go",
    [holding({ ...ON_THE_SHEET, logs: false })],
    holding(ON_THE_SHEET),
  ],
  ["a grant appears under it", [holding({})], CLAUDE],
])("a sheet closes once %s", async (_, after, before) => {
  const { agents, fake } = await sheetOn([before]);
  expect(agents.sheet).toBeDefined();
  fake.reply("mcp_clients", [...after]);
  await changed(fake);
  expect(agents.sheet).toBeUndefined();
});

test("a sheet stays while what it started from is what the client holds, whatever else changes", async () => {
  const { agents, fake } = await sheetOn([holding(ON_THE_SHEET), CURSOR]);
  fake.reply("mcp_clients", [
    holding({ ...ON_THE_SHEET, used: 9_000, holds: "moved" }),
    client("b2", "Cursor", { grants: [grant("prod-eu")] }),
  ]);
  await changed(fake);
  expect(agents.sheet?.current).toMatchObject(ON_THE_SHEET);
});

test("while a client is being made no second one is made, the dialog neither closes nor starts again, and the answer shows its command", async () => {
  const fake = createFake();
  const held = fake.hold("mcp_client_make");
  const { agents } = await watching(fake);
  act(() => {
    agents.connect();
  });
  const first = agents.connectAs("Codex", "Codex");
  await agents.connectAs("Codex", "Codex");
  act(() => {
    agents.closeConnect();
    agents.connect();
  });
  expect(agents.connecting).toMatchObject({ busy: true });
  held.release({ id: "c3", snippets: [] });
  await act(() => first);
  expect(fake.requests("mcp_client_make")).toEqual([{ label: "Codex" }]);
  expect(agents.connecting).toMatchObject({
    busy: false,
    made: { label: "Codex", agent: "Codex" },
  });
  act(() => {
    agents.closeConnect();
  });
  expect(agents.connecting).toBeUndefined();
});
