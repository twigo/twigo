import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ViewState } from "@twigo/protocol";
import { createFake, objectBatch, OBJECTS } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { carriesCode, inWorkbench } from "@twigo/workbench/testing";
import { Discovery } from "../discovery";
import { settle } from "../../test/workbench";
import { diffUri } from "../uri";
import { DiffEditor } from "./DiffEditors";
import { createEdits, EDIT_KEYS } from "./services";

vi.mock("./DiffView", () => ({
  default: () => <div data-testid="diff" />,
}));

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const POD = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";
const OTHER_POD = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-x";

const STOPPED: ViewState = {
  state: "error",
  error: {
    code: "internal.panic",
    kind: "internal",
    message: "Twigo stopped this list on an internal error",
  },
};

async function stopped(uri: string, before = false) {
  const fake = createFake();
  let id = 0;
  fake.reply("object_open", (_request, stream) => {
    queueMicrotask(() => {
      stream.push(
        before
          ? objectBatch({ status: STOPPED })
          : objectBatch({ manifest: OBJECTS.pod.manifest }),
      );
    });
    return ++id;
  });
  const workbench = await testWorkbench(fake);
  workbench.keys.registry.register(EDIT_KEYS);
  const edits = createEdits(workbench);
  edits.copies.edit(POD, "kind: Pod\n", {
    space: "prod-eu",
    base: JSON.stringify({
      apiVersion: "v1",
      kind: "Pod",
      metadata: { name: "auth-api-1a4uyl1-r2bkk", resourceVersion: "1" },
    }),
    lock: "1",
  });
  render(
    <DiffEditor uri={uri} edits={edits} discovery={new Discovery(workbench)} />,
    { wrapper: inWorkbench(workbench) },
  );
  if (!before) {
    await screen.findByTestId("diff");
    await settle(1);
  }
  return {
    opened: () => fake.streams("object_open").length,
    end: () => {
      act(() => {
        for (const object of fake.streams("object_open")) {
          object.push(objectBatch({ status: STOPPED }));
        }
      });
    },
  };
}

test("a diff against the server whose object Twigo stopped says so over what it still shows, with the code, Report… and Reopen", async () => {
  const { opened, end } = await stopped(
    diffUri({ kind: "server", editor: POD }),
  );
  expect(screen.queryByText("Twigo hit an internal error.")).toBeNull();

  end();
  expect(screen.getByTestId("diff")).toBeTruthy();
  const banner = screen
    .getByText("Twigo hit an internal error.")
    .closest<HTMLElement>("[data-tone]");
  if (!banner) throw new Error("no banner");
  expect(banner.textContent).toContain("as it was last seen");
  expect(carriesCode(banner, "internal.panic")).toBe(true);

  expect(screen.getByRole("button", { name: "Report…" })).toBeTruthy();
  const before = opened();
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(opened()).toBeGreaterThan(before);
});

test("a comparison of two objects says which of them Twigo stopped, and no longer says it follows them", async () => {
  const { end } = await stopped(
    diffUri({ kind: "objects", space: "prod-eu", left: POD, right: OTHER_POD }),
  );
  expect(screen.getByText(/Both as they are on the server/)).toBeTruthy();

  end();
  expect(screen.getAllByText(/Twigo hit an internal error/)).toHaveLength(2);
  expect(screen.getByText(/auth\/auth-api-1a4uyl1-r2bkk: /)).toBeTruthy();
  expect(screen.queryByText(/followed while this is open/)).toBeNull();
  expect(screen.getAllByRole("button", { name: "Reopen" })).toHaveLength(2);
});

test("a diff of an object that was stopped before its manifest came says why instead, and offers Reopen and Report…", async () => {
  const { opened } = await stopped(
    diffUri({ kind: "server", editor: POD }),
    true,
  );
  expect(await screen.findByText("Twigo hit an internal error")).toBeTruthy();
  expect(screen.queryByTestId("diff")).toBeNull();
  expect(screen.getByRole("button", { name: "Report…" })).toBeTruthy();
  const before = opened();
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(opened()).toBeGreaterThan(before);
});

test("a comparison of objects stopped before their manifests came offers one Reopen and one Report… for both", async () => {
  await stopped(
    diffUri({ kind: "objects", space: "prod-eu", left: POD, right: OTHER_POD }),
    true,
  );
  expect(await screen.findByText("Nothing to compare")).toBeTruthy();
  await vi.waitFor(() => {
    expect(screen.getAllByText(/Twigo hit an internal error/)).toHaveLength(2);
  });
  expect(screen.getAllByRole("button", { name: "Reopen" })).toHaveLength(1);
  expect(screen.getAllByRole("button", { name: "Report…" })).toHaveLength(1);
});
