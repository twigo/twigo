import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { ObjectRef, OwnedObject, Tree } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { stored, testWorkbench } from "@twigo/workbench/fake";
import { TreeStates } from "./states";
import { TreeTab } from "./TreeTab";

afterEach(cleanup);
withScreenSize(800);

const ref = (
  kind: string,
  name: string,
  namespace: string | null = "a",
): ObjectRef => ({
  group: "example.com",
  version: "v1",
  kind,
  namespace,
  name,
});

const WIDGET = ref("Widget", "w");

/** An object of the tree, its uid its name, owned by those named. */
const node = (
  kind: string,
  name: string,
  owners: string[],
  rest: Partial<OwnedObject> = {},
): OwnedObject => ({
  uid: name,
  target: ref(kind, name),
  owners,
  health: null,
  status: null,
  created: null,
  ...rest,
});

const FORBIDDEN: Tree["unavailable"][number] = {
  group: "",
  kind: "Secret",
  error: {
    code: "server.forbidden",
    kind: "forbidden",
    message: "You may not list secrets.",
  },
};

const treeOf = (rest: Partial<Tree> = {}): Tree => ({
  root: "w",
  owners: [],
  owned: [],
  unavailable: [],
  health_unread: [],
  unsaid: false,
  listed: true,
  ...rest,
});

async function setup(as: "tree" | "list" = "tree") {
  const fake = createFake();
  const workbench = await testWorkbench(fake);
  const states = new TreeStates(workbench.state);
  states.showAs(as);
  const onOpen = vi.fn();
  const tab = (tree: Tree, self = WIDGET) => (
    <TreeTab
      tree={tree}
      self={self}
      uri="twigo://test/object"
      states={states}
      resources={[]}
      onOpen={onOpen}
    />
  );
  return { fake, workbench, states, onOpen, tab };
}

const card = (name: string) =>
  screen.findByRole("button", { name: new RegExp(`^${name}( |$)`) });

/** What a screen reader is told of it. */
const said = (element: Element) => {
  const told = element.cloneNode(true) as Element;
  for (const hidden of told.querySelectorAll("[aria-hidden]")) hidden.remove();
  return told.textContent.replace(/\s+/g, " ").trim();
};

const focused = () => document.activeElement ?? document.body;

const view = () =>
  document.querySelector<HTMLElement>(".react-flow__viewport")?.style.transform;

const cards = () => [...document.querySelectorAll<HTMLElement>("[data-card]")];

test("a card says its object's state in its list's words, and opens it; the open object is marked and is no link", async () => {
  const { tab, onOpen } = await setup();
  render(
    tab(
      treeOf({
        owners: [{ target: ref("Fleet", "f", null), controller: true }],
        owned: [
          node("Deployment", "web", ["w"], {
            health: "pending",
            status: "1/2",
          }),
          node("Gadget", "told", ["w"], { health: "failing" }),
          node("Pod", "well", ["w"], { health: "healthy" }),
          node("Secret", "key", ["w"]),
        ],
      }),
    ),
  );
  const words = async (name: string) => said(await card(name));
  expect(await words("web")).toBe("web Deployment 1/2");
  expect(await words("told")).toBe("told Gadget Failing");
  expect(await words("key")).toBe("key Secret");
  expect(await words("f")).toBe("f Fleet controller");
  expect(cards().map(({ dataset }) => [dataset.card, dataset.tone])).toEqual([
    [expect.stringContaining("Fleet"), undefined],
    ["w", undefined],
    ["web", "warn"],
    ["told", "error"],
    ["well", undefined],
    ["key", undefined],
  ]);
  expect(screen.queryByRole("button", { name: /^w / })).toBeNull();
  const root = document.querySelector("[aria-current=page]");
  expect(root && said(root)).toBe("w Widget");

  fireEvent.click(await card("web"));
  fireEvent.click(await card("f"));
  expect(onOpen.mock.calls).toEqual([
    [ref("Deployment", "web")],
    [ref("Fleet", "f", null)],
  ]);
});

