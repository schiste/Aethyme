use super::*;

pub(super) fn parse_launcher(argv: &[String]) -> Result<Launch, Failure> {
    let unsupported = |what: &str| {
        Err(failure(
            "unsupported_launcher_form",
            format!(
                "{what} is a package-manager launcher this build does not resolve; it is never \
                 run by resolution"
            ),
        ))
    };
    match program_name(&argv[0]) {
        "pnpm" => {
            if argv.get(1).map(String::as_str) != Some("exec") {
                return unsupported("`pnpm` other than `pnpm exec`");
            }
            let mut index = 2;
            if argv.get(index).map(String::as_str) == Some("--") {
                index += 1;
            }
            match argv.get(index) {
                Some(bin) if !bin.starts_with('-') => Ok(Launch::Bin {
                    launcher: "pnpm exec",
                    bin: bin.clone(),
                    rest: argv[index + 1..].to_vec(),
                }),
                Some(option) => Err(failure(
                    "unsupported_launcher_form",
                    format!("`pnpm exec` option {option} is not resolved"),
                )),
                None => Err(failure(
                    "unsupported_launcher_form",
                    "`pnpm exec` names no binary",
                )),
            }
        }
        "npm" => {
            if argv.get(1).map(String::as_str) != Some("exec") {
                return unsupported("`npm` other than `npm exec`");
            }
            parse_npx_like(argv, 2, "npm exec")
        }
        "npx" => parse_npx_like(argv, 1, "npx"),
        "yarn" => unsupported("`yarn`"),
        "bunx" => unsupported("`bunx`"),
        "pnpx" => unsupported("`pnpx`"),
        "bun" if matches!(argv.get(1).map(String::as_str), Some("x" | "run")) => {
            unsupported("`bun x` / `bun run`")
        }
        _ => Ok(Launch::Direct),
    }
}

pub(super) fn parse_npx_like(
    argv: &[String],
    start: usize,
    launcher: &'static str,
) -> Result<Launch, Failure> {
    let mut index = start;
    let mut separated = false;
    while let Some(word) = argv.get(index) {
        match word.as_str() {
            "-y" | "--yes" | "--no-install" | "--prefer-offline" | "-q" | "--quiet" => index += 1,
            "--" => {
                index += 1;
                separated = true;
                break;
            }
            option if option.starts_with('-') => {
                return Err(failure(
                    "unsupported_launcher_form",
                    format!("`{launcher}` option {option} is not resolved"),
                ));
            }
            _ => break,
        }
    }
    let Some(word) = argv.get(index) else {
        return Err(failure(
            "unsupported_launcher_form",
            format!("`{launcher}` names no package"),
        ));
    };
    let Some(spec) = parse_spec(word) else {
        return Err(failure(
            "unsupported_launcher_form",
            format!(
                "{word:?} is not a registry package name (paths, URLs and git specs are not resolved)"
            ),
        ));
    };
    let mut rest = argv[index + 1..].to_vec();
    // `npm exec` reads options after the package as its own unless a `--`
    // ends them (and consumes that `--`); `npx` passes everything after the
    // package to the command.
    if launcher == "npm exec" && !separated {
        let end = rest.iter().position(|word| word == "--");
        let before = &rest[..end.unwrap_or(rest.len())];
        if let Some(option) = before.iter().find(|word| word.starts_with('-')) {
            return Err(failure(
                "unsupported_launcher_form",
                format!(
                    "`npm exec` would read {option} as its own option; put the server's \
                     arguments after `--`"
                ),
            ));
        }
        if let Some(end) = end {
            rest.remove(end);
        }
    }
    Ok(Launch::Package {
        launcher,
        spec,
        rest,
    })
}
