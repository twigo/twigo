import { expect, test, vi } from "vitest";
import type { ShellEvent } from "./generated";
import { ShellSession, type ShellOutput } from "./shell";
import { createFake } from "./testing";

const OPEN = { id: 7, cols: 80, rows: 24 };

function opened(output = vi.fn<ShellOutput>()) {
  const fake = createFake();
  const inputs = fake.hold("shell_input");
  const acks = fake.hold("shell_ack");
  const resizes = fake.hold("shell_resize");
  const report = vi.fn();
  const session = new ShellSession(fake, OPEN, output, report);
  return {
    fake,
    inputs,
    acks,
    resizes,
    session,
    output,
    report,
    shell: fake.stream("shell_open"),
  };
}

const answered = async (held: { release(answer: null): void }) => {
  held.release(null);
  await Promise.resolve();
  await Promise.resolve();
};

const running: ShellEvent = { state: "running" };

test("what is typed while a call is in flight goes in the next one, in order", async () => {
  const { fake, inputs, session, shell } = opened();
  shell.push(running);
  session.input(new Uint8Array([97]));
  session.input(new Uint8Array([98]));
  session.input(new Uint8Array([99, 100]));
  expect(fake.requests("shell_input")).toEqual([{ id: 7, data: [97] }]);
  await answered(inputs);
  expect(fake.requests("shell_input")).toEqual([
    { id: 7, data: [97] },
    { id: 7, data: [98, 99, 100] },
  ]);
  session.input(new Uint8Array([101]));
  expect(fake.requests("shell_input")).toHaveLength(2);
  await answered(inputs);
  expect(fake.requests("shell_input")[2]).toEqual({ id: 7, data: [101] });
});

test("the next input goes after a call failed too, and the failure is reported", async () => {
  const { fake, inputs, session, report, shell } = opened();
  shell.push(running);
  session.input(new Uint8Array([97]));
  session.input(new Uint8Array([98]));
  inputs.refuse("shell.no-container", "no shell");
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
  expect(report).toHaveBeenCalledWith(
    expect.objectContaining({
      code: "shell.no-container",
      message: "no shell",
    }),
  );
  expect(fake.requests("shell_input")).toEqual([
    { id: 7, data: [97] },
    { id: 7, data: [98] },
  ]);
});

test("what is typed while the shell connects goes, while it waits for a place it is dropped, and after it ended nothing goes", async () => {
  const { fake, inputs, session, shell } = opened();
  session.input(new Uint8Array([97]));
  expect(fake.requests("shell_input")).toEqual([{ id: 7, data: [97] }]);
  await answered(inputs);
  shell.push({ state: "queued" });
  session.input(new Uint8Array([98]));
  expect(fake.requests("shell_input")).toHaveLength(1);
  shell.push({ state: "connecting" });
  session.input(new Uint8Array([99]));
  expect(fake.requests("shell_input")[1]).toEqual({ id: 7, data: [99] });
  await answered(inputs);
  shell.push(running);
  shell.push({ state: "ended", end: { reason: "exited", code: 0 } });
  session.input(new Uint8Array([100]));
  expect(fake.requests("shell_input")).toHaveLength(2);
});

test("acks count the bytes the terminal parsed, and wait for its callback", async () => {
  const { fake, acks, session, output, shell } = opened();
  shell.push("hello");
  shell.push("world!!");
  expect(output).toHaveBeenCalledTimes(2);
  expect(Array.from(output.mock.calls[0]?.[0] ?? [])).toEqual([
    104, 101, 108, 108, 111,
  ]);
  expect(fake.requests("shell_ack")).toEqual([]);
  output.mock.calls[0]?.[1]();
  expect(fake.requests("shell_ack")).toEqual([{ id: 7, bytes: 5 }]);
  output.mock.calls[1]?.[1]();
  expect(fake.requests("shell_ack")).toHaveLength(1);
  await answered(acks);
  expect(fake.requests("shell_ack")).toEqual([
    { id: 7, bytes: 5 },
    { id: 7, bytes: 7 },
  ]);
  expect(session.getSnapshot()).toEqual({ state: "connecting" });
});

test("acks gathered while one is in flight are summed", async () => {
  const { fake, acks, output, shell } = opened();
  for (const text of ["a", "bb", "ccc", "dddd"]) shell.push(text);
  output.mock.calls[0]?.[1]();
  output.mock.calls[1]?.[1]();
  output.mock.calls[2]?.[1]();
  output.mock.calls[3]?.[1]();
  await answered(acks);
  expect(fake.requests("shell_ack")).toEqual([
    { id: 7, bytes: 1 },
    { id: 7, bytes: 9 },
  ]);
});

test("each event is the state, and ended comes last", () => {
  const { session, output, shell } = opened();
  const seen: ShellEvent[] = [];
  session.subscribe(() => {
    seen.push(session.getSnapshot());
  });
  expect(session.getSnapshot()).toEqual({ state: "connecting" });
  shell.push({ state: "queued" });
  shell.push({ state: "connecting" });
  shell.push(running);
  shell.push("bye");
  const end = { reason: "exited", code: 3 } as const;
  shell.push({ state: "ended", end });
  shell.push("late");
  shell.push(running);
  expect(seen.map(({ state }) => state)).toEqual([
    "queued",
    "connecting",
    "running",
    "ended",
  ]);
  expect(session.getSnapshot()).toEqual({ state: "ended", end });
  expect(output).toHaveBeenCalledTimes(1);
});

test("a shell that could not be opened ends as failed, in the error's words", async () => {
  const fake = createFake();
  fake.refuse(
    "shell_open",
    "bus.not-waiting",
    "no plan 4 waits to open a shell",
  );
  const session = new ShellSession(fake, OPEN, vi.fn(), vi.fn());
  await Promise.resolve();
  await Promise.resolve();
  expect(session.getSnapshot()).toMatchObject({
    state: "ended",
    end: {
      reason: "failed",
      error: { kind: "notFound", message: "no plan 4 waits to open a shell" },
    },
  });
});

test("a resize that changes nothing sends nothing, and one that does goes once the shell runs", async () => {
  const { fake, resizes, session, shell } = opened();
  session.resize(80, 24);
  shell.push(running);
  session.resize(80, 24);
  expect(fake.requests("shell_resize")).toEqual([]);
  session.resize(100, 30);
  expect(fake.requests("shell_resize")).toEqual([
    { id: 7, cols: 100, rows: 30 },
  ]);
  session.resize(120, 40);
  session.resize(100, 30);
  expect(fake.requests("shell_resize")).toHaveLength(1);
  await answered(resizes);
  expect(fake.requests("shell_resize")).toEqual([
    { id: 7, cols: 100, rows: 30 },
  ]);
});

test("a size changed while the shell connects goes when it runs", () => {
  const { fake, session, shell } = opened();
  session.resize(90, 20);
  expect(fake.requests("shell_resize")).toEqual([]);
  shell.push({ state: "queued" });
  shell.push(running);
  expect(fake.requests("shell_resize")).toEqual([
    { id: 7, cols: 90, rows: 20 },
  ]);
});

test("closing tells Rust once, and stops what came after", () => {
  const { fake, session, output, shell } = opened();
  shell.push(running);
  session.close();
  session.close();
  shell.push("late");
  session.input(new Uint8Array([97]));
  expect(fake.requests("shell_close")).toEqual([7]);
  expect(output).not.toHaveBeenCalled();
  expect(fake.requests("shell_input")).toEqual([]);
});
