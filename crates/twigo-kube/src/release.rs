//! The release a kube-apiserver runs, from its `/version`.

use k8s_openapi::apimachinery::pkg::version::Info;
use twigo_ipc::ClusterVersion;

const STREAM_NEEDS_CREATE_FROM: (u32, u32) = (1, 35);

/// `info` as Twigo reads it. A kube-apiserver started with
/// `--emulated-version` reports its binary's release in `gitVersion` and the
/// release whose features it runs in `emulationMajor` and `emulationMinor`
/// ([`Info`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/component-base/compatibility/version.go#L176-L200)),
/// so the pair decides where it is there.
pub fn cluster_version(info: Info) -> ClusterVersion {
    let stream_needs_create =
        release(&info).is_some_and(|release| release >= STREAM_NEEDS_CREATE_FROM);
    ClusterVersion {
        git_version: info.git_version,
        stream_needs_create,
    }
}

fn release(info: &Info) -> Option<(u32, u32)> {
    let emulated = |part: &Option<String>| part.as_deref()?.parse::<u32>().ok();
    emulated(&info.emulation_major)
        .zip(emulated(&info.emulation_minor))
        .or_else(|| binary(&info.git_version))
}

fn binary(git_version: &str) -> Option<(u32, u32)> {
    let number = |part: Option<&str>| {
        part?
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    };
    let mut parts = git_version.trim_start_matches('v').split('.');
    Some((number(parts.next())?, number(parts.next())?))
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
    fn a_stream_asks_create_from_the_release_the_server_runs() {
        for (git_version, emulation, asks) in [
            ("v1.33.4", None, false),
            ("v1.34.11", None, false),
            ("v1.35.0", None, true),
            ("v1.37.3", None, true),
            ("v2.0.0", None, true),
            ("1.37.0", None, true),
            ("1.34.2", None, false),
            ("v1.34.9-eks-1234", None, false),
            ("v1.35.8-eks-1234", None, true),
            ("v1.37.0+k3s1", None, true),
            ("v1.35.0", Some(("1", "34")), false),
            ("v1.37.3", Some(("1", "34")), false),
            ("v1.37.0", Some(("1", "35")), true),
            ("v1.34.2", Some(("1", "37")), true),
            ("v1.35.0", Some(("1", "")), true),
            ("v1.35.0", Some(("x", "34")), true),
            ("v1.34.2", Some(("1", "x")), false),
            ("", None, false),
            ("v1.x.0", None, false),
            ("v1", None, false),
        ] {
            let version = cluster_version(info(git_version, emulation));
            assert_eq!(version.git_version, git_version);
            assert_eq!(
                version.stream_needs_create, asks,
                "{git_version} {emulation:?}"
            );
        }
    }
}
