# 本地演练

[English](rehearsal.md) · **简体中文** · [文档](README.zh.md) · [评测指南](evaluation.zh.md)

以下演练使用脚本模型、本地账户和模拟设备证据，无需厂商凭据。请在 macOS 或 Linux 上准备 Rust 1.100 及以上版本、Git 和 Bash。首次构建需要下载依赖。每节都从仓库根目录开始。

## 将调用与结果配对

```sh
cargo run --locked -p agent-kernel --example minimal
```

[库存示例](../examples/minimal.rs)会打印 `84 units`。查看 `Snapshot::dispatch` 可以看到，环境故意按相反顺序交回两条结果。内核按原始调用配对后才交给模型。可以在临时副本中试着返回两个相同的 ID，观察[内核](../kernel/src/loop.rs)怎样处理不完整的证据。

## 核对历史与交付

```sh
just check-harness
cargo test --locked -p agent-local --test general an_answer_is_not_a_check
cargo test --locked -p agent-local --test general no_text_and_lost_snapshots
```

在 `evals/capabilities/.runs/latest/summary.json` 查看第九次请求是否仍然保留早期回执，以及超限后有没有重复执行。五个产物用例同时核对预期内容、额外文件和验证过期。另两项测试检查失败命令、空白回复与快照丢失。以上命令无需厂商凭据。

## 中断一条命令

```sh
cargo test --locked -p agent-local --test general uncertain_interrupt_requires_review_across_restart
cargo test --locked -p agent-local --test general one_bash_schema_accepts_multiple_calls_in_one_decision
cargo test --locked -p agent-cli --test general
```

请确认每个过滤条件都选中了测试。[宿主测试](../hosts/local/tests/general.rs)覆盖命令结果未确认时重启，以及一条回复发起多次调用。[命令行测试](../clients/cli/tests/general.rs)在临时工作区启动本机服务，需要允许本机回环通信。命令中断前可能已经改写了文件，恢复或重试前应先核对。

## 给提醒改期

```sh
cargo build --locked -p agent-cli --bin agent-personal
p=target/debug/agent-personal
account="$(mktemp -d)/account.json"
"$p" init "$account"
"$p" remind "$account" note "审阅补丁" request 6 3
"$p" reschedule "$account" note 1 8 4
"$p" next "$account"
"$p" tick "$account" 8
"$p" tick "$account" 8
```

时间以 UTC 分钟数推进。提醒最初定在第 6 分钟。第 4 分钟时，带上版本号 1，把它改到第 8 分钟。`next` 应输出 `8`。最后两次输出的收件箱都只有**一条**提醒，版本为 **2**。本地回执只确认写入了这个账户文件，不会向外发送消息。账户文件与同名锁文件需要一起保管。

## 检验设备回执

```sh
cargo test --locked -p agent-robot --test receipt
cargo test --locked -p agent-physical --test lockout
```

[回执测试](../agents/robot/tests/receipt.rs)检查证据冲突、任务范围不匹配等情况。[硬件锁定测试](../environments/physical/tests/lockout.rs)确认即使审核记录完整，也不能启用真实硬件。当前项目没有可接通实机的驱动。

## 检查整个工作区

按[贡献指南](../CONTRIBUTING.zh.md)安装开发工具。依赖已缓存后，在本机运行以下检查。

```sh
just check
just smoke-native
just rehearse
python3 -B evals/cross-agent/bench.py validate
```

`smoke-native` 用 Cargo 离线检查本机 Bash 的输出预览、命令取消、凭据处理和日志写入失败。界面验证见[浏览器检查](evaluation.zh.md#检查交互界面)。要实际连接厂商，请阅读[本机运行指南](local-execution.zh.md)。
