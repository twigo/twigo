import type { ReactNode } from "react";
import { useHandOnFocus } from "./useHandOnFocus";

/** The place of a control that comes and goes while what draws it stays: the focus it holds as it goes moves to the editor. */
export function Held({ children }: { children: ReactNode }) {
  const ref = useHandOnFocus<HTMLSpanElement>();
  return <span ref={ref}>{children}</span>;
}
