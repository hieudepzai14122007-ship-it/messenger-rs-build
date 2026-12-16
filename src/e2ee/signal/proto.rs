//! Protobuf structures of the Signal protocol, written by hand with `prost`.
//!
//! Field numbers and types copy `WhisperTextProtocol.proto` (what goes on the
//! wire) and `LocalStorageProtocol.proto` (how records are persisted) from
//! libsignal-protocol-go (GPL-3.0), which took them from libsignal-protocol-c.
//! Everything is proto2 `optional`, so presence is kept: a counter of 0 is still
//! written, like the Go code does.

/// The body of a normal ("msg") message, between the version byte and the MAC.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SignalMessage {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub ratchet_key: Option<Vec<u8>>,
    #[prost(uint32, optional, tag = "2")]
    pub counter: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub previous_counter: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub ciphertext: Option<Vec<u8>>,
}

/// The body of a session-starting ("pkmsg") message, after the version byte.
#[derive(Clone, PartialEq, prost::Message)]
pub struct PreKeySignalMessage {
    #[prost(uint32, optional, tag = "5")]
    pub registration_id: Option<u32>,
    #[prost(uint32, optional, tag = "1")]
    pub pre_key_id: Option<u32>,
    #[prost(uint32, optional, tag = "6")]
    pub signed_pre_key_id: Option<u32>,
    /// Post-quantum fields of newer Signal versions; WhatsApp does not use them
    /// and they are ignored, as in Go.
    #[prost(uint32, optional, tag = "7")]
    pub kyber_pre_key_id: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub base_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub identity_key: Option<Vec<u8>>,
    /// A complete serialized `SignalMessage` (version byte, body and MAC).
    #[prost(bytes = "vec", optional, tag = "4")]
    pub message: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "8")]
    pub kyber_ciphertext: Option<Vec<u8>>,
}

/// The body of a group ("skmsg") message, between the version byte and the
/// signature.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SenderKeyMessage {
    #[prost(uint32, optional, tag = "1")]
    pub id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub iteration: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub ciphertext: Option<Vec<u8>>,
}

/// The body of a sender key distribution message, after the version byte.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SenderKeyDistributionMessage {
    #[prost(uint32, optional, tag = "1")]
    pub id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub iteration: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub chain_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub signing_key: Option<Vec<u8>>,
}

/// One session state (`SessionStructure` in LocalStorageProtocol.proto).
#[derive(Clone, PartialEq, prost::Message)]
pub struct SessionStructure {
    #[prost(uint32, optional, tag = "1")]
    pub session_version: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub local_identity_public: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub remote_identity_public: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub root_key: Option<Vec<u8>>,
    #[prost(uint32, optional, tag = "5")]
    pub previous_counter: Option<u32>,
    #[prost(message, optional, tag = "6")]
    pub sender_chain: Option<session_structure::Chain>,
    #[prost(message, repeated, tag = "7")]
    pub receiver_chains: Vec<session_structure::Chain>,
    #[prost(message, optional, tag = "8")]
    pub pending_key_exchange: Option<session_structure::PendingKeyExchange>,
    #[prost(message, optional, tag = "9")]
    pub pending_pre_key: Option<session_structure::PendingPreKey>,
    #[prost(uint32, optional, tag = "10")]
    pub remote_registration_id: Option<u32>,
    #[prost(uint32, optional, tag = "11")]
    pub local_registration_id: Option<u32>,
    #[prost(bool, optional, tag = "12")]
    pub needs_refresh: Option<bool>,
    #[prost(bytes = "vec", optional, tag = "13")]
    pub alice_base_key: Option<Vec<u8>>,
}

