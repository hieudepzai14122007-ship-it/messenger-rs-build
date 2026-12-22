//! Protobuf messages of the encrypted-chat protocol, written by hand with
//! `prost` derives instead of generated from `.proto` files (no build script,
//! no `protoc`). Field numbers and types follow the schemas whatsmeow ships
//! (MPL-2.0); only the fields this client reads or writes are declared, and
//! prost skips the rest when decoding.

/// `WAWebProtobufsWa6`: the Noise handshake and the login payload.
pub mod wa6 {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HandshakeMessage {
        #[prost(message, optional, tag = "2")]
        pub client_hello: Option<ClientHello>,
        #[prost(message, optional, tag = "3")]
        pub server_hello: Option<ServerHello>,
        #[prost(message, optional, tag = "4")]
        pub client_finish: Option<ClientFinish>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ClientHello {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub ephemeral: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub r#static: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "3")]
        pub payload: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ServerHello {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub ephemeral: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub r#static: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "3")]
        pub payload: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ClientFinish {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub r#static: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub payload: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ClientPayload {
        #[prost(uint64, optional, tag = "1")]
        pub username: Option<u64>,
        #[prost(bool, optional, tag = "3")]
        pub passive: Option<bool>,
        #[prost(message, optional, tag = "5")]
        pub user_agent: Option<UserAgent>,
        #[prost(enumeration = "ConnectType", optional, tag = "12")]
        pub connect_type: Option<i32>,
        #[prost(enumeration = "ConnectReason", optional, tag = "13")]
        pub connect_reason: Option<i32>,
        #[prost(uint32, optional, tag = "18")]
        pub device: Option<u32>,
        #[prost(enumeration = "Product", optional, tag = "20")]
        pub product: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "21")]
        pub fb_cat: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "22")]
        pub fb_user_agent: Option<Vec<u8>>,
        #[prost(bool, optional, tag = "33")]
        pub pull: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct UserAgent {
        #[prost(enumeration = "Platform", optional, tag = "1")]
        pub platform: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub app_version: Option<AppVersion>,
        #[prost(string, optional, tag = "3")]
        pub mcc: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub mnc: Option<String>,
        #[prost(string, optional, tag = "5")]
        pub os_version: Option<String>,
        #[prost(string, optional, tag = "6")]
        pub manufacturer: Option<String>,
        #[prost(string, optional, tag = "7")]
        pub device: Option<String>,
        #[prost(string, optional, tag = "8")]
        pub os_build_number: Option<String>,
        #[prost(enumeration = "ReleaseChannel", optional, tag = "10")]
        pub release_channel: Option<i32>,
        #[prost(string, optional, tag = "11")]
        pub locale_language_iso_639_1: Option<String>,
        #[prost(string, optional, tag = "12")]
        pub locale_country_iso_3166_1_alpha_2: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AppVersion {
        #[prost(uint32, optional, tag = "1")]
        pub primary: Option<u32>,
        #[prost(uint32, optional, tag = "2")]
        pub secondary: Option<u32>,
        #[prost(uint32, optional, tag = "3")]
        pub tertiary: Option<u32>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
    #[repr(i32)]
    pub enum Product {
        Whatsapp = 0,
        Messenger = 1,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
    #[repr(i32)]
    pub enum ConnectType {
        CellularUnknown = 0,
        WifiUnknown = 1,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
    #[repr(i32)]
    pub enum ConnectReason {
        Push = 0,
        UserActivated = 1,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
    #[repr(i32)]
    pub enum Platform {
        Web = 14,
        BlueWeb = 32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
    #[repr(i32)]
    pub enum ReleaseChannel {
        Release = 0,
    }
}

/// `WACert`: the certificate chain the server proves its static key with.
pub mod cert {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct CertChain {
        #[prost(message, optional, tag = "1")]
        pub leaf: Option<NoiseCertificate>,
        #[prost(message, optional, tag = "2")]
        pub intermediate: Option<NoiseCertificate>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct NoiseCertificate {
        /// Serialized [`Details`]; the signature covers these exact bytes.
        #[prost(bytes = "vec", optional, tag = "1")]
        pub details: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub signature: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Details {
        #[prost(uint32, optional, tag = "1")]
        pub serial: Option<u32>,
        #[prost(uint32, optional, tag = "2")]
        pub issuer_serial: Option<u32>,
        #[prost(bytes = "vec", optional, tag = "3")]
        pub key: Option<Vec<u8>>,
        #[prost(uint64, optional, tag = "4")]
        pub not_before: Option<u64>,
        #[prost(uint64, optional, tag = "5")]
        pub not_after: Option<u64>,
    }
}

/// `WACommon`: pieces shared by the message layers.
pub mod common {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MessageKey {
        #[prost(string, optional, tag = "1")]
        pub remote_jid: Option<String>,
        #[prost(bool, optional, tag = "2")]
        pub from_me: Option<bool>,
        #[prost(string, optional, tag = "3")]
        pub id: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub participant: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MessageText {
        #[prost(string, optional, tag = "1")]
        pub text: Option<String>,
        #[prost(string, repeated, tag = "2")]
        pub mentioned_jid: Vec<String>,
    }

    /// A nested message serialized to bytes, with the version of its schema.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SubProtocol {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub payload: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "2")]
        pub version: Option<i32>,
    }

    impl SubProtocol {
        pub fn wrap(message: &impl prost::Message, version: i32) -> Self {
            Self {
                payload: Some(message.encode_to_vec()),
                version: Some(version),
            }
        }

        pub fn decode<M: prost::Message + Default>(&self) -> Result<M, prost::DecodeError> {
            M::decode(self.payload.as_deref().unwrap_or_default())
        }
    }
}

/// `WAMsgTransport`: the outer layer of every decrypted message.
pub mod transport {
    use super::common::SubProtocol;

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MessageTransport {
        #[prost(message, optional, tag = "1")]
        pub payload: Option<Payload>,
        #[prost(message, optional, tag = "2")]
        pub protocol: Option<Protocol>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Payload {
        /// A serialized `MessageApplication` (version 2).
        #[prost(message, optional, tag = "1")]
        pub application_payload: Option<SubProtocol>,
        #[prost(int32, optional, tag = "3")]
        pub future_proof: Option<i32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Protocol {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<Integral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<Ancillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Integral {
        /// Random padding, so the ciphertext length hides the text length.
        #[prost(bytes = "vec", optional, tag = "1")]
        pub padding: Option<Vec<u8>>,
        /// Set on the copy sent to the sender's own other devices.
        #[prost(message, optional, tag = "2")]
        pub dsm: Option<DeviceSentMessage>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct DeviceSentMessage {
        #[prost(string, optional, tag = "1")]
        pub destination_jid: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub phash: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Ancillary {
        #[prost(message, optional, tag = "2")]
        pub skdm: Option<SenderKeyDistribution>,
        #[prost(message, optional, tag = "3")]
        pub device_list_metadata: Option<DeviceListMetadata>,
        #[prost(message, optional, tag = "5")]
        pub backup_directive: Option<BackupDirective>,
    }

    /// Tells the encrypted backup to keep (or drop) a copy of the message.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct BackupDirective {
        #[prost(string, optional, tag = "1")]
        pub message_id: Option<String>,
        /// `BackupDirective.ActionType`: 1 = UPSERT.
        #[prost(int32, optional, tag = "2")]
        pub action_type: Option<i32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SenderKeyDistribution {
        #[prost(string, optional, tag = "1")]
        pub group_id: Option<String>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub axolotl_sender_key_distribution_message: Option<Vec<u8>>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct DeviceListMetadata {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub sender_key_hash: Option<Vec<u8>>,
        #[prost(uint64, optional, tag = "2")]
        pub sender_timestamp: Option<u64>,
        #[prost(bytes = "vec", optional, tag = "8")]
        pub recipient_key_hash: Option<Vec<u8>>,
        #[prost(uint64, optional, tag = "9")]
        pub recipient_timestamp: Option<u64>,
    }
}

/// `WAMsgApplication`: which kind of message this is, plus reply and franking data.
pub mod application {
    use super::common::SubProtocol;

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MessageApplication {
        #[prost(message, optional, tag = "1")]
        pub payload: Option<Payload>,
        #[prost(message, optional, tag = "2")]
        pub metadata: Option<Metadata>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Payload {
        #[prost(oneof = "Content", tags = "4")]
        pub content: Option<Content>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Content {
        #[prost(message, tag = "4")]
        SubProtocol(SubProtocolPayload),
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SubProtocolPayload {
        #[prost(int32, optional, tag = "1")]
        pub future_proof: Option<i32>,
        #[prost(oneof = "SubProtocolKind", tags = "2, 5, 7")]
        pub sub_protocol: Option<SubProtocolKind>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum SubProtocolKind {
        /// A serialized `ConsumerApplication` (version 1): text, media, reactions, edits.
        #[prost(message, tag = "2")]
        ConsumerMessage(SubProtocol),
        /// Device-to-device housekeeping (`MultiDevice`).
        #[prost(message, tag = "5")]
        MultiDevice(SubProtocol),
        /// Messenger-specific content (`ArmadilloApplication`).
        #[prost(message, tag = "7")]
        Armadillo(SubProtocol),
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Metadata {
        #[prost(bytes = "vec", optional, tag = "8")]
        pub franking_key: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "9")]
        pub franking_version: Option<i32>,
        #[prost(message, optional, tag = "10")]
        pub quoted_message: Option<QuotedMessage>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct QuotedMessage {
        #[prost(string, optional, tag = "1")]
        pub stanza_id: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub remote_jid: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub participant: Option<String>,
        #[prost(message, optional, tag = "4")]
        pub payload: Option<Payload>,
    }
}

/// `WAArmadilloApplication`: Messenger's own messages. Only whether one is
/// something to show is read.
pub mod armadillo {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Armadillo {
        #[prost(message, optional, tag = "1")]
        pub payload: Option<Payload>,
    }

    /// The other kinds of payload (chat actions, backup secrets) are skipped.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Payload {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub content: Option<Vec<u8>>,
    }
}

/// `WAConsumerApplication`: what a person wrote or sent.
/// `waMediaTransport`: where an uploaded, encrypted file is and how to open it.
pub mod media {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MediaTransport {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<MediaIntegral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<MediaAncillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MediaIntegral {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub file_sha256: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub media_key: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "3")]
        pub file_enc_sha256: Option<Vec<u8>>,
        #[prost(string, optional, tag = "4")]
        pub direct_path: Option<String>,
        #[prost(int64, optional, tag = "5")]
        pub media_key_timestamp: Option<i64>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MediaAncillary {
        #[prost(uint64, optional, tag = "1")]
        pub file_length: Option<u64>,
        #[prost(string, optional, tag = "2")]
        pub mimetype: Option<String>,
        #[prost(message, optional, tag = "3")]
        pub thumbnail: Option<Thumbnail>,
        #[prost(string, optional, tag = "4")]
        pub object_id: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Thumbnail {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub jpeg_thumbnail: Option<Vec<u8>>,
        /// A thumbnail uploaded as a file of its own (videos).
        #[prost(message, optional, tag = "2")]
        pub downloadable: Option<DownloadableThumbnail>,
        #[prost(uint32, optional, tag = "3")]
        pub thumbnail_width: Option<u32>,
        #[prost(uint32, optional, tag = "4")]
        pub thumbnail_height: Option<u32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct DownloadableThumbnail {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub file_sha256: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub file_enc_sha256: Option<Vec<u8>>,
        #[prost(string, optional, tag = "3")]
        pub direct_path: Option<String>,
        #[prost(bytes = "vec", optional, tag = "4")]
        pub media_key: Option<Vec<u8>>,
        #[prost(int64, optional, tag = "5")]
        pub media_key_timestamp: Option<i64>,
        #[prost(string, optional, tag = "6")]
        pub object_id: Option<String>,
    }

    /// The `integral` every media transport starts with (field 1: the
    /// `WAMediaTransport`), for reading any of them.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AnyIntegral {
        #[prost(message, optional, tag = "1")]
        pub transport: Option<MediaTransport>,
    }

    /// `VideoTransport`, carried in a consumer `VideoMessage`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VideoTransport {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<AnyIntegral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<VideoAncillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VideoAncillary {
        #[prost(uint32, optional, tag = "1")]
        pub seconds: Option<u32>,
        #[prost(bool, optional, tag = "3")]
        pub gif_playback: Option<bool>,
        #[prost(uint32, optional, tag = "4")]
        pub height: Option<u32>,
        #[prost(uint32, optional, tag = "5")]
        pub width: Option<u32>,
        #[prost(bytes = "vec", optional, tag = "6")]
        pub sidecar: Option<Vec<u8>>,
        #[prost(bool, optional, tag = "9")]
        pub is_hd: Option<bool>,
    }

    /// `AudioTransport`, carried in a consumer `AudioMessage`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AudioTransport {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<AnyIntegral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<AudioAncillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AudioAncillary {
        #[prost(uint32, optional, tag = "1")]
        pub seconds: Option<u32>,
        #[prost(bytes = "vec", optional, tag = "4")]
        pub waveform: Option<Vec<u8>>,
    }

    /// `DocumentTransport`, carried in a consumer `DocumentMessage`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct DocumentTransport {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<AnyIntegral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<DocumentAncillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct DocumentAncillary {
        #[prost(uint32, optional, tag = "1")]
        pub page_count: Option<u32>,
    }

    /// `StickerTransport`, carried in a consumer `StickerMessage`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct StickerTransport {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<AnyIntegral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<StickerAncillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct StickerAncillary {
        #[prost(uint32, optional, tag = "2")]
        pub height: Option<u32>,
        #[prost(uint32, optional, tag = "3")]
        pub width: Option<u32>,
    }

    /// `ImageTransport`, carried (serialized) in a consumer `ImageMessage`.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ImageTransport {
        #[prost(message, optional, tag = "1")]
        pub integral: Option<ImageIntegral>,
        #[prost(message, optional, tag = "2")]
        pub ancillary: Option<ImageAncillary>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ImageIntegral {
        #[prost(message, optional, tag = "1")]
        pub transport: Option<MediaTransport>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ImageAncillary {
        #[prost(uint32, optional, tag = "1")]
        pub height: Option<u32>,
        #[prost(uint32, optional, tag = "2")]
        pub width: Option<u32>,
    }
}

pub mod consumer {
    use super::common::{MessageKey, MessageText, SubProtocol};

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ConsumerApplication {
        #[prost(message, optional, tag = "1")]
        pub payload: Option<Payload>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Payload {
        #[prost(oneof = "PayloadKind", tags = "1, 2")]
        pub payload: Option<PayloadKind>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum PayloadKind {
        #[prost(message, tag = "1")]
        Content(Content),
        #[prost(message, tag = "2")]
        ApplicationData(ApplicationData),
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ApplicationData {
        #[prost(oneof = "ApplicationContent", tags = "1")]
        pub content: Option<ApplicationContent>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum ApplicationContent {
        #[prost(message, tag = "1")]
        Revoke(RevokeMessage),
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct RevokeMessage {
        #[prost(message, optional, tag = "1")]
        pub key: Option<MessageKey>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Content {
        #[prost(oneof = "ContentKind", tags = "1, 2, 4, 5, 7, 8, 9, 12, 16, 19")]
        pub content: Option<ContentKind>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum ContentKind {
        #[prost(message, tag = "1")]
        MessageText(MessageText),
        #[prost(message, tag = "2")]
        ImageMessage(ImageMessage),
        #[prost(message, tag = "4")]
        LocationMessage(LocationMessage),
        #[prost(message, tag = "5")]
        ExtendedTextMessage(ExtendedTextMessage),
        #[prost(message, tag = "7")]
        DocumentMessage(DocumentMessage),
        #[prost(message, tag = "8")]
        AudioMessage(AudioMessage),
        #[prost(message, tag = "9")]
        VideoMessage(VideoMessage),
        #[prost(message, tag = "12")]
        StickerMessage(StickerMessage),
        #[prost(message, tag = "16")]
        ReactionMessage(ReactionMessage),
        #[prost(message, tag = "19")]
        EditMessage(EditMessage),
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ImageMessage {
        /// A serialized `waMediaTransport.ImageTransport`.
        #[prost(message, optional, tag = "1")]
        pub image: Option<SubProtocol>,
        #[prost(message, optional, tag = "2")]
        pub caption: Option<MessageText>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VideoMessage {
        #[prost(message, optional, tag = "1")]
        pub video: Option<SubProtocol>,
        #[prost(message, optional, tag = "2")]
        pub caption: Option<MessageText>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AudioMessage {
        #[prost(message, optional, tag = "1")]
        pub audio: Option<SubProtocol>,
        /// Push-to-talk: a voice message rather than an audio file.
        #[prost(bool, optional, tag = "2")]
        pub ptt: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct DocumentMessage {
        #[prost(message, optional, tag = "1")]
        pub document: Option<SubProtocol>,
        #[prost(string, optional, tag = "2")]
        pub file_name: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct StickerMessage {
        #[prost(message, optional, tag = "1")]
        pub sticker: Option<SubProtocol>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ExtendedTextMessage {
        #[prost(message, optional, tag = "1")]
        pub text: Option<MessageText>,
        #[prost(string, optional, tag = "2")]
        pub matched_text: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub canonical_url: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub description: Option<String>,
        #[prost(string, optional, tag = "5")]
        pub title: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct LocationMessage {
        #[prost(message, optional, tag = "1")]
        pub location: Option<Location>,
        #[prost(string, optional, tag = "2")]
        pub address: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Location {
        #[prost(double, optional, tag = "1")]
        pub degrees_latitude: Option<f64>,
        #[prost(double, optional, tag = "2")]
        pub degrees_longitude: Option<f64>,
        #[prost(string, optional, tag = "3")]
        pub name: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ReactionMessage {
        #[prost(message, optional, tag = "1")]
        pub key: Option<MessageKey>,
        /// The emoji; empty removes the reaction.
        #[prost(string, optional, tag = "2")]
        pub text: Option<String>,
        #[prost(int64, optional, tag = "4")]
        pub sender_timestamp_ms: Option<i64>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct EditMessage {
        #[prost(message, optional, tag = "1")]
        pub key: Option<MessageKey>,
        #[prost(message, optional, tag = "2")]
        pub message: Option<MessageText>,
        #[prost(int64, optional, tag = "3")]
        pub timestamp_ms: Option<i64>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    #[test]
    fn client_hello_wire_bytes() {
        // Field 2 (ClientHello, length-delimited) wrapping field 1 (ephemeral, 32 bytes).
        let msg = wa6::HandshakeMessage {
            client_hello: Some(wa6::ClientHello {
                ephemeral: Some(vec![7; 32]),
                ..Default::default()
            }),
            ..Default::default()
        };
        let bytes = msg.encode_to_vec();
        assert_eq!(&bytes[..4], &[0x12, 34, 0x0a, 32]);
        assert_eq!(bytes.len(), 36);
        assert_eq!(wa6::HandshakeMessage::decode(&bytes[..]).unwrap(), msg);
    }

    #[test]
    fn client_payload_field_numbers() {
        let p = wa6::ClientPayload {
            username: Some(1),
            device: Some(2),
            product: Some(wa6::Product::Messenger as i32),
            pull: Some(true),
            ..Default::default()
        };
        // username = 1 (varint), device = 18, product = 20, pull = 33 (two-byte tags).
        assert_eq!(
            p.encode_to_vec(),
            [0x08, 1, 0x90, 0x01, 2, 0xa0, 0x01, 1, 0x88, 0x02, 1]
        );
    }

    #[test]
    fn nested_consumer_text_round_trips() {
        let consumer = consumer::ConsumerApplication {
            payload: Some(consumer::Payload {
                payload: Some(consumer::PayloadKind::Content(consumer::Content {
                    content: Some(consumer::ContentKind::MessageText(common::MessageText {
                        text: Some("hi (^_^)".into()),
                        ..Default::default()
                    })),
                })),
            }),
        };
        let app = application::MessageApplication {
            payload: Some(application::Payload {
                content: Some(application::Content::SubProtocol(
                    application::SubProtocolPayload {
                        future_proof: None,
                        sub_protocol: Some(application::SubProtocolKind::ConsumerMessage(
                            common::SubProtocol::wrap(&consumer, 1),
                        )),
                    },
                )),
            }),
            metadata: None,
        };
        let decoded = application::MessageApplication::decode(&app.encode_to_vec()[..]).unwrap();
        let Some(application::Content::SubProtocol(sub)) = decoded.payload.unwrap().content else {
            panic!("no sub protocol")
        };
        let Some(application::SubProtocolKind::ConsumerMessage(inner)) = sub.sub_protocol else {
            panic!("not a consumer message")
        };
        assert_eq!(inner.version, Some(1));
        assert_eq!(
            inner.decode::<consumer::ConsumerApplication>().unwrap(),
            consumer
        );
    }

    #[test]
    fn unknown_fields_are_skipped() {
        // A ServerHello with an extra field 6 (extendedCiphertext) still decodes.
        let mut bytes = wa6::ServerHello {
            ephemeral: Some(vec![1; 32]),
            ..Default::default()
        }
        .encode_to_vec();
        bytes.extend_from_slice(&[0x32, 2, 9, 9]);
        let hello = wa6::ServerHello::decode(&bytes[..]).unwrap();
        assert_eq!(hello.ephemeral.as_deref(), Some(&[1u8; 32][..]));
    }
}
