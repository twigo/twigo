import { isMap, isNode, isScalar, parseAllDocuments, type YAMLMap } from "yaml";
import { parseManifest, READING, yamlOfObject } from "./object";

/** A replacement of `text.slice(from, to)`. */
export interface TextEdit {
  readonly from: number;
  readonly to: number;
  readonly text: string;
}

export function applyEdit(text: string, { from, to, text: put }: TextEdit) {
  return text.slice(0, from) + put + text.slice(to);
}

const pairOf = (map: YAMLMap, key: string) =>
  map.items.find((pair) => isScalar(pair.key) && pair.key.value === key);

/**
 * The edit that gives a manifest `namespace` as its `metadata.namespace`, or
 * none where the manifest is not for it to fill: one that does not parse, has
 * no `metadata.name` (the core refuses it first) or a flow-style `metadata`,
 * or names a namespace, which is the person's whatever it is.
 *
 * A key that is missing, null or `""` is what the core reads as no namespace.
 * A missing one goes in right after `name`, as kubectl writes them, at its
 * indentation and in the text's line ending; one that is there has its value
 * replaced, as a second `namespace` key would not parse. The text elsewhere is
 * the person's, byte for byte.
 */
export function namespaceEdit(
  text: string,
  namespace: string,
): TextEdit | undefined {
  const parsed = parseManifest(text);
  if (!parsed.ok) return undefined;
  const { metadata } = parsed.object as {
    metadata?: { name?: unknown; namespace?: unknown } | null;
  };
  const named = metadata?.namespace;
  if (
    typeof metadata?.name !== "string" ||
    metadata.name === "" ||
    (named !== undefined && named !== null && named !== "")
  ) {
    return undefined;
  }
  const root = parseAllDocuments(text, READING)[0]?.contents;
  const block = isMap(root) ? pairOf(root, "metadata")?.value : undefined;
  if (!isMap(block) || block.flow) return undefined;
  // `yamlOfObject` quotes what would read back as another type: `123`, `yes`, `null`.
  const scalar = yamlOfObject(namespace).trimEnd();
  const edit = fill(text, block, scalar);
  if (edit === undefined) return undefined;
  const read = parseManifest(applyEdit(text, edit));
  return read.ok &&
    (read.object.metadata as { namespace?: unknown }).namespace === namespace
    ? edit
    : undefined;
}

function fill(
  text: string,
  metadata: YAMLMap,
  scalar: string,
): TextEdit | undefined {
  const present = pairOf(metadata, "namespace");
  if (present) {
    const { key, value } = present;
    if (!isScalar(key) || !isScalar(value) || !key.range || !value.range)
      return undefined;
    const [start, end] = value.range;
    if (start < end) return { from: start, to: end, text: scalar };
    const colon = text.indexOf(":", key.range[1]) + 1;
    return { from: colon, to: colon, text: ` ${scalar}` };
  }
  const name = pairOf(metadata, "name");
  if (!name || !isScalar(name.key) || !name.key.range) return undefined;
  const { value } = name;
  if (!isNode(value) || !value.range) return undefined;
  const lineStart = text.lastIndexOf("\n", name.key.range[0] - 1) + 1;
  const indent = text.slice(lineStart, name.key.range[0]);
  if (!/^ *$/.test(indent)) return undefined;
  const line = `${indent}namespace: ${scalar}`;
  const eol = text.includes("\r\n") ? "\r\n" : "\n";
  // A block scalar's range ends after its last line break, which this line must not skip.
  const end = text.indexOf("\n", value.range[1] - 1);
  return end < 0
    ? { from: text.length, to: text.length, text: `${eol}${line}` }
    : { from: end + 1, to: end + 1, text: `${line}${eol}` };
}
