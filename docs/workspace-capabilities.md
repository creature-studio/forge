# Forge P0 / P1 工作区能力

这 17 项能力已接入 TUI。启动 `target/debug/forge`，按 `Ctrl+K` 打开可搜索的命令面板；输入名称后按 Enter 执行。`F5` 帮助中也包含各项操作，`F4` 可查看当前有效键位。本文列出默认键位，用户重绑后以 `F4` 为准。界面沿用英文标签。

主界面 `F9` 或命令面板 `Settings` 可打开独立的设置界面，保存 Tree Sticky Scroll / Compact Folders / Show hidden files 配置并打开 F4 键位管理；用户配置写入 `config.toml`（FORGE_HOME 或 ~/.forge）。

Git 变更文件可以按 `o`、双击，或在 Git/Diff 右键菜单选择 **Open file in Files**，跳转到 Files 文件树并加载工作区版本；单击仍显示 Diff，缺失文件不会创建。Git CHANGES 目录或 Files 目录的 **Discard changes…** 只覆盖范围内的已跟踪未暂存改动，并列出文件等待确认；未跟踪、冲突以及已暂存内容保留。

顶部 **Files / Agent** 是同一项目内的桌面切换（`Alt+Shift+Left/Right`，支持时也可用 `Alt+Shift+1/2`）。Files 保留原来的文件、Git、Tab 与布局；Agent 使用专注会话的全宽终端视图，列出当前项目拥有的实时 PTY 会话。切换不会创建进程、改变项目根目录或中断后台任务；+ / F8 可显式新建会话，▾ 可选择配置的 Shell profile（包括用户配置的 Agent 启动命令）。Agent 中 Ctrl+右键打开有效项目文件位置时返回 Files。编辑器、模态对话框和进行中的写入暂时阻止桌面切换。关闭 Terminal Tab 仍会结束对应会话。桌面选择和每项目最近 Agent 会话目前仅在本次运行中保存，重启默认进入 Files；既有布局与终端恢复规则不变。Agent 桌面在宽度至少 80 列时显示会话侧栏，按明确启动的 CLI 可执行文件区分 AGENTS / SHELLS，不根据 OSC 标题或输出猜测。+ New agent / profile 打开现有启动配置选择器，自动发现 PATH 中的 Codex、Claude Code、OpenCode（Windows 脚本包装器可通过配置启动）；+ New shell 启动默认 Shell。普通 Shell 内手工执行 Agent 不会被自动重新分类。Review changes 显示项目 Git 变更数量并跳转 Files 的 Git 审查，不将修改归因于特定 Agent。已识别的 Agent 配置即使在 Auto 恢复模式也需要明确选择恢复；恢复是新进程，不是恢复模型上下文。暂无独立 Agent 协议状态、任务完成检测、上下文传递或用户自定义桌面。

左侧 Activity Bar 的 Files / Git 图标可点击切换，也支持 `F1` / `F2`。Files 负责浏览、搜索和文件操作，Stage / Unstage 的菜单、快捷键及命令入口仅出现在 Git 页。两页切换时保留各自的选中位置，并清空多选标记。

主工作区标题栏的 **[Pin]**（窄屏下可能显示为 **+**）可固定源码文件和工作区 Git Diff。普通文件选择仍是临时预览。Tab 栏中 **U** 表示未暂存 Diff、**S** 表示已暂存 Diff；同一路径的源码、U、S 分别拥有独立 Tab。鼠标点击切换，× 或中键关闭，‹ / › 循环切换。重新激活会按原始路径、仓库和 Git side 重新读取，并恢复浏览位置；当前 Diff Tab 会同步 Git 侧栏到准确的变更行，源码 Tab 会切回 Files。已消失的变更不会被重定向到另一侧或另一文件。历史 commit Diff 暂不支持固定；Tab 暂不跨工作区切换或应用重启保存。