/// Nested messages of [`SessionStructure`].
pub mod session_structure {
    /// A sending or receiving chain of the double ratchet.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Chain {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub sender_ratchet_key: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub sender_ratchet_key_private: Option<Vec<u8>>,
        #[prost(message, optional, tag = "3")]
        pub chain_key: Option<chain::ChainKey>,
        #[prost(message, repeated, tag = "4")]
        pub message_keys: Vec<chain::MessageKey>,
    }

    /// Nested messages of [`Chain`].
    pub mod chain {
        #[derive(Clone, PartialEq, prost::Message)]
        pub struct ChainKey {
            #[prost(uint32, optional, tag = "1")]
            pub index: Option<u32>,
            #[prost(bytes = "vec", optional, tag = "2")]
            pub key: Option<Vec<u8>>,
        }

        /// The keys of a skipped message, kept until it arrives.
        #[derive(Clone, PartialEq, prost::Message)]
        pub struct MessageKey {
            #[prost(uint32, optional, tag = "1")]
            pub index: Option<u32>,
            #[prost(bytes = "vec", optional, tag = "2")]
            pub cipher_key: Option<Vec<u8>>,
            #[prost(bytes = "vec", optional, tag = "3")]
            pub mac_key: Option<Vec<u8>>,
            #[prost(bytes = "vec", optional, tag = "4")]
            pub iv: Option<Vec<u8>>,
        }
    }

    /// Key exchange messages are not used by WhatsApp; the structure is kept so
    /// records written by other implementations still parse.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct PendingKeyExchange {
        #[prost(uint32, optional, tag = "1")]
        pub sequence: Option<u32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub local_base_key: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "3")]
        pub local_base_key_private: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "4")]
        pub local_ratchet_key: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "5")]
        pub local_ratchet_key_private: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "7")]
        pub local_identity_key: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "8")]
        pub local_identity_key_private: Option<Vec<u8>>,
    }

    /// The prekeys used to start a session we have not heard back on yet.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct PendingPreKey {
        #[prost(uint32, optional, tag = "1")]
        pub pre_key_id: Option<u32>,
        /// Signed (`int32`) in the .proto file, although ids are unsigned.
        #[prost(int32, optional, tag = "3")]
        pub signed_pre_key_id: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub base_key: Option<Vec<u8>>,
    }
}

/// A session record: the current state and the archived ones.
#[derive(Clone, PartialEq, prost::Message)]
pub struct RecordStructure {
    #[prost(message, optional, tag = "1")]
    pub current_session: Option<SessionStructure>,
    #[prost(message, repeated, tag = "2")]
    pub previous_sessions: Vec<SessionStructure>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PreKeyRecordStructure {
    #[prost(uint32, optional, tag = "1")]
    pub id: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub public_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub private_key: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SignedPreKeyRecordStructure {
    #[prost(uint32, optional, tag = "1")]
    pub id: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub public_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub private_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub signature: Option<Vec<u8>>,
    #[prost(fixed64, optional, tag = "5")]
    pub timestamp: Option<u64>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct IdentityKeyPairStructure {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub public_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub private_key: Option<Vec<u8>>,
}

/// One sender key chain of a group member.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SenderKeyStateStructure {
    #[prost(uint32, optional, tag = "1")]
    pub sender_key_id: Option<u32>,
    #[prost(message, optional, tag = "2")]
    pub sender_chain_key: Option<sender_key_state_structure::SenderChainKey>,
    #[prost(message, optional, tag = "3")]
    pub sender_signing_key: Option<sender_key_state_structure::SenderSigningKey>,
    #[prost(message, repeated, tag = "4")]
    pub sender_message_keys: Vec<sender_key_state_structure::SenderMessageKey>,
}

/// Nested messages of [`SenderKeyStateStructure`].
pub mod sender_key_state_structure {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SenderChainKey {
        #[prost(uint32, optional, tag = "1")]
        pub iteration: Option<u32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub seed: Option<Vec<u8>>,
    }

    /// A skipped group message key, stored as its seed.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SenderMessageKey {
        #[prost(uint32, optional, tag = "1")]
        pub iteration: Option<u32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub seed: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SenderSigningKey {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub public: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub private: Option<Vec<u8>>,
    }
}

/// All the sender key chains we know for one (group, sender) pair.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SenderKeyRecordStructure {
    #[prost(message, repeated, tag = "1")]
    pub sender_key_states: Vec<SenderKeyStateStructure>,
}
