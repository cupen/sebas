#!/usr/bin/env python3
"""产物冒烟：对已启动的 sebas 产物（容器镜像 / 降级本地产物）走一遍上线级短线。

只依赖标准库（urllib），零第三方包。断言落在**用户可见面**：二进制内建前端
能开、summary 的可达性如实呈现、workspace 边界能注册项目、任务面按 bd 在场
与否如实应答。单进程阶段没有登录面——工作台就是裸 `sebas` 一个进程。会话
回合不在此跑——runtime 镜像不带 agent CLI（生产同样不带），会话链路由
qa/run.py 的进程级 e2e 与 GUI 层覆盖。

用法: python qa/env/smoke.py --base-url http://127.0.0.1:9890
输出: 单行 JSON（checks / events / failures），退出码 0=全过 1=有失败。
"""
from __future__ import annotations

import argparse
import json
import sys
import urllib.error
import urllib.request

REACT_MOUNT = 'id="react-root"'      # frontend/index.html 的挂载点


class Client:
    def __init__(self, base_url: str) -> None:
        self.base = base_url.rstrip("/")
        # 无登录面：不需要 cookie jar，普通 opener 即可。
        self.opener = urllib.request.build_opener()

    def request(self, method: str, path: str, payload=None):
        data = None
        headers = {"Accept": "application/json"}
        if payload is not None:
            data = json.dumps(payload).encode()
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(
            self.base + path, data=data, headers=headers, method=method
        )
        try:
            with self.opener.open(req, timeout=30) as resp:
                body = resp.read().decode("utf-8", "replace")
                return resp.status, dict(resp.headers), body
        except urllib.error.HTTPError as e:
            return e.code, dict(e.headers), e.read().decode("utf-8", "replace")

    def json(self, method: str, path: str, payload=None):
        status, _headers, body = self.request(method, path, payload)
        try:
            return status, json.loads(body) if body.strip() else None
        except json.JSONDecodeError:
            return status, None


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-url", required=True)
    ap.add_argument("--workspace-root", default="/work",
                    help="产物的 workspace root（容器内 /work，本地降级为一次性目录）")
    args = ap.parse_args()
    workspace_root = args.workspace_root.rstrip("/") or "/"
    project_dir = workspace_root + "/qa-demo"

    c = Client(args.base_url)
    checks: list = []
    events: list = []
    failures: list = []

    def check(name: str, ok: bool, detail: str = "") -> bool:
        checks.append({"name": name, "ok": ok, "detail": detail})
        if not ok:
            failures.append({"layer": "产物冒烟", "case": name, "detail": detail})
        return ok

    # 1. 存活探针
    status, _h, body = c.request("GET", "/health")
    if not check("health", status == 200 and body.strip() == "ok", f"HTTP {status}"):
        print(json.dumps({"checks": checks, "events": events, "failures": failures}))
        return 1

    # 2. 内建前端（dist 由 build.rs 烘进二进制——产物与源码是否同源就这一条）
    status, _h, index = c.request("GET", "/")
    ok_index = status == 200 and REACT_MOUNT in index
    check("前端入口 /", ok_index, f"HTTP {status}, {len(index)} bytes")
    asset = None
    marker = 'src="/assets/'
    if marker in index:
        tail = index.split(marker, 1)[1]
        asset = "/assets/" + tail.split('"', 1)[0]
    if asset:
        status, _h, _b = c.request("GET", asset)
        check(f"静态资源 {asset.rsplit('/', 1)[-1]}", status == 200, f"HTTP {status}")

    # 3. 聚合面：进程内核心可达（单进程工作台，reachability 必须 ok）
    status, summary = c.json("GET", "/api/summary")
    reach = (summary or {}).get("reachability") or {}
    check("summary·通道可达", status == 200 and reach.get("ok") is True,
          f"HTTP {status} reachability={reach}")

    # 4. workspace 边界：新建目录 → 注册项目（越界拒绝由单测覆盖，这里走正路）
    status, mk = c.json("POST", "/api/fs/mkdir",
                        {"path": workspace_root, "name": "qa-demo"})
    if status not in (201, 400):
        check("workspace 建目录", False, f"HTTP {status} {mk}")
    status, created = c.json("POST", "/api/projects", {"path": project_dir})
    project_id = (created or {}).get("id") if status == 201 else None
    if status == 409:
        _, listing = c.json("GET", "/api/projects")
        for entry in (listing or {}).get("projects", []):
            if entry.get("path") == project_dir:
                project_id = entry.get("id")
        status = 201 if project_id else status
    if not check("注册项目", status == 201 and bool(project_id),
                 f"HTTP {status} {created}"):
        print(json.dumps({"checks": checks, "events": events, "failures": failures}))
        return 1

    # 5. 任务中心：bd 在场 → 200；缺 bd → 503 bd_not_installed（如实标注）
    status, payload = c.json("GET", f"/api/projects/{project_id}/tasks")
    tasks = (payload or {}).get("tasks") if isinstance(payload, dict) else None
    if status == 200 and isinstance(tasks, list):
        check("任务面（beads）", True, f"{len(tasks)} 个任务")
    elif status == 503 and isinstance(payload, dict) and payload.get("code") == "bd_not_installed":
        events.append("产物内无 bd：任务面 503 bd_not_installed（任务链路由进程级 e2e / GUI 层覆盖）")
        checks.append({"name": "任务面（beads）", "ok": True, "detail": "跳过：bd 不在产物内"})
    else:
        check("任务面（beads）", False, f"HTTP {status} {payload}")

    # 6. 其余一等内容面：技能仓钉在 qa home 内，agent 目录呈现真实可达性
    for name, path in (("技能面", "/api/skills"), ("agent 面", "/api/agents")):
        status, payload = c.json("GET", path)
        check(name, status == 200, f"HTTP {status} {str(payload)[:120]}")

    print(json.dumps(
        {"checks": checks, "events": events, "failures": failures},
        ensure_ascii=False,
    ))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
