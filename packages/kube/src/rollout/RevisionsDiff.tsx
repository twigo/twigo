import { lazy, Suspense, useEffect, useMemo, useState } from "react";
import { GitCompare } from "lucide-react";
import {
  toIpcError,
  type ComparedTemplates,
  type History,
  type IpcError,
} from "@twigo/protocol";
import { Banner, EmptyState, Skeleton } from "@twigo/ui";
import { ErrorMessage, useWorkbench } from "@twigo/workbench";
import { yamlOfObject } from "../edit/object";
import { parseObjectUri } from "../uri";
import { workloadOf } from "./workload";

const DiffView = lazy(() => import("../edit/DiffView"));

type Answer =
  | {
      readonly templates: ComparedTemplates;
      readonly history: History;
    }
  | { readonly error: IpcError };

/** Two revisions' pod templates, as a rollback would write them, read once; named by number while the workload still lists them. */
export function RevisionsDiff({
  editor,
  from,
  to,
}: {
  editor: string;
  from: string;
  to: string;
}) {
  const { backend } = useWorkbench();
  const workload = useMemo(() => workloadOf(editor), [editor]);
  const [answer, setAnswer] = useState<Answer>();
  useEffect(() => {
    if (!workload) return;
    let live = true;
    Promise.all([
      backend.invoke("revisions_compare", { ...workload, from, to }),
      backend.invoke("revisions_get", workload),
    ]).then(
      ([templates, history]) => {
        if (live) setAnswer({ templates, history });
      },
      (error: unknown) => {
        if (live) setAnswer({ error: toIpcError(error) });
      },
    );
    return () => {
      live = false;
    };
  }, [backend, workload, from, to]);
  const texts = useMemo(
    () =>
      answer && "templates" in answer
        ? {
            from: yamlOfObject(answer.templates.from),
            to: yamlOfObject(answer.templates.to),
          }
        : undefined,
    [answer],
  );
  const name = parseObjectUri(editor)?.name ?? editor;
  const numbered = (revision: string) => {
    const found =
      answer && "history" in answer
        ? answer.history.revisions.find((each) => each.name === revision)
        : undefined;
    return found ? `revision ${String(found.number)}` : revision;
  };
  const [older, newer] = [numbered(from), numbered(to)];
  return (
    <div className="flex h-full min-h-0 flex-col bg-editor">
      <Banner
        tone="info"
        icon={GitCompare}
        title={`${name}: ${older} and ${newer}`}
      >
        Their pod templates, as a rollback would write them.
      </Banner>
      <div className="min-h-0 flex-1">
        {texts ? (
          <Suspense fallback={<Skeleton className="m-3 h-4 w-1/2" />}>
            <DiffView
              original={texts.from}
              modified={texts.to}
              originalLabel={`${name} ${older}`}
              modifiedLabel={`${name} ${newer}`}
              collapseUnchanged
            />
          </Suspense>
        ) : answer && "error" in answer ? (
          <EmptyState icon={GitCompare} title="Nothing to compare">
            <ErrorMessage error={answer.error} />
          </EmptyState>
        ) : (
          <Skeleton className="m-3 h-4 w-1/2" />
        )}
      </div>
    </div>
  );
}
