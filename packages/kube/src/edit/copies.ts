import * as v from "valibot";
import type { editor } from "monaco-editor/editor";
import type { OpenedEdit } from "@twigo/protocol";
import { Changes, spaceKeys, type StateStore } from "@twigo/workbench";
import {
  comparable,
  parseManifest,
  resourceVersionOf,
  yamlOfJson,
} from "./object";
import { applyEdit, type TextEdit } from "./namespace";
import {
  manifestUri,
  parseDraftUri,
  parseManifestUri,
  parseObjectUri,
} from "../uri";

/**
 * An edit that nothing has applied yet (ARCHITECTURE 4.3, "Working copies"):
 * the object as it was opened and the text the person made of it.
 */
export interface WorkingCopy {
  /** The space the editor belongs to: whose cluster an object's edit is of, and where a new manifest was written. */
  readonly space: string;
  readonly base: string | undefined;
  readonly lock: string | undefined;
  /**
   * The object as it stood at `lock`, when "Keep mine" locked to a newer
   * version than `base`. The edit stays measured against `base`, since
   * measuring against the newer object would revert the other writer's
   * change; this says what changed on the server since.
   */
  readonly locked: string | undefined;
  /** For a new manifest, the space its apply goes to; none until the person says. */
  readonly target: string | undefined;
  readonly text: string;
}

/**
 * What Monaco keeps of an editor while the editor is not shown: its model,
 * whose undo stack lives there, and the cursor and scroll of its view.
 */
export interface EditorBuffer {
  readonly model: editor.ITextModel;
  view: editor.ICodeEditorViewState | null;
  focus?: () => void;
}

export interface Opened {
  readonly space: string;
  readonly base: string;
  readonly lock: string;
}

const COPY = v.object({
  base: v.optional(v.string()),
  lock: v.optional(v.string()),
  locked: v.optional(v.string()),
  target: v.optional(v.string()),
  text: v.string(),
});

const EDITS = spaceKeys<v.InferOutput<typeof COPY> | undefined>("edits/", {
  version: 1,
  schema: COPY,
  fallback: undefined,
});

const PERSIST_AFTER_MS = 300;

function differs(
  live: string,
  since: string,
  statusSubresource: boolean,
): boolean {
  return (
    comparable(live, statusSubresource) !== comparable(since, statusSubresource)
  );
}

function isSecretUri(uri: string): boolean {
  const object = parseObjectUri(uri);
  return object?.gvr.group === "" && object.gvr.resource === "secrets";
}

/**
 * Whether a copy is or may become a Secret's, whose text must never reach the
 * state file: an object of the `secrets` resource, text of any editor that
 * mentions a Secret, since one can be pasted into another object's editor,
 * and a new manifest that does not parse, or whose kind is empty or a prefix
 * of `Secret` in any case, which may turn into a Secret as the kind is typed,
 * after the values.
 */
export function mayHoldSecret(uri: string, text: string): boolean {
  if (isSecretUri(uri) || /\bSecret\b/.test(text)) return true;
  if (parseObjectUri(uri)) return false;
  const parsed = parseManifest(text);
  if (!parsed.ok) return true;
  const { kind } = parsed.object;
  return typeof kind !== "string" || "secret".startsWith(kind.toLowerCase());
}

/**
 * The working copy of each editor, by its URI. An editor that holds one
 * shows its text rather than the live object. The first change makes it, and
 * it goes when the text is the object again, or the person applies it,
 * discards it or takes the server's. Copies live in memory and, a Secret's
 * apart, in their space's state, so they survive a restart; closing the
 * editor keeps them. An agent's draft is the exception ({@link propose}): its
 * copy is made as the draft opens, stays whatever its text says, lives in
 * memory alone, and goes once the draft has ended and no editor shows it.
 *
 * It also keeps each shown editor's Monaco buffer, so that cursor, scroll and
 * undo outlive the view that shows them, as on a switch between an object's
 * Overview and YAML. A buffer goes when its editor closes, and a copy that
 * ends while the editor is open sets its text to the object's, which clears
 * the undo stack.
 */
export class WorkingCopies {
  readonly changes = new Changes();
  readonly #copies = new Map<string, WorkingCopy>();
  readonly #timers = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #buffers = new Map<string, EditorBuffer>();
  readonly #held = new Map<
    string,
    {
      readonly text: string;
      readonly since: string;
      readonly result: string | undefined;
    }
  >();
  readonly #focusing = new Set<string>();
  readonly #loaded = new Set<string>();
  readonly #manifests = new Map<string, number>();
  readonly #seen = new Map<
    string,
    { readonly live: string; readonly statusSubresource: boolean }
  >();

  constructor(
    private readonly state: StateStore,
    private readonly editors: {
      setDirty(uri: string, dirty: boolean): void;
    },
    spaces: {
      readonly list: readonly { readonly id: string }[];
      readonly changes: Changes;
    },
  ) {
    const load = () => {
      for (const { id } of spaces.list) this.#load(id);
    };
    load();
    spaces.changes.subscribe(load);
  }

