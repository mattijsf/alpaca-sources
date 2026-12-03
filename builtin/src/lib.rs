// SPDX-License-Identifier: GPL-3.0-or-later

//! The music sources built into Alpaca, enabled by Cargo features so player code sees only
//! a generic list of [`Builtin`] sources and never names any service.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use std::path::Path;
use std::sync::Arc;

use alpaca_sources::MusicSource;

/// One music source built into this build of the player.
#[derive(Clone, Copy)]
pub struct Builtin {
    /// Stable id of the source, also used as its folder name under `Source Data/`.
    pub id: &'static str,
    /// Human-readable name shown in "Add source…" and the Media Library.
    pub name: &'static str,
    open: fn(&Path) -> Arc<dyn MusicSource>,
}

impl Builtin {
    /// Opens this built-in source, keeping its credentials and settings in `data_dir`.
    pub fn open(&self, data_dir: &Path) -> Arc<dyn MusicSource> {
        (self.open)(data_dir)
    }
}

/// Every built-in music source enabled in this build, in a stable order.
pub fn available() -> Vec<Builtin> {
    vec![
        #[cfg(feature = "subsonic")]
        Builtin {
            id: alpaca_source_subsonic::ID,
            name: alpaca_source_subsonic::NAME,
            open: |dir| Arc::new(alpaca_source_subsonic::Subsonic::new(dir)),
        },
        #[cfg(feature = "jellyfin")]
        Builtin {
            id: alpaca_source_jellyfin::ID,
            name: alpaca_source_jellyfin::NAME,
            open: |dir| Arc::new(alpaca_source_jellyfin::Jellyfin::new(dir)),
        },
        #[cfg(feature = "plex")]
        Builtin {
            id: alpaca_source_plex::ID,
            name: alpaca_source_plex::NAME,
            open: |dir| Arc::new(alpaca_source_plex::Plex::new(dir)),
        },
    ]
}
