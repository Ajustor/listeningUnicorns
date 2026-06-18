//! Adaptateur YouTube Music basé sur `rusty_ytdl` (API bloquante).
//!
//! Tout ce module est gardé derrière la feature `youtube` (voir `remote/mod.rs`),
//! donc `rusty_ytdl` n'est jamais lié quand la feature est désactivée.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use application::ports::remote_source_port::{RemoteSourcePort, RemoteTrack};
use domain::errors::DomainError;

use rusty_ytdl::blocking::search::YouTube;
use rusty_ytdl::blocking::Video;
use rusty_ytdl::search::SearchResult;
use rusty_ytdl::{VideoFormat, VideoOptions, VideoQuality, VideoSearchOptions};

/// Source distante YouTube Music. Sans état : chaque appel crée son client.
pub struct YtMusicSource;

impl YtMusicSource {
    pub fn new() -> Self {
        Self
    }
}

impl Default for YtMusicSource {
    fn default() -> Self {
        Self::new()
    }
}

/// Vrai si le format est de l'audio AAC en conteneur mp4 (itag 140-like), lisible par rodio.
/// rodio/symphonia ne décodent pas l'opus/webm, donc on impose mp4 + codec AAC.
fn is_aac_mp4_audio(format: &VideoFormat) -> bool {
    if !format.has_audio || format.has_video {
        return false;
    }
    let container = format.mime_type.container.to_ascii_lowercase();
    if container != "mp4" && container != "m4a" {
        return false;
    }
    // Le codec AAC s'écrit "mp4a.40.2" (ou "aac"). On vérifie le codec audio puis,
    // à défaut, la liste des codecs annoncés dans le mime_type.
    let codec_is_aac = |c: &str| {
        let c = c.to_ascii_lowercase();
        c.contains("mp4a") || c.contains("aac")
    };
    if let Some(ac) = &format.mime_type.audio_codec {
        if codec_is_aac(ac) {
            return true;
        }
    }
    format.mime_type.codecs.iter().any(|c| codec_is_aac(c))
}

/// Nettoie un identifiant pour en faire un nom de fichier sûr (alphanumérique, `-`, `_`).
fn sanitize_filename(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if cleaned.is_empty() {
        "audio".to_string()
    } else {
        cleaned
    }
}

fn to_io(e: impl std::fmt::Display) -> DomainError {
    DomainError::Io(e.to_string())
}

fn to_audio(msg: impl Into<String>) -> DomainError {
    DomainError::Audio(msg.into())
}

impl RemoteSourcePort for YtMusicSource {
    fn search(&self, query: &str) -> Result<Vec<RemoteTrack>, DomainError> {
        let yt = YouTube::new().map_err(to_io)?;
        let results = yt.search(query, None).map_err(to_io)?;

        let tracks = results
            .into_iter()
            .filter_map(|r| match r {
                SearchResult::Video(v) => Some(RemoteTrack {
                    url: v.url,
                    title: v.title,
                    artist: v.channel.name,
                    // `duration` est en millisecondes dans rusty_ytdl 0.7.4.
                    duration: Duration::from_millis(v.duration),
                }),
                _ => None,
            })
            .collect();

        Ok(tracks)
    }

    fn fetch_audio(&self, url: &str, dest_dir: &Path) -> Result<PathBuf, DomainError> {
        // 1) Inspecter les formats disponibles pour vérifier qu'un format AAC/mp4 existe.
        //    Si seul de l'opus/webm est dispo, on échoue plutôt que de télécharger un
        //    fichier que rodio ne saura pas lire.
        let probe = Video::new(url).map_err(to_io)?;
        let info = probe.get_info().map_err(to_io)?;

        let has_aac = info.formats.iter().any(is_aac_mp4_audio);
        if !has_aac {
            return Err(to_audio(
                "aucun format audio AAC/mp4 disponible (rodio ne décode pas opus/webm)",
            ));
        }

        let video_id = sanitize_filename(&info.video_details.video_id);

        // 2) Reconstruire la vidéo en n'autorisant QUE les formats AAC/mp4, et demander
        //    le meilleur audio parmi eux. `download` choisira ce format.
        let options = VideoOptions {
            quality: VideoQuality::HighestAudio,
            filter: VideoSearchOptions::Custom(Arc::new(is_aac_mp4_audio)),
            ..Default::default()
        };
        let video = Video::new_with_options(url, options).map_err(to_io)?;

        let dest = dest_dir.join(format!("{video_id}.m4a"));
        video.download(&dest).map_err(to_io)?;

        Ok(dest)
    }
}
