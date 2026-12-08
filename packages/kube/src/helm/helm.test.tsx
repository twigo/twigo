import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { GitCompare, History } from "lucide-react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError } from "@twigo/protocol";
import {
  createFake,
  firstBatch,
  listBatch,
  releaseBatch,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { mountKube, openList } from "../../test/fake";
import {
  HELM_COLUMNS,
  RELEASES,
  releaseList,
  releaseRow,
  releasing,
  REVEAL_QUESTION,
} from "../../test/helm";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { diffUri, helmUri } from "../uri";
import { helmCommand } from "./commands";
import { isQuiet, statusTone } from "./status";
import { ReleaseStates } from "./states";

vi.mock("../edit/DiffView", () => ({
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
    <div
      data-testid="diff"
      data-original={original}
      data-modified={modified}
      data-original-label={originalLabel}
      data-modified-label={modifiedLabel}
    />
  ),
}));

withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const rows = () => screen.getAllByRole("row").slice(1);
const cellOf = (row: HTMLElement | undefined, column: string) =>
  row?.querySelector(`[data-column="${column}"]`)?.textContent ?? "";
const rowOf = (name: string, namespace: string) => {
  const found = rows().find(
    (row) =>
      cellOf(row, "Name") === name && cellOf(row, "Namespace") === namespace,
  );
  if (!found) throw new Error(`no row ${namespace}/${name}`);
  return found;
};

async function listed(batch = releaseList(), fake: FakeBackend = createFake()) {
  await openList(fake, "twigo://prod-eu/helm-list");
  act(() => {
    fake.stream("helm_list_subscribe").push(batch);
  });
  await settle(4);
  return fake;
}

test("the list draws each release as a row of Helm's columns, and says why one cannot be read in place of its status", async () => {
  await listed();
  const headers = screen
    .getAllByRole("columnheader")
    .map((header) => header.textContent);
  expect(headers).toEqual(
    expect.arrayContaining([
      "Name",
      "Namespace",
      "Revision",
      "Status",
      "Chart",
      "App Version",
      "Updated",
    ]),
  );
  expect(headers).not.toContain("Problem");
  expect(rows()).toHaveLength(6);
  const alpha = rowOf("alpha", "payments");
  expect(cellOf(alpha, "Revision")).toBe("2");
  expect(cellOf(alpha, "Status")).toBe("deployed");
  expect(cellOf(alpha, "Chart")).toBe("demo-0.1.0");
  expect(cellOf(rowOf("epsilon", "payments"), "Status")).toBe("failed");
  const unreadable = cellOf(rowOf("trunc", "auth"), "Status");
  expect(unreadable).toBe("Truncated");
  expect(document.body.textContent).not.toContain("helm.truncated");
});

test("a pending status is cut at its last dash where its column narrows: the tail stays whole, and the word is in its tooltip", async () => {
  await listed();
  const word = within(rowOf("stuck", "auth")).getByTitle("pending-upgrade");
  const [head, tail] = [...word.children];
  expect(head?.textContent).toBe("pending-");
  expect(head?.className).toContain("truncate");
  expect(tail?.textContent).toBe("upgrade");
  expect(tail?.className).toContain("shrink-0");
});

test("a release whose request failed keeps the label's status and tone, with a mark that says the request failed", async () => {
  const failing = ["payments/alpha", "payments/epsilon"];
  await listed(
    releaseList(
      RELEASES.map((release) =>
        releaseRow(
          release,
          failing.includes(`${release.namespace}/${release.name}`)
            ? "server.forbidden"
            : release.latest.problem,
        ),
      ),
    ),
  );
  for (const [name, status] of [
    ["alpha", "deployed"],
    ["epsilon", "failed"],
  ] as const) {
    const row = rowOf(name, "payments");
    expect(cellOf(row, "Status")).toBe(status);
    const mark = within(row).getByRole("img", {
      name: "Could not fetch this release's latest revision",
    });
    expect(mark.closest('[data-column="Status"]')).not.toBeNull();
    expect(mark.parentElement?.title).toContain(
      "could not fetch this release's latest revision (server.forbidden)",
    );
  }
  expect(rowOf("alpha", "payments").dataset.tone).toBeUndefined();
  expect(rowOf("epsilon", "payments").dataset.tone).toBe("error");
});

