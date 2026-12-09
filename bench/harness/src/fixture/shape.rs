//! The shape of the fixture, a pure function of its pod count: which Deployments exist in which
//! namespaces, how many replicas each holds, and which namespaces each reader may see.

use std::collections::BTreeMap;
use std::ops::Range;

pub const SIZES: [u32; 3] = [5_000, 20_000, 50_000];
pub const NAMESPACES: usize = 400;
/// The pods the churn restarts, whatever the size.
pub const HOT: u32 = 5_000;
const HOT_REPLICAS: u32 = 625;
const BIG: Range<usize> = 0..8;
const MEDIUM: Range<usize> = 8..40;
const SMALL: Range<usize> = 40..NAMESPACES;
/// How the cold pods divide among big, medium and small namespaces.
const SPLIT: [u32; 3] = [19, 16, 10];
const READERS: [usize; 3] = [30, 100, 300];
/// A block of `interleaved` holds one big namespace, four medium ones and 45 small ones.
const BLOCK: usize = 50;
const MEDIUM_EVERY: usize = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Big,
    Medium,
    Small,
}

impl Tier {
    pub fn of(namespace: usize) -> Self {
        if BIG.contains(&namespace) {
            Tier::Big
        } else if MEDIUM.contains(&namespace) {
            Tier::Medium
        } else {
            Tier::Small
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tier::Big => "big",
            Tier::Medium => "medium",
            Tier::Small => "small",
        }
    }
}

pub fn namespace_name(index: usize) -> String {
    format!("scale-{index:03}")
}

pub struct Workload {
    pub namespace: usize,
    pub name: String,
    pub replicas: u32,
    pub hot: bool,
    /// Its place among the Deployments of the largest size, the same at every size, so that
    /// what varies with it stays put when the cluster is resized.
    pub ordinal: usize,
}

/// A ServiceAccount of `bench-readers` and the namespaces it may read pods in.
pub struct Reader {
    pub name: String,
    pub namespaces: Vec<usize>,
}

pub struct Shape {
    pub pods: u32,
    pub workloads: Vec<Workload>,
    pub readers: Vec<Reader>,
}

impl Shape {
    pub fn new(pods: u32) -> Result<Self, String> {
        if !SIZES.contains(&pods) {
            return Err(format!("--pods takes 5000, 20000 or 50000, not {pods}"));
        }
        let mut workloads: Vec<Workload> = BIG
            .map(|namespace| Workload {
                namespace,
                name: format!("hot-{namespace}"),
                replicas: HOT_REPLICAS,
                hot: true,
                ordinal: namespace,
            })
            .collect();
        if pods > HOT {
            let (cold, largest) = (cold(pods), cold(SIZES[SIZES.len() - 1]));
            for namespace in 0..NAMESPACES {
                let sizes = deployment_sizes(largest[namespace]);
                let spare = cold[namespace] - sizes.len() as u32;
                let weights: Vec<u32> = sizes.iter().map(|size| size - 1).collect();
                for (index, extra) in apportion(spare, &weights).into_iter().enumerate() {
                    workloads.push(Workload {
                        namespace,
                        name: format!("cold-{namespace:03}-{index}"),
                        replicas: 1 + extra,
                        hot: false,
                        ordinal: workloads.len(),
                    });
                }
            }
        }
        let order = interleaved();
        let readers = READERS
            .iter()
            .map(|&count| Reader {
                name: format!("reader-{count}"),
                namespaces: order[..count].to_vec(),
            })
            .collect();
        Ok(Self {
            pods,
            workloads,
            readers,
        })
    }

    /// The RoleBindings that give the readers their namespaces: each namespace that a reader may
    /// see, with the readers whose set holds it.
    pub fn bindings(&self) -> BTreeMap<usize, Vec<&str>> {
        let mut bindings: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
        for reader in &self.readers {
            for &namespace in &reader.namespaces {
                bindings.entry(namespace).or_default().push(&reader.name);
            }
        }
        bindings
    }
}

