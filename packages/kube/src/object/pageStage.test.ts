import { renderHook } from "@testing-library/react";
import { expect, test } from "vitest";
import { useFits } from "./pageStage";

test("a form that measures 0 fits nowhere, and comes back only with the margin met", () => {
  const { result, rerender } = renderHook(
    ({ room, natural }) => useFits(room, natural),
    { initialProps: { room: 100, natural: 50 } },
  );
  expect(result.current).toBe(true);
  rerender({ room: 100, natural: 0 });
  expect(result.current).toBe(false);
  rerender({ room: 100, natural: 90 });
  expect(result.current).toBe(false);
  rerender({ room: 106, natural: 90 });
  expect(result.current).toBe(true);
  rerender({ room: 100, natural: 90 });
  expect(result.current).toBe(true);
  rerender({ room: 0, natural: 90 });
  expect(result.current).toBe(false);
  rerender({ room: 100, natural: 90 });
  expect(result.current).toBe(false);
});
