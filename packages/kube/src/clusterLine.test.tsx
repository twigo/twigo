import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type ExecPlugin,
  type PluginStatus,
  type ViewState,
} from "@twigo/protocol";
import {
  attention,
  attentionBatch,
  createFake,
  listBatch,
  objectBatch,
  releaseBatch,
  RESOURCES,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../test/cluster";
import { kubeWorkbench, mountKube, openList } from "../test/fake";
import { settle } from "../test/workbench";

withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 11, 25, 21, 58));
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const UNREACHED = "The cluster does not answer.";
const REFUSED = wire(
  "server.unauthorized",
  "The cluster does not accept the credentials.",
);
const DOWN = wire("connect.refused", "the server did not answer");
const UNAVAILABLE = wire("server.unavailable", "The server is not ready.");
const unavailable = () => {
  throw new IpcError(UNAVAILABLE.code, UNAVAILABLE.message);
};
const POD = "twigo://prod-eu/object//v1/pods/payments/api-1";
const AWS: ExecPlugin = {
  command: "aws",
  program: "/usr/bin/aws",
  args: [],
  env: [],
  digest: "d",
  signsIn: false,
};

const named = (name: string | RegExp) => screen.queryByRole("region", { name });
const grid = () => screen.queryByRole("grid", { name: "Pods" });
const rows = () => screen.getAllByRole("row").length;

function unreachable(): FakeBackend {
  const fake = createFake();
  fake.reply("resources_watch", (_space, stream) => {
    stream.push({ state: "failed", error: DOWN });
    return null;
  });
  fake.reply("attention_open", (_query, stream) => {
    queueMicrotask(() => {
      stream.push(
        attentionBatch({
          status: { state: "error", error: DOWN },
          changes: { state: "refused", error: DOWN },
        }),
      );
    });
    return fake.streams("attention_open").length;
  });
  return fake;
}

async function push(fake: FakeBackend, cause?: typeof REFUSED) {
  act(() => {
    fake.stream("list_subscribe").push(
      listBatch({
        total: 5000,
        status: cause ? { state: "stale", cause } : { state: "ready" },
      }),
    );
  });
  await settle();
}

test("a cluster never read says why once, in the line over its home, which shows its header, Recent and Keys alone", async () => {
  const workbench = await mountKube(unreachable());
  act(() => {
    workbench.sideBar.show(true);
  });
  await settle();
  expect(named(UNREACHED)?.textContent).toContain(
    "Nothing listens at prod-eu.example:6443: the VPN or tunnel may be off.",
  );
  expect(screen.getAllByText("connect.refused")).toHaveLength(1);
  expect(document.body.textContent).not.toContain(DOWN.message);
  for (const name of [
    "Counts",
    "Needs attention",
    "What changed · last hour",
  ]) {
    expect(named(name), name).toBeNull();
  }
  expect(screen.getByRole("heading", { name: "prod-eu" })).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Keys" })).toBeTruthy();
  expect(workbench.spaceStatus.get("prod-eu")?.trouble).toBe("unreachable");
});

test("a list never read says only that, under the line", async () => {
  await openList(unreachable());
  expect(named(UNREACHED)).toBeTruthy();
  expect(screen.getByText("Not read yet.")).toBeTruthy();
  expect(grid()).toBeNull();
});

test("an object never read says only that", async () => {
  const fake = createFake();
  fake.reply("object_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push(objectBatch({ status: { state: "unauthorized" } }));
    });
    return fake.streams("object_open").length;
  });
  await openList(fake, POD);
  expect(named("The cluster does not accept your credentials.")).toBeTruthy();
  expect(screen.getByText("Not read yet.")).toBeTruthy();
  expect(screen.queryByText("Sign-in needed")).toBeNull();
});

test("rows that were read stay under the line, and stay once it goes", async () => {
  const fake = serving(createFake());
  const workbench = await openList(fake);
  const shown = grid();
  const read = rows();
  await push(fake, REFUSED);
  expect(
    named("Not signed in. Nothing here is newer than 21:58."),
  ).toBeTruthy();
  expect(grid()).toBe(shown);
  expect(rows()).toBe(read);
  expect(screen.queryByText("Not read yet.")).toBeNull();
  expect(workbench.spaceStatus.get("prod-eu")?.trouble).toBe("not signed in");
  await push(fake);
  expect(named(/Nothing here is newer/)).toBeNull();
  expect(grid()).toBe(shown);
  expect(workbench.spaceStatus.get("prod-eu")?.trouble).toBeUndefined();
});

