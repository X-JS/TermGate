# TermGate

[中文](README.md) · [English](README.en.md)

一个轻量、离线、数据自持的跨平台 SSH 工作台，终端、隧道、SFTP 都在一个窗口里完成。

基于 Rust + egui 的独立 SSH 工作台。当前已经打通真实 SSH 连接、交互式终端、本地端口转发隧道、SFTP 文件管理和远端资源监控。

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

**设置** — 右侧设置侧边栏：语言、主题、字号、滚动缓冲、连接参数、监控刷新间隔、自动重连与下载目录：

![设置](screenshot/setting.png)

## 运行

```sh
cargo run
```

主要目标平台是 Windows。界面优先加载微软雅黑（中文）和 Consolas（终端等宽字体）；macOS / Linux 会自动回退到系统字体。

## 打包

项目已配置 `cargo-packager` 和 GitHub Actions：正式版使用 `.github/workflows/release.yml`，开发 beta 版使用 `.github/workflows/dev.yml`。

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

GitHub Actions 发布流程：

- **正式版（`Release`，`.github/workflows/release.yml`）**：推送 `v*` 标签触发，或推送后在 GitHub Actions 页面手动触发 `workflow_dispatch`。工作流会构建 Windows（nsis）、macOS（dmg）、Linux（deb + AppImage）三平台安装包，汇总生成 `SHA256SUMS.txt` 并创建 GitHub Release。当前未配置 Windows/macOS 代码签名，Windows 安装/升级时可能触发 SmartScreen 提示，macOS 首次打开可能需要在系统设置中允许；请确认来源为 GitHub Release 后继续。
- **开发 beta 版（`Dev Beta`，`.github/workflows/dev.yml`）**：向 `dev` 分支 push 或手动触发 `workflow_dispatch`。构建时自动把 `Cargo.toml` 中的版本改为 `<当前版本>-beta.<运行序号>`（例如 `0.1.8-beta.42`），同样构建三平台安装包，上传为 Actions Artifacts（名称形如 `termgate-0.1.8-beta.42-windows`，保留 14 天），并自动创建一个标记为 Pre-release 的 GitHub Release（标签如 `v0.1.8-beta.42`，附 `SHA256SUMS.txt`）。该预发布不会覆盖正式版，也不会被正式版的更新检查获取；`Release` 工作流会忽略带 `-` 的 beta 标签；同一分支的新构建会取消尚未完成的旧构建。

手动触发命令：

```sh
# 正式版：
# 1. 在 dev 分支把 Cargo.toml 的 [workspace.package] version 改为 0.1.8（不要带 -beta），验证后合并到 main
# 2. 在 main 上打与 Cargo.toml 一致的版本标签并推送，触发 Release 工作流（示例版本号，请替换为实际版本）
git tag v0.1.8
git push origin v0.1.8

# 开发 beta 版：Cargo.toml 保持正式版本号 0.1.8，推送 dev 分支即可，CI 自动生成 0.1.8-beta.<运行序号>
git push origin dev
```

## 应用内更新

- **检查**：应用启动时后台静默检查更新（24 小时内最多自动检查一次，可在设置中关闭）；设置 → 通用 → 「检查更新」可忽略缓存随时手动检查。发现新版本时顶栏显示更新徽标并弹出 Toast，点击徽标打开更新对话框。
- **更新渠道隔离**：正式版只检查正式 Release，忽略所有预发布版本；beta 版只检查 `-beta.*` 预发布 Release，不会提示升级到正式版，也不接受其他预发布类型。两个渠道的版本、缓存与应用内更新互不交叉，正式版永远不会收到 beta 更新，beta 版也不会收到正式版更新。
- **Windows**：下载安装包并强制校验 `SHA256SUMS.txt` 中的 SHA-256；校验通过后由用户确认「安装并退出」，应用正常关闭再以分离进程启动 NSIS 安装器。若在 UAC 取消，应用已退出，下次启动版本保持不变。
- **macOS / Linux**：只做检查、下载与校验，随后打开安装包/所在目录（macOS dmg 拖入 Applications；Linux 用 deb 安装或手动替换 AppImage），由用户手动完成安装，不承诺一键自动替换。
- 校验文件缺失或校验不匹配时拒绝启动安装程序；当前安装包未签名，安装器可能触发系统安全提示。

