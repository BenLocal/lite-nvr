<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import ProgressBar from 'primevue/progressbar'
import Tag from 'primevue/tag'
import {
  createMergeTask, listMergeTasks, mergeDownloadUrl, renameMergeTask, updateMergeTask,
  type DevicePlaybackItem, type MergeTask, type PlaybackSegmentItem,
} from '../api/playback'
import { formatDuration, formatFileSize, formatStartTime } from '../utils/playbackFormat'
import { useAppToast } from '../utils/toast'

const props = defineProps<{
  creating: boolean
  device: DevicePlaybackItem | null
  segments: PlaybackSegmentItem[]
}>()
const emit = defineEmits<{ created: []; back: []; add: [] }>()
const toast = useAppToast()
const busy = ref(false)
const tasks = ref<MergeTask[]>([])
const name = ref('')
const action = ref<{ id: string; type: 'rename' | 'delete' }>()
const loading = ref(false)
const loadError = ref(false)

const labels = {
  pending: '已排队', waiting: '等待录像入库', running: '合并中', completed: '可下载',
  failed: '失败', cancelled: '已取消', expired: '已过期',
}

const summary = computed(() => ({
  start: Math.min(...props.segments.map(s => s.start_time)),
  end: Math.max(...props.segments.map(s => s.start_time + s.duration)),
  duration: props.segments.reduce((sum, s) => sum + s.duration, 0),
  size: props.segments.reduce((sum, s) => sum + s.file_size, 0),
}))

if (props.creating && props.device) {
  const stamp = formatStartTime(summary.value.start).split('/').join('-').replace(/:/g, '')
  name.value = `${props.device.device_name.replace(/[\\/]/g, '-')}_${stamp}.mp4`
}

async function submit() {
  if (!props.device || busy.value || !name.value.trim()) return
  busy.value = true
  try {
    await createMergeTask(props.device.device_id, props.segments.map(s => s.id), name.value.trim())
    emit('created')
  } catch (error) {
    toast.errorFrom('合并失败', error, '无法创建合并任务')
  } finally {
    busy.value = false
  }
}

function active(t: MergeTask) {
  return t.status === 'pending' || t.status === 'waiting' || t.status === 'running'
}

let timer: ReturnType<typeof setTimeout>
let version = 0
let disposed = false

async function refresh() {
  if (disposed) return
  clearTimeout(timer)
  const current = ++version
  loading.value = true
  try {
    const result = await listMergeTasks()
    if (current === version) {
      tasks.value = result
      loadError.value = false
    }
  } catch {
    if (current === version) loadError.value = true
  } finally {
    if (current === version) {
      loading.value = false
      if (tasks.value.some(active)) timer = setTimeout(refresh, 2000)
      else if (tasks.value.some(task => task.status === 'completed')) timer = setTimeout(refresh, 30000)
    }
  }
}
watch(() => props.creating, creating => { if (!creating) void refresh() }, { immediate: true })
onBeforeUnmount(() => {
  disposed = true
  version++
  clearTimeout(timer)
})

