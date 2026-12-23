import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { Bot, KeyRound } from "lucide-react";
import { afterEach, expect, test, vi } from "vitest";
import { Changes } from "../changes";
import { testWorkbench } from "../fake";
import { inWorkbench } from "../testing";
import type { Wait } from "../waits/service";
import { WaitsButton } from "./WaitsButton";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function waiting(...first: Wait[]) {
  const workbench = await testWorkbench();
  const changes = new Changes();
  let now: readonly Wait[] = first;
  workbench.waits.register({ order: 1, changes: [changes], waits: () => now });
  const view = render(<WaitsButton look="words" />, {
    wrapper: inWorkbench(workbench),
  });
  return {
    workbench,
    ...view,
    now: (...next: Wait[]) => {
      act(() => {
        now = next;
        changes.emit();
      });
    },
  };
}

const SIGN_IN: Wait = { id: "a", icon: KeyRound, text: "Sign-in failed" };
const ASK: Wait = { id: "b", icon: Bot, text: "An agent asks" };

const menu = () => screen.queryByRole("dialog", { name: "Waiting" });
const told = (element: HTMLElement) => {
  fireEvent.focus(element);
  return screen
    .queryAllByRole("tooltip")
    .flatMap((tooltip) => [...tooltip.querySelectorAll("p")])
    .map(({ textContent }) => textContent);
};

test("nothing is there while nothing waits", async () => {
  const { container } = await waiting();
  expect(container.textContent).toBe("");
});

test("one thing with one act is a button of its own words that does it", async () => {
  const run = vi.fn();
  await waiting({
    ...SIGN_IN,
    action: { label: "Show", run, expanded: false },
  });
  const button = screen.getByRole("button", { name: "Sign-in failed" });
  expect(button.getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(button);
  expect(run).toHaveBeenCalledTimes(1);
  expect(menu()).toBeNull();
});

test("one thing with nothing to do about it is words, not a button", async () => {
  const { container } = await waiting({
    ...SIGN_IN,
    tooltip: "It waits for this window",
  });
  expect(container.textContent).toBe("Sign-in failed");
  expect(screen.queryByRole("button")).toBeNull();
  expect(told(within(container).getByText("Sign-in failed"))).toEqual([
    "It waits for this window",
  ]);
});

test("a click on one thing whose act ends it opens the menu, and only its button there ends it", async () => {
  const run = vi.fn();
  const { workbench } = await waiting({
    ...ASK,
    text: "Deleting pods api-0",
    action: { label: "Stop waiting", run, ends: true },
  });
  fireEvent.click(screen.getByRole("button", { name: "Deleting pods api-0" }));
  expect(run).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Stop waiting" }));
  expect(run).toHaveBeenCalledTimes(1);
  expect(workbench.waits.open).toBe(false);
});

test("of several things the first is said and the rest counted, with all in the tooltip and a row for each in the menu", async () => {
  const run = vi.fn();
  await waiting(
    { ...SIGN_IN, tooltip: "Its own", action: { label: "Show", run } },
    { ...ASK, content: <button type="button">Grant…</button> },
  );
  const button = screen.getByRole("button", { name: "Sign-in failed +1" });
  expect(told(button)).toEqual(["Sign-in failed", "An agent asks"]);
  fireEvent.click(button);
  expect(run).not.toHaveBeenCalled();
  const rows = within(screen.getByRole("dialog", { name: "Waiting" }))
    .getAllByRole("listitem")
    .map((row) => row.textContent);
  expect(rows).toEqual(["Sign-in failedShow", "Grant…"]);
  fireEvent.click(screen.getByRole("button", { name: "Show" }));
  expect(run).toHaveBeenCalledTimes(1);
  expect(menu()).toBeNull();
});

test("as an icon it is an image of its words, which the tooltip says, and how many more stays", async () => {
  const { container, rerender, now } = await waiting(ASK);
  rerender(<WaitsButton look="icon" />);
  expect(container.textContent).toBe("");
  expect(told(screen.getByRole("img", { name: "An agent asks" }))).toEqual([
    "An agent asks",
  ]);
  now(ASK, SIGN_IN);
  expect(
    screen.getByRole("button", { name: "An agent asks +1" }).textContent,
  ).toBe(" +1");
});

test("nothing is said over what its words opened under them", async () => {
  const show = (expanded: boolean): Wait => ({
    ...SIGN_IN,
    action: { label: "Show", run: () => undefined, expanded },
  });
  const { now } = await waiting(show(false), ASK);
  const button = screen.getByRole("button", { name: "Sign-in failed +1" });
  expect(told(button)).toEqual(["Sign-in failed", "An agent asks"]);
  now(show(true), ASK);
  expect(told(button)).toEqual([]);
});

test("the menu keeps the focus as a row goes with the button that ended it, and gives it back as it closes to what had it before", async () => {
  const dismiss: Wait = {
    ...ASK,
    content: <button type="button">Dismiss</button>,
  };
  const { workbench, now } = await waiting(dismiss, SIGN_IN);
  const back = vi.spyOn(workbench.editors, "returnFocus");
  const button = screen.getByRole("button", { name: "An agent asks +1" });
  button.focus();
  fireEvent.click(button);
  screen.getByRole("button", { name: "Dismiss" }).focus();
  now(SIGN_IN, { ...SIGN_IN, id: "c" });
  expect(menu()?.contains(document.activeElement)).toBe(true);
  expect(back).not.toHaveBeenCalled();
  now();
  await waitFor(() => {
    expect(back).toHaveBeenCalledExactlyOnceWith(button);
  });
});

test("it keeps the focus as more comes to wait and goes, and gives it to the editor once there is nothing to do", async () => {
  const act: Wait = {
    ...ASK,
    action: { label: "Show", run: () => undefined },
  };
  const { workbench, now } = await waiting(act);
  const release = vi.spyOn(workbench.editors, "releaseFocus");
  const button = screen.getByRole("button", { name: "An agent asks" });
  expect(button.getAttribute("aria-haspopup")).toBeNull();
  button.focus();
  now(act, SIGN_IN);
  expect(document.activeElement).toBe(button);
  expect(button.getAttribute("aria-haspopup")).toBe("dialog");
  now(act);
  expect(document.activeElement).toBe(button);
  expect(release).not.toHaveBeenCalled();
  now(SIGN_IN);
  expect(release).toHaveBeenCalledTimes(1);
});

test("a row whose content breaks says so in its place, and the others stay", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const Broken = () => {
    throw new Error("ask broke");
  };
  await waiting({ ...ASK, content: <Broken /> }, SIGN_IN);
  fireEvent.click(screen.getByRole("button", { name: "An agent asks +1" }));
  const rows = within(screen.getByRole("dialog", { name: "Waiting" }))
    .getAllByRole("listitem")
    .map((row) => row.textContent);
  expect(rows).toEqual(["An agent asks crashed", "Sign-in failed"]);
});
