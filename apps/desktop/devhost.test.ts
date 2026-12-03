import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { twigoHost } from "./devhost";

vi.mock("node:child_process", () => ({ spawn: vi.fn() }));

const LISTENING = "twigo-devhost listening on ws://127.0.0.1:43210";

class FakeChild extends EventEmitter {
  readonly stdout = new PassThrough();
  readonly stderr = new PassThrough();
  killed = false;
  readonly kill = vi.fn(() => {
    this.killed = true;
    return true;
  });

  say(line: string, stream: "stdout" | "stderr" = "stdout") {
    this[stream].write(`${line}\n`);
  }

  async end(code: number | null, signal: string | null = null) {
    this.stdout.end();
    this.stderr.end();
    await new Promise((resolve) => setImmediate(resolve));
    this.emit("close", code, signal);
  }
}

const logger = { info: vi.fn(), error: vi.fn() };
let child: FakeChild;
let processListeners: ((...args: unknown[]) => void)[];

function plugin() {
  return twigoHost({ repository: "/repo", port: 1431 });
}

function serve() {
  const httpServer = new EventEmitter();
  return { httpServer, config: { logger }, printUrls: vi.fn() };
}

const settled = () => new Promise((resolve) => setImmediate(resolve));

async function started(server = serve()) {
  const host = plugin();
  const ready = host.configureServer(server);
  child.say(LISTENING);
  await ready;
  return { host, server };
}

function spawned() {
  const [command, args, options] = vi.mocked(spawn).mock
    .calls[0] as unknown as [
    string,
    string[],
    { cwd: string; env: Record<string, string> },
  ];
  return { command, args, ...options };
}

beforeEach(() => {
  child = new FakeChild();
  vi.mocked(spawn).mockReset();
  vi.mocked(spawn).mockReturnValue(child as never);
  logger.info.mockReset();
  logger.error.mockReset();
  vi.stubEnv("TWIGO_KUBECONFIG", "/kind.yaml");
  vi.stubEnv("TWIGO_LAYOUT", "");
  vi.stubEnv("TWIGO_DEVHOST_TOKEN", undefined);
  processListeners = [];
  const once = process.once.bind(process);
  const off = process.off.bind(process);
  vi.spyOn(process, "once").mockImplementation(((
    event: string,
    listener: (...args: unknown[]) => void,
  ) => {
    if (event !== "exit") return once(event, listener);
    processListeners.push(listener);
    return process;
  }) as never);
  vi.spyOn(process, "off").mockImplementation(((
    event: string,
    listener: (...args: unknown[]) => void,
  ) => {
    if (event !== "exit") return off(event, listener);
    processListeners = processListeners.filter((l) => l !== listener);
    return process;
  }) as never);
});

