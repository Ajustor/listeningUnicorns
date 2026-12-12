//! Sonde manuelle : `BANDCAMP_IDENTITY=… cargo run --example bandcamp_probe -p infrastructure`.
//! N'affiche jamais le cookie, seulement des comptes ou le message d'erreur.

use application::ports::music_source_port::MusicSourcePort;
use domain::entities::source::{Source, SourceId, SourceKind};
use infrastructure::remote::bandcamp::{parse_identity, BandcampClient};

fn main() {
    let Some(identity) = std::env::var("BANDCAMP_IDENTITY")
        .ok()
        .and_then(|v| parse_identity(&v))
    else {
        eprintln!("BANDCAMP_IDENTITY absent ou vide");
        std::process::exit(2);
    };
    let source = Source {
        id: SourceId::new(),
        kind: SourceKind::Bandcamp,
        name: "bandcamp".into(),
        base_url: "https://bandcamp.com".into(),
        user: String::new(),
        format: None,
    };
    let client = BandcampClient::new(&source, identity);
    if let Err(e) = run(&client) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run(client: &BandcampClient) -> Result<(), domain::errors::SourceError> {
    client.ping()?;
    println!("fan ok");
    let artists = client.artists()?;
    let (mut items, mut albums, mut tracks) = (0, 0, 0);
    for artist in &artists {
        for album in client.artist_albums(&artist.r#ref)? {
            items += 1;
            if album.track_count != 1 {
                albums += 1;
            }
            tracks += client.album_tracks(&album.r#ref)?.len();
        }
    }
    println!("{items} éléments, {albums} albums, {tracks} titres");
    Ok(())
}