async function change(task: MergeTask, operation: 'cancel' | 'retry' | 'delete' | 'rename') {
  if (busy.value) return
  busy.value = true
  try {
    if (operation === 'rename') await renameMergeTask(task.id, name.value.trim())
    else await updateMergeTask(task.id, operation)
    action.value = undefined
    await refresh()
  } catch (error) {
    toast.errorFrom('操作失败', error, '无法更新合并任务')
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="content-section merge-page">
    <div class="page-header">
      <div class="header-content">
        <h1 class="page-title">{{ creating ? '新增合并任务' : '合并任务' }}</h1>
        <p class="page-subtitle">
          {{ creating ? '按录像时间顺序拼接，跳过片段之间的空档。原始录像将保留。' : '离开页面后任务会继续执行，合并文件请在到期前下载。' }}
        </p>
      </div>
      <div class="page-actions">
        <Button label="返回回放" icon="pi pi-arrow-left" severity="secondary" outlined :disabled="busy" @click="emit('back')" />
        <template v-if="!creating">
          <Button label="新增任务" icon="pi pi-plus" :disabled="busy" @click="emit('add')" />
          <Button icon="pi pi-refresh" aria-label="刷新任务" severity="secondary" outlined :loading="loading" @click="refresh" />
        </template>
      </div>
    </div>

    <form v-if="creating && device" class="merge-summary" @submit.prevent="submit">
      <strong>{{ device.device_name }} · {{ segments.length }} 个片段</strong>
      <span>{{ formatStartTime(summary.start) }} 至 {{ formatStartTime(summary.end) }}</span>
      <span>预计 {{ formatDuration(summary.duration) }} · 约 {{ formatFileSize(summary.size) }}</span>
      <label for="merge-name">下载文件名（MP4）</label>
      <InputText id="merge-name" v-model="name" />
      <div class="merge-actions">
        <Button type="submit" label="开始合并" :loading="busy" :disabled="!name.trim()" />
        <Button label="重新选片" text :disabled="busy" @click="emit('back')" />
      </div>
    </form>

    <template v-else>
      <p v-if="loadError" role="alert">加载任务失败，请刷新重试。</p>
      <p v-else-if="!tasks.length" class="empty-state">{{ loading ? '正在加载任务…' : '暂无合并任务，点击「新增任务」选择设备和时间范围。' }}</p>
      <article v-for="task in tasks" :key="task.id" class="merge-task">
        <div class="task-info">
          <div class="merge-actions">
            <strong>{{ task.file_name }}</strong>
            <Tag :value="labels[task.status]" :severity="task.status === 'failed' ? 'danger' : task.status === 'completed' ? 'success' : 'secondary'" />
          </div>
          <small>
            {{ task.device_name }}
            <template v-if="task.segment_ids.length"> · {{ task.segment_ids.length }} 个片段 · {{ formatDuration(task.duration) }}</template>
            · 创建于 {{ formatStartTime(task.created_at) }}
          </small>
          <small v-if="task.time_range">
            {{ formatStartTime(task.time_range.start) }} 至 {{ formatStartTime(task.time_range.end) }}
          </small>
          <ProgressBar v-if="task.status === 'running'" :value="task.progress" />
          <small v-if="task.status === 'completed' && task.expires_at">
            {{ formatFileSize(task.file_size) }} · {{ formatStartTime(task.expires_at) }} 到期
          </small>
          <span v-if="task.error_message" class="merge-error">{{ task.error_message }}</span>
        </div>
        <form v-if="action?.id === task.id && action.type === 'rename'" class="merge-actions" @submit.prevent="change(task, 'rename')">
          <InputText v-model="name" aria-label="下载文件名" size="small" @keydown.esc="action = undefined" />
          <Button type="submit" label="保存" size="small" :loading="busy" :disabled="!name.trim()" />
          <Button label="取消" text size="small" :disabled="busy" @click="action = undefined" />
        </form>
        <div v-else-if="action?.id === task.id" class="merge-actions">
          <span>删除任务及合并文件？原始录像将保留。</span>
          <Button label="确认删除" severity="danger" size="small" :loading="busy" @click="change(task, 'delete')" />
          <Button label="取消" text size="small" :disabled="busy" @click="action = undefined" />
        </div>
        <div v-else class="merge-actions">
          <Button v-if="task.status === 'completed'" as="a" icon="pi pi-download" size="small" label="下载 MP4" :href="mergeDownloadUrl(task.id)" />
          <Button v-if="active(task)" label="取消任务" size="small" outlined :disabled="busy" @click="change(task, 'cancel')" />
          <Button v-if="task.status === 'failed' || task.status === 'cancelled'" label="重试" size="small" :disabled="busy" @click="change(task, 'retry')" />
          <Button label="修改文件名" text size="small" :disabled="busy" @click="name = task.file_name; action = { id: task.id, type: 'rename' }" />
          <Button v-if="!active(task)" label="删除" severity="danger" text size="small" :disabled="busy" @click="action = { id: task.id, type: 'delete' }" />
        </div>
      </article>
    </template>
  </div>
</template>

<style scoped>
.merge-summary, .task-info {
  display: grid;
  gap: 0.75rem;
  overflow-wrap: anywhere;
  min-width: 0;
}

.merge-summary {
  max-width: 32rem;
}

.merge-task {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1rem;
  padding: 1.25rem 0;
  border-bottom: 1px solid var(--p-content-border-color);
}

.merge-actions, .page-actions, .page-header {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}

.merge-actions input, .merge-summary input {
  min-width: 0;
  max-width: 100%;
}

small { color: var(--p-text-muted-color); }
.merge-error { color: var(--p-red-500); }

@media (width <= 768px) {
  .merge-task, .page-header {
    flex-direction: column;
    align-items: stretch;
  }
}
</style>
