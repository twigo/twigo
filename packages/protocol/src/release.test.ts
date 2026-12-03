import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  Overview,
  ReleaseParts,
  ReleaseValues,
  RevisionLine,
} from "./generated";
import { ReleaseView, type ReleaseAsk } from "./release";
import { createFake, drivenFrames, releaseBatch } from "./testing";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

const ref = { space: "prod-eu", namespace: "payments", name: "alpha" };
const ALL: ReleaseParts = {
  overview: true,
  values: true,
  manifest: true,
  history: true,
};
const LATEST: ReleaseAsk = { revision: null, parts: ALL };

const overview = (): Overview => ({
  header: {
    owner: null,
    node: null,
    created: null,
    generated: null,
    printed: [],
    sentence: [],
    vitals: [],
  },
  sections: [],
});

const line = (revision: number): RevisionLine => ({
  revision,
  status: "deployed",
  updated: null,
  chart: null,
  appVersion: null,
  description: null,
  rollbackOf: null,
  problem: null,
});

const VALUES: ReleaseValues = {
  user: "replicas: 2\n",
  defaults: "replicas: 1\n",
};

async function watching(ask: ReleaseAsk = LATEST) {
  const fake = createFake();
  const view = new ReleaseView(fake, drivenFrames().frames, ref, ask);
  await vi.runAllTimersAsync();
  return { fake, view, release: fake.stream("helm_release_open") };
}

test("a part stays while its revision is shown, and never stands beside another revision's", async () => {
  const { view, release } = await watching();
  release.push(
    releaseBatch({
      revision: 2,
      latest: 2,
      overview: overview(),
      values: VALUES,
      history: [line(2), line(1)],
    }),
  );
  const latest = view.getSnapshot();
  expect(latest.revision).toBe(2);
  expect(latest.values).toBe(VALUES);

  view.setAsk({ revision: null, parts: { ...ALL, values: false } });
  release.push(releaseBatch({ revision: 2, latest: 2 }));
  expect(view.getSnapshot().values).toBe(latest.values);

  view.setAsk({
    revision: 1,
    parts: { overview: true, values: false, manifest: false, history: false },
  });
  release.push(releaseBatch({ revision: 1, latest: 2, overview: overview() }));
  const pinned = view.getSnapshot();
  expect(pinned.revision).toBe(1);
  expect(pinned.overview).toBeDefined();
  expect(pinned.overview).not.toBe(latest.overview);
  expect(pinned.values).toBeUndefined();
  expect(pinned.manifest).toBeUndefined();
  expect(pinned.history).toBe(latest.history);
  expect(pinned.epoch).not.toBe(latest.epoch);
  expect(pinned.life).toBe(latest.life);
  view.close();
});

test("a release that is gone has no parts, pinned to a revision or not, and each open of a release has a life of its own", async () => {
  const gone = await watching();
  gone.release.push(
    releaseBatch({ revision: 2, overview: overview(), history: [line(2)] }),
  );
  gone.release.push(releaseBatch({ exists: false }));
  expect(gone.view.getSnapshot().exists).toBe(false);
  expect(gone.view.getSnapshot().overview).toBeUndefined();
  expect(gone.view.getSnapshot().history).toBeUndefined();
  gone.view.close();

  const pinnedGone = await watching({ revision: 3, parts: ALL });
  pinnedGone.release.push(releaseBatch({ exists: false }));
  expect(pinnedGone.view.getSnapshot().exists).toBe(false);
  expect(pinnedGone.view.getSnapshot().revision).toBeUndefined();
  expect(pinnedGone.view.getSnapshot().problem).toBeUndefined();
  pinnedGone.view.close();

  const again = await watching();
  again.release.push(releaseBatch({ revision: 2 }));
  const first = await watching();
  first.release.push(releaseBatch({ revision: 2 }));
  expect(again.view.getSnapshot().life).not.toBe(first.view.getSnapshot().life);
  again.view.close();
  first.view.close();
});
