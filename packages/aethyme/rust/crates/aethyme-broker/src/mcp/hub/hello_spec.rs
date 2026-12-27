use super::*;

pub(super) fn spec_digest(
    argv: &[String],
    cwd: &Path,
    env: &[(String, String)],
    http_path: Option<&str>,
    http_auth: Option<&HttpAuth>,
) -> String {
    let material = json!({
        "argv": argv, "cwd": cwd, "env": env, "http_path": http_path, "http_auth": http_auth,
    });
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&material).unwrap_or_default())
    )
}

pub(super) fn spec_from_hello(hello: &Value) -> Option<(String, Spec)> {
    let key = hello.get("key")?.as_str()?.to_string();
    if key.len() < 12 || !key.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let argv: Vec<String> = hello
        .get("argv")?
        .as_array()?
        .iter()
        .map(|value| value.as_str().map(str::to_string))
        .collect::<Option<_>>()?;
    if argv.is_empty() {
        return None;
    }
    let env: Vec<(String, String)> = hello
        .get("env")?
        .as_array()?
        .iter()
        .map(|pair| {
            let pair = pair.as_array()?;
            Some((
                pair.first()?.as_str()?.to_string(),
                pair.get(1)?.as_str()?.to_string(),
            ))
        })
        .collect::<Option<_>>()?;
    let cwd = PathBuf::from(hello.get("cwd")?.as_str()?);
    let (http_path, http_auth) = match hello.get("transport").and_then(Value::as_str) {
        None | Some("stdio") => (None, None),
        Some("http") => {
            let path = hello.get("path")?.as_str()?;
            if !path.starts_with('/') || !path.chars().all(|c| c.is_ascii_graphic()) {
                return None;
            }
            let auth: HttpAuth = serde_json::from_value(hello.get("auth")?.clone()).ok()?;
            (Some(path.to_string()), Some(auth))
        }
        Some(_) => return None,
    };
    let digest = spec_digest(&argv, &cwd, &env, http_path.as_deref(), http_auth.as_ref());
    Some((
        key,
        Spec {
            name: hello.get("name")?.as_str()?.to_string(),
            argv,
            cwd,
            env,
            digest,
            http_path,
            http_auth,
        },
    ))
}