  get(uri: string): WorkingCopy | undefined {
    return this.#copies.get(uri);
  }

  /** The editor's buffer, `make`d the first time it is shown. */
  buffer(uri: string, make: () => EditorBuffer): EditorBuffer {
    let buffer = this.#buffers.get(uri);
    if (!buffer) {
      buffer = make();
      this.#buffers.set(uri, buffer);
    }
    return buffer;
  }

  /**
   * Gives the editor the keyboard focus, as a bar or a diff that had it goes:
   * now if the editor has a view, else when it has.
   */
  focus(uri: string): void {
    const focus = this.#buffers.get(uri)?.focus;
    if (focus) focus();
    else this.#focusing.add(uri);
  }

  /** Whether the editor was asked for focus while it had no view, which its new view takes. */
  takeFocus(uri: string): boolean {
    return this.#focusing.delete(uri);
  }

  /** The editor closed: its buffer goes, and its copy, if it has one, stays as text. */
  closed(uri: string): void {
    this.#buffers.get(uri)?.model.dispose();
    this.#buffers.delete(uri);
    this.#held.delete(uri);
    this.#focusing.delete(uri);
  }

  edit(uri: string, text: string, opened: Opened): void {
    this.#load(opened.space);
    this.#held.delete(uri);
    const copy = this.#copies.get(uri);
    const base = copy?.base ?? opened.base;
    if (text === yamlOfJson(base)) {
      this.drop(uri);
      return;
    }
    this.#set(uri, {
      space: opened.space,
      base,
      lock: copy?.lock ?? opened.lock,
      locked: copy?.locked,
      target: undefined,
      text,
    });
  }

  /**
   * The copy of an agent's draft: its text and the edit the core opened it
   * with, kept in memory only, since the core's draft does not outlive the app.
   */
  propose(
    uri: string,
    space: string,
    opened: OpenedEdit | null,
    text: string,
  ): void {
    this.#set(uri, {
      space,
      base: opened === null ? undefined : JSON.stringify(opened.base),
      lock: opened?.lock,
      locked:
        opened?.locked === undefined
          ? undefined
          : JSON.stringify(opened.locked),
      target: opened === null ? space : undefined,
      text,
    });
  }

  /** New text for a draft's copy, which stays a copy, whatever the text says. */
  retext(uri: string, text: string): void {
    const copy = this.#copies.get(uri);
    if (copy && copy.text !== text) this.#set(uri, { ...copy, text });
  }

  write(uri: string, space: string, text: string): void {
    this.#load(space);
    this.#held.delete(uri);
    if (text === "") {
      this.drop(uri);
      return;
    }
    this.#set(uri, {
      space,
      base: undefined,
      lock: undefined,
      locked: undefined,
      target: this.#copies.get(uri)?.target,
      text,
    });
  }

  /**
   * Puts `edit` into the copy's text. The editor's model, if it has one,
   * takes it as a step of its own in its undo stack, which keeps the cursor
   * and scroll; the copy follows either way, since a model without a view has
   * no listener that writes it.
   */
  splice(uri: string, edit: TextEdit): void {
    const copy = this.#copies.get(uri);
    if (!copy) return;
    const { model } = this.#buffers.get(uri) ?? {};
    // A model that normalized the text's line breaks counts its offsets differently.
    if (model?.getValue() === copy.text) {
      const from = model.getPositionAt(edit.from);
      const to = model.getPositionAt(edit.to);
      model.pushStackElement();
      model.pushEditOperations(
        null,
        [
          {
            range: {
              startLineNumber: from.lineNumber,
              startColumn: from.column,
              endLineNumber: to.lineNumber,
              endColumn: to.column,
            },
            text: edit.text,
          },
        ],
        () => null,
      );
      model.pushStackElement();
    }
    this.write(uri, copy.space, applyEdit(copy.text, edit));
  }

  retarget(uri: string, target: string): void {
    const copy = this.#copies.get(uri);
    if (copy) this.#set(uri, { ...copy, target });
  }

  /** The URI of a new manifest in `space`, numbered after those the space's backups hold. */
  nextManifest(space: string): string {
    this.#load(space);
    const n = (this.#manifests.get(space) ?? 0) + 1;
    this.#manifests.set(space, n);
    return manifestUri({ space, n });
  }

  see(uri: string, live: string, statusSubresource: boolean): void {
    const before = this.serverChanged(uri);
    this.#seen.set(uri, { live, statusSubresource });
    const held = this.#held.get(uri);
    const shown =
      held !== undefined &&
      (differs(live, held.since, statusSubresource) ||
        (held.result !== undefined &&
          !differs(live, held.result, statusSubresource)));
    if (shown) this.#held.delete(uri);
    if (shown || this.serverChanged(uri) !== before) this.changes.emit();
  }

  /**
   * The text of an edit whose plan is done, shown in place of the live
   * object until the object comes by its watch with what the edit changed,
   * so that the editor never shows the object as it was.
   */
  held(uri: string): string | undefined {
    return this.#held.get(uri)?.text;
  }

  /**
   * The edit's plan is done and the copy ends. The object has not shown the
   * change yet if it still equals what the copy was based on, or locked to,
   * and its text is held until `see` finds it different: a status write moves
   * the `resourceVersion` without that, so the lock alone would let the old
   * object show. The hold ends too when the object equals `result`, what the
   * preview said the apply leaves, since an apply that changes nothing in the
   * object would otherwise hold for good. A Secret's never holds, as its
   * masked view does not differ for a value of the same size, and the text
   * typed would stay.
   */
  applied(uri: string, result?: unknown): void {
    const copy = this.#copies.get(uri);
    const seen = this.#seen.get(uri);
    const since = copy?.locked ?? copy?.base;
    const left = result === undefined ? undefined : JSON.stringify(result);
    if (
      copy &&
      since !== undefined &&
      !isSecretUri(uri) &&
      !(seen && differs(seen.live, since, seen.statusSubresource)) &&
      !(
        seen &&
        left !== undefined &&
        !differs(seen.live, left, seen.statusSubresource)
      )
    ) {
      this.#held.set(uri, { text: copy.text, since, result: left });
    }
    this.drop(uri);
  }

  live(uri: string): string | undefined {
    return this.#seen.get(uri)?.live;
  }

  /**
   * Whether the object changed on the server since the copy was based on it,
   * or since "Keep mine" locked to it. A write to `status` alone is no
   * change where the resource has the `status` subresource.
   */
  serverChanged(uri: string): boolean {
    const copy = this.#copies.get(uri);
    const seen = this.#seen.get(uri);
    const since = copy?.locked ?? copy?.base;
    return (
      since !== undefined &&
      seen !== undefined &&
      differs(seen.live, since, seen.statusSubresource)
    );
  }

  keepMine(uri: string): void {
    const copy = this.#copies.get(uri);
    const live = this.#seen.get(uri)?.live;
    const lock = live === undefined ? undefined : resourceVersionOf(live);
    if (copy?.base === undefined || live === undefined || lock === undefined)
      return;
    this.#set(uri, { ...copy, lock, locked: live });
  }

  drop(uri: string): void {
    const copy = this.#copies.get(uri);
    if (!copy) return;
    this.#copies.delete(uri);
    this.editors.setDirty(uri, false);
    this.#persist(copy.space, uri);
    this.changes.emit();
  }

  /** The editor's URI is gone for good, as an agent's draft's is once it is let go of: its copy goes, and the object last seen. */
  forget(uri: string): void {
    this.drop(uri);
    this.#seen.delete(uri);
  }

  #set(uri: string, copy: WorkingCopy): void {
    this.#copies.set(uri, copy);
    this.editors.setDirty(uri, true);
    this.#persist(copy.space, uri);
    this.changes.emit();
  }

  /** A pause after the last change of a copy, as typing makes one per key. */
  #persist(space: string, uri: string): void {
    if (parseDraftUri(uri)) return;
    clearTimeout(this.#timers.get(uri));
    this.#timers.set(
      uri,
      setTimeout(() => {
        this.#timers.delete(uri);
        this.#store(space, uri);
      }, PERSIST_AFTER_MS),
    );
  }

  /**
   * Takes up the copies a space's state holds, once, whenever the space
   * appears and before the first copy is made in it: a space missing from the
   * list when the app started would otherwise have its backup overwritten by
   * the first edit made in it.
   */
  #load(space: string): void {
    if (this.#loaded.has(space)) return;
    this.#loaded.add(space);
    const stored = this.state.suffixes(space, EDITS).flatMap((uri) => {
      const copy = this.state.get(space, EDITS.of(uri));
      return copy ? [[uri, copy] as const] : [];
    });
    for (const [uri, { base, lock, locked, target, text }] of stored) {
      if (this.#copies.has(uri)) continue;
      this.#copies.set(uri, { space, base, lock, locked, target, text });
      this.editors.setDirty(uri, true);
      const manifest = parseManifestUri(uri);
      if (manifest) {
        this.#manifests.set(
          space,
          Math.max(this.#manifests.get(space) ?? 0, manifest.n),
        );
      }
    }
    if (stored.length > 0) this.changes.emit();
  }

  #store(space: string, uri: string): void {
    const copy = this.#copies.get(uri);
    const key = EDITS.of(uri);
    if (!copy || mayHoldSecret(uri, copy.text)) {
      this.state.remove(space, key);
      return;
    }
    const { base, lock, locked, target, text } = copy;
    this.state.set(space, key, {
      ...(base !== undefined && { base }),
      ...(lock !== undefined && { lock }),
      ...(locked !== undefined && { locked }),
      ...(target !== undefined && { target }),
      text,
    });
  }
}
