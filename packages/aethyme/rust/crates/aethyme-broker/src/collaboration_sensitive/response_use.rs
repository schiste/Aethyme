//! Shared use while a response is being written.

use super::*;

/// Hold a shared response barrier and reject a tombstoned project.
pub fn response_use(store: &CollaborationStore) -> Result<ResponseUse, SensitiveError> {
    let path = lock_path(store);
    if let Some(state) = RESPONSE_READERS.with(|readers| readers.borrow().get(&path).cloned()) {
        state.count.set(state.count.get().saturating_add(1));
        let guard = ResponseUse {
            path,
            state,
            _not_send: PhantomData,
        };
        ensure_available(store)?;
        return Ok(guard);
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
    let guard = ResponseUse {
        path,
        state,
        _not_send: PhantomData,
    };
    if let Err(error) = ensure_available(store) {
        drop(guard);
        return Err(error);
    }
    Ok(guard)
}

/// Hold the existing response barrier without creating or modifying files.
/// Peer-project verification uses this so a read never initializes that
/// project's state as a side effect.
pub(crate) fn response_use_read_only(
    store: &CollaborationStore,
) -> Result<ResponseUse, SensitiveError> {
    let path = lock_path(store);
    if let Some(state) = RESPONSE_READERS.with(|readers| readers.borrow().get(&path).cloned()) {
        state.count.set(state.count.get().saturating_add(1));
        let guard = ResponseUse {
            path,
            state,
            _not_send: PhantomData,
        };
        ensure_available(store)?;
        return Ok(guard);
    }
    let file = open_existing_response_lock_read_only(store)?;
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
    if let Err(error) = ensure_available(store) {
        drop(guard);
        return Err(error);
    }
    Ok(guard)
}
