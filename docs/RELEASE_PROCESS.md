# 发布流程

仓库使用 GitHub Actions 自动检查和发布。发布工作流只响应形如 `vMAJOR.MINOR.PATCH` 的 Git 标签，不会因为普通分支提交而创建 Release。

## 日常检查

本地提交前在独立数据卷运行：

```sh
cargo fmt --all -- --check
cargo test --locked
cargo build --locked --release
```

工作流会在 Pull request 和主分支更新时重复格式检查、测试和发布构建。不要在仓库中提交配置密钥、证书私钥、运行时凭据、邮箱原文或构建产物。

## 发布一个版本

1. 在 `Cargo.toml` 更新 `[package]` 的版本，并同步提交 `Cargo.lock`（若锁文件发生变化）。
2. 更新 `README.md`、相关设计文档和变更说明，确认版本号、兼容性边界和未验证项写清楚。
3. 在本地完成上面的三个命令，检查工作区只包含本次发布改动。
4. 创建带注释的标签 `vMAJOR.MINOR.PATCH`，并将提交与标签推送到 GitHub。
5. 在 Actions 页面确认检查、构建和 Release 步骤全部成功，再下载发布包并在隔离目录校验 `.sha256` 文件。

Release 工作流使用 GitHub 运行器上的 Rust stable 工具链，产出：

- `zyxmail-<版本>-linux-x86_64.tar.gz`：精简后的发布二进制和 README；
- 同名 `.sha256`：供下载后独立校验。

工作流通过最小的 `contents: write` 权限创建 Release，并使用 GitHub 提供的令牌；不需要在仓库变量中保存个人访问令牌。

## 首个版本

首个版本为 `0.1.0`。它包含 SMTP、Submission、IMAP、POP3、Webmail、本地 redb 存储、可选认证签名和共享后端维护命令。高可用文档中的本地演练结果不能替代真实三可用区、复制、对象服务和入口切换验收。

## 失败与回滚

- 构建失败：修复源码或依赖后重新提交同一版本前，不要移动标签。
- 发布失败：先保留标签和工作流日志，修复工作流后重新运行；不要创建内容不同的同名版本。
- 已发布版本发现问题：发布新的补丁版本，保留旧版本的不可变资产；是否撤回由维护者按项目策略决定。
