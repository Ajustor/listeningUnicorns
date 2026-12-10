//! The library as the folder tree on disk: each folder is an album, the
//! folders inside it are its sub-albums.

use std::collections::HashMap;
use std::path::Path;

use crate::state::natural;

/// Name of the folder holding the downloaded tracks.
pub const OFFLINE_NAME: &str = "Hors ligne";

pub struct FolderNode {
    pub name: String,
    pub parent: Option<usize>,
    /// Sub-folders holding music, in natural order.
    pub children: Vec<usize>,
    /// Tracks directly inside, in natural file-name order.
    pub tracks: Vec<usize>,
    /// Every track below: its own first, then each sub-folder's in order.
    pub all: Vec<usize>,
}

impl FolderNode {
    fn new(name: String, parent: Option<usize>) -> Self {
        Self {
            name,
            parent,
            children: Vec::new(),
            tracks: Vec::new(),
            all: Vec::new(),
        }
    }
}

/// Builds the tree of the folders under `root` holding the given tracks
/// (index, file path). Node 0 is `root` itself; a track outside `root`
/// counts as directly inside it. Tracks under `offline` (the managed
/// download folder) go under one "Hors ligne" folder, without the leading
/// `Serveurs/<id>` components; that rule wins over `root`.
pub fn build<'a>(
    root: &Path,
    offline: Option<&Path>,
    tracks: impl IntoIterator<Item = (usize, &'a Path)>,
) -> Vec<FolderNode> {
    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut nodes = vec![FolderNode::new(root_name, None)];
    let mut index: HashMap<(usize, String), usize> = HashMap::new();
    let mut file_names: HashMap<usize, String> = HashMap::new();

    for (t, path) in tracks {
        file_names.insert(
            t,
            natural(&path.file_name().unwrap_or_default().to_string_lossy()),
        );
        let dir = path.parent().unwrap_or(path);
        let mut node = 0;
        let under_offline = offline.and_then(|o| dir.strip_prefix(o).ok());
        let rel = match under_offline {
            Some(rel) => {
                let mut comps: Vec<_> = rel.components().collect();
                if comps.first().is_some_and(|c| c.as_os_str() == "Serveurs") {
                    comps.drain(..comps.len().min(2));
                }
                Some((true, comps))
            }
            None => dir
                .strip_prefix(root)
                .ok()
                .map(|r| (false, r.components().collect())),
        };
        if let Some((is_offline, comps)) = rel {
            let head = is_offline.then_some(OFFLINE_NAME);
            let names = head.map(str::to_owned).into_iter().chain(
                comps
                    .iter()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned()),
            );
            for name in names {
                node = *index.entry((node, name.clone())).or_insert_with(|| {
                    nodes.push(FolderNode::new(name, Some(node)));
                    let id = nodes.len() - 1;
                    nodes[node].children.push(id);
                    id
                });
            }
        }
        nodes[node].tracks.push(t);
    }

    for i in 0..nodes.len() {
        let mut children = std::mem::take(&mut nodes[i].children);
        children.sort_by_cached_key(|&c| natural(&nodes[c].name));
        nodes[i].children = children;
        nodes[i]
            .tracks
            .sort_by(|a, b| file_names[a].cmp(&file_names[b]));
    }
    fill_all(&mut nodes, 0);
    nodes
}

fn fill_all(nodes: &mut [FolderNode], i: usize) {
    let mut all = nodes[i].tracks.clone();
    for c in nodes[i].children.clone() {
        fill_all(nodes, c);
        all.extend_from_slice(&nodes[c].all);
    }
    nodes[i].all = all;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn folders_become_albums_and_sub_albums() {
        let paths: Vec<PathBuf> = [
            "/m/Zola/10 Fin.mp3",
            "/m/Zola/2 Début.mp3",
            "/m/Rock/CD2/a.mp3",
            "/m/Rock/CD1/b.mp3",
            "/m/Rock/bonus.mp3",
            "/m/seul.mp3",
            "/ailleurs/x.mp3",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let nodes = build(
            Path::new("/m"),
            None,
            paths.iter().enumerate().map(|(i, p)| (i, p.as_path())),
        );
        let names = |ids: &[usize]| {
            ids.iter()
                .map(|&i| nodes[i].name.clone())
                .collect::<Vec<_>>()
        };

        let root = &nodes[0];
        assert_eq!(root.name, "m");
        assert_eq!(names(&root.children), ["Rock", "Zola"]);
        assert_eq!(root.tracks, [5, 6]); // "seul", then the one outside the root

        let rock = &nodes[root.children[0]];
        assert_eq!(rock.parent, Some(0));
        assert_eq!(names(&rock.children), ["CD1", "CD2"]);
        assert_eq!(rock.tracks, [4]);
        assert_eq!(rock.all, [4, 3, 2]);

        let zola = &nodes[root.children[1]];
        assert!(zola.children.is_empty());
        assert_eq!(zola.tracks, [1, 0], "2 before 10");
        assert_eq!(root.all.len(), 7);
    }

    #[test]
    fn offline_tracks_go_under_hors_ligne() {
        let paths: Vec<PathBuf> = [
            "/m/Zola/a.mp3",
            "/m/Alpha/b.mp3",
            "/off/Serveurs/ab12cd34/Artiste/Album/01 - X.mp3",
            "/off/Serveurs/ab12cd34/Artiste/Album/02 - Y.mp3",
            "/off/Serveurs/ef56/Autre/Disque/01 - Z.mp3",
            "/off/vrac/Dossier/w.mp3",
            "/m/Hors ligne 2/c.mp3",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let nodes = build(
            Path::new("/m"),
            Some(Path::new("/off")),
            paths.iter().enumerate().map(|(i, p)| (i, p.as_path())),
        );
        let names = |ids: &[usize]| {
            ids.iter()
                .map(|&i| nodes[i].name.clone())
                .collect::<Vec<_>>()
        };
        let root = &nodes[0];
        assert_eq!(
            names(&root.children),
            ["Alpha", "Hors ligne", "Hors ligne 2", "Zola"]
        );
        let off = &nodes[root.children[1]];
        assert_eq!(off.parent, Some(0));
        assert!(off.tracks.is_empty());
        assert_eq!(names(&off.children), ["Artiste", "Autre", "vrac"]);
        let artiste = &nodes[off.children[0]];
        assert_eq!(names(&artiste.children), ["Album"]);
        assert_eq!(nodes[artiste.children[0]].tracks, [2, 3]);
        let vrac = &nodes[off.children[2]];
        assert_eq!(names(&vrac.children), ["Dossier"]);
        assert_eq!(off.all.len(), 4);
        assert!(root.tracks.is_empty());

        // Offline inside the music folder: the offline rule still wins.
        let nodes = build(
            Path::new("/m"),
            Some(Path::new("/m/off")),
            [(0, Path::new("/m/off/Serveurs/a/Art/Alb/1.mp3"))],
        );
        assert_eq!(nodes[nodes[0].children[0]].name, "Hors ligne");
        assert_eq!(nodes.len(), 4);
    }
}
