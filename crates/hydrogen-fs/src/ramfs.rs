//! Folders and files in memory, lost at reboot.
//!
//! Files unpacked from the boot archive point into it and are copied only when first changed.
//! Everything copied or written counts against a byte limit, and the number of files and
//! folders is limited too, so the file system can never take all of the kernel's memory.

use crate::path::{self, PathError};
use crate::tar;
use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub type NodeId = usize;

/// A growing file gets room for as much again, up to this much, so that writing it piece by piece
/// does not copy it every time.
const SPARE_MAX: usize = 4 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Info {
    pub kind: Kind,
    /// Bytes for a file, entries for a folder.
    pub size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    NotFound,
    /// A file where a folder is needed.
    NotADir,
    /// A folder where a file is needed.
    IsADir,
    Exists,
    BadPath(PathError),
    /// Only empty folders can be removed.
    NotEmpty,
    /// The byte or node limit would be passed.
    NoSpace,
    /// Not a node of this file system (or one that was removed).
    BadNode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnpackError {
    Archive(tar::Error),
    Fs(Error),
}

enum Node {
    Dir(BTreeMap<String, NodeId>),
    File(Cow<'static, [u8]>),
}

pub struct RamFs {
    nodes: Vec<Option<Node>>,
    /// Changes every time a slot gets a new node: a node number plus its stamp names one file or
    /// folder for good, even after the number is reused.
    stamps: Vec<u64>,
    next_stamp: u64,
    unused: Vec<NodeId>,
    /// Bytes of file contents held in memory (files still pointing into the archive: 0).
    bytes: usize,
    max_bytes: usize,
    max_nodes: usize,
}

impl RamFs {
    pub const ROOT: NodeId = 0;

    /// An empty root folder. At most `max_bytes` of file contents and `max_nodes` files and
    /// folders (the root included).
    pub fn new(max_bytes: usize, max_nodes: usize) -> Self {
        Self {
            nodes: alloc::vec![Some(Node::Dir(BTreeMap::new()))],
            stamps: alloc::vec![0],
            next_stamp: 1,
            unused: Vec::new(),
            bytes: 0,
            max_bytes,
            max_nodes: max_nodes.max(1),
        }
    }

    /// The node's stamp (see `stamps`). Keep it with a node number that is used later.
    pub fn stamp(&self, id: NodeId) -> Result<u64, Error> {
        self.node(id)?;
        Ok(self.stamps[id])
    }

    fn node(&self, id: NodeId) -> Result<&Node, Error> {
        self.nodes.get(id).and_then(Option::as_ref).ok_or(Error::BadNode)
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, Error> {
        self.nodes.get_mut(id).and_then(Option::as_mut).ok_or(Error::BadNode)
    }

    fn child(&self, dir: NodeId, name: &str) -> Result<NodeId, Error> {
        match self.node(dir)? {
            Node::Dir(entries) => entries.get(name).copied().ok_or(Error::NotFound),
            Node::File(_) => Err(Error::NotADir),
        }
    }

    pub fn lookup(&self, path: &str) -> Result<NodeId, Error> {
        path::split(path).map_err(Error::BadPath)?.into_iter().try_fold(Self::ROOT, |dir, name| self.child(dir, name))
    }

    /// The folder a new entry goes into, and its name.
    fn parent<'p>(&self, path: &'p str) -> Result<(NodeId, &'p str), Error> {
        let names = path::split(path).map_err(Error::BadPath)?;
        let (&last, folders) = names.split_last().ok_or(Error::Exists)?; // `/` always exists
        let dir = folders.iter().try_fold(Self::ROOT, |dir, name| self.child(dir, name))?;
        match self.node(dir)? {
            Node::Dir(entries) if entries.contains_key(last) => Err(Error::Exists),
            Node::Dir(_) => Ok((dir, last)),
            Node::File(_) => Err(Error::NotADir),
        }
    }

    fn add(&mut self, dir: NodeId, name: &str, node: Node) -> Result<NodeId, Error> {
        if self.nodes.len() - self.unused.len() >= self.max_nodes {
            return Err(Error::NoSpace);
        }
        let id = match self.unused.pop() {
            Some(id) => {
                self.nodes[id] = Some(node);
                self.stamps[id] = self.next_stamp;
                id
            }
            None => {
                self.nodes.push(Some(node));
                self.stamps.push(self.next_stamp);
                self.nodes.len() - 1
            }
        };
        self.next_stamp += 1;
        let Ok(Node::Dir(entries)) = self.node_mut(dir) else { unreachable!("checked by `parent`") };
        entries.insert(String::from(name), id);
        Ok(id)
    }

    pub fn create_dir(&mut self, path: &str) -> Result<NodeId, Error> {
        let (dir, name) = self.parent(path)?;
        self.add(dir, name, Node::Dir(BTreeMap::new()))
    }

    /// A new file with `data`. Contents borrowed from the archive cost nothing until changed.
    pub fn create_file(&mut self, path: &str, data: Cow<'static, [u8]>) -> Result<NodeId, Error> {
        let (dir, name) = self.parent(path)?;
        let cost = if let Cow::Owned(v) = &data { v.len() } else { 0 };
        self.reserve(cost)?;
        let id = self.add(dir, name, Node::File(data));
        if id.is_err() {
            self.bytes -= cost;
        }
        id
    }

    fn reserve(&mut self, more: usize) -> Result<(), Error> {
        match self.bytes.checked_add(more) {
            Some(total) if total <= self.max_bytes => {
                self.bytes = total;
                Ok(())
            }
            _ => Err(Error::NoSpace),
        }
    }

    pub fn info(&self, id: NodeId) -> Result<Info, Error> {
        Ok(match self.node(id)? {
            Node::Dir(entries) => Info { kind: Kind::Dir, size: entries.len() as u64 },
            Node::File(data) => Info { kind: Kind::File, size: data.len() as u64 },
        })
    }

    /// Names and nodes in a folder, sorted by name.
    pub fn list(&self, id: NodeId) -> Result<Vec<(String, NodeId)>, Error> {
        match self.node(id)? {
            Node::Dir(entries) => Ok(entries.iter().map(|(n, &i)| (n.clone(), i)).collect()),
            Node::File(_) => Err(Error::NotADir),
        }
    }

    /// Entry number `index` of a folder (in name order), or `None` past the last one.
    pub fn entry(&self, id: NodeId, index: u64) -> Result<Option<(&str, NodeId)>, Error> {
        match self.node(id)? {
            Node::Dir(entries) => {
                let index = usize::try_from(index).unwrap_or(usize::MAX);
                Ok(entries.iter().nth(index).map(|(n, &i)| (n.as_str(), i)))
            }
            Node::File(_) => Err(Error::NotADir),
        }
    }

    fn file(&self, id: NodeId) -> Result<&Cow<'static, [u8]>, Error> {
        match self.node(id)? {
            Node::File(data) => Ok(data),
            Node::Dir(_) => Err(Error::IsADir),
        }
    }

    /// Copy bytes from `offset` into `buf`; how many (0 at or past the end).
    pub fn read(&self, id: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let data = self.file(id)?;
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(data.len());
        let n = buf.len().min(data.len() - start);
        buf[..n].copy_from_slice(&data[start..start + n]);
        Ok(n)
    }

    /// The contents, if they still come straight from the boot archive (unchanged).
    pub fn archive_data(&self, id: NodeId) -> Option<&'static [u8]> {
        match self.file(id).ok()? {
            Cow::Borrowed(data) => Some(data),
            Cow::Owned(_) => None,
        }
    }

    /// Write `data` at `offset`, growing the file (with zeros up to `offset`) if needed.
    pub fn write(&mut self, id: NodeId, offset: u64, data: &[u8]) -> Result<usize, Error> {
        let len = self.file(id)?.len();
        let end = usize::try_from(offset).ok().and_then(|o| o.checked_add(data.len())).ok_or(Error::NoSpace)?;
        let v = self.resize(id, len.max(end))?;
        v[end - data.len()..end].copy_from_slice(data);
        Ok(data.len())
    }

    /// New memory a `write` of `len` bytes at `offset` would take (0 if the file has room). The
    /// caller can refuse the write if the machine cannot spare it.
    pub fn write_needs(&self, id: NodeId, offset: u64, len: usize) -> Result<usize, Error> {
        let data = self.file(id)?;
        let end = usize::try_from(offset).ok().and_then(|o| o.checked_add(len)).ok_or(Error::NoSpace)?;
        Ok(Self::block_for(data, data.len().max(end)).unwrap_or(0))
    }

    /// Size of the block `contents` has to move to for `new_len` bytes; `None` if it can stay.
    fn block_for(contents: &Cow<'static, [u8]>, new_len: usize) -> Option<usize> {
        match contents {
            Cow::Owned(v) if new_len <= v.capacity() => None,
            Cow::Owned(_) => Some(new_len.saturating_add(new_len.min(SPARE_MAX))),
            Cow::Borrowed(_) => Some(new_len),
        }
    }

    /// Cut or grow (with zeros) the file to `size` bytes.
    pub fn set_size(&mut self, id: NodeId, size: u64) -> Result<(), Error> {
        let size = usize::try_from(size).map_err(|_| Error::NoSpace)?;
        self.resize(id, size).map(|_| ())
    }

    /// Hold the file in memory at `new_len` bytes (new ones are 0) and account for it. Running out
    /// of memory is an ordinary `NoSpace` and changes nothing.
    fn resize(&mut self, id: NodeId, new_len: usize) -> Result<&mut Vec<u8>, Error> {
        let held = match self.file(id)? {
            Cow::Owned(v) => v.len(),
            Cow::Borrowed(_) => 0,
        };
        self.reserve(new_len.saturating_sub(held))?;
        let Ok(Node::File(contents)) = self.node_mut(id) else { unreachable!("checked by `file`") };
        if new_len == 0 {
            // `truncate` would keep the memory, and nothing would count it any more.
            *contents = Cow::Owned(Vec::new());
        } else if let Some(size) = Self::block_for(contents, new_len) {
            let mut moved = Vec::new();
            if moved.try_reserve_exact(size).is_err() {
                self.bytes -= new_len.saturating_sub(held);
                return Err(Error::NoSpace);
            }
            moved.extend_from_slice(&contents[..contents.len().min(new_len)]);
            *contents = Cow::Owned(moved);
        }
        self.bytes -= held.saturating_sub(new_len);
        let Ok(Node::File(contents)) = self.node_mut(id) else { unreachable!("checked by `file`") };
        let v = contents.to_mut();
        v.resize(new_len, 0);
        Ok(v)
    }

    /// Bytes set aside for a file's contents, used or not (for the tests).
    #[cfg(test)]
    pub fn set_aside(&self, id: NodeId) -> usize {
        match self.file(id) {
            Ok(Cow::Owned(v)) => v.capacity(),
            _ => 0,
        }
    }

    /// Remove a file or an empty folder.
    pub fn remove(&mut self, path: &str) -> Result<(), Error> {
        let names = path::split(path).map_err(Error::BadPath)?;
        let (&last, folders) = names.split_last().ok_or(Error::NotEmpty)?; // never the root
        let dir = folders.iter().try_fold(Self::ROOT, |dir, name| self.child(dir, name))?;
        let id = self.child(dir, last)?;
        let freed = match self.node(id)? {
            Node::Dir(entries) if !entries.is_empty() => return Err(Error::NotEmpty),
            Node::Dir(_) | Node::File(Cow::Borrowed(_)) => 0,
            Node::File(Cow::Owned(v)) => v.len(),
        };
        let Ok(Node::Dir(entries)) = self.node_mut(dir) else { unreachable!("found through it") };
        entries.remove(last);
        self.nodes[id] = None;
        self.unused.push(id);
        self.bytes -= freed;
        Ok(())
    }

    /// Bytes of file contents held in memory, and files and folders (root included).
    pub fn usage(&self) -> (usize, usize) {
        (self.bytes, self.nodes.len() - self.unused.len())
    }

    /// Put the archive's contents into the empty folder `at`. The archive is checked as a whole
    /// first; if anything is wrong, nothing changes. Returns (files, folders) added.
    pub fn unpack(&mut self, at: &str, archive: &'static [u8]) -> Result<(usize, usize), UnpackError> {
        let entries = tar::entries(archive).map_err(UnpackError::Archive)?;
        let base = self.lookup(at).map_err(UnpackError::Fs)?;
        if self.info(base).map_err(UnpackError::Fs)? != (Info { kind: Kind::Dir, size: 0 }) {
            return Err(UnpackError::Fs(Error::Exists));
        }
        let (dirs, files) = needed(&entries);
        let depth = path::split(at).map_err(|e| UnpackError::Fs(Error::BadPath(e)))?.len();
        if entries.iter().any(|e| depth + e.path.split('/').count() > path::DEPTH_MAX) {
            return Err(UnpackError::Fs(Error::BadPath(PathError::TooDeep)));
        }
        let room = self.max_nodes - (self.nodes.len() - self.unused.len());
        if dirs.len() + files > room {
            return Err(UnpackError::Fs(Error::NoSpace));
        }
        let full = |p: &str| if at == "/" { alloc::format!("/{p}") } else { alloc::format!("{at}/{p}") };
        // The archive passed every check and the folder is empty: from here on nothing fails.
        for d in &dirs {
            self.create_dir(&full(d)).expect("checked folder");
        }
        for e in entries.iter().filter(|e| e.kind == tar::Kind::File) {
            self.create_file(&full(&e.path), Cow::Borrowed(e.data)).expect("checked file");
        }
        Ok((files, dirs.len()))
    }
}

/// Every folder the entries need (named or implied), parents first; and the number of files.
fn needed(entries: &[tar::Entry]) -> (Vec<String>, usize) {
    let mut dirs = alloc::collections::BTreeSet::new();
    for e in entries {
        for (i, _) in e.path.match_indices('/') {
            dirs.insert(String::from(&e.path[..i]));
        }
        if e.kind == tar::Kind::Dir {
            dirs.insert(e.path.clone());
        }
    }
    let files = entries.iter().filter(|e| e.kind == tar::Kind::File).count();
    // Sorted order puts "a" before "a/b": parents come first.
    (dirs.into_iter().collect(), files)
}
