// Ported from mautrix-meta's messagix (pkg/messagix/table/contacts.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSVerifyContactRowExists` (table/contacts.go:3).
    LsVerifyContactRowExists {
        /// Go `ContactId int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `ContactIdType ContactIDType`, arg 1.
        contact_id_type: ContactIdType = 1,
        /// Go `ProfilePictureUrl string`, arg 2.
        profile_picture_url: String = 2,
        /// Go `Name string`, arg 3.
        name: String = 3,
        /// Go `ContactType int64`, arg 4.
        contact_type: i64 = 4,
        /// Go `ProfilePictureFallbackUrl string`, arg 5.
        profile_picture_fallback_url: String = 5,
        /// Go `ProfilePictureUrlExpirationTimestampMs int64`, arg 6.
        profile_picture_url_expiration_timestamp_ms: i64 = 6,
        /// Go `UrlExpirationTimestampMs int64`, arg 7.
        url_expiration_timestamp_ms: i64 = 7,
        /// Go `NormalizedNameForSearch string`, arg 8.
        normalized_name_for_search: String = 8,
        /// Go `IsMemorialized bool`, arg 9.
        is_memorialized: bool = 9,
        /// Go `IsBlocked bool`, arg 10.
        is_blocked: bool = 10,
        /// Go `BlockedByViewerStatus int64`, arg 11.
        blocked_by_viewer_status: i64 = 11,
        /// Go `CanViewerMessage bool`, arg 12.
        can_viewer_message: bool = 12,
        /// Go `IsSelf bool`, arg 13.
        is_self: bool = 13,
        /// Go `AuthorityLevel int64`, arg 14.
        authority_level: i64 = 14,
        /// Go `Capabilities int64`, arg 15.
        capabilities: i64 = 15,
        /// Go `Capabilities2 int64`, arg 16.
        capabilities2: i64 = 16,
        /// Go `WorkForeignEntityType int64`, arg 17. TODO enum
        work_foreign_entity_type: i64 = 17,
        /// Go `Gender Gender`, arg 18.
        gender: Gender = 18,
        /// Go `ContactViewerRelationship ContactViewerRelationship`, arg 19.
        contact_viewer_relationship: ContactViewerRelationship = 19,
        /// Go `SecondaryName string`, arg 20.
        secondary_name: String = 20,
        /// Go `FirstName string`, arg 21.
        first_name: String = 21,
    }
    /// Go: `LSDeleteThenInsertContact` (table/contacts.go:44).
    LsDeleteThenInsertContact {
        /// Go `Id int64`, arg 0.
        id: i64 = 0,
        /// Go `ProfilePictureUrl string`, arg 2.
        profile_picture_url: String = 2,
        /// Go `ProfilePictureFallbackUrl string`, arg 3.
        profile_picture_fallback_url: String = 3,
        /// Go `ProfilePictureUrlExpirationTimestampMs int64`, arg 4.
        profile_picture_url_expiration_timestamp_ms: i64 = 4,
        /// Go `ProfilePictureLargeUrl string`, arg 5.
        profile_picture_large_url: String = 5,
        /// Go `ProfilePictureLargeFallbackUrl string`, arg 6.
        profile_picture_large_fallback_url: String = 6,
        /// Go `ProfilePictureLargeUrlExpirationTimestampMs int64`, arg 7.
        profile_picture_large_url_expiration_timestamp_ms: i64 = 7,
        /// Go `Name string`, arg 9.
        name: String = 9,
        /// Go `NormalizedNameForSearch string`, arg 10.
        normalized_name_for_search: String = 10,
        /// Go `IsMessengerUser bool`, arg 11.
        is_messenger_user: bool = 11,
        /// Go `IsMemorialized bool`, arg 12.
        is_memorialized: bool = 12,
        /// Go `BlockedByViewerStatus int64`, arg 14.
        blocked_by_viewer_status: i64 = 14,
        /// Go `Rank float64`, arg 17.
        rank: f64 = 17,
        /// Go `FirstName string`, arg 18.
        first_name: String = 18,
        /// Go `ContactType int64`, arg 19. TODO enum
        contact_type: i64 = 19,
        /// Go `ContactTypeExact int64`, arg 20. TODO enum
        contact_type_exact: i64 = 20,
        /// Go `AuthorityLevel int64`, arg 21.
        authority_level: i64 = 21,
        /// Go `MessengerCallLogThirdPartyId string`, arg 22.
        messenger_call_log_third_party_id: String = 22,
        /// Go `ProfileRingColor int64`, arg 23.
        profile_ring_color: i64 = 23,
        /// Go `RequiresMultiway bool`, arg 24.
        requires_multiway: bool = 24,
        /// Go `BlockedSinceTimestampMs int64`, arg 25.
        blocked_since_timestamp_ms: i64 = 25,
        /// Go `CanViewerMessage bool`, arg 26.
        can_viewer_message: bool = 26,
        /// Go `ProfileRingColorExpirationTimestampMs int64`, arg 27.
        profile_ring_color_expiration_timestamp_ms: i64 = 27,
        /// Go `PhoneNumber int64`, arg 28.
        phone_number: i64 = 28,
        /// Go `EmailAddress string`, arg 29.
        email_address: String = 29,
        /// Go `WorkCompanyId int64`, arg 30.
        work_company_id: i64 = 30,
        /// Go `WorkCompanyName string`, arg 31.
        work_company_name: String = 31,
        /// Go `WorkJobTitle string`, arg 32.
        work_job_title: String = 32,
        /// Go `NormalizedSearchTerms string`, arg 33.
        normalized_search_terms: String = 33,
        /// Go `DeviceContactId int64`, arg 34.
        device_contact_id: i64 = 34,
        /// Go `IsManagedByViewer bool`, arg 35.
        is_managed_by_viewer: bool = 35,
        /// Go `WorkForeignEntityType int64`, arg 36.
        work_foreign_entity_type: i64 = 36,
        /// Go `Capabilities int64`, arg 37.
        capabilities: i64 = 37,
        /// Go `Capabilities2 int64`, arg 38.
        capabilities2: i64 = 38,
        /// Go `ContactViewerRelationship ContactViewerRelationship`, arg 39.
        contact_viewer_relationship: ContactViewerRelationship = 39,
        /// Go `Gender Gender`, arg 40.
        gender: Gender = 40,
        /// Go `SecondaryName string`, arg 41.
        secondary_name: String = 41,
        /// Go `Username string`, arg 43.
        username: String = 43,
        /// Go `ContactReachabilityStatusType int64`, arg 44. TODO enum
        contact_reachability_status_type: i64 = 44,
        /// Go `RestrictionType int64`, arg 45. TODO enum
        restriction_type: i64 = 45,
        /// Go `WaConnectStatus int64`, arg 46.
        wa_connect_status: i64 = 46,
        /// Go `FbUnblockedSinceTimestampMs int64`, arg 47.
        fb_unblocked_since_timestamp_ms: i64 = 47,
        /// Go `PageType int64`, arg 48.
        page_type: i64 = 48,
    }
    /// Go: `LSDeleteThenInsertContactPresence` (table/contacts.go:114).
    LsDeleteThenInsertContactPresence {
        /// Go `ContactId int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `Status int64`, arg 1. make enum ?
        status: i64 = 1,
        /// Go `LastActiveTimestampMs int64`, arg 2.
        last_active_timestamp_ms: i64 = 2,
        /// Go `ExpirationTimestampMs int64`, arg 3.
        expiration_timestamp_ms: i64 = 3,
        /// Go `Capabilities int64`, arg 4.
        capabilities: i64 = 4,
        /// Go `PublishId string`, arg 5.
        publish_id: String = 5,
    }
    /// Go: `LSDeleteThenInsertIGContactInfo` (table/contacts.go:125).
    LsDeleteThenInsertIgContactInfo {
        /// Go `ContactId int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `IgId string`, arg 1.
        ig_id: String = 1,
        /// Go `LinkedFbid int64`, arg 2.
        linked_fbid: i64 = 2,
        /// Go `IgFollowStatus int64`, arg 4. TODO enum?
        ig_follow_status: i64 = 4,
        /// Go `VerificationStatus int64`, arg 5. TODO enum?
        verification_status: i64 = 5,
        /// Go `E2eeEligibility int64`, arg 6.
        e2ee_eligibility: i64 = 6,
        /// Go `SupportsE2eeSpamdStorage bool`, arg 7.
        supports_e2ee_spamd_storage: bool = 7,
    }
    /// Go: `LSVerifyContactParticipantExist` (table/contacts.go:137).
    LsVerifyContactParticipantExist {
        /// Go `ContactID int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `ThreadKey int64`, arg 1.
        thread_key: i64 = 1,
        /// Go `Name string`, arg 2.
        name: String = 2,
    }
    /// Go: `LSVerifyCommunityMemberContextualProfileExists` (table/contacts.go:145).
    LsVerifyCommunityMemberContextualProfileExists {
        /// Go `ContactID int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `CommunityID int64`, arg 1.
        community_id: i64 = 1,
    }
    /// Go: `LSInsertCommunityMember` (table/contacts.go:152).
    LsInsertCommunityMember {
        /// Go `CommunityID int64`, arg 0.
        community_id: i64 = 0,
        /// Go `ContactID int64`, arg 1.
        contact_id: i64 = 1,
        /// Go `Name string`, arg 2.
        name: String = 2,
        /// Go `ProfilePictureURL string`, arg 3.
        profile_picture_url: String = 3,
        /// Go `IsAdmin bool`, arg 4.
        is_admin: bool = 4,
        /// Go `IsBlocked bool`, arg 5.
        is_blocked: bool = 5,
        /// Go `ProfilePictureURLFallback string`, arg 6.
        profile_picture_url_fallback: String = 6,
        /// Go `ProfilePictureURLExpirationTimestampMS int64`, arg 7.
        profile_picture_url_expiration_timestamp_ms: i64 = 7,
        /// Go `FirstName string`, arg 8.
        first_name: String = 8,
        /// Go `IsModerator bool`, arg 9.
        is_moderator: bool = 9,
        /// Go `IsMuted bool`, arg 10.
        is_muted: bool = 10,
        /// Go `IsBlockedFromCommunity bool`, arg 11.
        is_blocked_from_community: bool = 11,
        /// Go `Source int64`, arg 12.
        source: i64 = 12,
        /// Go `Subtitle string`, arg 13.
        subtitle: String = 13,
        /// Go `IsEligibleForCMInvite bool`, arg 14.
        is_eligible_for_cm_invite: bool = 14,
        /// Go `Nickname string`, arg 15.
        nickname: String = 15,
        /// Go `ThreadRole int64`, arg 16.
        thread_role: i64 = 16,
        /// Go `ContactCapabilities int64`, arg 17.
        contact_capabilities: i64 = 17,
        /// Go `ThreadRoles int64`, arg 18.
        thread_roles: i64 = 18,
    }
    /// Go: `LSUpdateOrInsertCommunityMember` (table/contacts.go:176).
    LsUpdateOrInsertCommunityMember {
        /// Go `CommunityID int64`, arg 0.
        community_id: i64 = 0,
        /// Go `ContactID int64`, arg 1.
        contact_id: i64 = 1,
        /// Go `Name string`, arg 2.
        name: String = 2,
        /// Go `FirstName string`, arg 3.
        first_name: String = 3,
        /// Go `ProfilePictureURL string`, arg 4.
        profile_picture_url: String = 4,
        /// Go `ProfilePictureURLExpirationTimestampMS int64`, arg 5.
        profile_picture_url_expiration_timestamp_ms: i64 = 5,
        /// Go `ProfilePictureURLFallback string`, arg 6.
        profile_picture_url_fallback: String = 6,
        /// Go `IsBlocked bool`, arg 7.
        is_blocked: bool = 7,
        /// Go `IsAdmin bool`, arg 8.
        is_admin: bool = 8,
        /// Go `IsBlockedFromCommunity bool`, arg 9.
        is_blocked_from_community: bool = 9,
        /// Go `IsMuted bool`, arg 10.
        is_muted: bool = 10,
        /// Go `IsCommunityMember bool`, arg 11.
        is_community_member: bool = 11,
        /// Go `IsModerator bool`, arg 13.
        is_moderator: bool = 13,
        /// Go `FetchingInfoTaskID int64`, arg 14.
        fetching_info_task_id: i64 = 14,
        /// Go `AdminActions int64`, arg 15.
        admin_actions: i64 = 15,
        /// Go `Source int64`, arg 16.
        source: i64 = 16,
        /// Go `Nickname string`, arg 17.
        nickname: String = 17,
        /// Go `ContactCapabilities int64`, arg 18.
        contact_capabilities: i64 = 18,
        /// Go `ThreadRoles int64`, arg 19.
        thread_roles: i64 = 19,
    }
    /// Go: `LSUpsertCommunityMemberRanges` (table/contacts.go:200).
    LsUpsertCommunityMemberRanges {
        /// Go `CommunityID int64`, arg 0.
        community_id: i64 = 0,
        /// Go `HasMoreAfter bool`, arg 3.
        has_more_after: bool = 3,
        /// Go `IsLoadingAfter bool`, arg 4.
        is_loading_after: bool = 4,
        /// Go `NextPageCursor string`, arg 5.
        next_page_cursor: String = 5,
        /// Go `MaxName string`, arg 6.
        max_name: String = 6,
        /// Go `Source int64`, arg 7.
        source: i64 = 7,
    }
    /// Go: `LSResetUserBlockStatus` (table/contacts.go:212).
    LsResetUserBlockStatus {
        /// Go `ContactID int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `UserBlockAction int64`, arg 1.
        user_block_action: i64 = 1,
        /// Go `Success bool`, arg 2.
        success: bool = 2,
        /// Go `BlockedByViewerStatus *int64`, arg 3.
        blocked_by_viewer_status: Option<i64> = 3,
        /// Go `FbUnblockedSinceTimestampMs int64`, arg 4.
        fb_unblocked_since_timestamp_ms: i64 = 4,
    }
    /// Go: `LSUpdateCommunityMemberBlockStatus` (table/contacts.go:222).
    LsUpdateCommunityMemberBlockStatus {
        /// Go `ContactID int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `IsBlocked bool`, arg 1.
        is_blocked: bool = 1,
    }
    /// Go: `LSUpdatePublicChannelMemberBlockStatus` (table/contacts.go:229).
    LsUpdatePublicChannelMemberBlockStatus {
        /// Go `ContactID int64`, arg 0.
        contact_id: i64 = 0,
        /// Go `IsBlocked bool`, arg 1.
        is_blocked: bool = 1,
    }
}

impl LsVerifyContactRowExists {
    /// Go `GetUsername` (table/contacts.go:30): the secondary name.
    pub fn get_username(&self) -> &str {
        &self.secondary_name
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn get_avatar_url(&self) -> &str {
        &self.profile_picture_url
    }

    pub fn get_fbid(&self) -> i64 {
        self.contact_id
    }
}

impl LsDeleteThenInsertContact {
    /// Go `GetUsername` (table/contacts.go:95): the secondary name.
    pub fn get_username(&self) -> &str {
        &self.secondary_name
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// The large profile picture if present, else the normal one (table/contacts.go:103).
    pub fn get_avatar_url(&self) -> &str {
        if !self.profile_picture_large_url.is_empty() {
            &self.profile_picture_large_url
        } else {
            &self.profile_picture_url
        }
    }

    pub fn get_fbid(&self) -> i64 {
        self.id
    }
}
