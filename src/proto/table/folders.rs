// Ported from mautrix-meta's messagix (pkg/messagix/table/folders.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSUpsertFolder` (table/folders.go:3).
    LsUpsertFolder {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ThreadName string`, arg 1.
        thread_name: String = 1,
        /// Go `ThreadPictureURL string`, arg 2.
        thread_picture_url: String = 2,
        /// Go `LastActivityTimestampMS int64`, arg 3.
        last_activity_timestamp_ms: i64 = 3,
        /// Go `LastReadWatermarkTimestampMS int64`, arg 4.
        last_read_watermark_timestamp_ms: i64 = 4,
    }
    /// Go: `LSUpsertFolderSeenTimestamp` (table/folders.go:15).
    LsUpsertFolderSeenTimestamp {
        /// Go `ParentThreadKey int64`, arg 0.
        parent_thread_key: i64 = 0,
        /// Go `LastSeenRequestTimestampMs int64`, arg 1.
        last_seen_request_timestamp_ms: i64 = 1,
    }
}
