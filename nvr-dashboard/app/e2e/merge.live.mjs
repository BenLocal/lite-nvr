// Run only against the temporary server created by record_merge_test.py.
import { chromium, expect } from '@playwright/test'

const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_EXECUTABLE_PATH })
try {
  const page = await browser.newPage({ timezoneId: 'Asia/Shanghai' })
  page.setDefaultTimeout(10000)
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.addInitScript(token => localStorage.setItem('nvr-auth-token', token), process.env.TEST_TOKEN)
  await page.goto('http://127.0.0.1:18080/nvr/playback')
  const click = name => page.getByRole('button', { name, exact: true }).click()
  await click('合并任务')
  await click('新增任务')
  await expect(page.getByText('设备（已选 1 台）')).toBeVisible()
  await page.locator('#merge-name').fill('22222')
  await page.locator('#merge-start').fill('2023-11-15T06:23:20')
  await page.locator('#merge-end').fill('2023-11-15T06:23:22')
  await click('全选')
  await expect(page.getByText('设备（已选 2 台）')).toBeVisible()
  await click('创建任务')
  const links = page.getByText('下载 MP4')
  await expect(links).toHaveCount(2, { timeout: 15000 })
  const names = []
  for (const link of await links.all()) {
    const [download] = await Promise.all([page.waitForEvent('download'), link.click()])
    expect(await download.failure()).toBeNull()
    names.push(download.suggestedFilename())
  }
  expect(names.sort()).toEqual(['22222_测试.mp4', '22222_门口.mp4'])
  const row = page.locator('.merge-task').filter({ hasText: '22222_测试.mp4' })
  await row.getByRole('button', { name: '修改文件名' }).click()
  await row.getByLabel('下载文件名').fill('重命名')
  await row.getByRole('button', { name: '保存' }).click()
  await expect(page.getByText('重命名.mp4')).toBeVisible()

  // Reproduce submission while the last recording is still open.
  const end = Math.floor(Date.now() / 1000) - 1
  const local = seconds => new Date((seconds + 8 * 3600) * 1000).toISOString().slice(0, 19)
  await click('新增任务')
  await page.locator('#merge-name').fill('等待测试')
  await page.locator('#merge-start').fill(local(end - 6))
  await page.locator('#merge-end').fill(local(end))
  await click('创建任务')
  const waiting = page.locator('.merge-task').filter({ hasText: '等待测试.mp4' })
  await expect(waiting).toContainText('等待录像入库', { timeout: 10000 })
  await waiting.getByRole('button', { name: '取消任务' }).click()
  await expect(waiting).toContainText('已取消')
  await waiting.getByRole('button', { name: '删除', exact: true }).click()
  await waiting.getByRole('button', { name: '确认删除' }).click()
  await expect(waiting).toHaveCount(0)
  await expect(links).toHaveCount(2)
  expect(errors).toEqual([])
} finally {
  await browser.close()
}
