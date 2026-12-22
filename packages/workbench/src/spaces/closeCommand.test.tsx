import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { space } from "@twigo/protocol/testing";
import { Toaster } from "@twigo/ui";
import { nativeMenus } from "../commands/nativeMenu";
import { testWorkbench, threeSpaces } from "../fake";
import type { Workbench } from "../services";
import { inWorkbench } from "../testing";
import { CLOSE_SPACE } from "./closeCommand";

afterEach(cleanup);

function closing() {
  const fake = threeSpaces();
  fake.reply("space_close", null);
  return fake;
}

const ids = (workbench: Workbench) => workbench.spaces.list.map(({ id }) => id);

async function close(workbench: Workbench, args?: string) {
  render(<Toaster />, { wrapper: inWorkbench(workbench) });
  await act(() =>
    workbench.commands.execute(CLOSE_SPACE, workbench.keys.lookup(null), args),
  );
}

test("Close Cluster closes the cluster its menu is for, says so led by its tile, and offers to open it again", async () => {
  const fake = closing();
  const workbench = await testWorkbench(fake);
  await close(workbench, "staging");
  expect(fake.requests("space_close")).toEqual(["staging"]);
  expect(ids(workbench)).toEqual(["prod-eu", "dev"]);
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  const said = await screen.findByText("Closed staging");
  expect(said.closest("li")?.textContent).toMatch(/^STClosed staging/);

  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Open Again" }));
    await Promise.resolve();
  });
  expect(fake.requests("space_open")).toEqual(["staging"]);
  expect(workbench.spaces.active?.id).toBe("staging");
});

test("Close Cluster closes the active one where no menu names one, and is off while one alone is open", async () => {
  const fake = closing();
  const workbench = await testWorkbench(fake);
  const enabled = () =>
    workbench.commands.enabled(CLOSE_SPACE, workbench.keys.lookup(null));
  await close(workbench);
  expect(ids(workbench)).toEqual(["staging", "dev"]);
  expect(enabled()).toBe(true);
  await close(workbench);
  expect(ids(workbench)).toEqual(["dev"]);
  expect(enabled()).toBe(false);
});

test("a second Close Cluster before the first is answered leaves the last cluster open", async () => {
  const fake = closing();
  fake.reply("spaces_list", [space("prod-eu"), space("staging")]);
  const workbench = await testWorkbench(fake);
  await Promise.all([close(workbench), close(workbench)]);
  expect(fake.requests("space_close")).toEqual(["prod-eu"]);
  expect(ids(workbench)).toEqual(["staging"]);
});

test("a cluster of several contexts is closed with nothing to offer it back", async () => {
  const fake = closing();
  fake.reply("spaces_list", [
    space("prod-eu"),
    space("both", ["staging", "dev"]),
  ]);
  const workbench = await testWorkbench(fake);
  await close(workbench, "both");
  expect(await screen.findByText("Closed both")).not.toBeNull();
  expect(screen.queryByRole("button", { name: "Open Again" })).toBeNull();
});

test("a row's menu and the File menu have Close Cluster", async () => {
  const workbench = await testWorkbench(closing());
  const rowMenu = workbench
    .actions("space/context", workbench.keys.lookup(null), "staging")
    .flat()
    .map(({ label }) => label);
  expect(rowMenu).toContain("Close Cluster");
  const file = nativeMenus(workbench).find(({ title }) => title === "File");
  expect(file?.groups.flat().map(({ title }) => title)).toContain(
    "Close Cluster",
  );
});
