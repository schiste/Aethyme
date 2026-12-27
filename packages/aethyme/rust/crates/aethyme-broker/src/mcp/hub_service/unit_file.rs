use super::*;

/// Whether the unit file on disk starts this binary on this directory. The
/// environment is not compared: it is whatever the installing caller had,
/// and every agent's differs.
pub(super) fn unit_is_current(plan: &Plan) -> io::Result<bool> {
    Ok(
        read_unit(plan)?
            .is_some_and(|unit| unit.contains(&program_block(plan).unwrap_or_default())),
    )
}

/// Whether the unit file on disk is exactly what `plan` renders.
pub(super) fn unit_is_identical(plan: &Plan) -> io::Result<bool> {
    Ok(read_unit(plan)?.is_some_and(|unit| render_unit(plan).is_ok_and(|text| text == unit)))
}

pub(super) fn read_unit(plan: &Plan) -> io::Result<Option<String>> {
    let metadata = match fs::symlink_metadata(&plan.unit_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > MAX_UNIT_BYTES {
        return Ok(None);
    }
    fs::read_to_string(&plan.unit_path).map(Some)
}
