import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { testWorkbench, threeSpaces } from "../fake";
import { inWorkbench } from "../testing";
import { ScopePicker } from "./ScopePicker";

afterEach(cleanup);

async function mounted(namespaces: readonly string[], folded = false) {
  const workbench = await testWorkbench(threeSpaces());
  const show = (next: readonly string[]) => {
    act(() => {
      workbench.spaces.update("prod-eu", (state) => ({
        ...state,
        namespaces: next,
      }));
    });
  };
  show(namespaces);
  render(<ScopePicker folded={folded} />, { wrapper: inWorkbench(workbench) });
  return { workbench, show };
}

const picker = (name: string) =>
  screen.getByRole("button", { name: `Select namespace, ${name}` });

/** The head, the middle and the end of a name that is cut, none of a whole one. */
const parts = (button: HTMLElement) =>
  [...(button.firstElementChild?.children ?? [])].map(
    (part) => part.textContent,
  );

test("it says the namespaces of the active space, follows them and opens their picker", async () => {
  const { workbench, show } = await mounted([]);
  expect(picker("All namespaces").textContent).toBe("All namespaces");
  show(["payments"]);
  expect(picker("payments").textContent).toBe("payments");
  act(() => {
    workbench.spaces.select("staging");
  });
  fireEvent.click(picker("All namespaces"));
  expect(workbench.quickAccess.session?.value).toBe("ns ");
});

test("several read as the first name and how many follow, with every name in the tooltip", async () => {
  await mounted(["auth", "checkout", "payments"]);
  const button = picker("auth +2");
  expect(button.textContent).toBe("auth+2");
  fireEvent.focus(button);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "Namespaces: auth, checkout, payments",
  );
});

test("a long first name is cut in the middle, its end staying, and All namespaces never is", async () => {
  const { show } = await mounted(["platform-observability-eu", "search"]);
  const button = picker("platform-observability-eu +1");
  expect(button.textContent).toBe("platform-observability-eu+1");
  expect(parts(button)).toEqual(["platform-obser", "vability-", "eu"]);
  show([]);
  expect(parts(picker("All namespaces"))).toEqual([]);
});

test("folded, it is an icon and how many there are, named by every one, and still opens the picker", async () => {
  const { workbench, show } = await mounted([], true);
  expect(picker("All namespaces").textContent).toBe("");
  show(["auth", "checkout", "payments"]);
  const button = picker("3: auth, checkout, payments");
  expect(button.textContent).toBe("3");
  fireEvent.focus(button);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "Namespaces: auth, checkout, payments",
  );
  fireEvent.click(button);
  expect(workbench.quickAccess.session?.value).toBe("ns ");
});