afterEach(() => {
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

test("it serves only for vite --mode browser", () => {
  const { apply } = plugin();
  expect(apply({}, { command: "serve", mode: "browser" })).toBe(true);
  expect(apply({}, { command: "serve", mode: "development" })).toBe(false);
  expect(apply({}, { command: "build", mode: "browser" })).toBe(false);
});

test("it refuses to start the server without TWIGO_KUBECONFIG, and says what to set", async () => {
  vi.stubEnv("TWIGO_KUBECONFIG", "");
  await expect(plugin().configureServer(serve())).rejects.toThrow(
    /TWIGO_KUBECONFIG/,
  );
  expect(spawn).not.toHaveBeenCalled();
});

test("it runs the host from the repository's root with the token, the page's origins and the kubeconfig", async () => {
  await started();

  const { command, args, cwd, env } = spawned();
  expect(command).toBe("cargo");
  expect(args).toEqual(["run", "-q", "-p", "twigo-devhost", "--"]);
  expect(cwd).toBe("/repo");
  expect(env.TWIGO_DEVHOST_TOKEN).toMatch(/^[0-9a-f]{64}$/);
  expect(env.TWIGO_DEVHOST_ORIGINS).toBe(
    "http://localhost:1431,http://127.0.0.1:1431",
  );
  expect(env.TWIGO_KUBECONFIG).toBe("/kind.yaml");
});

test("TWIGO_LAYOUT is passed on as --layout, and each start has a token of its own", async () => {
  vi.stubEnv("TWIGO_LAYOUT", "dvorak");
  await started();
  const first = spawned();
  expect(first.args).toEqual([
    "run",
    "-q",
    "-p",
    "twigo-devhost",
    "--",
    "--layout",
    "dvorak",
  ]);

  vi.mocked(spawn).mockClear();
  child = new FakeChild();
  vi.mocked(spawn).mockReturnValue(child as never);
  await started();
  expect(spawned().env.TWIGO_DEVHOST_TOKEN).not.toBe(
    first.env.TWIGO_DEVHOST_TOKEN,
  );
});

test("the server waits for the host's line, and the page gets only its address from virtual:twigo-host", async () => {
  const host = plugin();
  expect(host.resolveId("virtual:twigo-host")).toBe("\0virtual:twigo-host");
  expect(host.resolveId("react")).toBeUndefined();
  expect(host.load("\0virtual:twigo-host")).toBeUndefined();

  let ready = false;
  const starting = host.configureServer(serve()).then(() => (ready = true));
  child.say("Compiling twigo-devhost");
  await settled();
  expect(ready).toBe(false);

  child.say(LISTENING);
  await starting;
  const { env } = spawned();
  const served = host.load("\0virtual:twigo-host");
  expect(served).toBe('export default {"url":"ws://127.0.0.1:43210"};');
  expect(served).not.toContain(env.TWIGO_DEVHOST_TOKEN ?? "");
  expect(host.load("react")).toBeUndefined();
});

test("the URL it prints for the page carries the host's token in its fragment, after Vite's own", async () => {
  const server = serve();
  const printed = server.printUrls;
  await started(server);
  logger.info.mockClear();

  server.printUrls();

  const { env } = spawned();
  expect(printed).toHaveBeenCalledTimes(1);
  expect(logger.info).toHaveBeenCalledTimes(1);
  expect(printed.mock.invocationCallOrder[0]).toBeLessThan(
    logger.info.mock.invocationCallOrder[0] ?? 0,
  );
  expect(logger.info).toHaveBeenCalledWith(
    expect.stringContaining(
      `http://localhost:1431/#token=${env.TWIGO_DEVHOST_TOKEN ?? ""}`,
    ),
  );
});

test("a token it is given is the one the host gets and the page's URL carries", async () => {
  const given = "ab".repeat(32);
  vi.stubEnv("TWIGO_DEVHOST_TOKEN", given);
  const server = serve();
  await started(server);
  logger.info.mockClear();
  server.printUrls();

  expect(spawned().env.TWIGO_DEVHOST_TOKEN).toBe(given);
  expect(logger.info).toHaveBeenCalledWith(
    expect.stringContaining(`#token=${given}`),
  );
});

test("the host's other output goes to Vite's logger, held lines first", async () => {
  const host = plugin();
  const ready = host.configureServer(serve());
  child.say("warning: unused", "stderr");
  await settled();
  expect(logger.info).not.toHaveBeenCalled();

  child.say(LISTENING);
  await ready;
  expect(logger.info.mock.calls).toEqual([["warning: unused"]]);

  child.say("GET /spaces", "stderr");
  child.say("reloaded");
  await settled();
  expect(logger.info.mock.calls).toEqual([
    ["warning: unused"],
    ["GET /spaces"],
    ["reloaded"],
  ]);
});

test("a host that ends before its line fails the start with its output", async () => {
  const starting = plugin().configureServer(serve());
  const failed = starting.catch((error: unknown) => error);
  child.say("hint on stderr", "stderr");
  child.say("error[E0432]: unresolved import");
  await settled();
  await child.end(101);

  const error = await failed;
  expect(error).toBeInstanceOf(Error);
  const { message } = error as Error;
  expect(message).toContain("code 101 before it listened");
  expect(message).toContain("hint on stderr");
  expect(message).toContain("error[E0432]: unresolved import");
});

test("a host that cannot be run fails the start with why", async () => {
  const starting = plugin().configureServer(serve());
  const failed = expect(starting).rejects.toThrow("spawn cargo ENOENT");
  child.emit("error", new Error("spawn cargo ENOENT"));
  await failed;
});

test("the host stops with the server, and with the process", async () => {
  const closing = await started();
  closing.server.httpServer.emit("close");
  expect(child.kill).toHaveBeenCalledTimes(1);
  expect(processListeners).toEqual([]);

  child = new FakeChild();
  vi.mocked(spawn).mockReturnValue(child as never);
  await started();
  expect(processListeners).toHaveLength(1);
  processListeners[0]?.();
  expect(child.kill).toHaveBeenCalledTimes(1);
});

test("a host that ends after its line is an error in the log, unless it was stopped", async () => {
  await started();
  await child.end(1);
  expect(logger.error).toHaveBeenCalledWith("twigo-devhost exited with code 1");

  logger.error.mockClear();
  child = new FakeChild();
  vi.mocked(spawn).mockReturnValue(child as never);
  const { server } = await started();
  server.httpServer.emit("close");
  await child.end(null, "SIGTERM");
  expect(logger.error).not.toHaveBeenCalled();
});