新工作区默认采用 **Tabs** 统一布局：文件、Diff 与终端默认显示在同一主工作区 Tab 组。窗口顶部可选择 Bottom / Right / Tabs / Custom 布局预设。已有显式保存的布局保持不变，未保存位置的旧工作区使用 Tabs。Tabs 模式下，主工作区 Tab 组容纳源码、已暂存/未暂存 Diff 与现有 PTY 会话；终端 Tab 使用 >_ 前缀及实际会话标题，右侧 + 新建终端。点击源码或 Diff Tab 时仅隐藏终端显示，后台 PTY 继续运行。点击对应终端 Tab、F8 或终端快捷键可重新显示。‹ / › 循环切换当前组，× 或中键关闭对应 Tab。Bottom / Right 将终端组恢复到独立停靠区域，保留原会话和尺寸偏好。布局位置随现有工作空间设置保存；重启时仍遵循现有终端恢复策略，不保证恢复原进程。双击文件树中的文件可固定 Tab；拖动已固定的文件/Diff 或终端 Tab 到同组另一个 Tab 可以重排（顺序暂不跨重启保存）。从统一 Tab 组拖动任意一个终端 Tab 到主区域边缘，可创建独立的 Custom 分屏，仅移动该会话。主组可继续显示文件、Diff 或另一个终端；两侧 PTY 同时运行，点击各自正文或 Tab 切换输入焦点，后台可见 PTY 的输出也会刷新。将独立终端拖回主组 Tab 栏或关闭它可合并分屏，其他会话不重启。

**Custom** 为可编辑的双组布局，文件/Diff 组与终端组位于侧栏右侧的主工作区内。顶部 **Cols / Rows** 切换左右或上下分屏，**Swap** 交换两个组的位置，拖动中间分割线调整比例，**Reset** 仅重置自定义布局。横向与纵向比例独立保存，切换到 Bottom / Right / Tabs 再回到 Custom 时恢复之前的方向、顺序及比例。窗口空间不足时自动使用上下分屏，极窄窗口回退为底部停靠，不改变保存的方向。各项目通过现有 workspace snapshot 独立保存自定义配置，终端继续复用当前 PTY；重启时沿用原有终端恢复策略。当前 Custom 仍限制为两组：预设 Custom 将所有终端放在独立组，拖拽生成的 Custom 则将单个终端独立显示，其余 Tab 保留在主组。后者的会话归属只在本次运行中有效，重启恢复的是已有布局配置和会话描述，不恢复独立归属。暂不支持第三组、任意文件分屏、递归布局树及独立分组最大化；可先合并后使用 F11。

Compact Folders 默认开启，Files、Git CHANGES / STAGED 和 HISTORY 将已展开、只有一个子目录的连续目录链压缩为一行（遇到分叉或直接文件即停止）；真实目录及 Git 操作范围不改变。Settings / 命令面板可独立开关，保存为 `compact_folders = true`；窄侧栏保留路径首尾组件。

树形导航默认启用 Tree Sticky Scroll：Files、CHANGES/STAGED 和 HISTORY 在滚动时临时吸附上级目录。按 `Ctrl+K` 搜索 `sticky` 切换 On/Off；设置保存在 `config.toml`（位于 FORGE_HOME 或 ~/.forge 下）的 `tree_sticky_scroll` 字段。吸附仅影响显示和命中区域，不修改目录展开、Git 操作或右侧预览。

Files 右键文件或文件夹提供 New file / New folder / Rename / Copy / Move / Delete；文件夹内新建子项、文件同级新建、空白区域在工作区根目录新建。删除先确认，目录删除包含所有子项。右键操作使用点击项，批量操作使用命令面板。

`Ctrl+E` 或右键 Edit text 打开内置多行文本编辑器：支持中文、粘贴、鼠标和键盘定位，`Ctrl+S` 保存，`Ctrl+Z` / `Ctrl+Y` 撤销/重做。退出有未保存内容时，`Ctrl+S` 保存并关闭、`D` 不保存退出、Enter/Esc 继续编辑。支持不超过 2 MiB 的 UTF-8 文本，保留换行格式、末尾换行和权限；外部修改冲突会保留草稿。

