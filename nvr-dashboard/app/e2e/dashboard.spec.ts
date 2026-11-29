import { expect, test } from '@playwright/test'
import { okJson, seedAuth, trackPageErrors } from './helpers'

test('dashboard renders system overview, metrics and navigates to devices', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)

  await page.route('**/api/system/overview', (route) =>
    route.fulfill({
      json: okJson({
        device_total: 2,
        device_online: 1,
        device_offline: 1,
        record_segment_count: 42,
        record_total_bytes: 2 * 1024 * 1024 * 1024,
        devices: [
          {
            id: 'cam-1',
            name: '前门摄像头',
            input_type: 'rtsp',
            description: '大门主通道',
            online: true,
            record: true,
            flv_url: '/media/device/cam-1.live.flv',
          },
          {
            id: 'cam-2',
            name: '国标通道',
            input_type: 'gb28181',
            description: '',
            online: false,
            record: false,
            flv_url: '/media/device/cam-2.live.flv',
          },
        ],
      }),
    }),
  )

  await page.route('**/api/system/metrics', (route) =>
    route.fulfill({
      json: okJson({
        cpu_usage: 36.4,
        cpu_core_count: 8,
        mem_used: 4 * 1024 * 1024 * 1024,
        mem_total: 16 * 1024 * 1024 * 1024,
        swap_used: 0,
        swap_total: 0,
        net_rx_bps: 2048,
        net_tx_bps: 4096,
        net_rx_total: 1024 * 1024,
        net_tx_total: 2 * 1024 * 1024,
        load_one: 0.42,
        load_five: 0.35,
        load_fifteen: 0.28,
        sampled_at_ms: Date.now(),
      }),
    }),
  )
  await page.route('**/api/device/list', (route) => route.fulfill({ json: okJson([]) }))

  await page.goto('/nvr/')

  await expect(page.getByRole('heading', { name: '系统概览' })).toBeVisible()
  await expect(page.locator('.stat-card', { hasText: '在线设备' })).toContainText('1')
  await expect(page.locator('.stat-card', { hasText: '离线设备' })).toContainText('1')
  await expect(page.locator('.stat-card', { hasText: '录像存储' })).toContainText('2.0 GB')
  await expect(page.locator('.stat-card', { hasText: '录像片段' })).toContainText('42')

  await expect(page.locator('.perf-card')).toContainText('36%')
  await expect(page.locator('.perf-card')).toContainText('8 核')
  await expect(page.locator('.perf-card')).toContainText('25%')
  await expect(page.locator('.perf-card')).toContainText('0.42 / 0.35 / 0.28')

  await expect(page.getByText('前门摄像头')).toBeVisible()
  await expect(page.getByText('国标通道')).toBeVisible()
  await expect(page.getByText('共 2 台')).toBeVisible()
  await expect(page.getByText('网络 (RTSP)')).toBeVisible()
  await expect(page.getByText('GB28181', { exact: true }).first()).toBeVisible()

  await page.getByRole('link', { name: /查看全部/ }).click()
  await expect(page).toHaveURL(/\/nvr\/device$/)
  expect(errors).toEqual([])
})
