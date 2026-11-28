use clap::Parser;

fn main() {
    let cli = wame::cli::Cli::parse();
    if let Err(err) = wame::cli::run(cli) {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
