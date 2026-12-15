<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import Button from 'primevue/button'
import Card from 'primevue/card'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import Textarea from 'primevue/textarea'
import { listDevices, type DeviceItem } from '../api/device'
import { bundledPlugins, install, plugins, remove, setEnabled, type Plugin, type PluginInput } from '../api/plugins'

const items = ref<Plugin[]>([])
const devices = ref<DeviceItem[]>([])
const editing = ref(false)
const busy = ref(false)
const deleting = ref('')
const file = ref<File>()
const source = ref('')
const sources = ref([{ label: '上传本地组件', value: '' }])
const titles: Record<string, string> = {
  'signal-level.wasm': '画面亮度与音频电平',
  'inference.wasm': 'RKNN 分类与 RKLLM 文本生成',
}
const name = ref('')
const device = ref('')
const input = ref<PluginInput>('video')
const config = ref('{}')
const rknn = ref(false)
const rkllm = ref(false)
const inferenceLabels: Record<string, string> = {
  ok: '成功', busy: '模型忙', unavailable: '模型不可用', timeout: '超时',
  denied: '未授权', invalid: '请求无效', failed: '失败',
}

function resetPermissions() {
  rknn.value = rkllm.value = false
}
const error = ref('')
const preview = ref('')
let timer: number | undefined
let generation = 0

async function refresh() {
  const id = ++generation
  try {
    const result = await plugins()
    if (generation === id) items.value = result
  } catch (e) {
    if (generation === id) error.value = String(e)
  }
}

onMounted(async () => {
  timer = window.setInterval(() => {
    if (!busy.value && !document.hidden) void refresh()
  }, 3000)
  await refresh()
  try {
    devices.value = await listDevices()
    device.value = devices.value[0]?.id ?? ''
    for (const value of await bundledPlugins()) {
      sources.value.push({ label: '随包 · ' + (titles[value] ?? value), value })
    }
  } catch (e) { error.value = String(e) }
})
onUnmounted(() => window.clearInterval(timer))

async function run(action: () => Promise<unknown>) {
  if (busy.value) return
  busy.value = true
  error.value = preview.value = ''
  try {
    await action()
    deleting.value = ''
    await refresh()
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  } finally { busy.value = false }
}

function selectSource(value: string) {
  source.value = value
  file.value = undefined
  name.value = titles[value] ?? value.replace(/\.wasm$/i, '')
  resetPermissions()
}

function selectFile(event: Event) {
  resetPermissions()
  file.value = (event.target as HTMLInputElement).files?.[0]
  if (file.value && !name.value) name.value = file.value.name.replace(/\.wasm$/i, '')
}

async function submit() {
  const selected = source.value || file.value
  if (!selected || !device.value || !name.value.trim()) throw new Error('请选择组件、设备并填写名称')
  if (typeof selected !== 'string' && selected.size > 8 * 1024 * 1024) throw new Error('组件大小不能超过 8 MiB')
  const settings: unknown = JSON.parse(config.value)
  const permissions = { rknn: input.value === 'video' && rknn.value, rkllm: rkllm.value }
  const events = await install({ name: name.value, device: device.value, input: input.value, settings, permissions }, selected)
  preview.value = '试跑通过，插件已安装。' + (events.length ? '样本输出 ' + JSON.stringify(events) : '')
  editing.value = false
  name.value = ''
  config.value = '{}'
  file.value = undefined
}
</script>

