import { lazy, Suspense, useEffect, useState } from "react";
import { TriangleAlert } from "lucide-react";
import type { UserFile } from "@twigo/protocol";
import { ActionBar, Banner, Skeleton } from "@twigo/ui";
import type { MenuId } from "../commands/menus";
import { useChanges, useWorkbench } from "../react";
import { userFileKeys } from "./keys";

const JsonEditor = lazy(() => import("./JsonEditor"));

const NOTES: Readonly<Record<UserFile, string>> = {
  settings: "Twigo reads the settings as soon as the file is saved.",
  keybindings: "Twigo reads the rules as soon as the file is saved.",
};

/**
 * A settings file as text, with what surrounds it (ARCHITECTURE 4.8): its
 * toolbar and the bar that says the file changed on disk under the text the
 * person made of it. The text itself is Monaco's, loaded on its first use.
 * Its keys hold on its own scope, so the file's commands act only from it.
 */
export function UserFileEditor({ file }: { file: UserFile }) {
  const workbench = useWorkbench();
  const { userFiles, menus, commands, keybindings, userKeybindings } =
    workbench;
  useChanges(userFiles.changes);
  useChanges(menus.changes);
  useChanges(commands.changes);
  useChanges(keybindings.changes);
  useChanges(userKeybindings.changes);
  useEffect(() => {
    userFiles.follow(file).catch((error: unknown) => {
      workbench.report(error);
    });
  }, [userFiles, workbench, file]);

  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const dirty = userFiles.dirty(file);
  const changed = userFiles.changed(file);
  const saving = userFiles.saving(file);
  useEffect(() => {
    if (!root) return;
    const scope = workbench.keys.scope(root);
    for (const [key, value] of Object.entries(
      userFileKeys(
        { dirty: () => dirty, changed: () => changed, saving: () => saving },
        file,
      ),
    ))
      scope.set(key, value);
    return () => {
      scope.dispose();
    };
  }, [root, workbench, file, dirty, changed, saving]);
  const lookup = workbench.keys.overlay(
    workbench.keys.lookup(null),
    userFileKeys(userFiles, file),
  );
  const actions = (menu: MenuId) => workbench.actions(menu, lookup);
  const version = userFiles.versionOfText(file);
  const problems =
    file === "keybindings" && version !== undefined
      ? userKeybindings.located(version)
      : [];
  if (!userFiles.loaded(file)) {
    return <Skeleton className="m-3 h-4 w-1/2" />;
  }
  const toolbar = actions("userFile/toolbar");
  return (
    <div
      ref={setRoot}
      tabIndex={-1}
      className="flex h-full min-h-0 flex-col outline-none"
    >
      <div className="flex min-h-8 flex-none items-center gap-2 border-b border-border-subtle pr-2 pl-3 text-xs">
        <span className="min-w-0 flex-1 truncate text-support">
          {NOTES[file]}
        </span>
        {toolbar.length > 0 && <ActionBar inline actions={toolbar} />}
      </div>
      {changed && (
        <Banner
          tone="warn"
          icon={TriangleAlert}
          title="Changed on disk"
          action={<ActionBar inline actions={actions("userFile/changed")} />}
        >
          The file changed after you opened it.
        </Banner>
      )}
      <div className="min-h-0 flex-1">
        <Suspense fallback={<Skeleton className="m-3 h-4 w-1/2" />}>
          <JsonEditor
            file={file}
            text={userFiles.text(file)}
            problems={problems}
          />
        </Suspense>
      </div>
    </div>
  );
}
