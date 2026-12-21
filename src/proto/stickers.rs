//! Messenger's sticker picker: the packs in the user's tray and the stickers in
//! a pack, over GraphQL. Ported from mautrix-meta's messagix (pkg/messagix/
//! stickers.go, graphql/docs.go), AGPL-3.0-or-later.

use anyhow::{Context, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::http::HttpClient;
use super::http::graphql::GraphQlDoc;

/// MX `maxStickerTrayPages`.
const MAX_TRAY_PAGES: usize = 5;
/// MX `maxStickerPackPages`.
const MAX_PACK_PAGES: usize = 10;
/// MX `stickerMediaSize`: without a larger box the picker query returns
/// thumbnails instead of full-size stickers.
const MEDIA_SIZE: i64 = 512;

const CARD_QUERY: GraphQlDoc = GraphQlDoc {
    doc_id: "28475074195489368",
    friendly_name: "CometStickerPickerCardQuery",
    ..GraphQlDoc::EMPTY
};
const TRAY_PAGE_QUERY: GraphQlDoc = GraphQlDoc {
    doc_id: "28388851920775024",
    friendly_name: "useCometStickerPickerTrayPacksPaginationQuery",
    ..GraphQlDoc::EMPTY
};
const PACK_QUERY: GraphQlDoc = GraphQlDoc {
    doc_id: "25236323532672635",
    friendly_name: "CometStickerPickerPackContentRootQuery",
    ..GraphQlDoc::EMPTY
};
const PACK_PAGE_QUERY: GraphQlDoc = GraphQlDoc {
    doc_id: "32176334508681942",
    friendly_name: "CometStickerPickerPackContentPaginationQuery",
    ..GraphQlDoc::EMPTY
};

/// A sticker pack in the user's tray. MX `StickerPack`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct StickerPack {
    pub id: String,
    pub name: String,
}

/// A sticker in a pack. MX `Sticker`, plus the pack it was loaded from.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, Deserialize)]
pub struct Sticker {
    pub id: String,
    pub label: String,
    pub url: String,
    pub width: i64,
    pub height: i64,
    /// The pack it came from (set by the app, not by Messenger): its `url`
    /// expires, and loading the pack again gives a fresh one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pack: String,
}

#[derive(Debug, Default, Deserialize)]
struct PageInfo {
    #[serde(default)]
    end_cursor: Option<String>,
    #[serde(default)]
    has_next_page: bool,
}

impl PageInfo {
    /// MX `stickerPageInfo.hasNext`.
    fn next(&self, page: usize, max_pages: usize) -> Option<&str> {
        let cursor = self.end_cursor.as_deref().filter(|c| !c.is_empty())?;
        (self.has_next_page && page < max_pages).then_some(cursor)
    }
}

#[derive(Debug, Deserialize)]
struct Edge<T> {
    node: Option<T>,
}

#[derive(Debug, Deserialize)]
struct PackNode {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TrayPacks {
    #[serde(default)]
    edges: Vec<Edge<PackNode>>,
    #[serde(default)]
    page_info: PageInfo,
}

#[derive(Debug, Deserialize)]
struct StickerStore {
    #[serde(default)]
    id: Option<String>,
    tray_packs: Option<TrayPacks>,
}

#[derive(Debug, Deserialize)]
struct Image {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    width: i64,
    #[serde(default)]
    height: i64,
}

#[derive(Debug, Deserialize)]
struct StickerNode {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    accessibility_label: Option<String>,
    image: Option<Image>,
    animated_image: Option<Image>,
}

#[derive(Debug, Deserialize)]
struct StickerEdges {
    #[serde(default)]
    edges: Vec<Edge<StickerNode>>,
    #[serde(default)]
    page_info: PageInfo,
}

#[derive(Debug, Deserialize)]
struct StickersInPack {
    #[serde(default)]
    id: String,
    stickers: Option<StickerEdges>,
}

/// MX `isStickerFBID`: a positive number, written plainly.
fn is_fbid(id: &str) -> bool {
    id.parse::<i64>()
        .is_ok_and(|n| n > 0 && n.to_string() == id)
}

/// MX `parseReceiverFetchResponse`: the `data` of a GraphQL answer, or its
/// error.
fn parse_data<T: DeserializeOwned>(body: &[u8]) -> anyhow::Result<T> {
    let v: Value = serde_json::from_slice(body).context("failed to parse response")?;
    let code = v.get("error").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        bail!(
            "error {code}: {} {}",
            text("errorSummary"),
            text("errorDescription")
        );
    }
    if let Some(errors) = v
        .get("errors")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
    {
        let first = &errors[0];
        let message = first.get("message").and_then(Value::as_str).unwrap_or("");
        bail!("graphql error: {message}");
    }
    match v.get("data") {
        None | Some(Value::Null) => bail!("response didn't contain data"),
        Some(data) => serde_json::from_value(data.clone()).context("unexpected response shape"),
    }
}

