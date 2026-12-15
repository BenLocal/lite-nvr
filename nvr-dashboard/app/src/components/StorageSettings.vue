<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Button from 'primevue/button'
import Card from 'primevue/card'
import { buildPlaybackSegmentUrl, mergeDownloadUrl } from '../api/playback'
import { getStorage, type StorageListing } from '../api/settings'
import { formatFileSize, formatStartTime } from '../utils/playbackFormat'

const data = ref<StorageListing>()
const parts = ref<string[]>([])
const loading = ref(false)
const failed = ref(false)
const query = ref('')
const folders = [
  { name: 'records', bucket: 'records', title: '录制分片', icon: 'pi-video', tone: 'sky' },
  { name: 'record-merges', bucket: 'merges', title: '合并任务', icon: 'pi-clone', tone: 'violet' },
  { name: 'www', bucket: 'live', title: '直播分片', icon: 'pi-wifi', tone: 'mint' },
] as const
const descriptions: Record<string, string> = {
  'nvr.log': '运行日志', 'nvr.log.prev': '上次运行日志',
}
const labels = ref<string[]>([])
const shortcuts = computed(() => parts.value.length ? [] : folders.filter(folder =>
  data.value?.entries.some(item => item.directory && item.name === folder.name),
))
const rows = computed(() => {
  const keyword = query.value.trim().toLowerCase()
  return data.value?.entries.filter(item =>
    !shortcuts.value.some(folder => folder.name === item.name) &&
    [item.name, item.label, descriptions[item.name]].some(text => text?.toLowerCase().includes(keyword)),
  ) ?? []
})

async function load(next: string[], trail = labels.value.slice(0, next.length)) {
  if (loading.value) return
  loading.value = true
  failed.value = false
  try {
    data.value = await getStorage(next.join('/'))
    if (next.join('/') !== parts.value.join('/')) query.value = ''
    parts.value = next
    labels.value = trail
  } catch {
    failed.value = true
  } finally {
    loading.value = false
  }
}
onMounted(() => load([]))
</script>

