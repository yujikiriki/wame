use clap::Parser;

fn main() {
    let cli = wa_mcp::cli::Cli::parse();
    if let Err(err) = wa_mcp::cli::run(cli) {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
