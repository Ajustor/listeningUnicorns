use application::ports::settings_port::SettingsPort;
use std::path::PathBuf;

/// Préférences stockées dans un petit fichier JSON (`{ "volume": 0.8 }`).
pub struct FileSettings {
    path: PathBuf,
}

impl FileSettings {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl SettingsPort for FileSettings {
    fn load_volume(&self) -> Option<f32> {
        let data = std::fs::read(&self.path).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&data).ok()?;
        v.get("volume").and_then(|x| x.as_f64()).map(|f| f as f32)
    }

    fn save_volume(&self, volume: f32) {
        let v = serde_json::json!({ "volume": volume });
        if let Ok(bytes) = serde_json::to_vec_pretty(&v) {
            let _ = std::fs::write(&self.path, bytes);
        }
    }
}
