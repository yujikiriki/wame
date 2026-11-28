//! Delete the index, snapshots, and audit log after confirmation.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use super::paths;

pub struct Args {
    pub yes: bool,
}

const PROMPT: &str = "Delete index, snapshots and audit log? [y/N]";

const BUSY: &str = "another sync is running; stop it and run purge again";

pub fn run(args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    execute(&home, &args, io::stdin().lock(), &mut io::stdout().lock())
}

fn execute(
    home: &Path,
    args: &Args,
    mut stdin: impl BufRead,
    stdout: &mut impl Write,
) -> anyhow::Result<()> {
    if !args.yes {
        writeln!(stdout, "{PROMPT}")?;
        stdout.flush()?;
        let mut line = String::new();
        stdin.read_line(&mut line)?;
        if line.trim_end_matches(['\r', '\n']) != "y" {
            anyhow::bail!("purge was not confirmed");
        }
    }
    purge_app(&paths::app_dir_in(home))
}

fn purge_app(app: &Path) -> anyhow::Result<()> {
    let meta = match fs::symlink_metadata(app) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    if meta.file_type().is_symlink() {
        anyhow::bail!("app dir is a symlink");
    }
    if !meta.is_dir() {
        anyhow::bail!("app dir is not a directory");
    }
    // Held until this function returns, including while entries are removed.
    let _lock = acquire_lock(app)?;
    let names = match list_names(app) {
        Ok(names) => names,
        Err(err) => anyhow::bail!("could not remove {}: {err}", app.display()),
    };
    let mut errors = Vec::new();
    for name in names {
        let path = app.join(&name);
        match is_purge_target(&name, &path) {
            Ok(true) => remove_entry(&path, &mut errors),
            Ok(false) => {}
            Err(err) => errors.push((path, err)),
        }
    }
    if errors.is_empty() {
        return Ok(());
    }
    errors.sort_by(|left, right| {
        left.0
            .as_os_str()
            .as_encoded_bytes()
            .cmp(right.0.as_os_str().as_encoded_bytes())
    });
    let message = errors
        .iter()
        .map(|(path, err)| format!("could not remove {}: {err}", path.display()))
        .collect::<Vec<_>>()
        .join("\n");
    anyhow::bail!("{message}")
}

fn acquire_lock(app: &Path) -> anyhow::Result<File> {
    let path = app.join("index.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => anyhow::bail!("{BUSY}"),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

fn is_purge_target(name: &OsStr, path: &Path) -> io::Result<bool> {
    let bytes = name.as_encoded_bytes();
    if bytes.starts_with(b"index.db") || bytes == b"index.lock" || bytes == b"audit.jsonl" {
        return Ok(true);
    }
    if !bytes.starts_with(b"snapshot-") {
        return Ok(false);
    }
    let meta = fs::symlink_metadata(path)?;
    Ok(meta.is_dir() || meta.file_type().is_symlink())
}

fn list_names(dir: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(entry?.file_name());
    }
    names.sort_by(|left, right| left.as_encoded_bytes().cmp(right.as_encoded_bytes()));
    Ok(names)
}

fn remove_entry(path: &Path, errors: &mut Vec<(PathBuf, io::Error)>) {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            errors.push((path.to_path_buf(), err));
            return;
        }
    };
    if !meta.is_dir() {
        if let Err(err) = fs::remove_file(path) {
            errors.push((path.to_path_buf(), err));
        }
        return;
    }
    match list_names(path) {
        Ok(names) => {
            for name in names {
                remove_entry(&path.join(name), errors);
            }
        }
        Err(err) => {
            errors.push((path.to_path_buf(), err));
            return;
        }
    }
    if let Err(err) = fs::remove_dir(path) {
        errors.push((path.to_path_buf(), err));
    }
}
