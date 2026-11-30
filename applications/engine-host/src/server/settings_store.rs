//! The one owner of the host's settings: the live copy `config/write` replaces, the copy the
//! host booted with, and the capacity signal a settings change must raise.
//!
//! Readers that need one field use [`SettingsStore::read`] or [`SettingsStore::home`] instead of
//! cloning all of `Settings`; a whole snapshot is still there for code that hands settings on.
use jeeves_config::Settings;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// `Clone` shares the cell: every clone sees the same live settings.
#[derive(Clone)]
pub struct SettingsStore {
    live: Arc<RwLock<Settings>>,
    boot: Arc<Settings>,
    capacity_changed: tokio::sync::watch::Sender<()>,
}

impl SettingsStore {
    /// `capacity_changed` is shared with the turn registry: a new cap must wake waiting turns.
    pub fn new(
        live: Settings,
        boot: Settings,
        capacity_changed: tokio::sync::watch::Sender<()>,
    ) -> Self {
        Self {
            live: Arc::new(RwLock::new(live)),
            boot: Arc::new(boot),
            capacity_changed,
        }
    }

    /// Read one or a few fields under the lock, without copying the rest.
    pub fn read<R>(&self, f: impl FnOnce(&Settings) -> R) -> R {
        f(&self
            .live
            .read()
            .expect("the settings lock should not be poisoned"))
    }

    /// A whole copy; concurrent writes only affect the next reader.
    pub fn snapshot(&self) -> Settings {
        self.read(Settings::clone)
    }

    pub fn home(&self) -> PathBuf {
        self.read(|s| s.home.clone())
    }

    /// What the process started with, before any `config/write`.
    pub fn boot(&self) -> &Settings {
        &self.boot
    }

    /// Replace the live settings and wake anything waiting for capacity (the cap may have moved).
    pub fn replace(&self, settings: Settings) {
        self.update(|live| *live = settings);
    }

    /// Change the live settings in place; same signal as [`SettingsStore::replace`].
    pub fn update(&self, f: impl FnOnce(&mut Settings)) {
        f(&mut self
            .live
            .write()
            .expect("the settings lock should not be poisoned"));
        self.notify_capacity();
    }

    pub fn notify_capacity(&self) {
        self.capacity_changed.send_replace(());
    }

    /// The raw cell, for components outside this crate that read settings at their own pace
    /// (the memory worker, subagents).
    pub fn shared(&self) -> Arc<RwLock<Settings>> {
        self.live.clone()
    }
}

#[cfg(test)]
#[path = "settings_store_tests.rs"]
mod settings_store_tests;
