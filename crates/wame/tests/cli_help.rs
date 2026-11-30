use assert_cmd::Command;
use tempfile::TempDir;

const COMMANDS: [&str; 10] = [
    "doctor",
    "sync",
    "serve",
    "install",
    "uninstall",
    "chats",
    "search",
    "config",
    "purge",
    "status",
];

#[test]
fn help_lists_every_command() {
    let home = TempDir::new().expect("temp home");
    let stdout = help_stdout(&home, &["--help"]);
    let listed = commands_in_help(&stdout);
    for name in COMMANDS {
        assert!(
            listed.iter().any(|got| got == name),
            "wame --help Commands section missing {name}; listed {listed:?}\n{stdout}"
        );
    }
}

#[test]
fn subcommand_help_lists_contract_flags() {
    let home = TempDir::new().expect("temp home");
    let cases: &[(&[&str], &[&str])] = &[
        (&["sync", "--help"], &["--full", "--watch", "--every"]),
        (
            &["install", "--help"],
            &[
                "--claude-desktop",
                "--claude-code",
                "--launch-agent",
                "--yes",
            ],
        ),
        (&["uninstall", "--help"], &["--purge", "--yes"]),
        (&["chats", "--help"], &["--query", "--json"]),
        (
            &["search", "--help"],
            &["QUERY", "--chat", "--after", "--before", "--json"],
        ),
        (&["config", "--help"], &["--path"]),
        (&["purge", "--help"], &["--yes"]),
        (&["status", "--help"], &["--json"]),
    ];
    for (args, needles) in cases {
        let stdout = help_stdout(&home, args);
        for needle in needles.iter().copied() {
            assert!(
                stdout.contains(needle),
                "wame {} missing {needle}\n{stdout}",
                args.join(" ")
            );
        }
    }
}

fn help_stdout(home: &TempDir, args: &[&str]) -> String {
    let mut cmd = Command::cargo_bin("wame").expect("wame binary");
    cmd.env("HOME", home.path());
    cmd.args(args);
    let assert = cmd.assert().success();
    String::from_utf8(assert.get_output().stdout.clone()).expect("utf-8 help")
}

fn commands_in_help(help: &str) -> Vec<String> {
    let mut listed = Vec::new();
    let mut in_section = false;
    for line in help.lines() {
        if line.trim_start().starts_with("Commands:") {
            in_section = true;
            continue;
        }
        if !in_section {
            continue;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(name) = line.split_whitespace().next() {
            listed.push(name.to_string());
        }
    }
    listed
}
