# Forge P0 / P1 工作区能力

这 17 项能力已接入 TUI。启动 `target/debug/forge`，按 `Ctrl+K` 打开可搜索的命令面板；输入名称后按 Enter 执行。`F5` 帮助中也包含各项操作，`F4` 可查看当前有效键位。本文列出默认键位，用户重绑后以 `F4` 为准。界面沿用英文标签。

顶部 **File / Edit / View / Go / Help** 使用原有可搜索命令面板的分类视图，共享命令执行与确认逻辑；窄窗口收为 **Menu**。在 Agent 中打开菜单不会停止会话，选择工作区命令时切换到 Files 后执行，避免直接对隐藏文件选择操作。Agent 宽屏（至少 80 列、20 行）右侧只显示当前会话标题及关闭、配置、搜索等 PTY 操作，左侧列表负责切换会话；小窗口保留会话 Tab 作为导航入口。当前菜单不是锚定式下拉菜单，尚未统一全部快捷键与右键菜单的注册表。

主界面 `F9` 或命令面板 `Settings` 可打开独立的设置界面，保存 Tree Sticky Scroll / Compact Folders / Show hidden files 配置并打开 F4 键位管理；用户配置写入 `config.toml`（FORGE_HOME 或 ~/.forge）。

Git 变更文件可以按 `o`、双击，或在 Git/Diff 右键菜单选择 **Open file in Files**，跳转到 Files 文件树并加载工作区版本；单击仍显示 Diff，缺失文件不会创建。Git CHANGES 目录或 Files 目录的 **Discard changes…** 只覆盖范围内的已跟踪未暂存改动，并列出文件等待确认；未跟踪、冲突以及已暂存内容保留。

顶部 **Files / Agent** 是同一项目内的桌面切换（`Alt+Shift+Left/Right`，支持时也可用 `Alt+Shift+1/2`）。Files 只显示文件、Git、文档 Tab 和搜索，不展示 Terminal；Agent 使用专注会话的终端视图，列出当前项目拥有的实时 PTY 会话。切换不会创建进程、改变项目根目录或中断后台任务；+ 可显式新建会话；F8 从 Files 跳转 Agent（没有会话时按恢复策略打开），在有活动会话的 Agent 中返回 Files，▾ 可选择配置的 Shell profile（包括用户配置的 Agent 启动命令）。Agent 中 Ctrl+右键打开有效项目文件位置时返回 Files。编辑器、模态对话框和进行中的写入暂时阻止桌面切换。关闭 Terminal Tab 仍会结束对应会话。桌面选择和每项目最近 Agent 会话目前仅在本次运行中保存，重启默认进入 Files；已保存的终端启动时保持休眠，在显式打开会话时按恢复策略处理。Agent 桌面在宽度至少 80 列时显示会话侧栏，默认以创建顺序展示会话，不自动按 Agent/Shell、标题或状态重排。会话第一行展示 OSC 0/2 动态标题（无标题回退启动名称），第二行展示配置名称或类型；内部 ID 不展示。可拖动会话排序、拖入已有分组，右键会话 Move to group 创建/加入分组或移出分组，右键会话 Move to group 可直接选择已有分组或新建分组；右键组标题可重命名、组内新建会话、整组上移/下移、折叠/展开、解散分组（保留所有会话和 PTY）；组标题显示会话数量，单击组标题折叠/展开。按项目保存顺序、分组和折叠状态；恢复仍须遵守原有显式启动策略。+ New agent / profile 打开现有启动配置选择器，自动发现 PATH 中的 Codex、Claude Code、OpenCode、Antigravity（agy）、Gemini CLI、Grok、Grok Build（Windows 脚本包装器可通过配置启动）；+ New shell 启动默认 Shell。用户可在 Settings → Configure Agent / Shell profiles… 或启动菜单 Configure Profiles… 编辑配置，保存后重新发现启动项。自定义 Agent 使用 [terminal.profiles.<id>]，设置 agent = true、title（或 name）、command、args、cwd、env；未显式设置 agent 时保留内置可执行文件识别规则。普通 Shell 内手工执行 Agent 不会被自动重新分类。Review changes 显示项目 Git 变更数量并跳转 Files 的 Git 审查，不将修改归因于特定 Agent。已识别的 Agent 配置即使在 Auto 恢复模式也需要明确选择恢复；恢复是新进程，不是恢复模型上下文。暂无独立 Agent 协议状态、任务完成检测、上下文传递或用户自定义桌面。

