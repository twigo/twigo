import { ShieldCheck } from "lucide-react";
import type {
  AgentEvent,
  Backend,
  Draft,
  DraftId,
  DraftOpened,
  McpClient,
  McpClientMade,
  McpGrant,
  McpSnippet,
  Namespaces,
  Opening,
  Space,
} from "@twigo/protocol";
import { toIpcError } from "@twigo/protocol";
import { sameData } from "@twigo/utils";
import { Changes } from "../changes";
import type { ErrorLike } from "../errors";
import type { Operations, Outcome } from "../operations/service";

export interface Ask {
  readonly client: string;
  readonly label: string;
  readonly context: string;
  /** When the core heard it, in milliseconds since the epoch. */
  readonly at: number;
}

export interface Sheet {
  readonly client: string;
  readonly label: string;
  readonly context: string;
  readonly current: McpGrant | undefined;
}

export interface Made {
  readonly label: string;
  readonly agent: string;
  readonly snippets: readonly McpSnippet[];
}

export interface Connecting {
  readonly made: Made | undefined;
  /** A client is being made: the dialog stays until the answer comes, which holds the only copy of the agent's command. */
  readonly busy: boolean;
  readonly failure: ErrorLike | undefined;
}

function sameGrant(a: McpGrant | undefined, b: McpGrant | undefined): boolean {
  if (a === undefined || b === undefined) return a === b;
  return a.logs === b.logs && sameData(a.namespaces, b.namespaces);
}

export const ASK_LASTS_MS = 10 * 60 * 1000;

export function askKey({ client, context }: Pick<Ask, "client" | "context">) {
  return `${client}\n${context}`;
}

export class Agents {
  readonly changes = new Changes();
  /** Moves each time an agent has opened something in the window, so that its host can tell the person. */
  readonly opened = new Changes();
  #clients: readonly McpClient[] = [];
  #unreadable: ErrorLike | undefined;
  /** Newest first. */
  #asks: readonly Ask[] = [];
  /** Newest first. */
  #drafts: readonly Draft[] = [];
  readonly #draftEnds = new Set<(id: DraftId) => void>();
  readonly #expiries = new Map<string, ReturnType<typeof setTimeout>>();
  #reads = 0;
  #menuOpen = false;
  #draftMenuOpen = false;
  #sheet: Sheet | undefined;
  #connecting: Connecting | undefined;

  constructor(
    private readonly backend: Backend,
    private readonly operations: Pick<Operations, "run">,
    private readonly report: (error: unknown) => void,
    private readonly show: (
      space: Space,
      opening: Opening,
      label: string,
    ) => boolean,
  ) {}

  get clients(): readonly McpClient[] {
    return this.#clients;
  }

  /** Why the clients are not listed: the grants file cannot be read, so every change is refused until Twigo starts again with one it can read. */
  get unreadable(): ErrorLike | undefined {
    return this.#unreadable;
  }

  get asks(): readonly Ask[] {
    return this.#asks;
  }

  /** Whether the menu of the asks is open; it closes with the last of them. */
  get menuOpen(): boolean {
    return this.#menuOpen;
  }

