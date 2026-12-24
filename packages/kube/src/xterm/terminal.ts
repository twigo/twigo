import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal, type IDisposable, type ITerminalAddon } from "@xterm/xterm";
import {
  ShellSession,
  type Backend,
  type ShellEnd,
  type ShellEvent,
  type SubscriptionId,
} from "@twigo/protocol";
import type { Platform } from "@twigo/workbench";
import { terminalFont, terminalTheme } from "./theme";
import { ending, type Ending } from "./words";

/** The lines a terminal keeps (ARCHITECTURE 4.6). */
const SCROLLBACK = 5000;

/** How long a layout change waits for the next one before the terminal is fitted. */
const FIT_MS = 100;

/** What a terminal draws: regular text, and bold, which takes the family's 600 face. */
const FACES = ["12px", "bold 12px"];

/**
 * The modes a program leaves on: the mouse, bracketed paste and focus
 * reporting, and the cursor, hidden while the input is off. Written when a
 * session ends too, since a restart's reset is parsed after the task that
 * focuses the terminal, which would report the focus to the new shell.
 */
const CURSOR_OFF = "\x1b[?25l";
const MODES_OFF = `\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1006l\x1b[?2004l${CURSOR_OFF}`;
/** Leaves the alternate screen, which restores the cursor: a terminal that is not on it would jump home. */
const LEAVE_ALTERNATE = "\x1b[?1049l";
/**
 * A soft reset (DECSTR): the cursor and keypad keys, bracketed paste, focus
 * reporting, wrapping, insert and origin modes, and the cursor shown
 * ([`CoreService.reset`](https://github.com/xtermjs/xterm.js/blob/f70764dd3da05ebda0390605c6f9adbbea3f0e90/src/common/services/CoreService.ts#L68-L72)).
 * The screen and the scrollback stay, and so does the mouse, which is
 * `MODES_OFF`'s.
 */
const SOFT_RESET = "\x1b[!p";
const SESSION_STARTS = `${MODES_OFF}${SOFT_RESET}`;

/** The logs' bright black, for words that are not the process's. */
const QUIET = "\x1b[90m";
const PLAIN = "\x1b[0m";

const encoder = new TextEncoder();

/** `restored` where nothing was started: a tab from the saved layout, and one that asks first. */
export type SessionStatus = ShellEvent | { readonly state: "restored" };

/** A session a plan's run or `terminal_create` answered with, and how it joins its process. */
export interface SessionStart {
  readonly id: SubscriptionId;
  /** Whether the process has a terminal; without one, its line feeds come with no carriage return. */
  readonly tty: boolean;
  /** Whether what is typed reaches the process. */
  readonly stdin: boolean;
}

export interface TerminalOptions {
  readonly backend: Backend;
  readonly platform: Platform;
  readonly report: (error: unknown) => void;
  readonly openUrl: (url: string) => void;
  /** Whether the workbench takes a key press, which the terminal then gives up. */
  readonly binds: (event: KeyboardEvent) => boolean;
  /** The WebGL renderer of a terminal; a test brings another, as jsdom has no WebGL. */
  readonly webgl?: () => WebglRenderer;
}

export interface WebglRenderer extends ITerminalAddon {
  readonly onContextLoss: (listener: () => void) => IDisposable;
}

/**
 * What a shell tab and a terminal tab own of xterm (ARCHITECTURE 4.6). The
 * terminal and its element belong to the tab, not to the view: a view moves
 * the element in when it mounts, so a tab moved to another group or hidden
 * with the panel loses nothing, and the session goes on writing to the
 * terminal meanwhile.
 */
export class ShellTerminal {
  readonly host = document.createElement("div");
  readonly term: Terminal;
  readonly #options: TerminalOptions;
  readonly #changed: () => void;
  readonly #fit = new FitAddon();
  #status: SessionStatus;
  /** A session the plan's run answered with, not yet opened with the terminal's size. */
  #pending: SubscriptionId | undefined;
  #session: ShellSession | undefined;
  #stdin = true;
  /** Whether the session has run, so that its ending has a screen to stand on. */
  #ran = false;
  #unsubscribe: (() => void) | undefined;
  #opened = false;
  #shown = false;
  /** WebGL failed to load or lost its context: this terminal stays on the DOM renderer. */
  #software = false;
  #webgl: WebglRenderer | undefined;
  #unload: ReturnType<typeof setTimeout> | undefined;
  #fitTimer: ReturnType<typeof setTimeout> | undefined;
  #faces: Promise<void> | undefined;
  #faced = false;
  #steps: Promise<void> = Promise.resolve();
  /** The starts whose steps have not finished: while one waits, only the queue opens the session. */
  #starting = 0;

