# 终端字符神经网络实验

## 布局与短序列实验

用 `FORGE_AGENT_SHADOW=sequence ./target/debug/forge` 查看第二行的实验结果。
生命周期模型读取四段可见区的行占用、缩进和粗体、暗色、反显比例，读取光标位置，
并复用原字符模型在最后两段各 16 行上的分类分数。系统光标可见时，额外输入光标下方
的内容跨度（上限 16 行）和截至光标行的 16 行字符模型分数。这样即使补全菜单占据
整个底部，模型也可以利用编辑区上方的状态。光标隐藏时这四项置零。最近四次画面变化包含按行位置的
增删、重画、光标移动、间隔和前帧分数。所有 CLI 使用相同输入和 16 单元模型。
会话只留行摘要和变化向量。空白、几何或主副屏切换、尺寸超限及至少 10 秒的
画面变化间隔会清除上下文。序列模型低于原来的 0.65 门槛时，显示现有双帧模型的
结果。草稿仍由独立模型判断。

### agy 1.5.30 实机回放与容量对比

在同一批训练数据中加入两段真实 agy 会话（100×30 和 122×32），其中后一段
在生成期间输入 `/`。合成菜单覆盖主屏幕和备用屏幕。草稿模型另行加入模式提示
及同前缀的真实输入样本。推理不匹配 CLI 名称或菜单词。同步采集用的文本标记
不进入运行时代码。

对比隐藏层 16、32、64 单元，分别为 1,443、2,883、5,763 个可训练参数。
每种宽度用随机种子 44 至 48 训练，按整段所有帧都正确计分，三种宽度的融合
预测每次均为 94/94。保留 16 单元，种子 44。该组包含旧回放的 60 个阶段及
另四段 agy 的 34 个阶段（126×28、94×22、142×36、128×25）。草稿单独计分
74/80，六个失败均在 Gemini CLI。数据用于开发和选型，重复的短问候任务不能
估计陌生 CLI 上的准确率。

运行下列可选采集命令会在临时空目录确认信任，并通过已登录的 agy 发送问候，
可能消耗额度。终端帧包含会话内容，保留在本地。依赖 tmux 和英文界面。
先按下文命令生成原训练特征 `features.log`，再追加两份真实回放。训练用的
文件顺序会影响随机采样。更改隐藏层尺寸时，先用 Python 的 `report --model`
对比，Rust 嵌入权重须与 `HIDDEN` 一致。

```bash
python3 scripts/collect_agy_sequence.py "$d/a.json" --cols 100 --rows 30
python3 scripts/collect_agy_sequence.py "$d/b.json" --cols 122 --rows 32 --during
FORGE_SEQUENCE_REPLAY="$d/a.json:$d/b.json" FORGE_SEQUENCE_FEATURES=1 \
  cargo test -p forge-app replay_screen_sequence -- --ignored --nocapture > "$d/agy.log"
OPENBLAS_NUM_THREADS=1 python3 scripts/train_screen_sequence.py train "$d/agy-model.json" \
  "$d/features.log" "$d/agy.log" --hidden 16 --seed 44
```

### 早期菜单实验

菜单版本训练保留原训练集，增加 140 组同菜单的三种轨迹（空闲编辑、运行中编辑、
请求选择），其中每四组另生成一组无历史起始帧的轨迹。输入从 82 增至 86 维，
没有按命令、CLI 名称或原生状态分支。按 Antigravity 截图重建的 114、124、130、
144 列画面上，三种轨迹和无历史空闲菜单的首个菜单帧均符合预期。已有跨终端
回放的融合结果为空闲 30/30、运行 20/20、确认 10/10，草稿单独计分 44/50。
上述样本参与开发和选型，不是独立盲测。下文保留早期版本的实验结果。

回放用隔离 CLI 和本机测试服务采集，真实界面运行，模型响应固定。早期训练用各一个
100 列 Codex 和 OpenCode 会话及 220 组合成序列。另两个 136 列会话验证时，
新旧模型都全程正确识别 12/12 个阶段。下表的分母按「会话 × 阶段」计数，
同一阶段所有观察帧答对才计为命中，问号计错。

