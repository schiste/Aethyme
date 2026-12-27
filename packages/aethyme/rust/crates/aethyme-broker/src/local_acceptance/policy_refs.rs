//! Committed policies and the refs they are read from.

use super::*;

type CommittedPolicies = (
    Vec<u8>,
    crate::ReviewPolicy,
    crate::ShipPublicationPolicy,
    Option<Vec<u8>>,
);

pub(super) fn policies(
    carrier: &GitCarrier,
    commit: &str,
) -> Result<CommittedPolicies, AcceptanceError> {
    let commit = sha(commit)?;
    // `.aethyme/config` in either format (#1223), as TOML text.
    let text = aethyme_config::try_read_config_text_with(
        aethyme_config::CONFIG_DIR,
        "config",
        |relpath| {
            archive::raw_file_at_commit(carrier.repo.root(), &commit, relpath.as_bytes())?
                .map(|bytes| String::from_utf8(bytes).map_err(|_| invalid("policy UTF-8")))
                .transpose()
        },
    )?
    .and_then(|text| {
        text.map(|text| text.toml_text().map(|toml| toml.into_owned()))
            .transpose()
    })
    .map_err(|error| invalid(&error.to_string()))?
    .unwrap_or_default()
    .into_bytes();
    let utf = std::str::from_utf8(&text).map_err(|_| invalid("policy UTF-8"))?;
    let review = crate::ReviewPolicy::from_config_text(utf)?;
    let publication = crate::ShipPublicationPolicy::from_config_text(utf)?;
    let a = archive::raw_file_at_commit(carrier.repo.root(), &commit, b".mergify.yml")?;
    let b = archive::raw_file_at_commit(carrier.repo.root(), &commit, b".mergify.yaml")?;
    if a.is_some() && b.is_some() {
        return Err(invalid("ambiguous Mergify policy paths"));
    }
    Ok((text, review, publication, a.or(b)))
}

pub(super) fn query_ref(
    carrier: &GitCarrier,
    reference: &str,
) -> Result<Option<String>, AcceptanceError> {
    Ok(
        crate::git::with_git_deadline(Duration::from_secs(carrier.timeout), || {
            carrier
                .repo
                .remote_fetch_ref_oids(&carrier.remote, &[reference.into()])
        })?
        .remove(reference)
        .flatten(),
    )
}

pub(super) fn fetch(
    broker: &mut Broker,
    carrier: &GitCarrier,
    intent: &Intent,
    commit: &str,
) -> Result<(), AcceptanceError> {
    sha(commit)?;
    carrier.check_broker(broker)?;
    carrier.check()?;
    let args = vec![
        "fetch".into(),
        "--no-write-fetch-head".into(),
        "--no-tags".into(),
        "--refmap=".into(),
        "--no-auto-gc".into(),
        "--no-recurse-submodules".into(),
        carrier.remote.clone(),
        commit.into(),
    ];
    let report = crate::git::with_git_deadline(Duration::from_secs(carrier.timeout), || {
        broker.run_coordinated_operation_at_with_hooks(
            carrier.command(intent, args),
            carrier.repo.root(),
            QueueWait::Seconds(carrier.timeout),
            || carrier.check().map_err(|e| e.to_string()),
            |_, _| Ok(None),
        )
    })?;
    if !report.ok() {
        return Err(AcceptanceError::Unavailable);
    }
    Ok(())
}

pub(super) fn check_owner(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    intent: &Intent,
) -> Result<(), AcceptanceError> {
    if intent.spec.project != store.project().as_str()
        || intent.spec.target != owner.target()
        || intent.spec.issuer != owner.issuer()
        || intent.spec.epoch != owner.authority_epoch().as_str()
    {
        return Err(invalid("owner/project/epoch"));
    }
    Ok(())
}
