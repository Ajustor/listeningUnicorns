use application::ports::music_source_port::MusicSourcePort;
use domain::entities::source::{RemoteRef, Source, SourceId, SourceKind};
use domain::errors::SourceError;
use infrastructure::remote::subsonic::{testing, token, SubsonicClient};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/subsonic/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn sid() -> SourceId {
    SourceId::new()
}

#[test]
fn token_matches_reference_vector() {
    assert_eq!(
        token("sesame", "c19b2d"),
        "26719a1196d2a940705a59634eb18eab"
    );
}

#[test]
fn endpoint_handles_subpath_and_trailing_slash() {
    assert_eq!(
        testing::endpoint("https://h/navidrome/", "ping"),
        "https://h/navidrome/rest/ping.view"
    );
    assert_eq!(
        testing::endpoint("https://h", "ping"),
        "https://h/rest/ping.view"
    );
}

#[test]
fn parse_artists_fixture() {
    let artists = testing::parse_artists(&fixture("artists"), &sid()).unwrap();
    assert_eq!(artists.len(), 3);
    assert_eq!(artists[0].name, "Aphex Twin");
    assert_eq!(artists[0].album_count, 3);
    assert_eq!(artists[0].r#ref.item, "ar-1");
}

#[test]
fn parse_artist_albums_fixture() {
    let albums = testing::parse_artist_albums(&fixture("artist"), &sid()).unwrap();
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].year, Some(1998));
    assert_eq!(albums[0].cover.as_deref(), Some("al-al-1"));
    assert_eq!(albums[1].year, None);
    assert_eq!(albums[1].track_count, 23);
}

#[test]
fn parse_album_fixture() {
    let tracks = testing::parse_album_tracks(&fixture("album"), &sid()).unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].title, "Wildlife Analysis");
    assert_eq!(tracks[0].track_number, Some(1));
    assert_eq!(tracks[0].duration, Some(Duration::from_secs(75)));
    assert_eq!(tracks[0].suffix, "mp3");
    assert_eq!(tracks[0].size, Some(1843200));
    assert_eq!(tracks[1].suffix, "flac");
}

#[test]
fn parse_search_fixture() {
    let r = testing::parse_search(&fixture("search3"), &sid()).unwrap();
    assert_eq!((r.artists.len(), r.albums.len(), r.tracks.len()), (1, 1, 1));
}

#[test]
fn ping_ok_fixture_parses() {
    testing::parse_ping(&fixture("ping_ok")).unwrap();
}

#[test]
fn failed_status_in_200_is_auth_error() {
    assert_eq!(
        testing::parse_ping(&fixture("ping_auth_failed")),
        Err(SourceError::Auth)
    );
}

#[test]
fn failed_codes_map_to_errors() {
    let mk = |code: u32| {
        format!(
            r#"{{"subsonic-response":{{"status":"failed","error":{{"code":{code},"message":"m"}}}}}}"#
        )
    };
    assert_eq!(testing::parse_ping(&mk(70)), Err(SourceError::NotFound));
    assert_eq!(testing::parse_ping(&mk(50)), Err(SourceError::Auth));
    assert_eq!(
        testing::parse_ping(&mk(0)),
        Err(SourceError::Server("m".into()))
    );
}

fn client_for(port: u16) -> (SubsonicClient, SourceId) {
    let source = Source {
        id: sid(),
        kind: SourceKind::Subsonic,
        name: "t".into(),
        base_url: format!("http://127.0.0.1:{port}"),
        user: "alice".into(),
        format: None,
    };
    let id = source.id.clone();
    (SubsonicClient::new(&source, "hunter2".into()), id)
}

fn serve_once(body: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: audio/mpeg\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    port
}

#[test]
fn download_streams_body_and_reports_progress() {
    let body: Vec<u8> = (0..204800u32).map(|i| (i % 251) as u8).collect();
    let port = serve_once(body.clone());
    let (client, id) = client_for(port);
    let mut out = Vec::new();
    let mut last = (0, None);
    let mut calls = 0;
    client
        .download(
            &RemoteRef {
                source: id,
                item: "s-1".into(),
            },
            &mut out,
            &mut |d, t| {
                last = (d, t);
                calls += 1;
                true
            },
        )
        .unwrap();
    assert_eq!(out, body);
    assert_eq!(last, (204800, Some(204800)));
    assert!(
        calls < 20,
        "progression par morceaux, pas par octet : {calls}"
    );
}

#[test]
fn progress_false_cancels_download() {
    let port = serve_once(vec![7u8; 204800]);
    let (client, id) = client_for(port);
    let mut out = Vec::new();
    let r = client.download(
        &RemoteRef {
            source: id,
            item: "s-1".into(),
        },
        &mut out,
        &mut |_, _| false,
    );
    assert_eq!(r, Err(SourceError::Cancelled));
}

