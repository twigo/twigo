import { expect, test } from "vitest";
import type { ContextAccess, Environment, Friction, Mode } from "../generated";
import CASES from "../friction-cases.json";
import { covers, frictionOf, type Risk } from "./bus";

interface Held {
  mode: Mode;
  environment?: Environment;
  source?: string;
  unlocked?: boolean;
}

function accessOf({
  mode,
  environment,
  source,
  unlocked,
}: Held): ContextAccess {
  return {
    mode,
    source:
      source === undefined
        ? { kind: "user", overrides: null }
        : source === "unmarked" || source === "kubeconfig"
          ? { kind: source }
          : { kind: "environment", environment: source as Environment },
    environment: environment ?? null,
    unlockedUntil: unlocked === true ? 1 : null,
  };
}

function riskOf(risk: { kind: string }): Risk {
  if (risk.kind !== "protection") return risk as Risk;
  const { steps } = risk as { kind: string; steps: { from: Held; to: Held }[] };
  return {
    kind: "protection",
    steps: steps.map(({ from, to }) => ({
      from: accessOf(from),
      to: accessOf(to),
    })),
  };
}

test("friction is what the shared cases say", () => {
  expect(
    CASES.friction.map(({ name, risk, context, access }) => [
      name,
      frictionOf(riskOf(risk), context, accessOf(access as Held)),
    ]),
  ).toEqual(CASES.friction.map(({ name, expect }) => [name, expect]));
});

test("a plan covers the friction the mode asks now as the shared cases say", () => {
  expect(
    CASES.covers.map(({ name, planned, now }) => [
      name,
      covers(planned as Friction, now as Friction),
    ]),
  ).toEqual(CASES.covers.map(({ name, covers: wanted }) => [name, wanted]));
});
