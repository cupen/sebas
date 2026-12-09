# 进程内 fake provider（provider/model 指定即激活）

## Why

全链路 e2e / 验收要跑内置 `sebas` 内核的回合，今天必须先拉起 `sebas fake-provider`
子进程、占一个端口、再往状态库塞一个哑 key（`tests/support/mod.rs::spawn_fake_provider`
+ `POST /api/providers`）。13 条进程级用例与 2 条验收旅程都付这份装配成本，而其中
多数并不需要假上游的 journal 或 `--scenario` 剧本——它们只要「确定性的场景模型应答」。

更关键的是人工验收：默认沙箱里内置内核如实不可达（没有 provider），想点一遍
「建会话 → 发消息 → 工具环 → 用量入账」得先起第二个进程。

## What Changes

让「provider 声明自己是 fake」即可**零进程、零端口、零凭据**地跑通同一条链路：

- provider 级：注册 `protocol = "fake"` 的 provider 行——无 `base_url`、无 key 即可
  解析，内核拿到进程内 fake 客户端；
- model 级：任意 provider 上模型名为 `fake` / `fake/<scenario>` 的回合走进程内 fake
  （`test/*` 不拦截，避免真实 provider 上误触）。

进程内 fake 复用既有 `test/<scenario>` 场景表与 fake 上游的内置工具环规则，产出
Anthropic SSE 帧后喂给**真实**的 `consume_sse` 解析器——除传输外，线协议解析、事件
词表、usage 归并、工具环全是真链路。fake 行的探测面零网络返回场景模型清单。

改造部分全链路用例到进程内 fake（保留需要 journal / scenario 剧本 / 拨号透传断言
的旅程在 HTTP 假上游上），并新增两条证明「零进程」「零拨号」的用例；人工沙箱新增
`--fake`。

## Non-goals

- 不做 scenario 剧本文件与 journal 的进程内等价物（需要它们的旅程留在 HTTP 假上游）。
- 不改浏览器 native 装配（`TESTSUITE_NATIVE=1` 仍起 `sebas fake-provider`）。
- 不改 Settings → Models 表单（无 protocol 输入框；激活走 BFF 或沙箱 `--fake`）。
- fake 行不产 auto-title（标题路径需要 HTTP 端点）——记为已知边界。
- 不改任何真实 provider 的解析语义：非 fake 行仍要求端点与凭据。
