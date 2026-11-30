//! A profile's memory (`docs/profile-editing.md` "Memory"): what sessions of the profile learned
//! and later sessions should know (a server's address and where its login is kept, a deploy
//! procedure, how the user wants something done). One topic per file,
//! `<data>/configurations/<slug>/memory/<name>.md`, with front matter `name` and `description`
//! then the facts. The folder is the source of truth and is changed only through the profile
//! tools (`meninx_profile_edit`), like the rest of the profile, so concurrent sessions are
//! checked and every change is in the history.
//!
//! There is no index file to edit: the index is built from the files' front matter when a
//! session starts and goes into its instructions (a snapshot, like the instructions: a running
//! agent sees later changes in its tool results, other sessions on their next start). Two
//! sessions saving different topics never touch the same file. The agent CLIs' own memories are
//! switched off in Meninx sessions (`meninx-agents`), so this is the only one.

use std::path::Path;

use crate::skill::front_matter;

/// `memory`: one `<name>.md` per topic.
pub const MEMORY_DIR: &str = "memory";
/// Largest memory file: a topic stays short; a longer one is split or condensed.
pub const MAX_MEMORY_FILE: usize = 16 * 1024;
/// Most characters of the index put into a session's instructions.
pub const MAX_INDEX_CHARS: usize = 8 * 1024;

/// A memory file, as indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryEntry {
    /// File name without `.md` (a slug).
    pub name: String,
    /// `description` from the front matter: one line saying what the file holds.
    pub description: String,
}

impl MemoryEntry {
    /// `memory/<name>.md`.
    pub fn path(&self) -> String {
        format!("{MEMORY_DIR}/{}.md", self.name)
    }
}

/// Why a memory file's text is not valid (`None`: valid).
pub fn invalid(text: &str) -> Option<String> {
    let (_, description) = front_matter(text);
    if description.as_deref().is_none_or(|d| d.trim().is_empty()) {
        return Some(
            "a memory file starts with front matter `name` and a one-line `description` \
             (what the file holds; it is the index line later sessions see), then the facts"
                .into(),
        );
    }
    if text.len() > MAX_MEMORY_FILE {
        return Some(format!(
            "larger than {} KiB: keep a topic short (condense it or split it into topics)",
            MAX_MEMORY_FILE / 1024
        ));
    }
    None
}

/// The memory files in `dir` (a profile's `memory/` folder), sorted by name. Files that are not
/// `<slug>.md` or have no description are left out.
pub fn scan(dir: &Path) -> Vec<MemoryEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<MemoryEntry> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let name = file.strip_suffix(".md")?.to_owned();
            if !crate::skill::valid_name(&name) {
                return None;
            }
            let text = std::fs::read_to_string(e.path()).ok()?;
            let description = front_matter(&text).1.map(|d| d.trim().to_owned())?;
            (!description.is_empty()).then_some(MemoryEntry { name, description })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The memory part of a session's instructions: the index (bounded by [`MAX_INDEX_CHARS`]),
/// or `None` when the profile has no memory yet (the bridge's instructions say how to save).
pub fn index_text(profile: &str, entries: &[MemoryEntry]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let mut text = format!(
        "## Profile memory\n\
         What earlier sessions of the \"{profile}\" profile saved for later ones (a snapshot from \
         this session's start). One line per file; read a file with `meninx_profile_get` (its \
         `path`) before you rely on it, and keep it current with `meninx_profile_edit`.\n"
    );
    let mut shown = 0;
    for e in entries {
        let line = format!("- `{}`: {}\n", e.path(), e.description);
        if text.len() + line.len() > MAX_INDEX_CHARS {
            break;
        }
        text.push_str(&line);
        shown += 1;
    }
    if shown < entries.len() {
        text.push_str(&format!(
            "- ... {} more: `meninx_profile_get` lists every file (condense the memory: merge or \
             remove outdated topics)\n",
            entries.len() - shown
        ));
    }
    Some(text.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;

    #[test]
    fn scan_and_index() {
        let t = TempDir::new("memory");
        let dir = t.0.join("memory");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("docs-server.md"),
            "---\nname: docs server\ndescription: docs site deploy target; login in ~/.env\n---\nfacts\n",
        )
        .unwrap();
        std::fs::write(dir.join("no-front-matter.md"), "just text").unwrap();
        std::fs::write(dir.join("Bad Name.md"), "---\ndescription: d\n---\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "---\ndescription: d\n---\n").unwrap();
        let entries = scan(&dir);
        assert_eq!(
            entries,
            [MemoryEntry {
                name: "docs-server".into(),
                description: "docs site deploy target; login in ~/.env".into(),
            }]
        );
        let text = index_text("team", &entries).unwrap();
        assert!(text.starts_with("## Profile memory"));
        assert!(text.contains("- `memory/docs-server.md`: docs site deploy target"));
        assert_eq!(index_text("team", &[]), None);
        assert_eq!(scan(&t.0.join("missing")), []);
    }

    #[test]
    fn index_is_bounded() {
        let entries: Vec<MemoryEntry> = (0..500)
            .map(|i| MemoryEntry {
                name: format!("topic-{i}"),
                description: "x".repeat(60),
            })
            .collect();
        let text = index_text("p", &entries).unwrap();
        assert!(text.len() <= MAX_INDEX_CHARS + 200);
        assert!(text.contains("more: `meninx_profile_get` lists every file"));
    }

    #[test]
    fn validation() {
        assert!(invalid("---\nname: a\ndescription: what it holds\n---\nfacts").is_none());
        assert!(invalid("no front matter").is_some());
        assert!(invalid("---\nname: a\ndescription:\n---\n").is_some());
        let big = format!("---\ndescription: d\n---\n{}", "x".repeat(MAX_MEMORY_FILE));
        assert!(invalid(&big).unwrap().contains("KiB"));
    }
}
