//! Which file in a folder is the title's executable: the first `Executable`
//! its manifest (`MicrosoftGame.config`) lists, else the folder's only `.exe`
//! besides ours. The repository does not name the title's files.

use std::path::{Component, Path, PathBuf};

/// The title's executable in `dir`, if there is one to tell.
pub(crate) fn in_folder(dir: &Path) -> Option<PathBuf> {
    let manifest = std::fs::read_to_string(dir.join("MicrosoftGame.config")).unwrap_or_default();
    if let Some(name) = executable_name(&manifest)
        && Path::new(&name).components().all(|c| matches!(c, Component::Normal(_)))
        && dir.join(&name).is_file()
    {
        return Some(dir.join(name));
    }
    let ours = std::env::current_exe().ok().and_then(|p| p.file_name().map(ToOwned::to_owned));
    let mut exes = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
        .filter(|p| ours.as_deref().is_none_or(|o| p.file_name() != Some(o)));
    let one = exes.next()?;
    exes.next().is_none().then_some(one)
}

/// The `Name` of the manifest's first `Executable` element (comments skipped).
fn executable_name(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        if rest.starts_with("<!--") {
            rest = &rest[rest.find("-->")? + 3..];
            continue;
        }
        let end = tag_end(rest)?;
        let tag = &rest[1..end - 1];
        rest = &rest[end..];
        if tag.split_whitespace().next() == Some("Executable") {
            return attribute(tag, "Name");
        }
    }
    None
}

/// Where the tag that starts `text` ends, past its `>`; a `>` in a quoted
/// attribute value is part of the value.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if c == open => quote = None,
            (None, '>') => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// The value of attribute `name` in the text of a tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let follows_space = rest[..at].ends_with(char::is_whitespace);
        rest = &rest[at + name.len()..];
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        if !follows_space {
            continue;
        }
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let value = &value[1..];
        return value.find(quote).map(|e| value[..e].to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_manifest_then_the_only_exe() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(in_folder(dir.path()), None);
        std::fs::write(dir.path().join("title.exe"), b"").unwrap();
        assert_eq!(in_folder(dir.path()), Some(dir.path().join("title.exe")));
        std::fs::write(dir.path().join("other.exe"), b"").unwrap();
        assert_eq!(in_folder(dir.path()), None);
        std::fs::write(
            dir.path().join("MicrosoftGame.config"),
            "<Game><!-- <Executable Name=\"no.exe\"/> --><ExecutableList><Executable Name=\"other.exe\" Id=\"Game\"/></ExecutableList></Game>",
        )
        .unwrap();
        assert_eq!(in_folder(dir.path()), Some(dir.path().join("other.exe")));
    }

    #[test]
    fn does_not_follow_a_name_out_of_the_folder() {
        assert_eq!(executable_name("<Executable Name=\"..\\x.exe\"/>").as_deref(), Some("..\\x.exe"));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("MicrosoftGame.config"), "<Executable Name=\"../x.exe\"/>").unwrap();
        assert_eq!(in_folder(dir.path()), None);
    }
}
