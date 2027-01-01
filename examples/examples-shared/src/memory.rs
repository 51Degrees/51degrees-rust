/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! The memory the running example holds, for the performance examples.
//!
//! The data file is loaded outside Rust's allocator, so the figure comes from
//! the operating system and covers the whole process.

/// The physical memory this process holds now, in bytes, or `None` where the
/// operating system does not say.
pub fn resident_memory_bytes() -> Option<u64> {
    resident_kilobytes().map(|kilobytes| kilobytes * 1024)
}

/// A memory figure in megabytes, or "not available".
pub fn format_memory(bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) => format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)),
        None => "not available".to_owned(),
    }
}

/// Linux reports the figure in the process's status file.
#[cfg(target_os = "linux")]
fn resident_kilobytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    digits(line)
}

/// Windows reports the figure as the last field of the process's `tasklist`
/// line.
#[cfg(windows)]
fn resident_kilobytes() -> Option<u64> {
    let filter = format!("PID eq {}", std::process::id());
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    digits(text.trim().rsplit("\",\"").next()?)
}

/// Other systems report the figure through `ps`.
#[cfg(not(any(target_os = "linux", windows)))]
fn resident_kilobytes() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    digits(&String::from_utf8_lossy(&output.stdout))
}

/// The digits of `text` read as one number, so a figure such as `12,345 K`
/// reads as 12345 whatever its separator.
fn digits(text: &str) -> Option<u64> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_holds_some_memory() {
        let bytes = resident_memory_bytes().expect("the system reports the figure");
        assert!(bytes > 0);
    }

    #[test]
    fn a_figure_reads_the_same_with_any_separator() {
        assert_eq!(digits("VmRSS:\t   12345 kB"), Some(12345));
        assert_eq!(digits("12,345 K\""), Some(12345));
        assert_eq!(digits("12.345 K\""), Some(12345));
        assert_eq!(digits("none"), None);
    }

    #[test]
    fn a_missing_figure_is_not_available() {
        assert_eq!(format_memory(Some(3 * 1024 * 1024)), "3.0 MB");
        assert_eq!(format_memory(None), "not available");
    }
}
