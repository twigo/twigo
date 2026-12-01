import * as v from "valibot";

/** Whether a key lives in the whole app's state or in one space's (ARCHITECTURE 4.8). */
export type KeyScope = "app" | "space";

/** Each turns a value stored at the version it is listed under into one of the next version. */
export type Migrations = Readonly<Record<number, (stored: unknown) => unknown>>;

export interface Declaration<T> {
  /** Changes with the shape of the stored value, together with a migration that reads the previous version. */
  readonly version: number;
  readonly schema: v.GenericSchema<unknown, T>;
  /** What the key reads as when nothing is stored, or what is stored does not read. */
  readonly fallback: T;
  /** None before the first release, which has no earlier version to read (`docs/decisions/kept-files.md`). */
  readonly migrations?: Migrations;
}

export interface StateKey<T, S extends KeyScope = KeyScope> extends Required<
  Declaration<T>
> {
  readonly scope: S;
  readonly name: string;
}

export type AppKey<T> = StateKey<T, "app">;
export type SpaceKey<T> = StateKey<T, "space">;

/** Keys that share a declaration and a prefix, each named by what follows it. */
export interface KeyFamily<T, S extends KeyScope> {
  readonly prefix: string;
  of(suffix: string): StateKey<T, S>;
}

export interface Declared {
  readonly scope: KeyScope;
  /** The key's name, or the prefix of a family's. */
  readonly name: string;
  readonly family: boolean;
  key(name: string): StateKey<unknown>;
}

const declared = new Map<string, Declared>();

/** Every key declared so far, for the test that holds one stored value of each. */
export function declaredKeys(): readonly Declared[] {
  return [...declared.values()];
}

function declare<T, S extends KeyScope>(
  scope: S,
  name: string,
  declaration: Declaration<T>,
  family: boolean,
): (name: string) => StateKey<T, S> {
  const key = (named: string): StateKey<T, S> => ({
    migrations: {},
    ...declaration,
    scope,
    name: named,
  });
  declared.set(`${scope}:${name}`, { scope, name, family, key });
  return key;
}

export function appKey<T>(
  name: string,
  declaration: Declaration<T>,
): AppKey<T> {
  return declare("app", name, declaration, false)(name);
}

export function spaceKey<T>(
  name: string,
  declaration: Declaration<T>,
): SpaceKey<T> {
  return declare("space", name, declaration, false)(name);
}

export function appKeys<T>(
  prefix: string,
  declaration: Declaration<T>,
): KeyFamily<T, "app"> {
  const key = declare("app", prefix, declaration, true);
  return { prefix, of: (suffix) => key(`${prefix}${suffix}`) };
}

export function spaceKeys<T>(
  prefix: string,
  declaration: Declaration<T>,
): KeyFamily<T, "space"> {
  const key = declare("space", prefix, declaration, true);
  return { prefix, of: (suffix) => key(`${prefix}${suffix}`) };
}

const STORED = v.object({
  version: v.pipe(v.number(), v.integer()),
  value: v.unknown(),
});

/** What is stored as `key`'s value, as the key's version and schema read it; none when it is not stored in a form they read. */
export function readStored<T>(
  key: StateKey<T>,
  stored: unknown,
): { readonly value: T } | undefined {
  const envelope = v.safeParse(STORED, stored);
  if (!envelope.success) return undefined;
  let { version, value } = envelope.output;
  if (version > key.version) return undefined;
  for (; version < key.version; version++) {
    const migrate = key.migrations[version];
    if (!migrate) return undefined;
    try {
      value = migrate(value);
    } catch {
      return undefined;
    }
  }
  const read = v.safeParse(key.schema, value);
  return read.success ? { value: read.output } : undefined;
}

/** The text `key` stores `value` as. */
export function writeStored<T>(key: StateKey<T>, value: T): string {
  return JSON.stringify({ version: key.version, value: value ?? null });
}
