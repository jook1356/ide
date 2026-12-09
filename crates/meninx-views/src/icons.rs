//! File and folder icons from the Material Icon Theme (MIT, `assets/material-icons/`, the icon
//! theme of VS Code's `PKief.material-icon-theme`), drawn with iced's `svg` widget. `build.rs`
//! turns the theme's manifest into the tables below; lookups follow VS Code's order: full file
//! name, then the longest extension (`test.ts` before `ts`), then the default file icon.

use std::sync::OnceLock;

use iced::Element;
use iced::Widget as _;
use iced::widget::{Svg, svg};

mod material {
    include!(concat!(env!("OUT_DIR"), "/material_icons.rs"));
}

/// Side of the drawn icons, in logical pixels.
pub const ICON_SIZE: f32 = 14.0;

/// Opacity of icons of git-ignored entries.
pub const IGNORED_OPACITY: f32 = 0.5;

fn find(table: &[(&str, u16)], key: &str) -> Option<u16> {
    table
        .binary_search_by(|(k, _)| (*k).cmp(key))
        .ok()
        .map(|i| table[i].1)
}

/// Icon index for a file name or path (`/` or `\` separated; only the last two parts are used).
fn file_index(path: &str) -> u16 {
    let lower = path.replace('\\', "/").to_lowercase();
    let lower = lower.trim_end_matches('/');
    let (parent, base) = match lower.rsplit_once('/') {
        Some((p, b)) => (p.rsplit('/').next(), b),
        None => (None, lower),
    };
    // Entries such as `.config/stylelintrc` name the parent folder too.
    if let Some(p) = parent
        && let Some(i) = find(&material::FILE_NAMES, &format!("{p}/{base}"))
    {
        return i;
    }
    if let Some(i) = find(&material::FILE_NAMES, base) {
        return i;
    }
    for (dot, _) in base.match_indices('.') {
        let ext = &base[dot + 1..];
        if !ext.is_empty()
            && let Some(i) = find(&material::FILE_EXTENSIONS, ext)
        {
            return i;
        }
    }
    material::FILE
}

/// Icon index for a folder named `name` (its last path part), open (expanded) or closed.
fn folder_index(name: &str, open: bool) -> u16 {
    let lower = name.replace('\\', "/").to_lowercase();
    let base = lower.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let (table, default) = if open {
        (&material::FOLDER_NAMES_OPEN[..], material::FOLDER_OPEN)
    } else {
        (&material::FOLDER_NAMES[..], material::FOLDER)
    };
    find(table, base).unwrap_or(default)
}

/// One handle per icon, created on first use so iced keeps its rasterised image cached.
fn handle(index: u16) -> svg::Handle {
    static HANDLES: [OnceLock<svg::Handle>; material::ICON_COUNT] =
        [const { OnceLock::new() }; material::ICON_COUNT];
    let i = usize::from(index);
    HANDLES[i]
        .get_or_init(|| svg::Handle::from_memory(material::ICONS[i]))
        .clone()
}

fn sized<'a>(index: u16) -> Svg<'a> {
    svg(handle(index)).width(ICON_SIZE).height(ICON_SIZE)
}

/// 14×14 file icon for a file name or path; `""` gives the default file icon.
pub fn file_svg<'a>(name: &str) -> Svg<'a> {
    sized(file_index(name))
}

/// 14×14 folder icon for a folder name or path; `""` gives the default folder icon.
pub fn folder_svg<'a>(name: &str, open: bool) -> Svg<'a> {
    sized(folder_index(name, open))
}

/// 14×14 file icon for a file name or path.
pub fn file_icon<'a, M: 'a>(name: &str) -> Element<'a, M> {
    file_svg(name).boxed()
}

/// 14×14 folder icon for a folder name or path, open (expanded) or closed.
pub fn folder_icon<'a, M: 'a>(name: &str, open: bool) -> Element<'a, M> {
    folder_svg(name, open).boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(index: u16) -> &'static [u8] {
        material::ICONS[usize::from(index)]
    }

    fn same(a: u16, b: u16) -> bool {
        id(a) == id(b)
    }

    #[test]
    fn tables_are_sorted_for_binary_search() {
        for t in [
            &material::FILE_NAMES[..],
            &material::FILE_EXTENSIONS[..],
            &material::FOLDER_NAMES[..],
            &material::FOLDER_NAMES_OPEN[..],
        ] {
            assert!(t.windows(2).all(|w| w[0].0 < w[1].0));
        }
    }

    #[test]
    fn files_by_name_extension_and_default() {
        let rust = file_index("main.rs");
        assert_ne!(rust, material::FILE);
        assert!(same(file_index("src/LIB.RS"), rust));
        assert!(same(file_index(r"crates\a\b.rs"), rust));
        // A file name beats its extension.
        assert_ne!(file_index("Dockerfile"), material::FILE);
        assert_ne!(file_index("package.json"), file_index("other.json"));
        // The longest extension wins.
        assert_ne!(file_index("a.test.ts"), file_index("a.ts"));
        assert_ne!(file_index("types.d.ts"), file_index("a.ts"));
        assert_ne!(file_index(".gitignore"), material::FILE);
        assert_eq!(file_index("no-extension-here"), material::FILE);
        assert_eq!(file_index(""), material::FILE);
        assert_eq!(file_index("x.unknownext"), material::FILE);
    }

    #[test]
    fn folders_by_name_and_state() {
        assert_eq!(folder_index("", false), material::FOLDER);
        assert_eq!(folder_index("", true), material::FOLDER_OPEN);
        assert_eq!(folder_index("zzz-unknown", true), material::FOLDER_OPEN);
        let src = folder_index("src", false);
        assert_ne!(src, material::FOLDER);
        assert_ne!(folder_index("src", true), src);
        assert_eq!(folder_index("repo/SRC/", false), src);
    }

    #[test]
    fn every_icon_is_an_svg() {
        for bytes in material::ICONS {
            assert!(std::str::from_utf8(bytes).unwrap().contains("<svg"));
        }
    }
}
