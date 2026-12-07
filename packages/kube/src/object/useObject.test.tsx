import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ObjectQuery, Overview } from "@twigo/protocol";
import { createFake, createFrames, objectBatch } from "@twigo/protocol/testing";
import { useObject } from "./useObject";
import { serving } from "../../test/cluster";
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
  history: false,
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

/** A fake whose opens answer with an id at once and send a batch when told to. */
function backend() {
  const fake = createFake();
  fake.reply("object_open", () => fake.streams("object_open").length);
  const send = (index: number, name: string) => {
    act(() => {
      fake
        .streams("object_open")
        [index]?.push(objectBatch({ overview: document(name) }));
    });
  };
  return { fake, send };
}

test("an object opened again shows nothing of the view it closed", async () => {
  const { fake, send } = backend();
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
  expect(fake.requests("object_close")).toContain(1);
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
  const fake = serving(createFake());
  const acks = () => fake.requests("object_ack").map(({ seq }) => seq);
  const frames = createFrames();
  const { result, rerender } = renderHook(
    ({ shown }) => useObject(fake, frames, PAYMENTS_API, PARTS, shown),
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
  const fake = serving(createFake());
  const acks = () => fake.requests("object_ack").map(({ id }) => id);
  const frames = createFrames();
  const { rerender } = renderHook(
    ({ query, shown }) => useObject(fake, frames, query, PARTS, shown),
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
