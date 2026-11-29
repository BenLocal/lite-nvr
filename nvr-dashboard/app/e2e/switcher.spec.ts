import { expect, test } from '@playwright/test'
import { okJson, seedAuth, trackPageErrors } from './helpers'

test('switcher changes layouts, starts program, switches source, relayouts and stops', async ({
  page,
}) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)

  let created = false
  let switchedBody: Record<string, unknown> | undefined
  let relayouted = false
  let removed = false

  const devices = [
    {
      id: 'cam-1',
      name: '机位一',
      input_type: 'rtsp',
      input_value: 'rtsp://192.168.1.10/live',
      description: '',
      include_audio: true,
      record: false,
      created_at: '2026-11-29T08:00:00Z',
      updated_at: '2026-11-29T08:00:00Z',
      flv_url: '/media/device/cam-1.live.flv',
      state: 'running',
    },
    {
      id: 'cam-2',
      name: '机位二',
      input_type: 'rtsp',
      input_value: 'rtsp://192.168.1.11/live',
      description: '',
      include_audio: true,
      record: false,
      created_at: '2026-11-29T08:00:00Z',
      updated_at: '2026-11-29T08:00:00Z',
      flv_url: '/media/device/cam-2.live.flv',
      state: 'running',
    },
  ]

  await page.route('**/api/device/list', (route) => route.fulfill({ json: okJson(devices) }))
  await page.route('**/api/compositor/list', (route) => route.fulfill({ json: okJson([]) }))
  await page.route('**/api/system/settings', (route) =>
    route.fulfill({ json: okJson({ player: 'mpegts' }) }),
  )
  await page.route('**/media/**', (route) => route.abort())
  await page.route('**/api/compositor/create', async (route) => {
    created = true
    const body = route.request().postDataJSON() as {
      id: string
      sources: { id: string; url: string }[]
      regions?: { source: string; x: number; y: number; w: number; h: number }[]
    }
    await route.fulfill({
      json: okJson({
        id: body.id,
        sources: body.sources,
        width: 1280,
        height: 720,
        regions: body.regions ?? [],
        publish_url: 'rtmp://127.0.0.1:8555/switcher/director',
        fps: 25,
      }),
    })
  })
  await page.route('**/api/compositor/switch/director', async (route) => {
    switchedBody = route.request().postDataJSON() as Record<string, unknown>
    await route.fulfill({ json: okJson(null) })
  })
  await page.route('**/api/compositor/relayout/director', async (route) => {
    relayouted = true
    await route.fulfill({ json: okJson(null) })
  })
  await page.route('**/api/compositor/remove/director', async (route) => {
    removed = true
    await route.fulfill({ json: okJson(null) })
  })

  await page.goto('/nvr/switcher')
  await expect(page.getByRole('heading', { name: '导播台' })).toBeVisible()
  await expect(page.locator('.source-item')).toHaveCount(2)
  await expect(page.locator('.grid.quad .tile')).toHaveCount(4)

  await page.getByRole('button', { name: '双画面' }).click()
  await expect(page.locator('.grid.side2 .tile')).toHaveCount(2)

  await page.getByRole('button', { name: '更新' }).click()
  await expect.poll(() => created).toBe(true)
  await expect(page.getByText('直播中 · 切换无缝不断流')).toBeVisible()
  await expect(page.locator('.program-bar')).toBeVisible()

  await page.locator('.source-item', { hasText: '机位二' }).click()
  await expect.poll(() => switchedBody).toBeTruthy()
  expect(switchedBody).toMatchObject({ region: 0, to: 'cam-2' })

  await page.getByRole('button', { name: '单画面' }).click()
  await expect.poll(() => relayouted).toBe(true)
  await expect(page.locator('.grid.single .tile')).toHaveCount(1)

  await page.getByRole('button', { name: '停止' }).click()
  await expect.poll(() => removed).toBe(true)
  await expect(page.getByRole('button', { name: '更新' })).toBeVisible()
  expect(errors).toEqual([])
})
