import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Workbench } from "@twigo/workbench";

/**
 * Brings the window forward each time an agent opens something in it. A
 * minimized window is restored first, since the platform's focus leaves one
 * alone (tao 0.37.2, `set_focus` on macOS).
 */
export function installAgentFocus(workbench: Workbench): void {
  workbench.agents.opened.subscribe(() => {
    const window = getCurrentWindow();
    window
      .unminimize()
      .then(() => window.setFocus())
      .catch((error: unknown) => {
        workbench.report(error);
      });
  });
}
