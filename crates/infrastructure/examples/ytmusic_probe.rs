//! Sonde manuelle YouTube Music, sans compte :
//! `cargo run --release --example ytmusic_probe -p infrastructure -- "artiste titre" [--play]`.
//! Vérifie la recherche, l'album, l'artiste et les nouveautés, puis décode un titre en entier
//! pendant qu'il arrive dans le cache de streaming. `--play` le joue aussi. Rien n'est gardé
//! sur le disque. À lancer quand YouTube a changé quelque chose.

use application::ports::media_resolver_port::{MediaResolver, Resolved};
use application::ports::music_source_port::MusicSourcePort;
use domain::entities::source::{Source as RemoteSource, SourceId, SourceKind};
use domain::entities::track::Track;
use infrastructure::audio::decoder::{self, Sound};
use infrastructure::remote::stream_cache::StreamCache;
use infrastructure::remote::ytmusic::YtMusicClient;
use rodio::{OutputStream, Sink, Source};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let play = args.iter().any(|a| a == "--play");
    args.retain(|a| a != "--play");
    if args.is_empty() {
        eprintln!("usage : ytmusic_probe \"artiste titre\" [--play]");
        std::process::exit(2);
    }
    if let Err(e) = run(&args.join(" "), play) {
        eprintln!("ÉCHEC : {e}");
        std::process::exit(1);
    }
}

fn run(query: &str, play: bool) -> Result<(), Box<dyn std::error::Error>> {
    let source = RemoteSource {
        id: SourceId::new(),
        kind: SourceKind::YouTubeMusic,
        name: "YouTube Music".into(),
        base_url: String::new(),
        user: String::new(),
        format: None,
    };
    let client = Arc::new(YtMusicClient::new(&source));
    client.ping()?;

    let new = client.featured()?;
    println!(
        "{} nouveautés, dont {:?}",
        new.len(),
        new.first().map(|a| (&a.title, &a.artist))
    );
    let found = client.search(query)?;
    println!(
        "{} titres, {} albums, {} artistes",
        found.tracks.len(),
        found.albums.len(),
        found.artists.len()
    );
    let artist = found.artists.first().ok_or("aucun artiste")?;
    let albums = client.artist_albums(&artist.r#ref)?;
    println!("{} : {} albums", artist.name, albums.len());
    for a in albums.iter().take(3) {
        println!("  {} · {} · {:?}", a.title, a.artist, a.year);
    }
    let first = found.tracks.into_iter().next().ok_or("aucun titre")?;
    println!(
        "titre : {} · {} · {}",
        first.title, first.artist, first.album
    );
    if let Some(id) = &first.album_id {
        let mut album = first.r#ref.clone();
        album.item = id.clone();
        for t in client.album_tracks(&album)?.iter().take(4) {
            println!(
                "  {:?} {} · {} · {:?}",
                t.track_number, t.title, t.artist, t.duration
            );
        }
    }
    let cover = client.cover(first.cover.as_deref().ok_or("pas de pochette")?, 320)?;
    if !cover.starts_with(&[0xff, 0xd8]) {
        return Err("pochette qui n'est pas un JPEG".into());
    }

    let dir = tempfile::tempdir()?;
    let cache = StreamCache::new(dir.path().to_path_buf(), u64::MAX);
    cache.set_client(source.id.clone(), client.clone());
    let mut track = Track::new(&*first.title, &*first.artist, &*first.album, PathBuf::new());
    track.remote = Some(first.r#ref.clone());

    let asked = Instant::now();
    let path = loop {
        match cache.resolve(&track) {
            Resolved::Ready(path) => break path,
            Resolved::Failed(why) => return Err(why.into()),
            Resolved::Pending if asked.elapsed() > Duration::from_secs(60) => {
                return Err("rien reçu en 60 s".into())
            }
            Resolved::Pending => std::thread::sleep(Duration::from_millis(10)),
        }
    };

    let open = || -> Result<Sound, Box<dyn std::error::Error>> {
        Ok(match cache.open_reader(&path) {
            Some(r) => decoder::open(r)?,
            None => decoder::open(std::fs::File::open(&path)?)?,
        })
    };
    let mut sound = open()?;
    let growing = cache.is_growing(&path);
    let rate = u64::from(sound.sample_rate()) * u64::from(sound.channels());
    println!(
        "premier son : {} ms (fichier {}, {} % reçus à présent)",
        asked.elapsed().as_millis(),
        if growing {
            "en cours d'arrivée"
        } else {
            "déjà complet"
        },
        (cache.received_share(&path).unwrap_or(1.0) * 100.0) as u32,
    );
    let mut samples = 0u64;
    let mut peak = 0u16;
    for s in sound.by_ref() {
        samples += 1;
        peak = peak.max(s.unsigned_abs());
    }
    let decoded = samples as f64 / rate as f64;
    println!(
        "décodé : {decoded:.1} s, en {} ms",
        asked.elapsed().as_millis()
    );
    if cache.is_growing(&path) {
        return Err("le décodeur s'est arrêté avant la fin du téléchargement".into());
    }
    if peak == 0 {
        return Err("que du silence".into());
    }
    let expected = first.duration.ok_or("durée inconnue")?.as_secs_f64();
    if (decoded - expected).abs() > 2.0 {
        return Err(format!("durée attendue : {expected:.0} s").into());
    }

    let mut sound = open()?;
    let middle = Duration::from_secs_f64(expected / 2.0);
    sound.try_seek(middle)?;
    let left = sound.count() as f64 / rate as f64;
    println!("saut à {:.0} s : reste {left:.1} s", middle.as_secs_f64());
    if (left - expected / 2.0).abs() > 2.0 {
        return Err("le saut n'arrive pas au bon endroit".into());
    }

    // Reprise après une coupure : ce que fait le cache, vérifié sur les octets.
    let whole = std::fs::read(&path)?;
    let from = whole.len() / 2;
    let mut piece = vec![0; 64 * 1024];
    client
        .open_stream(&first.r#ref, from as u64)?
        .reader
        .read_exact(&mut piece)?;
    if whole[from..from + piece.len()] != piece[..] {
        return Err("la reprise ne rend pas les mêmes octets".into());
    }
    println!("reprise au milieu ok ({} Kio au total)", whole.len() / 1024);

    if play {
        let (_stream, out) = OutputStream::try_default()?;
        let sink = Sink::try_new(&out)?;
        sink.append(open()?);
        println!("lecture…");
        sink.sleep_until_end();
    }
    println!("TOUT EST BON");
    Ok(())
}
