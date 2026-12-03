import { act, cleanup, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  createFake,
  firstBatch,
  podRow,
  POD_COLUMNS,
} from "@twigo/protocol/testing";
import { openList } from "./fake";
import { settle } from "./workbench";
import { withScreenSize } from "@twigo/ui/testing";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const pods = async () => {
  const fake = createFake();
  await openList(fake);
  act(() => {
    fake
      .stream("list_subscribe")
      .push(firstBatch(POD_COLUMNS, [podRow("web-1")]));
  });
  await settle(2);
  expect(screen.getAllByRole("row").length).toBeGreaterThan(1);
};

test.fails(
  "a test that times out inside settle fails alone",
  () => settle(1_000_000),
  100,
);

test("the test after one that timed out inside settle reads its page", pods);

test.fails(
  "a test that times out inside its own act loop fails alone",
  async () => {
    for (;;) await act(() => vi.advanceTimersByTimeAsync(10));
  },
  100,
);

test(
  "the test after one that timed out inside its own act loop reads its page",
  pods,
);
