pub mod cursor;
pub mod page;
pub mod server;
pub mod types;

use rmcp::ServiceExt;

/// Run the MCP server on stdio.
///
/// Uses a current-thread runtime. Tracing goes to stderr. Stdout stays free for
/// protocol frames.
pub fn serve(server: server::Server) -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let running = server.serve(rmcp::transport::stdio()).await?;
        running.waiting().await?;
        Ok(())
    })
}
