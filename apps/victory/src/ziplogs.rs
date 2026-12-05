//! `victory zip-logs`: the newest play logs, crash records and configuration
//! in one `.zip` for a bug report, with the Windows user name taken out, and
//! a `summary.txt` that names any known crash it finds ([`diagnose`]).
//!
//! The idea, the crash table's offsets and the plain (stored) zip writer
//! follow larp's `ziplogs.rs` and troubleshooting notes (GPL-3.0-or-later);
//! the offsets are of the title's image `b99f876b74d4a77f`, the build both
//! layers run.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

/// The most of one log that goes in: its end, where a crash is.
const LOG_TAIL: usize = 8 << 20;
/// Play logs taken, newest first.
const PLAY_LOGS: usize = 3;
/// Per-crash records (`temp\*.crash.log`) taken, newest first.
const CRASH_RECORDS: usize = 5;

/// A known way the title or the layer ends, and what to do about it.
struct Known {
    /// What is looked for in the logs (lower case).
    marks: &'static [&'static str],
    what: &'static str,
    fix: &'static str,
}

const KNOWN: &[Known] = &[
    Known {
        marks: &["0x887a0005", "0x887a0006", "device removed", "-2005270523"],
        what: "The GPU device was removed (driver reset or an invalid command).",
        fix: "Update the GPU driver; run once with victory-diag.exe and VICTORY_D3D12_DEBUG=1 and attach that log; \
              then try one change per run: VICTORY_PORT_CONSTANTS=0, VICTORY_RELAY=0, VICTORY_CARD_BUFFERS=0.",
    },
    Known {
        marks: &["0x887a0001"],
        what: "The device was removed by an invalid call (DXGI_ERROR_INVALID_CALL).",
        fix: "Run once with victory-diag.exe and VICTORY_D3D12_DEBUG=1: the debug layer names the call.",
    },
    Known {
        marks: &["amdxc64"],
        what: "AMD's shader compiler (amdxc64) crashed while making a pipeline.",
        fix: "Update to the newest build and delete the shader cache so old translations are made again; \
              a program that still faults can be skipped with VICTORY_LEAVE_OUT=<16-digit hash>.",
    },
    Known {
        marks: &["+0x3e42541"],
        what: "Title breakpoint after the title screen: a graphics texture database file is missing.",
        fix: "Check that <game>\\data\\ttdb\\graphics\\ttdb_graphics.ttpf exists (34,411,776 bytes).",
    },
    Known {
        marks: &["+0x247af2d"],
        what: "Title assert at start (System Init, frame 0) after the output resolution was changed.",
        fix: "Remove the resolution line from the title's settings.ini and pick the size with the upscaler instead.",
    },
    Known {
        marks: &["+0x2219650"],
        what: "Title crash during the boot screens on the Series S profile with full-resolution upscaling.",
        fix: "Set the upscaler scale below 1.0 (quality or performance) or use the Series X profile.",
    },
    Known {
        marks: &["+0x2237178", "+0x2237320"],
        what: "The title could not mount its packages (appdata0.pak missing, renamed or in another folder).",
        fix: "Keep the title's executable in the same folder as appdata0.pak and the title's other archives.",
    },
    Known {
        marks: &["+0x1ce6e13", "+0x29defb1"],
        what: "A truncated or zero-filled archive of the title's.",
        fix: "Verify the game files against your own source copy; a file of the right size can still be damaged.",
    },
    Known {
        marks: &["+0x2215c35", "+0x23cf683", "no frame begun for"],
        what: "The title's hang watchdog: the main loop stalled (usually first-time pipeline making or a disk stall).",
        fix: "Start again: pipelines already made are kept. Let the warm step finish before playing.",
    },
    Known {
        marks: &["watertarget: no host copy"],
        what: "Stopped on purpose: a render target had no host copy (wrong GPU or out of video memory).",
        fix: "Laptops: set victory.exe to High Performance in Windows' Graphics settings; small cards: Series S profile.",
    },
    Known {
        marks: &["exited with 0xc0000409"],
        what: "The layer stopped itself (a panic or a failed allocation).",
        fix: "The lines just before the end of the play log say why; attach this zip to the issue.",
    },
    Known {
        marks: &["error_no_system_resources", "commit valve engaged again", "e_outofmemory", "0x8007000e"],
        what: "The PC ran out of memory to commit (RAM plus page file).",
        fix: "32 GB of RAM is the floor; let Windows manage the page file, or give it 32 GB or more on an SSD; \
              turn ray tracing off (it needs about 4 GB more).",
    },
];

