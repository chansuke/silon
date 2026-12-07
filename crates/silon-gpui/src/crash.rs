//! What a store leaves when `update` or an effect panics, for the next run of the app to
//! serve. Only stores with introspection attached leave it.

use std::any::Any;
use std::path::PathBuf;

use serde_json::Value;

/// Where a store named `name` leaves what it knew when `update` or an effect
/// panicked.
/// The path depends on the executable and the name, so the next run of the
/// same app finds it.
pub fn crash_file(name: &str) -> PathBuf {
    let app = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "app".into());
    let file = format!("silon-crash-{}-{}.json", safe(&app), safe(name));
    std::env::temp_dir().join(file)
}

/// `text` with anything but letters, digits, `-` and `_` replaced.
fn safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Reads and removes what the last run left at `path`, if anything.
pub(crate) fn take(path: &PathBuf) -> Option<Value> {
    let text = std::fs::read(path).ok()?;
    std::fs::remove_file(path).ok();
    serde_json::from_slice(&text).ok()
}

/// Leaves `record` at `path`. A panic is already under way, so a failure is
/// only reported.
pub(crate) fn leave(path: &PathBuf, record: &Value) {
    if let Err(err) = std::fs::write(path, record.to_string()) {
        eprintln!("silon: cannot write {}: {err}", path.display());
    }
}

/// The text a panic was given, as `panic!` and `assert!` give it.
pub(crate) fn message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "panicked without a message".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_name_keeps_only_safe_characters() {
        assert_eq!(safe("todo/list ü-1_a"), "todo_list__-1_a");
        let file = crash_file("a/b");
        let name = file.file_name().unwrap().to_string_lossy();
        assert!(
            name.starts_with("silon-crash-") && name.ends_with("-a_b.json"),
            "{name}"
        );
        assert_eq!(file.parent(), Some(std::env::temp_dir().as_path()));
    }

    #[test]
    fn panic_messages_are_read_from_either_kind_of_payload() {
        assert_eq!(message(&"static"), "static");
        assert_eq!(message(&String::from("formatted 1")), "formatted 1");
        assert_eq!(message(&1_u8), "panicked without a message");
    }
}