  constructor(
    options: TerminalOptions,
    changed: () => void,
    session: SessionStart | undefined,
  ) {
    this.#options = options;
    this.#changed = changed;
    this.#pending = session?.id;
    this.#status =
      session === undefined ? { state: "restored" } : { state: "connecting" };
    this.host.className = "size-full overflow-hidden font-mono";
    this.term = new Terminal({
      allowProposedApi: true,
      scrollback: SCROLLBACK,
      cursorBlink: true,
      fontSize: 12,
      fontFamily: terminalFont(),
      theme: terminalTheme(),
      linkHandler: {
        activate: (event, text) => {
          const modifier =
            options.platform === "mac" ? event.metaKey : event.ctrlKey;
          if (modifier && isWebLink(text)) options.openUrl(text);
        },
      },
    });
    this.term.loadAddon(this.#fit);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.onData((data) => {
      this.#session?.input(encoder.encode(data));
    });
    this.term.onBinary((data) => {
      this.#session?.input(Uint8Array.from(data, (char) => char.charCodeAt(0)));
    });
    this.term.onResize(({ cols, rows }) => {
      this.#session?.resize(cols, rows);
    });
    this.term.attachCustomKeyEventHandler(
      (event) => !(event.type === "keydown" && options.binds(event)),
    );
    if (session) {
      this.#join(session);
      if (!session.stdin) this.term.write(CURSOR_OFF);
    }
  }

  getStatus(): SessionStatus {
    return this.#status;
  }

  get live(): boolean {
    return this.#status.state !== "ended" && this.#status.state !== "restored";
  }

  attach(container: HTMLElement): void {
    if (this.host.parentElement !== container) container.append(this.host);
  }

  /**
   * Whether the tab is on screen: not behind another tab, not under a
   * maximized panel, not in a hidden one. WebGL is held only while it is,
   * and given up after the task that hid the tab, so a tab hidden and shown
   * again in one task keeps its context.
   */
  setShown(shown: boolean): void {
    if (shown === this.#shown) return;
    this.#shown = shown;
    clearTimeout(this.#unload);
    if (shown) {
      this.#fitNow();
      this.#loadWebgl();
    } else {
      this.#unload = setTimeout(() => {
        this.#dropWebgl();
      }, 0);
    }
  }

  /** Fits the terminal to its container once the layout has held still for a moment. */
  layout(): void {
    clearTimeout(this.#fitTimer);
    this.#fitTimer = setTimeout(() => {
      this.#fitNow();
    }, FIT_MS);
  }

  /** Whether the terminal is on the page, which is when it can take the focus. */
  get opened(): boolean {
    return this.#opened;
  }

  focus(): void {
    this.term.focus();
  }

  /** The renderer in use, for a test. */
  get renderer(): "webgl" | "dom" {
    return this.#webgl ? "webgl" : "dom";
  }

  /**
   * Starts, or starts again, with the session a plan's run answered with. A
   * running session replaced while a program holds the alternate screen
   * leaves it, as an ending does, and only then resets; and a terminal whose
   * cursor is not at the start of a line gives the new session a line of its
   * own: zsh marks a prompt that does not start one with an inverse `%`.
   */
  start(session: SessionStart): void {
    this.#release();
    this.#pending = session.id;
    this.#ran = false;
    this.#status = { state: "connecting" };
    this.#join(session);
    this.#starting++;
    this.#enqueue(async () => {
      try {
        await this.#parsed();
        if (this.term.buffer.active.type === "alternate") {
          await this.#parsed(LEAVE_ALTERNATE);
        }
        await this.#parsed(
          `${SESSION_STARTS}${session.stdin ? "" : CURSOR_OFF}`,
        );
        if (this.term.buffer.active.cursorX > 0) await this.#parsed("\r\n");
        if (this.#pending === session.id) this.#begin();
      } finally {
        this.#starting--;
      }
    });
    this.#changed();
  }

  /** Closes the session, and leaves the tab with nothing started. */
  stop(): void {
    this.#release();
    this.#status = { state: "restored" };
    this.#changed();
  }

  /**
   * Runs a step that reads the screen after the steps before it: each waits
   * for the output so far to be parsed, and the next for what it wrote. A
   * start that follows an ending at once reads the screen the ending left,
   * and its session opens after both.
   */
  #enqueue(step: () => Promise<void>): void {
    this.#steps = this.#steps.then(step).catch(this.#options.report);
  }

  #parsed(data = ""): Promise<void> {
    return new Promise((resolve) => {
      this.term.write(data, resolve);
    });
  }

  /**
   * A process with no terminal writes bare line feeds, which a terminal
   * would draw as a staircase, so they come with carriage returns; one
   * that keeps no stdin takes no input.
   */
  #join({ tty, stdin }: SessionStart): void {
    this.#stdin = stdin;
    this.term.options.convertEol = !tty;
    this.term.options.disableStdin = !stdin;
  }

  dispose(): void {
    clearTimeout(this.#unload);
    clearTimeout(this.#fitTimer);
    this.#release();
    this.#dropWebgl();
    this.term.dispose();
    this.host.remove();
  }

  /** Closes the session, or the one never opened, so Rust frees its place. */
  #release(): void {
    this.#unsubscribe?.();
    this.#unsubscribe = undefined;
    this.#session?.close();
    this.#session = undefined;
    if (this.#pending !== undefined) {
      this.#options.backend
        .invoke("shell_close", this.#pending)
        .catch(this.#options.report);
      this.#pending = undefined;
    }
  }

  #fitNow(): void {
    if (
      !this.#shown ||
      !this.host.isConnected ||
      this.host.offsetWidth === 0 ||
      this.host.offsetHeight === 0
    ) {
      return;
    }
    if (this.#opened) {
      this.#fit.fit();
    } else {
      if (!this.#faceIn()) return;
      this.term.open(this.host);
      this.#opened = true;
      this.#fit.fit();
      this.#loadWebgl();
      if (this.#starting === 0) this.#begin();
      this.#changed();
    }
  }

  /**
   * Whether the family's faces are in. xterm measures its cell when it
   * opens and keeps that width for a face that arrives later, so the
   * terminal opens once they are, or once they have failed, which is
   * reported.
   */
  #faceIn(): boolean {
    const faces = FACES.map(
      (face) => `${face} ${this.term.options.fontFamily}`,
    );
    if (this.#faced || faces.every((face) => document.fonts.check(face))) {
      return true;
    }
    if (this.#faces === undefined) {
      this.#faces = Promise.all(faces.map((face) => document.fonts.load(face)))
        .catch(this.#options.report)
        .then(() => {
          this.#faced = true;
          this.#fitNow();
        });
    }
    return false;
  }

  /** The first size goes in `shell_open`, so the session opens once the terminal is mounted and fitted. */
  #begin(): void {
    const id = this.#pending;
    if (id === undefined || !this.#opened) return;
    this.#pending = undefined;
    const session = new ShellSession(
      this.#options.backend,
      { id, cols: this.term.cols, rows: this.term.rows },
      (bytes, parsed) => {
        this.term.write(bytes, parsed);
      },
      this.#options.report,
    );
    this.#session = session;
    this.#unsubscribe = session.subscribe(() => {
      this.#sync(session.getSnapshot());
    });
  }

  /** The session runs, and none of the process's output is drawn yet. */
  protected running?(stdin: boolean): void;

  /** The session ended, `ran` where it had run. */
  protected ended(end: ShellEnd, _ran: boolean): void {
    this.sayEnding(ending(end));
  }

  /** Writes words of Twigo's own into the scrollback. */
  protected say(lines: readonly string[]): void {
    this.term.write(`${QUIET}${lines.join("\r\n")}${PLAIN}\r\n`);
  }

  /** Writes how the session ended under what the process left, and takes no more input. */
  protected sayEnding({ title, detail }: Ending): void {
    const lines = [title, ...(detail?.split(/\r?\n/) ?? [])];
    this.term.options.disableStdin = true;
    this.#enqueue(async () => {
      await this.#parsed();
      const leave =
        this.term.buffer.active.type === "alternate" ? LEAVE_ALTERNATE : "";
      await this.#parsed(
        `${leave}${MODES_OFF}\r\n${QUIET}${lines.join("\r\n")}${PLAIN}\r\n`,
      );
    });
  }

  #sync(next: ShellEvent): void {
    const was = this.#status.state;
    this.#status = next;
    if (next.state === "running" && was !== "running") {
      this.#ran = true;
      this.running?.(this.#stdin);
    }
    if (next.state === "ended" && was !== "ended") {
      this.ended(next.end, this.#ran);
    }
    this.#changed();
  }

  #loadWebgl(): void {
    if (!this.#opened || !this.#shown || this.#webgl || this.#software) return;
    try {
      const renderer = this.#options.webgl?.() ?? new WebglAddon();
      this.term.loadAddon(renderer);
      renderer.onContextLoss(() => {
        this.#software = true;
        this.#dropWebgl();
      });
      this.#webgl = renderer;
    } catch {
      this.#software = true;
    }
  }

  #dropWebgl(): void {
    this.#webgl?.dispose();
    this.#webgl = undefined;
  }
}

/** An OSC 8 link opens only as `http` or `https`; anything else, such as `javascript:`, does nothing. */
function isWebLink(text: string): boolean {
  try {
    const { protocol } = new URL(text);
    return protocol === "http:" || protocol === "https:";
  } catch {
    return false;
  }
}
