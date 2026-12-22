import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Bot } from "lucide-react";
import { withScreenSize } from "@twigo/ui/testing";
import { afterEach, expect, test, vi } from "vitest";
import {
  context,
  createFake,
  space,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { takes } from "../../test/takes";
import { Changes } from "../changes";
import { testWorkbench, threeSpaces } from "../fake";
import type { Platform } from "../keybindings/chord";
import { inWorkbench } from "../testing";
import { TopRow } from "./TopRow";

const layout = withScreenSize(takes(1440));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/** The row of a window whose side bar is hidden. */
async function mounted(fake: FakeBackend = threeSpaces(), platform?: Platform) {
  const workbench = await testWorkbench(fake, platform);
  workbench.sideBar.show(false);
  const { container } = render(<TopRow />, {
    wrapper: inWorkbench(workbench),
  });
  const row = container.querySelector<HTMLElement>("[data-top]");
  if (!row) throw new Error("no row");
  return {
    workbench,
    row,
    wide: (width: number) => {
      layout.resize(row, width);
    },
  };
}

const button = (name: string | RegExp) =>
  screen.queryByRole("button", { name });

/** The space before what the row starts with. */
const startsAt = () =>
  button("Show the side bar")?.parentElement?.style.paddingLeft;

test("the row starts with nothing while the side bar shows, which says it all, and hidden it says Go to, the cluster, its mode and its namespaces after the button that shows it", async () => {
  const { workbench } = await mounted();
  const names = () =>
    screen.queryAllByRole("button").map((each) => {
      const label = each.getAttribute("aria-label") ?? each.textContent;
      return label.replace(/\s+/g, " ").trim();
    });
  expect(names()).toEqual([
    "Show the side bar",
    "Go to",
    "Switch cluster, prod-eu",
    "Mode of prod-eu: Production · read-only",
    "Select namespace, All namespaces",
  ]);
  fireEvent.click(screen.getByRole("button", { name: "Show the side bar" }));
  expect(workbench.sideBar.shown).toBe(true);
  expect(names()).toEqual([]);
});

test("the row drags the window, its controls excepted, and on macOS leaves the window's buttons their room, which no interface zoom takes", async () => {
  const { workbench, row } = await mounted();
  expect(row.dataset.tauriDragRegion).toBe("deep");
  expect(startsAt()).toBe("84px");
  act(() => {
    for (let step = 0; step < 5; step++) workbench.zoom.zoomIn();
  });
  const { factor } = workbench.zoom;
  expect(factor).toBeGreaterThan(1);
  expect(startsAt()).toBe(`${String(84 / factor)}px`);
  cleanup();
  await mounted(threeSpaces(), "linux");
  expect(startsAt()).toBe("6px");
});

test("the cluster is said without what every one of its kind shares, named by its whole name, and opens the picker of clusters", async () => {
  const fake = createFake();
  fake.contexts(context("kind-sandbox"));
  fake.reply("spaces_list", [space("kind-sandbox")]);
  const { workbench } = await mounted(fake);
  const cluster = screen.getByRole("button", {
    name: "Switch cluster, kind-sandbox",
  });
  expect(cluster.textContent).toBe("sandbox");
  fireEvent.focus(cluster);
  expect(screen.getByRole("tooltip").textContent).toBe("kind-sandbox");
  fireEvent.click(cluster);
  expect(workbench.quickAccess.session?.value).toBe("ctx ");
});

test("as the row narrows its start gives up one thing at a time, and takes them back as it widens: the namespaces' words, the mode's, Go to with the namespaces, and last the cluster's name", async () => {
  const { wide } = await mounted();
  const said = (width: number) => {
    wide(width);
    return [
      button("Go to") !== null,
      button(/^Switch cluster/)?.textContent,
      button(/^Mode of/)?.querySelector(".truncate")?.textContent,
      button(/^Select namespace/)?.textContent,
    ];
  };
  const MODE = "Production · read-only";
  const stages = [
    [1440, [true, "prod-eu", MODE, "All namespaces"]],
    [900, [true, "prod-eu", MODE, ""]],
    [720, [true, "prod-eu", undefined, ""]],
    [680, [false, "prod-eu", undefined, undefined]],
    [640, [false, "PE", undefined, undefined]],
  ] as const;
  for (const [width, words] of stages) expect(said(width)).toEqual(words);
  for (const [width, words] of [...stages].reverse()) {
    expect(said(width)).toEqual(words);
  }
});

test("a mode that is not one to notice is its icon however wide the row is", async () => {
  const { workbench } = await mounted();
  act(() => {
    workbench.spaces.select("staging");
  });
  const mode = screen.getByRole("button", {
    name: "Mode of staging: Staging · guarded",
  });
  expect(mode.querySelector(".truncate")).toBeNull();
  expect(mode.querySelector("svg")).not.toBeNull();
});

test("with no cluster open the row starts with the side bar's button and Go to alone", async () => {
  const fake = createFake();
  fake.reply("spaces_list", []);
  fake.reply("contexts_watch", () => ({ contexts: [], failures: [] }));
  await mounted(fake);
  expect(
    screen.getAllByRole("button").map(({ ariaLabel }) => ariaLabel),
  ).toEqual(["Show the side bar", "Go to"]);
});

test("what waits stands at the row's end while the side bar is hidden, in words where the row has the room, else as an icon named by them", async () => {
  const { workbench, row, wide } = await mounted();
  const changes = new Changes();
  workbench.waits.register({
    order: 1,
    changes: [changes],
    waits: () => [
      {
        id: "a",
        icon: Bot,
        text: "An agent asks",
        action: { label: "Show", run: () => undefined },
      },
    ],
  });
  act(() => {
    changes.emit();
  });
  const waits = () => screen.getByRole("button", { name: "An agent asks" });
  expect(row.lastElementChild?.contains(waits())).toBe(true);
  expect(waits().textContent).toBe("An agent asks");
  wide(500);
  expect(waits().textContent).toBe("");
  expect(waits().querySelector("[role=img]")?.ariaLabel).toBe("An agent asks");
  wide(1440);
  expect(waits().textContent).toBe("An agent asks");

  act(() => {
    workbench.sideBar.show(true);
  });
  expect(button("An agent asks")).toBeNull();
});

test("the focus that the row's start holds moves to the editor as the side bar shows", async () => {
  const { workbench } = await mounted();
  const release = vi.spyOn(workbench.editors, "releaseFocus");
  const show = screen.getByRole("button", { name: "Show the side bar" });
  const start = show.closest(".relative");
  fireEvent.click(show);
  expect(release).toHaveBeenCalledExactlyOnceWith(start);
});
