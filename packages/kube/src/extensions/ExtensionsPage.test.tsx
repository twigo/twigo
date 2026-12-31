import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  Extension,
  ExtensionKind,
  ExtensionPreview,
  PreviewRow,
  RowHealth,
} from "@twigo/protocol";
import {
  createFake,
  RESOURCES,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import type { Workbench } from "@twigo/workbench";
import {
  held,
  installing,
  mountKube,
  offered,
  spoken,
  used,
} from "../../test/fake";
import { settle } from "../../test/workbench";
import { Preview } from "./Preview";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

// The fake cluster serves kwok's Stages and no Cluster API.
const STAGE = spoken("kwok.x-k8s.io", "Stage", "stages", {
  group: "Stages",
  title: "Scenes",
});
const MACHINE = spoken("cluster.x-k8s.io", "Machine", "machines", {
  group: "Cluster API",
  title: "Machines",
});
const POD = spoken("", "Pod", "pods");

const STAGES = offered("stages", [STAGE], { title: "Stage reader" });
const CLUSTER_API = offered("cluster-api", [MACHINE, POD], {
  title: "Cluster API",
});
const PODS = offered("pod-notes", [POD], { title: "Pod notes" });
const INSTALLED_STAGES = used("stages", [STAGE], { title: "Stage reader" });

const scripted = (): FakeBackend => {
  const fake = createFake();
  fake.reply("extension_preview", null);
  return fake;
};

const run = (workbench: Workbench) =>
  workbench.commands.execute("workbench.action.extensions", () => undefined);

async function page(fake: FakeBackend) {
  const workbench = await mountKube(fake);
  await act(() => run(workbench));
  await settle(4);
  const heading = screen.getByRole("heading", { name: "Extensions" });
  const element = heading.closest<HTMLElement>(".dv-content-container");
  if (!element) throw new Error("no page");
  return { workbench, element, content: within(element) };
}

const parts = (element: HTMLElement) =>
  [...element.querySelectorAll("h2")].map((heading) => heading.textContent);

const under = (element: HTMLElement, name: string | RegExp) => {
  const section = within(element)
    .getByRole("heading", { level: 2, name })
    .closest("section");
  if (!section) throw new Error(`no part ${String(name)}`);
  return within(section)
    .getAllByRole("heading", { level: 3 })
    .map((heading) => heading.textContent);
};

const card = (element: HTMLElement, name: string | RegExp) => {
  const found = within(element)
    .getByRole("heading", { level: 3, name })
    .closest("article");
  if (!found) throw new Error(`no card ${String(name)}`);
  return found;
};

const press = async (element: HTMLElement, name: string) => {
  fireEvent.click(within(element).getByRole("button", { name }));
  await settle(2);
};

const row = (
  name: string,
  health: RowHealth | null,
  sentence: string,
): PreviewRow => ({
  name,
  health,
  overview: {
    header: {
      owner: null,
      node: null,
      created: null,
      generated: null,
      printed: [],
      sentence: [{ type: "text", text: sentence }],
      vitals: [],
    },
    sections: [],
  },
});

const FIRST = row("slow-start", "failing", "It never starts");
const BROKEN: PreviewRow = {
  ...FIRST,
  overview: {
    header: {
      ...FIRST.overview.header,
      vitals: [
        { label: "Delay", value: { type: "text", text: "2 s" }, note: [] },
      ],
    },
    sections: [
      {
        id: "core.diagnostics",
        title: "Diagnostics",
        summary: [],
        tone: "danger",
        fold: "open",
        blocks: [
          {
            type: "diagnostics",
            findings: [
              {
                tone: "danger",
                title: "Its selector matches nothing",
                detail: [],
                message: "no object has that label",
                logs: null,
              },
            ],
          },
        ],
      },
      {
        id: "extension.stages.selector",
        title: "Selector",
        summary: [],
        tone: null,
        fold: "open",
        blocks: [],
      },
      {
        id: "core.spec",
        title: "Spec",
        summary: [],
        tone: null,
        fold: "open",
        blocks: [],
      },
    ],
  },
};

const preview = (
  rows: readonly PreviewRow[],
  rest: Partial<ExtensionPreview> = {},
): ExtensionPreview => ({
  yours: true,
  total: 3,
  counts: { failing: 1, pending: 0 },
  rows: [...rows],
  ...rest,
});

test("what the store offers stands for the active cluster where it serves its kinds, and else for other clusters", async () => {
  const { element } = await page(
    installing([used("mine", [POD], { own: true })], scripted(), [
      STAGES,
      CLUSTER_API,
      PODS,
    ]),
  );
  expect(parts(element)).toEqual([
    "For PE prod-eu",
    "Installed",
    "For other clusters",
  ]);
  expect(under(element, /^For PE/)).toEqual(["Pod notes", "Stage reader"]);
  expect(under(element, "Installed")).toEqual(["mine 0.1.0"]);
  expect(under(element, "For other clusters")).toEqual(["Cluster API"]);
});

test("until the cluster answers the store's parts are a skeleton, and where it is slow all the store offers is listed", async () => {
  const fake = installing([], scripted(), [STAGES, CLUSTER_API]);
  fake.reply("resources_watch", () => null);
  const { element } = await page(fake);
  expect(parts(element)).toEqual([]);
  expect(element.querySelector("[aria-busy]")).not.toBeNull();
  await act(() => vi.advanceTimersByTimeAsync(2000));
  expect(element.querySelector("[aria-busy]")).toBeNull();
  expect(parts(element)).toEqual(["All"]);
  expect(under(element, "All")).toEqual(["Cluster API", "Stage reader"]);
});

test("until the store is read its parts are a skeleton", async () => {
  const fake = installing([], scripted());
  const { element } = await page(fake);
  expect(element.querySelector("[aria-busy]")).not.toBeNull();
  expect(parts(element)).toEqual([]);
  fake.stream("extensions_watch").push(held([], [STAGES]));
  await settle();
  expect(element.querySelector("[aria-busy]")).toBeNull();
  expect(parts(element)).toEqual(["For PE prod-eu"]);
});

test("a card pressed Install stays where it is until the page is opened again, and its button opens the main kind's list", async () => {
  const fake = installing([], scripted(), [STAGES]);
  const install = fake.hold("extension_install");
  const { workbench, element } = await page(fake);
  const stages = () => card(element, "Stage reader");

  within(stages()).getByRole("button", { name: "Install" }).focus();
  await press(stages(), "Install");
  expect(fake.requests("extension_install")).toEqual(["stages"]);
  expect(
    within(stages())
      .getByRole("button", { name: "Install" })
      .getAttribute("aria-busy"),
  ).toBe("true");
  fake.stream("extensions_watch").push(held([INSTALLED_STAGES], [STAGES]));
  install.release(null);
  await settle();

  expect(parts(element)).toEqual(["For PE prod-eu"]);
  expect(within(stages()).getByText("Installed")).toBeDefined();
  expect(document.activeElement?.textContent).toBe("Open Scenes");
  const open = vi.spyOn(workbench.editors, "open");
  await press(stages(), "Open Scenes");
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/kwok.x-k8s.io/v1alpha1/stages",
  );

  act(() => {
    workbench.editors.close("twigo:///extensions");
  });
  await act(() => run(workbench));
  await settle();
  const reopened = screen
    .getByRole("heading", { name: "Extensions" })
    .closest<HTMLElement>(".dv-content-container");
  if (!reopened) throw new Error("no page");
  expect(parts(reopened)).toEqual(["Installed"]);
});