#[test]
fn unreachable_error_hides_secrets() {
    // port fermé
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (client, _) = client_for(port);
    let err = client.ping().unwrap_err();
    assert!(matches!(err, SourceError::Unreachable(_)));
    let shown = format!("{err} {err:?} {client:?}");
    for bad in ["t=", "s=", "hunter2", "u=alice"] {
        assert!(!shown.contains(bad), "fuite {bad} dans {shown}");
    }
    // Détail court en français, jamais le nom anglais de l'erreur ureq.
    assert!(err.to_string().contains("connexion refusée"), "{err}");
    assert!(!err.to_string().contains("ConnectionFailed"), "{err}");
    assert!(
        err.to_string().contains(&format!("127.0.0.1:{port}")),
        "{err}"
    );
}

#[test]
fn transport_errors_read_in_french() {
    use ureq::ErrorKind as K;
    let cases = [
        (K::Dns, "hôte introuvable"),
        (K::ConnectionFailed, "connexion refusée"),
        (K::Io, "délai dépassé"),
        (K::InvalidUrl, "adresse invalide"),
        (K::BadStatus, "erreur réseau"),
        (K::TooManyRedirects, "erreur réseau"),
    ];
    for (kind, text) in cases {
        assert_eq!(testing::transport_detail(kind), text, "{kind:?}");
    }
}

// ---- Catalogue et flux ----

type Reply = (u16, Vec<(String, String)>, Vec<u8>);

/// Faux serveur qui répond à chaque requête via `handler(chemin+query, en-têtes)`
/// et garde les requêtes reçues.
fn serve_routes(
    handler: impl Fn(&str, &str) -> Reply + Send + 'static,
) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { break };
            let mut buf = [0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let target = req
                .lines()
                .next()
                .and_then(|l| l.split(' ').nth(1))
                .unwrap_or("")
                .to_string();
            let headers = req.split_once("\r\n").map_or("", |(_, h)| h).to_string();
            log.lock().unwrap().push(req.clone());
            let (code, hs, body) = handler(&target, &headers);
            let mut head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\n", body.len());
            for (k, v) in hs {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str("Connection: close\r\n\r\n");
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    (port, seen)
}

fn json_reply(body: String) -> Reply {
    (
        200,
        vec![("Content-Type".into(), "application/json".into())],
        body.into_bytes(),
    )
}

fn query_param(target: &str, key: &str) -> Option<String> {
    let q = target.split_once('?')?.1;
    q.split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(str::to_string))
}

