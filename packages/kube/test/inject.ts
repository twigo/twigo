import type { Backend } from "@twigo/protocol";

interface Subscription<B> {
  id: number | undefined;
  deliver: (batch: B) => void;
  seq: number;
  unacked: number | undefined;
  held: { batch: Omit<B, "seq">; theirs: number | undefined } | undefined;
  theirs: Map<number, number>;
}

/**
 * A backend on `mock` for a test that says more than the mock does on one
 * stream: it numbers each subscription's batches from 1 as Rust does, the
 * mock's and those a test injects alike, and gives the mock back the number it
 * sent when the webview acknowledges one of its own. As Rust does, it keeps at
 * most one batch of a subscription unacknowledged: a batch that comes while one
 * waits, the mock's or an injected one, is held, the latest of them replacing
 * the others, and goes with the ack. A held batch of the mock that another
 * replaces is acknowledged to the mock at once, so the mock goes on. An ack is
 * matched by its subscription's id and its `seq`. `inject` goes to the newest
 * subscription of the command, and `sent` lists the numbers of the batches the
 * webview was given, those of every subscription in turn.
 */
export function injecting<B extends { readonly seq: number }>(
  mock: Backend,
  open: "list_subscribe" | "object_open" | "helm_release_open" | "logs_open",
  ack: "list_ack" | "object_ack" | "helm_release_ack" | "logs_ack",
) {
  let newest: Subscription<B> | undefined;
  let opened = 0;
  const byId = new Map<number, Subscription<B>>();
  const seen: B[] = [];
  const sent: number[] = [];
  const send = (
    subscription: Subscription<B>,
    batch: Omit<B, "seq">,
    theirs: number | undefined,
  ) => {
    if (subscription.unacked !== undefined) {
      const dropped = subscription.held?.theirs;
      if (dropped !== undefined && subscription.id !== undefined) {
        void mock.invoke(ack, { id: subscription.id, seq: dropped });
      }
      subscription.held = { batch, theirs };
      return;
    }
    subscription.seq++;
    subscription.unacked = subscription.seq;
    if (theirs !== undefined) subscription.theirs.set(subscription.seq, theirs);
    sent.push(subscription.seq);
    subscription.deliver({ ...batch, seq: subscription.seq } as B);
  };
  const backend: Backend = {
    invoke: (command: string, request: { id: number; seq: number }) => {
      if (command !== ack)
        return mock.invoke(command as never, request as never);
      const subscription = byId.get(request.id);
      if (subscription?.unacked === request.seq) {
        subscription.unacked = undefined;
        const next = subscription.held;
        subscription.held = undefined;
        if (next) send(subscription, next.batch, next.theirs);
      }
      const own = subscription?.theirs.get(request.seq);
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
      const subscription: Subscription<B> = {
        id: undefined,
        deliver: onMessage,
        seq: 0,
        unacked: undefined,
        held: undefined,
        theirs: new Map(),
      };
      newest = subscription;
      return mock
        .subscribe(command as never, request, (message: B) => {
          seen.push(message);
          send(subscription, message, message.seq);
        })
        .then((id) => {
          subscription.id = id;
          byId.set(subscription.id, subscription);
          return id;
        });
    }) as Backend["subscribe"],
  };
  return {
    backend,
    seen,
    sent,
    opened: () => opened,
    inject: (batch: Omit<B, "seq">) => {
      if (!newest) throw new Error("the stream is not open");
      send(newest, batch, undefined);
    },
  };
}
