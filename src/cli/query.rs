pub enum Args {
    Chats {
        query: Option<String>,
        json: bool,
    },
    Search {
        query: String,
        chat: Option<String>,
        after: Option<String>,
        before: Option<String>,
        json: bool,
    },
}

pub fn run(_args: Args) -> anyhow::Result<()> {
    anyhow::bail!("not implemented yet");
}
