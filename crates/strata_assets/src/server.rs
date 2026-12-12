//! The asset server: background loading, deduplication and reloading (FR-5.1, FR-5.2).

use crate::handle::{AssetId, Handle, HandleInner};
use crate::loaders;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

/// A function that decodes a file's bytes into an asset. Receives the asset's relative path,
/// for error messages and format detection.
pub type LoaderFn<T> = dyn Fn(&[u8], &Path) -> Result<T, String> + Send + Sync;

type Job = Box<dyn FnOnce() + Send>;

/// What happened to an asset. Drain with [`AssetServer::poll_events`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEvent {
    /// Which asset.
    pub id: AssetId,
    /// Its path relative to the asset root.
    pub path: PathBuf,
    /// What happened.
    pub kind: AssetEventKind,
}

/// The kind of an [`AssetEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetEventKind {
    /// The first load succeeded.
    Loaded,
    /// A reload succeeded; the handle now returns the new value.
    Modified,
    /// A load or reload failed. After a failed reload the handle keeps its old value.
    Failed(String),
}

/// Errors from [`AssetServer`] calls. Load failures themselves are reported through
/// [`Handle::state`] and [`AssetEvent`]s, because loading is asynchronous.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetError {
    /// No loader is registered for the requested asset type.
    NoLoader {
        /// The asset type.
        type_name: &'static str,
    },
    /// The path is empty, absolute, or leaves the asset root (`..`).
    InvalidPath(PathBuf),
    /// The file watcher could not be started.
    Watch(String),
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLoader { type_name } => {
                write!(f, "no asset loader registered for `{type_name}`")
            }
            Self::InvalidPath(path) => write!(
                f,
                "invalid asset path `{}`: must be relative and stay inside the asset root",
                path.display()
            ),
            Self::Watch(message) => write!(f, "cannot watch the asset folder: {message}"),
        }
    }
}

impl std::error::Error for AssetError {}

/// One loaded asset, type-erased so assets of every type share one table.
trait ErasedEntry: Send {
    fn alive(&self) -> bool;
    fn as_any(&self) -> &dyn Any;
    /// A job that reloads the asset, unless it is dead or a reload is already queued.
    fn reload_job(&self, core: &Arc<Core>) -> Option<Job>;
}

struct Entry<T> {
    weak: Weak<HandleInner<T>>,
    loader: Arc<LoaderFn<T>>,
    /// Set while a load job is queued and has not started, so bursts of file events
    /// collapse into one reload.
    pending: Arc<AtomicBool>,
}

impl<T: Send + Sync + 'static> ErasedEntry for Entry<T> {
    fn alive(&self) -> bool {
        self.weak.strong_count() > 0
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn reload_job(&self, core: &Arc<Core>) -> Option<Job> {
        if !self.alive() || self.pending.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(load_job(
            self.weak.clone(),
            Arc::clone(&self.loader),
            Arc::clone(&self.pending),
            Arc::clone(core),
        ))
    }
}

/// Reads and decodes one asset on a worker thread, then publishes the result.
fn load_job<T: Send + Sync + 'static>(
    weak: Weak<HandleInner<T>>,
    loader: Arc<LoaderFn<T>>,
    pending: Arc<AtomicBool>,
    core: Arc<Core>,
) -> Job {
    Box::new(move || {
        pending.store(false, Ordering::Release);
        // Every handle was dropped while the job waited: nothing to do.
        let Some(inner) = weak.upgrade() else { return };
        // Keep only the result slot: holding `inner` would keep the asset alive (and counted
        // by `asset_count`) after its last handle is dropped.
        let (id, path, cell) = (inner.id, inner.path.clone(), Arc::clone(&inner.cell));
        drop(inner);
        let full = core.root.join(&path);
        let result = std::fs::read(&full)
            .map_err(|e| format!("{}: {e}", full.display()))
            .and_then(|bytes| {
                catch_unwind(AssertUnwindSafe(|| loader(&bytes, &path)))
                    .unwrap_or_else(|_| Err("the asset loader panicked".to_owned()))
            });
        let kind = match &result {
            Err(message) => AssetEventKind::Failed(message.clone()),
            Ok(_) => AssetEventKind::Loaded,
        };
        if let AssetEventKind::Failed(message) = &kind {
            log::warn!("failed to load asset `{}`: {message}", path.display());
        }
        // The event is recorded before the new state becomes visible, so code that sees the
        // handle loaded (e.g. after `Handle::wait`) also finds the event in `poll_events`.
        cell.finish(result, |reloaded| {
            let kind = match kind {
                AssetEventKind::Loaded if reloaded => AssetEventKind::Modified,
                other => other,
            };
            core.events().push(AssetEvent { id, path, kind });
        });
    })
}

