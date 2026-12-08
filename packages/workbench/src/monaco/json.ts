import { jsonDefaults } from "monaco-editor/languages/features/json/register";
import type { Uri } from "monaco-editor/editor";

interface Association {
  readonly uri: string;
  readonly fileMatch: string[];
  readonly schema: object;
}

const schemas = new Map<string, Association>();

/**
 * The JSON language reads JSONC, which the settings files are, so comments
 * and trailing commas raise nothing. The schemas it validates by are those of
 * the models that have one, `source` naming each.
 */
export function setJsonSchema(
  model: Uri,
  source: string,
  schema: object | undefined,
): void {
  const key = model.toString();
  if (schema === undefined) schemas.delete(key);
  else schemas.set(key, { uri: source, fileMatch: [key], schema });
  jsonDefaults.setDiagnosticsOptions({
    validate: true,
    allowComments: true,
    comments: "ignore",
    trailingCommas: "ignore",
    schemas: [...schemas.values()],
  });
}
