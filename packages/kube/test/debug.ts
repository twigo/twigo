import type { DebugContainer, DebugSession, Friction } from "@twigo/protocol";
import { plan, type FakeBackend } from "@twigo/protocol/testing";

export const STEADY: DebugContainer = {
  name: "api",
  steady: true,
  userKnown: true,
};
export const CRASHING: DebugContainer = {
  name: "worker",
  steady: false,
  userKnown: false,
};

/**
 * The debug containers the core adds on `fake`: `debug_containers` answers
 * the `containers` of a pod, the first the default, a debug plan carries
 * `friction`, runs at once unless the test says another, and its run answers
 * a session of the next number in the container `debug`. What becomes of the
 * session the test says itself, on `fake.stream("shell_open")`.
 */
export function debugging(
  fake: FakeBackend,
  {
    containers = [STEADY],
    friction = { kind: "atOnce" },
    debug = { container: "debugger-x7k2p", files: "/proc/1/root" },
  }: {
    containers?: readonly DebugContainer[];
    friction?: Friction;
    debug?: DebugSession;
  } = {},
) {
  fake.reply("debug_containers", {
    containers: [...containers],
    default: containers[0]?.name ?? "",
  });
  let plans = 0;
  let sessions = 0;
  fake.reply("command_plan", (request) => {
    if (request.action !== "debug") {
      throw new Error(`no action is scripted for a ${request.action} plan`);
    }
    const { space, pod } = request.target;
    return plan({
      id: ++plans,
      context: { name: space, environment: "development", mode: "read-write" },
      friction,
      question: `Add a debug container to pod ${pod} on ${space}?`,
      confirm: "Add",
      destructive: false,
      doing: `Adding a debug container to ${pod}`,
    });
  });
  fake.reply("command_execute", (_request, stream) => {
    stream.push({
      state: "session",
      id: ++sessions,
      tty: true,
      stdin: true,
      debug,
    });
    return null;
  });
}
