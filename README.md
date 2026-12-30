# ZyxMail

ZyxMail 是一个单体 Rust 邮件服务器：同一个二进制同时提供 SMTP、Submission、IMAP、POP3 和 Webmail。默认使用本地 redb，适合先在隔离环境完成验证；共享 PostgreSQL 与 S3 兼容对象存储是显式选择的高可用模式。

> 当前版本：`0.1.2`。高可用文档中的生产放行项仍需要真实基础设施验收，不能用本地替身测试代替。

## 能力概览

- SMTP 收信、Submission 提交、IMAP 读信、POP3 兼容和 Webmail。
- Web 前端兼容目标为 Chrome 99 及以上版本；日常使用建议选择仍在接收安全更新的浏览器。
- 本地单机存储；可选 PostgreSQL 元数据和 S3 兼容对象存储共享后端。
- TLS 监听、SIGHUP 证书重载、账户级配额、出站队列和可选 SMTP 中继。
- 可选 SPF、DKIM、DMARC 入站校验，以及按托管域签署外发邮件。
- 离线高可用维护命令：`ha-check`、`ha-import`、`ha-verify`、`ha-export`、`ha-gc`。

## 构建与快速启动

需要稳定版 Rust 工具链。构建和测试应在独立数据卷中运行：

```sh
cargo build --locked --release
cargo test --locked
```

程序从 `ZYX_CONFIG` 指定的文件读取配置；未设置时读取当前目录的 `zyxmail.toml`，两者都不存在时使用安全的回环监听默认值。下面是最小配置骨架，尖括号中的类别名称必须替换为实际值：

```toml
hostname = "mail.<托管域名>"
domains = ["<托管域名>"]
data_dir = "<邮件数据目录>"
bind = "127.0.0.1"
web = 8080
smtp = 2525
submission = 1587
imap = 1143
pop3 = 1110
https = 0
smtps = 0
imaps = 0
pop3s = 0
cert = ""
key = ""
quota_mb = 1024
max_message_mb = 25
connections = 256
direct_mx = false
```

未配置证书时只能使用回环地址；要监听非回环地址或启用 TLS 端口，必须同时提供证书链和私钥。不要把私钥、云存储凭据或运行时密码写入配置文件、命令行或仓库。

初始化第一个账户时，密码从 `ZYX_PASSWORD` 或标准输入读取（不要把密码写入 shell 历史）：

```sh
cargo run --release -- init ACCOUNT_ADDRESS
cargo run --release -- serve
```

可用的维护命令和共享后端约束见 [`docs/HA_RUNBOOK.md`](docs/HA_RUNBOOK.md)。认证模式、DKIM 密钥权限和 DNS 发布步骤见 [`MAIL_AUTH.md`](MAIL_AUTH.md)。

## 自动检查与更新

Linux x86_64 的新版程序可从 GitHub Releases 更新自身。旧版没有更新器，需要先手动安装一次带此功能的版本。默认不联网检查。先备份数据，再在服务配置的顶层设置 `update_mode`，重启服务后在管理员的「服务配置 → 软件更新」查看状态：

| 模式 | 行为 |
| --- | --- |
| `off`（默认） | 不检查、不安装 |
| `check` | 定期检查，允许立即检查，不在网页安装 |
| `manual` | 定期检查，管理员确认显示的版本后安装并重启 |
| `auto` | 定期检查，发现更新即安装并重启；点击「检查并更新」也会触发安装 |

开启后首次检查在启动约一分钟后，之后每隔一天检查。共享存储节点即使启用安装也只检查。自动重启可能中断连接，请先评估维护窗口。

命令行子命令：`--version` 查看版本、`check-update` 只检查、`update` 更新磁盘上的程序。命令行安装不重启已有进程，宜先停服再执行。正式发布包内置来源；源码构建须指定发布仓库。详见[更新来源、权限和回退](docs/RELEASE_PROCESS.md#程序自更新)。

## 默认监听端口

| 服务 | 默认端口 | 说明 |
| --- | ---: | --- |
| Web | 8080 | 仅回环 HTTP；反向代理和公网 TLS 由部署层负责。 |
| SMTP | 2525 | 入站 SMTP。 |
| Submission | 1587 | 已认证提交。 |
| IMAP | 1143 | 明文协议，生产环境应使用加密入口。 |
| POP3 | 1110 | 明文协议，生产环境应使用加密入口。 |
| HTTPS、SMTPS、IMAPS、POP3S | 0 | 默认关闭，配置证书后按需启用。 |

## 存储与高可用边界

本地模式不能把 redb 文件放在多个进程或多个副本之间共享。共享模式必须显式配置，并要求 PostgreSQL 可写主节点、S3 兼容对象存储、加密连接和受保护的运行时凭据；依赖故障时不会自动降级到单机。外部 SMTP 采用持久化后的至少一次语义，不能宣称严格一次投递。

迁移前先停写并排空租约，目标必须是空业务库；共享端已有新写入时，回退必须冻结写入、导出到新目录并独立核验，不能直接复用旧快照。完整设计、验收和回退说明：

- [`docs/DISTRIBUTED_HA_PLAN.md`](docs/DISTRIBUTED_HA_PLAN.md)
- [`docs/HA_ACCEPTANCE_ROLLBACK.md`](docs/HA_ACCEPTANCE_ROLLBACK.md)
- [`docs/HA_RUNBOOK.md`](docs/HA_RUNBOOK.md)

## 安全提示

- 生产部署前请配置 TLS、限制管理入口、使用专用运行账户，并把密钥交给受控的密钥管理系统。
- 外发直投或中继需要单独完成 SPF、DKIM 和 DMARC 评估；程序不会替你修改 DNS 或发送报告。
- 本地隔离演练使用测试替身，不证明真实对象服务、复制、故障域或公网恢复目标已经达标。
- 发现提交结果不确定时应返回临时失败并核对持久化状态，不要盲目重放造成脑裂双写。

## 贡献与发布

提交前运行格式检查和测试：

```sh
cargo fmt --all -- --check
cargo test --locked
```

Pull request 和主分支会执行同样的检查。推送形如 `vMAJOR.MINOR.PATCH` 的版本标签后，GitHub Actions 会构建 Linux x86_64 发布包、生成 SHA-256 校验文件并创建 GitHub Release。详细步骤见 [`docs/RELEASE_PROCESS.md`](docs/RELEASE_PROCESS.md)。
