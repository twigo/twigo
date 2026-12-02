import { useCallback } from "react";
import {
  INITIAL_RELEASE,
  ReleaseView,
  type Backend,
  type Frames,
  type ReleaseAsk,
  type ReleaseRef,
} from "@twigo/protocol";
import { useOpenView } from "../object/useOpenView";

const INITIAL = () => INITIAL_RELEASE;

/** An open release while `release` names one, following the revision and the parts `ask` says. */
export function useRelease(
  backend: Backend,
  frames: Frames,
  release: ReleaseRef | undefined,
  ask: ReleaseAsk,
  shown = true,
) {
  const open = useCallback(
    (release: ReleaseRef, ask: ReleaseAsk) =>
      new ReleaseView(backend, frames, release, ask),
    [backend, frames],
  );
  const { snapshot, id } = useOpenView(open, release, ask, INITIAL, shown);
  return { snapshot, id };
}
