use super::*;

/// What an argv starts, as far as matching needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Invocation {
    /// `aethyme mcp connect ...`: already managed.
    Connect,
    /// A program, by basename, and its arguments.
    Direct { program: String, rest: Vec<String> },
    /// A launcher: the package specs it installs or runs, the binary it
    /// runs when that is named separately (`pnpm exec X`, `npx -p P X`),
    /// and the arguments after the package or binary.
    Launch {
        launcher: &'static str,
        packages: Vec<String>,
        bin: Option<String>,
        rest: Vec<String>,
    },
    /// A form that cannot be read unambiguously.
    Unknown,
}

pub(super) fn basename(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// The launcher a `node <script>` interpreter form runs, by the script's
/// basename (what `ps` shows for a launcher started through its shebang).
pub(super) fn launcher_script(script: &str) -> Option<&'static str> {
    match basename(script) {
        "npx" | "npx-cli.js" => Some("npx"),
        "npm" | "npm-cli.js" => Some("npm"),
        "pnpm" | "pnpm.cjs" | "pnpm.js" => Some("pnpm"),
        "pnpx" | "pnpx.cjs" | "pnpx.js" => Some("pnpx"),
        "yarn" | "yarn.js" | "yarn.cjs" => Some("yarn"),
        "bunx" => Some("bunx"),
        _ => None,
    }
}

pub(super) fn direct(program: &str, argv: &[String]) -> Invocation {
    Invocation::Direct {
        program: program.to_string(),
        rest: argv[1..].to_vec(),
    }
}

/// Where the launcher form of a top-level argv starts reading: the
/// launcher's name and the index of its first option.
pub(super) fn launcher_start(argv: &[String]) -> Option<(&'static str, usize)> {
    let word = |index: usize| argv.get(index).map(String::as_str);
    match basename(argv.first()?) {
        "npx" => Some(("npx", 1)),
        "npm" if matches!(word(1), Some("exec" | "x")) => Some(("npm exec", 2)),
        "pnpm" if word(1) == Some("dlx") => Some(("pnpm dlx", 2)),
        "pnpx" => Some(("pnpx", 1)),
        "bunx" => Some(("bunx", 1)),
        "bun" if word(1) == Some("x") => Some(("bun x", 2)),
        "yarn" if word(1) == Some("dlx") => Some(("yarn dlx", 2)),
        _ => None,
    }
}
