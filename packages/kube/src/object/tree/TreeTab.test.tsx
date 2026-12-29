import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, expect, onTestFinished, test, vi } from "vitest";
import type { ObjectRef, OwnedObject, Tree } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { inWorkbench } from "@twigo/workbench/testing";
import { KUBE_KEYS } from "../../contextKeys";
import { TreeStates } from "./states";
import { TreeTab } from "./TreeTab";

afterEach(cleanup);
const screenSize = withScreenSize(800);
Element.prototype.scrollIntoView = () => undefined;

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

async function setup(as: "canvas" | "branches" = "canvas") {
  const workbench = await testWorkbench(createFake());
  workbench.keys.registry.register(KUBE_KEYS);
  const states = new TreeStates();
  const onOpen = vi.fn();
  const InWorkbench = inWorkbench(workbench);
  const tab = (tree: Tree, self = WIDGET) => (
    <InWorkbench>
      <TreeTab
        as={as}
        tree={tree}
        self={self}
        uri="twigo://test/object"
        states={states}
        resources={[]}
        onOpen={onOpen}
      />
    </InWorkbench>
  );
  return { workbench, states, onOpen, tab };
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

test("where nobody says what its kind owns, a view says that, and never that it owns nothing", async () => {
  const { tab } = await setup();
  const owners = [{ target: ref("Fleet", "f"), controller: true }];
  const { container, rerender } = render(tab(treeOf({ unsaid: true })));
  const SAID = "Twigo cannot tell what this Widget owns: no extension says.";
  expect(await screen.findByText(SAID)).toBeTruthy();
  expect(container.textContent).not.toContain("owns nothing");
  rerender(tab(treeOf({ unsaid: true, owners })));
  expect(screen.getByText(SAID)).toBeTruthy();
});

test.each(["canvas", "branches"] as const)(
  "the %s say nothing of an object that has not come",
  async (as) => {
    const { tab } = await setup(as);
    const { container } = render(tab(treeOf({ root: "", listed: false })));
    expect(container.querySelector("[aria-busy]")).not.toBeNull();
    expect(container.textContent).toBe("");
  },
);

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

const rows = () => screen.getAllByRole("treeitem");

const row = (title: string) => screen.getByTitle(title);

test("the branches are the owners, the object and what it owns, each a level in from its owner, with its state in its list's words", async () => {
  const { tab, onOpen } = await setup("branches");
  render(
    tab(
      treeOf({
        owners: [{ target: ref("Fleet", "f", null), controller: true }],
        owned: [
          node("Deployment", "web", ["w"], {
            health: "pending",
            status: "1/2",
          }),
          node("Secret", "key", ["w"]),
          node("Pod", "web-1", ["web"], { health: "failing" }),
        ],
      }),
    ),
  );
  expect(screen.getByRole("tree", { name: "Tree of Widget w" })).toBeTruthy();
  expect(
    rows().map((each) => [each.ariaLevel, said(each), each.dataset.tone]),
  ).toEqual([
    ["1", "f Fleet controller", undefined],
    ["2", "w Widget", undefined],
    ["3", "web Deployment 1/2", "warn"],
    ["4", "web-1 Pod Failing", "error"],
    ["3", "key Secret", undefined],
  ]);
  expect(row("Widget w").getAttribute("aria-current")).toBe("page");

  fireEvent.click(row("Widget w"));
  fireEvent.click(row("Pod web-1"));
  fireEvent.click(row("Fleet f"));
  expect(onOpen.mock.calls).toEqual([
    [ref("Pod", "web-1")],
    [ref("Fleet", "f", null)],
  ]);
});

test("the branches say each object's age where they have room for it", async () => {
  const { tab } = await setup("branches");
  const created = new Date(Date.now() - 3 * 86_400_000).toISOString();
  render(tab(treeOf({ owned: [node("Secret", "key", ["w"], { created })] })));
  expect(said(row("Secret key"))).toBe("key Secret 3d");
  const box = screen.getByRole("tree").parentElement;
  if (!box) throw new Error("no box");
  screenSize.resize(box, 300);
  expect(said(row("Secret key"))).toBe("key Secret");
});

test("the list's keys walk the branches from the open object, fold and open them, and open an object", async () => {
  const { tab, workbench, onOpen } = await setup("branches");
  render(
    tab(
      treeOf({
        owners: [{ target: ref("Fleet", "f", null), controller: true }],
        owned: [
          node("Deployment", "web", ["w"]),
          node("Secret", "key", ["w"]),
          node("ReplicaSet", "web-1", ["web"]),
        ],
      }),
    ),
  );
  const tree = screen.getByRole("tree");
  tree.focus();
  const at = () =>
    document.getElementById(tree.getAttribute("aria-activedescendant") ?? "")
      ?.title;
  const run = (command: string) => {
    act(() => {
      void workbench.commands.execute(command, workbench.keys.lookup(tree));
    });
    return at();
  };
  expect(at()).toBe("Widget w");
  expect(run("list.expand")).toBe("Deployment web");
  expect(run("list.expand")).toBe("ReplicaSet web-1");
  expect(run("list.collapse")).toBe("Deployment web");
  expect(run("list.collapse")).toBe("Deployment web");
  expect(row("Deployment web").ariaExpanded).toBe("false");
  expect(rows()).toHaveLength(4);
  expect(run("list.collapse")).toBe("Widget w");
  run("list.select");
  expect(onOpen).not.toHaveBeenCalled();
  run("list.focusLast");
  run("list.select");
  expect(onOpen.mock.calls).toEqual([[ref("Secret", "key")]]);
  run("list.focusFirst");
  expect(at()).toBe("Fleet f");
  expect(run("list.collapse")).toBe("Fleet f");
  expect(rows()).toHaveLength(4);
});

test("from the branches no key acts on the row of the list around them", async () => {
  const { tab, workbench } = await setup("branches");
  const peek = vi.fn();
  const filter = vi.fn();
  const { container } = render(tab(treeOf()));
  onTestFinished(workbench.lists.register(container, { peek, filter }));
  const around = workbench.keys.scope(container);
  onTestFinished(() => {
    around.dispose();
  });
  around.set("resource.selected", true);
  around.set("listMarked", true);
  const tree = screen.getByRole("tree");
  tree.focus();
  const lookup = workbench.keys.lookup(tree);
  void workbench.commands.execute("list.togglePeek", lookup);
  void workbench.commands.execute("list.find", lookup);
  expect(peek).not.toHaveBeenCalled();
  expect(filter).not.toHaveBeenCalled();
  expect(lookup("resource.selected")).toBe(false);
  expect(lookup("listMarked")).toBe(false);
});

test("a branch's chevron folds it under the cursor and opens nothing, and the fold stays for its object", async () => {
  const { tab, onOpen } = await setup("branches");
  const tree = treeOf({
    owned: [node("ReplicaSet", "web-1", ["w"]), node("Pod", "one", ["web-1"])],
  });
  const { unmount } = render(tab(tree));
  const chevron = row("ReplicaSet web-1").querySelector(
    ".lucide-chevron-right",
  );
  if (!chevron) throw new Error("no chevron");
  fireEvent.click(chevron);
  expect(rows()).toHaveLength(2);
  expect(screen.getByRole("tree").getAttribute("aria-activedescendant")).toBe(
    row("ReplicaSet web-1").id,
  );
  expect(onOpen).not.toHaveBeenCalled();
  unmount();
  render(tab(tree));
  expect(rows()).toHaveLength(2);
});

test("a stack among the branches says how many it holds and their state, and a click or Enter opens it, not an object", async () => {
  const { tab, onOpen, workbench } = await setup("branches");
  render(tab(treeOf({ owned: many(7, "w", { health: "failing" }) })));
  const stack = row("7 config maps");
  expect(said(stack)).toBe("7 config maps Failing");
  expect(stack.dataset.tone).toBe("error");
  expect(stack.ariaExpanded).toBe("false");
  fireEvent.click(stack);
  expect(rows()).toHaveLength(9);
  const tree = screen.getByRole("tree");
  tree.focus();
  act(() => {
    void workbench.commands.execute("list.select", workbench.keys.lookup(tree));
  });
  expect(rows()).toHaveLength(2);
  expect(onOpen).not.toHaveBeenCalled();
});

test("under the branches stands what they cannot show: a refused kind, health unknown and what is still read", async () => {
  const { tab } = await setup("branches");
  const { rerender, container } = render(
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
  expect(container.textContent).toContain("Secret: You may not list secrets.");
  expect(container.textContent).toContain(
    "Health unknown for 1 gadgetGadgets: why",
  );
  rerender(tab(treeOf({ listed: false })));
  expect(screen.getByText("Reading what it owns…")).toBeTruthy();
  rerender(tab(treeOf()));
  expect(
    screen.getByText("Nothing owns it, and it owns nothing."),
  ).toBeTruthy();
});

test.each(["canvas", "branches"] as const)(
  "on the %s a name too long for its place is cut in its middle, keeping the end that tells two apart",
  async (as) => {
    const { tab } = await setup(as);
    const name = "web-frontend-canary-9qsg9-5wvt6";
    render(tab(treeOf({ owned: [node("Deployment", name, ["w"])] })));
    const drawn = await screen.findByTitle(`Deployment ${name}`);
    expect(
      drawn.querySelector("[aria-hidden]:has(> .text-ellipsis)")
        ?.lastElementChild?.textContent,
    ).toBe("5wvt6");
  },
);

test.each(["canvas", "branches"] as const)(
  "on the %s what a cluster-scoped object owns says its namespace, which tells two of one name apart",
  async (as) => {
    const { tab } = await setup(as);
    const owned = [
      node("Deployment", "web", ["w"], { uid: "a-web" }),
      node("Deployment", "web", ["w"], {
        uid: "b-web",
        target: ref("Deployment", "web", "b"),
      }),
    ];
    const words = async () =>
      (await screen.findAllByTitle("Deployment web")).map(said);
    const { rerender } = render(
      tab(treeOf({ owned }), ref("Widget", "w", null)),
    );
    expect(await words()).toEqual(["web Deployment a", "web Deployment b"]);
    rerender(tab(treeOf({ owned: owned.slice(0, 1) })));
    expect(await words()).toEqual(["web Deployment"]);
  },
);
