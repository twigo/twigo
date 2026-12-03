import { act, cleanup, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  createFake,
  firstBatch,
  listBatch,
  podRow,
  POD_COLUMNS,
  wire,
} from "@twigo/protocol/testing";
import { openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const VERSION = "v1.33.4";

async function opened() {
  const fake = createFake();
  fake.reply("cluster_version", { gitVersion: VERSION });
  await openList(fake);
  return fake.stream("list_subscribe");
}

test("a list that cannot connect says why in the status bar and over its skeleton", async () => {
  const list = await opened();
  act(() => {
    list.push(
      listBatch({
        status: {
          state: "connecting",
          cause: wire(
            "connect.refused",
            "The cluster refused the connection: Connection refused (os error 61)",
          ),
        },
      }),
    );
  });
  await act(() => vi.advanceTimersByTimeAsync(100));
  const bar = within(screen.getByRole("contentinfo")).getByText(
    "Connecting · connection refused",
  );
  const line = within(screen.getByRole("grid")).getByText(
    "Connecting · connection refused",
  );
  expect(bar.closest("[title]")?.getAttribute("title")).toBe(
    [
      `Connecting · Kubernetes ${VERSION}`,
      "The cluster refused the connection: Connection refused (os error 61)",
      "connect.refused",
    ].join("\n"),
  );
  expect(line.closest("p")?.getAttribute("role")).toBe("status");
  expect(screen.getAllByRole("row").length).toBeLessThanOrEqual(1);
});

test("a list that lost its connection keeps its rows and says why beside the word", async () => {
  const list = await opened();
  act(() => {
    list.push(
      firstBatch(POD_COLUMNS, [podRow("web-1"), podRow("web-2")], {
        status: {
          state: "stale",
          cause: wire(
            "connect.lost",
            "Error reading events stream: connection closed before message completed",
          ),
        },
      }),
    );
  });
  await settle(4);
  expect(
    screen.getByText("No updates · reconnecting · connection lost"),
  ).toBeTruthy();
  expect(screen.getAllByRole("row").length).toBeGreaterThan(1);
});

test("a list that waits with no cause says only that it does", async () => {
  const list = await opened();
  act(() => {
    list.push(listBatch({ status: { state: "connecting" } }));
  });
  await settle(2);
  expect(
    within(screen.getByRole("contentinfo")).getByText("Connecting…"),
  ).toBeTruthy();
  expect(within(screen.getByRole("grid")).queryByRole("status")).toBeNull();
});
