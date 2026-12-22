import { useLayoutEffect, useRef, type RefObject } from "react";
import { useWorkbench } from "../react";

/**
 * The ref of a part that leaves the window: the focus it holds as it goes
 * moves to the editor, as a hidden area's does, since the browser would drop
 * it to the page, where no key does anything.
 */
export function useHandOnFocus<T extends Element>(): RefObject<T | null> {
  const { editors } = useWorkbench();
  const ref = useRef<T>(null);
  useLayoutEffect(() => {
    const element = ref.current;
    return () => {
      if (element) editors.releaseFocus(element);
    };
  }, [editors]);
  return ref;
}
