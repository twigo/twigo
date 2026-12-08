import type { UserFile } from "@twigo/protocol";
import type { ContextKeyDescriptor } from "../contextkey/registry";
import type { ContextValue } from "../contextkey/when";
import { parseAddress } from "../editors/address";
import { USER_FILES, type UserFiles } from "./service";

export const USER_FILE_KEYS: readonly ContextKeyDescriptor[] = [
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
];

export function fileOf(uri: string): UserFile | undefined {
  const kind = parseAddress(uri)?.kind;
  return USER_FILES.find((file) => file === kind);
}

export function userFileKeys(
  files: Pick<UserFiles, "dirty" | "changed">,
  file: UserFile | undefined,
): Readonly<Record<string, ContextValue | undefined>> {
  return {
    "userFile.dirty": file === undefined ? undefined : files.dirty(file),
    "userFile.changed": file === undefined ? undefined : files.changed(file),
  };
}
