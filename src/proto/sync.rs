//! Sync state: per-database cursors and the chat list paging position.
//!
//! Behaviour follows mautrix-meta's `syncManager.go` (AGPL-3.0). This module only
//! holds state and builds queries; the network loop lives in `client.rs`.

use std::collections::HashMap;

use super::socket::{
    DatabaseQuery, LS_TYPE_DB_CURSOR, LS_TYPE_DB_SYNC_PARAMS, TOP_OF_INBOX_TS, epoch_id,
};

/// Databases synced on every (re)connect of a facebook.com / messenger.com session.
pub const MINIMAL_FB_SYNC: [i64; 4] = [1, 2, 95, 104];

/// `sync_status` value asking the client to resync a database.
pub const SYNC_STATUS_RESYNC: i64 = 3;

/// Sync channels.
pub const CHANNEL_MAILBOX: i64 = 1;
pub const CHANNEL_CONTACT: i64 = 2;

/// Only these databases page through cursors until they are caught up.
pub fn should_recurse(db: i64) -> bool {
    matches!(db, 1 | 2 | 95 | 104)
}

/// A sync transaction header from the server (executeFirstBlockForSyncTransaction).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncBlock {
    pub database_id: i64,
    pub current_cursor: String,
    pub next_cursor: String,
    pub current_seq_id: i64,
    pub sync_status: i64,
    pub send_sync_params: bool,
    pub sync_channel: i64,
}

/// Chat list paging position (upsertSyncGroupThreadsRange).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThreadRange {
    pub sync_group: i64,
    pub parent_thread_key: i64,
    pub min_last_activity_ms: i64,
    pub has_more_before: bool,
    pub min_thread_key: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DbState {
    pub send_sync_params: bool,
    pub last_applied_cursor: Option<String>,
    pub current_seq_id: i64,
    pub sync_channel: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyStore {
    pub parent_thread_key: i64,
    pub min_last_activity_ms: i64,
    pub has_more_before: bool,
    pub min_thread_key: i64,
}

impl Default for KeyStore {
    fn default() -> Self {
        Self {
            parent_thread_key: -1,
            min_last_activity_ms: TOP_OF_INBOX_TS,
            has_more_before: false,
            min_thread_key: 0,
        }
    }
}

/// Sync params strings from the page config (LSPlatformMessengerSyncParams).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncParams {
    pub mailbox: String,
    pub contact: String,
    pub e2ee: String,
}

#[derive(Debug, Clone)]
pub struct SyncState {
    dbs: HashMap<i64, DbState>,
    keys: HashMap<i64, KeyStore>,
    pub params: SyncParams,
}

impl Default for SyncState {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncState {
    pub fn new() -> Self {
        let mut dbs = HashMap::new();
        let db = |send: bool, channel: i64| DbState {
            send_sync_params: send,
            sync_channel: channel,
            ..Default::default()
        };
        dbs.insert(1, db(false, CHANNEL_MAILBOX));
        dbs.insert(2, db(true, CHANNEL_CONTACT));
        dbs.insert(95, db(false, CHANNEL_CONTACT));
        for id in [
            5, 6, 7, 16, 26, 28, 89, 104, 120, 140, 141, 142, 143, 145, 196, 197, 198, 202,
        ] {
            dbs.insert(id, db(true, 0));
        }
        let mut keys = HashMap::new();
        keys.insert(1, KeyStore::default());
        keys.insert(95, KeyStore::default());
        Self {
            dbs,
            keys,
            params: SyncParams::default(),
        }
    }

    pub fn db(&self, id: i64) -> Option<&DbState> {
        self.dbs.get(&id)
    }

    pub fn key_store(&self, sync_group: i64) -> Option<&KeyStore> {
        self.keys.get(&sync_group)
    }

    /// Last applied cursor of a database, or "" when none.
    pub fn cursor(&self, db: i64) -> String {
        self.dbs
            .get(&db)
            .and_then(|d| d.last_applied_cursor.clone())
            .unwrap_or_default()
    }

    /// Force a database to start from sync params (used when the page had no sync data).
    pub fn reset_to_sync_params(&mut self, db: i64, channel: i64) {
        if let Some(d) = self.dbs.get_mut(&db) {
            d.send_sync_params = true;
            d.last_applied_cursor = None;
            d.sync_channel = channel;
        }
    }

    fn sync_params_for(&self, db: i64, channel: i64) -> String {
        if db == 7 {
            return r#"{"mnet_rank_types":[44]}"#.to_string();
        }
        match channel {
            CHANNEL_MAILBOX => self.params.mailbox.clone(),
            CHANNEL_CONTACT => self.params.contact.clone(),
            _ => self.params.e2ee.clone(),
        }
    }

    /// Build the query for one database step. Returns the payload JSON and the
    /// Lightspeed request type (1 = sync params, 2 = cursor).
    pub fn query(&self, database: i64, state: &DbState, version_id: i64) -> (String, u8) {
        let mut q = DatabaseQuery {
            database,
            last_applied_cursor: None,
            sync_params: None,
            epoch_id: epoch_id(),
            data_trace_id: String::new(),
            version: serde_json::Number::from(version_id),
            failure_count: None,
        };
        let kind = if state.send_sync_params {
            q.sync_params = Some(self.sync_params_for(database, state.sync_channel));
            LS_TYPE_DB_SYNC_PARAMS
        } else {
            q.last_applied_cursor = state.last_applied_cursor.clone();
            LS_TYPE_DB_CURSOR
        };
        (
            serde_json::to_string(&q).expect("query always serializes"),
            kind,
        )
    }

