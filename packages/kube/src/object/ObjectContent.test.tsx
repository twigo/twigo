import { createRef } from "react";
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import {
  INITIAL_OBJECT,
  type ObjectSnapshot,
  type Related,
} from "@twigo/protocol";
import { ObjectContent, RelatedView } from "./ObjectContent";
import { PageStates } from "./pageStates";

const PAGE = {
  pages: new PageStates(),
  scroller: createRef<HTMLDivElement>(),
  uri: "twigo://test/object",
  object: "a",
  address: "twigo://test/object",
};

afterEach(() => {
  cleanup();
});

const FORBIDDEN = {
  code: "server.forbidden",
  kind: "forbidden",
  message: "You may not list secrets.",
} as const;

function related(rest: Partial<Related> = {}, clusterScoped = false) {
  const view = {
    owners: [],
    owned: [],
    unavailable: [],
    listed: true,
    ...rest,
  };
  return (
    <RelatedView
      related={view}
      clusterScoped={clusterScoped}
      onOpen={() => undefined}
    />
  );
}

const owns = () => screen.getByRole("region", { name: "Owns" });

test("what was read stands beside each kind that was not, with why", () => {
  const target = {
    group: "apps",
    version: "v1",
    kind: "Deployment",
    namespace: "a",
    name: "web",
  };
  render(
    related({
      owned: [{ target, controller: true }],
      unavailable: [{ group: "", kind: "Secret", error: FORBIDDEN }],
    }),
  );
  expect(within(owns()).getByRole("button", { name: "web" })).toBeTruthy();
  expect(owns().textContent).toContain("Secret You may not list secrets.");
  expect(within(owns()).queryByText("None")).toBeNull();
});

test("what a cluster-scoped object owns says its namespace, which tells two of one name apart", () => {
  const inNamespace = (namespace: string) => ({
    target: {
      group: "apps",
      version: "v1",
      kind: "Deployment",
      namespace,
      name: "web",
    },
    controller: false,
  });
  const owned = [inNamespace("a"), inNamespace("b")];
  const { rerender } = render(related({ owned }, true));
  const rows = () =>
    within(owns())
      .getAllByRole("listitem")
      .map((row) => row.textContent.trim());
  expect(rows()).toEqual(["Deployment web a", "Deployment web b"]);
  rerender(related({ owned: owned.slice(0, 1) }));
  expect(rows()).toEqual(["Deployment web"]);
});

test("an object owns none only once each kind it may own was read", () => {
  const { rerender } = render(related({ listed: false }));
  expect(owns().querySelector("[aria-busy]")).not.toBeNull();
  expect(within(owns()).queryByText("None")).toBeNull();
  rerender(related());
  expect(owns().querySelector("[aria-busy]")).toBeNull();
  expect(within(owns()).getByText("None")).toBeTruthy();
});

const deleted: ObjectSnapshot = {
  ...INITIAL_OBJECT,
  status: { state: "ready" },
  exists: false,
};

function yamlOf(snapshot: ObjectSnapshot, kept?: boolean) {
  render(
    <ObjectContent
      {...PAGE}
      tab="yaml"
      space="dev"
      states={{} as never}
      kind="apps/deployments"
      snapshot={snapshot}
      values={{} as never}
      yaml={() => <p>the live editor</p>}
      {...(kept && {
        kept: (problem: { title: string; body: string } | undefined) => (
          <p>
            the edit stays{problem && `: ${problem.title}. ${problem.body}`}
          </p>
        ),
      })}
      onOpen={() => undefined}
      onEvents={() => undefined}
    />,
  );
}

test("an object that is gone, cannot be read or has yet to come leaves its edit reachable when it has one", () => {
  const unreadable: Record<string, ObjectSnapshot> = {
    "not found": deleted,
    error: {
      ...INITIAL_OBJECT,
      status: {
        state: "error",
        error: {
          code: "connect.other",
          kind: "unavailable",
          message: "no route to host",
        },
      },
    },
    forbidden: {
      ...INITIAL_OBJECT,
      status: { state: "forbidden", verb: "get", resource: "deployments" },
    },
    connecting: {
      ...INITIAL_OBJECT,
      status: { state: "connecting" },
      exists: false,
    },
  };
  for (const [why, snapshot] of Object.entries(unreadable)) {
    yamlOf(snapshot, true);
    expect(screen.getByText(/the edit stays/).textContent, why).toContain(
      "the edit stays",
    );
    cleanup();
    yamlOf(snapshot);
    expect(screen.queryByText(/the edit stays/), why).toBeNull();
    cleanup();
  }
  yamlOf(deleted, true);
  expect(
    screen.getByText(/The object does not exist\. It is gone/),
  ).toBeTruthy();
  cleanup();
  yamlOf(deleted);
  expect(screen.getByText("The object does not exist")).toBeTruthy();
});
