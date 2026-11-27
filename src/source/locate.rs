//! Find WhatsApp Desktop's `ChatStorage.sqlite` and the owner's JID (FR-001, FR-006).
//!
//! Known locations are tried in the order given by input §2.2. `source.path`, when
//! set, replaces that search. `OwnJabberID` is read from the group-container
//! preferences plist. A missing plist, a missing key, or a plist that cannot be
//! read is a warning and leaves the JID unset; it does not fail locate.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::source::mapping::preferences;

/// Database chosen by auto-detection or `source.path`, plus `OwnJabberID`
/// when the preferences plist contains it.
///
/// Plist problems never fail locate. They are recorded in [`Located::warnings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub chat_storage: PathBuf,
    pub own_jid: Option<String>,
    pub warnings: Vec<String>,
}

/// Failure locating the WhatsApp database.
///
/// Preferences-plist problems are warnings on [`Located`], not errors.
#[derive(Debug)]
pub enum LocateError {
    /// `$HOME` is missing or empty.
    Home(io::Error),
    /// None of the known locations is a file, and none was unreadable.
    NotFound { tried: Vec<PathBuf> },
    /// `source.path` is set and is not a file. Known locations are not tried.
    OverrideMissing { path: PathBuf },
    /// A candidate could not be stat'd, other than absence or permission denied.
    Io { path: PathBuf, source: io::Error },
    /// A candidate was not readable, and no later candidate is a file.
    ///
    /// `tried` is every candidate considered, in search order. For a
    /// `source.path` override it is just that path.
    AccessDenied { path: PathBuf, tried: Vec<PathBuf> },
}

impl fmt::Display for LocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Home(err) => write!(f, "{err}"),
            Self::NotFound { tried } => {
                write!(
                    f,
                    "WhatsApp database not found; set source.path. Locations tried:"
                )?;
                for path in tried {
                    write!(f, "\n{}", path.display())?;
                }
                Ok(())
            }
            Self::OverrideMissing { path } => {
                write!(f, "source.path is not a file: {}", path.display())
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::AccessDenied { path, tried } => {
                write!(
                    f,
                    "WhatsApp database not readable: {}. Locations tried:",
                    path.display()
                )?;
                for path in tried {
                    write!(f, "\n{}", path.display())?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for LocateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Home(source) | Self::Io { source, .. } => Some(source),
            Self::NotFound { .. } | Self::OverrideMissing { .. } | Self::AccessDenied { .. } => {
                None
            }
        }
    }
}

/// [`locate_in`] using `$HOME`.
pub fn locate(source_path: Option<&Path>) -> Result<Located, LocateError> {
    locate_in(&home_dir()?, source_path)
}

