import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { presetKey, registerKube } from "@twigo/kube";
import {
  animationFrames,
  createTauriBackend,
  toIpcError,
} from "@twigo/protocol";
import {
  createWorkbench,
  platformOf,
  WorkbenchView,
  type Workbench,
} from "@twigo/workbench";
import { installNativeMenu } from "../src/nativeMenu";
import { installZoom } from "../src/zoom";
import { BACKGROUND_SUFFIX, foregroundOf } from "./background";
import { contextsOf, driveCase, hiddenFor } from "./case";
import { drive, podsUri, touch } from "./driver";
import { PODS } from "./kinds";
import { fullRun } from "./order";
import { Probe } from "./probe";
import { driveSessions, type Target } from "./sessions";
import "../src/index.css";

/** What `setup` says of the run: its case, else the full run, and whether the full run opens the sessions. */
interface Setup {
  case: string | null;
  sessions: Target | null;
}

const CATALOG_WAIT_MS = 30_000;
/** Twice what `idle` keeps the window hidden for, which the harness samples through. */
const AWAY_MS = 90_000;

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");

document.documentElement.classList.toggle(
  "dark",
  window.matchMedia("(prefers-color-scheme: dark)").matches,
);
document.documentElement.dataset.platform = platformOf(navigator.userAgent);

function write(name: string, value: unknown): Promise<void> {
  return invoke("plugin:twigo-bench|write", { name, value });
}

function lowPowerMode(): Promise<boolean> {
  return invoke("plugin:twigo-bench|low_power_mode");
}

function quit(): Promise<void> {
  return invoke("plugin:twigo-bench|quit");
}

const NOT_VISIBLE =
  "the window is not visible: WebKit renders nothing while the screen is locked";

/** Runs `work` while the window stays visible, since nothing paints otherwise. */
function whileVisible<T>(work: () => Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const check = () => {
      if (document.visibilityState !== "visible")
        reject(new Error(NOT_VISIBLE));
    };
    const start = () => {
      if (document.visibilityState !== "visible") {
        reject(new Error(NOT_VISIBLE));
        return;
      }
      document.addEventListener("visibilitychange", check);
      work()
        .then(resolve, reject)
        .finally(() => {
          document.removeEventListener("visibilitychange", check);
        });
    };
    if (document.visibilityState === "visible") start();
    else setTimeout(start, 5000);
  });
}

/**
 * The contexts TWIGO_KUBECONFIG names, the harness's cluster or a reader's and
 * for `background` a copy of it, and the space of the first.
 */
async function benchSpace(
  workbench: Workbench,
  wanted: number,
): Promise<{ space: string; context: string; openedAt: number }> {
  const deadline = performance.now() + CATALOG_WAIT_MS;
  while (workbench.catalog.list === undefined) {
    if (performance.now() > deadline) throw new Error("no catalog");
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  const names = workbench.catalog.list.map(({ name }) => name);
  const context = names.length === wanted ? foregroundOf(names) : undefined;
  if (!context) {
    throw new Error(
      `the catalog lists ${String(names.length)} contexts and the case needs ${String(wanted)}: its cluster's, and for background a copy of it named …${BACKGROUND_SUFFIX}`,
    );
  }
  const openedAt = performance.now();
  return {
    space: (await workbench.spaces.open(context)).id,
    context,
    openedAt,
  };
}

/** Resolves once the document is `state`, which it must be within `AWAY_MS`. */
function becomes(state: DocumentVisibilityState): Promise<void> {
  return new Promise((resolve, reject) => {
    if (document.visibilityState === state) {
      resolve();
      return;
    }
    const changed = () => {
      if (document.visibilityState !== state) return;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", changed);
      resolve();
    };
    const timer = setTimeout(() => {
      document.removeEventListener("visibilitychange", changed);
      reject(
        new Error(
          `the document did not turn ${state} within ${String(AWAY_MS)} ms`,
        ),
      );
    }, AWAY_MS);
    document.addEventListener("visibilitychange", changed);
  });
}

/**
 * Hides the window as `idle.json` or `idle-sessions.json` says, for 45 s or
 * for `seconds`, and writes what the page says of its visibility. The app
 * then quits, or shows the window again, which the sessions wait for.
 */
async function hide(
  name: string,
  hidden: string,
  quit: boolean,
  seconds?: number,
) {
  const hiding = becomes("hidden").then(() =>
    write(hidden, { visibility: document.visibilityState }),
  );
  await invoke("plugin:twigo-bench|idle", { name, quit, seconds });
  await hiding;
}

/** `failure` stops the harness; `sessions-failure` only leaves the sessions' rows unmeasured. */
function failed(name: "failure" | "sessions-failure") {
  return (error: unknown) =>
    write(name, { message: toIpcError(error).message });
}

async function run(container: HTMLElement) {
  const { case: name, sessions } = await invoke<Setup>(
    "plugin:twigo-bench|setup",
  );
  const probe = new Probe(createTauriBackend());
  const workbench = await createWorkbench(
    probe.backend,
    platformOf(navigator.userAgent),
    animationFrames,
    false,
  );
  registerKube(workbench);
  // The bench measures the flat list of pods, as a person who chose no grouping sees it.
  workbench.state.set(null, presetKey(PODS), {
    columns: {},
    widths: {},
    group: "",
  });
  await installZoom(workbench);
  if (workbench.platform === "mac") installNativeMenu(workbench);
  createRoot(container).render(
    <StrictMode>
      <WorkbenchView workbench={workbench} />
    </StrictMode>,
  );
  const { space, context, openedAt } = await benchSpace(
    workbench,
    contextsOf(name),
  );
  if (name !== null) {
    const results = await whileVisible(() =>
      driveCase(workbench, probe, {
        name,
        space,
        openedAt,
        steady: () => write("steady", {}),
        visible: () => write("visible", {}),
        lowPowerMode,
      }),
    );
    await write("case", results);
    await hide("idle", "hidden", true, hiddenFor(name));
    return;
  }
  await fullRun({
    lowPowerMode,
    measure: () =>
      whileVisible(() =>
        drive(workbench, probe, {
          space,
          steady: () => write("steady", {}),
          visible: () => write("visible", {}),
        }),
      ),
    write,
    idle: () => hide("idle", "hidden", false),
    back: () => becomes("visible"),
    touch: (list) => whileVisible(() => touch(workbench, list)),
    sessions:
      sessions === null
        ? null
        : (rows) =>
            whileVisible(() =>
              driveSessions(workbench, probe, {
                space,
                context,
                list: podsUri(space),
                rows,
                target: sessions,
                write,
              }),
            ),
    sessionsFailed: failed("sessions-failure"),
    idleSessions: () => hide("idle-sessions", "hidden-sessions", true),
    quit,
  });
}

await run(root).catch(async (error: unknown) => {
  await failed("failure")(error);
  await hide("idle-sessions", "hidden-sessions", true);
});
