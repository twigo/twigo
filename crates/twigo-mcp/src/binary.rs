//! The binary an agent's launch command runs, which must be there each time
//! an agent starts, long after Twigo has quit.

use std::path::{Path, PathBuf};

/// Twigo runs from a place that goes with it.
#[derive(Debug, thiserror::Error)]
#[error(
    "Twigo runs from a disk image or from a copy that macOS made for this run, which are gone once \
     Twigo quits, so an agent could not start it; move Twigo to the Applications folder, open it \
     from there and connect the agent again"
)]
pub struct BinaryMoves;

/// The path that starts the Twigo whose binary runs at `exe`, canonical, and
/// whose environment names `appimage` and `appdir`: `exe` itself, except in
/// an AppImage, which is started by its own file, and not on macOS from a
/// place that is gone once the app quits.
pub fn launch_binary(
    exe: &Path,
    appimage: Option<&Path>,
    appdir: Option<&Path>,
) -> Result<PathBuf, BinaryMoves> {
    if let (Some(image), Some(dir)) = (appimage, appdir)
        && exe.starts_with(dir)
    {
        return Ok(image.to_path_buf());
    }
    if cfg!(target_os = "macos") && (translocated(exe) || on_volume(exe)) {
        return Err(BinaryMoves);
    }
    Ok(exe.to_path_buf())
}

/// macOS runs a quarantined app from `<temp dir>/AppTranslocation/<uuid>/d/<app>`
/// ([SecTranslocate.h], line 82), a mount that ends with the app.
///
/// [SecTranslocate.h]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_translocate/lib/SecTranslocate.h#L82
fn translocated(exe: &Path) -> bool {
    exe.iter().any(|part| part == "AppTranslocation")
}

/// A disk image mounts under `/Volumes` unless `hdiutil attach` is told
/// otherwise (`man hdiutil`, `-mountroot`).
fn on_volume(exe: &Path) -> bool {
    exe.starts_with("/Volumes")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(exe: &str) -> Result<PathBuf, BinaryMoves> {
        launch_binary(Path::new(exe), None, None)
    }

    #[test]
    fn a_path_through_apple_s_translocation_directory_is_one_that_goes() {
        assert!(translocated(Path::new(
            "/private/var/folders/wk/bqx_nk71457_g9yry9c_2ww80000gp/T/AppTranslocation/\
             C863FADC-A711-49DD-B4D0-6BE679EE225D/d/Twigo.app/Contents/MacOS/twigo"
        )));
        for stays in [
            "/Applications/Twigo.app/Contents/MacOS/twigo",
            "/Users/me/Downloads/Twigo.app/Contents/MacOS/twigo",
            "/Users/me/AppTranslocations/Twigo.app/Contents/MacOS/twigo",
        ] {
            assert!(!translocated(Path::new(stays)), "{stays}");
        }
    }

    #[test]
    fn a_path_on_a_volume_is_one_that_goes_and_a_folder_of_a_like_name_is_not() {
        assert!(on_volume(Path::new(
            "/Volumes/Twigo/Twigo.app/Contents/MacOS/twigo"
        )));
        for stays in ["/Applications/Volumes/twigo", "/VolumesX/twigo"] {
            assert!(!on_volume(Path::new(stays)), "{stays}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn on_macos_a_binary_that_goes_makes_no_launch_path() {
        let exe = "/Applications/Twigo.app/Contents/MacOS/twigo";
        assert_eq!(at(exe).unwrap(), Path::new(exe));
        for goes in [
            "/Volumes/Twigo/Twigo.app/Contents/MacOS/twigo",
            "/private/var/folders/wk/T/AppTranslocation/C863FADC/d/Twigo.app/Contents/MacOS/twigo",
        ] {
            assert!(at(goes).is_err(), "{goes}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn elsewhere_the_binary_is_where_it_runs() {
        let exe = "/Volumes/x/AppTranslocation/twigo";
        assert_eq!(at(exe).unwrap(), Path::new(exe));
    }

    #[test]
    fn an_appimage_is_started_by_its_own_file_and_not_by_the_mount_it_runs_in() {
        let image = Path::new("/home/me/Apps/Twigo.AppImage");
        let dir = Path::new("/tmp/.mount_TwigoAbC123");
        let exe = Path::new("/tmp/.mount_TwigoAbC123/usr/bin/twigo");
        assert_eq!(launch_binary(exe, Some(image), Some(dir)).unwrap(), image);
    }

    #[test]
    fn variables_another_appimage_left_in_the_environment_name_no_launch_path() {
        let image = Path::new("/home/me/Apps/Other.AppImage");
        let dir = Path::new("/tmp/.mount_OtherAbC123");
        let exe = Path::new("/usr/bin/twigo");
        assert_eq!(launch_binary(exe, Some(image), Some(dir)).unwrap(), exe);
        assert_eq!(launch_binary(exe, Some(image), None).unwrap(), exe);
        assert_eq!(launch_binary(exe, None, Some(dir)).unwrap(), exe);
    }
}