/// Locates `ChatStorage.sqlite` under `home` and reads `OwnJabberID`.
///
/// `source_path` overrides the three known locations when set. The preferences
/// plist is always the group-container path under `home`, including when the
/// database comes from the override. Plist problems are warnings.
pub fn locate_in(home: &Path, source_path: Option<&Path>) -> Result<Located, LocateError> {
    let chat_storage = match source_path {
        Some(path) => match existing_file(path) {
            Ok(true) => path.to_path_buf(),
            Ok(false) => {
                return Err(LocateError::OverrideMissing {
                    path: path.to_path_buf(),
                });
            }
            Err(source) if source.kind() == io::ErrorKind::PermissionDenied => {
                return Err(LocateError::AccessDenied {
                    path: path.to_path_buf(),
                    tried: vec![path.to_path_buf()],
                });
            }
            Err(source) => {
                return Err(LocateError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        },
        None => first_known(home)?,
    };
    let (own_jid, warnings) = read_own_jid(home);
    Ok(Located {
        chat_storage,
        own_jid,
        warnings,
    })
}

fn first_known(home: &Path) -> Result<PathBuf, LocateError> {
    let tried = known_chat_storage(home);
    let mut denied = None;
    for path in &tried {
        match existing_file(path) {
            Ok(true) => return Ok(path.clone()),
            Ok(false) => {}
            Err(source) if source.kind() == io::ErrorKind::PermissionDenied => {
                if denied.is_none() {
                    denied = Some(path.clone());
                }
            }
            Err(source) => {
                return Err(LocateError::Io {
                    path: path.clone(),
                    source,
                });
            }
        }
    }
    match denied {
        Some(path) => Err(LocateError::AccessDenied { path, tried }),
        None => Err(LocateError::NotFound { tried }),
    }
}

fn known_chat_storage(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join("Library")
            .join("Group Containers")
            .join("group.net.whatsapp.WhatsApp.shared")
            .join("ChatStorage.sqlite"),
        home.join("Library")
            .join("Containers")
            .join("com.whatsapp")
            .join("Data")
            .join("Library")
            .join("Application Support")
            .join("WhatsApp")
            .join("ChatStorage.sqlite"),
        home.join("Library")
            .join("Containers")
            .join("desktop.WhatsApp")
            .join("Data")
            .join("Library")
            .join("Application Support")
            .join("WhatsApp")
            .join("ChatStorage.sqlite"),
    ]
}

fn preferences_plist(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared")
        .join("Library")
        .join("Preferences")
        .join("group.net.whatsapp.WhatsApp.shared.plist")
}

fn existing_file(path: &Path) -> Result<bool, io::Error> {
    match fs::metadata(path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(source),
    }
}

fn read_own_jid(home: &Path) -> (Option<String>, Vec<String>) {
    let path = preferences_plist(home);
    let mut warnings = Vec::new();
    match fs::metadata(&path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            warnings.push("preferences plist missing".to_string());
            return (None, warnings);
        }
        Err(source) => {
            warnings.push(format!("{}: {source}", path.display()));
            return (None, warnings);
        }
        Ok(meta) if !meta.is_file() => {
            warnings.push(format!("{} is not a file", path.display()));
            return (None, warnings);
        }
        Ok(_) => {}
    }
    let value = match plist::Value::from_file(&path) {
        Ok(value) => value,
        Err(source) => {
            warnings.push(format!("{}: {source}", path.display()));
            return (None, warnings);
        }
    };
    let Some(mut dict) = value.into_dictionary() else {
        warnings.push(format!("{} is not a dictionary", path.display()));
        return (None, warnings);
    };
    match dict.remove(preferences::OWN_JABBER_ID) {
        Some(plist::Value::String(jid)) => (Some(jid), warnings),
        Some(_) => {
            warnings.push(format!("OwnJabberID in {} is not a string", path.display()));
            (None, warnings)
        }
        None => {
            warnings.push("OwnJabberID missing".to_string());
            (None, warnings)
        }
    }
}

