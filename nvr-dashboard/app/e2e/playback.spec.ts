import { expect, test } from '@playwright/test'
import { errJson, okJson, seedAuth, trackPageErrors } from './helpers'

test('playback shows empty state when no recorded devices exist', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)
  await page.route('**/api/playback/device/list*', (route) =>
    route.fulfill({ json: okJson({ items: [], page: 1, page_size: 12, total: 0 }) }),
  )

  await page.goto('/nvr/playback')
  await expect(page.getByRole('heading', { name: '回放' })).toBeVisible()
  await expect(page.getByText('暂无设备或录制片段数据')).toBeVisible()
  expect(errors).toEqual([])
})

test('playback lists segments, shows detail dialog and deletes a segment', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)

  const nowSec = Math.floor(Date.now() / 1000) - 120
  let segments = [
    {
      id: 'seg-1',
      start_time: nowSec - 60,
      duration: 60,
      file_size: 2 * 1024 * 1024,
      file_name: 'cam1_0001.ts',
      file_path: '/recordings/cam-1/cam1_0001.ts',
      video_codec: 'h264',
      video_width: 1920,
      video_height: 1080,
      video_fps: 25,
      video_bit_rate: 2_000_000,
      audio_codec: 'aac',
      audio_sample_rate: 48000,
      audio_channels: 2,
      audio_bit_rate: 128000,
      create_time: '2026-11-29T08:00:00Z',
      update_time: '2026-11-29T08:01:00Z',
    },
    {
      id: 'seg-2',
      start_time: nowSec,
      duration: 45,
      file_size: 1_500_000,
      file_name: 'cam1_0002.ts',
      file_path: '/recordings/cam-1/cam1_0002.ts',
      video_codec: 'h264',
      video_width: 1920,
      video_height: 1080,
      video_fps: 25,
      video_bit_rate: 2_000_000,
      audio_codec: 'aac',
      audio_sample_rate: 48000,
      audio_channels: 2,
      audio_bit_rate: 128000,
      create_time: '2026-11-29T08:01:00Z',
      update_time: '2026-11-29T08:01:45Z',
    },
  ]
  let deletedId = ''

  await page.route('**/api/playback/device/list*', (route) =>
    route.fulfill({
      json: okJson({
        items: [
          {
            device_id: 'cam-1',
            device_name: '走廊摄像头',
            input_type: 'rtsp',
            segment_count: segments.length,
          },
        ],
        page: 1,
        page_size: 12,
        total: 1,
      }),
    }),
  )
  await page.route('**/api/playback/device/cam-1/segments*', (route) =>
    route.fulfill({
      json: okJson({
        items: segments,
        page: 1,
        page_size: 8,
        total: segments.length,
      }),
    }),
  )
  await page.route('**/api/playback/device/cam-1/today', (route) =>
    route.fulfill({ json: okJson(segments) }),
  )
  await page.route('**/api/playback/segment/*/delete', async (route) => {
    const match = /\/segment\/([^/]+)\/delete/.exec(route.request().url())
    deletedId = match?.[1] ?? ''
    segments = segments.filter((s) => s.id !== deletedId)
    await route.fulfill({ json: okJson({ deleted: 1 }) })
  })

  await page.goto('/nvr/playback')
  const camera = page.getByRole('navigation', { name: '回放设备' }).getByRole('button', { name: /走廊摄像头/ })
  await expect(camera).toHaveAttribute('aria-current', 'true')
  await expect(page.locator('.segment-card')).toHaveCount(2)
  await expect(page.getByText('cam1_0001.ts')).toBeVisible()
  await expect(page.getByText('cam1_0002.ts')).toBeVisible()

  // Detail dialog
  await page
    .locator('.segment-card', { hasText: 'cam1_0002.ts' })
    .getByRole('button', { name: '详情' })
    .click()
  const detailDialog = page.getByRole('dialog', { name: '片段详情' })
  await expect(detailDialog).toBeVisible()
  await expect(detailDialog).toContainText('/recordings/cam-1/cam1_0002.ts')
  await expect(detailDialog).toContainText('1920x1080')
  await detailDialog.getByRole('button', { name: 'Close' }).click()
  await expect(detailDialog).toBeHidden()

  // Delete segment
  await page
    .locator('.segment-card', { hasText: 'cam1_0002.ts' })
    .getByRole('button', { name: '删除' })
    .click()
  await page.getByRole('alertdialog', { name: '删除片段' }).getByRole('button', { name: '删除' }).click()

  await expect.poll(() => deletedId).toBe('seg-2')
  await expect(page.locator('.segment-card')).toHaveCount(1)
  await expect(page.getByText('cam1_0002.ts')).toHaveCount(0)
  expect(errors).toEqual([])
})