内置编辑器操作增强（参考 Fresh 的基础交互）：Enter 继承缩进，Home 在首个非空白字符与行首间切换，Tab / Shift+Tab 缩进或取消缩进选中行，Alt+上/下移动行，Ctrl+W 选词，Ctrl+左/右按词移动，Ctrl+Backspace/Delete 按词删除，连续输入按一次撤销，双击选词、三击选行。编辑器内 Ctrl+F 查找、Ctrl+R 查找替换；查找栏 Enter 下一个、Shift+Enter 上一个，替换栏 Tab 切换输入、Enter 替换当前项、Alt+A 替换全部，Esc 返回编辑。查找目前只支持区分大小写的纯文本，不支持正则，匹配索引最多保留一万项。`Alt+E` 打开外部编辑器。

## P0

| 能力 | 使用方式 |
| --- | --- |
| 1. 快速找文件 | `Ctrl-P`，输入文件名的若干字符，使用模糊子序列匹配；Enter 展开祖先目录并定位文件。 |
| 2. 全局内容搜索 | 点击 Activity Bar 搜索图标，或 `Ctrl+K` → Search file contents / regex；支持的终端也可用 `Ctrl+Shift+F`。输入内容后用 `Alt+R` 切换正则，方向键选结果，Enter 跳转至文件对应行。`Ctrl+R` 刷新；预览焦点下的 `Ctrl+F` 是当前文件内查找。 |
| 3. 文件及目录操作 | Files 右键菜单或 `Ctrl+K` → New file / New directory / Rename / Copy / Move / Delete。创建和重命名输入工作区相对路径；复制和移动输入目标目录。已有目标不会被覆盖。删除先展示目标清单，再 Enter 确认。 |
| 4. 多选与批量操作 | `v` 标记文件或目录，`Alt+V` 标记所有可见文件，`Esc` 清空。标记按绝对路径保存。Git 页左侧列表 `Alt+A` / `Alt+U` 批量 Stage / Unstage；`Ctrl+K` 中的 Copy / Move / Delete 使用同一组选中路径，自动合并父子目录的重复选择。 |
| 5. 文件 / Hunk / 行级 Git 操作 | Git 页左侧列表 `Alt+A` / `Alt+U` 作用于文件、整个目录或多选项；右侧 Diff 中作用于当前 Hunk；`Alt+I` 展示当前 Diff 的改动行，方向键选行后在该弹窗内用 `s/u` 只操作这一行。索引和 Diff 改变后需重新打开行列表。 |
| 6. 文件历史及任意版本对比 | 选中文件按 `Alt+H`，历史跟随重命名。每页 200 个提交，`[` 更新、`]` 更旧；Space 固定第一个版本，移动到另一个版本后 `D` 对比。跨页保留固定版本。Enter 查看提交及涉及文件的 Diff。 |
| 预览区文本选择 | 右侧文件/Markdown Preview/Code/Diff 支持拖拽选中文字，再按 Ctrl+C 复制到系统/终端剪贴板；Esc 清除。Markdown Preview 复制视觉内容（包括表格），Code 模式保留源代码和缩进并跳过行号。 |
| 7. 外部编辑器 | `Alt+E` 使用 `$EDITOR`，未配置时依次尝试 `$VISUAL`、`vi`。支持带参数和引号的配置，如 `code --wait`。先退出全屏和 raw mode，再启动编辑器；编辑器结束后重新进入 TUI，刷新内容并恢复文件、展开状态、焦点及预览位置。`Ctrl+E` 使用内置文本编辑器。 |
| 8. 文件过滤 | `Alt+F` 按 Git 状态（修改、未跟踪）、扩展名过滤，切换隐藏文件，配置排除目录名；过滤也应用于搜索。默认隐藏点文件，排除 `target`、`node_modules`；`.git` 始终隐藏。 |

## P1

