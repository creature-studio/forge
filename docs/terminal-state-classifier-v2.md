# 终端状态观察器 v2：带光标位置的候选模型

候选模型默认不启用，不覆盖 `scripts/forge-terminal-model.json`。仅训练和评估，仍不参与 Forge 的派发、取消或审批。

v2 用同一帧的光标和当前可见区域辅助识别输入框。只有光标可见、能定位到看起来空白的输入框，且当前没有明确的运行或审批线索，才有资格输出 `idle`。该条件只支持侧栏提示，不能作为写入终端的授权。PTY 缺失信息时应该保留 `unknown`。

```sh
cargo build --locked -p forge
python3 scripts/train_forge_terminal_state_candidate.py \
  --out target/forge-terminal-model-candidate-v2.json \
  --report target/forge-terminal-candidate-v2-report.json
python3 scripts/forge_terminal_state_candidate.py \
  --model target/forge-terminal-model-candidate-v2.json --session <会话ID>
python3 scripts/test_forge_terminal_state_live.py \
  --candidate target/forge-terminal-model-candidate-v2.json
```

选不同候选文件名即可重复训练；训练器拒绝覆盖旧模型或同名候选模型。调试时可用 `forge session capture <会话ID> --terminal-meta`，返回快照同版本的坐标，不发送任何输入，不增加服务端协议要求。默认调用形式不变。

## 99% 的评估口径

- 主指标：在**未用于训练、调阈值或挑模型的真实会话**上，空闲、在跑、等人三类按独立、已核实的场景计准确率。场景可判断但模型弃权，要算在总分里。确实没有充分证据的，用 `unknown` 单独报结果。
- 同时报告输出覆盖率、等人漏报、误报空闲和首次正确提示耗时；草稿、真实运行和审批界面的误报空闲独立列出。
- 训练、调参、最终测试按会话划分，同时留出未见的 CLI 版本和布局；同一轮产生的 100 帧不能当成 100 个独立样本。盲测保留 `unknown`，协议事件和人工确认是标签来源，不用模型预测自举。
- 合成集只检查已知边界。初版 1,200 帧合成训练、140 帧合成隔离测试的结果不是生产准确率。现有真实临时会话演示也不够支撑 99% 的结论。

### 真实回放发现的无画面窗口

队列刚接受输入时，终端可能还是上一张空白输入框画面。仅靠画面和光标不能分出这两种状态。
Python 候选评估支持 `--submission-pending`，由调用者明确提供已入队、尚无后续证据的事实。
这段时间不能输出空闲，但仍允许显示已识别的运行或审批提示。现有 Forge 默认运行路径尚未接入此信号；
单独运行观察脚本时不可假定能看到别的进程的输入提交。


## v3：真实会话校准（候选，未启用）

先分别生成 `dev-a`、`dev-b` 和未参与训练的 `blind-a`：

```sh
mkdir -p target/forge-state-native-r3
python3 scripts/collect_forge_terminal_state_native.py --group dev-a --out target/forge-state-native-r3/dev-a.jsonl
python3 scripts/collect_forge_terminal_state_native.py --group dev-b --out target/forge-state-native-r3/dev-b.jsonl
python3 scripts/collect_forge_terminal_state_native.py --group blind-a --out target/forge-state-native-r3/blind-a.jsonl
python3 scripts/train_forge_terminal_state_native.py \
  --base target/forge-terminal-model-candidate-v2.json \
  --train target/forge-state-native-r3/dev-a.jsonl target/forge-state-native-r3/dev-b.jsonl \
  --test target/forge-state-native-r3/blind-a.jsonl \
  --out target/forge-terminal-model-candidate-v3.json \
  --report target/forge-state-native-r3/report.json
```

采集器用临时会话发一次简单提示，不批准命令。忙碌样本的标签来自对应 Agy 原生回合的生成时间窗；等待审批来自真正的原生审批框。只导出结构化数值，不导出终端文字、原生会话 ID 或私有日志。不汇集用户正在跑的会话。已投递但画面没变，用外部投递信号处理，不把同一张画面当作矛盾的训练标签。

v3 不自动替换 v1 或 v2。可用候选文件做只读观察，但 Forge 还没有使用它控制终端或任务状态。


## 共用权重与各 Agent 布局

候选版提供可选 `--profile agent:codex` 或 `--profile agent:opencode`，
只影响当前画面的输入特征，不更改 v3 权重。Codex 过滤多字符盲文 Logo，
仍保留有文本的忙碌提示；OpenCode 只在光标确实落于带完整边框和页脚的
输入卡片时映射输入框。没有光标、不能确认组件形状或输入框有草稿，都不能
凭适配器声称已就绪。

```sh
python3 scripts/forge_terminal_state_candidate.py \
  --model target/forge-terminal-model-candidate-v3.json \
  --session SESSION --profile agent:opencode
python3 scripts/test_forge_terminal_state_cross_agent.py --rows 34 --cols 98 \
  --report target/forge-state-cross-agent-adapted-report.json
```

跨产品实测只打开临时原生终端、变更大小并输入不提交的草稿。
不调用模型推理，不点击任何审批或信任按钮。起步保持共享参数；只有某个
Agent 在归一化后仍存在独立留出复现的系统性偏差，且有足够的已核实样本，
才评估独立阈值或独立权重。


## 可选侧栏对照

```sh
FORGE_AGENT_SHADOW=1 ./target/debug/forge
```