test.describe('timed merge', () => {
  test.use({ timezoneId: 'America/Los_Angeles' })

  test('keeps the active camera, selects every page, and retries only failed submissions', async ({ page }) => {
    const errors = trackPageErrors(page)
    await seedAuth(page)
    const cameras = Array.from({ length: 101 }, (_, i) => ({
      device_id: `cam-${i}`, device_name: `摄像头 ${i}`, input_type: 'rtsp', segment_count: 2,
    }))
    await page.route('**/api/playback/device/list*', route => {
      const params = new URL(route.request().url()).searchParams
      const current = Number(params.get('page'))
      const size = Number(params.get('page_size'))
      const items = cameras.slice((current - 1) * size, current * size)
      return route.fulfill({ json: okJson({ items, total: cameras.length, page: current, page_size: size }) })
    })
    await page.route('**/api/playback/device/*/segments*', route =>
      route.fulfill({ json: okJson({ items: [], total: 0, page: 1, page_size: 8 }) }),
    )
    const submitted: string[] = []
    const tasks = '/api/playback/merge/tasks'
    await page.route(`**${tasks}`, route => {
      if (route.request().method() === 'GET') return route.fulfill({ json: okJson([]) })
      const body = route.request().postDataJSON()
      submitted.push(body.device_id)
      if (body.device_id === 'cam-100' && submitted.length === cameras.length) {
        return route.fulfill({ status: 500, json: errJson('设备不存在') })
      }
      return route.fulfill({ json: okJson({ id: body.device_id }) })
    })

    await page.goto('/nvr/playback')
    const button = (name: string) => page.getByRole('button', { name, exact: true })
    await page.getByRole('navigation', { name: '回放设备' }).getByRole('button').nth(1).click()
    await button('合并任务').click()
    await button('新增任务').click()
    await expect(page.getByText('设备（已选 1 台）')).toBeVisible()
    await expect(page.locator('.p-multiselect')).toHaveText('摄像头 1')
    await button('全选').click()
    await expect(page.getByText('设备（已选 101 台）')).toBeVisible()
    await button('取消全选').click()
    await expect(page.getByText('设备（已选 0 台）')).toBeVisible()
    await page.getByLabel('名称', { exact: true }).fill('夜间录像')
    await page.getByLabel('开始时间').fill('2026-12-14T23:59:59')
    await page.getByLabel('结束时间').fill('2026-12-15T00:00:05')
    await expect(button('创建任务')).toBeDisabled()
    await button('全选').click()
    await page.getByLabel('结束时间').fill('2026-12-14T23:59:59')
    await expect(button('创建任务')).toBeDisabled()
    await expect(page.getByRole('alert')).toContainText('结束时间必须晚于开始时间')
    await page.getByLabel('结束时间').fill('2026-12-15T00:00:05')
    const first = page.waitForRequest(req => req.method() === 'POST' && req.url().endsWith(tasks))
    await button('创建任务').click()
    expect((await first).postDataJSON()).toEqual({
      device_id: 'cam-0', file_name: '夜间录像_摄像头 0.mp4',
      start_time: Date.parse('2026-12-14T23:59:59+08:00') / 1000,
      end_time: Date.parse('2026-12-15T00:00:05+08:00') / 1000,
    })
    await expect(page.getByText('摄像头 100 · 设备不存在')).toBeVisible({ timeout: 15000 })
    expect(submitted).toEqual(cameras.map(camera => camera.device_id))
    await expect(page.getByText('设备（已选 1 台）')).toBeVisible()
    const retry = page.waitForRequest(req => req.method() === 'POST' && req.url().endsWith(tasks))
    await button('创建任务').click()
    expect((await retry).postDataJSON()).toEqual({
      device_id: 'cam-100', file_name: '夜间录像_摄像头 100.mp4',
      start_time: Date.parse('2026-12-14T23:59:59+08:00') / 1000,
      end_time: Date.parse('2026-12-15T00:00:05+08:00') / 1000,
    })
    await expect(page.getByRole('heading', { name: '合并任务', exact: true })).toBeVisible()
    expect(submitted.slice(101)).toEqual(['cam-100'])
    expect(errors).toEqual([])
  })
})