test("the canvas is one tab stop, which the arrows move to the owner, the first child and the one above and below", async () => {
  const { tab } = await setup();
  render(
    tab(
      treeOf({
        owners: [{ target: ref("Fleet", "f"), controller: false }],
        owned: [
          node("Deployment", "web", ["w"]),
          node("Secret", "key", ["w"]),
          node("ReplicaSet", "web-1", ["web"]),
        ],
      }),
    ),
  );
  await card("web-1");
  const stops = () =>
    cards().filter((element) => element.getAttribute("tabindex") === "0");
  expect(stops().map((element) => element.title)).toEqual(["Widget w"]);
  stops()[0]?.focus();
  const press = (key: string) => {
    fireEvent.keyDown(focused(), { key });
    return focused().getAttribute("title");
  };
  expect(press("ArrowRight")).toBe("Deployment web");
  expect(press("ArrowDown")).toBe("Secret key");
  expect(press("ArrowUp")).toBe("Deployment web");
  expect(press("ArrowRight")).toBe("ReplicaSet web-1");
  expect(press("ArrowRight")).toBe("ReplicaSet web-1");
  expect(press("ArrowLeft")).toBe("Deployment web");
  expect(press("ArrowLeft")).toBe("Widget w");
  expect(press("ArrowLeft")).toBe("Fleet f");
  expect(press("ArrowRight")).toBe("Widget w");
  expect(stops().map((element) => element.title)).toEqual(["Widget w"]);
  // Enter is the button's own, which the canvas leaves alone.
  expect(fireEvent.keyDown(focused(), { key: "Enter" })).toBe(true);
});

test("a card that goes with the focus leaves it to the open object's, and one that goes without it takes none", async () => {
  const { tab } = await setup();
  const web = node("Deployment", "web", ["w"]);
  const pod = node("Pod", "web-1", ["web"]);
  const { rerender } = render(tab(treeOf({ owned: [web, pod] })));
  (await card("web-1")).focus();
  rerender(tab(treeOf({ owned: [web] })));
  expect(focused().getAttribute("title")).toBe("Widget w");

  (await card("web")).focus();
  const zoom = screen.getByRole("button", { name: "Zoom in" });
  zoom.focus();
  rerender(tab(treeOf()));
  expect(focused()).toBe(zoom);
});

test("a card that goes takes no focus from a card of another tree", async () => {
  const { tab } = await setup();
  const { tab: other } = await setup();
  const both = (tree: Tree) => (
    <>
      {tab(tree)}
      <section aria-label="Other">{other(treeOf())}</section>
    </>
  );
  const { rerender } = render(
    both(treeOf({ owned: [node("Pod", "one", ["w"])] })),
  );
  const theirs = await within(
    screen.getByRole("region", { name: "Other" }),
  ).findByTitle("Widget w");
  (await card("one")).focus();
  theirs.focus();
  rerender(both(treeOf()));
  expect(focused()).toBe(theirs);
});

test("two trees on the page draw the dots each of its own view", async () => {
  const { tab } = await setup();
  render(
    <>
      {tab(treeOf())}
      {tab(treeOf())}
    </>,
  );
  await waitFor(() => {
    expect(document.querySelectorAll("pattern")).toHaveLength(2);
  });
  const [one, two] = [...document.querySelectorAll("pattern")];
  expect(one?.id).not.toBe(two?.id);
});

test("a card out of view comes into it with the focus, but not as the window gets the focus back", async () => {
  const { tab, states } = await setup();
  states.look("twigo://test/object", "w", { x: -5000, y: 0, zoom: 1 });
  render(tab(treeOf({ owned: [node("Pod", "one", ["w"])] })));
  const pod = await card("one");
  const zoom = screen.getByRole("button", { name: "Zoom in" });
  const away = view();
  zoom.focus();
  pod.focus();
  expect(view()).not.toBe(away);

  fireEvent.click(zoom);
  const theirs = view();
  fireEvent.blur(pod);
  fireEvent.focus(pod);
  expect(view()).toBe(theirs);
});

