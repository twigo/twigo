import { useState } from "react";
import type { Why } from "@twigo/protocol";
import { TonedText, type Tone } from "@twigo/ui";

/**
 * A row's second line: the status of the pod it speaks of, none where the row
 * is that pod, and what is said of it, whole in a tooltip where it is cut.
 */
export function WhyLine({ why, tone }: { why: Why; tone: Tone }) {
  const [cut, setCut] = useState(false);
  const { status, said } = why;
  return (
    <span
      className="block truncate"
      title={cut ? [status, said].filter(Boolean).join(" ") : undefined}
      onPointerEnter={(event) => {
        const line = event.currentTarget;
        setCut(line.scrollWidth > line.clientWidth);
      }}
    >
      {status !== null && (
        <TonedText tone={tone} className="mr-1.25 font-semibold">
          {status}
        </TonedText>
      )}{" "}
      {said !== null && <span className="font-mono">{said}</span>}
    </span>
  );
}
