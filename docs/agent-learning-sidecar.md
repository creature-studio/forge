# Forge Agent 状态学习旁路

## 目标与隔离边界

学习流程是 Agent 状态识别主链路旁边的独立 Sidecar。它只观察终端帧、收集可监督样本和接收用户纠正，不参与主状态决策。

主链路仍然是现有的 Native OSC + Screen Rules。学习旁路的任何错误、队列拥塞、线程退出或磁盘写入失败，都不能改变主链路的状态、输入路由、权限审批、任务派发或生命周期。

## 使用方式

1. 在 Agent 侧栏中右键某个 Agent。
2. 选择 **Enable local learning**。
3. 正常使用 Agent。Forge 会在屏幕状态变化时异步采集样本。
4. 发现状态判断不对时，再次右键该 Agent，选择 **Correct latest state…**，选择实际状态：Idle、Working、Waiting、Done 或 Failed。
5. 暂时不想采集时，选择 **Pause local learning**。

采集默认关闭。启用状态保存在 Forge 用户目录的 `learning/config.json` 中，也可通过 `FORGE_AGENT_LEARNING=1` 在启动时显式启用。

## 数据流

- 屏幕采样发生在现有状态观察之后，不改变状态判断结果。
- 屏幕文本只在内存队列中短暂传递给后台线程。
- 后台线程使用现有 Screen MLP 的 8,192 维位置感知 byte-trigram 编码，只保存激活特征的稀疏索引。
- 不保存原始终端文本、命令、提示词或截图。
- Native OSC 帧可以带有 `native_osc` 标签来源；仅有屏幕规则判断的帧只记录 prediction，不把规则预测冒充人工真值。
- 用户纠正以独立 feedback 事件追加，导出时以用户纠正覆盖原生标签。
- 每个终端 Session 独立分组；同一状态持续期间最多每 500ms 采样一次，状态或原生标签发生变化时立即尝试采样。

## 非阻塞与故障隔离

- 采样通过容量为 32 的有界 `sync_channel` 使用 `try_send` 入队，不等待消费者。
- 队列满时丢弃该样本并计数，不反压终端线程。
- 文件创建、编码、JSONL 序列化、追加和轮转全部在 `forge-learning-writer` 后台线程中执行。
- 后台线程失败只记录 warning，不向主链路传播错误。
- 日志达到 64 MiB 后轮转为 `observations.1.jsonl`，保留一份旧日志。
- Unix 下学习目录权限为 0700，数据与配置文件权限为 0600。

## 数据位置

默认：

    ~/.forge/learning/config.json
    ~/.forge/learning/observations.jsonl
    ~/.forge/learning/observations.1.jsonl

若设置 `FORGE_HOME`，则使用该目录下的 `learning/`。

## 导出已标注样本

运行：

    python3 scripts/export_agent_learning.py

默认生成：

    target/agent-learning-labelled.jsonl

导出器合并 frame 与 feedback 事件，只导出有明确标签的帧；未标注帧会排除。用户反馈优先于 Native OSC 标签。

## 在 Forge 中手动训练

右键 Agent，选择 **Model training…**。菜单显示当前 profile、新增有效样本数、Session 数和当前首个未满足条件。每次打开时后台检查，可点 **Refresh progress** 重新检查。不同工作区中相同 profile 共用本地数据。暂停采集仍可训练已有数据。

- **Ready alerts (all)** 默认关闭，适用于本机 Forge 用户的所有 profile，设置保存在学习目录的 `ready-alerts` 文件。开启后启动时检查一次，之后在本进程成功写入学习日志后触发检查，间隔至少 60 秒。某个 profile 首次达标时，底栏提示 10 秒。同一次运行中，持续达标不会反复提示。其他进程新增的数据可手动刷新。
- **Train candidate** 仅在达标时可用。只有明确选择此项才启动训练。训练进程重新检查门槛，成功后显示候选模型的测试集 macro F1。菜单中的最近分数仅在本次运行中保留。候选文件留在本地，主链路保持原样。

检查需要 PATH 中的 Python 3.10+（Unix 使用 python3，Windows 使用 python），训练还需要该解释器可导入 NumPy。Forge 使用构建时内嵌的脚本，不执行打开的项目中的训练脚本。界面启动的训练通过学习目录下的文件锁互斥。命令行不参与该锁，请避免同时从命令行训练。

## 离线检查与候选训练

使用 Python 3.10+ 在仓库根目录执行以下命令。第一条只读检查所有 profile，每行输出一份 JSON。第二条需要 NumPy，将示例 profile 换成实际报告中的值。两条命令均可用 `--input` 指定 observations.jsonl，读取时自动合并同目录的轮转日志和反馈。请直接使用原始事件日志，导出文件不含未标注帧。

    python3 scripts/train_agent_learning.py
    python3 scripts/train_agent_learning.py --train agent:droid

### 数据质量

`agent_learning_dataset.py` 按 profile 统计有效特征、标注来源、Session 数和各类样本数。仅接受 schema 1、非空 Session、有效的非空稀疏索引和五种明确的 native_osc 或 user 标注。相同特征只计一次，跨样本标签冲突时整组隔离。同一 Session 和类别下，与上一条保留样本的 Jaccard 相似度达到 95% 的原生样本跳过，人工反馈保留。近似去重范围有限，跨 Session 仍可能有相似画面。

以下任一条件不满足时，报告在 `blockers` 中给出原因，训练命令以状态码 2 退出。

- 新增至少 300 个有效特征，来自当前日志中尚未计入历史候选的样本。
- 有效数据共覆盖至少 10 个 Session，每类至少 20 条，单一 Session 占比不超过 30%。
- 按 Session 分配训练、验证、测试集，尝试 256 次确定性划分，选择各类比例接近 70/15/15 且三组都覆盖全部类别的方案。

训练使用当前两份日志中所有通过筛选的样本。历史候选的 `used.json` 只保存特征指纹，不保存训练集。相同特征的纠正可改变下次训练标签，不重复增加触发计数。删除候选会影响计数。

### 复核与解读

`review` 优先列出特征冲突、记录预测与原生标签不一致、预测为 Waiting 或 Failed 的未标注帧。训练后 `uncertain` 从未标注帧中选出前两类分差小于 0.15 或最高分低于 0.6 的样本，按分差排序，同分优先稀缺类。两个清单各限 20 条。分数未经校准，仅供排序。日志无法还原历史画面，复核清单不会写入标签或弹窗，现有人工纠正仍只针对最新样本。

候选保存在日志同级的 `candidates/<profile 的 SHA-256>/candidate-*/` 下。独立 Python 进程以 L2 归一化的 8192 维二值向量训练 32 个 ReLU 隐藏单元和五分类输出，使用类别加权交叉熵，以验证集 macro F1 选轮次，最后只在测试集评估选定权重。成功后一次发布整个候选目录，包含 `weights.npz`、`report.json` 和 `used.json`。没有自动加载或替换入口。

混淆矩阵按 `labels_order` 排列，行为真值，列为预测，末列为缺失预测。每类报告支持数、精确率、召回率和 F1。`recorded_reference` 是测试帧当时记录的主链路判断，可能已使用同一 OSC 标签，不代表旧模型的独立盲测结果。现有三分类权重没有参与五分类比较。

划分仅保证单次训练内 Session 隔离。日志尚无可靠的 Agent 版本字段，revision 是终端修订号。跨轮次固定盲测集、版本隔离、真实运行评估、人工晋级和回滚仍待实现。此阶段不能据此判定可上线。

运行离线回归测试可用 `python3 scripts/test_agent_learning.py`。
