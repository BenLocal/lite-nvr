<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { formatClock, formatDateTime, localDay, timeZone } from '../utils/timezone'
import RecordMergeTasks from './RecordMergeTasks.vue'
import TimedMergeForm from './TimedMergeForm.vue'
import { formatDuration, formatFileSize, formatStartTime } from '../utils/playbackFormat'
import Button from 'primevue/button'
import Select from 'primevue/select'
import Checkbox from 'primevue/checkbox'
import Dialog from 'primevue/dialog'
import Paginator from 'primevue/paginator'
import Tag from 'primevue/tag'
import { useConfirm } from 'primevue/useconfirm'
import {
  buildPlaybackPlaylistUrl,
  buildPlaybackSegmentPlaylistUrl,
  deleteAllDeviceSegments,
  deletePlaybackSegment,
  deletePlaybackSegments,
  listDevicePlaybackSegments,
  listTodayDevicePlaybackSegments,
  listPlayback,
  type DevicePlaybackItem,
  type PlaybackSegmentItem,
} from '../api/playback'
import { getAuthToken } from '../auth/token'
import { useAppToast } from '../utils/toast'
import type Hls from 'hls.js'

const TIMELINE_MAX_ZOOM = 48

type PlaybackMode = 'segment' | 'playlist'

const appToast = useAppToast()
const confirm = useConfirm()
const mergeView = ref<'list' | 'create' | 'range' | null>(null)
const selectedSegments = ref<PlaybackSegmentItem[]>([])
const selectedSegmentIds = computed({
  get: () => selectedSegments.value.map(segment => segment.id),
  set(ids: string[]) {
    const known = new Map([...selectedSegments.value, ...pagedSegments.value].map(s => [s.id, s]))
    selectedSegments.value = ids.flatMap(id => known.get(id) ?? [])
  },
})

const loading = ref(false)
const devices = ref<DevicePlaybackItem[]>([])
const activeDeviceId = ref('')
const playerRef = ref<HTMLVideoElement | null>(null)
const timelineTrackRef = ref<HTMLDivElement | null>(null)
const timelineScrollRef = ref<HTMLDivElement | null>(null)
const timelineZoom = ref(1)
const hlsPlayerRef = ref<Hls | null>(null)
const currentSegmentId = ref('')
const currentPlayerUrl = ref('')
const currentPlaybackSecond = ref(0)
const timelineSecond = ref(0)
const pendingSeekSecond = ref<number | null>(null)
const isDraggingTimeline = ref(false)
const detailVisible = ref(false)
const detailSegment = ref<PlaybackSegmentItem | null>(null)
const pageFirst = ref(0)
const pageRows = ref(8)
const playbackVisible = ref(false)
const playbackMode = ref<PlaybackMode>('segment')
const devicePage = ref(1)
const devicePageSize = ref(12)
const totalDevices = ref(0)
const segmentLoading = ref(false)
const deviceSegmentsMap = ref<Record<string, PlaybackSegmentItem[]>>({})
const todayDeviceSegmentsMap = ref<Record<string, PlaybackSegmentItem[]>>({})
const activeDeviceSegmentsTotal = ref(0)

const activeDevice = computed(() =>
  devices.value.find((item) => item.device_id === activeDeviceId.value) ?? null,
)

const activeDeviceSegments = computed(() => deviceSegmentsMap.value[activeDeviceId.value] ?? [])
const activeTodaySegments = computed(() => todayDeviceSegmentsMap.value[activeDeviceId.value] ?? [])

const nowMs = ref(Date.now())
const todayRange = computed(() => localDay(nowMs.value))
const daySeconds = computed(() => (todayRange.value.endMs - todayRange.value.startMs) / 1000)

// Keep the open playlist pinned to its day. Refresh before the next playback.
function refreshPlaybackDay() {
  const now = Date.now()
  if (now >= todayRange.value.startMs && now < todayRange.value.endMs) return
  nowMs.value = now
  todayDeviceSegmentsMap.value = {}
  resetPlayback(true)
}

const todaySegments = computed(() => {
  const device = activeDevice.value
  if (!device) {
    return []
  }
  return [...activeTodaySegments.value]
    .filter((segment) => {
      const startMs = segment.start_time * 1000
      const endMs = startMs + segment.duration * 1000
      return endMs > todayRange.value.startMs && startMs < todayRange.value.endMs
    })
    .sort((a, b) => a.start_time - b.start_time)
})

const currentSegment = computed(() =>
  todaySegments.value.find((segment) => segment.id === currentSegmentId.value) ?? null,
)

const currentSegmentIndex = computed(() =>
  todaySegments.value.findIndex((segment) => segment.id === currentSegmentId.value) + 1,
)

const activeSegments = computed(() => {
  if (!activeDevice.value) {
    return []
  }
  return [...activeDeviceSegments.value].sort((a, b) => b.start_time - a.start_time)
})

const pagedSegments = computed(() => activeSegments.value)

const currentTimelineLabel = computed(() => formatDaySecond(timelineSecond.value))

const currentSegmentElapsed = computed(() => {
  if (!currentSegment.value) {
    return '未播放'
  }
  return `${formatDuration(currentPlayerTimeInSegment())} / ${formatDuration(currentSegment.value.duration)}`
})

const timelineBackground = computed(() => buildTimelineBackground(todaySegments.value))

// The zoomed timeline content is `zoom * 100%` wide inside a horizontally
// scrollable viewport, so 1× fills the track and higher zooms spread the day
// across more pixels for precise seeking.
const timelineContentStyle = computed(() => ({ width: `${timelineZoom.value * 100}%` }))

const timelineTicks = computed(() => {
  const step = tickStepSeconds(timelineZoom.value)
  const ticks: { second: number; leftPct: number; label: string; transform: string }[] = []
  for (let second = 0; second <= daySeconds.value; second += step) {
    const leftPct = (second / daySeconds.value) * 100
    const transform =
      second === 0 ? 'translateX(0)' : leftPct >= 100 ? 'translateX(-100%)' : 'translateX(-50%)'
    ticks.push({ second, leftPct, label: formatTickLabel(second), transform })
  }
  return ticks
})

onMounted(() => {
  void loadPlayback()
})

onBeforeUnmount(() => {
  stopPlayer()
  stopTimelineDrag()
})

watch(activeDeviceId, () => {
  selectedSegments.value = []
  resetPlayback(false)
  pageFirst.value = 0
  activeDeviceSegmentsTotal.value = 0
  void ensureDeviceSegments(activeDeviceId.value)
})

watch(
  [() => currentPlayerUrl.value, () => playbackVisible.value, () => playbackMode.value],
  async ([url, visible]) => {
    if (!visible) {
      stopPlayer()
      return
    }
    if (!url) {
      stopPlayer()
      return
    }
    await nextTick()
    await attachPlayerSource()
  },
)

// While zoomed in, keep the moving playback marker within the scrolled viewport.
watch(timelineSecond, (second) => {
  if (timelineZoom.value <= 1 || isDraggingTimeline.value) {
    return
  }
  const scroll = timelineScrollRef.value
  if (!scroll) {
    return
  }
  const x = (second / daySeconds.value) * scroll.scrollWidth
  const viewLeft = scroll.scrollLeft
  const viewRight = viewLeft + scroll.clientWidth
  if (x < viewLeft + 40 || x > viewRight - 40) {
    scroll.scrollLeft = x - scroll.clientWidth / 2
  }
})