fn songs_json(range: std::ops::Range<usize>) -> String {
    let songs: Vec<String> = range
        .map(|i| format!(r#"{{"id":"s-{i}","title":"T{i}","suffix":"mp3"}}"#))
        .collect();
    format!(
        r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","searchResult3":{{"song":[{}]}}}}}}"#,
        songs.join(",")
    )
}

#[test]
fn catalog_reads_pages_until_a_short_one() {
    let (port, seen) = serve_routes(|target, _| {
        assert!(target.contains("/search3.view"), "{target}");
        match query_param(target, "songOffset").as_deref() {
            Some("0") => json_reply(songs_json(0..500)),
            Some("500") => json_reply(songs_json(500..503)),
            other => panic!("songOffset inattendu {other:?}"),
        }
    });
    let (client, _) = client_for(port);
    let mut reported = Vec::new();
    let tracks = client.catalog(&mut |n| reported.push(n)).unwrap();
    assert_eq!(tracks.len(), 503);
    assert_eq!(reported, vec![500, 503]);
    let first = seen.lock().unwrap()[0].clone();
    for part in ["query=&", "artistCount=0", "albumCount=0", "songCount=500"] {
        assert!(first.contains(part), "{part} absent de {first}");
    }
}

#[test]
fn catalog_falls_back_to_albums_when_search_is_empty() {
    let (port, _) = serve_routes(|target, _| {
        if target.contains("/search3.view") {
            return json_reply(songs_json(0..0));
        }
        if target.contains("/getAlbumList2.view") {
            assert_eq!(
                query_param(target, "type").as_deref(),
                Some("alphabeticalByName")
            );
            assert_eq!(query_param(target, "size").as_deref(), Some("500"));
            return json_reply(match query_param(target, "offset").as_deref() {
                Some("0") => r#"{"subsonic-response":{"status":"ok","albumList2":{"album":[{"id":"al-1","name":"A"},{"id":"al-2","name":"B"}]}}}"#.into(),
                _ => r#"{"subsonic-response":{"status":"ok","albumList2":{}}}"#.into(),
            });
        }
        assert!(target.contains("/getAlbum.view"), "{target}");
        json_reply(fixture("album"))
    });
    let (client, _) = client_for(port);
    let mut reported = Vec::new();
    let tracks = client.catalog(&mut |n| reported.push(n)).unwrap();
    assert_eq!(tracks.len(), 4);
    assert_eq!(reported.last(), Some(&4));
}

#[test]
fn catalog_stops_at_first_error_without_partial_result() {
    let (port, _) = serve_routes(
        |target, _| match query_param(target, "songOffset").as_deref() {
            Some("0") => json_reply(songs_json(0..500)),
            _ => (500, vec![], b"boom".to_vec()),
        },
    );
    let (client, _) = client_for(port);
    let r = client.catalog(&mut |_| {});
    assert_eq!(r, Err(SourceError::Server("HTTP 500".into())));
}

fn track_ref(id: SourceId) -> RemoteRef {
    RemoteRef {
        source: id,
        item: "s-9".into(),
    }
}

fn client_with_format(port: u16, format: Option<&str>) -> (SubsonicClient, SourceId) {
    let source = Source {
        id: sid(),
        kind: SourceKind::Subsonic,
        name: "t".into(),
        base_url: format!("http://127.0.0.1:{port}"),
        user: "alice".into(),
        format: format.map(str::to_string),
    };
    let id = source.id.clone();
    (SubsonicClient::new(&source, "hunter2".into()), id)
}

fn audio_reply(ct: &str) -> Reply {
    (
        200,
        vec![("Content-Type".into(), ct.into())],
        vec![1u8; 100],
    )
}

#[test]
fn stream_url_carries_the_quality() {
    for (format, expected) in [
        (None, vec!["format=raw"]),
        (Some("mp3-192"), vec!["format=mp3", "maxBitRate=192"]),
        (Some("mp3-320"), vec!["format=mp3", "maxBitRate=320"]),
        (Some("mp3-128"), vec!["format=mp3", "maxBitRate=128"]),
    ] {
        let (port, seen) = serve_routes(|_, _| audio_reply("audio/mpeg"));
        let (client, id) = client_with_format(port, format);
        client.open_stream(&track_ref(id), 0).unwrap();
        let req = seen.lock().unwrap()[0].clone();
        assert!(req.contains("/stream.view?"), "{req}");
        assert!(req.contains("id=s-9"), "{req}");
        for part in &expected {
            assert!(req.contains(part), "{part} absent de {req}");
        }
        if format.is_none() {
            assert!(!req.contains("maxBitRate"), "{req}");
        }
        assert!(!req.to_lowercase().contains("range:"), "{req}");
    }
}

#[test]
fn stream_maps_content_type_to_extension() {
    for (ct, ext) in [
        ("audio/flac", "flac"),
        ("audio/mpeg", "mp3"),
        ("audio/ogg", "ogg"),
        ("audio/mp4", "m4a"),
        ("audio/x-weird", "mp3"),
    ] {
        let (port, _) = serve_routes(move |_, _| audio_reply(ct));
        let (client, id) = client_for(port);
        let body = client.open_stream(&track_ref(id), 0).unwrap();
        assert_eq!(body.ext, ext, "{ct}");
        assert_eq!(body.total, Some(100));
    }
}

#[test]
fn stream_resume_sends_range_and_computes_total() {
    let (port, seen) = serve_routes(|_, _| {
        (
            206,
            vec![
                ("Content-Type".into(), "audio/flac".into()),
                ("Content-Range".into(), "bytes 40-139/140".into()),
            ],
            vec![2u8; 100],
        )
    });
    let (client, id) = client_for(port);
    let body = client.open_stream(&track_ref(id), 40).unwrap();
    assert_eq!(body.total, Some(140));
    let req = seen.lock().unwrap()[0].clone();
    assert!(req.to_lowercase().contains("range: bytes=40-"), "{req}");
}

#[test]
fn stream_resume_refused_when_server_answers_200() {
    let (port, _) = serve_routes(|_, _| audio_reply("audio/mpeg"));
    let (client, id) = client_for(port);
    let r = client.open_stream(&track_ref(id), 40);
    assert_eq!(r.err(), Some(SourceError::Server("reprise refusée".into())));
}

#[test]
fn stream_errors_never_show_the_token() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (client, id) = client_for(port);
    let err = client.open_stream(&track_ref(id), 0).err().unwrap();
    let shown = format!("{err} {err:?} {client:?}");
    for bad in ["t=", "s=", "hunter2", "u=alice"] {
        assert!(!shown.contains(bad), "fuite {bad} dans {shown}");
    }
}
