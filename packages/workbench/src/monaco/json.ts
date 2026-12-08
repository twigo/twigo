import { jsonDefaults } from "monaco-editor/languages/features/json/register";
import { associations, type Association } from "./associations";

/**
 * The JSON language reads JSONC, which the settings files are, so comments
 * and trailing commas raise nothing. The schemas it validates by are those of
 * the models that have one, `source` naming each. Each call stops the
 * language's worker, so it is for a model's making and not for a view's.
 */
export const setJsonSchema = associations((schemas: Association<object>[]) => {
  jsonDefaults.setDiagnosticsOptions({
    validate: true,
    allowComments: true,
    comments: "ignore",
    trailingCommas: "ignore",
    schemas,
  });
});
