use super::*;

pub(super) enum VersionWant {
    Any,
    Latest,
    Req(semver::VersionReq),
}

pub(super) fn version_want(requested: Option<&str>) -> Result<VersionWant, Failure> {
    match requested {
        None => Ok(VersionWant::Any),
        Some("latest") => Ok(VersionWant::Latest),
        Some(text) => {
            if semver::Version::parse(text).is_ok() {
                return semver::VersionReq::parse(&format!("={text}"))
                    .map(VersionWant::Req)
                    .map_err(|error| failure("unsupported_version", error.to_string()));
            }
            semver::VersionReq::parse(text)
                .map(VersionWant::Req)
                .map_err(|_| {
                    failure(
                        "unsupported_version",
                        format!(
                            "version {text:?} is a dist-tag or spec that cannot be checked offline"
                        ),
                    )
                })
        }
    }
}

impl VersionWant {
    pub(super) fn accepts(&self, installed: Option<&str>) -> bool {
        match self {
            VersionWant::Any | VersionWant::Latest => true,
            VersionWant::Req(requirement) => installed
                .and_then(|version| semver::Version::parse(version).ok())
                .is_some_and(|version| requirement.matches(&version)),
        }
    }

    pub(super) fn pinned(&self) -> bool {
        matches!(self, VersionWant::Req(_))
    }
}
