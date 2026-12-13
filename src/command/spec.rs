#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FlagHelp {
    pub(crate) flag: &'static str,
    pub(crate) description: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CommandSpec {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) flags: &'static [FlagHelp],
}

const CONTEXT_FLAGS: &[FlagHelp] = &[FlagHelp {
    flag: "<n>",
    description: "Number of unified diff context lines",
}];

const DIFF_FLAGS: &[FlagHelp] = &[
    FlagHelp {
        flag: "-r, --rev <rev>",
        description: "Diff working copy against revision (default .)",
    },
    FlagHelp {
        flag: "-c, --change <rev>",
        description: "Show commit message and diff for revision",
    },
    FlagHelp {
        flag: "--stat",
        description: "Open diff stat view",
    },
];

const GOTO_FLAGS: &[FlagHelp] = &[FlagHelp {
    flag: "[rev]",
    description: "Revision to go to (selected commit in smartlog)",
}];

const LAND_FLAGS: &[FlagHelp] = &[FlagHelp {
    flag: "[pr]",
    description: "PR number to land (selected commit in smartlog)",
}];

const SHOW_FLAGS: &[FlagHelp] = &[
    FlagHelp {
        flag: "[rev]",
        description: "Revision to show (default . or selected commit)",
    },
    FlagHelp {
        flag: "--stat",
        description: "Open diff stat view",
    },
];

pub(crate) const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "addrm",
        description: "Run sl addrm",
        flags: &[],
    },
    CommandSpec {
        name: "context",
        description: "Set diff context lines <n>",
        flags: CONTEXT_FLAGS,
    },
    CommandSpec {
        name: "diff",
        description: "Open diff [-r <rev> | -c <rev>] [--stat]",
        flags: DIFF_FLAGS,
    },
    CommandSpec {
        name: "goto",
        description: "Run sl goto [rev]",
        flags: GOTO_FLAGS,
    },
    CommandSpec {
        name: "help",
        description: "Show help",
        flags: &[],
    },
    CommandSpec {
        name: "land",
        description: "Land PR stack via origin pr merge [pr]",
        flags: LAND_FLAGS,
    },
    CommandSpec {
        name: "next",
        description: "Run sl next",
        flags: &[],
    },
    CommandSpec {
        name: "prev",
        description: "Run sl prev",
        flags: &[],
    },
    CommandSpec {
        name: "show",
        description: "Show commit diff (--stat for stat)",
        flags: SHOW_FLAGS,
    },
    CommandSpec {
        name: "sl",
        description: "Open smartlog",
        flags: &[],
    },
];

pub(crate) fn command_names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|spec| spec.name)
}

pub(crate) fn resolve_command_name(name: &str) -> &str {
    if matches!(name, "co" | "checkout") {
        return "goto";
    }
    if let Some(exact) = COMMANDS.iter().find(|spec| spec.name == name) {
        return exact.name;
    }
    let mut matches = COMMANDS.iter().filter(|spec| spec.name.starts_with(name));
    match (matches.next(), matches.next()) {
        (Some(only), None) => only.name,
        _ => name,
    }
}
