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
/// counts as directly inside it.
pub fn build<'a>(
    root: &Path,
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
        if let Ok(rel) = dir.strip_prefix(root) {
            for c in rel.components() {
                let name = c.as_os_str().to_string_lossy().into_owned();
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
}
