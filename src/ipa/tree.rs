//! The files of an app, held as a list instead of being unpacked.
//!
//! A file is either still inside the uploaded archive or was changed and lives in memory. Names are
//! only ever keys of this list. Whatever an IPA contains, including links and `..`, nothing outside
//! it can be read, written or deleted.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

use crate::archive::{Archive, Entry};
use crate::limits;

const JUNK: [&str; 2] = ["__MACOSX", ".DS_Store"];
const LONGEST_LINK: u64 = 4096;
const MOST_LINK_HOPS: usize = 8;

#[derive(Clone)]
pub enum Contents {
    Archived(usize),
    Memory(Arc<Vec<u8>>),
}

#[derive(Clone)]
pub struct Node {
    pub contents: Contents,
    pub executable: bool,
}

#[derive(Clone)]
pub struct Tree {
    archive: Arc<Archive>,
    files: BTreeMap<String, Node>,
    folders: BTreeSet<String>,
}

/// The path of an archive entry, or None when it is junk or leaves the archive.
fn clean_path(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    if name.starts_with('/') || name.contains('\0') {
        return None;
    }
    let parts: Vec<&str> = name.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    let refused = parts.is_empty() || parts.iter().any(|part| *part == ".." || JUNK.contains(part));
    (!refused).then(|| parts.join("/"))
}

/// Where a link points, worked out from the text alone.
fn link_target(link: &str, text: &str) -> Option<String> {
    if text.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = link.split('/').collect();
    parts.pop();
    for part in text.split('/').filter(|part| !part.is_empty() && *part != ".") {
        if part == ".." {
            parts.pop()?;
        } else {
            parts.push(part)
        }
    }
    Some(parts.join("/"))
}

impl Tree {
    pub fn new(archive: Archive) -> io::Result<Tree> {
        let mut tree = Tree { archive: Arc::new(archive), files: BTreeMap::new(), folders: BTreeSet::new() };
        let archive = tree.archive.clone();
        let mut links = Vec::new();
        for (index, entry) in archive.entries.iter().enumerate() {
            let Some(path) = clean_path(&entry.name) else { continue };
            if entry.is_dir() {
                tree.add_folder(&path);
            } else if entry.is_symlink() {
                if entry.size <= LONGEST_LINK {
                    let text = String::from_utf8_lossy(&archive.read(entry, LONGEST_LINK)?).into_owned();
                    links.extend(link_target(&path, &text).map(|target| (path, target)));
                }
            } else {
                tree.insert(path, Node { contents: Contents::Archived(index), executable: entry.is_executable() });
            }
        }
        // A link to a file of the app becomes a second copy of it; any other link is left out.
        let targets: BTreeMap<&String, &String> = links.iter().map(|(link, target)| (link, target)).collect();
        for (link, target) in &links {
            let mut target = target;
            for _ in 0..MOST_LINK_HOPS {
                match targets.get(target) {
                    Some(next) => target = next,
                    None => break,
                }
            }
            if let Some(node) = tree.files.get(target).cloned() {
                tree.insert(link.clone(), node);
            }
        }
        if tree.unpacked_size() > limits::ARCHIVE_BYTES {
            return Err(io::Error::other("the archive is too large once unpacked"));
        }
        Ok(tree)
    }

    fn insert(&mut self, path: String, node: Node) {
        if let Some((folder, _)) = path.rsplit_once('/') {
            self.add_folder(folder);
        }
        self.files.insert(path, node);
    }

    fn add_folder(&mut self, path: &str) {
        let mut path = path;
        while self.folders.insert(path.to_owned()) {
            match path.rsplit_once('/') {
                Some((parent, _)) => path = parent,
                None => break,
            }
        }
    }

    pub fn archive(&self) -> &Archive {
        &self.archive
    }

    pub fn files(&self) -> impl Iterator<Item = (&String, &Node)> {
        self.files.iter()
    }

