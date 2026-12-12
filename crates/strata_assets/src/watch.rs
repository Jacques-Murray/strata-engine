//! Hot reload: watching the asset folder (FR-5.2). Debug builds with `hot-reload` only.

use crate::server::AssetError;
use crate::server::watch_support::Core;
use notify::event::{MetadataKind, ModifyKind, RenameMode};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How changes are noticed.
#[derive(Clone, Copy)]
pub(crate) enum Mode {
    /// Operating-system notifications (inotify, `FSEvents`, `ReadDirectoryChangesW`).
    Native,
    /// Scanning modification times at this interval.
    Poll(Duration),
}

/// Whether a file event means the file's contents may have changed. A new write time counts:
/// the polling watcher reports edits that way.
fn changes_contents(kind: EventKind) -> bool {
    match kind {
        EventKind::Create(_) => true,
        EventKind::Modify(ModifyKind::Metadata(metadata)) => metadata == MetadataKind::WriteTime,
        EventKind::Modify(modify) => modify != ModifyKind::Name(RenameMode::From),
        _ => false,
    }
}

/// Starts watching the asset root. A native watcher is not started twice; a polling one
/// replaces whatever runs.
pub(crate) fn start(
    core: &Arc<Core>,
    slot: &Mutex<Option<Box<dyn Watcher + Send>>>,
    mode: Mode,
) -> Result<bool, AssetError> {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() && matches!(mode, Mode::Native) {
        return Ok(true);
    }
    let handler_core = Arc::clone(core);
    let handler = move |result: notify::Result<Event>| match result {
        Ok(event) if changes_contents(event.kind) => {
            for path in &event.paths {
                handler_core.reload_absolute(path);
            }
        }
        Ok(_) => {}
        Err(error) => log::warn!("asset watcher error: {error}"),
    };
    let mut watcher: Box<dyn Watcher + Send> = match mode {
        Mode::Native => Box::new(notify::recommended_watcher(handler).map_err(watch_error)?),
        Mode::Poll(interval) => Box::new(
            notify::PollWatcher::new(
                handler,
                notify::Config::default().with_poll_interval(interval),
            )
            .map_err(watch_error)?,
        ),
    };
    let (root, canonical) = core.roots();
    watcher
        .watch(canonical.unwrap_or(root), RecursiveMode::Recursive)
        .map_err(watch_error)?;
    match mode {
        Mode::Native => log::info!("watching `{}` for asset changes", root.display()),
        Mode::Poll(interval) => log::info!(
            "polling `{}` for asset changes every {interval:?}",
            root.display()
        ),
    }
    // Replacing a running watcher stops it.
    *slot = Some(watcher);
    Ok(true)
}

#[allow(clippy::needless_pass_by_value)] // Used with `map_err`.
fn watch_error(error: notify::Error) -> AssetError {
    AssetError::Watch(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange};

    #[test]
    fn only_content_changes_trigger_reloads() {
        assert!(changes_contents(EventKind::Create(CreateKind::File)));
        assert!(changes_contents(EventKind::Modify(ModifyKind::Data(
            DataChange::Content
        ))));
        assert!(changes_contents(EventKind::Modify(ModifyKind::Name(
            RenameMode::To
        ))));
        assert!(!changes_contents(EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::Any
        ))));
        assert!(changes_contents(EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::WriteTime
        ))));
        assert!(!changes_contents(EventKind::Modify(ModifyKind::Name(
            RenameMode::From
        ))));
        assert!(!changes_contents(EventKind::Remove(
            notify::event::RemoveKind::File
        )));
    }
}
