import type { Opening, Space } from "@twigo/protocol";
import { IpcError } from "@twigo/protocol";
import { Changes } from "../changes";
import type { Editors } from "../editors/registry";
import type { Spaces } from "../spaces/store";

export const OPENED_LASTS_MS = 10 * 60 * 1000;

/** The address of the editor that shows an opening, in the space `space`. */
export type OpeningAddress = (space: string, opening: Opening) => string;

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
 * not active, the space joins the side bar, and the status bar tells of the
 * newest until the person goes there, by Show or to its tab, closes its
 * cluster, or ten minutes pass. While another app has it, the open goes there
 * as the person's own would, and no editor takes the keys: they stay where
 * the person left them in the window, or on the page where the open took that
 * away, until the person presses a key or a pointer button there.
 */
export class AgentOpens {
  readonly changes = new Changes();
  #told: Opened | undefined;
  #address: OpeningAddress | undefined;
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
    spaces.onClose((space) => {
      if (this.#told?.space.id === space) this.#drop();
    });
  }

  /** The open the status bar tells of. */
  get told(): Opened | undefined {
    return this.#told;
  }

  /** Says how an opening is written as an address: the workbench knows no kind of editor, so the package that has them does. */
  registerAddress(address: OpeningAddress): () => void {
    this.#address = address;
    return () => {
      if (this.#address === address) this.#address = undefined;
    };
  }

  /** Opens `opening` in `space` for the agent the person named `label`; whether it did, which it does not for a space whose context the catalog lacks. */
  open(space: Space, opening: Opening, label: string): boolean {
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
    const uri = this.#addressOf(space.id, opening);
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

  /** The person's own open of what an agent made: its editor, active, in the space the core answered, which the window may not list yet. */
  async go(space: string, context: string, opening: Opening): Promise<void> {
    const found = this.spaces.get(space) ?? (await this.spaces.open(context));
    this.spaces.show(found);
    this.editors.open(this.#addressOf(found.id, opening));
  }

  /** Goes to what the status bar tells of, as the person's own open does. */
  show(): void {
    const told = this.#told;
    if (told === undefined) return;
    this.spaces.show(told.space);
    this.editors.open(told.uri);
  }

  #addressOf(space: string, opening: Opening): string {
    if (this.#address === undefined)
      throw new Error("no package writes the address of an agent's opening");
    return this.#address(space, opening);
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
