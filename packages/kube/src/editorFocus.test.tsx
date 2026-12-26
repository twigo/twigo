import {
  act,
  cleanup,
  fireEvent,
  render,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  context,
  createFake,
  userFileText,
  type FakeBackend,
} from "@twigo/protocol/testing";
import {
  PAGES,
  useWorkbench,
  WorkbenchView,
  type Workbench,
} from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { click, tabOf } from "@twigo/workbench/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../test/cluster";
import { serving as servingObjects } from "../test/edits";
import { forward, forwarding, SERVICES } from "../test/forward";
import { releaseList, releasing } from "../test/helm";
import { debugging } from "../test/debug";
import { shelling } from "../test/exec";
import { terminals, withTerminalLayout } from "../test/terminal";
import { TextStandIn, type StandInProps } from "../test/textStandIn";
import { settle } from "../test/workbench";
import {
  debugUri,
  diffUri,
  draftUri,
  execUri,
  forwardsUri,
  forwardUri,
  helmUri,
  homeUri,
  logsUri,
  manifestUri,
  objectUri,
  terminalUri,
} from "./uri";
import { registerKube } from "./register";

vi.mock("./edit/YamlEditor", () => ({
  default: ({ uri, buffers, focus }: Omit<StandInProps, "label">) => (
    <TextStandIn uri={uri} buffers={buffers} focus={focus} label="YAML" />
  ),
}));

vi.mock("../../workbench/src/userfiles/JsonEditor", () => ({
  default: function JsonStandIn({ file }: { file: string }) {
    const { buffers, editors } = useWorkbench();
    return (
      <TextStandIn
        uri={`twigo:///${file}`}
        buffers={buffers}
        focus={editors.focus}
        label="JSON"
      />
    );
  },
}));

vi.mock("./edit/DiffView", () => ({ default: () => <pre /> }));

withScreenSize(1400);
withTerminalLayout();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const PODS = { group: "", version: "v1", resource: "pods" };
const DEPLOYMENTS = { group: "apps", version: "v1", resource: "deployments" };
const POD = "payments-api-7f9c8d6b5-h8lbx";
const DEBUGGED = { space: "prod-eu", namespace: "payments", pod: POD };

type Keys = Readonly<Record<string, boolean | number | string>>;

interface Fixture {
  /** The editor's kind or page, where the fixture is not the editor's only one. */
  readonly kind?: string;
  readonly script?: (fake: FakeBackend) => void;
  readonly open: (workbench: Workbench, fake: FakeBackend) => Promise<string>;
  /** The keys of the editor's scope that hold where the focus lands as the editor opens and its tab is pressed. */
  readonly focused?: (uri: string) => Keys;
  /** A part of the editor that no control of its own holds, and the keys that hold after a press on it. */
  readonly press?: {
    readonly on: (content: HTMLElement) => Promise<Element> | Element;
    readonly keys: (uri: string) => Keys;
  };
}

async function opening(
  workbench: Workbench,
  uri: string,
  side = false,
): Promise<string> {
  act(() => {
    workbench.editors.open(uri, { side });
  });
  await settle(20);
  return uri;
}

function fileOnDisk(fake: FakeBackend): void {
  fake.reply("user_file_watch", userFileText("[]"));
}

