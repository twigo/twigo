import { listUri } from "@twigo/kube";
import { toIpcError, type Gvr, type Sort } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";
import { PODS } from "./kinds";
import type { ListProbe, Probe } from "./probe";

const SCROLL_SECONDS = 5;
const SCROLL_PX_PER_SECOND = 4000;
/**
 * Clicked in this order, from the default order, the worst first and then by
 * Name, which for pods that all run is by Name, so that every click
 * changes the first rows of the fixture's pods on kwok, besides the
 * cluster's own; each column's second click descends. They all run, so a
 * Status sort would leave them in the order of their ids either way. The
 * last, Restarts descending, leaves pods the churn changes on screen.
 */
export const SORTS: readonly Sort[] = [
  "Age",
  "Namespace",
  "Name",
  "Restarts",
].flatMap((column) => [
  { column, descending: false },
  { column, descending: true },
]);
const TOP_ROWS = 10;
const RESTARTS = "Restarts";
/** The DOM carries no row ids, so rows are told apart by these cells. */
const KEYS = ["Namespace", "Name"];
const CHANGE_SECONDS = 60;
const WAIT_MS = 5000;
/** The list waits for the space's discovery, then lists every pod. */
const FIRST_PAINT_WAIT_MS = 30_000;
const PAINT_TIMEOUT_MS = 1000;
/** Longer than the harness's settling and sampling, as `bench/harness.sh` checks. */
export const VISIBLE_MS = 30_000;
const PRESSES = 10;
const FILTERS = 3;
/** A first row, below the header's. */
const FIRST_ROW = 2;
/** The namespace of one big tier, which the 400-namespace fixture has at every size. */
const FILTER_TEXT = "scale-000";
const FILTER_LABEL = "Filter rows";

/** A restart count the churn set, painted at `at`, in Unix milliseconds. */
export interface Paint {
  pod: string;
  restarts: number;
  at: number;
}

/** What the driver measures before the window is hidden for the idle sample (webview.json). */
export interface Measured {
  rows: number;
  refreshMs: number;
  firstPaintMs: number;
  /** When the first rows were painted, in Unix milliseconds, for the report to read the time since the app was started. */
  firstRowsAt: number;
  scroll: {
    seconds: number;
    pxPerSecond: number;
    frameMs: number[];
    blankFrames: number;
  };
  sort: { column: string; descending: boolean; ms: number }[];
  changes: {
    seconds: number;
    /** When the window began and ended, in Unix milliseconds, for the report to set beside WebKit's record of the page. */
    from: number;
    to: number;
    painted: Paint[];
    offscreen: number;
    superseded: number;
    timedOut: number;
    frameMs: number[];
  };
}

/** What a person does with the list afterwards, with the window shown again (touches.json). */
export interface Touches {
  keys: Keys;
  filter: Filters;
}

/**
 * The time from a key's command to the row it moves to painted, in
 * milliseconds, per press, and why the presses stopped where one failed.
 */
export interface Keys {
  last: number[];
  first: number[];
  lastError: string | null;
  firstError: string | null;
}

/**
 * The time from a filter's text typed, and from it cleared, to the rows
 * painted, per repeat, and why the repeats stopped where one failed.
 */
export interface Filters {
  filterMs: number[];
  clearMs: number[];
  filterError: string | null;
  clearError: string | null;
}

export const LOW_POWER_MODE =
  "Low Power Mode is on: WebKit then draws every page at half speed";

/** Throws where Low Power Mode is on, which the page's activity state does not show (docs/bench.md). */
export async function refuseLowPowerMode(
  lowPowerMode: () => Promise<boolean>,
): Promise<void> {
  if (await lowPowerMode()) throw new Error(LOW_POWER_MODE);
}

function frame(): Promise<number> {
  return new Promise((resolve) => requestAnimationFrame(resolve));
}

/** Called within a frame's callbacks: resolves once that frame is rendered. */
function rendered(): Promise<number> {
  return new Promise((resolve) => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => {
      resolve(performance.now());
    };
    channel.port2.postMessage(null);
  });
}

/** Checks `ready` on every frame, and resolves when the first frame where it holds is rendered. */
export async function paintedWhen(
  ready: () => boolean,
  what: string,
  waitMs = WAIT_MS,
) {
  const deadline = performance.now() + waitMs;
  for (;;) {
    await frame();
    if (ready()) return rendered();
    if (performance.now() > deadline) throw new Error(`no ${what}`);
  }
}

