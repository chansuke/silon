//! Example actions made from the JSON Schema of an action type.

use serde_json::{Map, Value, json};

/// How deep references and nesting are followed, as schemas can be recursive.
const MAX_DEPTH: u8 = 8;

/// One action per variant, with the simplest payload the schema allows.
pub fn examples(schema: &Value) -> Vec<Value> {
    let variants = match alternatives(schema) {
        Some(variants) => variants,
        None => std::slice::from_ref(schema),
    };
    variants
        .iter()
        .flat_map(
            |variant| match variant.get("enum").and_then(Value::as_array) {
                Some(names) => names.clone(),
                None => vec![example(variant, schema, 0)],
            },
        )
        .collect()
}

fn alternatives(schema: &Value) -> Option<&[Value]> {
    let list = schema.get("oneOf").or_else(|| schema.get("anyOf"))?;
    list.as_array().map(Vec::as_slice)
}

fn example(schema: &Value, root: &Value, depth: u8) -> Value {
    if depth > MAX_DEPTH {
        return Value::Null;
    }
    let inner = |schema| example(schema, root, depth + 1);
    if let Some(value) = schema.get("const") {
        return value.clone();
    }
    if let Some(target) = schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|path| root.pointer(path.strip_prefix('#')?))
    {
        return inner(target);
    }
    if let Some(first) = schema.get("enum").and_then(|values| values.get(0)) {
        return first.clone();
    }
    if let Some(first) = alternatives(schema).and_then(<[Value]>::first) {
        return inner(first);
    }
    let kind = match schema.get("type") {
        Some(Value::Array(kinds)) => kinds.first(),
        kind => kind,
    };
    match kind.and_then(Value::as_str) {
        Some("string") => json!(""),
        Some("boolean") => json!(false),
        Some("integer" | "number") => schema.get("minimum").cloned().unwrap_or(json!(0)),
        Some("array") => match schema.get("prefixItems").and_then(Value::as_array) {
            Some(items) => items.iter().map(inner).collect(),
            None => json!([]),
        },
        Some("object") => {
            let required = schema.get("required").and_then(Value::as_array);
            let properties: Map<String, Value> = required
                .into_iter()
                .flatten()
                .filter_map(|name| {
                    let name = name.as_str()?;
                    let property = schema.get("properties")?.get(name)?;
                    Some((name.to_owned(), inner(property)))
                })
                .collect();
            Value::Object(properties)
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use silon_core::Feature;

    use super::*;
    use crate::action_name;

    /// The names of the examples for `F`, each of which must be an action.
    fn names<F: Feature>() -> Vec<String>
    where
        F::Action: DeserializeOwned,
    {
        let schema = serde_json::to_value(schemars::schema_for!(F::Action)).unwrap();
        examples(&schema)
            .into_iter()
            .map(|example| {
                let name = action_name(&example).to_owned();
                if let Err(err) = serde_json::from_value::<F::Action>(example.clone()) {
                    panic!("{example} is not an action: {err}");
                }
                name
            })
            .collect()
    }

    #[test]
    fn every_example_of_every_app_is_a_valid_action() {
        let counter = names::<counter_core::CounterFeature>();
        assert!(counter.contains(&"Increment".to_owned()), "{counter:?}");
        let terminal = names::<terminal_core::Terminal>();
        for name in ["NewSession", "Resized", "Key", "Mouse", "Painted", "Exited"] {
            assert_eq!(terminal.iter().filter(|n| *n == name).count(), 1, "{name}");
        }
        assert!(names::<todo_core::TodoFeature>().len() > 4);
        assert!(names::<herdboard_core::Herdboard>().len() > 4);
        assert!(names::<crate::Inspector>().len() > 8);
    }

    #[test]
    fn payloads_take_the_simplest_allowed_value() {
        let of = |schema: Value| examples(&schema);
        assert_eq!(of(json!({ "enum": ["A", "B"] })), [json!("A"), json!("B")]);
        assert_eq!(of(json!({ "anyOf": [{ "const": 1 }] })), [json!(1)]);
        assert_eq!(of(json!({ "type": "integer", "minimum": 3 })), [json!(3)]);
        assert_eq!(of(json!({ "type": ["boolean", "null"] })), [json!(false)]);
        assert_eq!(of(json!({ "type": "number" })), [json!(0)]);
        assert_eq!(of(json!({ "type": "array", "items": {} })), [json!([])]);
        assert_eq!(of(json!({ "$ref": "#/nowhere" })), [Value::Null]);
        let nested = json!({
            "type": "object",
            "required": ["a", "missing"],
            "properties": {
                "a": { "oneOf": [{ "$ref": "#/$defs/Pair" }] },
                "b": { "type": "string" },
            },
            "$defs": { "Pair": {
                "type": "array",
                "prefixItems": [{ "type": "string" }, { "enum": ["x"] }],
            } },
        });
        assert_eq!(of(nested), [json!({ "a": ["", "x"] })]);
    }

    #[test]
    fn a_recursive_schema_ends() {
        let schema = json!({
            "type": "object", "required": ["next"],
            "properties": { "next": { "$ref": "#" } },
        });
        let mut example = &examples(&schema)[0];
        let mut depth = 0;
        while let Some(next) = example.get("next") {
            example = next;
            depth += 1;
        }
        // Each level is one reference and one object.
        assert_eq!((depth, example), (5, &Value::Null));
    }
}
