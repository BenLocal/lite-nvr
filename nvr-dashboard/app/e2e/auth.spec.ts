import { expect, test } from '@playwright/test'
import { errJson, okJson, seedAuth, trackPageErrors } from './helpers'

test('unauthenticated access redirects to login and validates empty fields', async ({ page }) => {
  const errors = trackPageErrors(page)

  await page.goto('/nvr/device')
  await expect(page).toHaveURL(/\/nvr\/login\?redirect=(%2F|\/)device$/)
  await expect(page.getByRole('heading', { name: '欢迎使用 NVR 控制台' })).toBeVisible()

  await page.getByRole('button', { name: '登录' }).click()
  await expect(page.getByText('请输入用户名')).toBeVisible()
  await expect(page.getByText('请输入密码')).toBeVisible()
  expect(errors).toEqual([])
})

test('login shows error on failure and redirects to original route on success', async ({
  page,
}) => {
  const errors = trackPageErrors(page)
  let attempts = 0
  await page.route('**/api/system/timezone', route => route.fulfill({ json: okJson({ timezone: 'UTC' }) }))

  await page.route('**/api/user/login', async (route) => {
    attempts++
    if (attempts === 1) {
      await route.fulfill({ status: 401, json: errJson('invalid credentials') })
      return
    }
    await route.fulfill({ json: okJson({ token: 'login-token', username: 'admin' }) })
  })
  await page.route('**/api/device/list', (route) => route.fulfill({ json: okJson([]) }))

  await page.goto('/nvr/device')
  await expect(page).toHaveURL(/\/nvr\/login\?redirect=/)

  await page.getByPlaceholder('请输入用户名').fill('admin')
  await page.getByPlaceholder('请输入密码').fill('wrong-pass')
  await page.getByRole('button', { name: '登录' }).click()
  await expect(page.getByText('用户名或密码错误')).toBeVisible()

  await page.getByPlaceholder('请输入密码').fill('secret')
  await page.getByRole('button', { name: '登录' }).click()
  await expect(page).toHaveURL(/\/nvr\/device$/)
  expect(await page.evaluate(() => sessionStorage.getItem('nvr-auth-token-session'))).toBe(
    'login-token',
  )
  expect(errors).toEqual([])
})

test('logout revokes session, clears token and returns to login', async ({ page }) => {
  const errors = trackPageErrors(page)
  let logoutCalled = false

  await seedAuth(page, 'active-token')
  await page.route('**/api/system/overview', (route) =>
    route.fulfill({
      json: okJson({
        device_total: 0,
        device_online: 0,
        device_offline: 0,
        record_segment_count: 0,
        record_total_bytes: 0,
        devices: [],
      }),
    }),
  )
  await page.route('**/api/system/metrics', (route) =>
    route.fulfill({
      json: okJson({
        cpu_usage: 10,
        cpu_core_count: 4,
        mem_used: 1024,
        mem_total: 4096,
        swap_used: 0,
        swap_total: 0,
        net_rx_bps: 0,
        net_tx_bps: 0,
        net_rx_total: 0,
        net_tx_total: 0,
        load_one: 0.1,
        load_five: 0.1,
        load_fifteen: 0.1,
        sampled_at_ms: Date.now(),
      }),
    }),
  )
  await page.route('**/api/user/logout', async (route) => {
    logoutCalled = true
    await route.fulfill({ json: okJson(null) })
  })

  await page.goto('/nvr/')
  await page.getByRole('button', { name: '用户菜单' }).click()
  await page.getByRole('menuitem', { name: '退出登录' }).click()
  await page.getByRole('button', { name: '确认' }).click()

  await expect.poll(() => logoutCalled).toBe(true)
  await expect(page).toHaveURL(/\/nvr\/login$/)
  expect(await page.evaluate(() => localStorage.getItem('nvr-auth-token'))).toBeNull()
  expect(errors).toEqual([])
})