export function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function grid(resource = PODS.resource): HTMLElement {
  const found = [
    ...document.querySelectorAll<HTMLElement>('[role="grid"]'),
  ].find((g) => g.getAttribute("aria-label")?.toLowerCase() === resource);
  if (!found) throw new Error(`the ${resource} list is not on screen`);
  return found;
}

function headers(table: HTMLElement): HTMLButtonElement[] {
  return [
    ...table.querySelectorAll<HTMLButtonElement>(
      '[aria-rowindex="1"] [role="columnheader"][aria-sort] > button',
    ),
  ];
}

function header(table: HTMLElement, column: string): HTMLButtonElement {
  const found = headers(table).find((h) => h.textContent === column);
  if (!found) throw new Error(`no ${column} header`);
  return found;
}

export function shownSort(button: HTMLButtonElement): string | null {
  return button.parentElement?.getAttribute("aria-sort") ?? null;
}

function rowAt(table: HTMLElement, index: number): HTMLElement | null {
  return table.querySelector(`[role="row"][aria-rowindex="${index + 2}"]`);
}

function cellText(row: HTMLElement, position: number): string | undefined {
  return (
    row.querySelectorAll(':scope > [role="gridcell"][data-column]')[position]
      ?.textContent ?? undefined
  );
}

/**
 * The count a Restarts cell shows, without how long ago the last restart was,
 * which the cell draws after it in a span of its own.
 */
function shownCount(row: HTMLElement, position: number): string | undefined {
  return (
    row
      .querySelectorAll(':scope > [role="gridcell"][data-column]')
      [position]?.querySelector("[data-fit] > span")?.textContent ?? undefined
  );
}

function onScreen(table: HTMLElement, row: HTMLElement): boolean {
  const top =
    table.querySelector('[aria-rowindex="1"]')?.getBoundingClientRect()
      .bottom ?? table.getBoundingClientRect().top;
  const { top: rowTop, bottom } = row.getBoundingClientRect();
  return bottom > top && rowTop < table.getBoundingClientRect().bottom;
}

/** Whether a row on screen still shows skeletons, its data not yet in. */
function blank(table: HTMLElement): boolean {
  return [
    ...table.querySelectorAll<HTMLElement>(
      '[role="row"]:not([aria-rowindex="1"])',
    ),
  ].some((row) => onScreen(table, row) && cellText(row, 0) === undefined);
}

/** The first rows of the list's window, once it starts at the top and holds them. */
export function topRows(list: ListProbe): string[] | undefined {
  const count = Math.min(TOP_ROWS, list.total);
  const ids = list.items.filter((item) => typeof item === "string");
  if (list.start !== 0 || ids.length < count) return undefined;
  const at = KEYS.map((key) => list.columns.findIndex((c) => c.name === key));
  return ids.slice(0, count).map((id) => {
    const cells = list.cells(id);
    return at.map((i) => String(cells?.[i] ?? "")).join("/");
  });
}

/** The first rows on screen, named as `topRows` names them. */
function shownRows(table: HTMLElement, count: number): string[] {
  const titles = headers(table).map((h) => h.textContent);
  const at = KEYS.map((key) => titles.indexOf(key));
  const shown: string[] = [];
  for (let index = 0; index < count; index++) {
    const row = rowAt(table, index);
    if (!row) break;
    shown.push(at.map((i) => cellText(row, i) ?? "").join("/"));
  }
  return shown;
}

function same(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((item, i) => item === b[i]);
}

export function shows(table: HTMLElement, expected: readonly string[]) {
  return same(shownRows(table, expected.length), expected);
}

/** Rejects when `promise` has not settled within `ms`, naming what it waited for. */
function within<T>(promise: Promise<T>, ms: number, what: string): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`no ${what} within ${String(ms)} ms`));
    }, ms);
    promise.then(resolve, reject).finally(() => {
      clearTimeout(timer);
    });
  });
}

/** The editor area mounts after its space opens, and until then no editor can open. */
async function openEditor(workbench: Workbench, uri: string): Promise<number> {
  const deadline = performance.now() + WAIT_MS;
  for (;;) {
    const clicked = performance.now();
    try {
      workbench.editors.open(uri);
      return clicked;
    } catch (error) {
      if (clicked > deadline) throw error;
      await sleep(50);
    }
  }
}

export function listOf(
  space: string,
  gvr: Gvr,
  namespaces?: readonly string[],
): string {
  return listUri({ space, gvr, ...(namespaces && { namespaces }) });
}

export function podsUri(space: string, namespaces?: readonly string[]): string {
  return listOf(space, PODS, namespaces);
}

