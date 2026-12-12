// Windows : pas de fenêtre console derrière l'application en version publiée.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    listening_unicorns::start();
}
