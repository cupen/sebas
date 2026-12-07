# sebas-llm Specification

## Purpose
供应商无关的模型调用面：工作区内唯一的供应商协议实现（请求体、应答解析、增量流分帧）与唯一的客户端契约，内置 agent 与 provider 探测都经它出网；凭据只经内存注入，上游失败用具名类型分类。

## Requirements

### Requirement: One client seam for every model call

工作区内所有模型调用 SHALL 经由 `sebas-llm` 暴露的单一客户端契约。供应商协议实现（请求体形状、应答解析、增量流分帧）SHALL 只存在于 `sebas-llm`；其它 crate MUST NOT 另起一份供应商协议实现。新增供应商 SHALL 只需在 `sebas-llm` 内增加一个实现，调用方代码不变。

#### Scenario: 两个调用方共用同一契约

- **WHEN** 内置 agent 发起一个回合、provider 探测发起一次探测请求
- **THEN** 两者都经由同一客户端契约出网，且工作区内不存在第二份供应商协议实现

#### Scenario: 新供应商只加一个实现

- **WHEN** 需要接入一个此前未支持的供应商协议
- **THEN** 改动集中在 `sebas-llm` 内新增的一个实现，调用方代码不变

### Requirement: Streaming is normalized into a provider-neutral event vocabulary

客户端 SHALL 把上游增量流规整成供应商无关的事件词表：文本增量、思考增量、工具调用的开始与参数增量与结束、用量、终止原因。下游 MUST NOT 观察到供应商私有字段或私有事件名。上游送来的未知块类型 SHALL 以类型化错误上报，MUST NOT 静默丢弃。

#### Scenario: 上游增量流转成中立事件

- **WHEN** 上游以供应商私有分帧流式下发文本、思考与工具调用
- **THEN** 下游只观察到中立事件词表中的事件，且不含供应商私有字段

#### Scenario: 未知块类型不静默丢弃

- **WHEN** 上游流中出现本实现不认识的块类型
- **THEN** 该回合以类型化协议错误收尾，事件流如实呈现该错误

### Requirement: Credentials are injected in memory only

凭据 SHALL 只经内存注入客户端构造。凭据 MUST NOT 落盘、MUST NOT 出现在进程 argv、MUST NOT 传入子进程环境变量；日志、错误信息与诊断输出 MUST NOT 包含凭据原文。

#### Scenario: 构造期注入后凭据不外泄

- **WHEN** 装配点以内存中的凭据构造客户端并发起请求
- **THEN** 请求与日志都不含凭据原文，且进程 argv 与子进程环境变量中均无凭据

### Requirement: Upstream failures are classified, not stringly

客户端 SHALL 用具名错误类型区分：鉴权失败、限流、上游 5xx、网络中断、协议违例、请求被拒。下游 SHALL 能据此决定重试、终止或如实呈现，MUST NOT 依赖错误文案做判断。

#### Scenario: 限流与鉴权失败可区分

- **WHEN** 上游分别以 429 与 401 应答
- **THEN** 客户端分别上报限流与鉴权失败两类具名错误，下游无需解析文案即可区分

### Requirement: Leaf discipline

`sebas-llm` MUST NOT 依赖任何 `sebas-*` crate。该约束 SHALL 由测试中的依赖树断言机械钉住。

#### Scenario: 依赖树不含 sebas-*

- **WHEN** 检查 `sebas-llm` 的依赖树
- **THEN** 其中不出现任何 `sebas-*` crate
