# 派生镜像（qa 专用叠加）：生产镜像 + 任务中心的外部依赖
#
# 生产 Dockerfile 只带 sebas 本体；任务中心的两项外部依赖由部署方提供：
#   - bd（beads ≥ 1.3.4）：由 compose.bd.yaml 只读挂入（宿主已有）
#   - git：bd init 的硬依赖（缺 git 时 `bd init` 报
#     "failed to initialize git repository: executable file not found in $PATH"），
#     宿主部署自然有，runtime 镜像没有——这是本层唯一的增量。
#
# 层序刻意如此：产物本体 = qa-sebas:qa（第 1 层构建，与生产同管线）；本镜像只
# 在其上加一个 apt 层，产物本体同构性不打折。
FROM qa-sebas:qa

RUN apt-get update \
    && apt-get install -y --no-install-recommends git \
    && rm -rf /var/lib/apt/lists/*

# 桩 agent（qa/env/stub-agent.sh）不烘进镜像：core 启动期要求至少一个可达
# agent，而 runtime 镜像没有真实 agent CLI（与生产一致）。桩由 compose 只读
# bind-mount 到 /usr/local/bin/qa-stub-agent——与 bd 同样的处理，本镜像只补
# git 这一项外部依赖。
