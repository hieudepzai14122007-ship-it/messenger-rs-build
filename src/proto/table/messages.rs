// Ported from mautrix-meta's messagix (pkg/messagix/table/messages.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSClearPinnedMessages` (table/messages.go:6).
    LsClearPinnedMessages {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpsertMessage` (table/messages.go:12).
    LsUpsertMessage {
        /// Go `Text string`, arg 0.
        text: String = 0,
        /// Go `SubscriptErrorMessage string`, arg 1.
        subscript_error_message: String = 1,
        /// Go `AuthorityLevel int64`, arg 2.
        authority_level: i64 = 2,
        /// Go `ThreadKey int64`, arg 3.
        thread_key: i64 = 3,
        /// Go `TimestampMs int64`, arg 5.
        timestamp_ms: i64 = 5,
        /// Go `PrimarySortKey int64`, arg 6.
        primary_sort_key: i64 = 6,
        /// Go `SecondarySortKey int64`, arg 7.
        secondary_sort_key: i64 = 7,
        /// Go `MessageId string`, arg 8.
        message_id: String = 8,
        /// Go `OfflineThreadingId string`, arg 9.
        offline_threading_id: String = 9,
        /// Go `SenderId int64`, arg 10.
        sender_id: i64 = 10,
        /// Go `StickerId int64`, arg 11.
        sticker_id: i64 = 11,
        /// Go `IsAdminMessage bool`, arg 12.
        is_admin_message: bool = 12,
        /// Go `MessageRenderingType int64`, arg 13.
        message_rendering_type: i64 = 13,
        /// Go `SendStatus int64`, arg 15.
        send_status: i64 = 15,
        /// Go `SendStatusV2 int64`, arg 16.
        send_status_v2: i64 = 16,
        /// Go `IsUnsent bool`, arg 17.
        is_unsent: bool = 17,
        /// Go `UnsentTimestampMs int64`, arg 18.
        unsent_timestamp_ms: i64 = 18,
        /// Go `MentionOffsets string`, arg 19.
        mention_offsets: String = 19,
        /// Go `MentionLengths string`, arg 20.
        mention_lengths: String = 20,
        /// Go `MentionIds string`, arg 21.
        mention_ids: String = 21,
        /// Go `MentionTypes string`, arg 22.
        mention_types: String = 22,
        /// Go `ReplySourceId string`, arg 23.
        reply_source_id: String = 23,
        /// Go `ReplySourceType int64`, arg 24.
        reply_source_type: i64 = 24,
        /// Go `ReplySourceTypeV2 ReplySourceTypeV2`, arg 25.
        reply_source_type_v2: ReplySourceTypeV2 = 25,
        /// Go `ReplyStatus int64`, arg 26.
        reply_status: i64 = 26,
        /// Go `ReplySnippet string`, arg 27.
        reply_snippet: String = 27,
        /// Go `ReplyMessageText string`, arg 28.
        reply_message_text: String = 28,
        /// Go `ReplyToUserId int64`, arg 29.
        reply_to_user_id: i64 = 29,
        /// Go `ReplyMediaExpirationTimestampMs int64`, arg 30.
        reply_media_expiration_timestamp_ms: i64 = 30,
        /// Go `ReplyMediaUrl string`, arg 31.
        reply_media_url: String = 31,
        /// Go `ReplyMediaUnknownTimestampS int64`, arg 32.
        reply_media_unknown_timestamp_s: i64 = 32,
        /// Go `ReplyMediaPreviewWidth int64`, arg 33.
        reply_media_preview_width: i64 = 33,
        /// Go `ReplyMediaPreviewHeight int64`, arg 34.
        reply_media_preview_height: i64 = 34,
        /// Go `ReplyMediaUrlMimeType string`, arg 35.
        reply_media_url_mime_type: String = 35,
        /// Go `ReplyMediaUrlFallback string`, arg 36.
        reply_media_url_fallback: String = 36,
        /// Go `ReplyCtaId int64`, arg 37.
        reply_cta_id: i64 = 37,
        /// Go `ReplyCtaTitle string`, arg 38.
        reply_cta_title: String = 38,
        /// Go `ReplyAttachmentType AttachmentType`, arg 39.
        reply_attachment_type: AttachmentType = 39,
        /// Go `ReplyAttachmentId int64`, arg 40.
        reply_attachment_id: i64 = 40,
        /// Go `ReplyAttachmentExtra string`, arg 41.
        reply_attachment_extra: String = 41,
        /// Go `ReplyType int64`, arg 42.
        reply_type: i64 = 42,
        /// Go `IsForwarded bool`, arg 43.
        is_forwarded: bool = 43,
        /// Go `ForwardScore int64`, arg 44.
        forward_score: i64 = 44,
        /// Go `HasQuickReplies bool`, arg 45.
        has_quick_replies: bool = 45,
        /// Go `AdminMsgCtaId int64`, arg 46.
        admin_msg_cta_id: i64 = 46,
        /// Go `AdminMsgCtaTitle string`, arg 47.
        admin_msg_cta_title: String = 47,
        /// Go `AdminMsgCtaType string`, arg 48.
        admin_msg_cta_type: String = 48,
        /// Go `CannotUnsendReason MessageUnsendabilityStatus`, arg 49.
        cannot_unsend_reason: MessageUnsendabilityStatus = 49,
        /// Go `TextHasLinks bool`, arg 50.
        text_has_links: bool = 50,
        /// Go `ViewFlags int64`, arg 51.
        view_flags: i64 = 51,
        /// Go `DisplayedContentTypes DisplayedContentTypes`, arg 52.
        displayed_content_types: DisplayedContentTypes = 52,
        /// Go `ViewedPluginKey int64`, arg 53.
        viewed_plugin_key: i64 = 53,
        /// Go `ViewedPluginContext int64`, arg 54.
        viewed_plugin_context: i64 = 54,
        /// Go `QuickReplyType int64`, arg 55.
        quick_reply_type: i64 = 55,
        /// Go `HotEmojiSize int64`, arg 56.
        hot_emoji_size: i64 = 56,
        /// Go `PlatformXmdEncoded any`, arg 57.
        platform_xmd_encoded: Option<LsValue> = 57,
        /// Go `SendAttributionXmd any`, arg 58.
        send_attribution_xmd: Option<LsValue> = 58,
        /// Go `ReplySourceTimestampMs int64`, arg 59.
        reply_source_timestamp_ms: i64 = 59,
        /// Go `EphemeralDurationInSec int64`, arg 60.
        ephemeral_duration_in_sec: i64 = 60,
        /// Go `MsUntilExpirationTs int64`, arg 61.
        ms_until_expiration_ts: i64 = 61,
        /// Go `EphemeralExpirationTs int64`, arg 62.
        ephemeral_expiration_ts: i64 = 62,
        /// Go `TakedownState any`, arg 63. bool?
        takedown_state: Option<LsValue> = 63,
        /// Go `IsCollapsed bool`, arg 64.
        is_collapsed: bool = 64,
        /// Go `SubthreadKey int64`, arg 65.
        subthread_key: i64 = 65,
        /// Go `BotResponseID int64`, arg 66.
        bot_response_id: i64 = 66,
        /// Go `MetadataDataclass any`, arg 67. int?
        metadata_dataclass: Option<LsValue> = 67,
        /// Go `EditCount int64`, arg 68.
        edit_count: i64 = 68,
        /// Go `IsPaidPartnership any`, arg 69.
        is_paid_partnership: Option<LsValue> = 69,
        /// Go `MessageHiddenState any`, arg 70.
        message_hidden_state: Option<LsValue> = 70,
        /// Go `AdminSignatureName any`, arg 71.
        admin_signature_name: Option<LsValue> = 71,
        /// Go `AdminSignatureProfileURL string`, arg 72.
        admin_signature_profile_url: String = 72,
        /// Go `AdminSignatureCreatorType any`, arg 73.
        admin_signature_creator_type: Option<LsValue> = 73,
        /// Go `ReplyMessageHiddenState any`, arg 74.
        reply_message_hidden_state: Option<LsValue> = 74,
        /// Go `TranslatedText string`, arg 75.
        translated_text: String = 75,
        /// Go `TextDialect any`, arg 76.
        text_dialect: Option<LsValue> = 76,
        /// Go `TranslatedTextDialect any`, arg 77.
        translated_text_dialect: Option<LsValue> = 77,
        /// Go `ScheduledTimestamp int64`, arg 78.
        scheduled_timestamp: i64 = 78,
        /// Go `IsVideoQuickSend bool`, arg 79.
        is_video_quick_send: bool = 79,
        /// Go `SubthreadParentMessageID string`, arg 80.
        subthread_parent_message_id: String = 80,
        /// Go `IsExclusiveToSubthread bool`, arg 81.
        is_exclusive_to_subthread: bool = 81,
    }
    /// Go: `LSDeleteMessage` (table/messages.go:179).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsDeleteMessage {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
    }
    /// Go: `LSHandleRepliesOnRemove` (table/messages.go:188).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsHandleRepliesOnRemove {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
    }
    /// Go: `LSRefreshLastActivityTimestamp` (table/messages.go:193).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsRefreshLastActivityTimestamp {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSSetPinnedMessage` (table/messages.go:197).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsSetPinnedMessage {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `PinnedTimestampMs int64`, arg 2.
        pinned_timestamp_ms: i64 = 2,
        /// Go `AuthorityLevel int64`, arg 3.
        authority_level: i64 = 3,
    }
    /// Go: `LSSetForwardScore` (table/messages.go:204).
    LsSetForwardScore {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `TimestampMs int64`, arg 2.
        timestamp_ms: i64 = 2,
        /// Go `ForwardScore int64`, arg 3.
        forward_score: i64 = 3,
    }
    /// Go: `LSSetMessageDisplayedContentTypes` (table/messages.go:213).
    LsSetMessageDisplayedContentTypes {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `TimestampMs int64`, arg 2.
        timestamp_ms: i64 = 2,
        /// Go `Text string`, arg 3.
        text: String = 3,
        /// Go `Calc1 bool`, arg 4.
        calc1: bool = 4,
        /// Go `Calc2 bool`, arg 5.
        calc2: bool = 5,
    }
    /// Go: `LSInsertNewMessageRange` (table/messages.go:224).
    LsInsertNewMessageRange {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MinTimestampMsTemplate int64`, arg 1.
        min_timestamp_ms_template: i64 = 1,
        /// Go `MaxTimestampMsTemplate int64`, arg 2.
        max_timestamp_ms_template: i64 = 2,
        /// Go `MinMessageId string`, arg 3.
        min_message_id: String = 3,
        /// Go `MaxMessageId string`, arg 4.
        max_message_id: String = 4,
        /// Go `MinTimestampMs int64`, arg 5.
        min_timestamp_ms: i64 = 5,
        /// Go `MaxTimestampMs int64`, arg 6.
        max_timestamp_ms: i64 = 6,
        /// Go `HasMoreBefore bool`, arg 7.
        has_more_before: bool = 7,
        /// Go `HasMoreAfter bool`, arg 8.
        has_more_after: bool = 8,
        /// Go `Unknown interface{}`, arg 9.
        unknown: Option<LsValue> = 9,
    }
    /// Go: `LSUpdateExistingMessageRange` (table/messages.go:239).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsUpdateExistingMessageRange {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `TimestampMS int64`, arg 1.
        timestamp_ms: i64 = 1,
        /// Go `UnknownBool2 bool`, arg 2.
        unknown_bool2: bool = 2,
        /// Go `UnknownBool3 bool`, arg 3.
        unknown_bool3: bool = 3,
    }
    /// Go: `LSDeleteExistingMessageRanges` (table/messages.go:253).
    LsDeleteExistingMessageRanges {
        /// Go `ConsistentThreadFbid int64`, arg 0.
        consistent_thread_fbid: i64 = 0,
    }
    /// Go: `LSCheckAuthoritativeMessageExists` (table/messages.go:259).
    LsCheckAuthoritativeMessageExists {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `OfflineThreadingId string`, arg 1.
        offline_threading_id: String = 1,
    }
    /// Go: `LSUpdateParticipantLastMessageSendTimestamp` (table/messages.go:266).
    LsUpdateParticipantLastMessageSendTimestamp {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `SenderId int64`, arg 1.
        sender_id: i64 = 1,
        /// Go `Timestamp int64`, arg 2.
        timestamp: i64 = 2,
    }
    /// Go: `LSInsertMessage` (table/messages.go:274).
    LsInsertMessage {
        /// Go `Text string`, arg 0.
        text: String = 0,
        /// Go `SubscriptErrorMessage string`, arg 1.
        subscript_error_message: String = 1,
        /// Go `AuthorityLevel int64`, arg 2.
        authority_level: i64 = 2,
        /// Go `ThreadKey int64`, arg 3.
        thread_key: i64 = 3,
        /// Go `TimestampMs int64`, arg 5.
        timestamp_ms: i64 = 5,
        /// Go `PrimarySortKey int64`, arg 6.
        primary_sort_key: i64 = 6,
        /// Go `SecondarySortKey int64`, arg 7.
        secondary_sort_key: i64 = 7,
        /// Go `MessageId string`, arg 8.
        message_id: String = 8,
        /// Go `OfflineThreadingId string`, arg 9.
        offline_threading_id: String = 9,
        /// Go `SenderId int64`, arg 10.
        sender_id: i64 = 10,
        /// Go `StickerId int64`, arg 11.
        sticker_id: i64 = 11,
        /// Go `IsAdminMessage bool`, arg 12.
        is_admin_message: bool = 12,
        /// Go `MessageRenderingType int64`, arg 13.
        message_rendering_type: i64 = 13,
        /// Go `SendStatus int64`, arg 15.
        send_status: i64 = 15,
        /// Go `SendStatusV2 int64`, arg 16.
        send_status_v2: i64 = 16,
        /// Go `IsUnsent bool`, arg 17.
        is_unsent: bool = 17,
        /// Go `UnsentTimestampMs int64`, arg 18.
        unsent_timestamp_ms: i64 = 18,
        /// Go `MentionOffsets string`, arg 19.
        mention_offsets: String = 19,
        /// Go `MentionLengths string`, arg 20.
        mention_lengths: String = 20,
        /// Go `MentionIds string`, arg 21.
        mention_ids: String = 21,
        /// Go `MentionTypes string`, arg 22.
        mention_types: String = 22,
        /// Go `ReplySourceId string`, arg 23.
        reply_source_id: String = 23,
        /// Go `ReplySourceType int64`, arg 24.
        reply_source_type: i64 = 24,
        /// Go `ReplySourceTypeV2 ReplySourceTypeV2`, arg 25.
        reply_source_type_v2: ReplySourceTypeV2 = 25,
        /// Go `ReplyStatus int64`, arg 26.
        reply_status: i64 = 26,
        /// Go `ReplySnippet string`, arg 27.
        reply_snippet: String = 27,
        /// Go `ReplyMessageText string`, arg 28.
        reply_message_text: String = 28,
        /// Go `ReplyToUserId int64`, arg 29.
        reply_to_user_id: i64 = 29,
        /// Go `ReplyMediaExpirationTimestampMs int64`, arg 30.
        reply_media_expiration_timestamp_ms: i64 = 30,
        /// Go `ReplyMediaUrl string`, arg 31.
        reply_media_url: String = 31,
        /// Go `ReplyMediaUnknownTimestampS int64`, arg 32.
        reply_media_unknown_timestamp_s: i64 = 32,
        /// Go `ReplyMediaPreviewWidth int64`, arg 33.
        reply_media_preview_width: i64 = 33,
        /// Go `ReplyMediaPreviewHeight int64`, arg 34.
        reply_media_preview_height: i64 = 34,
        /// Go `ReplyMediaUrlMimeType string`, arg 35.
        reply_media_url_mime_type: String = 35,
        /// Go `ReplyMediaUrlFallback string`, arg 36.
        reply_media_url_fallback: String = 36,
        /// Go `ReplyCtaId int64`, arg 37.
        reply_cta_id: i64 = 37,
        /// Go `ReplyCtaTitle string`, arg 38.
        reply_cta_title: String = 38,
        /// Go `ReplyAttachmentType AttachmentType`, arg 39.
        reply_attachment_type: AttachmentType = 39,
        /// Go `ReplyAttachmentId int64`, arg 40.
        reply_attachment_id: i64 = 40,
        /// Go `ReplyAttachmentExtra string`, arg 41.
        reply_attachment_extra: String = 41,
        /// Go `ReplyType any`, arg 42.
        reply_type: Option<LsValue> = 42,
        /// Go `IsForwarded bool`, arg 43.
        is_forwarded: bool = 43,
        /// Go `ForwardScore int64`, arg 44.
        forward_score: i64 = 44,
        /// Go `HasQuickReplies bool`, arg 45.
        has_quick_replies: bool = 45,
        /// Go `AdminMsgCtaId int64`, arg 46.
        admin_msg_cta_id: i64 = 46,
        /// Go `AdminMsgCtaTitle string`, arg 47.
        admin_msg_cta_title: String = 47,
        /// Go `AdminMsgCtaType string`, arg 48.
        admin_msg_cta_type: String = 48,
        /// Go `CannotUnsendReason MessageUnsendabilityStatus`, arg 49.
        cannot_unsend_reason: MessageUnsendabilityStatus = 49,
        /// Go `TextHasLinks bool`, arg 50.
        text_has_links: bool = 50,
        /// Go `ViewFlags int64`, arg 51.
        view_flags: i64 = 51,
        /// Go `DisplayedContentTypes DisplayedContentTypes`, arg 52.
        displayed_content_types: DisplayedContentTypes = 52,
        /// Go `ViewedPluginKey int64`, arg 53.
        viewed_plugin_key: i64 = 53,
        /// Go `ViewedPluginContext int64`, arg 54.
        viewed_plugin_context: i64 = 54,
        /// Go `QuickReplyType int64`, arg 55.
        quick_reply_type: i64 = 55,
        /// Go `HotEmojiSize int64`, arg 56.
        hot_emoji_size: i64 = 56,
        /// Go `PlatformXmdEncoded any`, arg 57.
        platform_xmd_encoded: Option<LsValue> = 57,
        /// Go `SendAttributionXmd any`, arg 58.
        send_attribution_xmd: Option<LsValue> = 58,
        /// Go `ReplySourceTimestampMs int64`, arg 59.
        reply_source_timestamp_ms: i64 = 59,
        /// Go `EphemeralDurationInSec int64`, arg 60.
        ephemeral_duration_in_sec: i64 = 60,
        /// Go `MsUntilExpirationTs int64`, arg 61.
        ms_until_expiration_ts: i64 = 61,
        /// Go `EphemeralExpirationTs int64`, arg 62.
        ephemeral_expiration_ts: i64 = 62,
        /// Go `TakedownState any`, arg 63.
        takedown_state: Option<LsValue> = 63,
        /// Go `IsCollapsed bool`, arg 64.
        is_collapsed: bool = 64,
        /// Go `SubthreadKey int64`, arg 65.
        subthread_key: i64 = 65,
        /// Go `BotResponseID int64`, arg 66.
        bot_response_id: i64 = 66,
        /// Go `MetadataDataclass any`, arg 67.
        metadata_dataclass: Option<LsValue> = 67,
        /// Go `EditCount int64`, arg 68.
        edit_count: i64 = 68,
        /// Go `IsPaidPartnership any`, arg 69.
        is_paid_partnership: Option<LsValue> = 69,
        /// Go `AdminSignatureName any`, arg 70.
        admin_signature_name: Option<LsValue> = 70,
        /// Go `AdminSignatureProfileURL string`, arg 71.
        admin_signature_profile_url: String = 71,
        /// Go `AdminSignatureCreatorType any`, arg 72.
        admin_signature_creator_type: Option<LsValue> = 72,
        /// Go `ReplyMessageHiddenState any`, arg 73.
        reply_message_hidden_state: Option<LsValue> = 73,
        /// Go `TranslatedText string`, arg 74.
        translated_text: String = 74,
        /// Go `TextDialect any`, arg 75.
        text_dialect: Option<LsValue> = 75,
        /// Go `TranslatedTextDialect any`, arg 76.
        translated_text_dialect: Option<LsValue> = 76,
        /// Go `ScheduledTimestamp int64`, arg 77.
        scheduled_timestamp: i64 = 77,
        /// Go `IsVideoQuickSend bool`, arg 78.
        is_video_quick_send: bool = 78,
        /// Go `SubthreadParentMessageID string`, arg 79.
        subthread_parent_message_id: String = 79,
        /// Go `IsExclusiveToSubthread bool`, arg 80.
        is_exclusive_to_subthread: bool = 80,
    }
    /// Go: `LSUpsertReaction` (table/messages.go:362).
    LsUpsertReaction {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `TimestampMs int64`, arg 1.
        timestamp_ms: i64 = 1,
        /// Go `MessageId string`, arg 2.
        message_id: String = 2,
        /// Go `ActorId int64`, arg 3.
        actor_id: i64 = 3,
        /// Go `Reaction string`, arg 4. unicode str
        reaction: String = 4,
        /// Go `AuthorityLevel int64`, arg 5.
        authority_level: i64 = 5,
    }
    /// Go: `LSUpdateOrInsertReactionV2` (table/messages.go:377).
    LsUpdateOrInsertReactionV2 {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageID string`, arg 1.
        message_id: String = 1,
        /// Go `ReactionFBID int64`, arg 2.
        reaction_fbid: i64 = 2,
        /// Go `ReactionLiteral string`, arg 3.
        reaction_literal: String = 3,
        /// Go `Count int64`, arg 4.
        count: i64 = 4,
        /// Go `AuthorityLevel int64`, arg 5.
        authority_level: i64 = 5,
        /// Go `ViewerIsReactor bool`, arg 6.
        viewer_is_reactor: bool = 6,
        /// Go `ViewerReactionTimestampMS int64`, arg 7.
        viewer_reaction_timestamp_ms: i64 = 7,
        /// Go `LastUpdatedTimestampMS int64`, arg 8.
        last_updated_timestamp_ms: i64 = 8,
    }
    /// Go: `LSDeleteReactionV2` (table/messages.go:395).
    LsDeleteReactionV2 {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageID string`, arg 1.
        message_id: String = 1,
        /// Go `ReactionFBID int64`, arg 2.
        reaction_fbid: i64 = 2,
        /// Go `LastUpdatedTimestampMS int64`, arg 3.
        last_updated_timestamp_ms: i64 = 3,
    }
    /// Go: `LSDeleteThenInsertReactionsV2Detail` (table/messages.go:408).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsDeleteThenInsertReactionsV2Detail {
        /// Go `ThreadID int64`, arg 0.
        thread_id: i64 = 0,
        /// Go `MessageID string`, arg 1.
        message_id: String = 1,
        /// Go `ReactorID int64`, arg 2.
        reactor_id: i64 = 2,
        /// Go `ReactionFBID int64`, arg 3.
        reaction_fbid: i64 = 3,
        /// Go `FullName string`, arg 4.
        full_name: String = 4,
        /// Go `ProfilePictureURL string`, arg 5.
        profile_picture_url: String = 5,
        /// Go `ProfilePictureFallbackURL string`, arg 6.
        profile_picture_fallback_url: String = 6,
        /// Go `ProfilePictureURLExpirationTimestampMS int64`, arg 7.
        profile_picture_url_expiration_timestamp_ms: i64 = 7,
        /// Go `TimestampMS int64`, arg 8.
        timestamp_ms: i64 = 8,
        /// Go `SecondaryName string`, arg 9.
        secondary_name: String = 9,
    }
    /// Go: `LSDeleteReaction` (table/messages.go:425).
    LsDeleteReaction {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `ActorId int64`, arg 2.
        actor_id: i64 = 2,
    }
    /// Go: `LSHandleRepliesOnUnsend` (table/messages.go:437).
    LsHandleRepliesOnUnsend {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
    }
    /// Go: `LSHandleRepliesOnMessageEdit` (table/messages.go:444).
    LsHandleRepliesOnMessageEdit {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
    }
    /// Go: `LSUpdateForRollCallMessageDeleted` (table/messages.go:451).
    LsUpdateForRollCallMessageDeleted {
        /// Go `MessageId string`, arg 0.
        message_id: String = 0,
        /// Go `ContributorId int64`, arg 1.
        contributor_id: i64 = 1,
    }
    /// Go: `LSUpdateUnsentMessageCollapsedStatus` (table/messages.go:458).
    LsUpdateUnsentMessageCollapsedStatus {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `TimestampMs int64`, arg 2.
        timestamp_ms: i64 = 2,
    }
    /// Go: `LSUpdateOrInsertEditMessageHistory` (table/messages.go:466).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsUpdateOrInsertEditMessageHistory {
        /// Go `OriginalMessageID string`, arg 0.
        original_message_id: String = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `ServerAdjustedEditTimestampMS int64`, arg 2.
        server_adjusted_edit_timestamp_ms: i64 = 2,
        /// Go `MessageContent string`, arg 3.
        message_content: String = 3,
        /// Go `SendStatus int64`, arg 4.
        send_status: i64 = 4,
    }
    /// Go: `LSDeleteThenInsertMessage` (table/messages.go:474).
    LsDeleteThenInsertMessage {
        /// Go `Text string`, arg 0.
        text: String = 0,
        /// Go `SubscriptErrorMessage string`, arg 1.
        subscript_error_message: String = 1,
        /// Go `AuthorityLevel int64`, arg 2.
        authority_level: i64 = 2,
        /// Go `ThreadKey int64`, arg 3.
        thread_key: i64 = 3,
        /// Go `TimestampMs int64`, arg 5.
        timestamp_ms: i64 = 5,
        /// Go `PrimarySortKey int64`, arg 6.
        primary_sort_key: i64 = 6,
        /// Go `SecondarySortKey int64`, arg 7.
        secondary_sort_key: i64 = 7,
        /// Go `MessageId string`, arg 8.
        message_id: String = 8,
        /// Go `OfflineThreadingId string`, arg 9.
        offline_threading_id: String = 9,
        /// Go `SenderId int64`, arg 10.
        sender_id: i64 = 10,
        /// Go `StickerId int64`, arg 11.
        sticker_id: i64 = 11,
        /// Go `IsAdminMessage bool`, arg 12.
        is_admin_message: bool = 12,
        /// Go `MessageRenderingType int64`, arg 13.
        message_rendering_type: i64 = 13,
        /// Go `SendStatus int64`, arg 15.
        send_status: i64 = 15,
        /// Go `SendStatusV2 int64`, arg 16.
        send_status_v2: i64 = 16,
        /// Go `IsUnsent bool`, arg 17.
        is_unsent: bool = 17,
        /// Go `UnsentTimestampMs int64`, arg 18.
        unsent_timestamp_ms: i64 = 18,
        /// Go `MentionOffsets string`, arg 19.
        mention_offsets: String = 19,
        /// Go `MentionLengths string`, arg 20.
        mention_lengths: String = 20,
        /// Go `MentionIds string`, arg 21.
        mention_ids: String = 21,
        /// Go `MentionTypes string`, arg 22.
        mention_types: String = 22,
        /// Go `ReplySourceId string`, arg 23.
        reply_source_id: String = 23,
        /// Go `ReplySourceType int64`, arg 24.
        reply_source_type: i64 = 24,
        /// Go `ReplySourceTypeV2 ReplySourceTypeV2`, arg 25.
        reply_source_type_v2: ReplySourceTypeV2 = 25,
        /// Go `ReplyStatus int64`, arg 26.
        reply_status: i64 = 26,
        /// Go `ReplySnippet string`, arg 27.
        reply_snippet: String = 27,
        /// Go `ReplyMessageText string`, arg 28.
        reply_message_text: String = 28,
        /// Go `ReplyToUserId int64`, arg 29.
        reply_to_user_id: i64 = 29,
        /// Go `ReplyMediaExpirationTimestampMs int64`, arg 30.
        reply_media_expiration_timestamp_ms: i64 = 30,
        /// Go `ReplyMediaUrl string`, arg 31.
        reply_media_url: String = 31,
        /// Go `ReplyMediaUnknownTimestampS int64`, arg 32.
        reply_media_unknown_timestamp_s: i64 = 32,
        /// Go `ReplyMediaPreviewWidth int64`, arg 33.
        reply_media_preview_width: i64 = 33,
        /// Go `ReplyMediaPreviewHeight int64`, arg 34.
        reply_media_preview_height: i64 = 34,
        /// Go `ReplyMediaUrlMimeType string`, arg 35.
        reply_media_url_mime_type: String = 35,
        /// Go `ReplyMediaUrlFallback string`, arg 36.
        reply_media_url_fallback: String = 36,
        /// Go `ReplyCtaId int64`, arg 37.
        reply_cta_id: i64 = 37,
        /// Go `ReplyCtaTitle string`, arg 38.
        reply_cta_title: String = 38,
        /// Go `ReplyAttachmentType AttachmentType`, arg 39.
        reply_attachment_type: AttachmentType = 39,
        /// Go `ReplyAttachmentId int64`, arg 40.
        reply_attachment_id: i64 = 40,
        /// Go `ReplyAttachmentExtra string`, arg 41.
        reply_attachment_extra: String = 41,
        /// Go `IsForwarded bool`, arg 42.
        is_forwarded: bool = 42,
        /// Go `ForwardScore int64`, arg 43.
        forward_score: i64 = 43,
        /// Go `HasQuickReplies bool`, arg 44.
        has_quick_replies: bool = 44,
        /// Go `AdminMsgCtaId int64`, arg 45.
        admin_msg_cta_id: i64 = 45,
        /// Go `AdminMsgCtaTitle string`, arg 46.
        admin_msg_cta_title: String = 46,
        /// Go `AdminMsgCtaType string`, arg 47.
        admin_msg_cta_type: String = 47,
        /// Go `CannotUnsendReason MessageUnsendabilityStatus`, arg 48.
        cannot_unsend_reason: MessageUnsendabilityStatus = 48,
        /// Go `TextHasLinks bool`, arg 49.
        text_has_links: bool = 49,
        /// Go `ViewFlags int64`, arg 50.
        view_flags: i64 = 50,
        /// Go `DisplayedContentTypes DisplayedContentTypes`, arg 51.
        displayed_content_types: DisplayedContentTypes = 51,
        /// Go `ViewedPluginKey int64`, arg 52.
        viewed_plugin_key: i64 = 52,
        /// Go `ViewedPluginContext int64`, arg 53.
        viewed_plugin_context: i64 = 53,
        /// Go `QuickReplyType int64`, arg 54.
        quick_reply_type: i64 = 54,
        /// Go `HotEmojiSize int64`, arg 55.
        hot_emoji_size: i64 = 55,
        /// Go `PlatformXmdEncoded any`, arg 56.
        platform_xmd_encoded: Option<LsValue> = 56,
        /// Go `SendAttributionXmd any`, arg 57.
        send_attribution_xmd: Option<LsValue> = 57,
        /// Go `ReplySourceTimestampMs int64`, arg 58.
        reply_source_timestamp_ms: i64 = 58,
        /// Go `EphemeralDurationInSec int64`, arg 59.
        ephemeral_duration_in_sec: i64 = 59,
        /// Go `MsUntilExpirationTs int64`, arg 60.
        ms_until_expiration_ts: i64 = 60,
        /// Go `EphemeralExpirationTs int64`, arg 61.
        ephemeral_expiration_ts: i64 = 61,
        /// Go `TakedownState any`, arg 62.
        takedown_state: Option<LsValue> = 62,
        /// Go `IsCollapsed bool`, arg 63.
        is_collapsed: bool = 63,
        /// Go `SubthreadKey int64`, arg 64.
        subthread_key: i64 = 64,
        /// Go `BotResponseID int64`, arg 65.
        bot_response_id: i64 = 65,
        /// Go `MetadataDataclass any`, arg 66.
        metadata_dataclass: Option<LsValue> = 66,
        /// Go `EditCount int64`, arg 67.
        edit_count: i64 = 67,
        /// Go `IsPaidPartnership any`, arg 68.
        is_paid_partnership: Option<LsValue> = 68,
        /// Go `AdminSignatureName any`, arg 69.
        admin_signature_name: Option<LsValue> = 69,
        /// Go `AdminSignatureProfileURL string`, arg 70.
        admin_signature_profile_url: String = 70,
        /// Go `AdminSignatureCreatorType any`, arg 71.
        admin_signature_creator_type: Option<LsValue> = 71,
        /// Go `ReplyMessageHiddenState any`, arg 72.
        reply_message_hidden_state: Option<LsValue> = 72,
        /// Go `TranslatedText string`, arg 73.
        translated_text: String = 73,
        /// Go `TextDialect any`, arg 74.
        text_dialect: Option<LsValue> = 74,
        /// Go `TranslatedTextDialect any`, arg 75.
        translated_text_dialect: Option<LsValue> = 75,
        /// Go `ScheduledTimestamp int64`, arg 76.
        scheduled_timestamp: i64 = 76,
        /// Go `IsVideoQuickSend bool`, arg 77.
        is_video_quick_send: bool = 77,
        /// Go `SubthreadParentMessageID string`, arg 78.
        subthread_parent_message_id: String = 78,
        /// Go `IsExclusiveToSubthread bool`, arg 79.
        is_exclusive_to_subthread: bool = 79,
    }
    /// Go: `LSEditMessage` (table/messages.go:561).
    LsEditMessage {
        /// Go `MessageID string`, arg 0.
        message_id: String = 0,
        /// Go `AuthorityLevel int64`, arg 1.
        authority_level: i64 = 1,
        /// Go `Text string`, arg 2.
        text: String = 2,
        /// Go `EditCount int64`, arg 3.
        edit_count: i64 = 3,
    }
    /// Go: `LSReplaceOptimsiticMessage` (table/messages.go:571).
    LsReplaceOptimsiticMessage {
        /// Go `OfflineThreadingId string`, arg 0.
        offline_threading_id: String = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
    }
    /// Go: `LSSetMessageTextHasLinks` (table/messages.go:578).
    LsSetMessageTextHasLinks {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `TimestampMs int64`, arg 2.
        timestamp_ms: i64 = 2,
    }
    /// Go: `LSUpdateMessagesOptimisticContext` (table/messages.go:586).
    LsUpdateMessagesOptimisticContext {
    }
    /// Go: `LSReplaceOptimisticReaction` (table/messages.go:590).
    LsReplaceOptimisticReaction {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `ActorId int64`, arg 1.
        actor_id: i64 = 1,
        /// Go `MessageId string`, arg 2.
        message_id: String = 2,
    }
    /// Go: `LSDeleteThenInsertMessageRequest` (table/messages.go:598).
    LsDeleteThenInsertMessageRequest {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Unknown int64`, arg 1.
        unknown: i64 = 1,
        /// Go `MessageRequestStatus int64`, arg 2. make enum ?
        message_request_status: i64 = 2,
    }
    /// Go: `LSMarkOptimisticMessageFailed` (table/messages.go:610).
    LsMarkOptimisticMessageFailed {
        /// Go `OTID string`, arg 0.
        otid: String = 0,
        /// Go `Message string`, arg 1.
        message: String = 1,
    }
    /// Go: `LSHandleFailedTask` (table/messages.go:617).
    LsHandleFailedTask {
        /// Go `TaskID int64`, arg 0.
        task_id: i64 = 0,
        /// Go `OTID string`, arg 1.
        otid: String = 1,
        /// Go `Message string`, arg 2.
        message: String = 2,
    }
    /// Go: `LSUpdateSubscriptErrorMessage` (table/messages.go:625).
    LsUpdateSubscriptErrorMessage {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `OTID string`, arg 1.
        otid: String = 1,
        /// Go `Message string`, arg 2.
        message: String = 2,
    }
    /// Go: `LSIssueNewError` (table/messages.go:633).
    LsIssueNewError {
        /// Go `TaskID int64`, arg 0.
        task_id: i64 = 0,
        /// Go `ErrorCode int64`, arg 1.
        error_code: i64 = 1,
        /// Go `ErrorTitle string`, arg 2.
        error_title: String = 2,
        /// Go `ErrorMessage string`, arg 3.
        error_message: String = 3,
    }
    /// Go: `LSRemoveOptimisticGroupThread` (table/messages.go:642).
    LsRemoveOptimisticGroupThread {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
    }
    /// Go: `LSUpdateSubThreadXMA` (table/messages.go:648).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsUpdateSubThreadXma {
        /// Go `ParentThreadKey int64`, arg 0.
        parent_thread_key: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `ReplyCount int64`, arg 2.
        reply_count: i64 = 2,
    }
    /// Go: `LSSetNumUnreadSubthreads` (table/messages.go:654).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsSetNumUnreadSubthreads {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `NumUnread int64`, arg 1.
        num_unread: i64 = 1,
    }
}

