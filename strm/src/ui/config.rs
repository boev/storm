use crate::core::{config_format, yaml::Value};
use std::fmt::Write;

pub(super) fn settings(value: &Value, json: bool) -> String {
    if json {
        return format!(
            "{{\"effective\": {}, \"version\": 1}}\n",
            config_format::flow(value, true)
        );
    }
    let mut output = String::new();
    row(&mut output, "value", value, 0);
    output
}

pub(super) fn value(value: &Value, json: bool) -> String {
    if json {
        return format!("{}\n", config_format::flow(value, true));
    }
    if let Value::String(value) = value {
        return format!("{value}\n");
    }
    let mut output = String::new();
    row(&mut output, "value", value, 0);
    output
}

fn row(out: &mut String, key: &str, value: &Value, indent: usize) {
    let key = Value::String(key.into());
    let _ = write!(
        out,
        "{:indent$}{}:",
        "",
        config_format::flow(&key, false),
        indent = indent
    );
    match value {
        Value::Mapping(map) if map.keys().next().is_some() => {
            out.push('\n');
            for (key, value) in map.iter() {
                row(out, key, value, indent + 2);
            }
        }
        Value::Sequence(items) if !items.is_empty() => {
            out.push('\n');
            for item in items {
                let _ = writeln!(
                    out,
                    "{:width$}- {}",
                    "",
                    config_format::flow(item, false),
                    width = indent + 2
                );
            }
        }
        _ => {
            let _ = writeln!(out, " {}", config_format::flow(value, false));
        }
    }
}
