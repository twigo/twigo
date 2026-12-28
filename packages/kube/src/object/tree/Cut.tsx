import { CutInTheMiddle } from "@twigo/ui";
import { FLOOR } from "../headerStage";

/** A name or a namespace cut in its middle, said whole: a screen reader takes the cut's pieces for words. */
export function Cut({ text }: { text: string }) {
  return (
    <>
      <CutInTheMiddle aria-hidden text={text} floor={FLOOR} separator="-" />
      <span className="sr-only select-none">{text}</span>
    </>
  );
}
