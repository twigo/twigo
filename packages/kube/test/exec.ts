import { IpcError, type Friction, type ShellEnd } from "@twigo/protocol";
import { plan, type FakeBackend } from "@twigo/protocol/testing";

export const NO_SHELL: ShellEnd = {
  reason: "noShell",
  message: `OCI runtime exec failed: exec failed: unable to start container process: exec: "sh": executable file not found in $PATH: unknown`,
};

export const PANICKED: ShellEnd = {
  reason: "failed",
  error: new IpcError(
    "internal.panic",
    "Twigo stopped this shell on an internal error",
  ),
};

export const FORBIDDEN: ShellEnd = {
  reason: "failed",
  error: new IpcError(
    "stream.get-refused",
    "You may not get pods/exec of web-7d9f. Twigo opens the stream over WebSocket, which needs get; kubectl falls back to SPDY, which needs only create.",
    undefined,
    { reason: "Forbidden", causes: [] },
  ),
};

export type Session = "running" | "queued" | ShellEnd;

export const CONFIRM: Friction = { kind: "confirm" };

/**
 * The shells the core opens on `fake`: `shell_containers` answers the
 * `containers` of a pod, the first the default unless `preferred` names one;
 * a shell plan carries `friction`, runs at once unless the test says another,
 * and its run answers a session of the next number, which says `session` once
 * opened. A test that means a refusal scripts it with `fake.refuse`.
 */
export function shelling(
  fake: FakeBackend,
  {
    containers = ["api", "istio-proxy"],
    preferred = containers[0] ?? "",
    session = "running",
    friction = { kind: "atOnce" },
  }: {
    containers?: readonly string[];
    preferred?: string;
    session?: Session;
    friction?: Friction;
  } = {},
) {
  fake.reply("shell_containers", {
    containers: [...containers],
    default: preferred,
  });
  let plans = 0;
  let sessions = 0;
  fake.reply("command_plan", (request) => {
    if (request.action !== "shell") {
      throw new Error(`no action is scripted for a ${request.action} plan`);
    }
    const { space, pod, container } = request.target;
    const found = fake.contexts().find(({ name }) => name === space);
    if (!found) throw new Error(`no context ${space}`);
    const { access } = found;
    const attach = request.kind === "attach";
    return plan({
      id: ++plans,
      context: {
        name: space,
        environment: access.environment,
        mode: access.mode,
      },
      friction,
      question: `${attach ? "Attach to the main process of" : "Open a shell in"} container ${container} of pod ${pod} on ${space}?`,
      confirm: attach ? "Attach" : "Open shell",
      destructive: false,
      doing: `${attach ? "Attaching to" : "Opening a shell in"} ${pod}`,
    });
  });
  fake.reply("command_execute", (_request, stream) => {
    stream.push({
      state: "session",
      id: ++sessions,
      tty: true,
      stdin: true,
      debug: null,
    });
    return null;
  });
  fake.reply("shell_open", (_request, stream) => {
    queueMicrotask(() => {
      if (session === "running") stream.push({ state: "running" });
      else if (session === "queued") stream.push({ state: "queued" });
      else stream.push({ state: "ended", end: session });
    });
    return null;
  });
}