/**
 * Opens the space's list of `gvr`, the pods' where it names none, of
 * `namespaces` or of the space's scope: from the click to its first rows
 * painted.
 */
export async function open(
  workbench: Workbench,
  probe: Probe,
  space: string,
  namespaces?: readonly string[],
  gvr: Gvr = PODS,
) {
  const opened = probe.next();
  const clicked = await openEditor(workbench, listOf(space, gvr, namespaces));
  const list = await within(
    opened,
    FIRST_PAINT_WAIT_MS,
    `list subscription for the ${gvr.resource}`,
  );
  const paintedAt = await paintedWhen(
    () => {
      const row = rowAt(grid(gvr.resource), 0);
      return row !== null && cellText(row, 0) !== undefined;
    },
    "first rows",
    FIRST_PAINT_WAIT_MS,
  );
  return {
    list,
    clicked,
    firstPaintMs: paintedAt - clicked,
    firstRowsAt: performance.timeOrigin + paintedAt,
  };
}

async function refresh(): Promise<number> {
  const stamps: number[] = [];
  for (let i = 0; i < 61; i++) stamps.push(await frame());
  const intervals = stamps.slice(1).map((t, i) => t - (stamps[i] ?? t));
  intervals.sort((a, b) => a - b);
  return intervals[Math.floor(intervals.length / 2)] ?? 0;
}

async function scroll(): Promise<Measured["scroll"]> {
  const table = grid();
  const frameMs: number[] = [];
  let blankFrames = 0;
  const first = await frame();
  let last = first;
  for (;;) {
    const at = await frame();
    frameMs.push(at - last);
    last = at;
    if (blank(table)) blankFrames++;
    const elapsed = (at - first) / 1000;
    if (elapsed >= SCROLL_SECONDS) break;
    table.scrollTop = elapsed * SCROLL_PX_PER_SECOND;
  }
  return {
    seconds: SCROLL_SECONDS,
    pxPerSecond: SCROLL_PX_PER_SECOND,
    frameMs,
    blankFrames,
  };
}

async function top(): Promise<void> {
  const table = grid();
  table.scrollTop = 0;
  await paintedWhen(() => {
    const row = rowAt(table, 0);
    return (
      row !== null && onScreen(table, row) && cellText(row, 0) !== undefined
    );
  }, "rows at the top");
}

/**
 * Resolves with the list's first rows once a batch that reflects `view` has
 * them at the top of its window: the view change a click asked for, answered
 * on the subscription the list has.
 */
export function answer(
  list: ListProbe,
  view: number,
  what: string,
): Promise<string[]> {
  const rows = () => (list.view >= view ? topRows(list) : undefined);
  const now = rows();
  if (now) return Promise.resolve(now);
  let stop: () => void = () => undefined;
  const matched = new Promise<string[]>((resolve) => {
    stop = list.listen(() => {
      const first = rows();
      if (first) {
        stop();
        resolve(first);
      }
    });
  });
  return within(matched, WAIT_MS, what).finally(stop);
}

async function sorts(list: ListProbe): Promise<Measured["sort"]> {
  await top();
  const samples: Measured["sort"] = [];
  for (const { column, descending } of SORTS) {
    await sleep(300);
    const sorted = `${column} ${descending ? "descending" : "ascending"}`;
    const table = grid();
    const button = header(table, column);
    const before = shownRows(table, TOP_ROWS);
    const asked = list.nextView();
    const clicked = performance.now();
    button.click();
    const view = await within(asked, WAIT_MS, `view sorted by ${sorted}`);
    const expected = await answer(list, view, `first rows sorted by ${sorted}`);
    if (same(expected, before)) {
      throw new Error(
        `sorting by ${sorted} leaves the first rows as they were`,
      );
    }
    const painted = await paintedWhen(
      () => shows(table, expected),
      `rows sorted by ${sorted}`,
    );
    const shown = shownSort(button);
    if (shown !== (descending ? "descending" : "ascending")) {
      throw new Error(`clicking ${column} sorted it ${String(shown)}`);
    }
    samples.push({ column, descending, ms: painted - clicked });
  }
  return samples;
}

/** Takes one sample into `samples`, and returns why it could not be taken, if so. */
async function sampled(
  samples: number[],
  sample: () => Promise<number>,
): Promise<string | null> {
  try {
    samples.push(await sample());
    return null;
  } catch (error) {
    return toIpcError(error).message;
  }
}

/** Puts the focus back on `was`, or takes it off whatever has it now when `was` took none. */
function refocus(was: Element | null): void {
  if (was instanceof HTMLElement && was !== document.body) was.focus();
  else if (document.activeElement instanceof HTMLElement) {
    document.activeElement.blur();
  }
}

