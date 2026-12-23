import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { INITIAL_LOGS, type LogEntry } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { WorkbenchView } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { inWorkbench, tabsIn } from "@twigo/workbench/testing";
import {
  lines,
  listing,
  matches,
  refusingFilters,
  told,
  viewsSent,
} from "../../test/logs";
import { bareTabPaths } from "../../test/workbench";
import { registerKube } from "../register";
import { registerLogs } from "./register";
import { LogsToolbar } from "./LogsToolbar";
import { LogsTabs } from "./state";
import { logsUri, parseLogsUri } from "../uri";
import {
  anchoredMatch,
  currentMatch,
  lineItem,
  logsKind,
  podTag,
  standingMatch,
} from "./entries";

afterEach(cleanup);

const DEPLOYMENT = {
  space: "prod-eu",
  gvr: { group: "apps", version: "v1", resource: "deployments" },
  namespace: "auth",
  name: "auth-api",
};

const POD = {
  space: "prod-eu",
  gvr: { group: "", version: "v1", resource: "pods" },
  namespace: "auth",
  name: "auth-api-7f9c8d6b5-h8lbx",
};

async function mounted() {
  const fake = createFake();
  const workbench = await testWorkbench(fake);
  registerKube(workbench);
  await act(() => workbench.spaces.open("prod-eu"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  render(<WorkbenchView workbench={workbench} />);
  return { workbench, fake };
}

test("pods and workloads have logs, other resources none", () => {
  expect(logsKind(POD.gvr)).toBe("pod");
  expect(logsKind(DEPLOYMENT.gvr)).toBe("deployment");
  expect(
    logsKind({ group: "batch", version: "v1", resource: "cronjobs" }),
  ).toBe("cronjob");
  expect(logsKind({ group: "", version: "v1", resource: "configmaps" })).toBe(
    undefined,
  );
});

test("a line's tag is its pod's last part", () => {
  expect(podTag("auth-api-7f9c8d6b5-h8lbx")).toBe("h8lbx");
  expect(podTag("ledger-0")).toBe("0");
});

test("the current match counts back from the newest, and its mark from its entry's last", () => {
  const matches = { count: 12, entries: [30, 70, 70, 90] };
  expect(currentMatch(matches, 0)).toEqual({ id: 90, fromEnd: 0, number: 12 });
  expect(currentMatch(matches, 1)).toEqual({ id: 70, fromEnd: 0, number: 11 });
  expect(currentMatch(matches, 2)).toEqual({ id: 70, fromEnd: 1, number: 10 });
  expect(currentMatch(matches, 4)).toBeUndefined();
  expect(currentMatch(undefined, 0)).toBeUndefined();
});

test("an anchored match keeps its entry and mark as matches come after it and drop before it", () => {
  expect(anchoredMatch({ count: 4, entries: [30, 70, 70, 90] }, 70, 1)).toBe(2);
  const after = { count: 5, entries: [70, 70, 95, 96, 97] };
  expect(anchoredMatch(after, 70, 1)).toBe(4);
  expect(anchoredMatch(after, 70, 0)).toBe(3);
  expect(anchoredMatch(after, 30, 0)).toBeUndefined();
});

test("a stepped match stands while the matches list it, and beyond the last they list while they list only those", () => {
  const capped = { count: 12, entries: [30, 70, 90] };
  expect(standingMatch(capped, { id: 70, fromEnd: 0 })).toEqual({
    id: 70,
    fromEnd: 0,
    number: 11,
    back: 1,
  });
  expect(standingMatch(capped, { id: 20, fromEnd: 0 })).toEqual({
    id: 20,
    fromEnd: 0,
    number: 9,
    back: 3,
    atMost: true,
  });
  const every = { count: 3, entries: [30, 70, 90] };
  expect(standingMatch(every, { id: 20, fromEnd: 0 })).toEqual({
    id: 90,
    fromEnd: 0,
    number: 3,
    back: 0,
  });
  expect(standingMatch(every, undefined)?.id).toBe(90);
});

test("entries become lines and markers: a level's tone, the current mark, a crash and a rollout", () => {
  const options = {
    tag: podTag,
    accent: (pod: string) => pod === "auth-api-63n3i1-fgcpn",
    current: 1,
    now: Date.parse("2026-11-03T10:41:00Z"),
  };
  const line: LogEntry = {
    type: "line",
    id: 4,
    pod: "auth-api-63n3i1-fgcpn",
    container: "api",
    time: "2026-11-03T10:40:59.123456789Z",
    level: "error",
    text: "refused, refused",
    styles: [],
    marks: [
      { start: 0, end: 7 },
      { start: 9, end: 16 },
    ],
  };
  expect(lineItem(line, options)).toMatchObject({
    kind: "line",
    key: "4",
    tag: "fgcpn",
    tagAccent: true,
    tone: "error",
    marks: [
      { start: 0, end: 7, current: true },
      { start: 9, end: 16, current: false },
    ],
  });
  const ended: LogEntry = {
    type: "ended",
    id: 5,
    pod: "auth-api-7f9c8d6b5-h8lbx",
    container: "api",
    time: "2026-11-03T10:40:58Z",
    exitCode: 1,
    reason: "Error",
    restarting: "2026-11-03T10:41:40Z",
  };
  expect(lineItem(ended, options)).toMatchObject({
    kind: "marker",
    tone: "error",
    tag: "h8lbx",
    text: "Container api exited with code 1 (Error) · restarting in 40s",
  });
  expect(
    lineItem({ ...ended, restarting: "2026-11-03T10:40:59Z" }, options),
  ).toMatchObject({ text: "Container api exited with code 1 (Error)" });
  expect(
    lineItem(
      { ...ended, exitCode: null, reason: null, restarting: null },
      options,
    ),
  ).toMatchObject({ tone: "idle", text: "Container api exited" });
  const joined: LogEntry = {
    type: "joined",
    id: 6,
    pod: "auth-api-63n3i1-fgcpn",
    time: "2026-11-03T10:41:00Z",
    owner: {
      group: "apps",
      version: "v1",
      kind: "ReplicaSet",
      namespace: "auth",
      name: "auth-api-63n3i1",
    },
  };
  expect(lineItem(joined, options)).toMatchObject({
    kind: "marker",
    text: "Pod auth-api-63n3i1-fgcpn joined from ReplicaSet auth-api-63n3i1",
  });
});

const sourcesOf = (fake: FakeBackend) => ({
  opened: () => fake.requests("logs_open").map(({ source }) => source),
  sets: () => fake.requests("logs_set_source").map(({ source }) => source),
});

test("a finding's Previous logs opens its pod's tab on that container's previous instance from its start, and Logs switches it back", async () => {
  const { workbench, fake } = await mounted();
  const backend = sourcesOf(fake);
  const open = (previous: boolean) =>
    act(() =>
      workbench.commands.execute("k8s.logs.open", workbench.keys.lookup(null), {
        ...POD,
        container: "api",
        previous,
      }),
    );
  await open(true);
  const uri = logsUri(POD);
  expect(tabsIn("panel")).toEqual([uri]);
  expect(workbench.editors.title(uri)).toBe(
    "Logs · pod auth-api-7f9c8d6b5-h8lbx",
  );
  expect(backend.opened()).toEqual([
    {
      containers: { type: "named", name: "api" },
      pods: null,
      since: { type: "start" },
      previous: true,
    },
  ]);
  expect(screen.getByText("Previous container:")).toBeTruthy();
  await open(false);
  await act(() =>
    vi.waitFor(() => {
      expect(backend.sets()).toContainEqual({
        containers: { type: "named", name: "api" },
        pods: null,
        since: { type: "start" },
        previous: false,
      });
    }),
  );
  expect(backend.opened()).toHaveLength(1);
});

test("an object editor's Logs opens its workload's tab once and focuses it after", async () => {
  const { workbench, fake } = await mounted();
  const backend = sourcesOf(fake);
  const run = () =>
    workbench.commands.execute(
      "k8s.logs.open",
      workbench.keys.lookup(null),
      DEPLOYMENT,
    );
  await act(run);
  act(() => {
    workbench.editors.open(logsUri(POD));
  });
  await act(run);
  expect(tabsIn("panel").sort()).toEqual(
    [logsUri(DEPLOYMENT), logsUri(POD)].sort(),
  );
  expect(workbench.editors.activeIn("panel")).toBe(logsUri(DEPLOYMENT));
  expect(backend.opened()).toHaveLength(2);
});

async function logsSession(script?: (fake: FakeBackend) => void) {
  const fake = createFake();
  script?.(fake);
  const workbench = await testWorkbench(fake);
  const tabs = new LogsTabs(workbench.backend, workbench.frames);
  const uri = logsUri(DEPLOYMENT);
  const input = parseLogsUri(uri);
  if (!input) throw new Error("no logs URI");
  return {
    fake,
    workbench,
    tabs,
    uri,
    input,
    session: tabs.session(uri, input),
  };
}

test("a tab reopened has a new session and keeps what it reads and how it shows it", async () => {
  const { tabs, uri, input, session } = await logsSession();
  tabs.setSource(uri, { previous: true });
  tabs.setView(uri, { filter: "boom" });
  tabs.update(uri, { wrap: true });
  tabs.reopen(uri);
  const again = tabs.session(uri, input);
  expect(again).not.toBe(session);
  expect(tabs.get(uri)).toMatchObject({
    source: { previous: true },
    view: { filter: "boom" },
    wrap: true,
    follow: true,
  });
  again.close();
});

test("a narrow tab's fields open in a row of their own from their icons", async () => {
  const { workbench, tabs, uri, input, session } = await logsSession();
  const toolbar = () => (
    <LogsToolbar
      uri={uri}
      input={input}
      tabs={tabs}
      snapshot={INITIAL_LOGS}
      session={session}
      narrow
      compact
    />
  );
  const { rerender } = render(toolbar(), { wrapper: inWorkbench(workbench) });
  expect(screen.queryByRole("textbox", { name: "Find in the lines" })).toBe(
    null,
  );
  act(() => {
    screen.getByRole("button", { name: "Find in the Lines" }).click();
  });
  rerender(toolbar());
  expect(screen.getByRole("textbox", { name: "Find in the lines" })).toBe(
    document.activeElement,
  );
  expect(
    screen.getByRole("button", { name: "Where the lines start: 15 min" })
      .textContent,
  ).toBe("15 min");
  session.close();
});

test("the pod picker sets each pod's generated part apart, its hash and suffix", async () => {
  const { workbench, tabs, uri, input, session } = await logsSession();
  const pod = (name: string, generated: number | null) => ({
    name,
    generated,
    status: "Running",
    tone: "neutral" as const,
    containers: [{ name: "api", stream: { state: "following" as const } }],
  });
  render(
    <LogsToolbar
      uri={uri}
      input={input}
      tabs={tabs}
      snapshot={{
        ...INITIAL_LOGS,
        pods: [
          pod("auth-api-7f9c8d6b5-h8lbx", 9),
          pod("auth-api-canary", null),
        ],
      }}
      session={session}
      narrow={false}
      compact={false}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  act(() => {
    screen.getByRole("button", { name: /^2 pods/ }).click();
  });
  expect(
    ["7f9c8d6b5-h8lbx", "auth-api-canary"].map(
      (text) => screen.getByText(text).previousSibling?.textContent ?? "",
    ),
  ).toEqual(["auth-api-", ""]);
  session.close();
});

test("a pause counts from what has arrived; a source that changes nothing resets nothing, and a new one follows", async () => {
  const { fake, tabs, uri, session } = await logsSession();
  await told(fake, session, { total: 12, arrived: 12 });
  const pausedAt = { changes: 0, arrived: 12 };
  tabs.follow(uri, false);
  expect(tabs.get(uri)).toMatchObject({ follow: false, pausedAt });
  tabs.keepPlace(uri, { key: "7", offset: 0 });
  tabs.setSource(uri, { since: { type: "seconds", seconds: 900 } });
  expect(tabs.get(uri)).toMatchObject({ follow: false, pausedAt });
  expect(tabs.place(uri)).toEqual({ key: "7", offset: 0 });
  tabs.setSource(uri, { since: { type: "start" } });
  expect(tabs.get(uri)).toMatchObject({ follow: true });
  expect(tabs.place(uri)).toBeUndefined();
  session.close();
});

test("paused, a refused filter counts on from the pause, and a taken one counts every line its view kept", async () => {
  const { fake, tabs, uri, session } = await logsSession(refusingFilters);
  await told(fake, session, { total: 20, arrived: 20 });
  tabs.follow(uri, false);
  const { pausedAt } = tabs.get(uri);
  tabs.setView(uri, { filter: "/(/" });
  await vi.waitFor(() => {
    expect(session.getSnapshot().refused).toBeDefined();
  });
  expect(tabs.get(uri).pausedAt).toEqual(pausedAt);
  await told(fake, session, { total: 25, arrived: 25 });
  expect(tabs.fresh(uri)).toBe(5);
  tabs.setView(uri, { filter: "request" });
  await viewsSent(fake, 2);
  await told(fake, session, { total: 7, arrived: 7, changes: 1 });
  expect(session.getSnapshot()).toMatchObject({ changes: 1, settled: true });
  expect(tabs.fresh(uri)).toBe(7);
  session.close();
});

test("a step right after the search changes waits for that search's matches", async () => {
  const { fake, tabs, uri, session } = await logsSession();
  tabs.setView(uri, { search: "request" });
  await viewsSent(fake, 1);
  await told(fake, session, { changes: 1, matches: matches([30, 70, 90]) });
  expect(session.getSnapshot()).toMatchObject({ settled: true });
  tabs.setView(uri, { search: "token" });
  tabs.step(uri, true);
  expect(tabs.get(uri)).toMatchObject({ waiting: "older", reveal: undefined });
  await viewsSent(fake, 2);
  await told(fake, session, { changes: 2, matches: matches([40, 80]) });
  expect(tabs.get(uri).reveal?.token).toBe(1);
  expect(tabs.get(uri).waiting).toBeUndefined();
  expect(session.getSnapshot().matches?.entries).toContain(
    tabs.get(uri).anchor?.id,
  );
  session.close();
});

async function logsTab(script?: (fake: FakeBackend) => void) {
  const fake = createFake();
  script?.(fake);
  const workbench = await testWorkbench(fake);
  const tabs = new LogsTabs(workbench.backend, workbench.frames);
  registerLogs(workbench, tabs, bareTabPaths(workbench));
  await act(() => workbench.spaces.open("prod-eu"));
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  render(<WorkbenchView workbench={workbench} />);
  await act(() =>
    workbench.commands.execute(
      "k8s.logs.open",
      workbench.keys.lookup(null),
      DEPLOYMENT,
    ),
  );
  const uri = logsUri(DEPLOYMENT);
  const input = parseLogsUri(uri);
  if (!input) throw new Error("no logs URI");
  return { fake, workbench, tabs, uri, session: tabs.session(uri, input) };
}

test("F and the Follow button pause and follow through the tab", async () => {
  const { workbench, tabs, uri } = await logsTab();
  const follow = vi.spyOn(tabs, "follow");
  act(() => {
    screen.getByRole("button", { name: "Follow" }).click();
  });
  expect(follow).toHaveBeenLastCalledWith(uri, false);
  expect(tabs.get(uri).follow).toBe(false);
  await act(() =>
    workbench.commands.execute(
      "k8s.logs.toggleFollow",
      workbench.keys.lookup(screen.getByRole("log")),
    ),
  );
  expect(follow).toHaveBeenLastCalledWith(uri, true);
  expect(tabs.get(uri).follow).toBe(true);
});

test("a view that changes nothing keeps the match, the place and the session's view", async () => {
  const { tabs, uri, session } = await logsSession();
  const setView = vi.spyOn(session, "setView");
  tabs.update(uri, { anchor: { id: 9, fromEnd: 0 } });
  tabs.keepPlace(uri, { key: "7", offset: 0 });
  const before = tabs.get(uri);
  tabs.setView(uri, { level: "all", filter: null });
  expect(tabs.get(uri)).toBe(before);
  expect(tabs.place(uri)).toEqual({ key: "7", offset: 0 });
  expect(setView).not.toHaveBeenCalled();
  session.close();
});

test("a paused list keeps its place across a new filter, level and search", async () => {
  const { tabs, uri, session } = await logsSession();
  tabs.follow(uri, false);
  tabs.keepPlace(uri, { key: "3923", offset: -4 });
  tabs.setView(uri, { filter: "request" });
  tabs.setView(uri, { search: "token", level: "warn" });
  expect(tabs.place(uri)).toEqual({ key: "3923", offset: -4 });
  session.close();
});

const CLIENT_HEIGHT = 600;
const LISTED = lines(8, [3]);
const MATCHING = [2, 4, 6, 8, 10, 12, 14, 16];
const LONG = lines(16, MATCHING);

function third(): LogEntry {
  const found = LISTED.find(({ id }) => id === 3);
  if (!found) throw new Error("no third line");
  return found;
}

const clientHeight = () =>
  vi
    .spyOn(Element.prototype, "clientHeight", "get")
    .mockReturnValue(CLIENT_HEIGHT);

test("a step's match the last 10,000 no longer list stays current, the line the list shows, and the steps from it go on from the oldest listed", async () => {
  const { fake, tabs, uri, session } = await logsTab();
  await told(fake, session, {
    total: LISTED.length,
    window: listing(LISTED),
  });
  act(() => {
    tabs.setView(uri, { search: "request" });
  });
  await viewsSent(fake, 1);
  const line = third();
  const beyond = {
    changes: 1,
    total: LISTED.length,
    matches: matches([line.id + 1, line.id + 2, line.id + 3], 12),
  };
  await told(fake, session, beyond);
  const height = clientHeight();
  act(() => {
    tabs.update(uri, {
      anchor: { id: line.id, fromEnd: 0 },
      reveal: { id: line.id, token: 1 },
      follow: false,
    });
  });
  await told(fake, session, beyond);
  expect(tabs.get(uri).anchor).toEqual({ id: line.id, fromEnd: 0 });
  expect(screen.getByText("≤ 9 of 12")).toBeTruthy();
  expect(tabs.place(uri)?.key).toBe(String(line.id));
  act(() => {
    tabs.step(uri, false);
  });
  expect(tabs.get(uri)).toMatchObject({
    anchor: { id: line.id + 1, fromEnd: 0 },
  });
  expect(screen.getByText("10 of 12")).toBeTruthy();
  act(() => {
    tabs.update(uri, { anchor: { id: line.id, fromEnd: 0 } });
  });
  act(() => {
    tabs.step(uri, true);
  });
  expect(tabs.get(uri)).toMatchObject({
    anchor: { id: line.id + 3, fromEnd: 0 },
  });
  height.mockRestore();
  session.close();
});

test("a step's match beyond the last 10,000 gives way to the newest once the window asked around it lacks its line, and only then", async () => {
  const { fake, tabs, uri, session } = await logsTab();
  await told(fake, session, {
    total: LISTED.length,
    window: listing(LISTED),
  });
  act(() => {
    tabs.setView(uri, { search: "request" });
  });
  await viewsSent(fake, 1);
  const line = third();
  const around = (kept: readonly LogEntry[], id: number | null = line.id) => ({
    changes: 1,
    total: LISTED.length,
    matches: matches([line.id + 1, line.id + 2, line.id + 3], 12),
    window: {
      start: 0,
      entries: [...kept],
      around: id === null ? null : { id, index: 0 },
    },
  });
  const lacking = LISTED.filter((entry) => entry.id !== line.id);
  await told(fake, session, around(LISTED));
  act(() => {
    tabs.update(uri, {
      anchor: { id: line.id, fromEnd: 0 },
      reveal: { id: line.id, token: 1 },
      follow: false,
    });
  });
  expect(tabs.get(uri).anchor).toEqual({ id: line.id, fromEnd: 0 });
  const kept = [];
  for (const id of [line.id + 1, null]) {
    await told(fake, session, around(lacking, id));
    kept.push(tabs.get(uri).anchor);
  }
  expect(kept).toEqual([
    { id: line.id, fromEnd: 0 },
    { id: line.id, fromEnd: 0 },
  ]);
  await told(fake, session, around(lacking));
  expect(tabs.get(uri)).toMatchObject({ anchor: undefined });
  session.close();
});

test("a pod's lines stand out once the window shows it joined, from the render that draws them", async () => {
  const height = clientHeight();
  const { fake, session } = await logsTab();
  const pod = "auth-api-63n3i1-fgcpn";
  await told(fake, session, {
    total: 2,
    window: listing([
      {
        type: "joined",
        id: 1,
        pod,
        time: "2026-11-03T10:41:00Z",
        owner: null,
      },
      {
        type: "line",
        id: 2,
        pod,
        container: "api",
        time: "2026-11-03T10:41:01Z",
        level: null,
        text: "ready to serve",
        styles: [],
        marks: [],
      },
    ]),
  });
  const row = screen.getByText("ready to serve").closest("[data-index]");
  expect(row?.querySelector(".text-brand")?.textContent).toMatch(/^fgcpn/);
  height.mockRestore();
  session.close();
});

async function remountAfterSteps(follow: boolean) {
  const { fake, workbench, tabs, uri, session } = await logsTab();
  await told(fake, session, { total: LONG.length, window: listing(LONG) });
  act(() => {
    tabs.setView(uri, { search: "request" });
  });
  await viewsSent(fake, 1);
  await told(fake, session, { changes: 1, matches: matches(MATCHING) });
  act(() => {
    tabs.step(uri, true);
  });
  act(() => {
    tabs.step(uri, true);
  });
  act(() => {
    tabs.setView(uri, { search: "no line says this" });
  });
  await viewsSent(fake, 2);
  await told(fake, session, { changes: 2, matches: matches([]) });
  if (follow)
    act(() => {
      tabs.follow(uri, true);
    });
  const place = tabs.place(uri);
  cleanup();
  render(<WorkbenchView workbench={workbench} />);
  act(() => {
    tabs.setView(uri, { search: "request" });
  });
  await viewsSent(fake, 3);
  await told(fake, session, { changes: 3, matches: matches(MATCHING) });
  await screen.findByText(/^\d[\d,]* of [\d,]+$/);
  return { tabs, uri, session, place };
}

test("following, a step's reveal does not come back after a remount when a search finds matches again", async () => {
  const height = clientHeight();
  const { tabs, uri, session } = await remountAfterSteps(true);
  expect(tabs.get(uri).follow).toBe(true);
  expect(tabs.place(uri)).toBeUndefined();
  height.mockRestore();
  session.close();
});

test("paused, a step's reveal does not pull the list off its place after a remount when a search finds matches again", async () => {
  const height = clientHeight();
  const { tabs, uri, session, place } = await remountAfterSteps(false);
  expect(place).toBeDefined();
  expect(tabs.place(uri)).toEqual(place);
  height.mockRestore();
  session.close();
});

test("a filter Rust refuses shows as not applied until one is taken", async () => {
  await logsTab(refusingFilters);
  const filter = screen.getByRole("textbox", { name: "Only lines with" });
  fireEvent.change(filter, { target: { value: "/(/" } });
  expect(
    await screen.findByText("Not applied:", undefined, { timeout: 3000 }),
  ).toBeTruthy();
  fireEvent.change(filter, { target: { value: "refused" } });
  await vi.waitFor(() => {
    expect(screen.queryByText("Not applied:")).toBeNull();
  });
});

test("the level counts hide while a range is set, which they do not count", async () => {
  const { workbench, tabs, uri, input, session } = await logsSession();
  const snapshot = {
    ...INITIAL_LOGS,
    histogram: {
      from: "2026-11-03T10:00:00Z",
      to: "2026-11-03T10:15:00Z",
      buckets: [{ lines: 9, warnings: 2, errors: 1 }],
    },
  };
  const toolbar = () => (
    <LogsToolbar
      uri={uri}
      input={input}
      tabs={tabs}
      snapshot={snapshot}
      session={session}
      narrow={false}
      compact={false}
    />
  );
  const { rerender } = render(toolbar(), { wrapper: inWorkbench(workbench) });
  const level = (name: string) =>
    screen.getByRole("button", { name: new RegExp(`^${name}`) }).textContent;
  expect([level("Warn"), level("Error")]).toEqual(["Warn+3", "Error1"]);
  tabs.setView(uri, {
    range: { from: "2026-11-03T10:05:00Z", to: "2026-11-03T10:10:00Z" },
  });
  rerender(toolbar());
  expect([level("Warn"), level("Error")]).toEqual(["Warn+", "Error"]);
  session.close();
});

test("a step binds the current match to its entry, so matches that come after it move its number, not the match", async () => {
  const { fake, tabs, uri, session } = await logsTab();
  tabs.setView(uri, { search: "request" });
  await viewsSent(fake, 1);
  await told(fake, session, {
    changes: 1,
    window: listing(LONG),
    matches: matches(MATCHING.slice(0, 5)),
  });
  act(() => {
    tabs.step(uri, true);
  });
  const { anchor } = tabs.get(uri);
  const standing = () =>
    standingMatch(session.getSnapshot().matches, tabs.get(uri).anchor);
  const back = standing()?.back ?? 0;
  await told(fake, session, { changes: 1, matches: matches(MATCHING) });
  expect(standing()?.back).toBeGreaterThan(back);
  expect(standing()?.id).toBe(anchor?.id);
});

test("a filter keeps the match stepped to while the view keeps it, a refused one too, and one that hides it goes back to the newest", async () => {
  const { fake, tabs, uri, session } = await logsTab(refusingFilters);
  tabs.setView(uri, { search: "request" });
  await viewsSent(fake, 1);
  await told(fake, session, {
    changes: 1,
    window: listing(LONG),
    matches: matches(MATCHING),
  });
  act(() => {
    tabs.step(uri, true);
  });
  const { anchor } = tabs.get(uri);
  expect(anchor).toBeDefined();
  const stepped = () =>
    standingMatch(session.getSnapshot().matches, tabs.get(uri).anchor)?.id;
  act(() => {
    tabs.setView(uri, { filter: "/(/" });
  });
  await vi.waitFor(() => {
    expect(session.getSnapshot().refused).toBeDefined();
  });
  expect(tabs.get(uri).anchor).toEqual(anchor);
  expect(stepped()).toBe(anchor?.id);
  act(() => {
    tabs.setView(uri, { filter: "request" });
  });
  await viewsSent(fake, 3);
  await told(fake, session, { changes: 2, matches: matches(MATCHING) });
  expect(session.getSnapshot()).toMatchObject({
    settled: true,
    refused: undefined,
  });
  expect(tabs.get(uri).anchor).toEqual(anchor);
  expect(stepped()).toBe(anchor?.id);
  act(() => {
    tabs.setView(uri, { filter: "no line says this" });
  });
  await viewsSent(fake, 4);
  await told(fake, session, { changes: 3, matches: matches([]) });
  expect(tabs.get(uri)).toMatchObject({ anchor: undefined });
  act(() => {
    tabs.setView(uri, { filter: null });
  });
  await viewsSent(fake, 5);
  await told(fake, session, { changes: 4, matches: matches(MATCHING) });
  act(() => {
    tabs.step(uri, true);
  });
  expect(tabs.get(uri).anchor).toBeDefined();
  act(() => {
    tabs.setView(uri, { search: "token" });
  });
  expect(tabs.get(uri)).toMatchObject({ anchor: undefined });
  session.close();
});
