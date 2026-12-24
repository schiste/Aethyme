use super::*;

pub(super) fn classify(argv: &[String], depth: u8) -> Invocation {
    let Some(first) = argv.first() else {
        return Invocation::Unknown;
    };
    if depth > MAX_WRAPPER_DEPTH {
        return Invocation::Unknown;
    }
    let program = basename(first);
    let word = |index: usize| argv.get(index).map(String::as_str);
    match program {
        "aethyme" if word(1) == Some("mcp") && word(2) == Some("connect") => Invocation::Connect,
        "env" => match strip_env(argv) {
            Some(rest) if !rest.is_empty() => classify(rest, depth + 1),
            _ => Invocation::Unknown,
        },
        "sh" | "bash" | "dash" | "zsh" if word(1) == Some("-c") => {
            if argv.len() != 3 {
                return Invocation::Unknown;
            }
            match simple_command(&argv[2]) {
                Some(words) => classify(&words, depth + 1),
                None => Invocation::Unknown,
            }
        }
        "node" | "nodejs" | "bun" if word(1).and_then(launcher_script).is_some() => {
            let launcher = word(1).and_then(launcher_script).unwrap_or_default();
            let mut inner = vec![launcher.to_string()];
            inner.extend(argv[2..].iter().cloned());
            classify(&inner, depth + 1)
        }
        "pnpm" if word(1) == Some("exec") => pnpm_exec(argv),
        _ => match launcher_start(argv) {
            Some((launcher, start)) => npx_like(argv, start, launcher),
            None => direct(program, argv),
        },
    }
}

/// The command `env [options] [NAME=VALUE ...] command ...` runs; `None`
/// for options it does not read unambiguously.
pub(super) fn strip_env(argv: &[String]) -> Option<&[String]> {
    let mut index = 1;
    while let Some(word) = argv.get(index) {
        match word.as_str() {
            "-i" | "--ignore-environment" | "-" => index += 1,
            "-u" | "--unset" => index += 2,
            "--" => return argv.get(index + 1..),
            option if option.starts_with("--unset=") => index += 1,
            option if option.starts_with("-u") && option.len() > 2 => index += 1,
            option if option.starts_with('-') => return None,
            assignment if assignment.contains('=') => index += 1,
            _ => return argv.get(index..),
        }
    }
    None
}
