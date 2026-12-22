import { useEffect, useMemo } from "react";
import { useChanges } from "@twigo/workbench";
import type { ObjectProblem } from "../viewProblem";
import { kindOf, resourceVersionOf, yamlOfJson } from "./object";
import type { EditServices } from "./services";
import { YamlSurface } from "./YamlSurface";

/**
 * The YAML tab of an object's editor (ARCHITECTURE 4.3): the live object's
 * text until the person changes it, then a working copy that the live
 * object does not overwrite, and once it is applied that text again until
 * the live object shows the change.
 */
export function YamlTab({
  edits,
  uri,
  space,
  json,
  statusLocked,
  away = false,
  problem,
  onReopen,
}: {
  edits: EditServices;
  uri: string;
  space: string;
  json: string;
  statusLocked: boolean;
  /** The object is not there to follow: `json` is then the one the edit was based on. */
  away?: boolean;
  /** Why it is not there, unless it has yet to come. */
  problem?: ObjectProblem | undefined;
  onReopen?: (() => void) | undefined;
}) {
  const { copies, previews } = edits;
  useChanges(copies.changes);
  const live = useMemo(() => yamlOfJson(json), [json]);
  const kind = useMemo(() => kindOf(JSON.parse(json)), [json]);
  const text = copies.get(uri)?.text ?? copies.held(uri) ?? live;
  useEffect(() => {
    if (!away) copies.see(uri, json, statusLocked);
  }, [copies, uri, json, statusLocked, away]);

  return (
    <YamlSurface
      edits={edits}
      uri={uri}
      space={space}
      text={text}
      onChange={(next) => {
        previews.edited(uri);
        copies.edit(uri, next, {
          space,
          base: json,
          lock: resourceVersionOf(json) ?? "",
        });
      }}
      statusLocked={statusLocked}
      // A kind's schema is asked for once, so not of a cluster that has yet to answer.
      schemaKind={away && !problem ? undefined : kind}
      {...(problem && { gone: problem })}
      onReopen={onReopen}
      note={
        copies.get(uri)
          ? "Edited, not applied"
          : copies.held(uri) === undefined
            ? "In sync with the cluster"
            : "Applied, waiting for the cluster's copy"
      }
    />
  );
}
