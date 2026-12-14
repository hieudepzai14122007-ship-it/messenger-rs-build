// Ported from mautrix-meta's messagix (pkg/messagix/table/threads.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSTruncateMetadataThreads` (table/threads.go:19).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsTruncateMetadataThreads {
    }
    /// Go: `LSUpsertInboxThreadsRange` (table/threads.go:21).
    LsUpsertInboxThreadsRange {
        /// Go `SyncGroup int64`, arg 0.
        sync_group: i64 = 0,
        /// Go `MinLastActivityTimestampMs int64`, arg 1.
        min_last_activity_timestamp_ms: i64 = 1,
        /// Go `HasMoreBefore bool`, arg 2.
        has_more_before: bool = 2,
        /// Go `IsLoadingBefore bool`, arg 3.
        is_loading_before: bool = 3,
        /// Go `MinThreadKey int64`, arg 4.
        min_thread_key: i64 = 4,
    }
    /// Go: `LSUpdateThreadsRangesV2` (table/threads.go:31).
    LsUpdateThreadsRangesV2 {
        /// Go `FolderName string`, arg 0.
        folder_name: String = 0,
        /// Go `ParentThreadKey int64`, arg 1. not sure
        parent_thread_key: i64 = 1,
        /// Go `MinLastActivityTimestampMs int64`, arg 2.
        min_last_activity_timestamp_ms: i64 = 2,
        /// Go `MinThreadKey int64`, arg 3.
        min_thread_key: i64 = 3,
        /// Go `IsLoadingBefore int64`, arg 4. not sure
        is_loading_before: i64 = 4,
    }
    /// Go: `LSDeleteThenInsertThread` (table/threads.go:41).
    LsDeleteThenInsertThread {
        /// Go `LastActivityTimestampMs int64`, arg 0.
        last_activity_timestamp_ms: i64 = 0,
        /// Go `LastReadWatermarkTimestampMs int64`, arg 1.
        last_read_watermark_timestamp_ms: i64 = 1,
        /// Go `Snippet string`, arg 2.
        snippet: String = 2,
        /// Go `ThreadName string`, arg 3.
        thread_name: String = 3,
        /// Go `ThreadPictureUrl string`, arg 4.
        thread_picture_url: String = 4,
        /// Go `NeedsAdminApprovalForNewParticipant bool`, arg 5.
        needs_admin_approval_for_new_participant: bool = 5,
        /// Go `AuthorityLevel int64`, arg 6.
        authority_level: i64 = 6,
        /// Go `ThreadKey int64`, arg 7.
        thread_key: i64 = 7,
        /// Go `MailboxType int64`, arg 8.
        mailbox_type: i64 = 8,
        /// Go `ThreadType ThreadType`, arg 9.
        thread_type: ThreadType = 9,
        /// Go `FolderName string`, arg 10.
        folder_name: String = 10,
        /// Go `ThreadPictureUrlFallback string`, arg 11.
        thread_picture_url_fallback: String = 11,
        /// Go `ThreadPictureUrlExpirationTimestampMs int64`, arg 12.
        thread_picture_url_expiration_timestamp_ms: i64 = 12,
        /// Go `RemoveWatermarkTimestampMs int64`, arg 13.
        remove_watermark_timestamp_ms: i64 = 13,
        /// Go `MuteExpireTimeMs int64`, arg 14.
        mute_expire_time_ms: i64 = 14,
        /// Go `MuteCallsExpireTimeMs int64`, arg 15.
        mute_calls_expire_time_ms: i64 = 15,
        /// Go `GroupNotificationSettings int64`, arg 16.
        group_notification_settings: i64 = 16,
        /// Go `IsAdminSnippet bool`, arg 17.
        is_admin_snippet: bool = 17,
        /// Go `SnippetSenderContactId int64`, arg 18.
        snippet_sender_contact_id: i64 = 18,
        /// Go `SnippetStringHash int64`, arg 21.
        snippet_string_hash: i64 = 21,
        /// Go `SnippetStringArgument1 int64`, arg 22.
        snippet_string_argument1: i64 = 22,
        /// Go `SnippetAttribution int64`, arg 23.
        snippet_attribution: i64 = 23,
        /// Go `SnippetAttributionStringHash int64`, arg 24.
        snippet_attribution_string_hash: i64 = 24,
        /// Go `DisappearingSettingTtl int64`, arg 25.
        disappearing_setting_ttl: i64 = 25,
        /// Go `DisappearingSettingUpdatedTs int64`, arg 26.
        disappearing_setting_updated_ts: i64 = 26,
        /// Go `DisappearingSettingUpdatedBy int64`, arg 27.
        disappearing_setting_updated_by: i64 = 27,
        /// Go `OngoingCallState int64`, arg 29.
        ongoing_call_state: i64 = 29,
        /// Go `CannotReplyReason string`, arg 30.
        cannot_reply_reason: String = 30,
        /// Go `CustomEmoji string`, arg 31.
        custom_emoji: String = 31,
        /// Go `CustomEmojiImageUrl string`, arg 32.
        custom_emoji_image_url: String = 32,
        /// Go `OutgoingBubbleColor int64`, arg 33.
        outgoing_bubble_color: i64 = 33,
        /// Go `ThemeFbid int64`, arg 34.
        theme_fbid: i64 = 34,
        /// Go `ParentThreadKey int64`, arg 35.
        parent_thread_key: i64 = 35,
        /// Go `NullstateDescriptionText1 string`, arg 36.
        nullstate_description_text1: String = 36,
        /// Go `NullstateDescriptionType1 int64`, arg 37.
        nullstate_description_type1: i64 = 37,
        /// Go `NullstateDescriptionText2 string`, arg 38.
        nullstate_description_text2: String = 38,
        /// Go `NullstateDescriptionType2 int64`, arg 39.
        nullstate_description_type2: i64 = 39,
        /// Go `NullstateDescriptionText3 string`, arg 40.
        nullstate_description_text3: String = 40,
        /// Go `NullstateDescriptionType3 int64`, arg 41.
        nullstate_description_type3: i64 = 41,
        /// Go `SnippetHasEmoji bool`, arg 42.
        snippet_has_emoji: bool = 42,
        /// Go `HasPersistentMenu bool`, arg 43.
        has_persistent_menu: bool = 43,
        /// Go `DisableComposerInput bool`, arg 44.
        disable_composer_input: bool = 44,
        /// Go `CannotUnsendReason int64`, arg 45.
        cannot_unsend_reason: i64 = 45,
        /// Go `ViewedPluginKey int64`, arg 46.
        viewed_plugin_key: i64 = 46,
        /// Go `ViewedPluginContext int64`, arg 47.
        viewed_plugin_context: i64 = 47,
        /// Go `ClientThreadKey int64`, arg 48.
        client_thread_key: i64 = 48,
        /// Go `Capabilities int64`, arg 49.
        capabilities: i64 = 49,
        /// Go `ShouldRoundThreadPicture int64`, arg 50.
        should_round_thread_picture: i64 = 50,
        /// Go `ProactiveWarningDismissTime int64`, arg 51.
        proactive_warning_dismiss_time: i64 = 51,
        /// Go `IsCustomThreadPicture bool`, arg 52.
        is_custom_thread_picture: bool = 52,
        /// Go `OtidOfFirstMessage int64`, arg 53.
        otid_of_first_message: i64 = 53,
        /// Go `NormalizedSearchTerms string`, arg 54.
        normalized_search_terms: String = 54,
        /// Go `AdditionalThreadContext string`, arg 55.
        additional_thread_context: String = 55,
        /// Go `DisappearingThreadKey int64`, arg 56.
        disappearing_thread_key: i64 = 56,
        /// Go `IsDisappearingMode bool`, arg 57.
        is_disappearing_mode: bool = 57,
        /// Go `DisappearingModeInitiator int64`, arg 58.
        disappearing_mode_initiator: i64 = 58,
        /// Go `UnreadDisappearingMessageCount int64`, arg 59.
        unread_disappearing_message_count: i64 = 59,
        /// Go `LastMessageCtaId int64`, arg 61.
        last_message_cta_id: i64 = 61,
        /// Go `LastMessageCtaType string`, arg 62.
        last_message_cta_type: String = 62,
        /// Go `ConsistentThreadFbid int64`, arg 63.
        consistent_thread_fbid: i64 = 63,
        /// Go `ThreadDescription string`, arg 64.
        thread_description: String = 64,
        /// Go `UnsendLimitMs int64`, arg 65.
        unsend_limit_ms: i64 = 65,
        /// Go `SyncGroup int64`, arg 66.
        sync_group: i64 = 66,
        /// Go `ThreadInvitesEnabled int64`, arg 67.
        thread_invites_enabled: i64 = 67,
        /// Go `ThreadInviteLink string`, arg 68.
        thread_invite_link: String = 68,
        /// Go `NumUnreadSubthreads int64`, arg 69.
        num_unread_subthreads: i64 = 69,
        /// Go `SubthreadCount int64`, arg 70.
        subthread_count: i64 = 70,
        /// Go `ThreadInvitesEnabledV2 int64`, arg 71.
        thread_invites_enabled_v2: i64 = 71,
        /// Go `JoinRequestApprovalSetting int64`, arg 72.
        join_request_approval_setting: i64 = 72,
        /// Go `PendingJoinRequestsCount int64`, arg 73.
        pending_join_requests_count: i64 = 73,
        /// Go `EventStartTimestampMs int64`, arg 74.
        event_start_timestamp_ms: i64 = 74,
        /// Go `EventEndTimestampMs int64`, arg 75.
        event_end_timestamp_ms: i64 = 75,
        /// Go `TakedownState int64`, arg 76.
        takedown_state: i64 = 76,
        /// Go `MemberCount int64`, arg 77.
        member_count: i64 = 77,
        /// Go `AdmodCount int64`, arg 78.
        admod_count: i64 = 78,
        /// Go `SecondaryParentThreadKey int64`, arg 79.
        secondary_parent_thread_key: i64 = 79,
        /// Go `IgFolder int64`, arg 80.
        ig_folder: i64 = 80,
        /// Go `InviterId int64`, arg 81.
        inviter_id: i64 = 81,
        /// Go `ThreadTags int64`, arg 82.
        thread_tags: i64 = 82,
        /// Go `ReadReceiptsDisabledV2 any`, arg 83.
        read_receipts_disabled_v2: Option<LsValue> = 83,
        /// Go `ThreadStatus int64`, arg 84.
        thread_status: i64 = 84,
        /// Go `ThreadSubtype int64`, arg 85.
        thread_subtype: i64 = 85,
        /// Go `PauseThreadTimestamp int64`, arg 86.
        pause_thread_timestamp: i64 = 86,
        /// Go `Metadata any`, arg 87.
        metadata: Option<LsValue> = 87,
        /// Go `SyncSource any`, arg 88.
        sync_source: Option<LsValue> = 88,
        /// Go `UnreadMessageCount int64`, arg 89.
        unread_message_count: i64 = 89,
    }
    /// Go: `LSAddParticipantIdToGroupThread` (table/threads.go:168).
    LsAddParticipantIdToGroupThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ContactId int64`, arg 1.
        contact_id: i64 = 1,
        /// Go `ReadWatermarkTimestampMs int64`, arg 2.
        read_watermark_timestamp_ms: i64 = 2,
        /// Go `ReadActionTimestampMs int64`, arg 3.
        read_action_timestamp_ms: i64 = 3,
        /// Go `DeliveredWatermarkTimestampMs int64`, arg 4.
        delivered_watermark_timestamp_ms: i64 = 4,
        /// Go `Nickname string`, arg 5.
        nickname: String = 5,
        /// Go `IsAdmin bool`, arg 6.
        is_admin: bool = 6,
        /// Go `SubscribeSource string`, arg 7.
        subscribe_source: String = 7,
        /// Go `AuthorityLevel int64`, arg 9.
        authority_level: i64 = 9,
        /// Go `NormalizedSearchTerms string`, arg 10.
        normalized_search_terms: String = 10,
        /// Go `GroupParticipantJoinState int64`, arg 11.
        group_participant_join_state: i64 = 11,
        /// Go `IsModerator bool`, arg 12.
        is_moderator: bool = 12,
        /// Go `IsSuperAdmin bool`, arg 13.
        is_super_admin: bool = 13,
        /// Go `ThreadRoles int64`, arg 14.
        thread_roles: i64 = 14,
    }
    /// Go: `LSWriteThreadCapabilities` (table/threads.go:191).
    LsWriteThreadCapabilities {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Capabilities int64`, arg 1.
        capabilities: i64 = 1,
        /// Go `Capabilities2 int64`, arg 2.
        capabilities2: i64 = 2,
        /// Go `Capabilities3 int64`, arg 3.
        capabilities3: i64 = 3,
        /// Go `Capabilities4 int64`, arg 4.
        capabilities4: i64 = 4,
        /// Go `Capabilities5 int64`, arg 5.
        capabilities5: i64 = 5,
    }
    /// Go: `LSUpdateReadReceipt` (table/threads.go:202).
    LsUpdateReadReceipt {
        /// Go `ReadWatermarkTimestampMs int64`, arg 0.
        read_watermark_timestamp_ms: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `ContactId int64`, arg 2.
        contact_id: i64 = 2,
        /// Go `ReadActionTimestampMs int64`, arg 3.
        read_action_timestamp_ms: i64 = 3,
    }
    /// Go: `LSThreadsRangesQuery` (table/threads.go:215).
    LsThreadsRangesQuery {
        /// Go `ParentThreadKey int64`, arg 0.
        parent_thread_key: i64 = 0,
        /// Go `Unknown1 bool`, arg 1.
        unknown1: bool = 1,
        /// Go `IsAfter bool`, arg 2.
        is_after: bool = 2,
        /// Go `ReferenceThreadKey int64`, arg is_after ? 4 : 3.
        reference_thread_key: i64 = { if is_after { 4 } else { 3 } },
        /// Go `ReferenceActivityTimestamp int64`, arg is_after ? 5 : 6.
        reference_activity_timestamp: i64 = { if is_after { 5 } else { 6 } },
        /// Go `AdditionalPagesToFetch int64`, arg 7.
        additional_pages_to_fetch: i64 = 7,
        /// Go `Unknown8 bool`, arg 8.
        unknown8: bool = 8,
    }
    /// Go: `LSUpdateTypingIndicator` (table/threads.go:227).
    LsUpdateTypingIndicator {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `SenderId int64`, arg 1.
        sender_id: i64 = 1,
        /// Go `IsTyping bool`, arg 2.
        is_typing: bool = 2,
    }
    /// Go: `LSMoveThreadToInboxAndUpdateParent` (table/threads.go:239).
    LsMoveThreadToInboxAndUpdateParent {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ParentThreadKey int64`, arg 1.
        parent_thread_key: i64 = 1,
    }
    /// Go: `LSUpdateThreadSnippet` (table/threads.go:246).
    LsUpdateThreadSnippet {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Snippet string`, arg 1.
        snippet: String = 1,
        /// Go `IsAdminSnippet bool`, arg 2.
        is_admin_snippet: bool = 2,
        /// Go `SnippetSenderContactId int64`, arg 3.
        snippet_sender_contact_id: i64 = 3,
        /// Go `SnippetHasEmoji bool`, arg 4.
        snippet_has_emoji: bool = 4,
        /// Go `ViewedPluginKey string`, arg 5.
        viewed_plugin_key: String = 5,
        /// Go `ViewedPluginContext string`, arg 6.
        viewed_plugin_context: String = 6,
    }
    /// Go: `LSVerifyThreadExists` (table/threads.go:258).
    LsVerifyThreadExists {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ThreadType ThreadType`, arg 1.
        thread_type: ThreadType = 1,
        /// Go `FolderName string`, arg 2.
        folder_name: String = 2,
        /// Go `ParentThreadKey int64`, arg 3.
        parent_thread_key: i64 = 3,
        /// Go `AuthorityLevel int64`, arg 4.
        authority_level: i64 = 4,
        /// Go `SyncGroup int64`, arg 5.
        sync_group: i64 = 5,
    }
    /// Go: `LSBumpThread` (table/threads.go:281).
    LsBumpThread {
        /// Go `LastReadWatermarkTimestampMs int64`, arg 0.
        last_read_watermark_timestamp_ms: i64 = 0,
        /// Go `BumpStatus ThreadBumpStatus`, arg 1.
        bump_status: ThreadBumpStatus = 1,
        /// Go `ThreadKey int64`, arg 2.
        thread_key: i64 = 2,
    }
    /// Go: `LSUpdateThreadSnippetFromLastMessage` (table/threads.go:290).
    LsUpdateThreadSnippetFromLastMessage {
        /// Go `AccountId int64`, arg 0.
        account_id: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `Snippet1 string`, arg 2.
        snippet1: String = 2,
        /// Go `Snippet2 string`, arg 3.
        snippet2: String = 3,
        /// Go `Snippet3 string`, arg 4.
        snippet3: String = 4,
        /// Go `Snippet4 string`, arg 5.
        snippet4: String = 5,
        /// Go `Snippet5 string`, arg 6.
        snippet5: String = 6,
        /// Go `Snippet6 string`, arg 7.
        snippet6: String = 7,
        /// Go `Snippet7 string`, arg 8.
        snippet7: String = 8,
        /// Go `Snippet8 string`, arg 9.
        snippet8: String = 9,
        /// Go `Snippet9 string`, arg 10.
        snippet9: String = 10,
        /// Go `IsAdminSnippet bool`, arg 11.
        is_admin_snippet: bool = 11,
    }
    /// Go: `LSUpdateThreadSnippetFromLastMessageV2` (table/threads.go:307).
    LsUpdateThreadSnippetFromLastMessageV2 {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSDeleteBannersByIds` (table/threads.go:313).
    LsDeleteBannersByIds {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateDeliveryReceipt` (table/threads.go:319).
    LsUpdateDeliveryReceipt {
        /// Go `DeliveredWatermarkTimestampMs int64`, arg 0.
        delivered_watermark_timestamp_ms: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `ContactId int64`, arg 2.
        contact_id: i64 = 2,
    }
    /// Go: `LSUpdateOptimisticContextThreadKeys` (table/threads.go:327).
    LsUpdateOptimisticContextThreadKeys {
        /// Go `ThreadKey1 int64`, arg 0.
        thread_key1: i64 = 0,
        /// Go `ThreadKey2 int64`, arg 1.
        thread_key2: i64 = 1,
    }
    /// Go: `LSReplaceOptimisticThread` (table/threads.go:334).
    LsReplaceOptimisticThread {
        /// Go `ThreadKey1 int64`, arg 0.
        thread_key1: i64 = 0,
        /// Go `ThreadKey2 int64`, arg 1.
        thread_key2: i64 = 1,
    }
    /// Go: `LSApplyNewGroupThread` (table/threads.go:341).
    LsApplyNewGroupThread {
        /// Go `OtidOfFirstMessage string`, arg 0.
        otid_of_first_message: String = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `ThreadType ThreadType`, arg 2.
        thread_type: ThreadType = 2,
        /// Go `FolderName string`, arg 3.
        folder_name: String = 3,
        /// Go `ParentThreadKey int64`, arg 4.
        parent_thread_key: i64 = 4,
        /// Go `ThreadPictureUrlFallback string`, arg 5.
        thread_picture_url_fallback: String = 5,
        /// Go `LastActivityTimestampMs int64`, arg 6.
        last_activity_timestamp_ms: i64 = 6,
        /// Go `LastReadWatermarkTimestampMs int64`, arg 6.
        last_read_watermark_timestamp_ms: i64 = 6,
        /// Go `NullstateDescriptionText1 string`, arg 8.
        nullstate_description_text1: String = 8,
        /// Go `NullstateDescriptionType1 int64`, arg 9.
        nullstate_description_type1: i64 = 9,
        /// Go `NullstateDescriptionText2 string`, arg 10.
        nullstate_description_text2: String = 10,
        /// Go `NullstateDescriptionType2 int64`, arg 11.
        nullstate_description_type2: i64 = 11,
        /// Go `CannotUnsendReason int64`, arg 12.
        cannot_unsend_reason: i64 = 12,
        /// Go `Capabilities int64`, arg 13.
        capabilities: i64 = 13,
        /// Go `InviterId int64`, arg 14.
        inviter_id: i64 = 14,
        /// Go `IgFolder int64`, arg 15.
        ig_folder: i64 = 15,
        /// Go `ThreadSubtype int64`, arg 16.
        thread_subtype: i64 = 16,
    }
    /// Go: `LSRemoveAllParticipantsForThread` (table/threads.go:363).
    LsRemoveAllParticipantsForThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateThreadInviteLinksInfo` (table/threads.go:369).
    LsUpdateThreadInviteLinksInfo {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ThreadInvitesEnabled int64`, arg 1. 0 or 1
        thread_invites_enabled: i64 = 1,
        /// Go `ThreadInviteLink string`, arg 2.
        thread_invite_link: String = 2,
    }
    /// Go: `LSUpdateThreadParticipantAdminStatus` (table/threads.go:377).
    LsUpdateThreadParticipantAdminStatus {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ContactId int64`, arg 1.
        contact_id: i64 = 1,
        /// Go `IsAdmin bool`, arg 2.
        is_admin: bool = 2,
    }
    /// Go: `LSUpdateParticipantSubscribeSourceText` (table/threads.go:385).
    LsUpdateParticipantSubscribeSourceText {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ContactId int64`, arg 1.
        contact_id: i64 = 1,
        /// Go `SubscribeSource string`, arg 2.
        subscribe_source: String = 2,
    }
    /// Go: `LSOverwriteAllThreadParticipantsAdminStatus` (table/threads.go:393).
    LsOverwriteAllThreadParticipantsAdminStatus {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `IsAdmin bool`, arg 1.
        is_admin: bool = 1,
    }
    /// Go: `LSUpdateParticipantCapabilities` (table/threads.go:400).
    LsUpdateParticipantCapabilities {
        /// Go `ContactId int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
    }
    /// Go: `LSChangeViewerStatus` (table/threads.go:407).
    LsChangeViewerStatus {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `CannotReplyReason string`, arg 1.
        cannot_reply_reason: String = 1,
    }
    /// Go: `LSSyncUpdateThreadName` (table/threads.go:414).
    LsSyncUpdateThreadName {
        /// Go `ThreadName string`, arg 0.
        thread_name: String = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `ThreadName1 string`, arg 2.
        thread_name1: String = 2,
    }
    /// Go: `LSSetThreadImageURL` (table/threads.go:426).
    LsSetThreadImageUrl {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ImageURL string`, arg 1.
        image_url: String = 1,
        /// Go `ImageFallbackURL string`, arg 2.
        image_fallback_url: String = 2,
        /// Go `ImageURLExpiryTimeMS int64`, arg 3.
        image_url_expiry_time_ms: i64 = 3,
        /// Go `IsCustomThreadPicture bool`, arg 4.
        is_custom_thread_picture: bool = 4,
        /// Go `ShouldRoundThreadPicture bool`, arg 5.
        should_round_thread_picture: bool = 5,
    }
    /// Go: `LSWriteCTAIdToThreadsTable` (table/threads.go:441).
    LsWriteCtaIdToThreadsTable {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `LastMessageCtaType string`, arg 1.
        last_message_cta_type: String = 1,
        /// Go `LastMessageCtaTimestampMs int64`, arg 2.
        last_message_cta_timestamp_ms: i64 = 2,
    }
    /// Go: `LSQueryAdditionalGroupThreads` (table/threads.go:449).
    LsQueryAdditionalGroupThreads {
        /// Go `NumThreads int64`, arg 0.
        num_threads: i64 = 0,
        /// Go `NumMessages int64`, arg 1.
        num_messages: i64 = 1,
        /// Go `AdditionalPagesToFetch int64`, arg 2.
        additional_pages_to_fetch: i64 = 2,
    }
    /// Go: `LSDeleteThenInsertIgThreadInfo` (table/threads.go:457).
    LsDeleteThenInsertIgThreadInfo {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `IgThreadId string`, arg 1.
        ig_thread_id: String = 1,
    }
    /// Go: `LSMarkThreadRead` (table/threads.go:464).
    LsMarkThreadRead {
        /// Go `LastReadWatermarkTimestampMs int64`, arg 0.
        last_read_watermark_timestamp_ms: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
    }
    /// Go: `LSMarkThreadReadV2` (table/threads.go:475).
    LsMarkThreadReadV2 {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `LastReadWatermarkTimestampMs int64`, arg 1.
        last_read_watermark_timestamp_ms: i64 = 1,
    }
    /// Go: `LSUpdateParentFolderReadWatermark` (table/threads.go:486).
    LsUpdateParentFolderReadWatermark {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateOrInsertThread` (table/threads.go:493).
    LsUpdateOrInsertThread {
        /// Go `LastActivityTimestampMs int64`, arg 0.
        last_activity_timestamp_ms: i64 = 0,
        /// Go `LastReadWatermarkTimestampMs int64`, arg 1.
        last_read_watermark_timestamp_ms: i64 = 1,
        /// Go `Snippet string`, arg 2.
        snippet: String = 2,
        /// Go `ThreadName string`, arg 3.
        thread_name: String = 3,
        /// Go `ThreadPictureUrl string`, arg 4.
        thread_picture_url: String = 4,
        /// Go `NeedsAdminApprovalForNewParticipant bool`, arg 5.
        needs_admin_approval_for_new_participant: bool = 5,
        /// Go `AuthorityLevel int64`, arg 6.
        authority_level: i64 = 6,
        /// Go `ThreadKey int64`, arg 7.
        thread_key: i64 = 7,
        /// Go `MailboxType int64`, arg 8.
        mailbox_type: i64 = 8,
        /// Go `ThreadType ThreadType`, arg 9.
        thread_type: ThreadType = 9,
        /// Go `FolderName string`, arg 10.
        folder_name: String = 10,
        /// Go `ThreadPictureUrlFallback string`, arg 11.
        thread_picture_url_fallback: String = 11,
        /// Go `ThreadPictureUrlExpirationTimestampMs int64`, arg 12.
        thread_picture_url_expiration_timestamp_ms: i64 = 12,
        /// Go `RemoveWatermarkTimestampMs int64`, arg 13.
        remove_watermark_timestamp_ms: i64 = 13,
        /// Go `MuteExpireTimeMs int64`, arg 14.
        mute_expire_time_ms: i64 = 14,
        /// Go `MuteMentionExpireTimeMs int64`, arg 15.
        mute_mention_expire_time_ms: i64 = 15,
        /// Go `MuteCallsExpireTimeMs int64`, arg 16.
        mute_calls_expire_time_ms: i64 = 16,
        /// Go `GroupNotificationSettings int64`, arg 19.
        group_notification_settings: i64 = 19,
        /// Go `IsAdminSnippet bool`, arg 20.
        is_admin_snippet: bool = 20,
        /// Go `SnippetSenderContactId int64`, arg 21.
        snippet_sender_contact_id: i64 = 21,
        /// Go `SnippetStringHash int64`, arg 25.
        snippet_string_hash: i64 = 25,
        /// Go `SnippetStringArgument1 int64`, arg 26.
        snippet_string_argument1: i64 = 26,
        /// Go `SnippetAttribution int64`, arg 27.
        snippet_attribution: i64 = 27,
        /// Go `SnippetAttributionStringHash int64`, arg 28.
        snippet_attribution_string_hash: i64 = 28,
        /// Go `DisappearingSettingTtl int64`, arg 29.
        disappearing_setting_ttl: i64 = 29,
        /// Go `DisappearingSettingUpdatedTs int64`, arg 30.
        disappearing_setting_updated_ts: i64 = 30,
        /// Go `DisappearingSettingUpdatedBy int64`, arg 31.
        disappearing_setting_updated_by: i64 = 31,
        /// Go `OngoingCallState int64`, arg 33.
        ongoing_call_state: i64 = 33,
        /// Go `CannotReplyReason string`, arg 34.
        cannot_reply_reason: String = 34,
        /// Go `CustomEmoji string`, arg 35.
        custom_emoji: String = 35,
        /// Go `CustomEmojiImageUrl string`, arg 36.
        custom_emoji_image_url: String = 36,
        /// Go `OutgoingBubbleColor int64`, arg 37.
        outgoing_bubble_color: i64 = 37,
        /// Go `ThemeFbid int64`, arg 38.
        theme_fbid: i64 = 38,
        /// Go `ParentThreadKey int64`, arg 39.
        parent_thread_key: i64 = 39,
        /// Go `NullstateDescriptionText1 string`, arg 40.
        nullstate_description_text1: String = 40,
        /// Go `NullstateDescriptionType1 int64`, arg 41.
        nullstate_description_type1: i64 = 41,
        /// Go `NullstateDescriptionText2 string`, arg 42.
        nullstate_description_text2: String = 42,
        /// Go `NullstateDescriptionType2 int64`, arg 43.
        nullstate_description_type2: i64 = 43,
        /// Go `NullstateDescriptionText3 string`, arg 44.
        nullstate_description_text3: String = 44,
        /// Go `NullstateDescriptionType3 int64`, arg 45.
        nullstate_description_type3: i64 = 45,
        /// Go `SnippetHasEmoji bool`, arg 46.
        snippet_has_emoji: bool = 46,
        /// Go `HasPersistentMenu bool`, arg 47.
        has_persistent_menu: bool = 47,
        /// Go `DisableComposerInput bool`, arg 48.
        disable_composer_input: bool = 48,
        /// Go `CannotUnsendReason int64`, arg 49.
        cannot_unsend_reason: i64 = 49,
        /// Go `ViewedPluginKey int64`, arg 50.
        viewed_plugin_key: i64 = 50,
        /// Go `ViewedPluginContext int64`, arg 51.
        viewed_plugin_context: i64 = 51,
        /// Go `ClientThreadKey int64`, arg 52.
        client_thread_key: i64 = 52,
        /// Go `Capabilities int64`, arg 53.
        capabilities: i64 = 53,
        /// Go `ShouldRoundThreadPicture int64`, arg 54.
        should_round_thread_picture: i64 = 54,
        /// Go `ProactiveWarningDismissTime int64`, arg 55.
        proactive_warning_dismiss_time: i64 = 55,
        /// Go `IsCustomThreadPicture bool`, arg 56.
        is_custom_thread_picture: bool = 56,
        /// Go `OtidOfFirstMessage int64`, arg 57.
        otid_of_first_message: i64 = 57,
        /// Go `NormalizedSearchTerms string`, arg 58.
        normalized_search_terms: String = 58,
        /// Go `AdditionalThreadContext string`, arg 59.
        additional_thread_context: String = 59,
        /// Go `DisappearingThreadKey int64`, arg 60.
        disappearing_thread_key: i64 = 60,
        /// Go `IsDisappearingMode bool`, arg 61.
        is_disappearing_mode: bool = 61,
        /// Go `DisappearingModeInitiator int64`, arg 62.
        disappearing_mode_initiator: i64 = 62,
        /// Go `UnreadDisappearingMessageCount int64`, arg 63.
        unread_disappearing_message_count: i64 = 63,
        /// Go `LastMessageCtaId int64`, arg 65.
        last_message_cta_id: i64 = 65,
        /// Go `LastMessageCtaType string`, arg 66.
        last_message_cta_type: String = 66,
        /// Go `LastMessageCtaTimestampMs int64`, arg 67.
        last_message_cta_timestamp_ms: i64 = 67,
        /// Go `ConsistentThreadFbid int64`, arg 68.
        consistent_thread_fbid: i64 = 68,
        /// Go `ThreadDescription string`, arg 70.
        thread_description: String = 70,
        /// Go `UnsendLimitMs int64`, arg 71.
        unsend_limit_ms: i64 = 71,
        /// Go `Capabilities2 int64`, arg 79.
        capabilities2: i64 = 79,
        /// Go `Capabilities3 int64`, arg 80.
        capabilities3: i64 = 80,
        /// Go `SyncGroup int64`, arg 83.
        sync_group: i64 = 83,
        /// Go `ThreadInvitesEnabled int64`, arg 84.
        thread_invites_enabled: i64 = 84,
        /// Go `ThreadInviteLink string`, arg 85.
        thread_invite_link: String = 85,
        /// Go `IsAllUnreadMessageMissedCallXma bool`, arg 86.
        is_all_unread_message_missed_call_xma: bool = 86,
        /// Go `NumUnreadSubthreads int64`, arg 87.
        num_unread_subthreads: i64 = 87,
        /// Go `SubthreadCount int64`, arg 88.
        subthread_count: i64 = 88,
        /// Go `LastNonMissedCallXmaMessageTimestampMs int64`, arg 89.
        last_non_missed_call_xma_message_timestamp_ms: i64 = 89,
        /// Go `ThreadInvitesEnabledV2 int64`, arg 91.
        thread_invites_enabled_v2: i64 = 91,
        /// Go `JoinRequestApprovalSetting int64`, arg 94.
        join_request_approval_setting: i64 = 94,
        /// Go `HasPendingInvitation int64`, arg 95.
        has_pending_invitation: i64 = 95,
        /// Go `EventStartTimestampMs int64`, arg 96.
        event_start_timestamp_ms: i64 = 96,
        /// Go `EventEndTimestampMs int64`, arg 97.
        event_end_timestamp_ms: i64 = 97,
        /// Go `TakedownState int64`, arg 98.
        takedown_state: i64 = 98,
        /// Go `SecondaryParentThreadKey int64`, arg 99.
        secondary_parent_thread_key: i64 = 99,
        /// Go `IgFolder int64`, arg 100.
        ig_folder: i64 = 100,
        /// Go `InviterId int64`, arg 101.
        inviter_id: i64 = 101,
        /// Go `ThreadTags int64`, arg 102.
        thread_tags: i64 = 102,
        /// Go `IsReadReceiptsDisabled bool`, arg 103.
        is_read_receipts_disabled: bool = 103,
        /// Go `ReadReceiptsDisabledV2 int64`, arg 104.
        read_receipts_disabled_v2: i64 = 104,
        /// Go `ThreadStatus int64`, arg 105.
        thread_status: i64 = 105,
        /// Go `ThreadSubtype int64`, arg 106.
        thread_subtype: i64 = 106,
        /// Go `PauseThreadTimestamp int64`, arg 107.
        pause_thread_timestamp: i64 = 107,
        /// Go `Metadata any`, arg 108.
        metadata: Option<LsValue> = 108,
        /// Go `Capabilities4 int64`, arg 109.
        capabilities4: i64 = 109,
        /// Go `SyncSource any`, arg 110.
        sync_source: Option<LsValue> = 110,
        /// Go `Capabilities5 int64`, arg 111.
        capabilities5: i64 = 111,
        /// Go `OngoingCallTimestampMS int64`, arg 113.
        ongoing_call_timestamp_ms: i64 = 113,
    }
    /// Go: `LSSetThreadCannotUnsendReason` (table/threads.go:627).
    LsSetThreadCannotUnsendReason {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `CannotUnsendReason int64`, arg 1.
        cannot_unsend_reason: i64 = 1,
    }
    /// Go: `LSClearLocalThreadPictureUrl` (table/threads.go:634).
    LsClearLocalThreadPictureUrl {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateInviterId` (table/threads.go:640).
    LsUpdateInviterId {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `InviterId int64`, arg 1.
        inviter_id: i64 = 1,
    }
    /// Go: `LSAddToMemberCount` (table/threads.go:647).
    LsAddToMemberCount {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `IncrementCount int64`, arg 1.
        increment_count: i64 = 1,
    }
    /// Go: `LSMoveThreadToArchivedFolder` (table/threads.go:654).
    LsMoveThreadToArchivedFolder {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSMoveThreadToE2EECutoverFolder` (table/threads.go:660).
    LsMoveThreadToE2eeCutoverFolder {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSRemoveParticipantFromThread` (table/threads.go:670).
    LsRemoveParticipantFromThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ParticipantId int64`, arg 1.
        participant_id: i64 = 1,
    }
    /// Go: `LSDeleteRtcRoomOnThread` (table/threads.go:681).
    LsDeleteRtcRoomOnThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateThreadTheme` (table/threads.go:687).
    LsUpdateThreadTheme {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Unknown1 int64`, arg 1.
        unknown1: i64 = 1,
        /// Go `Unknown2 int64`, arg 2.
        unknown2: i64 = 2,
    }
    /// Go: `LSUpdateThreadApprovalMode` (table/threads.go:695).
    LsUpdateThreadApprovalMode {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Value bool`, arg 1.
        value: bool = 1,
    }
    /// Go: `LSRemoveAllRequestsFromAdminApprovalQueue` (table/threads.go:702).
    LsRemoveAllRequestsFromAdminApprovalQueue {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSDeleteThread` (table/threads.go:708).
    LsDeleteThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `UnknownBool1 bool`, arg 1.
        unknown_bool1: bool = 1,
    }
    /// Go: `LSDeletePartialThread` (table/threads.go:719).
    LsDeletePartialThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateThreadMuteSetting` (table/threads.go:729).
    LsUpdateThreadMuteSetting {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MuteExpireTimeMS int64`, arg 1.
        mute_expire_time_ms: i64 = 1,
    }
    /// Go: `LSVerifyHybridThreadExists` (table/threads.go:740).
    LsVerifyHybridThreadExists {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ThreadJID int64`, arg 1.
        thread_jid: i64 = 1,
        /// Go `ThreadType ThreadType`, arg 2.
        thread_type: ThreadType = 2,
        /// Go `IsGroupThread bool`, arg 5.
        is_group_thread: bool = 5,
        /// Go `LastActivityTimestampMS int64`, arg 6.
        last_activity_timestamp_ms: i64 = 6,
        /// Go `LastReadWatermarkTimestampMS int64`, arg 7.
        last_read_watermark_timestamp_ms: i64 = 7,
    }
    /// Go: `LSCreateOpenToE2EEThreadLink` (table/threads.go:754).
    LsCreateOpenToE2eeThreadLink {
        /// Go `OpenThreadID int64`, arg 0.
        open_thread_id: i64 = 0,
        /// Go `ArmadilloThreadID int64`, arg 1.
        armadillo_thread_id: i64 = 1,
        /// Go `ShowOpenMessageHistory bool`, arg 2.
        show_open_message_history: bool = 2,
        /// Go `TimestampMS int64`, arg 3.
        timestamp_ms: i64 = 3,
    }
    /// Go: `LSUpdateThreadAuthorityAndMappingWithOTIDFromJID` (table/threads.go:763).
    LsUpdateThreadAuthorityAndMappingWithOtidFromJid {
        /// Go `ThreadJID int64`, arg 0.
        thread_jid: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
    }
    /// Go: `LSHybridThreadDelete` (table/threads.go:770).
    LsHybridThreadDelete {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSResetGroupInvites` (table/threads.go:776).
    LsResetGroupInvites {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `InviteeID int64`, arg 1.
        invitee_id: i64 = 1,
    }
    /// Go: `LSDeleteMessageRequest` (table/threads.go:783).
    LsDeleteMessageRequest {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSFillDeanonCacheForE2EEThread` (table/threads.go:793).
    LsFillDeanonCacheForE2eeThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSDisableSyncForSyncGroup` (table/threads.go:800).
    LsDisableSyncForSyncGroup {
        /// Go `SyncGroup int64`, arg 0.
        sync_group: i64 = 0,
    }
    /// Go: `LSUpdateSelectiveSyncStateV2` (table/threads.go:806).
    LsUpdateSelectiveSyncStateV2 {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ThreadQueueSequenceID int64`, arg 1.
        thread_queue_sequence_id: i64 = 1,
        /// Go `LastSelectiveSyncTimestampMs int64`, arg 2.
        last_selective_sync_timestamp_ms: i64 = 2,
    }
    /// Go: `LSUpdateSelectiveSyncState` (table/threads.go:818).
    LsUpdateSelectiveSyncState {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `LastSelectiveSyncTimestampMs int64`, arg 1.
        last_selective_sync_timestamp_ms: i64 = 1,
    }
    /// Go: `LSUpdateCommunityThreadStaleState` (table/threads.go:829).
    LsUpdateCommunityThreadStaleState {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `IsStale bool`, arg 1.
        is_stale: bool = 1,
    }
    /// Go: `LSVerifyAndUpsertThreadQueueSequenceID` (table/threads.go:840).
    LsVerifyAndUpsertThreadQueueSequenceId {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ThreadQueueSequenceID int64`, arg 1.
        thread_queue_sequence_id: i64 = 1,
        /// Go `DeltaType int64`, arg 2.
        delta_type: i64 = 2,
    }
    /// Go: `LSMarkJoinedCommunityThreadsStale` (table/threads.go:852).
    LsMarkJoinedCommunityThreadsStale {
        /// Go `IssueThreadPointQuery bool`, arg 0.
        issue_thread_point_query: bool = 0,
    }
}
