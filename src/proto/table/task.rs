// Ported from mautrix-meta's messagix (pkg/messagix/table/task.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSTaskExists` (table/task.go:8).
    LsTaskExists {
        /// Go `TaskId int64`, arg 0.
        task_id: i64 = 0,
    }
    /// Go: `LSRemoveTask` (table/task.go:14).
    LsRemoveTask {
        /// Go `TaskId int64`, arg 0.
        task_id: i64 = 0,
    }
    /// Go: `LSUpdateTaskQueueName` (table/task.go:20).
    LsUpdateTaskQueueName {
        /// Go `QueueNameTaskId string`, arg 0.
        queue_name_task_id: String = 0,
        /// Go `QueueName string`, arg 1.
        queue_name: String = 1,
    }
    /// Go: `LSUpdateTaskValue` (table/task.go:27).
    LsUpdateTaskValue {
        /// Go `QueueNameTaskId string`, arg 0.
        queue_name_task_id: String = 0,
        /// Go `TaskValue1 string`, arg 1.
        task_value1: String = 1,
        /// Go `TaskValue2 string`, arg 2.
        task_value2: String = 2,
    }
    /// Go: `LSMailboxTaskCompletionApiOnTaskCompletion` (table/task.go:38).
    LsMailboxTaskCompletionApiOnTaskCompletion {
        /// Go `TaskId int64`, arg 0.
        task_id: i64 = 0,
        /// Go `Success bool`, arg 1.
        success: bool = 1,
    }
    /// Go: `LSIssueNewTask` (table/task.go:45).
    LsIssueNewTask {
        /// Go `QueueName string`, arg 0.
        queue_name: String = 0,
        /// Go `Context int64`, arg 1.
        context: i64 = 1,
        /// Go `TaskValue string`, arg 2.
        task_value: String = 2,
        /// Go `HttpUrlOverride string`, arg 3.
        http_url_override: String = 3,
        /// Go `TimeoutTimestampMs int64`, arg 4.
        timeout_timestamp_ms: i64 = 4,
        /// Go `PluginType int64`, arg 5.
        plugin_type: i64 = 5,
        /// Go `Priority int64`, arg 6.
        priority: i64 = 6,
        /// Go `SyncGroupId int64`, arg 7.
        sync_group_id: i64 = 7,
        /// Go `TransportKey int64`, arg 8.
        transport_key: i64 = 8,
        /// Go `MinTimeToSyncTimestampMs int64`, arg 9.
        min_time_to_sync_timestamp_ms: i64 = 9,
    }
}

impl LsIssueNewTask {
    /// Go `GetLabel` (table/task.go:60): the context as a decimal string.
    pub fn get_label(&self) -> String {
        self.context.to_string()
    }

    /// Go `Create` (table/task.go:64): the raw JSON task payload and the queue name.
    pub fn create(&self) -> (&str, &str) {
        (&self.task_value, &self.queue_name)
    }
}
