import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { EditorShownContext } from "@twigo/workbench";
import { createFake, OBJECTS } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { carriesCode, inWorkbench } from "@twigo/workbench/testing";
import { Discovery } from "../discovery";
import { diffUri } from "../uri";
import { DiffEditor } from "./DiffEditors";
import { resourceVersionOf, yamlOfJson } from "./object";
import { base, serving } from "../../test/edits";
import { setupEdit } from "../../test/fake";
import { createEdits, editLookup, EDIT_KEYS } from "./services";

vi.mock("./DiffView", () => ({
  default: ({
    original,
    modified,
    originalLabel,
    modifiedLabel,
  }: {
    original: string;
    modified: string;
    originalLabel: string;
    modifiedLabel: string;
  }) => (
    <pre
      data-testid="diff"
      data-original-label={originalLabel}
      data-modified-label={modifiedLabel}
    >
      {original}
      {"\n---\n"}
      {modified}
    </pre>
  ),
}));

afterEach(cleanup);

const POD = "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk";
const SECRET = "twigo://prod-eu/object//v1/secrets/auth/credentials";
const OTHER_SECRET = "twigo://prod-eu/object//v1/secrets/auth/tokens";
const NOT_RECORDED = "twigo://prod-eu/object//v1/limitranges/auth/limits";

const pod = (name: string, version = "1", spec: object = {}) =>
  JSON.stringify({
    apiVersion: "v1",
    kind: "Pod",
    metadata: { name, resourceVersion: version },
    spec,
  });

const SERVED = {
  "auth-api-1a4uyl1-r2bkk": pod("auth-api-1a4uyl1-r2bkk"),
  "auth-api-1a4uyl1-x": pod("auth-api-1a4uyl1-x"),
  credentials: OBJECTS.secret.manifest,
  tokens: OBJECTS.secret.manifest,
};

async function shown(uri: string) {
  const fake = createFake();
  serving(fake, SERVED);
  const workbench = await testWorkbench(fake);
  const edits = createEdits(workbench);
  const discovery = new Discovery(workbench);
  const view = () => (
    <DiffEditor uri={uri} edits={edits} discovery={discovery} />
  );
  render(view(), { wrapper: inWorkbench(workbench) });
  return { workbench, edits };
}

test("a diff tab that is the active editor and displays the preview makes it shown, and one in the background does not", async () => {
  const { workbench, edits, uri } = await setupEdit(createFake(), "dev");
  await edits.previews.run(uri, {
    space: "dev",
    opened: null,
    text: edits.copies.get(uri)?.text ?? "",
  });
  const answered = () => edits.previews.get(uri);
  expect(answered()).toMatchObject({ state: "answered", shown: false });
  const diff = diffUri({ kind: "apply", editor: uri });
  const discovery = new Discovery(workbench);
  const view = () => (
    <DiffEditor uri={diff} edits={edits} discovery={discovery} />
  );
  const active = vi.spyOn(workbench.editors, "active", "get");
  active.mockReturnValue("twigo://dev/object//v1/pods/default/other");
  const { rerender } = render(view(), { wrapper: inWorkbench(workbench) });
  expect(await screen.findByTestId("diff")).toBeTruthy();
  expect(answered()).toMatchObject({ shown: false });

  active.mockReturnValue(diff);
  rerender(view());
  expect(answered()).toMatchObject({ shown: true });
});

test("a diff tab under a maximized panel is the active editor but not on screen, so its preview is shown once the panel is restored", async () => {
  const { workbench, edits, uri } = await setupEdit(createFake(), "dev");
  await edits.previews.run(uri, {
    space: "dev",
    opened: null,
    text: edits.copies.get(uri)?.text ?? "",
  });
  const diff = diffUri({ kind: "apply", editor: uri });
  const discovery = new Discovery(workbench);
  const view = (covered: boolean) => (
    <EditorShownContext.Provider value={!covered}>
      <DiffEditor uri={diff} edits={edits} discovery={discovery} />
    </EditorShownContext.Provider>
  );
  vi.spyOn(workbench.editors, "active", "get").mockReturnValue(diff);
  const { rerender } = render(view(true), { wrapper: inWorkbench(workbench) });
  expect(await screen.findByTestId("diff")).toBeTruthy();
  const keys = () => editLookup(workbench.keys, edits, uri);
  expect(edits.previews.get(uri)).toMatchObject({ shown: false });
  expect(keys()("edit.applicable")).toBe(false);

  rerender(view(false));
  expect(edits.previews.get(uri)).toMatchObject({ shown: true });
  expect(keys()("edit.applicable")).toBe(true);
});

