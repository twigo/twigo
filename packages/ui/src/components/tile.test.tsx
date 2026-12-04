import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { Tile } from "./tile";

afterEach(cleanup);

test("a tile with a label is an image of it, so that the control holding it takes its name from the tile", () => {
  render(
    <button type="button">
      <Tile letters="KS" label="kind-sandbox" color="blue" />
    </button>,
  );
  const button = screen.getByRole("button", { name: "kind-sandbox" });
  expect(button.hasAttribute("aria-label")).toBe(false);
  expect(screen.getByRole("img", { name: "kind-sandbox" }).textContent).toBe(
    "KS",
  );
});

test("a tile without a label is its letters, for the name beside it to say", () => {
  render(<Tile letters="KS" color={undefined} />);
  expect(screen.queryByRole("img")).toBeNull();
  expect(screen.getByText("KS")).toBeTruthy();
});