/** The aria-rowindex of the row that has the cursor, once it is on screen with its data. */
export function cursorRow(table: HTMLElement): number | undefined {
  const row = table.querySelector<HTMLElement>('[role="row"][data-cursor]');
  if (!row || !onScreen(table, row) || cellText(row, 0) === undefined) {
    return undefined;
  }
  return Number(row.getAttribute("aria-rowindex"));
}

/** Runs `command` for the focused pod list, and returns the time just before it ran. */
function execute(workbench: Workbench, command: string): number {
  const lookup = workbench.keys.lookup(document.activeElement);
  if (!workbench.commands.enabled(command, lookup)) {
    throw new Error(`${command} is not enabled with the pod list focused`);
  }
  const started = performance.now();
  void workbench.commands.execute(command, lookup);
  return started;
}

async function press(
  workbench: Workbench,
  table: HTMLElement,
  command: string,
  row: () => number,
): Promise<number> {
  await sleep(300);
  const pressed = execute(workbench, command);
  const painted = await paintedWhen(
    () => cursorRow(table) === row(),
    `row that ${command} moves to`,
  );
  return painted - pressed;
}

/** The commands of the End and Home keys, each pressed in turn, from the opposite edge. */
export async function keys(workbench: Workbench): Promise<Keys> {
  const table = grid();
  const was = document.activeElement;
  table.focus();
  const result: Keys = {
    last: [],
    first: [],
    lastError: null,
    firstError: null,
  };
  for (let i = 0; i < PRESSES; i++) {
    result.lastError = await sampled(result.last, () =>
      press(workbench, table, "list.focusLast", () =>
        Number(table.getAttribute("aria-rowcount")),
      ),
    );
    if (result.lastError) break;
    result.firstError = await sampled(result.first, () =>
      press(workbench, table, "list.focusFirst", () => FIRST_ROW),
    );
    if (result.firstError) break;
  }
  refocus(was);
  return result;
}

/** The field `list.find` focuses, which the filter of a narrow list opens in a popover. */
async function filterField(): Promise<HTMLInputElement> {
  const deadline = performance.now() + WAIT_MS;
  for (;;) {
    const active = document.activeElement;
    if (
      active instanceof HTMLInputElement &&
      active.getAttribute("aria-label") === FILTER_LABEL
    ) {
      return active;
    }
    if (performance.now() > deadline)
      throw new Error("no filter field focused");
    await frame();
  }
}

/**
 * Sets the text of a controlled input as a person's typing does: its value,
 * then an input event. React keeps the last value on the element itself, so
 * only the prototype's setter makes its change event see a new one.
 */
function enter(input: HTMLInputElement, text: string): void {
  const value = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    "value",
  );
  if (!value?.set) throw new Error("inputs have no value setter");
  value.set.call(input, text);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function refilter(
  list: ListProbe,
  input: HTMLInputElement,
  text: string,
): Promise<number> {
  await sleep(300);
  const table = grid();
  const before = list.total;
  const asked = list.nextView();
  const typed = performance.now();
  enter(input, text);
  const what = `filtered by ${JSON.stringify(text)}`;
  const view = await within(asked, WAIT_MS, `view ${what}`);
  const expected = await answer(list, view, `first rows ${what}`);
  if (list.total === before) {
    throw new Error(
      `the filter ${JSON.stringify(text)} leaves every row as it was`,
    );
  }
  const painted = await paintedWhen(
    () =>
      shows(table, expected) &&
      Number(table.getAttribute("aria-rowcount")) === list.total + 1,
    `rows ${what}`,
  );
  return painted - typed;
}

async function openFilter(workbench: Workbench): Promise<HTMLInputElement> {
  grid().focus();
  execute(workbench, "list.find");
  return filterField();
}

/**
 * Filters the list by `text` and clears it, in turn, and leaves the filter
 * empty and the focus where it was.
 */
export async function filters(
  workbench: Workbench,
  list: ListProbe,
  text: string,
): Promise<Filters> {
  const result: Filters = {
    filterMs: [],
    clearMs: [],
    filterError: null,
    clearError: null,
  };
  const was = document.activeElement;
  const input = await openFilter(workbench).catch((error: unknown) => {
    result.filterError = toIpcError(error).message;
  });
  if (input) {
    for (let i = 0; i < FILTERS; i++) {
      result.filterError = await sampled(result.filterMs, () =>
        refilter(list, input, text),
      );
      if (result.filterError) break;
      result.clearError = await sampled(result.clearMs, () =>
        refilter(list, input, ""),
      );
      if (result.clearError) break;
    }
    if (input.value) enter(input, "");
  }
  refocus(was);
  return result;
}

