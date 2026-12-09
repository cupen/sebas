/**
 * Page object: the login gate (`LoginView`, `[service.webui] auth = "rbac"`).
 *
 * Selectors are the product's public semantics: the gate heading, the labelled
 * `name=` fields and the submitted form's alert. No component internals.
 *
 * There is no first-run setup gate any more — the server refuses to start with
 * a zero-user store, and the harness provisions the account with
 * `sebas auth add` before the workbench comes up (see tasks.py).
 */
import { expect, type Locator, type Page } from '@playwright/test'

/**
 * The account the harness seeds into the sandbox-local auth.db
 * (`TESTSUITE_AUTH_USER` / `TESTSUITE_AUTH_PASSWORD`, defaults below). It is
 * the FIRST user, so `sebas auth add` makes it root — the only role that may
 * touch the users surface.
 */
export const AUTH_ADMIN = {
  username: process.env.TESTSUITE_AUTH_USER ?? 'admin',
  password: process.env.TESTSUITE_AUTH_PASSWORD ?? 'admin12345',
}

/**
 * Origin of the workbench process itself (bypasses the Vite dev proxy).
 * Auth configs publish it so probes that must hit the backend directly —
 * raw `/ws` upgrades, the token-mode cookie exchange on `GET /` — don't
 * depend on the proxy.
 */
export function backendOrigin(): string {
  const port = process.env.TESTSUITE_WEBUI_PORT
  if (!port) {
    throw new Error(
      'TESTSUITE_WEBUI_PORT is unset — run this spec through its own config ' +
        '(playwright.auth.config.ts / playwright.react-auth.config.ts / playwright.token.config.ts)',
    )
  }
  return `http://127.0.0.1:${port}`
}

export class Login {
  readonly page: Page
  readonly host: Locator
  readonly username: Locator
  readonly password: Locator
  readonly submit: Locator
  readonly error: Locator

  constructor(page: Page) {
    this.page = page
    this.host = page.getByRole('heading', { name: '登录以继续' })
    // `name=` attributes, not roles: a password input has no implicit ARIA
    // role, so `getByRole('textbox')` cannot see it.
    this.username = page.locator('input[name="username"]')
    this.password = page.locator('input[name="password"]')
    this.submit = page.getByRole('button', { name: /登\s*录/ })
    this.error = page.locator('[role="alert"]')
  }

  async visible(): Promise<void> {
    await expect(this.host).toBeVisible()
  }

  /** Username + password login (rbac is the only mode with this gate). */
  async login(username: string, password: string): Promise<void> {
    await this.username.fill(username)
    await this.password.fill(password)
    await this.submit.click()
  }
}
