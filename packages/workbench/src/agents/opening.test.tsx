import { useEffect, useRef } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { toIpcError, type ApprovalAsk, type Opening } from "@twigo/protocol";
import { createFake, space } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import type { Workbench } from "../services";
import { useWorkbench } from "../react";
import { nameOf, tabsIn } from "../testing";
import { WorkbenchView } from "../WorkbenchView";
import { OPENED_LASTS_MS } from "./opens";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function Note({ uri, focused }: { uri: string; focused: string[] }) {
  const { editors } = useWorkbench();
  const note = useRef<HTMLButtonElement>(null);
  useEffect(
    () =>
      editors.focus.register(uri, {
        focus: () => {
          focused.push(uri);
          note.current?.focus();
        },
      }),
    [editors, uri, focused],
  );
  return (
    <button ref={note} type="button" data-note={uri}>
      body of {uri}
    </button>
  );
}

async function mounted() {
  const fake = threeSpaces(createFake());
  const workbench = await testWorkbench(fake);
  const focused: string[] = [];
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <Note uri={uri} focused={focused} />,
  });
  workbench.editors.register({
    kind: "session",
    area: "panel",
    title: nameOf,
    component: ({ uri }) => <button type="button">session {uri}</button>,
  });
  workbench.approvals.registerDetails({
    component: ({ detail }) => <p>Detail of a {detail.kind}</p>,
    wide: () => false,
  });
  workbench.agentOpens.registerAddress((_space, opening) => {
    if (opening.kind !== "object") throw new Error("the test opens objects");
    return opening.name;
  });
  await act(() => workbench.agents.watch());
  await act(() => workbench.approvals.watch());
  render(<WorkbenchView workbench={workbench} />);
  const open = (id: string, address: string, label = "Claude Code") => {
    const opening: Opening = {
      kind: "object",
      gvr: { group: "", version: "v1", resource: "pods" },
      name: address,
    };
    act(() => {
      fake.stream("agents_watch").push({
        event: "open",
        space: space(id),
        opening,
        label,
      });
    });
  };
  const raise = async (ask: ApprovalAsk) => {
    act(() => {
      fake.stream("approvals_watch").push({ event: "asked", ask });
    });
    await screen.findByRole("dialog");
  };
  const withdraw = async (id: number) => {
    act(() => {
      fake.stream("approvals_watch").push({ event: "withdrawn", id });
    });
    await act(
      () =>
        new Promise((resolve) => {
          setTimeout(resolve);
        }),
    );
  };
  return { workbench, fake, open, focused, raise, withdraw };
}

type Mounted = Awaited<ReturnType<typeof mounted>>;

function ask(id: number): ApprovalAsk {
  return {
    id,
    context: "staging",
    process: `Terminal ${String(id)}`,
    command: null,
    verb: "patch",
    class: "write",
    target: "deployments/web in default",
    impersonate: null,
    detail: { kind: "diff", live: {}, result: {}, warnings: [] },
    typed: false,
    lastingMinutes: 15,
    unmarked: false,
  };
}

async function keysIn(workbench: Workbench, uri: string, preview = false) {
  act(() => {
    workbench.editors.open(uri, { preview });
  });
  const body = await screen.findByText(`body of ${uri}`);
  act(() => {
    body.focus();
  });
  expect(document.activeElement).toBe(body);
  return body;
}

const previewOf = (uri: string) =>
  document
    .querySelector(`[data-tab-panel-id="${uri}"] [data-preview]`)
    ?.getAttribute("data-preview");

function elsewhere() {
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
}

const entry = () => screen.queryByRole("button", { name: / opened / });

test("while the window has the focus, an open in the active space adds a tab behind the person's and moves neither it nor the keys", async () => {
  const { workbench, open } = await mounted();
  const mine = await keysIn(workbench, "twigo://prod-eu/note/mine", true);
  open("prod-eu", "twigo://prod-eu/note/web");
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/note/mine",
    "twigo://prod-eu/note/web",
  ]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/mine");
  expect(previewOf("twigo://prod-eu/note/mine")).toBe("true");
  expect(document.activeElement).toBe(mine);
  expect(mine.isConnected).toBe(true);
  expect(screen.queryByText("body of twigo://prod-eu/note/web")).toBeNull();
});