test("over rows that stay a connection that fails is said after 5 s", async () => {
  const fake = serving(createFake());
  await openList(fake);
  await push(fake, DOWN);
  expect(named(/does not answer/)).toBeNull();
  await act(() => vi.advanceTimersByTimeAsync(5_000));
  await act(() => vi.advanceTimersByTimeAsync(200));
  expect(named(`${UNREACHED} Nothing here is newer than 21:58.`)).toBeTruthy();
});

test.each(["", ":pods", "ns "])(
  "Go to with `%s` says in one line why it has nothing to search",
  async (typed) => {
    const fake = unreachable();
    const workbench = await mountKube(fake);
    const asked = () => [
      ...fake.requests("list_query"),
      ...fake.requests("namespaces_list"),
    ];
    act(() => {
      workbench.quickAccess.show(typed);
    });
    await settle();
    expect(
      screen.getByText(`${UNREACHED} There is nothing to search yet.`),
    ).toBeTruthy();
    expect(asked()).toEqual([]);
  },
);

test.each([
  ["", "Deployments"],
  [":", "Deployments"],
  ["ns ", "payments"],
])(
  "Go to with `%s` shows what there is once the cluster is read",
  async (typed, row) => {
    const fake = serving(unreachable());
    fake.reply("namespaces_list", ["payments"]);
    fake.reply("attention_query", attention());
    const workbench = await mountKube(fake);
    act(() => {
      workbench.quickAccess.show(typed);
    });
    await settle();
    const nothing = () => screen.queryByText(/nothing to search yet/);
    expect(nothing()).toBeTruthy();
    fake.reply("namespaces_list", unavailable);
    fake.reply("attention_query", unavailable);
    await discoveryFails(fake, UNAVAILABLE);
    expect(nothing()).toBeNull();
    fake.reply("namespaces_list", ["payments"]);
    fake.reply("attention_query", attention());
    act(() => {
      fake.stream("resources_watch").push({
        state: "ready",
        cluster: "https://prod-eu.example:6443",
        resources: [...RESOURCES],
      });
    });
    await settle(80);
    expect(nothing()).toBeNull();
    expect(
      screen.getAllByRole("option", { name: new RegExp(row) }),
    ).toBeTruthy();
  },
);

test.each([
  ["a part of an object that was never read", "uid-web"],
  ["the tree of an object that never came", ""],
])("%s says only that", async (_, root) => {
  const fake = createFake();
  fake.reply("object_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push(
        objectBatch({
          status: { state: "stale", cause: REFUSED },
          exists: true,
          events: { events: [], listed: false, unavailable: REFUSED },
          tree: {
            root,
            health_unread: [],
            unsaid: false,
            owners: [],
            owned: [],
            unavailable: [
              { group: "apps", kind: "ReplicaSet", error: REFUSED },
              { group: "", kind: "Pod", error: REFUSED },
            ],
            listed: true,
          },
        }),
      );
    });
    return fake.streams("object_open").length;
  });
  await openList(fake, POD);
  for (const tab of ["Events", "Tree"]) {
    fireEvent.click(screen.getByRole("tab", { name: tab }));
    await settle();
    expect(screen.getByText("Not read yet."), tab).toBeTruthy();
    expect(document.body.textContent, tab).not.toContain(REFUSED.message);
  }
});

test("a release's revision that was never fetched says only that", async () => {
  const fake = createFake();
  fake.reply("helm_release_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push(
        releaseBatch({
          status: { state: "stale", cause: REFUSED },
          problem: REFUSED,
          revision: 2,
          latest: 2,
        }),
      );
    });
    return fake.streams("helm_release_open").length;
  });
  await openList(fake, "twigo://prod-eu/helm/payments/api");
  expect(screen.getByText("Not read yet.")).toBeTruthy();
  expect(document.body.textContent).not.toContain(REFUSED.message);
});

test("since when stays until nothing is lost and a view says that rows still come", async () => {
  const fake = serving(createFake());
  await openList(fake);
  await push(fake, REFUSED);
  act(() => {
    fake
      .stream("list_subscribe")
      .push(listBatch({ status: { state: "queued" } }));
  });
  await settle();
  vi.setSystemTime(new Date(2026, 11, 25, 22, 0));
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  await push(fake, REFUSED);
  expect(
    named("Not signed in. Nothing here is newer than 21:58."),
  ).toBeTruthy();
  await push(fake);
  vi.setSystemTime(new Date(2026, 11, 25, 22, 5));
  await push(fake, REFUSED);
  expect(
    named("Not signed in. Nothing here is newer than 22:05."),
  ).toBeTruthy();
});

