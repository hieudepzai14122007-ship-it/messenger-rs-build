// Ported from mautrix-meta's messagix (pkg/messagix/table/attachments.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSInsertAttachment` (table/attachments.go:3).
    LsInsertAttachment {
        /// Go `Filename string`, arg 1.
        filename: String = 1,
        /// Go `Filesize int64`, arg 2.
        filesize: i64 = 2,
        /// Go `HasMedia bool`, arg 3.
        has_media: bool = 3,
        /// Go `IsSharable bool`, arg 4.
        is_sharable: bool = 4,
        /// Go `PlayableUrl string`, arg 5.
        playable_url: String = 5,
        /// Go `PlayableUrlFallback string`, arg 6.
        playable_url_fallback: String = 6,
        /// Go `PlayableUrlExpirationTimestampMs int64`, arg 7.
        playable_url_expiration_timestamp_ms: i64 = 7,
        /// Go `PlayableUrlMimeType string`, arg 8.
        playable_url_mime_type: String = 8,
        /// Go `DashManifest any`, arg 9.
        dash_manifest: Option<LsValue> = 9,
        /// Go `PreviewUrl string`, arg 10.
        preview_url: String = 10,
        /// Go `PreviewUrlFallback string`, arg 11.
        preview_url_fallback: String = 11,
        /// Go `PreviewUrlExpirationTimestampMs int64`, arg 12.
        preview_url_expiration_timestamp_ms: i64 = 12,
        /// Go `PreviewUrlMimeType string`, arg 13.
        preview_url_mime_type: String = 13,
        /// Go `UnknownExpirationTimestamp int64`, arg 14.
        unknown_expiration_timestamp: i64 = 14,
        /// Go `MiniPreview any`, arg 15.
        mini_preview: Option<LsValue> = 15,
        /// Go `PreviewWidth int64`, arg 16.
        preview_width: i64 = 16,
        /// Go `PreviewHeight int64`, arg 17.
        preview_height: i64 = 17,
        /// Go `ImageUrlMimeType string`, arg 18.
        image_url_mime_type: String = 18,
        /// Go `AttributionAppId int64`, arg 19.
        attribution_app_id: i64 = 19,
        /// Go `AttributionAppName string`, arg 20.
        attribution_app_name: String = 20,
        /// Go `AttributionAppIcon string`, arg 21.
        attribution_app_icon: String = 21,
        /// Go `AttributionAppIconFallback string`, arg 22.
        attribution_app_icon_fallback: String = 22,
        /// Go `AttributionAppIconUrlExpirationTimestampMs int64`, arg 23.
        attribution_app_icon_url_expiration_timestamp_ms: i64 = 23,
        /// Go `LocalPlayableUrl string`, arg 24.
        local_playable_url: String = 24,
        /// Go `PlayableDurationMs int64`, arg 25.
        playable_duration_ms: i64 = 25,
        /// Go `AttachmentIndex int64`, arg 26.
        attachment_index: i64 = 26,
        /// Go `DecryptionKey string`, arg 27.
        decryption_key: String = 27,
        /// Go `AccessibilitySummaryText string`, arg 28.
        accessibility_summary_text: String = 28,
        /// Go `IsPreviewImage bool`, arg 29.
        is_preview_image: bool = 29,
        /// Go `OriginalFileHash string`, arg 30.
        original_file_hash: String = 30,
        /// Go `ShouldRespectServerPreviewSize bool`, arg 31.
        should_respect_server_preview_size: bool = 31,
        /// Go `ThreadKey int64`, arg 32.
        thread_key: i64 = 32,
        /// Go `UnknownInt64_33 int64`, arg 33.
        unknown_int64_33: i64 = 33,
        /// Go `AttachmentType AttachmentType`, arg 34.
        attachment_type: AttachmentType = 34,
        /// Go `AttachmentMimeType string`, arg 35.
        attachment_mime_type: String = 35,
        /// Go `TimestampMs int64`, arg 36.
        timestamp_ms: i64 = 36,
        /// Go `MessageId string`, arg 37.
        message_id: String = 37,
        /// Go `OfflineAttachmentId string`, arg 38.
        offline_attachment_id: String = 38,
        /// Go `AttachmentFbid string`, arg 39.
        attachment_fbid: String = 39,
        /// Go `HasXma bool`, arg 40.
        has_xma: bool = 40,
        /// Go `XmaLayoutType int64`, arg 41.
        xma_layout_type: i64 = 41,
        /// Go `XmasTemplateType int64`, arg 42.
        xmas_template_type: i64 = 42,
        /// Go `CollapsibleId int64`, arg 43.
        collapsible_id: i64 = 43,
        /// Go `DefaultCtaId int64`, arg 44.
        default_cta_id: i64 = 44,
        /// Go `DefaultCtaTitle string`, arg 45.
        default_cta_title: String = 45,
        /// Go `DefaultCtaType int64`, arg 46.
        default_cta_type: i64 = 46,
        /// Go `AttachmentCta1Id int64`, arg 48.
        attachment_cta1_id: i64 = 48,
        /// Go `Cta1Title string`, arg 49.
        cta1_title: String = 49,
        /// Go `Cta1IconType int64`, arg 50.
        cta1_icon_type: i64 = 50,
        /// Go `Cta1Type string`, arg 51.
        cta1_type: String = 51,
        /// Go `AttachmentCta2Id int64`, arg 53.
        attachment_cta2_id: i64 = 53,
        /// Go `Cta2Title string`, arg 54.
        cta2_title: String = 54,
        /// Go `Cta2IconType int64`, arg 55.
        cta2_icon_type: i64 = 55,
        /// Go `Cta2Type string`, arg 56.
        cta2_type: String = 56,
        /// Go `AttachmentCta3Id int64`, arg 58.
        attachment_cta3_id: i64 = 58,
        /// Go `Cta3Title string`, arg 59.
        cta3_title: String = 59,
        /// Go `Cta3IconType int64`, arg 60.
        cta3_icon_type: i64 = 60,
        /// Go `Cta3Type string`, arg 61.
        cta3_type: String = 61,
        /// Go `ImageUrl string`, arg 62.
        image_url: String = 62,
        /// Go `ImageUrlFallback string`, arg 63.
        image_url_fallback: String = 63,
        /// Go `ImageUrlExpirationTimestampMs int64`, arg 64.
        image_url_expiration_timestamp_ms: i64 = 64,
        /// Go `ActionUrl string`, arg 65.
        action_url: String = 65,
        /// Go `TitleText string`, arg 66.
        title_text: String = 66,
        /// Go `SubtitleText string`, arg 67.
        subtitle_text: String = 67,
        /// Go `MaxTitleNumOfLines int64`, arg 68.
        max_title_num_of_lines: i64 = 68,
        /// Go `MaxSubtitleNumOfLines int64`, arg 69.
        max_subtitle_num_of_lines: i64 = 69,
        /// Go `DescriptionText string`, arg 70.
        description_text: String = 70,
        /// Go `SourceText string`, arg 71.
        source_text: String = 71,
        /// Go `FaviconUrl string`, arg 72.
        favicon_url: String = 72,
        /// Go `FaviconUrlFallback string`, arg 73.
        favicon_url_fallback: String = 73,
        /// Go `FaviconUrlExpirationTimestampMs int64`, arg 74.
        favicon_url_expiration_timestamp_ms: i64 = 74,
        /// Go `OriginalPageSenderId int64`, arg 75.
        original_page_sender_id: i64 = 75,
        /// Go `UnknownInt64_76 int64`, arg 76.
        unknown_int64_76: i64 = 76,
        /// Go `ListItemsId int64`, arg 77.
        list_items_id: i64 = 77,
        /// Go `ListItemsDescriptionText string`, arg 78.
        list_items_description_text: String = 78,
        /// Go `ListItemsSecondaryDescriptionText string`, arg 79.
        list_items_secondary_description_text: String = 79,
        /// Go `ListItemId1 int64`, arg 80.
        list_item_id1: i64 = 80,
        /// Go `ListItemTitleText1 string`, arg 81.
        list_item_title_text1: String = 81,
        /// Go `ListItemContactUrlList1 any`, arg 82.
        list_item_contact_url_list1: Option<LsValue> = 82,
        /// Go `ListItemProgressBarFilledPercentage1 any`, arg 83.
        list_item_progress_bar_filled_percentage1: Option<LsValue> = 83,
        /// Go `ListItemContactUrlExpirationTimestampList1 any`, arg 84.
        list_item_contact_url_expiration_timestamp_list1: Option<LsValue> = 84,
        /// Go `ListItemContactUrlFallbackList1 any`, arg 85.
        list_item_contact_url_fallback_list1: Option<LsValue> = 85,
        /// Go `ListItemTotalCount1 int64`, arg 86.
        list_item_total_count1: i64 = 86,
        /// Go `ListItemId2 int64`, arg 87.
        list_item_id2: i64 = 87,
        /// Go `ListItemTitleText2 string`, arg 88.
        list_item_title_text2: String = 88,
        /// Go `ListItemContactUrlList2 any`, arg 89.
        list_item_contact_url_list2: Option<LsValue> = 89,
        /// Go `ListItemProgressBarFilledPercentage2 any`, arg 90.
        list_item_progress_bar_filled_percentage2: Option<LsValue> = 90,
        /// Go `ListItemContactUrlExpirationTimestampList2 any`, arg 91.
        list_item_contact_url_expiration_timestamp_list2: Option<LsValue> = 91,
        /// Go `ListItemContactUrlFallbackList2 any`, arg 92.
        list_item_contact_url_fallback_list2: Option<LsValue> = 92,
        /// Go `ListItemTotalCount2 int64`, arg 93.
        list_item_total_count2: i64 = 93,
        /// Go `ListItemId3 int64`, arg 94.
        list_item_id3: i64 = 94,
        /// Go `ListItemTitleText3 string`, arg 95.
        list_item_title_text3: String = 95,
        /// Go `ListItemContactUrlList3 any`, arg 96.
        list_item_contact_url_list3: Option<LsValue> = 96,
        /// Go `ListItemProgressBarFilledPercentage3 any`, arg 97.
        list_item_progress_bar_filled_percentage3: Option<LsValue> = 97,
        /// Go `ListItemContactUrlExpirationTimestampList3 any`, arg 98.
        list_item_contact_url_expiration_timestamp_list3: Option<LsValue> = 98,
        /// Go `ListItemContactUrlFallbackList3 any`, arg 99.
        list_item_contact_url_fallback_list3: Option<LsValue> = 99,
        /// Go `ListItemTotalCount3 int64`, arg 100.
        list_item_total_count3: i64 = 100,
        /// Go `IsBorderless bool`, arg 101.
        is_borderless: bool = 101,
        /// Go `HeaderImageUrlMimeType string`, arg 102.
        header_image_url_mime_type: String = 102,
        /// Go `HeaderTitle string`, arg 103.
        header_title: String = 103,
        /// Go `HeaderSubtitleText string`, arg 104.
        header_subtitle_text: String = 104,
        /// Go `HeaderImageUrl string`, arg 105.
        header_image_url: String = 105,
        /// Go `HeaderImageUrlFallback string`, arg 106.
        header_image_url_fallback: String = 106,
        /// Go `HeaderImageUrlExpirationTimestampMs int64`, arg 107.
        header_image_url_expiration_timestamp_ms: i64 = 107,
        /// Go `PreviewImageDecorationType int64`, arg 108.
        preview_image_decoration_type: i64 = 108,
        /// Go `ShouldHighlightHeaderTitleInTitle bool`, arg 109.
        should_highlight_header_title_in_title: bool = 109,
        /// Go `TargetId int64`, arg 110.
        target_id: i64 = 110,
        /// Go `EphemeralMediaState EphemeralMediaState`, arg 114.
        ephemeral_media_state: EphemeralMediaState = 114,
        /// Go `EphemeralMediaViewMode EphemeralMediaViewMode`, arg 115.
        ephemeral_media_view_mode: EphemeralMediaViewMode = 115,
        /// Go `ViewerSeenTimestampMs int64`, arg 116.
        viewer_seen_timestamp_ms: i64 = 116,
        /// Go `BodyText string`, arg 117.
        body_text: String = 117,
        /// Go `GatingType int64`, arg 118.
        gating_type: i64 = 118,
        /// Go `GatingTitle string`, arg 119.
        gating_title: String = 119,
        /// Go `TargetExpiryTimestampMs int64`, arg 120.
        target_expiry_timestamp_ms: i64 = 120,
        /// Go `CountdownTimestampMs int64`, arg 121.
        countdown_timestamp_ms: i64 = 121,
        /// Go `ShouldBlurSubattachments bool`, arg 122.
        should_blur_subattachments: bool = 122,
        /// Go `FooterTitle string`, arg 123.
        footer_title: String = 123,
        /// Go `VerifiedType int64`, arg 124.
        verified_type: i64 = 124,
        /// Go `IgStoryReplyType int64`, arg 125.
        ig_story_reply_type: i64 = 125,
        /// Go `IsAttachmentConsumed bool`, arg 126.
        is_attachment_consumed: bool = 126,
        /// Go `PlayableAudioURL string`, arg 127.
        playable_audio_url: String = 127,
        /// Go `StickerType any`, arg 128.
        sticker_type: Option<LsValue> = 128,
        /// Go `LoggingGenericXMAContentType string`, arg 129.
        logging_generic_xma_content_type: String = 129,
        /// Go `LoggingGenericXMAContentIDV2 string`, arg 130.
        logging_generic_xma_content_idv2: String = 130,
        /// Go `GIFPlayback bool`, arg 131.
        gif_playback: bool = 131,
        /// Go `AuthorityLevel int64`, arg 132.
        authority_level: i64 = 132,
    }
    /// Go: `LSUpdateExtraAttachmentColumns` (table/attachments.go:134).
    LsUpdateExtraAttachmentColumns {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `UnknownInt64 int64`, arg 1. 0
        unknown_int64: i64 = 1,
        /// Go `MessageID string`, arg 2.
        message_id: String = 2,
        /// Go `AttachmentFBID string`, arg 3.
        attachment_fbid: String = 3,
        /// Go `ListItemAccessibilityText1 string`, arg 4.
        list_item_accessibility_text1: String = 4,
        /// Go `ListItemAccessibilityText2 string`, arg 5.
        list_item_accessibility_text2: String = 5,
        /// Go `ListItemAccessibilityText3 string`, arg 6.
        list_item_accessibility_text3: String = 6,
        /// Go `AvatarViewURLList any`, arg 10.
        avatar_view_url_list: Option<LsValue> = 10,
        /// Go `AvatarViewURLExpirationTimestampList any`, arg 11.
        avatar_view_url_expiration_timestamp_list: Option<LsValue> = 11,
        /// Go `AvatarViewURLFallbackList any`, arg 12.
        avatar_view_url_fallback_list: Option<LsValue> = 12,
        /// Go `AvatarViewTitleList any`, arg 13.
        avatar_view_title_list: Option<LsValue> = 13,
        /// Go `AvatarViewSize int64`, arg 14.
        avatar_view_size: i64 = 14,
        /// Go `AvatarCount int64`, arg 15.
        avatar_count: i64 = 15,
        /// Go `AvatarViewContentText string`, arg 16.
        avatar_view_content_text: String = 16,
        /// Go `SubtitleIconURL string`, arg 17.
        subtitle_icon_url: String = 17,
        /// Go `AttachmentLoggingType int64`, arg 18.
        attachment_logging_type: i64 = 18,
        /// Go `PreheaderText string`, arg 19.
        preheader_text: String = 19,
        /// Go `ShouldAutoplayVideo bool`, arg 20.
        should_autoplay_video: bool = 20,
        /// Go `PreviewURLLarge string`, arg 21.
        preview_url_large: String = 21,
        /// Go `PreviewWidthLarge int64`, arg 24.
        preview_width_large: i64 = 24,
        /// Go `PreviewHeightLarge int64`, arg 25.
        preview_height_large: i64 = 25,
    }
    /// Go: `LSInsertStickerAttachment` (table/attachments.go:160).
    LsInsertStickerAttachment {
        /// Go `PlayableUrl string`, arg 0.
        playable_url: String = 0,
        /// Go `PlayableUrlFallback string`, arg 1.
        playable_url_fallback: String = 1,
        /// Go `PlayableUrlExpirationTimestampMs int64`, arg 2.
        playable_url_expiration_timestamp_ms: i64 = 2,
        /// Go `PlayableUrlMimeType string`, arg 3.
        playable_url_mime_type: String = 3,
        /// Go `PreviewUrl string`, arg 4.
        preview_url: String = 4,
        /// Go `PreviewUrlFallback string`, arg 5.
        preview_url_fallback: String = 5,
        /// Go `PreviewUrlExpirationTimestampMs int64`, arg 6.
        preview_url_expiration_timestamp_ms: i64 = 6,
        /// Go `PreviewUrlMimeType string`, arg 7.
        preview_url_mime_type: String = 7,
        /// Go `PreviewWidth int64`, arg 9.
        preview_width: i64 = 9,
        /// Go `PreviewHeight int64`, arg 10.
        preview_height: i64 = 10,
        /// Go `ImageUrlMimeType string`, arg 11.
        image_url_mime_type: String = 11,
        /// Go `AttachmentIndex int64`, arg 12.
        attachment_index: i64 = 12,
        /// Go `AccessibilitySummaryText string`, arg 13.
        accessibility_summary_text: String = 13,
        /// Go `ThreadKey int64`, arg 14.
        thread_key: i64 = 14,
        /// Go `TimestampMs int64`, arg 17.
        timestamp_ms: i64 = 17,
        /// Go `MessageId string`, arg 18.
        message_id: String = 18,
        /// Go `AttachmentFbid string`, arg 19.
        attachment_fbid: String = 19,
        /// Go `ImageUrl string`, arg 20.
        image_url: String = 20,
        /// Go `ImageUrlFallback string`, arg 21.
        image_url_fallback: String = 21,
        /// Go `ImageUrlExpirationTimestampMs int64`, arg 22.
        image_url_expiration_timestamp_ms: i64 = 22,
        /// Go `FaviconUrlExpirationTimestampMs int64`, arg 23.
        favicon_url_expiration_timestamp_ms: i64 = 23,
        /// Go `AvatarViewSize int64`, arg 25.
        avatar_view_size: i64 = 25,
        /// Go `AvatarCount int64`, arg 26.
        avatar_count: i64 = 26,
        /// Go `TargetId int64`, arg 27.
        target_id: i64 = 27,
        /// Go `MustacheText string`, arg 30.
        mustache_text: String = 30,
        /// Go `AuthorityLevel int64`, arg 31.
        authority_level: i64 = 31,
    }
    /// Go: `LSInsertXmaAttachment` (table/attachments.go:191).
    LsInsertXmaAttachment {
        /// Go `Filename string`, arg 1.
        filename: String = 1,
        /// Go `Filesize int64`, arg 2.
        filesize: i64 = 2,
        /// Go `IsSharable bool`, arg 3.
        is_sharable: bool = 3,
        /// Go `PlayableUrl string`, arg 4.
        playable_url: String = 4,
        /// Go `PlayableUrlFallback string`, arg 5.
        playable_url_fallback: String = 5,
        /// Go `PlayableUrlExpirationTimestampMs int64`, arg 6.
        playable_url_expiration_timestamp_ms: i64 = 6,
        /// Go `PlayableUrlMimeType string`, arg 7.
        playable_url_mime_type: String = 7,
        /// Go `PreviewUrl string`, arg 8.
        preview_url: String = 8,
        /// Go `PreviewUrlFallback string`, arg 9.
        preview_url_fallback: String = 9,
        /// Go `PreviewUrlExpirationTimestampMs int64`, arg 10.
        preview_url_expiration_timestamp_ms: i64 = 10,
        /// Go `PreviewUrlMimeType string`, arg 11.
        preview_url_mime_type: String = 11,
        /// Go `PreviewWidth int64`, arg 13.
        preview_width: i64 = 13,
        /// Go `PreviewHeight int64`, arg 14.
        preview_height: i64 = 14,
        /// Go `AttributionAppId int64`, arg 15.
        attribution_app_id: i64 = 15,
        /// Go `AttributionAppName string`, arg 16.
        attribution_app_name: String = 16,
        /// Go `AttributionAppIcon int64`, arg 17.
        attribution_app_icon: i64 = 17,
        /// Go `AttributionAppIconFallback string`, arg 18.
        attribution_app_icon_fallback: String = 18,
        /// Go `AttributionAppIconUrlExpirationTimestampMs int64`, arg 19.
        attribution_app_icon_url_expiration_timestamp_ms: i64 = 19,
        /// Go `AttachmentIndex int64`, arg 20.
        attachment_index: i64 = 20,
        /// Go `AccessibilitySummaryText string`, arg 21.
        accessibility_summary_text: String = 21,
        /// Go `ShouldRespectServerPreviewSize bool`, arg 22.
        should_respect_server_preview_size: bool = 22,
        /// Go `SubtitleIconUrl string`, arg 23.
        subtitle_icon_url: String = 23,
        /// Go `ShouldAutoplayVideo bool`, arg 24.
        should_autoplay_video: bool = 24,
        /// Go `ThreadKey int64`, arg 25.
        thread_key: i64 = 25,
        /// Go `AttachmentType AttachmentType`, arg 27.
        attachment_type: AttachmentType = 27,
        /// Go `TimestampMs int64`, arg 29.
        timestamp_ms: i64 = 29,
        /// Go `MessageId string`, arg 30.
        message_id: String = 30,
        /// Go `OfflineAttachmentId int64`, arg 31.
        offline_attachment_id: i64 = 31,
        /// Go `AttachmentFbid string`, arg 32.
        attachment_fbid: String = 32,
        /// Go `XmaLayoutType int64`, arg 33.
        xma_layout_type: i64 = 33,
        /// Go `XmasTemplateType int64`, arg 34.
        xmas_template_type: i64 = 34,
        /// Go `CollapsibleId int64`, arg 35.
        collapsible_id: i64 = 35,
        /// Go `DefaultCtaId int64`, arg 36.
        default_cta_id: i64 = 36,
        /// Go `DefaultCtaTitle string`, arg 37.
        default_cta_title: String = 37,
        /// Go `DefaultCtaType int64`, arg 38.
        default_cta_type: i64 = 38,
        /// Go `AttachmentCta1Id int64`, arg 40.
        attachment_cta1_id: i64 = 40,
        /// Go `Cta1Title string`, arg 41.
        cta1_title: String = 41,
        /// Go `Cta1IconType int64`, arg 42.
        cta1_icon_type: i64 = 42,
        /// Go `Cta1Type string`, arg 43.
        cta1_type: String = 43,
        /// Go `AttachmentCta2Id int64`, arg 45.
        attachment_cta2_id: i64 = 45,
        /// Go `Cta2Title string`, arg 46.
        cta2_title: String = 46,
        /// Go `Cta2IconType int64`, arg 47.
        cta2_icon_type: i64 = 47,
        /// Go `Cta2Type string`, arg 48.
        cta2_type: String = 48,
        /// Go `AttachmentCta3Id int64`, arg 50.
        attachment_cta3_id: i64 = 50,
        /// Go `Cta3Title string`, arg 51.
        cta3_title: String = 51,
        /// Go `Cta3IconType int64`, arg 52.
        cta3_icon_type: i64 = 52,
        /// Go `Cta3Type string`, arg 53.
        cta3_type: String = 53,
        /// Go `ImageUrl string`, arg 54.
        image_url: String = 54,
        /// Go `ImageUrlFallback string`, arg 55.
        image_url_fallback: String = 55,
        /// Go `ImageUrlExpirationTimestampMs int64`, arg 56.
        image_url_expiration_timestamp_ms: i64 = 56,
        /// Go `ActionUrl string`, arg 57.
        action_url: String = 57,
        /// Go `TitleText string`, arg 58.
        title_text: String = 58,
        /// Go `SubtitleText string`, arg 59.
        subtitle_text: String = 59,
        /// Go `SubtitleDecorationType int64`, arg 60.
        subtitle_decoration_type: i64 = 60,
        /// Go `MaxTitleNumOfLines int64`, arg 61.
        max_title_num_of_lines: i64 = 61,
        /// Go `MaxSubtitleNumOfLines int64`, arg 62.
        max_subtitle_num_of_lines: i64 = 62,
        /// Go `DescriptionText string`, arg 63.
        description_text: String = 63,
        /// Go `SourceText string`, arg 64.
        source_text: String = 64,
        /// Go `FaviconUrl string`, arg 65.
        favicon_url: String = 65,
        /// Go `FaviconUrlFallback string`, arg 66.
        favicon_url_fallback: String = 66,
        /// Go `FaviconUrlExpirationTimestampMs int64`, arg 67.
        favicon_url_expiration_timestamp_ms: i64 = 67,
        /// Go `ListItemsId int64`, arg 69.
        list_items_id: i64 = 69,
        /// Go `ListItemsDescriptionText string`, arg 70.
        list_items_description_text: String = 70,
        /// Go `ListItemsDescriptionSubtitleText string`, arg 71.
        list_items_description_subtitle_text: String = 71,
        /// Go `ListItemsSecondaryDescriptionText string`, arg 72.
        list_items_secondary_description_text: String = 72,
        /// Go `ListItemId1 int64`, arg 73.
        list_item_id1: i64 = 73,
        /// Go `ListItemTitleText1 string`, arg 74.
        list_item_title_text1: String = 74,
        /// Go `ListItemContactUrlList1 string`, arg 75.
        list_item_contact_url_list1: String = 75,
        /// Go `ListItemProgressBarFilledPercentage1 int64`, arg 76.
        list_item_progress_bar_filled_percentage1: i64 = 76,
        /// Go `ListItemContactUrlExpirationTimestampList1 string`, arg 77.
        list_item_contact_url_expiration_timestamp_list1: String = 77,
        /// Go `ListItemContactUrlFallbackList1 string`, arg 78.
        list_item_contact_url_fallback_list1: String = 78,
        /// Go `ListItemAccessibilityText1 string`, arg 79.
        list_item_accessibility_text1: String = 79,
        /// Go `ListItemTotalCount1 int64`, arg 80.
        list_item_total_count1: i64 = 80,
        /// Go `ListItemId2 int64`, arg 81.
        list_item_id2: i64 = 81,
        /// Go `ListItemTitleText2 string`, arg 82.
        list_item_title_text2: String = 82,
        /// Go `ListItemContactUrlList2 string`, arg 83.
        list_item_contact_url_list2: String = 83,
        /// Go `ListItemProgressBarFilledPercentage2 int64`, arg 84.
        list_item_progress_bar_filled_percentage2: i64 = 84,
        /// Go `ListItemContactUrlExpirationTimestampList2 string`, arg 85.
        list_item_contact_url_expiration_timestamp_list2: String = 85,
        /// Go `ListItemContactUrlFallbackList2 string`, arg 86.
        list_item_contact_url_fallback_list2: String = 86,
        /// Go `ListItemAccessibilityText2 string`, arg 87.
        list_item_accessibility_text2: String = 87,
        /// Go `ListItemTotalCount2 int64`, arg 88.
        list_item_total_count2: i64 = 88,
        /// Go `ListItemId3 int64`, arg 89.
        list_item_id3: i64 = 89,
        /// Go `ListItemTitleText3 string`, arg 90.
        list_item_title_text3: String = 90,
        /// Go `ListItemContactUrlList3 string`, arg 91.
        list_item_contact_url_list3: String = 91,
        /// Go `ListItemProgressBarFilledPercentage3 int64`, arg 92.
        list_item_progress_bar_filled_percentage3: i64 = 92,
        /// Go `ListItemContactUrlExpirationTimestampList3 string`, arg 93.
        list_item_contact_url_expiration_timestamp_list3: String = 93,
        /// Go `ListItemContactUrlFallbackList3 string`, arg 94.
        list_item_contact_url_fallback_list3: String = 94,
        /// Go `ListItemAccessibilityText3 string`, arg 95.
        list_item_accessibility_text3: String = 95,
        /// Go `ListItemTotalCount3 int64`, arg 96.
        list_item_total_count3: i64 = 96,
        /// Go `IsBorderless bool`, arg 100.
        is_borderless: bool = 100,
        /// Go `HeaderImageUrlMimeType string`, arg 101.
        header_image_url_mime_type: String = 101,
        /// Go `HeaderTitle string`, arg 102.
        header_title: String = 102,
        /// Go `HeaderSubtitleText string`, arg 103.
        header_subtitle_text: String = 103,
        /// Go `HeaderImageUrl string`, arg 104.
        header_image_url: String = 104,
        /// Go `HeaderImageUrlFallback string`, arg 105.
        header_image_url_fallback: String = 105,
        /// Go `HeaderImageUrlExpirationTimestampMs int64`, arg 106.
        header_image_url_expiration_timestamp_ms: i64 = 106,
        /// Go `PreviewImageDecorationType int64`, arg 107.
        preview_image_decoration_type: i64 = 107,
        /// Go `ShouldHighlightHeaderTitleInTitle bool`, arg 108.
        should_highlight_header_title_in_title: bool = 108,
        /// Go `TargetId int64`, arg 109.
        target_id: i64 = 109,
        /// Go `XMATypeOne string`, arg 110.
        xma_type_one: String = 110,
        /// Go `XMATypeTwo string`, arg 111.
        xma_type_two: String = 111,
        /// Go `AttachmentLoggingType int64`, arg 112.
        attachment_logging_type: i64 = 112,
        /// Go `PreviewUrlLarge string`, arg 114.
        preview_url_large: String = 114,
        /// Go `BodyText string`, arg 115.
        body_text: String = 115,
        /// Go `GatingType int64`, arg 116.
        gating_type: i64 = 116,
        /// Go `GatingTitle string`, arg 117.
        gating_title: String = 117,
        /// Go `TargetExpiryTimestampMs int64`, arg 118.
        target_expiry_timestamp_ms: i64 = 118,
        /// Go `CountdownTimestampMs int64`, arg 119.
        countdown_timestamp_ms: i64 = 119,
        /// Go `ShouldBlurSubattachments int64`, arg 120.
        should_blur_subattachments: i64 = 120,
        /// Go `FooterTitle string`, arg 121.
        footer_title: String = 121,
        /// Go `VerifiedType int64`, arg 122.
        verified_type: i64 = 122,
        /// Go `CaptionBodyText string`, arg 123.
        caption_body_text: String = 123,
        /// Go `IsPublicXma bool`, arg 124.
        is_public_xma: bool = 124,
        /// Go `ReplyCount int64`, arg 125.
        reply_count: i64 = 125,
        /// Go `PlayableAudioURL string`, arg 126.
        playable_audio_url: String = 126,
        /// Go `XmaDataclass string`, arg 127.
        xma_dataclass: String = 127,
        /// Go `PreviewOverlayCountdownExpiry string`, arg 128.
        preview_overlay_countdown_expiry: String = 128,
        /// Go `StickerType any`, arg 129.
        sticker_type: Option<LsValue> = 129,
        /// Go `LoggingGenericXMAContentType string`, arg 130.
        logging_generic_xma_content_type: String = 130,
        /// Go `LoggingGenericXMAContentIDV2 string`, arg 131.
        logging_generic_xma_content_idv2: String = 131,
        /// Go `AuthorityLevel int64`, arg 132.
        authority_level: i64 = 132,
    }
    /// Go: `LSAddPollForThread` (table/attachments.go:317).
    LsAddPollForThread {
        /// Go `PollID int64`, arg 0.
        poll_id: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `LastUpdateMessageID string`, arg 2.
        last_update_message_id: String = 2,
        /// Go `LastUpdateMessageTimestampMS int64`, arg 3.
        last_update_message_timestamp_ms: i64 = 3,
        /// Go `LastUpdateMessageEventType PollEventType`, arg 4.
        last_update_message_event_type: PollEventType = 4,
    }
    /// Go: `LSHandlePlaceholderPollData` (table/attachments.go:327).
    LsHandlePlaceholderPollData {
        /// Go `PollID int64`, arg 0.
        poll_id: i64 = 0,
    }
    /// Go: `LSAddPollOption` (table/attachments.go:333).
    LsAddPollOption {
        /// Go `OptionID int64`, arg 0.
        option_id: i64 = 0,
        /// Go `PollID int64`, arg 1.
        poll_id: i64 = 1,
        /// Go `OptionText string`, arg 2.
        option_text: String = 2,
        /// Go `SortKeyVotingTimestamp int64`, arg 3.
        sort_key_voting_timestamp: i64 = 3,
        /// Go `SortKeyCreationTimestamp int64`, arg 4.
        sort_key_creation_timestamp: i64 = 4,
    }
    /// Go: `LSAddPollOptionV2` (table/attachments.go:343).
    LsAddPollOptionV2 {
        /// Go `OptionID int64`, arg 0.
        option_id: i64 = 0,
        /// Go `PollID int64`, arg 1.
        poll_id: i64 = 1,
        /// Go `OptionText string`, arg 2.
        option_text: String = 2,
        /// Go `SortKeyVotingTimestamp int64`, arg 3.
        sort_key_voting_timestamp: i64 = 3,
        /// Go `SortKeyCreationTimestamp int64`, arg 4.
        sort_key_creation_timestamp: i64 = 4,
        /// Go `ThreadKey int64`, arg 5.
        thread_key: i64 = 5,
        /// Go `MessageTimestampMS int64`, arg 6.
        message_timestamp_ms: i64 = 6,
        /// Go `MessageID string`, arg 7.
        message_id: String = 7,
        /// Go `MessageEventType PollEventType`, arg 8.
        message_event_type: PollEventType = 8,
    }
    /// Go: `LSAddPollVote` (table/attachments.go:357).
    /// (The Go struct has no `Unrecognized` map; leftovers are kept here anyway.)
    LsAddPollVote {
        /// Go `OptionID int64`, arg 0.
        option_id: i64 = 0,
        /// Go `PollID int64`, arg 1.
        poll_id: i64 = 1,
        /// Go `ContactID int64`, arg 2.
        contact_id: i64 = 2,
        /// Go `TimestampMS int64`, arg 3.
        timestamp_ms: i64 = 3,
        /// Go `VoteCount int64`, arg 4.
        vote_count: i64 = 4,
        /// Go `ThreadKey int64`, arg 5.
        thread_key: i64 = 5,
        /// Go `MessageID string`, arg 6.
        message_id: String = 6,
        /// Go `MessageEventType PollEventType`, arg 7.
        message_event_type: PollEventType = 7,
    }
    /// Go: `LSUpdatePollAdminMessageSummary` (table/attachments.go:370).
    LsUpdatePollAdminMessageSummary {
        /// Go `PollID int64`, arg 0.
        poll_id: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `MessageID string`, arg 2.
        message_id: String = 2,
        /// Go `TimestampMS int64`, arg 3.
        timestamp_ms: i64 = 3,
        /// Go `MessageEventType PollEventType`, arg 4.
        message_event_type: PollEventType = 4,
        /// Go `MessageText string`, arg 5.
        message_text: String = 5,
    }
    /// Go: `LSVerifyPollExists` (table/attachments.go:381).
    LsVerifyPollExists {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `PollID int64`, arg 1.
        poll_id: i64 = 1,
        /// Go `MessageID string`, arg 2.
        message_id: String = 2,
        /// Go `TimestampMS int64`, arg 3.
        timestamp_ms: i64 = 3,
        /// Go `MessageEventType PollEventType`, arg 4.
        message_event_type: PollEventType = 4,
    }
    /// Go: `LSInsertBlobAttachment` (table/attachments.go:391).
    LsInsertBlobAttachment {
        /// Go `Filename string`, arg 0.
        filename: String = 0,
        /// Go `Filesize int64`, arg 1.
        filesize: i64 = 1,
        /// Go `HasMedia bool`, arg 2.
        has_media: bool = 2,
        /// Go `PlayableUrl string`, arg 3.
        playable_url: String = 3,
        /// Go `PlayableUrlFallback string`, arg 4.
        playable_url_fallback: String = 4,
        /// Go `PlayableUrlExpirationTimestampMs int64`, arg 5.
        playable_url_expiration_timestamp_ms: i64 = 5,
        /// Go `PlayableUrlMimeType string`, arg 6.
        playable_url_mime_type: String = 6,
        /// Go `DashManifest string`, arg 7.
        dash_manifest: String = 7,
        /// Go `PreviewUrl string`, arg 8.
        preview_url: String = 8,
        /// Go `PreviewUrlFallback string`, arg 9.
        preview_url_fallback: String = 9,
        /// Go `PreviewUrlExpirationTimestampMs int64`, arg 10.
        preview_url_expiration_timestamp_ms: i64 = 10,
        /// Go `PreviewUrlMimeType string`, arg 11.
        preview_url_mime_type: String = 11,
        /// Go `UnknownExpirationTimestamp int64`, arg 12.
        unknown_expiration_timestamp: i64 = 12,
        /// Go `MiniPreview int64`, arg 13.
        mini_preview: i64 = 13,
        /// Go `PreviewWidth int64`, arg 14.
        preview_width: i64 = 14,
        /// Go `PreviewHeight int64`, arg 15.
        preview_height: i64 = 15,
        /// Go `AttributionAppId int64`, arg 16.
        attribution_app_id: i64 = 16,
        /// Go `AttributionAppName string`, arg 17.
        attribution_app_name: String = 17,
        /// Go `AttributionAppIcon string`, arg 18.
        attribution_app_icon: String = 18,
        /// Go `AttributionAppIconFallback int64`, arg 19.
        attribution_app_icon_fallback: i64 = 19,
        /// Go `AttributionAppIconUrlExpirationTimestampMs int64`, arg 20.
        attribution_app_icon_url_expiration_timestamp_ms: i64 = 20,
        /// Go `LocalPlayableUrl int64`, arg 21.
        local_playable_url: i64 = 21,
        /// Go `PlayableDurationMs int64`, arg 22.
        playable_duration_ms: i64 = 22,
        /// Go `AttachmentIndex int64`, arg 23.
        attachment_index: i64 = 23,
        /// Go `AccessibilitySummaryText int64`, arg 24.
        accessibility_summary_text: i64 = 24,
        /// Go `IsPreviewImage bool`, arg 25.
        is_preview_image: bool = 25,
        /// Go `OriginalFileHash string`, arg 26.
        original_file_hash: String = 26,
        /// Go `ThreadKey int64`, arg 27.
        thread_key: i64 = 27,
        /// Go `AttachmentType AttachmentType`, arg 29.
        attachment_type: AttachmentType = 29,
        /// Go `AttachmentMimeType string`, arg 30.
        attachment_mime_type: String = 30,
        /// Go `TimestampMs int64`, arg 31.
        timestamp_ms: i64 = 31,
        /// Go `MessageId string`, arg 32.
        message_id: String = 32,
        /// Go `OfflineAttachmentId string`, arg 33.
        offline_attachment_id: String = 33,
        /// Go `AttachmentFbid string`, arg 34.
        attachment_fbid: String = 34,
        /// Go `HasXma bool`, arg 35.
        has_xma: bool = 35,
        /// Go `XmaLayoutType int64`, arg 36.
        xma_layout_type: i64 = 36,
        /// Go `XmasTemplateType int64`, arg 37.
        xmas_template_type: i64 = 37,
        /// Go `TitleText string`, arg 38.
        title_text: String = 38,
        /// Go `SubtitleText string`, arg 39.
        subtitle_text: String = 39,
        /// Go `DescriptionText string`, arg 40.
        description_text: String = 40,
        /// Go `SourceText string`, arg 41.
        source_text: String = 41,
        /// Go `FaviconUrlExpirationTimestampMs int64`, arg 42.
        favicon_url_expiration_timestamp_ms: i64 = 42,
        /// Go `IsBorderless bool`, arg 44.
        is_borderless: bool = 44,
        /// Go `PreviewUrlLarge string`, arg 45.
        preview_url_large: String = 45,
        /// Go `SamplingFrequencyHz int64`, arg 46.
        sampling_frequency_hz: i64 = 46,
        /// Go `WaveformData string`, arg 47.
        waveform_data: String = 47,
        /// Go `AuthorityLevel int64`, arg 48.
        authority_level: i64 = 48,
    }
    /// Go: `LSInsertAttachmentItem` (table/attachments.go:443).
    LsInsertAttachmentItem {
        /// Go `AttachmentFbid string`, arg 0.
        attachment_fbid: String = 0,
        /// Go `AttachmentIndex int64`, arg 1.
        attachment_index: i64 = 1,
        /// Go `ThreadKey int64`, arg 2.
        thread_key: i64 = 2,
        /// Go `MessageId string`, arg 4.
        message_id: String = 4,
        /// Go `OriginalPageSenderId int64`, arg 7.
        original_page_sender_id: i64 = 7,
        /// Go `TitleText string`, arg 8.
        title_text: String = 8,
        /// Go `SubtitleText string`, arg 9.
        subtitle_text: String = 9,
        /// Go `PlayableUrl string`, arg 13.
        playable_url: String = 13,
        /// Go `PlayableUrlFallback string`, arg 14.
        playable_url_fallback: String = 14,
        /// Go `PlayableUrlExpirationTimestampMs int64`, arg 15.
        playable_url_expiration_timestamp_ms: i64 = 15,
        /// Go `PlayableUrlMimeType string`, arg 16.
        playable_url_mime_type: String = 16,
        /// Go `DashManifest string`, arg 17.
        dash_manifest: String = 17,
        /// Go `PreviewUrl string`, arg 18.
        preview_url: String = 18,
        /// Go `PreviewUrlFallback string`, arg 19.
        preview_url_fallback: String = 19,
        /// Go `PreviewUrlExpirationTimestampMs int64`, arg 20.
        preview_url_expiration_timestamp_ms: i64 = 20,
        /// Go `PreviewUrlMimeType string`, arg 21.
        preview_url_mime_type: String = 21,
        /// Go `PreviewWidth int64`, arg 22.
        preview_width: i64 = 22,
        /// Go `PreviewHeight int64`, arg 23.
        preview_height: i64 = 23,
        /// Go `ImageUrl string`, arg 24.
        image_url: String = 24,
        /// Go `DefaultCtaId int64`, arg 25.
        default_cta_id: i64 = 25,
        /// Go `DefaultCtaTitle string`, arg 26.
        default_cta_title: String = 26,
        /// Go `DefaultCtaType int64`, arg 27.
        default_cta_type: i64 = 27,
        /// Go `DefaultButtonType int64`, arg 29.
        default_button_type: i64 = 29,
        /// Go `DefaultActionUrl string`, arg 30.
        default_action_url: String = 30,
        /// Go `DefaultActionEnableExtensions bool`, arg 31.
        default_action_enable_extensions: bool = 31,
        /// Go `DefaultWebviewHeightRatio int64`, arg 33.
        default_webview_height_ratio: i64 = 33,
        /// Go `AttachmentCta1Id int64`, arg 35.
        attachment_cta1_id: i64 = 35,
        /// Go `Cta1Title string`, arg 36.
        cta1_title: String = 36,
        /// Go `Cta1IconType int64`, arg 37.
        cta1_icon_type: i64 = 37,
        /// Go `Cta1Type string`, arg 38.
        cta1_type: String = 38,
        /// Go `AttachmentCta2Id int64`, arg 40.
        attachment_cta2_id: i64 = 40,
        /// Go `Cta2Title string`, arg 41.
        cta2_title: String = 41,
        /// Go `Cta2IconType int64`, arg 42.
        cta2_icon_type: i64 = 42,
        /// Go `Cta2Type string`, arg 43.
        cta2_type: String = 43,
        /// Go `AttachmentCta3Id int64`, arg 45.
        attachment_cta3_id: i64 = 45,
        /// Go `Cta3Title string`, arg 46.
        cta3_title: String = 46,
        /// Go `Cta3IconType int64`, arg 47.
        cta3_icon_type: i64 = 47,
        /// Go `Cta3Type string`, arg 48.
        cta3_type: String = 48,
        /// Go `FaviconUrl string`, arg 49.
        favicon_url: String = 49,
        /// Go `FaviconUrlFallback string`, arg 50.
        favicon_url_fallback: String = 50,
        /// Go `FaviconUrlExpirationTimestampMs int64`, arg 51.
        favicon_url_expiration_timestamp_ms: i64 = 51,
        /// Go `PreviewUrlLarge string`, arg 52.
        preview_url_large: String = 52,
    }
    /// Go: `LSGetFirstAvailableAttachmentCTAID` (table/attachments.go:490).
    LsGetFirstAvailableAttachmentCtaid {
    }
    /// Go: `LSInsertAttachmentCta` (table/attachments.go:494).
    LsInsertAttachmentCta {
        /// Go `CtaId int64`, arg 0.
        cta_id: i64 = 0,
        /// Go `AttachmentFbid string`, arg 1.
        attachment_fbid: String = 1,
        /// Go `AttachmentIndex int64`, arg 2.
        attachment_index: i64 = 2,
        /// Go `ThreadKey int64`, arg 3.
        thread_key: i64 = 3,
        /// Go `MessageId string`, arg 5.
        message_id: String = 5,
        /// Go `Title string`, arg 6.
        title: String = 6,
        /// Go `Type_ string`, arg 7.
        type_: String = 7,
        /// Go `PlatformToken string`, arg 8.
        platform_token: String = 8,
        /// Go `ActionUrl string`, arg 9.
        action_url: String = 9,
        /// Go `NativeUrl string`, arg 10.
        native_url: String = 10,
        /// Go `UrlWebviewType int64`, arg 11.
        url_webview_type: i64 = 11,
        /// Go `ActionContentBlob string`, arg 12.
        action_content_blob: String = 12,
        /// Go `EnableExtensions bool`, arg 13.
        enable_extensions: bool = 13,
        /// Go `ExtensionHeightType int64`, arg 14.
        extension_height_type: i64 = 14,
        /// Go `TargetId int64`, arg 15.
        target_id: i64 = 15,
    }
    /// Go: `LSUpdateAttachmentItemCtaAtIndex` (table/attachments.go:514).
    LsUpdateAttachmentItemCtaAtIndex {
        /// Go `AttachmentFbid string`, arg 0.
        attachment_fbid: String = 0,
        /// Go `Unknown int64`, arg 1.
        unknown: i64 = 1,
        /// Go `AttachmentCtaId int64`, arg 2.
        attachment_cta_id: i64 = 2,
        /// Go `CtaTitle string`, arg 3.
        cta_title: String = 3,
        /// Go `CtaType string`, arg 4.
        cta_type: String = 4,
        /// Go `Index int64`, arg 5.
        index: i64 = 5,
    }
    /// Go: `LSUpdateAttachmentCtaAtIndexIgnoringAuthority` (table/attachments.go:525).
    LsUpdateAttachmentCtaAtIndexIgnoringAuthority {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
        /// Go `AttachmentFbid string`, arg 2.
        attachment_fbid: String = 2,
        /// Go `AttachmentCtaId int64`, arg 3.
        attachment_cta_id: i64 = 3,
        /// Go `CtaTitle string`, arg 4.
        cta_title: String = 4,
        /// Go `CtaType string`, arg 5.
        cta_type: String = 5,
        /// Go `Index int64`, arg 6.
        index: i64 = 6,
    }
    /// Go: `LSHasMatchingAttachmentCTA` (table/attachments.go:537).
    LsHasMatchingAttachmentCta {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `AttachmentFbid string`, arg 1.
        attachment_fbid: String = 1,
    }
    /// Go: `LSUpsertLiveLocationSharer` (table/attachments.go:544).
    LsUpsertLiveLocationSharer {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Sender int64`, arg 1.
        sender: i64 = 1,
        /// Go `Latitude float64`, arg 2.
        latitude: f64 = 2,
        /// Go `Longitude float64`, arg 3.
        longitude: f64 = 3,
        /// Go `StartTimestampMS int64`, arg 4.
        start_timestamp_ms: i64 = 4,
        /// Go `EndTimestampMS int64`, arg 5.
        end_timestamp_ms: i64 = 5,
    }
    /// Go: `LSDeleteLiveLocationSharer` (table/attachments.go:555).
    LsDeleteLiveLocationSharer {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `Sender int64`, arg 1.
        sender: i64 = 1,
    }
    /// Go: `LSUpdateSharedAlbumOnMessageRecall` (table/attachments.go:562).
    LsUpdateSharedAlbumOnMessageRecall {
        /// Go `ThreadKey int64`, arg 0.
        thread_key: i64 = 0,
        /// Go `MessageId string`, arg 1.
        message_id: String = 1,
    }
}