test("a release that cannot be read counts as failing in the health filter and the status bar, and its filter shows it", async () => {
  const fake = await listed();
  const health = (name: string) =>
    screen.getByRole("button", { name: new RegExp(`^${name}`) });
  expect(health("Failing").textContent).toBe("Failing2");
  expect(health("Healthy").textContent).toBe("Healthy3");
  expect(screen.getByText("2 failing")).toBeTruthy();
  expect(screen.getByText("6 Helm releases")).toBeTruthy();
  fireEvent.click(health("Failing"));
  await settle(4);
  expect(fake.requests("list_set_view")).toHaveLength(1);
  const failing = RELEASES.filter(
    ({ name }) => name === "epsilon" || name === "trunc",
  ).map(({ namespace, name }) => `prod-eu/${namespace}/${name}`);
  act(() => {
    fake.stream("helm_list_subscribe").push(
      listBatch({
        total: failing.length,
        window: { start: 0, ids: failing },
      }),
    );
  });
  await settle(4);
  expect(
    rows()
      .map((row) => cellOf(row, "Name"))
      .sort(),
  ).toEqual(["epsilon", "trunc"]);
});

test("a refused list names the Secrets Helm keeps its releases in, and offers to choose namespaces", async () => {
  await listed(
    firstBatch(HELM_COLUMNS, [], {
      status: { state: "forbidden", verb: "list", resource: "secrets" },
    }),
  );
  expect(document.body.textContent).toContain(
    "These credentials may not list Secrets in every namespace at once, which Helm keeps its releases in.",
  );
  expect(
    screen.getByRole("button", { name: "Choose namespaces" }),
  ).toBeTruthy();
});

test("a release's page says what Helm wrote of a failed revision, whole only after a Reveal that Hide takes back", async () => {
  const fake = createFake();
  releasing(fake);
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(
      helmUri({ space: "prod-eu", namespace: "payments", name: "epsilon" }),
    );
  });
  await settle(8);
  expect(
    screen.getByRole("region", { name: "Helm release epsilon" }),
  ).toBeTruthy();
  expect(document.body.textContent).toContain("Revision 2 failed");
  expect(document.body.textContent).toContain("<hidden>");
  expect(document.body.textContent).not.toContain("ZXBzaWxvbi1w");

  fireEvent.click(
    screen.getByRole("button", { name: "Reveal the description" }),
  );
  await settle(3);
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain(REVEAL_QUESTION);
  fireEvent.click(screen.getByRole("button", { name: "Reveal" }));
  await settle(4);
  expect(document.body.textContent).toContain("ZXBzaWxvbi1w");
  expect(document.body.textContent).not.toContain("<hidden>");

  fireEvent.click(screen.getByRole("button", { name: "Hide the description" }));
  await settle(2);
  expect(document.body.textContent).not.toContain("ZXBzaWxvbi1w");
  expect(document.body.textContent).toContain("<hidden>");
});

test("a revision Helm no longer keeps says so, and offers the latest", async () => {
  const fake = createFake();
  fake.reply("helm_release_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push(
        releaseBatch({
          revision: 9,
          latest: 2,
          problem: new IpcError(
            "helm.revision-gone",
            "revision 9 is no longer kept",
          ),
        }),
      );
    });
    return 1;
  });
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(
      helmUri({
        space: "prod-eu",
        namespace: "payments",
        name: "alpha",
        revision: 9,
      }),
    );
  });
  await settle(8);
  expect(document.body.textContent).toContain("Revision 9 is no longer kept");
  expect(screen.getByRole("button", { name: "Open revision 2" })).toBeTruthy();
});

test("a status is healthy, quiet, waiting or failing as Helm's words say, and a word Helm does not know warns", () => {
  expect(statusTone("deployed")).toBeUndefined();
  expect(statusTone("superseded")).toBeUndefined();
  expect(isQuiet("superseded")).toBe(true);
  expect(isQuiet("uninstalled")).toBe(true);
  expect(isQuiet("deployed")).toBe(false);
  expect(statusTone("failed")).toBe("error");
  expect(statusTone("unreadable")).toBe("error");
  for (const word of [
    "pending-install",
    "pending-upgrade",
    "pending-rollback",
    "uninstalling",
    "unknown",
    "something-new",
  ]) {
    expect(statusTone(word)).toBe("warn");
  }
});

