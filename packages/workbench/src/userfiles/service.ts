import * as v from "valibot";
import {
  toIpcError,
  type Backend,
  type FileVersion,
  type UserFile,
  type UserFileSaved,
} from "@twigo/protocol";
import { Changes } from "../changes";
import { Backups } from "../state/backups";
import { appKeys } from "../state/keys";
import type { StateStore } from "../state/store";
import { Watch } from "../watch";

export const USER_FILES: readonly UserFile[] = ["settings", "keybindings"];

/** What a file holds on disk: no text and no version while it does not exist. */
interface Disk {
  readonly text: string | null;
  readonly version: FileVersion | null;
}

const COPY = v.object({ base: v.nullable(v.string()), text: v.string() });

/** The person's unsaved text, with the version of the file it was edited from. */
type Copy = v.InferOutput<typeof COPY>;

/** The backup of a file's copy in the app's state, by the address of its editor. */
const EDITS = appKeys<Copy | undefined>("edits/", {
  version: 1,
  schema: COPY,
  fallback: undefined,
});

interface Held {
  disk: Disk | undefined;
  copy: Copy | undefined;
  following: boolean;
}

/**
 * A save on its way: the text it sent, its end, the one save more asked for
 * meanwhile, and whether the watch has brought a text since it was sent,
 * which a version cannot tell, since bytes put back bring their version back
 * and the same text can come at other bytes.
 */
interface Saving {
  readonly text: string;
  readonly done: Promise<void>;
  next?: Promise<void>;
  brought: boolean;
}

/**
 * The text of `settings.json` and `keybindings.json` as the app's editors
 * hold it (ARCHITECTURE 4.8): the file as it is on disk, which the core sends
 * as it follows it, and the person's unsaved text over it, if there is any.
 * A copy lives in memory and, as a YAML editor's does, in a backup in the
 * app's state, so closing the editor keeps it and so does a quit. A text that
 * is the file again ends the copy, but never while a save is on its way: the
 * save's end ends it then, unless the core refused the save as
 * `user-file.changed` though it was made of the file the webview has and the
 * watch has brought nothing since it was sent: the file on disk is then
 * another, whose text the copy meets as any change when the watch brings it.
 *
 * A file that changes while the person has no copy is taken at once. One that
 * changes under a copy is `changed`: the editor says so and offers Reload and
 * Keep mine, and a save in that state is refused by the core (`user-file.changed`).
 */
