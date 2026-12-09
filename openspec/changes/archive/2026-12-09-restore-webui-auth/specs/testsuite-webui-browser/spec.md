## MODIFIED Requirements

### Requirement: 浏览器旅程按用户语义适配新交互

既有鉴权、项目、会话、模型、审批、流式、设置、通知、主题与用量浏览器旅程 SHALL 在新应用中等价保留，并 SHALL 将旧框架内部 DOM 断言迁移为语义角色、可访问名称、用户可见状态或稳定测试标识。鉴权旅程重新属于套件：登录、登出、按角色受限的写操作与 token 模式 SHALL 各有浏览器旅程；产品没有首启设置页，套件 SHALL NOT 含首启 setup 旅程。原有 ACP 与 sebas 两种执行通路的独立覆盖 SHALL NOT 相互替代或删减。

#### Scenario: 新旧旅程覆盖对账

- **WHEN** 迁移浏览器测试并更新覆盖账本
- **THEN** 每条既有旅程标记为等价迁移、因已评审交互变更而调整或明确删除并说明依据，不得以框架替换为由静默缩面

#### Scenario: 双执行通路保持独立

- **WHEN** 验收审批、thinking 或流式呈现
- **THEN** ACP 桩与 sebas test 场景分别运行对应真实浏览器旅程

#### Scenario: 鉴权旅程重新纳入套件

- **WHEN** 套件在 auth 未配置、`auth = "rbac"` 与 `auth = "token"` 三种形态下运行浏览器旅程
- **THEN** 未配置形态免登录直达工作台；rbac 形态覆盖登录、登出与按角色受限的写操作（无权限得 403 且界面明确呈现角色限制）；token 形态覆盖一次性 `/?token=` 换取 HttpOnly cookie 后进入工作台
- **AND** 套件不含首启设置页（first-run setup）旅程——产品没有该页面
