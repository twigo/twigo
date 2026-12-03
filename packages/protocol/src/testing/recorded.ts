import type {
  ComparedRevisions,
  HelmPart,
  IpcError,
  Overview,
  ReleaseManifest,
  ReleaseValues,
  Report,
  Resource,
  RevisionLine,
  Scrubbed,
} from "../generated";
import helm from "./fixtures/helm.json";
import revealed from "./fixtures/helm-revealed.json";
import objects from "./fixtures/objects.json";
import report from "./fixtures/report.json";
import resources from "./fixtures/resources.json";

/** A context's resources as discovery lists them, recorded from a kind cluster. */
export const RESOURCES = resources as unknown as readonly Resource[];

/** The object of each kind the core described, by `pod`, `pod-crashing`, `deployment`…: its Overview, and its manifest as the JSON a view shows. */
export const OBJECTS = objects as unknown as Readonly<
  Record<keyof typeof objects, { overview: Overview; manifest: string }>
>;

export const REPORT = report as unknown as Report;

/** A revision of a recorded release, every part null for one that cannot be read. */
export interface RecordedRevision {
  readonly revision: number;
  readonly problem: IpcError | null;
  readonly overview: Overview | null;
  readonly notes: Scrubbed | null;
  readonly description: Scrubbed | null;
  readonly values: ReleaseValues | null;
  readonly manifest: ReleaseManifest | null;
  readonly line: RevisionLine;
}

/** A Helm release as the core read it from the Secrets of a kind cluster, in the namespaces `fmt-a`, `fmt-b` and `fmt-d`. */
export interface RecordedRelease {
  readonly namespace: string;
  readonly name: string;
  readonly latest: {
    readonly revision: number;
    readonly status: string;
    readonly chart: string | null;
    readonly appVersion: string | null;
    readonly lastDeployed: string | null;
    readonly problem: string | null;
  };
  readonly revisions: readonly RecordedRevision[];
  readonly compared: readonly {
    readonly from: number;
    readonly to: number;
    readonly values: ComparedRevisions;
    readonly defaults: ComparedRevisions;
    readonly manifest: ComparedRevisions;
  }[];
}

export const HELM = helm.releases as unknown as readonly RecordedRelease[];

/** What a Reveal of each part of each revision answered, by `namespace/name`, then the revision. */
export const HELM_REVEALED = revealed as unknown as Readonly<
  Record<
    string,
    Readonly<
      Record<
        string,
        readonly {
          readonly part: HelmPart;
          readonly value: string;
          readonly binary: boolean;
        }[]
      >
    >
  >
>;
