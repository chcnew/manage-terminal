# Manage Terminal

一个用 Rust 编写的 Windows 终端管理器。左侧打开最近使用的目录，右侧运行 PowerShell。切换目录后可以回到原来的会话。同一个目录可以打开多个终端，互不影响。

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
| 目录列表 | 鼠标右键单击 | 在 Windows 文件资源管理器中打开该行的目录。右键单击终端行可打开它所属的目录 |
| 目录列表 | `/` | 按项目名或路径片段筛选目录，`↑↓` 选结果，`Enter` 打开或恢复会话，`Esc` 取消 |
| 目录列表 | `a` | 输入新目录，`Ctrl+V` 粘贴，`Enter` 打开，`Esc` 取消 |
| 目录列表 | `n` | 在选中目录再开一个终端，原有终端继续在后台运行 |
| 两侧 | `Ctrl+Shift+T` | 在当前（或选中）目录新建终端 |
| 目录列表 | `空格` 切换展开状态，`→` 展开，`←` 收起，或点击行首 `+` / `-` | 展开后每个终端是独立的二级行 |
| 目录列表 | 点击终端行，或选中后按 `Enter` | 切换到该终端 |
| 目录列表 | `r`（终端行） | 命名终端，留空恢复默认 |
| PowerShell | `F2` | 命名当前终端 |
| 目录列表 | `Del` | 删除历史项。正在运行的会话显示「仅本次」，直到会话退出 |
| 两侧 | 点击右下角「退出」，或在目录列表按 `q` | 有运行中的会话时选择「关闭」或「取消」，默认选中「取消」 |
| PowerShell | 鼠标单击命令行 | 把光标移到点击处（仅限光标所在行，点击空白处停在输入末尾） |
| 右侧终端 | 滚轮，或 `Shift+PgUp` / `Shift+PgDn` | 翻阅 PowerShell 输出或全屏程序的历史 |
| PowerShell | 拖选文字后按 `Ctrl+C` | 复制到系统剪贴板 |
| PowerShell | `Ctrl+F8`，或点击标题旁的 `[X]` | 打开会话菜单，可关闭、取消或最小化 |
| PowerShell | `exit` | 关闭当前终端。目录里还有其他终端时自动切到相邻终端，全部退出后回到列表 |

同一目录可以开多个终端：`n` 或 `Ctrl+Shift+T` 新建。点击目录行的 `+` 展开、点击 `-` 收起，`>` 标记当前选中的行。同目录第二个终端创建时自动展开。展开后每个终端是一行，点击或选中按 `Enter` 直接切换，当前终端带 `*` 标记。收起时目录行显示「运行中×N」。

终端可以命名：在终端行按 `r`，或在 PowerShell 里按 `F2`，输入名字后 `Enter` 确认，留空恢复默认「终端 N」。名字显示在左侧终端行和 PowerShell 标题上；多个终端时标题附带「2/3」这样的编号。终端行按 `Del` 或 `x` 打开关闭/最小化弹窗。

右侧终端收到每次 `Esc`，包括快速连按。按 `Ctrl+F8` 或点击 `[X]` 打开会话菜单，默认选中「最小化」。最小化的会话继续在后台运行，从左侧选中对应目录并按 `Enter` 即可恢复。也可在目录列表按 `x` 打开同一个弹窗。

通过右下角「退出」或在目录列表按 `q`，程序会检查包括最小化在内的会话。退出弹窗里的「关闭」会结束这些会话。Windows Terminal 窗口或标签页自带的关闭按钮由宿主管理，宿主关闭时会结束其中的程序和会话。[Windows ConPTY 的关闭行为](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)

在右侧终端直接拖选文字，按 `Ctrl+C` 复制。没有选区时，`Ctrl+C` 传给右侧终端。按住 `Shift` 拖动可使用 Windows Terminal 的原生选区。在光标所在的命令行上单击（不拖动），光标会移到点击的字符处，方便修改长命令；点击行尾空白则停在输入末尾。

右侧程序启用鼠标时，点击和滚轮由程序处理。全屏程序未启用鼠标时，滚轮会发送 `PgUp` / `PgDn`。在 PowerShell 中，滚轮查看终端历史，输入时回到最新输出。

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
