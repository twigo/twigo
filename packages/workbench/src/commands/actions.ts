import type { Action, ActionGroups } from "@twigo/ui";
import type { Lookup } from "../contextkey/when";
import type { Keybindings } from "../keybindings/service";
import { modeLock } from "../spaces/modes";
import type { MenuId, Menus } from "./menus";
import type { Commands } from "./registry";

/**
 * A menu's commands as `ui` actions (ARCHITECTURE 5.1): titles, icons and
 * keys from the registries, disabled where enablement fails with the reason
 * a requirement gives, locked where the context's mode will refuse what
 * they send, pinned where their item is, each run against `lookup`. One
 * model for context menus, dropdowns, inline buttons and the bars.
 */
export function menuActions(
  {
    menus,
    commands,
    keybindings,
  }: {
    menus: Menus;
    commands: Commands;
    keybindings: Keybindings;
  },
  menu: MenuId,
  lookup: Lookup,
  args?: unknown,
): ActionGroups {
  return menus
    .groups(menu, lookup)
    .map((group) =>
      group.flatMap((item) => {
        const action = commandAction(
          { commands, keybindings },
          item.command,
          lookup,
          args,
        );
        return action
          ? [{ ...action, ...(item.pinned && { pinned: true }) }]
          : [];
      }),
    )
    .filter((group) => group.length > 0);
}

/** One command as a `ui` action, run against `lookup`; none where no command has the id. */
export function commandAction(
  { commands, keybindings }: { commands: Commands; keybindings: Keybindings },
  id: string,
  lookup: Lookup,
  args?: unknown,
): Action | undefined {
  const command = commands.get(id);
  if (!command) return undefined;
  const keys = keybindings.keysOf(id);
  const enabled = commands.enabled(id, lookup);
  const lock = enabled && command.sends ? modeLock(lookup) : undefined;
  const reason = enabled ? lock : commands.reason(id, lookup);
  return {
    id,
    label: command.title,
    ...(command.icon && { icon: command.icon }),
    ...(keys && { keys: keys.label, shortcut: keys.shortcut }),
    ...(command.danger && { danger: true }),
    disabled: !enabled,
    ...(reason !== undefined && { reason }),
    ...(lock !== undefined && { locked: true }),
    run: () => {
      void commands.execute(id, lookup, args);
    },
  };
}
