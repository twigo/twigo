import { ShieldCheck } from "lucide-react";
import type {
  AgentEvent,
  Backend,
  McpClient,
  McpClientMade,
  McpGrant,
  McpSnippet,
  Namespaces,
  Opening,
  Space,
} from "@twigo/protocol";
import { toIpcError } from "@twigo/protocol";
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

function sameNamespaces(a: Namespaces, b: Namespaces): boolean {
  if (a === "all" || b === "all") return a === b;
  return (
    a.only.length === b.only.length &&
    a.only.every((name, index) => name === b.only[index])
  );
}

function sameGrant(a: McpGrant | undefined, b: McpGrant | undefined): boolean {
  if (a === undefined || b === undefined) return a === b;
  return a.logs === b.logs && sameNamespaces(a.namespaces, b.namespaces);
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
  readonly #expiries = new Map<string, ReturnType<typeof setTimeout>>();
  #reads = 0;
  /** Reads of the clients under way. */
  #reading = 0;
  /** Asks told while the clients were being read: the core tells a change of them before an ask that depends on it, and tells a page as it starts the asks still waiting, before the page has read them, so each is weighed once the reads under way have landed. */
  #weighing: readonly Ask[] = [];
  #menuOpen = false;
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

  get sheet(): Sheet | undefined {
    return this.#sheet;
  }

  get connecting(): Connecting | undefined {
    return this.#connecting;
  }

  async watch(): Promise<void> {
    await this.#weighed(async () => {
      await this.backend.subscribe("agents_watch", null, (event) => {
        this.#told(event);
      });
      await this.#read();
    });
  }

  /** Reads the clients again; the answer of an older read never replaces a newer one. */
  async refresh(): Promise<void> {
    await this.#weighed(() => this.#read());
  }

  async #weighed(reading: () => Promise<void>): Promise<void> {
    this.#reading += 1;
    try {
      await reading();
    } finally {
      this.#reading -= 1;
      if (this.#reading === 0) this.#weigh();
    }
  }

  async #read(): Promise<void> {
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
    this.#answered();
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
        this.#dismissed(event);
        break;
      case "open":
        this.#opened(event);
        break;
    }
  }

  /** Not now on any page puts the ask away on every page. */
  #dismissed(ask: Extract<AgentEvent, { event: "dismissed" }>): void {
    const key = askKey(ask);
    this.#weighing = this.#weighing.filter((other) => askKey(other) !== key);
    this.#drop(key);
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

  #asked({
    client,
    label,
    context,
    at,
  }: Extract<AgentEvent, { event: "asked" }>) {
    const ask: Ask = { client, label, context, at };
    if (this.#reading > 0) {
      const key = askKey(ask);
      this.#weighing = [
        ...this.#weighing.filter((other) => askKey(other) !== key),
        ask,
      ];
      return;
    }
    this.#keep(ask);
  }

  #weigh(): void {
    const weighing = this.#weighing;
    this.#weighing = [];
    for (const ask of weighing) this.#keep(ask);
  }

  /** An ask lasts ten minutes from when the core heard it, however late the page hears it. */
  #keep(ask: Ask): void {
    const lasts = ask.at + ASK_LASTS_MS - Date.now();
    if (lasts <= 0 || this.#settled(ask)) return;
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

  /** Whether an ask waits for nothing the person could give: the clients read lack its client, or a grant of its client on its context holds. */
  #settled({ client, context }: Ask): boolean {
    const found = this.#clients.find(({ id }) => id === client);
    return (
      found === undefined ||
      found.grants.some(
        (grant) => grant.context === context && grant.holds === "holds",
      )
    );
  }

  #answered(): void {
    for (const ask of this.#asks) {
      if (this.#settled(ask)) this.#drop(askKey(ask));
    }
  }
}
