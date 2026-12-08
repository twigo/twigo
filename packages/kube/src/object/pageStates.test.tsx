import { act, cleanup, render } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { PageStates, useFiltered } from "./pageStates";

afterEach(cleanup);

const URI = "twigo://editor/object";

test("whether the filter holds text draws again only when that changes, not with each key typed", () => {
  const pages = new PageStates();
  let drawn = 0;
  let filtered = false;
  function Probe() {
    drawn++;
    filtered = useFiltered(pages, URI);
    return null;
  }
  render(<Probe />);
  const first = drawn;
  for (const text of ["a", "ab", "abc", "abcd"]) {
    act(() => {
      pages.setText(URI, text);
    });
  }
  expect(filtered).toBe(true);
  expect(drawn - first).toBe(1);
  act(() => {
    pages.setText(URI, "");
  });
  expect(filtered).toBe(false);
  expect(drawn - first).toBe(2);
});
