import type { Backend } from "../backend";

/**
 * A webview's side of a subscription's flow control: it keeps each batch and
 * acknowledges it as it takes it, those that came before it knew the
 * subscription's id once it does.
 */
export function acknowledging<B extends { readonly seq: number }>(
  backend: Backend,
  command: "object_ack" | "helm_release_ack",
  batches: B[],
) {
  let id: number | undefined;
  const ack = (seq: number) => {
    if (id !== undefined) void backend.invoke(command, { id, seq });
  };
  return {
    take: (batch: B) => {
      batches.push(batch);
      ack(batch.seq);
    },
    opened: (opened: number) => {
      id = opened;
      for (const { seq } of batches) ack(seq);
    },
  };
}