| 评估 | 原双帧 | 仅布局与序列 | 融合 |
|---|---:|---:|---:|
| Gemini 0.63.0，92、112、144 列，3 会话 | 15/18 | 13/18 | 18/18 |
| Claude Code 2.1.346，91、112 列，2 会话 | 7/12 | 10/12 | 10/12 |

布局与序列权重冻结后首次测试 Gemini。新模型解决了 3 个空闲草稿阶段，
但运行只全程命中 1/6。基于这个结果加入弃权回退，所以融合在这批 Gemini 上
属于复测。之后首次用 Claude Code 的会话测试融合，运行从 1/4 提高到 4/4，
空闲从 4/6 到 4/6，审批从 2/2 到 2/2。Claude 两个空闲草稿阶段仍误报运行。
草稿分类单独统计，Gemini 9/15，Claude 10/10。阶段模板在会话间重复，这些
样本不足以验收陌生 CLI 的 90% 目标。

独立的 Forge PTY 冒烟验证了运行与草稿并显，以及长菜单提示等待。追加的压力场景
保留了上一帧的停止提示，同时打印完成消息。原双帧模式回到 `ML Quiet`，融合模式
在该场景仍显示 `ML Run`。这是目前实验模式的已知回归。

Linux release 回放在已准备好的 VT 网格上，融合路径中位每帧耗时约
91–108 微秒，原双帧为 45–50 微秒。计入 VT 取行、格子扫描和历史更新，
未计首次载入、解析 PTY 输出、锁等待、草稿模型和侧栏渲染。

以下命令使用新文件名，需要 Python、NumPy、已构建的 Forge 和所测试的 CLI。

```sh
d=$(mktemp -d)
python3 scripts/collect_screen_sequence.py "$d/train.json" codex opencode --width 100
python3 scripts/train_screen_sequence.py synthetic "$d/synthetic.json"
FORGE_SEQUENCE_REPLAY="$d/train.json:$d/synthetic.json" FORGE_SEQUENCE_FEATURES=1 \
  cargo test -p forge-app replay_screen_sequence -- --ignored --nocapture > "$d/features.log"
OPENBLAS_NUM_THREADS=1 python3 scripts/train_screen_sequence.py train "$d/candidate.json" "$d/features.log"

python3 scripts/collect_screen_sequence.py "$d/gemini.json" gemini
python3 scripts/collect_screen_sequence.py "$d/claude.json" claude
FORGE_SEQUENCE_REPLAY="$d/gemini.json:$d/claude.json" \
  cargo test --release -p forge-app replay_screen_sequence -- --ignored --nocapture > "$d/replay.log"
python3 scripts/train_screen_sequence.py report "$d/replay.log"
```

回放默认测编译进 Forge 的权重。比较新权重可先设置 `FORGE_SEQUENCE_FEATURES=1`
导出新会话的特征，再传 `report --model "$d/candidate.json"` 看布局与序列的单独预测。

## 草稿与运行状态

各实验模式都在生命周期提示后追加 `· Empty` 或 `· Draft`，例如 `ML Run · Draft`。无法定位光标、光标越界、所在行空白或模型没有把握时省略后缀。省略后缀不能推断输入框为空。

有些终端程序会自己绘制光标。系统光标隐藏时，在可见区底部 16 行查找反色格。仅有一个反色格时，将其位置送入相同的草稿网络。零个或多个反色格均不推断草稿。单格选中高亮可能被误当作光标。此路径仅在屏幕版本变化时执行，最多检查 8192 个格子。

草稿模型每次从当前 VT 屏幕取光标行首个非空格起的 5 个格子，以及光标左侧 4 格和从光标起的 8 格。每格编码占用、字母数字类别与字符码哈希，连同偏置进入 12 个 tanh 单元，输出空、草稿、其他三类。空或草稿分数达到 0.7 才显示。权重共 7188 个 f32，约 28 KiB，进程内共享。没有新增轮询、历史文本或按 CLI 分支的推理逻辑。生命周期网络和草稿网络独立运行。

