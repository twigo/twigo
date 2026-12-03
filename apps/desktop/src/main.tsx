import { StrictMode, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { isTauri } from "@tauri-apps/api/core";
import { registerKube } from "@twigo/kube";
import {
  animationFrames,
  createTauriBackend,
  IpcError,
  toIpcError,
  type Backend,
} from "@twigo/protocol";
import type { SocketClose } from "@twigo/protocol/socket";
import { createWorkbench, platformOf, WorkbenchView } from "@twigo/workbench";
import { StartupFailure } from "./App";
import { logWebviewErrors } from "./diagnostics";
import { installNativeMenu } from "./nativeMenu";
import { installZoom } from "./zoom";
import "./index.css";

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");

const dark = window.matchMedia("(prefers-color-scheme: dark)");
const applyTheme = () =>
  document.documentElement.classList.toggle("dark", dark.matches);
applyTheme();
dark.addEventListener("change", applyTheme);
document.documentElement.dataset.platform = platformOf(navigator.userAgent);

const HOW_TO_START =
  "TWIGO_KUBECONFIG=<a kind kubeconfig> pnpm --filter @twigo/desktop browser";

/** The code the host closes a page with on purpose (WebSocket "policy violation"): a page that fell behind, a message it refuses. */
const HOST_REFUSED = 1008;

const hosted =
  import.meta.env.DEV && import.meta.env.MODE === "browser" && !isTauri();

function hostClosed({ code, reason, opened }: SocketClose) {
  if (!opened)
    return `The development host refused this page, or is not running: a link copied before the command restarted carries a token that the new run does not accept. Open the URL the command prints, or start it with ${HOW_TO_START}.`;
  const why = reason === "" ? "" : `: ${reason}`;
  return code === HOST_REFUSED
    ? `The development host closed this page${why}. Reload the page.`
    : `The development host closed${why}. Start it again with ${HOW_TO_START} and open the URL it prints.`;
}

async function hostedBackend(
  onClose: (closed: SocketClose) => void,
): Promise<Backend | undefined> {
  const { developmentBackend } = await import("./developmentHost");
  return developmentBackend(onClose);
}

async function start(backend: Backend) {
  if (!hosted && !isTauri())
    throw new Error(
      `Twigo runs in its own window and cannot start in a browser. To develop in one, run ${HOW_TO_START}.`,
    );
  const workbench = await createWorkbench(
    backend,
    platformOf(navigator.userAgent),
    animationFrames,
  );
  registerKube(workbench);
  await installZoom(workbench);
  if (isTauri() && workbench.platform === "mac") installNativeMenu(workbench);
  return <WorkbenchView workbench={workbench} />;
}

let app: Root | undefined;
let diagnostics: ReturnType<typeof logWebviewErrors> | undefined;
let hostGone = false;
const show = (view: ReactNode) => {
  if (hostGone) return;
  (app ??= createRoot(root, diagnostics?.root)).render(
    <StrictMode>{view}</StrictMode>,
  );
};

const backend = hosted
  ? await hostedBackend((closed) => {
      show(
        <StartupFailure
          error={new IpcError("window.gone", hostClosed(closed))}
        />,
      );
      hostGone = true;
    })
  : createTauriBackend();
if (backend) {
  diagnostics = logWebviewErrors(backend);
  const { caught } = diagnostics;
  show(
    await start(backend).catch((error: unknown) => {
      caught("start", error);
      return <StartupFailure error={toIpcError(error)} />;
    }),
  );
} else {
  show(
    <StartupFailure
      error={
        new IpcError(
          "internal.ipc",
          `This page was opened without the development host's token, which the URL carries after its #. Run ${HOW_TO_START} and open the URL it prints.`,
        )
      }
    />,
  );
}