| 能力 | 使用方式 |
| --- | --- |
| 9. Discard Changes | 左侧 `x` 丢弃选中的已跟踪文件的工作区改动；右侧 Diff `x` 丢弃当前未暂存 Hunk。先确认目标/补丁。保留索引；未跟踪文件使用 Delete。 |
| 10. Commit 历史 | `Alt+L` 展示仓库提交；Enter 查看作者、时间、说明和文件清单，再 Enter 查看该文件 Diff。Space / `D` 对比两个提交；`[/]` 翻页。 |
| 11. 分支管理 | `Alt+B` → Enter 切换，`A` 创建，`r` 重命名，`X` 删除，`D` 与 HEAD 对比。删除使用 `branch -d`，Git 会拒绝未合并和正在使用的分支。 |
| 12. Stash | `Alt+Z` → `A` 保存（含未跟踪文件），Enter 查看 Diff，`a` 应用并保留 Stash，`X` 删除。应用/删除前确认。用对象 ID 固定目标，避免列表变化后误删其他 Stash。 |
| 13. 冲突解决 | `Ctrl+K` → Conflicts。Enter 预览，弹窗内 `e` 打开外部编辑器手动合并，`o/t` 选择 ours/theirs 后暂存，`s` 将手动合并标为已解决。覆盖和标记前确认，最终结果由用户审阅。 |
| 14. Amend / Cherry-pick / Revert | `Ctrl+K` → Amend 输入新提交说明，确认后将全部暂存改动纳入并改写 HEAD；历史列表 `C/R` 选择提交后确认。命令面板提供 Cherry-pick / Revert 的 Continue / Abort 及 Abort merge。 |
| 15. 远程同步 | 状态栏显示本地分支与上游 ahead/behind；`Alt+S` 展示状态、FETCH_HEAD 更新时间及本次会话 Fetch / Pull / Push 结果，弹窗内 `F` Fetch、`p/P` Pull / Push。Pull 使用 `--ff-only`，分叉或远程错误保留详细输出。 |
| 16. Worktree 管理 | `Alt+W` 列表中 Enter 切换当前工作区，`A` 输入路径创建 Worktree（Git 默认按目录名创建分支），`X` 确认删除。当前 Worktree 需先切走；Git 拒绝删除脏或锁定的 Worktree。 |
| 17. 侧栏提交历史 | Git 侧栏底部的 HISTORY 手风琴：`Alt+G` 切到 Git 并展开、选中最新提交；Enter 在 HISTORY 上折叠/展开整段，在提交上列出改动文件（按目录分组），在文件上把该提交的 Diff 载入右侧预览（只读）；`←` 折叠或跳到父行。lane 图覆盖全部 ref（HEAD、本地分支、远程分支、标签）并显示分支/标签徽标，`Ctrl+R` 重新加载。历史 Diff 不会进入暂存区。数据由 gix 的结构化 rev walk 读取，不解析 `git log --graph` 文本。 |

## 范围与边界

- 搜索在后台执行，快速输入会取消旧搜索；遵守 `.gitignore` / `.ignore`。内容搜索跳过二进制、非 UTF-8 和超过 2 MiB 的文件，每次最多展示 2,000 条命中；文件名搜索在有上限的路径索引内评分，保留最佳 2,000 项，索引大小和截断行为见 [工作区搜索](workspace-search.md)。
- 文件预览沿用已有大小/行数上限；超过预览范围的搜索结果可用 `Ctrl+E` 打开内置编辑器，超过 2 MiB 或非 UTF-8 文件可用 `Alt+E`。外部 vi/vim/nvim/nano/emacs 会收到起始行参数。
- 文件操作限制在当前工作区内，保护工作区根、`.git` 和指向工作区外的父目录符号链接。复制符号链接不会跟随其目标。批量操作先检查顶层目标冲突；若后续出现权限或磁盘错误，显示错误，已完成的项目不会自动回滚。
- 文件名搜索、内容搜索及 Git 列表不运行 shell。Git 文件参数按 literal pathspec 传入，包含空格、中文、`[]` 的路径不会扩大操作范围。非 UTF-8 文件名沿用原项目的有损字符串路径处理。
- 写操作互斥：进行中的文件或 Git 写操作会阻止第二次写入。文件、Hunk、行级取消暂存均保留工作区编辑；Discard 和 Delete 需要独立确认。
- ours/theirs 使用 Git 原生语义；遇到删除/新增型冲突，Git 可能拒绝某一侧，应手动编辑/删除后暂存。没有自动提交合并结果。
- 分支、Stash、Worktree 通过 Git 原生命令处理，仓库状态不允许的操作会展示 Git 错误；不会自动强制删除或覆盖。

