use super::*;

pub(super) struct Options {
    pub(super) json: bool,
    pub(super) from_worktree: bool,
    pub(super) name: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) repo: Option<String>,
    pub(super) yes: bool,
    pub(super) digest: Option<String>,
}

pub(super) fn parse_options(args: &[String], allow: &[&str]) -> Result<Options, String> {
    let mut options = Options {
        json: false,
        from_worktree: false,
        name: None,
        agent: None,
        repo: None,
        yes: false,
        digest: None,
    };
    let mut index = 0;
    while index < args.len() {
        let word = args[index].as_str();
        let take_value = |index: &mut usize| -> Result<String, String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("{word} needs a value"))
        };
        match word {
            "--json" if allow.contains(&"--json") => options.json = true,
            "--from-worktree" if allow.contains(&"--from-worktree") => options.from_worktree = true,
            "--name" if allow.contains(&"--name") => options.name = Some(take_value(&mut index)?),
            "--agent" if allow.contains(&"--agent") => {
                options.agent = Some(take_value(&mut index)?);
            }
            "--repo" if allow.contains(&"--repo") => {
                options.repo = Some(take_value(&mut index)?);
            }
            "--yes" if allow.contains(&"--yes") => options.yes = true,
            "--digest" if allow.contains(&"--digest") => {
                options.digest = Some(take_value(&mut index)?);
            }
            option if option.starts_with('-') => return Err(format!("unknown option {option}")),
            value if allow.contains(&"<name>") && options.name.is_none() => {
                options.name = Some(value.to_string());
            }
            value => return Err(format!("unexpected argument {value}")),
        }
        index += 1;
    }
    Ok(options)
}

pub(super) fn load_for(cwd: &std::path::Path, only: Option<&str>) -> Loaded {
    config::load(&Sources::discover(cwd), &GitCheckouts, only)
}