/// The state shared with load jobs and the file watcher. Owns nothing that joins threads, so
/// it can be dropped from any thread.
pub(crate) struct Core {
    root: PathBuf,
    #[cfg_attr(not(all(feature = "hot-reload", debug_assertions)), allow(dead_code))]
    canonical_root: Option<PathBuf>,
    entries: Mutex<HashMap<(TypeId, PathBuf), Box<dyn ErasedEntry>>>,
    sender: Mutex<Option<Sender<Job>>>,
    events: Mutex<Vec<AssetEvent>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every critical section leaves its data consistent, so a poisoned lock is safe to use.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Core {
    fn events(&self) -> MutexGuard<'_, Vec<AssetEvent>> {
        lock(&self.events)
    }

    fn submit(&self, job: Job) {
        if let Some(sender) = lock(&self.sender).as_ref() {
            // Fails only after shutdown began, when nobody can observe the result anyway.
            let _ = sender.send(job);
        }
    }

    fn reload(self: &Arc<Self>, path: &Path) -> usize {
        let jobs: Vec<Job> = lock(&self.entries)
            .iter()
            .filter(|((_, p), _)| p == path)
            .filter_map(|(_, entry)| entry.reload_job(self))
            .collect();
        let count = jobs.len();
        for job in jobs {
            self.submit(job);
        }
        count
    }

    /// The asset-relative form of an absolute path reported by the file watcher.
    #[cfg(all(feature = "hot-reload", debug_assertions))]
    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let stripped = path
            .strip_prefix(&self.root)
            .ok()
            .or_else(|| path.strip_prefix(self.canonical_root.as_ref()?).ok())?;
        normalize(stripped).ok()
    }
}

/// Turns a user-supplied path into the canonical relative form used as a key.
fn normalize(path: &Path) -> Result<PathBuf, AssetError> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AssetError::InvalidPath(path.to_path_buf()));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(AssetError::InvalidPath(path.to_path_buf()));
    }
    Ok(out)
}

struct Shared {
    core: Arc<Core>,
    loaders: RwLock<HashMap<TypeId, Box<dyn Any + Send + Sync>>>,
    next_id: AtomicU64,
    workers: Mutex<Vec<JoinHandle<()>>>,
    #[cfg(feature = "hot-reload")]
    watcher: Mutex<Option<Box<dyn notify::Watcher + Send>>>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        #[cfg(feature = "hot-reload")]
        drop(lock(&self.watcher).take());
        // Closing the channel ends each worker after the job it is running.
        drop(lock(&self.core.sender).take());
        for worker in lock(&self.workers).drain(..) {
            let _ = worker.join();
        }
    }
}

/// Loads assets from a root folder on background threads (FR-5.1) and reloads them when
/// their files change (FR-5.2).
///
/// - [`AssetServer::load`] returns a [`Handle`] at once; a worker thread reads and decodes
///   the file. Loading a path that is already loaded (and still has handles) returns the same
///   asset.
/// - Decoding is type-directed: each asset type has one loader, registered with
///   [`AssetServer::register_loader`]. [`Text`](crate::Text), [`Bytes`](crate::Bytes),
///   [`Image`](crate::Image) and [`Scene`](crate::Scene) are built in.
/// - [`AssetServer::reload`] reloads a path by hand; [`AssetServer::watch_for_changes`] does
///   it automatically when files change (debug builds with the `hot-reload` feature).
///
/// Cloning the server is cheap and shares everything. Worker threads stop when the last clone
/// is dropped.
#[derive(Clone)]
pub struct AssetServer {
    shared: Arc<Shared>,
}

