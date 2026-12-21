import { expect, test } from "vitest";
import { initials, ownName } from "./spaceBadge";

const EKS = (name: string, partition = "aws") =>
  `arn:${partition}:eks:eu-west-1:123456789012:cluster/${name}`;

test.each([
  ["prod-eu", "PE"],
  ["staging", "ST"],
  ["dev+qa", "DQ"],
  ["кластер", "КЛ"],
  ["kind-prod-eu", "PE"],
  ["kind-dev", "DE"],
  ["kwok-staging", "ST"],
  [EKS("prod-eu"), "PE"],
  [EKS("prod_eu", "aws-us-gov"), "PE"],
  [EKS("staging", "aws-cn"), "ST"],
  ["gke_acme-prod_europe-west1-b_prod-eu", "PE"],
  ["gke_acme.example:prod_europe-west1_staging", "ST"],
  ["kind-", "KI"],
  ["kwok-", "KW"],
  [EKS(""), "AA"],
  ["gke_acme_europe-west1_", "GA"],
  ["kind", "KI"],
  ["kind--", "KI"],
  ["kind-_", "KI"],
  ["gke_proj_europe-west1_-", "GP"],
  ["kind-1", "K1"],
  ["kind-a", "KA"],
  ["kwok-x", "KX"],
  [EKS("x"), "AA"],
])("%s is %s", (name, letters) => {
  expect(initials(name)).toBe(letters);
});

test.each([
  ["kind", ["kind-prod-eu", "kind-prod-us", "kind-dev"]],
  ["kwok", ["kwok-prod-eu", "kwok-prod-us", "kwok-dev"]],
  ["EKS", [EKS("prod-eu"), EKS("prod-us"), EKS("dev")]],
  [
    "GKE",
    [
      "gke_acme_europe-west1_prod-eu",
      "gke_acme_europe-west1_prod-us",
      "gke_acme_europe-west1_dev",
    ],
  ],
])(
  "two contexts of one kind of cluster, %s, do not share their letters",
  (_, names) => {
    const letters = names.map(initials);
    expect(new Set(letters).size).toBe(names.length);
  },
);

test.each([
  ["kind-prod-eu", "prod-eu"],
  [EKS("prod-eu"), "prod-eu"],
  ["gke_acme-prod_europe-west1-b_prod-eu", "prod-eu"],
  ["prod-eu", "prod-eu"],
  ["kind-", "kind-"],
])("%s is called %s in a row", (name, shown) => {
  expect(ownName(name)).toBe(shown);
});