/// The known crashes `text` (logs, lower-cased or not) shows, each once.
fn diagnose(text: &str) -> Vec<&'static Known> {
    let lower = text.to_ascii_lowercase();
    KNOWN.iter().filter(|k| k.marks.iter().any(|m| lower.contains(m))).collect()
}

/// `text` without the user's name in its paths.
fn sanitize(text: &str, user: Option<&str>) -> String {
    let Some(user) = user.filter(|u| u.len() >= 2) else {
        return text.to_owned();
    };
    let mut out = text.to_owned();
    for (from, to) in [
        (format!("C:\\Users\\{user}"), "C:\\Users\\<user>".to_owned()),
        (format!("c:\\users\\{user}"), "c:\\users\\<user>".to_owned()),
        (format!("C:/Users/{user}"), "C:/Users/<user>".to_owned()),
        (format!("\\Users\\{user}\\"), "\\Users\\<user>\\".to_owned()),
    ] {
        out = out.replace(&from, &to);
    }
    // The 8.3 short form of the profile folder (`MAKKAP~1`).
    let short: String = user.chars().filter(|c| !c.is_whitespace()).take(6).collect::<String>().to_uppercase();
    if short.len() >= 2 {
        for n in 1..=4 {
            out = out.replace(&format!("\\{short}~{n}\\"), "\\<user>\\");
        }
    }
    // The bare name anywhere else (a name lookup, a title), any case.
    if user.len() >= 4 {
        out = replace_any_case(&out, user, "<user>");
    }
    out
}

