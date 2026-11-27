//! Write a synthetic WhatsApp fixture for manual runs.
//!
//! Prints the `ChatStorage.sqlite` path on stdout.

#[path = "../tests/support/mod.rs"]
pub mod support;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use support::fixture::{Options, build};

#[derive(Parser)]
#[command(about = "Write a synthetic WhatsApp ChatStorage fixture")]
struct Args {
    /// Number of ZWAMESSAGE rows to write.
    #[arg(long, default_value_t = 1000)]
    messages: u64,

    /// Directory for ChatStorage.sqlite, ContactsV2.sqlite, and the preferences plist.
    #[arg(long)]
    out: PathBuf,

    /// Optional source column to omit, as TABLE.COLUMN. Repeat to drop several.
    #[arg(long)]
    drop_optional: Vec<String>,

    /// Required source column to omit, as TABLE.COLUMN.
    #[arg(long)]
    drop_required: Option<String>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match build(
        &args.out,
        &Options {
            messages: args.messages,
            drop_optional: args.drop_optional,
            drop_required: args.drop_required,
        },
    ) {
        Ok(fixture) => {
            println!("{}", fixture.chat_storage.display());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
