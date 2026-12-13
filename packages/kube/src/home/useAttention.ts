import { useEffect, useState, useSyncExternalStore } from "react";
import {
  AttentionView,
  INITIAL_ATTENTION,
  type Attention,
  type AttentionQuery,
} from "@twigo/protocol";
import { useWorkbench } from "@twigo/workbench";

const NOTHING = () => () => undefined;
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
  const key = JSON.stringify({ space, namespaces });
  const [live, setLive] = useState<{ key: string; view: AttentionView }>();
  useEffect(() => {
    const view = new AttentionView(
      backend,
      frames,
      JSON.parse(key) as AttentionQuery,
    );
    const first = view.subscribe(() => {
      first();
      setLive({ key, view });
    });
    return () => {
      first();
      view.close();
      setLive((shown) => (shown?.view === view ? undefined : shown));
    };
  }, [backend, frames, key]);
  const view = live?.key === key ? live.view : undefined;
  return useSyncExternalStore(
    view?.subscribe ?? NOTHING,
    view?.getSnapshot ?? INITIAL,
  );
}
