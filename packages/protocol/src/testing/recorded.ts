import type { Overview, Report, Resource } from "../generated";
import objects from "./fixtures/objects.json";
import report from "./fixtures/report.json";
import resources from "./fixtures/resources.json";

/** A context's resources as discovery lists them, recorded from a kind cluster. */
export const RESOURCES = resources as unknown as readonly Resource[];

/** The object of each kind the core described, by `pod`, `pod-crashing`, `deployment`…: its Overview, and its manifest as the JSON a view shows. */
export const OBJECTS = objects as unknown as Readonly<
  Record<string, { overview: Overview; manifest: string }>
>;

/** The report the core renders from a recorded log. */
export const REPORT = report as unknown as Report;
