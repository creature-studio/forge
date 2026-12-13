# Forge 终端状态观察器 · 可运行原型

本地跑 3 类增量 softmax（11 个数值特征、33 个权重），置信不足或线索冲突时显示 `unknown`。没有 Python 第三方依赖，也不调用外部模型。`idle` 只是显示提示，不代表终端可安全接管，不代表没有未提交草稿，更不代表任务完成。

## 直接试

```sh
cd ~/tools/forge
./target/debug/forge session list
python3 scripts/forge_terminal_state.py watch <会话ID> --count 30
```

默认每秒只读一次，短暂跳变需连续两次一致才展示。`--all-samples` 会输出每次预测用于对照。原型只有独立观察命令，不接入 Forge 侧栏，不参与发送、取消或审批。会话关闭、无法读取时回到 `unknown`。

## 更新候选模型

从已核实的界面获取一次快照并标注。不要把模型预测作为标签。下例是操作示例，不意味着当前会话一定 `blocked`：

```sh
./target/debug/forge session capture <会话ID> | \
  python3 scripts/forge_terminal_state.py update --label blocked \
    --source manual_verified --candidate target/forge-terminal-candidate.json
```

也可用 `features` 子命令把快照化成数值向量，不输出文字。训练数据收集器在确实拿到匹配原生事件或人工标注后给这一行补上 `label` 和 `source`；写给 `learn-stream --candidate <文件>`。带连续标签的流自动按样本更新，分块落盘，报告每条样本学习前的统计；候选不自动替换当前模型，也不让 UI 因训练立即抖动。

只在内存保留最近两个裁剪画面用于计算，模型和候选只保存数值。预置模型用可复现的合成会话训练、按场景族留出验证。合成结果不是生产准确率；真实会话目前只做只读冒烟，缺少可靠标签的画面保留未知。

复现预置训练：`python3 scripts/train_forge_terminal_state.py`。测试：`python3 scripts/test_forge_terminal_state.py`。

### 扩充后的独立测试集

`python3 scripts/benchmark_forge_terminal_state.py --out target/forge-state-holdout-report.json`
复现 28 个不参与训练的场景，每个覆盖 5 种版面扰动。终端寂静、旧提示符、
未发送草稿、退出画面、审批以及登录都是独立测试场景。结果同时报告正确数、
已知状态的弃权、漏掉阻塞和误判空闲；同一场景的变体不算独立用户会话。

对照里的「裁掉尾部空白」是候选取样策略，不是已经启用的行为。它能捞回
部分被空白遮住的提示，但也可能放大历史内容造成的误判；比较通过后再考虑启用。

真会话另跑 `python3 scripts/test_forge_terminal_state_live.py --export-features target/forge-state-native-holdout.jsonl`。
使用临时 Agy、Codex，Agy 试发一条测试提示但不批准任何命令。输出只包含
数值特征、场景和已核实预期，无会话 ID 或终端文字。可用
`benchmark_forge_terminal_state.py --native <JSONL>` 单独评分，不把这组数据混入训练。