## 代码与验证

- `forge-fs/src/workspace.rs`：搜索、过滤选项、路径检查、文件操作。
- `forge-fs/src/text.rs`：UTF-8 读取、原子保存、换行与权限保留、外部修改检测。
- `forge-git-cli/src/workbench.rs`：历史、版本对比、分支、Stash、冲突、远程状态、Worktree、Discard。
- `forge-git-gix/src/lib.rs`：全仓状态快照、提交图（拓扑排序、ref 装饰）与提交文件清单。
- `forge-ui/src/graph.rs`：lane 布局（纯函数）与提交改动文件的树形展开。
- `forge-app/src/history.rs`：侧栏历史状态、后台加载、展开/折叠与 Diff 打开。
- `forge-model/src/lib.rs`：独立改动行补丁构造，支持新增/删除文件和无末尾换行。
- `forge-app/src/tools.rs`：命令面板、输入与确认、多选、后台任务、编辑器退出/恢复。
- `forge-app/src/editor.rs`：内置多行文本编辑、光标定位、保存、撤销/重做与未保存退出确认。
- `forge-app/src/view.rs`：Files / Git 标签、可滚动弹窗、结果列表、多选标记和窄窗口渲染。

验证覆盖标签点击、Files 的 Git 操作隔离、右键文件及文件夹创建/删除/取消、多行中文编辑与粘贴、保存及冲突保留草稿、真实临时 Git 仓库、文件操作边界、搜索结果跳转、写入互斥、单行改动隔离、重命名历史、分支/Stash/Worktree/冲突与远程分叉、侧栏历史 lane/ref 装饰、提交文件树展开与只读历史 Diff。真实终端回归脚本为 `scripts/smoke-kit.py` 和 `scripts/smoke-workspace.py`；所有测试均在临时目录中运行。

验证命令：`cargo test --workspace`、`cargo build -p forge`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`。构建后可用 `python3 scripts/smoke-kit.py` 和 `python3 scripts/smoke-search.py` 验证真实终端中的 Git 操作和搜索。


### 大型工作区的启动和文件监听

首次仅异步加载工作区根目录；文件夹按展开需求加载。目录列表读取在一个后台文件系统任务中完成，Git 状态另行异步读取。外部文件监听只覆盖根目录、已经展开并加载的目录和 Git 元数据，不在启动时递归注册每个依赖包目录。未展开的深层目录不监听外部变更，展开时获取最新内容；可随时用 `Ctrl+R` 手动刷新。真实终端性能回归见 scripts/smoke-large-workspace-startup.py。


### Stash 全键盘操作

`Alt+Z` 进入 Stash 列表；`j/k` 或方向键选择，`Enter` 打开只读 Diff，`PgUp/PgDn` 翻页，`Esc` 返回列表。`A` 输入备注并保存（包括 untracked，不包括 ignored）；`a` 应用且保留记录；`X` 删除。保存、应用和删除需要确认；`Esc` 从确认框返回 Stash 列表或消息输入框，不改变 Git 数据。即使列表为空，`A` 也可使用。底层以 Stash 对象 ID 引用选中项，删除时重新解析当前 reflog 序号。真实终端键盘回归见 scripts/smoke-stash-keyboard.py。