async function loadPlayback() {
  loading.value = true
  try {
    const response = await listPlayback({
      page: devicePage.value,
      page_size: devicePageSize.value,
    })
    devices.value = response.items
    totalDevices.value = response.total
    if (activeDevice.value) {
      await ensureDeviceSegments(activeDeviceId.value)
    } else {
      activeDeviceId.value = devices.value[0]?.device_id ?? ''
    }
  } catch (error) {
    appToast.errorFrom('加载失败', error, '回放列表加载失败')
  } finally {
    loading.value = false
  }
}

async function refreshPlayback() {
  if (!playbackVisible.value) {
    todayDeviceSegmentsMap.value = {}
  }
  await loadPlayback()
}

let segmentRequest = 0
async function ensureDeviceSegments(deviceId: string) {
  const request = ++segmentRequest
  if (!deviceId) {
    segmentLoading.value = false
    return
  }
  segmentLoading.value = true
  try {
    const response = await listDevicePlaybackSegments(deviceId, {
      page: Math.floor(pageFirst.value / pageRows.value) + 1,
      page_size: pageRows.value,
    })
    if (request !== segmentRequest) return
    deviceSegmentsMap.value = {
      ...deviceSegmentsMap.value,
      [deviceId]: response.items,
    }
    activeDeviceSegmentsTotal.value = response.total
  } catch (error) {
    appToast.errorFrom('片段加载失败', error, '设备片段加载失败')
  } finally {
    if (request === segmentRequest) segmentLoading.value = false
  }
}

async function ensureTodayDeviceSegments(deviceId: string, force = false) {
  if (!playbackVisible.value) refreshPlaybackDay()
  if (!deviceId || (!force && todayDeviceSegmentsMap.value[deviceId])) {
    return
  }
  try {
    const day = todayRange.value.startMs
    const segments = await listTodayDevicePlaybackSegments(deviceId)
    if (day !== todayRange.value.startMs) return
    todayDeviceSegmentsMap.value = {
      ...todayDeviceSegmentsMap.value,
      [deviceId]: segments,
    }
    const firstSegment = todaySegments.value[0]
    if (activeDeviceId.value === deviceId) {
      timelineSecond.value = firstSegment ? segmentStartInDay(firstSegment) : 0
    }
  } catch (error) {
    appToast.errorFrom('时间轴加载失败', error, '当天时间轴片段加载失败')
  }
}

async function refreshAfterDelete(deletedIds: string[], stopActivePlayer = false) {
  // If a segment that is currently loaded was deleted, tear the player down so
  // it does not keep playing a now-missing file.
  if (stopActivePlayer || deletedIds.includes(currentSegmentId.value)) {
    stopPlayer()
    playbackVisible.value = false
    resetPlayback(true)
  }
  selectedSegmentIds.value = []
  const deviceId = activeDeviceId.value
  if (deviceId) {
    // Force the cached "today" timeline to reload.
    const todayMap = { ...todayDeviceSegmentsMap.value }
    delete todayMap[deviceId]
    todayDeviceSegmentsMap.value = todayMap
    await ensureDeviceSegments(deviceId)
    await ensureTodayDeviceSegments(deviceId)
  }
  await loadPlayback()
}

function confirmDeleteSegment(segment: PlaybackSegmentItem) {
  confirm.require({
    header: '删除片段',
    message: `确认删除片段“${segment.file_name}"吗？此操作不可恢复。`,
    icon: 'pi pi-exclamation-triangle',
    rejectLabel: '取消',
    acceptLabel: '删除',
    acceptClass: 'p-button-danger',
    accept: async () => {
      try {
        await deletePlaybackSegment(segment.id)
        appToast.success('删除成功', '录制片段已删除')
        await refreshAfterDelete([segment.id])
      } catch (error) {
        appToast.errorFrom('删除失败', error, '录制片段删除失败')
      }
    },
  })
}

function confirmDeleteSelectedSegments() {
  const ids = [...selectedSegmentIds.value]
  if (!ids.length) {
    return
  }
  confirm.require({
    header: '批量删除片段',
    message: `确认删除选中的 ${ids.length} 个录制片段吗？此操作不可恢复。`,
    icon: 'pi pi-exclamation-triangle',
    rejectLabel: '取消',
    acceptLabel: '删除',
    acceptClass: 'p-button-danger',
    accept: async () => {
      try {
        const result = await deletePlaybackSegments(ids)
        appToast.success('删除成功', `已删除 ${result.deleted} 个录制片段`)
        await refreshAfterDelete(ids)
      } catch (error) {
        appToast.errorFrom('删除失败', error, '批量删除录制片段失败')
      }
    },
  })
}

function confirmDeleteAllSegments() {
  const device = activeDevice.value
  if (!device) {
    return
  }
  confirm.require({
    header: '删除全部片段',
    message: `确认删除设备“${device.device_name}"的全部录制片段吗？此操作不可恢复。`,
    icon: 'pi pi-exclamation-triangle',
    rejectLabel: '取消',
    acceptLabel: '全部删除',
    acceptClass: 'p-button-danger',
    accept: async () => {
      try {
        const result = await deleteAllDeviceSegments(device.device_id)
        appToast.success('删除成功', `已删除 ${result.deleted} 个录制片段`)
        await refreshAfterDelete([], true)
      } catch (error) {
        appToast.errorFrom('删除失败', error, '删除全部录制片段失败')
      }
    },
  })
}

function formatVideoInfo(segment: PlaybackSegmentItem) {
  const size =
    segment.video_width > 0 && segment.video_height > 0
      ? `${segment.video_width}x${segment.video_height}`
      : '-'
  const fps = segment.video_fps > 0 ? `${segment.video_fps.toFixed(2)} fps` : '-'
  const codec = segment.video_codec || '-'
  const bitrate = segment.video_bit_rate > 0 ? `${segment.video_bit_rate} bps` : '-'
  return `${codec} / ${size} / ${fps} / ${bitrate}`
}

function formatAudioInfo(segment: PlaybackSegmentItem) {
  const codec = segment.audio_codec || '-'
  const sampleRate = segment.audio_sample_rate > 0 ? `${segment.audio_sample_rate} Hz` : '-'
  const channels = segment.audio_channels > 0 ? `${segment.audio_channels} ch` : '-'
  const bitrate = segment.audio_bit_rate > 0 ? `${segment.audio_bit_rate} bps` : '-'
  return `${codec} / ${sampleRate} / ${channels} / ${bitrate}`
}

function formatSegmentRange(segment: PlaybackSegmentItem) {
  return `${formatStartTime(segment.start_time)} - ${formatEndTime(segment)}`
}

function formatEndTime(segment: PlaybackSegmentItem) {
  return formatDateTime((segment.start_time + segment.duration) * 1000)
}

// Keep the signed offset for seeking inside a segment that spans local midnight.
function segmentOffset(segment: PlaybackSegmentItem) {
  return segment.start_time - todayRange.value.startMs / 1000
}

