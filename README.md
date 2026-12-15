# TermGate

[中文](README.md) · [English](README.en.md)

一个轻量、离线、数据自持的跨平台 SSH 工作台，终端、隧道、SFTP 都在一个窗口里完成。

基于 Rust + egui 的独立 SSH 工作台。当前已经打通真实 SSH 连接、交互式终端、本地端口转发隧道和 SFTP 文件管理。

## 界面预览

**新建主机** — 别名、地址、端口、认证方式与分组集中配置：

![新建主机](screenshot/server_add.png)

**交互式终端** — 真实 SSH 会话、多标签，右侧会话面板跟随当前主机：

![交互式终端](screenshot/server_connect.png)

**SFTP 文件管理** — 远端目录浏览、上传、下载、新建目录、重命名与删除：

![SFTP 文件管理](screenshot/sftp.png)

**本地端口转发** — 为 MySQL 等服务添加并管理本地隧道：

![本地端口转发](screenshot/tunnels.png)

**会话日志** — 连接、断开、自动重连、隧道与传输事件集中可查：

![会话日志](screenshot/logs.png)

**设置** — 语言、字号、滚动缓冲、连接参数、自动重连与下载目录：

![设置](screenshot/setting.png)

## 运行

```sh
cargo run
```

主要目标平台是 Windows。界面优先加载微软雅黑（中文）和 Consolas（终端等宽字体）；macOS / Linux 会自动回退到系统字体。

## 打包

项目已配置 `cargo-packager` 和 GitHub Actions（`.github/workflows/release.yml`）。

在对应系统本地打包：

```sh
cargo install cargo-packager --version 0.11.8 --locked

# Windows（NSIS 安装包，输出到 dist/*.exe）
cargo packager --release --formats nsis

# macOS（DMG，输出到 dist/*.dmg）
cargo packager --release --formats dmg

# Linux（deb + AppImage，输出到 dist/*.deb 和 dist/*.AppImage）
cargo packager --release --formats deb,appimage
```

推送 `v*` 标签会触发工作流构建三平台安装包并创建 GitHub Release；也可以在 GitHub Actions 页面手动触发 `workflow_dispatch`。当前未配置 Windows/macOS 代码签名，macOS 首次打开可能需要在系统设置中允许。

## 已实现

- **SSH 连接**：密码、私钥（含口令）、SSH Agent（Windows OpenSSH 命名管道 / Unix `SSH_AUTH_SOCK`）。
- **主机指纹**：首次连接自动记录到 `known_hosts`；指纹变更会硬失败并阻止连接。
- **交互式终端**：真实 PTY、输入输出、窗口 resize、ANSI/256 色/真彩色、光标、滚动缓冲；基于 `vt100` 解析。
- **主机管理**：新增/编辑/删除、搜索、分组、标签、连接状态。
- **界面语言**：设置中可切换 English / 中文，默认 English；语言选择保存到 SQLite。
- **分组管理**：右上角“分组管理”入口，可新建、编辑分组名称和排序、删除分组；分组内存在主机成员时不允许删除，仅可删除空分组。
- **本地端口转发**：`127.0.0.1:<local> → remote:port`，支持隧道命名、编辑、启动/停止、状态展示和真实数据转发；运行中的隧道需先停止才能编辑或删除。
- **自动重连**：设置中开启后，意外断线会按 2/5/10/30 秒退避重试；手动“关闭”、正常退出 shell 或关闭标签不会触发。
- **SFTP**：远端目录浏览、上传文件/目录、下载、新建目录、删除、重命名；传输进度与取消，原生文件对话框。SFTP 不会自动连接，需要在会话面板点击“连接 SFTP”。
- **会话面板**：页签顺序为信息、日志、隧道、SFTP，默认显示信息；切换主机后 SFTP 回到未连接状态。日志会记录连接、断开、自动重连、隧道和 SFTP 等会话事件。
- **隧道持久化**：定义保存到 SQLite；隧道始终手动启动，不会在应用启动时自动建立。
- **凭据保存**：密码和私钥口令用 AES-256-GCM 加密后存入 SQLite；主密钥保存在系统钥匙串（Windows Credential Manager / macOS Keychain / Secret Service），重连无需再次输入。
- **主机/隧道持久化**：SQLite（`%APPDATA%\TermGate\data\termgate.db`，Windows）；旧 `state.json` 首次启动时自动迁移。
- 新建主机表单、设置弹窗、三栏界面、深色主题、`Ctrl+N` 新建主机、`Ctrl+G` 分组管理。

## 本地联调

仓库自带一个测试 SSH 服务：

```sh
cargo run -p termgate-core --example local_sshd
```

然后新建主机：

- 地址：`127.0.0.1`
- 端口：`2222`
- 用户：任意（例如 `tester`）
- 认证：密码
- 密码：`pw`

连接后终端会显示 `local-sshd$`，输入内容会原样回显。SFTP 根目录是 `%TEMP%\termgate-sftp`，可以在右侧 SFTP 面板浏览和上传下载；direct-tcpip 也会回显数据，可用于验证隧道。

## 数据位置

- 主机与隧道定义：`%APPDATA%\TermGate\data\termgate.db`（SQLite）
- 自动备份：每次保存后写入 `termgate.db.bak`；主数据库缺失时启动会自动恢复
- 界面设置：同一数据库的 `settings` 表（语言、界面字号、终端字号、自动重连、默认下载目录、OSC52、滚动缓冲等）
- 已加密凭据：同一数据库的 `secrets` 表（AES-256-GCM 密文），主密钥在系统钥匙串
- 已知主机指纹：`%APPDATA%\TermGate\data\known_hosts`

明文密码和私钥口令不会写入磁盘或日志。自动化测试可用 `TERMGATE_DATA_DIR` 指定独立数据目录，避免碰真实数据。

## 当前限制

- 跳板机（ProxyJump / ProxyCommand）连接链路尚未接入，相关 UI 已暂时移除。
- Agent 转发、会话恢复、集群执行尚未实现。
- 设置页中的连接超时、keepalive 等部分参数还没有全部应用到真实连接。

## 验证

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

测试覆盖：密码认证 + PTY 回显、错误密码、本地隧道转发、SFTP 路径校验、SQLite 持久化、标签/分组状态、持久化不包含密码。

SFTP 完整链路可以单独跑探针（需要先启动 `local_sshd`）：

```sh
cargo run -p termgate-core --example sftp_probe
```

探针会执行列目录、上传、下载、新建、重命名、删除。

## 目录结构

```text
TermGate/
├── crates/
│   ├── termgate-core/   # SSH、PTY、隧道、运行时、领域模型
│   └── termgate-gui/    # egui 界面、终端渲染、主机/隧道面板
├── doc/                 # 需求评估、设计与实施计划
└── src/main.rs          # eframe 入口
```
