use std::collections::HashMap;
use std::sync::Arc;

use application::ports::artwork_port::ArtworkPort;
use domain::entities::track::Track;
use eframe::egui::{self, TextureHandle};

/// Cache de textures de pochettes. Clé = dossier de l'album (pistes d'un même album partagées).
pub struct ArtworkCache {
    provider: Arc<dyn ArtworkPort>,
    textures: HashMap<String, Option<TextureHandle>>,
}

impl ArtworkCache {
    pub fn new(provider: Arc<dyn ArtworkPort>) -> Self {
        Self { provider, textures: HashMap::new() }
    }

    fn key(track: &Track) -> String {
        track
            .path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| track.path.to_string_lossy().to_string())
    }

    /// Renvoie la texture de pochette de la piste (chargée à la demande, mise en cache).
    /// On passe toujours par le fournisseur (qui gère l'override de pochette même sans
    /// art embarqué) ; le cache évite la répétition.
    pub fn texture(&mut self, ctx: &egui::Context, track: &Track) -> Option<TextureHandle> {
        let key = Self::key(track);
        if !self.textures.contains_key(&key) {
            let tex = self
                .provider
                .load(track)
                .and_then(|data| decode_texture(ctx, &key, &data.bytes));
            self.textures.insert(key.clone(), tex);
        }
        self.textures.get(&key).and_then(|o| o.clone())
    }

    /// Vide le cache de textures (à appeler après un changement de pochette).
    pub fn clear(&mut self) {
        self.textures.clear();
    }
}

fn decode_texture(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?;
    // Plafonne la taille (pochette label/vignette) : économise mémoire GPU.
    let img = img.resize(512, 512, image::imageops::FilterType::Triangle);
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
    Some(ctx.load_texture(name, color, egui::TextureOptions::LINEAR))
}
