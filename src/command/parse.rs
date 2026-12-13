use crate::command::spec::resolve_command_name;

pub(crate) const UNKNOWN_COMMAND_PREFIX: &str = "unknown command: ";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DiffTarget {
    Default,
    Rev(String),
    Change(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Addrm,
    Context(u32),
    Diff { target: DiffTarget, stat: bool },
    Goto(Option<String>),
    Help,
    Land(Option<u64>),
    Prev,
    Next,
    Show { rev: Option<String>, stat: bool },
    Sl,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CommandParse {
    Empty,
    Command(Command),
    Error(String),
}

pub(crate) fn parse_command(input: &str) -> CommandParse {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return CommandParse::Empty;
    }
    let (name, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], trimmed[i..].trim()),
        None => (trimmed, ""),
    };
    match resolve_command_name(name) {
        "addrm" if rest.is_empty() => CommandParse::Command(Command::Addrm),
        "context" => match parse_context_command(rest) {
            Ok(n) => CommandParse::Command(Command::Context(n)),
            Err(err) => CommandParse::Error(err),
        },
        "diff" => match parse_diff_command(rest) {
            Ok(cmd) => CommandParse::Command(cmd),
            Err(err) => CommandParse::Error(err),
        },
        "goto" => {
            let rev = if rest.is_empty() {
                None
            } else {
                Some(rest.to_owned())
            };
            CommandParse::Command(Command::Goto(rev))
        }
        "help" if rest.is_empty() => CommandParse::Command(Command::Help),
        "land" => match parse_land_command(rest) {
            Ok(pr) => CommandParse::Command(Command::Land(pr)),
            Err(err) => CommandParse::Error(err),
        },
        "prev" if rest.is_empty() => CommandParse::Command(Command::Prev),
        "next" if rest.is_empty() => CommandParse::Command(Command::Next),
        "show" => match parse_show_command(rest) {
            Some(cmd) => CommandParse::Command(cmd),
            None => CommandParse::Error(format!("{UNKNOWN_COMMAND_PREFIX}{trimmed}")),
        },
        "sl" if rest.is_empty() => CommandParse::Command(Command::Sl),
        _ => CommandParse::Error(format!("{UNKNOWN_COMMAND_PREFIX}{trimmed}")),
    }
}

/// Parse the single numeric argument of `:context <n>`.
fn parse_context_command(rest: &str) -> Result<u32, String> {
    let mut tokens = rest.split_whitespace();
    let Some(token) = tokens.next() else {
        return Err(String::from("context: missing line count"));
    };
    if let Some(extra) = tokens.next() {
        return Err(format!("context: unexpected argument: {extra}"));
    }
    token
        .parse::<u32>()
        .map_err(|_| format!("context: invalid line count: {token}"))
}

/// Parse the optional PR number argument of `:land [pr]`.
fn parse_land_command(rest: &str) -> Result<Option<u64>, String> {
    let mut tokens = rest.split_whitespace();
    let Some(token) = tokens.next() else {
        return Ok(None);
    };
    if let Some(extra) = tokens.next() {
        return Err(format!("land: unexpected argument: {extra}"));
    }
    let digits = token.strip_prefix('#').unwrap_or(token);
    let pr = digits
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("land: invalid PR number: {token}"))?;
    Ok(Some(pr))
}

fn parse_diff_command(rest: &str) -> Result<Command, String> {
    let mut stat = false;
    let mut rev: Option<String> = None;
    let mut change: Option<String> = None;
    let mut tokens = rest.split_whitespace();
    while let Some(token) = tokens.next() {
        match token {
            "--stat" => {
                if stat {
                    return Err(String::from("diff: duplicate --stat"));
                }
                stat = true;
            }
            "-r" | "--rev" => {
                let Some(val) = tokens.next() else {
                    return Err(format!("diff: missing value for {token}"));
                };
                if rev.is_some() {
                    return Err(String::from("diff: duplicate -r"));
                }
                rev = Some(val.to_owned());
            }
            "-c" | "--change" => {
                let Some(val) = tokens.next() else {
                    return Err(format!("diff: missing value for {token}"));
                };
                if change.is_some() {
                    return Err(String::from("diff: duplicate -c"));
                }
                change = Some(val.to_owned());
            }
            other => {
                return Err(format!("diff: unexpected argument: {other}"));
            }
        }
    }
    match (rev, change) {
        (Some(_), Some(_)) => Err(String::from("diff: -r and -c cannot be used together")),
        (None, None) => Ok(Command::Diff {
            target: DiffTarget::Default,
            stat,
        }),
        (Some(rev), None) => Ok(Command::Diff {
            target: DiffTarget::Rev(rev),
            stat,
        }),
        (None, Some(change)) => Ok(Command::Diff {
            target: DiffTarget::Change(change),
            stat,
        }),
    }
}

fn parse_show_command(rest: &str) -> Option<Command> {
    let mut stat = false;
    let mut rev: Option<String> = None;
    for token in rest.split_whitespace() {
        if token == "--stat" {
            if stat {
                return None;
            }
            stat = true;
        } else if token.starts_with('-') {
            return None;
        } else if rev.is_none() {
            rev = Some(token.to_owned());
        } else {
            return None;
        }
    }
    Some(Command::Show { rev, stat })
}

