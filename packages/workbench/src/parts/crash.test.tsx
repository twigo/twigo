import type { ReactNode } from "react";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { EditorProvider } from "../editors/registry";
import { testWorkbench } from "../fake";
import { nameOf } from "../testing";
import type { Workbench } from "../services";
import { WorkbenchView } from "../WorkbenchView";

vi.mock("allotment", () => {
  function Allotment({ children }: { children: ReactNode }) {
    return <div>{children}</div>;
  }
  Allotment.Pane = function Pane({ children }: { children: ReactNode }) {
    return <div>{children}</div>;
  };
  return { Allotment, LayoutPriority: { High: "HIGH" } };
});

vi.mock("./Clusters", () => ({
  Clusters: () => {
    throw new Error("cluster list broke");
  },
}));

vi.mock("./ScopePicker", () => ({
  ScopePicker: () => {
    throw new Error("scope broke");
  },
}));

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/** What the crashed parts say, without the regions that announce. */
const alerts = () =>
  screen.getAllByRole("alert").flatMap(({ title }) => title || []);

/** The window's top row that a crash leaves, which still drags the window. */
const topRow = () =>
  document.querySelector<HTMLElement>(
    '[data-top][data-tauri-drag-region="deep"]',
  );

test("a crashed cluster list, or a crashed start of the top row while the side bar is hidden, leaves the rest of the window working", async () => {
  const workbench = await testWorkbench();
  render(<WorkbenchView workbench={workbench} />);
  expect(alerts()).toEqual(["Clusters crashed: cluster list broke"]);
  expect(
    screen.getByRole("button", { name: "Try again: Clusters crashed" }),
  ).toBeTruthy();
  act(() => {
    workbench.sideBar.show(false);
  });
  expect(alerts()).toEqual(["Cluster crashed: scope broke"]);
  expect(
    topRow()?.contains(screen.getByTitle("Cluster crashed: scope broke")),
  ).toBe(true);
  act(() => {
    workbench.quickAccess.show(">");
  });
  expect(screen.getByRole("combobox")).toBeTruthy();
});

test("a crashed Go to leaves the side bar and its top row, which still drags the window", async () => {
  const workbench = await testWorkbench();
  vi.spyOn(workbench.keybindings, "keysOf").mockImplementation(() => {
    throw new Error("keys broke");
  });
  render(<WorkbenchView workbench={workbench} />);
  standing();
  expect(alerts()).toContain("Go to crashed: keys broke");
  const toggle = screen.getByRole("button", { name: "Hide the side bar" });
  expect(
    toggle.parentElement?.contains(
      screen.getByTitle("Go to crashed: keys broke"),
    ),
  ).toBe(true);
  expect(toggle.parentElement?.dataset.tauriDragRegion).toBe("deep");
});

test("a crash in quick access closes it, and it opens again", async () => {
  const workbench = await testWorkbench();
  let broken = true;
  workbench.quickAccess.register({
    prefix: "!",
    placeholder: "",
    help: "",
    items: () =>
      broken
        ? [
            {
              id: "bad",
              get label(): string {
                throw new Error("label broke");
              },
            },
          ]
        : [{ id: "good", label: "good item" }],
    accept: () => undefined,
  });
  render(<WorkbenchView workbench={workbench} />);
  await act(async () => {
    workbench.quickAccess.show("!");
    await Promise.resolve();
  });
  expect(workbench.quickAccess.session).toBeUndefined();
  expect(screen.queryByRole("combobox")).toBeNull();

  broken = false;
  await act(async () => {
    workbench.quickAccess.show("!");
    await Promise.resolve();
  });
  expect(screen.getByText("good item")).toBeTruthy();
});

function registerNote(
  workbench: Workbench,
  provider: Partial<EditorProvider> = {},
) {
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
    ...provider,
  });
}

const standing = () => {
  expect(screen.queryByText("Workbench crashed")).toBeNull();
};

