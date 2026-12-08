import { expect, test } from "vitest";
import cases from "./when-cases.json";
import { whenIsEntirelyIncluded } from "./included";
import { parseWhen } from "./when";

test.each(cases.included)(
  "$implying implies $implied: $holds",
  ({ implying, implied, holds }) => {
    expect(
      whenIsEntirelyIncluded(
        implying === null ? undefined : parseWhen(implying),
        implied === null ? undefined : parseWhen(implied),
      ),
    ).toBe(holds);
  },
);
