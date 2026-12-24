/// The end of a text of any length.
#[derive(Default)]
pub(crate) struct Tail {
    bytes: Vec<u8>,
    max: usize,
    pub cut: bool,
}

impl Tail {
    pub fn new(max: usize) -> Self {
        Self { max, ..Default::default() }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        // Not each time, or every byte would move once per call.
        if self.bytes.len() > 2 * self.max {
            self.bytes.drain(..self.bytes.len() - self.max);
            self.cut = true;
        }
    }

    pub fn text(&self) -> String {
        let start = self.bytes.len().saturating_sub(self.max);
        String::from_utf8_lossy(&self.bytes[start..]).trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_end() {
        let mut tail = Tail::new(4);
        for bytes in ["ab", "cd", "ef", "gh"] {
            tail.push(bytes.as_bytes());
        }
        assert_eq!((tail.text().as_str(), tail.cut), ("efgh", false));
        tail.push(b"i");
        assert_eq!((tail.text().as_str(), tail.cut, tail.bytes.len()), ("fghi", true, 4));
        tail.push("ñañ".as_bytes());
        assert_eq!(tail.text(), "\u{fffd}añ");
    }
}