左侧 Activity Bar 的 Files / Git 图标可点击切换，也支持 `F1` / `F2`。Files 负责浏览、搜索和文件操作，Stage / Unstage 的菜单、快捷键及命令入口仅出现在 Git 页。两页切换时保留各自的选中位置，并清空多选标记。

主工作区标题栏的 **[Pin]**（窄屏下可能显示为 **+**）可固定源码文件和工作区 Git Diff。普通文件选择仍是临时预览。Tab 栏中 **U** 表示未暂存 Diff、**S** 表示已暂存 Diff；同一路径的源码、U、S 分别拥有独立 Tab。鼠标点击切换，× 或中键关闭，‹ / › 循环切换。重新激活会按原始路径、仓库和 Git side 重新读取，并恢复浏览位置；当前 Diff Tab 会同步 Git 侧栏到准确的变更行，源码 Tab 会切回 Files。已消失的变更不会被重定向到另一侧或另一文件。历史 commit Diff 暂不支持固定；Tab 暂不跨工作区切换或应用重启保存。

普通文件标题显示相对路径而不重复显示 Preview，活动 Tab 使用主题强调色。普通文件底部保留主要导航与必要的帮助/退出提示，Git、选择模式和对话框仍保留上下文操作提示。行内 Git blame 默认关闭，可在 View / Settings 开启；显式保存的旧配置保留，F6 提交详情仍可使用。

Files 的 Tab 只容纳文件与 Diff：单击文件临时打开，双击固定，可拖动已固定文档 Tab 重排。Terminal 与 Agent 会话统一由 Agent 桌面展示。文件侧的 F8 或 Open Terminal Here 会进入 Agent，保留项目根目录与指定启动目录。

旧 Bottom / Right / Tabs / Custom 混合终端布局入口不再展示。已有布局比例和分屏底层仍保留，以便后续扩展 Agent 桌面的独立分组；本版不再支持文件与终端混合分屏。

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
| 13. 冲突解决 | `Ctrl+K` → Conflicts，按 `V` 对照索引中的 Base → Ours 和 Base → Theirs，双方新增时直接比较两侧。按 Enter 编辑工作文件，`Alt+↑/↓` 切换冲突块，`Alt+1/2/3` 选当前、传入或两者，`Alt+4` 恢复 diff3/zdiff3 块内的祖先内容。保存后回列表按 `s` 确认暂存。列表中的 `o/t` 会在确认后整文件替换并暂存。 |
| 14. Amend / Cherry-pick / Revert | `Ctrl+K` → Amend 输入新提交说明，确认后将全部暂存改动纳入并改写 HEAD；历史列表 `C/R` 选择提交后确认。命令面板提供 Cherry-pick / Revert 的 Continue / Abort 及 Abort merge。 |
| 15. 远程同步 | 状态栏显示本地分支与上游 ahead/behind；`Alt+S` 展示状态、FETCH_HEAD 更新时间及本次会话 Fetch / Pull / Push 结果，弹窗内 `F` Fetch、`p/P` Pull / Push。Pull 使用 `--ff-only`，分叉或远程错误保留详细输出。 |
| 16. Worktree 管理 | `Alt+W` 列表中 Enter 切换当前工作区，`A` 输入路径创建 Worktree（Git 默认按目录名创建分支），`X` 确认删除。当前 Worktree 需先切走；Git 拒绝删除脏或锁定的 Worktree。 |
| 17. 侧栏提交历史 | Git 侧栏底部的 HISTORY 手风琴：`Alt+G` 切到 Git 并展开、选中最新提交；Enter 在 HISTORY 上折叠/展开整段，在提交上列出改动文件（按目录分组），在文件上把该提交的 Diff 载入右侧预览（只读）；`←` 折叠或跳到父行。lane 图覆盖全部 ref（HEAD、本地分支、远程分支、标签）并显示分支/标签徽标，`Ctrl+R` 重新加载。历史 Diff 不会进入暂存区。数据由 gix 的结构化 rev walk 读取，不解析 `git log --graph` 文本。 |