用宽度 97 的 OpenCode 和 Codex 共 14 帧及 1800 条合成样本训练。宽度 138 的独立会话与宽度 89 的另一组会话各测 21 帧，第二组换了英文句子。OpenCode、Codex、Grok 各命中 14/14。Grok 未参与草稿训练。每组覆盖启动、单字符、追加中文、清空、英文句子、移到行首和行尾。这里统计 Python 回放的草稿分类，未知计错。同一会话内帧相关，动作模板重复，不能据此认定真实跨终端准确率达到 90%。多行输入、仅空格、提示文字与真实输入相同、光标落在普通输出上的情况仍可能误判。实际运行中同时输入由模拟终端验证。

已知反例包括手工构造的空框 `┃  What can I do for you?` 和 `› 请输入问题`，光标放在提示文字开头时都被判为草稿。当前模型没有利用颜色或输入前的空框画面。

复现需要已构建的 Forge，并使用新的输出文件名。采集器只输入测试文字，不按回车。tmux 导出的字符串在离线编码前需补齐宽字符的续格。

```sh
python3 scripts/collect_composer.py target/train.json 97 opencode codex
python3 scripts/collect_composer.py target/test.json 138 opencode codex grok
python3 scripts/collect_composer.py --alternate target/other.json 89 opencode codex grok
OPENBLAS_NUM_THREADS=1 python3 scripts/train_composer.py target/model.json --train target/train.json --test target/test.json
python3 scripts/train_composer.py target/model.json --test target/other.json
```

## 双帧模式

用 `FORGE_AGENT_SHADOW=temporal ./target/debug/forge` 开启。保留现有主状态，第二行显示同一组 ML 提示。默认不开启。与下方 `neural` 单帧模式共用字符网络。

采样窗口向上移到最后一个有内容的可见行，最多取 16 行。每个终端保留上次不同画面的行哈希与三类分数。新增行由哈希集合差得到，行移动不算新增，相同文字重复出现也可能被忽略。模型将当前、上一帧和新增行的九个分数经 8 个 tanh 单元分类，同时学习新增行字符片段的权重。新增量化表为 12 KiB。没有专用 CLI 规则，也不读取原生状态。首次采样只看当前帧，短时间内相同画面复用预测，空白画面输出未知并清空历史。尺寸、主副屏切换、超限或距上次不同画面至少 10 秒时，下一次采样重新开始。侧栏可能跳过中间帧。首次打开时若屏幕已同时包含新旧提示，模型仍可能混淆。

时序层用独立的 3 个 Grok 会话、各 2 个 Codex 和 OpenCode 会话及合成转换训练。按会话留出的新回放包括 4 个 Grok、1 个 Codex、1 个 OpenCode。Grok 采集的是本地阻塞请求及取消，未覆盖真实生成结束。未知算错。

| 评估 | 原单帧 | 仅移动窗口 | 双帧 |
| --- | --- | --- | --- |
| 新会话原始画面 | 26/26 | 26/26 | 26/26 |
| 合成压力测试，保留前帧末 8 行并拼接当前最后 8 个非空行，只计状态变化 | 9/16 | 9/16 | 16/16 |
| 已用于定位布局问题的 Agy 单张画面 | 1/3 | 3/3 | 无连续帧 |

这三项不能合并估计陌生 CLI 准确率。原始回放没有体现双帧精度优势。Linux release 的 Rust 双帧回放在已准备好的字符串上平均每帧 Grok 13.96 µs，Codex 和 OpenCode 合计 16.16 µs，包含历史更新，未包含取屏、首次载入和渲染。

用下面的命令采集新会话和对比结果。使用前先准备下文列出的依赖。训练脚本处理按时间顺序的完整会话，按 startup 或 idle 阶段分隔。Python 离线回放假定每个会话内尺寸不变，相邻采样间隔小于 10 秒。

