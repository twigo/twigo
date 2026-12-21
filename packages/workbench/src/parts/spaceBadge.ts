/**
 * What every context of a kind of cluster shares in its name, before the
 * cluster's own: the `kind-` and `kwok-` prefixes of their tools, an EKS
 * cluster's ARN, which `aws eks update-kubeconfig` names the context by, and
 * a GKE context's project and location, `gke_<project>_<location>_<cluster>`
 * as `gcloud container clusters get-credentials` writes it.
 */
const OWN_NAME = [
  /^(?:kind|kwok)-(.+)$/,
  /^arn:aws[a-z-]*:eks:[a-z0-9-]+:\d{12}:cluster\/(.+)$/,
  /^gke_[^_]+_[^_]+_(.+)$/,
];

const lettersOf = (text: string): string => {
  const [first = "", second] = text.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  return (
    second ? `${first.charAt(0)}${second.charAt(0)}` : first.slice(0, 2)
  ).toUpperCase();
};

const ownPart = (name: string): string | undefined =>
  OWN_NAME.map((shared) => shared.exec(name)?.[1]).find(
    (found) => found !== undefined,
  );

/** A cluster's name without what every context of its kind shares, as its row in the side bar says it. */
export const ownName = (name: string): string => ownPart(name) ?? name;

/**
 * Two letters for a space: the first of the first two words of its name, or
 * its first two, the name taken without what every context of its kind of
 * cluster shares; a name that is nothing but that, or whose own part gives
 * fewer than two, keeps the letters of the whole name.
 */
export function initials(name: string): string {
  const own = ownPart(name);
  const letters = own === undefined ? "" : lettersOf(own);
  return letters.length < 2 ? lettersOf(name) : letters;
}
