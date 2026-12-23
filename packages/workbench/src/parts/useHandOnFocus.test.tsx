import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import type { ContextAccess } from "@twigo/protocol";
import { ACCESS, context, unlocked } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { takes } from "../../test/takes";
import { Changes } from "../changes";
import type { SessionState } from "../editors/registry";
import { testWorkbench, threeSpaces } from "../fake";
import { useFocusTarget } from "../react";
import { click, nameOf } from "../testing";
import { WorkbenchView } from "../WorkbenchView";
import { STRIP } from "./dockTop";

const layout = withScreenSize(takes(1440));

afterEach(cleanup);

function FocusableNote({ uri }: { uri: string }) {
  const [, ref] = useFocusTarget(uri);
  return (
    <div ref={ref} tabIndex={-1}>
      {uri}
    </div>
  );
}

async function opened() {
  const fake = threeSpaces();
  const workbench = await testWorkbench(fake);
  const changes = new Changes();
  let session: SessionState = "running";
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: FocusableNote,
  });
  workbench.editors.register({
    kind: "logs",
    area: "panel",
    title: nameOf,
    session: { changes, state: () => session },
    component: ({ uri }) => <p>{uri}</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/logs/api");
    workbench.editors.open("twigo://prod-eu/note/a");
    workbench.spaces.setPanel("prod-eu", { visible: false });
  });
  const access = (now: ContextAccess) => {
    act(() => {
      fake.contexts(context("prod-eu", { access: now }));
    });
  };
  return {
    unlock: () => {
      access(unlocked(Date.now() + 60_000));
    },
    lock: () => {
      access(ACCESS.production);
    },
    endSession: () => {
      act(() => {
        session = "ended";
        changes.emit();
      });
    },
    sideBar: (shown: boolean) => {
      act(() => {
        workbench.sideBar.show(shown);
      });
    },
    wide: (width: number) => {
      const strip = document.querySelector(`${STRIP}[data-top]`);
      if (strip) layout.resize(strip, width);
    },
  };
}

const hold = (name: string | RegExp) => {
  const control = screen.getByRole("button", { name });
  control.focus();
  expect(document.activeElement).toBe(control);
  return control;
};

const inEditor = () =>
  document.activeElement?.textContent === "twigo://prod-eu/note/a";

test("the focus that a control holds as it goes moves to the editor", async () => {
  const { unlock, lock, endSession, sideBar, wide } = await opened();
  unlock();
  const relock = hold("Lock now");
  lock();
  expect(relock.isConnected).toBe(false);
  expect(inEditor()).toBe(true);

  sideBar(false);
  for (const name of ["Go to", /^Select namespace/]) {
    const control = hold(name);
    wide(640);
    expect(control.isConnected).toBe(false);
    expect(inEditor()).toBe(true);
    wide(1440);
  }

  const cluster = hold(/^Switch cluster/);
  sideBar(true);
  expect(cluster.isConnected).toBe(false);
  expect(inEditor()).toBe(true);

  const sessions = hold("1 session");
  endSession();
  expect(sessions.isConnected).toBe(false);
  expect(inEditor()).toBe(true);
});

test("the session that a click on the hidden panel's sessions shows takes the focus, not the editor", async () => {
  await opened();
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
