use super::*;

impl HttpAuth {
    pub(super) fn parse(text: &str) -> Option<Self> {
        if text == "none" {
            return Some(Self::None);
        }
        if let Some(name) = text.strip_prefix("bearer_env:") {
            return super::super::envfile::valid_name(name).then(|| Self::BearerEnv {
                name: name.to_string(),
            });
        }
        let flag = text.strip_prefix("bearer_file:")?;
        let flag_ok = flag.starts_with('-')
            && flag.len() > 1
            && flag.chars().all(|c| c.is_ascii_graphic() && c != '=');
        flag_ok.then(|| Self::BearerFile {
            flag: flag.to_string(),
        })
    }
}
