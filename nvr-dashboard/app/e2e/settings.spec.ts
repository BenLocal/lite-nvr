import { expect, test } from '@playwright/test'
import { okJson, seedAuth, trackPageErrors } from './helpers'

test('settings saves player, cleanup policy and manages users', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)

  let savedPlayer: Record<string, unknown> | undefined
  let savedCleanup: Record<string, unknown> | undefined
  let addedUser: Record<string, unknown> | undefined
  let removedUsername = ''

  let users = [
    {
      username: 'admin',
      create_time: '2026-11-01T00:00:00Z',
      update_time: '2026-11-01T00:00:00Z',
    },
  ]

  await page.route('**/api/transport/targets', (route) => route.fulfill({ json: okJson([]) }))
  await page.route('**/api/transport/capabilities', (route) =>
    route.fulfill({ json: okJson({ smb_enabled: false }) }),
  )
  await page.route('**/api/device/list', (route) => route.fulfill({ json: okJson([]) }))
  await page.route('**/api/system/settings', async (route) => {
    if (route.request().method() === 'POST') {
      savedPlayer = route.request().postDataJSON() as Record<string, unknown>
      await route.fulfill({ json: okJson(savedPlayer) })
      return
    }
    await route.fulfill({ json: okJson({ player: 'mpegts' }) })
  })
  await page.route('**/api/system/cleanup', async (route) => {
    if (route.request().method() === 'POST') {
      savedCleanup = route.request().postDataJSON() as Record<string, unknown>
      await route.fulfill({ json: okJson(savedCleanup) })
      return
    }
    await route.fulfill({
      json: okJson({ enabled: false, max_age_days: 7, max_total_gb: 0, interval_minutes: 60 }),
    })
  })
  await page.route('**/api/user/info', (route) =>
    route.fulfill({ json: okJson({ username: 'admin' }) }),
  )
  await page.route('**/api/user/list', (route) => route.fulfill({ json: okJson(users) }))
  await page.route('**/api/user/add', async (route) => {
    const body = route.request().postDataJSON() as { username: string; password: string }
    addedUser = body
    users = [
      ...users,
      {
        username: body.username,
        create_time: '2026-11-29T08:00:00Z',
        update_time: '2026-11-29T08:00:00Z',
      },
    ]
    await route.fulfill({ json: okJson(null) })
  })
  await page.route('**/api/user/remove/**', async (route) => {
    const match = /\/user\/remove\/([^/?]+)/.exec(route.request().url())
    removedUsername = decodeURIComponent(match?.[1] ?? '')
    users = users.filter((u) => u.username !== removedUsername)
    await route.fulfill({ json: okJson(null) })
  })

  await page.goto('/nvr/settings')
  await expect(page.getByRole('heading', { name: '设置' })).toBeVisible()

  const sidebar = page.getByRole('navigation', { name: '设置分类' })
  // Player setting
  const playerCard = page.locator('.settings-pane', { hasText: '播放器' })
  await playerCard.getByRole('combobox', { name: '播放方式' }).click()
  await page.getByRole('option', { name: '自动' }).click()
  await playerCard.getByRole('button', { name: '保存' }).click()
  await expect.poll(() => savedPlayer).toEqual({ player: 'auto' })

  // Cleanup policy
  await sidebar.getByRole('button', { name: '录制清理' }).click()
  await expect(playerCard).toBeHidden()
  const cleanupCard = page.locator('.settings-pane', { hasText: '录制清理' })
  await cleanupCard.getByLabel('启用定时清理').check()
  await expect(cleanupCard.getByLabel('最低可用空间')).toHaveValue('10 GiB')
  await expect(cleanupCard.getByLabel('缺失录像宽限期')).toHaveValue('24 小时')
  await cleanupCard.getByLabel('清理空目录').uncheck()
  await cleanupCard.getByRole('button', { name: '保存' }).click()
  await expect.poll(() => savedCleanup).toMatchObject({
    enabled: true, min_free_gb: 10, orphan_merge_hours: 24, missing_index_hours: 24, remove_empty_dirs: false,
  })

  await page.route('**/api/system/storage*', route => route.fulfill({ json: okJson({
    root: '/data', cleanup: true, last_run: null,
    entries: ['records', 'record-merges', 'www'].map(name => ({ name, directory: true })),
    usage: {
      records: 1048576, merges: 2097152, live: 3145728, other: 4194304, total: 10485760, skipped: 0,
      disk: { available: 10737418240, capacity: 21474836480 },
    },
  }) }))
  await sidebar.getByRole('button', { name: '存储目录' }).click()
  await expect(page.locator('.storage .usage strong')).toHaveText(['10.00 MB', '4.00 MB', '10.00 GB'])
  await expect(page.locator('.storage .folders .amount')).toHaveText(['1.00 MB', '2.00 MB', '3.00 MB'])

  // User management
  await sidebar.getByRole('button', { name: '用户管理' }).click()
  await expect(cleanupCard).toBeHidden()
  const usersCard = page.locator('.settings-pane', { hasText: '用户管理' })
  const adminRow = usersCard.locator('tr', { hasText: 'admin' })
  await expect(adminRow.getByText('当前')).toBeVisible()
  await expect(adminRow.getByRole('button')).toBeDisabled()

  await usersCard.getByRole('button', { name: '添加用户' }).click()
  const addDialog = page.getByRole('dialog', { name: '添加用户' })
  await addDialog.locator('#add-username').fill('operator')
  await addDialog.locator('#add-password').fill('pass1234')
  await addDialog.getByRole('button', { name: '创建' }).click()

  await expect.poll(() => addedUser).toEqual({ username: 'operator', password: 'pass1234' })
  const operatorRow = usersCard.locator('tr', { hasText: 'operator' })
  await expect(operatorRow).toBeVisible()

  await operatorRow.getByRole('button').click()
  await page.getByRole('button', { name: '删除', exact: true }).click()

  await expect.poll(() => removedUsername).toBe('operator')
  await expect(usersCard.locator('tr', { hasText: 'operator' })).toHaveCount(0)
  expect(errors).toEqual([])
})