test("while the window has the focus, an open in another space adds the space to the side bar and the tab there, however many spaces show first", async () => {
  const { workbench, open } = await mounted();
  const mine = await keysIn(workbench, "twigo://prod-eu/note/mine");
  open("qa", "twigo://qa/note/api");
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.spaces.get("qa")?.id).toBe("qa");
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/mine");
  expect(document.activeElement).toBe(mine);
  act(() => {
    workbench.spaces.select("staging");
  });
  act(() => {
    workbench.spaces.select("qa");
  });
  await screen.findByText("body of twigo://qa/note/api");
  expect(tabsIn("editor")).toEqual(["twigo://qa/note/api"]);
});

test("an open in another space joins its active group behind its active tab", async () => {
  const { workbench, open } = await mounted();
  act(() => {
    workbench.spaces.select("dev");
  });
  await keysIn(workbench, "twigo://dev/note/old");
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  open("dev", "twigo://dev/note/web");
  act(() => {
    workbench.spaces.select("dev");
  });
  await screen.findByText("body of twigo://dev/note/old");
  expect(tabsIn("editor")).toEqual([
    "twigo://dev/note/old",
    "twigo://dev/note/web",
  ]);
  expect(workbench.editors.active).toBe("twigo://dev/note/old");
});

test("where the active space's area holds no tab, the tab waits for the person's next open there and joins it", async () => {
  const { workbench, open } = await mounted();
  open("prod-eu", "twigo://prod-eu/note/web");
  expect(tabsIn("editor")).toEqual([]);
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  expect(tabsIn("editor")).toEqual([
    "twigo://prod-eu/note/mine",
    "twigo://prod-eu/note/web",
  ]);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/mine");
});

test("a hidden panel takes the tab at once, as nothing the person sees changes", async () => {
  const { workbench, open } = await mounted();
  open("prod-eu", "twigo://prod-eu/session/x");
  expect(tabsIn("panel")).toEqual(["twigo://prod-eu/session/x"]);
  expect(workbench.spaces.state("prod-eu").panel.visible).toBe(false);
});

test("while another app has the focus, the open goes to its space and shows its editor, and the keys stay where the person left them", async () => {
  const { workbench, open } = await mounted();
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  const outside = document.createElement("button");
  document.body.append(outside);
  outside.focus();
  elsewhere();
  open("dev", "twigo://dev/note/web");
  expect(workbench.spaces.active?.id).toBe("dev");
  await screen.findByText("body of twigo://dev/note/web");
  expect(workbench.editors.active).toBe("twigo://dev/note/web");
  expect(document.activeElement).toBe(outside);
  open("qa", "twigo://qa/note/api");
  expect(workbench.spaces.get("qa")?.id).toBe("qa");
  expect(workbench.spaces.active?.id).toBe("qa");
  await screen.findByText("body of twigo://qa/note/api");
  expect(document.activeElement).toBe(outside);
  expect(entry()).toBeNull();
  outside.remove();
});

async function heldByAnOpen() {
  const shown = await mounted();
  const { workbench, open, focused } = shown;
  act(() => {
    workbench.spaces.select("dev");
  });
  await keysIn(workbench, "twigo://dev/note/old");
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  const mine = await keysIn(workbench, "twigo://prod-eu/note/mine");
  const before = focused.length;
  elsewhere();
  open("prod-eu", "twigo://prod-eu/note/web");
  await screen.findByText("body of twigo://prod-eu/note/web");
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/web");
  expect(mine.isConnected).toBe(false);
  expect(document.activeElement).toBe(document.body);
  open("dev", "twigo://dev/note/api");
  expect(workbench.spaces.active?.id).toBe("dev");
  await screen.findByText("body of twigo://dev/note/api");
  expect(workbench.editors.active).toBe("twigo://dev/note/api");
  expect(document.activeElement).toBe(document.body);
  expect(focused.slice(before)).toEqual([]);
  return shown;
}

test("while another app has the focus, an open that takes the person's editor away shows its own, and neither it nor its space's editor takes the keys", async () => {
  await heldByAnOpen();
});

