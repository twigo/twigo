import type { Workbench } from "../services";
import type { MenuId } from "./menus";

export interface NativeMenuItem {
  readonly command: string;
  readonly title: string;
  /** Tauri's accelerator string, such as `Cmd+Shift+P`. */
  readonly accelerator: string | undefined;
}

export interface NativeMenu {
  readonly title: string;
  readonly groups: readonly (readonly NativeMenuItem[])[];
}

const MENUBAR: readonly { readonly id: MenuId; readonly title: string }[] = [
  { id: "menubar/file", title: "File" },
  { id: "menubar/edit", title: "Edit" },
  { id: "menubar/view", title: "View" },
  { id: "menubar/go", title: "Go" },
  { id: "menubar/window", title: "Window" },
  { id: "menubar/help", title: "Help" },
];

/**
 * The menu bar from the menu registry (ARCHITECTURE 5.1). The OS takes an
 * accelerator before the webview sees the key, so only a single-chord
 * binding without a `when` gets one; the others stay in the menu and on
 * their keys.
 */
export function nativeMenus(workbench: Workbench): NativeMenu[] {
  const { menus, commands, keybindings } = workbench;
  return MENUBAR.map(({ id, title }) => ({
    title,
    groups: menus
      .groups(id)
      .map((group) =>
        group.flatMap((item) => {
          const command = commands.get(item.command);
          if (!command) return [];
          const binding = keybindings.primary(item.command);
          const [only, ...more] = binding?.chords ?? [];
          return [
            {
              command: item.command,
              title: command.title,
              accelerator:
                only && more.length === 0 && binding?.when === undefined
                  ? keybindings.accelerator(only)
                  : undefined,
            },
          ];
        }),
      )
      .filter((group) => group.length > 0),
  }));
}
