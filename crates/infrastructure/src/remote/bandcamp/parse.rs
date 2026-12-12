//! Analyse des pages et réponses de Bandcamp (API non documentée).

use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

/// Décode les entités HTML courantes d'un attribut `data-blob`.
pub(super) fn decode_entities(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Extrait la valeur du cookie `identity` d'une saisie : valeur seule, `identity=…`
/// ou en-tête `Cookie` complet.
pub fn parse_identity(input: &str) -> Option<String> {
    let input = input.trim();
    let has_name = |p: &str| p.trim_start().starts_with("identity=");
    let value = if input.contains(';') || has_name(input) {
        input
            .split(';')
            .map(str::trim)
            .find_map(|p| p.strip_prefix("identity="))?
    } else if input.contains('=') {
        return None;
    } else {
        input
    };
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Page de défi anti-robots de Bandcamp.
pub(super) fn is_challenge(body: &str) -> bool {
    body.contains("Client Challenge") || body.contains("_fs-ch-")
}

/// Valeur de l'attribut `name` dans `tag`, entités décodées.
fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!("{name}=\"");
    let start = tag.find(&key)? + key.len();
    let len = tag[start..].find('"')?;
    Some(decode_entities(&tag[start..start + len]))
}

/// Balise ouvrante qui contient `marker` (ex. `id="HomepageApp"`).
fn tag_with<'a>(html: &'a str, marker: &str) -> Option<&'a str> {
    let at = html.find(marker)?;
    let start = html[..at].rfind('<')?;
    let end = at + html[at..].find('>')?;
    Some(&html[start..end])
}

/// JSON de `data-blob` de l'élément `<div id="<id>">`.
pub(super) fn blob(html: &str, id: &str) -> Option<Value> {
    let tag = tag_with(html, &format!("id=\"{id}\""))?;
    serde_json::from_str(&attr(tag, "data-blob")?).ok()
}

/// `pageContext.identity.fanId` de la page d'accueil (entier > 0).
pub(super) fn fan_id(html: &str) -> Option<u64> {
    blob(html, "HomepageApp")?
        .pointer("/pageContext/identity/fanId")?
        .as_u64()
        .filter(|id| *id > 0)
}

/// Titre d'un album, d'après `tracklists` ou la page de l'album.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrackInfo {
    pub title: String,
    pub number: u32,
    pub duration: Option<f64>,
}

fn track_infos(list: &[Value]) -> Vec<TrackInfo> {
    list.iter()
        .enumerate()
        .map(|(i, t)| TrackInfo {
            title: t["title"].as_str().unwrap_or_default().to_string(),
            number: t["track_num"]
                .as_u64()
                .or_else(|| t["tracknum"].as_u64())
                .map_or(i as u32 + 1, |n| n as u32),
            duration: t["duration"].as_f64(),
        })
        .collect()
}

/// Titres lus dans `data-tralbum` → `trackinfo` de la page d'un album.
pub(super) fn album_page_tracks(html: &str) -> Option<Vec<TrackInfo>> {
    let at = html.find("data-tralbum=\"")?;
    let tag = &html[html[..at].rfind('<')?..];
    let json: Value = serde_json::from_str(&attr(tag, "data-tralbum")?).ok()?;
    Some(track_infos(json["trackinfo"].as_array()?))
}

/// Achat de la collection (album ou titre seul).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Item {
    /// `<sale_item_type><sale_item_id>`, ex. `a123`.
    pub key: String,
    pub band: String,
    pub title: String,
    pub art_id: Option<u64>,
    pub single: bool,
    pub item_url: Option<String>,
    pub token: String,
}

#[derive(Deserialize)]
struct RawItem {
    #[serde(default)]
    band_name: String,
    #[serde(default)]
    item_title: String,
    #[serde(default)]
    item_type: String,
    #[serde(default)]
    sale_item_type: String,
    sale_item_id: Option<u64>,
    item_art_id: Option<u64>,
    item_url: Option<String>,
    #[serde(default)]
    token: String,
    #[serde(default)]
    is_preorder: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
}

/// Une page de la collection.
pub(super) struct Page {
    /// Éléments bruts de la page (ignorés compris) : sert à la pagination.
    pub raw_count: usize,
    pub last_token: Option<String>,
    pub items: Vec<Item>,
    pub tracklists: HashMap<String, Vec<TrackInfo>>,
}

pub(super) fn parse_page(json: &str) -> Option<Page> {
    let v: Value = serde_json::from_str(json).ok()?;
    let raw: Vec<RawItem> = v["items"]
        .as_array()?
        .iter()
        .filter_map(|i| serde_json::from_value(i.clone()).ok())
        .collect();
    let raw_count = v["items"].as_array()?.len();
    let last_token = raw.last().map(|i| i.token.clone());
    let items = raw
        .into_iter()
        .filter(|i| {
            i.item_type != "package"
                && i.is_preorder != Some(true)
                && i.hidden != Some(true)
                && i.sale_item_id.is_some()
        })
        .map(|i| Item {
            key: format!("{}{}", i.sale_item_type, i.sale_item_id.unwrap_or_default()),
            single: i.sale_item_type.starts_with('t'),
            band: i.band_name,
            title: i.item_title,
            art_id: i.item_art_id,
            item_url: i.item_url,
            token: i.token,
        })
        .collect();
    let tracklists = v["tracklists"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, l)| Some((k.clone(), track_infos(l.as_array()?))))
                .collect()
        })
        .unwrap_or_default();
    Some(Page {
        raw_count,
        last_token,
        items,
        tracklists,
    })
}