impl AssetServer {
    /// A server reading from `root`, with up to four worker threads and the built-in loaders.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        Self::with_workers(root, workers)
    }

    /// A server with exactly `workers` loader threads (at least one).
    ///
    /// # Panics
    /// Panics if the operating system cannot create a thread.
    #[must_use]
    pub fn with_workers(root: impl Into<PathBuf>, workers: usize) -> Self {
        let root = root.into();
        let (sender, receiver) = channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let handles = (0..workers.max(1))
            .map(|i| {
                let receiver = Arc::clone(&receiver);
                std::thread::Builder::new()
                    .name(format!("strata-assets-{i}"))
                    .spawn(move || worker(&receiver))
                    .expect("failed to spawn an asset worker thread")
            })
            .collect();
        let server = Self {
            shared: Arc::new(Shared {
                core: Arc::new(Core {
                    canonical_root: std::fs::canonicalize(&root).ok(),
                    root,
                    entries: Mutex::new(HashMap::new()),
                    sender: Mutex::new(Some(sender)),
                    events: Mutex::new(Vec::new()),
                }),
                loaders: RwLock::new(HashMap::new()),
                next_id: AtomicU64::new(0),
                workers: Mutex::new(handles),
                #[cfg(feature = "hot-reload")]
                watcher: Mutex::new(None),
            }),
        };
        loaders::register_builtin(&server);
        server
    }

    /// The folder assets are loaded from.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.shared.core.root
    }

    /// Sets the loader for asset type `T`, replacing any earlier one. Assets already loaded
    /// keep the loader they were loaded with.
    pub fn register_loader<T, F>(&self, loader: F)
    where
        T: Send + Sync + 'static,
        F: Fn(&[u8], &Path) -> Result<T, String> + Send + Sync + 'static,
    {
        let loader: Arc<LoaderFn<T>> = Arc::new(loader);
        self.shared
            .loaders
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(TypeId::of::<T>(), Box::new(loader));
    }

    /// Starts loading `path` (relative to the root) as a `T`, or returns the existing handle
    /// if it is already loaded.
    ///
    /// # Errors
    /// Returns an error if no loader is registered for `T` or the path is not a relative
    /// path inside the root. A missing or undecodable file is not an error here: the handle
    /// reports it as [`LoadState::Failed`](crate::LoadState::Failed).
    pub fn load<T: Send + Sync + 'static>(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<Handle<T>, AssetError> {
        let path = normalize(path.as_ref())?;
        let key = (TypeId::of::<T>(), path.clone());
        let core = &self.shared.core;
        let mut entries = lock(&core.entries);
        if let Some(inner) = entries
            .get(&key)
            .and_then(|e| e.as_any().downcast_ref::<Entry<T>>())
            .and_then(|e| e.weak.upgrade())
        {
            return Ok(Handle { inner });
        }
        entries.retain(|_, entry| entry.alive());

        let loader = self
            .shared
            .loaders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&TypeId::of::<T>())
            .and_then(|l| l.downcast_ref::<Arc<LoaderFn<T>>>())
            .cloned()
            .ok_or(AssetError::NoLoader {
                type_name: std::any::type_name::<T>(),
            })?;
        let id = AssetId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        let inner = Arc::new(HandleInner::new(id, path));
        let pending = Arc::new(AtomicBool::new(true));
        let job = load_job(
            Arc::downgrade(&inner),
            Arc::clone(&loader),
            Arc::clone(&pending),
            Arc::clone(core),
        );
        entries.insert(
            key,
            Box::new(Entry {
                weak: Arc::downgrade(&inner),
                loader,
                pending,
            }),
        );
        drop(entries);
        core.submit(job);
        Ok(Handle { inner })
    }

    /// Reloads every live asset loaded from `path`, whatever its type. Returns how many
    /// reloads were queued (a reload already queued for an asset is not queued twice).
    ///
    /// # Errors
    /// Returns an error if the path is not a relative path inside the root.
    pub fn reload(&self, path: impl AsRef<Path>) -> Result<usize, AssetError> {
        let path = normalize(path.as_ref())?;
        Ok(self.shared.core.reload(&path))
    }

    /// Takes the events recorded since the last call, in the order loads finished.
    #[must_use]
    pub fn poll_events(&self) -> Vec<AssetEvent> {
        std::mem::take(&mut *self.shared.core.events())
    }

    /// Number of assets with live handles.
    #[must_use]
    pub fn asset_count(&self) -> usize {
        lock(&self.shared.core.entries)
            .values()
            .filter(|e| e.alive())
            .count()
    }

    /// Watches the root folder and reloads assets whose files are created or modified
    /// (FR-5.2). Returns `Ok(true)` if watching (now or already), and `Ok(false)` in release
    /// builds or without the `hot-reload` feature, where it does nothing.
    ///
    /// This uses the operating system's change notifications, which some file systems never
    /// deliver: Windows drives seen from WSL, network shares, some container mounts. Use
    /// [`AssetServer::poll_for_changes`] there.
    ///
    /// # Errors
    /// Returns an error if the operating system's file watcher cannot be started.
    pub fn watch_for_changes(&self) -> Result<bool, AssetError> {
        #[cfg(all(feature = "hot-reload", debug_assertions))]
        {
            crate::watch::start(
                &self.shared.core,
                &self.shared.watcher,
                crate::watch::Mode::Native,
            )
        }
        #[cfg(not(all(feature = "hot-reload", debug_assertions)))]
        {
            Ok(false)
        }
    }

    /// Like [`AssetServer::watch_for_changes`], but finds changes by checking every file's
    /// modification time each `interval`, which works on any file system. Times are compared
    /// in whole seconds, so a second save within a second of the previous one can be missed.
    /// Replaces a watcher that is already running. Returns `Ok(false)` in release builds or without the
    /// `hot-reload` feature, where it does nothing.
    ///
    /// # Errors
    /// Returns an error if the asset folder cannot be scanned.
    pub fn poll_for_changes(&self, interval: Duration) -> Result<bool, AssetError> {
        #[cfg(all(feature = "hot-reload", debug_assertions))]
        {
            crate::watch::start(
                &self.shared.core,
                &self.shared.watcher,
                crate::watch::Mode::Poll(interval),
            )
        }
        #[cfg(not(all(feature = "hot-reload", debug_assertions)))]
        {
            let _ = interval;
            Ok(false)
        }
    }
}