const FIXTURES: Readonly<Record<string, Fixture>> = {
  home: {
    script: serving,
    open: (workbench) => opening(workbench, homeUri({ space: "prod-eu" })),
  },
  list: {
    script: serving,
    open: (workbench) => opening(workbench, "twigo://prod-eu/list/v1/pods"),
    focused: (uri) => ({ "list.uri": uri, listFocus: true }),
    press: {
      on: (content) => inDetails(content),
      keys: () => ({ detailsOpen: true, pageFocus: true }),
    },
  },
  "helm-list": {
    open: async (workbench, fake) => {
      const uri = await opening(workbench, "twigo://prod-eu/helm-list");
      act(() => {
        fake.stream("helm_list_subscribe").push(releaseList());
      });
      await settle(8);
      return uri;
    },
    focused: (uri) => ({ "list.uri": uri, listFocus: true }),
    press: {
      on: (content) => inDetails(content),
      keys: () => ({ detailsOpen: true, pageFocus: true }),
    },
  },
  helm: {
    script: (fake) => {
      releasing(fake);
    },
    open: (workbench) =>
      opening(
        workbench,
        helmUri({ space: "prod-eu", namespace: "payments", name: "alpha" }),
      ),
    focused: (uri) => ({ "helm.page": uri }),
    press: {
      on: (content) => within(content).getAllByText("alpha")[0] as Element,
      keys: (uri) => ({ "helm.page": uri }),
    },
  },
  object: {
    script: serving,
    open: (workbench) =>
      opening(
        workbench,
        objectUri({
          space: "prod-eu",
          gvr: DEPLOYMENTS,
          namespace: "payments",
          name: "payments-api",
        }),
      ),
    focused: (uri) => ({ "object.uri": uri, pageFocus: true }),
    press: {
      on: (content) =>
        within(content).getAllByText("payments-api")[0] as Element,
      keys: (uri) => ({ "object.uri": uri, pageFocus: true }),
    },
  },
  draft: {
    script: (fake) => {
      fake.reply("draft_open", {
        space: "prod-eu",
        opened: {
          target: {
            gvr: { group: "", version: "v1", resource: "configmaps" },
            namespaced: true,
            namespace: "default",
            name: "settings",
          },
          base: {},
          lock: "7",
        },
        edited: {},
        label: "Claude Code",
      });
      fake.refuse("apply_preview", "server.invalid", "invalid");
      fake.reply("mcp_clients", []);
      fake.reply("schema_get", "{}");
    },
    open: (workbench) =>
      opening(
        workbench,
        draftUri({
          space: "prod-eu",
          id: "0123456789abcdef0123456789abcdef",
        }),
      ),
  },
  diff: {
    script: (fake) => {
      servingObjects(fake, { "payments-api": "{}", "payments-web": "{}" });
    },
    open: (workbench) =>
      opening(
        workbench,
        diffUri({
          kind: "objects",
          space: "prod-eu",
          left: objectUri({
            space: "prod-eu",
            gvr: PODS,
            namespace: "payments",
            name: "payments-api",
          }),
          right: objectUri({
            space: "prod-eu",
            gvr: PODS,
            namespace: "payments",
            name: "payments-web",
          }),
        }),
      ),
    press: {
      on: (content) =>
        within(content).getByText(/^Both as they are on the server/),
      keys: () => ({}),
    },
  },
  manifest: {
    open: (workbench) =>
      opening(workbench, manifestUri({ space: "prod-eu", n: 1 })),
  },
  forwards: {
    script: (fake) => {
      forwarding(fake, [forward()]);
    },
    open: (workbench) => opening(workbench, forwardsUri({ space: "prod-eu" })),
    focused: () => ({ listFocus: true, forwardsFocus: true }),
  },
  forward: {
    script: (fake) => {
      forwarding(fake, [
        forward({
          target: {
            space: "prod-eu",
            gvr: SERVICES,
            namespace: "auth",
            name: "auth-api",
          },
        }),
      ]);
    },
    open: (workbench) =>
      opening(workbench, forwardUri({ space: "prod-eu", id: 1 })),
    focused: () => ({ "forward.id": 1 }),
    press: {
      on: (content) => within(content).getByText("State"),
      keys: () => ({ "forward.id": 1 }),
    },
  },
  logs: {
    open: (workbench) =>
      opening(
        workbench,
        logsUri({
          space: "prod-eu",
          gvr: PODS,
          namespace: "payments",
          name: POD,
        }),
      ),
    focused: () => ({ logsFocus: true, "logs.lines": true }),
    press: {
      on: (content) =>
        content.querySelector("button")?.parentElement as Element,
      keys: () => ({ logsFocus: true }),
    },
  },
  exec: {
    script: (fake) => {
      shelling(fake, { containers: ["api"] });
    },
    open: async (workbench) => {
      const run = workbench.commands.execute(
        "k8s.shell.open",
        workbench.keys.lookup(null),
        { space: "prod-eu", gvr: PODS, namespace: "payments", name: POD },
      );
      await settle(10);
      await run;
      return workbench.editors.activeIn("panel") ?? "";
    },
    focused: () => ({ "exec.ended": false }),
    press: {
      on: (content) => shellContainer(content),
      keys: () => ({ "exec.ended": false }),
    },
  },
  "exec, restored": {
    kind: "exec",
    open: (workbench) =>
      opening(
        workbench,
        execUri({
          space: "prod-eu",
          namespace: "payments",
          pod: POD,
          container: "api",
        }),
      ),
    focused: () => ({ "exec.ended": true }),
    press: {
      on: (content) =>
        within(content).getByText(
          "A shell cannot be resumed; Start opens a new one.",
        ),
      keys: () => ({ "exec.ended": true }),
    },
  },
  debug: {
    script: (fake) => {
      debugging(fake);
    },
    open: (workbench) => opening(workbench, debugUri(DEBUGGED)),
    focused: () => ({ "debug.ended": true }),
    press: {
      on: (content) =>
        within(content).getByText(
          "Any image with a shell. The cluster pulls it.",
        ),
      keys: () => ({ "debug.ended": true }),
    },
  },
  "debug, on a pod that takes none": {
    kind: "debug",
    script: (fake) => {
      fake.refuse("debug_containers", "debug.unsupported-pod", "Static");
    },
    open: (workbench) => opening(workbench, debugUri(DEBUGGED)),
    focused: () => ({ "debug.ended": true }),
    press: {
      on: (content) => within(content).getByText("Static"),
      keys: () => ({ "debug.ended": true }),
    },
  },
  "debug, started": {
    kind: "debug",
    script: (fake) => {
      debugging(fake);
    },
    open: async (workbench) => {
      const uri = await opening(workbench, debugUri(DEBUGGED));
      click(within(contentOf(uri)).getByRole("button", { name: "Start" }));
      await settle(10);
      return uri;
    },
    focused: () => ({ "debug.ended": false }),
    press: {
      on: (content) => shellContainer(content),
      keys: () => ({ "debug.ended": false }),
    },
  },
  terminal: {
    script: (fake) => {
      terminals(fake);
    },
    open: async (workbench) => {
      const run = workbench.commands.execute(
        "k8s.terminal.new",
        workbench.keys.lookup(null),
      );
      await settle(10);
      await run;
      return workbench.editors.activeIn("panel") ?? "";
    },
    focused: () => ({ terminalFocus: true }),
    press: {
      on: (content) => shellContainer(content),
      keys: () => ({ terminalFocus: true }),
    },
  },
  "terminal, restored": {
    kind: "terminal",
    script: (fake) => {
      terminals(fake);
    },
    open: (workbench) =>
      opening(workbench, terminalUri({ space: "prod-eu", n: 1 })),
    focused: () => ({ terminalFocus: true, "terminal.restartable": true }),
    press: {
      on: (content) =>
        within(content).getByText(
          "A terminal cannot be resumed; Restart opens a new one.",
        ),
      keys: () => ({ terminalFocus: true, "terminal.restartable": true }),
    },
  },
  agents: {
    open: (workbench) => opening(workbench, "twigo:///agents"),
    press: {
      on: (content) => within(content).getByText("No agent is connected"),
      keys: () => ({}),
    },
  },
  settings: {
    script: fileOnDisk,
    open: (workbench) => opening(workbench, "twigo:///settings"),
    focused: () => ({ "userFile.name": "settings" }),
    press: {
      on: (content) => within(content).getByText(/^Twigo reads the settings/),
      keys: () => ({ "userFile.name": "settings" }),
    },
  },
  keybindings: {
    script: fileOnDisk,
    open: (workbench) => opening(workbench, "twigo:///keybindings"),
    focused: () => ({ "userFile.name": "keybindings" }),
    press: {
      on: (content) => within(content).getByText(/^Twigo reads the rules/),
      keys: () => ({ "userFile.name": "keybindings" }),
    },
  },
  extensions: {
    open: (workbench) => opening(workbench, "twigo:///extensions"),
    press: {
      on: (content) =>
        within(content).getByRole("heading", { name: "Extensions" }),
      keys: () => ({}),
    },
  },
};

