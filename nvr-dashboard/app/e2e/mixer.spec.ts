import { expect, test } from '@playwright/test'
import { okJson, seedAuth, trackPageErrors } from './helpers'

test('audio mixer starts bus, toggles mute, updates channel map and stops', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)

  let startPayload: Record<string, unknown> | undefined
  let mutePayload: Record<string, unknown> | undefined
  let channelsPayload: Record<string, unknown> | undefined
  let stopPayload: Record<string, unknown> | undefined

  const audioSources = [
    { id: 'hw:0,0', name: 'HDMI1 音频', kind: 'alsa' as const },
    { id: 'hw:1,0', name: 'LINE IN', kind: 'alsa' as const },
  ]

  await page.route('**/api/audiomixer/sources', (route) =>
    route.fulfill({ json: okJson(audioSources) }),
  )
  await page.route('**/api/audiomixer/list', (route) =>
    route.fulfill({ json: okJson({ sources: [], buses: [] }) }),
  )
  await page.route('**/api/audiomixer/bus/start', async (route) => {
    startPayload = route.request().postDataJSON() as Record<string, unknown>
    await route.fulfill({
      json: okJson({
        sources: [{ id: 'hw:0,0', url: 'alsa://hw:0,0', ready: true, error: null }],
        buses: [
          {
            id: 'main',
            enabled: true,
            profile: { codec: 'aac', sample_rate: 48000, channels: 2, bitrate: 128000 },
            publish_url: 'rtmp://127.0.0.1:8555/mixer/main',
            flv_url: '/media/mixer/main.live.flv',
            inputs: [{ source_id: 'hw:0,0', volume: 100, muted: false, channel_map: 'stereo' }],
          },
        ],
      }),
    })
  })
  await page.route('**/api/audiomixer/bus/input/mute', async (route) => {
    mutePayload = route.request().postDataJSON() as Record<string, unknown>
    await route.fulfill({ json: okJson(null) })
  })
  await page.route('**/api/audiomixer/bus/input/channels', async (route) => {
    channelsPayload = route.request().postDataJSON() as Record<string, unknown>
    await route.fulfill({ json: okJson(null) })
  })
  await page.route('**/api/audiomixer/bus/stop', async (route) => {
    stopPayload = route.request().postDataJSON() as Record<string, unknown>
    await route.fulfill({ json: okJson({ sources: [], buses: [] }) })
  })

  await page.goto('/nvr/mixer')
  await expect(page.getByRole('heading', { name: '混音台' })).toBeVisible()
  await expect(page.getByText('HDMI1 音频')).toBeVisible()
  await expect(page.getByText('LINE IN')).toBeVisible()

  await page.getByRole('checkbox', { name: '选择HDMI1 音频' }).check()
  await page.getByRole('button', { name: '开始' }).click()

  await expect.poll(() => startPayload).toBeTruthy()
  expect(startPayload).toMatchObject({
    id: 'main',
    inputs: [{ source_id: 'hw:0,0', volume: 100 }],
  })
  await expect(page.getByRole('button', { name: '停止' })).toBeVisible()
  await expect(page.getByText('已收到音频')).toBeVisible()

  await page.getByRole('switch', { name: 'HDMI1 音频声音' }).uncheck()
  await expect.poll(() => mutePayload).toBeTruthy()
  expect(mutePayload).toEqual({ bus_id: 'main', source_id: 'hw:0,0', muted: true })

  await page.getByRole('combobox', { name: 'HDMI1 音频声道映射' }).click()
  await page.getByRole('option', { name: '交换左右' }).click()
  await expect.poll(() => channelsPayload).toBeTruthy()
  expect(channelsPayload).toEqual({ bus_id: 'main', source_id: 'hw:0,0', channel_map: 'swap' })

  await page.getByRole('button', { name: '停止' }).click()
  await expect.poll(() => stopPayload).toBeTruthy()
  expect(stopPayload).toEqual({ bus_id: 'main' })
  await expect(page.getByRole('button', { name: '开始' })).toBeVisible()
  expect(errors).toEqual([])
})