```bash
d=$(mktemp -d)
export OPENBLAS_NUM_THREADS=1
python3 scripts/collect_grok_screens.py --sequence "$d/train.json" 89 111 146
python3 scripts/collect_grok_screens.py --sequence "$d/test.json" 81 96 124 157
for w in 92 144 121; do
  python3 scripts/test_forge_terminal_state_native_lifecycle.py codex opencode \
    --width "$w" --shadow-replay "$d/$w.json" || exit 1
done
python3 scripts/train_temporal_mlp.py --train "$d/train.json" "$d/92.json" "$d/144.json" \
  --model "$d/candidate.json" --test "$d/test.json" "$d/121.json"
python3 scripts/train_temporal_mlp.py --test "$d/test.json" "$d/121.json"
for f in test 121; do
  FORGE_MLP_TEMPORAL=1 FORGE_MLP_REPLAY="$d/$f.json" cargo test --release -p forge-app replay_screen_mlp -- --ignored --nocapture
done
FORGE_AGENT_SHADOW=temporal python3 scripts/smoke-screen-mlp.py
```

## 单帧模式

在 Linux 上用 `FORGE_AGENT_SHADOW=neural ./target/debug/forge` 启动，查看 Agent 侧栏第二行。默认行为保持不变。此模式在第二行显示生命周期和草稿预测，保留主状态。

| 提示 | 预测 |
| --- | --- |
| ML Quiet | 没有回合在跑，可能仍有草稿 |
| ML Run | 正在执行或等待服务端返回 |
| ML Wait | 需要用户选择或确认 |
| ML ? | 输入为空、画面超限或最高分类分数低于 0.65 |

预测仅供对照。原生事件与规则仍决定主状态。模型不控制输入、派发、审批或完成通知。回看历史、同步重绘中、已退出或断开的会话不做新推理。

## 输入与成本

`agent_shadow/screen_mlp.rs` 从终端可见区最后一行非空文字向上取最多 16 行，保留这段内容里的空行。每行最多 512 个 UTF-8 字节。去除行首尾 ASCII 空白，ASCII 字母转小写，加行边界标记。连续三个字节构成一个片段，分别按内容和相对于窗口底部的四行分组哈希成 8192 个二值输入。训练学习这些片段的权重。无正则、词表、CLI 名称字段、原生状态、光标或历史帧输入。屏幕文字本身可能暴露 CLI 名称。单帧无法区分画面尚未变化的提交或部分历史残留。

8192 → 16 ReLU → 3 softmax，131120 个 int8 权重，进程内共享，JSON 约 330 KiB。Rust 无新增运行依赖。按终端 revision 缓存。此次 Linux release 在已载入的字符串上重复 100 轮，Grok 平均 6.15 µs，Codex 和 OpenCode 合计平均 7.22 µs。未计首次解析、锁等待、VT100 取行及渲染，未测多会话 RSS 或端到端响应时间。

## 实验记录

### 回看快捷键干扰回合状态

Antigravity 的回复已经结束时，底栏可能显示 `press esc again to rewind`。
重建截图后，旧模型给空闲约 0.465、运行约 0.428，均低于 0.65。
只移除这行快捷键，空闲分数约为 0.929。微调加入 180 组共享历史内容和回看快捷键、
分别带空闲、运行或交互控件的样本，共 540 张。每批保留原训练画面，截图文本仅供回归。
重建画面的空闲分数约为 0.795。在同一画面的回放里分别加入中断控件和选择控件的
文字，模型给运行和等待的分数约为 0.986 和 0.754。

### 欢迎页下方的大块留白

Antigravity CLI 1.5.30 的欢迎页和空输入框都在上半屏，旧单帧模式固定读取
终端最下方 16 行，在截图中只取到了空白。单帧与双帧现在使用同一个以最后一行
非空文字为起点的窗口。该调整适用于所有 CLI，复用原有模型权重和门槛。
`scripts/fixtures/antigravity-welcome.txt` 用于验证 16、31、52 行的空输入框和中文草稿。