test("what a person revealed belongs to one epoch of a view and goes with another, with the page leaving it, with the editor's close or with Hide, and History's marks belong to one life of the release", () => {
  const states = new ReleaseStates();
  const part = { kind: "notes" } as const;
  const answer = { part, value: "secret", binary: false };
  states.reveal("twigo://a/helm", 2, answer);
  expect([...states.shown("twigo://a/helm", 2).values()]).toEqual([answer]);
  expect(states.shown("twigo://a/helm", 3).size).toBe(0);
  expect(states.shown("twigo://b/helm", 2).size).toBe(0);
  states.hide("twigo://a/helm", 2, [JSON.stringify(part)]);
  expect(states.shown("twigo://a/helm", 2).size).toBe(0);

  states.reveal("twigo://a/helm", 2, answer);
  states.leave("twigo://a/helm", 2);
  expect(states.shown("twigo://a/helm", 2).size).toBe(0);
  states.reveal("twigo://a/helm", 2, answer);
  states.leave("twigo://a/helm", 3);
  expect(states.shown("twigo://a/helm", 2).size).toBe(1);
  states.closed("twigo://a/helm");
  expect(states.shown("twigo://a/helm", 2).size).toBe(0);

  states.mark("twigo://a/helm", 7, [1, 2], true);
  expect([...states.marks("twigo://a/helm", 7)]).toEqual([1, 2]);
  expect(states.marks("twigo://a/helm", 8).size).toBe(0);
  states.leave("twigo://a/helm", 7);
  expect([...states.marks("twigo://a/helm", 7)]).toEqual([1, 2]);
  states.closed("twigo://a/helm");
  expect(states.marks("twigo://a/helm", 7).size).toBe(0);
});

test("Copy helm Command prints what helm prints for the view shown, with the context and the namespace", () => {
  const release = { space: "prod-eu", namespace: "payments", name: "api" };
  const at = (tab: string, revision?: number) =>
    helmCommand(release, "prod-eu", tab, revision);
  expect(at("overview")).toBe(
    "helm status api --namespace payments --kube-context prod-eu",
  );
  expect(at("values", 4)).toBe(
    "helm get values api --namespace payments --kube-context prod-eu --revision 4",
  );
  expect(at("manifest", 4)).toContain("helm get manifest api");
  expect(at("history", 4)).toBe(
    "helm history api --namespace payments --kube-context prod-eu",
  );
});

async function compared() {
  const fake = createFake();
  releasing(fake);
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(
      diffUri({
        kind: "release",
        release: { space: "prod-eu", namespace: "payments", name: "alpha" },
        from: 1,
        to: 2,
        part: "values",
      }),
    );
  });
  await settle(6);
  const diff = screen.getByTestId("diff");
  const sides = {
    left: diff.dataset.original ?? "",
    right: diff.dataset.modified ?? "",
    names: [diff.dataset.originalLabel, diff.dataset.modifiedLabel],
    said: document.body.textContent,
  };
  cleanup();
  return sides;
}

test("a comparison says that a value that changed reads before in the older revision and after in the newer", async () => {
  const shown = await compared();
  expect(shown.said).toContain(
    "A value that changed reads “before” in the older revision and “after” in the newer.",
  );
  expect(shown.left).toContain("password: <16 bytes, before>");
  expect(shown.right).toContain("password: <16 bytes, after>");
});

test("a comparison names its sides by the revision and the part they hold", async () => {
  expect((await compared()).names).toEqual([
    "alpha r1 values",
    "alpha r2 values",
  ]);
});

test("a comparison of two revisions asks the core once, however often the editor area draws again", async () => {
  const fake = createFake();
  releasing(fake);
  const workbench = await mountKube(fake);
  const diff = diffUri({
    kind: "release",
    release: { space: "prod-eu", namespace: "payments", name: "alpha" },
    from: 1,
    to: 2,
    part: "values",
  });
  act(() => {
    workbench.editors.open(diff);
  });
  await settle(6);
  expect(fake.requests("helm_compare")).toHaveLength(1);
  for (const other of [
    "twigo://prod-eu/helm-list",
    "twigo://prod-eu/list/v1/pods",
  ]) {
    act(() => {
      workbench.editors.open(other, { preview: false });
    });
    await settle(6);
    act(() => {
      workbench.editors.open(diff);
    });
    await settle(6);
  }
  expect(fake.requests("helm_compare")).toHaveLength(1);
});

test("the commands that compare revisions take the compare icon, and the one that opens a revision History's", async () => {
  const { commands } = await mountKube();
  for (const id of [
    "k8s.helm.revision.compareWithPrevious",
    "k8s.helm.revision.compareWithCurrent",
    "k8s.helm.revisions.values",
    "k8s.helm.revisions.defaults",
    "k8s.helm.revisions.manifest",
  ]) {
    expect(commands.get(id)?.icon).toBe(GitCompare);
  }
  expect(commands.get("k8s.helm.revision.open")?.icon).toBe(History);
});
