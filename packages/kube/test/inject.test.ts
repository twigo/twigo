import { expect, test } from "vitest";
import type { Backend } from "@twigo/protocol";
import { injecting } from "./inject";

interface Batch {
  seq: number;
  text: string;
}

function mocked() {
  const channels: ((batch: Batch) => void)[] = [];
  const acked: { id: number; seq: number }[] = [];
  const mock: Backend = {
    invoke: (command, request) => {
      if (command === "list_ack") acked.push(request as never);
      return Promise.resolve(null as never);
    },
    subscribe: (_command, _request, onMessage) => {
      channels.push(onMessage as never);
      return Promise.resolve(channels.length as never);
    },
  };
  const stream = injecting<Batch>(mock, "list_subscribe", "list_ack");
  const open = async () => {
    const received: Batch[] = [];
    await stream.backend.subscribe("list_subscribe", {} as never, (batch) => {
      received.push(batch as never);
    });
    return received;
  };
  const ack = (id: number, seq: number) =>
    stream.backend.invoke("list_ack", { id, seq });
  const texts = (batches: Batch[]) =>
    batches.map(({ seq, text }) => `${String(seq)} ${text}`);
  return { channels, acked, stream, open, ack, texts };
}

test("a batch of the mock that comes while one waits is held, the latest of the held winning, and goes with the ack", async () => {
  const { channels, acked, stream, open, ack, texts } = mocked();
  const received = await open();
  channels[0]?.({ seq: 1, text: "first" });
  stream.inject({ text: "injected" });
  channels[0]?.({ seq: 2, text: "second" });
  expect(texts(received)).toEqual(["1 first"]);

  await ack(1, 1);
  expect(texts(received)).toEqual(["1 first", "2 second"]);
  expect(acked).toEqual([{ id: 1, seq: 1 }]);

  await ack(1, 2);
  expect(acked).toEqual([
    { id: 1, seq: 1 },
    { id: 1, seq: 2 },
  ]);
});

test("a held batch of the mock that an injected one replaces is acknowledged to the mock, which goes on", async () => {
  const { channels, acked, stream, open, ack, texts } = mocked();
  const received = await open();
  channels[0]?.({ seq: 1, text: "first" });
  await ack(1, 1);
  stream.inject({ text: "injected" });
  channels[0]?.({ seq: 2, text: "second" });
  expect(acked).toEqual([{ id: 1, seq: 1 }]);

  stream.inject({ text: "latest" });
  expect(acked).toEqual([
    { id: 1, seq: 1 },
    { id: 1, seq: 2 },
  ]);
  await ack(1, 2);
  expect(texts(received)).toEqual(["1 first", "2 injected", "3 latest"]);
});

test("an ack releases the held batch of the subscription it names, not of the newest", async () => {
  const { channels, stream, open, ack, texts } = mocked();
  await open();
  const received = await open();
  channels[0]?.({ seq: 1, text: "old" });
  channels[1]?.({ seq: 1, text: "new" });
  stream.inject({ text: "injected" });

  await ack(1, 1);
  expect(texts(received)).toEqual(["1 new"]);
  await ack(2, 1);
  expect(texts(received)).toEqual(["1 new", "2 injected"]);
});
