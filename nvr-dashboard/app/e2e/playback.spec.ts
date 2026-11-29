import { expect, test } from '@playwright/test'
import { okJson, seedAuth, trackPageErrors } from './helpers'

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
  await expect(page.getByRole('tab', { name: /走廊摄像头/ })).toBeVisible()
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
