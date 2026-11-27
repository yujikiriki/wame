//! `wa-mcp config`: effective configuration and the paths it uses.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::config::Config;
use super::paths;
use crate::source::locate;

pub struct Args {
    pub path: bool,
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    execute(&home, &args)
}

fn execute(home: &Path, args: &Args) -> anyhow::Result<()> {
    let dir = paths::app_dir_in(home);
    let config_path = dir.join("config.toml");
    if args.path {
        println!("{}", config_path.display());
        return Ok(());
    }

    let config = load(&config_path)?;
    let source = detected_source(home, config.source.path.as_deref());
    let mut text = toml::to_string(&config)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    print!("{text}");
    println!("app dir: {}", dir.display());
    println!("config: {}", config_path.display());
    println!("index: {}", dir.join("index.db").display());
    println!("audit log: {}", dir.join("audit.jsonl").display());
    println!("source: {source}");
    Ok(())
}

fn load(path: &Path) -> anyhow::Result<Config> {
    match std::fs::read_to_string(path) {
        Ok(text) => Config::from_toml(&text)
            .map_err(|err| anyhow::anyhow!("invalid config {}: {err}", path.display())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Config::from_toml("")?),
        Err(err) => Err(err.into()),
    }
}

fn detected_source(home: &Path, source_path: Option<&str>) -> String {
    match locate::locate_in(home, source_path.map(Path::new)) {
        Ok(located) => located.chat_storage.display().to_string(),
        Err(err) => err.to_string(),
    }
}