### 完整回复后的空闲状态

OpenCode 的长中文回复可以在历史统计和可用的空白输入框同时留在画面时，
让单帧模型给空闲约 0.644 的分数，落在 0.65 门槛之下。截图重建为
`scripts/fixtures/open-composer-after-reply.txt`，仅用于验证。字符模型用
260 组共享历史回复、分别带空闲、运行或交互提示的训练画面重训，共 780 张。
相同重建画面的空闲分数从约 0.644 提高到 0.929，Forge 显示 `ML Quiet · Empty`。
模型尺寸、置信门槛和草稿权重不变。既有 Grok、Codex、OpenCode 单帧回放
58/58，双帧主要回放 26/26。另用本地服务向真实 OpenCode 返回一段带问题、
列表和执行建议的中文长回复，验证回复结束后的空闲判断。

### Droid 1.33.0

后续用 Forge 启动 Droid 1.33.0，通过临时设置把推理请求指向本机回环服务，延迟返回固定文本。实际运行时会同时出现停止控件、输入引导、计时器和钩子日志。旧模型在 98 列的运行画面上多次低于 0.65，且把输入引导当成了草稿。字符网络增加 100 对带相似上下文的运行和结束样本，草稿网络增加 240 条快捷键提示与输入样本。没有改动分类阈值。单帧与双帧分别验证了以下序列。

| 阶段 | 神经网络 |
| --- | --- |
| 请求已到达回环服务，输入框显示引导文字 | ML Run · Empty |
| 请求期间输入 abc | ML Run · Draft |
| Ctrl+U 清空 | ML Run · Empty |
| 收到回复，当前会话可见 | ML Quiet · Empty |

仅第二行 ML 状态参与本次验证。回环测试没有覆盖远程模型的长任务、工具调用、权限弹窗和全部终端宽度。此前的初版记录如下。

字符模型新增 270 条合成样本，覆盖中英文登录、目录信任、权限选择及输入框一直可见的空闲和运行画面。没有增加 CLI 名称输入或专属推理分支。Forge 实机测试中，两种实验模式均观察到空框、单字符、追加中文、Ctrl+U 清空对应 Empty、Draft、Draft、Empty。另用临时 HOME 在双帧模式验证了英文登录页显示 ML Wait。中文信任页和运行状态有字符回放测试，未向真实模型提交任务。既有 26 帧双帧测试和 16 条旧提示残留测试仍全部命中。以下各节记录的是先前版本结果。

### 命令补全与等待确认

字符模型增加了 160 组训练样本。每组复用同一份菜单，分别搭配输入草稿、运行中的草稿和需要提交的选项。训练时变化命令前缀、边框、文案和菜单长度。推理仍使用终端原文，无需识别具体 CLI。

按 Droid 截图重建的 130 列完整画面，空闲分数由约 0.55 升到 0.83。只留编辑框、模式行和菜单时约为 0.50，仍低于 0.65 的显示阈值。该截图用于开发，不能作为独立泛化评测。回归测试见 `command_completion_preserves_draft_and_turn_activity`。

### 长提问面板

OpenCode 的长选项会把标题挤出底部 16 行。按反馈截图重建 `scripts/fixtures/long-question.txt` 后，带粗竖线的双帧模式首次观察给出约 0.53 的等待分数，低于 0.65 的门槛。训练增加 120 组不同长度的编号列表，每组配空闲、运行、等待三种底部操作提示，共增加 360 条合成样本。截图文本仅供回归。输入、分类门槛、时序层权重和模型尺寸保持不变。

更新的字符模型在相同留出集上仍为 22/22，去重后 12/12。逐个剔除 CLI 的真实训练样本后为 21/22，按折去重为 Grok 9/9、Codex 5/5、OpenCode 3/4，OpenCode 有一帧空闲弃权。已有双帧回放 26/26，残留旧提示的合成转换 16/16。两种模式通过模拟终端的长菜单显示测试。这些结果包含针对已知布局的训练增强。

