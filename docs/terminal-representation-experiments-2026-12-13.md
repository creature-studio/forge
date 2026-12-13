# Forge 终端状态表示学习实验（2026-12-13）

## 结论摘要

本轮先提交了已有 Agent 状态识别实现（38a4ee6），随后在独立回放数据上比较了原始屏幕、人工特征、混合特征，以及三种无标签表示预训练。

**当前结论：暂不替换现有的 Screen Sequence + Temporal 候选。** 三种自监督预训练在这批数据上均未超过直接监督训练；当前离线 Sequence/Combined 候选仍有最好的等待状态精度与误报控制。

这轮实验完全离线，不改变 Forge 当前运行时默认行为。docs/terminal-state-classifier-v2.md 记录的当前默认仍是规则状态机。

## 数据划分

| 集合 | 帧数 | Session | 类别（Idle / Working / Approval） | 用途 |
| --- | ---: | ---: | ---: | --- |
| Train | 2,736 | 226 | 955 / 1,284 / 497 | 训练；Droid 文件排除 |
| Validation | 104 | 8 | 27 / 69 / 8 | Codex、OpenCode、Gemini、Claude、AGY |
| Droid v2 stress | 4,925 | 1,225 | 1,415 / 2,429 / 1,081 | 未参与训练的合成二选一菜单 |
| Droid v3 stress | 4,725 | 1,105 | 1,415 / 2,289 / 1,021 | 第二版合成菜单压力集 |
| Grok stress | 55 | 17 | 34 / 21 / 0 | Grok 回放 |
| Unseen menu stress | 4,125 | 745 | 1,415 / 1,869 / 841 | 未见合成菜单 |

训练集类别权重按来源、Session 和类别做平衡。训练数据中 Droid 文件数量为 0，脚本也会检查这一约束。

验证集只有 8 个 Session、8 个 Waiting 帧，适合发现明显差异，不足以证明真实生产准确率达到 99%。Droid v2/v3 和 unseen menu 是合成回放；Droid 样本显示的是 “Choose an action / Yes / No” 风格菜单，不是实机捕获的完整 Droid Ask User 会话。因此本轮不能宣称已经验证了真实 Droid Ask User 泛化。

各集合终端尺寸分布也不同：训练集 205 种尺寸，验证集 6 种，Droid v2 508 种，Droid v3 463 种，未见菜单 323 种。压力集的尺寸变化主要来自合成生成，不能等同于真实终端分布。

## 对照方案

| 方案 | 表示 / 输入 | 训练方式 | 参数量 |
| --- | --- | --- | ---: |
| A Raw | 1,024 维位置感知 UTF-8 byte-trigram 哈希 | 监督 MLP | 32,899 |
| B Manual | 当前 80 维人工辅助特征 | 监督 MLP | 2,019 |
| C Hybrid | Raw + Manual | 监督 MLP | 35,459 |
| C2 Existing transfer | 现有 Screen MLP 的 16 维隐藏层 + Manual | 冻结特征后监督 MLP | 133,524 |
| D0 Masked Modeling | Raw → 32 维编码器 | 随机遮蔽特征并重建，再监督微调 | 36,515 |
| D1 Temporal Contrastive | Raw → 32 维编码器 | 同帧增强及同 Session 相邻帧对比，再监督微调 | 36,515 |
| D2 Future Latent | EMA target encoder + future predictor | 预测下一帧 latent，再监督微调 | 41,699 |

A/B/C/D0/D1/D2 的预训练或监督训练不读取 Droid 压力集标签。所有监督分类器使用 60 epochs，Masked/Contrastive 使用 24 epochs，Future Latent 使用 60 epochs；每个方案使用 3 个随机种子（7、17、29）。

D0/D1/D2 是 NumPy 轻量实验，分别借鉴 Masked Modeling、TS2Vec 式时序对比和 JEPA 式未来 latent 预测，不是对应论文的完整复现。C2 是已有 Screen MLP 的迁移参考，不是严格的零 Droid 历史基线；仓库实验记录包含此前 Droid 1.33.0 的专项校准。

所有新分类器与回放基线使用同一 0.65 置信度阈值；低于阈值记为 Unknown，并在准确率中计为错误。

## 准确率

下表为三个随机种子的平均准确率（括号为种子间标准差）。

| 方案 | Validation | Droid v2 | Droid v3 | Unseen menu |
| --- | ---: | ---: | ---: | ---: |
| A Raw | 62.5% ± 1.6 | 83.9% ± 0.1 | 83.4% ± 0.1 | 81.7% ± 0.1 |
| B Manual | 57.7% ± 4.7 | 66.6% ± 1.9 | 68.5% ± 1.8 | 75.5% ± 1.1 |
| C Hybrid | 59.6% ± 2.1 | 77.2% ± 0.7 | 80.4% ± 1.2 | 86.6% ± 0.8 |
| C2 Existing transfer | 94.2% ± 4.1 | 89.4% ± 0.7 | 89.1% ± 0.7 | 88.1% ± 0.9 |
| D0 Masked | 53.2% ± 7.0 | 71.8% ± 0.9 | 73.7% ± 0.7 | 80.6% ± 0.3 |
| D1 Contrastive | 54.8% ± 10.3 | 68.3% ± 2.0 | 70.2% ± 2.0 | 77.4% ± 1.8 |
| D2 Future Latent | 57.7% ± 2.1 | 68.1% ± 2.4 | 70.1% ± 2.2 | 77.5% ± 1.5 |

