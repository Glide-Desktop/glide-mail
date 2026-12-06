use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Mail {
    pub path: PathBuf,
    pub subject: String,
    pub from: String,
    pub address: String,
    pub body: String,
    pub code: Option<String>,
}

impl Mail {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(format!("{}: message exceeds 8 MiB", path.display()));
        }
        Self::parse(path.to_owned(), &bytes).ok_or_else(|| format!("{}: invalid email", path.display()))
    }

    fn parse(path: PathBuf, bytes: &[u8]) -> Option<Self> {
        let message = mail_parser::MessageParser::default().parse(bytes)?;
        let sender = message.from().and_then(|addresses| addresses.first());
        let body = message.body_text(0).map_or_else(String::new, |body| body.into_owned());
        Some(Self {
            path,
            subject: message.subject().unwrap_or("(no subject)").to_owned(),
            from: sender
                .and_then(|sender| sender.name().or_else(|| sender.address()))
                .unwrap_or("(unknown sender)")
                .to_owned(),
            address: sender.and_then(|sender| sender.address()).unwrap_or_default().to_owned(),
            code: verification_code(&body),
            body,
        })
    }

    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [&self.subject, &self.from, &self.address, &self.body].iter().any(|s| s.to_lowercase().contains(query))
    }
}

fn verification_code(body: &str) -> Option<String> {
    // shortcut: English and Ukrainian numeric codes only; upgrade when supporting more formats.
    static PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:код(?: підтвердження| входу| перевірки| доступу)?|verification code|security code|one-time code|passcode)[^0-9]{0,80}([0-9]{3}[ -][0-9]{3}|[0-9]{4,8})(?:[^0-9]|$)",
        )
        .expect("valid code pattern")
    });
    let mut codes = pattern.captures_iter(body).filter_map(|capture| capture.get(1));
    let code: String = codes.next()?.as_str().chars().filter(char::is_ascii_digit).collect();
    codes.next().is_none().then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_message_and_extracts_code() {
        let raw = b"From: Sender <sender@example.com>\r\nSubject: Sign in\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nYour verification code is 482916.";
        let mail = Mail::parse(PathBuf::from("test.eml"), raw).unwrap();
        assert_eq!(mail.from, "Sender");
        assert_eq!(mail.address, "sender@example.com");
        assert_eq!(mail.code.as_deref(), Some("482916"));
        assert!(mail.matches("sender"));
    }

    #[test]
    fn ignores_ambiguous_numbers_and_removes_html_scripts() {
        assert_eq!(verification_code("verification code: 123456; verification code: 888888"), None);
        assert_eq!(verification_code("Order 123456"), None);
        assert_eq!(verification_code("Код підтвердження: 482 916").as_deref(), Some("482916"));
        let raw = b"Subject: HTML\r\nContent-Type: text/html\r\n\r\n<p>Hello</p><script>alert(1)</script>";
        let mail = Mail::parse(PathBuf::from("test.eml"), raw).unwrap();
        assert!(mail.body.contains("Hello"));
        assert!(!mail.body.contains("alert(1)"));
    }
}
