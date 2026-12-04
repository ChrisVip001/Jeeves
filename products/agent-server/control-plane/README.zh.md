# Jeeves 云端部署

公网 HTTPS 入口将流量发给 [Go 统一网关](../products/agent-server/gateway/README.zh.md)，同时部署私网中的 Go 控制面。Kubernetes 运行并隔离每个租户的 Rust Runtime，控制面计量套餐内模型用量。[架构](../docs/architecture.zh.md)

## 构建与安装

从仓库根目录构建三个镜像。

```bash
docker build -f gateway/Dockerfile -t jeeves-gateway .
docker build -f products/agent-server/control-plane/Dockerfile -t jeeves-control-plane .
docker build -t jeeves .
```

网关镜像含 Web 工作台。Runtime 镜像含渠道适配器及其 Node Runtime 客户端。

使用 [Kubernetes 示例](../products/agent-server/deploy/k8s/control-plane.yaml)，并准备私网 PostgreSQL、默认 StorageClass、支持 NetworkPolicy 的 CNI 和 HTTPS Ingress。替换示例中的域名、镜像和 IngressClass。在 Jeeves 命名空间配置 `gateway-env`、`cp-env` 和公网 TLS 证书。分别为网关和控制面设置不同的数据库或角色。生产环境启用数据库 TLS 和加密备份。示例只为网关 Service 配置公网入口。限制私网访问，在 Istio 环境可应用 [mTLS 示例](../products/agent-server/deploy/k8s/runtime-mtls.yaml)。根据批准的工具和渠道政策限制租户出站流量。

| 控制面环境变量 | 用途 |
| --- | --- |
| `CP_DATABASE_URL`、`CP_STATE_KEY` | PostgreSQL 和独立的至少 32 字节凭据加密密钥 |
| `CP_GATEWAY_TOKEN` | 与网关 `GW_CONTROL_TOKEN` 一致的服务凭据 |
| `CP_IMAGE`、`CP_NAMESPACE` | Rust Runtime 镜像和 Kubernetes 命名空间 |
| `CP_MODEL_URL`、`CP_MODEL_UPSTREAM`、`CP_MODEL_KEY` | 私网模型代理地址、支持 Anthropic Messages API 的 HTTPS 提供方地址和平台密钥 |
| `CP_MONTHLY_TOKENS` | 月度 token 用量，默认 200 万 |
| `CP_DESKTOP_GATEWAY_URL` | 获授权的 Runtime 发起 Mac 中继所用的私网网关地址 |

## 租户生命周期与配额

首次访问工作区会申请租户 Runtime。控制面为该租户协调一个 Deployment、一个 Service、受限凭据和持久卷声明。网关等待 Runtime 就绪。每个租户 Pod 受 Kubernetes CPU 和内存限制，Rust Runtime 另有限制并发回合数和工作区存储。首次启用的工作区会保持一个常驻 Runtime，以执行无人在线时的定时任务和事件订阅。升级时原先休眠的租户会重新进入健康检查，复用原有凭据和持久卷。

模型代理先保守预留额度，再向提供方转发请求。随后按提供方报告结算一次，结果不明时保留预留额供运营人员核对。每个租户的套餐内额度由部署配置确定。SaaS 套餐购买、发票和提供方实际账单需要单独对接计费系统。

## 数据与备份

账号、租户与使用量存储在 PostgreSQL，任务与记忆存储在每个租户的持久卷。按部署的备份策略保护两处存储与各自的凭据。恢复后用同一账号检查已有任务 ID 和交付内容。见 [Runtime 数据与备份](../docs/operations.zh.md#数据与备份)。
