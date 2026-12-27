use super::*;

/// Launcher options that take no value and change nothing about what runs.
pub(super) const FLAG_OPTIONS: &[&str] = &[
    "-y",
    "--yes",
    "--no",
    "--no-install",
    "--prefer-offline",
    "--prefer-online",
    "--ignore-existing",
    "-q",
    "--quiet",
    "-s",
    "--silent",
    "--bun",
];

/// A launcher's options read: `--package` values, the index of the first
/// positional word, and whether a `--` came before it.
pub(super) struct Scanned {
    pub(super) packages: Vec<String>,
    pub(super) positional: usize,
    pub(super) separated: bool,
}

pub(super) fn scan_launcher(argv: &[String], start: usize) -> Option<Scanned> {
    let mut packages = Vec::new();
    let mut index = start;
    let mut separated = false;
    while let Some(word) = argv.get(index) {
        if let Some(value) = word.strip_prefix("--package=") {
            packages.push(value.to_string());
            index += 1;
            continue;
        }
        match word.as_str() {
            flag if FLAG_OPTIONS.contains(&flag) => index += 1,
            "-p" | "--package" => {
                packages.push(argv.get(index + 1)?.clone());
                index += 2;
            }
            "--" => {
                index += 1;
                separated = true;
                break;
            }
            option if option.starts_with('-') => return None,
            _ => break,
        }
    }
    Some(Scanned {
        packages,
        positional: index,
        separated,
    })
}

/// `npx`, `npm exec`, `pnpm dlx`, `pnpx`, `bunx`, `bun x`, `yarn dlx`:
/// options, then a package spec (or, after `--package`, the binary).
pub(super) fn npx_like(argv: &[String], start: usize, launcher: &'static str) -> Invocation {
    let Some(scanned) = scan_launcher(argv, start) else {
        return Invocation::Unknown;
    };
    let Some(positional) = argv.get(scanned.positional).cloned() else {
        return Invocation::Unknown;
    };
    let mut rest = argv[scanned.positional + 1..].to_vec();
    // `npm exec` reads options after the package as its own until a `--`,
    // which it consumes; the caller's arguments are what follows.
    if launcher == "npm exec"
        && !scanned.separated
        && let Some(end) = rest.iter().position(|word| word == "--")
    {
        rest.remove(end);
    }
    if scanned.packages.is_empty() {
        Invocation::Launch {
            launcher,
            packages: vec![positional],
            bin: None,
            rest,
        }
    } else {
        Invocation::Launch {
            launcher,
            packages: scanned.packages,
            bin: Some(positional),
            rest,
        }
    }
}

/// `pnpm exec [--] X ...`: X is an installed binary.
pub(super) fn pnpm_exec(argv: &[String]) -> Invocation {
    let mut index = 2;
    if argv.get(index).map(String::as_str) == Some("--") {
        index += 1;
    }
    match argv.get(index) {
        Some(bin) if !bin.starts_with('-') => Invocation::Launch {
            launcher: "pnpm exec",
            packages: Vec::new(),
            bin: Some(bin.clone()),
            rest: argv[index + 1..].to_vec(),
        },
        _ => Invocation::Unknown,
    }
}
