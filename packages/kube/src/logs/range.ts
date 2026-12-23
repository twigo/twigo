import type { Since } from "@twigo/protocol";
import { sameData } from "@twigo/utils";
import type { SessionState } from "@twigo/workbench";

/** Where a session starts, as the range offers it (ARCHITECTURE 4.6). */
export const RANGES: readonly {
  id: string;
  label: string;
  /** What a narrow toolbar's button says. */
  short: string;
  since: Since;
}[] = [
  {
    id: "lines",
    label: "Last 1,000 lines per container",
    short: "1,000 lines",
    since: { type: "lines", lines: 1000 },
  },
  {
    id: "5m",
    label: "Last 5 min",
    short: "5 min",
    since: { type: "seconds", seconds: 300 },
  },
  {
    id: "15m",
    label: "Last 15 min",
    short: "15 min",
    since: { type: "seconds", seconds: 900 },
  },
  {
    id: "1h",
    label: "Last 1 h",
    short: "1 h",
    since: { type: "seconds", seconds: 3600 },
  },
  {
    id: "6h",
    label: "Last 6 h",
    short: "6 h",
    since: { type: "seconds", seconds: 21600 },
  },
  {
    id: "start",
    label: "Since each container started",
    short: "Since start",
    since: { type: "start" },
  },
];

/** What the range's button says: the start picked, short on a narrow toolbar. */
export function rangeLabel(since: Since, narrow = false): string {
  const picked = RANGES.find((range) => sameData(range.since, since));
  return (narrow ? picked?.short : picked?.label) ?? "Range";
}

/** Why a log shows no line: its view keeps none, its containers left none, or none came yet. */
export function noLines(
  narrowed: boolean,
  state: SessionState,
  since: Since,
): { title: string; body: string } {
  if (narrowed) {
    return {
      title: "No lines match",
      body: "Clear the filter, the level or the range to see every line.",
    };
  }
  if (state === "ended") {
    return {
      title: "No lines",
      body: "The containers ended, and there is no log of theirs to read.",
    };
  }
  if (state === "running" && since.type === "seconds") {
    return {
      title: `No lines in the ${rangeLabel(since).toLowerCase()}`,
      body: "Lines show here as the containers write them. A longer range may have older ones.",
    };
  }
  return {
    title: "No lines yet",
    body: "Lines show here as the containers write them.",
  };
}

/** Four labels under the histogram, with their day where it begins before today, its end `now` while it reaches the present. */
export function ticks(from: string, to: string, now: number): string[] {
  const begin = Date.parse(from);
  const end = Date.parse(to);
  const seconds = end - begin < 15 * 60_000;
  const today = new Date(begin).toDateString() === new Date(now).toDateString();
  const label = (at: number) =>
    new Date(at).toLocaleString("en-GB", {
      ...(!today && { day: "numeric", month: "short" }),
      hour: "2-digit",
      minute: "2-digit",
      ...(seconds && { second: "2-digit" }),
    });

  return [0, 1, 2, 3].map((step) => {
    const at = begin + ((end - begin) * step) / 3;
    return step === 3 && now - end < 5000 ? "now" : label(at);
  });
}
