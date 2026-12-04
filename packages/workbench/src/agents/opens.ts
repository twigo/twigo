import type { Space } from "@twigo/protocol";
import { IpcError } from "@twigo/protocol";
import type { Editors } from "../editors/registry";
import type { Spaces } from "../spaces/store";

/**
 * What agents open in the window (ARCHITECTURE 4.3, 6.6). An agent opens
 * while the person may be typing, so while the window has the focus an open
 * moves nothing the person uses: the editor joins its space as a tab that is
 * not active, and the space joins the rail. While another app has it, the
 * open goes there as the person's own would, and the keys stay where the
 * person left them in the window.
 */
export class AgentOpens {
  constructor(
    private readonly spaces: Spaces,
    private readonly editors: Editors,
    private readonly report: (error: unknown) => void,
  ) {}

  /** Opens `uri` of `space`; whether it did, which it does not for a space whose context the catalog lacks. */
  open(space: Space, uri: string): boolean {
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
    } else {
      this.spaces.show(space);
      this.editors.open(uri, { preserveFocus: true });
    }
    return true;
  }
}
