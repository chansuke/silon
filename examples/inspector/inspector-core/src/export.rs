//! Turns a recorded session into a Rust test.

use serde_json::Value;

use crate::Entry;

/// `value` as JSON in a Rust raw string.
fn raw(value: &Value) -> String {
    let json = value.to_string();
    let mut longest = 0;
    for (i, _) in json.match_indices('"') {
        let hashes = json[i + 1..].bytes().take_while(|b| *b == b'#').count();
        longest = longest.max(hashes);
    }
    let hashes = "#".repeat(longest + 1);
    format!("r{hashes}\"{json}\"{hashes}")
}

/// A test that starts from `base`, sends `actions` and expects `after`.
pub fn test_source(feature: &str, base: &Value, actions: &[Entry], after: &Value) -> String {
    let name: String = feature
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            _ => '_',
        })
        .collect();
    let base = raw(base);
    let after = raw(after);
    let actions: String = actions
        .iter()
        .map(|entry| format!("        {},\n", raw(&entry.action)))
        .collect();
    format!(
        "\
// Recorded by the Silon inspector. Replace `MyFeature` with the feature's
// type. The expected state is what the app did: to reproduce a bug, change
// it to what the app should have done.
#[test]
#[rustfmt::skip]
fn recorded_{name}_session() {{
    let base = {base};
    let actions = [
{actions}    ];
    let expected = {after};

    let base = serde_json::from_str(base).unwrap();
    let mut harness = silon_core::TestHarness::<MyFeature>::new(base);
    for action in actions {{
        harness.send(serde_json::from_str(action).unwrap());
    }}
    let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
    assert_eq!(serde_json::to_value(&harness.state).unwrap(), expected);
}}
"
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn raw_strings_outlast_the_hashes_inside() {
        assert_eq!(raw(&json!(1)), "r#\"1\"#");
        assert_eq!(raw(&json!("a")), "r#\"\"a\"\"#");
        assert_eq!(raw(&json!("#x")), "r##\"\"#x\"\"##");
        assert_eq!(raw(&json!(["###", "#"])), "r####\"[\"###\",\"#\"]\"####");
    }

    #[test]
    fn the_name_is_a_valid_identifier() {
        let source = test_source("My app-2日", &json!(0), &[], &json!(0));
        assert!(
            source.contains("fn recorded_my_app_2__session() {"),
            "{source}"
        );
    }
}