/** The pod a row id names, its last part. */
function podOf(id: string): string {
  return id.slice(id.lastIndexOf("/") + 1);
}

/**
 * Watches the Restarts cells of the rows on screen change for a minute, and
 * records when each new count was painted, for the report to join with the
 * churn's log of when it sent that count.
 */
async function changes(
  list: ListProbe,
  steady: () => Promise<void>,
): Promise<Measured["changes"]> {
  const table = grid();
  const position = headers(table).findIndex((h) => h.textContent === RESTARTS);
  if (position < 0) throw new Error(`no ${RESTARTS} header`);
  const pending = new Map<string, string>();
  const result: Measured["changes"] = {
    seconds: CHANGE_SECONDS,
    from: 0,
    to: 0,
    painted: [],
    offscreen: 0,
    superseded: 0,
    timedOut: 0,
    frameMs: [],
  };
  const arrived = new Map<string, number>();
  const stop = list.listen((at, _, changed) => {
    for (const { id, column, text } of changed) {
      if (column !== RESTARTS) continue;
      if (pending.has(id)) result.superseded++;
      pending.set(id, text);
      arrived.set(id, at);
    }
  });
  await steady();
  result.from = performance.timeOrigin + performance.now();
  const end = performance.now() + CHANGE_SECONDS * 1000;
  let last: number | undefined;
  while (performance.now() < end) {
    const now = await frame();
    if (last !== undefined) result.frameMs.push(now - last);
    last = now;
    const shown: { id: string; text: string }[] = [];
    for (const [id, text] of pending) {
      const index = list.indexOf(id);
      const row = index < 0 ? null : rowAt(table, index);
      const count = /^\d+/.exec(text)?.[0];
      if (!row || !onScreen(table, row)) {
        result.offscreen++;
        pending.delete(id);
      } else if (count !== undefined && shownCount(row, position) === count) {
        shown.push({ id, text });
        pending.delete(id);
      } else if (now - (arrived.get(id) ?? now) > PAINT_TIMEOUT_MS) {
        result.timedOut++;
        pending.delete(id);
      }
    }
    if (shown.length > 0) {
      const at = performance.timeOrigin + (await rendered());
      for (const { id, text } of shown) {
        result.painted.push({
          pod: podOf(id),
          restarts: Number.parseInt(text, 10),
          at,
        });
      }
    }
  }
  stop();
  result.to = performance.timeOrigin + performance.now();
  return result;
}

/**
 * Opens the space's pod list, then scrolls it, sorts it and watches it
 * change, timing each in the webview (ARCHITECTURE 3.8). `steady` runs once
 * the list is open under churn, for the harness to sample memory, and `visible`
 * once the driver only sleeps, for it to sample the page's own CPU. The keys
 * and the filter are `touch`'s: they leave a row with the cursor, which none
 * of this has, so they run once the idle sample is taken.
 */
export async function drive(
  workbench: Workbench,
  probe: Probe,
  {
    space,
    steady,
    visible,
  }: {
    space: string;
    steady: () => Promise<void>;
    visible: () => Promise<void>;
  },
): Promise<{ measured: Measured; list: ListProbe }> {
  const first = await open(workbench, probe, space);
  await sleep(1000);
  const refreshMs = await refresh();
  const scrolled = await scroll();
  const { list } = first;
  const sorted = await sorts(list);
  await top();
  const changed = await changes(list, steady);
  await visible();
  await sleep(VISIBLE_MS);
  return {
    measured: {
      rows: list.total,
      refreshMs,
      firstPaintMs: first.firstPaintMs,
      firstRowsAt: first.firstRowsAt,
      scroll: scrolled,
      sort: sorted,
      changes: changed,
    },
    list,
  };
}

/** Presses End and Home on the list, and filters it, leaving it as it was. */
export async function touch(
  workbench: Workbench,
  list: ListProbe,
): Promise<Touches> {
  const pressed = await keys(workbench);
  const filtered = await filters(workbench, list, FILTER_TEXT);
  return { keys: pressed, filter: filtered };
}

/** What `touch` measured when it could not start: every series says why. */
export function untouched(error: unknown): Touches {
  const why = toIpcError(error).message;
  return {
    keys: { last: [], first: [], lastError: why, firstError: why },
    filter: { filterMs: [], clearMs: [], filterError: why, clearError: why },
  };
}
