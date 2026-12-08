import {
  FolderOpen,
  GitMerge,
  Keyboard,
  RefreshCw,
  Save,
  Settings,
  Undo2,
} from "lucide-react";
import type { UserFile } from "@twigo/protocol";
import { notify } from "@twigo/ui";
import { pageAddress } from "../editors/address";
import type { Workbench } from "../services";
import {
  DISCARD_USER_FILE,
  KEEP_MINE_USER_FILE,
  OPEN_KEYBINDINGS_JSON,
  OPEN_SETTINGS_JSON,
  RELOAD_USER_FILE,
  REVEAL_USER_FILE,
  SAVE_USER_FILE,
} from "./ids";
import { fileOf, USER_FILE_KEYS, userFileKeys } from "./keys";
import { USER_FILES } from "./service";
import { UserFileEditor } from "./UserFileEditor";

const FILES: Readonly<
  Record<
    UserFile,
    {
      readonly title: string;
      readonly open: string;
      readonly opens: string;
      readonly reveal: string;
      readonly icon: typeof Settings;
    }
  >
> = {
  settings: {
    title: "settings.json",
    open: OPEN_SETTINGS_JSON,
    opens: "Open Settings (JSON)",
    reveal: "Reveal Settings File",
    icon: Settings,
  },
  keybindings: {
    title: "keybindings.json",
    open: OPEN_KEYBINDINGS_JSON,
    opens: "Open Keyboard Shortcuts (JSON)",
    reveal: "Reveal Keyboard Shortcuts File",
    icon: Keyboard,
  },
};

/** The file a command is about: the one its caller names, else the one the active editor shows. */
function target(
  args: unknown,
  active: string | undefined,
): UserFile | undefined {
  if (typeof args === "object" && args !== null && "uri" in args) {
    const { uri } = args;
    if (typeof uri === "string") return fileOf(uri);
  }
  return active === undefined ? undefined : fileOf(active);
}

/** The two settings files as editors (ARCHITECTURE 4.8): where they open, what a tab does with them, and the commands that open and save them. */
export function registerUserFiles(workbench: Workbench): void {
  const { commands, menus, keys, keybindings, editors, spaces, userFiles } =
    workbench;
  keys.registry.register(USER_FILE_KEYS);

  const reveal = async (file: UserFile) => {
    await workbench.backend.invoke("user_file_reveal", file);
  };
  for (const file of USER_FILES) {
    const { title, open, opens, reveal: revealTitle, icon: Icon } = FILES[file];
    editors.register({
      id: file,
      kind: file,
      title: () => title,
      icon: ({ className }) => <Icon className={className} />,
      component: () => <UserFileEditor file={file} />,
      focus: () => {
        userFiles.focus(file);
      },
    });
    commands.register({
      id: open,
      title: opens,
      category: "Preferences",
      icon: Icon,
      run: () => {
        if (spaces.active === undefined) {
          notify.warning(`${opens} needs a space, since it opens as a tab.`, {
            key: open,
            action: {
              label: revealTitle,
              run: () => {
                reveal(file).catch((error: unknown) => {
                  workbench.report(error, revealTitle);
                });
              },
            },
          });
          return;
        }
        editors.open(pageAddress(file));
      },
    });
  }

  const definitions: readonly {
    id: string;
    title: string;
    icon: typeof Save;
    enablement?: string;
    internal?: boolean;
    menu: readonly ["userFile/toolbar" | "userFile/changed", string, string?];
    run: (file: UserFile) => void | Promise<void>;
  }[] = [
    {
      id: SAVE_USER_FILE,
      title: "Save",
      icon: Save,
      enablement: "userFile.dirty",
      menu: ["userFile/toolbar", "navigation", "userFile.dirty"],
      run: (file) => userFiles.save(file),
    },
    {
      id: DISCARD_USER_FILE,
      title: "Discard Changes",
      icon: Undo2,
      enablement: "userFile.dirty",
      menu: ["userFile/toolbar", "navigation", "userFile.dirty"],
      run: (file) => {
        userFiles.reload(file);
      },
    },
    {
      id: RELOAD_USER_FILE,
      title: "Reload",
      icon: RefreshCw,
      enablement: "userFile.changed",
      menu: ["userFile/changed", "navigation"],
      run: (file) => {
        userFiles.reload(file);
      },
    },
    {
      id: KEEP_MINE_USER_FILE,
      title: "Keep mine",
      icon: GitMerge,
      enablement: "userFile.changed",
      menu: ["userFile/changed", "navigation"],
      run: (file) => {
        userFiles.keepMine(file);
      },
    },
    {
      id: REVEAL_USER_FILE,
      title: "Reveal File",
      icon: FolderOpen,
      internal: true,
      menu: ["userFile/toolbar", "navigation"],
      run: reveal,
    },
  ];
  for (const {
    id,
    title,
    icon,
    enablement,
    internal,
    menu,
    run,
  } of definitions) {
    commands.register({
      id,
      title,
      category: "Preferences",
      icon,
      ...(enablement && { enablement }),
      ...(internal && { internal }),
      run: async (args) => {
        const file = target(args, editors.active);
        if (file === undefined) return;
        try {
          await run(file);
        } finally {
          userFiles.focus(file);
        }
      },
    });
    if (enablement) {
      menus.append("commandPalette", { command: id, when: enablement });
    }
    const [name, group, when] = menu;
    menus.append(name, { command: id, group, ...(when && { when }) });
  }

  keybindings.register("core", [
    {
      key: "mod+s",
      command: SAVE_USER_FILE,
      when: "editorFocus",
    },
  ]);

  const follow = () => {
    const active = editors.active;
    const now = userFileKeys(
      userFiles,
      active === undefined ? undefined : fileOf(active),
    );
    for (const [key, value] of Object.entries(now)) keys.set(key, value);
  };
  editors.changes.subscribe(follow);
  userFiles.changes.subscribe(follow);
  follow();
}
