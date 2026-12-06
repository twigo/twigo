import { useEffect } from "react";
import { EmptyState, Skeleton } from "@twigo/ui";
import {
  ErrorMessage,
  useChanges,
  useEditorShown,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import {
  hasStatusSubresource,
  useResources,
  type Discovery,
} from "../discovery";
import { objectQuery, useObject } from "../object/useObject";
import { parseDraftUri } from "../uri";
import { useVisible } from "../useVisible";
import { editLookup, type EditServices } from "./services";
import { YamlSurface } from "./YamlSurface";

/**
 * A `draft` editor (ARCHITECTURE 4.3): the change an agent proposed, as the
 * YAML edit the object's editor and the manifest editor already are. It
 * follows the object the proposal is of, so that a change on the server since
 * the agent read it can be kept under the proposal, and previews the proposal
 * once it is on screen.
 */
export function DraftEditor({
  uri,
  edits,
  discovery,
}: EditorProps & { edits: EditServices; discovery: Discovery }) {
  const { backend, frames, commands, editors, keys } = useWorkbench();
  const { copies, drafts, previews } = edits;
  useChanges(copies.changes);
  useChanges(drafts.changes);
  const id = parseDraftUri(uri)?.id;
  const loaded = drafts.get(uri);
  const proposal = drafts.proposal(uri);
  const copy = copies.get(uri);
  const shown = useEditorShown();
  const visible = useVisible();
  const resources = useResources(discovery, copy?.space ?? "");
  const target = proposal && !proposal.ended ? proposal.target : undefined;
  const query =
    target &&
    objectQuery(
      {
        space: copy?.space ?? "",
        gvr: target.gvr,
        ...(target.namespace !== null && { namespace: target.namespace }),
        name: target.name,
      },
      resources,
    );
  const { snapshot } = useObject(
    backend,
    frames,
    query,
    {
      overview: false,
      manifest: true,
      events: false,
      related: false,
      usage: false,
    },
    visible,
  );
  const statusLocked = hasStatusSubresource(resources, target?.gvr);
  const live = snapshot.manifest;
  useEffect(() => {
    if (live !== undefined) copies.see(uri, live, statusLocked);
  }, [copies, uri, live, statusLocked]);
  useEffect(() => {
    if (id !== undefined) void drafts.open(uri);
  }, [drafts, uri, id]);
  useEffect(() => {
    if (shown) void drafts.retry(uri);
  }, [drafts, uri, shown]);
  const name = proposal?.name;
  useEffect(() => {
    if (name !== undefined) editors.setTitle(uri, name);
  }, [editors, uri, name]);
  const ready = proposal !== undefined && !proposal.ended;
  useEffect(() => {
    if (shown && ready && drafts.takePreview(uri)) {
      void commands.execute(
        "k8s.edit.apply",
        editLookup(edits, uri, keys.lookup(null)),
        { uri },
      );
    }
  }, [shown, ready, drafts, commands, edits, keys, uri]);

  if (id === undefined)
    return <EmptyState title="Not a proposal">{uri}</EmptyState>;
  if (loaded?.state === "failed") {
    return (
      <EmptyState
        title={
          loaded.error.code === "draft.gone"
            ? "This proposal ended"
            : "Cannot open this proposal"
        }
      >
        <ErrorMessage error={loaded.error} />
      </EmptyState>
    );
  }
  if (!proposal || !copy) return <Skeleton className="m-3 h-4 w-1/2" />;

  return (
    <YamlSurface
      edits={edits}
      uri={uri}
      space={copy.space}
      text={copy.text}
      onChange={(next) => {
        previews.edited(uri);
        copies.retext(uri, next);
      }}
      statusLocked={statusLocked}
      schemaKind={proposal.kind}
      note={
        proposal.ended
          ? `The proposal by ${proposal.label} ended, so nothing here can be applied`
          : copy.text === proposal.text
            ? `Proposed by ${proposal.label}`
            : `Proposed by ${proposal.label} · you changed it`
      }
    />
  );
}
