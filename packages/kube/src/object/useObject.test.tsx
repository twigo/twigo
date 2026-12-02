import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  Backend,
  ObjectBatch,
  ObjectQuery,
  Overview,
  RequestOf,
} from "@twigo/protocol";
import { createFrames, createMockBackend } from "@twigo/protocol/testing";
import { useObject } from "./useObject";
import { NO_HEADER } from "../../test/object";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const A: ObjectQuery = {
  space: "s",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespaced: true,
  namespace: "payments",
  name: "a",
};

const PARTS = {
  overview: true,
  manifest: false,
  events: false,
  related: false,
  usage: false,
};

function document(name: string): Overview {
  return {
    header: NO_HEADER,
    sections: [
      {
        id: name,
        title: name,
        summary: [],
        tone: null,
        fold: "open",
        blocks: [],
      },
    ],
  };
}

/** A backend whose opens answer with an id at once and send a batch when told to. */
function backend() {
  const sends: ((batch: ObjectBatch) => void)[] = [];
  const closed: number[] = [];
  const fake: Backend = {
    invoke(command, request) {
      if (command === "object_close") closed.push(request as number);
      return Promise.resolve(null as never);
    },
    subscribe(_command, _request, onMessage) {
      sends.push(onMessage);
      return Promise.resolve(sends.length as never);
    },
  };
  const send = (index: number, name: string) => {
    act(() => {
      sends[index]?.({
        seq: 1,
        status: { state: "ready" },
        exists: true,
        overview: document(name),
        manifest: null,
        events: null,
        related: null,
        usage: null,
      });
    });
  };
  return { fake, closed, send };
}

test("an object opened again shows nothing of the view it closed", async () => {
  const { fake, closed, send } = backend();
  const frames = createFrames();
  const { result, rerender } = renderHook<
    ReturnType<typeof useObject>,
    { query: ObjectQuery | undefined }
  >(({ query }) => useObject(fake, frames, query, PARTS), {
    initialProps: { query: A },
  });
  await act(() => vi.runAllTimersAsync());
  send(0, "first view");
  expect(result.current.snapshot.overview?.sections[0]?.id).toBe("first view");

  rerender({ query: undefined });
  rerender({ query: { ...A } });
  await act(() => vi.runAllTimersAsync());
  expect(closed).toContain(1);
  expect(result.current.snapshot.overview).toBeUndefined();
  expect(result.current.values).toBeUndefined();
  send(1, "second view");
  expect(result.current.snapshot.overview?.sections[0]?.id).toBe("second view");
});

const PAYMENTS_API: ObjectQuery = {
  space: "prod-eu",
  gvr: { group: "apps", version: "v1", resource: "deployments" },
  namespaced: true,
  namespace: "payments",
  name: "payments-api",
};

test("an object that does not show holds the ack of its first batch, and sends it once it shows", async () => {
  const mock = createMockBackend("ready");
  const invoke = vi.spyOn(mock, "invoke");
  const acks = () =>
    invoke.mock.calls.flatMap(([command, request]) =>
      command === "object_ack"
        ? [(request as RequestOf<"object_ack">).seq]
        : [],
    );
  const frames = createFrames();
  const { result, rerender } = renderHook(
    ({ shown }) => useObject(mock, frames, PAYMENTS_API, PARTS, shown),
    { initialProps: { shown: false } },
  );
  await act(() => vi.advanceTimersByTimeAsync(2_000));
  expect(result.current.snapshot.status.state).toBe("ready");
  expect(acks()).toEqual([]);

  rerender({ shown: true });
  await act(() => vi.advanceTimersByTimeAsync(2_000));
  expect(acks().slice(0, 1)).toEqual([1]);
});

const OTHER: ObjectQuery = { ...PAYMENTS_API, name: "payments-worker" };

async function asked(before: boolean, now: boolean) {
  const mock = createMockBackend("ready");
  const invoke = vi.spyOn(mock, "invoke");
  const acks = () =>
    invoke.mock.calls.flatMap(([command, request]) =>
      command === "object_ack" ? [(request as RequestOf<"object_ack">).id] : [],
    );
  const frames = createFrames();
  const { rerender } = renderHook(
    ({ query, shown }) => useObject(mock, frames, query, PARTS, shown),
    { initialProps: { query: PAYMENTS_API, shown: before } },
  );
  const settle = () => act(() => vi.advanceTimersByTimeAsync(2_000));
  await settle();
  rerender({ query: PAYMENTS_API, shown: now });
  await settle();
  const first = acks();
  rerender({ query: OTHER, shown: now });
  await settle();
  return { acks, first, rerender, settle };
}

test("a view opened for a new query while its editor is hidden holds the ack of its first batch", async () => {
  const { acks, first, rerender, settle } = await asked(true, false);
  expect(first).toHaveLength(1);
  expect(acks()).toEqual(first);

  rerender({ query: OTHER, shown: true });
  await settle();
  expect(acks()).toHaveLength(2);
});

test("a view opened for a new query while its editor shows acks its first batch", async () => {
  const { acks, first } = await asked(false, true);
  expect(first).toHaveLength(1);
  expect(acks()).toHaveLength(2);
});
