use anyhow::Result;
use clap::{Parser, Subcommand};

pub mod config;
pub mod config_cmd;
pub mod doctor;
pub(crate) mod index_file;
pub mod install;
pub mod paths;
pub mod purge;
pub mod query;
pub mod serve;
pub mod status;
pub mod sync;
pub mod uninstall;

#[derive(Parser)]
#[command(name = "wame")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Check that WhatsApp is readable, the layout matches, and the index is healthy.
    Doctor,
    /// Snapshot WhatsApp and update the local index.
    Sync {
        /// Rebuild the index instead of applying an incremental update.
        #[arg(long)]
        full: bool,
        /// Repeat sync in the foreground.
        #[arg(long)]
        watch: bool,
        /// Duration between runs, such as 15m (the default) or 1h.
        #[arg(long, requires = "watch", value_name = "DUR")]
        every: Option<String>,
    },
    /// Serve the index to Claude over MCP on stdio.
    Serve,
    /// Install the server into Claude Desktop, Claude Code, a launch agent, or login items.
    Install {
        /// Install into Claude Desktop.
        #[arg(long)]
        claude_desktop: bool,
        /// Install into Claude Code.
        #[arg(long)]
        claude_code: bool,
        /// Write and load a launch agent that runs sync.
        #[arg(long)]
        launch_agent: bool,
        /// Open Wame at login.
        #[arg(long)]
        login_item: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Remove Claude registration, launch agents, and the menu-bar app.
    Uninstall {
        /// Also delete the wame data folder.
        #[arg(long)]
        purge: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
    /// List chats.
    Chats {
        /// Filter chats by this text.
        #[arg(long, value_name = "Q")]
        query: Option<String>,
        /// Print JSON lines instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Search messages.
    Search {
        /// Text to search for.
        #[arg(value_name = "QUERY")]
        query: String,
        /// Limit hits to one chat.
        #[arg(long, value_name = "C")]
        chat: Option<String>,
        /// Only messages on or after this date.
        #[arg(long, value_name = "D")]
        after: Option<String>,
        /// Only messages before this date.
        #[arg(long, value_name = "D")]
        before: Option<String>,
        /// Print JSON lines instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Print the effective configuration and its paths.
    Config {
        /// Print only the config file path.
        #[arg(long)]
        path: bool,
    },
    /// Delete the index, snapshots, and audit log.
    Purge {
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Print the last sync time, the message span, and the index counts.
    Status {
        /// Print one JSON object instead of text lines.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Doctor => doctor::run(doctor::Args),
        Command::Sync { full, watch, every } => sync::run(sync::Args { full, watch, every }),
        Command::Serve => serve::run(serve::Args),
        Command::Install {
            claude_desktop,
            claude_code,
            launch_agent,
            login_item,
            yes,
        } => install::run(install::Args {
            claude_desktop,
            claude_code,
            launch_agent,
            login_item,
            yes,
        }),
        Command::Uninstall { purge, yes } => uninstall::run(uninstall::Args { purge, yes }),
        Command::Chats { query, json } => query::run(query::Args::Chats { query, json }),
        Command::Search {
            query,
            chat,
            after,
            before,
            json,
        } => query::run(query::Args::Search {
            query,
            chat,
            after,
            before,
            json,
        }),
        Command::Config { path } => config_cmd::run(config_cmd::Args { path }),
        Command::Purge { yes } => purge::run(purge::Args { yes }),
        Command::Status { json } => status::run(status::Args { json }),
    }
}
