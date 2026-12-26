# Manage Terminal

一个用 Rust 编写的 Windows 终端管理器。左侧打开最近使用的目录，右侧运行 PowerShell。切换目录后可以回到原来的会话。同一个目录可以打开多个终端，互不影响。

## 启动

运行 `mt.exe --version` 或 `mt.exe -V` 查看版本。桌面版请从 [GitHub Releases](https://github.com/chcnew/manage-terminal/releases/latest) 下载 Windows x64 ZIP，解压后运行 `mt-desktop.exe`。只在已有终端使用时也可以单独下载 `mt.exe`。

桌面快捷方式指向与 `mt.exe` 同目录的 `mt-desktop.exe`。它使用 Windows Terminal 的 Windows PowerShell 配置打开独立窗口，窗口大小遵循 Windows Terminal 的启动设置。手动运行 `mt.exe` 时沿用当前窗口的大小和配色。

按 `F9` 打开主题设置，使用 ↑↓ 实时预览，Enter 应用并保存，Esc 恢复打开菜单前的配色。● 标记已保存的选项。配色仅作用于 mt 界面及内嵌终端的默认色和 16 色，来源为 Windows Terminal 的内置方案和本机自定义方案。桌面启动器会读取 `%LOCALAPPDATA%\manage-terminal\settings.json` 中的选择，方案失效时跟随宿主配色。

在 Windows Terminal 中打开 PowerShell，从项目根目录运行已构建的 `mt.exe`：

```powershell
.\target\release\mt.exe                         # 打开目录列表
.\target\release\mt.exe .                       # 在当前目录启动 PowerShell
.\target\release\mt.exe "D:\工作区\项目 A"      # 打开指定目录
```

首次打开时，按 `a` 输入目录。可以粘贴绝对路径，也可以输入相对于管理器启动目录的路径。默认按最近打开的时间排列。首次手动移动目录后，程序会保存自定义顺序，新目录追加到末尾。

选中项目按 `s`，输入名称过滤当前层的子目录，`↑↓` 选择，`→` 进入下一层，`←` 返回，`Enter` 在选中的子目录新建终端，`Esc` 取消。侧栏只保留打开过的子目录，深层目录以 `packages\api` 这样的相对路径显示。关闭终端后记录仍保留，重启后展开项目即可查看。删除项目记录时，已保存的子目录会变成独立目录，不删除磁盘文件。

左侧路径过长时优先保留盘符、首级目录和路径末尾，例如 `C:\Users\…\Temp\file.png`。把鼠标停在左侧被截断的路径上，可以查看换行后的完整路径。提示框装不下时，可用滚轮翻看。

## 快捷键

| 位置 | 按键 | 操作 |
| --- | --- | --- |
| 两侧 | `F9` | 实时预览、应用和保存主题 |
| 两侧 | `F6` | 在目录列表和 PowerShell 之间切换 |
| 两侧 | 拖动目录栏与终端之间的分隔线 | 悬停时分隔线高亮，按住左键左右拖动调整宽度。收起再展开会保留本次运行中设置的宽度 |
| 两侧 | 点击顶部「‹ 收起 / › 展开目录」、底部「隐藏目录 / 显示目录」或按 `Ctrl+F6` | 切换目录侧边栏，隐藏时 PowerShell 占用整行宽度 |
| 目录列表 | 鼠标双击，或选中后按 `Enter` | 打开目录或恢复已有会话 |
| 目录列表 | 拖动 `↕️` 或按 `Shift+↑` / `Shift+↓` | 在同级目录间排序，子目录和终端随项目一起移动。拖到目标行松开保存，按 `Esc` 或在列表外松开取消 |
| 目录列表 | 鼠标右键单击 | 在 Windows 文件资源管理器中打开该行的目录。右键单击终端行可打开它所属的目录 |
| 目录列表 | `/` | 按项目名或路径片段筛选目录，`↑↓` 选结果，`Enter` 打开或恢复会话，`Esc` 取消 |
| 目录列表 | `a` | 输入新目录，`Ctrl+V` 粘贴，`Enter` 打开，`Esc` 取消 |
| 目录列表 | `s` | 选择子目录并在其中新建终端 |
| 目录列表 | `n` | 在选中目录再开一个终端，原有终端继续在后台运行 |
| 两侧 | `Ctrl+Shift+T` | 在当前（或选中）目录新建终端 |
| 目录列表 | `空格` 切换展开状态，`→` 展开，`←` 收起，或点击行首 `+` / `-` | 展开后每个终端是独立的二级行 |
| 目录列表 | 点击终端行，或选中后按 `Enter` | 切换到该终端 |
| 目录列表 | `r`（终端行） | 命名终端，留空恢复默认 |
| PowerShell | `F2` | 命名当前终端 |
| 目录列表 | `Del` | 删除历史项。正在运行的会话显示「仅本次」，直到会话退出 |
| 两侧 | 点击右下角「退出」，或在目录列表按 `q` | 有运行中的会话时选择「关闭」或「取消」，默认选中「取消」 |
| PowerShell | 鼠标单击命令行 | 把光标移到点击处（仅限光标所在行，点击空白处停在输入末尾） |
| 右侧终端 | 滚轮 | PowerShell 每次滚动 3 行；全屏 Pi 使用自身滚速 |
| 右侧终端 | `Ctrl` + 滚轮 | 慢速滚动：PowerShell 每次 1 行，Pi 默认约 1 行 |
| 右侧终端 | `Alt` + 滚轮 | PowerShell 每次向上或向下滚动 5 行，全屏 Pi 使用自身滚速 |
| 右侧终端 | `Shift+PgUp` / `Shift+PgDn` | 按页回看输出 |
| 全屏 Pi | 拖动右侧滑块，或点击滚动条轨道 | 快速定位消息 |
| 全屏 Pi | `Ctrl+Home` / `Ctrl+End` | 跳到开头 / 回到最新消息 |
| PowerShell | 拖选文字后按 `Ctrl+C` | 复制到系统剪贴板 |
| PowerShell | `Ctrl+F8`，或点击标题旁的 `[X]` | 打开会话菜单，可关闭、取消或最小化 |
| PowerShell | `exit` | 关闭当前终端。目录里还有其他终端时自动切到相邻终端，全部退出后回到列表 |

## 会话管理

同一目录可以开多个终端：`n` 或 `Ctrl+Shift+T` 新建。点击目录行的 `+` 展开、点击 `-` 收起，`>` 标记当前选中的行。同目录第二个终端创建时自动展开。展开后每个终端是一行，点击或选中按 `Enter` 直接切换，当前终端带 `*` 标记。收起时目录行显示「运行中×N」。

终端可以命名：在终端行按 `r`，或在 PowerShell 里按 `F2`，输入名字后 `Enter` 确认，留空恢复默认「终端 N」。名字显示在左侧终端行和 PowerShell 标题上；多个终端时标题附带「2/3」这样的编号。终端行按 `Del` 或 `x` 打开关闭/最小化弹窗。

右侧终端收到每次 `Esc`，包括快速连按。点击右侧标题旁的 `[X]` 默认选中「关闭」，按 `Enter` 确认。按 `Ctrl+F8` 或在目录列表按 `x` 打开菜单时默认选中「最小化」。最小化的会话继续在后台运行，从左侧选中对应目录并按 `Enter` 即可恢复。

通过右下角「退出」或在目录列表按 `q`，程序会检查包括最小化在内的会话。退出弹窗里的「关闭」会结束这些会话。Windows Terminal 窗口或标签页自带的关闭按钮由宿主管理，宿主关闭时会结束其中的程序和会话。[Windows ConPTY 的关闭行为](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)

## 滚动与复制

**PowerShell**：将鼠标移到右侧终端，用滚轮回看输出。底部会显示回看的行数，输入时自动回到最新输出。拖选文字后按 `Ctrl+C` 复制；没有选区时，`Ctrl+C` 传给 PowerShell。

**全屏 Pi**：在右侧运行 `pi`，滚动后将鼠标移到终端内容最右一列的滑块上（不是外框）。滑块变粗后，按住左键上下拖动。按 `Ctrl+End` 回到最新消息。

- 按住 `Ctrl` 慢速滚动时，mt 会合并快速连续的同向滚轮事件，避免触发 Pi 的自动加速。如果在 Pi 中设置了固定滚动行数，仍以该设置为准。
- 支持鼠标的程序自行处理点击、拖选和滚轮。在 Windows Terminal 中，可按住 `Shift` 拖动来使用宿主的文本选择功能。其他未启用鼠标的全屏程序会收到 `PgUp` / `PgDn`。

### 调整字号

在 Windows Terminal 中，`Ctrl` + `+` 放大字号，`Ctrl` + `-` 缩小，`Ctrl` + `0` 恢复默认字号。要用滚轮调整，先按 `Ctrl+F7` 进入字号调整模式，再按住 `Ctrl` 滚动。调好后再按 `Ctrl+F7` 返回管理界面，PowerShell 会话会在后台继续运行。[Windows Terminal 快捷键](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions#adjust-font-size) · [滚轮设置](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/interaction#adjust-terminal-font-size-by-scrolling-while-holding-the-ctrl-key)

## 诊断日志

运行日志默认写入 `mt.exe` 同级的 `logs\mt-YYYY-MM-DD.log`。鼠标日志默认关闭。要排查滚动或拖动问题，请在启动 mt **之前**，在同一个 PowerShell 窗口执行：

```powershell
$env:MT_MOUSE_LOG = '1'
.\target\release\mt.exe .
# 在右侧运行 pi，复现问题并退出 mt，然后关闭后续启动的鼠标日志
Remove-Item Env:MT_MOUSE_LOG
```

先在运行日志中确认本次启动显示 `mouse_log=true`，再查看 `target\release\logs\mouse-YYYY-MM-DD.log`：

| 字段 | 含义 |
| --- | --- |
| `outer` / `local` | 窗口坐标 / 右侧终端内的坐标，均从 0 开始 |
| `pi=true` | mt 已识别全屏 Pi |
| `queued=true` | 事件已进入发送队列，不代表内部程序已收到 |
| `skipped` | 未透传的原因。例如 `selection` 表示正在选取文本，`slow_wheel` 表示慢速滚动合并了连续事件 |

两类日志按天生成，启动和跨日写入时清理超过 7 天的日志。不记录按键、终端正文或剪贴板内容。

## Shell 与历史记录

程序优先使用 `PATH` 中的 `pwsh.exe`，否则使用 Windows 自带的 `powershell.exe`。启动时跳过 PowerShell 配置脚本。历史保存在 `%LOCALAPPDATA%\manage-terminal\history.json`，会话只在本次运行期间保留。

## 构建

需要支持 ConPTY 的 Windows（Windows 10 1809 或更新版本）、rustup 和 MSVC 构建工具。rustup 会按项目配置使用 Rust 1.96.0。

```powershell
cargo build --release --locked
cargo clippy --locked --all-targets
```

可执行文件位于 `target\release\mt.exe`。

桌面版可安装在 `%LOCALAPPDATA%\Programs\manage-terminal`。更新时将 `mt.exe` 和 `mt-desktop.exe` 一起复制到该目录，桌面快捷方式指向其中的 `mt-desktop.exe`。

## 许可协议 / License

本项目采用基于 MIT 的[自定义许可协议](LICENSE)，含 **No Claude** 附加限制，并非标准 MIT 协议。Anthropic 及其关联公司不得使用本软件进行模型训练、微调、评测或产品与服务开发。其他用户仍可配合 Claude 或 Claude Code 使用本项目。分发副本或软件的实质性部分时须保留版权声明和完整协议。

This project uses a [custom MIT-based license](LICENSE), not the standard MIT License. The **No Claude** clause prohibits Anthropic and its affiliates from using the software for model training, fine-tuning, evaluation, or product or service development. Other users may still use Claude or Claude Code with this project. Copies or substantial portions must include the copyright notice and the full license.

## 发布

修改 `Cargo.toml` 中的版本，运行 `cargo check` 更新 `Cargo.lock`，将改动提交并推送至 `master`。在 [Actions → Release Windows](https://github.com/chcnew/manage-terminal/actions/workflows/release.yml) 点击 **Run workflow**，选择 `master` 运行。也可推送与版本匹配的 `vX.Y.Z` 标签触发。流程测试并构建 Windows x64 版本，发布单文件、桌面 ZIP 和 SHA-256 校验文件。
