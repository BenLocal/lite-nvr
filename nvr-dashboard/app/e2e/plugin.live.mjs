// Only run against the temporary server in e2e/plugin_test.py.
import { chromium, expect } from '@playwright/test'

const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_EXECUTABLE_PATH })
try {
  const page = await browser.newPage()
  page.setDefaultTimeout(15000)
  await page.addInitScript(token => localStorage.setItem('nvr-auth-token', token), process.env.TEST_TOKEN)
  await page.goto('http://127.0.0.1:18080/nvr/settings')
  const click = name => page.getByRole('button', { name, exact: true }).click()
  await click('插件管理')
  await click('安装插件')
  await page.locator('input[type=file]').setInputFiles(process.env.NVR_TEST_COMPONENT)
  await page.getByLabel('插件名称').fill('画面测试')
  const classify = page.getByRole('checkbox', { name: 'RKNN 图像分类' })
  await expect(classify).not.toBeChecked()
  await expect(page.getByRole('checkbox', { name: 'RKLLM 文本生成' })).not.toBeChecked()
  await classify.check()
  await click('试跑并安装')
  await expect(page.getByText('模型授权 RKNN')).toBeVisible({ timeout: 20000 })
  await expect(page.getByRole('status').filter({ hasText: 'video.mean' })).toBeVisible({ timeout: 20000 })
  await click('启用')
  await expect(page.locator('article code').filter({ hasText: 'video.mean' })).toBeVisible({ timeout: 20000 })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByLabel('切换侧边栏').click()
  const panel = page.locator('.plugins')
  await expect.poll(() => panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
  await click('停用')
  await click('删除')
  await click('确认删除')
  await expect(page.locator('.plugins article')).toHaveCount(0)
} finally {
  await browser.close()
}
