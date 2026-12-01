import { expect, test } from "vitest";
import { applyEdit, namespaceEdit } from "./namespace";
import { parseManifest } from "./object";

function filled(text: string, namespace = "team-a"): string | undefined {
  const edit = namespaceEdit(text, namespace);
  return edit === undefined ? undefined : applyEdit(text, edit);
}

const namespaceOf = (text: string | undefined): unknown => {
  const parsed = parseManifest(text ?? "");
  return parsed.ok
    ? (parsed.object.metadata as { namespace?: unknown }).namespace
    : "unparsed";
};

test("the namespace goes in right after the name, at the indentation of metadata's keys", () => {
  expect(
    filled(
      "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fresh\n  labels:\n    a: b\ndata: {}\n",
    ),
  ).toBe(
    "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: fresh\n  namespace: team-a\n  labels:\n    a: b\ndata: {}\n",
  );
  expect(
    filled("kind: ConfigMap\nmetadata:\n    name: fresh\ndata: {}\n"),
  ).toBe(
    "kind: ConfigMap\nmetadata:\n    name: fresh\n    namespace: team-a\ndata: {}\n",
  );
});

test("the person's comments and blank lines stay where they were, a comment on the name's line too", () => {
  const text =
    "# a ConfigMap\nkind: ConfigMap  # of mine\nmetadata:\n  # first\n  labels: {a: b}\n  name: fresh   # the name\n\n  # about annotations\n  annotations: {}\n";
  expect(filled(text)).toBe(
    "# a ConfigMap\nkind: ConfigMap  # of mine\nmetadata:\n  # first\n  labels: {a: b}\n  name: fresh   # the name\n  namespace: team-a\n\n  # about annotations\n  annotations: {}\n",
  );
});

test("a name that spans lines keeps the new line after its last", () => {
  expect(filled("metadata:\n  name: |-\n    fresh\n  labels: {}\n")).toBe(
    "metadata:\n  name: |-\n    fresh\n  namespace: team-a\n  labels: {}\n",
  );
  expect(filled('metadata:\n  name: "fre\n    sh"\n  labels: {}\n')).toBe(
    'metadata:\n  name: "fre\n    sh"\n  namespace: team-a\n  labels: {}\n',
  );
});

test("a text that ends with the name gets the line after it, with or without a final line break", () => {
  expect(filled("kind: Pod\nmetadata:\n  name: fresh\n")).toBe(
    "kind: Pod\nmetadata:\n  name: fresh\n  namespace: team-a\n",
  );
  expect(filled("kind: Pod\nmetadata:\n  name: fresh")).toBe(
    "kind: Pod\nmetadata:\n  name: fresh\n  namespace: team-a",
  );
  expect(filled("kind: Pod\nmetadata:\n  name: fresh # c")).toBe(
    "kind: Pod\nmetadata:\n  name: fresh # c\n  namespace: team-a",
  );
});

test("a text with CRLF line endings gets one", () => {
  expect(
    filled("kind: Pod\r\nmetadata:\r\n  name: fresh # c\r\n  labels: {}\r\n"),
  ).toBe(
    "kind: Pod\r\nmetadata:\r\n  name: fresh # c\r\n  namespace: team-a\r\n  labels: {}\r\n",
  );
  expect(filled("kind: Pod\r\nmetadata:\r\n  name: fresh")).toBe(
    "kind: Pod\r\nmetadata:\r\n  name: fresh\r\n  namespace: team-a",
  );
});

test("a namespace that is null or empty has its value replaced, never a second key", () => {
  for (const [written, kept] of [
    ["namespace:", "namespace: team-a"],
    ["namespace: ", "namespace: team-a "],
    ["namespace:   # none", "namespace: team-a   # none"],
    ["namespace: null", "namespace: team-a"],
    ["namespace: ~  # none", "namespace: team-a  # none"],
    ['namespace: ""', "namespace: team-a"],
    ["namespace: ''", "namespace: team-a"],
  ] as const) {
    const text = `kind: Pod\nmetadata:\n  name: fresh\n  ${written}\n  labels: {}\n`;
    expect(filled(text), written).toBe(
      `kind: Pod\nmetadata:\n  name: fresh\n  ${kept}\n  labels: {}\n`,
    );
  }
  expect(
    filled("kind: Pod\nmetadata:\n  namespace: null\n  name: fresh\n"),
  ).toBe("kind: Pod\nmetadata:\n  namespace: team-a\n  name: fresh\n");
});

test("a namespace the person wrote stays, whatever it is", () => {
  for (const namespace of ["other", '"123"', "123", "true", "[a]", "{a: b}"]) {
    expect(
      namespaceEdit(
        `kind: Pod\nmetadata:\n  name: fresh\n  namespace: ${namespace}\n`,
        "team-a",
      ),
      namespace,
    ).toBeUndefined();
  }
});

test("a namespace that reads as another type is quoted, so the namespace reads back as the string", () => {
  for (const namespace of ["123", "1e3", "yes", "on", "null", "0x1f", "~"]) {
    const text = filled("kind: Pod\nmetadata:\n  name: fresh\n", namespace);
    expect(text, namespace).toContain(`namespace: "${namespace}"\n`);
    expect(namespaceOf(text), namespace).toBe(namespace);
  }
  expect(
    namespaceOf(
      filled("kind: Pod\nmetadata:\n  name: a\n  namespace:\n", "123"),
    ),
  ).toBe("123");
});

test("what is not a block metadata with a name is left to the core's refusal", () => {
  for (const text of [
    "kind: Pod\nmetadata: {name: fresh}\n",
    "kind: Pod\nmetadata:\n  labels: {}\n",
    "kind: Pod\nmetadata:\n  name:\n",
    'kind: Pod\nmetadata:\n  name: ""\n',
    "kind: Pod\nmetadata:\n  name: [fresh]\n",
    "kind: Pod\nmetadata: fresh\n",
    "kind: Pod\n",
    "metadata:\n  ? name\n  : fresh\n",
    "{kind: Pod, metadata: {name: fresh}}\n",
    "kind: Pod\nmetadata:\n  name: a\n---\nkind: Pod\nmetadata:\n  name: b\n",
    "kind: Pod\nmetadata:\n  name: [\n",
    "",
  ]) {
    expect(namespaceEdit(text, "team-a"), text).toBeUndefined();
  }
});

test("an edit that would not read back as the namespace is not offered", () => {
  expect(
    namespaceEdit(
      "kind: Pod\nmetadata:\n  name: fresh\n  namespace: !!null\n",
      "team-a",
    ),
  ).toBeUndefined();
});