### 分支整合、操作恢复和改动汇总

| 入口 | 操作 |
| --- | --- |
| Commit history 或 File history → `/` | 普通文字按连续短语查找提交标题和正文。可组合 `author:`、`sha:`、`since:`、`until:`、`path:`。Enter 应用，`[` 和 `]` 翻页，打开详情后 Esc 返回原结果。再次按 `/` 并清空提交即可恢复初始范围。 |
| `Ctrl+K` → Commit history → `I` | 从选中提交到 HEAD 做交互式 Rebase。按时间从旧到新排列，`J/K` 下移或上移，`p` 保留，`d` 丢弃，`f` 合入前一条并保留前一条说明，`s` 合入并组合说明。Enter 审阅，再按 Enter 执行。确认时 Esc 返回草稿。 |
| `Alt+B` → `I` | 比较当前分支和选中的本地分支。查看各自独有的提交数、最近 40 条独有提交，以及双方相对共同祖先的文件统计。已有的 `D` 仍显示两个分支端点间的补丁。 |
| `Alt+B` → `R` | 输入名称过滤远程跟踪分支，Enter 打开比较。可创建并切换到同名本地跟踪分支，或设置当前分支的上游。已有同名本地分支时，先切换到它，再设置上游。 |
| `Alt+S` → `F`，然后 `I` | 先 Fetch 更新远程跟踪引用，再比较当前分支与上游。比较本身不访问网络。Pull 保持仅快进。 |
| `Alt+S` → `O` 或 `Ctrl+K` → Git operations | 检查当前 Worktree 的 Merge、Rebase、Cherry-pick 或 Revert。按 `C` 打开冲突列表，处理并暂存后重新打开操作面板，选择 Continue、Abort 或适用时的 Skip。 |
| `Ctrl+K` → Git Reflog | 最近 200 条 HEAD 记录，Enter 对比选定提交与 HEAD，创建指向选定提交的恢复分支或重置当前分支。 |
| `Ctrl+K` → Undo last commit | 目标是 HEAD 的第一个父提交。首个提交没有父提交。建议先选 Create 创建指向当前 HEAD 的备份分支，再重新打开面板执行重置。 |
| `Ctrl+K` → Git change summary | 选中文件或文件夹后查看该范围的已暂存、未暂存统计与未跟踪文件列表。无路径时查看仓库。不会切换文件或改动暂存区。 |

在比较面板中选择操作，按 Enter 查看确认，再按 Enter 执行。Esc 返回。Ctrl+PgUp/PgDn 滚动详情。

例如 `author:"Li Ming" since:2026-01-01 until:2026-02-28 path:"src/new file.rs" fix login`。作者名或邮箱、提交说明均忽略大小写，日期按本地提交时间计算，包含起止当日。哈希前缀至少 4 位。路径相对仓库根目录，按字面匹配，覆盖原有文件范围。搜索遍历 HEAD 可达的历史，单文件跟随 Git 识别的重命名。每页 200 条，罕见关键词可能需要扫描完整历史。

