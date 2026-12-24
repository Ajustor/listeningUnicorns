//! Ouvre le décodeur d'un fichier audio, complet ou en cours de téléchargement.
//!
//! rodio 0.19 décode tout sauf le MP4 (`.m4a` : AAC, ALAC), sur lequel il panique : il se
//! dit repositionnable sans donner la taille du fichier, que Symphonia exige alors. Les MP4
//! passent donc directement par Symphonia.

use domain::errors::DomainError;
use rodio::source::SeekError;
use rodio::Source;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::probe::Hint;

/// Au-delà de ce nombre de paquets illisibles d'affilée, le titre s'arrête (comme rodio).
const MAX_BAD_PACKETS: usize = 3;

pub type Sound = Box<dyn Source<Item = i16> + Send>;

/// Décodeur de `reader`, choisi d'après son contenu et non son extension.
pub fn open<R: Read + Seek + Send + Sync + 'static>(mut reader: R) -> Result<Sound, DomainError> {
    let layout = mp4_layout(&mut reader).map_err(|e| DomainError::Io(e.to_string()))?;
    let audio = |e: String| DomainError::Audio(e);
    match layout {
        Some(layout) => Ok(Box::new(
            Mp4Sound::open(reader, layout).map_err(|e| audio(e.to_string()))?,
        )),
        None => Ok(Box::new(
            rodio::Decoder::new(BufReader::new(reader)).map_err(|e| audio(e.to_string()))?,
        )),
    }
}

/// Place de l'index (`moov`) d'un MP4.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Layout {
    /// Avant le son : la lecture peut commencer sans la suite du fichier.
    IndexFirst,
    /// Après le son : il faut tout le fichier. Porte sa taille.
    IndexLast(u64),
}

