//! Reference-counted asset handles (FR-5.1).

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Identifies one loaded asset. Unique for the lifetime of an [`AssetServer`](crate::AssetServer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssetId(pub(crate) u64);

impl AssetId {
    /// The raw id.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "asset#{}", self.0)
    }
}

/// Where an asset is in its life.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    /// The first load has not finished.
    Loading,
    /// Loaded; [`Handle::get`] returns the value.
    Loaded,
    /// The last load or reload failed. After a failed *reload*, [`Handle::get`] still returns
    /// the last value that loaded, so a typo in a hot-reloaded file does not lose the asset.
    Failed(String),
}

pub(crate) struct Slot<T> {
    pub(crate) state: LoadState,
    pub(crate) value: Option<Arc<T>>,
    pub(crate) version: u32,
}

/// The shared state behind every handle to one asset. Only handles hold it strongly, so the
/// asset is freed exactly when the last handle drops.
pub(crate) struct HandleInner<T> {
    pub(crate) id: AssetId,
    pub(crate) path: PathBuf,
    pub(crate) cell: Arc<SlotCell<T>>,
}

impl<T> HandleInner<T> {
    pub(crate) fn new(id: AssetId, path: PathBuf) -> Self {
        Self {
            id,
            path,
            cell: Arc::new(SlotCell {
                slot: Mutex::new(Slot {
                    state: LoadState::Loading,
                    value: None,
                    version: 0,
                }),
                ready: Condvar::new(),
            }),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Slot<T>> {
        self.cell.slot()
    }
}

/// The load result of an asset. Load jobs hold this, not the [`HandleInner`], so a running
/// load never keeps an asset alive after its handles are gone.
pub(crate) struct SlotCell<T> {
    slot: Mutex<Slot<T>>,
    ready: Condvar,
}

impl<T> SlotCell<T> {
    fn slot(&self) -> MutexGuard<'_, Slot<T>> {
        // A panic while holding the lock leaves the slot consistent (each write is one
        // assignment), so a poisoned lock is safe to keep using.
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores a load result and wakes waiters. `announce` runs first, while the slot is still
    /// locked, with whether this was a reload (a value existed before), so whatever it
    /// records is visible to anyone who observes the new state.
    pub(crate) fn finish(&self, result: Result<T, String>, announce: impl FnOnce(bool)) {
        let mut slot = self.slot();
        let had_value = slot.value.is_some();
        announce(had_value);
        match result {
            Ok(value) => {
                slot.value = Some(Arc::new(value));
                slot.state = LoadState::Loaded;
                slot.version = slot.version.wrapping_add(1);
            }
            Err(message) => slot.state = LoadState::Failed(message),
        }
        drop(slot);
        self.ready.notify_all();
    }
}

/// A shared, reference-counted handle to an asset of type `T` (FR-5.1).
///
/// Cloning is cheap. The asset is freed when the last handle is dropped; loading the same
/// path again while any handle is alive returns a handle to the same asset. Loading happens
/// on background threads: check [`Handle::state`] or [`Handle::get`] each frame, or block
/// with [`Handle::wait`].
pub struct Handle<T> {
    pub(crate) inner: Arc<HandleInner<T>>,
}

impl<T> Handle<T> {
    /// The asset's id.
    #[must_use]
    pub fn id(&self) -> AssetId {
        self.inner.id
    }

    /// The asset's path, relative to the asset root.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// The current load state.
    #[must_use]
    pub fn state(&self) -> LoadState {
        self.inner.slot().state.clone()
    }

    /// The most recently loaded value, if any load has succeeded.
    #[must_use]
    pub fn get(&self) -> Option<Arc<T>> {
        self.inner.slot().value.clone()
    }

    /// Whether a value is available.
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.inner.slot().value.is_some()
    }

    /// How many times a value has been stored: 1 after the first load, +1 per successful
    /// reload. Compare against a saved version to notice hot reloads.
    #[must_use]
    pub fn version(&self) -> u32 {
        self.inner.slot().version
    }

    /// Blocks until the first load finishes or `timeout` passes, then returns the state
    /// (still [`LoadState::Loading`] on timeout).
    #[must_use]
    pub fn wait(&self, timeout: Duration) -> LoadState {
        let deadline = Instant::now() + timeout;
        let mut slot = self.inner.slot();
        while slot.state == LoadState::Loading {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            slot = self
                .inner
                .cell
                .ready
                .wait_timeout(slot, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        slot.state.clone()
    }

    /// Number of live handles to this asset.
    #[must_use]
    pub fn strong_count(&self) -> usize {
        Arc::strong_count(&self.inner)
    }
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner.id == other.inner.id
    }
}

impl<T> Eq for Handle<T> {}

impl<T> std::hash::Hash for Handle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.inner.id.hash(state);
    }
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle")
            .field("id", &self.inner.id)
            .field("path", &self.inner.path)
            .field("state", &self.state())
            .finish()
    }
}
