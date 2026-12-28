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
  unsaid,
  notes,
  onOpen,
}: {
  tree: Tree;
  /** Whether the object has no namespace: it may then own objects in any, which each says. */
  clusterScoped: boolean;
  /** What is said where nobody knows what its kind owns. */
  unsaid: ReactNode;
  /** What is said of the kinds read, under them. */
  notes: ReactNode;
  onOpen: (target: ObjectRef) => void;
}) {
  const lined = useClusterLine();
  const { told, unread } = readOf(tree, lined);
  const none = tree.owned.length + told.length === 0;
  return (
    // One table, so that both lists' names start past the longest kind of either; as one grid, WebKit lays every row out again at each change.
    <div className="@container max-w-3xl">
      <table className="w-full text-left [&_tbody+tbody_th]:pt-4">
        <List title="Owners">
          {tree.owners.length === 0 ? (
            <Note>
              <None />
            </Note>
          ) : (
            tree.owners.map(({ target, controller }) => (
              <Row key={objectKey(target)} kind={target.kind}>
                <Name target={target} onOpen={onOpen} />{" "}
                {controller && (
                  <span className="text-xs text-support">controller</span>
                )}
              </Row>
            ))
          )}
        </List>
        <List title="Owns">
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
          {unread && (
            <Note>
              {lined ? (
                <p className="text-support">Not read yet.</p>
              ) : (
                <Coming />
              )}
            </Note>
          )}
          {!unread && none && <Note>{unsaid ?? <None />}</Note>}
          {tree.health_unread.length > 0 && (
            <Note>
              <div className="pt-2">{notes}</div>
            </Note>
          )}
        </List>
      </table>
    </div>
  );
}

function List({ title, children }: { title: string; children: ReactNode }) {
  return (
    <tbody aria-label={title}>
      <tr>
        <th scope="rowgroup" colSpan={3} className="pb-1">
          <h3 className="text-xs font-semibold text-support">{title}</h3>
        </th>
      </tr>
      {children}
    </tbody>
  );
}

function Note({ children }: { children: ReactNode }) {
  return (
    <tr>
      <td colSpan={3}>{children}</td>
    </tr>
  );
}

function None() {
  return <p className="text-support">None</p>;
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
    <tr className="align-baseline [&>td]:py-0.75">
      <td className="pr-3 whitespace-nowrap">
        <span
          title={kind}
          className="block max-w-[45cqw] truncate text-support"
        >
          {kind}
        </span>
      </td>
      <td colSpan={age === undefined ? 2 : 1} className="w-full max-w-0">
        <div className="flex flex-wrap items-baseline gap-x-2">{children}</div>
      </td>
      {age !== undefined && (
        <td className="pl-3 text-right text-xs whitespace-nowrap text-support tabular-nums">
          {age}
        </td>
      )}
    </tr>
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
