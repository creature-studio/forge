# Forge 派发状态机（终端版第一阶段已实现）

## 共享任务目录

新 Worker 可从持久化编排会话直接派工，例如
`forge agent run --profile codex --task-id review-1 --message "审查本次改动"`。
默认启用文件回报和唤醒。共享任务先用下方命令初始化，再加 `--team research`。
省略任务 ID 时每次生成新 ID。要防止重复创建，请显式提供稳定的 ID。

创建后登记为 `waiting_ready`。默认等待 30 秒，可用 `--seconds` 调整。
仅在连续两帧识别到相同的空输入框且新会话尚未收到输入时提交。
等待超时保留 Worker，检查回执中的 `worker_id`、`task_id` 和 `input`。
提交时画面或输入已变则记录 `not_sent`，丢失回执则记录 `delivery_unknown`。
创建与登记之间异常退出可能留下未绑定任务的 Worker，先检查会话列表。

只需启动并检查环境时，用 `forge agent start --profile codex`，读取
`worker_id` 和 `ready`。此命令不会登记任务，后续使用已有会话派工流程。

如果 `run` 收到 OSC 7501 阻塞状态或识别到活动交互面板，会提前返回
`agent_blocked`，在账本中保留原因。未识别的界面可能等到 `ready_timeout`。
用户在原 Worker 完成登录、目录信任或其他决定后，原编排者可执行
`forge agent resume review-1`。恢复只针对仍未投递的原任务，重新采样
输入版本，检查稳定空输入框，保存投递意图并尝试一次。恢复期间又有输入
会停止投递。显式 `agent block` 仍需核实后先执行 `agent unblock`。
已入队、投递未知、已取消或已结束的任务不能通过此命令重发。

在持久化 Forge 会话中，Leader 为同一个目标创建一次目录。名称使用 1 到 64 位英文字母、数字、连字符或下划线。已存在的目录不会被覆盖。继续之前的工作时直接读取原目录。

```sh
forge agent init-task research --brief "比较各家公开定价。按月付和年付分列，附来源和日期。"
```

Leader 维护 `.forge/tasks/research/CONTEXT.md`，需要时再写同目录的 `PLAN.md` 和 `DECISIONS.md`。确认 Worker 就绪且输入框为空后派工。

```sh
forge session send WORKER_ID --task-id research-a --team research --wake --confirm-ready --message "核实 A 的定价"
```

同一目标复用 `--team`，每次新派工使用全新的 `--task-id`。草稿和确认投递的参数保持一致。`--team` 自带文件回报，并在确认投递时把 CONTEXT.md 作为首份快照。可用 `--context` 再带最多五份资料，每份不超过 64 KiB。修改原文只影响后续派工。进行中的决策通过下节的 reply 送达。

每次尝试在 `.forge/tasks/research/results/report-…/` 独立保存快照、清单、findings.md、report.json 和决定文件。通过 `forge agent results` 的 findings 找到成果。核验后由 Leader 更新共识。文档可供后续会话阅读，任务的回复和确认权限仍绑定原会话。

Forge 在创建共享任务或分配文件回报目录时，只在 `.forge/.gitignore` 中补齐 `/tasks/` 和 `/dispatch-outbox/`，保留已有内容。项目根目录的忽略规则保持不变，`.forge/ORCHESTRATION.md` 仍可提交。旧版留下的子目录忽略文件不会自动删除。Git 已跟踪的文件不受新规则影响。需要提交的正式成果放在任务目录以外。

## 双向决策与唤醒

自动唤醒要求 Unix Runtime 提供 Agent wake，可用 `forge runtime status` 检查。宿主不支持唤醒时，`session send --wake` 在登记任务、创建结果目录和发送消息之前直接失败。Leader 应报告错误并停止派工。成功回执中的 `wake` 表示任务已启用提醒，不保证终端已接收提醒。

Agent 侧栏每两秒读取当前工作区已入账、未确认且未取消的报告。Leader 显示待处理数量，Worker 显示 Review、Question 或 Failed 和任务编号。折叠组用 ! 和数量提示。查看侧栏不会确认报告。回复问题或确认报告后，对应提示在下次刷新时消失。

宿主首次建立待处理索引时会扫描已有账本，后续只轮询进行中的任务和仍有未读报告的任务。请求取消后，侧栏和 `forge agent results` 都会隐藏该任务的待办，迟到的报告仍可通过 `forge agent result ID` 查看。文件答复需要工作区文件系统支持同目录硬链接。若目标文件内容冲突，原文件会保留。