impl fmt::Debug for AssetServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssetServer")
            .field("root", &self.shared.core.root)
            .field("assets", &self.asset_count())
            .finish_non_exhaustive()
    }
}

fn worker(receiver: &Mutex<Receiver<Job>>) {
    loop {
        // Hold the lock only while taking a job, not while running it.
        let job = lock(receiver).recv();
        match job {
            Ok(job) => job(),
            Err(_) => return,
        }
    }
}

#[cfg(all(feature = "hot-reload", debug_assertions))]
pub(crate) mod watch_support {
    //! Items the watcher module needs from the server's private state.
    pub(crate) use super::Core;

    impl Core {
        pub(crate) fn roots(&self) -> (&std::path::Path, Option<&std::path::Path>) {
            (&self.root, self.canonical_root.as_deref())
        }

        pub(crate) fn reload_absolute(self: &std::sync::Arc<Self>, path: &std::path::Path) {
            if let Some(relative) = self.relative(path) {
                let count = self.reload(&relative);
                if count > 0 {
                    log::info!("reloading `{}`", relative.display());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_normalized_and_confined() {
        assert_eq!(
            normalize(Path::new("./a/./b.txt")).unwrap(),
            Path::new("a/b.txt")
        );
        assert!(normalize(Path::new("../x")).is_err());
        assert!(normalize(Path::new("a/../../x")).is_err());
        assert!(normalize(Path::new("/etc/passwd")).is_err());
        assert!(normalize(Path::new("")).is_err());
        assert!(normalize(Path::new(".")).is_err());
    }
}