交互式 Rebase 限当前分支最近 50 条中的线性区间，不含根提交或合并提交。请先提交或储藏改动和未跟踪文件。执行前自动保留指向原 HEAD 的 `recovery/rebase-<短哈希>` 分支，遇到冲突可从 Git operations 继续或中止。改写已发布提交可能造成分叉，不自动推送。
目标包含新提交且双方有共同祖先时，可选择 Merge、Squash 或 Rebase。可快进时另有 Fast-forward only。
先提交或储藏已跟踪的改动。Squash 只准备暂存区，需要手动提交，发生冲突时没有 `merge --abort`。
Rebase 可能改变提交 ID、展平合并提交。不要改写他人依赖的已发布历史。新入口不会自动推送。

Soft reset 保留暂存区与工作区。Mixed reset 用目标提交替换暂存区，保留磁盘文件，可能丢失只存在于暂存区的编辑。
Reflog 无法恢复未提交的编辑。Abort 和 Skip 可能丢弃冲突解决结果。执行前会重新检查工作树、分支、HEAD、暂存差异和操作步骤，分支整合还会检查目标引用。外部 Git 进程仍可能在检查后修改仓库。

### 工作区路径选择

`Alt+O` → `Open Folder…`：Enter 进入文件夹，Alt+↑ 返回上级，直接输入名称筛选，Ctrl+H 切换隐藏目录，Ctrl+L 手动输入路径，Ctrl+R 刷新。`Open this folder` 或 Ctrl+Enter 确认打开；Esc 返回最近工作区列表。目录按层级异步加载，不递归扫描。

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


### Git 双栏 Diff

聚焦右侧双栏 Diff 后按 `Ctrl+F`，可搜索已加载的左右两侧代码，包括删除行。相同上下文只计一次，支持大小写、全词和正则匹配，最多保留 20,000 条结果。`Enter` / `Shift+Enter` 循环跳转，`Esc` 关闭。命中补丁内的行会选中对应 Hunk，命中补丁外的上下文会取消 Hunk 选择。切换或刷新 Diff 时清空搜索。`Ctrl+Shift+F` 仍搜索整个工作区。

左右配对的删除行和新增行会用粗体下划线标出改动的词、标点和空白。横向滚动保留标记，复制、暂存和丢弃仍使用原有范围。任一侧超过 4096 字节时只显示整行底色。去掉相同首尾后，若词序列比较表超过 8192 个单元，则整段标记中间的差异。

### Git Diff → Agent

- Diff 顶部常驻 Explain；鼠标悬停在可见 Hunk 上时，其标题行显示局部 Explain。右键菜单仍可用。顶部入口解释当前选中的 Hunk，局部入口解释鼠标所在的 Hunk。
- 第一次使用可选择默认 Agent 并继续解释；选择持久化。Settings 中的 Default Agent 与默认 Shell 独立。
- Settings 的 Agent UI language 当前仅翻译 Agent 联动入口及相关配置；Agent reply language 独立控制回答语言，Auto 跟随界面语言（Auto 界面根据进程 locale 解析）。支持 English、简体中文、日本語、Français。其他 Forge UI 暂未全面国际化。
- 初始提示词只带仓库相对路径、Diff 来源和 Hunk 定位信息；不将原始补丁直接放入 argv。Agent 自行读取仓库，可能把代码发给其配置的服务；提示词要求不修改文件，但不是强制只读沙箱。

### Background terminal sessions

In Settings (F9), **Keep sessions in background** selects the backend for
newly opened sessions: Off (local PTYs), Agents (Agent profiles only), or All
(all shells and Agents). Existing processes are not migrated or terminated
when this preference changes. Closing Forge detaches background sessions;
explicitly closing a session terminates it. The exit confirmation reports
how many attached sessions will be kept or stopped. Terminal restore controls
reattachment on entering Agent; a retained session is never silently replaced
by a new command. Terminal history controls the separate on-disk display
history, not live scrollback retained by the daemon.

The preference is saved as `terminal_persistence = "off" | "agents" | "all"`
in config.toml. The old FORGE_PERSISTENT_TERMINALS=1 opt-in is only a default
when this key is absent. Unix/WSL is supported; Windows persistence is not yet
available. Restarting the daemon or OS does not guarantee process survival.

