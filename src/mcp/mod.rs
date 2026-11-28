pub mod cursor;
pub mod page;
pub mod server;
pub mod types;

use rmcp::ServiceExt;

const STALE_UNREADABLE: &str = "The index is stale without access to WhatsApp's files.";
const SYNC_NOT_STARTED: &str = "sync could not be started";

/// Freshness threshold and source readability, decided by the caller.
///
/// This module checks the index age and spawns the child. It does not locate
/// WhatsApp's files or read configuration.
pub struct Startup {
    pub stale_after_minutes: u32,
    pub source_readable: bool,
}

/// Run the MCP server on stdio.
///
/// Uses a current-thread runtime. Tracing goes to stderr. Stdout stays free for
/// protocol frames. When the index is older than `startup.stale_after_minutes`
/// and `startup.source_readable` is set, a child `wa-mcp sync` is started and
/// left running. Its stdout is discarded so it cannot mix with protocol frames.
pub fn serve(server: server::Server, startup: Startup) -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
    let server = start_child_sync(server, &startup);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let running = server.serve(rmcp::transport::stdio()).await?;
        running.waiting().await?;
        Ok(())
    })
}

fn start_child_sync(server: server::Server, startup: &Startup) -> server::Server {
    let Some(age) = server.index_age_seconds() else {
        return server;
    };
    if age <= i64::from(startup.stale_after_minutes).saturating_mul(60) {
        return server;
    }
    if !startup.source_readable {
        server.note_startup_warning(STALE_UNREADABLE);
        return server;
    }
    match spawn_sync() {
        Ok(child) => server.keep_sync_child(child),
        Err(_) => server.note_startup_warning(SYNC_NOT_STARTED),
    }
    server
}

fn spawn_sync() -> std::io::Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .arg("sync")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .spawn()
}
