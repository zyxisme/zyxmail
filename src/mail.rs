use crate::{
    now,
    store::{MailStore, Msg, User},
    token,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use mail_builder::MessageBuilder;
use mail_parser::{AddressList, Message, MessageParser};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.contains('.')
        && domain.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
pub fn valid(addr: &str) -> bool {
    addr.len() <= 254
        && addr.split_once('@').is_some_and(|(l, d)| {
            valid_domain(d)
                && !l.is_empty()
                && l.len() <= 64
                && !l.starts_with('.')
                && !l.ends_with('.')
                && !l.contains("..")
                && l.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_{}|~".contains(&b))
        })
}
pub fn addresses(s: &str) -> Vec<String> {
    s.split([',', ';', '，', '；'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}
fn joined(list: Option<AddressList<'_>>) -> String {
    list.map(|l| {
        l.mailboxes()
            .filter_map(|a| a.address())
            .take(100)
            .collect::<Vec<_>>()
            .join(", ")
    })
    .unwrap_or_default()
}
// A domain signature must never authorize a second, unchecked From address.
pub fn single_author(p: &Message<'_>) -> Result<String> {
    let list = p.from().context("缺少发件地址")?;
    ensure!(
        p.headers().all("From").count() == 1 && list.mailboxes().count() == 1,
        "只允许一个发件地址"
    );
    let address = list
        .first()
        .and_then(|m| m.address())
        .context("无效发件地址")?;
    ensure!(valid(address), "无效发件地址");
    Ok(address.to_ascii_lowercase())
}
pub fn parse(raw: &[u8], submission: bool) -> Result<Msg> {
    let p = MessageParser::default()
        .parse(raw)
        .context("邮件格式错误")?;
    let from = p.from().and_then(|a| a.first());
    Ok(Msg {
        size: raw.len() as u64,
        at: now(),
        from: if submission {
            single_author(&p)?
        } else {
            from.and_then(|a| a.address()).unwrap_or_default().into()
        },
        name: from
            .and_then(|a| a.name())
            .unwrap_or_default()
            .chars()
            .take(120)
            .collect(),
        to: joined(p.to()),
        cc: joined(p.cc()),
        subject: p.subject().unwrap_or_default().chars().take(1000).collect(),
        preview: p
            .body_preview(180)
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        attachments: p.attachments().len(),
        ..Default::default()
    })
}
pub fn detail(msg: &Msg, raw: &[u8]) -> Result<Value> {
    let p = MessageParser::default()
        .parse(raw)
        .context("邮件格式错误")?;
    let files:Vec<_>=p.attachments().enumerate().map(|(i,part)|json!({"index":i,"name":part.attachment_name().unwrap_or("attachment"),"size":part.decoded_len()})).collect();
    Ok(
        json!({"meta":msg,"body":p.body_text(0).unwrap_or_default(),"files":files,"reply":joined(p.reply_to()),"mid":p.message_id(),"bcc":joined(p.bcc())}),
    )
}
pub fn file(raw: &[u8], index: usize) -> Result<(String, Vec<u8>)> {
    let p = MessageParser::default()
        .parse(raw)
        .context("邮件格式错误")?;
    let part = p.attachments().nth(index).context("附件不存在")?;
    Ok((
        part.attachment_name().unwrap_or("attachment").into(),
        part.decoded().into_owned(),
    ))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Compose {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub draft: Option<u32>,
    pub reply: String,
    pub files: Vec<Upload>,
    pub keep: Vec<usize>,
}
#[derive(Deserialize)]
pub struct Upload {
    pub name: String,
    pub data: String,
}

impl Compose {
    pub fn build(
        &self,
        app: &crate::Server,
        u: &User,
        draft: bool,
    ) -> Result<(Vec<String>, Vec<u8>)> {
        let to = addresses(&self.to);
        let cc = addresses(&self.cc);
        let bcc = addresses(&self.bcc);
        let targets: Vec<_> = to.iter().chain(&cc).chain(&bcc).cloned().collect();
        ensure!(
            targets.len() <= 50 && targets.iter().all(|a| valid(a)),
            "请填写有效邮箱地址，多个地址用逗号分隔"
        );
        ensure!(
            self.subject.len() <= 1000
                && self.reply.len() <= 998
                && !self
                    .subject
                    .chars()
                    .chain(self.reply.chars())
                    .any(char::is_control),
            "标题或引用无效"
        );
        ensure!(self.files.len() + self.keep.len() <= 40, "附件数量超限");
        let mut b = MessageBuilder::new()
            .from((u.name.as_str(), u.email.as_str()))
            .message_id(format!("{}@{}", token(), app.cfg.hostname))
            .subject(self.subject.as_str())
            .text_body(self.body.as_str());
        if !self.reply.is_empty() {
            b = b.in_reply_to(self.reply.as_str())
        }
        if !to.is_empty() {
            b = b.to(to)
        }
        if !cc.is_empty() {
            b = b.cc(cc)
        }
        if draft && !bcc.is_empty() {
            b = b.bcc(bcc)
        }
        let mut files = vec![];
        let mut size = self.body.len();
        if !self.keep.is_empty() {
            let (msg, raw) = app.db.get(u, self.draft.context("缺少草稿")?)?;
            ensure!(msg.folder == "Drafts", "不是草稿");
            for &i in &self.keep {
                let f = file(&raw, i)?;
                size += f.1.len();
                ensure!(size <= app.cfg.limit(), "附件过大");
                files.push(f)
            }
        }
        for f in &self.files {
            files.push((f.name.clone(), STANDARD.decode(&f.data)?));
        }
        for (name, bytes) in files {
            ensure!(
                !name.chars().any(char::is_control) && name.len() <= 512,
                "无效文件名"
            );
            b = b.attachment("application/octet-stream", name, bytes);
        }
        let raw = b.write_to_vec()?;
        ensure!(raw.len() <= app.cfg.limit(), "邮件过大（含编码开销）");
        Ok((targets, raw))
    }
}
