import type { Backend } from "@twigo/protocol";

/**
 * A backend on `mock` for a test that says more than the mock does on one
 * stream: it numbers that stream's batches as Rust does, the mock's and those
 * a test injects alike, and gives the mock back the number it sent when the
 * webview acknowledges one of its own. An injected batch is acknowledged
 * nowhere.
 */
export function injecting<B extends { readonly seq: number }>(
  mock: Backend,
  open: "object_open" | "helm_release_open" | "logs_open",
  ack: "object_ack" | "helm_release_ack" | "logs_ack",
) {
  let onBatch: ((batch: B) => void) | undefined;
  let seq = 0;
  let opened = 0;
  let theirs = new Map<number, number>();
  const seen: B[] = [];
  const backend: Backend = {
    invoke: (command: string, request: { id: number; seq: number }) => {
      if (command !== ack)
        return mock.invoke(command as never, request as never);
      const own = theirs.get(request.seq);
      return own === undefined
        ? Promise.resolve(null)
        : mock.invoke(ack, { id: request.id, seq: own });
    },
    subscribe: ((
      command: string,
      request: never,
      onMessage: (message: unknown) => void,
    ) => {
      if (command !== open)
        return mock.subscribe(command as never, request, onMessage);
      opened++;
      seq = 0;
      theirs = new Map();
      onBatch = onMessage;
      return mock.subscribe(command as never, request, (message: B) => {
        seen.push(message);
        seq++;
        theirs.set(seq, message.seq);
        onMessage({ ...message, seq });
      });
    }) as Backend["subscribe"],
  };
  return {
    backend,
    seen,
    opened: () => opened,
    inject: (batch: Omit<B, "seq">) => {
      if (!onBatch) throw new Error("the stream is not open");
      seq++;
      onBatch({ ...batch, seq } as B);
    },
  };
}