test("a tile pressed Install stays among the others, marked installed", async () => {
  const fake = installing([], scripted(), [CLUSTER_API]);
  fake.reply("extension_install", null);
  const { element } = await page(fake);
  await press(card(element, "Cluster API"), "Install");
  fake
    .stream("extensions_watch")
    .push(
      held(
        [used("cluster-api", [MACHINE, POD], { title: "Cluster API" })],
        [CLUSTER_API],
      ),
    );
  await settle();
  expect(parts(element)).toEqual(["For other clusters"]);
  const tile = card(element, "Cluster API");
  expect(within(tile).getByText("Installed")).toBeDefined();
  expect(within(tile).queryByRole("button", { name: "Install" })).toBeNull();
});

test("an install that fails is reported and leaves the card as it was", async () => {
  const fake = installing([], scripted(), [STAGES]);
  fake.refuse("extension_install", "extensions.not-found");
  const { workbench, element } = await page(fake);
  const report = vi.spyOn(workbench, "report");
  await press(card(element, "Stage reader"), "Install");
  expect(report).toHaveBeenCalledWith(
    expect.objectContaining({ code: "extensions.not-found" }),
  );
  expect(
    within(card(element, "Stage reader"))
      .getByRole("button", { name: "Install" })
      .getAttribute("aria-busy"),
  ).toBeNull();
});