const many = (count: number, owner: string, rest: Partial<OwnedObject> = {}) =>
  Array.from({ length: count }, (_, at) =>
    node("ConfigMap", `config-${at}`, [owner], rest),
  );

test("what the person folds or opens stays for its object", async () => {
  const { tab } = await setup();
  const tree = treeOf({
    owned: [node("ReplicaSet", "web-1", ["w"]), node("Pod", "one", ["web-1"])],
  });
  const { unmount } = render(tab(tree));
  await card("web-1");
  expect(cards()).toHaveLength(3);
  fireEvent.click(screen.getByRole("button", { name: "Fold what web-1 owns" }));
  expect(cards()).toHaveLength(2);
  unmount();
  const again = render(tab(tree));
  await card("web-1");
  expect(cards()).toHaveLength(2);
  const fold = screen.getByRole("button", { expanded: false });
  expect(fold.textContent).toBe("+1 owned by web-1");

  (await card("web-1")).focus();
  fireEvent.keyDown(focused(), { key: "ArrowRight" });
  expect(cards()).toHaveLength(3);
  fireEvent.keyDown(focused(), { key: " " });
  expect(cards()).toHaveLength(2);

  const other = [
    node("ReplicaSet", "web-1", ["x"]),
    node("Pod", "one", ["web-1"]),
  ];
  again.rerender(tab(treeOf({ root: "x", owned: other })));
  await card("web-1");
  expect(cards()).toHaveLength(3);
});

