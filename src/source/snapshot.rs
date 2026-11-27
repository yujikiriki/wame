//! Point-in-time copy of a SQLite database.
//!
//! Copies `-wal`, the database, and `-shm` (whichever exist) into a private
//! `snapshot-<pid>-<ts>` directory. `ContactsV2.sqlite` beside the database is
//! copied the same way when that file exists; it is not opened. The chat copy
//! is opened read-only and kept only when `PRAGMA quick_check` returns `ok`.
//! Dropping the snapshot deletes the directory.

use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

const ATTEMPTS: u32 = 3;
const RETRY_GAP: Duration = Duration::from_secs(2);
const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;
const CONTACTS_FILE: &str = "ContactsV2.sqlite";

/// Read-only snapshot of a SQLite database.
///
/// The directory is removed when this value is dropped.
#[must_use = "dropping the snapshot deletes the copied database"]
pub struct Snapshot {
    dir: PathBuf,
    conn: Option<Connection>,
    contacts_db: Option<PathBuf>,
}

impl Snapshot {
    /// Private `snapshot-<pid>-<ts>` directory, mode `0700`.
    pub fn directory(&self) -> &Path {
        &self.dir
    }

    /// Read-only connection to the copied database.
    pub fn connection(&self) -> &Connection {
        self.conn
            .as_ref()
            .expect("snapshot connection is open until drop")
    }

    /// Copied `ContactsV2.sqlite` inside the snapshot directory.
    ///
    /// `None` when that file was not present beside the source database.
    /// The contacts file is not opened.
    pub fn contacts_db(&self) -> Option<&Path> {
        self.contacts_db.as_deref()
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        drop(self.conn.take());
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Failure while copying or checking a snapshot.
#[derive(Debug)]
pub enum Error {
    /// Filesystem failure while reading the source or creating the snapshot.
    ///
    /// `Error::Io(e)` with `e.kind() == ErrorKind::PermissionDenied` is the
    /// access-denied signal. A source directory at mode `000` yields that
    /// kind, not `NotFound`.
    Io(io::Error),
    /// `PRAGMA quick_check` did not return `ok` on any of the 3 attempts.
    Inconsistent { detail: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Inconsistent { detail } => write!(f, "snapshot inconsistent: {detail}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Inconsistent { .. } => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Copy `source_db` into a new private directory under `parent`.
///
/// `parent` must already exist. `-wal` and `-shm` next to the database are
/// copied when those files exist. `ContactsV2.sqlite` beside `source_db` is
/// copied the same way when it is a file, including its own `-wal` and `-shm`,
/// and is not opened. The chat copy is opened with `SQLITE_OPEN_READ_ONLY`.
/// A copy that fails to open or whose `PRAGMA quick_check` is not `ok` is
/// deleted and retried, up to 3 attempts, waiting 2 seconds between attempts.
///
/// [`Error::Io`] is [`io::ErrorKind::NotFound`] when `source_db` is missing,
/// [`io::ErrorKind::PermissionDenied`] when the stat fails with that kind, and
/// [`io::ErrorKind::InvalidInput`] when the path exists but is not a file.
pub fn take(source_db: &Path, parent: &Path) -> Result<Snapshot, Error> {
    match fs::metadata(source_db) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("source database {} is not a file", source_db.display()),
            )));
        }
        Err(err) => return Err(Error::Io(err)),
    }
    let mut last_detail = String::from("snapshot inconsistent");
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            thread::sleep(RETRY_GAP);
        }
        match attempt_once(source_db, parent) {
            Ok(snapshot) => return Ok(snapshot),
            Err(Error::Inconsistent { detail }) => last_detail = detail,
            Err(err) => return Err(err),
        }
    }
    Err(Error::Inconsistent {
        detail: last_detail,
    })
}

