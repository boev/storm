//! Parser for the small YAML subset used by Storm's Python configuration reader.
use std::fmt;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mapping {
    entries: Vec<(String, Value)>,
}

impl Mapping {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(name, _)| name == key)
    }

    pub fn insert(&mut self, key: String, value: Value) -> Option<Value> {
        if let Some((_, current)) = self.entries.iter_mut().find(|(name, _)| name == &key) {
            return Some(std::mem::replace(current, value));
        }
        self.entries.push((key, value));
        None
    }

    pub(super) fn set_default(&mut self, key: &str, value: Value) {
        if !self.contains_key(key) {
            self.insert(key.into(), value);
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let index = self.entries.iter().position(|(name, _)| name == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn into_entries(self) -> Vec<(String, Value)> {
        self.entries
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(key, _)| key.as_str())
    }
}

impl FromIterator<(String, Value)> for Mapping {
    fn from_iter<T: IntoIterator<Item = (String, Value)>>(iter: T) -> Self {
        let mut map = Self::default();
        for (key, value) in iter {
            map.insert(key, value);
        }
        map
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Integer(String),
    Float(f64),
    String(String),
    Sequence(Vec<Value>),
    Mapping(Mapping),
}
pub(crate) fn as_mapping(value: &Value) -> Option<&Mapping> {
    match value {
        Value::Mapping(map) => Some(map),
        _ => None,
    }
}

pub(crate) fn as_sequence(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Sequence(items) => Some(items),
        _ => None,
    }
}

pub(crate) fn mapping<'a>(parent: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    parent.get(key).and_then(as_mapping)
}

pub(crate) fn text(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YamlError {
    Encoding,
    Line(usize, String),
}

impl fmt::Display for YamlError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encoding => out.write_str("YAML must be UTF-8"),
            Self::Line(number, reason) => write!(out, "YAML line {number}: {reason}"),
        }
    }
}

#[derive(Clone, Copy)]
struct Line<'a> {
    body: &'a str,
    indent: usize,
    number: usize,
}

impl Line<'_> {
    fn error(self, message: impl fmt::Display) -> YamlError {
        YamlError::Line(self.number, message.to_string())
    }
}

pub fn parse_bytes(input: &[u8]) -> Result<Value, YamlError> {
    parse(std::str::from_utf8(input).map_err(|_| YamlError::Encoding)?)
}

pub(crate) fn parse_flow(input: &str) -> Result<Value, YamlError> {
    flow(
        input,
        Line {
            body: input,
            indent: 0,
            number: 1,
        },
    )
}

pub fn parse(input: &str) -> Result<Value, YamlError> {
    let input = input.replace("\r\n", "\n");
    let lines = input
        .split([
            '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
        ])
        .enumerate()
        .filter_map(|(i, line)| prepare(line, i + 1))
        .collect::<Result<Vec<_>, _>>()?;
    let mut lines = lines.as_slice();
    let Some(first) = lines.first().copied() else {
        return Ok(Value::Mapping(Mapping::default()));
    };
    if first.body.starts_with(['{', '[']) {
        let source = lines
            .iter()
            .map(|line| line.body)
            .collect::<Vec<_>>()
            .join(" ");
        return flow(&source, first);
    }
    let parsed = block(&mut lines, first, 0)?;
    if let Some(line) = lines.first() {
        return Err(line.error("unexpected content"));
    }
    if first.indent != 0 {
        return Err(first.error("top-level content must not be indented"));
    }
    Ok(parsed)
}

fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

fn prepare(text: &str, number: usize) -> Option<Result<Line<'_>, YamlError>> {
    let mut line = Line {
        body: text,
        indent: 0,
        number,
    };
    if text[..text.len() - text.trim_start_matches(space).len()].contains('\t') {
        return Some(Err(line.error("tabs are not valid indentation")));
    }
    let comment =
        scan(text).find(|&(i, c, depth)| c == '#' && depth == 0 && boundary(&text[..i], space));
    let text = text[..comment.map_or(text.len(), |row| row.0)].trim_end_matches(space);
    line.body = text.trim_start_matches(' ');
    line.indent = text.len() - line.body.len();
    (!text.trim_matches(space).is_empty()).then(|| check_line(line).map(|()| line))
}

fn boundary(before: &str, allowed: impl FnOnce(char) -> bool) -> bool {
    before.chars().next_back().is_none_or(allowed)
}

