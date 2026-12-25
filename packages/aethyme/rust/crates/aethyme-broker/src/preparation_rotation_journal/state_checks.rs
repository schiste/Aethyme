//! Validating the stored lap and root state.

use super::*;

pub(super) fn table_exists(connection: &Connection, name: &str) -> io::Result<bool> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1",
            params![name],
            |_| Ok(true),
        )
        .optional()
        .map_err(sqlite_error)?
        .unwrap_or(false))
}

pub(super) fn validate_lap_state(state: i64) -> io::Result<()> {
    if matches!(state, LAP_IDLE | LAP_ACTIVE | LAP_EXHAUSTED) {
        Ok(())
    } else {
        Err(invalid_data("rotation journal lap state is malformed"))
    }
}

pub(super) fn validate_rotation_state(
    generation: i64,
    completed: i64,
    lap_generation: i64,
    cursor: Option<&[u8]>,
    incomplete: i64,
    lap_state: i64,
) -> io::Result<()> {
    validate_lap_state(lap_state)?;
    if generation < 0
        || completed < 0
        || completed > generation
        || lap_generation < 0
        || lap_generation > generation
        || !matches!(incomplete, 0 | 1)
        || (lap_state != LAP_ACTIVE && cursor.is_some())
    {
        return Err(invalid_data("rotation journal state is malformed"));
    }
    Ok(())
}

pub(super) fn validate_root_row(state: &RotationRootRow) -> io::Result<()> {
    if !(1..=MAX_ROOT_IDENTITY_BYTES).contains(&state.root_identity.len()) {
        return Err(invalid_data("rotation journal root identity is malformed"));
    }
    validate_rotation_state(
        state.generation,
        state.completed_generation,
        state.lap_generation,
        state.cursor.as_deref(),
        state.lap_incomplete,
        state.lap_state,
    )
}