<template>
  <Card class="data-card settings-pane">
    <template #header>
      <div class="card-header">
        <i class="pi pi-folder-open card-header-icon" />
        <span class="card-header-title">存储目录</span>
        <Button class="refresh" label="刷新" icon="pi pi-refresh" size="small" outlined :loading="loading" @click="load(parts)" />
      </div>
    </template>
    <template #content>
      <p v-if="failed" role="alert">读取存储目录失败，请刷新重试。</p>
      <p v-else-if="!data" role="status">正在读取目录…</p>
      <p v-else-if="!data.root">尚未指定统一存储目录。启动时请设置 --data-dir 或 NVR_DATA_DIR。</p>
      <div v-if="data?.root" class="storage" :aria-busy="loading">
        <div class="location">
          <i class="pi pi-server" aria-hidden="true" />
          <code>{{ data.host_root || data.root }}</code>
          <span v-if="data.host_root">容器路径 {{ data.root }}</span>
        </div>
        <div v-if="data.usage" class="usage">
          <span>目录合计 <strong>{{ formatFileSize(data.usage.total) }}</strong></span>
          <span>其他文件 <strong>{{ formatFileSize(data.usage.other) }}</strong></span>
          <span>磁盘可用 <strong>{{ formatFileSize(data.usage.disk.available) }}</strong> / {{ formatFileSize(data.usage.disk.capacity) }}</span>
          <span v-if="data.usage.skipped" class="notice">有 {{ data.usage.skipped }} 个目录未统计</span>
        </div>
        <div v-if="shortcuts.length" class="folders">
          <button v-for="folder in shortcuts" :key="folder.name" type="button" :class="folder.tone" :aria-label="[folder.title, folder.name].join(' ')"
                  @click="load([folder.name], [folder.title])">
            <span class="folder-art" aria-hidden="true"><i class="pi" :class="folder.icon" /></span>
            <span><strong>{{ folder.title }}</strong><code>{{ folder.name }}</code>
              <span v-if="data.usage" class="amount">{{ formatFileSize(data.usage[folder.bucket]) }}</span>
            </span>
            <i class="pi pi-angle-right" aria-hidden="true" />
          </button>
        </div>
        <div class="toolbar">
          <nav aria-label="存储路径">
            <button type="button" :aria-current="!parts.length ? 'page' : undefined" @click="load([])">根目录</button>
            <template v-for="(part, i) in labels" :key="i">
              <i class="pi pi-angle-right" aria-hidden="true" />
              <button type="button" :aria-current="i === parts.length - 1 ? 'page' : undefined" @click="load(parts.slice(0, i + 1))">{{ part }}</button>
            </template>
          </nav>
          <label class="search">
            <i class="pi pi-search" aria-hidden="true" />
            <input v-model="query" type="search" aria-label="筛选列表" placeholder="筛选列表" />
          </label>
        </div>
        <div class="files">
          <table v-if="rows.length">
            <thead><tr><th>名称 <span>{{ rows.length }}</span></th><th>大小</th><th>修改时间</th></tr></thead>
            <tbody>
              <tr v-for="item in rows" :key="item.name">
                <td>
                  <div class="entry">
                    <i class="pi" aria-hidden="true" :class="item.directory ? 'pi-folder' : item.segment_id || item.name.endsWith('.mp4') ? 'pi-video' : 'pi-file'" />
                    <div>
                      <button v-if="item.directory" type="button" @click="load([...parts, item.name], [...labels, item.label || item.name])">
                        {{ item.label || item.name }}
                      </button>
                      <a v-else-if="item.segment_id" :href="buildPlaybackSegmentUrl(item.segment_id)" :download="item.name">{{ item.name }} <i class="pi pi-download" /></a>
                      <span v-else>{{ item.name }}</span>
                      <small v-if="item.label">{{ item.name }}</small>
                      <small v-else-if="!parts.length && descriptions[item.name]">{{ descriptions[item.name] }}</small>
                      <small v-if="!item.managed" class="notice">{{ data.cleanup ? '待清理' : '无关文件' }}</small>
                    </div>
                    <a v-if="item.merge_id" class="download" :href="mergeDownloadUrl(item.merge_id)"><i class="pi pi-download" /> 下载 MP4</a>
                  </div>
                </td>
                <td>{{ item.directory ? '—' : formatFileSize(item.bytes) }}</td>
                <td>{{ formatStartTime(item.modified) }}</td>
              </tr>
            </tbody>
          </table>
          <div v-else class="empty" role="status">
            <i class="pi" :class="query ? 'pi-search' : 'pi-folder-open'" />
            {{ query ? '没有匹配的文件或目录' : shortcuts.length ? '此目录下没有其他文件' : '此目录为空' }}
          </div>
        </div>
        <section class="cleanup" aria-label="自动清理">
          <div class="cleanup-heading">
            <i class="pi pi-clock" aria-hidden="true" />
            <strong>自动清理</strong>
            <span :class="{ enabled: data.cleanup }">{{ data.cleanup ? '已启用 · 每小时' : '未启用' }}</span>
          </div>
          <div v-if="data.last_run" class="report">
            <span>上次清理 {{ formatStartTime(data.last_run.finished_at) }}</span>
            <span>删除 {{ data.last_run.removed }} 个</span>
            <span>清理空目录 {{ data.last_run.directories }} 个</span>
            <span>移除失效索引 {{ data.last_run.stale_indexes }} 条</span>
            <span>恢复录像索引 {{ data.last_run.recovered }} 条</span>
            <span :class="{ notice: data.last_run.errors }">失败 {{ data.last_run.errors }} 个</span>
          </div>
          <p v-if="data.cleanup" class="notice"><i class="pi pi-info-circle" /> 启动时检查遗留直播缓存，1 小时后复查一次。录像索引恢复和无关文件清理每小时执行。</p>
        </section>
      </div>
    </template>
  </Card>
</template>

<style scoped>
.refresh { margin-left:auto; }

.usage {
  display:flex;
  flex-wrap:wrap;
  gap:0.5rem 1.5rem;
  margin-top:1rem;
  color:var(--muted);
}

.usage strong, .amount {
  color:var(--text-color);
  font-variant-numeric:tabular-nums;
}

.amount {
  display:block;
  margin-top:0.45rem;
  font-weight:600;
}

.storage {
  --line: rgb(148 163 184 / 17%);
  --muted: #99acc5;
  --accent: #65c8ff;

  container-type: inline-size;
  color: #e2e8f0;
  font-size: 0.875rem;
}

.location, .toolbar, .entry, .cleanup-heading, .report, nav, .search, .folders button {
  display: flex;
  align-items: center;
  gap: 0.75rem;
}

.location {
  flex-wrap: wrap;
  color: var(--muted);
  overflow-wrap: anywhere;
}
.location code {color:#cbd9ee;}

.storage button {
  padding: 0;
  color: inherit;
  background: none;
  border: 0;
  font: inherit;
  cursor: pointer;
  text-align: left;
  overflow-wrap: anywhere;
}

.storage :focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 3px;
}