1. Leader 确认目标终端就绪且无草稿后运行 `forge session send SESSION_ID --task-id T1 --wake --confirm-ready --message "调研定价并标明统计口径"`。若先创建草稿，两次都要带 `--wake`。可搭配 `--file-report` 和 `--context`。
2. Worker 在需要决策时执行 `forge agent report T1 --attempt 1 --status blocked --summary "月付和年付不一致，建议分列"` 并结束本轮。文件模式按原协议写 blocked 报告。
3. Leader 从 `forge agent results` 读取当前报告，使用该条的 sequence 执行 `forge agent reply T1 --sequence N --answer "分列并注明币种"`。回复消费这一版问题。同一问题接受相同答复的重试，拒绝冲突、取消后或被后续报告替代的答复。无需对已回复的问题再 ack。原生授权仍交由用户处理。
4. Worker 在原会话通过 `forge agent answer T1` 或 `forge agent inbox` 读取决定。文件模式按回复回执中的 decision_file 读取同一任务目录的版本化决定，随后递增报告 seq。按原协议提交成果，Leader 核对后再 ack。

宿主每两秒收取报告并合并同一会话的待办。仅在连续两次输入序号与屏幕版本一致、可见光标处匹配已知空输入框时尝试投递。入队前再次核对任务、工作区、输入序号与屏幕版本。提醒只含固定指引和标识，不把报告或答复正文直接粘贴进终端。取消不撤回已入队输入。

每版的 wake_claim 在入队前落盘，明确未入队才回退。若宿主在写入标记后异常退出，可能漏提醒。入队也不证明模型已处理。无法识别的布局、隐藏光标或忙碌状态可能一直没有提醒，此时从上述命令或原任务目录人工接续。不要重复派工。宿主只向原会话投递，不把旧任务迁移到新终端。

目标：把派发、回报和恢复的语义固定下来，PTY、ACP、Codex App Server 只是不同的传输和证据来源。首版不引入排程、DAG、多 Worker 同写或审批自动放行。不替换本地终端。第一阶段实现：本地任务账本、显式草稿/就绪确认、已知阻塞、投递回执与回执丢失、显式 Worker 回报、取消请求、断线后的状态查询。已接入部分原生界面的自动就绪检测。新建 Worker 幂等协议、重新绑定 Worker、ACP 和 Codex App Server 原生事件暂未接入。通用 PTY 不会自动观察自己的 Agent 回合。

## 1. 三个对象，不混状态

| 对象 | 最少持久字段 | 用途 |
| --- | --- | --- |
| Task | task_id、工作区身份、发起者、请求摘要、创建/更新时间、处理结果 | 用户要完成的事；默认不公开任务正文、不提取凭据 |
| Attempt | attempt_id、task_id、Worker/session/代次、transport、阶段、原生 turn ID（若有）、证据 | 一次实际投递；一个 Task 最多一个尚未安全结束的 Attempt |
| Worker | runtime 代次 + session_id、输入占用者、能力、当前可用性 | 说明现在能否输入；不是任务结果 |

工作区身份使用当前 Node 和规范化工作区路径。Worker/Turn 必须归属于已授权工作区。窗口焦点、终端进程是否存活、产品任务是否完成互不推导。

## 2. 投递阶段与可显示证据