## 已实现

- **SSH 连接**：密码、私钥（含口令）、SSH Agent（Windows OpenSSH 命名管道 / Unix `SSH_AUTH_SOCK`）；支持 ProxyJump 单跳/多跳（别名复用已配置主机，或直接填写 `user@host:port`）。
- **主机指纹**：首次连接自动记录到 `known_hosts`；指纹变更会硬失败并阻止连接。
- **交互式终端**：真实 PTY、输入输出、窗口 resize、ANSI/256 色/真彩色、滚动缓冲；基于 `vt100` 解析。鼠标悬停时可用滚轮浏览历史，聚焦后 `Shift+PageUp/PageDown` 翻页、`Shift+Home/End` 跳到顶部/底部，有新输入时自动回到底部。终端光标仅在 SSH 已连接且远端未隐藏光标时闪烁，非连接状态不显示光标。
- **主机管理**：新增/编辑/删除、搜索、分组、标签、连接状态；单击主机项在会话面板加载该主机的内容（SFTP / 隧道 / 日志 / 信息）且不发起连接，若该主机已有打开的终端标签则同时切换到该标签；双击主机项发起 SSH 连接，右键菜单保留「连接 / 关闭 / 编辑 / 删除」，hover 文案随连接状态提示操作方式。
- **界面语言**：设置侧边栏中可切换 English / 中文，默认 English；语言选择保存到 SQLite。
- **分组管理**：顶栏“分组”按钮或 `Ctrl+G` 打开右侧分组侧边栏，可新建、编辑分组名称和排序、删除分组；分组内存在主机成员时不允许删除，仅可删除空分组；支持关闭按钮或点击侧边栏外部关闭。
- **设置侧边栏**：顶栏“设置”按钮打开右侧设置侧边栏，按通用、终端、连接、文件与安全分组展示语言、主题、字号、滚动缓冲、连接超时、Keepalive、监控刷新间隔、自动重连、默认下载目录与 OSC 52；支持“完成”（应用并关闭）、“应用”（应用但不关闭）、“取消”与“恢复默认”。
- **本地端口转发**：`127.0.0.1:<local> → remote:port`，支持隧道命名、编辑、启动/停止、状态展示和真实数据转发；端口输入校验 1–65535，远端地址留空时默认 `127.0.0.1`；运行中的隧道需先停止才能编辑或删除。
- **自动重连**：设置中开启后，意外断线会按 2/5/10/30 秒退避重试；手动“关闭”、正常退出 shell 或关闭标签不会触发。
- **关闭标签**：对「连接中 / 已连接」标签点击「×」会先弹出二次确认，确认后关闭标签并向服务器发送显式 SSH DISCONNECT（优雅断开）；已断开/错误标签直接关闭。
- **SFTP**：远端目录浏览、上传文件/目录、下载、新建目录、删除、重命名；目录项的方向图标可单击在父目录下内联展开/收起直接子级（懒加载，按 `(host_id, path)` 缓存 60 秒），双击目录仍进入该目录，双击文件以只读文本预览打开（超出 256 KB 仅显示前 256 KB，二进制文件会提示无法预览；`.sh` 与 `.yaml`/`.yml` 提供语法高亮）；长文件名在列表中省略中间部分并保留扩展名；传输进度与取消，原生文件对话框。SFTP 不会自动连接，需要在会话面板点击“连接 SFTP”。
- **会话面板**：页签顺序为信息、日志、隧道、SFTP，默认显示信息；切换主机后 SFTP 回到未连接状态。日志会记录连接、断开、自动重连、隧道和 SFTP 等会话事件。
- **资源监控**：会话面板“信息”页显示当前主机的 CPU、内存、Swap 与存储占用，仅支持 Linux 远端；主机存在已连接的终端标签时自动开始采样并复用该连接，默认每 10 秒刷新，可在设置中调整 2–300 秒；离开信息页、切换主机或窗口隐藏/最小化时停止采样，采集失败时显示错误并可点击“重试”。
- **新建标签对话框**：终端「＋」始终弹出主机表单，并提供「存量主机」下拉框自动加载主机信息；选中存量主机后可「连接」（按表单当前值一次性连接，不落库）或「保存修改」（显式持久化）；新建主机仅「保存」。
- **应用内更新**：启动静默检查（默认开启，24 小时最多一次）+ 设置内手动「检查更新」；手动检查显示可取消的进度弹窗，发现新版本后展示升级说明并提供「立即升级 / 稍后」；Windows 下载并 SHA-256 校验后退出并启动 NSIS 安装器，macOS/Linux 下载校验后打开安装包/目录由用户手动安装。
- **托盘与单实例（Windows）**：同一用户会话只运行一个 TermGate 实例，重复启动会唤起已有主窗口并退出新进程；关闭主窗口隐藏到系统托盘并保持 SSH/SFTP/隧道连接与后台事件处理，左键单击或双击托盘图标恢复窗口，右键菜单可“显示主窗口”或“退出”；退出时优雅断开所有连接。托盘不可用的平台关闭窗口直接退出。
- **隧道持久化**：定义保存到 SQLite；隧道始终手动启动，不会在应用启动时自动建立。
- **凭据保存**：密码和私钥口令用 AES-256-GCM 加密后存入 SQLite；主密钥保存在系统钥匙串（Windows Credential Manager / macOS Keychain / Secret Service），重连无需再次输入。新建标签对话框中的一次性连接密码/口令仅本次会话使用，不会写库。
- **主机/隧道持久化**：SQLite（`%APPDATA%\TermGate\data\termgate.db`，Windows）；旧 `state.json` 首次启动时自动迁移。
- 新建主机表单、设置与分组侧边栏、三栏界面、深色/浅色主题切换、`Ctrl+N` 新建主机、`Ctrl+G` 分组管理。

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
- 界面设置：同一数据库的 `settings` 表（语言、主题、界面字号、终端字号、自动重连、默认下载目录、OSC52、滚动缓冲、监控刷新间隔、启动时检查更新、上次检查时间与最近发现的版本等）
- 已加密凭据：同一数据库的 `secrets` 表（AES-256-GCM 密文），主密钥在系统钥匙串
- 已知主机指纹：`%APPDATA%\TermGate\data\known_hosts`

明文密码和私钥口令不会写入磁盘或日志。自动化测试可用 `TERMGATE_DATA_DIR` 指定独立数据目录，避免碰真实数据。

## 当前限制

- ProxyCommand 尚未实现（ProxyJump 已支持）。
- 资源监控仅支持 Linux 远端，Windows 托盘与单实例机制仅支持 Windows。
- Agent 转发、会话恢复、集群执行尚未实现。
- 设置页中的连接超时、keepalive 等部分参数还没有全部应用到真实连接。
- macOS / Linux 的应用内更新只提供检查、下载、校验与打开安装包/目录，不自动替换正在运行的程序；安装包未签名，安装/升级可能触发系统安全提示。

## 验证

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

测试覆盖：密码认证 + PTY 回显、错误密码、优雅断开发送与关标签会话清理、ProxyJump 解析、本地隧道转发、SFTP 路径校验、SFTP 文本预览解码、目录缓存/TTL/失效与展开渲染、长文件名截断、资源监控解析与端到端采样、SQLite 持久化（含更新检查缓存）、标签/分组状态、主机表单预填与一次性连接语义、光标门控、滚动缓冲、关闭确认判定、更新版本比较/资产选择/校验文件解析、持久化不包含密码。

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