.folders {
  display: grid;
  grid-template-columns: repeat(3,minmax(0,1fr));
  gap: 0.9rem;
  margin-top: 1.2rem;
}
.sky {--tone:#56bffc;}
.violet {--tone:#b9a2ff;}
.mint {--tone:#43d4c3;}

.folders button {
  border: 1px solid var(--line);
  border-radius: 12px;
  padding: 1.3rem 1rem;
  background: linear-gradient(115deg,color-mix(in srgb,var(--tone) 10%,transparent),rgb(30 41 59 / 40%));
  transition: border-color 150ms,background-color 150ms;
}

.folders button:hover {
  border-color: var(--tone);
  background-color: rgb(148 163 184 / 7%);
}
.folders strong {font-size:0.98rem;}

.folders code {
  display: block;
  margin-top: 0.32rem;
  font-size: 0.78rem;
  color: var(--muted);
}

.folders .pi-angle-right {
  margin-left: auto;
  color: var(--muted);
}

.folder-art {
  display: grid;
  place-items: center;
  position: relative;
  isolation: isolate;
  width: 2.9rem;
  height: 2.1rem;
  flex: none;
  margin: 0.35rem 0.2rem 0 0;
  color: #112039;
}

.folder-art::before,.folder-art::after {
  content:"";
  position: absolute;
  inset: 0;
  border-radius: 5px;
  z-index: -1;
}

.folder-art::before {
  top: -0.42rem;
  clip-path: polygon(0 0,39% 0,54% 15%,100% 15%,100% 100%,0 100%);
  background: color-mix(in srgb,var(--tone) 58%,#182a4b);
}

.folder-art::after {
  top: 0.22rem;
  background: linear-gradient(160deg,color-mix(in srgb,var(--tone) 67%,#f1f5f9),var(--tone));
  transform: skewX(-5deg);
}
.folder-art i {margin-top:0.22rem;}

.toolbar {
  justify-content: space-between;
  flex-wrap: wrap;
  margin: 1.5rem 0 0.8rem;
}

nav {
  flex-wrap: wrap;
  gap: 0.5rem;
  color: var(--accent);
}

nav .pi {
  color: var(--muted);
  font-size: 0.68rem;
}

nav button[aria-current] {
  color: #e2e8f0;
  font-weight: 600;
}

.search {
  background: rgb(2 6 23 / 24%);
  border: 1px solid var(--line);
  border-radius: 8px;
  padding: 0.55rem 0.8rem;
  color: var(--muted);
}
.search:focus-within {border-color:var(--accent);}

.search input {
  outline: 0;
  color: #e2e8f0;
  border: 0;
  background: none;
  width: 11rem;
  min-width: 0;
  font: inherit;
}
.search input::placeholder {color:var(--muted);}

.files {
  border: 1px solid var(--line);
  border-radius: 10px;
  overflow: hidden;
}

table {
  width: 100%;
  border-collapse: collapse;
  text-align: left;
  font-variant-numeric: tabular-nums;
}
th,td {padding:0.8rem 1rem;}

th {
  background: rgb(148 163 184 / 7%);
  font-weight: 500;
}

th span {
  padding-left: 0.35rem;
  color: var(--accent);
}
td {border-top:1px solid var(--line);}

th,td:not(:first-child),small,.report {
  color: var(--muted);
  font-size: 0.8rem;
}

td:not(:first-child),th:not(:first-child) {
  text-align: right;
  white-space: nowrap;
  width: 1%;
}
tbody tr:hover {background:rgb(148 163 184 / 5%);}
.entry {overflow-wrap:anywhere;}

.entry > i {
  padding: 0.58rem;
  border-radius: 8px;
  background: rgb(148 163 184 / 10%);
  color: #b1c4de;
}

.entry > .pi-database, .entry > .pi-folder, .entry > .pi-video {
  color: var(--accent);
  background: rgb(56 189 248 / 10%);
}

.entry small {
  display: block;
  margin-top: 0.2rem;
}

.entry a {
  color: var(--accent);
  text-decoration: none;
}
.entry a:hover, .entry button:hover, .toolbar nav button:hover {text-decoration:underline;}

.download {
  margin-left: auto;
  white-space: nowrap;
}

.empty {
  display: grid;
  justify-items: center;
  gap: 0.7rem;
  padding: 2.5rem 0;
  color: var(--muted);
}
.empty i {font-size:1.6rem;}

.cleanup {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.7rem 1rem;
  margin-top: 1.5rem;
}

.cleanup-heading span {
  color: var(--muted);
  font-size: 0.8rem;
}
.cleanup-heading .enabled {color:#5eead4;}
.report {flex-wrap:wrap;}

.notice {
  color: #f5c48a;
  margin: 0;
  font-size: 0.8rem;
  width: 100%;
  line-height: 1.6;
}

@container (width < 680px) {
  .folders {
    grid-template-columns: 1fr;
    gap: 0.55rem;
  }
  .folders button {padding:0.7rem 0.9rem;}

  .folders code {
    display: inline;
    margin-left: 0.65rem;
  }

  .folder-art {
    width: 2.2rem;
    height: 1.65rem;
  }
  .folder-art i {font-size:0.8rem;}
}

@container (width < 520px) {
  .search,.search input {width:100%;}
  table,tbody,td {display:block;}
  thead {display:none;}

  tr {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem 0.8rem;
    padding: 0.8rem;
  }
  tr+tr {border-top:1px solid var(--line);}

  td {
    padding: 0;
    border: none;
  }
  td:first-child {width:100%;}
  td:not(:first-child) {width:auto;}
  td:nth-child(2) {margin-left:2.75rem;}
  .entry {flex-wrap:wrap;}
  .entry div {max-width:calc(100% - 3rem);}
}
</style>