test("a stack says how many it holds and what state they are in, and a click or a key opens it, not an object", async () => {
  const { tab, onOpen } = await setup();
  const { rerender } = render(tab(treeOf({ owned: many(1200, "w") })));
  const stack = await screen.findByTitle("1,200 config maps");
  expect(said(stack)).toBe("1,200 config maps ConfigMap");
  expect(cards()).toHaveLength(2);

  const seven = treeOf({ owned: many(7, "w", { health: "failing" }) });
  rerender(tab(seven));
  const failing = screen.getByTitle("7 config maps");
  expect(said(failing)).toBe("7 config maps ConfigMap Failing");
  expect(failing.dataset.tone).toBe("error");
  expect(failing.getAttribute("aria-expanded")).toBe("false");

  fireEvent.click(failing);
  expect(cards()).toHaveLength(9);
  expect(failing.getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(
    screen.getByRole("button", { name: "Fold the 7 config maps" }),
  );
  expect(cards()).toHaveLength(2);

  failing.focus();
  fireEvent.keyDown(focused(), { key: "ArrowRight" });
  expect(cards()).toHaveLength(9);
  fireEvent.keyDown(focused(), { key: "ArrowRight" });
  expect(focused().getAttribute("title")).toBe("ConfigMap config-0");
  fireEvent.keyDown(focused(), { key: "ArrowLeft" });
  expect(focused()).toBe(failing);
  expect(onOpen).not.toHaveBeenCalled();
});

test("the canvas says what it cannot show: that nothing is there, what is still read, a refused kind and health unknown", async () => {
  const { tab } = await setup();
  const { rerender, container } = render(tab(treeOf()));
  await screen.findByText("Nothing owns it, and it owns nothing.");

  rerender(tab(treeOf({ listed: false })));
  expect(screen.getByText("Reading what it owns…")).toBeTruthy();
  expect(container.textContent).not.toContain("owns nothing");

  rerender(
    tab(
      treeOf({
        unavailable: [FORBIDDEN],
        health_unread: [
          {
            group: "example.com",
            kind: "Gadget",
            unread: {
              rows: 2,
              extension: "Gadgets",
              message: "no such key: Phase",
            },
          },
        ],
      }),
    ),
  );
  expect(container.textContent).toContain("Secret: You may not list secrets.");
  expect(container.textContent).toContain(
    "Health unknown for 2 gadgetsGadgets: no such key: Phase",
  );
  expect(container.textContent).not.toContain("owns nothing");
});

test("one button switches between the tree and the rows, and the choice is kept for every object", async () => {
  const { tab, fake, workbench } = await setup();
  const tree = treeOf({ owned: [node("Deployment", "web", ["w"])] });
  render(tab(tree));
  fireEvent.click(await screen.findByRole("button", { name: "Show as list" }));
  expect(screen.getByRole("rowgroup", { name: "Owns" })).toBeTruthy();
  await workbench.state.settled();
  expect(stored(fake).app["tree/view"]).toContain('"list"');
  cleanup();

  render(tab(tree, ref("Widget", "other")));
  fireEvent.click(screen.getByRole("button", { name: "Show as tree" }));
  expect(await card("web")).toBeTruthy();
});

test("the button that switches keeps the focus it was pressed with, and takes none it had not", async () => {
  const { tab } = await setup();
  render(tab(treeOf()));
  const button = (as: string) =>
    screen.findByRole("button", { name: `Show as ${as}` });
  (await button("list")).focus();
  fireEvent.click(await button("list"));
  expect(focused()).toBe(await button("tree"));
  fireEvent.click(await button("tree"));
  expect(focused()).toBe(await button("list"));

  (await button("list")).blur();
  fireEvent.click(await button("list"));
  await button("tree");
  expect(focused()).toBe(document.body);
});

test("where nobody says what its kind owns, both views say that, and never that it owns nothing", async () => {
  const { tab, states } = await setup();
  const owners = [{ target: ref("Fleet", "f"), controller: true }];
  const { container, rerender } = render(tab(treeOf({ unsaid: true })));
  const SAID = "Twigo cannot tell what this Widget owns: no extension says.";
  expect(await screen.findByText(SAID)).toBeTruthy();
  expect(container.textContent).not.toContain("owns nothing");
  rerender(tab(treeOf({ unsaid: true, owners })));
  expect(screen.getByText(SAID)).toBeTruthy();

  act(() => {
    states.showAs("list");
  });
  expect(within(owns()).getByText(SAID)).toBeTruthy();
  expect(within(owns()).queryByText("None")).toBeNull();
});

test("neither view says anything of an object that has not come", async () => {
  const { tab, states } = await setup("list");
  const { container } = render(tab(treeOf({ root: "", listed: false })));
  const coming = () => container.querySelector("[aria-busy]");
  expect(coming()).not.toBeNull();
  expect(container.textContent).toBe("");
  act(() => {
    states.showAs("tree");
  });
  expect(coming()).not.toBeNull();
  expect(container.textContent).toBe("");
});

test("the view follows the cards while they are first read, then is left where it is, and stays the person's once they moved it", async () => {
  const { tab, states } = await setup();
  const owned = [node("Deployment", "web", ["w"])];
  // An owner appears, which would open the view elsewhere.
  const adopted = treeOf({
    owners: [{ target: ref("Fleet", "f"), controller: true }],
    owned,
  });

  const first = render(tab(treeOf({ listed: false })));
  await screen.findByRole("button", { name: "Zoom in" });
  const alone = view();
  first.rerender(tab(treeOf({ owned })));
  await waitFor(() => {
    expect(view()).not.toBe(alone);
  });
  const read = view();
  first.rerender(tab(adopted));
  await card("f");
  expect(view()).toBe(read);
  cleanup();

  const again = render(tab(treeOf({ listed: false })));
  fireEvent.click(await screen.findByRole("button", { name: "Zoom in" }));
  const zoomed = view();
  again.rerender(tab(adopted));
  await card("f");
  expect(view()).toBe(zoomed);
  // React Flow says where a move ended a moment after it.
  await waitFor(() => {
    expect(states.view("twigo://test/object", "w")).toBeDefined();
  });
  cleanup();

  render(tab(adopted));
  await card("f");
  expect(view()).toBe(zoomed);
});

const owns = () => screen.getByRole("rowgroup", { name: "Owns" });

const rows = (list: HTMLElement) =>
  [...list.querySelectorAll("tr")]
    .filter((row) => row.cells.length > 1)
    .map((row) => [...row.cells].map(said).join(" ").trim());

test("the rows are the owners, then all it owns by kind, each with its state", async () => {
  const { tab, onOpen } = await setup("list");
  render(
    tab(
      treeOf({
        owners: [{ target: ref("Fleet", "f", null), controller: true }],
        owned: [
          node("Secret", "key", ["w"]),
          node("Deployment", "web", ["w"]),
          node("Pod", "web-1-b", ["web"], {
            health: "failing",
            status: "Error",
          }),
          node("Pod", "web-1-a", ["web"], { health: "healthy" }),
        ],
      }),
    ),
  );
  expect(rows(screen.getByRole("rowgroup", { name: "Owners" }))).toEqual([
    "Fleet f controller",
  ]);
  expect(rows(owns())).toEqual([
    "Deployment web",
    "Pod web-1-a Healthy",
    "Pod web-1-b Error",
    "Secret key",
  ]);
  fireEvent.click(within(owns()).getByRole("button", { name: "web-1-b" }));
  expect(onOpen).toHaveBeenCalledWith(ref("Pod", "web-1-b"));
});

test("in the rows, what was read stands beside each kind that was not, with why, and whose health is unknown", async () => {
  const { tab } = await setup("list");
  render(
    tab(
      treeOf({
        owned: [node("Deployment", "web", ["w"])],
        unavailable: [FORBIDDEN],
        health_unread: [
          {
            group: "example.com",
            kind: "Gadget",
            unread: { rows: 1, extension: "Gadgets", message: "why" },
          },
        ],
      }),
    ),
  );
  expect(rows(owns())).toEqual([
    "Deployment web",
    expect.stringMatching(/^Secret You may not list secrets\./),
  ]);
  expect(owns().textContent).toContain("Health unknown for 1 gadgetGadgets");
  expect(within(owns()).queryByText("None")).toBeNull();
});

test("a name too long for its card or its row is cut in its middle, keeping the end that tells two apart", async () => {
  const { tab, states } = await setup();
  const name = "web-frontend-canary-9qsg9-5wvt6";
  render(tab(treeOf({ owned: [node("Deployment", name, ["w"])] })));
  const drawn = (where: Element) =>
    where.querySelector("[aria-hidden]:not(svg)")?.lastElementChild
      ?.textContent;
  expect(drawn(await card(name))).toBe("5wvt6");

  act(() => {
    states.showAs("list");
  });
  expect(drawn(within(owns()).getByRole("button", { name }))).toBe("5wvt6");
});

test("what a cluster-scoped object owns says its namespace, which tells two of one name apart", async () => {
  const { tab } = await setup("list");
  const owned = [
    node("Deployment", "web", ["w"], { uid: "a-web" }),
    node("Deployment", "web", ["w"], {
      uid: "b-web",
      target: ref("Deployment", "web", "b"),
    }),
  ];
  const { rerender } = render(tab(treeOf({ owned }), ref("Widget", "w", null)));
  expect(rows(owns())).toEqual(["Deployment web a", "Deployment web b"]);
  rerender(tab(treeOf({ owned: owned.slice(0, 1) })));
  expect(rows(owns())).toEqual(["Deployment web"]);
});

test("the rows own none only once each kind it may own was read", async () => {
  const { tab } = await setup("list");
  const { rerender } = render(tab(treeOf({ listed: false })));
  expect(owns().querySelector("[aria-busy]")).not.toBeNull();
  expect(within(owns()).queryByText("None")).toBeNull();
  rerender(tab(treeOf()));
  expect(owns().querySelector("[aria-busy]")).toBeNull();
  expect(within(owns()).getByText("None")).toBeTruthy();
});