### 初版字符模型

训练用 Grok 1.0.106 的临时会话及 Codex、OpenCode 的回环测试，去重后 27 个实际画面，另有 1440 条按类别生成的通用训练样本。增强器中的文字只存在于训练脚本。Grok 使用临时 HOME、测试值和不转发请求的本地代理，覆盖启动、等待响应和取消后带草稿，没有真实模型回复或审批。另两种 CLI 覆盖启动、运行、审批、恢复及完成。首次开发集按 CLI 排除训练时只对了 1/25，随后修改了输入维度、训练增强和阈值。以下新会话在参数固定后采集。

| 测试 | 正确数 | 局限 |
| --- | --- | --- |
| 内置模型，新会话 | 22/22 | 4 个 Grok 会话，另两种 CLI 各 1 个 |
| 内置模型，去掉训练及测试重复编码 | 12/12 | 10 个空闲、2 个运行，没有新审批 |
| 每次剔除一个 CLI 的真实训练样本并重训 | 21/22 | 三种布局在开发阶段都见过 |
| 同上，按折去重 | 17/18 | Grok 9/9，Codex 4/5，OpenCode 4/4，Codex 启动弃权 |
| 内置模型，已有 Agy 额外回放 | 1/3 | 识别到问题，审批和空闲弃权，空闲内容在采样区域之外 |

未知计错。每个会话内各帧相关，换宽度也可能重复同一场景。不能据此认定陌生 CLI 的独立场景准确率达到 90%。Claude 隔离启动时连接失败，未纳入评分。

## 复现

需要 Python 3、NumPy、tmux、相应 CLI、已构建的 Forge 和现有回环脚本依赖（见 [终端状态观察器](terminal-state-classifier-v2.md)）。使用新的输出目录。采集文件含测试终端原文，仅用于隔离夹具。检查各回合的画面与标签，特别是取消后是否确实回到输入框。不要用真实业务会话训练。

```bash
cargo build -p forge
python3 scripts/smoke-screen-mlp.py
d=$(mktemp -d)
export OPENBLAS_NUM_THREADS=1
python3 scripts/collect_grok_screens.py "$d/train.json" 84 106 140 160
python3 scripts/collect_grok_screens.py "$d/test.json" 80 101 127 158
for w in 92 144 128; do
  python3 scripts/test_forge_terminal_state_native_lifecycle.py codex opencode \
    --width "$w" --shadow-replay "$d/$w.json" || exit 1
done
python3 scripts/train_screen_mlp.py "$d/candidate.json" "$d/train.json" "$d/92.json" "$d/144.json"
python3 scripts/evaluate_screen_mlp.py --train "$d/train.json" "$d/92.json" "$d/144.json" \
  --test "$d/test.json" "$d/128.json"
for f in test 128; do
  FORGE_MLP_REPLAY="$d/$f.json" cargo test --release -p forge-app replay_screen_mlp -- --ignored --nocapture
done
```

训练脚本只生成候选文件。评估脚本第一项默认评估仓库内置权重，可传入 `--model "$d/candidate.json"` 评估新候选。分 CLI 留出项从指定训练文件重新训练。新采集的随机提示、路径、时间和版本会影响复现结果。Rust 回放检查编译进程序的权重，要求至少 90% 正确。替换内置权重需要重新构建。

本次 Linux 工作区测试通过 763 项，忽略 12 项。独立侧栏冒烟测试通过。完整交互回归在工作区恢复用例退出时超时。单独重跑并继续后，15 个脚本中共 8 个失败，涉及工作区恢复、用户目录、终端面板恢复、快捷键退出、PTY 退出后保留输出、设置面板、Agent 桌面及 Agent 生命周期。最后两项分别未匹配到 Review changes 和 Build (0)。这些用例未开启神经网络，尚未确定失败原因。
