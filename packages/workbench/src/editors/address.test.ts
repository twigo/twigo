import { expect, test } from "vitest";
import { formatAddress, parseAddress, type Address } from "./address";

function rest(path: string[], query = "") {
  return { path, query: new URLSearchParams(query) };
}

function plain(address: Address | undefined) {
  return (
    address && {
      ...address,
      rest: {
        path: address.rest.path,
        query: Object.fromEntries(address.rest.query),
      },
    }
  );
}

test("an address bound to a space carries the space percent-encoded in its authority", () => {
  const arn = "arn:aws:eks:eu-west-1:111122223333:cluster/prod";
  const address: Address = {
    space: arn,
    kind: "object",
    rest: rest(["", "v1", "pods", "payments", "api-0"]),
  };
  const text = formatAddress(address);
  expect(text).toBe(
    "twigo://arn%3Aaws%3Aeks%3Aeu-west-1%3A111122223333%3Acluster%2Fprod/object//v1/pods/payments/api-0",
  );
  expect(plain(parseAddress(text))).toEqual(plain(address));
});

test("a query and a path segment that holds a slash survive a round trip", () => {
  const address: Address = {
    space: "prod",
    kind: "list",
    rest: rest(["v1", "pods"], "ns=a%2Cb&q=x+y"),
  };
  const text = formatAddress(address);
  expect(text).toBe("twigo://prod/list/v1/pods?ns=a%2Cb&q=x+y");
  expect(parseAddress(text)?.rest.query.get("q")).toBe("x y");
  expect(
    parseAddress(
      formatAddress({ space: "p", kind: "object", rest: rest(["a/b", ""]) }),
    )?.rest.path,
  ).toEqual(["a/b", ""]);
});

test("an app page has an empty authority and no space", () => {
  const text = formatAddress({
    kind: "extension",
    rest: rest(["acme.tools"]),
  });
  expect(text).toBe("twigo:///extension/acme.tools");
  expect(plain(parseAddress(text))).toEqual({
    kind: "extension",
    rest: { path: ["acme.tools"], query: {} },
  });
  expect(parseAddress("twigo:///settings")?.kind).toBe("settings");
  expect(parseAddress("twigo:///keybindings")?.kind).toBe("keybindings");
  expect(parseAddress("twigo:///agents")?.kind).toBe("agents");
});

test("a shared link names a cluster and a context hint beside its kind's rest, and has no space", () => {
  const text = formatAddress({
    kind: "list",
    rest: rest(["v1", "pods"], "ns=shop"),
    shared: { cluster: "https://api.example.com:6443", context: "prod" },
  });
  expect(text).toBe(
    "twigo:///share/list/v1/pods?ns=shop&cluster=https%3A%2F%2Fapi.example.com%3A6443&context=prod",
  );
  expect(plain(parseAddress(text))).toEqual({
    kind: "list",
    rest: { path: ["v1", "pods"], query: { ns: "shop" } },
    shared: { cluster: "https://api.example.com:6443", context: "prod" },
  });
  expect(
    parseAddress("twigo:///share/helm-list?cluster=https%3A%2F%2Fc")?.shared,
  ).toEqual({ cluster: "https://c" });
});

test("what is not an address of this shape does not parse", () => {
  for (const text of [
    "k8s://prod//v1/pods/shop/api",
    "https://prod/object/a",
    "twigo:prod/object/a",
    "twigo://prod",
    "twigo://prod/",
    "twigo://prod//object",
    "twigo://prod/Object/a",
    "twigo://prod/object/a#top",
    "twigo://prod/object/%E0%A4%A",
    "twigo://pr%E0%A4%A/object/a",
    "twigo://prod:6443/object/a",
    "twigo://prod?x/object/a",
    "twigo:///object/a",
    "twigo:///terminal/1",
    "twigo:///",
  ]) {
    expect(parseAddress(text), text).toBeUndefined();
  }
});

test("share is no kind, and the app's pages are bound to no space", () => {
  for (const text of [
    "twigo://prod/share/object/a",
    "twigo://prod/settings",
    "twigo://prod/extension/acme",
    "twigo:///share",
    "twigo:///share/object/a",
    "twigo:///share/object/a?context=prod",
    "twigo:///share/share/object/a?cluster=https%3A%2F%2Fc",
    "twigo:///share/settings?cluster=https%3A%2F%2Fc",
    "twigo:///share/?cluster=https%3A%2F%2Fc",
  ]) {
    expect(parseAddress(text), text).toBeUndefined();
  }
});

test.each(["helm-", "-helm", "helm--list", "helmList", "helm_list", "2list"])(
  "%s is no kind of an address, bound to a space or shared",
  (kind) => {
    expect(parseAddress(`twigo://prod/${kind}/x`)).toBeUndefined();
    expect(
      parseAddress(
        `twigo:///share/${kind}/x?cluster=https%3A%2F%2Fapi.example.com`,
      ),
    ).toBeUndefined();
    expect(parseAddress("twigo://prod/helm-list/x")?.kind).toBe("helm-list");
  },
);
