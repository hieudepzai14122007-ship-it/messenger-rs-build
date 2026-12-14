// Ported from mautrix-meta's messagix (pkg/messagix/table/enums.go), AGPL-3.0-or-later.
//! Integer enums used by LS rows and request tasks.
//!
//! Go declares these as `type X int64` with constants; unknown values are legal, so each one is an
//! `i64` newtype with associated constants rather than a closed Rust enum. Constant names keep the
//! Go names; Go `iota` names with a type prefix (`AttachmentTypeImage`) drop the prefix
//! (`AttachmentType::IMAGE`).

use serde::{Deserialize, Serialize};

use super::{FromLsValue, LsValue};

macro_rules! ls_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$cmeta:meta])* $c:ident = $v:expr ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub i64);

        impl $name {
            $(
                $(#[$cmeta])*
                pub const $c: $name = $name($v);
            )*
        }

        impl From<i64> for $name {
            fn from(v: i64) -> Self {
                $name(v)
            }
        }

        impl From<$name> for i64 {
            fn from(v: $name) -> i64 {
                v.0
            }
        }

        /// Go kind int64: only an `I64` value is accepted.
        impl FromLsValue for $name {
            fn from_ls_value(v: LsValue) -> Result<Self, LsValue> {
                match v {
                    LsValue::I64(i) => Ok($name(i)),
                    other => Err(other),
                }
            }
        }
    };
}

ls_enum! {
    /// Go `PollEventType` (enums.go:3).
    PollEventType {
        /// Go `PollEventCreate`.
        CREATE = 1,
        /// Go `PollEventAddVotedOption`.
        ADD_VOTED_OPTION = 2,
        /// Go `PollEventAddOption`.
        ADD_OPTION = 3,
        /// Go `PollEventVote`.
        VOTE = 4,
        /// Go `PollEventMultipleUpdates`.
        MULTIPLE_UPDATES = 5,
    }
}

ls_enum! {
    /// Go `DisplayedContentTypes` (enums.go:13).
    DisplayedContentTypes {
        TEXT_MSG = 1,
    }
}

ls_enum! {
    /// Go `ContactIDType` (enums.go:19).
    ContactIdType {
        /// Go `UnknownContactIDType`.
        UNKNOWN = 0,
        /// Go `ContactIDTypeFBID`.
        FBID = 1,
        /// Go `ContactIDTypeSMSLocalID`.
        SMS_LOCAL_ID = 2,
    }
}

ls_enum! {
    /// Go `Gender` (enums.go:27).
    Gender {
        NOT_A_PERSON = 0,
        FEMALE_SINGULAR = 1,
        MALE_SINGULAR = 2,
        FEMALE_SINGULAR_GUESS = 3,
        MALE_SINGULAR_GUESS = 4,
        MIXED_UNKNOWN = 5,
        NEUTER_SINGULAR = 6,
        UNKNOWN_SINGULAR = 7,
        FEMALE_PLURAL = 8,
        MALE_PLURAL = 9,
        NEUTER_PLURAL = 10,
        UNKNOWN_PLURAL = 11,
    }
}

ls_enum! {
    /// Go `ContactViewerRelationship` (enums.go:44).
    ContactViewerRelationship {
        UNKNOWN_RELATIONSHIP = 0,
        NOT_CONTACT = 1,
        CONTACT_OF_VIEWER = 2,
        FACEBOOK_FRIEND = 3,
        SOFT_CONTACT = 4,
    }
}

