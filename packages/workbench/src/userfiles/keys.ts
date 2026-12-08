import type { UserFile } from "@twigo/protocol";
import type { ContextKeyDescriptor } from "../contextkey/registry";
import type { ContextValue } from "../contextkey/when";
import { USER_FILES, type UserFiles } from "./service";

export const USER_FILE_KEYS: readonly ContextKeyDescriptor[] = [
  {
    key: "userFile.name",
    type: "string",
    description: "The settings file a tab shows: `settings` or `keybindings`.",
    internal: true,
  },
  {
    key: "userFile.dirty",
    type: "boolean",
    description: "The editor of a settings file holds text that is not saved.",
    internal: true,
  },
  {
    key: "userFile.changed",
    type: "boolean",
    description: "The file changed on disk under the editor's unsaved text.",
    internal: true,
  },
  {
    key: "userFile.saving",
    type: "boolean",
    description: "A save of the settings file is on its way.",
    internal: true,
  },
];

/** What a settings file's tab holds on its scope, and its menus answer: which file it is, and how its text stands. */
export function userFileKeys(
  files: Pick<UserFiles, "dirty" | "changed" | "saving">,
  file: UserFile,
): Readonly<Record<string, ContextValue>> {
  return {
    "userFile.name": file,
    "userFile.dirty": files.dirty(file),
    "userFile.changed": files.changed(file),
    "userFile.saving": files.saving(file),
  };
}

/** The file of the tab a command was run from, which its scope names. */
export function fileOf(name: ContextValue | undefined): UserFile | undefined {
  return USER_FILES.find((file) => file === name);
}
