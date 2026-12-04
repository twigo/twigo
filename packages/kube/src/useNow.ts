import { useEffect, useState, useSyncExternalStore } from "react";

const TICK_MS = 1000;
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setInterval> | undefined;
let now = 0;
let held = false;

/**
 * The clock, read once and held for the code that runs now, until a microtask
 * or a tick lets it go: React reads a snapshot twice in a row and requires the
 * same value.
 */
function current(): number {
  if (!held) {
    now = Date.now();
    held = true;
    queueMicrotask(() => {
      held = false;
    });
  }
  return now;
}

function tick() {
  held = false;
  for (const listener of listeners) listener();
}

function restart() {
  clearInterval(timer);
  timer = undefined;
  if (listeners.size > 0 && !document.hidden) {
    timer = setInterval(tick, TICK_MS);
  }
}

function onVisibility() {
  restart();
  if (!document.hidden) tick();
}

function subscribe(listener: () => void): () => void {
  if (listeners.size === 0) {
    document.addEventListener("visibilitychange", onVisibility);
  }
  listeners.add(listener);
  if (timer === undefined) restart();
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    document.removeEventListener("visibilitychange", onVisibility);
    restart();
  };
}

/**
 * The time, refreshed every second while the document is visible. Every caller
 * shares one timer, so that the page wakes once however many ages it shows.
 */
export function useNow(): number {
  const [time, setTime] = useState(current);
  useEffect(
    () =>
      subscribe(() => {
        setTime(current());
      }),
    [],
  );
  return time;
}

/**
 * What `read` makes of the time, on the same timer as `useNow`: a component
 * draws again only when the result changes, so a text that moves once a
 * minute is not drawn every second.
 */
export function useNowAs<T extends string | number | boolean | undefined>(
  read: (now: number) => T,
): T {
  return useSyncExternalStore(subscribe, () => read(current()));
}