fn check_line(line: Line<'_>) -> Result<(), YamlError> {
    let body = line.body;
    if matches!(body, "---" | "...") {
        return Err(line.error("multiple documents are not supported"));
    }
    if scan(body).any(|(i, c, _)| {
        matches!(c, '&' | '*' | '!')
            && boundary(&body[..i], |prev| space(prev) || ",{['\"".contains(prev))
    }) {
        return Err(line.error("anchors, aliases and tags are not supported"));
    }
    if body.starts_with(['|', '>'])
        || body.rsplit_once(':').is_some_and(|(_, tail)| {
            matches!(
                tail.trim_matches(space),
                "|" | ">" | "|+" | "|-" | ">+" | ">-"
            )
        })
    {
        return Err(line.error("block scalars are not supported"));
    }
    Ok(())
}

fn scan(text: &str) -> impl Iterator<Item = (usize, char, i32)> + '_ {
    let (mut quote, mut escaped, mut depth) = (None, false, 0);
    text.char_indices().filter_map(move |(i, c)| {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(end) if c == end => quote = None,
            Some(_) => (),
            None if matches!(c, '\'' | '"') => quote = Some(c),
            None if matches!(c, '[' | '{') => depth += 1,
            None if matches!(c, ']' | '}') => depth -= 1,
            None => return Some((i, c, depth)),
        }
        None
    })
}

fn field(text: &str) -> Option<(&str, &str)> {
    let (i, _, _) = scan(text).find(|&(i, c, depth)| {
        c == ':' && depth == 0 && text[i + 1..].chars().next().is_none_or(space)
    })?;
    Some((
        text[..i].trim_matches(space),
        text[i + 1..].trim_matches(space),
    ))
}

struct Flow<'a> {
    rest: &'a str,
    line: Line<'a>,
}

fn flow(text: &str, line: Line<'_>) -> Result<Value, YamlError> {
    let mut input = Flow { rest: text, line };
    let value = input.value(false, 0)?;
    if !input.rest.trim_matches(space).is_empty() {
        return Err(line.error("unexpected text after value"));
    }
    Ok(value)
}

impl Flow<'_> {
    fn take(&mut self, c: char) -> bool {
        self.rest = self.rest.trim_start_matches(space);
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest;
            return true;
        }
        false
    }

    fn value(&mut self, key: bool, depth: usize) -> Result<Value, YamlError> {
        self.rest = self.rest.trim_start_matches(space);
        match self.rest.chars().next() {
            None => Err(self.line.error("expected a value")),
            Some('[' | '{') => self.collection(depth + 1),
            Some('|' | '>') => Err(self.line.error("block scalars are not supported")),
            Some(c @ ('\'' | '"')) => self.quoted(c).map(Value::String),
            _ => {
                let stop = self
                    .rest
                    .find(|c| matches!(c, ',' | ']' | '}') || (key && c == ':'))
                    .unwrap_or(self.rest.len());
                let (token, rest) = self.rest.split_at(stop);
                self.rest = rest;
                scalar(token.trim_matches(space), self.line)
            }
        }
    }

    fn collection(&mut self, depth: usize) -> Result<Value, YamlError> {
        if depth > 256 {
            return Err(self.line.error("too much nesting"));
        }
        let map = self.rest.starts_with('{');
        self.rest = &self.rest[1..];
        let (end, name) = if map {
            ('}', "mapping")
        } else {
            (']', "sequence")
        };
        let (mut mapping, mut sequence) = (Mapping::default(), Vec::new());
        if !self.take(end) {
            loop {
                let item = self.value(map, depth)?;
                if map {
                    let key = string_key(item, self.line)?;
                    if !self.take(':') {
                        return Err(self.line.error("expected ':' in flow mapping"));
                    }
                    let value = self.value(false, depth)?;
                    put(&mut mapping, key, value, self.line)?;
                } else {
                    sequence.push(item);
                }
                if self.take(end) {
                    break;
                }
                if self.rest.is_empty() {
                    return Err(self.line.error(format_args!("unterminated flow {name}")));
                }
                if !self.take(',') {
                    return Err(self
                        .line
                        .error(format_args!("expected ',' or '{end}' in flow {name}")));
                }
            }
        }
        Ok(collection(map, mapping, sequence))
    }

    fn quoted(&mut self, quote: char) -> Result<String, YamlError> {
        let text = &self.rest[1..];
        let mut chars = text.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if quote == '"' && c == '\\' {
                chars.next();
            } else if c == quote {
                if quote == '\'' && chars.next_if(|&(_, next)| next == '\'').is_some() {
                    continue;
                }
                self.rest = &text[i + 1..];
                return if quote == '\'' {
                    Ok(text[..i].replace("''", "'"))
                } else {
                    decode_json(&text[..i])
                        .ok_or_else(|| self.line.error("invalid double-quoted scalar"))
                };
            }
        }
        Err(self.line.error("unterminated quoted scalar"))
    }
}

