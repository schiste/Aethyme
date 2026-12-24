//! Shared use for view holds and project directories.

use super::*;

/// Hold the shared response barrier for metadata-only release of a view hold.
/// Unlike content readers, this narrow operation remains allowed after a
/// permanent tombstone so an operator can release a named hold; it does not
/// expose or inspect project content.
pub(crate) fn response_use_for_view_hold_release(
    store: &CollaborationStore,
) -> Result<ResponseUse, SensitiveError> {
    let path = lock_path(store);
    if let Some(state) = RESPONSE_READERS.with(|readers| readers.borrow().get(&path).cloned()) {
        state.count.set(state.count.get().saturating_add(1));
        return Ok(ResponseUse {
            path,
            state,
            _not_send: PhantomData,
        });
    }
    let file = open_response_lock(store)?;
    file.lock_shared()?;
    let state = Rc::new(SharedLockState {
        _file: file,
        count: Cell::new(1),
    });
    RESPONSE_READERS.with(|readers| {
        readers.borrow_mut().insert(path.clone(), state.clone());
    });
    Ok(ResponseUse {
        path,
        state,
        _not_send: PhantomData,
    })
}

/// Hold the same barrier when a long-lived reader has only retained its
/// immutable project directory. This is used by analysis readers, which cannot
/// own a CollaborationStore or retain a !Send guard between calls.
pub(crate) fn response_use_for_project_dir(
    project_dir: &Path,
) -> Result<ResponseUse, SensitiveError> {
    let project_key = project_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SensitiveError::Invalid("project key is missing".into()))?;
    crate::collaboration_state::ProjectKey::parse(project_key)
        .map_err(|error| SensitiveError::Invalid(error.to_string()))?;
    let path = lock_path_for_project_dir(project_dir);
    if let Some(state) = RESPONSE_READERS.with(|readers| readers.borrow().get(&path).cloned()) {
        state.count.set(state.count.get().saturating_add(1));
        let guard = ResponseUse {
            path,
            state,
            _not_send: PhantomData,
        };
        ensure_available_at(project_dir, project_key)?;
        return Ok(guard);
    }
    let file = open_response_lock_at(project_dir)?;
    file.lock_shared()?;
    let state = Rc::new(SharedLockState {
        _file: file,
        count: Cell::new(1),
    });
    RESPONSE_READERS.with(|readers| {
        readers.borrow_mut().insert(path.clone(), state.clone());
    });
    let guard = ResponseUse {
        path,
        state,
        _not_send: PhantomData,
    };
    if let Err(error) = ensure_available_at(project_dir, project_key) {
        drop(guard);
        return Err(error);
    }
    Ok(guard)
}

/// Nonblocking shared response barrier for operations whose existing contract
/// is to report active reclamation instead of waiting.
pub(crate) fn try_response_use(
    store: &CollaborationStore,
) -> Result<Option<ResponseUse>, SensitiveError> {
    let path = lock_path(store);
    if let Some(state) = RESPONSE_READERS.with(|readers| readers.borrow().get(&path).cloned()) {
        state.count.set(state.count.get().saturating_add(1));
        let guard = ResponseUse {
            path,
            state,
            _not_send: PhantomData,
        };
        ensure_available(store)?;
        return Ok(Some(guard));
    }
    let file = open_response_lock(store)?;
    match file.try_lock_shared() {
        Ok(()) => {
            let state = Rc::new(SharedLockState {
                _file: file,
                count: Cell::new(1),
            });
            RESPONSE_READERS.with(|readers| {
                readers.borrow_mut().insert(path.clone(), state.clone());
            });
            let guard = ResponseUse {
                path,
                state,
                _not_send: PhantomData,
            };
            if let Err(error) = ensure_available(store) {
                drop(guard);
                return Err(error);
            }
            Ok(Some(guard))
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(SensitiveError::Io(error)),
    }
}
