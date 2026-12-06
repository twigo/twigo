import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type {
  ApplyPreviewed,
  DraftId,
  DraftOpened,
  ResourceRef,
} from "@twigo/protocol";
import {
  context,
  createFake,
  plan,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { EditorShownContext } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { inWorkbench } from "@twigo/workbench/testing";
import { ANSWERS, base, ready, serving } from "../../test/edits";
import { Discovery } from "../discovery";
import { ObjectTabs } from "../object/tabs";
import { diffUri } from "../uri";
import { registerEdits } from "./commands";
import { DraftEditor } from "./DraftEditor";
import { yamlOfObject } from "./object";
import { createEdits, editLookup } from "./services";

vi.mock("./YamlEditor", () => ({
  default: ({
    text,
    onChange,
  }: {
    text: string;
    onChange?: (text: string) => void;
  }) => (
    <>
      <pre data-testid="yaml">{text}</pre>
      <button
        type="button"
        onClick={() => {
          onChange?.(`${text}# mine\n`);
        }}
      >
        type
      </button>
    </>
  ),
}));

afterEach(cleanup);

const ID: DraftId = "0123456789abcdef0123456789abcdef";
const URI = `twigo://dev/draft/${ID}`;
const TARGET: ResourceRef = {
  gvr: { group: "", version: "v1", resource: "configmaps" },
  namespaced: true,
  namespace: "default",
  name: "settings",
};
const PROPOSED = { ...base, data: { a: "1" } };
const UPDATE: DraftOpened = {
  space: "dev",
  opened: { target: TARGET, base, lock: "7" },
  edited: PROPOSED,
  label: "Claude Code",
};

async function drafted({
  fake = createFake(),
  opened = UPDATE,
  live = base,
  answer = ready(),
  shown = true,
}: {
  fake?: FakeBackend;
  opened?: DraftOpened | "gone" | "lost";
  live?: object;
  answer?: ApplyPreviewed;
  shown?: boolean;
} = {}) {
  fake.contexts(context("dev"));
  if (opened === "gone") {
    fake.refuse("draft_open", "draft.gone", "no draft by that id");
  } else if (opened === "lost") {
    fake.refuse("draft_open", "connect.lost", "the connection dropped");
  } else {
    fake.reply("draft_open", opened);
  }
  fake.reply("apply_preview", answer);
  fake.reply("mcp_clients", []);
  fake.reply("schema_get", "{}");
  serving(fake, { settings: JSON.stringify(live) });
  const workbench = await testWorkbench(fake);
  workbench.spaces.select("dev");
  const onClose = vi.spyOn(workbench.editors, "onClose");
  const onOpenedAgain = vi.spyOn(workbench.editors, "onOpenedAgain");
  const edits = createEdits(workbench);
  const discovery = new Discovery(workbench);
  registerEdits(workbench, { discovery, edits, tabs: new ObjectTabs() });
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const close = vi
    .spyOn(workbench.editors, "close")
    .mockImplementation(() => undefined);
  const title = vi.spyOn(workbench.editors, "setTitle");
  await workbench.agents.watch();
  await discovery.resources("dev");
  const editor = (visible: boolean) => (
    <EditorShownContext.Provider value={visible}>
      <DraftEditor uri={URI} edits={edits} discovery={discovery} />
    </EditorShownContext.Provider>
  );
  const view = render(editor(shown), { wrapper: inWorkbench(workbench) });
  const show = (visible: boolean) => {
    view.rerender(editor(visible));
  };
  if (opened !== "gone" && opened !== "lost") {
    await screen.findByTestId("yaml");
  }
  const run = (id: string) =>
    workbench.commands.execute(
      id,
      editLookup(edits, URI, workbench.keys.lookup(null)),
      { uri: URI },
    );
  const keys = () => editLookup(edits, URI, workbench.keys.lookup(null));
  const closed = (uri: string) => {
    for (const [listener] of onClose.mock.calls) listener(uri);
  };
  const closeTab = () => {
    cleanup();
    closed(URI);
  };
  const openAgain = () => {
    act(() => {
      for (const [listener] of onOpenedAgain.mock.calls) listener(URI);
    });
  };
  return {
    fake,
    workbench,
    edits,
    open,
    close,
    title,
    run,
    keys,
    closed,
    closeTab,
    show,
    openAgain,
  };
}

const button = (name: string) => screen.queryByRole("button", { name });

function endsDuringRun(fake: FakeBackend, typing?: () => void) {
  fake.reply("command_execute", (_request, stream) => {
    typing?.();
    fake.stream("agents_watch").push({ event: "draftEnded", id: ID });
    stream.push({ state: "done", text: "Done", undoUntil: null });
    return null;
  });
}

const APPLY_DIFF = diffUri({ kind: "apply", editor: URI });

test("it opens with the agent's text and previews it as it opens, and what it sends carries the draft", async () => {
  const { fake, edits, open, run } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  expect(screen.getByTestId("yaml").textContent).toBe(yamlOfObject(PROPOSED));
  expect(fake.requests("draft_open")).toEqual([{ id: ID }]);
  expect(fake.requests("apply_preview")).toEqual([
    {
      space: "dev",
      opened: { target: TARGET, base, lock: "7" },
      edited: PROPOSED,
      force: false,
      drop: [],
      draft: ID,
    },
  ]);
  expect(open).toHaveBeenCalledWith(APPLY_DIFF, { preserveFocus: true });

  await run("k8s.edit.apply");
  expect(fake.requests("apply_preview")).toHaveLength(2);
  expect(fake.requests("apply_preview")[1]).toMatchObject({ draft: ID });
});

test("a new object's draft is sent as a create to the space it is in, and asks no target", async () => {
  const added = {
    apiVersion: "v1",
    kind: "ConfigMap",
    metadata: { name: "fresh", namespace: "default" },
  };
  const { fake, edits } = await drafted({
    opened: { space: "dev", opened: null, edited: added, label: "Cursor" },
  });
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  expect(fake.requests("apply_preview")).toEqual([
    {
      space: "dev",
      opened: null,
      edited: added,
      force: false,
      drop: [],
      draft: ID,
    },
  ]);
  expect(button("Change Target Context…")).toBeNull();
});

test("the line names the agent and turns to changed after an edit, and Discard Changes takes the agent's text back", async () => {
  const { edits } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toBeDefined();
  });
  expect(screen.getByText("Proposed by Claude Code")).toBeTruthy();
  expect(button("Discard Changes")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "type" }));
  expect(
    screen.getByText("Proposed by Claude Code · you changed it"),
  ).toBeTruthy();
  expect(screen.getByTestId("yaml").textContent).toBe(
    `${yamlOfObject(PROPOSED)}# mine\n`,
  );

  fireEvent.click(screen.getByRole("button", { name: "Discard Changes" }));
  expect(screen.getByText("Proposed by Claude Code")).toBeTruthy();
  expect(screen.getByTestId("yaml").textContent).toBe(yamlOfObject(PROPOSED));
  expect(button("Discard Changes")).toBeNull();
});

