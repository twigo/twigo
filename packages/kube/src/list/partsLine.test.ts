import { expect, test } from "vitest";
import type { Parts, PartState, ViewState } from "@twigo/protocol";
import { partsLine } from "./partsLine";

const FORBIDDEN: ViewState = {
  state: "forbidden",
  verb: "watch",
  resource: "pods",
};

const part = (name: string, state: ViewState, shown = false): PartState => ({
  part: { kind: "namespace", name },
  state,
  shown,
});

const of22 = (...unready: PartState[]): Parts => ({
  count: 22,
  unready,
  omitted: 0,
});

test.each([
  [
    "a forbidden part",
    of22(part("team-b", FORBIDDEN)),
    "Forbidden · 1 of 22 namespaces",
    "error",
    "team-b: You may not watch pods. · server.forbidden",
  ],
  [
    "a part in error",
    of22(
      part("team-b", {
        state: "error",
        error: {
          code: "connect.other",
          kind: "unavailable",
          message: "connection refused",
        },
      }),
    ),
    "Unreachable · 1 of 22 namespaces",
    "error",
    "team-b: connection refused · connect.other",
  ],
  [
    "parts that wait for a stream with no rows",
    of22(
      part("team-x", { state: "queued" }),
      part("team-y", { state: "queued" }),
    ),
    "Waiting for a stream slot · 2 of 22 namespaces",
    "warn",
    "team-x, team-y: no rows yet",
  ],
  [
    "a part that waits for a stream with its rows",
    of22(part("team-x", { state: "queued" }, true)),
    "Waiting for a stream slot · 1 of 22 namespaces",
    "warn",
    "team-x: rows as last listed",
  ],
  [
    "parts that sync",
    of22(
      part("team-a", { state: "syncing", loaded: 1000 }),
      part("team-b", { state: "syncing", loaded: 600 }),
      part("team-c", { state: "syncing", loaded: 250 }),
    ),
    "Loading · 1,850 · 3 of 22 namespaces",
    "idle",
    "team-a (1,000), team-b (600), team-c (250): loading",
  ],
  [
    "parts that connect and parts that sync",
    of22(
      part("team-a", { state: "connecting" }),
      part("team-b", { state: "syncing", loaded: 1200 }),
      part("team-c", { state: "syncing", loaded: 650 }),
    ),
    "Loading · 1,850 · 3 of 22 namespaces",
    "idle",
    "team-a: connecting\nteam-b (1,200), team-c (650): loading",
  ],
  [
    "parts that all connect",
    of22(
      part("team-a", { state: "connecting" }),
      part("team-b", { state: "connecting" }),
    ),
    "Connecting… · 2 of 22 namespaces",
    "idle",
    "team-a, team-b: connecting",
  ],
  [
    "a part without updates",
    of22(part("team-c", { state: "stale" }, true)),
    "No updates · reconnecting · 1 of 22 namespaces",
    "warn",
    "team-c: no updates, reconnecting",
  ],
  [
    "a part whose first list broke off",
    of22(part("team-c", { state: "stale" })),
    "Connecting… · 1 of 22 namespaces",
    "idle",
    "team-c: connecting",
  ],
  [
    "a part that relists",
    of22(part("team-c", { state: "relisting" }, true)),
    "Relisting… · 1 of 22 namespaces",
    "idle",
    "team-c: relisting",
  ],
] as const)(
  "%s says its words and tone and names its parts",
  (_, parts, text, tone, tooltip) => {
    expect(partsLine(parts)).toEqual({ text, tone, tooltip });
  },
);

test("several kinds of trouble: the worst leads and the tooltip lists the rest, the worst first", () => {
  expect(
    partsLine(
      of22(
        part("team-c", { state: "stale" }, true),
        part("team-x", { state: "queued" }),
        part("team-b", FORBIDDEN),
        part("team-d", FORBIDDEN),
      ),
    ),
  ).toEqual({
    text: "Forbidden · 2 of 22 namespaces",
    tone: "error",
    tooltip: [
      "team-b, team-d: You may not watch pods. · server.forbidden",
      "team-x: no rows yet",
      "team-c: no updates, reconnecting",
    ].join("\n"),
  });
});

test("a part of a kind the webview does not know is counted and not named", () => {
  const unknown = {
    part: { kind: "column", column: "Usage" },
    state: { state: "queued" },
    shown: false,
  } as unknown as PartState;
  expect(
    partsLine(of22(part("team-x", { state: "queued" }), unknown))?.tooltip,
  ).toBe("team-x and 1 more: no rows yet");
  expect(partsLine(of22(unknown))?.tooltip).toBe("1 part: no rows yet");
});

test("a list of one part, or with every part ready, says nothing of its parts", () => {
  expect(
    partsLine({ count: 1, unready: [part("team-b", FORBIDDEN)], omitted: 0 }),
  ).toBeUndefined();
  expect(partsLine({ count: 22, unready: [], omitted: 0 })).toBeUndefined();
});

test("a part that cannot connect names its cause in the parts' tooltip", () => {
  const cause = {
    code: "connect.certificate",
    kind: "unavailable",
    message: "The server's certificate is not trusted",
  } as const;
  const line = partsLine({
    count: 2,
    unready: [
      {
        part: { kind: "namespace", name: "team-a" },
        state: { state: "connecting", cause },
        shown: false,
      },
    ],
    omitted: 0,
  });
  expect(line?.tooltip).toBe("team-a: connecting · certificate not trusted");

  const broken = partsLine({
    count: 2,
    unready: [
      {
        part: { kind: "namespace", name: "team-c" },
        state: {
          state: "stale",
          cause: { ...cause, code: "connect.lost", message: "lost" },
        },
        shown: false,
      },
    ],
    omitted: 0,
  });
  expect(broken?.tooltip).toBe("team-c: connecting · connection lost");
});