test("a newer version of what the store installed is offered as Update, which keeps its line, and a person's own file is left alone", async () => {
  const own = used("pod-notes", [POD], { title: "Pod notes", own: true });
  const newer = [
    offered("stages", [STAGE], { title: "Stage reader", version: "0.2.0" }),
    offered("pod-notes", [POD], { title: "Pod notes", version: "0.2.0" }),
  ];
  const fake = installing([INSTALLED_STAGES, own], scripted(), newer);
  fake.reply("extension_install", null);
  const { element } = await page(fake);
  const stages = card(element, /^Stage reader/);
  expect(within(stages).getByText("0.2.0 is out")).toBeDefined();
  const notes = card(element, /^Pod notes/);
  expect(within(notes).getByText("Your own file")).toBeDefined();
  expect(within(notes).getByText("Pods")).toBeDefined();
  expect(within(notes).queryByRole("button", { name: "Update" })).toBeNull();

  await press(stages, "Update");
  expect(fake.requests("extension_install")).toEqual(["stages"]);
  fake
    .stream("extensions_watch")
    .push(
      held(
        [
          used("stages", [STAGE], { title: "Stage reader", version: "0.2.0" }),
          own,
        ],
        newer,
      ),
    );
  await settle();
  expect(parts(element)).toEqual(["Installed"]);
  expect(under(element, "Installed")).toEqual([
    "Pod notes 0.1.0",
    "Stage reader 0.2.0",
  ]);
  const updated = card(element, /^Stage reader/);
  expect(within(updated).getByText("Scenes")).toBeDefined();
  expect(within(updated).queryByRole("button", { name: "Update" })).toBeNull();
});

test("one that is not used says where and why, with Reveal Folder for the person's own, Update where the store's has one that is read and else Remove", async () => {
  const refused = (name: string, own: boolean): Extension => ({
    name,
    icon: null,
    own,
    file: { state: "refused", at: "line 3", message: "unknown field `titel`" },
  });
  const fake = installing(
    [
      refused("broken", true),
      refused("stale", false),
      refused("stages", false),
    ],
    scripted(),
    [STAGES, offered("broken", [POD])],
  );
  fake.reply("extensions_reveal", null);
  fake.reply("extension_install", null);
  fake.reply("extension_remove", null);
  const { element } = await page(fake);

  const own = card(element, "broken");
  expect(within(own).getByText("line 3").className).toContain("font-mono");
  expect(own.textContent).toContain("line 3: unknown field `titel`");
  expect(within(own).queryByRole("button", { name: "Remove" })).toBeNull();
  await press(own, "Reveal Folder");
  const stale = card(element, "stale");
  expect(
    within(stale).queryByRole("button", { name: "Reveal Folder" }),
  ).toBeNull();
  await press(stale, "Remove");
  expect(fake.requests("extensions_reveal")).toEqual(["broken"]);
  expect(fake.requests("extension_remove")).toEqual(["stale"]);
  expect(within(own).queryByRole("button", { name: "Update" })).toBeNull();
  await press(card(element, "stages"), "Update");
  expect(fake.requests("extension_install")).toEqual(["stages"]);
});

