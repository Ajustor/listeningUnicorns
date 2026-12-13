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

/// `fan_id` de la réponse de `/api/fan/2/collection_summary` (entier > 0).
pub(super) fn summary_fan_id(json: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(json).ok()?;
    v["fan_id"]
        .as_u64()
        .or_else(|| v.pointer("/collection_summary/fan_id")?.as_u64())
        .filter(|id| *id > 0)
}

/// Réponse JSON d'erreur qui signale une session absente (`no auth`, `login`…).
pub(super) fn auth_error(body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    if v.get("error").is_none_or(|e| e.is_null() || e == false) {
        return false;
    }
    let text = v.to_string().to_lowercase();
    [
        "no auth",
        "no-auth",
        "no_auth",
        "noauth",
        "login",
        "log in",
        "logged",
        "unauthorized",
        "not authorized",
    ]
    .iter()
    .any(|w| text.contains(w))
}

/// Titre d'un album, d'après `tracklists` ou la page de l'album.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrackInfo {
    pub title: String,
    pub number: u32,
    pub duration: Option<f64>,
}

/// Numéro d'un titre : `track_num`, sinon `tracknum`, sinon sa position (1, 2…).
fn track_number(t: &Value, index: usize) -> u32 {
    t["track_num"]
        .as_u64()
        .or_else(|| t["tracknum"].as_u64())
        .map_or(index as u32 + 1, |n| n as u32)
}

fn track_infos(list: &[Value]) -> Vec<TrackInfo> {
    list.iter()
        .enumerate()
        .map(|(i, t)| TrackInfo {
            title: t["title"].as_str().unwrap_or_default().to_string(),
            number: track_number(t, i),
            duration: t["duration"].as_f64(),
        })
        .collect()
}

/// `trackinfo` de `data-tralbum` sur la page d'un album.
fn album_trackinfo(html: &str) -> Option<Vec<Value>> {
    let at = html.find("data-tralbum=\"")?;
    let tag = &html[html[..at].rfind('<')?..];
    let mut json: Value = serde_json::from_str(&attr(tag, "data-tralbum")?).ok()?;
    match json["trackinfo"].take() {
        Value::Array(list) => Some(list),
        _ => None,
    }
}

/// Titres lus dans `data-tralbum` → `trackinfo` de la page d'un album.
pub(super) fn album_page_tracks(html: &str) -> Option<Vec<TrackInfo>> {
    Some(track_infos(&album_trackinfo(html)?))
}

/// Adresse d'écoute signée : son `Debug` ne la montre jamais.
#[derive(Clone, PartialEq)]
pub(super) struct StreamUrl(pub String);

impl std::fmt::Debug for StreamUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamUrl(..)")
    }
}

/// Clé du format d'écoute dans `trackinfo[].file`.
pub(super) const STREAM_FORMAT: &str = "mp3-128";

/// Adresses d'écoute (`file["mp3-128"]`) de la page d'un album, par numéro de titre.
/// Les titres sans écoute sont absents de la table.
pub(super) fn album_page_streams(html: &str) -> Option<HashMap<u32, StreamUrl>> {
    Some(
        album_trackinfo(html)?
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let url = t["file"][STREAM_FORMAT].as_str()?;
                Some((track_number(t, i), StreamUrl(url.to_string())))
            })
            .collect(),
    )
}

