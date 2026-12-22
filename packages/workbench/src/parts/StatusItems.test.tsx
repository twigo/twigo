import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import {
  context,
  space,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import { inWorkbench } from "../testing";
import { StatusBar, StatusEntries } from "./StatusBar";
import { useSpaceEntries } from "./StatusItems";

afterEach(cleanup);

/** A workbench whose side bar is hidden, where the status bar says the space. */
async function hidden(fake?: FakeBackend) {
  const workbench = await testWorkbench(fake);
  workbench.sideBar.show(false);
  return workbench;
}

test("the status bar says nothing of the space while the side bar does", async () => {
  const workbench = await testWorkbench(threeSpaces());
  render(<StatusEntries useEntries={useSpaceEntries} />, {
    wrapper: inWorkbench(workbench),
  });
  expect(screen.queryByRole("button", { name: "Switch cluster" })).toBeNull();
  act(() => {
    workbench.sideBar.show(false);
  });
  expect(screen.getByRole("button", { name: "Switch cluster" })).not.toBeNull();
});

test("the space entry is a mark with no name, filled with the active space's colour, and opens the space picker by the name its tooltip gives", async () => {
  const workbench = await hidden(threeSpaces());
  render(<StatusEntries useEntries={useSpaceEntries} />, {
    wrapper: inWorkbench(workbench),
  });
  const entry = () => screen.getByRole("button", { name: "Switch cluster" });
  const filled = (color: string) =>
    entry().classList.contains(`before:bg-context-${color}-solid`);
  expect(entry().textContent).toBe("");
  expect(entry().getAttribute("title")).toBe("Switch cluster");
  expect(filled("red")).toBe(true);

  await act(() => workbench.spaces.open("qa"));
  expect(entry().textContent).toBe("");
  expect(workbench.colors.source("qa")).toBe("automatic");
  expect(filled(workbench.colors.of("qa"))).toBe(true);
  act(() => {
    workbench.colors.choose("qa", "yellow");
  });
  expect(filled("yellow")).toBe(true);

  fireEvent.click(entry());
  expect(workbench.quickAccess.session?.value).toBe("ctx ");
});

test("the space entry keeps its solid foreground while hovered", async () => {
  const workbench = await hidden();
  render(<StatusEntries useEntries={useSpaceEntries} />, {
    wrapper: inWorkbench(workbench),
  });
  const { classList } = screen.getByTitle("Switch cluster");
  expect(classList.contains("text-context-solid-foreground")).toBe(true);
  expect(classList.contains("hover:text-content")).toBe(false);
});

test("a space with several contexts has no colour and no lock, and leaves no entry", async () => {
  const fake = threeSpaces();
  fake.reply("spaces_list", [space("both", ["staging", "dev"])]);
  const workbench = await hidden(fake);
  const { container } = render(<StatusEntries useEntries={useSpaceEntries} />, {
    wrapper: inWorkbench(workbench),
  });
  expect(workbench.spaces.active?.contexts).toEqual(["staging", "dev"]);
  expect(container.textContent).toBe("");
  expect(screen.queryByTitle("Switch cluster")).toBeNull();
});

const settled = () =>
  act(
    () =>
      new Promise<void>((resolve) => {
        setTimeout(resolve, 0);
      }),
  );

test("the space entry has a lock while its mode holds writes back, open during an unlock", async () => {
  const fake = threeSpaces();
  const workbench = await hidden(fake);
  render(<StatusEntries useEntries={useSpaceEntries} />, {
    wrapper: inWorkbench(workbench),
  });
  await settled();
  const icon = () => screen.getByTitle("Switch cluster").querySelector("svg");
  expect(icon()?.classList.contains("lucide-lock")).toBe(true);

  act(() => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: unlocked(Date.now() + 15 * 60_000),
      }),
    );
  });
  expect(icon()?.classList.contains("lucide-lock-open")).toBe(true);

  act(() => {
    workbench.spaces.select("dev");
  });
  expect(icon()).toBeNull();
});

test("the bar is tinted for Production, and for no other context", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const { container } = render(<StatusBar />, {
    wrapper: inWorkbench(workbench),
  });
  await settled();
  const footer = () => container.querySelector("footer");
  expect(footer()?.dataset.strong).toBe("");
  expect(footer()?.style.getPropertyValue("--twigo-context")).toBe(
    "var(--context-red)",
  );
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(footer()?.dataset.strong).toBeUndefined();
});
