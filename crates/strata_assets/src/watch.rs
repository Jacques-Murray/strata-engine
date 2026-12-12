//! Hot reload: watching the asset folder (FR-5.2). Debug builds with `hot-reload` only.

use crate::server::AssetError;
use crate::server::watch_support::Core;
use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::sync::{Arc, Mutex, PoisonError};

/// Whether a file event means the file's contents may have changed.
fn changes_contents(kind: EventKind) -> bool {
    matches!(kind, EventKind::Create(_) | EventKind::Modify(_))
        && !matches!(
            kind,
            EventKind::Modify(ModifyKind::Metadata(_) | ModifyKind::Name(RenameMode::From))
        )
}

pub(crate) fn start(
    core: &Arc<Core>,
    slot: &Mutex<Option<notify::RecommendedWatcher>>,
) -> Result<bool, AssetError> {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() {
        return Ok(true);
    }
    let handler_core = Arc::clone(core);
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<Event>| match result {
            Ok(event) if changes_contents(event.kind) => {
                for path in &event.paths {
                    handler_core.reload_absolute(path);
                }
            }
            Ok(_) => {}
            Err(error) => log::warn!("asset watcher error: {error}"),
        })
        .map_err(|e| AssetError::Watch(e.to_string()))?;
    let (root, canonical) = core.roots();
    watcher
        .watch(canonical.unwrap_or(root), RecursiveMode::Recursive)
        .map_err(|e| AssetError::Watch(e.to_string()))?;
    log::info!("watching `{}` for asset changes", root.display());
    *slot = Some(watcher);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, MetadataKind};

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
        assert!(!changes_contents(EventKind::Modify(ModifyKind::Name(
            RenameMode::From
        ))));
        assert!(!changes_contents(EventKind::Remove(
            notify::event::RemoveKind::File
        )));
    }
}