fn attempt_once(source_db: &Path, parent: &Path) -> Result<Snapshot, Error> {
    let dir = create_private_dir(parent)?;
    let mut cleanup = Cleanup {
        dir: dir.clone(),
        armed: true,
    };
    // Research R5: `-wal`, then the database, then `-shm`.
    copy_if_file(&sidecar(source_db, "-wal"), &dir)?;
    copy_file(source_db, &dir)?;
    copy_if_file(&sidecar(source_db, "-shm"), &dir)?;
    let contacts_db = copy_contacts(source_db, &dir)?;

    let db_name = source_db.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "database path has no file name",
        )
    })?;
    let db_path = dir.join(db_name);
    let conn =
        Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|err| {
            Error::Inconsistent {
                detail: err.to_string(),
            }
        })?;
    quick_check(&conn)?;
    chmod_files(&dir)?;
    cleanup.armed = false;
    Ok(Snapshot {
        dir,
        conn: Some(conn),
        contacts_db,
    })
}

/// Copy `ContactsV2.sqlite` from beside `source_db` when that file exists.
///
/// Missing contacts is not an error. Any other metadata or copy failure is
/// returned unchanged. The contacts database is not opened.
fn copy_contacts(source_db: &Path, dir: &Path) -> io::Result<Option<PathBuf>> {
    let Some(parent) = source_db
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(None);
    };
    let contacts = parent.join(CONTACTS_FILE);
    match fs::metadata(&contacts) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
        Ok(meta) if meta.is_file() => {
            copy_if_file(&sidecar(&contacts, "-wal"), dir)?;
            copy_file(&contacts, dir)?;
            copy_if_file(&sidecar(&contacts, "-shm"), dir)?;
            Ok(Some(dir.join(CONTACTS_FILE)))
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("contacts database {} is not a file", contacts.display()),
        )),
    }
}

fn quick_check(conn: &Connection) -> Result<(), Error> {
    let mut stmt = conn
        .prepare("PRAGMA quick_check")
        .map_err(|err| Error::Inconsistent {
            detail: err.to_string(),
        })?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|err| Error::Inconsistent {
            detail: err.to_string(),
        })?;
    let mut messages = Vec::new();
    for row in rows {
        match row {
            Ok(message) => messages.push(message),
            Err(err) => {
                return Err(Error::Inconsistent {
                    detail: err.to_string(),
                });
            }
        }
    }
    if messages.len() == 1 && messages[0] == "ok" {
        Ok(())
    } else if messages.is_empty() {
        Err(Error::Inconsistent {
            detail: "PRAGMA quick_check returned no rows".to_string(),
        })
    } else {
        Err(Error::Inconsistent {
            detail: messages.join("\n"),
        })
    }
}

fn create_private_dir(parent: &Path) -> io::Result<PathBuf> {
    let pid = std::process::id();
    let mut stamp = unix_nanos();
    for _ in 0..1_000 {
        let dir = parent.join(format!("snapshot-{pid}-{stamp}"));
        match DirBuilder::new().mode(DIR_MODE).create(&dir) {
            Ok(()) => {
                set_mode(&dir, DIR_MODE)?;
                return Ok(dir);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                stamp = stamp.saturating_add(1);
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a snapshot directory",
    ))
}

fn unix_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    match db.file_name() {
        Some(name) => {
            let mut file_name = name.to_os_string();
            file_name.push(suffix);
            match db.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
                _ => PathBuf::from(file_name),
            }
        }
        None => db.to_path_buf(),
    }
}

fn copy_if_file(source: &Path, dir: &Path) -> io::Result<()> {
    match fs::metadata(source) {
        Ok(meta) if meta.is_file() => copy_file(source, dir),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn copy_file(source: &Path, dir: &Path) -> io::Result<()> {
    let name = source.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "database path has no file name",
        )
    })?;
    let dest = dir.join(name);
    fs::copy(source, &dest)?;
    set_mode(&dest, FILE_MODE)?;
    Ok(())
}

fn chmod_files(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() {
            set_mode(&path, FILE_MODE)?;
        }
    }
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)
}

struct Cleanup {
    dir: PathBuf,
    armed: bool,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}
