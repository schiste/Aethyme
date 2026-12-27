//! Parsing the tool's command line.

use super::*;

pub(super) fn parse_options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut dist = None;
    let mut tag = None;
    let mut source_sha = None;
    let mut channel = None;
    let mut output = None;
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("{flag} requires a value"))?;
        match flag.as_str() {
            "--dist" => dist = Some(PathBuf::from(value)),
            "--tag" => tag = Some(value),
            "--source-sha" => source_sha = Some(value),
            "--channel" => channel = Some(value),
            "--output" => output = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    Ok(Options {
        dist: dist.ok_or("missing --dist")?,
        tag: tag.ok_or("missing --tag")?,
        source_sha: source_sha.ok_or("missing --source-sha")?,
        channel: channel.ok_or("missing --channel")?,
        output: output.ok_or("missing --output")?,
    })
}