新开的 Forge 界面用固定 v3 权重做对照，默认不开启。保留原状态和标记，
第二行额外显示 `ML Quiet`、`ML Run`、`ML Wait` 或 `ML ?`。
`Quiet` 不是「可输入」，不会参与派发、自动发送、审批或任务完成判定。
只看当前终端可见画面，每个已提交的终端 revision 最多采样一次；
不需要额外 Python 进程，不写终端原文。这版还没有把 CLI 的入队回执
接到侧栏，所以画面没刷新时可能仍看到旧提示。

`python3 scripts/test_forge_terminal_state_native_lifecycle.py codex opencode`
使用本机回环模拟模型服务、临时工作区和原生终端。它只提交一个
固定的无害测试命令，不读取或使用用户模型凭据，不保存长期批准。
审批恢复要匹配真实工具回执；没拿到回执不算通过。

### Codex / Antigravity 原生等待面板回归

侧栏对照现在先检查终端底部是否有完整的原生交互面板，再用共用权重猜测；
不会把单独的 `esc to cancel` 当作有人要审批。Antigravity 的题号、选中项和
选项快捷键要同时出现；Codex 的命令/信任标题、当前第一个选项和确认栏要同时出现。
发现后续输入框时不把历史面板当作当前等待。Codex 也可直接识别带当前
`esc to interrupt` 的运行行。上述信号仍只是显示建议，不给工具授权。

对照回归请分开统计两端。截图复刻、原生 CLI 配回环模型的集成验收、
冻结后收集的独立真会话是三个不同口径。前两者都不能作为达到 99% 的证据。
盲测每端都要包括多选、审批、运行、恢复、空闲及用户草稿；对确认态的弃权算错，
涉及已经提交但画面不变的片段，要同时对照可靠的输入事件。

Agy/Codex 当前输入框有未提交内容且画面证据完整时，侧栏单列 Draft。Draft 和 Idle 可以同时出现；审批和运行提示优先，不按画面给派发放行。此提示仅在侧栏对照开关启用时可见。

### OpenCode 与 Codex 的输入与状态分开验证

OpenCode 优先用原生 OSC。旧版没有原生事件时，只有明确的权限面板或运行控制条
才显示等待或运行，不靠一个看起来像输入框的区域让派发通过。对照识别需要在
当前画面找到可编辑的框和光标；空白（包括回复后无占位文字）与草稿分别呈现。
运行和权限面板可能会暂时隐藏输入框，不影响识别明确的状态证据。
Codex 授权界面中的选中项上下移动，不改变「等人」状态。

以下是本地回环模型的可重复检查，不读取真实模型账号，也不接触业务会话。
OpenCode 用独立服务，避免去连接或改动用户现有服务。导出的原文仅为临时测试内容，
不要用此参数采集用户真实终端；Rust 使用同一条侧栏预测路径回放检查。

    python3 scripts/test_forge_terminal_state_native_lifecycle.py codex opencode --shadow-replay target/forge-shadow-closed-loop.json
    FORGE_SHADOW_FIXTURE_FRAMES="$PWD/target/forge-shadow-closed-loop.json" cargo test -p forge-app agent_shadow

选择只允许一次的测试命令后，必须看到实际工具回执再确认恢复运行；
收不到确凿的原生画面时本轮标记不完整，而非用模型结果补真值。
Grok 的原生状态仍走 OSC。对照识别亦能从圆角框、提示符和可见光标共同识别当前输入；
同一种形状可迁移到未识别过的 Agent。没有框或光标时不判可输入。此结果仅作 UI 提示。

### 状态、输入框与可编辑权重

主要状态继续由原生事件优先决定；对照开启时，有原生事件就不再显示一条可能相反的 ML
运行状态，但仍独立显示明确的 Draft。没有原生事件时，先匹配完整的运行或等待提示，
最后才参考权重。空框现在只显示 Input empty，不等于空闲或可派发。

试验可显式设置 FORGE_AGENT_SHADOW_WEIGHTS 为一份 JSON 权重文件（从
crates/forge-app/src/agent_shadow_weights.json 复制）。模型在进程中只加载一次，
改权重后重新启动试验进程即可，不用重新编译。超限、格式错误、类别和特征顺序变化，
或权重绝对值超过 16 时都回退到内置参数。原生事件、明确界面证据、派发和审批
不受这份权重文件控制。未设置时仍用默认模型。
对照栏中的 Screen Run / Screen Wait 来自明确画面证据；ML Run / ML Wait 来自模型猜测。

测试画面识别时用 FORGE_AGENT_SHADOW=compare。保留第一行原生状态，第二行独立显示
画面判断，即使两边不一致。Screen 表示明确画面证据；ML ? 表示没有足够证据；
Empty 和 Draft 只是输入框证据。FORGE_AGENT_SHADOW=1 或 fallback 则在有原生状态时
省掉重复的第二种状态判断；不设置仍关闭。两种模式不改变派发或审批。

### 当前默认：规则状态机，不运行模型

原生事件优先。没有原生事件时，明确的当前交互面板优先于运行提示，运行优先于
空闲提示。审批与多选统一呈现 Waiting。确认面板消失不能凭看见输入框就报
Idle：先显示 Unknown，等后续运行或原生状态。Draft 与 Input empty 单独呈现。

不设置 FORGE_AGENT_SHADOW 即使用纯规则；旧值 1 / fallback 也使用纯规则。
compare 保留独立的画面规则对照（Screen Run / Screen Wait / Screen ?），
不执行 ML，不给自动输入、授权或完成判定放行。旧权重及模型留作离线实验，
FORGE_AGENT_SHADOW_WEIGHTS 不是当前运行模式的控制入口。