ls_enum! {
    /// Go `ThreadSourceType` (enums.go:54).
    ThreadSourceType {
        /// communityFriendsDialog, pagesHomeFriendsDialog, mutualFriendsDialog, birthday,
        /// groupMembers, fundraiserSupportersList, memories, feedPoll, reactorList, friendsList,
        /// pagesPrivateReply, timeline, feedOrganicPost
        FB_FEED_ORGANIC_POST = 1572865,
        /// inboxPendingRequests
        MESSENGER_INBOX_PENDING_REQUESTS = 65546,
        /// fullscreenChat
        MESSENGER_COMMUNITY_MESSAGING_FULLSCREEN_CHAT = 2293762,
        /// sidebarGroupsList
        SIDEBAR_CONTACTS_GROUPS = 2228227,
        /// jewel
        JEWEL_THREAD_LIST = 2097153,
        /// shop
        MINI_SHOP_VIEW_MENU_BUTTON = 2818048,
        /// chatheadsOverflow
        CHATHEADS_OVERFLOW = 2162690,
        /// hovercard, feedDynamicHoverCard
        FB_FEED_DYNAMIC_HOVER_CARD = 1572868,
        /// search, messengerUniversalSearch
        MESSENGER_UNIVERSAL_SEARCH = 131072,
        /// story, storyAggregatedUsers, storySeenByList
        FB_STORY = 1310720,
        /// pageAboutCard
        FB_PAGE_ABOUT_CARD = 786433,
        /// inboxInThread
        MESSENGER_INBOX_IN_THREAD = 65537,
        /// notificationInThreadReply
        MESSENGER_NOTIFICATION_IN_THREAD_REPLY = 524289,
        /// archieve
        MESSENGER_ARCHIVED_THREADS = 2031616,
        /// storyViewerSheetRow
        FB_STORY_VIEWER_SHEET_ROW = 1310722,
        /// chatheadsNewMessage
        CHATHEADS_NEW_MESSAGE = 2162691,
        /// event
        FB_EVENT = 1703936,
        /// jewelSearch
        JEWEL_SEARCH = 2097154,
        /// inboxSpam, inboxThreadList, inboxRestricted
        MESSENGER_INBOX = 65536,
        /// jewelNewMessage
        JEWEL_NEW_MESSAGE = 2097155,
        /// pendingRequests
        MESSENGER_PENDING_REQUESTS_INBOX_THREAD_LIST = 327681,
        /// sidebarSearch
        SIDEBAR_CONTACTS_SEARCH = 2228226,
        /// inboxRemainingThreads
        MESSENGER_INBOX_REMAINING_THREADS = 65541,
        /// pagesHeader
        FB_PAGE_PROFILE_HEADER_MESSAGE_BUTTON = 786434,
        /// inboxRecentThreads
        MESSENGER_INBOX_RECENT_THREADS = 65540,
        /// chatheads
        CHATHEADS = 2162688,
        /// pageResponsivenessCard
        FB_PAGE_RESPONSIVENESS_CONTEXT_CARD = 786437,
        /// inboxSearch
        MESSENGER_INBOX_MESSAGE_SEARCH = 65542,
        /// jewelNestedFolder
        JEWEL_NESTED_FOLDER = 2097156,
        /// marketplace
        MARKETPLACE_SEND_MESSAGE = 1245186,
        /// feedOrganicPostViewAndMessage
        FB_FEED_ORGANIC_POST_VIEW_AND_MESSAGE = 1572866,
        /// adsCta
        CLICK_TO_MESSENGER_AD_SEND_MESSAGE_CTA = 589826,
        /// chatInThread
        MESSENGER_CHAT_IN_THREAD = 1966082,
        /// payments
        PAYMENTS = 655360,
        /// inboxFolder
        MESSENGER_INBOX_NESTED_FOLDER = 65539,
        /// inboxArchived
        MESSENGER_INBOX_ARCHIVED_THREADS = 65545,
        /// inboxActiveContacts
        MESSENGER_INBOX_ACTIVE_CONTACTS = 65547,
        /// sidebarContactsList
        SIDEBAR_CONTACTS_LIST = 2228225,
        /// sidebarCommunityChatsList
        SIDEBAR_CONTACTS_COMMUNITY_CHATS = 2228228,
        /// None
        UNKNOWN_THREAD_SOURCE_TYPE = 0,
    }
}

ls_enum! {
    /// Go `AttachmentType` (enums.go:139).
    AttachmentType {
        NONE = 0,
        STICKER = 1,
        IMAGE = 2,
        ANIMATED_IMAGE = 3,
        VIDEO = 4,
        AUDIO = 5,
        FILE = 6,
        XMA = 7,
        EPHEMERAL_IMAGE = 8,
        EPHEMERAL_VIDEO = 9,
        SELFIE_STICKER = 10,
        // 11 is unknown
        SOUND_BITE = 12,
        CATALOG_ITEM = 13,
        POWER_UP = 14,
        THIRD_PARTY_STICKER = 15,
    }
}