async fn request<T: DeserializeOwned>(
    http: &HttpClient,
    doc: &GraphQlDoc,
    variables: &Value,
) -> anyhow::Result<T> {
    let resp = http.make_graphql_request(doc, variables).await?;
    if resp.status != 200 {
        bail!("{} returned HTTP {}", doc.friendly_name, resp.status);
    }
    parse_data(&resp.body)
}

/// Adds a page of tray packs to `packs`, each once. MX `FetchStickerTray`'s loop body.
fn add_packs(packs: &mut Vec<StickerPack>, tray: &TrayPacks) {
    for node in tray.edges.iter().filter_map(|e| e.node.as_ref()) {
        if !is_fbid(&node.id) || packs.iter().any(|p| p.id == node.id) {
            continue;
        }
        let name = node.name.as_deref().unwrap_or("").trim();
        let name = if name.is_empty() {
            "Facebook stickers"
        } else {
            name
        };
        packs.push(StickerPack {
            id: node.id.clone(),
            name: name.to_string(),
        });
    }
}

/// Adds a page of a pack's stickers to `stickers`. MX `FetchStickerPack`'s loop body.
fn add_stickers(stickers: &mut Vec<Sticker>, page: &StickerEdges) {
    for node in page.edges.iter().filter_map(|e| e.node.as_ref()) {
        if !is_fbid(&node.id) {
            continue;
        }
        let uri = |i: &Option<Image>| i.as_ref().map(|i| i.uri.clone()).filter(|u| !u.is_empty());
        let Some(url) = uri(&node.animated_image).or_else(|| uri(&node.image)) else {
            continue;
        };
        let label = node
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .or_else(|| node.accessibility_label.clone())
            .unwrap_or_default();
        let (width, height) = node.image.as_ref().map_or((0, 0), |i| (i.width, i.height));
        stickers.push(Sticker {
            id: node.id.clone(),
            label,
            url,
            width,
            height,
            pack: String::new(),
        });
    }
}

/// The sticker packs in the user's tray. MX `FetchStickerTray`.
pub async fn fetch_tray(http: &HttpClient) -> anyhow::Result<Vec<StickerPack>> {
    #[derive(Deserialize)]
    struct Picker {
        sticker_store: Option<StickerStore>,
    }
    #[derive(Deserialize)]
    struct Plugins {
        sticker_picker: Option<Picker>,
    }
    #[derive(Deserialize)]
    struct Card {
        picker_plugins: Option<Plugins>,
    }
    #[derive(Deserialize)]
    struct Next {
        #[serde(rename = "fetch__StickerStore")]
        store: Option<StickerStore>,
    }
    let card: Card = request(
        http,
        &CARD_QUERY,
        &json!({"feedbackID": null, "scale": 1, "stickerInterface": "MESSAGES"}),
    )
    .await?;
    let mut store = card
        .picker_plugins
        .and_then(|p| p.sticker_picker)
        .and_then(|p| p.sticker_store)
        .context("response didn't contain sticker store")?;
    let store_id = store.id.clone().unwrap_or_default();
    let mut packs = Vec::new();
    for page in 1.. {
        let tray = store
            .tray_packs
            .as_ref()
            .context("response didn't contain sticker tray")?;
        add_packs(&mut packs, tray);
        let Some(cursor) = tray.page_info.next(page, MAX_TRAY_PAGES) else {
            break;
        };
        if store_id.is_empty() {
            bail!("response didn't contain sticker store ID");
        }
        let next: Next = request(
            http,
            &TRAY_PAGE_QUERY,
            &json!({
                "after_cursor": cursor, "count": 20, "id": store_id, "scale": 1,
                "stickerInterface": "MESSAGES", "thumbnailHeight": 20, "thumbnailWidth": 20,
            }),
        )
        .await?;
        store = next
            .store
            .context("response didn't contain sticker store")?;
    }
    Ok(packs)
}

