//! Every `PROJECT_*` switch the documents name is read by the code (#49).
//!
//! A switch is read through a string literal of its whole name
//! (`std::env::var("PROJECT_X")`, `crate::switch::on("PROJECT_X")`,
//! `crate::ab::pick("PROJECT_X")`), so a name the Markdown files give must
//! appear quoted in at least one Rust file. The launchers read a few
//! themselves (the Linux memory guard in `run.sh`): a name read as a shell
//! variable (`${PROJECT_X`) or a PowerShell one (`$env:PROJECT_X`) in a
//! launcher script counts as read too. xtask's own files are left out of
//! the search: this module's tests name switches of their own.

use std::collections::BTreeSet;

/// The `PROJECT_*` names in `text`, without trailing underscores (a prefix
/// such as `PROJECT_` alone or `PROJECT_...` is not a name).
fn names(text: &str) -> BTreeSet<String> {
    const PREFIX: &str = "PROJECT_";
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at + PREFIX.len()..];
        let len = tail
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
            .count();
        let suffix = tail[..len].trim_end_matches('_');
        if !suffix.is_empty() {
            found.insert(format!("{PREFIX}{suffix}"));
        }
        rest = &tail[len..];
    }
    found
}

/// The names of `documented` that no text of `sources` holds in quotes and
/// no launcher script of `scripts` reads as a variable.
fn unread<'a>(
    documented: &'a BTreeSet<String>,
    sources: &[String],
    scripts: &[String],
) -> Vec<&'a str> {
    documented
        .iter()
        .filter(|name| {
            let quoted = format!("\"{name}\"");
            !sources.iter().any(|s| s.contains(&quoted))
                && !scripts.iter().any(|s| read_by_script(name, s))
        })
        .map(String::as_str)
        .collect()
}

/// Whether `script` reads `name` as a variable: `${NAME}`, `${NAME:-x}`,
/// `$NAME` or `$env:NAME`, the name not running on into a longer one.
fn read_by_script(name: &str, script: &str) -> bool {
    ["${", "$", "$env:"].iter().any(|lead| {
        let wanted = format!("{lead}{name}");
        script.match_indices(&wanted).any(|(at, _)| {
            !script[at + wanted.len()..]
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    })
}

#[test]
fn documented_switches_are_read() {
    let root = crate::workspace_root();
    let files = crate::policy::list_files(&root, false).unwrap();
    let read = |path: &String| std::fs::read_to_string(root.join(path)).ok();
    let mut documented = BTreeSet::new();
    let mut doc_of = Vec::new();
    for path in files.iter().filter(|p| p.ends_with(".md")) {
        for name in names(&read(path).unwrap_or_default()) {
            doc_of.push((name.clone(), path.clone()));
            documented.insert(name);
        }
    }
    let sources: Vec<String> = files
        .iter()
        .filter(|p| p.ends_with(".rs") && !p.starts_with("xtask/"))
        .filter_map(read)
        .collect();
    let scripts: Vec<String> = files
        .iter()
        .filter(|p| (p.ends_with(".sh") || p.ends_with(".ps1")) && !p.starts_with("xtask/"))
        .filter_map(read)
        .collect();
    assert!(
        !documented.is_empty(),
        "no PROJECT_* names found in the Markdown files"
    );
    let dead = unread(&documented, &sources, &scripts);
    let report: Vec<String> = dead
        .iter()
        .map(|name| {
            let docs: Vec<&str> = doc_of
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, p)| p.as_str())
                .collect();
            format!("{name} (named in {})", docs.join(", "))
        })
        .collect();
    assert!(
        dead.is_empty(),
        "switches the documents name but no Rust source or launcher reads: {}",
        report.join("; ")
    );
}

#[test]
fn finds_whole_names_only() {
    let text =
        "`PROJECT_LATE_WAIT=3`, PROJECT_LATE_WAITS, `PROJECT_...`, PROJECT_ alone, PROJECT_X_ end";
    let found: Vec<String> = names(text).into_iter().collect();
    assert_eq!(
        found,
        ["PROJECT_LATE_WAIT", "PROJECT_LATE_WAITS", "PROJECT_X"]
    );
}

#[test]
fn a_longer_name_does_not_read_a_shorter_one() {
    let documented = names("PROJECT_LATE_WAIT and PROJECT_WIDE_BACK");
    let sources = [
        "std::env::var_os(\"PROJECT_LATE_WAITS\")".to_owned(),
        "on(\"PROJECT_WIDE_BACK\")".to_owned(),
    ];
    assert_eq!(unread(&documented, &sources, &[]), ["PROJECT_LATE_WAIT"]);
}

#[test]
fn a_launcher_reads_a_switch_as_a_variable() {
    let documented = names("PROJECT_GUARD, PROJECT_GUARD_PERCENT, PROJECT_NIGHT and PROJECT_DAY");
    let scripts = [
        "if [ \"${PROJECT_GUARD:-0}\" = 1 ]; then g=${PROJECT_GUARD_PERCENTS:-85}; fi".to_owned(),
        "if ($env:PROJECT_NIGHT -eq '1') { }  # PROJECT_DAY in a comment".to_owned(),
    ];
    assert_eq!(
        unread(&documented, &[], &scripts),
        ["PROJECT_DAY", "PROJECT_GUARD_PERCENT"]
    );
}