test("an extension's page takes the list's place in the tab, with all it may do and the way back", async () => {
  const sigs = offered("cluster-api", [MACHINE, STAGE], {
    title: "Cluster API",
    homepage: "https://cluster-api.sigs.k8s.io",
  });
  const fake = installing([], scripted(), [sigs]);
  fake.reply("url_open", null);
  fake.reply("extension_install", null);
  fake.reply("extension_remove", null);
  const { element } = await page(fake);

  const details = within(element).getByRole("button", { name: "Details" });
  details.focus();
  fireEvent.click(details);
  await settle();
  expect(element.contains(document.activeElement)).toBe(true);
  expect(within(element).getByRole("heading", { level: 1 }).textContent).toBe(
    "Cluster API",
  );
  expect(within(element).getByText("What cluster-api says.")).toBeDefined();
  const shows = () => {
    const fact = within(element).getByText("Shows").closest("li");
    if (!fact) throw new Error("no fact");
    return fact;
  };
  expect(shows().textContent).toBe("Shows Machines, Scenes");
  expect(within(shows()).queryByRole("button")).toBeNull();
  await press(element, "Read its file");
  await press(element, "cluster-api.sigs.k8s.io");
  expect(fake.requests("url_open")).toEqual([
    "https://github.com/twigo/extensions/blob/main/cluster-api/extension.yaml",
    "https://cluster-api.sigs.k8s.io",
  ]);

  await press(element, "Install");
  const installed = used("cluster-api", [MACHINE, STAGE], {
    title: "Cluster API",
  });
  fake.stream("extensions_watch").push(held([installed], [sigs]));
  await settle();
  expect(
    within(shows())
      .getAllByRole("button")
      .map((link) => link.textContent),
  ).toEqual(["Scenes"]);
  await press(element, "Remove");
  expect(fake.requests("extension_install")).toEqual(["cluster-api"]);
  expect(fake.requests("extension_remove")).toEqual(["cluster-api"]);
  fake.stream("extensions_watch").push(held([], [sigs]));
  await settle();
  expect(
    within(element).getByRole("button", { name: "Install" }),
  ).toBeDefined();
  expect(within(element).queryByRole("button", { name: "Remove" })).toBeNull();

  await press(element, "Extensions");
  expect(parts(element)).toEqual(["For PE prod-eu"]);
});

test("the page of an extension that is gone gives way to the list for good", async () => {
  const fake = installing([INSTALLED_STAGES], scripted());
  const { element } = await page(fake);
  await press(element, "Stage reader");
  expect(within(element).getByRole("heading", { level: 1 }).textContent).toBe(
    "Stage reader",
  );
  fake.stream("extensions_watch").push(held([]));
  await settle();
  fake.stream("extensions_watch").push(held([], [STAGES]));
  await settle();
  expect(parts(element)).toEqual(["For PE prod-eu"]);
});

test("a button that goes as it is pressed leaves the focus in the page", async () => {
  const fake = installing([INSTALLED_STAGES], scripted(), [
    offered("stages", [STAGE], { title: "Stage reader", version: "0.2.0" }),
    CLUSTER_API,
  ]);
  fake.reply("extension_install", null);
  const { element } = await page(fake);
  const goes = async (name: string, change: () => void) => {
    const button = within(element).getByRole("button", { name });
    button.focus();
    fireEvent.click(button);
    change();
    await settle();
    expect(button.isConnected).toBe(false);
    expect(element.contains(document.activeElement)).toBe(true);
  };
  const stale: Extension = {
    name: "stale",
    icon: null,
    own: false,
    file: { state: "refused", at: null, message: "it needs a newer Twigo" },
  };
  const machines = used("cluster-api", [MACHINE], { title: "Cluster API" });
  const stages = used("stages", [STAGE], {
    title: "Stage reader",
    version: "0.2.0",
  });
  const push = (installed: readonly Extension[], store = [CLUSTER_API]) => {
    fake.stream("extensions_watch").push(held(installed, store));
  };

  await goes("Install", () => {
    push([INSTALLED_STAGES, machines]);
  });
  push([INSTALLED_STAGES]);
  await settle();
  await press(element, "Cluster API");
  await goes("Install", () => {
    push([INSTALLED_STAGES, machines]);
  });
  await press(element, "Extensions");
  push(
    [INSTALLED_STAGES],
    [offered("stages", [STAGE], { title: "Stage reader", version: "0.2.0" })],
  );
  await settle();
  await press(element, "Stage reader");
  await goes("Update", () => {
    push([stages]);
  });
  await press(element, "Extensions");
  push([stale]);
  await settle();
  within(element).getByRole("button", { name: "Remove" }).focus();
  push([stale], [offered("stale", [MACHINE])]);
  await settle();
  expect(within(element).queryByRole("button", { name: "Remove" })).toBeNull();
  expect(element.contains(document.activeElement)).toBe(true);
});

test("the page of a person's own file shows its folder, and offers no file of the store's to read", async () => {
  const fake = installing(
    [used("mine", [STAGE], { own: true })],
    scripted(),
    [],
  );
  fake.reply("extensions_reveal", null);
  const { workbench, element } = await page(fake);
  await press(element, "mine");
  expect(within(element).getByText("Your own file")).toBeDefined();
  expect(within(element).queryByRole("button", { name: "Remove" })).toBeNull();
  expect(
    within(element).queryByRole("button", { name: "Read its file" }),
  ).toBeNull();
  await press(element, "Reveal Folder");
  expect(fake.requests("extensions_reveal")).toEqual(["mine"]);
  const open = vi.spyOn(workbench.editors, "open");
  await press(element, "Open Scenes");
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/kwok.x-k8s.io/v1alpha1/stages",
  );
});

