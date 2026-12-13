import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Cause, SpaceScope } from "./generated";
import { AttentionView, INITIAL_ATTENTION } from "./attention";
import { attentionBatch, createFake, drivenFrames } from "./testing";

const QUERY: SpaceScope = { space: "prod-eu", namespaces: ["payments"] };

const CAUSE: Cause = {
  uid: "uid-checkout-api",
  workload: {
    group: "apps",
    version: "v1",
    kind: "Deployment",
    namespace: "payments",
    name: "checkout-api",
  },
  finding: {
    tone: "danger",
    title: "checkout-api can't start on revision 4",
    detail: [{ type: "text", text: "2 pods print CrashLoopBackOff." }],
    message: null,
    logs: null,
  },
  failing: 2,
  pods: [],
};

async function viewing() {
  const fake = createFake();
  const { frames, draw } = drivenFrames();
  const view = new AttentionView(fake, frames, QUERY);
  await vi.runAllTimersAsync();
  return { fake, view, draw, stream: fake.stream("attention_open") };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

test("it opens the space's scope, says nothing is listed before its first batch, and shows each batch whole", async () => {
  const { fake, view, stream } = await viewing();
  expect(fake.requests("attention_open")).toEqual([QUERY]);
  expect(view.getSnapshot()).toBe(INITIAL_ATTENTION);
  stream.push(attentionBatch({ total: 1, causes: [CAUSE] }));
  expect(view.getSnapshot().causes).toEqual([CAUSE]);
  stream.push(attentionBatch({ status: { state: "connecting" } }));
  expect(view.getSnapshot().causes).toEqual([]);
  expect(view.getSnapshot().status).toEqual({ state: "connecting" });
});

test("each batch is acknowledged by its number on the next frame, and closing ends the subscription", async () => {
  const { fake, view, draw, stream } = await viewing();
  stream.push(attentionBatch());
  stream.push(attentionBatch({ causes: [CAUSE] }));
  expect(fake.requests("attention_ack")).toEqual([]);
  draw();
  await vi.runAllTimersAsync();
  expect(fake.requests("attention_ack")).toEqual([{ id: 1, seq: 2 }]);
  view.close();
  await vi.runAllTimersAsync();
  expect(fake.requests("attention_close")).toEqual([1]);
});