async function mounted(fake: FakeBackend) {
  fake.contexts(context("prod-eu"));
  const workbench = await testWorkbench(fake);
  const kinds: string[] = [];
  const register = workbench.editors.register.bind(workbench.editors);
  vi.spyOn(workbench.editors, "register").mockImplementation((provider) => {
    kinds.push(provider.kind);
    return register(provider);
  });
  registerKube(workbench);
  await act(() => workbench.spaces.open("prod-eu"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  render(<WorkbenchView workbench={workbench} />);
  await settle();
  return { workbench, kinds };
}

function contentOf(uri: string): HTMLElement {
  const content = tabOf(uri)
    .closest(".dv-groupview")
    ?.querySelector<HTMLElement>(".dv-content-container");
  if (!content) throw new Error(`no content for ${uri}`);
  return content;
}

function inRoot(uri: string): boolean {
  const content = contentOf(uri);
  const focused = document.activeElement;
  return focused !== content && content.contains(focused);
}

async function inDetails(content: HTMLElement): Promise<Element> {
  const [, row] = within(content).getAllByRole("row");
  if (!row) throw new Error("no row to open");
  fireEvent.click(row);
  await settle(4);
  const close = within(content).getByRole("button", { name: "Close details" });
  return close.parentElement as Element;
}

function shellContainer(content: HTMLElement): Element {
  const host = content.querySelector(".xterm")?.parentElement;
  if (!host?.parentElement) throw new Error("no terminal");
  return host.parentElement;
}

function holds(workbench: Workbench, keys: Keys): void {
  const lookup = workbench.keys.lookup(document.activeElement);
  const found = Object.fromEntries(
    Object.keys(keys).map((key) => [key, lookup(key)]),
  );
  expect(found, focusedNow()).toEqual(keys);
}

test("every editor that kube and the workbench register has a fixture here", async () => {
  const { workbench, kinds } = await mounted(createFake());
  const pages = PAGES.filter((page) =>
    workbench.editors.resolve(`twigo:///${page}`),
  );
  const covered = Object.entries(FIXTURES).map(
    ([name, fixture]) => fixture.kind ?? name,
  );
  expect([...new Set(covered)].sort()).toEqual(
    [...new Set([...kinds, ...pages])].sort(),
  );
});

test.each(Object.entries(FIXTURES))(
  "the %s editor puts the focus inside its root when its tab opens and when it is clicked, and a press on it keeps the keys of its scope",
  async (_name, fixture) => {
    const fake = createFake();
    fixture.script?.(fake);
    const { workbench } = await mounted(fake);
    const uri = await fixture.open(workbench, fake);
    expect(uri).not.toBe("");
    expect(inRoot(uri), `opened: ${focusedNow()}`).toBe(true);
    if (fixture.focused) holds(workbench, fixture.focused(uri));

    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
    act(() => {
      workbench.editors.activate(uri);
    });
    await settle(4);
    expect(inRoot(uri), `activated: ${focusedNow()}`).toBe(true);
    if (fixture.focused) holds(workbench, fixture.focused(uri));

    if (fixture.press) {
      const pressed = await fixture.press.on(contentOf(uri));
      click(pressed);
      await settle(2);
      expect(inRoot(uri), `pressed: ${focusedNow()}`).toBe(true);
      holds(workbench, fixture.press.keys(uri));
    }
  },
);

function focusedNow(): string {
  const focused = document.activeElement;
  return `${focused?.tagName ?? "nothing"} ${focused?.className ?? ""}`;
}

const FORWARD = forward({
  id: 5,
  target: {
    space: "prod-eu",
    gvr: SERVICES,
    namespace: "auth",
    name: "auth-api",
  },
});

test.each([
  ["stays where it was", "forward 5", () => undefined],
  [
    "went to a field",
    "the field",
    () => {
      const field = document.body.appendChild(document.createElement("input"));
      field.focus();
    },
  ],
  [
    "went to another forward",
    "forward 1",
    async (workbench: Workbench) => {
      await opening(workbench, forwardUri({ space: "prod-eu", id: 1 }), true);
    },
  ],
])(
  "a forward's tab opened before the core knows the forward takes the focus when its root is drawn only if the focus %s: %s has it",
  async (_where, holder, go) => {
    const fake = createFake();
    const forwards = forwarding(fake, [
      forward({ id: 1, target: { ...FORWARD.target, name: "auth-web" } }),
    ]);
    const { workbench } = await mounted(fake);
    await opening(workbench, forwardUri({ space: "prod-eu", id: 5 }));
    await go(workbench);
    forwards.told(FORWARD);
    await settle(4);
    const id = workbench.keys.lookup(document.activeElement)("forward.id");
    expect(
      document.activeElement instanceof HTMLInputElement
        ? "the field"
        : `forward ${String(id)}`,
      focusedNow(),
    ).toBe(holder);
    document.body.querySelector(":scope > input")?.remove();
  },
);

test("an editor that closes and opens again in one act ends with the focus in the new one", async () => {
  const fake = createFake();
  forwarding(fake, [forward({ id: 5, target: FORWARD.target })]);
  const { workbench } = await mounted(fake);
  const uri = await opening(workbench, forwardUri({ space: "prod-eu", id: 5 }));
  expect(inRoot(uri)).toBe(true);
  act(() => {
    workbench.editors.close(uri);
    workbench.editors.open(uri);
  });
  await settle(4);
  expect(inRoot(uri), focusedNow()).toBe(true);
  expect(contentOf(uri).contains(document.activeElement)).toBe(true);
});

test.each([
  ["Overview", "Overview", "tabpanel"],
  ["YAML", "YAML", "textbox"],
  ["Events", "Events", "tabpanel"],
])(
  "an object on its %s view takes the focus in its %s",
  async (name, _label, role) => {
    const fake = createFake();
    servingObjects(fake, { "payments-api": "{}" });
    const { workbench } = await mounted(fake);
    const uri = objectUri({
      space: "prod-eu",
      gvr: DEPLOYMENTS,
      namespace: "payments",
      name: "payments-api",
    });
    await opening(workbench, uri);
    const view = (tab: string) => {
      fireEvent.click(within(contentOf(uri)).getByRole("tab", { name: tab }));
    };
    if (name === "Overview") {
      view("YAML");
      await settle(4);
    }
    view(name);
    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
    act(() => {
      workbench.editors.activate(uri);
    });
    await settle(4);
    const focused = document.activeElement;
    expect(
      focused?.getAttribute("role") ?? focused?.tagName.toLowerCase(),
    ).toBe(role === "textbox" ? "textarea" : role);
    expect(focused?.getAttribute("aria-label") ?? "").toBe(
      role === "textbox" ? "YAML" : name,
    );
  },
);

test.each([
  [
    "exec",
    "Start",
    false,
    (fake: FakeBackend) => {
      shelling(fake, { containers: ["api"] });
    },
    () =>
      execUri({
        space: "prod-eu",
        namespace: "payments",
        pod: POD,
        container: "api",
      }),
  ],
  [
    "terminal",
    "Restart",
    false,
    (fake: FakeBackend) => {
      terminals(fake);
    },
    () => terminalUri({ space: "prod-eu", n: 1 }),
  ],
  [
    "terminal whose fonts load late",
    "Restart",
    true,
    (fake: FakeBackend) => {
      terminals(fake);
    },
    () => terminalUri({ space: "prod-eu", n: 1 }),
  ],
])(
  "a restored %s that its button starts takes the focus in the terminal once it is on the page",
  async (_kind, button, late, script, address) => {
    const check = vi.spyOn(document.fonts, "check");
    let arrive = () => undefined;
    if (late) {
      check.mockReturnValue(false);
      vi.spyOn(document.fonts, "load").mockReturnValue(
        new Promise((resolve) => {
          arrive = () => {
            check.mockReturnValue(true);
            resolve([]);
          };
        }),
      );
    }
    const fake = createFake();
    script(fake);
    const { workbench } = await mounted(fake);
    const uri = address();
    await opening(workbench, uri);
    expect(inRoot(uri), focusedNow()).toBe(true);

    click(within(contentOf(uri)).getByRole("button", { name: button }));
    await settle(20);
    arrive();
    await settle(20);
    const focused = document.activeElement;
    expect(focused?.className, focusedNow()).toBe("xterm-helper-textarea");
    expect(contentOf(uri).contains(focused)).toBe(true);
  },
);

test("a release open in a Helm list's inspector leaves the list's focus on its grid when the list editor is activated", async () => {
  const fake = createFake();
  releasing(fake);
  const { workbench } = await mounted(fake);
  const uri = await opening(workbench, "twigo://prod-eu/helm-list");
  act(() => {
    fake.stream("helm_list_subscribe").push(releaseList());
  });
  await settle(8);
  await inDetails(contentOf(uri));
  await settle(20);
  within(contentOf(uri)).getByRole("region", { name: /^Helm release / });

  if (document.activeElement instanceof HTMLElement) {
    document.activeElement.blur();
  }
  act(() => {
    workbench.editors.activate(uri);
  });
  await settle(4);
  expect(inRoot(uri), focusedNow()).toBe(true);
  holds(workbench, { "list.uri": uri, listFocus: true });
});
