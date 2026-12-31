import {
  isHelmList,
  type Access,
  type Backend,
  type Gvr,
} from "@twigo/protocol";
import { Changes } from "@twigo/workbench";

/** A capability of the list's own resource: `resource.capability.patch/scale`. */
const OWN = "resource.capability.";
/** A capability of any resource by kubectl's name: `capability.create.jobs.batch`. */
const NAMED = "capability.";

/** The prefixes of the capability keys (ARCHITECTURE 5.1). */
export const CAPABILITY_PREFIXES = [OWN, NAMED] as const;

/** Before a key, asks the same of every one of a list's marked rows: `marked.resource.capability.delete`. */
const OF_MARKED = "marked.";
export const MARKED_PREFIXES = CAPABILITY_PREFIXES.map(
  (prefix) => `${OF_MARKED}${prefix}`,
);
/** Beside a list's own entry, the entry of its marked rows. */
const MARKED = "#marked";
/** A move of the cursor more than this long after the list's last ask is asked about at once; a quicker one waits this long with no other, so that a held key asks about its first row and the row it stops on. */
export const CURSOR_REST_MS = 200;

/** And the entry of the row the pointer rests on, one row at a time. */
const HOVERED = "#hovered";
/** How long a no holds before the list asks again, as Rust's `cluster::REFUSED_FOR`. */
export const REFUSED_MS = 30_000;

/** An object a list asks about: none of either for the resource as a whole. */
export interface Asked {
  /** None for a cluster-scoped object. */
  readonly namespace?: string;
  readonly name?: string;
}

/**
 * What RBAC lets the person do, as the `capability.*` context keys say it
 * (ARCHITECTURE 5.1), per list editor: each list asks Rust, which keeps
 * each SelfSubjectAccessReview with the context's clients, whenever what it
 * asks changes. A key reads true until an answer to what it asks now says
 * no, so only what the cluster refuses is disabled, and the server still
 * decides.
 */
export class Capabilities {
  readonly changes = new Changes();
  readonly #lists = new Map<
    string,
    {
      /** None once its review failed, so that the next ask sends again. */
      readonly asked: string | undefined;
      readonly basis: unknown;
      readonly answers: Readonly<Record<string, boolean>>;
      /** The ask whose answers these are, so only its own re-asks go on. */
      readonly ask: object;
      /** When it was asked, which the next ask's rest counts from. */
      readonly at: number;
    }
  >();
  /** Per list, the last answers for each object and each namespace it asked about. */
  readonly #known = new Map<
    string,
    {
      readonly basis: unknown;
      readonly objects: Map<string, Readonly<Record<string, boolean>>>;
      readonly namespaces: Map<string | null, Record<string, boolean>>;
    }
  >();

  constructor(
    private readonly backend: Pick<Backend, "invoke">,
    private readonly report: (error: unknown) => void,
  ) {}

  /** The keys' values for a list's selected object. */
  values(uri: string, keys: readonly string[]): Record<string, boolean> {
    const answers = this.#lists.get(uri)?.answers ?? {};
    return Object.fromEntries(keys.map((key) => [key, answers[key] ?? true]));
  }

  /**
   * Asks for the keys of a list's selected object of `resource`, unless
   * the list asked for the same on the same `basis` already: the contexts
   * as the catalog last listed them, which an edit of a kubeconfig, and so
   * a rebuild of the clients and of Rust's answers, lists anew. The keys of
   * the list's own resource name the object, as a rule that lists
   * `resourceNames` needs; the others are for their resource as a whole.
   * With `rest`, an ask that comes within that many ms of the list's last
   * goes out once that many ms pass with no other, so a cursor that moves
   * over rows asks for the row it moves to first and the row it stops on,
   * and one that moves after a rest asks at once; the answers of the row it
   * left are gone at once either way.
   */
  ask(
    uri: string,
    space: string,
    resource: Gvr,
    object: Asked,
    keys: readonly string[],
    basis: unknown,
    rest = 0,
  ): void {
    this.#ask(uri, space, resource, [object], keys, basis, uri, rest);
  }

