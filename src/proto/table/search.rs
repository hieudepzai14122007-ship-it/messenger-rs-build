// Ported from mautrix-meta's messagix (pkg/messagix/table/search.go), AGPL-3.0-or-later.
// Row definitions generated from the Go structs: every field keeps the Go `index:"N"`
// argument position. See docs/LIGHTSPEED.md.

#[allow(unused_imports)]
use super::{LsValue, enums::*};

ls_rows! {
    /// Go: `LSUpdateSearchQueryStatus` (table/search.go:7).
    LsUpdateSearchQueryStatus {
        /// Go `Query string`, arg 0.
        query: String = 0,
        /// Go `Unknown int64`, arg 1.
        unknown: i64 = 1,
        /// Go `StatusSecondary int64`, arg 2.
        status_secondary: i64 = 2,
        /// Go `EndTimeMs int64`, arg 3.
        end_time_ms: i64 = 3,
        /// Go `ResultCount int64`, arg 4.
        result_count: i64 = 4,
    }
    /// Go: `LSInsertSearchResult` (table/search.go:17).
    LsInsertSearchResult {
        /// Go `Query string`, arg 0.
        query: String = 0,
        /// Go `ResultId string`, arg 1.
        result_id: String = 1,
        /// Go `GlobalIndex int64`, arg 2.
        global_index: i64 = 2,
        /// Go `Type_ SearchType`, arg 3.
        type_: SearchType = 3,
        /// Go `ThreadType ThreadType`, arg 4.
        thread_type: ThreadType = 4,
        /// Go `DisplayName string`, arg 5.
        display_name: String = 5,
        /// Go `ProfilePicUrl string`, arg 6.
        profile_pic_url: String = 6,
        /// Go `SecondaryProfilePicUrl string`, arg 7.
        secondary_profile_pic_url: String = 7,
        /// Go `ContextLine string`, arg 8.
        context_line: String = 8,
        /// Go `MessageId string`, arg 9.
        message_id: String = 9,
        /// Go `MessageTimestampMs int64`, arg 10.
        message_timestamp_ms: i64 = 10,
        /// Go `BlockedByViewerStatus int64`, arg 11.
        blocked_by_viewer_status: i64 = 11,
        /// Go `IsVerified bool`, arg 12.
        is_verified: bool = 12,
        /// Go `IsInteropEligible bool`, arg 13.
        is_interop_eligible: bool = 13,
        /// Go `RestrictionType int64`, arg 14.
        restriction_type: i64 = 14,
        /// Go `IsGroupsXacEligible bool`, arg 15.
        is_groups_xac_eligible: bool = 15,
        /// Go `IsInvitedToCmChannel bool`, arg 16.
        is_invited_to_cm_channel: bool = 16,
        /// Go `IsEligibleForCmInvite bool`, arg 17.
        is_eligible_for_cm_invite: bool = 17,
        /// Go `CanViewerMessage bool`, arg 18.
        can_viewer_message: bool = 18,
        /// Go `IsWaAddressable bool`, arg 19.
        is_wa_addressable: bool = 19,
        /// Go `WaEligibility int64`, arg 20.
        wa_eligibility: i64 = 20,
        /// Go `IsArmadilloTlcEligible bool`, arg 21.
        is_armadillo_tlc_eligible: bool = 21,
        /// Go `CommunityId int64`, arg 22.
        community_id: i64 = 22,
        /// Go `OtherUserId int64`, arg 23.
        other_user_id: i64 = 23,
        /// Go `ThreadJoinLinkHash int64`, arg 24.
        thread_join_link_hash: i64 = 24,
        /// Go `SupportsE2eeSpamdStorage bool`, arg 25.
        supports_e2ee_spamd_storage: bool = 25,
        /// Go `DefaultE2eeThreads bool`, arg 26.
        default_e2ee_threads: bool = 26,
        /// Go `IsRestrictedByViewer bool`, arg 27.
        is_restricted_by_viewer: bool = 27,
        /// Go `DefaultE2eeThreadOneToOne bool`, arg 28.
        default_e2ee_thread_one_to_one: bool = 28,
        /// Go `HasCutoverThread bool`, arg 29.
        has_cutover_thread: bool = 29,
        /// Go `IsViewerUnconnected bool`, arg 30.
        is_viewer_unconnected: bool = 30,
        /// Go `ResultIgid string`, arg 31.
        result_igid: String = 31,
        /// Go `SecondaryContextLine string`, arg 32.
        secondary_context_line: String = 32,
        /// Go `IsInstamadilloCutover bool`, arg 33.
        is_instamadillo_cutover: bool = 33,
        /// Go `IsDisappearingModeSettingOn bool`, arg 34.
        is_disappearing_mode_setting_on: bool = 34,
    }
    /// Go: `LSInsertSearchSection` (table/search.go:80).
    LsInsertSearchSection {
        /// Go `Query string`, arg 0.
        query: String = 0,
        /// Go `GlobalIndex int64`, arg 1.
        global_index: i64 = 1,
        /// Go `DisplayName string`, arg 2.
        display_name: String = 2,
        /// Go `AnalyticsName string`, arg 3.
        analytics_name: String = 3,
        /// Go `StartIndex int64`, arg 4.
        start_index: i64 = 4,
        /// Go `EndIndex int64`, arg 5.
        end_index: i64 = 5,
    }
}

impl LsInsertSearchResult {
    /// Always empty (table/search.go:57).
    pub fn get_username(&self) -> &str {
        ""
    }

    pub fn get_name(&self) -> &str {
        &self.display_name
    }

    pub fn get_avatar_url(&self) -> &str {
        &self.profile_pic_url
    }

    /// `other_user_id`, else the result id for 1:1 threads, else 0 (table/search.go:69).
    pub fn get_fbid(&self) -> i64 {
        if self.other_user_id != 0 {
            return self.other_user_id;
        }
        if self.thread_type.is_one_to_one() {
            return self.result_id.parse().unwrap_or(0);
        }
        0
    }
}
