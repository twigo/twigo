import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { SEGMENTS_SHOWN, SegmentBar, ShareBar } from "./segment-bar";

afterEach(cleanup);

const fills = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>("[data-fill]")].map(
    (segment) => segment.dataset.fill,
  );

test("a bar draws a segment for each of its things, in the tone of their run, and an empty one for what is wanted and not there", () => {
  const { container } = render(
    <SegmentBar
      groups={[
        [{ count: 3, tone: "ok" }],
        [{ count: 1, tone: "ok" }, { count: 2, tone: "warn" }, { count: 1 }],
      ]}
    />,
  );
  expect(fills(container)).toEqual([
    "ok",
    "ok",
    "ok",
    "ok",
    "warn",
    "warn",
    "empty",
  ]);
});

test("a group begins a step after the one before it, and the segments in a group do not", () => {
  const { container } = render(
    <SegmentBar groups={[[{ count: 2, tone: "ok" }], [{ count: 2 }]]} />,
  );
  const apart = [...container.querySelectorAll("[data-fill]")].map((segment) =>
    segment.classList.contains("ml-1"),
  );
  expect(apart).toEqual([false, false, true, false]);
});

test("a bar of as many segments as it shows draws each, and one more gives each run its share of the width", () => {
  const some = (count: number) => (
    <SegmentBar
      groups={[
        [{ count: 1, tone: "ok" }],
        [{ count: count - 1, tone: "warn" }],
      ]}
    />
  );
  const { container, rerender } = render(some(SEGMENTS_SHOWN));
  expect(fills(container)).toHaveLength(SEGMENTS_SHOWN);
  rerender(some(SEGMENTS_SHOWN + 1));
  expect(
    [...container.querySelectorAll<HTMLElement>("[data-fill]")].map(
      (run) => [run.dataset.fill, run.style.flexGrow] as const,
    ),
  ).toEqual([
    ["ok", "1"],
    ["warn", String(SEGMENTS_SHOWN)],
  ]);
});

test("a run in proportion keeps a width a person can see where it is a tiny share, and a run of none is not drawn", () => {
  const { container } = render(
    <SegmentBar
      groups={[
        [
          { count: 400, tone: "ok" },
          { count: 0, tone: "warn" },
          { count: 1, tone: "error" },
        ],
      ]}
    />,
  );
  expect(fills(container)).toEqual(["ok", "error"]);
  const [, tiny] = container.querySelectorAll("[data-fill]");
  expect(tiny?.className).toContain("min-w-0.5");
});

test("a bar is a picture of figures that words beside it say, so a screen reader skips it", () => {
  const { container } = render(
    <SegmentBar groups={[[{ count: 2, tone: "ok" }]]} />,
  );
  expect(container.firstElementChild?.getAttribute("aria-hidden")).toBe("true");
  expect(container.querySelector("[role]")).toBeNull();
});

test("a bar of nothing draws nothing", () => {
  const { container } = render(<SegmentBar groups={[[], [{ count: 0 }]]} />);
  expect(container).toBeEmptyDOMElement();
});

test("a share bar is named by its label and gives each run that is there its share, and a neutral track where nothing is counted", () => {
  const { container, rerender } = render(
    <ShareBar
      label="10 pods, 3 failing"
      runs={[
        { tone: "error", count: 3 },
        { tone: "warn", count: 0 },
        { tone: "ok", count: 7 },
      ]}
    />,
  );
  const bar = screen.getByRole("img", { name: "10 pods, 3 failing" });
  expect(
    [...bar.querySelectorAll<HTMLElement>("[data-fill]")].map((run) => [
      run.dataset.fill,
      run.style.flexGrow,
    ]),
  ).toEqual([
    ["error", "3"],
    ["ok", "7"],
  ]);
  rerender(<ShareBar label="Pods not counted" runs={[]} />);
  expect(screen.getByRole("img", { name: "Pods not counted" })).not.toBeNull();
  expect(fills(container)).toEqual([]);
});
