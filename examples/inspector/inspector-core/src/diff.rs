//! What changed between two JSON values.

use std::fmt;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key(String),
    Index(usize),
}

/// Where a value is. Displays like `sessions[0].title`, or `(root)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Path(pub Vec<Step>);

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("(root)");
        }
        for (i, step) in self.0.iter().enumerate() {
            match step {
                Step::Key(key) if i == 0 => f.write_str(key)?,
                Step::Key(key) => write!(f, ".{key}")?,
                Step::Index(index) => write!(f, "[{index}]")?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change<'a> {
    Added(&'a Value),
    Removed(&'a Value),
    Changed(&'a Value, &'a Value),
}

/// The smallest parts that differ, in the order of the values. A removed
/// array element has its index in `before`, any other its index in `after`.
///
/// Array elements are matched from both ends, so inserting or removing
/// elements in one place does not show the rest as changed.
pub fn diff<'a>(before: &'a Value, after: &'a Value) -> Vec<(Path, Change<'a>)> {
    let mut changes = Vec::new();
    walk(&mut Vec::new(), before, after, &mut changes);
    changes
}

fn walk<'a>(
    path: &mut Vec<Step>,
    before: &'a Value,
    after: &'a Value,
    changes: &mut Vec<(Path, Change<'a>)>,
) {
    if before == after {
        return;
    }
    let at = |path: &[Step], step: Step| Path([path, &[step]].concat());
    match (before, after) {
        (Value::Object(old), Value::Object(new)) => {
            for (key, old_value) in old {
                let step = Step::Key(key.clone());
                match new.get(key) {
                    Some(new_value) => {
                        path.push(step);
                        walk(path, old_value, new_value, changes);
                        path.pop();
                    }
                    None => changes.push((at(path, step), Change::Removed(old_value))),
                }
            }
            for (key, value) in new.iter().filter(|(key, _)| !old.contains_key(*key)) {
                changes.push((at(path, Step::Key(key.clone())), Change::Added(value)));
            }
        }
        (Value::Array(old), Value::Array(new)) => {
            let start = old.iter().zip(new).take_while(|(o, n)| o == n).count();
            let (old, new) = (&old[start..], &new[start..]);
            let same_end = old
                .iter()
                .rev()
                .zip(new.iter().rev())
                .take_while(|(o, n)| o == n)
                .count();
            let (old, new) = (&old[..old.len() - same_end], &new[..new.len() - same_end]);
            for (i, (old_value, new_value)) in old.iter().zip(new).enumerate() {
                path.push(Step::Index(start + i));
                walk(path, old_value, new_value, changes);
                path.pop();
            }
            for (i, value) in old.iter().enumerate().skip(new.len()) {
                changes.push((at(path, Step::Index(start + i)), Change::Removed(value)));
            }
            for (i, value) in new.iter().enumerate().skip(old.len()) {
                changes.push((at(path, Step::Index(start + i)), Change::Added(value)));
            }
        }
        _ => changes.push((Path(path.clone()), Change::Changed(before, after))),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    fn shown(before: &Value, after: &Value) -> Vec<String> {
        diff(before, after)
            .into_iter()
            .map(|(path, change)| match change {
                Change::Added(new) => format!("+ {path} {new}"),
                Change::Removed(old) => format!("- {path} {old}"),
                Change::Changed(old, new) => format!("~ {path} {old} {new}"),
            })
            .collect()
    }

    #[test]
    fn nested_values_show_only_what_changed() {
        let before = json!({ "count": 1, "gone": true, "list": [{ "title": "a", "id": 0 }] });
        let after = json!({ "count": 2, "list": [{ "title": "b", "id": 0 }], "new": null });

        assert_eq!(
            shown(&before, &after),
            [
                "~ count 1 2",
                "- gone true",
                r#"~ list[0].title "a" "b""#,
                "+ new null",
            ]
        );
        assert_eq!(shown(&before, &before), Vec::<String>::new());
        assert_eq!(shown(&json!(1), &json!([1])), ["~ (root) 1 [1]"]);
    }

    #[test]
    fn array_edits_in_one_place_leave_the_rest_alone() {
        let before = json!(["a", "b", "c", "d"]);
        assert_eq!(shown(&before, &json!(["b", "c", "d"])), [r#"- [0] "a""#]);
        assert_eq!(
            shown(&before, &json!(["a", "x", "y", "b", "c", "d"])),
            [r#"+ [1] "x""#, r#"+ [2] "y""#]
        );
        assert_eq!(
            shown(&before, &json!(["a", "x", "d"])),
            [r#"~ [1] "b" "x""#, r#"- [2] "c""#]
        );
        // Equal neighbours must not be matched from both ends at once.
        assert_eq!(shown(&json!([1, 1]), &json!([1])), ["- [1] 1"]);
        assert_eq!(shown(&json!([1]), &json!([1, 1])), ["+ [1] 1"]);
    }

    fn parent<'a>(root: &'a mut Value, path: &Path) -> (&'a mut Value, Step) {
        let (last, init) = path.0.split_last().unwrap();
        let parent = init.iter().fold(root, |value, step| match step {
            Step::Key(key) => &mut value[key],
            Step::Index(index) => &mut value[*index],
        });
        (parent, last.clone())
    }

    /// Applies `changes` to `value`: removals last and from the back, since
    /// their indexes are those before any of them.
    fn apply(mut value: Value, changes: &[(Path, Change)]) -> Value {
        for (path, change) in changes {
            match change {
                Change::Changed(_, new) if path.0.is_empty() => value = (*new).clone(),
                Change::Changed(_, new) => match parent(&mut value, path) {
                    (parent, Step::Key(key)) => parent[key] = (*new).clone(),
                    (parent, Step::Index(index)) => parent[index] = (*new).clone(),
                },
                Change::Added(new) => match parent(&mut value, path) {
                    (parent, Step::Key(key)) => parent[key] = (*new).clone(),
                    (parent, Step::Index(index)) => {
                        parent.as_array_mut().unwrap().insert(index, (*new).clone());
                    }
                },
                Change::Removed(_) => {}
            }
        }
        for (path, change) in changes.iter().rev() {
            if let Change::Removed(old) = change {
                let removed = match parent(&mut value, path) {
                    (parent, Step::Key(key)) => parent.as_object_mut().unwrap().remove(&key),
                    (parent, Step::Index(i)) => Some(parent.as_array_mut().unwrap().remove(i)),
                };
                assert_eq!(removed.as_ref(), Some(*old));
            }
        }
        value
    }

    fn json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            (0..3_i64).prop_map(Value::from),
            "[ab]".prop_map(Value::from),
        ];
        // Few keys and values, so that two values often share parts.
        leaf.prop_recursive(3, 24, 4, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..5).prop_map(Value::from),
                prop::collection::btree_map("[xyz]", inner, 0..4)
                    .prop_map(|map| Value::Object(map.into_iter().collect())),
            ]
        })
    }

    proptest! {
        /// Nothing is missing from a diff, and nothing in it is wrong.
        #[test]
        fn applying_a_diff_to_before_gives_after(before in json_value(), after in json_value()) {
            let changes = diff(&before, &after);
            prop_assert_eq!(changes.is_empty(), before == after);
            for (_, change) in &changes {
                if let Change::Changed(old, new) = change {
                    prop_assert_ne!(old, new);
                }
            }
            prop_assert_eq!(apply(before.clone(), &changes), after);
        }
    }
}