<template>
  <Card class="data-card settings-pane">
    <template #header>
      <div class="card-header">
        <i class="pi pi-box card-header-icon" />
        <span class="card-header-title">插件管理</span>
        <Button class="add" size="small" :icon="editing ? 'pi pi-times' : 'pi pi-plus'"
                :label="editing ? '取消' : '安装插件'" :disabled="busy" @click="editing = !editing; selectSource('')" />
      </div>
    </template>
    <template #content>
      <div class="plugins">
        <p>Wasmtime · {{ items.filter(p => p.enabled).length }} / 4 已启用 · 每个插件仅接收所选设备的一种数据</p>
        <form v-if="editing" @submit.prevent="run(submit)">
          <div v-if="sources.length > 1" class="wide">
            <label for="plugin-source">插件来源</label>
            <Select input-id="plugin-source" :model-value="source" :options="sources" option-label="label"
                    option-value="value" @update:model-value="selectSource" />
          </div>
          <label v-if="!source" class="wide">WASM 组件 · litenvr:plugin@0.1.0 · 最大 8 MiB
            <input required type="file" accept=".wasm" @change="selectFile" />
          </label>
          <label>插件名称<InputText v-model="name" required /></label>
          <div><label for="plugin-device">设备</label>
            <Select v-model="device" input-id="plugin-device" :options="devices" option-label="name"
                    option-value="id" placeholder="请选择设备" />
          </div>
          <div class="wide"><label for="plugin-input">输入数据</label>
            <Select v-model="input" input-id="plugin-input" option-label="label" option-value="value"
                    :options="[{ label: '图像 · RGB 320 × 180 · 最高 2 帧/秒', value: 'video' },
                               { label: '音频 · PCM 16 kHz · 单声道 20 ms', value: 'audio' }]" />
          </div>
          <fieldset class="wide">
            <legend>允许插件调用本机模型</legend>
            <label v-if="input === 'video'"><input v-model="rknn" type="checkbox" /> RKNN 图像分类</label>
            <label><input v-model="rkllm" type="checkbox" /> RKLLM 文本生成</label>
            <p>仅授权当前绑定。试跑不调用模型，启用后需要主机已配置相应模型。</p>
          </fieldset>
          <label class="wide">插件配置 · JSON 对象<Textarea v-model="config" rows="3" /></label>
          <p class="wide">先用{{ input === 'video' ? '黑帧' : '静音' }}试跑。安装后手动启用，重启后自动恢复。</p>
          <Button label="试跑并安装" type="submit" icon="pi pi-play" size="small" :loading="busy" :disabled="!device" />
        </form>
        <p v-if="error" role="alert">{{ error }}</p>
        <p v-if="preview" role="status">{{ preview }}</p>
        <div v-if="!items.length && !editing && !error" class="empty">
          <i class="pi pi-box" />还没有安装插件
        </div>
        <article v-for="p in items" :key="p.id">
          <div class="row">
            <strong>{{ p.name }}</strong>
            <span :class="{ live: p.status?.state === '运行中' }">{{ p.status?.state ?? '已停用' }}</span>
            <div class="actions">
              <Button size="small" outlined :disabled="busy" :label="p.enabled ? '停用' : '启用'"
                      @click="run(() => setEnabled(p.id, !p.enabled))" />
              <Button size="small" severity="danger" text :disabled="busy"
                      :label="deleting === p.id ? '确认删除' : '删除'"
                      @click="deleting === p.id ? run(() => remove(p.id)) : deleting = p.id" />
              <Button v-if="deleting === p.id" size="small" text label="取消" @click="deleting = ''" />
            </div>
          </div>
          <p>{{ devices.find(d => d.id === p.device)?.name ?? p.device }} · {{ p.input === 'audio' ? '音频' : '图像' }}
            <template v-if="p.status"> · 已处理 {{ p.status.count }} · 丢帧 {{ p.status.dropped }}</template>
          </p>
          <p v-if="p.permissions.rknn || p.permissions.rkllm || p.status?.inference">
            模型授权 {{ [p.permissions.rknn && 'RKNN', p.permissions.rkllm && 'RKLLM'].filter(Boolean).join(' / ') || '无' }}
            <template v-if="p.status?.inference"> · 最近推理 {{ inferenceLabels[p.status.inference] ?? p.status.inference }}</template>
          </p>
          <p v-if="p.status?.error" role="alert">{{ p.status.error }}</p>
          <code v-for="(event, index) in p.status?.events" :key="index">{{ event.name }} {{ JSON.stringify(event.value) }}</code>
          <details><summary>配置与文件摘要</summary><code>{{ JSON.stringify(p.settings) }}</code><code>SHA-256 {{ p.digest }}</code></details>
        </article>
      </div>
    </template>
  </Card>
</template>

<style scoped>
.plugins {
  display: grid;
  gap: 1rem;
  overflow-wrap: anywhere;
  min-width: 0;
}

.plugins p,summary,.empty {
  margin: 0;
  color: var(--p-text-muted-color);
  font-size: 0.9rem;
}

.add,.actions {
  margin-left: auto;
}

.row,.actions {
  display: flex;
  align-items: center;
  gap: 0.65rem;
  flex-wrap: wrap;
}

article,form {
  padding: 1rem;
  border: 1px solid var(--p-content-border-color);
  border-radius: 10px;
  display: grid;
  gap: 0.8rem;
  min-width: 0;
}

form {
  grid-template-columns: repeat(auto-fit,minmax(min(100%,16rem),1fr));
  background: var(--p-content-hover-background);
}

form div,label {
  display: grid;
  gap: 0.5rem;
  min-width: 0;
}

fieldset {
  border: 1px solid var(--p-content-border-color);
  border-radius: 8px;
  margin: 0;
}

fieldset label {
  display: inline-flex;
  align-items: center;
  margin: 0.5rem 1rem 0.75rem 0;
}

input:not([type="checkbox"]),.wide {
  min-width: 0;
  width: 100%;
}

.wide {
  grid-column: 1/-1;
}

.empty {
  display: grid;
  justify-items: center;
  gap: 1rem;
  padding: 4rem 0;
}

.empty i {
  font-size: 2rem;
}

.live,.plugins [role="status"] {
  color: var(--p-primary-color);
}

.plugins [role="alert"] {
  color: var(--p-red-500);
}

summary {
  cursor: pointer;
}

code {
  display: block;
  margin-top: 0.4rem;
}

</style>
