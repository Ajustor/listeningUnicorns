//! The library as the folder tree on disk: each folder is an album, the
//! folders inside it are its sub-albums.

use std::collections::HashMap;
use std::path::Path;

use crate::state::natural;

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
/// download folder) show their album folder right under the root; those of
/// the old layout lose their leading `Serveurs/<id>/<Artist>` components.
/// That rule wins over `root`.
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
        // A server's title has no file, hence no folder.
        if path.as_os_str().is_empty() {
            continue;
        }
        file_names.insert(
            t,
            natural(&path.file_name().unwrap_or_default().to_string_lossy()),
        );
        let dir = path.parent().unwrap_or(path);
        let mut node = 0;
        let under_offline = offline.and_then(|o| dir.strip_prefix(o).ok());
        let rel: Option<Vec<_>> = match under_offline {
            Some(rel) => {
                let mut comps: Vec<_> = rel.components().collect();
                if comps.first().is_some_and(|c| c.as_os_str() == "Serveurs") {
                    comps.drain(..comps.len().min(3));
                }
                Some(comps)
            }
            None => dir
                .strip_prefix(root)
                .ok()
                .map(|r| r.components().collect()),
        };
        if let Some(comps) = rel {
            let names = comps
                .iter()
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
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
    fn offline_albums_sit_at_the_root() {
        let paths: Vec<PathBuf> = [
            "/m/Zola/a.mp3",
            "/off/Marées/01 - X.mp3",
            "/off/Marées (2)/01 - Y.mp3",
            "/off/Serveurs/ab12cd34/Artiste/Album/01 - Z.mp3",
            "/off/Serveurs/ab12cd34/Artiste/Marées/02 - W.mp3",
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
            ["Album", "Marées", "Marées (2)", "Zola"]
        );
        assert_eq!(nodes[root.children[0]].tracks, [3]);
        // The old layout's folder of the same album joins the new one.
        assert_eq!(nodes[root.children[1]].tracks, [1, 4]);
        assert!(root.tracks.is_empty());

        // Offline inside the music folder: the offline rule still wins.
        let nodes = build(
            Path::new("/m"),
            Some(Path::new("/m/off")),
            [(0, Path::new("/m/off/Serveurs/a/Art/Alb/1.mp3"))],
        );
        assert_eq!(nodes[nodes[0].children[0]].name, "Alb");
        assert_eq!(nodes.len(), 2);
    }

    #[test]
    fn tracks_without_a_file_are_left_out() {
        // A server's title has an empty path: it has no folder.
        let nodes = build(
            Path::new("/m"),
            None,
            [(0, Path::new("/m/A/a.mp3")), (1, Path::new(""))],
        );
        assert_eq!(nodes[0].all, [0]);
        assert!(nodes[0].tracks.is_empty());
    }
}