/// `text` with every `from`, in any ASCII case, made `to`.
fn replace_any_case(text: &str, from: &str, to: &str) -> String {
    let (lower, needle) = (text.to_ascii_lowercase(), from.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find(&needle) {
        out.push_str(&text[at..at + found]);
        out.push_str(to);
        at += found + needle.len();
    }
    out.push_str(&text[at..]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// A plain zip (entries stored, not compressed) of `(name, bytes)`.
fn write_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let mut f = fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut central = Vec::new();
    let mut offset = 0u32;
    for (name, data) in entries {
        let name = name.as_bytes();
        let (crc, size) = (crc32(data), data.len() as u32);
        let mut local = Vec::with_capacity(30 + name.len());
        local.extend(0x0403_4B50u32.to_le_bytes());
        local.extend(20u16.to_le_bytes());
        local.extend([0u8; 8]); // flags, method (stored), time, date
        local.extend(crc.to_le_bytes());
        local.extend(size.to_le_bytes());
        local.extend(size.to_le_bytes());
        local.extend((name.len() as u16).to_le_bytes());
        local.extend(0u16.to_le_bytes());
        local.extend(name);
        f.write_all(&local)?;
        f.write_all(data)?;
        central.extend(0x0201_4B50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend([0u8; 8]);
        central.extend(crc.to_le_bytes());
        central.extend(size.to_le_bytes());
        central.extend(size.to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0u8; 12]); // extra, comment, disk, internal and external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name);
        offset = offset.wrapping_add((local.len() + data.len()) as u32);
    }
    f.write_all(&central)?;
    let count = entries.len() as u16;
    let mut end = Vec::with_capacity(22);
    end.extend(0x0605_4B50u32.to_le_bytes());
    end.extend([0u8; 4]);
    end.extend(count.to_le_bytes());
    end.extend(count.to_le_bytes());
    end.extend((central.len() as u32).to_le_bytes());
    end.extend(offset.to_le_bytes());
    end.extend(0u16.to_le_bytes());
    f.write_all(&end)?;
    Ok(())
}

/// The files in `dir` matching `keep`, newest first, at most `most`.
fn newest(dir: &Path, most: usize, keep: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(SystemTime, PathBuf)> = read
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(&keep))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.into_iter().take(most).map(|(_, p)| p).collect()
}

/// The end of a text file, at most [`LOG_TAIL`] bytes.
fn tail(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let from = bytes.len().saturating_sub(LOG_TAIL);
    Some(String::from_utf8_lossy(&bytes[from..]).into_owned())
}

pub fn run() -> Result<()> {
    let cfg = victory_core::Config::load()?;
    let home = cfg.data_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| cfg.data_dir.clone());
    let user = std::env::var("USERNAME").ok();
    let user = user.as_deref();
    let computer = std::env::var("COMPUTERNAME").ok();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen = String::new();
    // `looked_at`: whether the summary reads it ([`diagnose`]); older crash
    // records go in the zip but do not name problems of today.
    let mut add = |name: String, text: Option<String>, looked_at: bool| {
        if let Some(text) = text {
            let mut clean = sanitize(&text, user);
            if let Some(pc) = computer.as_deref().filter(|p| p.len() >= 4) {
                clean = replace_any_case(&clean, pc, "<pc>");
            }
            if looked_at {
                seen.push_str(&clean);
            }
            entries.push((name, clean.into_bytes()));
        }
    };
    let file_name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let logs = home.join("logs");
    for (n, p) in newest(&logs, PLAY_LOGS, |n| n.starts_with("play-") && n.ends_with(".log")).iter().enumerate() {
        add(format!("logs/{}", file_name(p)), tail(p), n == 0);
    }
    for p in newest(&logs, 1, |n| n.ends_with(".log") && !n.starts_with("play-")) {
        add(format!("logs/{}", file_name(&p)), tail(&p), false);
    }
    if let Ok(read) = fs::read_dir(&cfg.data_dir) {
        for title in read.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let id = file_name(&title);
            // Every crash since the first run is in it: the newest only is read.
            let recent = tail(&title.join("crashes.log")).map(|text| {
                let records: Vec<&str> = text.split("unix time ").filter(|r| !r.trim().is_empty()).collect();
                format!("unix time {}", records[records.len().saturating_sub(3)..].join("unix time "))
            });
            let newest_record = recent.as_deref().and_then(|r| r.rsplit("unix time ").next()).map(str::to_owned);
            add(format!("data/{id}/crashes-newest.log"), recent, false);
            add(format!("data/{id}/crashes-last.log"), newest_record.map(|r| format!("unix time {r}")), true);
            for p in newest(&title.join("temp"), CRASH_RECORDS, |n| n.ends_with(".crash.log")) {
                add(format!("data/{id}/{}", file_name(&p)), tail(&p), false);
            }
        }
    }
    if let Some(config) = cfg.source.as_ref().filter(|p| p.is_file()) {
        add("victory.toml".to_owned(), tail(config), false);
    }

    let found = diagnose(&seen);
    let mut summary = format!(
        "ReVIctory {} log bundle\nfiles: {}\n\nKnown problems found in these logs: {}\n",
        env!("CARGO_PKG_VERSION"),
        entries.len(),
        found.len()
    );
    for k in &found {
        summary.push_str(&format!("\n- {}\n  What to do: {}\n", k.what, k.fix));
    }
    if found.is_empty() {
        summary.push_str("(none of the known ones; describe what happened in the issue)\n");
    }
    print!("{summary}");
    entries.push(("summary.txt".to_owned(), summary.into_bytes()));

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    fs::create_dir_all(&logs).ok();
    let out = if logs.is_dir() { logs } else { home };
    let zip = out.join(format!("victory-logs-{stamp}.zip"));
    write_zip(&zip, &entries)?;
    let kb = fs::metadata(&zip).map_or(0, |m| m.len()).div_ceil(1024);
    println!("\nLogs zipped ({kb} KB, Windows user name taken out): {}", zip.display());
    println!("Attach it to the issue with your GPU, driver version, CPU and RAM.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_crashes_are_named_once() {
        let log = "VIctory: unhandled exception 0x80000003 at victory-image-b99f876b74d4a77f.dll+0x247AF2D\n\
                   ... DXGI 0x887A0005 ... device removed ...";
        let found = diagnose(log);
        assert_eq!(found.len(), 2);
        assert!(found[0].what.contains("removed"));
        assert!(found[1].what.contains("resolution"));
        assert!(diagnose("all fine").is_empty());
    }

    #[test]
    fn the_user_name_leaves_paths() {
        let text = r"C:\Users\Makkapakka\AppData\Local and C:\Users\MAKKAP~1\AppData\Local\Temp; lookup destination=MAKKAPAKKA";
        let clean = sanitize(text, Some("Makkapakka"));
        assert!(!clean.to_ascii_lowercase().contains("makkapakka"), "{clean}");
        assert!(!clean.contains("MAKKAP~1"), "{clean}");
        assert_eq!(sanitize(text, None), text);
    }

    #[test]
    fn the_zip_lists_its_entries() {
        let dir = std::env::temp_dir().join(format!("ziplogs-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("t.zip");
        write_zip(&zip, &[("a.txt".into(), b"hello".to_vec()), ("b/c.txt".into(), Vec::new())]).unwrap();
        let bytes = fs::read(&zip).unwrap();
        assert_eq!(&bytes[..4], &0x0403_4B50u32.to_le_bytes());
        let end = &bytes[bytes.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4B50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        fs::remove_dir_all(&dir).ok();
    }
}