async function discoveryFails(fake: FakeBackend, error: typeof REFUSED) {
  act(() => {
    fake.stream("resources_watch").push({ state: "failed", error });
  });
  await settle();
}

test("over rows that still come a refused credential is not said to make them old", async () => {
  const fake = serving(createFake());
  await openList(fake);
  await discoveryFails(fake, REFUSED);
  const said = named("The cluster does not accept your credentials.");
  expect(said?.querySelector("[data-tone]")?.getAttribute("data-tone")).toBe(
    "warn",
  );
});

test("over rows that still come a connection that fails is left to what failed", async () => {
  const fake = serving(createFake());
  await openList(fake);
  await discoveryFails(fake, DOWN);
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(named(/does not answer/)).toBeNull();
});

test("a list that reads one namespace less still has rows that come", async () => {
  const fake = serving(createFake());
  await openList(fake);
  act(() => {
    fake.stream("list_subscribe").push(
      listBatch({
        total: 5000,
        status: { state: "stale", cause: DOWN },
        parts: {
          count: 2,
          omitted: 0,
          unready: [
            {
              part: { kind: "namespace", name: "ledger" },
              state: { state: "stale", cause: DOWN },
              shown: true,
            },
          ],
        },
      }),
    );
  });
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(named(/does not answer/)).toBeNull();
});

test("the home says nothing of a failed connection while one of its counts still comes", async () => {
  const fake = serving(createFake());
  await mountKube(fake);
  const opened = () => fake.streams("list_subscribe");
  const report = async (status: (resource: string) => ViewState) => {
    act(() => {
      for (const list of opened()) {
        list.push(
          listBatch({ total: 3, status: status(list.request.gvr.resource) }),
        );
      }
    });
    await settle();
    await act(() => vi.advanceTimersByTimeAsync(10_000));
  };
  await discoveryFails(fake, DOWN);
  await report((resource) =>
    resource === "pods" ? { state: "ready" } : { state: "stale", cause: DOWN },
  );
  expect(named(/does not answer/)).toBeNull();
  await report(() => ({ state: "stale", cause: DOWN }));
  await settle();
  expect(named(/Nothing here is newer/)).toBeTruthy();
});

test("Go to leaves out what a line on screen says, and says it where none is", async () => {
  const fake = serving(createFake());
  fake.reply("attention_query", () => {
    throw new IpcError(REFUSED.code, REFUSED.message);
  });
  fake.reply("cluster_version", { gitVersion: "v1.33.4" });
  fake.reply("namespaces_list", []);
  const workbench = await kubeWorkbench(fake);
  await discoveryFails(fake, REFUSED);
  const said = async () => {
    const resolved = workbench.quickAccess.resolve("");
    const items = await resolved?.provider.items(resolved.filter, {
      lookup: () => undefined,
    });
    return items?.filter(({ code }) => code === REFUSED.code).length;
  };
  expect(await said()).toBe(1);
  workbench.spaceStatus.lineShown("Not signed in.");
  expect(await said()).toBe(0);
});

