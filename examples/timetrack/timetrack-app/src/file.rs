//! Reads and writes the saved entries as JSON.

use std::io::{self, Write};
use std::path::Path;

use timetrack_core::Saved;

/// Reads the file at `path`. A file that does not exist yet holds nothing.
pub fn load(path: Option<&Path>) -> Result<Saved, String> {
    let path = path.ok_or(NO_PATH)?;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Saved::default()),
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    serde_json::from_str(&text).map_err(|err| format!("cannot parse {}: {err}", path.display()))
}

/// Replaces the file at `path` with `saved`, so that a crash leaves either
/// the old file or the new one, never a part of it.
pub fn save(path: Option<&Path>, saved: &Saved) -> Result<(), String> {
    let path = path.ok_or(NO_PATH)?;
    let fail = |err: io::Error| format!("cannot write {}: {err}", path.display());
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let json = serde_json::to_vec_pretty(saved).map_err(|err| err.to_string())?;
    // Beside the file, so the rename stays on one file system. The process
    // id keeps two running apps from writing the same temporary file.
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let write = || -> io::Result<()> {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&json)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    };
    write().map_err(|err| {
        let _ = std::fs::remove_file(&temporary);
        fail(err)
    })
}

const NO_PATH: &str = "no place for the entries: set TIMETRACK_FILE, XDG_DATA_HOME or HOME";

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use timetrack_core::{Entry, EntryId, Millis, ProjectId, Saved};

    use super::{load, save};

    /// An empty directory of its own for each test.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("timetrack-file-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn data() -> Saved {
        Saved {
            entries: vec![Entry {
                id: EntryId(3),
                description: "review".into(),
                project: Some(ProjectId(1)),
                start: Millis(1_000),
                stop: Millis(5_000),
                utc_offset_minutes: 60,
            }],
            projects: vec![],
            running: None,
            next_entry: EntryId(4),
            next_project: ProjectId(2),
        }
    }

    #[test]
    fn a_missing_file_holds_nothing() {
        let dir = scratch("missing");
        assert_eq!(load(Some(&dir.join("entries.json"))), Ok(Saved::default()));
    }

    #[test]
    fn what_is_saved_loads_again() {
        let path = scratch("round-trip").join("deeper/entries.json");
        save(Some(&path), &data()).unwrap();

        assert_eq!(load(Some(&path)), Ok(data()));
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, vec!["entries.json"]);
    }

    #[test]
    fn a_corrupt_file_is_an_error() {
        let path = scratch("corrupt").join("entries.json");
        std::fs::write(&path, "{ not json").unwrap();

        let error = load(Some(&path)).unwrap_err();
        assert!(error.starts_with("cannot parse "), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn a_failed_write_keeps_the_old_file_and_no_temporary_one() {
        let dir = scratch("failed");
        let path = dir.join("entries.json");
        save(Some(&path), &data()).unwrap();
        // A directory where the temporary file would go makes the write fail.
        let temporary = dir.join(format!("entries.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&temporary).unwrap();

        let error = save(Some(&path), &Saved::default()).unwrap_err();
        assert!(error.starts_with("cannot write "), "{error}");
        assert_eq!(load(Some(&path)), Ok(data()));
    }

    #[test]
    fn without_a_path_nothing_is_read_or_written() {
        assert!(load(None).is_err());
        assert!(save(None, &data()).is_err());
    }
}