test.each([
  ["key", () => fireEvent.keyDown(document.body, { code: "KeyA", key: "a" })],
  ["pointer button", () => fireEvent.pointerDown(document.body)],
])(
  "after such an open the person's first %s in the page gives the focus that falls to the editors again",
  async (_, press) => {
    const { workbench, focused } = await heldByAnOpen();
    press();
    act(() => {
      workbench.spaces.select("prod-eu");
    });
    await screen.findByText("body of twigo://prod-eu/note/web");
    expect(focused[focused.length - 1]).toBe("twigo://prod-eu/note/web");
    expect(document.activeElement?.getAttribute("data-note")).toBe(
      "twigo://prod-eu/note/web",
    );
  },
);

interface GivesBack {
  readonly before?: (shown: Mounted) => Promise<void>;
  readonly after?: (shown: Mounted) => Promise<void>;
  readonly close: (shown: Mounted) => Promise<void> | void;
}

const GIVE_BACK: readonly [string, GivesBack][] = [
  [
    "an approval ask that comes after the open and is withdrawn",
    {
      after: ({ raise }) => raise(ask(1)),
      close: ({ withdraw }) => withdraw(1),
    },
  ],
  [
    "an approval ask on screen before the open and withdrawn after it",
    {
      before: ({ raise }) => raise(ask(1)),
      close: ({ withdraw }) => withdraw(1),
    },
  ],
  [
    "quick access left open and closed",
    {
      before: async ({ workbench }) => {
        act(() => {
          workbench.quickAccess.show(">");
        });
        expect(await screen.findByRole("combobox")).toBe(
          document.activeElement,
        );
      },
      close: ({ workbench }) => {
        act(() => {
          workbench.quickAccess.hide();
        });
      },
    },
  ],
  [
    "the panel's last tab closed",
    {
      before: async ({ workbench }) => {
        act(() => {
          workbench.editors.open("twigo://prod-eu/session/x");
        });
        const session = await screen.findByText(
          "session twigo://prod-eu/session/x",
        );
        act(() => {
          session.focus();
        });
      },
      close: ({ workbench }) => {
        act(() => {
          workbench.editors.dismiss("twigo://prod-eu/session/x");
        });
        expect(workbench.spaces.state("prod-eu").panel.visible).toBe(false);
      },
    },
  ],
];

async function givenBackAfterAnOpen(gives: GivesBack, press?: () => void) {
  const shown = await mounted();
  const { workbench, open, focused } = shown;
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  await gives.before?.(shown);
  const before = focused.length;
  elsewhere();
  open("prod-eu", "twigo://prod-eu/note/web");
  await screen.findByText("body of twigo://prod-eu/note/web");
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/web");
  await gives.after?.(shown);
  press?.();
  await gives.close(shown);
  return focused.slice(before);
}

test.each(GIVE_BACK)(
  "while another app has the focus, %s gives no editor the keys after an agent's open",
  async (_, gives) => {
    const focused = await givenBackAfterAnOpen(gives);
    expect(document.activeElement).toBe(document.body);
    expect(focused).toEqual([]);
  },
);

test.each(GIVE_BACK)(
  "after the person's first key in the page, %s gives the focus to the active editor, as without an agent's open",
  async (_, gives) => {
    const focused = await givenBackAfterAnOpen(gives, () => {
      fireEvent.keyDown(document.activeElement ?? document.body, {
        code: "ShiftLeft",
        key: "Shift",
      });
    });
    expect(focused).toEqual(["twigo://prod-eu/note/web"]);
    expect(document.activeElement?.getAttribute("data-note")).toBe(
      "twigo://prod-eu/note/web",
    );
  },
);

test("each open lets the window's host know, and an address no editor opens is reported and does not", async () => {
  const { workbench, open } = await mounted();
  const opened = vi.fn();
  workbench.agents.opened.subscribe(opened);
  const report = vi.spyOn(workbench, "report");
  open("dev", "twigo://dev/note/web");
  expect(opened).toHaveBeenCalledTimes(1);
  open("staging", "twigo://staging/unknown/x");
  expect(opened).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenCalledTimes(1);
});

