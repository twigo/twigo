import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { context, space, unlocked } from "@twigo/protocol/testing";
import { Changes } from "../changes";
import { QuickAccessWidget } from "../quickaccess/QuickAccessWidget";
import type { SpaceConnection, SpaceCount } from "../spaces/status";
import { testWorkbench, threeSpaces } from "../fake";
import { inWorkbench } from "../testing";
import { initials } from "./spaceBadge";
import { SpaceRail } from "./SpaceRail";

afterEach(cleanup);

const EKS = (name: string, partition = "aws") =>
  `arn:${partition}:eks:eu-west-1:123456789012:cluster/${name}`;

test.each([
  ["prod-eu", "PE"],
  ["staging", "ST"],
  ["dev+qa", "DQ"],
  ["кластер", "КЛ"],
  ["kind-prod-eu", "PE"],
  ["kind-dev", "DE"],
  ["kwok-staging", "ST"],
  [EKS("prod-eu"), "PE"],
  [EKS("prod_eu", "aws-us-gov"), "PE"],
  [EKS("staging", "aws-cn"), "ST"],
  ["gke_acme-prod_europe-west1-b_prod-eu", "PE"],
  ["gke_acme.example:prod_europe-west1_staging", "ST"],
  ["kind-", "KI"],
  ["kwok-", "KW"],
  [EKS(""), "AA"],
  ["gke_acme_europe-west1_", "GA"],
  ["kind", "KI"],
  ["kind--", "KI"],
  ["kind-_", "KI"],
  ["gke_proj_europe-west1_-", "GP"],
  ["kind-1", "K1"],
  ["kind-a", "KA"],
  ["kwok-x", "KX"],
  [EKS("x"), "AA"],
])("%s is %s", (name, letters) => {
  expect(initials(name)).toBe(letters);
});

test.each([
  ["kind", ["kind-prod-eu", "kind-prod-us", "kind-dev"]],
  ["kwok", ["kwok-prod-eu", "kwok-prod-us", "kwok-dev"]],
  ["EKS", [EKS("prod-eu"), EKS("prod-us"), EKS("dev")]],
  [
    "GKE",
    [
      "gke_acme_europe-west1_prod-eu",
      "gke_acme_europe-west1_prod-us",
      "gke_acme_europe-west1_dev",
    ],
  ],
])(
  "two contexts of one kind of cluster, %s, do not share their letters",
  (_, names) => {
    const letters = names.map(initials);
    expect(new Set(letters).size).toBe(names.length);
  },
);

test("a tile per space, the active one current, a click switches", async () => {
  const workbench = await testWorkbench(threeSpaces());
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  const tile = (name: string) => screen.getByRole("button", { name });
  expect(tile("prod-eu").getAttribute("aria-current")).toBe("true");
  expect(tile("staging").textContent).toBe("ST");
  fireEvent.click(tile("dev"));
  expect(workbench.spaces.active?.id).toBe("dev");
  expect(tile("dev").getAttribute("aria-current")).toBe("true");
  expect(workbench.keys.lookup(null)("context.name")).toBe("dev");
});

test("a tile's dot and tooltip follow its connection, and a tile without one has neither", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const changes = new Changes();
  let staging: SpaceConnection = { tone: "warn", label: "Reconnecting" };
  workbench.spaceStatus.register({
    changes,
    status: (space) => (space === "staging" ? staging : undefined),
  });
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  const tile = (name: string) => screen.getByRole("button", { name });
  const dot = (name: string) => tile(name).querySelector("span.rounded-full");
  expect(dot("prod-eu")).toBeNull();
  expect(dot("staging")?.classList.contains("animate-pulse")).toBe(true);
  fireEvent.focus(tile("staging"));
  expect(screen.getByRole("tooltip").textContent).toBe("staging⌘2Reconnecting");

  staging = { tone: "error", label: "Unauthorized" };
  act(() => {
    changes.emit();
  });
  expect(dot("staging")?.classList.contains("bg-error")).toBe(true);
  expect(dot("staging")?.classList.contains("animate-pulse")).toBe(false);
  expect(screen.getByRole("tooltip").textContent).toBe("staging⌘2Unauthorized");
  fireEvent.blur(tile("staging"));
  fireEvent.focus(tile("prod-eu"));
  expect(screen.getByRole("tooltip").textContent).toBe(
    "prod-euProduction · read-only⌘1",
  );
});

test("a tile counts what fails in its space and is named with it, none at zero, and its tooltip says the count, the namespaces it leaves out, or why there is none", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const changes = new Changes();
  const failing = new Map<string, SpaceCount>([
    [
      "prod-eu",
      {
        count: 2,
        words: "2 pods failing",
        uncounted: "Pods of ledger not counted: you may not list them",
      },
    ],
    ["staging", { count: 0, words: "0 pods failing" }],
    ["dev", { uncounted: "Pods not counted: you may not list them" }],
  ]);
  workbench.spaceStatus.register({
    changes,
    status: (space) => {
      const count = failing.get(space);
      return { tone: "idle", label: "Idle", ...(count && { failing: count }) };
    },
  });
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  const prod = screen.getByRole("button", { name: "prod-eu 2 pods failing" });
  expect(
    within(prod).getByRole("img", { name: "2 pods failing" }).textContent,
  ).toBe("2");
  fireEvent.focus(prod);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "prod-euProduction · read-only⌘1Idle2 pods failingPods of ledger not counted: you may not list them",
  );
  fireEvent.blur(prod);

  const staging = screen.getByRole("button", { name: "staging" });
  expect(within(staging).queryByRole("img", { name: /failing/ })).toBeNull();
  fireEvent.focus(staging);
  expect(screen.getByRole("tooltip").textContent).toBe("staging⌘2Idle");
  fireEvent.blur(staging);

  const dev = screen.getByRole("button", { name: "dev" });
  fireEvent.focus(dev);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "dev⌘3IdlePods not counted: you may not list them",
  );
  fireEvent.blur(dev);

  failing.set("prod-eu", { count: 1_204, words: "1,204 pods failing" });
  act(() => {
    changes.emit();
  });
  expect(
    within(
      screen.getByRole("button", { name: "prod-eu 1,204 pods failing" }),
    ).getByRole("img", { name: "1,204 pods failing" }).textContent,
  ).toBe("1,204");
});

