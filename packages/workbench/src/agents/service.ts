import type {
  AgentEvent,
  Backend,
  McpClient,
  McpClientMade,
} from "@twigo/protocol";
import { toIpcError } from "@twigo/protocol";
import { Changes } from "../changes";
import type { ErrorLike } from "../errors";

export interface Ask {
  readonly client: string;
  readonly label: string;
  readonly context: string;
  /** When the core heard it, in milliseconds since the epoch. */
  readonly at: number;
}

export const ASK_LASTS_MS = 10 * 60 * 1000;

export function askKey({ client, context }: Pick<Ask, "client" | "context">) {
  return `${client}\n${context}`;
}

export class Agents {
  readonly changes = new Changes();
  #clients: readonly McpClient[] = [];
  #unreadable: ErrorLike | undefined;
  /** Newest first. */
  #asks: readonly Ask[] = [];
  readonly #expiries = new Map<string, ReturnType<typeof setTimeout>>();
  #reads = 0;

  constructor(
    private readonly backend: Backend,
    private readonly report: (error: unknown) => void,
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
    this.#answered();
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

  dismiss(ask: Pick<Ask, "client" | "context">): void {
    this.#drop(askKey(ask));
  }

  #told(event: AgentEvent): void {
    if (event.event === "asked") this.#asked(event);
    else if (event.event === "changed") void this.refresh();
  }

  #asked({
    client,
    label,
    context,
    at,
  }: Extract<AgentEvent, { event: "asked" }>) {
    const ask: Ask = { client, label, context, at };
    const key = askKey(ask);
    clearTimeout(this.#expiries.get(key));
    this.#expiries.set(
      key,
      setTimeout(() => {
        this.#drop(key);
      }, ASK_LASTS_MS),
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
    this.changes.emit();
  }

  #answered(): void {
    for (const ask of this.#asks) {
      const client = this.#clients.find(({ id }) => id === ask.client);
      const granted = client?.grants.some(
        ({ context, holds }) => context === ask.context && holds === "holds",
      );
      if (client === undefined || granted === true) this.#drop(askKey(ask));
    }
  }
}
