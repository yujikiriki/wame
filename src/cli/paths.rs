//! Paths under `$HOME/Library/Application Support/wa-mcp`.
//!
//! [`create_app_dir`] creates that directory with mode `0700`. [`create_file`]
//! creates a file with mode `0600`. Path helpers do not create anything.
//! `chmod` follows creation because the process umask masks modes passed to
//! `open` and `mkdir`.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

fn home_dir() -> io::Result<PathBuf> {
    match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => Ok(PathBuf::from(home)),
        Some(_) => Err(io::Error::new(io::ErrorKind::NotFound, "HOME is empty")),
        None => Err(io::Error::new(io::ErrorKind::NotFound, "HOME is not set")),
    }
}

/// `<home>/Library/Application Support/wa-mcp`. Does not create it.
///
/// Pure: callers and tests pass a home directory instead of changing `HOME`.
pub fn app_dir_in(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("wa-mcp")
}

/// `$HOME/Library/Application Support/wa-mcp`. Does not create it.
pub fn app_dir() -> io::Result<PathBuf> {
    Ok(app_dir_in(&home_dir()?))
}

/// `config.toml` inside the app directory. Does not create it.
pub fn config_path() -> io::Result<PathBuf> {
    Ok(app_dir()?.join("config.toml"))
}

/// `index.db` inside the app directory. Does not create it.
pub fn index_path() -> io::Result<PathBuf> {
    Ok(app_dir()?.join("index.db"))
}

/// `index.lock` inside the app directory. Does not create it.
pub fn lock_path() -> io::Result<PathBuf> {
    Ok(app_dir()?.join("index.lock"))
}

/// `audit.jsonl` inside the app directory. Does not create it.
pub fn audit_path() -> io::Result<PathBuf> {
    Ok(app_dir()?.join("audit.jsonl"))
}

/// `snapshot-<pid>-<ts>` inside the app directory. Does not create it.
pub fn snapshot_dir(pid: u32, ts: u64) -> io::Result<PathBuf> {
    Ok(app_dir()?.join(format!("snapshot-{pid}-{ts}")))
}

/// Creates the app directory and sets its mode to `0700`.
///
/// Missing parents are created. An existing directory is kept, including its
/// files, and its mode is set to `0700`.
pub fn create_app_dir() -> io::Result<PathBuf> {
    create_app_dir_in(&home_dir()?)
}

/// [`create_app_dir`] for an explicit home directory.
pub fn create_app_dir_in(home: &Path) -> io::Result<PathBuf> {
    let dir = app_dir_in(home);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(DIR_MODE)
        .create(&dir)?;
    set_mode(&dir, DIR_MODE)?;
    Ok(dir)
}

/// Creates `path` if it is missing, without truncating existing bytes, and sets mode `0600`.
///
/// The parent directory must already exist.
pub fn create_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(FILE_MODE)
        .open(path)?;
    set_mode(path, FILE_MODE)?;
    Ok(file)
}

fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use proptest::prelude::*;
    use tempfile::TempDir;

    static HOME_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn explicit_home_variants_need_no_env() {
        let home = TempDir::new().unwrap();
        let expected = home.path().join("Library/Application Support/wa-mcp");
        assert_eq!(app_dir_in(home.path()), expected);
        let dir = create_app_dir_in(home.path()).unwrap();
        assert_eq!(dir, expected);
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    struct HomeGuard {
        previous: Option<std::ffi::OsString>,
    }

    impl HomeGuard {
        /// Sets `HOME` for the duration of the guard.
        ///
        /// # Safety
        /// The caller must hold `HOME_LOCK` so these tests do not overlap their
        /// environment changes, and must restore the previous value before
        /// releasing that lock.
        fn set(home: &Path) -> Self {
            let previous = std::env::var_os("HOME");
            unsafe {
                std::env::set_var("HOME", home);
            }
            Self { previous }
        }

        fn unset() -> Self {
            let previous = std::env::var_os("HOME");
            unsafe {
                std::env::remove_var("HOME");
            }
            Self { previous }
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            unsafe {
                match self.previous.take() {
                    Some(value) => std::env::set_var("HOME", value),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
    }

    fn with_home<R>(home: &Path, body: impl FnOnce() -> R) -> R {
        let _lock = HOME_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let _restore = HomeGuard::set(home);
        body()
    }

    fn without_home<R>(body: impl FnOnce() -> R) -> R {
        let _lock = HOME_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let _restore = HomeGuard::unset();
        body()
    }

    fn permission_bits(path: &Path) -> u32 {
        fs::metadata(path).expect("metadata").permissions().mode() & 0o777
    }

    fn expected_app_dir(home: &Path) -> PathBuf {
        home.join("Library")
            .join("Application Support")
            .join("wa-mcp")
    }

    #[test]
    fn path_helpers_follow_home_and_create_nothing() {
        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            let app = app_dir().expect("app dir");
            assert_eq!(app, expected_app_dir(home.path()));

            let config = config_path().expect("config");
            let index = index_path().expect("index");
            let lock = lock_path().expect("lock");
            let audit = audit_path().expect("audit");
            let snapshot = snapshot_dir(42, 1_700_000_000).expect("snapshot");

            assert_eq!(config.file_name(), Some(OsStr::new("config.toml")));
            assert_eq!(index.file_name(), Some(OsStr::new("index.db")));
            assert_eq!(lock.file_name(), Some(OsStr::new("index.lock")));
            assert_eq!(audit.file_name(), Some(OsStr::new("audit.jsonl")));
            assert_eq!(
                snapshot.file_name(),
                Some(OsStr::new("snapshot-42-1700000000"))
            );
            for path in [&config, &index, &lock, &audit, &snapshot] {
                assert_eq!(path.parent(), Some(app.as_path()));
                assert!(!path.exists());
            }
            assert!(!app.exists());
        });
    }

    #[test]
    fn create_app_dir_is_0700_and_keeps_existing_files() {
        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            let app = expected_app_dir(home.path());
            fs::create_dir_all(&app).expect("precreate app dir");
            let mut loose = fs::metadata(&app).expect("metadata").permissions();
            loose.set_mode(0o755);
            fs::set_permissions(&app, loose).expect("loosen dir mode");
            fs::write(app.join("config.toml"), b"keep").expect("seed config");

            let created = create_app_dir().expect("create app dir");
            assert_eq!(created, app);
            assert!(created.is_dir());
            assert_eq!(permission_bits(&created), 0o700);
            assert_eq!(fs::read(app.join("config.toml")).expect("read"), b"keep");

            let again = create_app_dir().expect("create again");
            assert_eq!(again, app);
            assert_eq!(permission_bits(&again), 0o700);
        });
    }

    #[test]
    fn fresh_app_dir_is_0700() {
        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            let created = create_app_dir().expect("create app dir");
            assert_eq!(created, expected_app_dir(home.path()));
            assert!(created.is_dir());
            assert_eq!(permission_bits(&created), 0o700);
        });
    }

    #[test]
    fn create_file_is_0600_and_keeps_existing_bytes() {
        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            let app = create_app_dir().expect("create app dir");
            let path = app.join("audit.jsonl");
            fs::write(&path, b"keep-me").expect("seed");
            let mut loose = fs::metadata(&path).expect("metadata").permissions();
            loose.set_mode(0o644);
            fs::set_permissions(&path, loose).expect("loosen file mode");

            let file = create_file(&path).expect("create file");
            drop(file);
            assert_eq!(fs::read(&path).expect("read"), b"keep-me");
            assert_eq!(permission_bits(&path), 0o600);
            assert_eq!(permission_bits(&app), 0o700);
        });
    }

    #[test]
    fn create_file_makes_an_empty_0600_file() {
        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            let app = create_app_dir().expect("create app dir");
            let path = app.join("index.lock");
            let file = create_file(&path).expect("create file");
            drop(file);
            assert_eq!(fs::read(&path).expect("read"), b"");
            assert_eq!(permission_bits(&path), 0o600);
        });
    }

    #[test]
    fn create_file_does_not_create_missing_parents() {
        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            let missing = home.path().join("no-such-dir").join("note.txt");
            let err = create_file(&missing).expect_err("missing parent");
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
            assert!(!home.path().join("no-such-dir").exists());
        });
    }

    #[test]
    fn missing_or_empty_home_is_an_error() {
        without_home(|| {
            let err = app_dir().expect_err("missing HOME");
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
            assert!(err.to_string().contains("HOME"));
            assert!(config_path().is_err());
            assert!(create_app_dir().is_err());
            assert!(snapshot_dir(1, 2).is_err());
        });

        let home = TempDir::new().expect("temp home");
        with_home(home.path(), || {
            // SAFETY: `with_home` holds `HOME_LOCK` and restores the previous value.
            unsafe {
                std::env::set_var("HOME", "");
            }
            let err = app_dir().expect_err("empty HOME");
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
            assert!(err.to_string().contains("HOME"));
            assert!(!expected_app_dir(home.path()).exists());
        });
    }

    proptest! {
        #[test]
        fn snapshot_dir_names_any_pid_and_timestamp(pid in any::<u32>(), ts in any::<u64>()) {
            let home = TempDir::new().expect("temp home");
            let (file_name, parent, exists) = with_home(home.path(), || {
                let path = snapshot_dir(pid, ts).expect("snapshot path");
                (
                    path.file_name().map(|name| name.to_os_string()),
                    path.parent().map(Path::to_path_buf),
                    path.exists(),
                )
            });
            let expected_name = format!("snapshot-{pid}-{ts}");
            let expected_parent = expected_app_dir(home.path());
            prop_assert_eq!(file_name.as_deref(), Some(OsStr::new(&expected_name)));
            prop_assert_eq!(parent.as_deref(), Some(expected_parent.as_path()));
            prop_assert!(!exists);
        }
    }
}
