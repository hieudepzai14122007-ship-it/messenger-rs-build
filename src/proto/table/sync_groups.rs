// Ported from mautrix-meta's messagix (pkg/messagix/table/sync_groups.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSTruncateTablesForSyncGroup` (table/sync_groups.go:7).
    LsTruncateTablesForSyncGroup {
        /// Go `SyncGroup int64`, arg 0.
        sync_group: i64 = 0,
    }
    /// Go: `LSTruncateThreadRangeTablesForSyncGroup` (table/sync_groups.go:13).
    LsTruncateThreadRangeTablesForSyncGroup {
        /// Go `ParentThreadKey int64`, arg 0.
        parent_thread_key: i64 = 0,
    }
    /// Go: `LSUpsertSyncGroupThreadsRange` (table/sync_groups.go:19).
    LsUpsertSyncGroupThreadsRange {
        /// Go `SyncGroup int64`, arg 0.
        sync_group: i64 = 0,
        /// Go `ParentThreadKey int64`, arg 1.
        parent_thread_key: i64 = 1,
        /// Go `MinLastActivityTimestampMS int64`, arg 2.
        min_last_activity_timestamp_ms: i64 = 2,
        /// Go `HasMoreBefore bool`, arg 3.
        has_more_before: bool = 3,
        /// Go `IsLoadingBefore bool`, arg 4.
        is_loading_before: bool = 4,
        /// Go `MinThreadKey int64`, arg 5.
        min_thread_key: i64 = 5,
    }
    /// Go: `LSMciTraceLog` (table/sync_groups.go:30).
    LsMciTraceLog {
        /// Go `SomeInt0 int64`, arg 0.
        some_int0: i64 = 0,
        /// Go `MCITraceUnsampledEventTraceID string`, arg 1.
        mci_trace_unsampled_event_trace_id: String = 1,
        /// Go `Unknown2 interface{}`, arg 2.
        unknown2: Option<LsValue> = 2,
        /// Go `SomeInt3 int64`, arg 3.
        some_int3: i64 = 3,
        /// Go `Unknown4 interface{}`, arg 4.
        unknown4: Option<LsValue> = 4,
        /// Go `DatascriptExecute string`, arg 5.
        datascript_execute: String = 5,
        /// Go `SomeInt6 int64`, arg 6.
        some_int6: i64 = 6,
    }
    /// Go: `LSExecuteFirstBlockForSyncTransaction` (table/sync_groups.go:42).
    LsExecuteFirstBlockForSyncTransaction {
        /// Go `DatabaseID int64`, arg 0.
        database_id: i64 = 0,
        /// Go `EpochID int64`, arg 1.
        epoch_id: i64 = 1,
        /// Go `CurrentCursor string`, arg 2.
        current_cursor: String = 2,
        /// Go `NextCursor string`, arg 3.
        next_cursor: String = 3,
        /// Go `SyncStatus SyncStatus`, arg 4.
        sync_status: SyncStatus = 4,
        /// Go `SendSyncParams bool`, arg 5.
        send_sync_params: bool = 5,
        /// Go `MinTimeToSyncTimestampMS int64`, arg 6. fix this, use conditionIndex
        min_time_to_sync_timestamp_ms: i64 = 6,
        /// Go `CanIgnoreTimestamp bool`, arg 7.
        can_ignore_timestamp: bool = 7,
        /// Go `SyncChannel int64`, arg 8.
        sync_channel: i64 = 8,
    }
    /// Go: `LSExecuteFirstBlockForSyncTransactionV4` (table/sync_groups.go:81).
    LsExecuteFirstBlockForSyncTransactionV4 {
        /// Go `DatabaseID int64`, arg 0.
        database_id: i64 = 0,
        /// Go `EpochID int64`, arg 1.
        epoch_id: i64 = 1,
        /// Go `CurrentCursor string`, arg 2.
        current_cursor: String = 2,
        /// Go `NextCursor string`, arg 3.
        next_cursor: String = 3,
        /// Go `CurrentSeqID int64`, arg 4.
        current_seq_id: i64 = 4,
        /// Go `SyncStatus SyncStatus`, arg 5.
        sync_status: SyncStatus = 5,
        /// Go `SendSyncParams bool`, arg 6.
        send_sync_params: bool = 6,
        /// Go `MinTimeToSyncTimestampMS int64`, arg 7. fix this, use conditionIndex
        min_time_to_sync_timestamp_ms: i64 = 7,
        /// Go `CanIgnoreTimestamp bool`, arg 8.
        can_ignore_timestamp: bool = 8,
        /// Go `SyncChannel int64`, arg 9.
        sync_channel: i64 = 9,
    }
    /// Go: `LSExecuteFinallyBlockForSyncTransaction` (table/sync_groups.go:96).
    LsExecuteFinallyBlockForSyncTransaction {
        /// Go `ShouldFlush bool`, arg 0. shouldFlush ? should sync ?
        should_flush: bool = 0,
        /// Go `SyncDatabaseID int64`, arg 1.
        sync_database_id: i64 = 1,
        /// Go `EpochID int64`, arg 2.
        epoch_id: i64 = 2,
    }
    /// Go: `LSSetHMPSStatus` (table/sync_groups.go:104).
    LsSetHmpsStatus {
        /// Go `AccountId int64`, arg 0.
        account_id: i64 = 0,
        /// Go `Unknown1 int64`, arg 1.
        unknown1: i64 = 1,
        /// Go `Timestamp int64`, arg 2.
        timestamp: i64 = 2,
    }
    /// Go: `LSUpsertSequenceID` (table/sync_groups.go:112).
    LsUpsertSequenceId {
        /// Go `LastAppliedMailboxSequenceId int64`, arg 0.
        last_applied_mailbox_sequence_id: i64 = 0,
    }
    /// Go: `LSSetRegionHint` (table/sync_groups.go:118).
    LsSetRegionHint {
        /// Go `Unknown0 int64`, arg 0.
        unknown0: i64 = 0,
        /// Go `RegionHint string`, arg 1.
        region_hint: String = 1,
    }
    /// Go: `LSUpsertGradientColor` (table/sync_groups.go:125).
    LsUpsertGradientColor {
        /// Go `ThemeFbid int64`, arg 0.
        theme_fbid: i64 = 0,
        /// Go `GradientIndex int64`, arg 1.
        gradient_index: i64 = 1,
        /// Go `Color int64`, arg 2.
        color: i64 = 2,
        /// Go `Type int64`, arg 3.
        r#type: i64 = 3,
    }
    /// Go: `LSUpsertTheme` (table/sync_groups.go:134).
    LsUpsertTheme {
        /// Go `Fbid int64`, arg 0.
        fbid: i64 = 0,
        /// Go `NormalThemeId int64`, arg 0.
        normal_theme_id: i64 = 0,
        /// Go `ThemeIdx int64`, arg 1.
        theme_idx: i64 = 1,
        /// Go `FallbackColor int64`, arg 2.
        fallback_color: i64 = 2,
        /// Go `ReverseGradiantsForRadial bool`, arg 3.
        reverse_gradiants_for_radial: bool = 3,
        /// Go `AccessibilityLabel string`, arg 4.
        accessibility_label: String = 4,
        /// Go `IconUrl string`, arg 5.
        icon_url: String = 5,
        /// Go `IconUrlFallback string`, arg 6.
        icon_url_fallback: String = 6,
        /// Go `BackgroundUrl string`, arg 8.
        background_url: String = 8,
        /// Go `IsDeprecated bool`, arg 11.
        is_deprecated: bool = 11,
        /// Go `AppColorMode int64`, arg 13.
        app_color_mode: i64 = 13,
        /// Go `TitlebarBackgroundColor int64`, arg 14.
        titlebar_background_color: i64 = 14,
        /// Go `TitlebarButtonTintColor int64`, arg 15.
        titlebar_button_tint_color: i64 = 15,
        /// Go `TitlebarTextColor int64`, arg 16.
        titlebar_text_color: i64 = 16,
        /// Go `ComposerTintColor int64`, arg 17.
        composer_tint_color: i64 = 17,
        /// Go `ComposerUnselectedTintColor int64`, arg 18.
        composer_unselected_tint_color: i64 = 18,
        /// Go `ComposerInputTextPlaceholderColor int64`, arg 19.
        composer_input_text_placeholder_color: i64 = 19,
        /// Go `ComposerInputBackgroundColor int64`, arg 20.
        composer_input_background_color: i64 = 20,
        /// Go `ComposerInputBorderColor int64`, arg 21.
        composer_input_border_color: i64 = 21,
        /// Go `ComposerInputBorderWidth int64`, arg 22.
        composer_input_border_width: i64 = 22,
        /// Go `ComposerBackgroundColor int64`, arg 23.
        composer_background_color: i64 = 23,
        /// Go `MessageTextColor int64`, arg 24.
        message_text_color: i64 = 24,
        /// Go `MessageBorderColor int64`, arg 25.
        message_border_color: i64 = 25,
        /// Go `MessageBorderWidth int64`, arg 26.
        message_border_width: i64 = 26,
        /// Go `IncomingMessageTextColor int64`, arg 27.
        incoming_message_text_color: i64 = 27,
        /// Go `IncomingMessageBorderColor int64`, arg 28.
        incoming_message_border_color: i64 = 28,
        /// Go `IncomingMessageBorderWidth int64`, arg 29.
        incoming_message_border_width: i64 = 29,
        /// Go `DeliveryReceiptColor int64`, arg 30.
        delivery_receipt_color: i64 = 30,
        /// Go `TertiaryTextColor int64`, arg 31.
        tertiary_text_color: i64 = 31,
        /// Go `PrimaryButtonBackgroundColor int64`, arg 32.
        primary_button_background_color: i64 = 32,
        /// Go `HotLikeColor int64`, arg 33.
        hot_like_color: i64 = 33,
        /// Go `SecondaryTextColor int64`, arg 34.
        secondary_text_color: i64 = 34,
        /// Go `QuotedIncomingMessageBubbleColor int64`, arg 35.
        quoted_incoming_message_bubble_color: i64 = 35,
        /// Go `CornerRadius int64`, arg 36.
        corner_radius: i64 = 36,
        /// Go `BlurredComposerBackgroundColor int64`, arg 37.
        blurred_composer_background_color: i64 = 37,
        /// Go `ComposerSecondaryButtonColor int64`, arg 38.
        composer_secondary_button_color: i64 = 38,
        /// Go `ComposerPlaceholderTextColor int64`, arg 39.
        composer_placeholder_text_color: i64 = 39,
    }
    /// Go: `LSAppendDataTraceAddon` (table/sync_groups.go:176).
    LsAppendDataTraceAddon {
        /// Go `TraceId string`, arg 0.
        trace_id: String = 0,
        /// Go `CheckPointId int64`, arg 1.
        check_point_id: i64 = 1,
        /// Go `SyncChannel int64`, arg 2.
        sync_channel: i64 = 2,
        /// Go `ErrorMessage string`, arg 3.
        error_message: String = 3,
        /// Go `Tags string`, arg 4.
        tags: String = 4,
    }
    /// Go: `LSTruncatePresenceDatabase` (table/sync_groups.go:186).
    LsTruncatePresenceDatabase {
        /// Go `ShouldTruncate bool`, arg 0.
        should_truncate: bool = 0,
    }
    /// Go: `LSUpdateLastSyncCompletedTimestampMsToNow` (table/sync_groups.go:192).
    LsUpdateLastSyncCompletedTimestampMsToNow {
        /// Go `Unknown0 int64`, arg 0.
        unknown0: i64 = 0,
    }
    /// Go: `LSStoryContactSyncFromBucket` (table/sync_groups.go:198).
    LsStoryContactSyncFromBucket {
    }
    /// Go: `LSDeleteThenInsertBotProfileInfoCategoryV2` (table/sync_groups.go:202).
    LsDeleteThenInsertBotProfileInfoCategoryV2 {
        /// Go `Category string`, arg 0.
        category: String = 0,
        /// Go `BotID int64`, arg 1.
        bot_id: i64 = 1,
        /// Go `UnknownFloat2 float64`, arg 2.
        unknown_float2: f64 = 2,
    }
    /// Go: `LSDeleteThenInsertBotProfileInfoV2` (table/sync_groups.go:210).
    LsDeleteThenInsertBotProfileInfoV2 {
        /// Go `BotID int64`, arg 0.
        bot_id: i64 = 0,
        /// Go `IsCreatedByViewer bool`, arg 1.
        is_created_by_viewer: bool = 1,
        /// Go `TintColor int64`, arg 2.
        tint_color: i64 = 2,
        /// Go `ShortDescription string`, arg 3.
        short_description: String = 3,
        /// Go `Description string`, arg 4.
        description: String = 4,
    }
    /// Go: `LSHandleSyncFailure` (table/sync_groups.go:220).
    LsHandleSyncFailure {
        /// Go `DatabaseID int64`, arg 0.
        database_id: i64 = 0,
        /// Go `ErrorMessage string`, arg 1.
        error_message: String = 1,
    }
}

impl LsExecuteFirstBlockForSyncTransaction {
    /// Go `(*LSExecuteFirstBlockForSyncTransaction).ToV4` (table/sync_groups.go:65):
    /// same columns, `current_seq_id` = 0.
    pub fn to_v4(&self) -> LsExecuteFirstBlockForSyncTransactionV4 {
        LsExecuteFirstBlockForSyncTransactionV4 {
            database_id: self.database_id,
            epoch_id: self.epoch_id,
            current_cursor: self.current_cursor.clone(),
            next_cursor: self.next_cursor.clone(),
            current_seq_id: 0,
            sync_status: self.sync_status,
            send_sync_params: self.send_sync_params,
            min_time_to_sync_timestamp_ms: self.min_time_to_sync_timestamp_ms,
            can_ignore_timestamp: self.can_ignore_timestamp,
            sync_channel: self.sync_channel,
            unrecognized: self.unrecognized.clone(),
        }
    }
}
