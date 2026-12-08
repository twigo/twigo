import type { Uri } from "monaco-editor/editor";

export interface Association<Schema> {
  readonly uri: string;
  readonly fileMatch: string[];
  readonly schema: Schema;
}

/**
 * The schemas that a language validates its models by, which it takes as one
 * list: the returned function sets the schema of a model, `source` naming it,
 * or drops it with `undefined`, and sends the whole list to `send`.
 */
export function associations<Schema, Sent>(
  send: (list: Association<Schema>[]) => Sent,
): (model: Uri, source: string, schema: Schema | undefined) => Sent {
  const held = new Map<string, Association<Schema>>();
  return (model, source, schema) => {
    const key = model.toString();
    if (schema === undefined) held.delete(key);
    else held.set(key, { uri: source, fileMatch: [key], schema });
    return send([...held.values()]);
  };
}
