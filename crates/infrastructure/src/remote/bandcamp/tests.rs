use super::fake::{Fake, Reply};
use super::parse::decode_entities;
use super::*;
use domain::entities::source::SourceKind;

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

fn item(band: &str, title: &str, kind: &str, id: u64, token: &str, extra: &str) -> String {
    let item_type = if kind == "p" {
        "package"
    } else if kind == "t" {
        "track"
    } else {
        "album"
    };
    format!(
        r#"{{"band_name":"{band}","item_title":"{title}","item_type":"{item_type}","sale_item_type":"{kind}","sale_item_id":{id},"item_art_id":{},"item_url":"ALBUM_URL/{kind}{id}","token":"{token}"{extra}}}"#,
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
                    r#"{{"items":[{},{},{},{},{}],"tracklists":{{"a1":[{{"title":"One","track_num":1,"duration":61.5}},{{"title":"Two","track_num":2}}]}},"redownload_urls":{{}}}}"#,
                    item("beta", "First", "a", 1, "p1a", ""),
                    item("Alpha", "Second", "a", 2, "p1b", ""),
                    item("Zed", "Box", "p", 5, "p1c", ""),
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
    assert_eq!(albums[0].r#ref.item, "t9");
    assert_eq!(albums[0].cover.as_deref(), Some("1009"));
    let first = c.artist_albums(&artists[2].r#ref).unwrap();
    assert_eq!(first[0].r#ref.item, "a1");
    assert_eq!(first[0].track_count, 2);
}

#[test]
fn album_tracks_from_tracklists_or_album_page() {
    let fake = collection_fake();
    let page = r#"<div data-tralbum="{&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;Page A&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:10.0},{&quot;title&quot;:&quot;Page B&quot;,&quot;track_num&quot;:2}]}"></div>"#;
    fake.route("GET", "/a2", move |_| Reply::html(page));
    let c = client(&fake);
    let t = c.album_tracks(&rref(&c, "a1")).unwrap();
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].title, "One");
    assert_eq!(t[0].r#ref.item, "a1#1");
    assert_eq!(t[0].duration, Some(Duration::from_secs_f64(61.5)));
    assert_eq!(t[0].suffix, "flac");
    assert_eq!(t[1].r#ref.item, "a1#2");
    let before = fake.hits();
    let t = c.album_tracks(&rref(&c, "a2")).unwrap();
    assert_eq!(t[1].title, "Page B");
    assert_eq!(t[1].r#ref.item, "a2#2");
    assert_eq!(fake.hits(), before + 1);
    // la page est gardée dans le cache
    c.album_tracks(&rref(&c, "a2")).unwrap();
    assert_eq!(fake.hits(), before + 1);
    // titre acheté seul
    let single = c.album_tracks(&rref(&c, "t9")).unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].r#ref.item, "t9");
}

#[test]
fn album_of_accepts_track_album_and_single_refs() {
    let fake = collection_fake();
    let c = client(&fake);
    let of_track = c.album_of(&rref(&c, "a1#2")).unwrap();
    assert_eq!(of_track.r#ref.item, "a1");
    assert_eq!(of_track.title, "First");
    let of_album = c.album_of(&rref(&c, "a1")).unwrap();
    assert_eq!(of_album, of_track);
    let single = c.album_of(&rref(&c, "t9")).unwrap();
    assert_eq!(single.title, "Solo Song");
    assert_eq!(single.track_count, 1);
    assert_eq!(c.album_of(&rref(&c, "a999#1")), None);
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
    assert_eq!(r.albums[0].r#ref.item, "a2");
    let r = c.search("two").unwrap();
    assert_eq!(r.tracks.len(), 1);
    assert_eq!(r.tracks[0].r#ref.item, "a1#2");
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
    let t = c.album_tracks(&rref(&c, "a2")).unwrap();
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
    });
    assert!(client(&fake).cover("77", 300).is_err());
    assert_eq!(fake.hits(), 6);
}
