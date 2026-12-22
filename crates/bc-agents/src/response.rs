//! Finds the answer of a command line tool in its output.

use serde_json::Value;

use crate::process::LINE_MAX;
use crate::spec::{Format, ResponseSpec, Take};
use crate::tail::Tail;

pub(crate) struct Response<'a> {
    spec: &'a ResponseSpec,
    raw: Tail,
    /// What the lines that match say.
    found: Option<String>,
}

impl<'a> Response<'a> {
    pub fn new(spec: &'a ResponseSpec) -> Self {
        // The answer comes from the lines; the rest is to explain failures.
        let max = if spec.format == Format::Jsonl { 64 << 10 } else { LINE_MAX };
        Self { spec, raw: Tail::new(max), found: None }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.raw.push(bytes);
    }

    pub fn line(&mut self, line: &Value) {
        let value = |pointer: &str| match line.pointer(pointer)? {
            Value::String(value) => Some(value.clone()),
            value => Some(value.to_string()),
        };
        let matches = self.spec.matching.iter().all(|(pointer, want)| value(pointer).as_ref() == Some(want));
        let Some(text) = line.pointer(&self.spec.pointer).and_then(Value::as_str).filter(|_| matches) else {
            return;
        };
        match (&mut self.found, self.spec.take) {
            (Some(found), Take::Concat) if found.len() + text.len() <= LINE_MAX => found.push_str(text),
            (Some(_), Take::Concat) => {}
            (found, _) => *found = Some(text.to_owned()),
        }
    }

    /// The end of the output.
    pub fn raw(&self) -> String {
        self.raw.text()
    }

    pub fn answer(self) -> Result<String, String> {
        match self.spec.format {
            Format::Text => Ok(self.raw.text()),
            Format::Json if self.raw.cut => Err("the response is too long".into()),
            Format::Json => {
                let value: Value = serde_json::from_str(&self.raw.text())
                    .map_err(|e| format!("the response is not JSON: {e}"))?;
                let text = value.pointer(&self.spec.pointer).and_then(Value::as_str);
                Ok(text
                    .ok_or_else(|| format!("the response has no {}", self.spec.pointer))?
                    .trim()
                    .to_owned())
            }
            Format::Jsonl => self
                .found
                .map(|text| text.trim().to_owned())
                .ok_or_else(|| "no matching response line".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(spec: Value, output: &str) -> Result<String, String> {
        let spec = serde_json::from_value(spec).unwrap();
        let mut response = Response::new(&spec);
        response.push(output.as_bytes());
        output
            .lines()
            .filter_map(|line| crate::transcript::json(line.as_bytes()))
            .for_each(|l| response.line(&l));
        response.answer()
    }

    #[test]
    fn json_lines() {
        let output = r#"{"type":"start"}
{"type":"msg","item":{"type":"agent_message","text":"uno "}}
garbage
{"type":"msg","item":{"type":"tool","text":"no"}}
{"type":"msg","item":{"type":"agent_message","text":"dos"}}
{"type":"msg","item":{"type":"agent_message","text":3}}
"#;
        let mut spec =
            json!({"format": "jsonl", "pointer": "/item/text", "match": {"/item/type": "agent_message"}});
        assert_eq!(parse(spec.clone(), output).unwrap(), "dos");
        spec["take"] = "concat".into();
        assert_eq!(parse(spec.clone(), output).unwrap(), "uno dos");
        assert_eq!(parse(spec, "garbage").unwrap_err(), "no matching response line");
        let spec = json!({"format": "jsonl", "pointer": "/t", "match": {"/done": "true", "/n": "1"}});
        assert_eq!(
            parse(spec, "{\"done\":true,\"n\":1,\"t\":\"x\"}\n{\"done\":false,\"t\":\"y\"}").unwrap(),
            "x"
        );
    }

    #[test]
    fn whole_json() {
        let spec = json!({"format": "json", "pointer": "/r/0"});
        assert_eq!(parse(spec.clone(), "{\n\"r\": [\" a \"]}\n").unwrap(), "a");
        assert_eq!(parse(spec.clone(), "{}").unwrap_err(), "the response has no /r/0");
        assert!(parse(spec, "oops").unwrap_err().starts_with("the response is not JSON"));
        let escaped = json!({"format": "json", "pointer": "/a~1b/~0"});
        assert_eq!(parse(escaped, r#"{"a/b": {"~": "x"}}"#).unwrap(), "x");
    }

    #[test]
    fn plain_text() {
        assert_eq!(parse(json!({}), "\n a\nb \n").unwrap(), "a\nb");
    }
}
