import {
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { Stream, ViewState } from "@twigo/protocol";

const NOTHING = () => () => undefined;

/**
 * An open view while `query` names one, following what `ask` asks for; a
 * view that asks for nothing takes `null`.
 * Another query opens its own, which replaces the last one's on its first
 * batch; the snapshot is only ever the current query's. A view that does not
 * show holds the acknowledgement of the batch it has.
 */
export function useOpenView<
  Q,
  A,
  S extends { readonly status: ViewState },
  V extends Stream<{ readonly seq: number }, S> & {
    setAsk?: (ask: A) => void;
  },
>(
  open: (query: Q, ask: A) => V,
  query: Q | undefined,
  ask: A,
  initial: () => S,
  shown: boolean,
) {
  const key = query && JSON.stringify(query);
  const asking = JSON.stringify(ask);
  const [live, setLive] = useState<{ key: string; view: V }>();
  const asked = useRef(asking);
  useEffect(() => {
    asked.current = asking;
  }, [asking]);
  const showing = useRef(shown);
  useEffect(() => {
    showing.current = shown;
  }, [shown]);
  useEffect(() => {
    if (key === undefined) return;
    const view = open(JSON.parse(key) as Q, JSON.parse(asked.current) as A);
    view.setShown(showing.current);
    const first = view.subscribe(() => {
      first();
      setLive({ key, view });
    });
    return () => {
      first();
      view.close();
      setLive((shown) => (shown?.view === view ? undefined : shown));
    };
  }, [open, key]);
  const current = live?.key === key ? live?.view : undefined;
  useEffect(() => {
    current?.setAsk?.(JSON.parse(asking) as A);
  }, [current, asking]);
  useEffect(() => {
    current?.setShown(shown);
  }, [current, shown]);
  const snapshot = useSyncExternalStore(
    current?.subscribe ?? NOTHING,
    current?.getSnapshot ?? initial,
  );
  const id = useMemo(() => current && (() => current.id()), [current]);
  return { snapshot, current, id };
}
