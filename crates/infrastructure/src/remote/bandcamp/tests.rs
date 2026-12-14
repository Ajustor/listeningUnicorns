use crate::remote::fake_http::{Fake, Reply};
use super::parse::decode_entities;
use super::*;
use domain::entities::source::SourceKind;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const COOKIE: &str = "s3cr3t%09cookie";

fn source() -> Source {
    Source {
        id: SourceId::new(),
        kind: SourceKind::Bandcamp,
        name: "bc".into(),
        base_url: "https://bandcamp.com".into(),
        user: String::new(),
        format: None,
    }
}

fn client(fake: &Fake) -> BandcampClient {
    BandcampClient::with_bases(&source(), COOKIE.into(), &fake.base, &fake.base)
}

fn home(fan: &str) -> String {
    let blob =
        format!(r#"{{"pageContext":{{"identity":{{"fanId":{fan}}}}}}}"#).replace('"', "&quot;");
    format!(r#"<html><div id="HomepageApp" data-blob="{blob}"></div></html>"#)
}

/// Achat tel que Bandcamp le sert : `sale_item_type` vaut toujours `p` (paiement), la
/// nature de l'achat est dans `item_type` / `tralbum_type`. `kind` : `a` album, `t` titre
/// seul, `pkg` coffret.
fn item(band: &str, title: &str, kind: &str, id: u64, token: &str, extra: &str) -> String {
    let (item_type, tralbum_type) = match kind {
        "t" => ("track", "t"),
        "pkg" => ("package", "a"),
        _ => ("album", "a"),
    };
    format!(
        r#"{{"band_name":"{band}","item_title":"{title}","item_type":"{item_type}","tralbum_type":"{tralbum_type}","tralbum_id":{},"sale_item_type":"p","sale_item_id":{id},"item_art_id":{},"item_url":"ALBUM_URL/{tralbum_type}{id}","token":"{token}"{extra}}}"#,
        id + 2000,
        id + 1000
    )
}

/// Faux serveur avec la collection de test : 2 pages, puis une page vide.
fn collection_fake() -> Fake {
    let fake = Fake::start();
    fake.route("GET", "/", |_| Reply::html(home("42")));
    let base = fake.base.clone();
    fake.route("POST", "/api/fancollection/1/collection_items", move |req| {
        let url = |s: String| s.replace("ALBUM_URL", &base);
        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["fan_id"], 42);
        assert_eq!(body["count"], 100);
        let token = body["older_than_token"].as_str().unwrap();
        let page = match token {
            "p1e" => format!(
                r#"{{"items":[{},{}],"redownload_urls":{{}}}}"#,
                item("alpha", "Third", "a", 3, "p2a", ""),
                item("Beta", "Solo Song", "t", 9, "p2b", "")
            ),
            "p2b" => r#"{"items":[],"redownload_urls":{}}"#.to_string(),
            first => {
                assert!(first.ends_with(":0:a::"), "premier jeton : {first}");
                format!(
                    r#"{{"items":[{},{},{},{},{}],"tracklists":{{"p1":[{{"title":"One","track_num":1,"duration":61.5}},{{"title":"Two","track_num":2}}]}},"redownload_urls":{{}}}}"#,
                    item("beta", "First", "a", 1, "p1a", ""),
                    item("Alpha", "Second", "a", 2, "p1b", ""),
                    item("Zed", "Box", "pkg", 5, "p1c", ""),
                    item("Zed", "Soon", "a", 6, "p1d", r#","is_preorder":true"#),
                    item("Zed", "Secret", "a", 7, "p1e", r#","hidden":true"#),
                )
            }
        };
        Reply::json(url(page))
    });
    fake
}

fn rref(c: &BandcampClient, item: &str) -> RemoteRef {
    c.rref(item.into())
}

#[test]
fn parse_identity_accepts_value_prefix_and_header() {
    for input in [
        "abc%09def",
        " identity=abc%09def ",
        "session=1; identity=abc%09def; js_logged_in=1",
    ] {
        assert_eq!(parse_identity(input), Some("abc%09def".into()), "{input}");
    }
    assert_eq!(parse_identity(""), None);
    assert_eq!(parse_identity("session=1"), None);
}

#[test]
fn html_entities_are_decoded_in_blob() {
    assert_eq!(
        decode_entities("&quot;a&quot; &amp; &lt;b&gt; it&#39;s"),
        "\"a\" & <b> it's"
    );
}

#[test]
fn ping_reads_fan_id() {
    let fake = Fake::start();
    fake.route("GET", "/", |_| Reply::html(home("42")));
    client(&fake).ping().unwrap();
    let req = &fake.requests()[0];
    assert_eq!(
        req.cookie.as_deref(),
        Some(&format!("identity={COOKIE}")[..])
    );
}

#[test]
fn ping_without_fan_id_is_session_expired() {
    let fake = Fake::start();
    fake.route("GET", "/", |_| Reply::html("<html>no blob</html>"));
    let err = client(&fake).ping().unwrap_err();
    assert_eq!(err.to_string(), "Session Bandcamp expirée : reconnecte-toi");
    fake.route("GET", "/", |_| Reply::html(home("0")));
    assert_eq!(
        client(&fake).ping().unwrap_err().to_string(),
        "Session Bandcamp expirée : reconnecte-toi"
    );
}

#[test]
fn challenge_page_is_reported() {
    let fake = Fake::start();
    fake.route("GET", "/", |_| {
        Reply::html("<title>Client Challenge</title>")
    });
    let msg = "Bandcamp a bloqué la connexion, réessaie plus tard";
    assert_eq!(client(&fake).ping().unwrap_err().to_string(), msg);
    fake.route("GET", "/", |_| {
        Reply::status(403, "<script>_fs-ch-x</script>")
    });
    assert_eq!(client(&fake).ping().unwrap_err().to_string(), msg);
}

#[test]
fn collection_pages_until_empty_and_skips_packages_preorders_hidden() {
    let fake = collection_fake();
    let c = client(&fake);
    let artists = c.artists().unwrap();
    let total: u32 = artists.iter().map(|a| a.album_count).sum();
    assert_eq!(total, 4);
    let posts: Vec<_> = fake
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST")
        .collect();
    assert_eq!(posts.len(), 3);
    assert!(
        posts[1].body.contains("p1e"),
        "jeton de la page 1 : {}",
        posts[1].body
    );
    assert!(posts[2].body.contains("p2b"));
}

#[test]
fn artists_group_by_band_and_count() {
    let fake = collection_fake();
    let c = client(&fake);
    let artists = c.artists().unwrap();
    // « Alpha » et « alpha » sont deux noms distincts, triés sans tenir compte de la casse
    let names: Vec<_> = artists
        .iter()
        .map(|a| (a.name.as_str(), a.album_count))
        .collect();
    assert_eq!(
        names,
        vec![("Alpha", 1), ("alpha", 1), ("beta", 1), ("Beta", 1)]
    );
    assert_eq!(artists[0].r#ref.item, "band:Alpha");
    let albums = c.artist_albums(&artists[3].r#ref).unwrap();
    assert_eq!(albums.len(), 1);
    assert_eq!(albums[0].title, "Solo Song");
    assert_eq!(albums[0].track_count, 1);
    assert_eq!(albums[0].r#ref.item, "p9");
    assert_eq!(albums[0].cover.as_deref(), Some("1009"));
    let first = c.artist_albums(&artists[2].r#ref).unwrap();
    assert_eq!(first[0].r#ref.item, "p1");
    assert_eq!(first[0].track_count, 2);
}

#[test]
fn album_tracks_from_tracklists_or_album_page() {
    let fake = collection_fake();
    let page = r#"<div data-tralbum="{&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;Page A&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:10.0},{&quot;title&quot;:&quot;Page B&quot;,&quot;track_num&quot;:2}]}"></div>"#;
    fake.route("GET", "/a2", move |_| Reply::html(page));
    let c = client(&fake);
    let t = c.album_tracks(&rref(&c, "p1")).unwrap();
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].title, "One");
    assert_eq!(t[0].r#ref.item, "p1#1");
    assert_eq!(t[0].duration, Some(Duration::from_secs_f64(61.5)));
    assert_eq!(t[0].suffix, "flac");
    assert_eq!(t[1].r#ref.item, "p1#2");
    let before = fake.hits();
    let t = c.album_tracks(&rref(&c, "p2")).unwrap();
    assert_eq!(t[1].title, "Page B");
    assert_eq!(t[1].r#ref.item, "p2#2");
    assert_eq!(fake.hits(), before + 1);
    // la page est gardée dans le cache
    c.album_tracks(&rref(&c, "p2")).unwrap();
    assert_eq!(fake.hits(), before + 1);
    // titre acheté seul
    let single = c.album_tracks(&rref(&c, "p9")).unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].r#ref.item, "p9");
}

#[test]
fn album_of_accepts_track_album_and_single_refs() {
    let fake = collection_fake();
    let c = client(&fake);
    let of_track = c.album_of(&rref(&c, "p1#2")).unwrap();
    assert_eq!(of_track.r#ref.item, "p1");
    assert_eq!(of_track.title, "First");
    let of_album = c.album_of(&rref(&c, "p1")).unwrap();
    assert_eq!(of_album, of_track);
    let single = c.album_of(&rref(&c, "p9")).unwrap();
    assert_eq!(single.title, "Solo Song");
    assert_eq!(single.track_count, 1);
    assert_eq!(c.album_of(&rref(&c, "p999#1")), None);
    assert!(c.whole_albums());
}

#[test]
fn search_filters_locally() {
    let fake = collection_fake();
    let c = client(&fake);
    c.artists().unwrap();
    let hits = fake.hits();
    let r = c.search("SECOND").unwrap();
    assert_eq!(r.albums.len(), 1);
    assert_eq!(r.albums[0].r#ref.item, "p2");
    let r = c.search("two").unwrap();
    assert_eq!(r.tracks.len(), 1);
    assert_eq!(r.tracks[0].r#ref.item, "p1#2");
    let r = c.search("ALPHA").unwrap();
    assert_eq!(r.artists.len(), 2);
    assert_eq!(fake.hits(), hits);
}

#[test]
fn cover_picks_size_code() {
    let fake = Fake::start();
    fake.route("GET", "/img/a77_2.jpg", |_| Reply::html("small"));
    fake.route("GET", "/img/a77_10.jpg", |_| Reply::html("big"));
    let c = client(&fake);
    assert_eq!(c.cover("77", 300).unwrap(), b"small");
    assert_eq!(c.cover("77", 350).unwrap(), b"small");
    assert_eq!(c.cover("77", 600).unwrap(), b"big");
}

#[test]
fn debug_never_shows_identity() {
    let fake = Fake::start();
    let c = client(&fake);
    let dbg = format!("{c:?}");
    assert!(!dbg.contains(COOKIE) && !dbg.contains("s3cr3t"));
    // erreurs d'appels ratés : serveur absent puis page inconnue
    let err = c.ping().unwrap_err().to_string();
    assert!(!err.contains("s3cr3t") && !err.contains("http://"), "{err}");
    drop(fake);
    let dead = BandcampClient::with_bases(
        &source(),
        COOKIE.into(),
        "http://127.0.0.1:1",
        "http://127.0.0.1:1",
    );
    let err = dead.ping().unwrap_err().to_string();
    assert!(!err.contains("s3cr3t") && !err.contains("http://"), "{err}");
}

#[test]
fn cookie_only_goes_to_the_exact_site_origin() {
    let site = "https://bandcamp.com";
    for url in [
        "https://bandcamp.com.evil.tld/x",
        "https://bandcamp.com@evil.tld/",
        "https://evil.tld@bandcamp.com/",
        "https://artist.bandcamp.com/x",
        "http://bandcamp.com/x",
        "https://bandcamp.com:8443/x",
    ] {
        assert!(!same_origin(site, url), "{url}");
    }
    assert!(same_origin(
        site,
        "https://bandcamp.com/api/fancollection/1/collection_items"
    ));
    assert!(same_origin(site, "https://bandcamp.com"));
}

#[test]
fn album_page_is_fetched_without_cookie_from_other_origin() {
    // l'item_url pointe vers un second serveur (autre port) : aucun cookie
    let other = Fake::start();
    let page =
        r#"<div data-tralbum="{&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;X&quot;}]}"></div>"#;
    other.route("GET", "/a2", move |_| Reply::html(page));
    let fake = collection_fake();
    let base = other.base.clone();
    fake.route("POST", "/api/fancollection/1/collection_items", move |_| {
        Reply::json(item_json_page(&base))
    });
    let c = client(&fake);
    let t = c.album_tracks(&rref(&c, "p2")).unwrap();
    assert_eq!(t[0].title, "X");
    let reqs = other.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].cookie, None);
}

fn item_json_page(base: &str) -> String {
    let it = item("Alpha", "Second", "a", 2, "z", "").replace("ALBUM_URL", base);
    format!(r#"{{"items":[{it}],"redownload_urls":{{}}}}"#)
}

#[test]
fn redirect_to_another_origin_drops_the_cookie() {
    let other = Fake::start();
    other.route("GET", "/img/a77_2.jpg", |_| Reply::html("img"));
    let fake = Fake::start();
    let target = format!("{}/img/a77_2.jpg", other.base);
    fake.route("GET", "/img/a77_2.jpg", move |_| Reply {
        status: 302,
        body: Vec::new(),
        content_type: "text/html",
        location: Some(target.clone()),
        headers: Vec::new(),
    });
    let c = client(&fake);
    assert_eq!(c.cover("77", 300).unwrap(), b"img");
    assert!(fake.requests()[0].cookie.is_some());
    assert_eq!(other.requests().len(), 1);
    assert_eq!(other.requests()[0].cookie, None);
}

#[test]
fn redirect_loop_is_cut() {
    let fake = Fake::start();
    let me = fake.base.clone();
    fake.route("GET", "/img/a77_2.jpg", move |_| Reply {
        status: 302,
        body: Vec::new(),
        content_type: "text/html",
        location: Some(format!("{me}/img/a77_2.jpg")),
        headers: Vec::new(),
    });
    assert!(client(&fake).cover("77", 300).is_err());
    assert_eq!(fake.hits(), 6);
}

// ----- Téléchargement -----

/// Paramètres secrets des URLs de téléchargement : ne sortent dans aucune erreur.
const SECRET_Q: &str = "sig=SIGSECRET&token=TOKSECRET";
const STAT_OK: &str =
    r#"if ( window.Downloads ) { Downloads.statResult ( {"result":"ok","retry_url":null} ) };"#;

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn album_zip() -> Vec<u8> {
    zip_of(&[
        ("beta - First - 02 Two.flac", b"TWO"),
        ("beta - First - 01 One.flac", b"ONE"),
        ("cover.jpg", b"JPG"),
        ("notes.txt", b"TXT"),
    ])
}

fn pagedata(item_id: u64, downloads: &str) -> String {
    let blob = format!(
        r#"{{"digital_items":[{{"item_id":999,"downloads":{{}}}},{{"item_id":{item_id},"downloads":{downloads}}}]}}"#
    )
    .replace('&', "&amp;")
    .replace('"', "&quot;");
    format!(r#"<html><div id="pagedata" data-blob="{blob}"></div></html>"#)
}

/// Site Bandcamp (collection, pages de re-téléchargement) et hôte de fichiers distinct.
struct Dl {
    site: Fake,
    cdn: Fake,
}

fn dl_fakes() -> Dl {
    let site = Fake::start();
    let cdn = Fake::start();
    site.route("GET", "/", |_| Reply::html(home("42")));
    let base = site.base.clone();
    site.route("POST", "/api/fancollection/1/collection_items", move |req| {
        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        if body["older_than_token"] == "z9" {
            return Reply::json(r#"{"items":[],"redownload_urls":{}}"#);
        }
        Reply::json(format!(
            r#"{{"items":[{},{}],"tracklists":{{"p1":[{{"title":"One","track_num":1}},{{"title":"Two","track_num":2}}]}},"redownload_urls":{{"p1":"{base}/dl-a1?{SECRET_Q}","p9":"{base}/dl-t9?{SECRET_Q}"}}}}"#,
            item("beta", "First", "a", 1, "z1", r#","item_id":501"#),
            item("Beta", "Solo Song", "t", 9, "z9", r#","item_id":509"#),
        ))
    });
    let cdn_base = cdn.base.clone();
    site.route("GET", "/dl-a1", move |_| {
        Reply::html(pagedata(
            501,
            &format!(
                r#"{{"flac":{{"url":"{cdn_base}/download/album?id=501&{SECRET_Q}"}},"mp3-320":{{"url":"{cdn_base}/download/album?enc=mp3&{SECRET_Q}"}}}}"#
            ),
        ))
    });
    let cdn_base = cdn.base.clone();
    site.route("GET", "/dl-t9", move |_| {
        Reply::html(pagedata(
            509,
            &format!(r#"{{"flac":{{"url":"{cdn_base}/download/track?id=509&{SECRET_Q}"}}}}"#),
        ))
    });
    for path in ["/statdownload/album", "/statdownload/track"] {
        cdn.route("GET", path, |_| {
            Reply::bytes("text/javascript", STAT_OK.as_bytes().to_vec())
        });
    }
    cdn.route("GET", "/download/album", |_| {
        Reply::bytes("application/zip", album_zip())
    });
    cdn.route("GET", "/download/track", |_| {
        Reply::bytes("audio/flac", b"SOLO".to_vec()).header(
            "Content-Disposition",
            r#"attachment; filename="Beta - Solo Song.flac""#,
        )
    });
    Dl { site, cdn }
}

fn dl_client(dl: &Dl, format: Option<&str>) -> BandcampClient {
    let mut src = source();
    src.format = format.map(str::to_string);
    BandcampClient::with_bases(&src, COOKIE.into(), &dl.site.base, &dl.site.base)
}

/// Contenu d'un dossier : (nom, octets), trié ; vide s'il n'existe pas.
fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<_> = rd
        .map(|e| {
            let e = e.unwrap();
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            (e.file_name().to_string_lossy().into_owned(), bytes)
        })
        .collect();
    v.sort();
    v
}

fn names(dir: &Path) -> Vec<String> {
    listing(dir).into_iter().map(|(n, _)| n).collect()
}

fn get_album(
    c: &BandcampClient,
    item: &str,
    dir: &Path,
    skip: &HashSet<RemoteRef>,
) -> Result<Vec<(String, PathBuf)>, SourceError> {
    let files = c.download_album(&rref(c, item), dir, skip, &mut |_, _| true)?;
    let mut files: Vec<_> = files.into_iter().map(|(r, p)| (r.item, p)).collect();
    files.sort();
    Ok(files)
}

fn assert_no_secret(err: &SourceError) {
    let msg = format!("{err} {err:?}");
    assert!(!msg.contains("SECRET"), "{msg}");
}

#[test]
fn album_zip_is_extracted_and_mapped_by_track_number() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("beta").join("First");
    let mut calls = Vec::new();
    let files = c
        .download_album(&rref(&c, "p1"), &dir, &HashSet::new(), &mut |d, t| {
            calls.push((d, t));
            true
        })
        .unwrap();
    let mut files: Vec<_> = files.into_iter().map(|(r, p)| (r.item, p)).collect();
    files.sort();
    assert_eq!(
        files,
        vec![
            ("p1#1".to_string(), dir.join("01 - One.flac")),
            ("p1#2".to_string(), dir.join("02 - Two.flac")),
        ]
    );
    assert_eq!(std::fs::read(dir.join("01 - One.flac")).unwrap(), b"ONE");
    assert_eq!(std::fs::read(dir.join("02 - Two.flac")).unwrap(), b"TWO");
    assert_eq!(
        names(&dir),
        vec!["01 - One.flac", "02 - Two.flac", "cover.jpg"]
    );
    let total = album_zip().len() as u64;
    assert!(calls.contains(&(total, Some(total))), "{calls:?}");
    // le cookie va à la page de re-téléchargement, jamais à l'hôte des fichiers
    let page = dl.site.requests().into_iter().find(|r| r.path == "/dl-a1");
    assert!(page.unwrap().cookie.is_some());
    let cdn = dl.cdn.requests();
    assert_eq!(cdn.len(), 2);
    assert!(cdn.iter().all(|r| r.cookie.is_none()));
    assert_eq!(cdn[0].path, "/statdownload/album");
}

#[test]
fn statdownload_redirect_url_is_followed() {
    let dl = dl_fakes();
    let other = format!("{}/get/other.zip?{SECRET_Q}", dl.cdn.base);
    let json = format!(
        r#"{{"result":"err","download_url":"{}"}}"#,
        other.replace('/', "\\/")
    );
    dl.cdn.route("GET", "/statdownload/album", move |_| {
        Reply::bytes(
            "text/javascript",
            format!("Downloads.statResult ( {json} )").into_bytes(),
        )
    });
    dl.cdn
        .route("GET", "/download/album", |_| Reply::status(500, "non"));
    dl.cdn.route("GET", "/get/other.zip", |_| {
        Reply::bytes("application/zip", album_zip())
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap();
    assert_eq!(files.len(), 2);
    let paths: Vec<_> = dl.cdn.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, vec!["/statdownload/album", "/get/other.zip"]);
}

#[test]
fn single_track_purchase_downloads_one_file() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p9", root.path(), &HashSet::new()).unwrap();
    assert_eq!(
        files,
        vec![("p9".to_string(), root.path().join("Solo Song.flac"))]
    );
    assert_eq!(
        std::fs::read(root.path().join("Solo Song.flac")).unwrap(),
        b"SOLO"
    );
    assert_eq!(names(root.path()), vec!["Solo Song.flac"]);
    // `download` : le titre seul dans `out`, un titre d'album introuvable
    let mut out = Vec::new();
    c.download(&rref(&c, "p9"), &mut out, &mut |_, _| true)
        .unwrap();
    assert_eq!(out, b"SOLO");
    let err = c
        .download(&rref(&c, "p1#1"), &mut Vec::new(), &mut |_, _| true)
        .unwrap_err();
    assert_eq!(err, SourceError::NotFound);
}

#[test]
fn single_track_extension_falls_back_to_format_table() {
    let dl = dl_fakes();
    let cdn_base = dl.cdn.base.clone();
    dl.site.route("GET", "/dl-t9", move |_| {
        Reply::html(pagedata(
            509,
            &format!(r#"{{"aac-hi":{{"url":"{cdn_base}/download/track?{SECRET_Q}"}}}}"#),
        ))
    });
    dl.cdn.route("GET", "/download/track", |_| {
        Reply::bytes("audio/mp4", b"AAC".to_vec())
    });
    let c = dl_client(&dl, Some("aac-hi"));
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p9", root.path(), &HashSet::new()).unwrap();
    assert_eq!(files[0].1, root.path().join("Solo Song.m4a"));
}

#[test]
fn skip_leaves_downloaded_titles_alone() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("01 - One.flac"), b"OLD").unwrap();
    let skip: HashSet<_> = [rref(&c, "p1#1")].into();
    let files = get_album(&c, "p1", root.path(), &skip).unwrap();
    assert_eq!(
        files,
        vec![("p1#2".to_string(), root.path().join("02 - Two.flac"))]
    );
    assert_eq!(
        std::fs::read(root.path().join("01 - One.flac")).unwrap(),
        b"OLD"
    );
    assert_eq!(
        names(root.path()),
        vec!["01 - One.flac", "02 - Two.flac", "cover.jpg"]
    );
}

#[test]
fn name_collision_gets_suffix() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("02 - Two.flac"), b"OTHER").unwrap();
    std::fs::write(root.path().join("cover.jpg"), b"MINE").unwrap();
    let files = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap();
    assert_eq!(
        files[1],
        ("p1#2".to_string(), root.path().join("02 - Two (2).flac"))
    );
    assert_eq!(
        std::fs::read(root.path().join("02 - Two.flac")).unwrap(),
        b"OTHER"
    );
    assert_eq!(
        std::fs::read(root.path().join("02 - Two (2).flac")).unwrap(),
        b"TWO"
    );
    // une pochette déjà là n'est pas remplacée
    assert_eq!(
        std::fs::read(root.path().join("cover.jpg")).unwrap(),
        b"MINE"
    );
}

#[test]
fn entries_without_numbers_map_in_alphabetical_order() {
    let dl = dl_fakes();
    dl.cdn.route("GET", "/download/album", |_| {
        Reply::bytes(
            "application/zip",
            zip_of(&[("b.flac", b"SECOND"), ("a.flac", b"FIRST")]),
        )
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap();
    assert_eq!(files[0].1, root.path().join("01 - One.flac"));
    assert_eq!(std::fs::read(&files[0].1).unwrap(), b"FIRST");
    assert_eq!(std::fs::read(&files[1].1).unwrap(), b"SECOND");
}

#[test]
fn zip_slip_entry_is_rejected_and_dir_untouched() {
    for bad in [
        "../evil.flac",
        "a/b.flac",
        "/abs.flac",
        "x\\evil.flac",
        "..",
    ] {
        let dl = dl_fakes();
        let zip = zip_of(&[("beta - First - 01 One.flac", b"ONE"), (bad, b"EVIL")]);
        // l'archive se lit : c'est bien le nom de l'entrée qui est refusé
        let ar = zip::ZipArchive::new(std::io::Cursor::new(zip.clone())).unwrap();
        assert_eq!(ar.name_for_index(1).unwrap().unwrap(), bad);
        dl.cdn.route("GET", "/download/album", move |_| {
            Reply::bytes("application/zip", zip.clone())
        });
        let c = dl_client(&dl, None);
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Album");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("keep.txt"), b"KEEP").unwrap();
        let before = (listing(&dir), listing(root.path()));
        let err = get_album(&c, "p1", &dir, &HashSet::new()).unwrap_err();
        assert_eq!(err, SourceError::Server("archive invalide".into()), "{bad}");
        assert_eq!((listing(&dir), listing(root.path())), before, "{bad}");
        assert!(!root.path().join("evil.flac").exists());
        // dossier créé par l'appel : supprimé
        let fresh = root.path().join("New").join("Album");
        get_album(&c, "p1", &fresh, &HashSet::new()).unwrap_err();
        assert!(!root.path().join("New").exists(), "{bad}");
    }
}

#[test]
fn dots_inside_a_title_are_not_a_path() {
    let dl = dl_fakes();
    dl.cdn.route("GET", "/download/album", |_| {
        Reply::bytes(
            "application/zip",
            zip_of(&[
                ("beta - First - 01 Wait....flac", b"ONE"),
                ("beta - First - 02 Two.flac", b"TWO"),
            ]),
        )
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap();
    assert_eq!(files[0].1, root.path().join("01 - One.flac"));
}

#[test]
fn cancel_mid_zip_restores_dir() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    // dossier existant : le premier titre déjà renommé est retiré
    std::fs::write(root.path().join("keep.txt"), b"KEEP").unwrap();
    let before = listing(root.path());
    let mut n = 0;
    let err = c
        .download_album(
            &rref(&c, "p1"),
            root.path(),
            &HashSet::new(),
            &mut |_, _| {
                n += 1;
                n == 1
            },
        )
        .unwrap_err();
    assert_eq!(err, SourceError::Cancelled);
    assert!(n >= 2);
    assert_eq!(listing(root.path()), before);
    // dossier créé par l'appel : supprimé
    let dir = root.path().join("New");
    let mut n = 0;
    let err = c
        .download_album(&rref(&c, "p1"), &dir, &HashSet::new(), &mut |_, _| {
            n += 1;
            n == 1
        })
        .unwrap_err();
    assert_eq!(err, SourceError::Cancelled);
    assert!(!dir.exists());
    assert_eq!(listing(root.path()), before);
}

#[test]
fn cancel_during_transfer_reports_per_chunk() {
    let dl = dl_fakes();
    let big = vec![7u8; 300 * 1024];
    let zip = zip_of(&[("beta - First - 01 One.flac", &big)]);
    let len = zip.len() as u64;
    dl.cdn.route("GET", "/download/album", move |_| {
        Reply::bytes("application/zip", zip.clone())
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let before = listing(root.path());
    let mut calls = Vec::new();
    let err = c
        .download_album(
            &rref(&c, "p1"),
            root.path(),
            &HashSet::new(),
            &mut |d, t| {
                calls.push((d, t));
                calls.len() < 3
            },
        )
        .unwrap_err();
    assert_eq!(err, SourceError::Cancelled);
    assert_eq!(calls.len(), 3);
    assert!(
        calls
            .iter()
            .all(|(d, t)| *d <= 64 * 1024 * 3 && *t == Some(len))
    );
    assert_eq!(listing(root.path()), before);
}

#[test]
fn missing_format_message() {
    let dl = dl_fakes();
    let c = dl_client(&dl, Some("mp3-v0"));
    let root = tempfile::tempdir().unwrap();
    let err = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap_err();
    assert_eq!(err.to_string(), "format MP3 V0 indisponible sur Bandcamp");
    assert!(listing(root.path()).is_empty());
}

#[test]
fn expired_link_message_and_cache_dropped() {
    let dl = dl_fakes();
    dl.cdn.route("GET", "/download/album", |_| {
        Reply::html(r#"<div class="email-reauth-error">expired</div>"#)
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let err = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Lien Bandcamp expiré : recharge la collection"
    );
    assert!(listing(root.path()).is_empty());
    let posts = |dl: &Dl| {
        dl.site
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .count()
    };
    let before = posts(&dl);
    c.artists().unwrap();
    assert!(posts(&dl) > before, "la collection est rechargée");
}

#[test]
fn bad_file_responses_are_errors_without_urls() {
    let cases: [(Reply, SourceError); 3] = [
        (
            Reply::html("<html>oops</html>"),
            SourceError::Server("réponse inattendue".into()),
        ),
        (
            Reply::bytes("application/zip", Vec::new()),
            SourceError::Server("fichier vide".into()),
        ),
        (
            Reply::status(500, "boom"),
            SourceError::Server("HTTP 500".into()),
        ),
    ];
    for (reply, want) in cases {
        let dl = dl_fakes();
        let reply = std::sync::Mutex::new(Some(reply));
        dl.cdn.route("GET", "/download/album", move |_| {
            reply
                .lock()
                .unwrap()
                .take()
                .unwrap_or(Reply::status(404, ""))
        });
        let c = dl_client(&dl, None);
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Album");
        let err = get_album(&c, "p1", &dir, &HashSet::new()).unwrap_err();
        assert_eq!(err, want);
        assert_no_secret(&err);
        assert!(!dir.exists());
    }
    // hôte injoignable : l'erreur ne montre pas l'URL
    let dl = dl_fakes();
    dl.site.route("GET", "/dl-a1", |_| {
        Reply::html(pagedata(
            501,
            &format!(r#"{{"flac":{{"url":"http://127.0.0.1:1/download/album?{SECRET_Q}"}}}}"#),
        ))
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let err = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap_err();
    assert!(matches!(err, SourceError::Unreachable(_)), "{err:?}");
    assert_no_secret(&err);
}

#[test]
fn disposition_extension_must_be_audio() {
    let dl = dl_fakes();
    dl.cdn.route("GET", "/download/track", |_| {
        Reply::bytes("audio/flac", b"SOLO".to_vec())
            .header("Content-Disposition", r#"attachment; filename="x.html""#)
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p9", root.path(), &HashSet::new()).unwrap();
    assert_eq!(files[0].1, root.path().join("Solo Song.flac"));
}

#[test]
fn hidden_reauth_template_on_redownload_page_still_downloads() {
    let dl = dl_fakes();
    let cdn_base = dl.cdn.base.clone();
    dl.site.route("GET", "/dl-a1", move |_| {
        let page = pagedata(
            501,
            &format!(r#"{{"flac":{{"url":"{cdn_base}/download/album?id=501&{SECRET_Q}"}}}}"#),
        );
        Reply::html(page.replace(
            "</html>",
            r#"<div class="email-reauth-error" style="display:none">Lien expiré</div></html>"#,
        ))
    });
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let files = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap();
    assert_eq!(files.len(), 2);
}

#[test]
fn all_titles_skipped_downloads_nothing() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Album");
    let skip: HashSet<_> = [rref(&c, "p1#1"), rref(&c, "p1#2")].into();
    assert_eq!(get_album(&c, "p1", &dir, &skip).unwrap(), vec![]);
    assert!(dl.cdn.requests().is_empty());
    assert!(!dir.exists());
}

// ----- Achats `p…`, fan_id de secours, redirections, session expirée -----

#[test]
fn p_items_are_singles_by_tralbum_or_item_type() {
    let json = r#"{"items":[
        {"band_name":"B","item_title":"Only tralbum","tralbum_type":"t","sale_item_type":"p","sale_item_id":1,"token":"x"},
        {"band_name":"B","item_title":"Only item","item_type":"track","sale_item_type":"p","sale_item_id":2,"token":"y"},
        {"band_name":"B","item_title":"Album","item_type":"album","tralbum_type":"a","tralbum_id":77,"sale_item_type":"p","sale_item_id":3,"token":"z"}
    ],"tracklists":{"a77":[{"title":"T1","track_num":1}]}}"#;
    let page = super::parse::parse_page(json).unwrap();
    let flags: Vec<_> = page
        .items
        .iter()
        .map(|i| (i.key.as_str(), i.single))
        .collect();
    assert_eq!(flags, vec![("p1", true), ("p2", true), ("p3", false)]);
    // titres rangés sous `<tralbum_type><tralbum_id>` : retrouvés par la clé de l'achat
    assert_eq!(page.tracklists["p3"][0].title, "T1");
}

#[test]
fn p_single_downloads_as_one_file_and_p_album_is_an_album() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    let single = c.album_of(&rref(&c, "p9")).unwrap();
    assert_eq!(single.track_count, 1);
    let album = c.album_of(&rref(&c, "p1#2")).unwrap();
    assert_eq!(album.r#ref.item, "p1");
    assert_eq!(album.track_count, 2);
    let mut out = Vec::new();
    c.download(&rref(&c, "p9"), &mut out, &mut |_, _| true)
        .unwrap();
    assert_eq!(out, b"SOLO");
    let err = c
        .download(&rref(&c, "p1"), &mut Vec::new(), &mut |_, _| true)
        .unwrap_err();
    assert_eq!(err, SourceError::NotFound);
}

const SUMMARY: &str = "/api/fan/2/collection_summary";

#[test]
fn fan_id_falls_back_to_collection_summary() {
    let fake = collection_fake();
    fake.route("GET", "/", |_| Reply::html("<html>no blob</html>"));
    fake.route("GET", SUMMARY, |_| {
        Reply::json(r#"{"fan_id":42,"collection_summary":{"fan_id":42}}"#)
    });
    let c = client(&fake);
    c.ping().unwrap();
    let summary = fake.requests().into_iter().find(|r| r.path == SUMMARY);
    assert_eq!(
        summary.unwrap().cookie.as_deref(),
        Some(&format!("identity={COOKIE}")[..])
    );
    // la collection est chargée avec ce fan_id (vérifié par la route POST)
    assert_eq!(c.artists().unwrap().len(), 4);
    // ni la page ni le résumé : session expirée
    let fake = Fake::start();
    fake.route("GET", "/", |_| Reply::html("<html>no blob</html>"));
    fake.route("GET", SUMMARY, |_| Reply::json(r#"{"error":true}"#));
    assert_eq!(client(&fake).ping().unwrap_err().to_string(), AUTH);
}

#[test]
fn challenge_on_homepage_does_not_try_the_summary() {
    let fake = Fake::start();
    fake.route("GET", "/", |_| {
        Reply::html("<title>Client Challenge</title>")
    });
    fake.route("GET", SUMMARY, |_| Reply::json(r#"{"fan_id":42}"#));
    assert_eq!(client(&fake).ping().unwrap_err().to_string(), CHALLENGE);
    assert!(fake.requests().iter().all(|r| r.path != SUMMARY));
}

#[test]
fn resolve_keeps_relative_locations_relative() {
    let base = "https://bandcamp.com/a/b?x=1";
    for (loc, want) in [
        (
            "/login?from=https://x",
            "https://bandcamp.com/login?from=https://x",
        ),
        ("https://other.tld/x", "https://other.tld/x"),
        ("HTTPS://Other.tld/x", "HTTPS://Other.tld/x"),
        ("Http://other.tld/x", "Http://other.tld/x"),
        ("//cdn.tld/f?u=http://x", "https://cdn.tld/f?u=http://x"),
        (
            "next?u=https://x",
            "https://bandcamp.com/a/next?u=https://x",
        ),
    ] {
        assert_eq!(resolve(base, loc), want, "{loc}");
    }
    assert_eq!(
        resolve("https://bandcamp.com/a/b?q=c/d", "n"),
        "https://bandcamp.com/a/n"
    );
    assert_eq!(
        resolve("https://bandcamp.com", "n"),
        "https://bandcamp.com/n"
    );
    // `//hôte` : nouvelle autorité, le cookie n'y va pas
    let site = "https://bandcamp.com";
    assert!(!same_origin(
        site,
        &resolve("https://bandcamp.com/x", "//evil.tld/x")
    ));
    assert!(same_origin(
        site,
        &resolve("https://bandcamp.com/x", "//bandcamp.com/y")
    ));
}

#[test]
fn relative_redirect_with_url_in_query_is_followed_on_same_origin() {
    let fake = Fake::start();
    fake.route("GET", "/img/a77_2.jpg", |_| {
        Reply::redirect("/img/moved.jpg?from=https://elsewhere.tld/x")
    });
    fake.route("GET", "/img/moved.jpg", |_| Reply::html("img"));
    let c = client(&fake);
    assert_eq!(c.cover("77", 300).unwrap(), b"img");
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[1].cookie.is_some());
}

fn count(fake: &Fake, method: &str, path: &str) -> usize {
    fake.requests()
        .iter()
        .filter(|r| r.method == method && r.path == path)
        .count()
}

#[test]
fn expired_session_on_redownload_page_is_auth_and_drops_cache() {
    for reply in [
        || Reply::redirect("/login?from=https://bandcamp.com/download"),
        || Reply::status(403, "forbidden"),
        || Reply::status(401, "nope"),
    ] {
        let dl = dl_fakes();
        let c = dl_client(&dl, None);
        c.artists().unwrap();
        dl.site.route("GET", "/dl-a1", move |_| reply());
        let root = tempfile::tempdir().unwrap();
        let err = get_album(&c, "p1", root.path(), &HashSet::new()).unwrap_err();
        assert_eq!(err.to_string(), AUTH);
        assert!(listing(root.path()).is_empty());
        // fan_id et collection oubliés : tout est relu
        let (homes, posts) = (count(&dl.site, "GET", "/"), count(&dl.site, "POST", COLL));
        c.artists().unwrap();
        assert_eq!(count(&dl.site, "GET", "/"), homes + 1);
        assert!(count(&dl.site, "POST", COLL) > posts);
    }
}

const COLL: &str = "/api/fancollection/1/collection_items";

#[test]
fn expired_session_on_collection_is_auth() {
    let dl = dl_fakes();
    let c = dl_client(&dl, None);
    c.ping().unwrap();
    let cases: [fn() -> Reply; 4] = [
        || Reply::json(r#"{"error":true,"error_message":"No auth: please log in"}"#),
        || Reply::status(401, "nope"),
        || Reply::status(403, "nope"),
        || Reply::redirect("/login?from=https://bandcamp.com/x"),
    ];
    for (n, reply) in cases.into_iter().enumerate() {
        dl.site.route("POST", COLL, move |_| reply());
        assert_eq!(c.artists().unwrap_err().to_string(), AUTH, "cas {n}");
        // fan_id oublié : relu au prochain essai
        assert_eq!(count(&dl.site, "GET", "/"), n + 1);
    }
    // une autre erreur JSON reste une réponse invalide
    dl.site.route("POST", COLL, |_| {
        Reply::json(r#"{"error":true,"error_message":"busy"}"#)
    });
    assert_eq!(
        c.artists().unwrap_err(),
        SourceError::Server("réponse invalide".into())
    );
}

// ----- Catalogue et écoute -----

/// Jeton secret des adresses d'écoute : ne sort dans aucune erreur ni `Debug`.
const SECRET_STREAM: &str = "SECRET_STREAM";

fn stream_client(fake: &Fake) -> BandcampClient {
    client(fake).with_page_gap(Duration::ZERO)
}

/// Collection d'une page : `p1` avec `tracklists` (2 titres), puis `items` sans
/// `tracklists`, puis le titre seul `p9`.
fn catalog_fake(extra_items: &[String]) -> Fake {
    catalog_fake_at(extra_items, None)
}

/// Comme `catalog_fake`, les pages d'album (`item_url`) servies par `album_base` s'il
/// est donné, sinon par le site lui-même.
fn catalog_fake_at(extra_items: &[String], album_base: Option<String>) -> Fake {
    let fake = Fake::start();
    fake.route("GET", "/", |_| Reply::html(home("42")));
    let base = album_base.unwrap_or_else(|| fake.base.clone());
    let mut items = vec![item("beta", "First", "a", 1, "z1", "")];
    items.extend(extra_items.iter().cloned());
    items.push(item("Beta", "Solo Song", "t", 9, "z9", ""));
    let items = items.join(",");
    fake.route("POST", COLL, move |req| {
        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        let token = body["older_than_token"].as_str().unwrap();
        if !token.ends_with(":0:a::") {
            return Reply::json(r#"{"items":[],"redownload_urls":{}}"#);
        }
        Reply::json(
            format!(
                r#"{{"items":[{items}],"tracklists":{{"p1":[{{"title":"One","track_num":1}},{{"title":"Two","track_num":2}}]}},"redownload_urls":{{}}}}"#
            )
            .replace("ALBUM_URL", &base),
        )
    });
    fake
}

/// Page d'album : `trackinfo` de (numéro, titre, adresse `mp3-128` ou rien).
fn tralbum(tracks: &[(u32, &str, Option<String>)]) -> String {
    let info: Vec<serde_json::Value> = tracks
        .iter()
        .map(|(n, title, url)| {
            let file = match url {
                Some(u) => serde_json::json!({ "mp3-128": u }),
                None => serde_json::Value::Null,
            };
            serde_json::json!({ "title": title, "track_num": n, "file": file })
        })
        .collect();
    let json = serde_json::json!({ "trackinfo": info })
        .to_string()
        .replace('&', "&amp;")
        .replace('"', "&quot;");
    format!(r#"<html><div id="pagedata" data-tralbum="{json}"></div></html>"#)
}

/// Adresse d'écoute d'une autre origine (`localhost` au lieu de `127.0.0.1`).
fn stream_url(fake: &Fake, name: &str) -> String {
    let port = fake.base.rsplit(':').next().unwrap();
    format!("http://localhost:{port}/stream/{name}?token={SECRET_STREAM}&x=1")
}

fn audio(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// Fichier servi avec la gestion de `Range: bytes=N-` (206 et `Content-Range`).
fn serve_ranged(data: Vec<u8>) -> impl Fn(&crate::remote::fake_http::Req) -> Reply + Send + Sync {
    move |req| match req.range.as_deref().and_then(|r| r.strip_prefix("bytes=")) {
        Some(r) => {
            let from: usize = r.trim_end_matches('-').parse().unwrap();
            let len = data.len();
            Reply::bytes("audio/mpeg", data[from..].to_vec())
                .with_status(206)
                .header("Content-Range", &format!("bytes {from}-{}/{len}", len - 1))
        }
        None => Reply::bytes("audio/mpeg", data.clone()),
    }
}

/// Faux Bandcamp avec l'album `p2` (3 titres, le 3e sans écoute) et le titre seul `p9`.
fn streaming_fake(data: &[u8]) -> Fake {
    let fake = catalog_fake(&[item("Alpha", "Second", "a", 2, "z2", "")]);
    let page = tralbum(&[
        (1, "S1", Some(stream_url(&fake, "1"))),
        (2, "S2", Some(stream_url(&fake, "2"))),
        (3, "Bonus", None),
    ]);
    fake.route("GET", "/a2", move |_| Reply::html(page.clone()));
    let single = tralbum(&[(1, "Solo Song", Some(stream_url(&fake, "9")))]);
    fake.route("GET", "/t9", move |_| Reply::html(single.clone()));
    for n in ["1", "2", "9"] {
        fake.route("GET", &format!("/stream/{n}"), serve_ranged(data.to_vec()));
    }
    fake
}

fn read_all(body: StreamBody) -> Vec<u8> {
    let mut out = Vec::new();
    let mut reader = body.reader;
    reader.read_to_end(&mut out).unwrap();
    out
}

fn assert_no_leak(text: &str) {
    assert!(
        !text.contains(SECRET_STREAM) && !text.contains("http") && !text.contains("s3cr3t"),
        "{text}"
    );
}

#[test]
fn catalog_uses_tracklists_then_album_pages() {
    let fake = catalog_fake(&[item("Alpha", "Second", "a", 2, "z2", "")]);
    let page = tralbum(&[(1, "A", None), (2, "B", None), (3, "C", None)]);
    fake.route("GET", "/a2", move |_| Reply::html(page.clone()));
    let c = stream_client(&fake);
    let mut seen = Vec::new();
    let tracks = c.catalog(&mut |n| seen.push(n)).unwrap();
    let refs: Vec<(&str, Option<&str>)> = tracks
        .iter()
        .map(|t| (t.r#ref.item.as_str(), t.album_id.as_deref()))
        .collect();
    assert_eq!(
        refs,
        vec![
            ("p1#1", Some("p1")),
            ("p1#2", Some("p1")),
            ("p2#1", Some("p2")),
            ("p2#2", Some("p2")),
            ("p2#3", Some("p2")),
            ("p9", Some("p9")),
        ]
    );
    assert_eq!(tracks[4].title, "C");
    assert_eq!(count(&fake, "GET", "/a1"), 0);
    assert_eq!(count(&fake, "GET", "/a2"), 1);
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
    assert_eq!(seen.last(), Some(&6));
}

#[test]
fn catalog_skips_an_unreadable_album_page() {
    let fake = catalog_fake(&[
        item("Alpha", "Gone", "a", 2, "z2", ""),
        item("Alpha", "Odd", "a", 3, "z3", ""),
    ]);
    // `/a2` n'a pas de route : 404
    fake.route("GET", "/a3", |_| Reply::html("<html>no tralbum</html>"));
    let c = stream_client(&fake);
    let tracks = c.catalog(&mut |_| {}).unwrap();
    let refs: Vec<&str> = tracks.iter().map(|t| t.r#ref.item.as_str()).collect();
    assert_eq!(refs, vec!["p1#1", "p1#2", "p9"]);
    assert_eq!(count(&fake, "GET", "/a2"), 1);
    assert_eq!(count(&fake, "GET", "/a3"), 1);
}

#[test]
fn catalog_fails_on_challenge_or_lost_session() {
    let fake = catalog_fake(&[]);
    let c = stream_client(&fake);
    assert_eq!(c.catalog(&mut |_| {}).unwrap().len(), 3);
    let posts = count(&fake, "POST", COLL);
    fake.route("POST", COLL, |_| {
        Reply::html("<title>Client Challenge</title>")
    });
    assert_eq!(c.catalog(&mut |_| {}), Err(plain(CHALLENGE)));
    // le cache de collection est intact : pas de nouvelle lecture
    assert_eq!(c.artists().unwrap().len(), 2);
    assert_eq!(count(&fake, "POST", COLL), posts + 1);
    fake.route("POST", COLL, |_| {
        Reply::json(r#"{"error":true,"error_message":"No auth: please log in"}"#)
    });
    assert_eq!(c.catalog(&mut |_| {}), Err(plain(AUTH)));

    // une page d'album bloquée ou en erreur serveur fait échouer toute la lecture
    for (reply, want) in [
        (
            (|| Reply::html("<title>Client Challenge</title>")) as fn() -> Reply,
            plain(CHALLENGE),
        ),
        (
            || Reply::status(500, "oops"),
            SourceError::Server("HTTP 500".into()),
        ),
    ] {
        let fake = catalog_fake(&[item("Alpha", "Second", "a", 2, "z2", "")]);
        fake.route("GET", "/a2", move |_| reply());
        let c = stream_client(&fake);
        assert_eq!(c.catalog(&mut |_| {}), Err(want));
    }
}

#[test]
fn open_stream_reads_mp3_128_without_cookie() {
    let data = audio(3000);
    let fake = streaming_fake(&data);
    let c = stream_client(&fake);
    let body = c.open_stream(&rref(&c, "p2#2"), 0).unwrap();
    assert_eq!(body.ext, "mp3");
    assert_eq!(body.total, Some(3000));
    assert_eq!(read_all(body), data);
    let reqs = fake.requests();
    let stream: Vec<_> = reqs
        .iter()
        .filter(|r| r.path.starts_with("/stream/"))
        .collect();
    assert_eq!(stream.len(), 1);
    assert_eq!(stream[0].path, "/stream/2");
    assert_eq!(stream[0].cookie, None);
    assert_eq!(stream[0].range, None);
    // titre acheté seul : l'unique entrée de sa page
    let body = c.open_stream(&rref(&c, "p9"), 0).unwrap();
    assert_eq!(read_all(body), data);
    assert_eq!(count(&fake, "GET", "/stream/9"), 1);
    // achat inconnu
    assert_eq!(
        c.open_stream(&rref(&c, "p77#1"), 0).err(),
        Some(SourceError::NotFound)
    );
}

#[test]
fn open_stream_resumes_with_range() {
    let data = audio(5000);
    let fake = streaming_fake(&data);
    let c = stream_client(&fake);
    let body = c.open_stream(&rref(&c, "p2#1"), 1000).unwrap();
    assert_eq!(body.total, Some(5000));
    assert_eq!(read_all(body), data[1000..]);
    let reqs = fake.requests();
    let stream = reqs.iter().find(|r| r.path == "/stream/1").unwrap();
    assert_eq!(stream.range.as_deref(), Some("bytes=1000-"));
    // le serveur ignore la reprise : erreur, mais pas « pas d'écoute »
    let whole = data.clone();
    fake.route("GET", "/stream/1", move |_| {
        Reply::bytes("audio/mpeg", whole.clone())
    });
    let err = c.open_stream(&rref(&c, "p2#1"), 1000).err().unwrap();
    assert_ne!(err, SourceError::NotFound);
    assert_no_leak(&err.to_string());
}

#[test]
fn open_stream_caches_the_page_for_ten_minutes() {
    assert_eq!(STREAM_TTL, Duration::from_secs(10 * 60));
    let fake = streaming_fake(&audio(100));
    let mut c = stream_client(&fake);
    c.open_stream(&rref(&c, "p2#1"), 0).unwrap();
    c.open_stream(&rref(&c, "p2#2"), 0).unwrap();
    assert_eq!(count(&fake, "GET", "/a2"), 1);
    // durée de vie écoulée : la page est relue
    c.stream_ttl = Duration::ZERO;
    c.open_stream(&rref(&c, "p2#1"), 0).unwrap();
    assert_eq!(count(&fake, "GET", "/a2"), 2);
}

#[test]
fn open_stream_rereads_the_page_once_after_403() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for refusal in [403, 404, 410] {
        let data = audio(5000);
        let fake = streaming_fake(&data);
        let reads = Arc::new(AtomicUsize::new(0));
        let (old, new) = (stream_url(&fake, "old"), stream_url(&fake, "new"));
        let r = reads.clone();
        fake.route("GET", "/a2", move |_| {
            let url = if r.fetch_add(1, Ordering::SeqCst) == 0 {
                old.clone()
            } else {
                new.clone()
            };
            Reply::html(tralbum(&[(1, "S1", Some(url))]))
        });
        fake.route("GET", "/stream/old", move |_| {
            Reply::status(refusal, "expired")
        });
        fake.route("GET", "/stream/new", serve_ranged(data.clone()));
        let c = stream_client(&fake);
        // reprise au milieu d'un titre : l'adresse a expiré
        let body = c.open_stream(&rref(&c, "p2#1"), 1000).unwrap();
        assert_eq!(body.total, Some(5000));
        assert_eq!(read_all(body), data[1000..]);
        assert_eq!(reads.load(Ordering::SeqCst), 2, "{refusal}");
        let new_req = fake
            .requests()
            .into_iter()
            .find(|r| r.path == "/stream/new")
            .unwrap();
        assert_eq!(new_req.range.as_deref(), Some("bytes=1000-"));
    }

    // les deux adresses refusées : pas d'écoute, page lue exactement 2 fois
    let fake = streaming_fake(&audio(10));
    for n in ["1", "2"] {
        fake.route("GET", &format!("/stream/{n}"), |_| Reply::status(403, "no"));
    }
    let c = stream_client(&fake);
    assert_eq!(
        c.open_stream(&rref(&c, "p2#1"), 0).err(),
        Some(SourceError::NotFound)
    );
    assert_eq!(count(&fake, "GET", "/a2"), 2);
    assert_eq!(count(&fake, "GET", "/stream/1"), 2);
    // la session n'est pas touchée : la collection reste en cache
    let posts = count(&fake, "POST", COLL);
    c.artists().unwrap();
    assert_eq!(count(&fake, "POST", COLL), posts);
}

#[test]
fn open_stream_title_without_file_is_not_found() {
    let fake = streaming_fake(&audio(10));
    let c = stream_client(&fake);
    assert_eq!(
        c.open_stream(&rref(&c, "p2#3"), 0).err(),
        Some(SourceError::NotFound)
    );
    // titre absent de la page
    assert_eq!(
        c.open_stream(&rref(&c, "p2#8"), 0).err(),
        Some(SourceError::NotFound)
    );
    assert_eq!(
        fake.requests()
            .iter()
            .filter(|r| r.path.starts_with("/stream/"))
            .count(),
        0
    );
}

#[test]
fn stream_urls_never_leak() {
    let fake = streaming_fake(&audio(100));
    let c = stream_client(&fake);
    c.open_stream(&rref(&c, "p2#1"), 0).unwrap();
    assert_no_leak(&format!("{c:?}"));
    let parsed =
        parse::album_page_streams(&tralbum(&[(1, "S", Some(stream_url(&fake, "1")))])).unwrap();
    assert_no_leak(&format!("{parsed:?}"));
    let mut errors = Vec::new();
    // refus répétés, reprise refusée, erreur serveur, hôte d'écoute injoignable
    fake.route("GET", "/stream/1", |_| Reply::status(403, "no"));
    errors.push(c.open_stream(&rref(&c, "p2#1"), 0).err().unwrap());
    fake.route("GET", "/stream/2", |_| {
        Reply::bytes("audio/mpeg", vec![1; 10])
    });
    errors.push(c.open_stream(&rref(&c, "p2#2"), 5).err().unwrap());
    fake.route("GET", "/stream/2", |_| Reply::status(500, "boom"));
    errors.push(c.open_stream(&rref(&c, "p2#2"), 0).err().unwrap());
    let dead = format!("http://localhost:1/stream/x?token={SECRET_STREAM}");
    fake.route("GET", "/t9", move |_| {
        Reply::html(tralbum(&[(1, "Solo", Some(dead.clone()))]))
    });
    errors.push(c.open_stream(&rref(&c, "p9"), 0).err().unwrap());
    assert!(
        matches!(errors[3], SourceError::Unreachable(_)),
        "{:?}",
        errors[3]
    );
    for e in &errors {
        assert_no_leak(&e.to_string());
        assert_no_leak(&format!("{e:?}"));
    }
    assert_no_leak(&format!("{c:?}"));
}

#[test]
fn refused_album_page_on_another_origin_is_not_session_loss() {
    for refusal in [401, 403, 404, 410] {
        let pages = Fake::start();
        pages.route("GET", "/a2", move |_| Reply::status(refusal, "no"));
        let fake = catalog_fake_at(
            &[item("Alpha", "Second", "a", 2, "z2", "")],
            Some(pages.base.clone()),
        );
        let c = stream_client(&fake);
        let tracks = c.catalog(&mut |_| {}).unwrap();
        let refs: Vec<&str> = tracks.iter().map(|t| t.r#ref.item.as_str()).collect();
        assert_eq!(refs, vec!["p1#1", "p1#2", "p9"], "{refusal}");
        assert_eq!(
            c.open_stream(&rref(&c, "p2#1"), 0).err(),
            Some(SourceError::NotFound),
            "{refusal}"
        );
        // fan_id et collection gardés : rien n'est relu
        let (homes, posts) = (count(&fake, "GET", "/"), count(&fake, "POST", COLL));
        c.artists().unwrap();
        assert_eq!(count(&fake, "GET", "/"), homes, "{refusal}");
        assert_eq!(count(&fake, "POST", COLL), posts, "{refusal}");
        assert!(pages.requests().iter().all(|r| r.cookie.is_none()));
    }
    // sur l'origine du site, un refus reste une session perdue
    let fake = catalog_fake(&[item("Alpha", "Second", "a", 2, "z2", "")]);
    fake.route("GET", "/a2", |_| Reply::status(403, "no"));
    assert_eq!(stream_client(&fake).catalog(&mut |_| {}), Err(plain(AUTH)));
    // une page de défi reste un blocage, même sur une autre origine
    let pages = Fake::start();
    pages.route("GET", "/a2", |_| {
        Reply::status(403, "<title>Client Challenge</title>")
    });
    let fake = catalog_fake_at(
        &[item("Alpha", "Second", "a", 2, "z2", "")],
        Some(pages.base.clone()),
    );
    assert_eq!(
        stream_client(&fake).catalog(&mut |_| {}),
        Err(plain(CHALLENGE))
    );
}

#[test]
fn open_stream_page_without_tralbum_is_not_found() {
    let fake = streaming_fake(&audio(10));
    fake.route("GET", "/a2", |_| Reply::html("<html>no tralbum</html>"));
    let c = stream_client(&fake);
    assert_eq!(
        c.open_stream(&rref(&c, "p2#1"), 0).err(),
        Some(SourceError::NotFound)
    );
}

#[test]
fn open_stream_uses_a_stale_collection() {
    let data = audio(100);
    let fake = streaming_fake(&data);
    let mut c = stream_client(&fake);
    c.artists().unwrap();
    let posts = count(&fake, "POST", COLL);
    // collection périmée et session expirée : l'écoute ne relit pas la collection
    c.collection_ttl = Duration::ZERO;
    fake.route("POST", COLL, |_| {
        Reply::json(r#"{"error":true,"error_message":"No auth: please log in"}"#)
    });
    let body = c.open_stream(&rref(&c, "p2#1"), 0).unwrap();
    assert_eq!(read_all(body), data);
    assert_eq!(count(&fake, "POST", COLL), posts);
    // achat absent de la collection périmée : elle est relue
    assert_eq!(
        c.open_stream(&rref(&c, "p77#1"), 0).err(),
        Some(plain(AUTH))
    );
    assert_eq!(count(&fake, "POST", COLL), posts + 1);
}