test("a card shows the rows the extension would list and the first one's finding, and the page its vitals and sections", async () => {
  const fake = installing([], createFake(), [STAGES]);
  const answer = fake.hold("extension_preview");
  const { element } = await page(fake);
  answer.release(preview([BROKEN, row("fast", "healthy", "Ready in 1 s")]));
  await settle();
  expect(fake.requests("extension_preview")).toEqual([
    {
      name: "stages",
      of: {
        space: "prod-eu",
        namespaces: [],
        gvr: {
          group: "kwok.x-k8s.io",
          version: "v1alpha1",
          resource: "stages",
        },
        namespaced: false,
      },
    },
  ]);
  const stages = card(element, "Stage reader");
  expect(stages.textContent).toContain("Scenes 3 1 failing");
  expect(
    within(stages)
      .getAllByRole("listitem")
      .map((item) => item.textContent),
  ).toEqual(["slow-start It never starts", "fast Ready in 1 s"]);
  expect(
    within(within(stages).getByRole("list"))
      .getAllByRole("img")
      .map((dot) => dot.getAttribute("aria-label")),
  ).toEqual(["Failing", "Healthy"]);
  expect(
    within(stages).getByText("Its selector matches nothing"),
  ).toBeDefined();
  expect(within(stages).getByText("no object has that label")).toBeDefined();

  await press(stages, "Details");
  expect(within(element).getByText("Delay")).toBeDefined();
  expect(within(element).getByText("2 s")).toBeDefined();
  expect(within(element).getByText("Selector")).toBeDefined();
  expect(within(element).queryByText("Diagnostics")).toBeNull();
  expect(within(element).queryByText("Spec")).toBeNull();
});

test("a preview is asked again as its card comes into view and as the extensions change, and stays until the new one comes", async () => {
  const mine = used("mine", [STAGE], { own: true });
  const fake = installing([mine], createFake(), []);
  const answer = fake.hold("extension_preview");
  const { workbench, element } = await page(fake);
  const rows = () =>
    [...(element.querySelector("ul")?.children ?? [])].map(
      (item) => item.textContent,
    );
  await press(element, "mine");
  answer.release(preview([row("scene", "healthy", "Runs")]));
  await settle();
  expect(rows()).toEqual(["scene Runs"]);

  fake.stream("extensions_watch").push(held([mine], []));
  await settle();
  expect(fake.requests("extension_preview")).toHaveLength(2);
  expect(rows()).toEqual(["scene Runs"]);
  fake.stream("extensions_watch").push(held([mine], []));
  await settle();
  expect(fake.requests("extension_preview")).toHaveLength(3);
  answer.release(preview([row("scene", "healthy", "Of a text since changed")]));
  await settle();
  expect(rows()).toEqual(["scene Runs"]);
  answer.release(preview([row("scene", "healthy", "Runs well")]));
  await settle();
  expect(rows()).toEqual(["scene Runs well"]);

  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["default"],
    }));
  });
  fake.stream("extensions_watch").push(held([mine], []));
  await settle();
  expect(fake.requests("extension_preview")).toHaveLength(3);
  await act(() => run(workbench));
  await settle();
  expect(
    fake.requests("extension_preview").map(({ of }) => of?.namespaces),
  ).toEqual([[], [], [], ["default"]]);
});

test("a preview is asked anew once the context reaches another cluster", async () => {
  const fake = installing([], createFake(), [STAGES]);
  const answer = fake.hold("extension_preview");
  const { element } = await page(fake);
  answer.release(preview([row("scene", "healthy", "Of the first cluster")]));
  await settle();
  const resources = fake.stream("resources_watch");
  resources.push({
    state: "ready",
    cluster: "https://another.example:6443",
    resources: [...RESOURCES],
  });
  await settle();
  const stages = () => card(element, "Stage reader");
  expect(within(stages()).queryByRole("list")).toBeNull();
  answer.release(preview([row("scene", "healthy", "Of the second")]));
  await settle();
  expect(within(stages()).getByRole("listitem").textContent).toBe(
    "scene Of the second",
  );
});

