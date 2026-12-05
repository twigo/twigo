import type { Space } from "@twigo/protocol";
import { IpcError } from "@twigo/protocol";
import { Changes } from "../changes";
import type { Editors } from "../editors/registry";
import type { Spaces } from "../spaces/store";

export const OPENED_LASTS_MS = 10 * 60 * 1000;

/** What an agent opened while the person worked in the window. */
export interface Opened {
  readonly space: Space;
  readonly uri: string;
  /** What the person named the agent's client. */
  readonly label: string;
}

/**
 * What agents open in the window (ARCHITECTURE 4.3, 6.6). An agent opens
 * while the person may be typing, so while the window has the focus an open
 * moves nothing the person uses: the editor joins its space as a tab that is
 * not active, the space joins the rail, and the status bar tells of the
 * newest until the person goes there, by Show or to its tab, or ten minutes
 * pass. While another app has it, the open goes there as the person's own
 * would, and no editor takes the keys: they stay where the person left them
 * in the window, or on the page where the open took that away, until the
 * person presses a key or a pointer button there.
 */
export class AgentOpens {
  readonly changes = new Changes();
  #told: Opened | undefined;
  #expiry: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private readonly spaces: Spaces,
    private readonly editors: Editors,
    private readonly report: (error: unknown) => void,
  ) {
    const seen = () => {
      if (this.#told && editors.shows(this.#told.uri)) this.#drop();
    };
    editors.changes.subscribe(seen);
    spaces.changes.subscribe(seen);
  }

  /** The open the status bar tells of. */
  get told(): Opened | undefined {
    return this.#told;
  }

  /** Opens `uri` of `space` for the agent the person named `label`; whether it did, which it does not for a space whose context the catalog lacks. */
  open(space: Space, uri: string, label: string): boolean {
    const lacking = this.spaces.lacking(space);
    if (lacking !== undefined) {
      this.report(
        new IpcError(
          "context.not-listed",
          `no source lists the context ${JSON.stringify(lacking)}`,
        ),
      );
      return false;
    }
    if (document.hasFocus()) {
      this.editors.add(uri);
      this.spaces.add(space);
      this.#tell({ space, uri, label });
    } else {
      this.editors.holdKeys();
      this.spaces.show(space);
      this.editors.open(uri, { preserveFocus: true });
    }
    return true;
  }

  /** Goes to what the status bar tells of, as the person's own open does. */
  show(): void {
    const told = this.#told;
    if (told === undefined) return;
    this.spaces.show(told.space);
    this.editors.open(told.uri);
  }

  #tell(told: Opened): void {
    if (this.editors.shows(told.uri)) return;
    clearTimeout(this.#expiry);
    this.#told = told;
    this.#expiry = setTimeout(() => {
      this.#drop();
    }, OPENED_LASTS_MS);
    this.changes.emit();
  }

  #drop(): void {
    if (this.#told === undefined) return;
    clearTimeout(this.#expiry);
    this.#told = undefined;
    this.changes.emit();
  }
}
