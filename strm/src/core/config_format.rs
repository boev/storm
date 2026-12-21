use super::yaml::{Mapping, Value};
use std::fmt::Write;

pub(crate) fn flow(value: &Value, json: bool) -> String {
    let mut output = String::new();
    write_flow(&mut output, value, json);
    output
}

pub(crate) fn dump(mapping: &Mapping, header: &str) -> String {
    let mut output = String::new();
    for line in header
        .lines()
        .filter(|line| line.trim_start().starts_with('#'))
    {
        output.push_str(line);
        output.push('\n');
    }
    if mapping.keys().next().is_none() {
        output.push('\n');
    } else {
        write_mapping(&mut output, mapping, 0);
    }
    output
}

fn write_mapping(output: &mut String, mapping: &Mapping, indent: usize) {
    for (key, value) in mapping.iter() {
        let _ = write!(
            output,
            "{:indent$}{}:",
            "",
            string(key, false),
            indent = indent
        );
        match value {
            Value::Mapping(nested) if nested.keys().next().is_some() => {
                output.push('\n');
                write_mapping(output, nested, indent + 2);
            }
            Value::Sequence(items) if !items.is_empty() => {
                output.push('\n');
                for item in items {
                    let _ = writeln!(
                        output,
                        "{:width$}- {}",
                        "",
                        flow(item, false),
                        width = indent + 2
                    );
                }
            }
            _ => {
                let _ = writeln!(output, " {}", flow(value, false));
            }
        }
    }
}

fn write_flow(output: &mut String, value: &Value, json: bool) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Integer(value) => output.push_str(value),
        Value::Float(value) => output.push_str(&float(*value)),
        Value::String(value) => output.push_str(&string(value, json)),
        Value::Sequence(items) => {
            output.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push_str(", ");
                }
                write_flow(output, item, json);
            }
            output.push(']');
        }
        Value::Mapping(mapping) => {
            output.push('{');
            let mut rows = mapping.iter().collect::<Vec<_>>();
            if json {
                rows.sort_unstable_by_key(|(key, _)| *key);
            }
            for (index, (key, value)) in rows.into_iter().enumerate() {
                if index > 0 {
                    output.push_str(", ");
                }
                output.push_str(&string(key, json));
                output.push_str(": ");
                write_flow(output, value, json);
            }
            output.push('}');
        }
    }
}

fn float(value: f64) -> String {
    let repr = format!("{value:?}");
    if let Some((mantissa, exponent)) = repr.split_once('e') {
        if let Ok(exponent) = exponent.parse::<i32>() {
            return format!("{mantissa}e{exponent:+03}");
        }
    }
    repr
}

fn string(value: &str, json: bool) -> String {
    if !json
        && !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_./-".contains(&byte))
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "null" | "true" | "false" | "yes" | "no" | "on" | "off"
        )
        && !(value.bytes().any(|byte| byte.is_ascii_digit()) && value.parse::<f64>().is_ok())
    {
        return value.into();
    }

    let mut output = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\x08' => output.push_str("\\b"),
            '\x0c' => output.push_str("\\f"),
            character
                if character < ' ' || matches!(character, '\u{85}' | '\u{2028}' | '\u{2029}') =>
            {
                let _ = write!(output, "\\u{:04x}", u32::from(character));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}
