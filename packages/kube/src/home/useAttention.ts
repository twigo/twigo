import { useCallback } from "react";
import {
  AttentionView,
  INITIAL_ATTENTION,
  type Attention,
  type AttentionQuery,
} from "@twigo/protocol";
import { useWorkbench } from "@twigo/workbench";
import { useOpenView } from "../object/useOpenView";

const INITIAL = () => INITIAL_ATTENTION;

/**
 * What needs attention in a space (ARCHITECTURE 4.1), open while the caller
 * is mounted: the home mounts it only while it shows. Nothing is listed
 * until the first batch.
 */
export function useAttention(
  space: string,
  namespaces: readonly string[],
): Attention {
  const { backend, frames } = useWorkbench();
  const open = useCallback(
    (query: AttentionQuery) => new AttentionView(backend, frames, query),
    [backend, frames],
  );
  return useOpenView(
    open,
    { space, namespaces: [...namespaces] },
    null,
    INITIAL,
    true,
  ).snapshot;
}
