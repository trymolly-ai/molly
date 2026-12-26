//! Where the engine is: beside Molly's own program, and nowhere else. A setting or the folder Molly
//! was started from never chooses the program that runs with Molly's name and permissions.

use std::path::{Component, Path, PathBuf};

use browser_shared::files::System;

const PROGRAM: &str = "molly-browser-engine";
const FOLDER: &str = "Molly Browser Engine";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Here {
        program: PathBuf,
        folder: PathBuf,
    },
    Missing,
    /// It's there, but not whole. Virus scanners remove single files.
    Damaged,
    /// Nobody makes one for this computer.
    Unsupported,
}

/// Looks for the engine. `state` is where a development build keeps one of its own.
pub(crate) fn find(state: Option<&Path>) -> Place {
    if !cfg!(all(
        any(windows, target_os = "macos", target_os = "linux"),
        any(target_arch = "x86_64", target_arch = "aarch64")
    )) {
        return Place::Unsupported;
    }
    if cfg!(debug_assertions)
        && let Some(program) = std::env::var_os("MOLLY_BROWSER_ENGINE_BIN").filter(|p| !p.is_empty()).map(PathBuf::from)
    {
        let folder = app_around(&program).or(program.parent()).map(Path::to_owned);
        return folder.filter(|_| program.is_file()).map_or(Place::Missing, |folder| Place::Here { program, folder });
    }
    let shipped = std::env::current_exe()
        .ok()
        .and_then(|molly| beside(&molly, System::HERE))
        .map_or(Place::Missing, |folder| check(&folder, System::HERE));
    match (shipped, state) {
        (Place::Missing, Some(state)) if cfg!(debug_assertions) => {
            check(&state.join("browser-engine").join(name(System::HERE)), System::HERE)
        }
        (shipped, _) => shipped,
    }
}

fn name(system: System) -> String {
    match system {
        System::Mac => format!("{FOLDER}.app"),
        _ => FOLDER.to_owned(),
    }
}

/// The folder the engine ships in, for a Molly whose program is `molly`.
fn beside(molly: &Path, system: System) -> Option<PathBuf> {
    let folder = match system {
        System::Mac => app_around(molly)?.join("Contents/Frameworks"),
        System::Windows | System::Linux => molly.parent()?.to_owned(),
    };
    Some(folder.join(name(system)))
}

/// The `.app` that `program` is the main program of.
fn app_around(program: &Path) -> Option<&Path> {
    let app = program.parent()?.parent()?.parent()?;
    (app.extension()? == "app" && program.parent()?.strip_prefix(app).ok()? == Path::new("Contents/MacOS"))
        .then_some(app)
}

/// The program in the engine's folder, and the files it can't run without.
fn files(system: System) -> (&'static str, &'static [&'static str]) {
    match system {
        System::Mac => (
            "Contents/MacOS/molly-browser-engine",
            &["Contents/Frameworks/Chromium Embedded Framework.framework/Chromium Embedded Framework"],
        ),
        System::Windows => (
            "molly-browser-engine.exe",
            &[
                "molly-browser-engine.dll",
                "chrome_elf.dll",
                "libcef.dll",
                "icudtl.dat",
                "resources.pak",
                "locales/en-US.pak",
            ],
        ),
        System::Linux => {
            (PROGRAM, &["molly-browser-engine-helper", "libcef.so", "icudtl.dat", "resources.pak", "locales/en-US.pak"])
        }
    }
}

fn check(folder: &Path, system: System) -> Place {
    if std::fs::symlink_metadata(folder).is_err() {
        return Place::Missing;
    }
    let (program, needed) = files(system);
    // A link there could be made to point at another program.
    if !needed.iter().all(|name| folder.join(name).is_file()) || linked(folder, Path::new(program)) {
        return Place::Damaged;
    }
    let program = folder.join(program);
    if program.is_file() { Place::Here { program, folder: folder.to_owned() } } else { Place::Damaged }
}

/// Whether `folder`, or anything on the way down to `inside` it, is a link.
fn linked(folder: &Path, inside: &Path) -> bool {
    let mut at = folder.to_owned();
    std::iter::once(Component::CurDir).chain(inside.components()).any(|part| {
        if part != Component::CurDir {
            at.push(part);
        }
        std::fs::symlink_metadata(&at).is_ok_and(|found| is_link(&found))
    })
}

#[cfg(not(windows))]
fn is_link(found: &std::fs::Metadata) -> bool {
    found.is_symlink()
}

/// On Windows folders have other ways to stand for another, too.
#[cfg(windows)]
pub(crate) fn is_link(found: &std::fs::Metadata) -> bool {
    const REPARSE_POINT: u32 = 0x400;
    std::os::windows::fs::MetadataExt::file_attributes(found) & REPARSE_POINT != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(named: &str, system: System) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("molly-engine-place-{named}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join(name(system));
        let (program, needed) = files(system);
        for file in needed.iter().chain([&program]) {
            let file = folder.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        (root, folder)
    }

    #[test]
    fn the_engine_is_beside_mollys_own_program() {
        let at = |molly: &str, system| beside(Path::new(molly), system);
        assert_eq!(at("/opt/molly/molly", System::Linux), Some("/opt/molly/Molly Browser Engine".into()));
        assert_eq!(
            at("/Apps/Molly.app/Contents/MacOS/molly", System::Mac),
            Some("/Apps/Molly.app/Contents/Frameworks/Molly Browser Engine.app".into())
        );
        // A program that only lies in folders of such names isn't an app.
        assert_eq!(at("/Apps/Molly/Contents/MacOS/molly", System::Mac), None);
        assert_eq!(at("/Apps/Molly.app/MacOS/molly", System::Mac), None);
        assert_eq!(at("/usr/bin/molly", System::Mac), None);
    }

    #[test]
    fn an_engine_without_one_of_its_files_is_damaged_and_none_at_all_is_missing() {
        for system in [System::Linux, System::Windows, System::Mac] {
            let (root, folder) = engine("parts", system);
            assert!(matches!(check(&folder, system), Place::Here { .. }));
            for part in files(system).1.iter().chain([&files(system).0]) {
                std::fs::rename(folder.join(part), root.join("aside")).unwrap();
                assert_eq!(check(&folder, system), Place::Damaged, "without {part}");
                std::fs::rename(root.join("aside"), folder.join(part)).unwrap();
            }
            std::fs::remove_dir_all(&folder).unwrap();
            assert_eq!(check(&folder, system), Place::Missing);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_behind_a_link_doesnt_run() {
        let (root, folder) = engine("links", System::Mac);
        let program = folder.join(files(System::Mac).0);
        std::fs::rename(&program, root.join("other")).unwrap();
        std::os::unix::fs::symlink(root.join("other"), &program).unwrap();
        assert_eq!(check(&folder, System::Mac), Place::Damaged);
        std::fs::rename(root.join("other"), &program).unwrap();
        std::fs::rename(&folder, root.join("whole")).unwrap();
        std::os::unix::fs::symlink(root.join("whole"), &folder).unwrap();
        assert_eq!(check(&folder, System::Mac), Place::Damaged);
        std::fs::remove_dir_all(root).unwrap();
    }
}
