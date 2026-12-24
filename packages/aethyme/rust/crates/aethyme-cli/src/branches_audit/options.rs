//! `repo branches audit` options.

use super::*;

impl Options {
    pub(super) fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Options {
            repo: PathBuf::from("."),
            remote: "origin".to_string(),
            use_gh: true,
            json: false,
        };
        let mut repo_given = false;
        let mut index = 0;
        while index < args.len() {
            let arg = args[index].as_str();
            match arg {
                "--json-output" | "--json" => options.json = true,
                "--no-gh" => options.use_gh = false,
                "--remote" => {
                    index += 1;
                    options.remote = args
                        .get(index)
                        .ok_or("option '--remote' requires a value")?
                        .clone();
                }
                _ if arg.starts_with("--remote=") => {
                    options.remote = arg["--remote=".len()..].to_string();
                }
                _ if arg.starts_with('-') => return Err(format!("no such option: {arg}")),
                _ if !repo_given => {
                    options.repo = PathBuf::from(arg);
                    repo_given = true;
                }
                _ => return Err(format!("unexpected argument: {arg}")),
            }
            index += 1;
        }
        Ok(options)
    }
}