/// Lit jusqu'à remplir `buf` ; faux si le fichier s'arrête avant.
fn fill(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<bool> {
    match reader.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Parcourt les blocs de tête d'un MP4 ; `None` si ce n'en est pas un. Rend `reader` au début.
fn mp4_layout(reader: &mut (impl Read + Seek)) -> std::io::Result<Option<Layout>> {
    let mut at = 0u64;
    let index_first = loop {
        let mut head = [0u8; 16];
        if !fill(reader, &mut head[..8])? {
            break false;
        }
        let kind = &head[4..8];
        if at == 0 && kind != b"ftyp" {
            reader.seek(SeekFrom::Start(0))?;
            return Ok(None);
        }
        if kind == b"moov" {
            break true;
        }
        if kind == b"mdat" || kind == b"moof" {
            break false;
        }
        let size = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            1 if fill(reader, &mut head[8..])? => {
                u64::from_be_bytes(head[8..].try_into().expect("8 octets"))
            }
            n => u64::from(n),
        };
        // 0 : jusqu'à la fin du fichier ; moins que l'en-tête : fichier abîmé.
        let Some(next) = at.checked_add(size).filter(|_| size >= 8) else {
            break false;
        };
        at = reader.seek(SeekFrom::Start(next))?;
    };
    let layout = if index_first {
        Layout::IndexFirst
    } else {
        Layout::IndexLast(reader.seek(SeekFrom::End(0))?)
    };
    reader.seek(SeekFrom::Start(0))?;
    Ok(Some(layout))
}

struct Mp4File<R> {
    inner: R,
    seekable: Arc<AtomicBool>,
    len: Option<u64>,
}

impl<R: Read> Read for Mp4File<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Mp4File<R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

impl<R: Read + Seek + Send + Sync> MediaSource for Mp4File<R> {
    fn is_seekable(&self) -> bool {
        self.seekable.load(Ordering::Relaxed)
    }
    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

struct Mp4Sound {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    duration: Option<Duration>,
    rate: u32,
    channels: u16,
    samples: Vec<i16>,
    at: usize,
}

impl Mp4Sound {
    fn open<R: Read + Seek + Send + Sync + 'static>(
        inner: R,
        layout: Layout,
    ) -> Result<Self, Error> {
        // Symphonia parcourt en entier un fichier repositionnable avant le premier son : si
        // l'index est devant, on ne l'annonce repositionnable qu'une fois ouvert.
        let len = match layout {
            Layout::IndexFirst => None,
            Layout::IndexLast(len) => Some(len),
        };
        let seekable = Arc::new(AtomicBool::new(len.is_some()));
        let file = Mp4File {
            inner,
            seekable: seekable.clone(),
            len,
        };
        let format = symphonia::default::get_probe()
            .format(
                Hint::new().with_extension("m4a"),
                MediaSourceStream::new(Box::new(file), Default::default()),
                &Default::default(),
                &Default::default(),
            )?
            .format;
        seekable.store(true, Ordering::Relaxed);

        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or(Error::Unsupported("aucune piste audio lisible"))?;
        let params = &track.codec_params;
        // Un MP4 fragmenté annonce 0 image dans son index : durée inconnue.
        let duration = params
            .time_base
            .zip(params.n_frames.filter(|&n| n > 0))
            .map(|(base, frames)| {
                let t = base.calc_time(frames);
                Duration::from_secs(t.seconds) + Duration::from_secs_f64(t.frac)
            });
        let mut sound = Self {
            track: track.id,
            decoder: symphonia::default::get_codecs().make(params, &DecoderOptions::default())?,
            duration,
            format,
            rate: 0,
            channels: 0,
            samples: Vec::new(),
            at: 0,
        };
        sound.decode_next()?;
        Ok(sound)
    }

    /// Décode le prochain paquet qui contient du son.
    fn decode_next(&mut self) -> Result<(), Error> {
        let mut bad = 0;
        loop {
            let packet = self.format.next_packet()?;
            if packet.track_id() != self.track {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::DecodeError(_)) if bad < MAX_BAD_PACKETS => {
                    bad += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let spec = *decoded.spec();
            let mut buffer = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
            buffer.copy_interleaved_ref(decoded);
            if buffer.samples().is_empty() {
                continue;
            }
            self.rate = spec.rate;
            self.channels = spec.channels.count() as u16;
            self.samples = buffer.samples().to_vec();
            self.at = 0;
            return Ok(());
        }
    }
}

impl Iterator for Mp4Sound {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        if self.at >= self.samples.len() {
            self.decode_next().ok()?;
        }
        let sample = self.samples[self.at];
        self.at += 1;
        Some(sample)
    }
}

impl Source for Mp4Sound {
    /// Jamais 0, que rodio prend pour la fin du titre.
    fn current_frame_len(&self) -> Option<usize> {
        Some(self.samples.len())
    }
    fn channels(&self) -> u16 {
        self.channels
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    /// Au paquet qui contient `to` (moins de 0,1 s avant).
    fn try_seek(&mut self, to: Duration) -> Result<(), SeekError> {
        let last = self
            .duration
            .map(|d| d.saturating_sub(Duration::from_millis(1)));
        let to = last.map_or(to, |last| to.min(last));
        // Le prochain échantillon attendu peut être celui de droite.
        let side = self.at % usize::from(self.channels);
        let mut go = || {
            self.format.seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: to.as_secs_f64().into(),
                    track_id: Some(self.track),
                },
            )?;
            self.decoder.reset();
            self.decode_next()
        };
        go().map_err(|e: Error| SeekError::Other(Box::new(e)))?;
        self.at = side;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicU64;

    // Une sinusoïde de 3 s, stéréo, 44,1 kHz (ffmpeg, `-f lavfi -i sine=duration=3 -ac 2`).
    const AAC_INDEX_FIRST: &[u8] = include_bytes!("../../tests/fixtures/audio/aac_index_first.m4a");
    const AAC_INDEX_LAST: &[u8] = include_bytes!("../../tests/fixtures/audio/aac_index_last.m4a");
    const AAC_FRAGMENTED: &[u8] = include_bytes!("../../tests/fixtures/audio/aac_fragmented.m4a");
    const ALAC: &[u8] = include_bytes!("../../tests/fixtures/audio/alac.m4a");

    /// Retient l'octet le plus loin atteint.
    struct Watched(Cursor<&'static [u8]>, Arc<AtomicU64>);

    impl Read for Watched {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_max(self.0.position(), Ordering::Relaxed);
            Ok(n)
        }
    }

    impl Seek for Watched {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            let at = self.0.seek(to)?;
            self.1.fetch_max(at, Ordering::Relaxed);
            Ok(at)
        }
    }

    fn seconds(sound: Sound) -> f64 {
        let rate = f64::from(sound.sample_rate()) * f64::from(sound.channels());
        sound.count() as f64 / rate
    }

    #[test]
    fn every_mp4_layout_plays_whole_and_seeks() {
        for (name, file) in [
            ("index devant", AAC_INDEX_FIRST),
            ("index derrière", AAC_INDEX_LAST),
            ("fragmenté", AAC_FRAGMENTED),
            ("alac", ALAC),
        ] {
            let mut sound = open(Cursor::new(file)).unwrap();
            assert_eq!(
                (sound.channels(), sound.sample_rate()),
                (2, 44100),
                "{name}"
            );
            assert!(
                sound.by_ref().take(20_000).any(|s| s != 0),
                "{name} : silence"
            );
            // En avant, puis en arrière.
            sound.try_seek(Duration::from_secs(2)).unwrap();
            sound.try_seek(Duration::from_secs(1)).unwrap();
            let left = seconds(sound);
            assert!((1.9..2.2).contains(&left), "{name} : reste {left} s");
            let all = seconds(open(Cursor::new(file)).unwrap());
            assert!((2.9..3.2).contains(&all), "{name} : {all} s");
        }
    }

    #[test]
    fn seeking_past_the_end_ends_the_track() {
        let mut sound = open(Cursor::new(AAC_INDEX_FIRST)).unwrap();
        sound.try_seek(Duration::from_secs(60)).unwrap();
        assert!(seconds(sound) < 0.1);
    }

    #[test]
    fn a_seek_keeps_left_and_right_in_place() {
        let mut sound = open(Cursor::new(ALAC)).unwrap();
        let from_left = {
            sound.try_seek(Duration::from_secs(1)).unwrap();
            sound.by_ref().take(2).collect::<Vec<_>>()
        };
        sound.next();
        sound.try_seek(Duration::from_secs(1)).unwrap();
        assert_eq!(sound.next(), Some(from_left[1]));
    }

    #[test]
    fn an_index_first_file_opens_from_its_beginning() {
        for file in [AAC_INDEX_FIRST, AAC_FRAGMENTED] {
            let far = Arc::new(AtomicU64::new(0));
            open(Watched(Cursor::new(file), far.clone())).unwrap();
            let far = far.load(Ordering::Relaxed);
            assert!(far < file.len() as u64 / 2, "{far} sur {}", file.len());
        }
    }

    #[test]
    fn a_damaged_mp4_is_an_error() {
        for len in [8, 40, 600] {
            assert!(open(Cursor::new(&AAC_INDEX_FIRST[..len])).is_err());
            assert!(open(Cursor::new(&AAC_INDEX_LAST[..len])).is_err());
        }
    }

    #[test]
    fn other_formats_still_go_through_rodio() {
        let mut wav = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xac\0\0\x88\x58\x01\0\x02\0\x10\0data\x08\0\0\0".to_vec();
        wav.extend([1u8, 0, 2, 0, 3, 0, 4, 0]);
        let sound = open(Cursor::new(wav)).unwrap();
        assert_eq!(sound.collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(open(Cursor::new(b"abc".to_vec())).is_err());
    }
}