| 阶段 | 进入条件 | 允许的下一步 |
| --- | --- | --- |
| `draft` 草稿 | 仅显式保存，零 PTY 字节、零原生 prompt | 用户发送 → `waiting_ready`；删除 → `cancelled` |
| `waiting_ready` 等待就绪 | 请求已落盘；目标已绑定或正在启动 | 已确认就绪且获得输入占用 → `submitting`；确定没发可取消 / 重新选择目标；启动超时仍然显示未发送 |
| `submitting` 正在提交 | 发送前先把发送意图、目标代次和 attempt_id 落盘 | 输入排队回执 → `queued`；原生受理 → `accepted`；已证明未发送 → `not_sent`；没回执且无法证明未发送 → `delivery_unknown` |
| `queued` 已入队 | PTY 写队列接收数据，尚不证明模型读取了 prompt | Worker 明确领任务或匹配的原生轮次出现 → `accepted`；可信报告可直接结束；无进一步证据则保留已入队 |
| `accepted` 已受理 | 同一任务/轮次被 Worker 明确领取或原生接口接受 | 真正开始证据 → `running`；同一轮结束或正式报告 → `finished`；进入取消处理或等人操作 |
| `running` 处理中 | 匹配到本轮开始、输出或执行事件 | 正式报告或原生结束 → `finished`；进入取消处理或等人操作 |
| `not_sent` 确认未发送 | 失败发生在入队之前，或底层明确拒绝且保证零投递 | 用户重试可创建新 Attempt，Task ID 不变；可取消 |
| `delivery_unknown` 投递未知 | 发送操作可能执行过但回执丢失、无法对账 | 只查回执、原生轮次、Worker 报告或人工对账；不自动重发，不自动换 Worker |
| `finished` 有结论 | 只接受匹配当前 Attempt 的报告、原生结果或确认的中断 | 记录结论和证据；另起一次尝试需显式操作且满足可重试条件 |

所有非终态推进都要允许乱序事件直接命中更有力的阶段。例如先收到 Worker 报告，不必伪造 `accepted` 和 `running` 两条事件。

### 等人操作是阻塞原因，不要做成终态

保存 `blocked_reason`、来源、当前阶段、是否已投递、可以继续的动作。原因至少包括登录、目录信任、权限审批、用户回答、Worker 忙、已有草稿、键盘占用和连接中断。清除条件来自对应来源；批准一次不变成以后都允许。超时只结束本次 `wait`，不改任务状态。若 Agent 发了一条“我卡住了”的报告，记为等待明确后续选择，不把它当成功；允许后续新报告，不覆盖原证据。

### `finished` 要带结论，不设一个笼统的 Done

- `response_returned`：原生轮次正常结束并带可用输出。回答问题可展示为「已回复」；不能由此推出代码已改好、测试也通过。
- `ready_for_review`：Worker 明确交付结果，附摘要或证据。可验收工作不能直接标为用户已验收。
- `failed`：明确的运行失败、拒绝、额度问题等，保留原因。若 Worker 消失而副作用不明，显示「中断，结果未确认」，不是「肯定没执行」。
- `cancelled`：只在发送前确认取消，或原生明确取消/终止并对上本轮时显示。另标可能已产生的副作用，取消不等于回滚。

## 3. 幂等、并发、恢复

1. `task_id` 带请求指纹；先校验调用者和工作区，再查询或返回原结果；同 ID 同请求读现状，不再次产生副作用；同 ID 不同请求明确报冲突。`attempt_id` 用于标识一次真实尝试。创建 Worker 也要有请求 ID：创建回执丢失先查登记，不能创建第二个。
2. 持久化顺序：先登记 Task → 申请该 Worker 的独占输入占用 → 持久标记 `submitting` → 交给传输 → 补回执。同一个 Worker 只承接一个尚未安全结束的派发，即便短时输入占用已释放也不能叠加第二个任务；按当前会话代次检查，手动输入/已有草稿优先阻塞自动发送。无法对账的旧 Attempt 只阻塞对应 Worker，不锁整个工作区。不要仅凭 PTY 文件锁宣称键盘已空闲。
3. 不能在本地存储和外部 Agent 之间承诺“恰好执行一次”。恢复时未跨出发送边界的可安全继续检查；卡在 `submitting` 且无可信回执的一律转 `delivery_unknown`，禁止后台重发。若适配器具备真正的幂等请求能力，也先查同一请求 ID，不生成新 ID 规避。人工对账应写证据，不改历史。
4. `cancel` 在发送前用原子状态变更阻止提交；发送后先记 `cancel_requested`，等原生确认。无逐轮取消的 PTY 不能伪装成支持：提供查看终端，或在明确确认后结束整个会话。已完成与取消发生竞争时，接受首个能证明本轮终止的事件；后来的矛盾证据保留并标记需核查。绝不因关闭界面自动取消任务。
5. 退出 UI 后保留原状态。重连同一代次只是补观察，不重新投递；服务重启、进程退出或新代次不可自动沿用旧 Worker ID。只有明确归属的历史轮次/报告能补证据；并行窗口看到同一任务记录，不各自派一次。
6. 记录一次转换的前置状态、证据来源、事件 ID 和版本；更新用原子条件写入并支持去重。实现时用一个本地任务账本作为真相，别把信箱状态和另一套运行状态双写成两个权威来源。第一阶段可以沿用信箱结构，变更记录模型时再明确迁移。

