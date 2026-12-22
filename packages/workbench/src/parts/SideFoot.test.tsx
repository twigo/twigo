import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Bot } from "lucide-react";
import { afterEach, expect, test } from "vitest";
import { Changes } from "../changes";
import {
  AZURE,
  credentialed,
  DEVICE_CODE,
  running,
  trusted,
  using,
} from "../credentials.fake";
import type { SessionState } from "../editors/registry";
import { testWorkbench, threeSpaces } from "../fake";
import { click, inWorkbench, nameOf } from "../testing";
import type { Wait } from "../waits/service";
import { WorkbenchView } from "../WorkbenchView";
import { SideFoot } from "./SideFoot";

afterEach(cleanup);

const LOGS = (space: string, name: string) => `twigo://${space}/logs/${name}`;

async function withSessions() {
  const workbench = await testWorkbench(threeSpaces());
  const changes = new Changes();
  const states = new Map<string, SessionState>();
  workbench.editors.register({
    kind: "logs",
    area: "panel",
    title: nameOf,
    session: { changes, state: (uri) => states.get(uri) },
    component: ({ uri }) => <p>{uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  const set = (uri: string, state: SessionState) => {
    act(() => {
      states.set(uri, state);
      changes.emit();
    });
  };
  const open = (space: string, name: string, state: SessionState) => {
    set(LOGS(space, name), state);
    act(() => {
      workbench.editors.open(LOGS(space, name));
    });
  };
  const panel = (visible: boolean) => {
    act(() => {
      workbench.spaces.setPanel(workbench.spaces.active?.id ?? "", { visible });
    });
  };
  const select = (space: string) => {
    act(() => {
      workbench.spaces.select(space);
    });
  };
  return { workbench, open, set, panel, select };
}

const sessions = () =>
  screen.queryByRole("button", { name: /^\d+ sessions?$/ });
const counted = () => sessions()?.textContent;

test("a hidden panel's sessions that connect or run are counted, and a click shows the panel", async () => {
  const { workbench, open, set, panel } = await withSessions();
  open("prod-eu", "api", "running");
  open("prod-eu", "web", "connecting");
  open("prod-eu", "db", "ended");
  expect(counted()).toBeUndefined();
  panel(false);
  expect(counted()).toBe("2 sessions");
  set(LOGS("prod-eu", "web"), "failed");
  expect(counted()).toBe("1 session");
  fireEvent.click(screen.getByRole("button", { name: "1 session" }));
  expect(workbench.spaces.state("prod-eu").panel.visible).toBe(true);
  expect(counted()).toBeUndefined();
});

test("the sessions are said in the side bar's foot, or, while it is hidden, as their number in the window's top row, named the same and in its tooltip", async () => {
  const { workbench, open, panel } = await withSessions();
  open("prod-eu", "api", "running");
  open("prod-eu", "web", "running");
  panel(false);
  const inSideBar = () =>
    screen.getByRole("region", { name: "Side Bar" }).contains(sessions());
  expect(inSideBar()).toBe(true);
  expect(sessions()?.querySelector(".sr-only")).toBeNull();

  act(() => {
    workbench.sideBar.show(false);
  });
  const button = screen.getByRole("button", { name: "2 sessions" });
  expect(button.closest("[data-top]")).not.toBeNull();
  expect(button.querySelector(".sr-only")?.textContent).toBe("sessions");
  fireEvent.focus(button);
  expect(screen.getByRole("tooltip").textContent).toMatch(
    /^Show the panel, 2 sessions/,
  );
});

test("the session that the click shows takes the focus", async () => {
  const { open, panel } = await withSessions();
  open("prod-eu", "api", "running");
  panel(false);
  await act(async () => {
    click(screen.getByRole("button", { name: "1 session" }));
    await Promise.resolve();
  });
  expect(
    screen
      .getByRole("region", { name: "Panel" })
      .contains(document.activeElement),
  ).toBe(true);
});

test("the count is the active cluster's, and comes back with it", async () => {
  const { open, panel, select } = await withSessions();
  open("prod-eu", "api", "running");
  panel(false);
  expect(counted()).toBe("1 session");
  select("staging");
  expect(counted()).toBeUndefined();
  select("prod-eu");
  expect(counted()).toBe("1 session");
});

test("the foot is there only while something waits, which it says whole", async () => {
  const workbench = await testWorkbench();
  const changes = new Changes();
  let now: readonly Wait[] = [];
  workbench.waits.register({ order: 1, changes: [changes], waits: () => now });
  const { container } = render(<SideFoot />, {
    wrapper: inWorkbench(workbench),
  });
  expect(container.childElementCount).toBe(0);
  now = [{ id: "a", icon: Bot, text: "An agent asks" }];
  act(() => {
    changes.emit();
  });
  expect(container.textContent).toBe("An agent asks");
  now = [];
  act(() => {
    changes.emit();
  });
  expect(container.childElementCount).toBe(0);
});

test("what a sign-in needs opens in the foot, above the words that show and hide it", async () => {
  const fake = threeSpaces();
  credentialed(fake, {
    ...trusted(),
    "prod-eu": using(AZURE, running(DEVICE_CODE)),
  });
  const workbench = await testWorkbench(fake);
  await act(() => workbench.credentials.start());
  render(<SideFoot />, { wrapper: inWorkbench(workbench) });
  const panel = () => screen.queryByRole("region", { name: "Sign in" });
  const words = screen.getByRole("button", { name: /Signing in/ });
  expect(panel()?.textContent).toContain("F3JQ7K9PL");
  expect(
    (panel()?.compareDocumentPosition(words) ?? 0) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).not.toBe(0);
  fireEvent.click(words);
  expect(panel()).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /Signing in/ }));
  expect(panel()).not.toBeNull();
});