test("text typed back to the object as the agent read it is still the draft's, not a copy that ends", async () => {
  const { edits } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toBeDefined();
  });
  edits.copies.retext(URI, yamlOfObject(base));
  expect(edits.copies.get(URI)).toMatchObject({ text: yamlOfObject(base) });
  expect(button("Apply…")).toBeTruthy();
});

test("its own apply, once done, closes the editor", async () => {
  const fake = createFake();
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const { edits, close, run } = await drafted({ fake });
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  await run("k8s.edit.confirm");
  await vi.waitFor(() => {
    expect(close).toHaveBeenCalledWith(URI);
  });
  expect(fake.requests("command_plan")).toMatchObject([
    { action: "apply", space: "dev", preview: 1 },
  ]);
  expect(edits.previews.get(URI)).toBeUndefined();
});

test("an apply whose draft ends before it is done leaves a closed tab closed and keeps nothing of the draft", async () => {
  const fake = createFake();
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const { edits, open, closeTab, run } = await drafted({ fake });
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  closeTab();
  endsDuringRun(fake);

  await run("k8s.edit.confirm");
  expect(fake.requests("command_execute")).toHaveLength(1);
  expect(open).not.toHaveBeenCalledWith(URI, expect.anything());
  expect(edits.drafts.get(URI)).toBeUndefined();
  expect(edits.copies.get(URI)).toBeUndefined();
});

test("an apply whose draft ends before it is done leaves an open tab with the text typed during the run, ended and with nothing to apply", async () => {
  const fake = createFake();
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const { edits, open, close, run, keys } = await drafted({ fake });
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  endsDuringRun(fake, () => {
    fireEvent.click(screen.getByRole("button", { name: "type" }));
  });

  await run("k8s.edit.confirm");
  expect(fake.requests("command_execute")).toHaveLength(1);
  expect(close).not.toHaveBeenCalledWith(URI);
  expect(open).toHaveBeenCalledWith(URI, { preserveFocus: true });
  expect(edits.drafts.proposal(URI)?.ended).toBe(true);
  expect(screen.getByTestId("yaml").textContent).toBe(
    `${yamlOfObject(PROPOSED)}# mine\n`,
  );
  expect(keys()("edit.dirty")).toBe(false);
  expect(keys()("edit.applicable")).toBe(false);
});