现有离线回放基线：

| 方案 | Validation | Droid v2 | Droid v3 | Unseen menu |
| --- | ---: | ---: | ---: | ---: |
| Screen MLP 单帧 | 95.2% | 83.9% | 83.7% | 82.8% |
| Screen baseline | 94.2% | 74.0% | 73.4% | 71.1% |
| Screen Sequence | 100% | 93.3% | 93.3% | 93.0% |
| Sequence + Temporal Combined | 100% | 94.2% | 94.2% | 94.1% |

C2 的结果明显高于从头训练的 A/B/C/D，但它复用了已有 Screen MLP 权重，且历史实验有 Droid 专项校准，所以只作为迁移上限参考。它不应被当作“完全没有见过 Droid”的公平对照。

## Waiting 误报与漏报

Droid v2 压力集的平均结果：

| 方案 | Waiting Precision | Waiting Recall | False positives / 1,000 frames |
| --- | ---: | ---: | ---: |
| A Raw | 91.3% | 67.7% | 14.2 |
| B Manual | 53.5% | 82.6% | 157.7 |
| C Hybrid | 58.0% | 92.1% | 146.1 |
| C2 Existing transfer | 81.9% | 93.9% | 46.3 |
| D0 Masked | 55.9% | 92.1% | 159.3 |
| D1 Contrastive | 53.6% | 81.5% | 154.5 |
| D2 Future Latent | 72.2% | 80.5% | 67.3 |
| Screen Sequence | 98.6% | 89.5% | 2.84 |
| Sequence + Temporal | 98.6% | 89.5% | 2.84 |

这说明只看总体准确率会掩盖问题：

- A Raw 相对保守，Waiting 精度较高，但漏掉约三分之一的审批帧。
- B/C/D0/D1 倾向于更积极地报 Waiting，召回率上升的同时误报明显增加。
- D2 的误报少于 B/C/D0/D1，但 Waiting 召回仍只有约 80.5%，且等待起始检测延迟较长。
- 现有 Sequence/Combined 候选在这批合成压力数据上的 Waiting 精度和误报控制明显更好，但召回仍约 89.5%，离 99% 目标还有距离。

## 状态切换与推理耗时

状态切换延迟按每个 Session 中真实标签发生变化的时刻开始计时，计算首次正确识别目标状态的延迟。D2 在 Droid v2/v3 与 unseen menu 上的 Waiting onset 延迟中位数约 106.7 ms、P95 约 320 ms；其他模型在这些回放中的 Waiting onset P50 为 0 ms。由于样本以离散回放帧为单位，这些数字应理解为回放采样粒度内的延迟，不是实际交互端到端延迟。

Release 回放中，现有 Rust Sequence/Temporal 阶段耗时：

| 集合 | Sequence P50 / P95 | Temporal P50 / P95 | Rows extraction P50 / P95 |
| --- | ---: | ---: | ---: |
| Droid v2 | 33.64 / 49.62 μs | 11.25 / 17.64 μs | 6.93 / 11.38 μs |
| Droid v3 | 33.86 / 49.34 μs | 11.37 / 17.71 μs | 7.00 / 11.46 μs |
| Unseen menu | 34.80 / 49.67 μs | 11.62 / 17.74 μs | 7.27 / 11.47 μs |

现有 Sequence + Temporal 权重合计约 13,829 个数值参数（screen_sequence.json 1,444 + temporal_mlp.json 12,385）。本轮从头训练的 A/D 方案约 32.9k–41.7k 参数；C2 迁移方案约 133.5k 参数。

新分类器另做了 NumPy batch-1 前向微基准，约 9.8–12.1 μs/frame，但它不包含终端解析与特征提取，不能与上面的 Rust Release 耗时直接比较。

## 结论与后续

1. **不建议用 D0/D1/D2 替换现有方案。** 三种自监督代理实验在当前数据规模和表示方式下均没有带来收益。
2. **人工特征单独使用不够。** B 的 Waiting 误报很高；C 能改善未见菜单准确率，但在 Droid v2 上 Waiting 误报仍高。
3. **Raw 比 Manual 更稳，但跨 Agent 泛化不足。** Gemini/Claude 的小样本验证上，A/B/C/D 的表现明显弱于迁移参考和现有 Sequence 候选。
4. **当前离线最佳仍是 Sequence + Temporal。** 它在合成压力集约 94% 准确率、约 98.5% Waiting Precision，但 Waiting Recall 只有约 89.5%，不能声称已达到 99%。
5. 下一轮最有价值的不是继续扩大模型，而是补充真实、独立、人工核验的会话，特别是实机 Droid Ask User、Gemini/Claude 的 Waiting/Approval、取消后恢复和长时间运行样本；然后做按 Agent/版本/Session 留出的盲测。

## 复现

需要已有的本地回放夹具和 target/repr-*.jsonl 导出文件（这些数据文件不随仓库提交）。导出通过 ignored Rust replay test 完成，FORGE_SEQUENCE_RAW=1 才会把屏幕文本写入 JSON 输出。运行训练比较：

    OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 \
    python3 scripts/experiment_terminal_repr.py \
      --seeds 7 17 29 \
      --epochs 60 \
      --pretrain-epochs 24 \
      --masked-epochs 24 \
      --predictor-epochs 60 \
      --rust-profile debug \
      --report target/terminal-repr-experiment-report-v2.json

完整机器可读结果保存在本机 target/terminal-repr-experiment-report-v2.json，不提交原始终端画面或大体积回放日志。