impl LsUpsertMessage {
    /// Go `(*LSUpsertMessage).ToInsert` (table/messages.go:97). Like the Go code, it does not
    /// copy `send_attribution_xmd`, `metadata_dataclass`, `message_hidden_state` or the
    /// unrecognized arguments; `reply_type` (an `i64` here, `any` in the insert row) is always set.
    pub fn to_insert(&self) -> LsInsertMessage {
        LsInsertMessage {
            text: self.text.clone(),
            subscript_error_message: self.subscript_error_message.clone(),
            authority_level: self.authority_level,
            thread_key: self.thread_key,
            timestamp_ms: self.timestamp_ms,
            primary_sort_key: self.primary_sort_key,
            secondary_sort_key: self.secondary_sort_key,
            message_id: self.message_id.clone(),
            offline_threading_id: self.offline_threading_id.clone(),
            sender_id: self.sender_id,
            sticker_id: self.sticker_id,
            is_admin_message: self.is_admin_message,
            message_rendering_type: self.message_rendering_type,
            send_status: self.send_status,
            send_status_v2: self.send_status_v2,
            is_unsent: self.is_unsent,
            unsent_timestamp_ms: self.unsent_timestamp_ms,
            mention_offsets: self.mention_offsets.clone(),
            mention_lengths: self.mention_lengths.clone(),
            mention_ids: self.mention_ids.clone(),
            mention_types: self.mention_types.clone(),
            reply_source_id: self.reply_source_id.clone(),
            reply_source_type: self.reply_source_type,
            reply_source_type_v2: self.reply_source_type_v2,
            reply_status: self.reply_status,
            reply_snippet: self.reply_snippet.clone(),
            reply_message_text: self.reply_message_text.clone(),
            reply_to_user_id: self.reply_to_user_id,
            reply_media_expiration_timestamp_ms: self.reply_media_expiration_timestamp_ms,
            reply_media_url: self.reply_media_url.clone(),
            reply_media_unknown_timestamp_s: self.reply_media_unknown_timestamp_s,
            reply_media_preview_width: self.reply_media_preview_width,
            reply_media_preview_height: self.reply_media_preview_height,
            reply_media_url_mime_type: self.reply_media_url_mime_type.clone(),
            reply_media_url_fallback: self.reply_media_url_fallback.clone(),
            reply_cta_id: self.reply_cta_id,
            reply_cta_title: self.reply_cta_title.clone(),
            reply_attachment_type: self.reply_attachment_type,
            reply_attachment_id: self.reply_attachment_id,
            reply_attachment_extra: self.reply_attachment_extra.clone(),
            reply_type: Some(LsValue::I64(self.reply_type)),
            is_forwarded: self.is_forwarded,
            forward_score: self.forward_score,
            has_quick_replies: self.has_quick_replies,
            admin_msg_cta_id: self.admin_msg_cta_id,
            admin_msg_cta_title: self.admin_msg_cta_title.clone(),
            admin_msg_cta_type: self.admin_msg_cta_type.clone(),
            cannot_unsend_reason: self.cannot_unsend_reason,
            text_has_links: self.text_has_links,
            view_flags: self.view_flags,
            displayed_content_types: self.displayed_content_types,
            viewed_plugin_key: self.viewed_plugin_key,
            viewed_plugin_context: self.viewed_plugin_context,
            quick_reply_type: self.quick_reply_type,
            hot_emoji_size: self.hot_emoji_size,
            platform_xmd_encoded: self.platform_xmd_encoded.clone(),
            reply_source_timestamp_ms: self.reply_source_timestamp_ms,
            ephemeral_duration_in_sec: self.ephemeral_duration_in_sec,
            ms_until_expiration_ts: self.ms_until_expiration_ts,
            ephemeral_expiration_ts: self.ephemeral_expiration_ts,
            takedown_state: self.takedown_state.clone(),
            is_collapsed: self.is_collapsed,
            subthread_key: self.subthread_key,
            bot_response_id: self.bot_response_id,
            edit_count: self.edit_count,
            is_paid_partnership: self.is_paid_partnership.clone(),
            admin_signature_name: self.admin_signature_name.clone(),
            admin_signature_profile_url: self.admin_signature_profile_url.clone(),
            admin_signature_creator_type: self.admin_signature_creator_type.clone(),
            reply_message_hidden_state: self.reply_message_hidden_state.clone(),
            translated_text: self.translated_text.clone(),
            text_dialect: self.text_dialect.clone(),
            translated_text_dialect: self.translated_text_dialect.clone(),
            scheduled_timestamp: self.scheduled_timestamp,
            is_video_quick_send: self.is_video_quick_send,
            subthread_parent_message_id: self.subthread_parent_message_id.clone(),
            is_exclusive_to_subthread: self.is_exclusive_to_subthread,
            ..Default::default()
        }
    }
}
