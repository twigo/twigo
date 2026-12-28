import type { ReactNode } from "react";
import type { ObjectRef, OwnedObject, Tree } from "@twigo/protocol";
import { LinkButton, StatusLabel } from "@twigo/ui";
import { ErrorMessage, useClusterLine } from "@twigo/workbench";
import { CAPTIONS, HEALTH_TONE } from "../../list/items";
import { Coming } from "../Coming";
import { Age } from "../values";
import { Cut } from "./Cut";
import { byKind, objectKey } from "./model";
import { readOf } from "./read";

/** The tree as plain rows: the owners, then all the object owns by kind. */
export function TreeList({
  tree,
  clusterScoped,
  notes,
  onOpen,
}: {
  tree: Tree;
  /** Whether the object has no namespace: it may then own objects in any, which each says. */
  clusterScoped: boolean;
  /** What is said of the kinds read, under them. */
  notes: ReactNode;
  onOpen: (target: ObjectRef) => void;
}) {
  const lined = useClusterLine();
  const { told, unread } = readOf(tree, lined);
  const none = tree.owned.length + told.length === 0;
  return (
    // One grid, so that both lists' names start past the longest kind of either.
    <div className="grid max-w-3xl grid-cols-[fit-content(45%)_minmax(0,1fr)_auto] gap-x-3 gap-y-4">
      <List title="Owners">
        {tree.owners.length === 0 ? (
          <None />
        ) : (
          <Rows>
            {tree.owners.map(({ target, controller }) => (
              <Row key={objectKey(target)} kind={target.kind}>
                <Name target={target} onOpen={onOpen} />{" "}
                {controller && (
                  <span className="text-xs text-support">controller</span>
                )}
              </Row>
            ))}
          </Rows>
        )}
      </List>
      <List title="Owns">
        {!none && (
          <Rows>
            {byKind(tree.owned).map((owned) => (
              <Row
                key={owned.uid}
                kind={owned.target.kind}
                age={<Age at={owned.created} />}
              >
                <span className="flex min-w-0 grow items-baseline gap-x-2">
                  <Name target={owned.target} onOpen={onOpen} />{" "}
                  {clusterScoped && owned.target.namespace !== null && (
                    <span className="min-w-0 text-support">
                      <Cut text={owned.target.namespace} />
                    </span>
                  )}
                </span>{" "}
                <State owned={owned} />
              </Row>
            ))}
            {told.map(({ group, kind, error }) => (
              <Row key={`${group}/${kind}`} kind={kind}>
                <span className="text-error">
                  <ErrorMessage error={error} />
                </span>
              </Row>
            ))}
          </Rows>
        )}
        {unread && (
          <div className="col-span-full">
            {lined ? <p className="text-support">Not read yet.</p> : <Coming />}
          </div>
        )}
        {!unread && none && <None />}
        {tree.health_unread.length > 0 && (
          <div className="col-span-full mt-2">{notes}</div>
        )}
      </List>
    </div>
  );
}

function List({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section
      aria-label={title}
      className="col-span-full grid grid-cols-subgrid content-start"
    >
      <h3 className="col-span-full mb-1 text-xs font-semibold text-support">
        {title}
      </h3>
      {children}
    </section>
  );
}

function None() {
  return <p className="col-span-full text-support">None</p>;
}

function Rows({ children }: { children: ReactNode }) {
  return <ul className="col-span-full grid grid-cols-subgrid">{children}</ul>;
}

function Row({
  kind,
  age,
  children,
}: {
  kind: string;
  age?: ReactNode;
  children: ReactNode;
}) {
  return (
    <li className="col-span-full grid grid-cols-subgrid items-baseline">
      <span title={kind} className="truncate text-support">
        {kind}
      </span>{" "}
      <span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
        {children}
      </span>{" "}
      {age !== undefined && (
        <span className="text-right text-xs text-support tabular-nums">
          {age}
        </span>
      )}
    </li>
  );
}

function Name({
  target,
  onOpen,
}: {
  target: ObjectRef;
  onOpen: (target: ObjectRef) => void;
}) {
  return (
    <LinkButton
      onClick={() => {
        onOpen(target);
      }}
      title={target.name}
      className="ident block max-w-full"
    >
      <Cut text={target.name} />
    </LinkButton>
  );
}

/** Its state as its list says it: at the end of its name's line, or under the name. */
function State({ owned: { health, status } }: { owned: OwnedObject }) {
  const word = status ?? (health && CAPTIONS[health]);
  return (
    word && (
      <span className="flex min-w-24 items-baseline text-xs text-support">
        {health ? (
          // Centred, its dot would give the row the dot's bottom for a baseline.
          <StatusLabel tone={HEALTH_TONE[health]} className="items-baseline">
            {word}
          </StatusLabel>
        ) : (
          <span className="truncate">{word}</span>
        )}
      </span>
    )
  );
}