/// Achat de la collection (album ou titre seul).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Item {
    /// `<sale_item_type><sale_item_id>`, ex. `p123` (`sale_item_type` vaut `p`).
    pub key: String,
    /// `item_id` Bandcamp (album ou titre), celui de `digital_items`.
    pub item_id: Option<u64>,
    pub band: String,
    pub title: String,
    pub art_id: Option<u64>,
    /// Titre acheté seul : `item_type == "track"` ou `tralbum_type == "t"`.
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
    tralbum_type: String,
    tralbum_id: Option<u64>,
    #[serde(default)]
    sale_item_type: String,
    sale_item_id: Option<u64>,
    item_id: Option<u64>,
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
    /// Pages de re-téléchargement, par `<sale_item_type><sale_item_id>`.
    pub redownload_urls: HashMap<String, String>,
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
    // titres rangés sous `<tralbum_type><tralbum_id>` : recopiés sous la clé de l'achat
    let tralbum_keys: Vec<(String, String)> = raw
        .iter()
        .filter_map(|i| {
            let id = i.tralbum_id?;
            let key = format!("{}{}", i.sale_item_type, i.sale_item_id?);
            Some((key, format!("{}{id}", i.tralbum_type)))
        })
        .collect();
    let items: Vec<Item> = raw
        .into_iter()
        .filter(|i| {
            i.item_type != "package"
                && i.is_preorder != Some(true)
                && i.hidden != Some(true)
                && i.sale_item_id.is_some()
        })
        .map(|i| Item {
            key: format!("{}{}", i.sale_item_type, i.sale_item_id.unwrap_or_default()),
            single: i.item_type == "track" || i.tralbum_type == "t",
            item_id: i.item_id,
            band: i.band_name,
            title: i.item_title,
            art_id: i.item_art_id,
            item_url: i.item_url,
            token: i.token,
        })
        .collect();
    let mut tracklists: HashMap<String, Vec<TrackInfo>> = v["tracklists"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, l)| Some((k.clone(), track_infos(l.as_array()?))))
                .collect()
        })
        .unwrap_or_default();
    for (key, alt) in tralbum_keys {
        if !tracklists.contains_key(&key) {
            if let Some(list) = tracklists.get(&alt).cloned() {
                tracklists.insert(key, list);
            }
        }
    }
    let redownload_urls = v["redownload_urls"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, u)| Some((k.clone(), u.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Some(Page {
        raw_count,
        last_token,
        items,
        tracklists,
        redownload_urls,
    })
}

/// Liens de téléchargement (clé de format → URL) de l'achat `item_id`, lus dans
/// `pagedata` → `digital_items` de la page de re-téléchargement. `None` si l'achat
/// n'y figure pas.
pub(super) fn download_urls(html: &str, item_id: Option<u64>) -> Option<HashMap<String, String>> {
    let page = blob(html, "pagedata")?;
    let items = page["digital_items"].as_array()?;
    let entry = match item_id {
        Some(id) => items.iter().find(|i| i["item_id"].as_u64() == Some(id)),
        None if items.len() == 1 => items.first(),
        None => None,
    }?;
    Some(
        entry["downloads"]
            .as_object()?
            .iter()
            .filter_map(|(k, d)| Some((k.clone(), d["url"].as_str()?.to_string())))
            .collect(),
    )
}

/// Réponse de statdownload.
#[derive(Debug, PartialEq)]
pub(super) enum Stat {
    /// Le lien d'origine est prêt.
    Ok,
    /// Lien de remplacement (`"download_url"`).
    Url(String),
    Unknown,
}

pub(super) fn stat(body: &str) -> Stat {
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(r#""result":"ok""#) || compact.contains("result:'ok'") {
        return Stat::Ok;
    }
    let url = body.find(r#""download_url""#).and_then(|at| {
        let rest = body[at + 14..].trim_start().strip_prefix(':')?.trim_start();
        serde_json::Deserializer::from_str(rest)
            .into_iter::<String>()
            .next()?
            .ok()
    });
    match url {
        Some(u) if !u.is_empty() => Stat::Url(u),
        _ => Stat::Unknown,
    }
}

/// Extension (minuscules) du nom de fichier de `Content-Disposition`.
pub(super) fn disposition_ext(header: &str) -> Option<String> {
    let name = header.split(';').map(str::trim).find_map(|p| {
        p.strip_prefix("filename*=")
            .map(|v| v.rsplit("''").next().unwrap_or(v))
            .or_else(|| p.strip_prefix("filename="))
    })?;
    let (_, ext) = name.trim_matches('"').rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    let ok = !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric());
    ok.then_some(ext)
}
