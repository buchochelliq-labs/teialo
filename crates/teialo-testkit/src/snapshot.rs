//! Keep what a graph answers in a file beside your tests, and compare it on
//! every run.
//!
//! [`assert_snapshot!`](crate::assert_snapshot) names a file under the calling
//! crate's `tests/snapshots/`. To write the files, or write them again after a
//! change you meant: `TEIALO_SNAPSHOT=write cargo test`. Read the difference
//! in version control before committing it.

use std::path::Path;

/// Whether this run writes snapshots rather than comparing them.
pub fn writing() -> bool {
    std::env::var("TEIALO_SNAPSHOT").is_ok_and(|v| v == "write")
}

/// What differs between `now` and the snapshot at `path`, for a person:
/// `None` when they are the same. Line endings are not compared.
pub fn difference(path: &Path, now: &str) -> Option<String> {
    let then = match std::fs::read_to_string(path) {
        Ok(then) => then,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some(format!("there is no snapshot at {}: run the test with TEIALO_SNAPSHOT=write to write it", path.display()));
        }
        Err(e) => return Some(format!("{}: {e}", path.display())),
    };
    let (mut ours, mut theirs) = (now.lines(), then.lines());
    let mut line = 0;
    loop {
        line += 1;
        let found = match (ours.next(), theirs.next()) {
            (None, None) => return None,
            (Some(a), Some(b)) if a == b => continue,
            (Some(a), Some(b)) => format!("  snapshot: {b}\n  now:      {a}"),
            (Some(a), None) => format!("  the snapshot ends here\n  now:      {a}"),
            (None, Some(b)) => format!("  snapshot: {b}\n  the answer ends here"),
        };
        return Some(format!(
            "line {line} differs from the snapshot at {}:\n{found}\nIf the change is meant, run the test with TEIALO_SNAPSHOT=write and read the difference.",
            path.display()
        ));
    }
}

/// Write `now` as the snapshot at `path`, so that it compares as the same.
#[track_caller]
pub fn write(path: &Path, now: &str) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    }
    // A final line break, but for an answer that is empty: a file with only
    // a line break would read as one empty line.
    let text = if now.is_empty() || now.ends_with('\n') { now.to_string() } else { format!("{now}\n") };
    std::fs::write(path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

/// Compare `now` with the snapshot at `path`, or write it there when
/// [`writing`]. Panics with the first line that differs.
#[track_caller]
pub fn assert_matches(path: &Path, now: &str) {
    if writing() {
        write(path, now);
        return;
    }
    if let Some(difference) = difference(path, now) {
        panic!("{difference}");
    }
}

/// Compare text with the snapshot `tests/snapshots/<name>.txt` of the crate
/// the test is in, or write it with `TEIALO_SNAPSHOT=write`.
///
/// ```no_run
/// # let cases = teialo_testkit::graph().build();
/// teialo_testkit::assert_snapshot!("acme", cases.show_entity("matter:acme-v-globex"));
/// ```
#[macro_export]
macro_rules! assert_snapshot {
    ($name:expr, $text:expr $(,)?) => {{
        let path = ::std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots").join(format!("{}.txt", $name));
        $crate::snapshot::assert_matches(&path, ::std::convert::AsRef::<str>::as_ref(&$text));
    }};
}
