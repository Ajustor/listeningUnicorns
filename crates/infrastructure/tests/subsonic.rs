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