/// The cold pods of every namespace at `pods`, in the namespaces' order.
fn cold(pods: u32) -> Vec<u32> {
    apportion(pods - HOT, &SPLIT)
        .into_iter()
        .zip([BIG, MEDIUM, SMALL])
        .flat_map(|(tier, namespaces)| apportion(tier, &vec![1; namespaces.len()]))
        .collect()
}

/// How a namespace's cold pods at the largest size divide into Deployments, as in clusterloader2's
/// load test: a quarter of them in Deployments of up to 250, a quarter in Deployments of up to 30
/// and the rest in Deployments of 5, the last of each kind taking what is left.
fn deployment_sizes(cold: u32) -> Vec<u32> {
    let quarter = cold / 4;
    [(quarter, 250), (quarter, 30), (cold - 2 * quarter, 5)]
        .into_iter()
        .flat_map(|(pods, size)| (0..pods.div_ceil(size)).map(move |i| size.min(pods - i * size)))
        .collect()
}

/// `total` divided in proportion to `weights` in whole numbers that add up to it: each takes the
/// floor of its share, and those with the largest remainders, the first of equals, one more.
fn apportion(total: u32, weights: &[u32]) -> Vec<u32> {
    let sum: u64 = weights.iter().map(|&weight| u64::from(weight)).sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let scaled = |weight: u32| u64::from(total) * u64::from(weight);
    let mut shares: Vec<u32> = weights
        .iter()
        .map(|&weight| u32::try_from(scaled(weight) / sum).expect("a share is at most the total"))
        .collect();
    let left = total - shares.iter().sum::<u32>();
    let mut by_remainder: Vec<usize> = (0..weights.len()).collect();
    by_remainder.sort_by_key(|&i| std::cmp::Reverse(scaled(weights[i]) % sum));
    for &i in by_remainder.iter().take(left as usize) {
        shares[i] += 1;
    }
    shares
}