    /// Record the cursors of sync transactions.
    pub fn apply_blocks(&mut self, blocks: &[SyncBlock]) {
        for b in blocks {
            let Some(d) = self.dbs.get_mut(&b.database_id) else {
                tracing::debug!(db = b.database_id, "sync block for an unknown database");
                continue;
            };
            d.last_applied_cursor = Some(b.next_cursor.clone());
            d.send_sync_params = b.send_sync_params;
            d.sync_channel = b.sync_channel;
            d.current_seq_id = b.current_seq_id;
            tracing::debug!(
                db = b.database_id,
                seq = b.current_seq_id,
                "database cursor updated"
            );
        }
    }

    /// Record chat list paging positions. Returns the sync groups that changed.
    pub fn apply_ranges(&mut self, ranges: &[ThreadRange]) -> Vec<i64> {
        let mut changed = Vec::new();
        for r in ranges {
            if !r.has_more_before {
                if r.parent_thread_key == 0
                    && let Some(k) = self.keys.get_mut(&r.sync_group)
                {
                    k.has_more_before = false;
                    changed.push(r.sync_group);
                }
                continue;
            }
            let Some(k) = self.keys.get_mut(&r.sync_group) else {
                tracing::debug!(
                    group = r.sync_group,
                    "thread range for an unknown sync group"
                );
                continue;
            };
            k.has_more_before = true;
            k.min_last_activity_ms = r.min_last_activity_ms;
            k.min_thread_key = r.min_thread_key;
            k.parent_thread_key = r.parent_thread_key;
            changed.push(r.sync_group);
        }
        changed
    }

    /// After a sync step answered with `block`: the state for the next step, or None
    /// when the database is caught up. Also stores the new cursor.
    pub fn next_step(
        &mut self,
        database: i64,
        prev_cursor: &str,
        block: &SyncBlock,
    ) -> Option<DbState> {
        let next = block.next_cursor.as_str();
        if next.is_empty()
            || next == block.current_cursor
            || next == prev_cursor
            || next == "dummy_cursor"
            || !should_recurse(database)
        {
            return None;
        }
        let state = DbState {
            send_sync_params: block.send_sync_params,
            last_applied_cursor: Some(next.to_string()),
            current_seq_id: block.current_seq_id,
            sync_channel: block.sync_channel,
        };
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_uses_params_or_cursor() {
        let mut s = SyncState::new();
        s.params.contact = r#"{"locale":"en_US"}"#.into();
        let (q, kind) = s.query(2, s.db(2).unwrap(), 99);
        assert_eq!(kind, 1);
        let v: serde_json::Value = serde_json::from_str(&q).unwrap();
        assert_eq!(v["sync_params"], r#"{"locale":"en_US"}"#);
        assert_eq!(v["last_applied_cursor"], serde_json::Value::Null);
        assert_eq!(v["version"], 99);

        s.apply_blocks(&[SyncBlock {
            database_id: 1,
            next_cursor: "c1".into(),
            sync_channel: 1,
            ..Default::default()
        }]);
        assert_eq!(s.cursor(1), "c1");
        let (q, kind) = s.query(1, s.db(1).unwrap(), 99);
        assert_eq!(kind, 2);
        let v: serde_json::Value = serde_json::from_str(&q).unwrap();
        assert_eq!(v["last_applied_cursor"], "c1");
        assert_eq!(v["sync_params"], serde_json::Value::Null);
    }

    #[test]
    fn next_step_stops_when_caught_up() {
        let mut s = SyncState::new();
        let b = SyncBlock {
            database_id: 1,
            current_cursor: "a".into(),
            next_cursor: "a".into(),
            ..Default::default()
        };
        assert!(s.next_step(1, "", &b).is_none());
        let b = SyncBlock {
            database_id: 1,
            current_cursor: "a".into(),
            next_cursor: "b".into(),
            ..Default::default()
        };
        assert!(s.next_step(1, "b", &b).is_none());
        assert_eq!(
            s.next_step(1, "a", &b)
                .unwrap()
                .last_applied_cursor
                .as_deref(),
            Some("b")
        );
        assert!(s.next_step(5, "a", &b).is_none());
        let b = SyncBlock {
            next_cursor: "dummy_cursor".into(),
            ..b
        };
        assert!(s.next_step(1, "a", &b).is_none());
    }

    #[test]
    fn ranges_update_key_store() {
        let mut s = SyncState::new();
        let changed = s.apply_ranges(&[ThreadRange {
            sync_group: 1,
            parent_thread_key: -1,
            min_last_activity_ms: 1000,
            has_more_before: true,
            min_thread_key: 42,
        }]);
        assert_eq!(changed, vec![1]);
        let k = s.key_store(1).unwrap();
        assert!(k.has_more_before);
        assert_eq!(k.min_thread_key, 42);
        let changed = s.apply_ranges(&[ThreadRange {
            sync_group: 1,
            parent_thread_key: 0,
            ..Default::default()
        }]);
        assert_eq!(changed, vec![1]);
        assert!(!s.key_store(1).unwrap().has_more_before);
    }
}
