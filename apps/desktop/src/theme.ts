import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ColorTheme } from "@twigo/protocol";
import type { Workbench } from "@twigo/workbench";

/**
 * Starts the page in the theme the window was built with, and returns what
 * hands it `workbench.colorTheme` of the settings once the workbench exists:
 * the page follows the system while the setting says `system`. In the app the
 * window's own theme follows the setting too, so the title bar, the menus and
 * the scrollbars match the page; a browser has no window to tell.
 */
export function startTheme(): (workbench: Workbench) => void {
  const system = window.matchMedia("(prefers-color-scheme: dark)");
  let choice: ColorTheme = "system";
  const apply = () => {
    document.documentElement.classList.toggle(
      "dark",
      choice === "system" ? system.matches : choice === "dark",
    );
  };
  system.addEventListener("change", apply);
  apply();

  return (workbench) => {
    let sent: ColorTheme | undefined;
    let last = Promise.resolve();
    const follow = () => {
      const theme = workbench.settings.values["workbench.colorTheme"];
      if (theme === sent) return;
      sent = theme;
      choice = theme;
      apply();
      if (!isTauri()) return;
      last = last
        .then(() =>
          getCurrentWindow().setTheme(theme === "system" ? null : theme),
        )
        .catch((error: unknown) => {
          workbench.report(error);
        });
    };
    workbench.settings.changes.subscribe(follow);
    follow();
  };
}