#[cfg(test)]
mod tests {
    use crate::command::parse::Command;
    use crate::command::parse::CommandParse;
    use crate::command::parse::DiffTarget;
    use crate::command::parse::parse_command;

    #[test]
    fn test_parse_command() {
        assert_eq!(CommandParse::Empty, parse_command(""));
        assert_eq!(CommandParse::Empty, parse_command("   "));
        assert_eq!(
            CommandParse::Command(Command::Addrm),
            parse_command("addrm")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: addrm extra")),
            parse_command("addrm extra")
        );
        assert_eq!(
            CommandParse::Command(Command::Context(0)),
            parse_command("context 0")
        );
        assert_eq!(
            CommandParse::Command(Command::Context(12)),
            parse_command("context 12")
        );
        assert_eq!(
            CommandParse::Command(Command::Context(5)),
            parse_command("c 5")
        );
        assert_eq!(
            CommandParse::Error(String::from("context: missing line count")),
            parse_command("context")
        );
        assert_eq!(
            CommandParse::Error(String::from("context: invalid line count: abc")),
            parse_command("context abc")
        );
        assert_eq!(
            CommandParse::Error(String::from("context: invalid line count: -1")),
            parse_command("context -1")
        );
        assert_eq!(
            CommandParse::Error(String::from("context: unexpected argument: extra")),
            parse_command("context 3 extra")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: false,
            }),
            parse_command("diff -r prev")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Change(String::from("abc123")),
                stat: false,
            }),
            parse_command("diff -c abc123")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: true,
            }),
            parse_command("diff --stat -r prev")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Change(String::from(".")),
                stat: true,
            }),
            parse_command("diff -c . --stat")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: false,
            }),
            parse_command("diff")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: false,
            }),
            parse_command("di")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: true,
            }),
            parse_command("di -r prev --stat")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: true,
            }),
            parse_command("diff --stat")
        );
        assert_eq!(
            CommandParse::Error(String::from("diff: -r and -c cannot be used together")),
            parse_command("diff -r a -c b")
        );
        assert_eq!(
            CommandParse::Error(String::from("diff: missing value for -r")),
            parse_command("diff -r")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(None)),
            parse_command("goto")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(None)),
            parse_command("co")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(None)),
            parse_command("checkout")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("aaaa")))),
            parse_command("goto aaaa")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("main")))),
            parse_command("co   main ")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("1234")))),
            parse_command("checkout 1234")
        );
        assert_eq!(CommandParse::Command(Command::Help), parse_command("h"));
        assert_eq!(CommandParse::Command(Command::Help), parse_command("help"));
        assert_eq!(
            CommandParse::Command(Command::Help),
            parse_command("  help  ")
        );
        assert_eq!(
            CommandParse::Command(Command::Land(None)),
            parse_command("land")
        );
        assert_eq!(
            CommandParse::Command(Command::Land(Some(2078530))),
            parse_command("land 2078530")
        );
        assert_eq!(
            CommandParse::Command(Command::Land(Some(2078530))),
            parse_command("land #2078530")
        );
        assert_eq!(
            CommandParse::Error(String::from("land: invalid PR number: 0")),
            parse_command("land 0")
        );
        assert_eq!(
            CommandParse::Error(String::from("land: invalid PR number: abc")),
            parse_command("land abc")
        );
        assert_eq!(
            CommandParse::Error(String::from("land: unexpected argument: extra")),
            parse_command("land 12 extra")
        );
        assert_eq!(CommandParse::Command(Command::Prev), parse_command("prev"));
        assert_eq!(CommandParse::Command(Command::Next), parse_command("next"));
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: None,
                stat: false,
            }),
            parse_command("show")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: None,
                stat: true,
            }),
            parse_command("show --stat")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: false,
            }),
            parse_command("show abc123")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: true,
            }),
            parse_command("show --stat abc123")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: true,
            }),
            parse_command("show abc123 --stat")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: show --bogus")),
            parse_command("show --bogus")
        );
        assert_eq!(CommandParse::Command(Command::Sl), parse_command("sl"));
        assert_eq!(
            CommandParse::Error(String::from("unknown command: foo")),
            parse_command("foo")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: help extra")),
            parse_command("help extra")
        );
    }

    #[test]
    fn test_parse_command_unique_prefix_and_ambiguous_error() {
        assert_eq!(CommandParse::Command(Command::Addrm), parse_command("a"));
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: false,
            }),
            parse_command("d")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: false,
            }),
            parse_command("d -r prev")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("main")))),
            parse_command("g main")
        );
        assert_eq!(CommandParse::Command(Command::Help), parse_command("he"));
        assert_eq!(
            CommandParse::Command(Command::Land(None)),
            parse_command("l")
        );
        assert_eq!(
            CommandParse::Command(Command::Land(Some(42))),
            parse_command("l #42")
        );
        assert_eq!(CommandParse::Command(Command::Next), parse_command("n"));
        assert_eq!(CommandParse::Command(Command::Prev), parse_command("p"));
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: false,
            }),
            parse_command("sh abc123")
        );
        // `s` matches both `show` and `sl`, so it is an error.
        assert_eq!(
            CommandParse::Error(String::from("unknown command: s")),
            parse_command("s")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: s --stat")),
            parse_command("s --stat")
        );
    }
}
