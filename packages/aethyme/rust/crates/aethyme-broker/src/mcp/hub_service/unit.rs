use super::*;

/// Everything the unit file is rendered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub home: PathBuf,
    pub uid: u32,
    pub executable: PathBuf,
    pub directory: PathBuf,
    pub unit_path: PathBuf,
    pub log: PathBuf,
    pub environment: Vec<(String, String)>,
}

/// The plan for this user, executable and hub directory.
pub fn plan(
    home: &Path,
    uid: u32,
    executable_path: &Path,
    directory: &Path,
    environment: &[(OsString, OsString)],
) -> io::Result<Plan> {
    if uid == 0 || !home.is_absolute() {
        return Err(invalid(
            "the hub service needs a non-root user and an absolute HOME",
        ));
    }
    let executable = executable(executable_path)?;
    if !directory.is_absolute() {
        return Err(invalid("the hub directory must be an absolute path"));
    }
    let mut environment: Vec<(String, String)> = environment
        .iter()
        .filter_map(|(name, value)| Some((name.to_str()?.to_string(), value.to_str()?.to_string())))
        .collect();
    environment.sort();
    environment.dedup_by(|a, b| a.0 == b.0);
    Ok(Plan {
        unit_path: home.join(UNIT_DIRECTORY).join(format!("{LABEL}.plist")),
        log: directory.join("service.log"),
        home: home.to_path_buf(),
        uid,
        executable,
        directory: directory.to_path_buf(),
        environment,
    })
}

/// The unit file text.
pub fn render_unit(plan: &Plan) -> io::Result<String> {
    let mut environment = String::new();
    for (name, value) in &plan.environment {
        environment.push_str(&format!(
            "    <key>{}</key>\n    <string>{}</string>\n",
            xml(name)?,
            xml(value)?
        ));
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n\
  <key>Label</key>\n  <string>{LABEL}</string>\n\
{program}\
  <key>WorkingDirectory</key>\n  <string>{dir}</string>\n\
  <key>EnvironmentVariables</key>\n  <dict>\n{environment}  </dict>\n\
  <key>RunAtLoad</key>\n  <false/>\n\
  <key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n\
  <key>ThrottleInterval</key>\n  <integer>5</integer>\n\
  <key>StandardOutPath</key>\n  <string>/dev/null</string>\n\
  <key>StandardErrorPath</key>\n  <string>{log}</string>\n\
</dict>\n</plist>\n",
        program = program_block(plan)?,
        dir = xml(text(&plan.directory)?)?,
        log = xml(text(&plan.log)?)?,
    ))
}

/// The `ProgramArguments` entry: which binary serves which directory.
pub(super) fn program_block(plan: &Plan) -> io::Result<String> {
    Ok(format!(
        "  <key>ProgramArguments</key>\n  <array>\n    <string>{}</string>\n    <string>mcp</string>\n    <string>hub</string>\n    <string>serve</string>\n    <string>{}</string>\n    <string>--launchd</string>\n  </array>\n",
        xml(text(&plan.executable)?)?,
        xml(text(&plan.directory)?)?,
    ))
}
