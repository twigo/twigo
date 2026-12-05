import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { Draft, DraftId } from "@twigo/protocol";
import { space, type FakeBackend } from "@twigo/protocol/testing";
import { StatusBar } from "../parts/StatusBar";
import { inWorkbench } from "../testing";
import { draft, draftId, withAgents } from "./fake";
import { when } from "./words";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function shown() {
  const mounted = await withAgents([]);
  mounted.workbench.agentOpens.registerAddress((id, opening) => {
    if (opening.kind !== "draft") throw new Error("the test opens drafts");
    return `twigo://${id}/draft/${opening.id}`;
  });
  render(<StatusBar />, { wrapper: inWorkbench(mounted.workbench) });
  return mounted;
}

function drafted(fake: FakeBackend, proposed: Draft) {
  act(() => {
    fake.stream("agents_watch").push({ event: "drafted", draft: proposed });
  });
}

function ended(fake: FakeBackend, id: DraftId) {
  act(() => {
    fake.stream("agents_watch").push({ event: "draftEnded", id });
  });
}

const entry = (name: RegExp) => screen.queryByRole("button", { name });

const CLAUDE = /^Claude Code proposes a change/;

const ROW = "Claude Code: update deployments api";

async function press(menu: HTMLElement, label: string, name: string) {
  await act(async () => {
    fireEvent.click(
      within(within(menu).getByRole("toolbar", { name: label })).getByRole(
        "button",
        { name },
      ),
    );
    await Promise.resolve();
    await Promise.resolve();
  });
}

test("a drafted event adds the draft, a second of its id replaces it, and the newest comes first", async () => {
  const { fake, workbench } = await shown();
  drafted(fake, draft(1));
  drafted(fake, draft(2, { label: "Cursor", name: "web" }));
  drafted(fake, draft(1, { name: "api-v2" }));
  expect(workbench.agents.drafts.map(({ id, name }) => [id, name])).toEqual([
    [draftId(2), "web"],
    [draftId(1), "api-v2"],
  ]);
});

test("a draftEnded event takes the draft away and tells the listeners, listed or not", async () => {
  const { fake, workbench } = await shown();
  const told = vi.fn();
  workbench.agents.onDraftEnded(told);
  drafted(fake, draft(1));
  drafted(fake, draft(2));
  ended(fake, draftId(1));
  expect(workbench.agents.drafts.map(({ id }) => id)).toEqual([draftId(2)]);
  expect(told).toHaveBeenLastCalledWith(draftId(1));
  ended(fake, draftId(9));
  expect(told).toHaveBeenLastCalledWith(draftId(9));
  expect(workbench.agents.drafts).toHaveLength(1);
});

test("a draft is an entry at the status bar's right in the quiet role, several say how many, and none is no entry", async () => {
  const { fake } = await shown();
  expect(entry(/propose/)).toBeNull();
  const at = Date.now() - 60_000;
  drafted(fake, draft(1, { at }));
  const button = screen.getByRole("button", { name: CLAUDE });
  expect(button.textContent).toBe("Claude Code proposes a change");
  expect(button.title).toBe(
    `Claude Code proposes a change: update deployments api in prod-eu at ${when(at)}`,
  );
  expect(button.className).toContain("text-quiet");
  const bar = screen.getByRole("contentinfo");
  expect(bar.lastElementChild?.contains(button)).toBe(true);
  drafted(fake, draft(2, { label: "Cursor", action: "create", name: "web" }));
  const several = screen.getByRole("button", { name: /^2 proposed changes:/ });
  expect(several.textContent).toBe("2 proposed changes");
  expect(several.title).toContain(
    "Claude Code: update deployments api in prod-eu",
  );
  expect(several.title).toContain("Cursor: create deployments web in prod-eu");
  ended(fake, draftId(1));
  ended(fake, draftId(2));
  expect(entry(/propose/)).toBeNull();
});

test("the menu lists each draft as its agent, what it does and where, with Open and Dismiss", async () => {
  const { fake } = await shown();
  drafted(fake, draft(1, { at: 1_000 }));
  drafted(
    fake,
    draft(2, {
      label: "Cursor",
      action: "create",
      gvr: { group: "", version: "v1", resource: "nodes" },
      name: "node-9",
      namespace: undefined,
      context: "dev",
      at: 2_000,
    }),
  );
  fireEvent.click(screen.getByRole("button", { name: /^2 proposed changes:/ }));
  const menu = await screen.findByRole("list", { name: "Proposed changes" });
  expect(
    within(menu)
      .getAllByRole("listitem")
      .map((row) => row.textContent),
  ).toEqual([
    expect.stringContaining(
      `Cursor: create nodes node-9 · dev · ${when(2_000)}`,
    ),
    expect.stringContaining(`${ROW} · prod-eu · payments · ${when(1_000)}`),
  ]);
  const actions = within(within(menu).getByRole("toolbar", { name: ROW }));
  actions.getByRole("button", { name: "Open" });
  actions.getByRole("button", { name: "Dismiss" });
});

test("Open asks the core for the draft and opens its editor in the space it answers, active, and closes the menu", async () => {
  const { fake, workbench } = await shown();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  fake.reply("draft_open", {
    space: "dev",
    opened: null,
    edited: {},
    label: "Claude Code",
  });
  drafted(fake, draft(1, { context: "dev" }));
  fireEvent.click(screen.getByRole("button", { name: CLAUDE }));
  const menu = await screen.findByRole("list", { name: "Proposed changes" });
  await press(menu, ROW, "Open");
  expect(fake.requests("draft_open")).toEqual([{ id: draftId(1) }]);
  expect(workbench.spaces.active?.id).toBe("dev");
  expect(open).toHaveBeenCalledWith(`twigo://dev/draft/${draftId(1)}`);
  expect(workbench.agents.draftMenuOpen).toBe(false);
  expect(screen.queryByRole("list", { name: "Proposed changes" })).toBeNull();
});

test("Open of a draft whose space the window does not list yet asks for the context's space", async () => {
  const { fake, workbench } = await shown();
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  fake.reply("draft_open", {
    space: "qa",
    opened: null,
    edited: {},
    label: "Claude Code",
  });
  drafted(fake, draft(1, { context: "qa" }));
  expect(workbench.spaces.get("qa")).toBeUndefined();
  fireEvent.click(screen.getByRole("button", { name: CLAUDE }));
  const menu = await screen.findByRole("list", { name: "Proposed changes" });
  await press(menu, ROW, "Open");
  expect(fake.requests("space_open")).toEqual(["qa"]);
  expect(workbench.spaces.active).toEqual(space("qa"));
  expect(open).toHaveBeenCalledWith(`twigo://qa/draft/${draftId(1)}`);
});

test("Dismiss asks the core to end the draft, and the entry goes when the core says it ended", async () => {
  const { fake, workbench } = await shown();
  fake.reply("draft_dismiss", null);
  drafted(fake, draft(1));
  fireEvent.click(screen.getByRole("button", { name: CLAUDE }));
  const menu = await screen.findByRole("list", { name: "Proposed changes" });
  await press(menu, ROW, "Dismiss");
  expect(fake.requests("draft_dismiss")).toEqual([{ id: draftId(1) }]);
  expect(workbench.agents.drafts).toHaveLength(1);
  ended(fake, draftId(1));
  expect(workbench.agents.drafts).toEqual([]);
  expect(workbench.agents.draftMenuOpen).toBe(false);
  expect(entry(/propose/)).toBeNull();
});
