# 安全说明

[English](SECURITY.md) | 简体中文

每个 Runtime 管理自己的任务库、工作区和配置的凭据。宿主可以是个人电脑、自托管服务器或按用户隔离的托管环境。模型请求和已获授权的连接器操作可能跨越宿主边界。

## 凭证处理

* 模型 profile 通过 `key_source=env:VAR` 仅读取指定的环境变量，不复制其值。已存储的凭据走所选存储后端；自动模式优先使用系统钥匙串，文件回退为 `<home>/secrets.json`（0600，明文）。key 不进协议载荷、
  不进 state.db、不进日志；响应里只带 key 所在位置的指针。缺 key 的报错会说明去哪领、加到哪个变量。
* MCP OAuth token 落 `<home>/mcp-auth/<server>.json`：写入时先写临时
  文件、chmod 0600、再原子改名——秘密从不短暂地世界可读，中断也不会
  留下半个文件。
* `mcp.json` 里的 `auth_env` 存的是环境变量**名字**，不是值——配置文件
  迟早会被贴进 issue。

## 工具能力边界

* `send_message` **只写 outbox 草稿**，代码路径上不存在发送能力。
* gather 图**结构性无工具**：唯一的模型调用不带 tools 参数——模型手里
  没有可用来发送、合并、创建任何东西的 schema。"只提议，绝不行动"
  是结构保证。
* `github` 类外部读取（gather 的 scan）走 `gh` CLI 的用户自有凭证，
  与模型可见的工具开关互相独立。

## 执行命令（runtime.exec_enabled）

`run_command` 是全项目权限最高的一件事，所以它**默认关着**，而且有三道闸门：

1. **硬拒名单**（`jeeves-tools/src/exec.rs`）—— 灾难性的命令（`sudo`、
   `mkfs`、`dd`、fork 炸弹、把下载内容直接交给 shell）无论怎么配都不执行。
   这一道不可配置：一个能被关掉的保险丝不是保险丝。
2. **放行表** —— `runtime.exec_allow` 里没有能匹配上的规则就不跑。空表 =
   什么都不许跑；默认拒绝，绝不是默认允许。
3. **沙箱** —— 命令跑在 macOS `sandbox-exec` / Linux `bubblewrap` 里，
   写权限被限制在工作目录、临时目录与显式列出的额外根。Jeeves 的 home **不可写**：
   里面是控制面（`settings.json` 就是上面那张放行表）；额外可写根若指向 home、
   它的祖先或某个控制面条目，会被丢弃。**沙箱不可用就拒绝执行** —— 绝不「为了跑通」在沙箱之外执行命令。

沙箱同时切断网络：里面的命令默认**离线**，除非显式设 `runtime.exec_network=1`；
额外可写根用 `runtime.exec_writable_roots` 放开（每一条都必须是已存在的绝对目录）。

`runtime.approval=on-request` 时，放行表那一关从「墙」变成「问一句」：没匹配上的
命令发一条 `approvalRequested` 然后**等**（默认 120 秒）。**没人答就不跑** ——
超时、连接断了、答得太晚、根本没人听着，一律算拒绝。硬拒名单与沙箱**批不掉**：
只有放行表那一关可以商量。

如实写下的已知边界：硬拒名单是**子串匹配**，花哨的绕法能绕过去（真正的防线是
放行表与沙箱）；「记住这条命令」记的是原样那条命令行、不带通配符；策略只在
启动时读一次。完整清单（每条都指出该打开哪个文件）见
[docs/limitations.zh.md](docs/limitations.zh.md)。

## 输入与路径

* 技能名强制小写 slug（create_skill），`install` 校验 frontmatter——
  路径穿越在写入前被拒。
* FTS5 查询串由 `to_match_expr` 构造：逐词加引号，模型输入里的
  `*` / `"` / `:` 不会变成检索语法。
* MCP 工具名映射到 `^[a-zA-Z0-9_-]{1,64}$`，且回给服务器的永远是
  原名——改名只影响模型怎么称呼它，不影响派发。

## OAuth

* 授权码流程带 PKCE（S256）与 state 校验，伪造回调拒绝换 token。
* 动态注册的 client_info 与 token 分文件存、0600。
* app-server 启动时缺 token 只警告并跳过该 MCP 服务器——**绝不擅自
  弹浏览器**；登录只发生在用户显式执行 `jeeves mcp login` 时。

## 网关

账号网关把第一方登录会话绑定到一个 Runtime。账号会话、Runtime Bearer 和设备审批授权各有独立的生命周期。部署、加密密钥与会话撤销见[账号网关手册](products/agent-server/control-plane/README.zh.md)。

* 飞书：白名单（`LARK_ALLOW`）不设时任何人可用——
  文档与启动行为都会明确提示这一点。
* Telegram：不设 `TELEGRAM_ALLOW` 时任何人都可与 bot 对话。
* 每个网关会话 id 从平台身份派生，会话之间历史互不可见。

## 失败开放的安全含义

本地记忆检索失败或超时时，回合在没有检索上下文的情况下继续。工具权限与审批仍然生效。
