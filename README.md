# RustSSH

面向 Windows 10 / 11 x64 的单会话图形 SSH 客户端。v0.1.0 使用 Rust、eframe / egui、Tokio、russh 和 Alacritty 终端内核。界面和业务代码使用 Rust，底层 ring 加密库包含原生代码。无需 WebView、外置 ssh.exe 或云端账号。

## 开始使用

1. 运行 `RustSSH-v0.1.0.exe`。本地构建的程序未签名。显示中文需要系统已安装微软雅黑、黑体、宋体或等线中的一种，图形界面需要支持 OpenGL 的驱动。
2. 点击“新建连接”或按 Ctrl+N，输入主机名或 IP、端口、用户名和密码。服务器需要支持 SSH 密码认证和交互式 Shell。
3. 通过可信渠道向管理员确认服务器的密钥类型和 SHA256 指纹。完全匹配时才选“仅本次信任”。指纹不符或无法核实时请选择“拒绝”。
4. 连接后直接输入命令。用 `exit` 正常结束远程 Shell，或点击工具栏的“断开连接”。

客户端不会将连接配置、密码、指纹或终端日志写入磁盘。断开后，终端内容和地址仍会保留在当前窗口，方便查看和手动重连。重连需要重新输入密码并核对指纹。关闭程序后不保留连接历史。

## 快捷操作

| 操作 | 按键 |
| --- | --- |
| 复制选区 | 鼠标拖选后按 Ctrl+C 或 Ctrl+Shift+C |
| 中断 | 无选区时按 Ctrl+C |
| 粘贴 | Ctrl+V 或 Shift+Insert |
| 命令补全、历史命令 | Tab、方向键，由远程 Shell 处理 |
| 回看输出 | 普通屏幕中滚动鼠标滚轮 |
| 取消连接弹窗 | Esc |

粘贴前请核对内容。远程程序未启用括号粘贴模式时，多行内容可能立即执行。单次输入上限为 1 MiB。客户端不允许远程程序通过终端转义序列读写系统剪贴板。

## 从源码构建

使用 Windows x64 的 Rust stable MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK。首版在 Rust 1.100.1 上编译。首次构建需要下载依赖。

```powershell
cargo fmt --check
cargo clippy --locked --all-targets --release -- -D warnings
cargo test --release --locked
cargo build --release --locked
```

生成文件位于 `target/release/rustssh.exe`。本地交付物放在 `dist/`，两个目录均由 Git 忽略。可在 PowerShell 中用 `Get-FileHash .\dist\RustSSH-v0.1.0.exe` 核对 `dist/SHA256SUMS.txt`。

## 验证范围和已知限制

- 10 项自动化测试覆盖连接表单、键盘导航、指纹拒绝、握手取消、密码认证、Shell 拒绝、终端收发、尺寸变化、中文分包、ANSI、备用屏幕和复制粘贴等行为。测试服务仅监听本机临时端口，使用临时密钥，回显数据，不执行系统命令。
- 本机已验证 Windows 窗口启动、中文界面和正常退出。1080 × 700 空闲首页进程工作集约 143–145 MiB，高于 60 MB 的初始目标。EXE 约 10.1 MiB。未与 FinalShell 同机对比。
- 尚未在真实 Linux 主机上验证 Vim、top、不同输入法和长时间会话。可用 `stty size` 确认缩放后行列数与状态栏对应，用 `clear`、`vim` 和 `top` 检查清屏、光标与退出后恢复。
- 仅支持一个活动会话。密钥登录、连接管理、多标签、SFTP 和系统监控留待后续版本。

## 许可

项目采用 [Apache-2.0](LICENSE) 许可。各第三方依赖遵循其各自的许可。
