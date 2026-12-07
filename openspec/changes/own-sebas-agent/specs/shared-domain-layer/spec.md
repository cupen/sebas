## ADDED Requirements

### Requirement: Driver vocabulary lives in the domain layer

第三方 agent 驱动对外发出的事件词表与接受的命令词表 SHALL 在 `sebas-domain` 中定义一次，且名字保持中立——不得以任何具体协议命名。任一驱动 crate SHALL 只依赖 `sebas-domain` 即可实现该词表，MUST NOT 为此依赖其它驱动 crate。驱动模块边界之外 MUST NOT 出现具体协议的类型，也 MUST NOT 出现驱动实现的私有字段。内置 agent 不使用该词表：它发自己的 agent 事件，由会话后端直接翻译成产品事件。

#### Scenario: 新驱动不必依赖既有驱动

- **WHEN** 一个新的驱动 crate 需要对外发出事件并接受命令
- **THEN** 它只依赖 `sebas-domain` 提供的词表，不依赖任何既有驱动 crate

#### Scenario: 协议类型不外泄

- **WHEN** 下游消费任一驱动发出的事件
- **THEN** 只观察到中立词表的变体，其中不含具体协议的类型或驱动私有字段

#### Scenario: 内置 agent 不经由驱动词表

- **WHEN** 内置 agent 的一个回合产出事件
- **THEN** 这些事件是 agent 自己的事件词表，由会话后端直接翻译成产品事件，不经过驱动词表