  setMenuOpen(open: boolean): void {
    if (this.#menuOpen === open) return;
    this.#menuOpen = open;
    this.changes.emit();
  }

  /** The changes agents proposed that the person has neither applied nor dismissed. */
  get drafts(): readonly Draft[] {
    return this.#drafts;
  }

  draft(id: DraftId): Draft | undefined {
    return this.#drafts.find((draft) => draft.id === id);
  }

  /** Whether the menu of the drafts is open; it closes with the last of them. */
  get draftMenuOpen(): boolean {
    return this.#draftMenuOpen;
  }

  setDraftMenuOpen(open: boolean): void {
    if (this.#draftMenuOpen === open) return;
    this.#draftMenuOpen = open;
    this.changes.emit();
  }

  /** Tells `listener` of each draft the core ends, whether or not the page lists it. */
  onDraftEnded(listener: (id: DraftId) => void): () => void {
    this.#draftEnds.add(listener);
    return () => {
      this.#draftEnds.delete(listener);
    };
  }

  openDraft(id: DraftId): Promise<DraftOpened> {
    return this.backend.invoke("draft_open", { id });
  }

  /** The core ends the draft and tells every page, this one included. */
  async dismissDraft(id: DraftId): Promise<void> {
    await this.backend.invoke("draft_dismiss", { id });
  }

  get sheet(): Sheet | undefined {
    return this.#sheet;
  }

  get connecting(): Connecting | undefined {
    return this.#connecting;
  }

  async watch(): Promise<void> {
    await this.backend.subscribe("agents_watch", null, (event) => {
      this.#told(event);
    });
    await this.refresh();
  }

  /** Reads the clients again; the answer of an older read never replaces a newer one. */
  async refresh(): Promise<void> {
    const read = ++this.#reads;
    let clients: readonly McpClient[];
    let unreadable: ErrorLike | undefined;
    try {
      clients = await this.backend.invoke("mcp_clients", null);
    } catch (error) {
      const ipc = toIpcError(error);
      if (read !== this.#reads) return;
      if (ipc.code !== "grants.unreadable") {
        this.report(error);
        return;
      }
      clients = [];
      unreadable = ipc;
    }
    if (read !== this.#reads) return;
    this.#clients = [...clients].sort((a, b) => b.made - a.made);
    this.#unreadable = unreadable;
    this.#checkSheet();
    this.changes.emit();
  }

  make(label: string): Promise<McpClientMade> {
    return this.backend.invoke("mcp_client_make", { label });
  }

  async forget(client: string): Promise<void> {
    await this.backend.invoke("mcp_client_forget", client);
  }

  async withdraw(client: string, context: string): Promise<void> {
    await this.backend.invoke("mcp_grant_withdraw", { client, context });
  }

  openSheet(client: string, context: string): void {
    const found = this.#clients.find(({ id }) => id === client);
    if (found === undefined) return;
    this.#sheet = {
      client,
      label: found.label,
      context,
      current: found.grants.find((held) => held.context === context),
    };
    this.changes.emit();
  }

  closeSheet(): void {
    if (this.#sheet === undefined) return;
    this.#sheet = undefined;
    this.changes.emit();
  }

  grant(namespaces: Namespaces, logs: boolean): Promise<Outcome> {
    const sheet = this.#sheet;
    if (sheet === undefined) return Promise.resolve({ state: "cancelled" });
    this.closeSheet();
    return this.operations.run(
      {
        action: "mcpGrant",
        client: sheet.client,
        context: sheet.context,
        namespaces,
        logs,
      },
      { icon: ShieldCheck },
    );
  }

  connect(): void {
    if (this.#connecting?.busy) return;
    this.#connecting = { made: undefined, busy: false, failure: undefined };
    this.changes.emit();
  }

  async connectAs(label: string, agent: string): Promise<void> {
    const asking = this.#connecting;
    if (asking === undefined || asking.busy) return;
    const busy = { made: undefined, busy: true, failure: undefined };
    this.#connecting = busy;
    this.changes.emit();
    let next: Connecting;
    try {
      const { snippets } = await this.make(label);
      next = {
        made: { label, agent, snippets },
        busy: false,
        failure: undefined,
      };
    } catch (error) {
      next = { made: undefined, busy: false, failure: toIpcError(error) };
    }
    this.#connecting = next;
    this.changes.emit();
  }

  closeConnect(): void {
    if (this.#connecting === undefined || this.#connecting.busy) return;
    this.#connecting = undefined;
    this.changes.emit();
  }

  /** Not now: the ask goes from this page at once, and the core puts it away on every other page and keeps it from the pages that start later. */
  async dismiss({
    client,
    context,
  }: Pick<Ask, "client" | "context">): Promise<void> {
    this.#drop(askKey({ client, context }));
    await this.backend.invoke("mcp_ask_dismiss", { client, context });
  }

  #told(event: AgentEvent): void {
    switch (event.event) {
      case "asked":
        this.#asked(event);
        break;
      case "changed":
        void this.refresh();
        break;
      case "dismissed":
        this.#drop(askKey(event));
        break;
      case "open":
        this.#opened(event);
        break;
      case "drafted":
        this.#drafted(event.draft);
        break;
      case "draftEnded":
        this.#draftEnded(event.id);
        break;
    }
  }

  #drafted(draft: Draft): void {
    this.#drafts = [
      ...this.#drafts.filter(({ id }) => id !== draft.id),
      draft,
    ].sort((a, b) => b.at - a.at);
    this.changes.emit();
  }

  #draftEnded(id: DraftId): void {
    const drafts = this.#drafts.filter((draft) => draft.id !== id);
    if (drafts.length !== this.#drafts.length) {
      this.#drafts = drafts;
      if (drafts.length === 0) this.#draftMenuOpen = false;
      this.changes.emit();
    }
    for (const listener of this.#draftEnds) listener(id);
  }

  #opened({
    space,
    opening,
    label,
  }: Extract<AgentEvent, { event: "open" }>): void {
    try {
      if (!this.show(space, opening, label)) return;
    } catch (error) {
      this.report(error);
      return;
    }
    this.opened.emit();
  }

  /** An ask lasts ten minutes from when the core heard it, however late the page hears it, until the core says it ended. */
  #asked({
    client,
    label,
    context,
    at,
  }: Extract<AgentEvent, { event: "asked" }>): void {
    const ask: Ask = { client, label, context, at };
    const lasts = ask.at + ASK_LASTS_MS - Date.now();
    if (lasts <= 0) return;
    const key = askKey(ask);
    clearTimeout(this.#expiries.get(key));
    this.#expiries.set(
      key,
      setTimeout(() => {
        this.#drop(key);
      }, lasts),
    );
    this.#asks = [ask, ...this.#asks.filter((other) => askKey(other) !== key)];
    this.changes.emit();
  }

  #drop(key: string): void {
    clearTimeout(this.#expiries.get(key));
    this.#expiries.delete(key);
    const asks = this.#asks.filter((ask) => askKey(ask) !== key);
    if (asks.length === this.#asks.length) return;
    this.#asks = asks;
    if (asks.length === 0) this.#menuOpen = false;
    this.changes.emit();
  }

  /** A sheet is for the grant its client held when it opened, so it closes once the client is forgotten or the grant is another. */
  #checkSheet(): void {
    const sheet = this.#sheet;
    if (sheet === undefined) return;
    const client = this.#clients.find(({ id }) => id === sheet.client);
    const held = client?.grants.find(
      ({ context }) => context === sheet.context,
    );
    if (client === undefined || !sameGrant(sheet.current, held)) {
      this.#sheet = undefined;
    }
  }
}
