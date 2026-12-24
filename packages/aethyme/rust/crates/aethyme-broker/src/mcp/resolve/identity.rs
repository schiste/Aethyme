use super::*;

impl FileIdentity {
    pub fn of(path: &Path) -> std::io::Result<Self> {
        let canonical = path.canonicalize()?;
        let metadata = canonical.metadata()?;
        Ok(Self {
            path: canonical,
            size: metadata.len(),
            mtime_s: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
        })
    }
}

/// The argv that runs `path` with `rest`, and its identity.
pub(super) fn finalize(
    path: &Path,
    rest: &[String],
    path_env: Option<&OsStr>,
) -> Result<Finalized, Failure> {
    let file = FileIdentity::of(path)
        .map_err(|error| failure("program_not_found", format!("{}: {error}", path.display())))?;
    let metadata = file
        .path
        .metadata()
        .map_err(|error| failure("program_not_found", error.to_string()))?;
    if !metadata.is_file() {
        return Err(failure(
            "program_not_found",
            format!("{} is not a file", path.display()),
        ));
    }
    let executable = metadata.permissions().mode() & 0o111 != 0;
    let shown = path.to_string_lossy().into_owned();
    let mut notes = Vec::new();
    let shebang = read_shebang(&file.path);
    let Some(line) = &shebang else {
        if !executable {
            return Err(failure(
                "not_executable",
                format!("{} is neither executable nor a script", path.display()),
            ));
        }
        return Ok(Finalized {
            argv: std::iter::once(shown).chain(rest.iter().cloned()).collect(),
            identity: ExecutableIdentity {
                file,
                shebang: None,
                interpreter: None,
            },
            notes,
            node_path: None,
        });
    };
    let mut words = line.split_whitespace();
    let interpreter = words.next().unwrap_or_default().to_string();
    let mut extra: Vec<String> = words.map(str::to_string).collect();

    if program_name(&interpreter) == "env" {
        if extra.first().map(String::as_str) == Some("-S") {
            extra.remove(0);
        }
        if extra.is_empty() {
            return Err(failure(
                "interpreter_not_found",
                format!("{}: `#!{line}` names no program", path.display()),
            ));
        }
        let program = extra.remove(0);
        let program_path = search_path(&program, path_env).ok_or_else(|| {
            failure(
                "interpreter_not_found",
                format!(
                    "{} starts with `#!{line}` and {program} is not on the caller's PATH",
                    path.display()
                ),
            )
        })?;
        let interpreter = FileIdentity::of(&program_path).ok();
        let mut argv = vec![program_path.to_string_lossy().into_owned()];
        argv.extend(extra);
        argv.push(shown);
        argv.extend(rest.iter().cloned());
        return Ok(Finalized {
            argv,
            identity: ExecutableIdentity {
                file,
                shebang,
                interpreter,
            },
            notes,
            node_path: None,
        });
    }

    let Ok(interpreter_identity) = FileIdentity::of(Path::new(&interpreter)) else {
        return Err(failure(
            "interpreter_not_found",
            format!(
                "{} starts with `#!{line}`, which does not exist",
                path.display()
            ),
        ));
    };

    if is_shell(&interpreter)
        && let Ok(text) = std::fs::read_to_string(&file.path)
        && let Some(shim_dir) = path.parent()
        && let Some(shim) = parse_node_shim(&text, shim_dir)
    {
        // The shim prefers a `node` beside it, as the shim itself does.
        let local = shim_dir.join("node");
        let node = if is_executable_file(&local) {
            Some(local)
        } else {
            search_path("node", path_env)
        };
        if let Some(node) = node
            && let (Ok(target), Ok(node_identity)) =
                (FileIdentity::of(&shim.target), FileIdentity::of(&node))
        {
            notes.push(format!(
                "package-manager shim {} read to its target; node starts it directly",
                path.display()
            ));
            let mut argv = vec![
                node.to_string_lossy().into_owned(),
                shim.target.to_string_lossy().into_owned(),
            ];
            argv.extend(rest.iter().cloned());
            return Ok(Finalized {
                argv,
                identity: ExecutableIdentity {
                    file: target,
                    shebang: Some("node".into()),
                    interpreter: Some(node_identity),
                },
                notes,
                node_path: shim.node_path,
            });
        }
        notes.push("a shell shim whose node is not on the caller's PATH; it is kept".into());
    } else if is_shell(&interpreter) {
        notes.push("a shell shim kept as it is: it execs its target".into());
    }

    let argv = if executable {
        std::iter::once(shown).chain(rest.iter().cloned()).collect()
    } else {
        let mut argv = vec![interpreter];
        argv.extend(extra);
        argv.push(shown);
        argv.extend(rest.iter().cloned());
        argv
    };
    Ok(Finalized {
        argv,
        identity: ExecutableIdentity {
            file,
            shebang,
            interpreter: Some(interpreter_identity),
        },
        notes,
        node_path: None,
    })
}
