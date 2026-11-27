pub struct Args {
    pub claude_desktop: bool,
    pub claude_code: bool,
    pub launch_agent: bool,
    pub yes: bool,
}

pub fn run(_args: Args) -> anyhow::Result<()> {
    anyhow::bail!("not implemented yet");
}