function segmentStartInDay(segment: PlaybackSegmentItem) {
  return Math.max(0, segmentOffset(segment))
}

function segmentEndInDay(segment: PlaybackSegmentItem) {
  return Math.min(daySeconds.value, segmentOffset(segment) + Math.ceil(segment.duration))
}

function dayPosition(segment: PlaybackSegmentItem, elapsed: number) {
  return Math.max(0, Math.min(daySeconds.value, segmentOffset(segment) + elapsed))
}

function buildTimelineBackground(segments: PlaybackSegmentItem[]) {
  if (!segments.length) {
    return 'linear-gradient(90deg, #d1d5db 0%, #d1d5db 100%)'
  }
  const stops: string[] = ['#d1d5db 0%']
  let current = 0
  for (const segment of segments) {
    const start = Math.max(current, segmentStartInDay(segment))
    const end = Math.max(start, segmentEndInDay(segment))
    const startPct = (start / daySeconds.value) * 100
    const endPct = (end / daySeconds.value) * 100
    if (start > current) {
      stops.push(`#d1d5db ${startPct}%`)
    }
    stops.push(`#2563eb ${startPct}%`)
    stops.push(`#38bdf8 ${endPct}%`)
    current = end
  }
  if (current < daySeconds.value) {
    stops.push(`#d1d5db ${(current / daySeconds.value) * 100}%`)
    stops.push('#d1d5db 100%')
  }
  return `linear-gradient(90deg, ${stops.join(', ')})`
}

// hls.js is a bundled dependency loaded via a dynamic import, so Vite
// code-splits it into its own chunk served from our own origin — lazy-loaded
// on first playback, and available offline (the NVR is typically deployed on
// an isolated network). Both playback modes go through HLS on non-Safari
// browsers, so a missing hls.js used to break ALL playback.
async function ensureHlsJs() {
  return (await import('hls.js')).default
}

function stopPlayer() {
  hlsPlayerRef.value?.destroy()
  hlsPlayerRef.value = null
  const player = playerRef.value
  if (!player) {
    return
  }
  player.pause()
  player.removeAttribute('src')
  player.load()
}

async function attachPlayerSource() {
  const player = playerRef.value
  if (!player || !currentPlayerUrl.value) {
    return
  }
  stopPlayer()

  // Both modes play an m3u8 over HLS. A single segment is a one-entry VOD
  // playlist (the whole .ts, no byte-range split): hls.js reads the duration
  // from EXTINF so the seekbar is a proper VOD bar, and one contiguous segment
  // means no mid-GOP boundaries to stutter on. Daily playback is the multi-entry
  // playlist. Prefer hls.js: Chromium can advertise native HLS yet stall at
  // discontinuities in recorded playlists. Native HLS remains the fallback.
  const Hls = await ensureHlsJs()
  if (!Hls?.isSupported()) {
    if (player.canPlayType('application/vnd.apple.mpegurl')) {
      player.src = currentPlayerUrl.value
      player.load()
      return
    }
    throw new Error('当前浏览器不支持 HLS 播放')
  }
  // Player URLs already carry `?token=`; the Authorization header is a
  // second channel so playlist fetches stay authenticated even if a URL
  // without the query slips through.
  const hls = new Hls({
    xhrSetup: (xhr) => {
      const token = getAuthToken()
      if (token) {
        xhr.setRequestHeader('Authorization', `Bearer ${token}`)
      }
    },
  })
  hls.on(Hls.Events.ERROR, (_event, data) => {
    if (data.fatal) {
      onPlaybackError()
    }
  })
  hls.loadSource(currentPlayerUrl.value)
  hls.attachMedia(player)
  hlsPlayerRef.value = hls
}

function onPlaybackError() {
  // A missing/deleted segment (backend returns 500) or otherwise unplayable
  // source must not look like normal, ongoing playback — surface it and reset
  // the player. The guard makes this idempotent and ignores the teardown that
  // setting `currentPlayerUrl` to empty triggers.
  if (!currentPlayerUrl.value) {
    return
  }
  currentPlayerUrl.value = ''
  currentSegmentId.value = ''
  stopPlayer()
  appToast.error('回放失败', '该片段不存在或无法播放')
}

function startTimelineDrag(event: PointerEvent) {
  isDraggingTimeline.value = true
  updateTimelineFromPointer(event.clientX)
  window.addEventListener('pointermove', onTimelineDrag)
  window.addEventListener('pointerup', stopTimelineDrag, { once: true })
}

function onTimelineDrag(event: PointerEvent) {
  updateTimelineFromPointer(event.clientX)
}

function stopTimelineDrag() {
  if (isDraggingTimeline.value) {
    isDraggingTimeline.value = false
    void openPlaylistPlayback(timelineSecond.value)
  }
  window.removeEventListener('pointermove', onTimelineDrag)
}

function updateTimelineFromPointer(clientX: number) {
  const track = timelineTrackRef.value
  if (!track) {
    return
  }
  // `track` spans the full (possibly zoomed) day width; its rect already
  // accounts for horizontal scroll, so this maps a click to a day-second.
  const rect = track.getBoundingClientRect()
  const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width))
  timelineSecond.value = Math.round(ratio * daySeconds.value)
}

// Coarser ticks when zoomed out, finer as the day widens, so labels stay legible.
function tickStepSeconds(zoom: number) {
  if (zoom >= 32) return 60
  if (zoom >= 16) return 300
  if (zoom >= 8) return 900
  if (zoom >= 4) return 1800
  if (zoom >= 2) return 3600
  return 7200
}

function formatTickLabel(second: number) {
  return formatDaySecond(second).slice(0, 5)
}

function clampZoom(zoom: number) {
  return Math.min(TIMELINE_MAX_ZOOM, Math.max(1, zoom))
}

function centerTimelineOn(second: number) {
  const scroll = timelineScrollRef.value
  if (!scroll) {
    return
  }
  const ratio = Math.max(0, Math.min(1, second / daySeconds.value))
  scroll.scrollLeft = ratio * scroll.scrollWidth - scroll.clientWidth / 2
}

async function applyTimelineZoom(nextZoom: number, anchorSecond: number) {
  const zoom = clampZoom(nextZoom)
  if (zoom === timelineZoom.value) {
    return
  }
  timelineZoom.value = zoom
  await nextTick()
  centerTimelineOn(anchorSecond)
}

function zoomInTimeline() {
  void applyTimelineZoom(timelineZoom.value * 2, timelineSecond.value)
}

function zoomOutTimeline() {
  void applyTimelineZoom(timelineZoom.value / 2, timelineSecond.value)
}

function resetTimelineZoom() {
  timelineZoom.value = 1
  void nextTick(() => {
    if (timelineScrollRef.value) {
      timelineScrollRef.value.scrollLeft = 0
    }
  })
}

