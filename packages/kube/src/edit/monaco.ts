import "monaco-editor/languages/definitions/yaml/register";
import { configureMonacoYaml, type SchemasSettings } from "monaco-yaml";
import YamlWorker from "monaco-yaml/yaml.worker?worker";
import {
  editor,
  KeyCode,
  languages,
  MarkerSeverity,
  textOptions,
  Uri,
} from "@twigo/workbench/monaco";
import "./monaco.css";

/**
 * What monaco-worker-manager asks `editor.createWebWorker` for, on Monaco's
 * worker API of 0.56 and later: the options of the old one, `createData`
 * among them, become a worker that has been sent `createData` after the
 * message Monaco's own `internal/common/workers` sends first, which a worker
 * made with `initialize` reads as the one that starts it.
 */
function createWebWorker<T extends object>({
  createData,
}: {
  readonly createData: unknown;
}): editor.MonacoWebWorker<T> {
  const worker = new YamlWorker();
  worker.postMessage("ignore");
  worker.postMessage(createData);
  return editor.createWebWorker<T>({ worker });
}

/**
 * The YAML language on the workbench's Monaco (ARCHITECTURE 4.6): monaco-yaml
 * configured once with the dialect kubectl reads. The schemas it validates by
 * are those of the models that have one.
 */
const yaml = configureMonacoYaml(
  // @todo: drop `createWebWorker` above and pass `editor` as it is once
  // monaco-worker-manager, which monaco-yaml asks for its worker, speaks
  // Monaco's worker API of 0.56 and later: its `createWebWorker({ moduleId,
  // label, createData })` is the API of 0.55 and before, and 2.0.1 is the
  // latest.
  { editor: { ...editor, createWebWorker }, languages, Uri },
  {
    yamlVersion: "1.1",
    format: { enable: false },
    schemas: [],
  },
);

const schemas = new Map<string, SchemasSettings>();

export function setSchema(
  model: Uri,
  source: string,
  schema: SchemasSettings["schema"] | undefined,
): Promise<undefined> {
  const key = model.toString();
  if (schema === undefined) schemas.delete(key);
  else schemas.set(key, { fileMatch: [key], uri: source, schema });
  return yaml.update({ schemas: [...schemas.values()] });
}

export { editor, KeyCode, MarkerSeverity, textOptions, Uri };
