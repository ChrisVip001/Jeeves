//! Memory with explicit scope keys, provenance and revisions. A forgotten key
//! keeps only its revision and change time so a delayed client cannot recreate it.
use crate::commitments::{Account, Refresh, denied, invalid, required};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Serialize, Deserialize)]
pub struct Preference {
    pub revision: u64,
    pub changed_at: i64,
    pub value: Option<String>,
    pub source: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Share {
    pub key: String,
    pub revision: u64,
    pub reader: String,
    pub issued_at: i64,
    pub expires_at: i64,
    pub revoked_at: Option<i64>,
}

impl Account {
    /// Keys specify the scope, e.g. "pickup/tuesday". A new key starts at
    /// revision zero. Pass None to erase the value and its provenance.
    pub fn preference(
        &self,
        key: &str,
        expected_revision: u64,
        value_and_source: Option<(&str, &str)>,
        now: i64,
    ) -> io::Result<()> {
        self.change(now, Refresh::None, |state| {
            let current = state.preferences.get(key).map_or(0, |p| p.revision);
            if current != expected_revision {
                return Err(invalid("stale preference"));
            }
            let (value, source) = match value_and_source {
                Some((value, source)) => (Some(required(value)?), Some(required(source)?)),
                None => (None, None),
            };
            for share in state.shares.values_mut().filter(|s| s.key == key) {
                share.revoked_at.get_or_insert(now);
            }
            state.preferences.insert(
                required(key)?,
                Preference {
                    revision: current + 1,
                    changed_at: now,
                    value,
                    source,
                },
            );
            Ok(())
        })
    }

    /// Derive suggestions from the current record, never a cached summary.
    pub fn suggestion(&self, key: &str) -> io::Result<Option<String>> {
        Ok(self.view()?.preferences.remove(key).and_then(|p| p.value))
    }

    /// Read-only, exact-version permission. Grant IDs cannot be recycled.
    pub fn share(
        &self,
        id: &str,
        key: &str,
        revision: u64,
        reader: &str,
        expires_at: i64,
        now: i64,
    ) -> io::Result<()> {
        self.change(now, Refresh::None, |state| {
            let current = state
                .preferences
                .get(key)
                .is_some_and(|p| p.revision == revision && p.value.is_some());
            if !current || expires_at <= now || state.shares.contains_key(id) {
                return Err(invalid("invalid share"));
            }
            state.shares.insert(
                required(id)?,
                Share {
                    key: key.into(),
                    revision,
                    reader: required(reader)?,
                    issued_at: now,
                    expires_at,
                    revoked_at: None,
                },
            );
            Ok(())
        })
    }

    /// Only this result may be returned to the authenticated recipient.
    pub fn read_shared(&self, id: &str, reader: &str, now: i64) -> io::Result<String> {
        let state = self.view()?;
        let share = state.shares.get(id).ok_or_else(denied)?;
        if share.reader != reader
            || share.revoked_at.is_some()
            || now < state.now
            || now >= share.expires_at
        {
            return Err(denied());
        }
        state
            .preferences
            .get(&share.key)
            .filter(|p| p.revision == share.revision)
            .and_then(|p| p.value.clone())
            .ok_or_else(denied)
    }

    pub fn withdraw(&self, id: &str, now: i64) -> io::Result<()> {
        self.change(now, Refresh::None, |state| {
            let share = state.shares.get_mut(id).ok_or_else(denied)?;
            share.revoked_at.get_or_insert(now);
            Ok(())
        })
    }
}
