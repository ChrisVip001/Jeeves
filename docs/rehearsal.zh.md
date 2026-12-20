# 本地演练

[English](rehearsal.md) · **简体中文** · [文档](README.zh.md) · [评测指南](evaluation.zh.md)

以下演练使用脚本模型、本地账户和模拟设备证据，无需厂商凭据。请在 macOS 或 Linux 上准备 Rust 1.100 及以上版本、Git 和 Bash。首次构建需要下载依赖。每节都从仓库根目录开始。

## 将调用与结果配对

```sh
cargo run --locked -p jeeves-kernel --example minimal
```

[库存示例](../examples/minimal.rs)会打印 `84 units`。查看 `Snapshot::dispatch` 可以看到，环境故意按相反顺序交回两条结果。内核按原始调用配对后才交给模型。可以在临时副本中试着返回两个相同的 ID，观察[内核](../engine/kernel/src/loop.rs)怎样处理不完整的证据。

## 核对历史与交付

```sh
just check-harness
cargo test --locked -p jeeves --test workbench an_answer_is_not_a_check
cargo test --locked -p jeeves --test workbench no_text_and_lost_snapshots
```

在 `evals/capabilities/.runs/latest/summary.json` 查看第九次请求是否仍然保留早期回执，以及超限后有没有重复执行。五个产物用例同时核对预期内容、额外文件和验证过期。另两项测试检查失败命令、空白回复与快照丢失。以上命令无需厂商凭据。

## 中断一条命令

```sh
cargo test --locked -p jeeves --test workbench uncertain_interrupt_requires_review_across_restart
cargo test --locked -p jeeves --test workbench one_bash_schema_accepts_multiple_calls_in_one_decision
cargo test --locked -p jeeves-cli --test workbench
```

请确认每个过滤条件都选中了测试。[宿主测试](../jeeves/tests/workbench.rs)覆盖命令结果未确认时重启，以及一条回复发起多次调用。[命令行测试](../clients/cli/tests/workbench.rs)在临时工作区启动本机服务，需要允许本机回环通信。命令中断前可能已经改写了文件，恢复或重试前应先核对。

## 给提醒改期

打开工作台的「跟进」，新建一次提醒。记下初始时间，再改到另一个时间。运行 `jeeves follow`，核对同一 ID 的 `revision` 和 `due_at` 已更新。让本机服务运行至到期。再次查看时应有一条检查记录。刷新页面或重启服务也不会重复投递。

用 `cargo test --locked -p jeeves --lib pause_and_acknowledge_do_not_lose_or_repost_notices` 验证暂停、改期和回执。

## 检验设备回执

```sh
cargo test --locked -p jeeves-physical --test handoff
cargo test --locked -p jeeves-physical --test lockout
```

[回执测试](../environments/physical/tests/handoff.rs)检查证据冲突、任务范围不匹配等情况。[硬件锁定测试](../environments/physical/tests/lockout.rs)确认即使审核记录完整，也不能启用真实硬件。当前项目没有可接通实机的驱动。

## 检查整个工作区

按[贡献指南](../CONTRIBUTING.zh.md)安装开发工具。依赖已缓存后，在本机运行以下检查。

```sh
just check
just smoke-native
just rehearse
python3 -B evals/cross-agent/bench.py validate
```

`smoke-native` 用 Cargo 离线检查本机 Bash 的输出预览、命令取消、凭据处理和日志写入失败。界面验证见[浏览器检查](evaluation.zh.md#检查交互界面)。要实际连接厂商，请阅读[本机运行指南](local-execution.zh.md)。