test("an open of a space whose context the catalog lacks moves nothing, tells the host nothing and is reported as an unlisted context", async () => {
  const { workbench, open } = await mounted();
  const opened = vi.fn();
  workbench.agents.opened.subscribe(opened);
  const report = vi.spyOn(workbench, "report");
  for (const focused of [true, false]) {
    vi.spyOn(document, "hasFocus").mockReturnValue(focused);
    open("ghost", "twigo://ghost/note/web");
  }
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(workbench.spaces.get("ghost")).toBeUndefined();
  expect(tabsIn("editor")).toEqual([]);
  expect(opened).not.toHaveBeenCalled();
  expect(report).toHaveBeenCalledTimes(2);
  for (const [error] of report.mock.calls) {
    expect(toIpcError(error).code).toBe("context.not-listed");
  }
});

test("an open while the window has the focus is a quiet entry at the status bar's right, named by its words, its tooltip where Show goes", async () => {
  const { open } = await mounted();
  open("dev", "twigo://dev/note/web");
  const button = screen.getByRole("button", { name: "Claude Code opened web" });
  expect(button.title).toBe("Show web");
  expect(button.className).toContain("text-quiet");
  const bar = screen.getByRole("contentinfo");
  expect(bar.lastElementChild?.contains(button)).toBe(true);
});

test("Show goes there as the person's own open does, the keys included, and the entry goes", async () => {
  const { workbench, open, focused } = await mounted();
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  open("prod-eu", "twigo://prod-eu/note/web");
  const button = screen.getByRole("button", { name: "Claude Code opened web" });
  act(() => {
    button.focus();
  });
  fireEvent.click(button);
  expect(workbench.editors.active).toBe("twigo://prod-eu/note/web");
  expect(focused[focused.length - 1]).toBe("twigo://prod-eu/note/web");
  expect(document.activeElement).not.toBe(button);
  expect(entry()).toBeNull();
  open("dev", "twigo://dev/note/api");
  fireEvent.click(
    screen.getByRole("button", { name: "Claude Code opened api" }),
  );
  expect(workbench.spaces.active?.id).toBe("dev");
  await screen.findByText("body of twigo://dev/note/api");
  expect(workbench.editors.active).toBe("twigo://dev/note/api");
});

test("the entry goes once the person moves to its tab, and an open of what the person has in front tells nothing", async () => {
  const { workbench, open } = await mounted();
  await keysIn(workbench, "twigo://prod-eu/note/mine");
  open("prod-eu", "twigo://prod-eu/note/web");
  expect(entry()).not.toBeNull();
  act(() => {
    workbench.editors.activate("twigo://prod-eu/note/web");
  });
  expect(entry()).toBeNull();
  open("prod-eu", "twigo://prod-eu/note/web");
  expect(entry()).toBeNull();
});

test("the entry goes with its cluster, once the person closes it", async () => {
  const { workbench, open, fake } = await mounted();
  fake.reply("space_close", null);
  open("dev", "twigo://dev/note/web");
  await act(() => workbench.spaces.close("staging"));
  expect(entry()).not.toBeNull();
  await act(() => workbench.spaces.close("dev"));
  expect(entry()).toBeNull();
});

test("an open into the hidden panel is told of until the person shows the panel", async () => {
  const { workbench, open } = await mounted();
  open("prod-eu", "twigo://prod-eu/session/x");
  expect(entry()).not.toBeNull();
  act(() => {
    workbench.spaces.setPanel("prod-eu", { visible: true });
  });
  expect(entry()).toBeNull();
});

test("the newest open is the entry, and it goes ten minutes after it", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const { open } = await mounted();
  open("dev", "twigo://dev/note/web");
  act(() => {
    vi.advanceTimersByTime(OPENED_LASTS_MS - 1000);
  });
  open("staging", "twigo://staging/note/api", "Cursor");
  expect(
    screen
      .getAllByRole("button", { name: / opened / })
      .map((button) => button.textContent),
  ).toEqual(["Cursor opened api"]);
  act(() => {
    vi.advanceTimersByTime(OPENED_LASTS_MS - 1000);
  });
  expect(entry()).not.toBeNull();
  act(() => {
    vi.advanceTimersByTime(1000);
  });
  expect(entry()).toBeNull();
});