export class UserFiles {
  readonly changes = new Changes();
  readonly #held = new Map<UserFile, Held>(
    USER_FILES.map((file) => [
      file,
      {
        disk: undefined,
        copy: undefined,
        following: false,
      },
    ]),
  );
  readonly #saving = new Map<UserFile, Saving>();
  readonly #backups: Backups<Copy, "app">;

  constructor(
    private readonly backend: Backend,
    state: StateStore,
    private readonly editors: {
      setDirty(uri: string, dirty: boolean): void;
    },
    private readonly addressOf: (file: UserFile) => string,
  ) {
    this.#backups = new Backups(state, EDITS);
    for (const [address, copy] of this.#backups.stored(null)) {
      const file = USER_FILES.find((each) => addressOf(each) === address);
      if (file === undefined) continue;
      this.#of(file).copy = copy;
      editors.setDirty(address, true);
    }
  }

  #of(file: UserFile): Held {
    const held = this.#held.get(file);
    if (!held) throw new Error(`no user file ${file}`);
    return held;
  }

  /** Follows the file, once: its text is here when the first reading has come. */
  follow(file: UserFile): Promise<void> {
    const held = this.#of(file);
    if (held.following) return Promise.resolve();
    held.following = true;
    const watch = new Watch<
      null,
      { text: string | null; version: FileVersion | null }
    >(
      (on) => this.backend.subscribe("user_file_watch", file, on),
      (disk) => {
        this.#take(file, disk);
      },
    );
    return watch.start().then(
      ({ early }) => {
        const latest = early[early.length - 1];
        if (latest) this.#take(file, latest);
      },
      (error: unknown) => {
        held.following = false;
        throw error;
      },
    );
  }

  loaded(file: UserFile): boolean {
    return this.#of(file).disk !== undefined;
  }

  /** The text the editor shows: the person's, else the file's, which is empty while it does not exist. */
  text(file: UserFile): string {
    const { copy, disk } = this.#of(file);
    return copy?.text ?? disk?.text ?? "";
  }

  /** The version of the file the text is, which none but the file's own text is; undefined for a text the person changed. */
  versionOfText(file: UserFile): FileVersion | null | undefined {
    const { copy, disk } = this.#of(file);
    return copy === undefined ? disk?.version : undefined;
  }

  dirty(file: UserFile): boolean {
    return this.#of(file).copy !== undefined;
  }

  /** The file changed on disk after the person's text was made of it. */
  changed(file: UserFile): boolean {
    const { copy, disk } = this.#of(file);
    return (
      copy !== undefined && disk !== undefined && disk.version !== copy.base
    );
  }

  saving(file: UserFile): boolean {
    return this.#saving.has(file);
  }

  /** The editor's text changed: a text that is the file again is no copy, unless a save is on its way. */
  edit(file: UserFile, text: string): void {
    const held = this.#of(file);
    const { disk } = held;
    if (!disk || text === this.text(file)) return;
    held.copy =
      text === (disk.text ?? "") && !this.#saving.has(file)
        ? undefined
        : { text, base: held.copy ? held.copy.base : disk.version };
    this.#changed(file);
  }

  /**
   * Sends the text with the version it was made of. Until the save ends
   * the text stays the person's copy, whatever the watch brings and whatever is
   * typed, as VS Code never takes the disk's text while it saves. What was
   * written is the file unless the watch has brought a text since it was
   * sent, the save's own write included, which the core sends before it
   * answers, so a text written from outside meanwhile stays the file's; what
   * was typed meanwhile is made of the version written, so a text the watch
   * brings after it is a change under it. A version the watch brings with the
   * text sent, the save's own write or that text at other bytes, is the one
   * the copy is made of from then on. A save asked for while
   * one is on its way joins it when its text is the one sent, though typed
   * away and back, where VS Code joins only one with no edit since; one
   * with newer text runs once that one ends, with the text of then, as
   * VS Code queues it, and those asked for meanwhile join it.
   */
  save(file: UserFile): Promise<void> {
    const saving = this.#saving.get(file);
    if (saving) {
      if (this.#of(file).copy?.text === saving.text) return saving.done;
      const again = () => this.save(file);
      saving.next ??= saving.done.then(again, again);
      return saving.next;
    }
    const { copy } = this.#of(file);
    if (!copy) return Promise.resolve();
    const { text, base } = copy;
    const done = this.#written(
      file,
      copy,
      this.backend.invoke("user_file_save", { file, text, base }),
    );
    this.#saving.set(file, { text, done, brought: false });
    this.changes.emit();
    return done;
  }

  async #written(
    file: UserFile,
    copy: Copy,
    answer: Promise<UserFileSaved>,
  ): Promise<void> {
    const held = this.#of(file);
    let current = true;
    try {
      const { version } = await answer;
      const shown = this.text(file);
      if (!this.#saving.get(file)?.brought) {
        held.disk = { text: copy.text, version };
      }
      held.copy =
        shown === copy.text ? undefined : { text: shown, base: version };
    } catch (error) {
      current =
        toIpcError(error).code !== "user-file.changed" ||
        this.#saving.get(file)?.brought === true ||
        held.disk?.version !== copy.base;
      throw error;
    } finally {
      this.#saving.delete(file);
      if (current && held.copy?.text === (held.disk?.text ?? ""))
        held.copy = undefined;
      this.#changed(file);
    }
  }

  /** Takes the file's text over the person's. */
  reload(file: UserFile): void {
    const held = this.#of(file);
    if (held.copy === undefined) return;
    held.copy = undefined;
    this.#changed(file);
  }

  /** Keeps the person's text over a change of the file: its next save is made of the file as it is now. */
  keepMine(file: UserFile): void {
    const held = this.#of(file);
    const { copy, disk } = held;
    if (!copy || !disk) return;
    held.copy = { text: copy.text, base: disk.version };
    this.#changed(file);
  }

  #take(file: UserFile, disk: Disk): void {
    const held = this.#of(file);
    const { copy } = held;
    const saving = this.#saving.get(file);
    const sent = saving?.text;
    if (saving) saving.brought = true;
    held.disk = disk;
    if (sent === undefined && copy?.text === (disk.text ?? ""))
      held.copy = undefined;
    else if (copy && disk.text === sent)
      held.copy = { text: copy.text, base: disk.version };
    this.#changed(file);
  }

  #changed(file: UserFile): void {
    const address = this.addressOf(file);
    this.editors.setDirty(address, this.dirty(file));
    this.#backups.changed(null, address, () => this.#of(file).copy);
    this.changes.emit();
  }
}