test("a tile's tooltip is bounded by the room Radix leaves beside the rail, keeps its facts on one line and cuts the names of its contexts in the middle", async () => {
  const names = [EKS("prod-eu"), EKS("prod-us")];
  const fake = threeSpaces();
  fake.contexts(...names.map((name) => context(name)));
  fake.reply("spaces_list", [space("both", names)]);
  const workbench = await testWorkbench(fake);
  workbench.spaceStatus.register({
    changes: new Changes(),
    status: () => ({
      tone: "idle",
      label: "Idle",
      failing: { count: 2, words: "2 pods failing" },
    }),
  });
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  fireEvent.focus(screen.getByRole("button", { name: "both 2 pods failing" }));
  const content = screen
    .getByRole("tooltip")
    .closest<HTMLElement>("[data-slot=tooltip-content]");
  expect(content?.classList).toContain(
    "max-w-(--radix-tooltip-content-available-width)",
  );
  expect(content?.classList).not.toContain("max-w-none");
  const line = content?.querySelector(".whitespace-nowrap");
  const [contexts, ...facts] = [...(line?.children ?? [])];
  expect(facts.map((fact) => fact.textContent)).toEqual([
    "⌘1",
    "Idle",
    "2 pods failing",
  ]);
  expect(
    [...(contexts?.firstElementChild?.children ?? [])].map(
      (part) => part.textContent,
    ),
  ).toEqual([
    "arn:aws:eks:eu-west-1",
    ":123456789012:cluster/prod-eu + arn:aws:eks:eu-west-1:123456789012:cluster/",
    "prod-us",
  ]);
  expect(contexts?.textContent).toBe(names.join(" + "));
});

const lockOf = (name: string) =>
  screen.getByRole("button", { name }).querySelector<HTMLElement>("[data-lock]")
    ?.dataset.lock;

test("a tile carries a shut lock while its mode holds writes back, an open one while an unlock lifts that, and none otherwise, with the connection dot beside it", async () => {
  const fake = threeSpaces();
  const workbench = await testWorkbench(fake);
  workbench.spaceStatus.register({
    changes: new Changes(),
    status: () => ({ tone: "ok", label: "Connected" }),
  });
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  expect(lockOf("prod-eu")).toBe("shut");
  expect(lockOf("staging")).toBeUndefined();
  expect(lockOf("dev")).toBeUndefined();
  const tile = screen.getByRole("button", { name: "prod-eu" });
  expect(tile.querySelector("span.rounded-full")).not.toBeNull();

  act(() => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: unlocked(Date.now() + 15 * 60_000),
      }),
    );
  });
  expect(lockOf("prod-eu")).toBe("open");
  expect(tile.querySelector("span.rounded-full")).not.toBeNull();
  fireEvent.focus(tile);
  expect(screen.getByRole("tooltip").textContent).toContain(
    "Production · unlocked",
  );
});

test("a tile of a context nobody marked has no lock and says in its tooltip that it is not marked", async () => {
  const workbench = await testWorkbench(threeSpaces());
  await act(() => workbench.spaces.open("qa"));
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  expect(lockOf("qa")).toBeUndefined();
  fireEvent.focus(screen.getByRole("button", { name: "qa" }));
  expect(screen.getByRole("tooltip").textContent).toContain("Not marked");
});

test("a tile's menu picks the colour of its own space, in a picker that has the focus", async () => {
  const workbench = await testWorkbench(threeSpaces());
  await act(() => workbench.spaces.open("qa"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  render(
    <>
      <SpaceRail />
      <QuickAccessWidget />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  fireEvent.contextMenu(screen.getByRole("button", { name: "qa" }));
  fireEvent.click(screen.getByRole("menuitem", { name: /Set Space Colour/ }));
  await act(() => new Promise((resolve) => setTimeout(resolve)));
  const picker = document.activeElement ?? document.body;
  expect(picker.getAttribute("placeholder")).toBe("Colour of qa");

  fireEvent.change(picker, { target: { value: "purple" } });
  fireEvent.keyDown(picker, { key: "Enter", code: "Enter" });
  await act(() => Promise.resolve());
  expect(workbench.colors.of("qa")).toBe("purple");
  expect(workbench.colors.of("prod-eu")).toBe("red");
});

test("the last button opens the space picker", async () => {
  const workbench = await testWorkbench(threeSpaces());
  render(<SpaceRail />, { wrapper: inWorkbench(workbench) });
  fireEvent.click(screen.getByRole("button", { name: "Open a space" }));
  expect(workbench.quickAccess.session?.value).toBe("ctx ");
});
