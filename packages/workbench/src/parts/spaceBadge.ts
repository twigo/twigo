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

/**
 * Two letters for a space: the first of the first two words of its name, or
 * its first two, the name taken without what every context of its kind of
 * cluster shares; a name that is nothing but that keeps its letters.
 */
export function initials(name: string): string {
  const own =
    OWN_NAME.map((shared) => shared.exec(name)?.[1]).find(
      (found) => found !== undefined,
    ) ?? name;
  const words = own.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const [first = "", second] = words;
  return (
    second ? `${first.charAt(0)}${second.charAt(0)}` : first.slice(0, 2)
  ).toUpperCase();
}