test("a preview answered draft.gone after the tab closed leaves it closed and keeps nothing of the draft", async () => {
  const { fake, edits, open, closeTab, run } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  closeTab();
  fake.refuse("apply_preview", "draft.gone", "no draft by that id");

  await run("k8s.edit.apply");
  expect(fake.requests("apply_preview")).toHaveLength(2);
  expect(open).not.toHaveBeenCalledWith(URI, expect.anything());
  expect(edits.drafts.get(URI)).toBeUndefined();
  expect(edits.copies.get(URI)).toBeUndefined();
});

test("a draft that ends elsewhere keeps its text, says that the proposal ended, and offers no Apply", async () => {
  const { fake, edits, close, keys } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  expect(button("Apply…")).toBeTruthy();

  act(() => {
    fake.stream("agents_watch").push({ event: "draftEnded", id: ID });
  });
  expect(
    screen.getByText(
      "The proposal by Claude Code ended, so nothing here can be applied",
    ),
  ).toBeTruthy();
  expect(screen.getByTestId("yaml").textContent).toBe(yamlOfObject(PROPOSED));
  expect(button("Apply…")).toBeNull();
  expect(keys()("edit.dirty")).toBe(false);
  expect(edits.previews.get(URI)).toBeUndefined();
  expect(close).toHaveBeenCalledWith(APPLY_DIFF);
});

test("a ready preview still held when the draft ends is no longer applicable", async () => {
  const { edits, keys } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  edits.previews.shown(URI);
  expect(keys()("edit.applicable")).toBe(true);

  edits.drafts.end(URI);
  expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  expect(keys()("edit.applicable")).toBe(false);
});

test("an immutable answer still held when the draft ends no longer offers to recreate", async () => {
  const { edits, keys } = await drafted({
    answer: ANSWERS.recreate as ApplyPreviewed,
  });
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({
      answer: { state: "immutable" },
    });
  });
  expect(keys()("edit.recreate")).toBe(true);

  edits.drafts.end(URI);
  expect(keys()("edit.recreate")).toBe(false);
});

test("draft.gone from a preview says the same, and the tab keeps what the person made of the text", async () => {
  const { fake, edits, keys } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  fireEvent.click(screen.getByRole("button", { name: "type" }));
  fake.refuse("apply_preview", "draft.gone", "no draft by that id");
  fireEvent.click(screen.getByRole("button", { name: "Apply…" }));
  await screen.findByText(
    "The proposal by Claude Code ended, so nothing here can be applied",
  );
  expect(button("Apply…")).toBeNull();
  expect(keys()("edit.dirty")).toBe(false);
  expect(screen.getByTestId("yaml").textContent).toBe(
    `${yamlOfObject(PROPOSED)}# mine\n`,
  );
});

test("a draft the core no longer has opens as an ended proposal, with nothing to show", async () => {
  const { fake, edits } = await drafted({ opened: "gone" });
  await screen.findByText("This proposal ended");
  expect(screen.queryByTestId("yaml")).toBeNull();
  expect(edits.copies.get(URI)).toBeUndefined();
  expect(fake.requests("apply_preview")).toEqual([]);
});

test("a draft whose object changed since the agent read it offers Keep mine, which locks to the version now and previews again with the draft, and no Reload", async () => {
  const live = {
    ...base,
    metadata: { ...base.metadata, resourceVersion: "9" },
    data: { a: "0", b: "2" },
  };
  const { fake, edits } = await drafted({
    live,
    answer: ANSWERS.stale as ApplyPreviewed,
  });
  await screen.findByText("Changed on server");
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({
      answer: { state: "stale" },
    });
  });
  expect(button("Reload")).toBeNull();
  expect(button("Compare")).toBeNull();
  expect(screen.getByText(/Keep mine applies the proposal/)).toBeTruthy();
  expect(
    screen.getByText("The object changed after the agent read it."),
  ).toBeTruthy();
  expect(
    screen.getByText("Changed on the server since the agent read it"),
  ).toBeTruthy();

  fake.reply("apply_preview", ready());
  const [keepMine] = screen.getAllByRole("button", { name: "Keep mine" });
  if (!keepMine) throw new Error("no Keep mine is offered");
  fireEvent.click(keepMine);
  await vi.waitFor(() => {
    expect(fake.requests("apply_preview")).toHaveLength(2);
  });
  expect(fake.requests("apply_preview")[1]).toMatchObject({
    opened: { target: TARGET, base, lock: "9", locked: live },
    draft: ID,
  });
});