  /**
   * Asks for the keys of the row whose icons show in a list, as `ask` asks
   * for its selected one, until the function it returns says they went:
   * then a no is asked no more.
   */
  askHovered(
    uri: string,
    space: string,
    resource: Gvr,
    object: Asked,
    keys: readonly string[],
    basis: unknown,
  ): () => void {
    const entry = `${uri}${HOVERED}`;
    this.#ask(entry, space, resource, [object], keys, basis, uri);
    const asked = this.#lists.get(entry)?.ask;
    return () => {
      if (this.#lists.get(entry)?.ask === asked) this.#lists.delete(entry);
    };
  }

  /**
   * The keys' values for a list's hovered row: the last answers for its
   * object, else, at once, the last for its namespace of the keys that ask
   * about another resource as a whole, which hold for every object there;
   * else true.
   */
  hovered(
    uri: string,
    resource: Gvr,
    object: Asked,
    keys: readonly string[],
  ): Record<string, boolean> {
    const known = this.#known.get(uri);
    const own = known?.objects.get(objectKey(resource, object)) ?? {};
    const near = known?.namespaces.get(object.namespace ?? null) ?? {};
    return Object.fromEntries(
      keys.map((key) => [key, own[key] ?? near[key] ?? true]),
    );
  }

  /**
   * Asks for the keys of a list's marked rows, each where it is and by its
   * name, as `ask` asks for the selected one: the marks, not the selection,
   * are what a command over them takes.
   */
  askMarked(
    uri: string,
    space: string,
    resource: Gvr,
    objects: readonly Asked[],
    keys: readonly string[],
    basis: unknown,
  ): void {
    this.#ask(`${uri}${MARKED}`, space, resource, objects, keys, basis);
  }

  /** The keys' values for a list's marked rows. */
  marked(uri: string, keys: readonly string[]): Record<string, boolean> {
    return this.values(`${uri}${MARKED}`, keys);
  }

  /**
   * One review a namespace; each key holds where every answer for it says
   * yes, and a review that fails is asked again by the next ask. An ask of
   * one object keeps its answers for the hovered rows of the list `learns`,
   * which forgets those of another basis, and the object's own, with what they
   * told of its namespace, once a review of it fails.
   */
  #ask(
    entry: string,
    space: string,
    resource: Gvr,
    objects: readonly Asked[],
    keys: readonly string[],
    basis: unknown,
    learns?: string,
    rest = 0,
  ): void {
    // A release is no object of the cluster's API: no review names its verbs.
    if (isHelmList(resource)) return;
    if (learns !== undefined && this.#known.get(learns)?.basis !== basis)
      this.#known.set(learns, {
        basis,
        objects: new Map(),
        namespaces: new Map(),
      });
    const names = new Map<string | null, Set<string | null>>();
    for (const { namespace, name } of objects) {
      const where = names.get(namespace ?? null) ?? new Set();
      where.add(name ?? null);
      names.set(namespace ?? null, where);
    }
    const queries = [...names].map(([namespace, named]) => ({
      namespace,
      checks: [...named].flatMap((name, at) =>
        keys.flatMap((key) => {
          const access = accessOf(key, resource, name);
          // What names no object is one question for all of them.
          return access && (at === 0 || access.name !== null)
            ? [{ key, access }]
            : [];
        }),
      ),
    }));
    const asked = JSON.stringify([space, queries]);
    const list = this.#lists.get(entry);
    if (list?.asked === asked && list.basis === basis) return;
    const ask = {};
    const at = performance.now();
    this.#lists.set(entry, { asked, basis, answers: {}, ask, at });
    if (list && Object.keys(list.answers).length > 0) this.changes.emit();
    const current = () => this.#lists.get(entry)?.ask === ask;
    const asking = queries.filter(({ checks }) => checks.length > 0);
    if (asking.length === 0) return;
    const send = () => {
      Promise.all(
        asking.map(({ namespace, checks }) =>
          this.backend.invoke("access_review", {
            space,
            namespace,
            checks: checks.map(({ access }) => access),
          }),
        ),
      ).then(
        (answered) => {
          if (!current()) return;
          const answers: Record<string, boolean> = {};
          asking.forEach(({ checks }, at) => {
            checks.forEach(({ key }, index) => {
              const yes = answered[at]?.[index] ?? true;
              answers[key] = (answers[key] ?? true) && yes;
            });
          });
          this.#lists.set(entry, { asked, basis, answers, ask, at });
          const known =
            learns === undefined ? undefined : this.#known.get(learns);
          const [object] = objects;
          if (known !== undefined && known.basis === basis && object) {
            known.objects.set(objectKey(resource, object), answers);
            const namespace = object.namespace ?? null;
            known.namespaces.set(namespace, {
              ...known.namespaces.get(namespace),
              ...Object.fromEntries(
                Object.entries(answers).filter(([key]) => !key.startsWith(OWN)),
              ),
            });
          }
          this.changes.emit();
          if (Object.values(answers).includes(false)) {
            setTimeout(() => {
              if (current()) send();
            }, REFUSED_MS);
          }
        },
        (error: unknown) => {
          if (current()) {
            const answered = this.#lists.get(entry)?.answers ?? {};
            this.#lists.set(entry, {
              asked: undefined,
              basis,
              answers: {},
              ask,
              at,
            });
            const known =
              learns === undefined ? undefined : this.#known.get(learns);
            const [object] = objects;
            let forgot = false;
            if (known !== undefined && known.basis === basis && object) {
              const at = objectKey(resource, object);
              const contributed = Object.keys(known.objects.get(at) ?? {});
              forgot = known.objects.delete(at);
              const namespace = object.namespace ?? null;
              const near = known.namespaces.get(namespace);
              if (near && contributed.some((key) => key in near)) {
                known.namespaces.set(
                  namespace,
                  Object.fromEntries(
                    Object.entries(near).filter(
                      ([key]) => !contributed.includes(key),
                    ),
                  ),
                );
                forgot = true;
              }
            }
            if (Object.keys(answered).length > 0 || forgot) this.changes.emit();
          }
          this.report(error);
        },
      );
    };
    if (rest > 0 && list !== undefined && at - list.at <= rest) {
      setTimeout(() => {
        if (current()) send();
      }, rest);
    } else {
      send();
    }
  }

  closed(uri: string): void {
    this.#lists.delete(uri);
    this.#lists.delete(`${uri}${MARKED}`);
    this.#lists.delete(`${uri}${HOVERED}`);
    this.#known.delete(uri);
  }
}

