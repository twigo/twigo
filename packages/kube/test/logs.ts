import { act } from "@testing-library/react";
import { vi } from "vitest";
import {
  IpcError,
  type LogEntries,
  type LogEntry,
  type LogMatches,
  type LogsSession,
  type TextRange,
} from "@twigo/protocol";
import {
  logBatch,
  type FakeBackend,
  type Pushed,
} from "@twigo/protocol/testing";

export function line(
  id: number,
  text = `request ${String(id)} served`,
  marks: readonly TextRange[] = [],
): LogEntry {
  return {
    type: "line",
    id,
    pod: "auth-api-7f9c8d6b5-h8lbx",
    container: "api",
    time: `2026-11-03T10:40:${String(id % 60).padStart(2, "0")}.000000000Z`,
    level: null,
    text,
    styles: [],
    marks: [...marks],
  };
}

export const MARKED: readonly TextRange[] = [{ start: 0, end: 7 }];

/** Lines of ids from 1, those of `matching` marked as a search for "request" marks them. */
export function lines(count: number, matching: readonly number[] = []) {
  return Array.from({ length: count }, (_, at) =>
    line(at + 1, undefined, matching.includes(at + 1) ? MARKED : []),
  );
}

export function listing(entries: readonly LogEntry[], start = 0): LogEntries {
  return { start, entries: [...entries], around: null };
}

export function matches(
  entries: readonly number[],
  count = entries.length,
): LogMatches {
  return { count, entries: [...entries] };
}

/** Refuses a view whose filter is `/(/`, as the core does a regex that is none. */
export function refusingFilters(fake: FakeBackend): void {
  fake.reply("logs_set_view", ({ view }) => {
    if (view.filter === "/(/") {
      throw new IpcError(
        "filter.invalid-regex",
        "the search /(/ is no regex: Invalid regular expression",
      );
    }
    return null;
  });
}

/** Resolves at the session's next publish. */
export function published(session: LogsSession): Promise<void> {
  return new Promise<void>((done) => {
    const off = session.subscribe(() => {
      off();
      done();
    });
  });
}

/** Waits until the webview has sent `count` changes of the view, the core taking them in order. */
export function viewsSent(fake: FakeBackend, count: number) {
  return vi.waitFor(() => {
    if (fake.requests("logs_set_view").length < count) {
      throw new Error(`fewer than ${String(count)} views were sent`);
    }
  });
}

/** Tells the session of `fake` one batch, which it publishes once its frame has drawn. */
export async function told(
  fake: FakeBackend,
  session: LogsSession,
  rest: Partial<Pushed<"logs_open">>,
): Promise<void> {
  await act(async () => {
    const next = published(session);
    fake.stream("logs_open").push(logBatch(rest));
    await next;
  });
}
