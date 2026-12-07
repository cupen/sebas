use super::{Agent, MAX_CONCURRENT_READONLY, MAX_TOKENS_PER_CALL, is_readonly_tool, trim_history};
use crate::context::{ProjectMemory, cap_tool_declarations, estimate_tokens};
use crate::event::{FinishReason, TurnOutcome, TurnSummary, turn_usage};
use crate::hooks::ToolCall;
use crate::message::{ContentBlock, Message, Role, ToolOutput, rewrite_for_history};
use sebas_domain::usage::TurnTokenUsage;
use sebas_llm::{LlmEvent, LlmRequest, StopReason};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

impl Agent {
    pub(super) async fn run_turn(&self, user_text: Option<String>) -> TurnSummary {
        let _guard = self.inner.turn_lock.lock().await;
        let started = Instant::now();
        let cancel = CancellationToken::new();
        *self.inner.cancel.lock().expect("cancel token poisoned") = cancel.clone();
        *self.inner.busy.lock().expect("busy poisoned") = true;

        let mut model_calls = 0u32;
        let mut tool_calls = 0u32;
        let mut usage = TurnTokenUsage {
            model: Some(self.inner.config.model.clone()),
            ..Default::default()
        };
        let system = ProjectMemory::new(self.inner.config.working_dir.clone()).system_prompt();

        let mut history =
            std::mem::take(&mut *self.inner.history.lock().expect("history poisoned"));
        if let Some(text) = user_text {
            history.push(Message::user_text(text));
        }
        // 跨回合预算：回合起点成轮退役最旧的整轮（保留本轮用户消息），长会话
        // 不会在消息数 / token 预算上永久卡死。回合内的增长仍由循环内的预算
        // 判据如实收尾。
        trim_history(&mut history, &self.inner.config.budget, &system);
        let deadline = tokio::time::Instant::now() + self.inner.config.budget.turn_timeout;

        let outcome = 'turn: loop {
            if cancel.is_cancelled() {
                break TurnOutcome::Cancelled;
            }
            if model_calls >= self.inner.config.budget.max_model_calls {
                break TurnOutcome::Finished {
                    reason: FinishReason::Budget {
                        which: "model_calls",
                    },
                };
            }
            // 时限检查放在 select 之外：即时的模型调用可能与已到期的 deadline
            // 竞争，导致多打一次模型。
            if tokio::time::Instant::now() >= deadline {
                break TurnOutcome::Finished {
                    reason: FinishReason::Budget {
                        which: "turn_deadline",
                    },
                };
            }
            // Assembly 预算：超限 = 干净收尾（非错误）。
            if history.len() > self.inner.config.budget.max_messages {
                break TurnOutcome::Finished {
                    reason: FinishReason::Budget { which: "messages" },
                };
            }
            if estimate_tokens(&system, &history) > self.inner.config.budget.est_token_budget {
                break TurnOutcome::Finished {
                    reason: FinishReason::Budget { which: "tokens" },
                };
            }
            model_calls += 1;

            // 请求组装边界：工具声明数超过 API 上限时确定性截断（保留响应序前缀）。
            let tools = cap_tool_declarations(self.tool_schemas());
            let mut request = LlmRequest {
                model: self.inner.config.model.clone(),
                system: system.clone(),
                messages: history.clone(),
                tools,
                max_tokens: MAX_TOKENS_PER_CALL,
            };
            self.inner.hooks.prepare_request(&mut request);
            let events = &self.inner.events;
            let sink = |ev: LlmEvent| match ev {
                LlmEvent::TextDelta(d) => events.text_delta(d),
                LlmEvent::ThinkingDelta(d) => events.thinking_delta(d),
                _ => {}
            };
            let turn = tokio::select! {
                _ = cancel.cancelled() => break 'turn TurnOutcome::Cancelled,
                _ = tokio::time::sleep_until(deadline) => {
                    break 'turn TurnOutcome::Finished {
                        reason: FinishReason::Budget { which: "turn_deadline" },
                    };
                }
                result = self.inner.llm.stream_turn(&request, &sink) => match result {
                    Ok(turn) => {
                        // 跨模型调用累计（逐字段求和；None 保 None）。
                        usage.accumulate(&turn_usage(&turn.usage));
                        turn
                    }
                    Err(e) => break 'turn TurnOutcome::Failed {
                        terminal: e.is_terminal(),
                        message: e.message,
                    },
                },
            };

            let has_tool_use = turn
                .content
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolUse { .. }));
            history.push(Message {
                role: Role::Assistant,
                content: turn.content.clone(),
            });
            if turn.stop_reason == StopReason::MaxTokens || !has_tool_use {
                break TurnOutcome::Finished {
                    reason: if turn.stop_reason == StopReason::MaxTokens {
                        FinishReason::MaxTokens
                    } else {
                        FinishReason::EndTurn
                    },
                };
            }

            // ExecutingTools：按响应序执行 tool_use——连续只读段并行（cap 限流），
            // 写/未知工具与相邻段保持先后。
            let calls: Vec<ToolCall> = turn
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::ToolUse { id, name, input } => Some(ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        input: input.clone(),
                    }),
                    _ => None,
                })
                .collect();
            let mut outputs: Vec<Option<ToolOutput>> = vec![None; calls.len()];
            let mut i = 0usize;
            let mut budget_exhausted: Option<&'static str> = None;
            let mut cancelled = false;
            while i < calls.len() {
                if cancel.is_cancelled() {
                    // 跳出工具循环而非直接收尾：未执行的调用仍要回填显式
                    // tool_result（见下方回填块），否则 assistant 消息里的
                    // tool_use 会留下孤儿，下一轮请求被上游整轮拒绝。
                    cancelled = true;
                    break;
                }
                // 墙钟预算在工具间同样生效。
                if tokio::time::Instant::now() >= deadline {
                    budget_exhausted = Some("turn_deadline");
                    break;
                }
                if is_readonly_tool(&calls[i].name) {
                    let mut j = i;
                    while j < calls.len() && is_readonly_tool(&calls[j].name) {
                        j += 1;
                    }
                    // 预算裁剪：段内调用逐个计数，超额部分不执行（预算收尾）。
                    let remaining = (self
                        .inner
                        .config
                        .budget
                        .max_tool_calls
                        .saturating_sub(tool_calls)) as usize;
                    let run_end = i + remaining.min(j - i);
                    if run_end < j {
                        budget_exhausted = Some("tool_calls");
                    }
                    // 段内按 cap 分批：每批 emit starts（响应序）→ 并行执行 → ends（响应序）。
                    let mut batch = i;
                    while batch < run_end {
                        let batch_end = (batch + MAX_CONCURRENT_READONLY).min(run_end);
                        for call in &calls[batch..batch_end] {
                            self.inner
                                .events
                                .tool_start(&call.id, &call.name, call.input.clone());
                        }
                        let ctx = self.tool_ctx(&cancel);
                        let pending = calls[batch..batch_end]
                            .iter()
                            .map(|call| self.execute_call(call, &ctx));
                        let done = futures_util::future::join_all(pending).await;
                        for (k, out) in done.into_iter().enumerate() {
                            let call = &calls[batch + k];
                            self.emit_tool_end(call, &out);
                            outputs[batch + k] = Some(out);
                            tool_calls += 1;
                        }
                        batch = batch_end;
                    }
                    i = j;
                } else {
                    if tool_calls >= self.inner.config.budget.max_tool_calls {
                        budget_exhausted = Some("tool_calls");
                        break;
                    }
                    let call = &calls[i];
                    self.inner
                        .events
                        .tool_start(&call.id, &call.name, call.input.clone());
                    let ctx = self.tool_ctx(&cancel);
                    let out = self.execute_call(call, &ctx).await;
                    self.emit_tool_end(call, &out);
                    outputs[i] = Some(out);
                    tool_calls += 1;
                    i += 1;
                }
            }
            // tool_result 按响应序回填（入库副本经改写）。未执行的调用（取消 /
            // 预算收尾）回填显式错误结果：assistant 消息里的每个 tool_use 都
            // 必须有配对的 tool_result，否则下一轮请求会被上游整轮拒绝。
            let unexecuted = if cancelled {
                "not executed: turn cancelled"
            } else {
                "not executed: budget exhausted"
            };
            for (k, call) in calls.iter().enumerate() {
                let result = match &outputs[k] {
                    Some(out) => ContentBlock::ToolResult {
                        tool_use_id: call.id.clone(),
                        content: rewrite_for_history(&out.output),
                        is_error: !out.ok,
                    },
                    None => ContentBlock::ToolResult {
                        tool_use_id: call.id.clone(),
                        content: unexecuted.to_string(),
                        is_error: true,
                    },
                };
                history.push(Message {
                    role: Role::User,
                    content: vec![result],
                });
            }
            if cancelled || cancel.is_cancelled() {
                break 'turn TurnOutcome::Cancelled;
            }
            if let Some(which) = budget_exhausted {
                break TurnOutcome::Finished {
                    reason: FinishReason::Budget { which },
                };
            }
        };

        *self.inner.history.lock().expect("history poisoned") = history;
        let summary = TurnSummary {
            outcome: outcome.clone(),
            model_calls,
            tool_calls,
            turn_ms: started.elapsed().as_millis() as u64,
            usage,
        };
        // 终态先行、summary 随后（宿主侧的零输出判定在 summary 时点求值）。
        match &outcome {
            TurnOutcome::Finished { .. } => self.inner.events.finished(),
            TurnOutcome::Cancelled => self.inner.events.error("turn cancelled".into(), false),
            TurnOutcome::Failed { terminal, message } => {
                self.inner.events.error(message.clone(), *terminal);
            }
        }
        self.inner.events.summary(&summary);
        self.inner.hooks.finish_turn(&summary);
        *self.inner.busy.lock().expect("busy poisoned") = false;
        self.inner.idle.notify_waiters();
        summary
    }
}
