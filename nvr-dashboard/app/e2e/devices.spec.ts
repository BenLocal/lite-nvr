import { expect, test } from '@playwright/test'
import { okJson, seedAuth, trackPageErrors } from './helpers'

interface MockDevice {
  id: string
  name: string
  input_type: string
  input_value: string
  description: string
  include_audio: boolean
  record: boolean
  created_at: string
  updated_at: string
  flv_url: string
  state: 'running' | 'starting' | 'idle'
}

test('device list shows empty state when no devices exist', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)
  await page.route('**/api/device/list', (route) => route.fulfill({ json: okJson([]) }))

  await page.goto('/nvr/device')
  await expect(page.getByRole('heading', { name: '设备管理' })).toBeVisible()
  await expect(page.getByText('暂无设备数据')).toBeVisible()
  expect(errors).toEqual([])
})

test('device list supports preview, edit and delete', async ({ page }) => {
  const errors = trackPageErrors(page)
  await seedAuth(page)

  // Fit all columns so a horizontal scroll cannot dismiss the open menu.
  await page.setViewportSize({ width: 1920, height: 1080 })
  let devices: MockDevice[] = [
    {
      id: 'cam-1',
      name: '东门摄像头',
      input_type: 'rtsp',
      input_value: 'rtsp://192.168.1.10/live',
      description: '主入口',
      include_audio: true,
      record: true,
      created_at: '2026-11-29T08:00:00Z',
      updated_at: '2026-11-29T08:00:00Z',
      flv_url: '/media/device/cam-1.live.flv',
      state: 'running',
    },
    {
      id: 'cam-2',
      name: '西门摄像头',
      input_type: 'rtsp',
      input_value: 'rtsp://192.168.1.11/live',
      description: '',
      include_audio: false,
      record: false,
      created_at: '2026-11-29T08:00:00Z',
      updated_at: '2026-11-29T08:00:00Z',
      flv_url: '/media/device/cam-2.live.flv',
      state: 'idle',
    },
  ]
  let updatedBody: Record<string, unknown> | undefined
  let removedId = ''

  await page.route('**/api/device/list', (route) => route.fulfill({ json: okJson(devices) }))
  await page.route('**/api/gb/streams', (route) => route.fulfill({ json: okJson([]) }))
  await page.route('**/api/detect/capabilities', (route) =>
    route.fulfill({
      json: {
        models: ['person'],
        supported_input_types: ['rtsp'],
        max_sample_interval_ms: 3_600_000,
      },
    }),
  )
  await page.route('**/api/detect/**', (route) => route.fulfill({ json: okJson(null) }))
  await page.route('**/api/system/settings', (route) =>
    route.fulfill({ json: okJson({ player: 'mpegts' }) }),
  )
  await page.route('**/api/asr/**', (route) => route.fulfill({ json: okJson([]) }))
  await page.route('**/media/**', (route) => route.abort())
  await page.route('**/api/device/update/**', async (route) => {
    const body = route.request().postDataJSON() as Record<string, unknown>
    updatedBody = body
    const nextName = typeof body.name === 'string' ? body.name : '东门摄像头'
    devices = devices.map((d) => (d.id === 'cam-1' ? { ...d, name: nextName } : d))
    await route.fulfill({ json: okJson(devices[0]) })
  })
  await page.route('**/api/device/remove/**', async (route) => {
    removedId = 'cam-1'
    devices = devices.filter((d) => d.id !== 'cam-1')
    await route.fulfill({ json: okJson('cam-1') })
  })

  await page.goto('/nvr/device')
  await expect(page.getByText('东门摄像头')).toBeVisible()
  await expect(page.getByText('西门摄像头')).toBeVisible()
  await expect(page.locator('table').getByText('运行中')).toBeVisible()
  await expect(page.locator('table').getByText('空闲')).toBeVisible()

  // Preview dialog
  await page.getByRole('button', { name: '预览' }).first().click()
  const previewDialog = page.getByRole('dialog', { name: '实时预览' })
  await expect(previewDialog).toBeVisible()
  await expect(previewDialog).toContainText('东门摄像头')
  await expect(previewDialog).toContainText('/media/device/cam-1.live.flv')
  await previewDialog.getByRole('button', { name: 'Close' }).click()
  await expect(previewDialog).toBeHidden()
  await expect(page.locator('.p-dialog-mask')).toHaveCount(0)

  // Edit device
  await page.getByRole('button', { name: '更多操作' }).first().click()
  const editItem = page.getByRole('menuitem', { name: '编辑' })
  await expect(editItem).toBeVisible()
  await editItem.click()
  await expect(page).toHaveURL(/\/nvr\/device\/cam-1\/edit$/)
  const nameInput = page.locator('input[name="name"]')
  await expect(nameInput).toHaveValue('东门摄像头')
  await nameInput.fill('东门高清摄像头')
  await page.getByRole('button', { name: '保存修改' }).click()

  await expect.poll(() => updatedBody).toBeTruthy()
  expect(updatedBody).toMatchObject({ name: '东门高清摄像头' })
  await expect(page).toHaveURL(/\/nvr\/device$/)
  await expect(page.locator('table').getByText('东门高清摄像头')).toBeVisible()

  // Delete device
  await page.getByRole('button', { name: '更多操作' }).first().click()
  const deleteItem = page.getByRole('menuitem', { name: '删除' })
  await expect(deleteItem).toBeVisible()
  await deleteItem.click()
  await page.getByRole('alertdialog', { name: '删除设备' }).getByRole('button', { name: '删除' }).click()

  await expect.poll(() => removedId).toBe('cam-1')
  await expect(page.locator('table').getByText('东门高清摄像头')).toHaveCount(0)
  await expect(page.locator('table').getByText('西门摄像头')).toBeVisible()
  expect(errors).toEqual([])
})
