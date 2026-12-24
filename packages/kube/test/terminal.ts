import { afterAll, beforeAll } from "vitest";
import type { ShellEnd, TerminalKind } from "@twigo/protocol";
import type { FakeBackend, Opened } from "@twigo/protocol/testing";
import type { ShellTerminal } from "../src/xterm/terminal";

/** jsdom lays nothing out, so xterm measures a cell as 0 by 0 and never fits: every element is 256 by 16, which makes a cell 8 by 16. */
export function withTerminalLayout() {
  beforeAll(() => {
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
      configurable: true,
      get: () => 256,
    });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
      configurable: true,
      get: () => 16,
    });
  });
  afterAll(() => {
    Reflect.deleteProperty(HTMLElement.prototype, "offsetWidth");
    Reflect.deleteProperty(HTMLElement.prototype, "offsetHeight");
  });
}

export function sized(
  tab: Pick<ShellTerminal, "host">,
  width = 640,
  height = 320,
): void {
  tab.host.style.width = `${String(width)}px`;
  tab.host.style.height = `${String(height)}px`;
}

export function scrollback({ term }: Pick<ShellTerminal, "term">): string {
  const { active } = term.buffer;
  return Array.from(
    { length: active.length },
    (_, at) => active.getLine(at)?.translateToString(true) ?? "",
  ).join("\n");
}

export function enter(init: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key: "Enter",
    code: "Enter",
    bubbles: true,
    cancelable: true,
    ...init,
  });
  Object.defineProperty(event, "keyCode", { value: 13 });
  return event;
}

/** xterm reads `keyCode`, which jsdom does not take from a keyboard event's init. */
export function ctrlC(target: Element): void {
  const event = new KeyboardEvent("keydown", {
    key: "c",
    code: "KeyC",
    ctrlKey: true,
    bubbles: true,
    cancelable: true,
  });
  Object.defineProperty(event, "keyCode", { value: 67 });
  target.dispatchEvent(event);
}

export const KUBECONFIG: TerminalKind = { kind: "kubeconfig" };
export const PROXY: TerminalKind = { kind: "proxy", why: "mode" };

export interface TerminalSession {
  readonly shell?: string;
  readonly prompt?: string;
  readonly kubeconfigKept?: boolean;
}

/**
 * The terminals the core makes on `fake`: each `terminal_create` answers a
 * session of the next number, of the kind `kind` says now, running `shell`
 * and keeping its KUBECONFIG as `kubeconfigKept` says, and each `shell_open`
 * runs and prints its prompt. `shell(n)` is the stream of the n-th session,
 * which the test says the shell's output down.
 */
export function terminals(
  fake: FakeBackend,
  {
    shell = "zsh",
    prompt = "you@mac ~ % ",
    kubeconfigKept = true,
  }: TerminalSession = {},
) {
  let ids = 0;
  const own = {
    kind: (_context: string): TerminalKind => KUBECONFIG,
    shell: (n: number): Opened<"shell_open"> => {
      const found = fake.streams("shell_open")[n - 1];
      if (!found) throw new Error(`no shell ${String(n)} was opened`);
      return found;
    },
    end: (n: number, end: ShellEnd) => {
      own.shell(n).push({ state: "ended", end });
    },
  };
  fake.reply("terminal_create", ({ context }) => ({
    id: ++ids,
    kind: own.kind(context),
    shell,
    kubeconfigKept,
  }));
  fake.reply("shell_open", (_open, stream) => {
    queueMicrotask(() => {
      stream.push({ state: "running" });
      stream.push(prompt);
    });
    return null;
  });
  return own;
}