test("the diff against the server follows the object itself, which nothing else has open", async () => {
  const fake = createFake();
  serving(fake, {
    "auth-api-1a4uyl1-r2bkk": pod("auth-api-1a4uyl1-r2bkk", "2"),
  });
  const workbench = await testWorkbench(fake);
  workbench.keys.registry.register(EDIT_KEYS);
  const edits = createEdits(workbench);
  const discovery = new Discovery(workbench);
  edits.copies.edit(POD, "kind: Pod\n", {
    space: "prod-eu",
    base: JSON.stringify({
      apiVersion: "v1",
      kind: "Pod",
      metadata: { name: "auth-api-1a4uyl1-r2bkk", resourceVersion: "1" },
      spec: { containers: [{ name: "as-opened" }] },
    }),
    lock: "1",
  });
  expect(edits.copies.live(POD)).toBeUndefined();
  render(
    <DiffEditor
      uri={diffUri({ kind: "server", editor: POD })}
      edits={edits}
      discovery={discovery}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  const diff = (await screen.findByTestId("diff")).textContent;
  expect(diff).toContain("as-opened");
  expect(diff).toContain("name: auth-api-1a4uyl1-r2bkk");
  expect(diff.split("---\n")[1]).not.toContain("as-opened");
});

test("the diff against the server tells the working copy what it read, so that Keep mine locks to what the diff shows", async () => {
  const fake = createFake();
  serving(fake, {
    "auth-api-1a4uyl1-r2bkk": pod("auth-api-1a4uyl1-r2bkk", "2", {
      nodeName: "node-2",
    }),
  });
  const workbench = await testWorkbench(fake);
  workbench.keys.registry.register(EDIT_KEYS);
  const edits = createEdits(workbench);
  const discovery = new Discovery(workbench);
  const older = pod("auth-api-1a4uyl1-r2bkk");
  edits.copies.edit(POD, "kind: Pod\n", {
    space: "prod-eu",
    base: older,
    lock: "1",
  });
  edits.copies.see(POD, older, false);
  render(
    <DiffEditor
      uri={diffUri({ kind: "server", editor: POD })}
      edits={edits}
      discovery={discovery}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  const diff = (await screen.findByTestId("diff")).textContent;
  await waitFor(() => {
    expect(edits.copies.live(POD)).not.toBe(older);
  });
  const seen = edits.copies.live(POD);
  expect(diff.split("---\n")[1]).toBe(yamlOfJson(seen ?? ""));
  expect(edits.copies.serverChanged(POD)).toBe(true);

  edits.copies.keepMine(POD);
  expect(edits.copies.get(POD)).toMatchObject({
    lock: resourceVersionOf(seen ?? ""),
    locked: seen,
  });
  expect(edits.copies.serverChanged(POD)).toBe(false);
});

test("the diff against the server offers Reload and Keep mine, and no Compare, which is where it is", async () => {
  const fake = createFake();
  serving(fake, { settings: JSON.stringify(base) });
  const { workbench, edits, discovery, uri } = await setupEdit(fake, "dev");
  render(
    <DiffEditor
      uri={diffUri({ kind: "server", editor: uri })}
      edits={edits}
      discovery={discovery}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  await screen.findByTestId("diff");
  expect(
    screen.getAllByRole("button").map((button) => button.textContent.trim()),
  ).toEqual(["Reload", "Keep mine"]);
});

test("the diffs of the editor area name their sides by what they hold", async () => {
  const fake = createFake();
  serving(fake, { settings: JSON.stringify(base) });
  const { workbench, edits, discovery, uri } = await setupEdit(fake, "dev");
  render(
    <DiffEditor
      uri={diffUri({ kind: "server", editor: uri })}
      edits={edits}
      discovery={discovery}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  const server = await screen.findByTestId("diff");
  expect(server.dataset.originalLabel).toBe("As you opened it");
  expect(server.dataset.modifiedLabel).toBe("On the server now");
  cleanup();

  await shown(
    diffUri({
      kind: "objects",
      space: "prod-eu",
      left: POD,
      right: POD.replace("r2bkk", "x"),
    }),
  );
  const objects = await screen.findByTestId("diff");
  expect(objects.dataset.originalLabel).toBe("auth/auth-api-1a4uyl1-r2bkk");
  expect(objects.dataset.modifiedLabel).toBe("auth/auth-api-1a4uyl1-x");
});

test("comparing objects says when one cannot be read, and that a Secret's values are hidden", async () => {
  await shown(
    diffUri({
      kind: "objects",
      space: "prod-eu",
      left: POD,
      right: NOT_RECORDED,
    }),
  );
  expect(await screen.findByText("Nothing to compare")).toBeTruthy();
  const missing = screen.getByText(/auth\/limits: Could not load the object/);
  expect(carriesCode(missing, "object.not-listed")).toBe(true);
  expect(screen.queryByRole("status")).toBeNull();
  expect(screen.queryByText(/Both as they are/)).toBeNull();
  cleanup();

  await shown(
    diffUri({
      kind: "objects",
      space: "prod-eu",
      left: SECRET,
      right: OTHER_SECRET,
    }),
  );
  expect(await screen.findByTestId("diff")).toBeTruthy();
  expect(screen.getByText(/Both as they are on the server/)).toBeTruthy();
  expect(
    screen.getByText(
      /values are hidden, as their sizes: values of the same size may still differ/,
    ),
  ).toBeTruthy();
  cleanup();

  await shown(
    diffUri({
      kind: "objects",
      space: "prod-eu",
      left: POD,
      right: POD.replace("r2bkk", "x"),
    }),
  );
  await screen.findByTestId("diff");
  expect(screen.queryByText(/values are hidden/)).toBeNull();
});
