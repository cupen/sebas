import os from 'node:os'
import path from 'node:path'
import { defineConfig, devices } from '@playwright/test'

// Local REPO_ROOT on purpose: importing it from ./playwright.config would
// execute that module's TESTSUITE_SCENE_FILE default (port 9899) as a side
// effect and pin the wrong scene pointer for this assembly.
const REPO_ROOT = path.resolve(import.meta.dirname, '../..')

/**
 * rbac form of the suite (restore-webui-auth): same harness, `TESTSUITE_AUTH=rbac`
 * → the sandbox comes up on port 9898 with a root account provisioned in the
 * sandbox-local auth.db (`sebas auth add`, `SEBAS_WEBUI_AUTH_DB` pinned inside
 * the throwaway dir). auth.spec.ts, users-admin.spec.ts, qa-round14-rbac.spec.ts
 * and qa-round7-ws-auth.spec.ts run here.
 *
 * The credentials and the backend origin are published through `process.env`
 * so the specs and the harness read the same values (a bare `playwright test`
 * against another config fails loudly instead of guessing).
 */
export const AUTH_WEBUI_PORT = 9898
const VITE_PORT = 5286

process.env.TESTSUITE_AUTH = 'rbac'
process.env.TESTSUITE_AUTH_USER ||= 'admin'
process.env.TESTSUITE_AUTH_PASSWORD ||= 'admin12345'
process.env.TESTSUITE_WEBUI_PORT ||= String(AUTH_WEBUI_PORT)
// Same default the harness derives for port 9898; the keep-on-fail reporter
// reads the pointer from here.
process.env.TESTSUITE_SCENE_FILE ||= path.join(os.tmpdir(), 'sebas-testsuite-webui-scene-9898')

export default defineConfig({
  testDir: './tests',
  // Anchored so `react-auth.spec.ts` (own assembly, port 9892) never matches
  // the `auth.spec.ts` alternative.
  testMatch: /(^|\/)(auth|users-admin|qa-round14-rbac|qa-round7-ws-auth)\.spec\.ts$/,
  // The rate-limit journey waits out the 30s window; the ws-auth journey has
  // an observation window of its own.
  timeout: 90_000,
  retries: 1,
  workers: 1,
  // collect-json 只写机器可读结果（add-testsuite-report），keep-on-fail 仍是
  // 沙箱 keep/clean 的唯一权威，两者并列互不干扰。
  reporter: [['list'], ['./tests/reporters/keep-on-fail.ts'], ['./tests/reporters/collect-json.ts']],
  use: {
    baseURL: `http://127.0.0.1:${VITE_PORT}`,
    headless: true,
    trace: 'on-first-retry',
  },
  webServer: [
    {
      command: 'invoke testsuite-webui-server',
      // env 经 Playwright 注入而非 shell 前缀（Windows cmd 上没有前缀形式）；
      // 端口与鉴权形态必须显式传递——harness 的端口是模式推导的，缺了会绑去 9899。
      env: {
        ...process.env,
        TESTSUITE_PORT: String(AUTH_WEBUI_PORT),
        TESTSUITE_AUTH: 'rbac',
        TESTSUITE_SCENE_FILE: process.env.TESTSUITE_SCENE_FILE!,
      },
      url: `http://127.0.0.1:${AUTH_WEBUI_PORT}/health`,
      cwd: REPO_ROOT,
      timeout: 120_000,
      reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
    },
    {
      command: `pnpm --dir crates/sebas-webui/frontend exec vite --host 127.0.0.1 --port ${VITE_PORT} --strictPort`,
      env: {
        ...process.env,
        SEBAS_WEBUI_BACKEND: `http://127.0.0.1:${AUTH_WEBUI_PORT}`,
      },
      url: `http://127.0.0.1:${VITE_PORT}/`,
      cwd: REPO_ROOT,
      timeout: 120_000,
      reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
    },
  ],
  projects: [{ name: 'chromium-auth', use: { ...devices['Desktop Chrome'] } }],
})
