import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import type { Workbench } from "@twigo/workbench";

/**
 * Tells the person each time an agent has opened something in the window,
 * and takes neither the window nor the keys: the dock icon bounces once, the
 * taskbar button flashes, the window manager hears an urgency hint, and none
 * of it happens while the window is the one in use. tao 0.37.2 brings a
 * window forward only by making it key, with `set_visible` and `set_focus`
 * ([macOS](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/macos/window.rs#L643-L660)),
 * which would hand what the person is typing to the editor that opened.
 */
export function installAgentAttention(workbench: Workbench): void {
  workbench.agents.opened.subscribe(() => {
    getCurrentWindow()
      .requestUserAttention(UserAttentionType.Informational)
      .catch((error: unknown) => {
        workbench.report(error);
      });
  });
}
