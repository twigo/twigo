import { expect, test } from "vitest";
import type { Measured, Touches } from "./driver";
import { fullRun, type Steps } from "./order";
import { ListProbe } from "./probe";

const measured = { rows: 5000 } as Measured;
const touches: Touches = {
  keys: { last: [30], first: [20], lastError: null, firstError: null },
  filter: {
    filterMs: [40],
    clearMs: [50],
    filterError: null,
    clearError: null,
  },
};

function recorded(overrides: Partial<Steps> = {}) {
  const calls: string[] = [];
  const written = new Map<string, unknown>();
  const step = (name: string) => () => {
    calls.push(name);
    return Promise.resolve();
  };
  const steps: Steps = {
    measure: () => {
      calls.push("measure");
      return Promise.resolve({ measured, list: new ListProbe() });
    },
    write: (name, value) => {
      calls.push(`write ${name}`);
      written.set(name, value);
      return Promise.resolve();
    },
    idle: step("idle"),
    back: step("back"),
    touch: () => {
      calls.push("touch");
      return Promise.resolve(touches);
    },
    sessions: (rows) => {
      calls.push(`sessions of ${String(rows)} rows`);
      return Promise.resolve();
    },
    sessionsFailed: (error) => {
      calls.push("sessions failed");
      written.set("sessions-failure", error);
      return Promise.resolve();
    },
    idleSessions: step("idle sessions"),
    quit: step("quit"),
    ...overrides,
  };
  return { steps, calls, written };
}

test("the judged rows are written and the idle sample is taken before the keys and the filter, and the sessions follow them", async () => {
  const { steps, calls } = recorded();
  await fullRun(steps);
  expect(calls).toEqual([
    "measure",
    "write webview",
    "idle",
    "back",
    "touch",
    "write touches",
    "sessions of 5000 rows",
    "idle sessions",
  ]);
});

test("where no sessions are asked for, the app quits once the keys and the filter are written", async () => {
  const { steps, calls } = recorded({ sessions: null });
  await fullRun(steps);
  expect(calls).toEqual([
    "measure",
    "write webview",
    "idle",
    "back",
    "touch",
    "write touches",
    "quit",
  ]);
});

test("a window that does not come back is the cause the keys, the filter and the sessions all give", async () => {
  const gone = new Error("the document did not turn visible within 90000 ms");
  const { steps, calls, written } = recorded({
    back: () => Promise.reject(gone),
  });
  await fullRun(steps);
  expect(calls).toEqual([
    "measure",
    "write webview",
    "idle",
    "write touches",
    "sessions failed",
    "idle sessions",
  ]);
  const { keys, filter } = written.get("touches") as Touches;
  expect([
    keys.lastError,
    keys.firstError,
    filter.filterError,
    filter.clearError,
  ]).toEqual(Array<string>(4).fill(gone.message));
  expect(written.get("sessions-failure")).toBe(gone);
});