ls_enum! {
    /// Go `SendType` (enums.go:160).
    SendType {
        UNKNOWN_SEND_TYPE = 0,
        TEXT = 1,
        STICKER = 2,
        MEDIA = 3,
        FORWARD = 5,
        EXTERNAL_MEDIA = 7,
    }
}

ls_enum! {
    /// Go `InitiatingSource` (enums.go:171).
    InitiatingSource {
        FACEBOOK_CHAT = 0,
        FACEBOOK_INBOX = 1,
        ROOMS_SIDE_CHAT = 2,
        FACEBOOK_FULLSCREEN = 3,
    }
}

ls_enum! {
    /// Go `MessageUnsendabilityStatus` (enums.go:180).
    MessageUnsendabilityStatus {
        CAN_UNSEND = 0,
        DENY_LOG_MESSAGE = 1,
        DENY_TOMBSTONE_MESSAGE = 2,
        DENY_FOR_NON_SENDER = 3,
        DENY_P2P_PAYMENT = 4,
        DENY_STORY_REACTION = 5,
        DENY_BLOB_ATTACHMENT = 6,
        DENY_MESSAGE_NOT_FOUND = 7,
        DENY_MESSAGE_INSTAGRAM_DIRECT_WRITE_RESTRICTION = 8,
    }
}

ls_enum! {
    /// Go `AppState` (enums.go:194).
    AppState {
        /// not active
        BACKGROUND = 0,
        /// active
        FOREGROUND = 1,
    }
}

ls_enum! {
    /// Go `ReactionStyle` (enums.go:201).
    ReactionStyle {
        UNKNOWN_REACTION_STYLE = 0,
        BASIC_SUPER_REACT_ANIMATION = 1,
    }
}

ls_enum! {
    /// Go `RestrictionType` (enums.go:208).
    RestrictionType {
        NONE = 0,
        DATA_PRIVACY = 1,
        ENCRYPTED_THREAD = 2,
    }
}

ls_enum! {
    /// Go `SearchType` (enums.go:216).
    SearchType {
        UNKNOWN = 0,
        CONTACT = 1,
        NON_CONTACT = 2,
        GROUP = 3,
        PAGE = 4,
        INTEGRATED_MESSAGE_SEARCH_THREAD = 5,
        IG_CONTACT_FOLLOWING = 6,
        IG_CONTACT_NON_FOLLOWING = 7,
        IG_NON_CONTACT_FOLLOWING = 8,
        IG_NON_CONTACT_NON_FOLLOWING = 9,
        IG_BUSINESS = 10,
        TAM_CONTACT = 11,
        TAM_THREAD = 12,
        COMMUNITY_MESSAGING_THREAD = 13,
        PUBLIC_CHANNEL = 14,
        SECTION_HEADER = 15,
        AI_BOT = 16,
        COMMUNITY = 17,
        MEDIA = 18,
        ATTACHMENT = 19,
        LINK = 20,
        LOCATION = 21,
    }
}

ls_enum! {
    /// Go `ThreadType` (enums.go:243).
    ThreadType {
        UNKNOWN_THREAD_TYPE = 0,
        ONE_TO_ONE = 1,
        GROUP_THREAD = 2,
        ROOM = 3,
        MONTAGE = 4,
        MARKETPLACE = 5,
        FOLDER = 6,
        TINCAN_ONE_TO_ONE = 7,
        TINCAN_GROUP_DISAPPEARING = 8,
        CARRIER_MESSAGING_ONE_TO_ONE = 10,
        CARRIER_MESSAGING_GROUP = 11,
        TINCAN_ONE_TO_ONE_DISAPPEARING = 13,
        PAGE_FOLLOW_UP = 14,
        ENCRYPTED_OVER_WA_ONE_TO_ONE = 15,
        ENCRYPTED_OVER_WA_GROUP = 16,
        COMMUNITY_FOLDER = 17,
        COMMUNITY_GROUP = 18,
        COMMUNITY_GROUP_UNJOINED = 19,
        COMMUNITY_CHANNEL_CATEGORY = 20,
        COMMUNITY_PRIVATE_HIDDEN_JOINED_THREAD = 21,
        COMMUNITY_PRIVATE_HIDDEN_UNJOINED_THREAD = 22,
        COMMUNITY_BROADCAST_JOINED_THREAD = 23,
        COMMUNITY_BROADCAST_UNJOINED_THREAD = 24,
        COMMUNITY_GROUP_INVITED_UNJOINED = 25,
        COMMUNITY_SUB_THREAD = 26,
        PINNED = 101,
        LWG = 102,
        DISCOVERABLE_PUBLIC_CHAT = 150,
        DISCOVERABLE_PUBLIC_CHAT_UNJOINED = 151,
        DISCOVERABLE_PUBLIC_BROADCAST_CHAT = 152,
        DISCOVERABLE_PUBLIC_BROADCAST_CHAT_UNJOINED = 153,
        DISCOVERABLE_PUBLIC_CHAT_V2 = 154,
        DISCOVERABLE_PUBLIC_CHAT_V2_UNJOINED = 155,
        XAC_GROUP = 200,
        AI_BOT = 201,
    }
}

