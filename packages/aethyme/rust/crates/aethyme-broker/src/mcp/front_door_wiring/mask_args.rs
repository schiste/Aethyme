use super::*;

/// A command-line argument for the diff. Credentials hide in values in too
/// many shapes (`--header X`, `-e NAME=v`, `-pSECRET`, `sh -c "<script>"`, a
/// bare positional) to find them, so every value is hidden and only flag
/// names remain: a strict flag name stays, `--name=value` becomes
/// `--name=***` (only for a plain name), an attached short option `-Xvalue`
/// becomes `-X***`, and everything else is `***`.
pub(super) fn mask_arg(text: &str) -> String {
    if strict_flag(text) {
        return text.to_string();
    }
    if let Some((name, _)) = text.split_once('=')
        && long_flag_name(name)
    {
        return format!("{name}=***");
    }
    let mut chars = text.chars();
    if chars.next() == Some('-')
        && let Some(letter) = chars.next().filter(char::is_ascii_alphabetic)
        && text.len() > 2
    {
        return format!("-{letter}***");
    }
    "***".to_string()
}

/// `mask_arg` over a whole argument list. The element after a secret-like
/// flag is always `***`, whatever it looks like.
pub(super) fn mask_arg_list(items: &[String]) -> Vec<String> {
    let mut after_secret = false;
    items
        .iter()
        .map(|text| {
            if after_secret {
                after_secret = false;
                return "***".to_string();
            }
            after_secret = strict_flag(text) && secretive(text);
            mask_arg(text)
        })
        .collect()
}

pub(super) fn hide_json(value: &mut Value) {
    match value {
        Value::String(text) => *text = "***".into(),
        Value::Array(items) => items.iter_mut().for_each(hide_json),
        Value::Object(map) => map.values_mut().for_each(hide_json),
        _ => {}
    }
}

pub(super) fn mask_args(args: &mut [Value]) {
    let texts: Vec<String> = args
        .iter()
        .map(|argument| argument.as_str().unwrap_or_default().to_string())
        .collect();
    let masked = mask_arg_list(&texts);
    for (argument, text) in args.iter_mut().zip(masked) {
        if argument.is_string() {
            *argument = Value::String(text);
        } else {
            hide_json(argument);
        }
    }
}
