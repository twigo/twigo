import { act } from "@testing-library/react";
import {
  IpcError,
  type Forward,
  type ForwardPort,
  type ForwardPorts,
  type ModeSource,
} from "@twigo/protocol";
import type { FakeBackend } from "@twigo/protocol/testing";

export const SERVICES = { group: "", version: "v1", resource: "services" };
export const PODS = { group: "", version: "v1", resource: "pods" };
const DEPLOYMENTS = {
  group: "apps",
  version: "v1",
  resource: "deployments",
};

/** A forward as the core holds it: `auth-api:http` of the space `qa`, ready on a pod and listening on both loopbacks, unless said otherwise. */
export function forward(rest: Partial<Forward> = {}): Forward {
  return {
    id: 1,
    target: { space: "qa", gvr: SERVICES, namespace: "auth", name: "auth-api" },
    kind: "Service",
    port: 80,
    portName: "http",
    appProtocol: null,
    local: 8080,
    addresses: ["127.0.0.1", "::1"],
    state: { state: "ready" },
    pod: "auth-api-6d8b9c7f5-4tkzn",
    podPort: 8080,
    connections: 0,
    queued: 0,
    sent: 0,
    received: 0,
    failure: null,
    ...rest,
  };
}

/** The three forwards an earlier run left in `prod-eu`: restored, stopped and failed. */
export function restored(): Forward[] {
  const target = (resource: typeof DEPLOYMENTS, name: string) => ({
    space: "prod-eu",
    gvr: resource,
    namespace: "payments",
    name,
  });
  const base = {
    pod: null,
    podPort: null,
    appProtocol: null,
    portName: "http",
    port: 8080,
    kind: "Deployment",
  };
  return [
    forward({
      ...base,
      id: 1,
      target: target(DEPLOYMENTS, "payments-api"),
      local: 8081,
      state: { state: "restored" },
    }),
    forward({
      ...base,
      id: 2,
      target: target(SERVICES, "payments-gateway"),
      kind: "Service",
      port: 9090,
      portName: "metrics",
      appProtocol: "http",
      local: 9090,
      addresses: [],
      state: { state: "stopped" },
    }),
    forward({
      ...base,
      id: 3,
      target: target(DEPLOYMENTS, "payments-legacy"),
      local: 8082,
      state: {
        state: "failed",
        error: new IpcError(
          "server.not-found",
          'deployments.apps "payments-legacy" not found',
        ),
      },
    }),
  ];
}

/** What the core answers to a target's ports: `local` is where each would listen, `forward` the one that has it already. */
export function portsOf(
  kind: string,
  ports: readonly Partial<ForwardPort>[],
  defaultPort = ports[0]?.port ?? 0,
): ForwardPorts {
  return {
    kind,
    ports: ports.map((port) => ({
      port: 0,
      name: null,
      targetPort: null,
      container: null,
      appProtocol: null,
      local: port.port ?? 0,
      forward: null,
      ...port,
    })),
    default: defaultPort,
  };
}

/** `forward` as the core tells it once it is stopped. */
export function stopped(live: Forward): Forward {
  return {
    ...live,
    state: { state: "stopped" },
    pod: null,
    podPort: null,
    connections: 0,
    queued: 0,
  };
}

/**
 * The forwards the core keeps, as the webview hears of them:
 * `forwards_watch` answers `initial`, `told` says one as it now is, `stop`
 * says one stopped and `removed` says one gone, which the webview hears and
 * `get` reads back. A stop or a removal the webview sends is answered with
 * nothing: what the core does then, the test tells.
 */
export function forwarding(
  fake: FakeBackend,
  initial: readonly Forward[] = [],
) {
  const known = new Map(initial.map((each) => [each.id, each]));
  fake.reply("forwards_watch", [...initial]);
  fake.reply("forward_stop", null);
  fake.reply("forward_remove", null);
  const watch = () => fake.stream("forwards_watch");
  const told = (next: Forward): Forward => {
    known.set(next.id, next);
    act(() => {
      watch().push({ event: "changed", forward: next });
    });
    return next;
  };
  const removed = (id: number): void => {
    known.delete(id);
    act(() => {
      watch().push({ event: "removed", id });
    });
  };
  const stop = (id: number): Forward => {
    const live = known.get(id);
    if (!live) throw new Error(`no forward ${String(id)}`);
    return told(stopped(live));
  };
  return { told, stop, removed, get: (id: number) => known.get(id) };
}

export function refused(
  context: string,
  namespace: string,
  source: ModeSource = { kind: "environment", environment: "production" },
  message = `${context} is read-only`,
): IpcError {
  return new IpcError("policy.blocked", message, {
    context,
    mode: "read-only",
    source,
    class: "forward",
    reason: "mode",
    verb: "get",
    target: `pods/portforward in ${namespace}`,
  });
}
