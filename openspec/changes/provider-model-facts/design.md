# Design

## Context

`provider-editor-ux`（in-flight）落地后，编辑器一行一个模型 id。`crates/sebas-provider/src/config.rs` 的 `KNOWN_FIELDS` 是契约唯一处，今天只有三项；`probe.rs` 只有 `GET /v1/models` 清单抓取。

三个约束决定形态：

1. `models: string[]` 被内核、模型目录、默认模型钉选、shell CLI 与既有 e2e 共同依赖，**不能改形状**。
2. 规格明写「不得从本地静态表或模型名推断参数」——参数只能由操作员声明。
3. 清单抓取判定不了「key 对不对」与「这个 id 能不能跑」，只有真实请求能。

## Decisions

### D1 事实是平行的可选 map，不是新的行结构

`model_facts` 与 `models` 平行：`{ "<id>": {...} }`。键必须是 `models` 里的 id，值里未知键点名拒绝，布尔必须是布尔，两个数字必须是正整数（`null`/缺省 = 未声明），无任何声明的条目直接丢弃。`to_item()` **仅在非空时**发出该键——既有三字段往返测试逐字不变。

### D2 只记录与展示，不接内核

`sebas-agent` 硬编码 `MAX_TOKENS_PER_CALL = 8192`，上下文预算无生产调用方，消息链路纯文本、无附件面。把 `max_output_tokens` 直接接成请求上限，填错数字会**静默截断回复**；能力标签今天没有可拦截面。故本轮落库 + 展示，执行留给后续 change（预留 `min(8192, fact)` 接入点）。

### D3 检查 = 一次最小真实请求

`POST {base_url}/v1/messages`，body `{"model": id, "max_tokens": 1, "messages": [{"role":"user","content":"ping"}]}`，带 `x-api-key`（有 key 时）与 `anthropic-version`，5 s 硬上界，**不读上游 body**。分类：2xx `ok`；401/403 `auth`；400/404 `model`（文案同时点名「或 Base URL 路径不对」）；429 `rate_limited`；其它 `upstream`；传输错误 / 超时 `unreachable`。代价约 1 token。

### D4 结论恒 200

检查失败是诊断结果，不是请求错误：200 + `{model, ok, category, status, detail}`。只有请求本身非法才 404/400，状态库不可达 503。UI 因此能行内渲染结论，Playwright 的控制台错误收集器也不会被污染。

### D5 更新语义与 `api_key` 同构

`model_facts` 缺省 = 保留库内事实（并按新 `models` 剪掉已删 id）；显式给出（含 `{}`）= 整体替换。防第三方客户端静默抹数据。编辑器是唯一写面，永远显式下发（`{}` 才能清空）。

### D6 权限切分沿用探测

`POST /api/providers/{name}/check` 打库内行（带已存 key）——与库内 `/probe` 同为「对操作员自己已存行的只读拨测」，角色豁免；`POST /api/providers/check-draft` 由调用者自带端点与明文 key，等于任意拨号，挂 `settings.manage`。

### D7 行内两行平铺，不藏进 Popover

弹窗宽约 520px，一行塞不下 3 开关 + 2 数字 + 检查 + 删除；且用户明确要「按钮加回来」。检查按钮是内联 SVG 小图标（仓库不引图标库），空 id 禁用。

### D8 结论按行索引存，拨号或结构一变即失效

改该行 id、改 Base URL、改 Key、点清空 / 撤销、增删 / 置顶 / 拆行 → 清结论（结构变化全清）。显式抓取整单替换时，已声明的事实按 id 留下——重抓一次不该抹掉填过的数字。

## Risks

- **400 归类**为「模型名 / 请求被拒」：最小 body 下几乎总是模型 id，但文案同时点名 Base URL 路径，避免把路径错误说成模型名错误。
- **额度**：每次点击约 1 token；UI 不加二次确认。
- **新增 nullable 列**：靠 `sebas-db` 的 diff-sync 补到既有库（已由集成测试断言 `SyncOutcome::Migrated`）。