## 4. 适配器只提供有证据的能力

| 通道 | 就绪 | 投递证据 | 结束证据 |
| --- | --- | --- | --- |
| 通用 PTY | 可验证的输入占用 + 已就绪证据；否则人工确认或仅存草稿 | 最多知道排队；不得用屏幕快照或静默判断已受理 | Worker 按 task/attempt 回报；无回报就保留未确认 |
| ACP | 已初始化且已创建/恢复正确会话 | 对应 ACP 会话的已开始/受理证据 | 同一轮的结束原因和输出；不同协议版本用对应的结束信号 |
| Codex App Server | 对应 Thread 可接收新轮次 | `turn` 身份和原生受理事件 | 同一个 `turn` 的状态与结果；失败、中断不算成功 |

测试现状：Agy 已验证真实 ACP 回复和结束信号；OpenCode 只验证到会话创建，暂不默认走 ACP。PTY 读屏只作人可读诊断，不当平台通用事件。仅草稿模式对所有通道都保证未发送。

## 5. 开工前验收用例

1. 同一 ID 两个并发请求，仅发布/提交一次；同 ID 不同内容拒绝，原请求不变。
2. 在「落盘前／落盘未发／刚入队丢回执／受理后断线」分别注入故障，重连只对账，无重复提交。
3. 登录、审批、忙、已有草稿相互独立；输入不被覆盖；审批一次不扩权。
4. PTY 安静、退出码 0 或 `wait` 超时均不算完成；明确报告无需等下一次屏幕刷新。
5. 旧代次/错 Worker/错工作区/重复或乱序报告不能推进新 Attempt；正常晚到的同轮报告可恢复结果。
6. 发送前取消，保证零输入；发送后取消没有确认就仍显示待确认；取消和回复同时到达保留两份证据。
7. Agy 原生回合能区分回复、拒绝、取消；OpenCode 未完成回合验证前仅保留能力探测和 PTY 路径。


## 6. 通过工作区文件回报（本地持久终端）

- 同一次派发全程使用 `--task-id ID --file-report`；仍须先明确就绪，再加 `--confirm-ready`。草稿不分配回报目录，也不发送输入。
- Forge 为实际尝试分配独立的 `.forge/dispatch-outbox/report-…/report.json`，并把路径、任务 ID 和尝试号附到提示中。Worker 只写这个文件，无需访问 Forge runtime socket。JSON 需要 `task_id`、`attempt`、从 1 开始的 `seq`、`status`（`ready_for_review`、`blocked` 或 `failed`）和非空的 `summary`。保留报告正文可读路径，推荐用同目录临时文件原子替换。阻塞解除再回报须递增 `seq`。
- 新启动的 Forge runtime 后台收取已派发任务的报告，不扫描整个工作区；已有 runtime 则在新版 CLI 的结果查询和等待时接收。错任务、错尝试、重复序号及不匹配的文件不入账，不执行文件内容，也不自动提交任何 PTY 输入。
- 编排者通过 `forge agent results` 读未确认结果，通过 `forge agent ack ID --sequence N` 确认。确认的是报告版本，不是用户验收；不自动开启编排者的新一轮。报告文件是同一 OS 用户下的共享路径，不是安全隔离或身份签名。不要在其中放凭据或提交到版本库。


## 7. Forge 本地文件协同

跟踪派发时，`forge session send WORKER --task-id ID --file-report --context .forge/shared/BRIEF.md --confirm-ready --message "任务"` 可把明确选定的文档交给 Worker；`--context` 可重复，最多 6 个各 64 KiB 的 UTF-8 文件。Forge 在确认投递时逐字保存快照，`context.json` 列出原路径和快照文件，原文件后续编辑不会改掉已经派出的快照。草稿不做快照，也不发送。

带上下文的任务由 Worker 在本次尝试目录写 `findings.md`，列出发现、原始证据、排除方向和未决问题，再写 `report.json`。没有合格的发现文件，成功回报不入账；阻塞和失败不受此限制。编排者运行 `forge agent results` 可以拿到 findings 路径，将其作为下一次派发的 `--context`，不需要复制到对话，也不需要 Common Desk。文件只作为证据，不授予权限，不自动写回项目共识或唤醒 Agent。
