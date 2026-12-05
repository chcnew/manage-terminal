# Manage Terminal

一个用 Rust 编写的 Windows 终端管理器。左侧打开最近使用的目录，右侧运行 PowerShell。切换目录后可以回到原来的会话。

## 启动

从 Windows Terminal 运行 `manage-terminal.exe`，或传入要打开的目录。

```powershell
.\target\release\manage-terminal.exe "D:\工作区\项目 A"
```

首次打开时，按 `a` 输入目录。可以粘贴绝对路径，也可以输入相对于管理器启动目录的路径。成功打开后，目录会出现在历史顶部。

把鼠标停在左侧被截断的路径上，可以查看换行后的完整路径。提示框装不下时，可用滚轮翻看。

## 快捷键

| 位置 | 按键 | 操作 |
| --- | --- | --- |
| 两侧 | `F6` | 在目录列表和 PowerShell 之间切换 |
| 两侧 | `Ctrl+F6` 或点击底部「隐藏目录 / 显示目录」 | 切换目录侧边栏，隐藏时 PowerShell 占用整行宽度 |
| 目录列表 | 鼠标双击，或选中后按 `Enter` | 打开目录或恢复已有会话 |
| 目录列表 | `a` | 输入新目录，`Ctrl+V` 粘贴，`Enter` 打开，`Esc` 取消 |
| 目录列表 | `Del` | 删除历史项。正在运行的会话显示「仅本次」，直到会话退出 |
| 两侧 | 点击右下角「退出」，或在目录列表按 `q` | 有运行中的会话时选择「关闭」或「取消」，默认选中「取消」 |
| PowerShell | `Shift+PgUp` / `Shift+PgDn` | 翻阅输出 |
| PowerShell | `exit` | 关闭当前会话并回到列表 |

点击 PowerShell 标题旁的 `[X]` 可以关闭、取消或最小化当前会话。默认选中「最小化」，会话会在后台继续运行，从左侧选中对应目录并按 `Enter` 即可恢复。也可在目录列表按 `x` 打开同一个弹窗。

通过右下角「退出」或在目录列表按 `q`，程序会检查包括最小化在内的会话。退出弹窗里的「关闭」会结束这些会话。Windows Terminal 窗口或标签页自带的关闭按钮由宿主管理，宿主关闭时会结束其中的程序和会话。[Windows ConPTY 的关闭行为](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)

在 Windows Terminal 中，按住 `Shift` 拖动鼠标可以选取终端文本。

在 Windows Terminal 中，`Ctrl` + `+` 放大字号，`Ctrl` + `-` 缩小，`Ctrl` + `0` 恢复默认字号。要用滚轮调整，先按 `Ctrl+F7` 进入字号调整模式，再按住 `Ctrl` 滚动。调好后再按 `Ctrl+F7` 返回管理界面，PowerShell 会话会在后台继续运行。[Windows Terminal 快捷键](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions#adjust-font-size) · [滚轮设置](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/interaction#adjust-terminal-font-size-by-scrolling-while-holding-the-ctrl-key)

程序优先使用 `PATH` 中的 `pwsh.exe`，否则使用 Windows 自带的 `powershell.exe`。启动时跳过 PowerShell 配置脚本。历史保存在 `%LOCALAPPDATA%\manage-terminal\history.json`，会话只在本次运行期间保留。

## 构建

需要支持 ConPTY 的 Windows（Windows 10 1809 或更新版本）、rustup 和 MSVC 构建工具。rustup 会按项目配置使用 Rust 1.96.0。

```powershell
cargo build --release --locked
cargo clippy --locked --all-targets
```

可执行文件位于 `target\release\manage-terminal.exe`。
# manage-terminal
