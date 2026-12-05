import type { GrantHolds, Namespaces } from "@twigo/protocol";
import { listed } from "@twigo/utils";
import type { Ask } from "./service";

function namespacesWords(namespaces: Namespaces): string {
  if (namespaces === "all") return "every namespace";
  const { only } = namespaces;
  if (only.length === 0) return "no namespace";
  return `the namespace${only.length === 1 ? "" : "s"} ${listed(only)}`;
}

export function grantLine(
  label: string,
  context: string,
  namespaces: Namespaces,
  logs: boolean,
): string {
  return `${label} reads ${context}: ${scopeLine(namespaces, logs)}; it never changes anything, though it may dry-run a change it proposes, which only you apply, and gets Secrets and Helm values masked but everything else as it is.`;
}

export function when(ms: number): string {
  return new Date(ms).toLocaleString("en-GB", {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function scopeLine(namespaces: Namespaces, logs: boolean): string {
  return `${namespacesWords(namespaces)}, ${logs ? "with the pods' logs" : "without logs"}`;
}

export function grantState(holds: GrantHolds): string | undefined {
  if (holds === "moved") return "The context moved";
  return holds === "gone" ? "The context is gone" : undefined;
}

export function unreadableLine(problem: string): string {
  return `${problem.replace(/[.\s]+$/, "")}. Every change is refused until Twigo starts again with a file it can read.`;
}

export function namespacesCell(namespaces: Namespaces): string {
  return namespaces === "all" ? "Every namespace" : namespaces.only.join(", ");
}

export function asksText(
  asks: readonly Pick<Ask, "client" | "label" | "context">[],
): string {
  const [newest] = asks;
  if (newest === undefined) return "";
  const clients = new Set(asks.map(({ client }) => client)).size;
  if (asks.length === 1) return `${newest.label} asks for ${newest.context}`;
  return clients === 1
    ? `${newest.label} asks for ${String(asks.length)} contexts`
    : `${String(clients)} agents ask`;
}

function askLine({ label, context, at }: Ask): string {
  return `${label} asked for ${context} at ${when(at)}`;
}

export function asksTooltip(asks: readonly Ask[]): string {
  const [only, second] = asks;
  const text = asksText(asks);
  if (only && !second) return `${text}: asked at ${when(only.at)}`;
  return `${text}: ${asks.map(askLine).join("; ")}`;
}

export function openedText(label: string, title: string): string {
  return `${label} opened ${title}`;
}