### Agent awareness and session picker

Agent sidebar states are advisory: Working, Blocked, Idle, Done (an observed
working turn ended while hidden), Unknown, and Exited. Built-in screen rules
cover the explicitly launched Codex and Claude Code profiles. Unsupported
profiles remain Unknown; no automatic input or permission actions use these
states. Detection samples only committed live screens (last 12 rows), caches
by parser revision, and does not poll on a timer. It cannot observe sessions
detached from this UI or guarantee detection of every CLI version or transient
state. Optional local JSON rules in `FORGE_HOME/agent-detection.json` (or
`~/.forge/agent-detection.json`) replace the named profile's rules, using
`crates/forge-app/src/agent_detection.json` as the schema/example. Restart Forge
to reload rules. Rules are ordered, with the first matching rule winning;
each rule requires all regexes to match.

The Agent sidebar's / button and Go > Go to Agent session open a searchable
picker of attached sessions across projects. Search by title, profile,
workspace path, group or status, then Enter to switch without restarting
the session. Ordering is stable; no cross-project session is moved.

Session context menu: Rename session (up to 80 characters), Use automatic title, Move to group, Remove from group, and Close session. Manual names are UI metadata, independent of OSC titles and launch profile, and are saved with the workspace session descriptor. Reset reveals the most recent OSC title. The Go to session picker matches both manual and child-reported titles. Closing uses the existing confirmation and termination policy.

Antigravity CLI (AGY): Forge handles the OSC 7501 root status record and capability query, including Working, Blocked, Done, Idle, and Failed. The daemon owns query replies for persistent PTYs and checkpoints carry status across reattachment. Native reports take priority over screen rules. The AGY sign-in screen is a conservative fallback; unknown screens stay Unknown. Child records and optional message/progress metadata are not yet exposed. An old runtime daemon may require a restart after its live sessions have ended to negotiate the new protocol. No existing sessions are terminated automatically.

Grok (1.0.116 verified): the same native OSC 7501 support query and root report
are used. New native Grok Agent children drop inherited Windows Terminal
WT_SESSION from the outer host because Forge is their actual PTY.
Grok's configuration, authorization and terminal identity are otherwise
unchanged. Existing processes retain their old launch environment.
An actual isolated Grok Host startup negotiated a root authentication-blocked
report; the authenticated model turn lifecycle was not tested. Screen inference
remains conservative when native status is unavailable.

### Agent 会话生命周期

Agent 侧栏在已有会话下方显示可折叠的 SAVED 区域。Reattach 尝试连接原 Runtime PTY；Relaunch 明确启动新进程，不代表恢复模型上下文。有 Runtime ID 不保证进程仍存活，连接失败保留记录并在底栏显示错误。关闭会话或标签页会结束对应任务；无法确认清理时保留记录并报告错误。退出 Forge 是独立动作：持久会话继续运行，普通本地会话停止；重开后按恢复设置自动连接或手动 Reattach。Forget saved launch records 仅清除无 Runtime ID 的历史启动记录，不删除持久化会话引用。

Agent 菜单新增 Duplicate session、Restart session（先创建替代进程，再确认结束原进程；取消保留两个会话）、Session details；右侧会话头部提供同一操作菜单。+ Group 可创建独立空分组，组内可新建任意 Agent Profile，已有会话可拖入空组，非空组标题可整体拖动。Find 支持按状态、名称、Profile、分组和当前项目保存记录查询。自动恢复按保存的活动会话位置选择。详情显示 Native OSC / Screen inference / Unknown 与观察时间（非真实任务耗时）。