impl ThreadType {
    /// Go `IsOneToOne` (enums.go:245).
    pub fn is_one_to_one(self) -> bool {
        matches!(
            self,
            ThreadType::ONE_TO_ONE
                | ThreadType::TINCAN_ONE_TO_ONE
                | ThreadType::CARRIER_MESSAGING_ONE_TO_ONE
                | ThreadType::TINCAN_ONE_TO_ONE_DISAPPEARING
                | ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE
                | ThreadType::AI_BOT
        )
    }

    /// Go `IsWhatsApp` (enums.go:254).
    pub fn is_whatsapp(self) -> bool {
        matches!(
            self,
            ThreadType::ENCRYPTED_OVER_WA_GROUP | ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE
        )
    }
}

ls_enum! {
    /// Go `FolderType` (enums.go:301).
    FolderType {
        INBOX = 0,
        PENDING = 1,
        OTHER = 2,
        SPAM = 3,
        ARCHIVED = 4,
        HIDDEN = 5,
    }
}

ls_enum! {
    /// Go `ThreadBumpStatus` (enums.go:312).
    ThreadBumpStatus {
        UNKNOWN_BUMP_STATUS = 0,
        ACTIVITY_AND_READ = 1,
        ACTIVITY = 2,
        ACTIVITY_AND_READ_2 = 3,
    }
}

ls_enum! {
    /// Go `ReplySourceTypeV2` (enums.go:321).
    ReplySourceTypeV2 {
        NONE = 0,
        MESSAGE = 1,
        STORY = 2,
        FORWARD = 3,
        FB_STORY_SHARE = 4,
        IG_STORY_SHARE = 5,
        STORY_BASE64_ENCODED = 6,
        LIGHTWEIGHT_STATUS = 7,
        CLOSE_FRIENDS = 8,
        XMA = 9,
        IG_NOTE = 10,
        CLOSE_FRIENDS_NOTE_REPLY = 11,
        LIGHTWEIGHT_STATUS_REACTION = 12,
        FB_FEED_POST = 13,
        HIGHLIGHTS_TAB_POST_REPLY = 14,
        HIGHLIGHTS_TAB_LOCAL_EVENT_REPLY = 15,
        SHARED_ALBUM = 16,
        AVATAR_DETAIL = 17,
    }
}

ls_enum! {
    /// Go `EphemeralMediaViewMode` (enums.go:344).
    EphemeralMediaViewMode {
        /// Go `EphemeralMediaViewOnce`.
        VIEW_ONCE = 0,
        /// Go `EphemeralMediaReplayable`.
        REPLAYABLE = 1,
        /// Go `EphemeralMediaPermanent`.
        PERMANENT = 2,
    }
}

ls_enum! {
    /// Go `EphemeralMediaState` (enums.go:352).
    EphemeralMediaState {
        PERMANENT = 0,
        UNSEEN = 1,
        SEEN = 2,
        REPLAYED = 3,
        EXPIRED = 4,
    }
}

ls_enum! {
    /// Go `SyncStatus` (enums.go:362).
    SyncStatus {
        /// Go `SyncStatusResync`.
        RESYNC = 3,
    }
}
