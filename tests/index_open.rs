//! `open_read_only` on a checkpointed WAL index whose sidecars are absent.

use std::path::{Path, PathBuf};

use tempfile::TempDir;
use wa_mcp::index::open_read_only;
use wa_mcp::index::query::chats::{self, Filter};
use wa_mcp::index::rows::{Scope, ScopeMode, SourceChat, SourceMessage, SyncBatch};
use wa_mcp::index::sync::{Full, full};

#[test]
fn read_only_open_answers_a_query_when_wal_sidecars_are_absent() {
    let dir = TempDir::new().expect("temp dir");
    let batch = synced_batch();
    let scope = all_scope();
    full(&Full {
        dir: dir.path(),
        batch: &batch,
        scope: &scope,
        source_path: None,
        now_unix: 1_700_000_000,
    })
    .expect("sync");

    let index = dir.path().join("index.db");
    let header = std::fs::read(&index).expect("index bytes");
    assert!(header.len() > 19, "index header is truncated");
    assert_eq!(header[18], 2, "sync did not persist WAL write version");
    assert_eq!(header[19], 2, "sync did not persist WAL read version");
    remove_sidecar(&index, "-wal");
    remove_sidecar(&index, "-shm");
    assert_sidecar(&index, "-wal", false, "sync left a wal sidecar");
    assert_sidecar(&index, "-shm", false, "sync left an shm sidecar");

    let conn = open_read_only(&index).expect("open read only");
    assert_sidecar(&index, "-wal", true, "wal sidecar after open");
    assert_sidecar(&index, "-shm", true, "shm sidecar after open");

    let page = chats::list(&conn, &Filter::default()).expect("list chats");
    assert_eq!(page.chats.len(), 1, "{page:?}");
    assert_eq!(page.chats[0].name, "Family");
    assert_eq!(page.chats[0].msg_count, 1);

    let journal: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal mode");
    assert_eq!(journal, "wal");
    let synchronous: i64 = conn
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .expect("synchronous");
    assert_eq!(synchronous, 1);
    let foreign_keys: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .expect("foreign keys");
    assert_eq!(foreign_keys, 1);

    assert_sidecar(&index, "-wal", true, "wal sidecar after reads");
    assert_sidecar(&index, "-shm", true, "shm sidecar after reads");
    let after = std::fs::read(&index).expect("index bytes after open");
    assert_eq!(after, header, "read-only open rewrote index.db");
}

fn synced_batch() -> SyncBatch {
    SyncBatch {
        chats: vec![SourceChat {
            pk: 1,
            jid: "120363000000000002@g.us".to_string(),
            kind: "group".to_string(),
            partner_name: Some("Family".to_string()),
            archived: false,
        }],
        people: Vec::new(),
        messages: vec![SourceMessage {
            pk: 7,
            chat_pk: 1,
            ts: 1_700_000_100,
            outgoing: false,
            sender_jid: None,
            kind: "text".to_string(),
            text: Some("hola".to_string()),
            media_name: None,
            media_size: None,
            reply_to_pk: None,
            stanza_id: None,
            source_deleted: false,
        }],
        own_jid: None,
        source_pks_in_window: Vec::new(),
        warnings: Vec::new(),
    }
}

fn all_scope() -> Scope {
    Scope {
        mode: ScopeMode::All,
        exclude_chats: Vec::new(),
        exclude_contacts: Vec::new(),
        allow_chats: Vec::new(),
    }
}

fn remove_sidecar(index: &Path, suffix: &str) {
    match std::fs::remove_file(sidecar(index, suffix)) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => panic!("remove {suffix}: {err}"),
    }
}

fn assert_sidecar(index: &Path, suffix: &str, present: bool, why: &str) {
    let path = sidecar(index, suffix);
    if present {
        assert!(path.is_file(), "{why}: {} is missing", path.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("sidecar metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{why}: {} mode is {mode:o}", path.display());
        }
    } else {
        assert!(
            !path.exists(),
            "{why}: {} exists ({} bytes)",
            path.display(),
            std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0)
        );
    }
}

fn sidecar(index: &Path, suffix: &str) -> PathBuf {
    let mut name = index.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}