test("while the cluster is slow to say what it serves the examples are previewed", async () => {
  const fake = installing([INSTALLED_STAGES], scripted(), [STAGES]);
  fake.reply("resources_watch", () => null);
  const { element } = await page(fake);
  await press(element, "Stage reader");
  expect(fake.requests("extension_preview")).toEqual([]);
  await act(() => vi.advanceTimersByTimeAsync(2000));
  expect(fake.requests("extension_preview")).toEqual([
    { name: "stages", of: null },
  ]);
});

test("a preview of examples says so, one that answers nothing draws no frame, and a kind the cluster does not serve is previewed by none of its objects", async () => {
  const fake = installing([], createFake(), [STAGES, PODS, CLUSTER_API]);
  fake.reply("extension_preview", ({ name }) =>
    name === "stages"
      ? preview([row("example-stage", null, "Waits 1 s")], {
          yours: false,
          counts: null,
          total: 1,
        })
      : null,
  );
  const { element } = await page(fake);
  expect(card(element, "Stage reader").textContent).toContain(
    "Scenes 1 Example",
  );
  expect(within(card(element, "Pod notes")).queryByRole("list")).toBeNull();
  await press(element, "Cluster API");
  expect(fake.requests("extension_preview")).toContainEqual({
    name: "cluster-api",
    of: null,
  });
});

test("examples of one object in two states each keep a row of their own", () => {
  const shown = (...rows: PreviewRow[]) => (
    <Preview preview={preview(rows, { yours: false })} title="Scenes" />
  );
  const waits = row("scene", "pending", "Waits 1 s");
  const runs = row("scene", "healthy", "Runs");
  const { rerender } = render(shown(waits, runs));
  rerender(shown(BROKEN, runs));
  expect(
    screen.getAllByRole("listitem").map((item) => item.textContent),
  ).toEqual(["slow-start It never starts", "scene Runs"]);
});

test("a store that cannot be reached is said in one line with why and another try, and what is installed stays", async () => {
  const fake = installing([used("mine", [POD], { own: true })], scripted());
  fake.refuse(
    "extensions_refresh",
    "extensions.unreachable",
    "the store answered 503",
  );
  const { element } = await page(fake);
  const said = "the store answered 503";
  expect(within(element).getByText(said)).toBeDefined();
  expect(fake.requests("extensions_refresh")).toHaveLength(1);
  expect(under(element, "Installed")).toEqual(["mine 0.1.0"]);
  expect(element.querySelector("[aria-busy]")).toBeNull();
  within(element).getByRole("button", { name: "Try again" }).focus();
  await press(element, "Try again");
  expect(fake.requests("extensions_refresh")).toHaveLength(2);
  expect(within(element).getByText(said)).toBeDefined();
  expect(element.contains(document.activeElement)).toBe(true);
  fake
    .stream("extensions_watch")
    .push(held([used("mine", [POD], { own: true })], [STAGES]));
  await settle();
  expect(within(element).queryByText(said)).toBeNull();
  expect(under(element, /^For PE/)).toEqual(["Stage reader"]);
});

test("a read that fails while something is offered says nothing", async () => {
  const fake = installing([], scripted(), [STAGES]);
  fake.refuse(
    "extensions_refresh",
    "extensions.unreachable",
    "the store answered 503",
  );
  const { element } = await page(fake);
  expect(fake.requests("extensions_refresh")).toHaveLength(1);
  expect(within(element).queryByText("the store answered 503")).toBeNull();
  expect(under(element, /^For PE/)).toEqual(["Stage reader"]);
});

test("the search narrows each part by what an extension says of itself", async () => {
  const { element, content } = await page(
    installing([used("mine", [POD], { own: true })], scripted(), [
      STAGES,
      CLUSTER_API,
    ]),
  );
  const search = content.getByRole("textbox", { name: "Search extensions" });
  fireEvent.change(search, { target: { value: "machine" } });
  expect(parts(element)).toEqual(["For other clusters"]);
  fireEvent.change(search, { target: { value: "nothing says this" } });
  expect(parts(element)).toEqual([]);
  expect(content.getByText("No extension matches")).toBeDefined();
});