// Wheel over the timeline zooms in/out, anchored on the cursor so the second
// under the pointer stays put. `@wheel.prevent` keeps the page from scrolling.
function onTimelineWheel(event: WheelEvent) {
  const scroll = timelineScrollRef.value
  if (!scroll) {
    return
  }
  const rect = scroll.getBoundingClientRect()
  const anchorSecond =
    ((event.clientX - rect.left + scroll.scrollLeft) / scroll.scrollWidth) * daySeconds.value
  const zoom = clampZoom(timelineZoom.value * (event.deltaY < 0 ? 1.3 : 1 / 1.3))
  if (zoom === timelineZoom.value) {
    return
  }
  timelineZoom.value = zoom
  void nextTick(() => {
    const el = timelineScrollRef.value
    if (!el) {
      return
    }
    el.scrollLeft = (anchorSecond / daySeconds.value) * el.scrollWidth - (event.clientX - rect.left)
  })
}

function resolveTimelineTarget(targetSecond: number) {
  const segment = findClosestSegment(targetSecond)
  if (!segment) {
    return null
  }
  const start = segmentStartInDay(segment)
  const end = segmentEndInDay(segment)
  const daySecond = targetSecond >= start && targetSecond <= end ? targetSecond : start
  const offset = daySecond - segmentOffset(segment)
  return {
    segment,
    offset,
    daySecond,
    playlistSecond: playlistSecondBySegment(segment.id, offset),
  }
}

function findClosestSegment(targetSecond: number) {
  if (!todaySegments.value.length) {
    return null
  }
  let best = todaySegments.value[0]
  let bestDistance = Number.POSITIVE_INFINITY
  for (const segment of todaySegments.value) {
    const start = segmentStartInDay(segment)
    const end = segmentEndInDay(segment)
    const distance =
      targetSecond < start ? start - targetSecond : targetSecond > end ? targetSecond - end : 0
    if (distance < bestDistance) {
      best = segment
      bestDistance = distance
      if (distance === 0) {
        break
      }
    }
  }
  return best
}

async function playSegment(segment: PlaybackSegmentItem, offsetSecond = 0, autoplay = true) {
  // Ended events resolve the next recording from the full daily timeline.
  const deviceId = activeDeviceId.value
  await ensureTodayDeviceSegments(deviceId)
  if (activeDeviceId.value !== deviceId) {
    return
  }
  playbackMode.value = 'segment'
  const nextUrl = buildPlaybackSegmentPlaylistUrl(segment.id)
  pendingSeekSecond.value = Math.max(0, Math.min(offsetSecond, Math.max(segment.duration - 0.1, 0)))
  currentSegmentId.value = segment.id
  currentPlaybackSecond.value = pendingSeekSecond.value
  timelineSecond.value = dayPosition(segment, pendingSeekSecond.value)
  playbackVisible.value = true

  if (currentPlayerUrl.value !== nextUrl) {
    currentPlayerUrl.value = nextUrl
    return
  }

  const player = playerRef.value
  if (!player) {
    return
  }
  player.currentTime = pendingSeekSecond.value
  if (autoplay) {
    try {
      await player.play()
    } catch {
      // ignore autoplay rejection
    }
  }
}

async function openPlaylistPlayback(targetSecond?: number) {
  if (!activeDevice.value) {
    return
  }
  await ensureTodayDeviceSegments(activeDevice.value.device_id, !playbackVisible.value)
  const firstSegment = todaySegments.value[0]
  const baseTarget =
    targetSecond ?? timelineSecond.value ?? (firstSegment ? segmentStartInDay(firstSegment) : 0)
  const resolved = resolveTimelineTarget(baseTarget)
  if (!resolved) {
    appToast.info('暂无片段', '当天没有可播放的录制片段', 1800)
    return
  }

  playbackMode.value = 'playlist'
  currentSegmentId.value = resolved.segment.id
  currentPlaybackSecond.value = resolved.offset
  timelineSecond.value = resolved.daySecond
  pendingSeekSecond.value = resolved.playlistSecond
  playbackVisible.value = true
  const nextUrl = buildPlaybackPlaylistUrl(activeDevice.value.device_id)
  if (currentPlayerUrl.value !== nextUrl) {
    currentPlayerUrl.value = nextUrl
    return
  }
  const player = playerRef.value
  if (!player) {
    return
  }
  player.currentTime = pendingSeekSecond.value
  try {
    await player.play()
  } catch {
    // ignore autoplay rejection
  }
}

function onVideoLoadedMetadata() {
  const player = playerRef.value
  if (!player) {
    return
  }
  if (pendingSeekSecond.value !== null) {
    player.currentTime = pendingSeekSecond.value
    pendingSeekSecond.value = null
  }
  if (currentSegmentId.value) {
    void player.play().catch(() => {})
  }
}

function onVideoTimeUpdate() {
  const player = playerRef.value
  if (!player || isDraggingTimeline.value) {
    return
  }
  if (playbackMode.value === 'playlist') {
    const state = timelineByPlaylistSecond(player.currentTime)
    if (!state) {
      return
    }
    currentSegmentId.value = state.segment.id
    currentPlaybackSecond.value = state.segmentSecond
    timelineSecond.value = state.daySecond
    return
  }
  if (!currentSegment.value) {
    return
  }
  currentPlaybackSecond.value = player.currentTime
  timelineSecond.value = dayPosition(currentSegment.value, player.currentTime)
}

function onVideoEnded() {
  if (!currentSegment.value) {
    return
  }
  const currentIndex = todaySegments.value.findIndex((segment) => segment.id === currentSegment.value?.id)
  const nextSegment = currentIndex >= 0 ? todaySegments.value[currentIndex + 1] : null
  if (nextSegment) {
    void playSegment(nextSegment, 0, true)
  }
}

function currentPlayerTimeInSegment() {
  return currentPlaybackSecond.value
}

function resetPlayback(resetTimeline: boolean) {
  currentSegmentId.value = ''
  currentPlayerUrl.value = ''
  pendingSeekSecond.value = null
  timelineZoom.value = 1
  if (resetTimeline) {
    timelineSecond.value = 0
  }
}

function openDetail(segment: PlaybackSegmentItem) {
  detailSegment.value = segment
  detailVisible.value = true
}

function onPage(event: { first: number; rows: number }) {
  pageFirst.value = event.first
  pageRows.value = event.rows
  deviceSegmentsMap.value = {
    ...deviceSegmentsMap.value,
    [activeDeviceId.value]: [],
  }
  void ensureDeviceSegments(activeDeviceId.value)
}

async function onDevicePage(event: { first: number; rows: number; page: number }) {
  devicePage.value = event.page + 1
  devicePageSize.value = event.rows
  await loadPlayback()
}

function closePlayback() {
  playbackVisible.value = false
  playerRef.value?.pause()
}

function playlistSecondBySegment(segmentId: string, offset = 0) {
  let total = 0
  for (const segment of todaySegments.value) {
    if (segment.id === segmentId) {
      return total + offset
    }
    total += segment.duration
  }
  return total
}

function timelineByPlaylistSecond(playlistSecond: number) {
  let total = 0
  for (const segment of todaySegments.value) {
    const nextTotal = total + segment.duration
    if (playlistSecond < nextTotal) {
      const segmentSecond = Math.max(0, playlistSecond - total)
      return {
        segment,
        segmentSecond,
        daySecond: dayPosition(segment, segmentSecond),
      }
    }
    total = nextTotal
  }
  const lastSegment = todaySegments.value[todaySegments.value.length - 1]
  if (!lastSegment) {
    return null
  }
  return {
    segment: lastSegment,
    segmentSecond: lastSegment.duration,
    daySecond: segmentEndInDay(lastSegment),
  }
}

