import type {
  Backend,
  MessageOf,
  PlainCommand,
  RequestOf,
  ResponseOf,
  SubscriptionCommand,
} from "./backend";
import { IpcError, toIpcError } from "./error";

/**
 * How a connection closed: the code and the reason the host gave, and whether
 * it had opened, which a host that refuses the page's token never lets it.
 */
export interface SocketClose {
  code: number;
  reason: string;
  opened: boolean;
}

export interface SocketOptions {
  url: string;
  token: string;
  /** Called once when the connection closes. */
  onClose: (closed: SocketClose) => void;
}

type Frame =
  | { id: number; ok: unknown }
  | { id: number; error: unknown }
  | { channel: number; message: unknown }
  | { channel: number; end: true };

interface Reply {
  resolve: (value: unknown) => void;
  reject: (error: IpcError) => void;
}

type Handler = (message: unknown) => void;

/** A channel id and then the bytes, as the development host frames a terminal's output. */
const CHANNEL_BYTES = 4;

/**
 * Rust in the development host, over one WebSocket that is this page: the
 * host ends the page when the socket closes, so the socket never reconnects
 * and nothing is ever sent again. A call made before the socket opens waits
 * for it. Each call has an id from 1 that its reply carries, and a
 * subscription's channel is its call's id, whose handler is registered before
 * the request goes out, since the host may send a message before the reply.
 * Messages reach a handler in the order they arrive, each on its own, as
 * Tauri's channel delivers them.
 *
 * A socket that closes without having opened rejects what waits for it with
 * `internal.ipc`: the host is not running, or it refused this page. One that
 * closes after it opened rejects what is pending with `window.gone`. Either
 * calls `onClose` with the code and the reason the host closed it with, and
 * whether it had opened.
 */
export function createSocketBackend({
  url,
  token,
  onClose,
}: SocketOptions): Backend {
  const socket = new WebSocket(url, ["twigo", `token.${token}`]);
  socket.binaryType = "arraybuffer";
  const replies = new Map<number, Reply>();
  const channels = new Map<number, Handler>();
  const held: string[] = [];
  let last = 0;
  let opened = false;
  let gone: IpcError | undefined;

  function call(
    command: string,
    request: unknown,
    channel?: Handler,
  ): Promise<unknown> {
    if (gone) return Promise.reject(gone);
    last += 1;
    const id = last;
    if (channel) channels.set(id, channel);
    return new Promise((resolve, reject) => {
      replies.set(id, { resolve, reject });
      const frame = JSON.stringify({ id, command, request });
      if (opened) socket.send(frame);
      else held.push(frame);
    });
  }

  function deliver(channel: number, message: unknown) {
    try {
      channels.get(channel)?.(message);
    } catch (error) {
      queueMicrotask(() => {
        throw error;
      });
    }
  }

  function receive(frame: Frame) {
    if ("channel" in frame) {
      if ("end" in frame) channels.delete(frame.channel);
      else deliver(frame.channel, frame.message);
      return;
    }
    const reply = replies.get(frame.id);
    replies.delete(frame.id);
    if ("error" in frame) reply?.reject(toIpcError(frame.error));
    else reply?.resolve(frame.ok);
  }

  socket.onopen = () => {
    opened = true;
    for (const frame of held.splice(0)) socket.send(frame);
  };
  socket.onmessage = ({ data }: MessageEvent<string | ArrayBuffer>) => {
    if (typeof data === "string") {
      receive(JSON.parse(data) as Frame);
    } else {
      deliver(new DataView(data).getUint32(0), data.slice(CHANNEL_BYTES));
    }
  };
  socket.onclose = ({ code, reason }) => {
    gone = opened
      ? new IpcError("window.gone", "The development host closed.")
      : new IpcError(
          "internal.ipc",
          `The development host is not reachable at ${url}, or it refused this page.`,
        );
    for (const reply of replies.values()) reply.reject(gone);
    replies.clear();
    channels.clear();
    held.length = 0;
    onClose({ code, reason, opened });
  };

  return {
    invoke<C extends PlainCommand>(command: C, request: RequestOf<C>) {
      return call(command, request) as Promise<ResponseOf<C>>;
    },
    subscribe<C extends SubscriptionCommand>(
      command: C,
      request: RequestOf<C>,
      onMessage: (message: MessageOf<C>) => void,
    ) {
      return call(command, request, onMessage as Handler) as Promise<
        ResponseOf<C>
      >;
    },
  };
}
