import { Changes } from "../changes";

export type ContextKeyType = "boolean" | "string" | "number" | "string[]";

/** A context key, or a family of them, as the registry knows it (ARCHITECTURE 5.1). */
export interface ContextKeyDescriptor {
  /** `editor.type`, or a family as a prefix and `*`: `resource.capability.*`. */
  readonly key: string;
  readonly type: ContextKeyType;
  /** One line, for completion and the docs. */
  readonly description: string;
  /** Plumbing that no person's rule is offered: addresses, a JSON string, the capability families. */
  readonly internal?: boolean;
}

export function flagKey(
  key: string,
  description: string,
): ContextKeyDescriptor {
  return { key, type: "boolean", description };
}

const SHAPE = /^[a-z][A-Za-z0-9]*(?:\.[a-z][A-Za-z0-9]*)*(?:\.\*)?$/;

/**
 * Every context key the workbench, kube and extensions set or answer. Where
 * `strict`, a key that is not registered is a programming error that throws,
 * as an id registered twice does.
 */
export class ContextKeyRegistry {
  readonly #exact = new Map<string, ContextKeyDescriptor>();
  readonly #families = new Map<string, ContextKeyDescriptor>();
  readonly changes = new Changes();

  constructor(readonly strict = false) {}

  /** `prefix` is an extension's own: every key it registers sits under it. */
  register(
    descriptors: readonly ContextKeyDescriptor[],
    prefix?: string,
  ): void {
    for (const descriptor of descriptors) {
      const { key } = descriptor;
      if (!SHAPE.test(key)) throw new Error(`context key ${key} has no shape`);
      if (prefix !== undefined && !key.startsWith(`${prefix}.`)) {
        throw new Error(`context key ${key} is not under ${prefix}`);
      }
      if (this.get(key)) {
        throw new Error(`context key ${key} is already registered`);
      }
      if (key.endsWith("*")) this.#families.set(key.slice(0, -1), descriptor);
      else this.#exact.set(key, descriptor);
    }
    this.changes.emit();
  }

  get(key: string): ContextKeyDescriptor | undefined {
    const exact = this.#exact.get(key);
    if (exact) return exact;
    for (const [prefix, family] of this.#families) {
      if (key.startsWith(prefix)) return family;
    }
    return undefined;
  }

  all(): readonly ContextKeyDescriptor[] {
    return [...this.#exact.values(), ...this.#families.values()];
  }

  /** Throws where `strict` and nobody registered the key. */
  require(key: string): void {
    if (this.strict && !this.get(key)) {
      throw new Error(`context key ${key} is not registered`);
    }
  }
}
