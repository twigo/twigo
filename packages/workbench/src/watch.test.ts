import { expect, test, vi } from "vitest";
import { newest, Watch } from "./watch";

function fake() {
  let send: (change: string) => void = () => undefined;
  let answer: (snapshot: string) => void = () => undefined;
  let fail: (error: unknown) => void = () => undefined;
  const heard = vi.fn();
  const watch = new Watch<string>((on) => {
    send = on;
    return new Promise((resolve, reject) => {
      answer = resolve;
      fail = reject;
    });
  }, heard);
  return {
    watch,
    heard,
    send: (change: string) => {
      send(change);
    },
    answer: (snapshot: string) => {
      answer(snapshot);
    },
    fail: (error: unknown) => {
      fail(error);
    },
  };
}

test("changes that come before the answer come with it, in order, and are not heard as changes", async () => {
  const { watch, heard, send, answer } = fake();
  const started = watch.start();
  send("a");
  send("b");
  answer("old");
  const answered = await started;
  expect(answered).toEqual({ snapshot: "old", early: ["a", "b"] });
  expect(heard).not.toHaveBeenCalled();
});

test("changes that come after the answer are heard, in order", async () => {
  const { watch, heard, send, answer } = fake();
  const started = watch.start();
  answer("old");
  await started;
  send("a");
  send("b");
  expect(heard.mock.calls).toEqual([["a"], ["b"]]);
});

test("the newest state is the last change before the answer, else the answer", () => {
  expect(newest({ snapshot: "old", early: ["a", "b"] })).toBe("b");
  expect(newest({ snapshot: "old", early: [] })).toBe("old");
});

test("a subscription that fails rejects with why, and the watch still hears what its channel sent before and sends after, in order", async () => {
  const { watch, heard, send, fail } = fake();
  const started = watch.start();
  send("a");
  const error = new Error("denied");
  fail(error);
  await expect(started).rejects.toBe(error);
  expect(watch.closed).toBe(false);
  send("b");
  expect(heard.mock.calls).toEqual([["a"], ["b"]]);

  const left = fake();
  const closing = left.watch.start();
  left.send("a");
  left.watch.close();
  left.fail(error);
  await expect(closing).rejects.toBe(error);
  left.send("b");
  expect(left.heard).not.toHaveBeenCalled();
});

test("a closed watch hears no change, though Rust cannot stop sending it, and one closed before its answer still answers", async () => {
  const { watch, heard, send, answer } = fake();
  const started = watch.start();
  send("a");
  watch.close();
  send("b");
  answer("old");
  expect(await started).toEqual({ snapshot: "old", early: ["a"] });
  send("c");
  expect(heard).not.toHaveBeenCalled();
});
