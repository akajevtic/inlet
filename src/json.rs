use std::fmt::Write;

const DEEPEST: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Plain(String),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    pub fn parse(text: &str) -> Option<Self> {
        let mut reader = Reader { left: text.trim_start_matches('\u{feff}').trim() };
        let value = reader.value(0)?;
        reader.left.is_empty().then_some(value)
    }

    pub fn string(text: &str) -> Self {
        Self::Plain(quote(text))
    }

    pub fn get(&self, key: &str) -> Option<&Self> {
        let Self::Map(entries) = self else { return None };
        entries.iter().find(|(name, _)| unquote(name) == key).map(|(_, value)| value)
    }

    pub fn text(&self, key: &str) -> Option<String> {
        self.get(key)?.as_text()
    }

    pub fn as_text(&self) -> Option<String> {
        match self {
            Self::Plain(raw) if raw.starts_with('"') => Some(unquote(raw)),
            _ => None,
        }
    }

    pub fn write(&self) -> String {
        let mut text = String::new();
        self.write_to(&mut text, 0);
        text
    }

    fn write_to(&self, text: &mut String, depth: usize) {
        let next = |text: &mut String, index: usize| {
            text.push_str(if index == 0 { "\n" } else { ",\n" });
            text.push_str(&"  ".repeat(depth + 1));
        };
        match self {
            Self::Plain(raw) => text.push_str(raw),
            Self::List(items) => {
                text.push('[');
                for (index, item) in items.iter().enumerate() {
                    next(text, index);
                    item.write_to(text, depth + 1);
                }
                close(text, items.is_empty(), depth, ']');
            }
            Self::Map(entries) => {
                text.push('{');
                for (index, (name, value)) in entries.iter().enumerate() {
                    next(text, index);
                    let _ = write!(text, "{name}: ");
                    value.write_to(text, depth + 1);
                }
                close(text, entries.is_empty(), depth, '}');
            }
        }
    }
}

fn close(text: &mut String, empty: bool, depth: usize, end: char) {
    if !empty {
        text.push('\n');
        text.push_str(&"  ".repeat(depth));
    }
    text.push(end);
}

pub fn quote(text: &str) -> String {
    let mut quoted = String::from('"');
    for letter in text.chars() {
        match letter {
            '"' | '\\' => quoted.extend(['\\', letter]),
            letter if letter.is_control() => {
                let _ = write!(quoted, "\\u{:04x}", letter as u32);
            }
            letter => quoted.push(letter),
        }
    }
    quoted.push('"');
    quoted
}

fn unquote(raw: &str) -> String {
    let mut units = Vec::new();
    let mut letters = raw[1..raw.len() - 1].chars();
    while let Some(letter) = letters.next() {
        let letter = match letter {
            '\\' => match letters.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some('b') => '\u{8}',
                Some('f') => '\u{c}',
                Some('u') => {
                    let digits: String = letters.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&digits, 16).unwrap_or(0xFFFD));
                    continue;
                }
                other => other.unwrap_or('\\'),
            },
            letter => letter,
        };
        units.extend_from_slice(letter.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16_lossy(&units)
}

struct Reader<'a> {
    left: &'a str,
}

impl Reader<'_> {
    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > DEEPEST {
            return None;
        }
        match self.left.chars().next()? {
            '{' => {
                let mut entries = Vec::new();
                self.items('}', |reader| {
                    let name = reader.string()?;
                    reader.take(':')?;
                    entries.push((name, reader.value(depth + 1)?));
                    Some(())
                })?;
                Some(Value::Map(entries))
            }
            '[' => {
                let mut items = Vec::new();
                self.items(']', |reader| {
                    items.push(reader.value(depth + 1)?);
                    Some(())
                })?;
                Some(Value::List(items))
            }
            '"' => self.string().map(Value::Plain),
            _ => {
                let end = self
                    .left
                    .find(|letter: char| !letter.is_ascii_alphanumeric() && !"+-.".contains(letter))
                    .unwrap_or(self.left.len());
                let word = &self.left[..end];
                let known = matches!(word, "true" | "false" | "null");
                let number = word.starts_with(|first: char| first == '-' || first.is_ascii_digit())
                    && word.parse::<f64>().is_ok();
                (known || number).then(|| Value::Plain(self.skip(end)))
            }
        }
    }

    fn items(&mut self, end: char, mut item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.skip(1);
        if self.take(end).is_some() {
            return Some(());
        }
        loop {
            item(self)?;
            if self.take(',').is_none() {
                return self.take(end);
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let mut escaped = false;
        for (at, letter) in self.left.char_indices() {
            match letter {
                '"' if at == 0 => {}
                _ if at == 0 => return None,
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => return Some(self.skip(at + 1)),
                _ => {}
            }
        }
        None
    }

    fn take(&mut self, wanted: char) -> Option<()> {
        self.left.starts_with(wanted).then(|| {
            self.skip(wanted.len_utf8());
        })
    }

    fn skip(&mut self, count: usize) -> String {
        let (taken, left) = self.left.split_at(count);
        self.left = left.trim_start();
        taken.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_order_numbers_and_escapes() {
        let text = "{\n  \"b\": 1.50,\n  \"a\": [\n    \"\\u0041\\\\ \\\"x\\\"\",\n    true,\n    {}\n  ],\n  \"c\": []\n}";
        assert_eq!(Value::parse(text).unwrap().write(), text);
        let tight = text.replace(['\n', ' '], "");
        assert_eq!(Value::parse(&tight).unwrap().write(), text.replace("\\\\ ", "\\\\"));
    }

    #[test]
    fn texts_are_read_and_written() {
        let value = Value::parse(r#"{"k":"a\nb \u0160\ud83d\ude00","n":4}"#).unwrap();
        assert_eq!(value.text("k").unwrap(), "a\nb Š😀");
        assert_eq!(value.text("n"), None);
        assert_eq!(value.text("other"), None);
        let path = "C:\\a \"b\"\n";
        assert_eq!(Value::string(path).as_text().unwrap(), path);
    }

    #[test]
    fn damaged_files_are_refused() {
        for text in ["", "{", "{\"a\"}", "[1,]", "{} x", "// a\n{}", "\"a", "{a:1}", "[01x]", "-"] {
            assert_eq!(Value::parse(text), None, "{text}");
        }
        assert_eq!(Value::parse(&"[".repeat(5000)), None);
        assert_eq!(Value::parse("\u{feff}{}"), Some(Value::Map(vec![])));
    }
}
