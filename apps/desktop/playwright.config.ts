import { homedir } from "node:os";
import { join } from "node:path";
import { defineConfig, type ReporterDescription } from "@playwright/test";
import { HOME, makeHome, TMP, TOKEN, TRACES } from "./smoke/host.ts";

const kubeconfig = process.env.TWIGO_KUBECONFIG;
if (!kubeconfig)
  throw new Error(
    "TWIGO_KUBECONFIG is not set: point it at the kubeconfig of a kind cluster with smoke/fixtures.yaml applied.",
  );
makeHome();

const reporters: ReporterDescription[] = process.env.CI
  ? [["github"], ["list"]]
  : [["list"]];

export default defineConfig({
  testDir: "smoke",
  testMatch: "*.smoke.ts",
  globalTeardown: "./smoke/teardown.ts",
  workers: 1,
  forbidOnly: !!process.env.CI,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: [...reporters, ["./smoke/finish.ts"]],
  outputDir: TRACES,
  use: {
    baseURL: "http://127.0.0.1:1431",
    // The full Chromium in headless mode, which asks for /favicon.ico as Chrome
    // does and the headless shell does not.
    channel: "chromium",
    // Without WebGL xterm draws its rows into the DOM, where the shell's
    // output can be read.
    launchOptions: { args: ["--disable-webgl"] },
    viewport: { width: 1440, height: 900 },
    // Dialogs fade in, and axe reads their colours half way through.
    reducedMotion: "reduce",
    trace: "retain-on-failure",
  },
  webServer: {
    command: "pnpm browser",
    url: "http://127.0.0.1:1431/",
    // Vite waits for the host to listen before it serves, and the first run
    // builds the host.
    timeout: 300_000,
    stdout: "pipe",
    // pnpm 12 runs the server in a process group of its own: it passes this
    // signal on, and its watchdog SIGKILLs that group if pnpm itself is killed.
    // On SIGTERM the host removes its directory, which a SIGKILL leaves.
    gracefulShutdown: { signal: "SIGTERM", timeout: 10_000 },
    env: {
      TWIGO_KUBECONFIG: kubeconfig,
      TWIGO_DEVHOST_TOKEN: TOKEN,
      HOME,
      TMPDIR: TMP,
      CARGO_HOME: process.env.CARGO_HOME ?? join(homedir(), ".cargo"),
      RUSTUP_HOME: process.env.RUSTUP_HOME ?? join(homedir(), ".rustup"),
    },
  },
});
