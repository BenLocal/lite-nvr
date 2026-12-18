<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { timeZone, parseWallTime } from '../utils/timezone'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import MultiSelect from 'primevue/multiselect'
import { createTimedMergeTask, listPlayback, type DevicePlaybackItem } from '../api/playback'

const props = defineProps<{ currentDeviceId: string }>()
const emit = defineEmits<{ back: [] }>()
const devices = ref<DevicePlaybackItem[]>([])
const selected = ref<string[]>([])
const name = ref('')
const start = ref('')
const end = ref('')
const loading = ref(true)
const loadFailed = ref(false)
const submitting = ref(false)
const failures = ref<string[]>([])
const created = ref(0)
const appendDeviceSuffix = ref(false)

watch(name, () => {
  appendDeviceSuffix.value = false
})

const allSelected = computed(() => devices.value.length > 0 && selected.value.length === devices.value.length)
const startTime = computed(() => parseWallTime(start.value))
const endTime = computed(() => parseWallTime(end.value))
const validRange = computed(() => startTime.value >= 0 && endTime.value > startTime.value)
const canSubmit = computed(() =>
  !loading.value && !submitting.value && name.value.trim() && selected.value.length && validRange.value,
)

async function loadDevices() {
  loading.value = true
  loadFailed.value = false
  try {
    const items: DevicePlaybackItem[] = []
    for (let page = 1; ; page++) {
      const result = await listPlayback({ page, page_size: 100 })
      items.push(...result.items)
      if (!result.items.length || items.length >= result.total) break
    }
    devices.value = [...new Map(items.map(d => [d.device_id, d])).values()]
    selected.value = devices.value.some(d => d.device_id === props.currentDeviceId) ? [props.currentDeviceId] : []
  } catch {
    loadFailed.value = true
  } finally {
    loading.value = false
  }
}

onMounted(loadDevices)

function toggleAll() {
  selected.value = allSelected.value ? [] : devices.value.map(d => d.device_id)
}

async function submit() {
  if (!canSubmit.value) return
  submitting.value = true
  failures.value = []
  created.value = 0
  const ids = new Set(selected.value)
  if (ids.size > 1) {
    appendDeviceSuffix.value = true
  }
  const useSuffix = appendDeviceSuffix.value
  const remaining: string[] = []
  const title = name.value.trim()
  try {
    for (const device of devices.value) {
      if (!ids.has(device.device_id)) continue
      const suffix = (device.device_name || device.device_id).replace(/[\\/]/g, '-')
      const filename = useSuffix ? `${title.replace(/\.mp4$/i, '')}_${suffix}.mp4` : title
      try {
        await createTimedMergeTask(device.device_id, filename, startTime.value, endTime.value)
        created.value++
      } catch (error) {
        remaining.push(device.device_id)
        failures.value.push(`${device.device_name} · ${error instanceof Error ? error.message : '创建失败'}`)
      }
    }
    if (!remaining.length) {
      appendDeviceSuffix.value = false
      emit('back')
    } else selected.value = remaining
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <div class="content-section">
    <div class="page-header">
      <div class="header-content">
        <h1 class="page-title">新增合并任务</h1>
        <p class="page-subtitle">按设备分别创建任务，时段结束并且录像入库后，后台自动合并完整片段。</p>
      </div>
    </div>
    <form class="timed-merge" @submit.prevent="submit">
      <div class="field">
        <label for="merge-name">名称</label>
        <InputText id="merge-name" v-model="name" placeholder="输入录像名称" :disabled="submitting" required />
      </div>
      <div class="field">
        <div class="device-heading">
          <label for="merge-devices">设备（已选 {{ selected.length }} 台）</label>
          <Button
            type="button" text size="small" :label="allSelected ? '取消全选' : '全选'"
            :disabled="!devices.length || submitting" @click="toggleAll"
          />
        </div>
        <MultiSelect
          v-model="selected" input-id="merge-devices" :options="devices"
          option-label="device_name" option-value="device_id" placeholder="请选择设备"
          filter :show-toggle-all="false" :max-selected-labels="2" selected-items-label="已选 {0} 台设备"
          :loading="loading" :disabled="loading || submitting || !devices.length"
        />
        <div v-if="loadFailed" role="alert">
          设备加载失败
          <Button type="button" label="重试" size="small" text @click="loadDevices" />
        </div>
        <small v-else-if="!loading && !devices.length">暂无可选设备</small>
      </div>
      <small>任务时间按 {{ timeZone }} 输入。</small>
      <div class="field-grid">
        <div class="field">
          <label for="merge-start">开始时间</label>
          <InputText id="merge-start" v-model="start" type="datetime-local" step="1" required :disabled="submitting" />
        </div>
        <div class="field">
          <label for="merge-end">结束时间</label>
          <InputText id="merge-end" v-model="end" type="datetime-local" step="1" required :disabled="submitting" />
        </div>
      </div>
      <small v-if="(start && !Number.isFinite(startTime)) || (end && !Number.isFinite(endTime))" role="alert">
        该时区的时间不存在或重复，请避开夏令时切换时段。
      </small>
      <small v-else-if="start && end && !validRange" role="alert">结束时间必须晚于开始时间。</small>
      <div v-if="failures.length || submitting" aria-live="polite">
        已创建 {{ created }} 个任务
        <p v-for="(failure, index) in failures" :key="index">{{ failure }}</p>
      </div>
      <div class="actions">
        <Button type="submit" label="创建任务" :loading="submitting" :disabled="!canSubmit" />
        <Button type="button" label="返回合并任务" text :disabled="submitting" @click="emit('back')" />
      </div>
    </form>
  </div>
</template>

<style scoped>
.timed-merge {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  max-width: 40rem;
  gap: 1rem;
  overflow-wrap: anywhere;
}

.field, .field input {
  min-width: 0;
  color-scheme: dark;
}

.device-heading, .actions {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}

.device-heading { justify-content: space-between; }
[role="alert"], .timed-merge p { color: var(--p-red-400); }
</style>
