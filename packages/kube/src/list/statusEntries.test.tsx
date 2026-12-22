import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type Parts,
  type PartState,
  type PodsJoin,
  type ViewState,
} from "@twigo/protocol";
import {
  createFake,
  listBatch,
  RESOURCES,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { answering, listed, pods, serving } from "../../test/cluster";
import { mountKube, openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { cellTone } from "../columns";
import { PODS } from "../kinds";
import { partsLine, unreadPods } from "./statusEntries";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const VERSION = "v1.33.4";
const CONNECTED = `Connected · ${VERSION}`;

function listing(): FakeBackend {
  const fake = serving(createFake());
  fake.reply("cluster_version", { gitVersion: VERSION });
  return fake;
}

const stating = (status: ViewState) =>
  answering(listing(), listBatch({ status }));

const withParts = (parts: Parts, status?: ViewState) =>
  answering(listing(), (query) => ({
    ...listed(query),
    ...(status && { status }),
    parts,
  }));

const AZURE = {
  command: "kubelogin",
  program: "/opt/homebrew/bin/kubelogin",
  args: ["get-token", "--login", "devicecode"],
  env: [],
  digest: "azure-prod-eu",
  signsIn: true,
};

test("the cluster's version comes once its credential does", async () => {
  const fake = createFake();
  let signedIn = false;
  fake.reply("context_auth_watch", { state: "untrusted", plugin: AZURE });
  fake.reply("exec_trust", null);
  fake.reply("context_sign_in", () => {
    signedIn = true;
    fake.stream("context_auth_watch").push({
      state: "plugin",
      plugin: AZURE,
      status: { state: "ready", expires: null },
    });
    return null;
  });
  fake.reply("cluster_version", () => {
    if (!signedIn) {
      throw new IpcError("credentials.untrusted", "the plugin is not trusted");
    }
    return { gitVersion: VERSION };
  });
  const workbench = await mountKube(fake);
  await act(() => workbench.credentials.start());
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(screen.queryByText(VERSION)).toBeNull();
  expect(screen.queryByText(CONNECTED)).toBeNull();

  const { auth } = workbench.credentials;
  if (auth.state !== "untrusted") throw new Error(auth.state);
  await act(() => workbench.credentials.trust(auth.plugin.digest));
  await act(() => vi.advanceTimersByTimeAsync(7000));
  expect(await screen.findByText(CONNECTED)).toBeTruthy();
});

const entry = (text: string) => screen.getByText(text).closest("[title]");

test("once its context reaches another cluster it reads the version of that one", async () => {
  const fake = listing();
  await openList(fake);
  expect(screen.queryByText(CONNECTED)).not.toBeNull();
  fake.reply("cluster_version", { gitVersion: "v1.38.0" });
  act(() => {
    const cluster = "https://other.example:6443";
    const watch = fake.stream("resources_watch");
    watch.push({ state: "pending", cluster });
    watch.push({ state: "ready", cluster, resources: [...RESOURCES] });
  });
  await settle(1);
  expect(screen.queryByText("Connected · v1.38.0")).not.toBeNull();
});

test("while connected it reads Connected and the version", async () => {
  await openList(listing());
  expect(entry(CONNECTED)?.getAttribute("title")).toBe(
    `Connected · Kubernetes ${VERSION}`,
  );
});

const HOME = "twigo://prod-eu/home";

test.each([
  ["the home", HOME],
  [
    "an object's page",
    "twigo://prod-eu/object//v1/pods/auth/auth-api-1a4uyl1-r2bkk",
  ],
  ["a list", "twigo://prod-eu/list/v1/pods"],
])(
  "with %s active, a connected space's cluster entry reads Connected and the version",
  async (_, uri) => {
    const workbench = await mountKube(serving(listing()));
    act(() => {
      workbench.editors.open(uri);
    });
    await settle();
    expect(workbench.editors.active).toBe(uri);
    expect(entry(CONNECTED)?.getAttribute("title")).toBe(
      `Connected · Kubernetes ${VERSION}`,
    );
  },
);

const inBar = (text: string) =>
  within(screen.getByRole("contentinfo")).getByText(text).closest("[title]");

test("with the home active, a space whose discovery has not answered says Connecting, and Connected with the version once it does", async () => {
  const fake = listing();
  fake.reply("resources_watch", () => null);
  const workbench = await mountKube(fake);
  expect(workbench.editors.active).toBe(HOME);
  const connecting = inBar("Connecting");
  expect(connecting?.getAttribute("title")).toBe(
    `Connecting · Kubernetes ${VERSION}`,
  );
  expect(
    connecting?.querySelector(
      ".shadow-\\[inset_0_0_0_1\\.5px_var\\(--warn\\)\\]",
    ),
  ).not.toBeNull();

  act(() => {
    fake.stream("resources_watch").push({
      state: "ready",
      cluster: "https://prod-eu.example:6443",
      resources: [...RESOURCES],
    });
  });
  await settle();
  expect(inBar(CONNECTED)?.getAttribute("title")).toBe(
    `Connected · Kubernetes ${VERSION}`,
  );
  expect(
    within(screen.getByRole("contentinfo")).queryByText("Connecting"),
  ).toBeNull();
});

test("with the home active, a space whose discovery failed says why in the word a failed list does, with the error in its tooltip", async () => {
  const fake = listing();
  fake.reply("resources_watch", (_space, stream) => {
    stream.push({
      state: "failed",
      error: wire(
        "connect.refused",
        "The cluster refused the connection: Connection refused (os error 61)",
      ),
    });
    return null;
  });
  const workbench = await mountKube(fake);
  expect(workbench.editors.active).toBe(HOME);
  const failed = inBar("Unreachable");
  expect(failed?.getAttribute("title")).toBe(
    [
      `Unreachable · Kubernetes ${VERSION}`,
      "The cluster refused the connection: Connection refused (os error 61)",
      "connect.refused",
    ].join("\n"),
  );
  expect(failed?.querySelector(".bg-error")).not.toBeNull();
});

test("a list in a worse state than its space says so while it is active, and the space reads Connected again once another editor is", async () => {
  const workbench = await mountKube(
    answering(listing(), listBatch({ status: { state: "stale" } })),
  );
  act(() => {
    workbench.editors.open("twigo://prod-eu/list/v1/pods");
  });
  await settle();
  expect(entry("No updates · reconnecting")?.getAttribute("title")).toBe(
    `Reconnecting · Kubernetes ${VERSION}`,
  );
  act(() => {
    workbench.editors.open(HOME);
  });
  await settle();
  expect(entry(CONNECTED)?.getAttribute("title")).toBe(
    `Connected · Kubernetes ${VERSION}`,
  );
});

test.each([
  [{ state: "queued" }, "Waiting for a stream slot", "Waiting"],
  [{ state: "connecting" }, "Connecting…", "Connecting"],
  [{ state: "syncing", loaded: 1850 }, "Loading · 1,850", "Syncing"],
  [{ state: "stale" }, "No updates · reconnecting", "Reconnecting"],
  [{ state: "relisting" }, CONNECTED, "Connected"],
] as const)(
  "a %o list's cluster entry reads %s",
  async (status, text, connection) => {
    await openList(stating(status));
    expect(entry(text)?.getAttribute("title")).toBe(
      `${connection} · Kubernetes ${VERSION}`,
    );
  },
);

test.each([
  [
    { state: "forbidden", verb: "list", resource: "pods" },
    "Forbidden",
    "You may not list pods.",
  ],
  [
    { state: "unauthorized" },
    "Unauthorized",
    "The cluster does not accept the credentials.",
  ],
] as const)(
  "a %o list's cluster entry reads %s, and its tooltip carries the refusal's message",
  async (status, text, message) => {
    await openList(stating(status));
    const title = entry(text)?.getAttribute("title") ?? "";
    expect(title.split("\n")[0]).toBe(`${text} · Kubernetes ${VERSION}`);
    expect(title).toContain(message);
  },
);

test("a part that cannot connect names its cause in the parts' tooltip", () => {
  const cause = {
    code: "connect.certificate",
    kind: "unavailable",
    message: "The server's certificate is not trusted",
  } as const;
  const line = partsLine({
    count: 2,
    unready: [
      {
        part: { kind: "namespace", name: "team-a" },
        state: { state: "connecting", cause },
        shown: false,
      },
    ],
    omitted: 0,
  });
  expect(line?.tooltip).toBe("team-a: connecting · certificate not trusted");

  const broken = partsLine({
    count: 2,
    unready: [
      {
        part: { kind: "namespace", name: "team-c" },
        state: {
          state: "stale",
          cause: { ...cause, code: "connect.lost", message: "lost" },
        },
        shown: false,
      },
    ],
    omitted: 0,
  });
  expect(broken?.tooltip).toBe("team-c: connecting · connection lost");
});

test("the status bar counts the active list's rows", async () => {
  await openList(listing());
  expect(screen.getByText("5,000 pods")).toBeTruthy();
});

const aloneIn = (fake: FakeBackend) =>
  answering(fake, (query) => {
    const all = listed(query);
    const [first] = all.upserts;
    const kept = first ? [first] : [];
    return {
      ...all,
      total: kept.length,
      window: { start: 0, ids: kept.map(({ id }) => id) },
      upserts: kept,
    };
  });

test("a list of one row counts it by the resource's singular", async () => {
  await openList(
    aloneIn(listing()),
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  expect(screen.getByText("1 deployment")).toBeTruthy();
  expect(screen.queryByText("1 deployments")).toBeNull();
});

test("a list of one row counts it by the words of the title of the kind discovery serves, whichever version it serves", async () => {
  const fake = aloneIn(listing());
  fake.reply("resources_watch", (id, stream) => {
    stream.push({
      state: "ready",
      cluster: `https://${id}.example:6443`,
      resources: RESOURCES.map((resource) =>
        resource.gvr.resource === "deployments"
          ? {
              ...resource,
              kind: "StatefulSet",
              gvr: { ...resource.gvr, version: "v1beta1" },
            }
          : resource,
      ),
    });
    return null;
  });
  await openList(fake, "twigo://prod-eu/list/apps/v1/deployments");
  expect(screen.getByText("1 stateful set")).toBeTruthy();
});

const MAY_LIST: Parts = { count: 1, omitted: 11, unready: [] };

test("a list of all namespaces that leaves some out says how many it reads of how many there are, quietly", async () => {
  await openList(withParts(MAY_LIST));
  await settle(30);
  const cluster = entry("1 of 12 namespaces");
  expect(cluster?.getAttribute("title")).toBe(
    [
      "Pods in the 1 namespace these credentials may list; 11 others are left out",
      `Connected · Kubernetes ${VERSION}`,
    ].join("\n"),
  );
  expect(cluster?.className).toContain("text-quiet");
  expect(screen.queryByText(CONNECTED)).toBeNull();
});

test("a list of all namespaces says connecting while the core works out which it reads, with no refusal and no count of one, and then how many it reads", async () => {
  const fake = listing();
  await openList(fake);
  const list = fake.stream("list_subscribe");
  act(() => {
    list.push(
      listBatch({
        status: { state: "connecting" },
        parts: { count: 1, omitted: 0, unready: [] },
      }),
    );
  });
  await settle(10);
  expect(screen.getAllByText("Connecting…").length).toBeGreaterThan(0);
  expect(screen.queryByText(/Forbidden|may not list/)).toBeNull();
  expect(screen.queryByText(/ of \d+ namespaces$/)).toBeNull();

  act(() => {
    list.push({ ...listed(list.request), parts: MAY_LIST });
  });
  await settle(30);
  expect(entry("1 of 12 namespaces")).toBeTruthy();
  expect(screen.queryByText("Connecting…")).toBeNull();
});

test("a selection, which leaves none out, keeps the cluster's version", async () => {
  await openList(
    withParts({ count: 1, omitted: 0, unready: [] }),
    "twigo://prod-eu/list/v1/pods?ns=default",
  );
  await settle(30);
  expect(entry(CONNECTED)?.className).not.toContain("text-quiet");
  expect(screen.queryByText(/ of \d+ namespaces$/)).toBeNull();
});

const statusOf = (row: HTMLElement) =>
  row.querySelector('[data-column="Status"]')?.textContent ?? "";
const pressed = () =>
  screen
    .getAllByRole("button", { pressed: true })
    .map((button) => button.textContent);

test.each([
  [
    "failing",
    "error",
    "Failing",
    ["CrashLoopBackOff", "ImagePullBackOff", "Error"],
  ],
  ["pending", "warn", "Pending", ["Pending", "ContainerCreating"]],
] as const)(
  "the %s count is an entry whose click shows only those rows",
  async (name, tone, title, statuses) => {
    const fake = listing();
    await openList(fake);
    const count = screen.getByRole("button", {
      name: new RegExp(`^[\\d,]+ ${name}$`),
    });
    fireEvent.click(count);
    await settle();
    expect(fake.requests("list_set_view").slice(-1)[0]).toMatchObject({
      values: { column: "Status" },
    });
    const shown = Number(count.textContent.split(" ")[0]?.replace(/,/g, ""));
    const kept = pods(shown, { statuses });
    const first = kept.slice(0, 40);
    act(() => {
      fake.stream("list_subscribe").push(
        listBatch({
          total: shown,
          window: { start: 0, ids: first.map(({ id }) => id) },
          upserts: first,
        }),
      );
    });
    await settle();
    expect(pressed()).toEqual([expect.stringMatching(`^${title}`)]);
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows.length).toBeGreaterThan(0);
    expect(
      rows.filter((row) => cellTone(PODS, "Status", statusOf(row)) !== tone),
    ).toEqual([]);
    expect(
      screen.getByText(
        new RegExp(`^${count.textContent.split(" ")[0] ?? ""} pods$`),
      ),
    ).toBeTruthy();
  },
);

test("a list that reads no pods says why in the tooltip of its rows, and the health it counts only names its values", async () => {
  const tooltips = async (joined: PodsJoin | undefined) => {
    await openList(
      answering(listing(), (query) => ({
        ...listed(query),
        ...(joined && { joined }),
      })),
    );
    const count = screen.getByRole("button", { name: /^[\d,]+ failing$/ });
    const rows = screen.getByText(/^[\d,]+ pods$/);
    const titles = [
      count.getAttribute("title"),
      (rows.closest("[title]") ?? rows).getAttribute("title"),
    ];
    cleanup();
    return titles;
  };
  const names = "CrashLoopBackOff, ImagePullBackOff, Error";
  expect(await tooltips(undefined)).toEqual([names, null]);
  expect(await tooltips({ state: "read" })).toEqual([names, null]);
  expect(await tooltips({ state: "pastShare" })).toEqual([
    names,
    "Pods were not read: the list reads more namespaces than its share of the cluster's watches.",
  ]);
});

test("a list that reads no pods says so in the tooltip of its rows even where it counts nothing failing", async () => {
  const tooltip = async (joined: PodsJoin | undefined) => {
    await openList(
      answering(listing(), (query) => ({
        ...listed(query),
        ...(joined && { joined }),
      })),
      "twigo://prod-eu/list/apps/v1/deployments",
    );
    const rows = screen.getByText(/^[\d,]+ deployments$/);
    const title = (rows.closest("[title]") ?? rows).getAttribute("title");
    cleanup();
    return title;
  };
  expect(await tooltip(undefined)).toBeNull();
  expect(await tooltip({ state: "read" })).toBeNull();
  expect(await tooltip({ state: "pastShare" })).toBe(
    "Pods were not read: the list reads more namespaces than its share of the cluster's watches.",
  );
});

test("pods the cluster refused are named by its words", () => {
  const error = new IpcError("server.forbidden", "You may not list pods.");
  expect(unreadPods({ state: "refused", error })).toBe(
    "Pods were not read: You may not list pods. · server.forbidden",
  );
  expect(
    unreadPods({ state: "refusedIn", namespaces: ["b", "c"], error }),
  ).toBe(
    "Pods of b, c were not read: You may not list pods. · server.forbidden",
  );
  expect(unreadPods(null)).toBeUndefined();
});

const FORBIDDEN: ViewState = {
  state: "forbidden",
  verb: "watch",
  resource: "pods",
};

const part = (name: string, state: ViewState, shown = false): PartState => ({
  part: { kind: "namespace", name },
  state,
  shown,
});

const of22 = (...unready: PartState[]): Parts => ({
  count: 22,
  unready,
  omitted: 0,
});

const of3 = (...unready: PartState[]): Parts => ({
  count: 3,
  unready,
  omitted: 0,
});

test.each([
  [
    "a forbidden part",
    of22(part("team-b", FORBIDDEN)),
    "Forbidden · 1 of 22 namespaces",
    "error",
    "team-b: You may not watch pods. · server.forbidden",
  ],
  [
    "a part in error",
    of22(
      part("team-b", {
        state: "error",
        error: {
          code: "connect.other",
          kind: "unavailable",
          message: "connection refused",
        },
      }),
    ),
    "Unreachable · 1 of 22 namespaces",
    "error",
    "team-b: connection refused · connect.other",
  ],
  [
    "parts that wait for a stream with no rows",
    of22(
      part("team-x", { state: "queued" }),
      part("team-y", { state: "queued" }),
    ),
    "Waiting for a stream slot · 2 of 22 namespaces",
    "warn",
    "team-x, team-y: no rows yet",
  ],
  [
    "a part that waits for a stream with its rows",
    of22(part("team-x", { state: "queued" }, true)),
    "Waiting for a stream slot · 1 of 22 namespaces",
    "warn",
    "team-x: rows as last listed",
  ],
  [
    "parts that sync",
    of22(
      part("team-a", { state: "syncing", loaded: 1000 }),
      part("team-b", { state: "syncing", loaded: 600 }),
      part("team-c", { state: "syncing", loaded: 250 }),
    ),
    "Loading · 1,850 · 3 of 22 namespaces",
    "warn",
    "team-a (1,000), team-b (600), team-c (250): loading",
  ],
  [
    "parts that connect and parts that sync",
    of22(
      part("team-a", { state: "connecting" }),
      part("team-b", { state: "syncing", loaded: 1200 }),
      part("team-c", { state: "syncing", loaded: 650 }),
    ),
    "Loading · 1,850 · 3 of 22 namespaces",
    "warn",
    "team-a: connecting\nteam-b (1,200), team-c (650): loading",
  ],
  [
    "parts that all connect",
    of22(
      part("team-a", { state: "connecting" }),
      part("team-b", { state: "connecting" }),
    ),
    "Connecting… · 2 of 22 namespaces",
    "warn",
    "team-a, team-b: connecting",
  ],
  [
    "a part without updates",
    of22(part("team-c", { state: "stale" }, true)),
    "No updates · reconnecting · 1 of 22 namespaces",
    "warn",
    "team-c: no updates, reconnecting",
  ],
  [
    "a part whose first list broke off",
    of22(part("team-c", { state: "stale" })),
    "Connecting… · 1 of 22 namespaces",
    "warn",
    "team-c: connecting",
  ],
  [
    "a part that relists",
    of22(part("team-c", { state: "relisting" }, true)),
    "Relisting… · 1 of 22 namespaces",
    "ok",
    "team-c: relisting",
  ],
] as const)(
  "%s says its words and tone and names its parts",
  (_, parts, text, tone, tooltip) => {
    expect(partsLine(parts)).toEqual({ text, tone, tooltip });
  },
);

test("several kinds of trouble: the worst leads and the tooltip lists the rest, the worst first", () => {
  expect(
    partsLine(
      of22(
        part("team-c", { state: "stale" }, true),
        part("team-x", { state: "queued" }),
        part("team-b", FORBIDDEN),
        part("team-d", FORBIDDEN),
      ),
    ),
  ).toEqual({
    text: "Forbidden · 2 of 22 namespaces",
    tone: "error",
    tooltip: [
      "team-b, team-d: You may not watch pods. · server.forbidden",
      "team-x: no rows yet",
      "team-c: no updates, reconnecting",
    ].join("\n"),
  });
});

test("a part of a kind the webview does not know is counted and not named", () => {
  const unknown = {
    part: { kind: "column", column: "Usage" },
    state: { state: "queued" },
    shown: false,
  } as unknown as PartState;
  expect(
    partsLine(of22(part("team-x", { state: "queued" }), unknown))?.tooltip,
  ).toBe("team-x and 1 more: no rows yet");
  expect(partsLine(of22(unknown))?.tooltip).toBe("1 part: no rows yet");
});

test("a list of one part, or with every part ready, says nothing of its parts", () => {
  expect(
    partsLine({ count: 1, unready: [part("team-b", FORBIDDEN)], omitted: 0 }),
  ).toBeUndefined();
  expect(partsLine({ count: 22, unready: [], omitted: 0 })).toBeUndefined();
});

const OWN = "twigo://prod-eu/list/v1/pods?ns=auth,default,payments";

test("a list that has the rows of one namespace says the others are refused, in the cluster entry", async () => {
  await openList(
    withParts(of3(part("auth", FORBIDDEN), part("payments", FORBIDDEN))),
    OWN,
  );
  await act(() => vi.advanceTimersByTimeAsync(1500));
  const forbidden = entry("Forbidden · 2 of 3 namespaces");
  expect(forbidden?.getAttribute("title")).toBe(
    `auth, payments: You may not watch pods. · server.forbidden\nKubernetes ${VERSION}`,
  );
  expect(screen.queryByText("Access denied")).toBeNull();
  expect(screen.getAllByRole("row").length).toBeGreaterThan(1);
});

test("a list whose only namespace that may be read is still loading is no denial yet", async () => {
  await openList(
    withParts(
      of3(
        part("auth", FORBIDDEN),
        part("default", { state: "connecting" }),
        part("payments", FORBIDDEN),
      ),
      { state: "connecting" },
    ),
    OWN,
  );
  expect(screen.queryByText("Access denied")).toBeNull();
  expect(screen.queryByRole("grid")).not.toBeNull();
});

test("a list in which every namespace is refused is replaced by the denial", async () => {
  await openList(
    withParts(
      {
        count: 2,
        omitted: 0,
        unready: [part("auth", FORBIDDEN), part("payments", FORBIDDEN)],
      },
      FORBIDDEN,
    ),
    "twigo://prod-eu/list/v1/pods?ns=auth,payments",
  );
  expect(screen.getByText("Access denied")).toBeTruthy();
  expect(
    entry("Forbidden · 2 of 2 namespaces")?.getAttribute("title"),
  ).toContain("auth, payments: You may not watch pods. · server.forbidden");
});

test("a list whose last namespaces wait for a stream shows the rows it has and says so", async () => {
  await openList(
    withParts({
      count: 5,
      omitted: 0,
      unready: [
        part("payments", { state: "queued" }, true),
        part("search", { state: "queued" }),
      ],
    }),
    "twigo://prod-eu/list/v1/pods?ns=auth,default,ledger,payments,search",
  );
  await act(() => vi.advanceTimersByTimeAsync(1500));
  expect(
    entry("Waiting for a stream slot · 2 of 5 namespaces")?.getAttribute(
      "title",
    ),
  ).toBe(
    `payments: rows as last listed\nsearch: no rows yet\nKubernetes ${VERSION}`,
  );
  expect(screen.getAllByRole("row").length).toBeGreaterThan(1);
});

test("a list of one part says what its part waits for, not that its updates stopped", async () => {
  await openList(
    withParts(
      {
        count: 1,
        omitted: 0,
        unready: [
          {
            part: { kind: "cluster" },
            state: { state: "queued" },
            shown: true,
          },
        ],
      },
      { state: "stale" },
    ),
  );
  expect(entry("Waiting for a stream slot")?.getAttribute("title")).toBe(
    `Waiting · Kubernetes ${VERSION}`,
  );
  expect(screen.queryByText("No updates · reconnecting")).toBeNull();
});