fn home_dir() -> Result<PathBuf, LocateError> {
    match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => Ok(PathBuf::from(home)),
        Some(_) => Err(LocateError::Home(io::Error::new(
            io::ErrorKind::NotFound,
            "HOME is empty",
        ))),
        None => Err(LocateError::Home(io::Error::new(
            io::ErrorKind::NotFound,
            "HOME is not set",
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use tempfile::TempDir;

    const OWN_JID: &str = "15551234567@s.whatsapp.net";

    fn group_container_db(home: &Path) -> PathBuf {
        home.join("Library/Group Containers/group.net.whatsapp.WhatsApp.shared/ChatStorage.sqlite")
    }

    fn app_store_db(home: &Path) -> PathBuf {
        home.join(
            "Library/Containers/com.whatsapp/Data/Library/Application Support/WhatsApp/ChatStorage.sqlite",
        )
    }

    fn desktop_db(home: &Path) -> PathBuf {
        home.join(
            "Library/Containers/desktop.WhatsApp/Data/Library/Application Support/WhatsApp/ChatStorage.sqlite",
        )
    }

    fn known(home: &Path) -> Vec<PathBuf> {
        vec![
            group_container_db(home),
            app_store_db(home),
            desktop_db(home),
        ]
    }

    fn preferences_plist(home: &Path) -> PathBuf {
        home.join(
            "Library/Group Containers/group.net.whatsapp.WhatsApp.shared/Library/Preferences/group.net.whatsapp.WhatsApp.shared.plist",
        )
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().expect("parent")).expect("create parents");
        fs::write(path, bytes).expect("write file");
    }

    fn plist_xml(body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
{body}
</dict>
</plist>
"#
        )
    }

    fn write_own_jid(home: &Path, jid: &str) {
        let xml = plist_xml(&format!(
            "    <key>OwnJabberID</key>\n    <string>{jid}</string>"
        ));
        write_file(&preferences_plist(home), xml.as_bytes());
    }

    /// Restores `mode` on drop so a `000` directory does not outlive the test.
    struct ResetMode<'a> {
        path: &'a Path,
        mode: u32,
    }

    impl Drop for ResetMode<'_> {
        fn drop(&mut self) {
            if let Ok(meta) = fs::metadata(self.path) {
                let mut perms = meta.permissions();
                perms.set_mode(self.mode);
                let _ = fs::set_permissions(self.path, perms);
            }
        }
    }

    fn deny_traverse(dir: &Path) -> ResetMode<'_> {
        fs::create_dir_all(dir).expect("dir");
        let mut perms = fs::metadata(dir).expect("metadata").permissions();
        perms.set_mode(0o000);
        fs::set_permissions(dir, perms).expect("chmod 000");
        ResetMode {
            path: dir,
            mode: 0o755,
        }
    }

    #[test]
    fn first_known_location_wins_when_later_ones_also_exist() {
        let home = TempDir::new().expect("temp home");
        for path in known(home.path()) {
            write_file(&path, b"db");
        }
        write_own_jid(home.path(), OWN_JID);

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.chat_storage, group_container_db(home.path()));
        assert_eq!(found.own_jid.as_deref(), Some(OWN_JID));
        assert!(found.warnings.is_empty());
    }

    #[test]
    fn second_known_location_when_the_first_is_not_a_file() {
        let home = TempDir::new().expect("temp home");
        fs::create_dir_all(group_container_db(home.path())).expect("directory, not a database");
        write_file(&app_store_db(home.path()), b"db");
        write_file(&desktop_db(home.path()), b"db");
        write_own_jid(home.path(), OWN_JID);

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.chat_storage, app_store_db(home.path()));
        assert_eq!(found.own_jid.as_deref(), Some(OWN_JID));
        assert!(found.warnings.is_empty());
    }

    #[test]
    fn third_known_location_when_earlier_ones_are_absent() {
        let home = TempDir::new().expect("temp home");
        write_file(&desktop_db(home.path()), b"db");
        write_own_jid(home.path(), OWN_JID);

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.chat_storage, desktop_db(home.path()));
        assert_eq!(found.own_jid.as_deref(), Some(OWN_JID));
        assert!(found.warnings.is_empty());
    }

    #[test]
    fn source_path_overrides_an_existing_known_location() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"known");
        let override_path = home.path().join("override").join("ChatStorage.sqlite");
        write_file(&override_path, b"override");
        write_own_jid(home.path(), OWN_JID);

        let found = locate_in(home.path(), Some(&override_path)).expect("located");
        assert_eq!(found.chat_storage, override_path);
        assert_eq!(found.own_jid.as_deref(), Some(OWN_JID));
        assert!(found.warnings.is_empty());
    }

    #[test]
    fn missing_source_path_does_not_fall_back_to_a_known_location() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"known");
        let override_path = home.path().join("missing-ChatStorage.sqlite");

        let err = locate_in(home.path(), Some(&override_path)).expect_err("missing override");
        match err {
            LocateError::OverrideMissing { path } => assert_eq!(path, override_path),
            other => panic!("expected OverrideMissing, got {other}"),
        }
    }

    #[test]
    fn missing_plist_leaves_own_jid_unset() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"db");

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.chat_storage, group_container_db(home.path()));
        assert_eq!(found.own_jid, None);
        assert_eq!(
            found.warnings,
            vec!["preferences plist missing".to_string()]
        );
    }

    #[test]
    fn plist_without_the_key_leaves_own_jid_unset() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"db");
        let xml = plist_xml("    <key>SomeOtherKey</key>\n    <string>nope</string>");
        write_file(&preferences_plist(home.path()), xml.as_bytes());

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.own_jid, None);
        assert_eq!(found.warnings, vec!["OwnJabberID missing".to_string()]);
    }

    #[test]
    fn own_jid_that_is_not_a_string_is_an_error() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"db");
        let xml = plist_xml("    <key>OwnJabberID</key>\n    <integer>42</integer>");
        write_file(&preferences_plist(home.path()), xml.as_bytes());

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.own_jid, None);
        assert!(!found.warnings.is_empty());
    }

    #[test]
    fn invalid_plist_is_an_error() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"db");
        write_file(&preferences_plist(home.path()), b"this is not a plist");

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.own_jid, None);
        assert!(!found.warnings.is_empty());
    }

    #[test]
    fn binary_plist_own_jid_is_read() {
        let home = TempDir::new().expect("temp home");
        write_file(&desktop_db(home.path()), b"db");
        let plist_path = preferences_plist(home.path());
        fs::create_dir_all(plist_path.parent().expect("parent")).expect("parents");
        let mut dict = plist::Dictionary::new();
        dict.insert(
            "OwnJabberID".to_string(),
            plist::Value::String(OWN_JID.to_string()),
        );
        plist::Value::Dictionary(dict)
            .to_file_binary(&plist_path)
            .expect("write binary plist");

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.chat_storage, desktop_db(home.path()));
        assert_eq!(found.own_jid.as_deref(), Some(OWN_JID));
        assert!(found.warnings.is_empty());
    }

    #[test]
    fn no_known_location_names_the_three_paths_and_source_path() {
        let home = TempDir::new().expect("temp home");
        let err = locate_in(home.path(), None).expect_err("not found");
        let message = err.to_string();
        match err {
            LocateError::NotFound { tried } => assert_eq!(tried, known(home.path())),
            other => panic!("expected NotFound, got {other}"),
        }
        assert!(message.contains("source.path"), "{message}");
        for path in known(home.path()) {
            assert!(message.contains(&path.display().to_string()), "{message}");
        }
    }

    #[test]
    fn denied_first_location_uses_a_later_readable_one() {
        let home = TempDir::new().expect("temp home");
        let first = group_container_db(home.path());
        let parent = first.parent().expect("parent").to_path_buf();
        write_file(&first, b"hidden");
        let _restore = deny_traverse(&parent);
        write_file(&app_store_db(home.path()), b"db");

        let found = locate_in(home.path(), None).expect("located");
        assert_eq!(found.chat_storage, app_store_db(home.path()));
    }

    #[test]
    fn denied_and_missing_locations_are_access_denied() {
        let home = TempDir::new().expect("temp home");
        let first = group_container_db(home.path());
        let parent = first.parent().expect("parent").to_path_buf();
        fs::create_dir_all(&parent).expect("parent");
        let _restore = deny_traverse(&parent);

        let err = locate_in(home.path(), None).expect_err("denied");
        match err {
            LocateError::AccessDenied { path, tried } => {
                assert_eq!(path, first);
                assert_eq!(tried, known(home.path()));
            }
            other => panic!("expected AccessDenied, got {other}"),
        }
    }

    #[test]
    fn denied_source_path_is_access_denied() {
        let home = TempDir::new().expect("temp home");
        write_file(&group_container_db(home.path()), b"known");
        let override_path = home.path().join("override").join("ChatStorage.sqlite");
        let parent = override_path.parent().expect("parent").to_path_buf();
        write_file(&override_path, b"override");
        let _restore = deny_traverse(&parent);

        let err = locate_in(home.path(), Some(&override_path)).expect_err("denied");
        match err {
            LocateError::AccessDenied { path, tried } => {
                assert_eq!(path, override_path);
                assert_eq!(tried, vec![override_path]);
            }
            other => panic!("expected AccessDenied, got {other}"),
        }
    }
}
