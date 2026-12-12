import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { ReplicaSetPods, Replicas } from "@twigo/protocol";
import { ReplicasView } from "./ReplicasView";

afterEach(cleanup);

const group = (
  revision: number,
  [ready, unready, missing]: [number, number, number],
  tone: ReplicaSetPods["tone"],
  crashing = 0,
): ReplicaSetPods => ({
  revision,
  replicaSet: {
    group: "apps",
    version: "v1",
    kind: "ReplicaSet",
    namespace: "payments",
    name: `checkout-api-r${String(revision)}`,
  },
  ready,
  unready,
  missing,
  crashing,
  tone,
});

const CRASHING: Replicas = {
  desired: 5,
  groups: [group(3, [3, 0, 0], "success"), group(4, [0, 2, 0], "danger")],
};

function view(replicas: Replicas, onOpen = vi.fn()) {
  const { container } = render(
    <ReplicasView replicas={replicas} onOpen={onOpen} />,
  );
  return {
    onOpen,
    fills: () =>
      [...container.querySelectorAll<HTMLElement>("[data-fill]")].map(
        (segment) => segment.dataset.fill,
      ),
  };
}

test("the bar draws the desired pods oldest revision first and the lines say them newest first", () => {
  const { fills } = view(CRASHING);
  expect(fills()).toEqual(["ok", "ok", "ok", "error", "error"]);
  expect(
    screen.getAllByRole("listitem").map((line) => line.textContent),
  ).toEqual([
    "revision 4 checkout-api-r4 0 of 2 ready",
    "revision 3 checkout-api-r3 3 of 3 ready",
  ]);
});

test("a revision whose pods crash says how many in the error tone, and draws its segments red", () => {
  const { fills } = view({
    desired: 5,
    groups: [group(3, [3, 0, 0], "success"), group(4, [0, 2, 0], "danger", 2)],
  });
  expect(fills()).toEqual(["ok", "ok", "ok", "error", "error"]);
  const [crashing] = screen.getAllByText(/of \d ready/);
  expect(crashing?.textContent).toBe("0 of 2 ready · 2 crashing");
  expect(crashing?.className).toContain("text-error");
});

test("a line's count takes its pods' tone and a ReplicaSet's name opens it", () => {
  const { onOpen } = view(CRASHING);
  const [stuck, running] = screen.getAllByText(/of \d ready/);
  expect(stuck?.className).toContain("text-error");
  expect(running?.className).not.toContain("text-error");
  fireEvent.click(screen.getByRole("button", { name: "checkout-api-r4" }));
  expect(onOpen).toHaveBeenCalledWith(CRASHING.groups[1]?.replicaSet);
});

test("a bar says how many pods are desired only where its ReplicaSets' pods add up to another number", () => {
  view(CRASHING);
  expect(screen.queryByText(/desired/)).toBeNull();
  cleanup();
  view({
    desired: 5,
    groups: [group(3, [5, 0, 0], "success"), group(4, [0, 2, 0], "warning")],
  });
  expect(screen.getByText("5 desired")).toBeTruthy();
});

test("a pod wanted and not made is an empty segment, in its ReplicaSet's group or after them where no ReplicaSet wants it", () => {
  const made = view({
    desired: 5,
    groups: [group(3, [3, 0, 0], "success"), group(4, [0, 0, 2], "warning")],
  });
  expect(made.fills()).toEqual(["ok", "ok", "ok", "empty", "empty"]);
  expect(screen.getAllByRole("listitem")[0]?.textContent).toBe(
    "revision 4 checkout-api-r4 0 of 2 ready, 2 not made yet",
  );
  cleanup();
  const none = view({ desired: 5, groups: [group(3, [3, 0, 0], "success")] });
  expect(none.fills()).toEqual(["ok", "ok", "ok", "empty", "empty"]);
  expect(screen.getByText("5 desired")).toBeTruthy();
});

test("a Deployment scaled to zero says so, since no bar or line does", () => {
  const { fills } = view({ desired: 0, groups: [] });
  expect(fills()).toEqual([]);
  expect(screen.getByText("0 desired")).toBeTruthy();
});

test("a ReplicaSet without a revision has a line without its number", () => {
  view({
    desired: 1,
    groups: [{ ...group(1, [1, 0, 0], "success"), revision: null }],
  });
  expect(screen.getAllByRole("listitem")[0]?.textContent).toBe(
    " checkout-api-r1 1 of 1 ready",
  );
});

test("hundreds of pods are drawn in proportion, a run of each tone for each ReplicaSet", () => {
  const { fills } = view({
    desired: 400,
    groups: [
      group(7, [300, 0, 0], "success"),
      group(8, [60, 40, 0], "warning"),
    ],
  });
  expect(fills()).toEqual(["ok", "ok", "warn"]);
});

test("the lines tell pods not ready from pods not made, which the bar draws as filled and outlined segments", () => {
  const unready = view({
    desired: 2,
    groups: [group(4, [0, 2, 0], "warning")],
  });
  const unreadyLine = screen.getAllByRole("listitem")[0]?.textContent;
  expect(unready.fills()).toEqual(["warn", "warn"]);
  cleanup();
  const missing = view({
    desired: 2,
    groups: [group(4, [0, 0, 2], "warning")],
  });
  const missingLine = screen.getAllByRole("listitem")[0]?.textContent;
  expect(missing.fills()).toEqual(["empty", "empty"]);
  expect(unreadyLine).toBe("revision 4 checkout-api-r4 0 of 2 ready");
  expect(missingLine).toBe(
    "revision 4 checkout-api-r4 0 of 2 ready, 2 not made yet",
  );
});
