import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError } from "./error";
import { createSocketBackend, type SocketClose } from "./socket";

const OPEN = { id: 7, cols: 80, rows: 24 };

class FakeSocket {
  static all: FakeSocket[] = [];
  binaryType = "blob";
  sent: { id: number; command: string; request: unknown }[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  onsend: ((frame: { id: number }) => void) | undefined;

  constructor(
    readonly url: string,
    readonly protocols: string[],
  ) {
    FakeSocket.all.push(this);
  }

  send(text: string) {
    const frame = JSON.parse(text) as FakeSocket["sent"][number];
    this.sent.push(frame);
    this.onsend?.(frame);
  }

  open() {
    this.onopen?.();
  }

  say(frame: object) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  sayBytes(channel: number, ...bytes: number[]) {
    const frame = new Uint8Array([0, 0, 0, channel, ...bytes]);
    this.onmessage?.({
      data:
        this.binaryType === "arraybuffer" ? frame.buffer : new Blob([frame]),
    });
  }

  close(code = 1006, reason = "") {
    this.onclose?.({ code, reason });
  }
}

function connect(onClose: (closed: SocketClose) => void = () => undefined) {
  const backend = createSocketBackend({
    url: "ws://127.0.0.1:4000",
    token: "secret",
    onClose,
  });
  const [socket] = FakeSocket.all;
  if (!socket) throw new Error("no socket was made");
  return { backend, socket };
}

beforeEach(() => {
  FakeSocket.all = [];
  vi.stubGlobal("WebSocket", FakeSocket);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

test("it connects to the host's url with the protocol twigo and the token as another", () => {
  const { socket } = connect();
  expect(FakeSocket.all).toHaveLength(1);
  expect(socket.url).toBe("ws://127.0.0.1:4000");
  expect(socket.protocols).toEqual(["twigo", "token.secret"]);
});

test("a call made before the socket opens is sent once it has, in order", async () => {
  const { backend, socket } = connect();
  const first = backend.invoke("spaces_list", null);
  const second = backend.invoke("state_load", null);
  expect(socket.sent).toEqual([]);

  socket.open();
  expect(socket.sent).toEqual([
    { id: 1, command: "spaces_list", request: null },
    { id: 2, command: "state_load", request: null },
  ]);
  socket.say({ id: 1, ok: [] });
  socket.say({ id: 2, ok: null });
  await expect(first).resolves.toEqual([]);
  await expect(second).resolves.toBeNull();
});

test("a reply answers the call that carries its id, whatever the order, and an error rejects as an IpcError", async () => {
  const { backend, socket } = connect();
  socket.open();
  const first = backend.invoke("spaces_list", null);
  const second = backend.invoke("state_load", null);
  const third = backend.invoke("state_load", null);

  socket.say({ id: 3, ok: "third" });
  socket.say({
    id: 2,
    error: { code: "state.unsaved", kind: "internal", message: "no disk" },
  });
  socket.say({ id: 1, ok: "first" });

  await expect(first).resolves.toBe("first");
  await expect(third).resolves.toBe("third");
  const error: unknown = await second.catch((reason: unknown) => reason);
  expect(error).toBeInstanceOf(IpcError);
  expect(error).toMatchObject({ code: "state.unsaved" });
});

test("a subscription's handler is registered before its request is sent", () => {
  const { backend, socket } = connect();
  socket.open();
  socket.onsend = ({ id }) => {
    socket.say({ channel: id, message: "at once" });
  };
  const messages: unknown[] = [];
  void backend.subscribe("contexts_watch", null, (message) =>
    messages.push(message),
  );
  expect(messages).toEqual(["at once"]);
});

test("a channel's messages before its reply and after it reach the handler in arrival order", async () => {
  const { backend, socket } = connect();
  socket.open();
  const messages: unknown[] = [];
  const reply = backend.subscribe("contexts_watch", null, (message) =>
    messages.push(message),
  );
  socket.say({ channel: 1, message: "a" });
  socket.say({ channel: 1, message: "b" });
  expect(messages).toEqual(["a", "b"]);
  socket.say({ id: 1, ok: null });
  await reply;
  socket.say({ channel: 1, message: "c" });
  expect(messages).toEqual(["a", "b", "c"]);
});

test("channels do not mix their messages", () => {
  const { backend, socket } = connect();
  socket.open();
  const first: unknown[] = [];
  const second: unknown[] = [];
  void backend.subscribe("contexts_watch", null, (m) => first.push(m));
  void backend.subscribe("contexts_watch", null, (m) => second.push(m));
  socket.say({ channel: 2, message: "to the second" });
  socket.say({ channel: 1, message: "to the first" });
  expect(first).toEqual(["to the first"]);
  expect(second).toEqual(["to the second"]);
});

test("a binary frame reaches its channel as an ArrayBuffer of the bytes after the channel id", () => {
  const { backend, socket } = connect();
  socket.open();
  const received: unknown[] = [];
  void backend.subscribe("shell_open", OPEN, (m) => received.push(m));
  void backend.subscribe("shell_open", OPEN, () => undefined);
  socket.sayBytes(1, 104, 105);

  expect(socket.binaryType).toBe("arraybuffer");
  expect(received).toHaveLength(1);
  const [buffer] = received;
  expect(buffer).toBeInstanceOf(ArrayBuffer);
  expect([...new Uint8Array(buffer as ArrayBuffer)]).toEqual([104, 105]);
});

test("an end frame drops its channel's handler and no other", () => {
  const { backend, socket } = connect();
  socket.open();
  const ended: unknown[] = [];
  const kept: unknown[] = [];
  void backend.subscribe("contexts_watch", null, (m) => ended.push(m));
  void backend.subscribe("contexts_watch", null, (m) => kept.push(m));
  socket.say({ channel: 1, message: "before" });
  socket.say({ channel: 1, end: true });
  socket.say({ channel: 1, message: "after" });
  socket.say({ channel: 2, message: "other" });
  expect(ended).toEqual(["before"]);
  expect(kept).toEqual(["other"]);
});

test("a message for a channel nobody holds is dropped and the next frame still arrives", async () => {
  const { backend, socket } = connect();
  socket.open();
  const reply = backend.invoke("state_load", null);
  expect(() => {
    socket.say({ channel: 99, message: "nobody's" });
    socket.sayBytes(99, 1);
    socket.say({ channel: 99, end: true });
  }).not.toThrow();
  socket.say({ id: 1, ok: "still here" });
  await expect(reply).resolves.toBe("still here");
});

test("a handler that throws is rethrown in a microtask, and the channel's next message arrives", () => {
  const { backend, socket } = connect();
  socket.open();
  const boom = new Error("boom");
  const received: unknown[] = [];
  void backend.subscribe("contexts_watch", null, (message) => {
    received.push(message);
    if (received.length === 1) throw boom;
  });
  const microtasks: (() => void)[] = [];
  vi.stubGlobal("queueMicrotask", (task: () => void) => microtasks.push(task));

  socket.say({ channel: 1, message: "first" });
  socket.say({ channel: 1, message: "second" });

  expect(received).toEqual(["first", "second"]);
  expect(microtasks).toHaveLength(1);
  expect(() => microtasks[0]?.()).toThrow(boom);
});

test("a socket that never opens rejects what waits for it, and what is called later, with the host not reachable, and calls onClose as not opened", async () => {
  const onClose = vi.fn();
  const { backend, socket } = connect(onClose);
  const waiting = backend.invoke("spaces_list", null);
  socket.close();

  for (const call of [waiting, backend.invoke("state_load", null)]) {
    const error: unknown = await call.catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(IpcError);
    expect(error).toMatchObject({ code: "internal.ipc" });
    expect((error as IpcError).message).toContain("not reachable");
  }
  expect(socket.sent).toEqual([]);
  expect(onClose).toHaveBeenCalledExactlyOnceWith({
    code: 1006,
    reason: "",
    opened: false,
  });
});

test("a socket that closes rejects every pending call with window.gone, calls onClose once and delivers nothing more", async () => {
  const onClose = vi.fn();
  const { backend, socket } = connect(onClose);
  socket.open();
  const received: unknown[] = [];
  const pending = backend.invoke("spaces_list", null);
  const subscribed = backend.subscribe("contexts_watch", null, (m) =>
    received.push(m),
  );
  socket.say({ channel: 2, message: "before" });
  socket.close();

  for (const call of [pending, subscribed]) {
    const error: unknown = await call.catch((reason: unknown) => reason);
    expect(error).toBeInstanceOf(IpcError);
    expect(error).toMatchObject({ code: "window.gone" });
  }
  expect(onClose).toHaveBeenCalledTimes(1);

  socket.say({ channel: 2, message: "after" });
  socket.say({ id: 1, ok: [] });
  expect(received).toEqual(["before"]);
});

test("onClose gets the code and the reason the host closed with, and that the socket had opened", () => {
  const onClose = vi.fn();
  const { socket } = connect(onClose);
  socket.open();

  socket.close(1008, "the page fell behind");

  expect(onClose).toHaveBeenCalledExactlyOnceWith({
    code: 1008,
    reason: "the page fell behind",
    opened: true,
  });
});

test("after a close a new call is rejected at once, nothing is sent, and no socket is made again", async () => {
  const { backend, socket } = connect();
  socket.open();
  socket.close();
  const sent = socket.sent.length;

  await expect(backend.invoke("spaces_list", null)).rejects.toMatchObject({
    code: "window.gone",
  });
  await expect(
    backend.subscribe("contexts_watch", null, () => undefined),
  ).rejects.toMatchObject({ code: "window.gone" });
  expect(socket.sent).toHaveLength(sent);
  expect(FakeSocket.all).toHaveLength(1);
});
