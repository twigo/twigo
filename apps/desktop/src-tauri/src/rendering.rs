//! How WebKitGTK renders (ARCHITECTURE 6.7). On some NVIDIA setups its
//! window stays blank or its process dies, and a variable read once as it
//! starts avoids that, so `main()` sets it while the process has one thread.

use std::ffi::OsString;

use webkit2gtk_nvidia_quirk::{WorkaroundKind, needs_workaround};

/// Renders without the GPU for this run, for a machine the workarounds miss.
const SAFE_RENDERING: &str = "--safe-rendering";

/// Leaves WebKitGTK no buffers to share with the GPU, so from 2.50 to 2.54
/// it turns hardware acceleration off, compositing included
/// (`HardwareAccelerationManager.cpp`).
const NO_GPU: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
/// Keeps the GPU, and NVIDIA's driver off Wayland's explicit sync.
const NO_EXPLICIT_SYNC: &str = "__NV_DISABLE_EXPLICIT_SYNC";

/// What a person may set themselves, the two above among them.
const VARIABLES: [&str; 4] = [
    NO_GPU,
    NO_EXPLICIT_SYNC,
    "WEBKIT_DISABLE_COMPOSITING_MODE",
    "WEBKIT_DMABUF_RENDERER_FORCE_SHM",
];

/// The oldest WebKitGTK Twigo supports, major and minor.
const OLDEST: (u32, u32) = (2, 50);

/// Sets the variable this run needs, if any, for the web engine alone.
///
/// # Safety
///
/// The process has no other thread.
pub unsafe fn apply(args: &[OsString]) {
    let safe = args.iter().skip(1).any(|arg| arg == SAFE_RENDERING);
    let Some(variable) = variable(safe, needs_workaround) else {
        return;
    };
    // SAFETY: the caller's.
    unsafe { std::env::set_var(variable, "1") };
    twigo_env::hide(variable);
}

/// The flag wins over what the person's environment says; the workaround is
/// none where that says anything.
fn variable(safe: bool, workaround: impl FnOnce() -> WorkaroundKind) -> Option<&'static str> {
    if safe {
        return Some(NO_GPU);
    }
    match workaround() {
        WorkaroundKind::None => None,
        WorkaroundKind::DisableWebkitDmabufRenderer => Some(NO_GPU),
        WorkaroundKind::DisableNvExplicitSync => Some(NO_EXPLICIT_SYNC),
    }
}

/// The variables in force, whoever set them; `0` turns one off.
pub fn in_force() -> Vec<&'static str> {
    VARIABLES
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some_and(|value| value != "0"))
        .collect()
}

/// Says in the log that the engine is older than Twigo supports.
pub fn check(version: Option<&str>) {
    if let Some(version) = version.filter(|version| too_old(version)) {
        let (major, minor) = OLDEST;
        tracing::warn!(
            version,
            oldest = format!("{major}.{minor}"),
            "WebKitGTK is older than Twigo supports"
        );
    }
}

fn too_old(version: &str) -> bool {
    let mut parts = version.split('.').map(str::parse);
    matches!(
        (parts.next(), parts.next()),
        (Some(Ok(major)), Some(Ok(minor))) if (major, minor) < OLDEST
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_turns_the_gpu_off_whatever_the_machine_needs() {
        use WorkaroundKind::{DisableNvExplicitSync, DisableWebkitDmabufRenderer, None as Nothing};
        for (safe, workaround, set) in [
            (false, Nothing, None),
            (false, DisableWebkitDmabufRenderer, Some(NO_GPU)),
            (false, DisableNvExplicitSync, Some(NO_EXPLICIT_SYNC)),
            (true, Nothing, Some(NO_GPU)),
            (true, DisableNvExplicitSync, Some(NO_GPU)),
        ] {
            assert_eq!(variable(safe, || workaround), set, "{safe} {workaround:?}");
        }
    }

    #[test]
    fn webkitgtk_before_2_50_is_too_old() {
        for old in ["2.48.7", "2.9.0", "1.60.0"] {
            assert!(too_old(old), "{old}");
        }
        for supported in ["2.50.0", "2.54.2", "3.0.0", "unknown"] {
            assert!(!too_old(supported), "{supported}");
        }
    }
}