function formatDaySecond(second: number) {
  if (second >= daySeconds.value) return '24:00:00'
  return formatClock(todayRange.value.startMs + Math.max(0, second) * 1000)
}
</script>

<template>
  <TimedMergeForm
    v-if="mergeView === 'range'"
    :current-device-id="activeDeviceId"
    @back="mergeView = 'list'"
  />
  <RecordMergeTasks
    v-else-if="mergeView"
    :creating="mergeView === 'create'"
    :device="activeDevice"
    :segments="selectedSegments"
    @back="mergeView = null"
    @add="mergeView = 'range'"
    @created="selectedSegments = []; mergeView = 'list'"
  />
  <div v-else class="content-section playback-page">
    <aside class="device-sidebar">
      <div class="sidebar-heading">
        <h1 class="page-title">回放</h1>
        <span>{{ totalDevices }} 台设备</span>
      </div>
      <nav v-if="devices.length" class="device-list" aria-label="回放设备">
        <button
          v-for="device in devices"
          :key="device.device_id"
          type="button"
          :title="device.device_name"
          :aria-current="activeDeviceId === device.device_id ? 'true' : undefined"
          @click="activeDeviceId = device.device_id"
        >
          <i class="pi pi-video" aria-hidden="true" />
          <span class="device-label">{{ device.device_name }}</span>
          <span class="device-count" :aria-label="`${device.segment_count} 个片段`">{{ device.segment_count }}</span>
        </button>
      </nav>
      <Select
        v-if="devices.length"
        v-model="activeDeviceId"
        class="device-picker"
        aria-label="回放设备"
        :options="devices"
        option-label="device_name"
        option-value="device_id"
        size="small"
      >
        <template #option="{ option }">{{ option.device_name }}（{{ option.segment_count }}）</template>
      </Select>
      <Paginator
        v-if="totalDevices > devicePageSize"
        :first="(devicePage - 1) * devicePageSize"
        :rows="devicePageSize"
        :total-records="totalDevices"
        :rows-per-page-options="[12, 24, 48]"
        template="PrevPageLink CurrentPageReport NextPageLink RowsPerPageDropdown"
        current-page-report-template="{currentPage} / {totalPages}"
        class="device-paginator"
        @page="onDevicePage"
      />
    </aside>

    <section :key="activeDeviceId" class="recordings-pane">
      <div class="card-header">
        <div v-if="activeDevice" class="device-info">
          <div class="device-name">{{ activeDevice.device_name }}</div>
          <div class="device-meta">
            <span>{{ activeDevice.device_id }}</span>
            <span>{{ activeDevice.input_type }}</span>
            <span>{{ activeDevice.segment_count }} 个片段</span>
          </div>
        </div>
        <div class="page-actions">
          <Button icon="pi pi-list" label="合并任务" severity="secondary" outlined @click="mergeView = 'list'" />
          <Button icon="pi pi-refresh" severity="secondary" outlined aria-label="刷新" :loading="loading" @click="refreshPlayback" />
        </div>
      </div>

      <div v-if="!loading && !devices.length" class="empty-state">
        <i class="pi pi-video empty-state-icon" />
        <p class="empty-state-text">暂无设备或录制片段数据</p>
      </div>
      <template v-if="activeDevice">
        <div class="segment-actions">
          <Button
            icon="pi pi-window-maximize"
            label="打开回放"
            text
            :disabled="!activeSegments.length"
            @click="openPlaylistPlayback()"
          />
          <span class="segment-actions-spacer" />
          <Button
            v-if="activeDevice && selectedSegments.length"
            :label="`合并选中 (${selectedSegments.length})`"
            icon="pi pi-clone"
            :disabled="selectedSegments.length < 2"
            @click="mergeView = 'create'"
          />
          <Button
            v-if="selectedSegmentIds.length"
            :label="`删除选中 (${selectedSegmentIds.length})`"
            icon="pi pi-trash"
            text
            severity="danger"
            @click="confirmDeleteSelectedSegments"
          />
          <Button
            label="全部删除"
            icon="pi pi-trash"
            text
            severity="danger"
            :disabled="!activeSegments.length"
            @click="confirmDeleteAllSegments"
          />
        </div>

        <div v-if="segmentLoading" class="segment-empty">
          <i class="pi pi-spin pi-spinner" />
          <span>录制片段加载中...</span>
        </div>

        <div v-else-if="!activeSegments.length" class="segment-empty">
          <i class="pi pi-video" />
          <span>当前设备暂无录制片段</span>
        </div>

        <div v-else class="segment-grid">
          <article
            v-for="segment in pagedSegments"
            :key="segment.id"
            class="segment-card"
            :class="{
              'segment-card-active': currentSegmentId === segment.id,
              'segment-card-selected': selectedSegmentIds.includes(segment.id),
            }"
          >
            <label class="segment-select" @click.stop>
              <Checkbox
                v-model="selectedSegmentIds"
                :value="segment.id"
                :input-id="`seg-sel-${segment.id}`"
              />
            </label>
            <button
              type="button"
              class="segment-preview"
              @click="playSegment(segment, 0, true)"
            >
              <div class="segment-preview-placeholder">
                <i class="pi pi-video segment-preview-placeholder-icon" />
                <span class="segment-preview-placeholder-text">{{ formatStartTime(segment.start_time) }}</span>
              </div>
              <span class="segment-duration-badge">{{ formatDuration(segment.duration) }}</span>
              <span class="segment-preview-overlay">
                <i class="pi pi-play-circle" />
                <span>播放片段</span>
              </span>
            </button>

            <div class="segment-card-body">
              <div class="segment-file-name" :title="segment.file_name">{{ segment.file_name }}</div>
              <div class="segment-range">{{ formatSegmentRange(segment) }}</div>

              <div class="segment-metrics">
                <div class="segment-metric">
                  <span class="segment-metric-label">时长</span>
                  <span>{{ formatDuration(segment.duration) }}</span>
                </div>
                <div class="segment-metric">
                  <span class="segment-metric-label">大小</span>
                  <span>{{ formatFileSize(segment.file_size) }}</span>
                </div>
              </div>

              <div class="segment-card-actions">
                <Button
                  icon="pi pi-play"
                  label="播放"
                  size="small"
                  @click="playSegment(segment, 0, true)"
                />
                <Button
                  icon="pi pi-info-circle"
                  label="详情"
                  text
                  size="small"
                  @click="openDetail(segment)"
                />
                <Button
                  icon="pi pi-trash"
                  label="删除"
                  text
                  size="small"
                  severity="danger"
                  @click="confirmDeleteSegment(segment)"
                />
              </div>
            </div>
          </article>
        </div>

        <Paginator
          v-if="activeDeviceSegmentsTotal > pageRows"
          :first="pageFirst"
          :rows="pageRows"
          :total-records="activeDeviceSegmentsTotal"
          :rows-per-page-options="[8, 12, 24]"
          template="PrevPageLink PageLinks NextPageLink RowsPerPageDropdown"
          class="segment-paginator"
          @page="onPage"
        />
      </template>
    </section>

    <Dialog
      v-model:visible="playbackVisible"
      modal
      maximizable
      dismissable-mask
      header="回放"
      class="playback-dialog"
      :style="{ width: '100vw', height: '100vh', maxWidth: '100vw', maxHeight: '100vh' }"
      :content-style="{ padding: '0', height: 'calc(100vh - 3.5rem)' }"
      @hide="closePlayback"
    >
      <div class="player-shell player-shell-dialog" :class="{ 'player-shell-segment': playbackMode === 'segment' }">
        <div class="player-panel player-panel-dialog">
          <video
            ref="playerRef"
            class="video-player"
            controls
            autoplay
            playsinline
            preload="auto"
            @loadedmetadata="onVideoLoadedMetadata"
            @timeupdate="onVideoTimeUpdate"
            @ended="onVideoEnded"
            @error="onPlaybackError"
          />
          <div v-if="!currentPlayerUrl" class="player-empty">
            点击下方播放按钮，或拖动当天时间轴开始回放。
          </div>
        </div>

        <div v-if="playbackMode === 'playlist'" class="timeline-card timeline-card-dialog">
          <div class="timeline-header">
            <div>
              <div class="timeline-title">当天时间轴 · {{ timeZone }}</div>
              <div class="timeline-subtitle">
                蓝色表示有录制片段，灰色表示无数据。当前定位：{{ currentTimelineLabel }}。
                当前模式：{{ playbackMode === 'playlist' ? 'm3u8 连续回放' : 'TS 单片段播放' }}
              </div>
            </div>
            <div class="timeline-stats">
              <Tag severity="info" :value="`${currentSegmentIndex} / ${todaySegments.length}`" />
              <Tag severity="contrast" :value="currentSegmentElapsed" />
            </div>
          </div>

          <div class="timeline-track-shell">
            <div class="timeline-zoom-controls">
              <span class="timeline-zoom-label">
                刻度 {{ timelineZoom < 10 ? timelineZoom.toFixed(1) : Math.round(timelineZoom) }}×
              </span>
              <Button
                icon="pi pi-search-minus"
                text
                rounded
                size="small"
                aria-label="缩小刻度"
                :disabled="timelineZoom <= 1"
                @click="zoomOutTimeline"
              />
              <Button
                icon="pi pi-search-plus"
                text
                rounded
                size="small"
                aria-label="放大刻度"
                :disabled="timelineZoom >= TIMELINE_MAX_ZOOM"
                @click="zoomInTimeline"
              />
              <Button
                icon="pi pi-refresh"
                label="刻度还原"
                text
                size="small"
                :disabled="timelineZoom === 1"
                @click="resetTimelineZoom"
              />
            </div>
            <div ref="timelineScrollRef" class="timeline-scroll" @wheel.prevent="onTimelineWheel">
              <div class="timeline-content" :style="timelineContentStyle">
                <div class="timeline-scale">
                  <span
                    v-for="tick in timelineTicks"
                    :key="tick.second"
                    class="timeline-tick"
                    :style="{ left: `${tick.leftPct}%`, transform: tick.transform }"
                  >
                    {{ tick.label }}
                  </span>
                </div>
                <div
                  ref="timelineTrackRef"
                  class="timeline-track"
                  @pointerdown="startTimelineDrag"
                >
                  <div class="timeline-track-background" :style="{ background: timelineBackground }" />
                  <div
                    class="timeline-marker"
                    :style="{ left: `${(timelineSecond / daySeconds) * 100}%` }"
                  >
                    <span class="timeline-marker-line" />
                    <span class="timeline-marker-dot" />
                  </div>
                </div>
              </div>
            </div>
          </div>

          <div class="timeline-hint-row">
            <Tag severity="secondary" value="灰色: 无片段" />
            <Tag severity="info" value="蓝色: 有片段" />
            <Tag severity="contrast" value="滚轮/按钮缩放刻度" />
            <Button
              icon="pi pi-history"
              label="使用当天连续回放"
              text
              size="small"
              :disabled="!todaySegments.length"
              @click="openPlaylistPlayback()"
            />
          </div>
        </div>

        <div v-else class="segment-player-footer">
          <Tag severity="info" value="单片段播放" />
          <span class="segment-player-footer-text">
            当前片段使用浏览器原生进度条和控制条。
          </span>
        </div>
      </div>
    </Dialog>

    <Dialog
      v-model:visible="detailVisible"
      modal
      header="片段详情"
      class="segment-detail-dialog"
      :style="{ width: 'min(42rem, calc(100vw - 2rem))' }"
    >
      <div v-if="detailSegment" class="detail-grid">
        <div class="detail-item">
          <span class="detail-label">文件名</span>
          <span class="mono-text">{{ detailSegment.file_name }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">开始时间</span>
          <span>{{ formatStartTime(detailSegment.start_time) }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">结束时间</span>
          <span>{{ formatEndTime(detailSegment) }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">时长</span>
          <span>{{ formatDuration(detailSegment.duration) }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">文件大小</span>
          <span>{{ formatFileSize(detailSegment.file_size) }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">视频信息</span>
          <span>{{ formatVideoInfo(detailSegment) }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">音频信息</span>
          <span>{{ formatAudioInfo(detailSegment) }}</span>
        </div>
        <div class="detail-item detail-item-full">
          <span class="detail-label">文件路径</span>
          <span class="mono-text">{{ detailSegment.file_path }}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">入库时间</span>
          <span>{{ formatDateTime(detailSegment.update_time) }}</span>
        </div>
      </div>
    </Dialog>
  </div>
</template>

<style scoped>
.playback-page {
  display: grid;
  grid-template-columns: 13.375rem minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr);
  height: 100%;
  border: 1px solid rgb(148 163 184 / 15%);
  border-radius: 0.75rem;
  overflow: hidden;
  background: rgb(15 23 42 / 32%);
}

.device-sidebar {
  display: flex;
  flex-direction: column;
  min-width: 0;
  padding: 0.75rem;
  background: rgb(15 23 42 / 55%);
  border-right: 1px solid rgb(148 163 184 / 15%);
}

.sidebar-heading {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: 0.5rem 0.625rem 1rem;
  color: #94a3b8;
  font-size: 0.75rem;
}

.sidebar-heading h1 {
  margin: 0;
  font-size: 1rem;
}

.device-list {
  display: grid;
  gap: 0.125rem;
  overflow-y: auto;
}

.device-list button {
  display: flex;
  align-items: center;
  gap: 0.625rem;
  min-width: 0;
  min-height: 2.25rem;
  padding: 0 0.625rem;
  border: 0;
  border-radius: 0.375rem;
  background: transparent;
  color: #94a3b8;
  font: inherit;
  font-size: 0.875rem;
  cursor: pointer;
}

.device-list button:hover {
  background: rgb(148 163 184 / 10%);
  color: #e2e8f0;
}

.device-list button[aria-current] {
  background: rgb(56 189 248 / 13%);
  color: #e2e8f0;
  font-weight: 600;
}

.device-list button[aria-current] i {
  color: #38bdf8;
}

.device-list button:focus-visible {
  outline: 2px solid #38bdf8;
  outline-offset: -2px;
}

.device-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.device-count {
  margin-left: auto;
  font-size: 0.75rem;
  font-variant-numeric: tabular-nums;
}

.device-sidebar .device-picker {
  display: none;
}

.device-paginator {
  margin-top: auto;
  padding-top: 0.5rem;
}

.device-paginator :deep(.p-paginator) {
  padding: 0;
  background: transparent;
}

.recordings-pane {
  overflow-y: auto;
  min-width: 0;
  padding: 1.75rem;
}

.card-header {
  margin-bottom: 1rem;
  flex-wrap: wrap;
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 1rem;
  padding-bottom: 1rem;
  border-bottom: 1px solid rgb(148 163 184 / 10%);
}

.device-info {
  flex: 1 1 12rem;
  overflow-wrap: anywhere;
}

.device-name {
  font-size: 0.9375rem;
  font-weight: 600;
  color: #e2e8f0;
  margin-bottom: 0.25rem;
}

.device-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 0.75rem;
  color: #64748b;
  font-size: 0.75rem;
}

.segment-actions {
  flex-wrap: wrap;
  display: flex;
  align-items: center;
  gap: 0.25rem;
  margin-bottom: 1rem;
}

.segment-actions-spacer {
  flex: 1 1 auto;
}

.segment-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(18rem, 100%), 1fr));
  gap: 1rem;
}

.segment-card {
  position: relative;
  overflow: hidden;
  border-radius: 1rem;
  border: 1px solid rgb(148 163 184 / 10%);
  background: rgb(15 23 42 / 40%);
  backdrop-filter: blur(12px);
  box-shadow: 0 4px 12px rgb(0 0 0 / 20%);
  transition: all 0.3s;
}

.segment-card:hover {
  border-color: rgb(148 163 184 / 20%);
  box-shadow: 0 8px 24px rgb(0 0 0 / 30%);
}

.segment-card-active {
  border-color: rgb(59 130 246 / 50%);
  box-shadow: 0 8px 24px rgb(59 130 246 / 30%);
}

.segment-card-selected {
  border-color: rgb(59 130 246 / 45%);
  box-shadow: 0 8px 24px rgb(59 130 246 / 22%);
}

.segment-select {
  position: absolute;
  top: 0.5rem;
  left: 0.5rem;
  z-index: 2;
  display: inline-flex;
  padding: 0.15rem;
  border-radius: 0.4rem;
  background: rgb(2 6 23 / 55%);
  backdrop-filter: blur(4px);
  cursor: pointer;
}

.segment-preview {
  position: relative;
  display: block;
  width: 100%;
  padding: 0;
  border: 0;
  background: linear-gradient(160deg, rgb(15 23 42), rgb(30 41 59));
  cursor: pointer;
}

.segment-preview-placeholder {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  width: 100%;
  aspect-ratio: 16 / 9;
  gap: 0.75rem;
  color: rgb(226 232 240);
  background:
    radial-gradient(circle at top left, rgb(59 130 246 / 28%), transparent 38%),
    linear-gradient(160deg, rgb(15 23 42), rgb(30 41 59));
}

.segment-preview-placeholder-icon {
  font-size: 2rem;
}

.segment-preview-placeholder-text {
  font-size: 0.875rem;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.segment-preview-overlay {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 0.5rem;
  color: #fff;
  background: linear-gradient(180deg, transparent, rgb(15 23 42 / 55%));
  opacity: 0;
  transition: opacity 0.18s ease;
}

.segment-preview:hover .segment-preview-overlay {
  opacity: 1;
}

.segment-duration-badge {
  position: absolute;
  top: 0.75rem;
  right: 0.75rem;
  padding: 0.25rem 0.5rem;
  border-radius: 999px;
  background: rgb(15 23 42 / 78%);
  color: #fff;
  font-size: 0.75rem;
  font-weight: 600;
}

.segment-card-body {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
  padding: 1rem;
}

.segment-file-name {
  font-size: 0.875rem;
  font-weight: 600;
  color: #e2e8f0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.segment-range {
  font-size: 0.8125rem;
  color: #64748b;
  line-height: 1.5;
}

.segment-metrics {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 0.75rem;
}

.segment-metric {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
  min-width: 0;
  font-size: 0.8125rem;
  color: #cbd5e1;
}

.segment-metric-label {
  color: #64748b;
  font-size: 0.6875rem;
  text-transform: uppercase;
  letter-spacing: 0.05em;
}

.segment-card-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
}

/* Player and timeline styles */
.player-shell {
  display: grid;
  grid-template-columns: minmax(0, 1.25fr) minmax(20rem, 0.95fr);
  gap: 1rem;
  margin-bottom: 1rem;
}

.player-shell-dialog {
  height: 100%;
  margin-bottom: 0;
  padding: 1rem 0.5rem;
  grid-template-columns: 1fr;
  grid-template-rows: minmax(0, 1fr) auto;
}

.player-shell-segment {
  grid-template-rows: minmax(0, 1fr) auto;
}

:deep(.playback-dialog) {
  overflow: hidden;
  background:
    radial-gradient(circle at 10% 0%, rgb(59 130 246 / 16%), transparent 34rem),
    linear-gradient(145deg, rgb(2 6 23 / 99%), rgb(15 23 42 / 98%));
  border: 1px solid rgb(96 165 250 / 20%);
  box-shadow: 0 30px 90px rgb(2 6 23 / 72%);
}

:deep(.playback-dialog .p-dialog-header) {
  height: 3.5rem;
  padding: 0 1.25rem;
  background: linear-gradient(180deg, rgb(15 23 42 / 92%), rgb(15 23 42 / 76%));
  backdrop-filter: blur(12px);
  border-bottom: 1px solid rgb(148 163 184 / 12%);
  color: #e2e8f0;
}

:deep(.playback-dialog .p-dialog-title) {
  color: #e2e8f0;
  font-size: 0.95rem;
  font-weight: 700;
  letter-spacing: -0.01em;
}

:deep(.playback-dialog .p-dialog-header-actions) {
  gap: 0.25rem;
}

:deep(.playback-dialog .p-dialog-header-icon) {
  width: 2rem;
  height: 2rem;
  color: #94a3b8;
  border-radius: 0.55rem;
}

:deep(.playback-dialog .p-dialog-header-icon:hover) {
  color: #e2e8f0;
  background: rgb(148 163 184 / 12%);
}

:deep(.playback-dialog .p-dialog-content) {
  background:
    linear-gradient(180deg, rgb(15 23 42 / 42%), rgb(2 6 23 / 46%)),
    rgb(2 6 23);
  color: #cbd5e1;
}

.player-panel {
  position: relative;
  min-height: 20rem;
  border-radius: 1rem;
  overflow: hidden;
  background:
    radial-gradient(circle at top left, rgb(37 99 235 / 18%), transparent 42%),
    linear-gradient(160deg, rgb(15 23 42), rgb(17 24 39));
  border: 1px solid rgb(148 163 184 / 25%);
}

.player-panel-dialog {
  min-height: 0;
  height: 100%;
  border-color: rgb(96 165 250 / 20%);
  box-shadow:
    0 18px 54px rgb(2 6 23 / 58%),
    inset 0 1px 0 rgb(226 232 240 / 5%);
}

.video-player {
  display: block;
  width: 100%;
  aspect-ratio: 16 / 9;
  height: 100%;
  background: transparent;
}

.player-empty {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 1.5rem;
  color: rgb(226 232 240);
  text-align: center;
}

.timeline-card {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  padding: 1rem;
  border-radius: 1rem;
  border: 1px solid rgb(148 163 184 / 10%);
  background: rgb(15 23 42 / 40%);
  backdrop-filter: blur(12px);
}

.timeline-card-dialog {
  min-height: 0;
  height: auto;

  /* Trim horizontal padding so the draggable timeline track is as wide as
     possible across the full-screen playback dialog. */
  padding: 1rem 0.5rem;
  background:
    radial-gradient(circle at 0% 0%, rgb(59 130 246 / 12%), transparent 22rem),
    rgb(15 23 42 / 64%);
  border-color: rgb(148 163 184 / 14%);
  box-shadow:
    0 14px 40px rgb(2 6 23 / 36%),
    inset 0 1px 0 rgb(226 232 240 / 5%);
}

.segment-player-footer {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 0 0.25rem 0.25rem;
  color: #94a3b8;
  font-size: 0.8125rem;
}

.segment-player-footer-text {
  line-height: 1.5;
}

.timeline-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 1rem;
}

