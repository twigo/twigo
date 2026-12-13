import type { Backend } from "./backend";
import type { Frames } from "./frames";
import type { Attention, AttentionBatch, AttentionQuery } from "./generated";
import { Stream } from "./stream";

/** Before the first batch: nothing is listed, so nothing is known to be well. */
export const INITIAL_ATTENTION: Attention = {
  status: { state: "connecting" },
  joined: { state: "read" },
  total: 0,
  causes: [],
  replaced: 0,
  changes: { state: "reading" },
};

/**
 * What needs attention in a space, open while its home shows (ARCHITECTURE
 * 4.1): Rust folds the failing pods into causes by workload and sends the
 * last hour's writes with them.
 */
export class AttentionView extends Stream<AttentionBatch, Attention> {
  constructor(backend: Backend, frames: Frames, query: AttentionQuery) {
    super(
      {
        open: (onBatch) => backend.subscribe("attention_open", query, onBatch),
        ack: (id, seq) => backend.invoke("attention_ack", { id, seq }),
        close: (id) => backend.invoke("attention_close", id),
        what: "attention",
      },
      frames,
      INITIAL_ATTENTION,
    );
  }

  protected next(batch: AttentionBatch): Attention {
    return batch.attention;
  }
}