/// Every namespace once, in blocks that each begin with a big namespace and spread their four
/// medium ones, so that a prefix of any length holds the tiers about as 1 : 4 : 45, and the
/// prefixes of 50 and its multiples exactly.
fn interleaved() -> Vec<usize> {
    let mut order = Vec::with_capacity(NAMESPACES);
    for block in 0..BIG.len() {
        let medium = MEDIUM.start + (MEDIUM.len() / BIG.len()) * block;
        let small = SMALL.start + (SMALL.len() / BIG.len()) * block;
        let (mut mediums, mut smalls) = (0, 0);
        for place in 0..BLOCK {
            order.push(if place == 0 {
                BIG.start + block
            } else if place % MEDIUM_EVERY == 1 {
                mediums += 1;
                medium + mediums - 1
            } else {
                smalls += 1;
                small + smalls - 1
            });
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn shapes() -> impl Iterator<Item = Shape> {
        SIZES.into_iter().map(|pods| Shape::new(pods).unwrap())
    }

    fn pods_in(shape: &Shape, namespace: usize) -> u32 {
        shape
            .workloads
            .iter()
            .filter(|workload| workload.namespace == namespace)
            .map(|workload| workload.replicas)
            .sum()
    }

    #[test]
    fn replicas_add_up_to_the_pod_count_with_the_hot_set_fixed() {
        for shape in shapes() {
            let all: u32 = shape.workloads.iter().map(|w| w.replicas).sum();
            let hot: u32 = shape
                .workloads
                .iter()
                .filter(|w| w.hot)
                .map(|w| w.replicas)
                .sum();
            assert_eq!(all, shape.pods);
            assert_eq!(hot, 5_000, "at {}", shape.pods);
        }
    }

    #[test]
    fn no_namespace_holds_more_than_3000_pods_nor_a_workload_fewer_than_one() {
        for shape in shapes() {
            assert!((0..NAMESPACES).all(|namespace| pods_in(&shape, namespace) <= 3_000));
            assert!(shape.workloads.iter().all(|w| w.replicas >= 1));
        }
    }

    #[test]
    fn the_cold_pods_split_as_19_16_10_among_the_tiers_to_a_pod() {
        for shape in shapes().filter(|shape| shape.pods > HOT) {
            let cold = u64::from(shape.pods - HOT);
            for (tier, share) in [Tier::Big, Tier::Medium, Tier::Small]
                .into_iter()
                .zip(SPLIT)
            {
                let held: u32 = shape
                    .workloads
                    .iter()
                    .filter(|w| !w.hot && Tier::of(w.namespace) == tier)
                    .map(|w| w.replicas)
                    .sum();
                assert!(
                    (u64::from(held) * 45).abs_diff(cold * u64::from(share)) < 45,
                    "{held} cold pods in {tier:?} at {}",
                    shape.pods
                );
            }
        }
    }

    #[test]
    fn at_5000_there_are_hot_deployments_only() {
        let shape = Shape::new(5_000).unwrap();
        assert!(shape.workloads.iter().all(|w| w.hot));
        assert_eq!(shape.workloads.len(), BIG.len());
    }

    #[test]
    fn a_big_namespace_at_50000_has_a_quarter_in_up_to_250_a_quarter_in_up_to_30_and_half_in_5() {
        let shape = Shape::new(50_000).unwrap();
        let cold: Vec<u32> = shape
            .workloads
            .iter()
            .filter(|w| !w.hot && w.namespace == 0)
            .map(|w| w.replicas)
            .collect();
        let held = |sizes: Range<u32>| cold.iter().filter(|r| sizes.contains(r)).sum::<u32>();
        assert_eq!(cold.iter().sum::<u32>(), 2_375);
        assert!(cold.iter().all(|&replicas| replicas <= 250));
        assert_eq!(held(31..251), 593);
        assert_eq!(held(6..31), 593);
        assert_eq!(held(1..6), 1_189);
    }

    #[test]
    fn a_cold_deployment_of_20000_is_one_of_50000_with_the_same_place() {
        let (small, large) = (Shape::new(20_000).unwrap(), Shape::new(50_000).unwrap());
        let large: std::collections::HashMap<(usize, &str), usize> = large
            .workloads
            .iter()
            .map(|w| ((w.namespace, w.name.as_str()), w.ordinal))
            .collect();
        assert!(small.workloads.iter().any(|w| !w.hot));
        for workload in &small.workloads {
            assert_eq!(
                large.get(&(workload.namespace, workload.name.as_str())),
                Some(&workload.ordinal),
                "{} of {}",
                workload.name,
                workload.namespace
            );
        }
    }

    #[test]
    fn deployment_names_are_unique_across_the_cluster() {
        let shape = Shape::new(50_000).unwrap();
        let names: HashSet<&str> = shape.workloads.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names.len(), shape.workloads.len());
    }

    #[test]
    fn any_other_pod_count_is_refused() {
        assert!(Shape::new(7_000).is_err());
        assert!(Shape::new(0).is_err());
    }

    #[test]
    fn reader_sets_are_nested_and_each_holds_a_big_namespace() {
        let shape = Shape::new(5_000).unwrap();
        let sizes: Vec<usize> = shape.readers.iter().map(|r| r.namespaces.len()).collect();
        assert_eq!(sizes, [30, 100, 300]);
        for pair in shape.readers.windows(2) {
            assert_eq!(
                pair[1].namespaces[..pair[0].namespaces.len()],
                pair[0].namespaces
            );
        }
        for reader in &shape.readers {
            assert!(
                reader
                    .namespaces
                    .iter()
                    .any(|&ns| Tier::of(ns) == Tier::Big)
            );
            let distinct: HashSet<_> = reader.namespaces.iter().collect();
            assert_eq!(distinct.len(), reader.namespaces.len());
        }
    }

    #[test]
    fn the_largest_reader_set_has_6_big_24_medium_and_270_small_namespaces() {
        let shape = Shape::new(5_000).unwrap();
        let count = |tier| {
            shape.readers[2]
                .namespaces
                .iter()
                .filter(|&&ns| Tier::of(ns) == tier)
                .count()
        };
        assert_eq!(
            (count(Tier::Big), count(Tier::Medium), count(Tier::Small)),
            (6, 24, 270)
        );
    }

    #[test]
    fn the_interleaving_names_every_namespace_once() {
        let order = interleaved();
        assert_eq!(order.len(), NAMESPACES);
        assert_eq!(order.iter().collect::<HashSet<_>>().len(), NAMESPACES);
    }
}
