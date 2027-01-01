# RustSSH

RustSSH 是面向 Windows 10 / 11 x64 的 SSH 和 SFTP 桌面客户端。在同一个工作区打开多个终端、浏览和编辑远程文件，并查看 Linux 主机的资源使用情况。应用基于 Rust、egui 和 Alacritty 终端内核，可直接运行，无需安装外部 SSH 客户端或登录云端账号。

## 下载与运行

- **正式发布**可以在 [GitHub Releases](https://github.com/myIsLaoMoi/RustSSH/releases) 下载 Windows x64 ZIP 和 `SHA256SUMS.txt`。
- **v0.12.1 分支构建**可以在 [GitHub Actions](https://github.com/myIsLaoMoi/RustSSH/actions?query=branch%3Afix%2Feditor-window-and-image-preview) 打开成功的 Windows release 运行记录，从 **Artifacts** 下载 `windows-release`，其中包含 Windows x64 ZIP 和校验文件。

解压 Windows x64 ZIP 到当前用户可写的目录，运行 `RustSSH.exe`。首次启动会在程序旁创建 `data/`。界面需要支持 OpenGL 的显卡驱动，中文显示使用系统字体。

如需校验下载，以 v0.12.1 为例，运行以下命令并将结果与同批次 `SHA256SUMS.txt` 中的哈希比对。

```powershell
Get-FileHash -LiteralPath .\RustSSH-v0.12.1-windows-x86_64.zip -Algorithm SHA256
```

## 首次连接

1. 点击「新建连接」或按 `Ctrl+N`，填写主机地址、端口和用户名。可以选择已有文件夹，也可以输入路径创建多级分组。
2. 选择密码、私钥或 SSH Agent。Windows 上支持 OpenSSH Agent 和 Pageant。使用加密私钥时，按提示输入口令。
3. 点击「保存并连接」建立会话。要直接连接而不创建条目，可取消保存密码并选择「仅本次连接」。
4. 首次登录时，通过可信渠道向管理员核对服务器密钥类型及 SHA256 指纹，确认一致后点击「信任并保存」。

起始页优先显示最近成功登录的连接，没有历史时显示已保存连接。双击条目即可连接。按 `Ctrl+T` 打开连接管理器，可以搜索、收藏和分组，也可导入或导出 RustSSH JSON。导出包含连接资料和私钥路径，排除密码、主机指纹和最近连接记录。导入会跳过已有的同登录目标条目。

## 终端与工作区

- **标签与分屏**。拖动标签可以排序。右键标签可以复制会话、断开或重连。通过「分屏」菜单左右或上下排列独立会话，也可以把已有标签加入分屏。远程文件、监控和键盘输入跟随当前焦点。
- **终端设置**。支持历史搜索、复制粘贴和多行粘贴预览。可调整字体、字号和历史行数，并在「午夜蓝」「深松绿」「纸白」「暖沙」四套主题中选择。
- **常用命令**。底部命令库支持分组、收藏和搜索。双击命令会填入当前终端，按回车执行。
- **批量命令**。在顶部选择多个已保存连接后提交一条 POSIX Shell 命令。每个目标在独立标签中登录和执行，输出末尾会显示退出码，请在提交前核对目标和命令。
- **断线重连**。连接超时默认 12 秒，保活间隔默认 30 秒，自动重连可在单个连接的设置中启用。已登录会话因网络中断而断开后，依次等待 2、5、10 秒重试。重连会在原标签开启新的 Shell，并保留主屏幕滚动历史。

| 操作 | 快捷键 |
| --- | --- |
| 新建连接 / 打开连接管理器 | `Ctrl+N` / `Ctrl+T` |
| 切换前后标签 | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| 切换到指定标签 | `Alt+1` 至 `Alt+9` |
| 复制会话 / 关闭标签 | `Ctrl+Shift+D` / `Ctrl+Shift+W` |
| 搜索终端历史 | `Ctrl+Shift+F` |
| 复制选区 / 粘贴 | `Ctrl+Shift+C` / `Ctrl+V` |
| 左右分屏 / 上下分屏 | `Ctrl+Shift+E` / `Ctrl+Shift+O` |
| 切换分屏 / 最大化或还原 / 移出分屏 | `Ctrl+Shift+J` / `Ctrl+Shift+M` / `Ctrl+Shift+U` |

## SFTP 远程文件

「远程文件」支持用目录树和路径栏导航，以及新建、重命名、删除和修改权限。文件详情操作位于「···」和右键菜单。远端需要启用 SFTP 子系统。

- **上传与下载**。可以从资源管理器拖入文件上传，也可以多选文件下载。全局最多两个并发传输。「传输任务」显示进度、速率和状态，可取消、重试或设置单任务限速。目前支持普通文件传输。
- **断点续传**。重选相同源和目标即可尝试恢复传输。程序会先校验 `.rustssh-*.part` 中已传输的内容，校验通过后继续。同名目标需确认覆盖。
- **远程编辑**。从文件菜单选择「编辑」，可在独立窗口打开不超过 8 MiB 的 UTF-8 文本。保存后等待任务显示「已回传」。检测到远端内容变化时会停止自动回传，可从任务复制本地副本路径，核对后手动合并。
- **图片预览**。支持 PNG、JPEG、GIF、WebP 和 BMP，在内存中解码并在独立窗口显示。单个文件上限 32 MiB，图片上限 4000 万像素。
- **目录联动**。可选跟随终端的 OSC 7 路径公告，也可从「目录联动」菜单手动同步路径。手动同步适用于处在空白提示符的 POSIX Shell。

## Linux 系统监控

左侧面板显示系统版本、运行时间、负载、CPU、内存、网卡速率、磁盘读写和分区占用。切换到「进程」页可按 CPU、常驻内存或 PID 排序。

默认每 2 秒采集一次，可设为 1–60 秒。只有已登录的前台标签展开监控时才采集。程序复用 SSH 连接，通过独立通道读取 `/proc`、`/sys/block` 及系统命令输出。服务端需要允许执行命令，进程页还需要兼容 procps 的 `ps`。

监控和文件面板默认展开。可在起始页先收起任一面板，登录后再按需打开。拖动分界线可以调整面板大小。

## 本地数据与迁移

升级前退出程序，把新版解压到原目录，保留同级 `data/`。迁移到另一台电脑时，将整个 `data/` 目录与需要的私钥文件一并迁移，再更新私钥路径。

| 文件 | 内容 |
| --- | --- |
| `data/rustssh.redb` | 连接、分组、收藏、最近连接、常用命令和可选的密码密文 |
| `data/config.toml` | 终端设置和起始页选项 |
| `data/known_hosts` | 已确认的 SSH 主机指纹 |

默认不保存密码。选择保存后，Windows DPAPI 将密码与当前 Windows 用户和登录目标关联。更换电脑或用户后通常需要重新输入。连接地址、用户名和备注以明文保存在本地，私钥口令仅在本次连接中使用。

如果已保存的服务器指纹变化，RustSSH 会在认证前阻止连接。管理员确认换钥后，先退出 RustSSH、备份 `known_hosts`，再移除对应主机和端口的旧记录。下次连接时核对新指纹。

## 从源码构建

在 Windows x64 上安装 Rust stable MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK，然后在仓库根目录执行以下命令。

```powershell
cargo build --release --locked
```

可执行文件位于 `target/release/rustssh.exe`。运行测试和代码检查可使用以下命令。

```powershell
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --locked
cargo test --release --locked
```

`Windows release` 工作流会构建并打包 Windows x64 ZIP，上传构建产物和 SHA256 校验文件。推送 `v*` 版本标签时，工作流还会将文件发布到对应的 GitHub Release。

### 桌面基准

v0.12.1 的本机记录使用 1080 × 700 窗口，统计三轮采样的中位数。单会话连接本机回环服务，SFTP 和监控使用测试数据。

| 空闲场景 | 工作集 (MiB) | 私有内存 (MiB) | 线程数 |
| --- | ---: | ---: | ---: |
| 空库启动 | 128.07 | 84.45 | 12 |
| 单会话，展开监控和远程文件 | 133.70 | 86.87 | 13 |

本机可运行交互式桌面基准，需先构建发布版。

```powershell
cargo test --release --locked desktop_benchmark -- --ignored --nocapture
```

## 许可

RustSSH 采用 [Apache-2.0](LICENSE) 许可。第三方依赖遵循各自的许可。
