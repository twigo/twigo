import { useEffect, useRef } from "react";
import { useWorkbench } from "../src/react";

/**
 * A test editor of one field, which is its focus target while it is drawn:
 * the registry's request focuses the field, or calls `focus` where a test
 * only wants to see it asked.
 */
export function Field({
  uri,
  focus,
}: {
  uri: string;
  focus?: (uri: string) => void;
}) {
  const { editors } = useWorkbench();
  const field = useRef<HTMLInputElement>(null);
  useEffect(
    () =>
      editors.focus.register(uri, {
        focus: () => {
          if (focus) focus(uri);
          else field.current?.focus();
        },
      }),
    [editors, uri, focus],
  );
  return <input ref={field} aria-label={uri} />;
}
