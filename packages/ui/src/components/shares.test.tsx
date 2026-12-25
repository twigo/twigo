import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { Shares } from "./shares";

afterEach(cleanup);

const fills = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>("[data-fill]")].map(
    (part) => part.dataset.fill,
  );

test("up to twelve things a square each, in the order of their tones, which a screen reader skips", () => {
  const { container } = render(
    <Shares counts={{ idle: 2, ok: 8, warn: 1, error: 1 }} />,
  );
  expect(fills(container)).toEqual([
    "error",
    "warn",
    ...Array.from({ length: 8 }, () => "ok"),
    "idle",
    "idle",
  ]);
  expect(container.firstElementChild?.getAttribute("aria-hidden")).toBe("true");
});

test("past twelve, one bar shared out between the tones that have any", () => {
  const { container } = render(
    <Shares counts={{ ok: 40, error: 1, warn: 0 }} />,
  );
  expect(fills(container)).toEqual(["error", "ok"]);
  expect(
    [...container.querySelectorAll<HTMLElement>("[data-fill]")].map(
      (part) => part.style.flexGrow,
    ),
  ).toEqual(["1", "40"]);
});

test("nothing counted draws nothing", () => {
  const { container } = render(<Shares counts={{ ok: 0 }} />);
  expect(container.innerHTML).toBe("");
});