.timeline-title {
  font-size: 0.9375rem;
  font-weight: 600;
  color: #e2e8f0;
}

.timeline-subtitle {
  margin-top: 0.25rem;
  color: #94a3b8;
  font-size: 0.8125rem;
  line-height: 1.5;
}

.timeline-stats {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}

.timeline-track-shell {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
}

.timeline-zoom-controls {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  justify-content: flex-end;
}

.timeline-zoom-label {
  margin-right: auto;
  color: #94a3b8;
  font-size: 0.75rem;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.timeline-scroll {
  padding-bottom: 0.35rem;
  overflow: auto hidden;
  scrollbar-width: auto;
  scrollbar-color: auto;
}

.timeline-scroll::-webkit-scrollbar {
  height: 1.2rem;
}

.timeline-scroll::-webkit-scrollbar-thumb {
  background: rgb(96 165 250 / 55%);
  border-radius: 999px;
}

.timeline-content {
  position: relative;
  min-width: 100%;
}

.timeline-scale {
  position: relative;
  height: 1rem;
  margin-bottom: 0.3rem;
  color: #64748b;
  font-size: 0.6875rem;
  font-weight: 500;
}

.timeline-tick {
  position: absolute;
  top: 0;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

.timeline-track {
  position: relative;
  height: 3.25rem;
  cursor: pointer;
}

.timeline-track-background {
  position: absolute;
  left: 0;
  right: 0;
  top: 1.35rem;
  height: 0.95rem;
  border-radius: 999px;
  border: 1px solid rgb(148 163 184 / 20%);
  overflow: hidden;
}

.timeline-marker {
  position: absolute;
  top: 0;
  transform: translateX(-50%);
  pointer-events: none;
}

.timeline-marker-line {
  display: block;
  width: 2px;
  height: 2.85rem;
  margin: 0 auto;
  background: #3b82f6;
  box-shadow: 0 0 8px rgb(59 130 246 / 60%);
}

.timeline-marker-dot {
  display: block;
  width: 0.85rem;
  height: 0.85rem;
  margin: -0.15rem auto 0;
  border-radius: 999px;
  background: #3b82f6;
  box-shadow: 0 0 0 3px rgb(59 130 246 / 30%);
}

.timeline-hint-row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
}

.detail-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 1rem;
}

