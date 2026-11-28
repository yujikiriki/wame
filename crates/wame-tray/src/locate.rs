//! Locate the `wame` binary without reading the environment or the filesystem.
//!
//! [`locate`] follows FR-022 and `contracts/tray-cli.md`: the `WAME_BIN` override,
//! then `wame` in the directory that contains `exe`, then the first `wame` on
//! `PATH`. An override that is not present is not final — later sources are
//! still tried. Empty `PATH` entries are skipped, matching the CLI's own path
//! search. `None` means every source missed.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const BINARY_NAME: &str = "wame";

/// `WAME_BIN`, then the sibling `wame` of `exe`, then the first `wame` on `PATH`.
///
/// `override_bin` is the `WAME_BIN` value (`None` when unset). `exe` is this
/// process's executable. `path_var` is the `PATH` value (`None` when unset).
/// `exists` reports whether a candidate is present. The returned path is that
/// candidate, not a canonicalized path.
pub fn locate(
    override_bin: Option<&OsStr>,
    exe: &Path,
    path_var: Option<&OsStr>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(override_bin) = override_bin {
        let candidate = PathBuf::from(override_bin);
        if exists(&candidate) {
            return Some(candidate);
        }
    }

    if let Some(directory) = exe.parent() {
        let candidate = directory.join(BINARY_NAME);
        if exists(&candidate) {
            return Some(candidate);
        }
    }

    let path_var = path_var?;
    for directory in std::env::split_paths(path_var) {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let candidate = directory.join(BINARY_NAME);
        if exists(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use super::locate;

    fn present<'a>(paths: &'a [&'a str]) -> impl Fn(&Path) -> bool + 'a {
        move |candidate| paths.iter().any(|path| candidate == Path::new(path))
    }

    const EXE: &str = "/Applications/WameTray.app/Contents/MacOS/wame-tray";
    const SIBLING: &str = "/Applications/WameTray.app/Contents/MacOS/wame";
    const OVERRIDE: &str = "/opt/override/custom-wame";

    #[test]
    fn override_wins_over_sibling_and_path() {
        let found = locate(
            Some(OsStr::new(OVERRIDE)),
            Path::new(EXE),
            Some(OsStr::new("/opt/a:/opt/b")),
            present(&[OVERRIDE, SIBLING, "/opt/a/wame", "/opt/b/wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new(OVERRIDE)));
    }

    #[test]
    fn sibling_wins_over_path() {
        let found = locate(
            None,
            Path::new(EXE),
            Some(OsStr::new("/opt/a:/opt/b")),
            present(&[SIBLING, "/opt/a/wame", "/opt/b/wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new(SIBLING)));
    }

    #[test]
    fn first_existing_path_entry_wins() {
        let found = locate(
            None,
            Path::new(EXE),
            Some(OsStr::new("/opt/missing:/opt/b:/opt/c")),
            present(&["/opt/b/wame", "/opt/c/wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new("/opt/b/wame")));
    }

    #[test]
    fn missing_override_falls_through_to_sibling() {
        let found = locate(
            Some(OsStr::new("/missing/wame")),
            Path::new(EXE),
            Some(OsStr::new("/opt/a")),
            present(&[SIBLING, "/opt/a/wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new(SIBLING)));
    }

    #[test]
    fn missing_override_falls_through_to_path_when_sibling_is_missing() {
        let found = locate(
            Some(OsStr::new("/missing/wame")),
            Path::new(EXE),
            Some(OsStr::new("/opt/missing:/usr/local/bin")),
            present(&["/usr/local/bin/wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new("/usr/local/bin/wame")));
    }

    #[test]
    fn empty_path_keeps_an_earlier_hit() {
        let found = locate(
            None,
            Path::new(EXE),
            Some(OsStr::new("")),
            present(&[SIBLING, "wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new(SIBLING)));
    }

    #[test]
    fn empty_path_finds_nothing() {
        // A relative `wame` is what an empty PATH entry would name. It must
        // not count: an empty PATH has no directories.
        let found = locate(
            None,
            Path::new(EXE),
            Some(OsStr::new("")),
            present(&["wame"]),
        );
        assert_eq!(found, None);
    }

    #[test]
    fn empty_path_entries_are_skipped() {
        let found = locate(
            Some(OsStr::new("/missing/override")),
            Path::new("/Applications/wame-tray"),
            Some(OsStr::new(":/opt/bin:")),
            present(&["wame", "/opt/bin/wame"]),
        );
        assert_eq!(found.as_deref(), Some(Path::new("/opt/bin/wame")));
    }

    #[test]
    fn unset_path_finds_nothing_without_an_earlier_hit() {
        let sibling = Path::new("/Applications/wame");
        let found = locate(
            None,
            Path::new("/Applications/wame-tray"),
            None,
            |candidate| candidate != sibling,
        );
        assert_eq!(found, None);
    }

    #[test]
    fn nothing_found_is_none() {
        let found = locate(
            Some(OsStr::new("/missing/wame")),
            Path::new(EXE),
            Some(OsStr::new("/opt/a:/opt/b")),
            |_| false,
        );
        assert_eq!(found, None);
    }

    #[test]
    fn filesystem_root_has_no_sibling_directory() {
        // `parent()` of `/` is `None`, so there is no sibling `wame`.
        let found = locate(None, Path::new("/"), None, |_| true);
        assert_eq!(found, None);
    }

    #[test]
    fn sibling_of_a_root_level_executable() {
        let found = locate(None, Path::new("/wame-tray"), None, present(&["/wame"]));
        assert_eq!(found.as_deref(), Some(Path::new("/wame")));
    }

    #[test]
    fn relative_exe_uses_a_relative_sibling() {
        let found = locate(None, Path::new("wame-tray"), None, present(&["wame"]));
        assert_eq!(found.as_deref(), Some(Path::new("wame")));
    }

    #[test]
    fn empty_override_is_a_candidate_when_it_exists() {
        let found = locate(
            Some(OsStr::new("")),
            Path::new(EXE),
            Some(OsStr::new("/usr/bin")),
            present(&[""]),
        );
        assert_eq!(found.as_deref(), Some(Path::new("")));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_override_is_returned_unchanged() {
        use std::os::unix::ffi::OsStrExt;

        let raw = OsStr::from_bytes(b"/opt/wame-\xff");
        let found = locate(Some(raw), Path::new(EXE), None, |candidate| {
            candidate == raw
        });
        assert_eq!(found.as_deref(), Some(Path::new(raw)));
    }

    /// Every combination of which candidates exist. Bit 4 is the override,
    /// bit 3 the sibling, bit 2 `/opt/a`, bit 1 `/opt/b`, bit 0 `/opt/c`.
    /// Expected paths are literals: the earliest source whose bit is set.
    #[test]
    fn every_presence_combination_follows_source_order() {
        const PATH_A: &str = "/opt/a/wame";
        const PATH_B: &str = "/opt/b/wame";
        const PATH_C: &str = "/opt/c/wame";
        const EXPECTED: [Option<&str>; 32] = [
            None,
            Some(PATH_C),
            Some(PATH_B),
            Some(PATH_B),
            Some(PATH_A),
            Some(PATH_A),
            Some(PATH_A),
            Some(PATH_A),
            Some(SIBLING),
            Some(SIBLING),
            Some(SIBLING),
            Some(SIBLING),
            Some(SIBLING),
            Some(SIBLING),
            Some(SIBLING),
            Some(SIBLING),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
            Some(OVERRIDE),
        ];

        let path_var = OsStr::new("/opt/a:/opt/b:/opt/c");
        for (bits, expect) in EXPECTED.iter().copied().enumerate() {
            let mut paths = Vec::new();
            if bits & 16 != 0 {
                paths.push(OVERRIDE);
            }
            if bits & 8 != 0 {
                paths.push(SIBLING);
            }
            if bits & 4 != 0 {
                paths.push(PATH_A);
            }
            if bits & 2 != 0 {
                paths.push(PATH_B);
            }
            if bits & 1 != 0 {
                paths.push(PATH_C);
            }
            let found = locate(
                Some(OsStr::new(OVERRIDE)),
                Path::new(EXE),
                Some(path_var),
                present(&paths),
            );
            assert_eq!(found, expect.map(PathBuf::from), "presence bits {bits:05b}");
        }
    }
}
