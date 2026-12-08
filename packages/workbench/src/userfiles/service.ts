import type { Backend, FileVersion, UserFile } from "@twigo/protocol";
import type { editor } from "monaco-editor/editor";
import { Changes } from "../changes";
import { Watch } from "../watch";
import { KEYBINDINGS_SCHEMA } from "./schemas";

export const USER_FILES: readonly UserFile[] = ["settings", "keybindings"];

/** What a file holds on disk: no text and no version while it does not exist. */
interface Disk {
  readonly text: string | null;
  readonly version: FileVersion | null;
}

/** The person's unsaved text, with the version of the file it was edited from. */
interface Copy {
  readonly text: string;
  readonly base: FileVersion | null;
}

/**
 * What Monaco keeps of an editor while it is not shown: its model, whose undo
 * stack lives there, and the cursor and scroll of its view.
 */
export interface EditorBuffer {
  readonly model: editor.ITextModel;
  view: editor.ICodeEditorViewState | null;
  focus?: () => void;
}

interface Held {
  disk: Disk | undefined;
  copy: Copy | undefined;
  buffer: EditorBuffer | undefined;
  following: boolean;
  focusing: boolean;
  schema: Promise<object> | undefined;
}

/**
 * The text of `settings.json` and `keybindings.json` as the app's editors
 * hold it (ARCHITECTURE 4.8): the file as it is on disk, which the core sends
 * as it follows it, and the person's unsaved text over it, if there is any.
 * A copy lives in memory, so closing the editor keeps it and a quit drops it.
 * A text that is the file again ends the copy, and so does a save.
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
        buffer: undefined,
        following: false,
        focusing: false,
        schema: undefined,
      },
    ]),
  );
  readonly #saving = new Set<UserFile>();

  constructor(
    private readonly backend: Backend,
    private readonly editors: {
      setDirty(uri: string, dirty: boolean): void;
    },
    private readonly addressOf: (file: UserFile) => string,
  ) {}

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

  /** The editor's text changed: a text that is the file again is no copy. */
  edit(file: UserFile, text: string): void {
    const held = this.#of(file);
    const { disk } = held;
    if (!disk || text === this.text(file)) return;
    held.copy =
      text === (disk.text ?? "")
        ? undefined
        : { text, base: held.copy ? held.copy.base : disk.version };
    this.#changed(file);
  }

  /**
   * Sends the text with the version it was made of. What was written is the
   * file unless the watch has brought a version since; what was typed
   * meanwhile is made of the version written, so a newer one is a change
   * under it.
   */
  async save(file: UserFile): Promise<void> {
    const held = this.#of(file);
    const { copy } = held;
    if (!copy || this.#saving.has(file)) return;
    this.#saving.add(file);
    this.changes.emit();
    try {
      const { version } = await this.backend.invoke("user_file_save", {
        file,
        text: copy.text,
        base: copy.base,
      });
      const shown = this.text(file);
      if (held.disk?.version === copy.base) {
        held.disk = { text: copy.text, version };
      }
      held.copy =
        shown === copy.text || shown === (held.disk?.text ?? "")
          ? undefined
          : { text: shown, base: version };
    } finally {
      this.#saving.delete(file);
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

  /** The JSON Schema the file is edited against: the core's for the settings, the rules' shape for the keybindings. */
  schema(file: UserFile): Promise<object> {
    const held = this.#of(file);
    held.schema ??=
      file === "settings"
        ? this.backend.invoke("settings_schema", null).then(
            (text) => JSON.parse(text) as object,
            (error: unknown) => {
              held.schema = undefined;
              throw error;
            },
          )
        : Promise.resolve(KEYBINDINGS_SCHEMA);
    return held.schema;
  }

  /** The editor's buffer, `make`d the first time it is shown. */
  buffer(file: UserFile, make: () => EditorBuffer): EditorBuffer {
    const held = this.#of(file);
    held.buffer ??= make();
    return held.buffer;
  }

  /** Gives the editor the keyboard focus: now if it has a view, else when it has. */
  focus(file: UserFile): void {
    const held = this.#of(file);
    if (held.buffer?.focus) held.buffer.focus();
    else held.focusing = true;
  }

  /** Whether the editor was asked for focus while it had no view, which its new view takes. */
  takeFocus(file: UserFile): boolean {
    const held = this.#of(file);
    const asked = held.focusing;
    held.focusing = false;
    return asked;
  }

  #take(file: UserFile, disk: Disk): void {
    const held = this.#of(file);
    held.disk = disk;
    if (held.copy?.text === (disk.text ?? "")) held.copy = undefined;
    this.#changed(file);
  }

  #changed(file: UserFile): void {
    this.editors.setDirty(this.addressOf(file), this.dirty(file));
    this.changes.emit();
  }
}
