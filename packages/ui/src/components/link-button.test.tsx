import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { LinkButton } from "./link-button";

afterEach(cleanup);

test("a link is a button of content text with a quiet underline that takes the content colour on hover and focus, and none in the brand", () => {
  const onClick = vi.fn();
  render(<LinkButton onClick={onClick}>checkout-api-7d9f8c6b5</LinkButton>);
  const link = screen.getByRole("button", { name: "checkout-api-7d9f8c6b5" });
  expect(link).toHaveClass(
    "text-content",
    "underline",
    "decoration-quiet",
    "hover:decoration-content",
    "focus-visible:decoration-content",
  );
  expect(link.className).not.toContain("brand");
  fireEvent.click(link);
  expect(onClick).toHaveBeenCalledOnce();
});

test("a class a caller adds does not take the underline's colour or thickness from it", () => {
  render(
    <LinkButton onClick={() => undefined} className="font-mono text-2xs">
      https://example.test/device
    </LinkButton>,
  );
  expect(screen.getByRole("button")).toHaveClass(
    "text-content",
    "decoration-quiet",
    "decoration-1",
    "underline-offset-3",
  );
});
