#![forbid(unsafe_code)]
//! Asset management for Strata Engine (SRS §3.5).
//!
//! - [`AssetServer`] loads files from an asset folder on background threads and hands out
//!   reference-counted [`Handle`]s; the same path loads once while any handle is alive
//!   (FR-5.1).
//! - [`AssetServer::watch_for_changes`] reloads assets when their files change, in debug
//!   builds with the default `hot-reload` feature; [`AssetServer::reload`] does it by hand
//!   (FR-5.2). Changes are reported as [`AssetEvent`]s.
//! - [`Scene`] saves and loads entities and their registered components as `.ron`, using
//!   the [`TypeRegistry`](strata_ecs::TypeRegistry) from `strata_ecs` (FR-5.3, FR-5.4).
//!
//! ```no_run
//! use std::time::Duration;
//! use strata_assets::{AssetServer, LoadState, Text};
//!
//! let assets = AssetServer::new("assets");
//! let greeting = assets.load::<Text>("greeting.txt")?;
//! if greeting.wait(Duration::from_secs(1)) == LoadState::Loaded {
//!     println!("{}", greeting.get().unwrap().0);
//! }
//! # Ok::<(), strata_assets::AssetError>(())
//! ```

mod handle;
mod loaders;
mod scene;
mod server;
#[cfg(all(feature = "hot-reload", debug_assertions))]
mod watch;

pub use handle::{AssetId, Handle, LoadState};
pub use loaders::{Bytes, Image, Text};
pub use scene::{Scene, SceneEntity, SceneError};
pub use server::{AssetError, AssetEvent, AssetEventKind, AssetServer, LoaderFn};

#[cfg(test)]
mod tests;
