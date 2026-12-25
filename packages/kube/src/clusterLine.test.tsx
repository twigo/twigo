import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  attentionBatch,
  createFake,
  listBatch,
  objectBatch,
  releaseBatch,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../test/cluster";
import { mountKube, openList } from "../test/fake";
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
const POD = "twigo://prod-eu/object//v1/pods/payments/api-1";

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
  expect(named(`${UNREACHED} Nothing here is newer than 21:58.`)).toBeTruthy();
});

test("Go to says in one line why it has nothing to search", async () => {
  const fake = unreachable();
  const workbench = await mountKube(fake);
  const asked = () => fake.requests("list_query");
  act(() => {
    workbench.quickAccess.show("");
  });
  await settle();
  expect(
    screen.getByText(`${UNREACHED} There is nothing to search yet.`),
  ).toBeTruthy();
  expect(asked()).toEqual([]);
});

test("a part of an object that was never read says only that", async () => {
  const fake = createFake();
  fake.reply("object_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push(
        objectBatch({
          status: { state: "stale", cause: REFUSED },
          exists: true,
          events: { events: [], listed: false, unavailable: REFUSED },
          related: { owners: [], owned: [], unavailable: REFUSED },
        }),
      );
    });
    return fake.streams("object_open").length;
  });
  await openList(fake, POD);
  for (const tab of ["Events", "Related"]) {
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
