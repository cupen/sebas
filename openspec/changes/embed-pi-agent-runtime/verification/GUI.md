# 7.2 GUI 联调结论（主 agent 执行，真实进程）

环境：bare core `sebas core --webui --webui-port 9877`（debug 构建）+ `sebas fake-provider`，全部落点钉进一次性目录（`SEBAS_HOME`/`HOME`/config/`[workspace] root`/`[skills] dir`），operator 实例（9797、`~/.sebas`）零触碰。跑完即毁。

| # | 旅程 | 结果 | 证据 |
|---|---|---|---|
| 1 | core 启动 | ✅ | `/health` → `ok`；无 panic、无 pi 子进程 |
| 2 | `path`/`args` 被忽略 | ✅ | 启动日志 `WARN [acp.agents.pi] driver = "pi" 已改为进程内 embedded：path / args 已忽略`，`nonexistent-pi` 从未被执行 |
| 3 | 空注册表不可达 | ✅ | `pi`/`native` 同源 `reachable=false`，cause `未配置 provider — 到 Settings → Models 配置` |
| 4 | 建 provider 后不重启即翻绿 | ✅ | `POST /api/providers` → 同进程 `GET /api/agents` 立刻 `reachable=true`（spec「availability recovers after configuration」） |
| 5 | PI 会话完整回合 | ✅ | prompt → tool_use(`read`) → pi 内置工具执行（文件不存在，诚实报错）→ tool_result → 终文本 → `done` |
| 6 | 桥文件只含 baseUrl | ✅ | `pi-agent/models.json` = `{"providers":{"anthropic":{"baseUrl":…}}}`，无 `apiKey`，无 `auth.json` |
| 7 | 密钥边界 | ✅ | 上游收到 `Authorization: Bearer <注入真值>`；core env 0、cmdline 0；sebas 落盘仅 `settings.db-wal`（注册表本体）；`fake-journal.jsonl` 含 key 属 fake-provider 自身 journal（AGENTS.md 已声明只可指哑 key） |
| 8 | 进程内执行 | ✅ | `pgrep -P core` 无 pi 子进程；`/proc/<core>/task/*/comm` 可见 `pi-session-*` 线程 |
| 9 | 模型面 | ✅ | `available_models` 257 条（pi 内置目录经桥激活） |
| 10 | 切模型 | ✅ | `POST /model {"model_id":…}` → `current_model` 翻转；上游 journal 见两个不同 `model` id，第二回合用新模型 |
| 11 | 飞行中取消 | ✅ | 慢上游（6s 延迟）卡住回合（`turn_engaged: true`）→ `POST /cancel` 200 → 0.5s 收尾，落**中性**文案「回合已取消（操作者停止了本次回复）」 |
| 12 | 取消后复用 | ✅ | 再发消息 → `done`，entries 2→4 |
| 13 | 重启 core 恢复 | ✅ | kill core → 重启 → 发消息：`entries` 7→8，**`session_id` 不变**（`185b0644-…`），续接同一 pi 会话而非回落 fresh |

## 联调发现并修复的缺陷

- **无默认 provider 时内置 PI 恒不可达**：`pi_bridge_entries` 在 `Off` 模式且无 `default_selection` 时返回空（从旧桥原样继承；旧可达性看 pi 二进制在场所以无感）。纯 WebUI 用户无路可走——`default_selection` 的唯一写入面是 IM 卡片表单。修法：无默认时按注册表字典序取第一个可解析项（commit `901a91e`），旅程 4 即其回归。

## 诚实的限制

- 上游全部是 fake（`fake-provider` / 自写 6s 延迟假上游），**未对真实模型上游验证**——那是 operator 手跑 `invoke smoke-real` 的事。
- 回合 5 里 pi 的 `read` 工具报「文件不存在」是预期：fake-provider 的内置规则固定发 `{"path":"ok"}` 的 tool_use，沙箱里无此文件。
- 浏览器 GUI 未做：以上全部经 HTTP API（与前端同一 BFF），截图无。前端改动（删 pi 安装行）由 `pnpm test` 442 + `first-paint.spec.ts` 覆盖。