const stillWorks = (workbench: Workbench) => {
  standing();
  act(() => {
    workbench.quickAccess.show(">");
  });
  expect(screen.getByRole("combobox")).toBeTruthy();
};

test("a crash in the editor area leaves the rest of the window working", async () => {
  const workbench = await testWorkbench();
  const attach = workbench.editors.attach.bind(workbench.editors);
  vi.spyOn(workbench.editors, "attach").mockImplementation(
    (api, area, space) => {
      if (area === "editor") throw new Error("dock broke");
      return attach(api, area, space);
    },
  );
  render(<WorkbenchView workbench={workbench} />);
  standing();
  expect(screen.getByText("Editor area crashed")).toBeTruthy();
  expect(screen.getByText("dock broke")).toBeTruthy();
  expect(topRow()).not.toBeNull();
  stillWorks(workbench);

  act(() => {
    workbench.spaces.setPanel("prod-eu", { visible: true, maximized: true });
  });
  const panel = screen.getByRole("region", { name: "Panel" });
  expect(topRow()?.closest("[aria-label=Panel]")).toBe(panel);
  expect(document.querySelectorAll("[data-top]")).toHaveLength(1);
});

test("a crashed group's actions leave their tab, the editor and the next editor's actions working", async () => {
  const workbench = await testWorkbench();
  registerNote(workbench, {
    actions: () => {
      throw new Error("actions broke");
    },
  });
  workbench.editors.register({
    kind: "fine",
    title: nameOf,
    component: ({ uri }) => <p>body of {uri}</p>,
    actions: () => <p>fine actions</p>,
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a", { preview: false });
  });
  standing();
  expect(alerts()).toContain("Actions crashed: actions broke");
  expect(screen.getByText("body of twigo://prod-eu/note/a")).toBeTruthy();
  expect(
    [...document.querySelectorAll(".dv-tab")].map((tab) => tab.textContent),
  ).toEqual(["a"]);
  stillWorks(workbench);

  act(() => {
    workbench.editors.open("twigo://prod-eu/fine/b", { preview: false });
  });
  expect(screen.getByText("fine actions")).toBeTruthy();
  expect(alerts()).not.toContain("Actions crashed: actions broke");
});

test("a crashed tab leaves its editor and the other tabs working", async () => {
  const workbench = await testWorkbench();
  registerNote(workbench, {
    icon: ({ uri }) => {
      if (uri === "twigo://prod-eu/note/a") throw new Error("icon broke");
      return <span>icon of {uri}</span>;
    },
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a", { preview: false });
    workbench.editors.open("twigo://prod-eu/note/b", { preview: false });
  });
  standing();
  expect(alerts()).toContain("a crashed: icon broke");
  expect(screen.getByText("icon of twigo://prod-eu/note/b")).toBeTruthy();
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  expect(screen.getByText("body of twigo://prod-eu/note/a")).toBeTruthy();
  stillWorks(workbench);
});

test("an editor whose title breaks after it opened stays open", async () => {
  const workbench = await testWorkbench();
  let broken = false;
  registerNote(workbench, {
    title: (uri) => {
      if (broken) throw new Error("title broke");
      return nameOf(uri);
    },
  });
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  broken = true;
  act(() => {
    workbench.editors.changes.emit();
  });
  standing();
  expect(screen.getByText("body of twigo://prod-eu/note/a")).toBeTruthy();
  stillWorks(workbench);
});

test("a crashed watermark leaves the editor area working", async () => {
  const workbench = await testWorkbench();
  registerNote(workbench);
  workbench.views.registerWatermark({
    id: "test.home",
    component: () => {
      throw new Error("home broke");
    },
  });
  render(<WorkbenchView workbench={workbench} />);
  standing();
  expect(screen.getByText("test.home crashed")).toBeTruthy();
  stillWorks(workbench);
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  expect(screen.getByText("body of twigo://prod-eu/note/a")).toBeTruthy();
});
