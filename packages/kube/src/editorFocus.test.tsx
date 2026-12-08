import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { UserFile } from "@twigo/protocol";
import { context, createFake, type FakeBackend } from "@twigo/protocol/testing";
import {
  PAGES,
  useWorkbench,
  WorkbenchView,
  type Workbench,
} from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { tabOf } from "@twigo/workbench/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../test/cluster";
import { serving as servingObjects } from "../test/edits";
import { forward, forwarding, SERVICES } from "../test/forward";
import { releaseList, releasing } from "../test/helm";
import { shelling } from "../test/exec";
import { terminals, withTerminalLayout } from "../test/terminal";
import { TextStandIn, type StandInProps } from "../test/textStandIn";
import { settle } from "../test/workbench";
import {
  diffUri,
  draftUri,
  forwardUri,
  helmUri,
  logsUri,
  manifestUri,
  objectUri,
} from "./uri";
import { registerKube } from "./register";

vi.mock("./edit/YamlEditor", () => ({
  default: ({ uri, buffers }: Omit<StandInProps, "label">) => (
    <TextStandIn uri={uri} buffers={buffers} label="YAML" />
  ),
}));

vi.mock("../../workbench/src/userfiles/JsonEditor", () => ({
  default: function JsonStandIn({ file }: { file: string }) {
    const { buffers } = useWorkbench();
    return (
      <TextStandIn uri={`twigo:///${file}`} buffers={buffers} label="JSON" />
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

interface Fixture {
  readonly script?: (fake: FakeBackend) => void;
  readonly open: (workbench: Workbench, fake: FakeBackend) => Promise<string>;
}

async function opening(workbench: Workbench, uri: string): Promise<string> {
  act(() => {
    workbench.editors.open(uri);
  });
  await settle(20);
  return uri;
}

function fileOnDisk(fake: FakeBackend, file: UserFile): void {
  fake.reply("user_file_watch", (_request, stream) => {
    stream.push({ file, text: "[]", version: "v1" });
    return null;
  });
}

const FIXTURES: Readonly<Record<string, Fixture>> = {
  list: {
    script: serving,
    open: (workbench) => opening(workbench, "twigo://prod-eu/list/v1/pods"),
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
  },
  manifest: {
    open: (workbench) =>
      opening(workbench, manifestUri({ space: "prod-eu", n: 1 })),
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
  },
  agents: {
    open: (workbench) => opening(workbench, "twigo:///agents"),
  },
  settings: {
    script: (fake) => {
      fileOnDisk(fake, "settings");
    },
    open: (workbench) => opening(workbench, "twigo:///settings"),
  },
  keybindings: {
    script: (fake) => {
      fileOnDisk(fake, "keybindings");
    },
    open: (workbench) => opening(workbench, "twigo:///keybindings"),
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

function inRoot(uri: string): boolean {
  const content = tabOf(uri)
    .closest(".dv-groupview")
    ?.querySelector(".dv-content-container");
  const focused = document.activeElement;
  return !!content && focused !== content && content.contains(focused);
}

test("every editor that kube and the workbench register has a fixture here", async () => {
  const { workbench, kinds } = await mounted(createFake());
  const pages = PAGES.filter((page) =>
    workbench.editors.resolve(`twigo:///${page}`),
  );
  expect([...kinds, ...pages].sort()).toEqual(Object.keys(FIXTURES).sort());
});

test.each(Object.entries(FIXTURES))(
  "the %s editor puts the focus inside its root when its tab opens and when it is clicked",
  async (_kind, fixture) => {
    const fake = createFake();
    fixture.script?.(fake);
    const { workbench } = await mounted(fake);
    const uri = await fixture.open(workbench, fake);
    expect(uri).not.toBe("");
    expect(inRoot(uri), `opened: ${focusedNow()}`).toBe(true);

    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
    act(() => {
      workbench.editors.activate(uri);
    });
    await settle(4);
    expect(inRoot(uri), `activated: ${focusedNow()}`).toBe(true);
  },
);

function focusedNow(): string {
  const focused = document.activeElement;
  return `${focused?.tagName ?? "nothing"} ${focused?.className ?? ""}`;
}
