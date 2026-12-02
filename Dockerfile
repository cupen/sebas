# syntax=docker/dockerfile:1

FROM rust:1-slim AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        clang \
        cmake \
        libprotobuf-dev \
        pkg-config \
        protobuf-compiler \
        curl \
    && rm -rf /var/lib/apt/lists/*

# Node 22 + corepack：sebas-webui/build.rs 会在 cargo build 时自动构建前端并
# 嵌入二进制；没有 Node 工具链时只会嵌入占位页（见 build.rs 的降级逻辑）。
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
    && apt-get install -y --no-install-recommends nodejs \
    && rm -rf /var/lib/apt/lists/* \
    && corepack enable

WORKDIR /app

# 整仓拷贝 + .dockerignore 瘦身：cargo 解析 workspace 需要每个成员的清单存在，
# 逐成员 COPY 的清单已经两次漏掉新成员（历史链路 crate、后来的 sebas-db 系），
# 每次漏都让镜像构建在解析阶段以 101 失败。整仓拷贝对新成员免疫；
# .dockerignore 排除 target/、node_modules、**/dist 等，context 保持在几 MB。
COPY . .

# 单进程阶段只有一个二进制：裸 `sebas` 入口即工作台（会话核心 + WebUI）。
# 原执行节点二进制已随远端节点能力一起移出二期。
RUN cargo build --release --locked --bin sebas

FROM debian:stable-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        tzdata \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/sebas /usr/local/bin/sebas

# 状态存储默认落在 ~/.sebas（容器内即 /root/.sebas），预建避免每次启动报
# 一次"打开数据库失败→回退文件存储"的 ERROR。
RUN mkdir -p /root/.sebas

WORKDIR /app

# 裸 `sebas` 即单进程工作台（WebUI 恒开）。可用 `-c` 指定配置，
# `--host/--port` 覆盖绑定地址（容器部署通常需要 `--host 0.0.0.0`）；
# 找不到 config.toml 时按 env-only bootstrap 用默认值启动。
ENTRYPOINT ["/usr/local/bin/sebas"]
CMD ["-c", "/app/config.toml"]