已退出但仍保留的 Runtime 归档可显式打开查看，关闭归档才释放该记录。已结束的会话不计入活动会话限制。Runtime 每次创建会话时读取 `max_live_sessions`，默认 16，范围 1 到 64，总保留记录仍限制为 80。调低上限不会关闭现有会话。保存记录右键可确认 Forget saved record，但必须先验证 Runtime 中不存在相应会话，不能借删除记录终止或隐藏存活进程。Find 可输入 attention 查看已检测到等待输入、失败和完成的 Agent。

### Embedded terminal dynamic colors

Each terminal owns its OSC 4/10/11 color overrides and OSC 104/110/111
resets. Original SGR indices and RGB values remain in the VT grid; indexed
and default colors are resolved against the committed palette when rendering.
This recolors existing cells without replaying or mutating scrollback, and
does not change Forge chrome or another terminal. Native and persistent PTY
callbacks share the implementation; only the owner sends query replies.
Checkpoints and archived runtime screens preserve the palette, including
through reattachment. Synchronized frames hold the old palette with the
old screen. Selection snapshots hold their committed palette.

Unmodified colors render using the outer terminal defaults/indices. For
queries of unmodified colors, Forge uses the COLORFGBG hint (if available)
and the conventional xterm palette as a fallback; it does not yet query
the actual outer emulator's custom RGB palette. OSC 12/112 cursor colors
are not implemented. Existing child processes retain their launch environment;
Forge no longer invents FORCE_COLOR=1 for new processes, so CLI color-depth
detection can use the actual TERM/COLORTERM environment.

Runtime 断连独立显示 Disconnected，不覆盖自定义标题，不继续报告旧任务状态。右键 Reconnect original session 尝试重新连接原 Runtime ID；失败保留 SAVED 记录。新建会话的 Settings 容量检查统计当前前端本地 PTY 与共享 Runtime 中的存活进程（含分离会话），重新连接不新建进程。Runtime 自身硬上限仍独立生效。持久化错误保留在底栏直到成功保存，相同快照不重复写磁盘。

Agent 分组现在具有独立的持久化 ID、排序位置、名称与折叠状态。关闭或分离成员不改变组位置，空组和非空组可共同排序、拖拽，重命名保留身份，删除后重建不会复用旧 ID。组内启动菜单使用工作区和组 ID 定位，旧版按名称保存的分组记录加载时迁移。保存会话仍在 SAVED 区域显示；组标题的数量统计已附加成员。

### Outer clipboard relay

With focused Agent input, Forge negotiates DEC private mode 5522 with a compatible outer terminal. An explicit paste offer binds the requested PNG/JPEG or text to the original session; responses require a matching ID, expire after eight seconds, and are limited to 4 MiB (4 KiB decoded chunks). Text follows the normal paste path. An OSC 5522-aware inner Agent receives one image read, not access to the host clipboard. With one tmux layer, the outer mode changes and image request use tmux passthrough only when the active local pane's tty and administrator's passthrough setting are verified. No tmux configuration is changed.

In a dedicated Linux Codex Agent session, Forge can instead stage that image in a private directory and paste only its safe filename into the verified composer. Forge never presses Enter. This path requires the same local filesystem, the actual directly launched Codex executable in the foreground, the original focus and process identity, and a recognized live composer; an approval dialog, unresolved wrapper, older persistent runtime or target change must not be treated as an attachment. The expected executable is bound to the launch command and its launch-time PATH, not the daemon's ambient PATH. For the canonical official npm Codex launcher, Forge recognizes only the declared matching Linux platform package and verifies that the same directly launched PID has exec'ed that package's native ELF. This is a local executable identity check, not a package-signature guarantee; an arbitrary wrapper, mismatched package, replaced binary or different frontend executable resolution remains rejected. Other Agent profiles retain the one-read OSC bridge. Staged files use mode 0600 below a 0700 directory; retention is bounded (16 per live session) and normal shutdown removes them. The 24-hour acceptance limit is not a guarantee of timed deletion after an abnormal process exit.

Native Agent status, OSC 7501, Group wake decisions and the operating-system clipboard are not used as attachment authorization.