test("the page ends with the person's own folder and how to write in it", async () => {
  const fake = installing([], scripted(), []);
  fake.reply("url_open", null);
  fake.reply("extensions_reveal", null);
  const { element, content } = await page(fake);
  expect(content.getByText("~/.config/twigo/extensions")).toBeDefined();
  await press(element, "Open Folder");
  await press(element, "How to write one");
  expect(fake.requests("extensions_reveal")).toEqual([null]);
  expect(fake.requests("url_open")).toEqual([
    "https://github.com/twigo/twigo/blob/main/docs/extensions.md",
  ]);
});

test("a logo is a picture of its SVG, so what a script in it says never runs in the page", async () => {
  const icon =
    '<svg xmlns="http://www.w3.org/2000/svg"><script>steal()</script></svg>';
  const { element } = await page(
    installing([used("acme", [], { icon }), used("plain", [])], scripted()),
  );
  const logos = element.querySelectorAll("img");
  expect([...logos].map((logo) => logo.getAttribute("src"))).toEqual([
    `data:image/svg+xml,${encodeURIComponent(icon)}`,
  ]);
  expect(document.querySelector("script")).toBeNull();
});

test("where the set could not be read the page says so and waits for nothing", async () => {
  const fake = scripted();
  fake.refuse("extensions_watch", "internal.panic");
  const { element, content } = await page(fake);
  expect(content.getByText(/internal\.panic/)).toBeDefined();
  expect(element.querySelector("[aria-busy]")).toBeNull();
});

test("with no space open the command says it needs one and offers to show the folder", async () => {
  const warning = vi.spyOn(notify, "warning");
  const fake = createFake();
  fake.reply("extensions_reveal", null);
  const workbench = await mountKube(fake);
  vi.spyOn(workbench.spaces, "active", "get").mockReturnValue(undefined);
  const open = vi.spyOn(workbench.editors, "open");
  await act(() => run(workbench));
  expect(open).not.toHaveBeenCalled();
  const [message, options] = warning.mock.calls[0] ?? [];
  expect(message).toBe("Extensions needs a cluster, since it opens as a tab.");
  const action = options?.action;
  if (!action || !("run" in action)) throw new Error("no action");
  act(action.run);
  expect(fake.requests("extensions_reveal")).toEqual([null]);
});

const WRITES: ExtensionKind = {
  ...MACHINE,
  actions: (
    [
      { name: "pause", title: "Pause", writes: { what: "object" } },
      { name: "approve", title: "Approve", writes: { what: "status" } },
    ] as const
  ).map((action) => ({
    ...action,
    icon: null,
    pinned: false,
    many: false,
    asks: false,
  })),
};
const COPIES: ExtensionKind = {
  ...MACHINE,
  actions: [
    ...WRITES.actions,
    {
      name: "backup",
      title: "Back Up",
      icon: null,
      pinned: false,
      many: false,
      asks: false,
      writes: {
        what: "create",
        group: "batch",
        version: "v1",
        kind: "Job",
        elsewhere: false,
      },
    },
  ],
};

const fact = (element: HTMLElement, title: string) =>
  within(element).getByText(title).closest("li")?.textContent;

test("an extension that writes says so before it is installed: what it changes and creates, each once, with its actions", async () => {
  const fake = installing([], scripted(), [
    offered("copies", [COPIES], { title: "Copies" }),
    offered("stages", [STAGE], { title: "Stage reader" }),
  ]);
  const { element } = await page(fake);
  expect(card(element, "Copies").textContent).toContain("Can make changes");
  expect(card(element, "Stage reader").textContent).not.toContain(
    "Can make changes",
  );

  await press(element, "Copies");
  expect(fact(element, "Can change Machines")).toBe(
    "Can change Machines Pause, Approve",
  );
  expect(fact(element, "Can create Jobs")).toBe("Can create Jobs Back Up");
});

test("an update that may write more than what is installed says what", async () => {
  const fake = installing(
    [used("copies", [WRITES], { title: "Copies" })],
    scripted(),
    [offered("copies", [COPIES], { title: "Copies", version: "0.2.0" })],
  );
  const { element } = await page(fake);
  expect(card(element, /^Copies/).textContent).toContain(
    "0.2.0 is out, which can also create Jobs",
  );
  await press(element, "Copies");
  expect(element.textContent).toContain(
    "0.2.0 is out, which can also create Jobs",
  );
  expect(within(element).queryByText("Can create Jobs")).toBeNull();
});
