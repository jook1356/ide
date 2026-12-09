//! The file requests (`fs.*`) of a folder behind a prefix (`docs/via.md` "Explorer"): root-
//! relative paths like a worktree's, answered by [`Via`]'s operations. The same shapes as the
//! SFTP ones (`crate::remote::Remote`): `.git` is not listed, versions are the prefix's revs.

use meninx_proto::{FileContent, FsEntry, FsStat, ProtoError, TextEncoding};

use super::Via;
use crate::fsops::{DEFAULT_MAX_READ, MAX_READ_LIMIT, decode, encode};
use crate::jail::normalize_rel;
use crate::remote::join;

/// A folder behind a prefix.
pub struct ViaFs<'a> {
    pub via: Via<'a>,
    /// The folder (absolute behind the prefix).
    pub root: String,
}

impl ViaFs<'_> {
    /// `rel` normalized and its absolute path behind the prefix.
    fn at(&self, rel: &str) -> Result<(String, String), ProtoError> {
        let rel = normalize_rel(rel)?;
        let abs = join(&self.root, &rel);
        Ok((rel, abs))
    }

    /// An error with its `path` as the explorer knows it (root-relative).
    fn shown(&self, mut e: ProtoError) -> ProtoError {
        let root = self.root.trim_end_matches('/');
        for (k, v) in &mut e.args {
            if k == "path" {
                if v.as_str() == root || v.as_str() == self.root {
                    v.clear();
                } else if let Some(rest) = v.strip_prefix(root).and_then(|r| r.strip_prefix('/')) {
                    *v = rest.to_owned();
                }
            }
        }
        e
    }

    /// The absolute path of root-relative `rel` (audit).
    pub fn abs(&self, rel: &str) -> String {
        match normalize_rel(rel) {
            Ok(r) => join(&self.root, &r),
            Err(_) => rel.to_owned(),
        }
    }

    pub fn list(&self, dir: &str) -> Result<Vec<FsEntry>, ProtoError> {
        let (_, abs) = self.at(dir)?;
        let mut out = self.via.list(&abs).map_err(|e| self.shown(e))?;
        out.retain(|e| !e.name.eq_ignore_ascii_case(".git"));
        Ok(out)
    }

    pub fn stat(&self, path: &str) -> Result<FsStat, ProtoError> {
        let (rel, abs) = self.at(path)?;
        let mut st = self.via.stat(&abs).map_err(|e| self.shown(e))?;
        st.path = rel;
        Ok(st)
    }

    pub fn read(&self, path: &str, max_bytes: u64) -> Result<FileContent, ProtoError> {
        let (rel, abs) = self.at(path)?;
        let max = if max_bytes == 0 { DEFAULT_MAX_READ } else { max_bytes.min(MAX_READ_LIMIT) };
        let f = self.via.read(&abs, max).map_err(|e| self.shown(e))?;
        let (text, encoding, binary) = decode(&f.bytes, f.truncated);
        Ok(FileContent {
            path: rel,
            text,
            encoding,
            binary,
            truncated: f.truncated,
            size: f.size.max(f.bytes.len() as u64),
            version: f.rev,
        })
    }

    /// Write a whole file; `expected`: the version it was read at (`fs-conflict` when it
    /// changed), `None`: whatever is there.
    pub fn write(
        &self,
        path: &str,
        content: &str,
        expected: Option<&str>,
        encoding: Option<&TextEncoding>,
    ) -> Result<String, ProtoError> {
        let (rel, abs) = self.at(path)?;
        if rel.is_empty() {
            return Err(ProtoError::new("fs-is-a-dir").arg("path", rel));
        }
        let bytes = encode(content, encoding.unwrap_or(&TextEncoding::utf8()), &rel)?;
        self.via.write(&abs, bytes, expected).map_err(|e| self.shown(e))
    }

    /// A new file (`fs-exists` when there is one).
    pub fn create_file(&self, path: &str, content: &str) -> Result<String, ProtoError> {
        let (rel, abs) = self.at(path)?;
        if rel.is_empty() {
            return Err(ProtoError::new("fs-exists").arg("path", rel));
        }
        // No rev = the file must not exist yet.
        match self.via.write(&abs, content.as_bytes().to_vec(), Some("")) {
            Ok(v) => Ok(v),
            Err(e) if e.id == "fs-conflict" || e.id == "fs-is-a-dir" => Err(ProtoError::new("fs-exists").arg("path", rel)),
            Err(e) => Err(self.shown(e)),
        }
    }

    pub fn create_dir(&self, path: &str) -> Result<(), ProtoError> {
        let (_, abs) = self.at(path)?;
        self.via.mkdir(&abs).map_err(|e| self.shown(e))
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<(), ProtoError> {
        let ((f, af), (t, at)) = (self.at(from)?, self.at(to)?);
        if f.is_empty() || t.is_empty() {
            return Err(crate::jail::denied(""));
        }
        self.via.rename(&af, &at).map_err(|e| self.shown(e))
    }

    pub fn delete(&self, path: &str, recursive: bool) -> Result<(), ProtoError> {
        let (rel, abs) = self.at(path)?;
        if rel.is_empty() {
            return Err(crate::jail::denied(""));
        }
        self.via.delete(&abs, recursive).map_err(|e| self.shown(e))
    }
}
