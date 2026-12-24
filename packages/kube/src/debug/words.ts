import type {
  DebugRights,
  DebugSession,
  ShellEnd,
  ShellEvent,
} from "@twigo/protocol";
import { ending, type Ending } from "../xterm/words";
import type { DebugInput } from "../uri";

/** The code of a process that was killed, which a shell passes on as its own when the person leaves it after one. */
const KILLED = 137;

export function debugTitle({ pod, n }: Pick<DebugInput, "pod" | "n">): string {
  return `${pod} · debug${n === undefined ? "" : ` (${String(n)})`}`;
}

/** What a debug tab says once its shell runs, in the scrollback before the shell's output. */
export function beside(
  container: string,
  { files }: DebugSession,
  rights: DebugRights,
): string {
  const ends = "This container ends when its tab closes.";
  if (files === null) return ends;
  const closed =
    rights === "same"
      ? " Where they are closed to this user, Root opens them."
      : "";
  return `The files of ${container} are in ${files}.${closed} ${ends}`;
}

export function debugEnding(end: ShellEnd): Ending {
  const said = ending(end);
  if (end.reason === "exited" && end.code === KILLED) {
    return {
      ...said,
      detail:
        "It is the code of a killed process, as when the debug container ends with a container whose processes it shares, its pod is deleted or it runs out of memory.",
    };
  }
  return said;
}

export function refusal(end: ShellEnd, image: string): Ending {
  return end.reason === "noShell"
    ? { ...ending(end), title: `${image} has no shell.` }
    : ending(end);
}

/** What a container that has not started yet waits for; `stuck` where the kubelet says something went wrong and tries again. */
export function startingWords(
  { reason, message }: Extract<ShellEvent, { state: "starting" }>,
  image: string,
): {
  readonly title: string;
  readonly detail?: string;
  readonly stuck: boolean;
} {
  if (reason === "ErrImagePull" || reason === "ImagePullBackOff") {
    return {
      title: `The node could not pull ${image}.`,
      ...(message !== null && { detail: message }),
      stuck: true,
    };
  }
  if (message !== null && reason !== null) {
    return { title: `${reason}.`, detail: message, stuck: true };
  }
  return { title: `Pulling and starting ${image}…`, stuck: false };
}