/** A workload and another of its name may be of two resources. */
function objectKey(
  { group, resource }: Gvr,
  { namespace, name }: Asked,
): string {
  return JSON.stringify([group, resource, namespace ?? null, name ?? null]);
}

/**
 * What a key asks of RBAC: `resource.capability.<verb>[/<subresource>]`
 * of the list's resource, for the object `name` if one, or
 * `capability.<verb>.<plural>[.<group>][/<subresource>]` of a resource by
 * kubectl's name, as a whole; `marked.` before either asks the same.
 */
export function accessOf(
  asked: string,
  own: Gvr,
  name: string | null = null,
): Access | undefined {
  const key = asked.startsWith(OF_MARKED)
    ? asked.slice(OF_MARKED.length)
    : asked;
  if (key.startsWith(OWN)) {
    const [verb, subresource] = key.slice(OWN.length).split("/");
    if (!verb) return undefined;
    return {
      verb,
      group: own.group,
      resource: own.resource,
      subresource: subresource ?? null,
      name,
    };
  }
  if (!key.startsWith(NAMED)) return undefined;
  const rest = key.slice(NAMED.length);
  const dot = rest.indexOf(".");
  if (dot <= 0) return undefined;
  const verb = rest.slice(0, dot);
  const [named, subresource] = rest.slice(dot + 1).split("/");
  if (!named) return undefined;
  const at = named.indexOf(".");
  return {
    verb,
    group: at < 0 ? "" : named.slice(at + 1),
    resource: at < 0 ? named : named.slice(0, at),
    subresource: subresource ?? null,
    name: null,
  };
}