/// The stickers in a pack. MX `FetchStickerPack`.
pub async fn fetch_pack(http: &HttpClient, pack_id: &str) -> anyhow::Result<Vec<Sticker>> {
    #[derive(Deserialize)]
    struct Root {
        sticker_pack: Option<StickersInPack>,
    }
    #[derive(Deserialize)]
    struct Next {
        node: Option<StickersInPack>,
    }
    if !is_fbid(pack_id) {
        bail!("invalid sticker pack ID");
    }
    let root: Root = request(
        http,
        &PACK_QUERY,
        &json!({
            "packID": pack_id, "scale": 1,
            "stickerHeight": MEDIA_SIZE, "stickerWidth": MEDIA_SIZE,
        }),
    )
    .await?;
    let mut pack = root.sticker_pack;
    let mut stickers = Vec::new();
    for page in 1.. {
        let edges = pack
            .as_ref()
            .filter(|p| p.id == pack_id)
            .and_then(|p| p.stickers.as_ref())
            .context("response didn't contain requested sticker pack")?;
        add_stickers(&mut stickers, edges);
        let Some(cursor) = edges.page_info.next(page, MAX_PACK_PAGES) else {
            break;
        };
        let next: Next = request(
            http,
            &PACK_PAGE_QUERY,
            &json!({
                "after": cursor, "first": 40, "id": pack_id, "scale": 1,
                "sticker_height": MEDIA_SIZE, "sticker_width": MEDIA_SIZE,
            }),
        )
        .await?;
        pack = next.node;
    }
    Ok(stickers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticker_ids_are_plain_positive_numbers() {
        assert!(is_fbid("369239263222822"));
        assert!(!is_fbid("0"));
        assert!(!is_fbid("-5"));
        assert!(!is_fbid("007"));
        assert!(!is_fbid("abc"));
    }

    #[test]
    fn tray_packs_are_kept_once_with_a_name() {
        let tray: TrayPacks = serde_json::from_value(json!({
            "edges": [
                {"node": {"id": "11", "name": " Cats "}},
                {"node": {"id": "11", "name": "Cats again"}},
                {"node": {"id": "12", "name": ""}},
                {"node": {"id": "x", "name": "Bad id"}},
                {"node": null}
            ],
            "page_info": {"end_cursor": "c", "has_next_page": true}
        }))
        .unwrap();
        let mut packs = Vec::new();
        add_packs(&mut packs, &tray);
        let names: Vec<_> = packs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Cats", "Facebook stickers"]);
        assert_eq!(tray.page_info.next(1, MAX_TRAY_PAGES), Some("c"));
        assert_eq!(tray.page_info.next(MAX_TRAY_PAGES, MAX_TRAY_PAGES), None);
    }

    #[test]
    fn stickers_prefer_the_animated_image_and_the_label() {
        let page: StickerEdges = serde_json::from_value(json!({
            "edges": [
                {"node": {"id": "1", "label": "", "accessibility_label": "Waving cat",
                          "image": {"uri": "https://x/still.png", "width": 240, "height": 200},
                          "animated_image": {"uri": "https://x/anim.webp", "width": 1, "height": 1}}},
                {"node": {"id": "2", "label": "Hi",
                          "image": {"uri": "https://x/hi.png", "width": 120, "height": 120}}},
                {"node": {"id": "3", "label": "No image"}}
            ],
            "page_info": {"end_cursor": "", "has_next_page": true}
        }))
        .unwrap();
        let mut stickers = Vec::new();
        add_stickers(&mut stickers, &page);
        assert_eq!(
            stickers,
            [
                Sticker {
                    id: "1".into(),
                    label: "Waving cat".into(),
                    url: "https://x/anim.webp".into(),
                    width: 240,
                    height: 200,
                    pack: String::new(),
                },
                Sticker {
                    id: "2".into(),
                    label: "Hi".into(),
                    url: "https://x/hi.png".into(),
                    width: 120,
                    height: 120,
                    pack: String::new(),
                },
            ]
        );
        // An empty cursor ends the paging, as in MX.
        assert_eq!(page.page_info.next(1, MAX_PACK_PAGES), None);
    }

    #[test]
    fn graphql_errors_and_missing_data_are_errors() {
        #[derive(Debug, Deserialize)]
        struct D {
            x: i64,
        }
        assert_eq!(parse_data::<D>(br#"{"data":{"x":5}}"#).unwrap().x, 5);
        assert!(parse_data::<D>(br#"{"data":null}"#).is_err());
        assert!(parse_data::<D>(br#"{"error":1357001,"errorSummary":"x"}"#).is_err());
        assert!(parse_data::<D>(br#"{"data":{"x":1},"errors":[{"message":"m"}]}"#).is_err());
    }
}
