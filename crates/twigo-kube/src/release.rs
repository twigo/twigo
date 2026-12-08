//! The release a kube-apiserver runs, from its `/version`.

use k8s_openapi::apimachinery::pkg::version::Info;
use twigo_ipc::ClusterVersion;

/// `info` as Twigo reads it. A kube-apiserver started with
/// `--emulated-version` reports its binary's release in `gitVersion` and the
/// release whose features it runs in `emulationMajor` and `emulationMinor`
/// ([`Info`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/component-base/compatibility/version.go#L176-L200)).
pub fn cluster_version(info: Info) -> ClusterVersion {
    let number = |part: &Option<String>| part.as_deref()?.parse::<u32>().ok();
    let emulated = number(&info.emulation_major)
        .zip(number(&info.emulation_minor))
        .map(|(major, minor)| format!("v{major}.{minor}"));
    ClusterVersion {
        git_version: info.git_version,
        emulated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(git_version: &str, emulation: Option<(&str, &str)>) -> Info {
        Info {
            git_version: git_version.to_owned(),
            emulation_major: emulation.map(|(major, _)| major.to_owned()),
            emulation_minor: emulation.map(|(_, minor)| minor.to_owned()),
            ..Info::default()
        }
    }

    #[test]
    fn the_release_is_the_emulated_one_where_the_server_names_it() {
        for (git_version, emulation, release) in [
            ("v1.35.0", Some(("1", "34")), "v1.34"),
            ("v1.37.0", Some(("1", "37")), "v1.37"),
            ("v1.34.11", None, "v1.34.11"),
            ("v1.35.8-eks-1234", None, "v1.35.8-eks-1234"),
            ("v1.35.0", Some(("1", "")), "v1.35.0"),
            ("v1.35.0", Some(("x", "34")), "v1.35.0"),
        ] {
            let version = cluster_version(info(git_version, emulation));
            assert_eq!(version.git_version, git_version);
            assert_eq!(version.release(), release, "{git_version} {emulation:?}");
        }
    }
}
