import { mount, flushPromises } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import PrimeVue from 'primevue/config'
import { localDay } from '../utils/timezone'
import PlaybackView from './PlaybackView.vue'
import {
  listPlayback, listDevicePlaybackSegments, listTodayDevicePlaybackSegments, createMergeTask, listMergeTasks,
  createTimedMergeTask, renameMergeTask, updateMergeTask, type MergeTask, type PlaybackSegmentItem,
} from '../api/playback'

const hlsMock = vi.hoisted(() => ({
  isSupported: vi.fn(), loadSource: vi.fn(), attachMedia: vi.fn(),
  on: vi.fn(), destroy: vi.fn(),
}))
vi.mock('hls.js', () => ({
  default: class {
    static isSupported = hlsMock.isSupported
    static Events = { ERROR: 'hlsError' }
    loadSource = hlsMock.loadSource
    attachMedia = hlsMock.attachMedia
    on = hlsMock.on
    destroy = hlsMock.destroy
  },
}))

vi.mock('../api/playback', async (importOriginal) => ({
  ...await importOriginal<typeof import('../api/playback')>(),
  listPlayback: vi.fn(),
  createMergeTask: vi.fn(),
  createTimedMergeTask: vi.fn(),
  renameMergeTask: vi.fn(),
  updateMergeTask: vi.fn(),
  listMergeTasks: vi.fn(),
  listDevicePlaybackSegments: vi.fn(),
  listTodayDevicePlaybackSegments: vi.fn(),
}))
vi.mock('../auth/token', () => ({ getAuthToken: () => null }))
vi.mock('../utils/toast', () => ({ useAppToast: () => ({ info: vi.fn(), error: vi.fn(), errorFrom: vi.fn() }) }))
vi.mock('primevue/useconfirm', () => ({ useConfirm: () => ({ require: vi.fn() }) }))

function segment(id: string, offset: number): PlaybackSegmentItem {
  const start = localDay(Date.now()).startMs / 1000 + 12 * 3600
  return {
    id, start_time: start + offset, duration: 60, file_size: 1024,
    file_name: `${id}.ts`, file_path: `/records/${id}.ts`,
    video_codec: 'h264', video_width: 1920, video_height: 1080, video_fps: 60, video_bit_rate: 0,
    audio_codec: '', audio_sample_rate: 0, audio_channels: 0, audio_bit_rate: 0,
    create_time: '', update_time: '',
  }
}

const first = segment('first', 0)
const second = segment('second', 60)
const last = segment('last', 120)

async function mountPlayback() {
  const wrapper = mount(PlaybackView, {
    global: { plugins: [PrimeVue], stubs: { teleport: true, transition: false } },
  })
  await flushPromises()
  return wrapper
}

