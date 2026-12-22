import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { Changes } from "../changes";
import type { SessionState } from "../editors/registry";
import { testWorkbench, threeSpaces } from "../fake";
import { click, inWorkbench, nameOf } from "../testing";
import { WorkbenchView } from "../WorkbenchView";
import { TitleBarEnd } from "./TitleBarEnd";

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

const counted = () =>
  screen.queryByRole("button", { name: /^\d+ sessions?$/ })?.textContent;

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

test("a chord that waits for its next key says the keys pressed", async () => {
  const workbench = await testWorkbench();
  workbench.commands.register({
    id: "test.go",
    title: "Go",
    category: "Test",
    run: () => undefined,
  });
  workbench.keybindings.register("core", [
    { key: "ctrl+k g", command: "test.go" },
  ]);
  render(<TitleBarEnd folds={0} />, { wrapper: inWorkbench(workbench) });
  const press = (code: string, key: string, ctrlKey = false) => {
    act(() => {
      workbench.keybindings.dispatch(
        new KeyboardEvent("keydown", { code, key, ctrlKey }),
      );
    });
  };
  expect(screen.queryByRole("status")).toBeNull();
  press("KeyK", "k", true);
  expect(screen.getByRole("status").textContent).toBe("⌃K then the next key…");
  press("KeyG", "g");
  expect(screen.queryByRole("status")).toBeNull();
});
