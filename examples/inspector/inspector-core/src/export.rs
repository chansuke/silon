//! Turns a recorded session into a Rust test.

use serde_json::Value;

use crate::Entry;

/// `value` with the keys of each object in order. Without this the order
/// would depend on whether a crate in the build turns on serde_json's
/// `preserve_order`.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by_key(|(key, _)| *key);
            let fields = fields.into_iter().map(|(k, v)| (k.clone(), sorted(v)));
            Value::Object(fields.collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// `value` as JSON in a Rust raw string.
fn raw(value: &Value) -> String {
    let json = sorted(value).to_string();
    let mut longest = 0;
    for (i, _) in json.match_indices('"') {
        let hashes = json[i + 1..].bytes().take_while(|b| *b == b'#').count();
        longest = longest.max(hashes);
    }
    let hashes = "#".repeat(longest + 1);
    format!("r{hashes}\"{json}\"{hashes}")
}

/// `value` as JSON in a Rust raw string inside `Some`, or `None`.
fn raw_option(value: Option<&Value>) -> String {
    value.map_or_else(|| "None".into(), |value| format!("Some({})", raw(value)))
}

/// A test that starts from `base`, sends `actions`, expects each to emit the
/// effects recorded with it, and expects `after`.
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
        .map(|entry| {
            let effects = raw_option(entry.effects.as_ref());
            format!("        ({}, {effects}),\n", raw(&entry.action))
        })
        .collect();
    format!(
        "\
// Recorded by the Silon inspector. Replace `MyFeature` with the feature's
// type. The expected effects and state are what the app did: to reproduce
// a bug, change them to what the app should have done. `None` marks an
// action whose effects were not recorded.
#[test]
#[rustfmt::skip]
fn recorded_{name}_session() {{
    let base = {base};
    let actions = [
{actions}    ];
    let expected = {after};

    let base = serde_json::from_str(base).unwrap();
    let mut harness = silon_core::TestHarness::<MyFeature>::new(base);
    for (action, effects) in actions {{
        harness.send(serde_json::from_str(action).unwrap());
        let emitted = serde_json::to_value(harness.take_effects()).unwrap();
        if let Some(effects) = effects {{
            let effects: serde_json::Value = serde_json::from_str(effects).unwrap();
            assert_eq!(emitted, effects, \"effects of {{action}}\");
        }}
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
    fn keys_are_in_order_however_they_were_inserted() {
        let mut fields = serde_json::Map::new();
        fields.insert("b".into(), json!([{ "z": 1, "a": 2 }]));
        fields.insert("a".into(), json!(0));
        assert_eq!(
            raw(&Value::Object(fields)),
            r##"r#"{"a":0,"b":[{"a":2,"z":1}]}"#"##
        );
    }

    #[test]
    fn effects_that_were_not_recorded_are_not_checked() {
        let entries = [
            Entry {
                seq: 0,
                action: json!("A"),
                effects: Some(json!([1])),
            },
            Entry {
                seq: 1,
                action: json!("B"),
                effects: None,
            },
        ];
        let source = test_source("f", &json!(0), &entries, &json!(0));
        assert!(
            source.contains(
                "        (r#\"\"A\"\"#, Some(r#\"[1]\"#)),\n        (r#\"\"B\"\"#, None),\n"
            ),
            "{source}"
        );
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
