import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, extensions } from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import type { Workbench } from "@twigo/workbench";
import { installing, mountKube, spoken, used } from "../../test/fake";
import { settle } from "../../test/workbench";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const CLUSTER_API = used(
  "cluster-api",
  [
    spoken("kwok.x-k8s.io", "Stage", "stages", {
      group: "Cluster API",
      title: "Scenes",
    }),
    spoken("", "Pod", "pods"),
    spoken("cluster.x-k8s.io", "Machine", "machines"),
  ],
  { icon: '<svg xmlns="http://www.w3.org/2000/svg"/>' },
);

const run = (workbench: Workbench) =>
  workbench.commands.execute("workbench.action.extensions", () => undefined);

async function page(fake = createFake()) {
  const workbench = await mountKube(fake);
  await act(() => run(workbench));
  await settle(4);
  const heading = screen.getByRole("heading", { name: "Extensions" });
  const content = heading.closest<HTMLElement>(".dv-content-container");
  if (!content) throw new Error("no page");
  return { fake, workbench, content: within(content), element: content };
}

const rowOf = (element: HTMLElement, name: string) => {
  const row = within(element)
    .getByRole("heading", { name })
    .closest<HTMLElement>("li");
  if (!row) throw new Error(`no row of ${name}`);
  return row;
};

test("a row says what an extension is and links the kinds the cluster serves, as the side bar calls them", async () => {
  const fake = installing([CLUSTER_API]);
  fake.reply("url_open", null);
  fake.reply("extensions_reveal", null);
  const homepage = used("example", [], { homepage: "https://example.com" });
  installing([CLUSTER_API, homepage], fake);
  const { workbench, content, element } = await page(fake);

  const row = rowOf(element, "cluster-api 0.1.0");
  expect(within(row).getByText("What cluster-api says.")).toBeDefined();
  expect(
    within(row)
      .getAllByRole("listitem")
      .map((item) => [
        item.textContent,
        within(item).queryByRole("button") !== null,
      ]),
  ).toEqual([
    ["Scenes", true],
    ["Pods", true],
    ["Machines", false],
  ]);
  expect(
    within(row).queryByRole("button", { name: "Open Website" }),
  ).toBeNull();

  fireEvent.click(
    within(rowOf(element, "example 0.1.0")).getByRole("button", {
      name: "Open Website",
    }),
  );
  expect(fake.requests("url_open")).toEqual(["https://example.com"]);
  fireEvent.click(within(row).getByRole("button", { name: "Reveal Folder" }));
  fireEvent.click(content.getByRole("button", { name: "Open Folder" }));
  expect(fake.requests("extensions_reveal")).toEqual(["cluster-api", null]);

  const open = vi.spyOn(workbench.editors, "open");
  fireEvent.click(within(row).getByRole("button", { name: "Scenes" }));
  expect(open).toHaveBeenCalledWith(
    "twigo://prod-eu/list/kwok.x-k8s.io/v1alpha1/stages",
  );
});

test("a logo is a picture of its SVG, so what a script in it says never runs in the page", async () => {
  const icon =
    '<svg xmlns="http://www.w3.org/2000/svg"><script>steal()</script></svg>';
  const { element } = await page(
    installing([used("acme", [], { icon }), used("plain", [])]),
  );
  const logos = element.querySelectorAll("img");
  expect([...logos].map((logo) => logo.getAttribute("src"))).toEqual([
    `data:image/svg+xml,${encodeURIComponent(icon)}`,
  ]);
  expect(document.querySelector("script")).toBeNull();
});

test("one that is not used says where and why under its folder's name", async () => {
  const { element } = await page(
    installing([
      {
        name: "broken",
        icon: null,
        own: true,
        file: {
          state: "refused",
          at: "line 3",
          message: "unknown field `titel`",
        },
      },
    ]),
  );
  const row = rowOf(element, "broken");
  expect(within(row).getByText("line 3").className).toContain("font-mono");
  expect(row.textContent).toContain("line 3: unknown field `titel`");
  expect(
    within(row).getByRole("button", { name: "Reveal Folder" }),
  ).toBeDefined();
});

test("with none installed the page says where they go and how to write one, and shows one that comes", async () => {
  const fake = createFake();
  fake.reply("url_open", null);
  fake.reply("extensions_reveal", null);
  const { content, element } = await page(fake);
  expect(content.getByText("No extension is installed")).toBeDefined();
  expect(content.getByText("~/.config/twigo/extensions")).toBeDefined();
  fireEvent.click(content.getByRole("button", { name: "Open Folder" }));
  fireEvent.click(content.getByRole("button", { name: "How to write one" }));
  expect(fake.requests("extensions_reveal")).toEqual([null]);
  expect(fake.requests("url_open")).toEqual([
    "https://github.com/twigo/twigo/blob/main/docs/extensions.md",
  ]);

  fake.stream("extensions_watch").push(extensions(CLUSTER_API));
  await settle();
  expect(rowOf(element, "cluster-api 0.1.0")).toBeDefined();
  expect(content.queryByText("No extension is installed")).toBeNull();
});

test("where the folder could not be read the page says so, not that none is installed", async () => {
  const fake = createFake();
  fake.refuse("extensions_watch", "internal.panic");
  const { content } = await page(fake);
  expect(content.getByText(/internal\.panic/)).toBeDefined();
  expect(content.queryByText("No extension is installed")).toBeNull();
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
