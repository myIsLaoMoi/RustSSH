//! Read OSC 7 working-directory announcements without interpreting shell output.
use anyhow::{Result, ensure};
#[derive(Default)]
pub(super) struct Tracker {
    buf: Vec<u8>,
}
impl Tracker {
    pub fn feed(&mut self, bytes: &[u8]) -> Option<String> {
        const PREFIX: &[u8] = b"\x1b]7;file://";
        let mut result = None;
        for &b in bytes {
            if self.buf.is_empty() && b != 27 {
                continue;
            }
            if b == 7 || (b == b'\\' && self.buf.last() == Some(&27)) {
                if let Some(raw) = self.buf.strip_prefix(PREFIX) {
                    let raw = raw.strip_suffix(&[27]).unwrap_or(raw);
                    if let Some(i) = raw.iter().position(|&x| x == b'/')
                        && let Some(path) = decode(&raw[i..])
                    {
                        result = Some(path);
                    }
                }
                self.buf.clear();
            } else {
                if self.buf.len() > 8192 || (b == 27 && !self.buf.starts_with(PREFIX)) {
                    self.buf.clear();
                }
                self.buf.push(b);
                if self.buf.len() <= PREFIX.len() && !PREFIX.starts_with(&self.buf) {
                    self.buf.clear();
                }
            }
        }
        result
    }
}
fn decode(mut raw: &[u8]) -> Option<String> {
    let mut bytes = vec![];
    while !raw.is_empty() {
        if raw[0] == b'%'
            && let Some(digits) = raw.get(1..3)
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16)
        {
            bytes.push(v);
            raw = &raw[3..];
        } else {
            bytes.push(raw[0]);
            raw = &raw[1..];
        }
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}
pub(super) fn cd(path: &str) -> Result<String> {
    ensure!(
        path.starts_with('/') && !path.chars().any(char::is_control),
        "无效的目录路径"
    );
    Ok(format!("cd -- '{}'\r", path.replace('\'', "'\\''")))
}
pub(super) const QUERY: &str =
    "printf '\\033]7;file://%s\\007' \"$(printf '%s' \"$PWD\" | sed 's/%/%25/g')\"\r";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_osc_and_safe_cd() {
        let mut t = Tracker::default();
        assert!(t.feed(b"x\x1b]7;file://host/tmp/k%").is_none());
        assert_eq!(t.feed(b"20z\x1b\\").unwrap(), "/tmp/k z");
        assert!(t.feed(b"\x1b]7;file:///a%0db\x07").is_none());
        assert_eq!(cd("/a'b $HOME").unwrap(), "cd -- '/a'\\''b $HOME'\r");
        assert!(cd("/a\rdate").is_err());
    }
}