describe('playback segment continuation', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    hlsMock.isSupported.mockReturnValue(false)
    vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('probably')
    vi.spyOn(HTMLMediaElement.prototype, 'load').mockImplementation(() => {})
    vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {})
    vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue()
    vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
    vi.mocked(listPlayback).mockResolvedValue({
      items: [{ device_id: 'camera', device_name: 'Camera', input_type: 'v4l2', segment_count: 3 }],
      page: 1, page_size: 12, total: 1,
    })
    // The next chronological segment is outside the visible list page.
    vi.mocked(listDevicePlaybackSegments).mockResolvedValue({ items: [first], page: 2, page_size: 1, total: 3 })
    vi.mocked(listTodayDevicePlaybackSegments).mockResolvedValue([last, first, second])
  })

  it('switches devices in the sidebar and clears the previous selection', async () => {
    vi.mocked(listPlayback).mockResolvedValue({
      items: [
        { device_id: 'front', device_name: '前门', input_type: 'rtsp', segment_count: 1 },
        { device_id: 'back', device_name: '后门', input_type: 'rtsp', segment_count: 1 },
      ],
      page: 1, page_size: 12, total: 2,
    })
    vi.mocked(listDevicePlaybackSegments).mockImplementation(async id => ({
      items: [id === 'front' ? first : second], page: 1, page_size: 8, total: 1,
    }))
    const wrapper = await mountPlayback()
    expect(wrapper.find('.p-tabs').exists()).toBe(false)
    expect(wrapper.get('.device-list [aria-current]').text()).toContain('前门')
    await wrapper.get('#seg-sel-first').setValue(true)
    await wrapper.get('.device-list button[title="后门"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('.device-list [aria-current]').text()).toContain('后门')
    expect(wrapper.get('.device-name').text()).toBe('后门')
    expect(wrapper.find('#seg-sel-second').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('合并选中')
    expect(listDevicePlaybackSegments).toHaveBeenCalledTimes(2)
    wrapper.unmount()
  })

  it('keeps selected segments across pages and submits one merge task', async () => {
    vi.mocked(listDevicePlaybackSegments).mockImplementation(async (_, params) => ({
      items: params?.page === 2 ? [first] : [last], page: params?.page ?? 1, page_size: 8, total: 9,
    }))
    vi.mocked(listMergeTasks).mockResolvedValue([])
    const wrapper = await mountPlayback()
    await wrapper.get('#seg-sel-last').setValue(true)
    expect(wrapper.text()).toContain('合并选中 (1)')
    await wrapper.get('.segment-paginator .p-paginator-next').trigger('click')
    await flushPromises()
    await wrapper.get('#seg-sel-first').setValue(true)
    await wrapper.findAll('button').find(b => b.text() === '合并选中 (2)')?.trigger('click')
    await flushPromises()
    await wrapper.get('#merge-name').setValue('录像.mp4')
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    await wrapper.get('form.merge-summary').trigger('submit')
    await flushPromises()
    expect(createMergeTask).toHaveBeenCalledWith('camera', ['last', 'first'], '录像.mp4')
    expect(wrapper.text()).not.toContain('合并选中')
    expect(listMergeTasks).toHaveBeenCalledOnce()
    wrapper.unmount()
  })

  it('renames and deletes a completed task inline without starting a new merge', async () => {
    const task: MergeTask = {
      id: 'one', device_id: 'camera', device_name: 'Camera', segment_ids: ['first', 'last'],
      file_name: '原文件.mp4', file_size: 1024, duration: 120, progress: 100, status: 'completed',
      error_message: null, created_at: 100, expires_at: 500, download_url: '/download',
    }
    vi.mocked(listMergeTasks).mockResolvedValueOnce([task])
      .mockResolvedValueOnce([{ ...task, file_name: '改名.mp4' }]).mockResolvedValue([])
    const wrapper = await mountPlayback()
    async function click(label: string) {
      const button = wrapper.findAll('button').find(b => b.text() === label)
      expect(button).toBeDefined()
      await button?.trigger('click')
      await flushPromises()
    }
    await click('合并任务')
    expect(wrapper.get('.merge-task').text()).toContain('原文件.mp4')
    expect(wrapper.find('.p-drawer').exists()).toBe(false)
    await click('修改文件名')
    await wrapper.get('input[aria-label="下载文件名"]').setValue('改名.mp4')
    await wrapper.get('.merge-task form').trigger('submit')
    await flushPromises()
    expect(renameMergeTask).toHaveBeenCalledWith('one', '改名.mp4')
    expect(createMergeTask).not.toHaveBeenCalled()
    expect(wrapper.get('.merge-task').text()).toContain('改名.mp4')
    await click('删除')
    expect(updateMergeTask).not.toHaveBeenCalled()
    await click('确认删除')
    expect(updateMergeTask).toHaveBeenCalledWith('one', 'delete')
    expect(wrapper.text()).toContain('暂无合并任务')
    await click('新增任务')
    expect(wrapper.get('.timed-merge').text()).toContain('设备（已选 1 台）')
    wrapper.unmount()
  })

  it('defaults to the current camera, selects all pages and retries only failed devices', async () => {
    const front = { device_id: 'front', device_name: '前门', input_type: 'rtsp', segment_count: 2 }
    const back = { ...front, device_id: 'back', device_name: '后门' }
    vi.mocked(listPlayback)
      .mockResolvedValueOnce({ items: [front, back], page: 1, page_size: 12, total: 2 })
      .mockResolvedValueOnce({ items: [front], page: 1, page_size: 1, total: 2 })
      .mockResolvedValueOnce({ items: [back], page: 2, page_size: 1, total: 2 })
    vi.mocked(listMergeTasks).mockResolvedValue([])
    const wrapper = await mountPlayback()
    await wrapper.get('.device-list button[title="后门"]').trigger('click')
    for (const text of ['合并任务', '新增任务']) {
      await wrapper.findAll('button').find(b => b.text() === text)?.trigger('click')
      await flushPromises()
    }
    expect(wrapper.get('.p-multiselect').text()).toContain('后门')
    expect(wrapper.find('#seg-sel-first').exists()).toBe(false)
    await wrapper.get('.device-heading button').trigger('click')
    expect(wrapper.text()).toContain('已选 2 台')
    const start = '2026-12-14T23:59:55'
    const end = '2026-12-15T00:01:12'
    await wrapper.get('#merge-name').setValue('夜间.mp4')
    await wrapper.get('#merge-start').setValue(start)
    await wrapper.get('#merge-end').setValue(start)
    await wrapper.get('.timed-merge').trigger('submit')
    expect(createTimedMergeTask).not.toHaveBeenCalled()
    await wrapper.get('#merge-end').setValue(end)
    vi.mocked(createTimedMergeTask).mockRejectedValueOnce(new Error('设备不存在'))
    await wrapper.get('.timed-merge').trigger('submit')
    await flushPromises()
    expect(createTimedMergeTask).toHaveBeenCalledTimes(2)
    expect(createTimedMergeTask).toHaveBeenCalledWith('back', '夜间_后门.mp4',
      Date.parse(start + '+08:00') / 1000, Date.parse(end + '+08:00') / 1000)
    expect(wrapper.text()).toContain('前门 · 设备不存在')
    expect(wrapper.text()).toContain('已选 1 台')
    await wrapper.get('.timed-merge').trigger('submit')
    await flushPromises()
    expect(createTimedMergeTask).toHaveBeenCalledTimes(3)
    expect(vi.mocked(createTimedMergeTask).mock.calls[2]?.[0]).toBe('front')
    expect(vi.mocked(createTimedMergeTask).mock.calls[2]?.[1]).toBe('夜间_前门.mp4')
    expect(wrapper.text()).toContain('暂无合并任务')
    wrapper.unmount()
  })

  it('uses hls.js when MSE is supported even if native HLS is advertised', async () => {
    hlsMock.isSupported.mockReturnValue(true)
    const wrapper = await mountPlayback()
    await wrapper.findAll('button').find((button) => button.text() === '打开回放')?.trigger('click')
    await flushPromises()
    expect(hlsMock.loadSource).toHaveBeenCalledWith('/api/playback/playlist/camera')
    expect(hlsMock.attachMedia).toHaveBeenCalledWith(wrapper.get('video').element)
    wrapper.unmount()
    expect(hlsMock.destroy).toHaveBeenCalled()
  })

  it('continues in chronological order after starting from a segment card', async () => {
    const wrapper = await mountPlayback()
    await wrapper.get('button[aria-label="播放"]').trigger('click')
    await flushPromises()
    const video = wrapper.get('video')
    expect(video.attributes('src')).toBe('/api/playback/segment-playlist/first')
    await video.trigger('ended')
    await flushPromises()
    expect(video.attributes('src')).toBe('/api/playback/segment-playlist/second')
    await video.trigger('loadedmetadata')
    expect(HTMLMediaElement.prototype.play).toHaveBeenCalled()
    await video.trigger('ended')
    await flushPromises()
    expect(video.attributes('src')).toBe('/api/playback/segment-playlist/last')
    await video.trigger('ended')
    await flushPromises()
    expect(video.attributes('src')).toBe('/api/playback/segment-playlist/last')
    wrapper.unmount()
  })

  it('keeps an open playlist at midnight and reloads the new day on reopening', async () => {
    const midnight = localDay(Date.now()).endMs
    const now = vi.spyOn(Date, 'now').mockReturnValue(midnight - 1000)
    const wrapper = await mountPlayback()
    const open = () => wrapper.findAll('button').find(button => button.text() === '打开回放')?.trigger('click')
    try {
      await open()
      await flushPromises()
      now.mockReturnValue(midnight + 60000)
      expect(wrapper.get('.timeline-stats').text()).toContain('1 / 3')
      wrapper.getComponent({ name: 'Dialog' }).vm.$emit('update:visible', false)
      await vi.waitFor(() => expect(wrapper.find('.timeline-stats').exists()).toBe(false))
      vi.mocked(listTodayDevicePlaybackSegments).mockResolvedValue([{ ...first, start_time: midnight / 1000 }])
      await open()
      await flushPromises()
      expect(listTodayDevicePlaybackSegments).toHaveBeenCalledTimes(2)
      await vi.waitFor(() => expect(wrapper.get('.timeline-stats').text()).toContain('1 / 1'))
    } finally {
      now.mockRestore()
      wrapper.unmount()
    }
  })

  it('seeks past the previous day in a segment that crosses midnight', async () => {
    const midnight = localDay(Date.now()).startMs / 1000
    vi.mocked(listTodayDevicePlaybackSegments).mockResolvedValue([{ ...first, start_time: midnight - 55 }])
    const wrapper = await mountPlayback()
    await wrapper.findAll('button').find(button => button.text() === '打开回放')?.trigger('click')
    await flushPromises()
    const video = wrapper.get('video')
    await video.trigger('loadedmetadata')
    expect(video.element.currentTime).toBe(55)
    expect(wrapper.get('.timeline-subtitle').text()).toContain('00:00:00')
    wrapper.unmount()
  })

  it('shows the current segment index and total during daily playback', async () => {
    vi.mocked(listTodayDevicePlaybackSegments).mockResolvedValue([first, second, last])
    const wrapper = await mountPlayback()
    await wrapper.findAll('button').find((button) => button.text() === '打开回放')?.trigger('click')
    await flushPromises()
    const video = wrapper.get('video')
    await video.trigger('loadedmetadata')
    expect(wrapper.get('.timeline-stats').text()).toContain('1 / 3')
    video.element.currentTime = 60
    await video.trigger('timeupdate')
    expect(wrapper.get('.timeline-stats').text()).toContain('2 / 3')
    video.element.currentTime = 123
    await video.trigger('timeupdate')
    expect(wrapper.get('.timeline-stats').text()).toContain('3 / 3')
    expect(wrapper.get('.timeline-stats').text()).toContain('3s / 1m 0s')
    wrapper.unmount()
  })

  it('refreshes today timeline segments after closing and reopening or clicking refresh', async () => {
    vi.mocked(listTodayDevicePlaybackSegments)
      .mockResolvedValueOnce([first])
      .mockResolvedValueOnce([first, second])
    const wrapper = await mountPlayback()
    const open = () => wrapper.findAll('button').find(b => b.text() === '打开回放')?.trigger('click')
    await open()
    await flushPromises()
    expect(wrapper.get('.timeline-stats').text()).toContain('1 / 1')

    wrapper.getComponent({ name: 'Dialog' }).vm.$emit('update:visible', false)
    await vi.waitFor(() => expect(wrapper.find('.timeline-stats').exists()).toBe(false))

    await wrapper.get('button[aria-label="刷新"]').trigger('click')
    await flushPromises()
    await open()
    await flushPromises()
    expect(listTodayDevicePlaybackSegments).toHaveBeenCalledTimes(2)
    expect(wrapper.get('.timeline-stats').text()).toContain('1 / 2')
    wrapper.unmount()
  })
})
