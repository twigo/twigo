import { describe, it, expect, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { Button } from "./button";

describe("Button", () => {
  it("renders its children", () => {
    render(<Button>Click me</Button>);
    expect(
      screen.getByRole("button", { name: "Click me" }),
    ).toBeInTheDocument();
  });

  it("applies the brand variant", () => {
    render(<Button variant="brand">Go</Button>);
    expect(screen.getByRole("button", { name: "Go" })).toHaveClass(
      "bg-brand-fill",
    );
  });

  it("keeps the focus while it loads, and takes neither a press nor a submit", () => {
    const press = vi.fn();
    const submit = vi.fn();
    const form = (isLoading: boolean) => (
      <form onSubmit={submit}>
        <Button type="submit" isLoading={isLoading} onClick={press}>
          Start
        </Button>
      </form>
    );
    const { rerender } = render(form(true));
    const button = screen.getByRole("button", { name: "Start" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).toHaveAttribute("aria-busy", "true");
    expect(button).not.toBeDisabled();
    fireEvent.click(button);
    expect(press).not.toHaveBeenCalled();
    expect(submit).not.toHaveBeenCalled();
    rerender(form(false));
    expect(button).not.toHaveAttribute("aria-disabled");
    fireEvent.click(button);
    expect(press).toHaveBeenCalledTimes(1);
    expect(submit).toHaveBeenCalledTimes(1);
  });
});