    pub fn folders(&self) -> impl Iterator<Item = &String> {
        self.folders.iter()
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn unpacked_size(&self) -> u64 {
        self.files.values().map(|node| self.size(node)).sum()
    }

    pub fn size(&self, node: &Node) -> u64 {
        match &node.contents {
            Contents::Archived(index) => self.archive.entries[*index].size,
            Contents::Memory(data) => data.len() as u64,
        }
    }

    pub fn entry(&self, node: &Node) -> Option<&Entry> {
        match node.contents {
            Contents::Archived(index) => Some(&self.archive.entries[index]),
            Contents::Memory(_) => None,
        }
    }

    /// Everything below `folder`, with full paths.
    pub fn below<'a>(&'a self, folder: &str) -> impl Iterator<Item = (&'a String, &'a Node)> {
        let (start, end) = (format!("{folder}/"), format!("{folder}0")); // "0" follows "/"
        self.files.range(start..end)
    }

    /// The files directly inside `folder`: (name, full path).
    pub fn directly_in<'a>(&'a self, folder: &'a str) -> impl Iterator<Item = (&'a str, &'a String)> {
        self.below(folder).filter_map(move |(path, _)| {
            let name = &path[folder.len() + 1..];
            (!name.contains('/')).then_some((name, path))
        })
    }

    pub fn has_file(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    pub fn has_folder(&self, path: &str) -> bool {
        self.folders.contains(path)
    }

    pub fn node(&self, path: &str) -> Option<&Node> {
        self.files.get(path)
    }

    pub fn read(&self, path: &str, limit: u64) -> io::Result<Cow<'_, [u8]>> {
        let node = self.files.get(path).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("{} is missing", super::model::file_name(path)))
        })?;
        self.contents(node, limit)
    }

    pub fn contents<'a>(&'a self, node: &'a Node, limit: u64) -> io::Result<Cow<'a, [u8]>> {
        match &node.contents {
            Contents::Archived(index) => Ok(Cow::Owned(self.archive.read(&self.archive.entries[*index], limit)?)),
            Contents::Memory(data) => Ok(Cow::Borrowed(data)),
        }
    }

    pub fn head(&self, node: &Node, count: usize) -> io::Result<Vec<u8>> {
        match &node.contents {
            Contents::Archived(index) => self.archive.head(&self.archive.entries[*index], count),
            Contents::Memory(data) => Ok(data[..count.min(data.len())].to_vec()),
        }
    }

    /// Run `each` over a file's contents without holding all of it in memory.
    pub fn stream(&self, node: &Node, mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        match &node.contents {
            Contents::Archived(index) => self.archive.stream(&self.archive.entries[*index], each),
            Contents::Memory(data) => each(data),
        }
    }

    pub fn write(&mut self, path: &str, data: Vec<u8>) {
        let executable = self.files.get(path).is_some_and(|node| node.executable);
        self.insert(path.to_owned(), Node { contents: Contents::Memory(Arc::new(data)), executable });
    }

    pub fn remove_file(&mut self, path: &str) {
        self.files.remove(path);
    }

    pub fn remove_folder(&mut self, folder: &str) {
        let (start, end) = (format!("{folder}/"), format!("{folder}0"));
        let files: Vec<String> = self.files.range(start.clone()..end.clone()).map(|(path, _)| path.clone()).collect();
        files.iter().for_each(|path| drop(self.files.remove(path)));
        let folders: Vec<String> = self.folders.range(start..end).cloned().collect();
        folders.iter().for_each(|path| {
            self.folders.remove(path);
        });
        self.folders.remove(folder);
    }

    /// Move a folder with everything in it.
    pub fn rename_folder(&mut self, from: &str, to: &str) {
        let files: Vec<(String, Node)> =
            self.below(from).map(|(path, node)| (format!("{to}{}", &path[from.len()..]), node.clone())).collect();
        self.remove_folder(from);
        self.add_folder(to);
        files.into_iter().for_each(|(path, node)| self.insert(path, node));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_never_leave_the_archive() {
        assert_eq!(clean_path("Payload//Demo.app/./Info.plist").unwrap(), "Payload/Demo.app/Info.plist");
        for name in ["../evil", "/etc/passwd", "a/../../b", "..\\evil", "__MACOSX/x", ""] {
            assert_eq!(clean_path(name), None, "{name}");
        }
    }

    #[test]
    fn links_are_followed_only_inside_the_archive() {
        assert_eq!(link_target("Payload/A.app/x", "../A.app/y").unwrap(), "Payload/A.app/y");
        assert_eq!(link_target("Payload/x", "../../data/private"), None);
        assert_eq!(link_target("Payload/x", "/data/private"), None);
    }
}
