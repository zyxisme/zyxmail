use super::*;
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use mail_parser::{AddressList, Message, MessageParser, MessagePart};

pub fn quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace(['\r', '\n', '\0'], " ")
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    )
}
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    let mut buf = Vec::new();
    for c in s.chars().chain([' ']) {
        if (' '..='~').contains(&c) {
            if !buf.is_empty() {
                out.push('&');
                out.push_str(&STANDARD_NO_PAD.encode(&buf).replace('/', ","));
                out.push('-');
                buf.clear();
            }
            out.push(c);
            if c == '&' {
                out.push('-')
            }
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                buf.extend(unit.to_be_bytes());
            }
        }
    }
    out.pop();
    out
}
pub fn decode(mut s: &str) -> String {
    if s.eq_ignore_ascii_case("inbox") {
        return "INBOX".into();
    }
    let mut out = String::new();
    while let Some((a, b)) = s.split_once('&') {
        let Some((code, rest)) = b.split_once('-') else {
            break;
        };
        out.push_str(a);
        if code.is_empty() {
            out.push('&')
        } else if let Ok(data) = STANDARD_NO_PAD.decode(code.replace(',', "/")) {
            // IMAP modified UTF-7 encodes each UTF-16 code unit as two bytes.
            // Ignore an incomplete trailing byte rather than indexing past the
            // decoded buffer when handling malformed mailbox names.
            let units = data
                .chunks(2)
                .filter(|v| v.len() == 2)
                .map(|v| u16::from_be_bytes([v[0], v[1]]))
                .collect::<Vec<_>>();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        s = rest
    }
    out.push_str(s);
    out
}
// Keep FETCH section specifiers, including HEADER.FIELDS lists, as one token.
pub fn tokens(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut buf = String::new();
    let (mut quoted, mut esc, mut section) = (false, false, false);
    for c in s.chars() {
        if esc {
            buf.push(c);
            esc = false;
        } else if quoted && c == '\\' {
            esc = true
        } else if c == '"' {
            if quoted {
                out.push(std::mem::take(&mut buf))
            }
            quoted = !quoted
        } else if !quoted && !section && (c.is_whitespace() || c == '(' || c == ')') {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf))
            }
        } else {
            if c == '[' {
                section = true
            }
            if c == ']' {
                section = false
            }
            buf.push(c)
        }
    }
    if !buf.is_empty() {
        out.push(buf)
    }
    out
}
pub const FLAGS: [(&str, u8); 5] = [
    ("\\Seen", SEEN),
    ("\\Flagged", STAR),
    ("\\Deleted", DELETED),
    ("\\Answered", ANSWERED),
    ("\\Draft", DRAFT),
];
pub fn flags(n: u8) -> String {
    FLAGS
        .iter()
        .filter_map(|(f, b)| (n & b != 0).then_some(*f))
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn bits(args: &[String]) -> u8 {
    FLAGS
        .iter()
        .filter(|(f, _)| args.iter().any(|s| s.eq_ignore_ascii_case(f)))
        .fold(0, |a, (_, b)| a | b)
}
fn nstr(s: Option<&str>) -> String {
    s.map(quote).unwrap_or("NIL".into())
}
fn addr(list: Option<AddressList<'_>>) -> String {
    let mut v = String::new();
    if let Some(l) = list {
        for m in l.mailboxes() {
            if let Some((local, domain)) = m.address().and_then(|s| s.rsplit_once('@')) {
                v.push_str(&format!(
                    "({} NIL {} {})",
                    nstr(m.name()),
                    quote(local),
                    quote(domain)
                ));
            }
        }
    }
    if v.is_empty() {
        "NIL".into()
    } else {
        format!("({v})")
    }
}
fn envelope(p: &Message<'_>) -> String {
    let field = |s: &str| {
        p.headers()
            .get(s)
            .map(|h| quote(String::from_utf8_lossy(h.raw_value()).trim()))
            .unwrap_or("NIL".into())
    };
    format!(
        "({} {} {} {} {} {} {} {} {} {})",
        field("Date"),
        field("Subject"),
        addr(p.from()),
        addr(p.sender().or(p.from())),
        addr(p.reply_to().or(p.from())),
        addr(p.to()),
        addr(p.cc()),
        addr(p.bcc()),
        field("In-Reply-To"),
        field("Message-ID")
    )
}
fn structure(part: MessagePart<'_>, ext: bool, depth: usize) -> String {
    let ct = part.content_type();
    let ty = ct
        .as_ref()
        .map(|v| v.ctype())
        .unwrap_or("text")
        .to_ascii_uppercase();
    let sub = ct
        .as_ref()
        .and_then(|v| v.subtype())
        .unwrap_or("plain")
        .to_ascii_uppercase();
    let params = ct
        .map(|c| {
            c.attributes()
                .map(|(k, v)| format!("{} {}", quote(k), quote(v)))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let params = if params.is_empty() {
        "NIL".into()
    } else {
        format!("({params})")
    };
    if depth < 32 && part.is_multipart() && part.children().len() > 0 {
        let body = part
            .children()
            .map(|p| structure(p, ext, depth + 1))
            .collect::<String>();
        let extra = if ext {
            format!(" {params} NIL NIL NIL")
        } else {
            String::new()
        };
        return format!("({body} {}{extra})", quote(&sub));
    }
    let raw = part.raw_body();
    let mut value = format!(
        "{} {} {params} {} {} {} {}",
        quote(&ty),
        quote(&sub),
        nstr(part.content_id()),
        nstr(part.content_description()),
        quote(
            &part
                .content_transfer_encoding()
                .unwrap_or("7BIT")
                .to_ascii_uppercase()
        ),
        raw.len()
    );
    let lines = raw.iter().filter(|b| **b == b'\n').count();
    if ty == "TEXT" {
        value.push_str(&format!(" {lines}"))
    }
    if ty == "MESSAGE" && sub == "RFC822" {
        if depth < 32
            && let Some(n) = MessageParser::default().parse(raw)
        {
            value.push_str(&format!(
                " {} {} {lines}",
                envelope(&n),
                structure(n.root_part(), ext, depth + 1)
            ));
        } else {
            value.push_str(" NIL NIL 0")
        }
    }
    if ext {
        let disp = if let Some(name) = part.attachment_name() {
            format!("(\"ATTACHMENT\" (\"FILENAME\" {}))", quote(name))
        } else {
            "NIL".into()
        };
        value.push_str(&format!(" NIL {disp} NIL NIL"))
    }
    format!("({value})")
}
fn section(p: &Message<'_>, key: &str) -> Vec<u8> {
    let mut part = p.root_part();
    let mut spec = key;
    while spec.starts_with(|c: char| c.is_ascii_digit()) {
        let (n, tail) = spec.split_once('.').unwrap_or((spec, ""));
        let i = n.parse::<usize>().unwrap_or(0);
        if part.is_multipart() {
            let Some(child) = part.children().nth(i.wrapping_sub(1)) else {
                return vec![];
            };
            part = child;
        } else if i != 1 {
            return vec![];
        }
        spec = tail;
    }
    match spec {
        "" if key.is_empty() => p.raw().into(),
        "" | "TEXT" => part.raw_body().into(),
        "HEADER" | "MIME" => {
            let mut v = part.raw_headers().to_vec();
            if !v.ends_with(b"\r\n\r\n") {
                v.extend_from_slice(b"\r\n")
            }
            v
        }
        fields if fields.starts_with("HEADER.FIELDS") => {
            let wanted = tokens(fields);
            let exclude = fields.starts_with("HEADER.FIELDS.NOT");
            let mut data = vec![];
            let mut include = false;
            for line in part.raw_headers().split_inclusive(|b| *b == b'\n') {
                if line == b"\r\n" || line == b"\n" {
                    break;
                }
                if !line.starts_with(b" ") && !line.starts_with(b"\t") {
                    let name = line.split(|v| *v == b':').next().unwrap_or_default();
                    include = exclude
                        != wanted
                            .iter()
                            .skip(1)
                            .any(|v| v.as_bytes().eq_ignore_ascii_case(name))
                }
                if include {
                    data.extend(line)
                }
            }
            data.extend(b"\r\n");
            data
        }
        _ => vec![],
    }
}
pub fn fetch(m: &Msg, raw: &[u8], keys: &[String], seq: usize) -> Result<Vec<u8>> {
    let p = MessageParser::default()
        .parse(raw)
        .context("parse failed")?;
    let mut out = format!("* {seq} FETCH (").into_bytes();
    for (i, k) in keys.iter().enumerate() {
        if i != 0 {
            out.push(b' ')
        }
        let item = match k.as_str() {
            "UID" => format!("UID {}", m.uid),
            "FLAGS" => format!("FLAGS ({})", flags(m.flags)),
            "RFC822.SIZE" => format!("RFC822.SIZE {}", m.size),
            "INTERNALDATE" => format!(
                "INTERNALDATE \"{}\"",
                chrono::DateTime::from_timestamp(m.at, 0)
                    .unwrap()
                    .format("%d-%b-%Y %H:%M:%S +0000")
            ),
            "ENVELOPE" => format!("ENVELOPE {}", envelope(&p)),
            "BODY" | "BODYSTRUCTURE" => {
                format!("{k} {}", structure(p.root_part(), k == "BODYSTRUCTURE", 0))
            }
            _ => {
                let name = k.replace("BODY.PEEK[", "BODY[");
                let (field, range) = name.split_once('<').unwrap_or((&name, ""));
                let spec = match field {
                    "RFC822" => "",
                    "RFC822.HEADER" => "HEADER",
                    "RFC822.TEXT" => "TEXT",
                    _ => field
                        .strip_prefix("BODY[")
                        .and_then(|s| s.strip_suffix(']'))
                        .context("unknown FETCH item")?,
                };
                let data = section(&p, spec);
                let (label, slice) = if let Some((s, l)) =
                    range.trim_end_matches('>').split_once('.')
                {
                    let start = s.parse::<usize>()?;
                    let count = l.parse::<usize>()?;
                    (
                        format!("{field}<{s}>"),
                        &data[start.min(data.len())..start.saturating_add(count).min(data.len())],
                    )
                } else {
                    (field.to_string(), &data[..])
                };
                out.extend(format!("{label} {{{}}}\r\n", slice.len()).bytes());
                out.extend(slice);
                continue;
            }
        };
        out.extend(item.bytes())
    }
    out.extend(b")\r\n");
    Ok(out)
}
