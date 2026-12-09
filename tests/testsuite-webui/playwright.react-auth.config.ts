import os from 'node:os'
import path from 'node:path'
import { defineConfig, devices } from '@playwright/test'

// Local REPO_ROOT on purpose: importing it from ./playwright.config would
// execute that module's TESTSUITE_SCENE_FILE default (port 9899) as a side
// effect and pin the wrong scene pointer for this assembly.
const REPO_ROOT = path.resolve(import.meta.dirname, '../..')

/**
 * React 工作台的鉴权装配（restore-webui-auth）。
 *
 * 与 `playwright.react.config.ts` 同一装配（同一生产入口 `/`），只把沙箱换成
 * rbac 形态（`TESTSUITE_AUTH=rbac`，预置 root 账号，端口 9892），用于登录 /
 * 深链续跳 / 登出 / RBAC 入口裁剪旅程。端口与主套件的 auth 形态（9898）隔离，
 * 可与主套件并行运行。
 */
export const REACT_AUTH_WEBUI_PORT = 9892
export const REACT_AUTH_VITE_PORT = 5289

process.env.TESTSUITE_AUTH = 'rbac'
process.env.TESTSUITE_AUTH_USER ||= 'admin'
process.env.TESTSUITE_AUTH_PASSWORD ||= 'admin12345'
process.env.TESTSUITE_WEBUI_PORT ||= String(REACT_AUTH_WEBUI_PORT)
process.env.TESTSUITE_SCENE_FILE ||= path.join(
  os.tmpdir(),
  'sebas-testsuite-webui-scene-react-9892',
)

export default defineConfig({
  testDir: './tests',
  testMatch: /(^|\/)react-auth\.spec\.ts$/,
  timeout: 60_000,
  // 不设重试：新增旅程的缺陷不得被 retry 掩盖（spec「不得通过依赖重试制造
  // 新版全绿」）。
  retries: 0,
  workers: 1,
  reporter: [['list'], ['./tests/reporters/keep-on-fail.ts'], ['./tests/reporters/collect-json.ts']],
  use: {
    baseURL: `http://127.0.0.1:${REACT_AUTH_VITE_PORT}`,
    headless: true,
    trace: 'on-first-retry',
  },
  webServer: [
    {
      command: 'invoke testsuite-webui-server',
      env: {
        ...process.env,
        TESTSUITE_PORT: String(REACT_AUTH_WEBUI_PORT),
        TESTSUITE_AUTH: 'rbac',
        TESTSUITE_SCENE_FILE: process.env.TESTSUITE_SCENE_FILE!,
      },
      url: `http://127.0.0.1:${REACT_AUTH_WEBUI_PORT}/health`,
      cwd: REPO_ROOT,
      timeout: 120_000,
      reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
    },
    {
      command: `pnpm --dir crates/sebas-webui/frontend exec vite --host 127.0.0.1 --port ${REACT_AUTH_VITE_PORT} --strictPort`,
      env: {
        ...process.env,
        SEBAS_WEBUI_BACKEND: `http://127.0.0.1:${REACT_AUTH_WEBUI_PORT}`,
      },
      url: `http://127.0.0.1:${REACT_AUTH_VITE_PORT}/`,
      cwd: REPO_ROOT,
      timeout: 120_000,
      reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
    },
  ],
  projects: [{ name: 'chromium-react-auth', use: { ...devices['Desktop Chrome'] } }],
})