:deep(.segment-detail-dialog) {
  overflow: hidden;
  background:
    radial-gradient(circle at 12% 0%, rgb(59 130 246 / 14%), transparent 28rem),
    linear-gradient(145deg, rgb(15 23 42 / 98%), rgb(30 41 59 / 94%));
  border: 1px solid rgb(96 165 250 / 20%);
  border-radius: 1rem;
  box-shadow:
    0 28px 80px rgb(2 6 23 / 68%),
    inset 0 1px 0 rgb(226 232 240 / 8%);
}

:deep(.segment-detail-dialog .p-dialog-header) {
  padding: 1.25rem 1.35rem 1rem;
  background: linear-gradient(180deg, rgb(30 41 59 / 62%), rgb(15 23 42 / 0%));
  border-bottom: 1px solid rgb(148 163 184 / 12%);
}

:deep(.segment-detail-dialog .p-dialog-title) {
  color: #e2e8f0;
  font-size: 1rem;
  font-weight: 700;
}

:deep(.segment-detail-dialog .p-dialog-content) {
  padding: 1.35rem;
  background: transparent;
  color: #cbd5e1;
}

:deep(.segment-detail-dialog .p-dialog-header-close) {
  width: 2rem;
  height: 2rem;
  color: #94a3b8;
  border-radius: 0.55rem;
}