fn decode_json(mut text: &str) -> Option<String> {
    let mut output = String::new();
    while let Some(c) = text.chars().next() {
        text = &text[c.len_utf8()..];
        output.push(match c {
            '\\' => {
                let escape = text.chars().next()?;
                text = &text[escape.len_utf8()..];
                match escape {
                    '/' | '"' | '\\' => escape,
                    'b' => '\x08',
                    'f' => '\x0c',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => unicode(&mut text)?,
                    _ => return None,
                }
            }
            c if c < ' ' => return None,
            c => c,
        });
    }
    Some(output)
}

fn unicode(text: &mut &str) -> Option<char> {
    let first = hex_quad(text)?;
    if !(0xd800..=0xdbff).contains(&first) {
        return char::from_u32(u32::from(first));
    }
    *text = text.strip_prefix("\\u")?;
    char::decode_utf16([first, hex_quad(text)?]).next()?.ok()
}

fn hex_quad(text: &mut &str) -> Option<u16> {
    let (hex, rest) = text.split_at_checked(4)?;
    *text = rest;
    u16::from_str_radix(hex, 16)
        .ok()
        .filter(|_| hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn scalar(token: &str, line: Line<'_>) -> Result<Value, YamlError> {
    match token.to_ascii_lowercase().as_str() {
        "" => return Err(line.error("expected a scalar")),
        "null" | "~" => return Ok(Value::Null),
        "true" | "false" => return Ok(Value::Bool(token.eq_ignore_ascii_case("true"))),
        _ => (),
    }
    let digits = token.trim_start_matches(['+', '-']);
    if !digits.is_empty()
        && digits.len() <= 4300
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
        && token.len() - digits.len() <= 1
    {
        return Ok(Value::Integer(
            if digits == "0" {
                digits
            } else {
                token.strip_prefix('+').unwrap_or(token)
            }
            .into(),
        ));
    }
    if token.contains(['.', 'e', 'E']) {
        if let Ok(number) = token.parse::<f64>() {
            if number.is_finite() {
                return Ok(Value::Float(number));
            }
        }
    }
    if token.starts_with(['&', '*', '!']) {
        return Err(line.error("anchors, aliases, tags and block scalars are not supported"));
    }
    Ok(Value::String(token.into()))
}

type Lines<'a> = &'a [Line<'a>];

fn block(lines: &mut Lines<'_>, first: Line<'_>, depth: usize) -> Result<Value, YamlError> {
    if depth > 256 {
        return Err(first.error("too much nesting"));
    }
    let sequence = dash(first.body).is_some();
    let (mut map, mut items) = (Mapping::default(), Vec::new());
    while let Some((line, rest)) = lines
        .split_first()
        .filter(|(line, _)| line.indent == first.indent)
    {
        let line = *line;
        *lines = rest;
        if sequence {
            items.push(sequence_item(lines, line, depth)?);
        } else {
            let (key, value) =
                field(line.body).ok_or_else(|| line.error("expected 'key: value'"))?;
            let key = string_key(flow(key, line)?, line)?;
            if map.contains_key(&key) {
                return Err(duplicate(line, &key));
            }
            map.insert(key, block_value(lines, line, value, depth)?);
        }
        if let Some(next) = lines.first().filter(|next| next.indent > first.indent) {
            return Err(next.error("unexpected indentation"));
        }
    }
    Ok(collection(!sequence, map, items))
}

fn collection(map: bool, entries: Mapping, items: Vec<Value>) -> Value {
    if map {
        Value::Mapping(entries)
    } else {
        Value::Sequence(items)
    }
}

fn dash(body: &str) -> Option<&str> {
    body.strip_prefix("- ")
        .or_else(|| (body == "-").then_some(""))
}

fn nested(lines: &mut Lines<'_>, indent: usize, depth: usize) -> Result<Value, YamlError> {
    match lines.first().copied().filter(|next| next.indent > indent) {
        Some(next) => block(lines, next, depth + 1),
        None => Ok(Value::Null),
    }
}

fn block_value(
    lines: &mut Lines<'_>,
    line: Line<'_>,
    text: &str,
    depth: usize,
) -> Result<Value, YamlError> {
    if text.is_empty() {
        return nested(lines, line.indent, depth);
    }
    let value = flow(text, line)?;
    if let Some(next) = lines.first().filter(|next| next.indent > line.indent) {
        return Err(next.error(if dash(line.body).is_some() {
            "scalar sequence item cannot have nested content"
        } else {
            "scalar value cannot have nested content"
        }));
    }
    Ok(value)
}

fn sequence_item(lines: &mut Lines<'_>, line: Line<'_>, depth: usize) -> Result<Value, YamlError> {
    let rest = dash(line.body)
        .ok_or_else(|| line.error("cannot mix sequence items and mapping entries"))?
        .trim_matches(space);
    let Some((key, value)) = field(rest) else {
        return block_value(lines, line, rest, depth);
    };
    let key = string_key(flow(key, line)?, line)?;
    let value = if value.is_empty() {
        nested(lines, line.indent + 1, depth)?
    } else {
        flow(value, line)?
    };
    let mut map = Mapping::default();
    map.insert(key, value);
    if let Some(next) = lines
        .first()
        .copied()
        .filter(|next| next.indent > line.indent)
    {
        let start = *lines;
        let Value::Mapping(extra) = block(lines, next, depth + 1)? else {
            let last = start[start.len() - lines.len() - 1];
            return Err(last.error("sequence mapping continuation must be a mapping"));
        };
        for (key, value) in extra.entries {
            if map.insert(key, value).is_some() {
                return Err(line.error("duplicate mapping key"));
            }
        }
    }
    Ok(Value::Mapping(map))
}

fn string_key(value: Value, line: Line<'_>) -> Result<String, YamlError> {
    match value {
        Value::String(key) => Ok(key),
        _ => Err(line.error("mapping keys must be strings")),
    }
}

fn put(map: &mut Mapping, key: String, value: Value, line: Line<'_>) -> Result<(), YamlError> {
    if map.contains_key(&key) {
        return Err(duplicate(line, &key));
    }
    map.insert(key, value);
    Ok(())
}

fn duplicate(line: Line<'_>, key: &str) -> YamlError {
    line.error(format_args!("duplicate mapping key {}", python_repr(key)))
}
fn python_repr(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut repr = String::new();
    repr.push(quote);
    for character in value.chars() {
        match character {
            '\\' => repr.push_str("\\\\"),
            '\n' => repr.push_str("\\n"),
            '\r' => repr.push_str("\\r"),
            '\t' => repr.push_str("\\t"),
            c if c == quote => {
                repr.push('\\');
                repr.push(c);
            }
            c if c.is_control() => repr.push_str(&format!("\\x{:02x}", c as u32)),
            c => repr.push(c),
        }
    }
    repr.push(quote);
    repr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_blocks_and_scalar_forms() {
        let source = "list:\n  - name: 'it''s'\n    data: [null, TRUE, +2, 1.5, 2e3, 01, 1e999, \"\\ud83d\\ude00\"]\n";
        let expected =
            "{list: [{name: \"it's\", data: [~, true, 2, 1.5, 2000.0, '01', '1e999', '😀']}]}";
        assert_eq!(parse(source), parse(expected));
        assert!(parse(source).is_ok());
        assert_eq!(
            parse("[999999999999999999999999]"),
            Ok(Value::Sequence(vec![Value::Integer(
                "999999999999999999999999".into()
            )]))
        );
    }

    #[test]
    fn accepts_quoted_block_scalar_containing_flow_delimiters() {
        let value = parse("models:\n  default: 'anthropic/a,xai/b]}'").unwrap();
        let Value::Mapping(profile) = value else {
            panic!("expected a mapping");
        };
        let Some(Value::Mapping(models)) = profile.get("models") else {
            panic!("expected a models mapping");
        };
        assert_eq!(
            models.get("default"),
            Some(&Value::String("anthropic/a,xai/b]}".into()))
        );
    }

    #[test]
    fn matches_python_errors() {
        #[rustfmt::skip]
        let cases = [
            ("a: 1\r\n---", "YAML line 2: multiple documents are not supported"),
            ("a:\n\tb: 1", "YAML line 2: tabs are not valid indentation"),
            ("a: &x 1", "YAML line 1: anchors, aliases and tags are not supported"),
            ("a: |-", "YAML line 1: block scalars are not supported"),
            ("a: 1\na: 2", "YAML line 2: duplicate mapping key 'a'"),
            ("{a: 1, a: 2}", "YAML line 1: duplicate mapping key 'a'"),
            ("[a", "YAML line 1: unterminated flow sequence"),
            ("{a: b", "YAML line 1: unterminated flow mapping"),
            ("[a,]", "YAML line 1: expected a scalar"),
            ("a: \"\\q\"", "YAML line 1: invalid double-quoted scalar"),
            ("default: anthropic/a,xai/b", "YAML line 1: unexpected text after value"),
            ("default: anthropic/a]x", "YAML line 1: unexpected text after value"),
            ("default: anthropic/a}x", "YAML line 1: unexpected text after value"),
            ("true: x", "YAML line 1: mapping keys must be strings"),
            ("a:\n   b: 1\n c: 2", "YAML line 3: unexpected indentation"),
            ("- a: 1\n  a: 2", "YAML line 1: duplicate mapping key"),
            ("- a: 1\n  - b\n  - c", "YAML line 3: sequence mapping continuation must be a mapping"),
        ];
        for (source, message) in cases {
            assert_eq!(parse(source).unwrap_err().to_string(), message);
        }
        assert_eq!(
            parse_bytes(b"\xff").unwrap_err().to_string(),
            "YAML must be UTF-8"
        );
    }
}
