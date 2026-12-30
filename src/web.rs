use crate::{App, mail, now, store::*, token, wire::Wire};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, StatusCode, header::*},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::{net::IpAddr, time::Duration};
type Web = (App, IpAddr, bool);

async fn protect(req: Request, next: Next) -> Response {
    if req.method() == "POST" && req.headers().get("x-zyx").is_none_or(|v| v != "1") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(CONTENT_SECURITY_POLICY,"default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; form-action 'self'; base-uri 'none'; frame-ancestors 'none'".parse().unwrap());
    h.insert(X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(REFERRER_POLICY, "no-referrer".parse().unwrap());
    res
}
async fn index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}
fn probes(ready: impl Fn() -> bool + Send + Sync + Clone + 'static) -> Router {
    Router::new()
        .route("/livez", get(|| async { StatusCode::OK }))
        .route(
            "/readyz",
            get(move || {
                std::future::ready(if ready() {
                    StatusCode::OK
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                })
            }),
        )
}

pub async fn serve(a: App, w: Wire) -> Result<()> {
    let app = a.clone();
    let router = Router::new()
        .route("/", get(index))
        .route("/admin", get(index))
        .route(
            "/style.css",
            get(|| async {
                (
                    [(CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route("/api/{action}", post(api))
        .route("/file/{id}/{part}", get(download))
        .layer(DefaultBodyLimit::max(a.cfg.limit() * 2 + 4096))
        .with_state((a, w.ip, w.secure))
        .merge(probes(move || app.health.ready()))
        .layer(middleware::from_fn(protect));
    let _ = tokio::time::timeout(
        Duration::from_secs(300),
        hyper::server::conn::http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(Duration::from_secs(15))
            .serve_connection(TokioIo::new(w.stream), TowerToHyperService::new(router)),
    )
    .await;
    Ok(())
}
fn sid(headers: &HeaderMap, secure: bool) -> &str {
    headers
        .get(COOKIE)
        .and_then(|c| c.to_str().ok())
        .and_then(|s| {
            s.split(';').find_map(|c| {
                c.trim()
                    .strip_prefix(if secure { "__Host-zyx=" } else { "zyx=" })
            })
        })
        .unwrap_or("")
}
fn session(a: &App, id: &str) -> Option<User> {
    if a.db.shared() {
        return a.db.session(id).ok().flatten();
    }
    let (email, version, expires) = a.sessions.lock().unwrap().get(id)?.clone();
    if expires <= now() {
        return None;
    }
    a.db.user(&email)
        .ok()
        .flatten()
        .filter(|u| !u.disabled && u.version == version)
}
fn fail(code: StatusCode, reason: &str) -> Response {
    (code, Json(json!({"error":reason}))).into_response()
}
async fn download(
    State((a, _, secure)): State<Web>,
    headers: HeaderMap,
    Path((id, part)): Path<(u32, String)>,
) -> Response {
    let Some(u) = session(&a, sid(&headers, secure)) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok((_, raw)) = a.db.get(&u, id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (name, data) = if part == "raw" {
        (format!("message-{id}.eml"), raw)
    } else if let Ok(i) = part.parse()
        && let Ok(f) = mail::file(&raw, i)
    {
        f
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (CONTENT_TYPE, "application/octet-stream".into()),
            (
                CONTENT_DISPOSITION,
                format!(
                    "attachment; filename*=UTF-8''{}",
                    utf8_percent_encode(&name, NON_ALPHANUMERIC)
                ),
            ),
        ],
        data,
    )
        .into_response()
}
fn public(u: &User) -> Value {
    json!({"email":u.email,"name":u.name,"admin":u.admin,"disabled":u.disabled,"aliases":u.aliases,"used":u.used,"count":u.count,"quota_mb":u.quota_mb,"folders":u.folders})
}
fn strval<'a>(p: &'a Value, key: &str) -> &'a str {
    p[key].as_str().unwrap_or("")
}
async fn api(
    State((a, ip, secure)): State<Web>,
    headers: HeaderMap,
    Path(action): Path<String>,
    Json(p): Json<Value>,
) -> Response {
    let id = sid(&headers, secure);
    if action == "login" || action == "logout" {
        let mut key = String::new();
        let mut age = 0;
        if action == "login" {
            let Some(u) = a
                .login(ip, strval(&p, "email"), strval(&p, "password").into())
                .await
            else {
                return fail(
                    StatusCode::UNAUTHORIZED,
                    "登录失败，请检查账号与密码，或稍后重试",
                );
            };
            key = token();
            age = 43200;
            if a.db.shared() {
                if a.db.save_session(&key, &u, age).is_err() {
                    return fail(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable");
                }
            } else {
                let mut sessions = a.sessions.lock().unwrap();
                sessions.retain(|_, (_, _, ts)| *ts > now());
                if sessions.len() >= 10000 {
                    return fail(StatusCode::TOO_MANY_REQUESTS, "会话数量超限");
                }
                sessions.insert(key.clone(), (u.email, u.version, now() + age));
            }
        }
        if a.db.shared() {
            if !id.is_empty() && a.db.logout(id).is_err() {
                return fail(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable");
            }
        } else {
            a.sessions.lock().unwrap().remove(id);
        }
        let cookie = format!(
            "{}zyx={key}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{}",
            if secure { "__Host-" } else { "" },
            if secure { "; Secure" } else { "" }
        );
        return ([(SET_COOKIE, cookie)], Json(json!({"ok":true}))).into_response();
    }
    let Some(u) = session(&a, id) else {
        return fail(StatusCode::UNAUTHORIZED, "请重新登录");
    };
    match dispatch(&a, ip, &u, &action, p).await {
        Ok(v) => Json(v).into_response(),
        Err(e) if e.is::<StoreError>() => {
            let code = match e.downcast_ref::<StoreError>() {
                Some(StoreError::Busy | StoreError::LeaseLost) => StatusCode::CONFLICT,
                Some(StoreError::Unavailable) => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_REQUEST,
            };
            fail(code, &e.to_string())
        }
        Err(e) => fail(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}
async fn dispatch(a: &App, ip: IpAddr, u: &User, act: &str, p: Value) -> Result<Value> {
    let field = |k| strval(&p, k);
    let id = || {
        p["uid"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .context("无效邮件编号")
    };
    let ok = json!({"ok":true});
    match act {
        "me" => {
            let c = &a.cfg;
            return Ok(
                json!({"user":public(u),"hostname":c.hostname,"domains":c.domains,"max":c.max_message_mb,
                "tls":a.tls.read().unwrap().is_some(),"ports":{"SMTP":c.smtp,"Submission":c.submission,"IMAP":c.imap,"POP3":c.pop3,"SMTPS":c.smtps,"IMAPS":c.imaps,"POP3S":c.pop3s,"HTTP":c.web,"HTTPS":c.https}}),
            );
        }
        "list" => {
            let items = a.db.list(u, None)?;
            let mut counts = std::collections::BTreeMap::<String, [u32; 2]>::new();
            let mut star = 0;
            for m in &items {
                let count = counts.entry(m.folder.clone()).or_default();
                count[0] += 1;
                if m.flags & SEEN == 0 {
                    count[1] += 1
                }
                if m.flags & STAR != 0 {
                    star += 1
                }
            }
            let query = field("q").trim().to_lowercase();
            let mut found = vec![];
            for m in items.iter().rev() {
                if p["star"] == true {
                    if m.flags & STAR == 0 {
                        continue;
                    }
                } else if m.folder != field("folder") {
                    continue;
                }
                if p["unread"] == true && m.flags & SEEN != 0 {
                    continue;
                }
                if !query.is_empty()
                    && ![&m.from, &m.name, &m.to, &m.cc, &m.subject, &m.preview]
                        .iter()
                        .any(|v| v.to_lowercase().contains(&query))
                {
                    continue;
                }
                found.push(m)
            }
            let total = found.len();
            let offset = p["offset"].as_u64().unwrap_or(0).min(total as u64) as usize;
            return Ok(
                json!({"items":&found[offset..(offset+50).min(total)],"total":total,"counts":counts,"star":star,"user":public(u)}),
            );
        }
        "read" => {
            let (mut m, raw) = a.db.get(u, id()?)?;
            if m.flags & SEEN == 0 {
                a.db.change(
                    u,
                    &[m.uid],
                    Change::Flags {
                        set: SEEN,
                        clear: 0,
                    },
                )?;
                m.flags |= SEEN
            }
            return mail::detail(&m, &raw);
        }
        "change" => {
            let ids: Vec<u32> = serde_json::from_value(p["ids"].clone())?;
            ensure!(!ids.is_empty() && ids.len() <= 500, "请选中 1–500 封邮件");
            let change = match field("op") {
                "seen" => Change::Flags {
                    set: SEEN,
                    clear: 0,
                },
                "unread" => Change::Flags {
                    set: 0,
                    clear: SEEN,
                },
                "star" => Change::Flags {
                    set: STAR,
                    clear: 0,
                },
                "unstar" => Change::Flags {
                    set: 0,
                    clear: STAR,
                },
                "move" => Change::Move(field("folder")),
                "delete" => Change::Delete,
                _ => bail!("未知操作"),
            };
            a.db.change(u, &ids, change)?;
        }
        "folder" => a.db.folder(u, field("old"), field("new"))?,
        "send" | "draft" => {
            let form: mail::Compose = serde_json::from_value(p)?;
            let (to, raw) = form.build(a, u, act == "draft")?;
            if act == "draft" {
                let id = a.db.append(u, "Drafts", DRAFT | SEEN, &raw, form.draft)?;
                return Ok(json!({"uid":id}));
            }
            let source = Delivery::Submission {
                sender: u,
                draft: form.draft,
            };
            let queued = a.db.deliver(&a.cfg, source, &u.email, &to, &raw)?;
            return Ok(json!({"queued":queued}));
        }
        "password" => {
            ensure!(
                a.login(ip, &u.email, field("current").into())
                    .await
                    .is_some(),
                "原密码不正确"
            );
            let h = a.password(field("password").into()).await?;
            a.db.edit(u, |v| {
                v.hash = h;
                v.version = token();
                Ok(())
            })?;
        }
        _ if !u.admin => bail!("需要管理员权限"),
        "update-status" => return Ok(a.updates.status()),
        "check-update" | "install-update" => {
            a.updates
                .request((act == "install-update").then(|| strval(&p, "version")))?;
            return Ok(a.updates.status());
        }
        "admin" => {
            let users = a.db.users()?.iter().map(public).collect::<Vec<_>>();
            let jobs = a.db.jobs()?;
            let route = if a.cfg.direct_mx {
                "MX 直投"
            } else if a.cfg.relay.is_some() {
                "SMTP 中继"
            } else {
                "仅本地域"
            };
            return Ok(
                json!({"update":a.updates.status(),"health":a.health.metrics(),"users":users,"jobs":jobs,"uptime":now()-a.started,"route":route,
                "inbound_auth":a.cfg.mail_auth.inbound,"dkim":a.mail_auth.signing_domains()}),
            );
        }
        "create" | "edit" => {
            let email = field("email").trim().to_ascii_lowercase();
            let aliases = mail::addresses(field("aliases"));
            ensure!(
                mail::valid(&email)
                    && a.cfg.local(&email)
                    && aliases.iter().all(|v| mail::valid(v) && a.cfg.local(v)),
                "地址必须属于托管域名"
            );
            let quota = p["quota_mb"].as_u64().unwrap_or(a.cfg.quota_mb);
            let name = field("name").trim().to_owned();
            let admin = p["admin"] == true;
            let disabled = p["disabled"] == true;
            if act == "create" {
                let h = a.password(field("password").into()).await?;
                let mut new = User::new(email, name, h, admin, quota);
                new.aliases = aliases;
                new.disabled = disabled;
                a.db.create(new)?;
            } else {
                let other = a.db.user(&email)?.context("账号不存在")?;
                ensure!(
                    email != u.email || admin && !disabled,
                    "不能停用自己或移除自己的管理权限"
                );
                let password = if field("password").is_empty() {
                    None
                } else {
                    Some(a.password(field("password").into()).await?)
                };
                a.db.edit(&other, |v| {
                    if v.admin != admin || v.disabled != disabled || password.is_some() {
                        v.version = token()
                    }
                    if let Some(h) = password {
                        v.hash = h
                    }
                    v.disabled = disabled;
                    v.admin = admin;
                    v.aliases = aliases;
                    v.name = name;
                    v.quota_mb = quota;
                    Ok(())
                })?;
            }
        }
        "remove" => {
            let other = a.db.user(field("email"))?.context("账号不存在")?;
            ensure!(other.email != u.email, "不能删除自己");
            a.db.delete_user(&other)?
        }
        "retry" | "cancel" => {
            let action = if act == "retry" {
                QueueAction::Retry
            } else {
                QueueAction::Cancel
            };
            a.db.manage(field("id"), action)?
        }
        _ => bail!("未知操作"),
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use hyper::{body::Body as _, service::Service};

    #[tokio::test]
    async fn public_probes_return_only_uncached_status() {
        for ready in [false, true] {
            let router = probes(move || ready).layer(middleware::from_fn(protect));
            let service = TowerToHyperService::new(router);
            for path in ["/livez", "/readyz"] {
                let request = hyper::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap();
                let response = service.call(request).await.unwrap();
                let available = path == "/livez" || ready;
                assert_eq!(
                    response.status(),
                    if available {
                        StatusCode::OK
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                );
                assert!(
                    response.headers()[CACHE_CONTROL]
                        .to_str()
                        .unwrap()
                        .contains("no-store")
                );
                assert_eq!(response.body().size_hint().exact(), Some(0));
            }
        }
    }
}