:deep(.segment-detail-dialog .p-dialog-header-close:hover) {
  color: #e2e8f0;
  background: rgb(148 163 184 / 12%);
}

.detail-item {
  display: flex;
  flex-direction: column;
  gap: 0.375rem;
  min-width: 0;
  padding: 0.875rem;
  color: #cbd5e1;
  background: rgb(15 23 42 / 42%);
  border: 1px solid rgb(148 163 184 / 10%);
  border-radius: 0.75rem;
}

.detail-item-full {
  grid-column: 1 / -1;
}

.detail-label {
  font-size: 0.75rem;
  color: var(--p-text-muted-color);
}

.segment-paginator {
  margin-top: 1rem;
}

@media (width <= 1024px) {
  .player-shell {
    grid-template-columns: 1fr;
  }

  .player-shell-dialog {
    grid-template-columns: 1fr;
    grid-template-rows: minmax(0, 1fr) auto;
  }
}

@media (width <= 768px) {
  .playback-page {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr);
  }

  .device-sidebar {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: 0.5rem;
    border-right: 0;
    border-bottom: 1px solid rgb(148 163 184 / 15%);
  }

  .sidebar-heading {
    margin: 0 0.25rem;
  }

  .device-list,
  .sidebar-heading span {
    display: none;
  }

  .device-sidebar .device-picker {
    display: inline-flex;
    justify-self: end;
    max-width: 100%;
    min-width: min(9rem, 100%);
  }

  .device-paginator {
    grid-column: 1 / -1;
  }

  .recordings-pane {
    padding: 1rem;
  }

  .page-actions {
    width: auto;
    flex-direction: row;
    align-items: center;
  }

  .timeline-header,
  .timeline-stats,
  .segment-player-footer,
  .detail-grid {
    display: flex;
    flex-direction: column;
  }

  .segment-card-actions {
    flex-wrap: wrap;
  }

  .detail-grid {
    gap: 0.75rem;
  }
}
</style>
