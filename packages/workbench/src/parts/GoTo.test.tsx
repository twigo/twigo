import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { withScreenSize } from "@twigo/ui/testing";
import { afterEach, expect, test } from "vitest";
import { takes } from "../../test/takes";
import { testWorkbench } from "../fake";
import { inWorkbench } from "../testing";
import { GoToButton, GoToField } from "./GoTo";

const layout = withScreenSize(takes(200));

afterEach(cleanup);

const goTo = () => screen.getByRole("button", { name: "Go to" });

const told = () => {
  fireEvent.focus(goTo());
  const tooltip = screen.queryByRole("tooltip")?.textContent;
  fireEvent.blur(goTo());
  return tooltip;
};

test("the field and the button open quick access with nothing typed", async () => {
  const workbench = await testWorkbench();
  const { rerender } = render(<GoToField />, {
    wrapper: inWorkbench(workbench),
  });
  fireEvent.click(goTo());
  expect(workbench.quickAccess.session?.value).toBe("");
  act(() => {
    workbench.quickAccess.hide();
  });
  rerender(<GoToButton />);
  fireEvent.click(goTo());
  expect(workbench.quickAccess.session?.value).toBe("");
});

test("the field is named by its words, its key a shortcut, and one too narrow for the key has it in the tooltip", async () => {
  render(<GoToField />, { wrapper: inWorkbench(await testWorkbench()) });
  expect(goTo().textContent).toBe("Go to⌘P");
  expect(goTo().getAttribute("aria-keyshortcuts")).toBe("Meta+P");
  expect(told()).toBeUndefined();

  layout.resize(goTo(), 70);
  expect(goTo().textContent).toBe("Go to");
  expect(goTo().getAttribute("aria-keyshortcuts")).toBe("Meta+P");
  expect(told()).toBe("Go to⌘P");

  layout.resize(goTo(), 200);
  expect(goTo().textContent).toBe("Go to⌘P");
});
