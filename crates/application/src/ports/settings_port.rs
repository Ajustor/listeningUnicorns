/// Persistance des préférences utilisateur (volume, etc.).
pub trait SettingsPort: Send + Sync {
    fn load_volume(&self) -> Option<f32>;
    fn save_volume(&self, volume: f32);
}
