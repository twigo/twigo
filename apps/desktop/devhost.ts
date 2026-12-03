import { spawn, type ChildProcessByStdio } from "node:child_process";
import { randomBytes } from "node:crypto";
import type { Readable, Writable } from "node:stream";
import { createInterface } from "node:readline";
import type { Logger, Plugin } from "vite";

const VIRTUAL = "virtual:twigo-host";
const RESOLVED = `\0${VIRTUAL}`;
const LISTENING = /^twigo-devhost listening on (ws:\/\/127\.0\.0\.1:\d+)$/;

/** The page's one address, an IP literal: `localhost` reaches `::1` or `127.0.0.1`, and another account may hold the other. */
const HOST = "127.0.0.1";

/** As the app's CSP (`tauri.conf.json`): no site frames the page, whose origin the host accepts. */
const FRAME_ANCESTORS = "frame-ancestors 'none'";

type Child = ChildProcessByStdio<Writable, Readable, Readable>;
type Reporter = Pick<Logger, "info" | "error">;

/**
 * Resolves with the address the host prints once it listens, and passes the
 * rest of its output to `logger`. Until then its output is held, to go with
 * the error of a host that ends first, and goes to `logger` once it listens.
 */
function listening(child: Child, logger: Reporter): Promise<string> {
  return new Promise((resolve, reject) => {
    const before: string[] = [];
    let url: string | undefined;
    const read = (line: string) => {
      if (url !== undefined) {
        logger.info(line);
        return;
      }
      url = LISTENING.exec(line)?.[1];
      if (url === undefined) {
        before.push(line);
        return;
      }
      for (const earlier of before) logger.info(earlier);
      resolve(url);
    };
    for (const output of [child.stdout, child.stderr])
      createInterface({ input: output }).on("line", read);
    child.once("error", reject);
    child.once("close", (code, signal) => {
      const how =
        code === null ? `signal ${String(signal)}` : `code ${String(code)}`;
      if (url === undefined)
        reject(
          new Error(
            `twigo-devhost exited with ${how} before it listened:\n${before.join("\n")}`,
          ),
        );
      else if (!child.killed) logger.error(`twigo-devhost exited with ${how}`);
    });
  });
}

/**
 * Starts the development host for `vite --mode browser`, so that the page
 * runs on the real core: a child that holds the core behind a WebSocket on
 * loopback, of which `virtual:twigo-host` carries the address. The page is
 * served on `http://127.0.0.1:<port>` alone, the one origin the host accepts.
 * The token the page connects with is in the fragment of the URL the server
 * prints, which a browser never sends, so nothing Vite serves holds it: it is
 * the run's `TWIGO_DEVHOST_TOKEN` when that is set, else one made here. The
 * child lives as long as the server does: Vite stops it, and it ends by itself
 * when its stdin, a pipe this process holds, closes, as it does when Vite is
 * killed.
 */
export function twigoHost({
  repository,
  port,
}: {
  /** The repository's root, where `cargo` runs. */
  repository: string;
  /** The port the page is served on, on 127.0.0.1. */
  port: number;
}) {
  let host: { url: string } | undefined;
  return {
    name: "twigo-host",
    apply: (_config, { command, mode }) =>
      command === "serve" && mode === "browser",
    config: () => ({ server: { host: HOST } }),
    async configureServer(server: {
      config: { logger: Reporter };
      httpServer: {
        once(event: "close", listener: () => void): unknown;
      } | null;
      middlewares: {
        use(
          handler: (
            request: unknown,
            response: { setHeader(name: string, value: string): unknown },
            next: () => void,
          ) => void,
        ): unknown;
      };
      printUrls: () => void;
    }) {
      const {
        config: { logger },
        httpServer,
      } = server;
      server.middlewares.use((_request, response, next) => {
        response.setHeader("Content-Security-Policy", FRAME_ANCESTORS);
        next();
      });
      if (!process.env.TWIGO_KUBECONFIG)
        throw new Error(
          "TWIGO_KUBECONFIG is not set: point it at the kubeconfig of a kind or kwok cluster, " +
            "as in TWIGO_KUBECONFIG=<kubeconfig> pnpm --filter @twigo/desktop browser.",
        );
      const token =
        process.env.TWIGO_DEVHOST_TOKEN ?? randomBytes(32).toString("hex");
      const layout = process.env.TWIGO_LAYOUT;
      const features = process.env.TWIGO_DEVHOST_FEATURES;
      const child = spawn(
        "cargo",
        [
          ...["run", "-q", "-p", "twigo-devhost"],
          ...(features ? ["--features", features] : []),
          "--",
          ...(layout ? ["--layout", layout] : []),
        ],
        {
          cwd: repository,
          env: {
            ...process.env,
            TWIGO_DEVHOST_TOKEN: token,
            TWIGO_DEVHOST_ORIGINS: `http://${HOST}:${String(port)}`,
          },
          stdio: ["pipe", "pipe", "pipe"],
        },
      );
      const stop = () => child.kill();
      process.once("exit", stop);
      httpServer?.once("close", () => {
        process.off("exit", stop);
        stop();
      });
      host = { url: await listening(child, logger) };
      const printed = server.printUrls;
      server.printUrls = () => {
        printed();
        logger.info(
          `  ➜  Twigo:   http://${HOST}:${String(port)}/#token=${token}`,
        );
      };
    },
    resolveId(id: string) {
      return id === VIRTUAL ? RESOLVED : undefined;
    },
    load(id: string) {
      return id === RESOLVED && host
        ? `export default ${JSON.stringify(host)};`
        : undefined;
    },
  } satisfies Plugin;
}
