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

const hosted =
  import.meta.env.DEV && import.meta.env.MODE === "browser" && !isTauri();

async function hostedBackend(
  onClose: () => void,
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
const show = (view: ReactNode) => {
  (app ??= createRoot(root, diagnostics?.root)).render(
    <StrictMode>{view}</StrictMode>,
  );
};

const backend = hosted
  ? await hostedBackend(() => {
      show(
        <StartupFailure
          error={
            new IpcError(
              "window.gone",
              `The development host closed. Start the page again with ${HOW_TO_START}, then reload it.`,
            )
          }
        />,
      );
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
