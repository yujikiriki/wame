pub struct Args {
    pub full: bool,
    pub watch: bool,
    pub every: Option<String>,
}

pub fn run(_args: Args) -> anyhow::Result<()> {
    anyhow::bail!("not implemented yet");
}