test.each(["", "ns "])(
  "Go to with `%s` asks nothing of a cluster that goes on refusing",
  async (typed) => {
    const fake = serving(createFake());
    fake.reply("resources_watch", () => null);
    const refused = () => {
      throw new IpcError(REFUSED.code, REFUSED.message);
    };
    fake.reply("attention_query", refused);
    fake.reply("namespaces_list", refused);
    const workbench = await mountKube(fake);
    const asked = () =>
      fake.requests("attention_query").length +
      fake.requests("namespaces_list").length;
    const nothing = () => screen.queryByText(/nothing to search yet/);
    const opens = () => {
      act(() => {
        workbench.quickAccess.show(typed);
      });
      return settle();
    };
    const tries = async () => {
      act(() => {
        fake.stream("resources_watch").push({
          state: "pending",
          cluster: "https://prod-eu.example:6443",
        });
      });
      await settle();
    };
    await discoveryFails(fake, REFUSED);
    await opens();
    expect(nothing()).toBeTruthy();
    for (let i = 0; i < 3; i += 1) {
      await tries();
      expect(nothing()).toBeTruthy();
      await discoveryFails(fake, REFUSED);
    }
    const runs = (status: PluginStatus) => {
      act(() => {
        fake
          .stream("context_auth_watch")
          .push({ state: "plugin", plugin: AWS, status });
      });
      return settle();
    };
    const error = wire("credentials.plugin-failed", "aws stopped");
    await act(() => workbench.credentials.start());
    await discoveryFails(fake, error);
    const since = new Date().toISOString();
    for (let i = 0; i < 3; i += 1) {
      await runs({ state: "failed", error, output: "", installHint: null });
      expect(nothing()).toBeTruthy();
      await runs({ state: "running", since, output: "" });
    }
    expect(asked()).toBe(0);

    act(() => {
      workbench.quickAccess.hide();
    });
    await tries();
    await opens();
    const once = asked();
    expect(once).toBeGreaterThan(0);
    await discoveryFails(fake, REFUSED);
    expect(nothing()).toBeTruthy();
    expect(asked()).toBe(once);

    act(() => {
      fake.stream("resources_watch").push({
        state: "ready",
        cluster: "https://prod-eu.example:6443",
        resources: [...RESOURCES],
      });
    });
    await settle();
    const read = asked();
    expect(read).toBeGreaterThan(once);
    await runs({ state: "failed", error, output: "", installHint: null });
    expect(asked()).toBe(read);
  },
);

test("a refusal of one thing stays in its view's words under the line", async () => {
  const fake = createFake();
  fake.reply("object_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push(
        objectBatch({
          status: { state: "stale", cause: REFUSED },
          exists: true,
          events: {
            events: [],
            listed: false,
            unavailable: wire("server.forbidden", "You may not list events."),
          },
        }),
      );
    });
    return fake.streams("object_open").length;
  });
  await openList(fake, POD);
  fireEvent.click(screen.getByRole("tab", { name: "Events" }));
  await settle();
  expect(named(/Not signed in|does not accept/)).toBeTruthy();
  expect(screen.getByText("You may not list events.")).toBeTruthy();
});

const CONNECTING = { state: "connecting", cause: DOWN } as const;

test.each<[string, string, (fake: FakeBackend) => void]>([
  [
    "a list",
    "twigo://prod-eu/list/v1/pods",
    (fake) => {
      fake.reply("list_subscribe", (_query, stream) => {
        queueMicrotask(() => {
          stream.push(listBatch({ status: CONNECTING }));
        });
        return fake.streams("list_subscribe").length;
      });
    },
  ],
  [
    "an object's page",
    POD,
    (fake) => {
      fake.reply("object_open", (_open, stream) => {
        queueMicrotask(() => {
          stream.push(objectBatch({ status: CONNECTING }));
        });
        return fake.streams("object_open").length;
      });
    },
  ],
  [
    "a release's page",
    "twigo://prod-eu/helm/payments/api",
    (fake) => {
      fake.reply("helm_release_open", (_open, stream) => {
        queueMicrotask(() => {
          stream.push(releaseBatch({ status: CONNECTING }));
        });
        return fake.streams("helm_release_open").length;
      });
    },
  ],
])(
  "%s that has read nothing says only that under the line",
  async (_, uri, script) => {
    const fake = createFake();
    script(fake);
    await openList(fake, uri);
    expect(named(UNREACHED)).toBeTruthy();
    expect(screen.getByText("Not read yet.")).toBeTruthy();
    expect(document.body.textContent).not.toContain(DOWN.message);
  },
);

test("a home that read some of its cluster repeats nothing of the line's failure", async () => {
  const fake = serving(createFake());
  await mountKube(fake);
  act(() => {
    for (const list of fake.streams("list_subscribe")) {
      list.push(
        listBatch({
          total: 3,
          status:
            list.request.gvr.resource === "pods"
              ? { state: "stale", cause: REFUSED }
              : { state: "unauthorized" },
        }),
      );
    }
    fake.stream("attention_open").push(
      attentionBatch({
        status: { state: "unauthorized" },
        joined: {
          state: "refused",
          error: wire("server.unauthorized", "Unauthorized"),
        },
        changes: { state: "refused", error: REFUSED },
      }),
    );
  });
  await settle();
  expect(named(/Not signed in/)).toBeTruthy();
  for (const name of ["Needs attention", "What changed · last hour"]) {
    expect(named(name)?.textContent, name).toContain("Not read yet.");
  }
  expect(named("Counts")).toBeTruthy();
  expect(document.body.textContent).not.toContain(REFUSED.message);
  expect(document.body.textContent).not.toContain("Failing pods");
});