test("the stale callout's Dismiss Proposal ends the draft at the core, and no Dismiss that only clears the preview is offered beside it", async () => {
  const live = {
    ...base,
    metadata: { ...base.metadata, resourceVersion: "9" },
    data: { a: "0", b: "2" },
  };
  const fake = createFake();
  fake.reply("draft_dismiss", null);
  const { edits } = await drafted({
    fake,
    live,
    answer: ANSWERS.stale as ApplyPreviewed,
  });
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({
      answer: { state: "stale" },
    });
  });
  expect(
    screen.getByText(/Dismiss Proposal and ask the agent again/),
  ).toBeTruthy();
  expect(button("Dismiss")).toBeNull();

  const dismiss = screen.getAllByRole("button", { name: "Dismiss Proposal" });
  expect(dismiss).toHaveLength(2);
  const [, inCallout] = dismiss;
  if (!inCallout) throw new Error("the callout offers no Dismiss Proposal");
  fireEvent.click(inCallout);
  await vi.waitFor(() => {
    expect(fake.requests("draft_dismiss")).toEqual([{ id: ID }]);
  });
  expect(edits.drafts.proposal(URI)?.ended).toBe(false);

  act(() => {
    fake.stream("agents_watch").push({ event: "draftEnded", id: ID });
  });
  expect(edits.drafts.proposal(URI)?.ended).toBe(true);
  expect(screen.queryAllByRole("button", { name: "Dismiss Proposal" })).toEqual(
    [],
  );
});

test("a tab whose draft failed to open asks again when it is shown, so it never says it cannot open a proposal that would", async () => {
  const { fake, show } = await drafted({ opened: "lost", shown: false });
  await screen.findByText("Cannot open this proposal");

  fake.reply("draft_open", UPDATE);
  show(true);
  await screen.findByTestId("yaml");
  expect(screen.queryByText("Cannot open this proposal")).toBeNull();
  expect(fake.requests("draft_open")).toHaveLength(2);
});

test("a tab whose draft the core ended is not asked again when it is shown", async () => {
  const { fake, show } = await drafted({ opened: "gone", shown: false });
  await screen.findByText("This proposal ended");

  show(true);
  expect(fake.requests("draft_open")).toHaveLength(1);
  expect(screen.getByText("This proposal ended")).toBeTruthy();
});

test("a failed tab already in front asks again when the person opens it again, as the status bar's Open does", async () => {
  const { fake, openAgain } = await drafted({ opened: "lost" });
  await screen.findByText("Cannot open this proposal");

  fake.reply("draft_open", UPDATE);
  openAgain();
  await screen.findByTestId("yaml");
  expect(screen.queryByText("Cannot open this proposal")).toBeNull();
  expect(screen.getByTestId("yaml").textContent).toBe(yamlOfObject(PROPOSED));
  expect(fake.requests("draft_open")).toHaveLength(2);
});

test("a preview that finds its draft gone after the tab closed is let go of with the draft", async () => {
  const { fake, edits, run, closeTab } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });

  const asking = fake.hold("apply_preview");
  const previewing = run("k8s.edit.apply");
  await vi.waitFor(() => {
    expect(fake.requests("apply_preview")).toHaveLength(2);
  });
  closeTab();
  asking.refuse("draft.gone");
  await previewing;

  expect(edits.previews.get(URI)).toBeUndefined();
  expect(edits.drafts.get(URI)).toBeUndefined();
  expect(edits.copies.get(URI)).toBeUndefined();
});

test("a draft that was gone at a preview with its tab open drops that preview when the tab closes, before the core's event", async () => {
  const { fake, edits, run, closeTab } = await drafted();
  await vi.waitFor(() => {
    expect(edits.previews.get(URI)).toMatchObject({ state: "answered" });
  });
  fake.refuse("apply_preview", "draft.gone", "no draft by that id");

  await run("k8s.edit.apply");
  expect(edits.previews.get(URI)).toMatchObject({ state: "failed" });
  expect(edits.drafts.proposal(URI)?.ended).toBe(true);
  expect(edits.copies.get(URI)).toBeDefined();

  closeTab();
  expect(edits.drafts.get(URI)).toBeUndefined();
  expect(edits.copies.get(URI)).toBeUndefined();
  expect(edits.previews.get(URI)).toBeUndefined();

  act(() => {
    fake.stream("agents_watch").push({ event: "draftEnded", id: ID });
  });
  expect(edits.previews.get(URI)).toBeUndefined();
});

test("a tab that is no draft's keeps its preview when it closes", async () => {
  const { edits, closed } = await drafted();
  const object = "twigo://dev/object//v1/configmaps/default/settings";
  await edits.previews.run(object, {
    space: "dev",
    opened: null,
    text: yamlOfObject(PROPOSED),
  });
  expect(edits.previews.get(object)).toMatchObject({ state: "answered" });

  closed(object);
  expect(edits.previews.get(object)).toMatchObject({ state: "answered" });
});

test("its tab is titled with the object's name once the draft is open", async () => {
  const { title } = await drafted();
  await screen.findByTestId("yaml");
  await vi.waitFor(() => {
    expect(title).toHaveBeenCalledWith(URI, "settings");
  });
});
