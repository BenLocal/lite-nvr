<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Card from 'primevue/card'
import PluginSettings from '../components/PluginSettings.vue'
import StorageSettings from '../components/StorageSettings.vue'
import TransportSettings from '../components/TransportSettings.vue'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Dialog from 'primevue/dialog'
import Password from 'primevue/password'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import Button from 'primevue/button'
import InputNumber from 'primevue/inputnumber'
import ToggleSwitch from 'primevue/toggleswitch'
import { useConfirm } from 'primevue/useconfirm'
import { useAppToast } from '../utils/toast'
import { formatDateTime, timeZone } from '../utils/timezone'
import { saveTimeZone, getCleanup, saveCleanup, type CleanupConfig, type PlayerBackend } from '../api/settings'
import {
  addUser,
  changePassword,
  getUserInfo,
  listUsers,
  removeUser,
  type UserListItem,
} from '../api/user'
import {
  ensurePlayerPreference,
  savePlayerBackend,
  usePlayerPreference,
} from '../composables/usePlayerPreference'

const sections = computed(() => [
  { id: 'player', label: '播放器', icon: 'pi-play-circle' },
  { id: 'timezone', label: '时区', icon: 'pi-globe' },
  { id: 'transport', label: '录像转存', icon: 'pi-upload' },
  { id: 'storage', label: '存储目录', icon: 'pi-folder-open' },
  ...(currentUsername.value === 'admin' ? [{ id: 'plugins', label: '插件管理', icon: 'pi-box' }] : []),
  { id: 'cleanup', label: '录制清理', icon: 'pi-trash' },
  { id: 'security', label: '账户安全', icon: 'pi-shield' },
  { id: 'users', label: '用户管理', icon: 'pi-users' },
])
const activeSection = ref('player')

const appToast = useAppToast()
const confirm = useConfirm()
const { playerBackend } = usePlayerPreference()

const player = ref<PlayerBackend>('mpegts')
const saving = ref(false)
const loading = ref(true)

const playerOptions: { value: PlayerBackend; label: string; hint: string }[] = [
  {
    value: 'mpegts',
    label: 'mpegts.js（默认）',
    hint: '走浏览器 MSE 原生（硬件）解码，CPU 占用低，多画面导播台推荐。H.265 需浏览器支持硬解。',
  },
  {
    value: 'jessibuca',
    label: 'Jessibuca（WASM 软解）',
    hint: 'WebAssembly 软件解码，兼容性最好（含浏览器不支持硬解的 H.265），但多路会明显吃 CPU。',
  },
  {
    value: 'auto',
    label: '自动',
    hint: '优先用 mpegts.js（硬解）；播放失败时自动回退到 Jessibuca（软解）兜底。',
  },
]

const currentHint = computed(
  () => playerOptions.find((o) => o.value === player.value)?.hint ?? '',
)

async function onSave() {
  saving.value = true
  try {
    await savePlayerBackend(player.value)
    appToast.success('已保存', '播放器设置已更新')
  } catch (error) {
    appToast.errorFrom('保存失败', error, '无法保存设置')
  } finally {
    saving.value = false
  }
}

// ---- Record-segment cleanup ----------------------------------------------
const cleanup = ref<CleanupConfig>({
  enabled: false,
  max_age_days: 0,
  max_total_gb: 0,
  min_free_gb: 10,
  orphan_merge_hours: 24,
  missing_index_hours: 24,
  remove_empty_dirs: true,
  interval_minutes: 60,
})
const cleanupLoading = ref(true)
const cleanupSaving = ref(false)

async function loadCleanup() {
  try {
    cleanup.value = { ...cleanup.value, ...await getCleanup() }
  } catch {
    // keep defaults if the endpoint isn't available yet (pre-rebuild)
  } finally {
    cleanupLoading.value = false
  }
}

async function onSaveCleanup() {
  cleanupSaving.value = true
  try {
    cleanup.value = await saveCleanup(cleanup.value)
    appToast.success('已保存', '录制清理策略已更新')
  } catch (error) {
    appToast.errorFrom('保存失败', error, '无法保存清理策略')
  } finally {
    cleanupSaving.value = false
  }
}

// ---- Account & security ---------------------------------------------------
const currentUsername = ref('')
const oldPassword = ref('')
const newPassword = ref('')
const confirmNewPassword = ref('')
const passwordSaving = ref(false)

const users = ref<UserListItem[]>([])
const usersLoading = ref(true)
const addUserVisible = ref(false)
const addUsername = ref('')
const addUserPassword = ref('')
const addUserSaving = ref(false)

async function loadAccount() {
  try {
    currentUsername.value = (await getUserInfo()).username
  } catch {
    // an invalid session is handled globally by the request wrapper
  }
}

async function loadUsers() {
  usersLoading.value = true
  try {
    users.value = await listUsers()
  } catch (error) {
    appToast.errorFrom('加载失败', error, '无法获取用户列表')
  } finally {
    usersLoading.value = false
  }
}

async function onChangePassword() {
  if (!oldPassword.value || !newPassword.value) {
    appToast.warn('请完整填写', '旧密码和新密码都不能为空')
    return
  }
  if (newPassword.value !== confirmNewPassword.value) {
    appToast.warn('两次输入不一致', '请重新确认新密码')
    return
  }
  passwordSaving.value = true
  try {
    await changePassword({
      old_password: oldPassword.value,
      new_password: newPassword.value,
    })
    oldPassword.value = ''
    newPassword.value = ''
    confirmNewPassword.value = ''
    appToast.success('已修改', '密码已更新，该账号的其他登录会话已失效')
  } catch (error) {
    appToast.errorFrom('修改失败', error, '无法修改密码')
  } finally {
    passwordSaving.value = false
  }
}

function openAddUser() {
  addUsername.value = ''
  addUserPassword.value = ''
  addUserVisible.value = true
}

async function onAddUser() {
  const username = addUsername.value.trim()
  if (!username || !addUserPassword.value) {
    appToast.warn('请完整填写', '用户名和密码都不能为空')
    return
  }
  addUserSaving.value = true
  try {
    await addUser({ username, password: addUserPassword.value })
    addUserVisible.value = false
    appToast.success('已创建', `用户 ${username} 已创建`)
    await loadUsers()
  } catch (error) {
    appToast.errorFrom('创建失败', error, '无法创建用户')
  } finally {
    addUserSaving.value = false
  }
}

function onRemoveUser(user: UserListItem) {
  confirm.require({
    header: '删除用户',
    message: `确认删除用户「${user.username}」吗？其所有登录会话将立即失效。`,
    icon: 'pi pi-exclamation-triangle',
    rejectLabel: '取消',
    acceptLabel: '删除',
    accept: async () => {
      try {
        await removeUser(user.username)
        appToast.success('已删除', `用户 ${user.username} 已删除`)
        await loadUsers()
      } catch (error) {
        appToast.errorFrom('删除失败', error, '无法删除用户')
      }
    },
  })
}

const zoneDraft = ref(timeZone.value)
const zoneSaving = ref(false)
const zoneOptions = computed(() => {
  const available = Intl.supportedValuesOf?.('timeZone') ?? ['Asia/Tokyo', 'Europe/London', 'America/New_York']
  const zones = new Set(['UTC', 'Etc/UTC', 'Asia/Shanghai', timeZone.value, ...available])
  const now = new Date()
  return [...zones].map(value => {
    const label = new Intl.DateTimeFormat('zh-CN', { timeZoneName: 'long', timeZone: value })
      .formatToParts(now).find(part => part.type === 'timeZoneName')?.value
    return { value, label: label ? value + ' · ' + label : value }
  })
})

async function onSaveZone() {
  zoneSaving.value = true
  try {
    const saved = await saveTimeZone(zoneDraft.value)
    timeZone.value = zoneDraft.value = saved.timezone
    appToast.success('已保存', '全站时区已更新')
  } catch (error) {
    appToast.errorFrom('保存失败', error, '无法保存时区')
  } finally {
    zoneSaving.value = false
  }
}

onMounted(async () => {
  await ensurePlayerPreference()
  player.value = playerBackend.value
  loading.value = false
  await Promise.all([loadCleanup(), loadAccount(), loadUsers()])
})
</script>

<template>
  <div class="content-section settings-layout">
    <aside class="settings-sidebar">
      <h1 class="page-title">设置</h1>
      <nav aria-label="设置分类">
        <button
          v-for="section in sections"
          :key="section.id"
          type="button"
          :aria-current="activeSection === section.id ? 'true' : undefined"
          @click="activeSection = section.id"
        >
          <i :class="['pi', section.icon]" aria-hidden="true" />
          {{ section.label }}
        </button>
      </nav>
      <Select
        v-model="activeSection"
        class="settings-picker"
        aria-label="设置分类"
        :options="sections"
        option-label="label"
        option-value="id"
        size="small"
      />
    </aside>

    <Card v-if="activeSection === 'timezone'" class="data-card settings-pane">
      <template #header>
        <div class="card-header">
          <i class="pi pi-globe card-header-icon" />
          <span class="card-header-title">时区</span>
        </div>
      </template>
      <template #content>
        <form class="form-horizontal" @submit.prevent="onSaveZone">
          <div class="field">
            <span id="timezone-label" class="field-label">系统时区</span>
            <Select v-model="zoneDraft" aria-labelledby="timezone-label" size="small" filter
                    :options="zoneOptions" option-label="label" option-value="value"
                    filter-placeholder="搜索地区、时区名称或 UTC" class="field-input"
                    :disabled="currentUsername !== 'admin' || zoneSaving" />
            <p class="field-hint">当前时间预览 {{ formatDateTime(Date.now(), zoneDraft) }}</p>
            <p class="field-hint">所有用户共用此时区。时间输入、回放日期和时间显示按此设置转换，数据库统一保存 UTC 时间。</p>
            <p v-if="currentUsername !== 'admin'" class="field-hint">仅管理员可以更改时区。</p>
          </div>
          <div v-if="currentUsername === 'admin'" class="field-actions">
            <Button type="submit" size="small" icon="pi pi-check" label="保存" :loading="zoneSaving" />
          </div>
        </form>
      </template>
    </Card>

    <PluginSettings v-if="activeSection === 'plugins' && currentUsername === 'admin'" />
    <StorageSettings v-if="activeSection === 'storage'" />

    <section v-if="activeSection === 'transport'" class="settings-pane">
      <TransportSettings />
    </section>

    <Card v-show="activeSection === 'player'" class="data-card settings-pane">
      <template #header>
        <div class="card-header">
          <i class="pi pi-play-circle card-header-icon" />
          <span class="card-header-title">播放器</span>
        </div>
      </template>
      <template #content>
        <div class="form-horizontal">
          <div class="field">
            <span id="player-label" class="field-label">播放方式</span>
            <Select
              id="player"
              aria-labelledby="player-label"
              v-model="player"
              :options="playerOptions"
              option-label="label"
              option-value="value"
              size="small"
              class="field-input"
              :disabled="loading"
            />
            <p class="field-hint">{{ currentHint }}</p>
          </div>

          <div class="field-actions">
            <Button
              label="保存"
              icon="pi pi-check"
              size="small"
              :loading="saving"
              :disabled="loading"
              @click="onSave"
            />
          </div>
        </div>
      </template>
    </Card>

    <Card v-show="activeSection === 'cleanup'" class="data-card settings-pane">
      <template #header>
        <div class="card-header">
          <i class="pi pi-trash card-header-icon" />
          <span class="card-header-title">录制清理</span>
        </div>
      </template>
      <template #content>
        <div class="form-horizontal">
          <div class="field">
            <label for="cleanup-enabled">启用定时清理</label>
            <ToggleSwitch
              input-id="cleanup-enabled"
              v-model="cleanup.enabled"
              :disabled="cleanupLoading"
            />
          </div>

          <div class="field">
            <label for="cleanup-age">保留天数</label>
            <InputNumber
              input-id="cleanup-age"
              v-model="cleanup.max_age_days"
              :min="0"
              :max="3650"
              suffix=" 天"
              show-buttons
              size="small"
              class="field-input"
              :disabled="cleanupLoading || !cleanup.enabled"
            />
            <p class="field-hint">删除超过保留天数的录像。设为 0 关闭此规则。</p>
          </div>

          <div class="field">
            <label for="cleanup-size">录像容量上限</label>
            <InputNumber
              input-id="cleanup-size"
              v-model="cleanup.max_total_gb"
              :min="0"
              :max="1048576"
              suffix=" GiB"
              show-buttons
              size="small"
              class="field-input"
              :disabled="cleanupLoading || !cleanup.enabled"
            />
            <p class="field-hint">仅限制已入库录像。超出时优先删除最早的分片，设为 0 关闭此规则。</p>
          </div>

          <div class="field">
            <label for="cleanup-free">最低可用空间</label>
            <InputNumber input-id="cleanup-free" v-model="cleanup.min_free_gb" :min="0" :max="1048576"
                         suffix=" GiB" show-buttons size="small" class="field-input" :disabled="cleanupLoading || !cleanup.enabled" />
            <p class="field-hint">每分钟检查录像磁盘。空间不足时从最早的录像开始删除，跳过合并中的分片。设为 0 关闭。</p>
          </div>
          <div class="field">
            <label for="cleanup-interval">运行间隔</label>
            <InputNumber
              input-id="cleanup-interval"
              v-model="cleanup.interval_minutes"
              :min="1"
              :max="10080"
              suffix=" 分钟"
              show-buttons
              size="small"
              class="field-input"
              :disabled="cleanupLoading || !cleanup.enabled"
            />
            <p class="field-hint">保留天数和录像容量上限的检查周期。</p>
          </div>

          <div class="field">
            <label for="cleanup-orphan">无主合并文件宽限期</label>
            <InputNumber input-id="cleanup-orphan" v-model="cleanup.orphan_merge_hours" :min="0" :max="87600"
                         suffix=" 小时" show-buttons size="small" class="field-input" :disabled="cleanupLoading" />
            <p class="field-hint">按文件最后修改时间计算。保留排队中、运行中的任务和已完成的下载文件。设为 0 关闭。</p>
          </div>
          <div class="field">
            <label for="cleanup-missing">缺失录像宽限期</label>
            <InputNumber input-id="cleanup-missing" v-model="cleanup.missing_index_hours" :min="0" :max="87600"
                         suffix=" 小时" show-buttons size="small" class="field-input" :disabled="cleanupLoading" />
            <p class="field-hint">文件持续缺失且再次确认后才移除索引。设为 0 关闭。</p>
          </div>
          <div class="field">
            <label for="cleanup-empty">清理空目录</label>
            <ToggleSwitch input-id="cleanup-empty" v-model="cleanup.remove_empty_dirs" :disabled="cleanupLoading" />
            <p class="field-hint">以上两项宽限期和空目录清理随专用存储目录任务执行，需要启用 NVR_STORAGE_CLEANUP=1。</p>
          </div>
          <div class="field-actions">
            <Button
              label="保存"
              icon="pi pi-check"
              size="small"
              :loading="cleanupSaving"
              :disabled="cleanupLoading"
              @click="onSaveCleanup"
            />
          </div>
        </div>
      </template>
    </Card>

    <Card v-show="activeSection === 'security'" class="data-card settings-pane">
      <template #header>
        <div class="card-header">
          <i class="pi pi-shield card-header-icon" />
          <span class="card-header-title">账户安全</span>
        </div>
      </template>
      <template #content>
        <div class="form-horizontal">
          <div class="field">
            <span class="field-label">当前账号</span>
            <span class="mono-text">{{ currentUsername || '-' }}</span>
          </div>

          <div class="field">
            <label for="old-password">旧密码</label>
            <Password
              input-id="old-password"
              v-model="oldPassword"
              :feedback="false"
              toggle-mask
              size="small"
              class="field-input"
            />
          </div>

          <div class="field">
            <label for="new-password">新密码</label>
            <Password
              input-id="new-password"
              v-model="newPassword"
              :feedback="false"
              toggle-mask
              size="small"
              class="field-input"
            />
          </div>

          <div class="field">
            <label for="confirm-password">确认新密码</label>
            <Password
              input-id="confirm-password"
              v-model="confirmNewPassword"
              :feedback="false"
              toggle-mask
              size="small"
              class="field-input"
            />
            <p class="field-hint">修改成功后，该账号在其他设备上的登录会话将全部失效。</p>
          </div>

          <div class="field-actions">
            <Button
              label="修改密码"
              icon="pi pi-key"
              size="small"
              :loading="passwordSaving"
              @click="onChangePassword"
            />
          </div>
        </div>
      </template>
    </Card>

    <Card v-show="activeSection === 'users'" class="data-card settings-pane">
      <template #header>
        <div class="card-header">
          <i class="pi pi-users card-header-icon" />
          <span class="card-header-title">用户管理</span>
          <Button
            label="添加用户"
            icon="pi pi-plus"
            size="small"
            class="user-add-button"
            @click="openAddUser"
          />
        </div>
      </template>
      <template #content>
        <DataTable :value="users" :loading="usersLoading" size="small">
          <template #empty>
            <div class="empty-state">
              <i class="pi pi-users empty-state-icon" />
              <p class="empty-state-text">暂无用户</p>
            </div>
          </template>
          <Column field="username" header="用户名">
            <template #body="{ data }">
              <span class="mono-text">{{ data.username }}</span>
              <span v-if="data.username === currentUsername" class="user-self-tag">当前</span>
            </template>
          </Column>
          <Column field="create_time" header="创建时间">
            <template #body="{ data }">{{ formatDateTime(data.create_time) }}</template>
          </Column>
          <Column field="update_time" header="更新时间">
            <template #body="{ data }">{{ formatDateTime(data.update_time) }}</template>
          </Column>
          <Column header="操作" class="user-actions-column">
            <template #body="{ data }">
              <Button
                icon="pi pi-trash"
                severity="danger"
                text
                size="small"
                :disabled="data.username === currentUsername"
                @click="onRemoveUser(data)"
              />
            </template>
          </Column>
        </DataTable>
      </template>
    </Card>

    <Dialog
      v-model:visible="addUserVisible"
      header="添加用户"
      modal
      class="user-add-dialog"
    >
      <div class="field settings-field">
        <label for="add-username">用户名</label>
        <InputText
          id="add-username"
          v-model="addUsername"
          size="small"
          class="field-input"
          autocomplete="off"
        />
      </div>
      <div class="field settings-field">
        <label for="add-password">密码</label>
        <Password
          input-id="add-password"
          v-model="addUserPassword"
          :feedback="false"
          toggle-mask
          size="small"
          class="field-input"
        />
      </div>
      <template #footer>
        <Button
          label="取消"
          severity="secondary"
          text
          size="small"
          @click="addUserVisible = false"
        />
        <Button
          label="创建"
          icon="pi pi-check"
          size="small"
          :loading="addUserSaving"
          @click="onAddUser"
        />
      </template>
    </Dialog>
  </div>
</template>

<style scoped>
.settings-layout {
  display: grid;
  grid-template-columns: 13.375rem minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr);
  height: 100%;
  border: 1px solid rgb(148 163 184 / 15%);
  border-radius: 0.75rem;
  overflow: hidden;
  background: rgb(15 23 42 / 32%);
}

.settings-sidebar {
  padding: 0.75rem;
  background: rgb(15 23 42 / 55%);
  border-right: 1px solid rgb(148 163 184 / 15%);
  overflow-y: auto;
}

.settings-sidebar h1 {
  margin: 0.5rem 0.625rem 1rem;
  font-size: 1rem;
}

.settings-sidebar nav {
  display: grid;
  gap: 0.125rem;
}

.settings-sidebar button {
  display: flex;
  align-items: center;
  gap: 0.625rem;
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

.settings-sidebar button:hover {
  background: rgb(148 163 184 / 10%);
  color: #e2e8f0;
}

.settings-sidebar button[aria-current] {
  background: rgb(56 189 248 / 13%);
  color: #e2e8f0;
  font-weight: 600;
}

.settings-sidebar button[aria-current] i {
  color: #38bdf8;
}

.settings-sidebar button:focus-visible {
  outline: 2px solid #38bdf8;
  outline-offset: 1px;
}

.settings-sidebar .settings-picker {
  display: none;
}

.settings-pane {
  overflow-y: auto;
  padding: 1.75rem;
  min-width: 0;
}

.settings-pane.data-card,
.settings-pane :deep(.transport-settings) {
  background: transparent;
  border: 0;
  border-radius: 0;
  box-shadow: none;
  backdrop-filter: none;
}

.settings-pane :deep(.p-card-header) {
  padding: 0 0 1rem;
  border-bottom: 1px solid rgb(148 163 184 / 15%);
}

.settings-pane :deep(.p-card-content) {
  padding: 1.25rem 0 0;
}

.settings-pane :deep(.form-horizontal) {
  max-width: 40rem;
}

@media (width <= 768px) {
  .settings-layout {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr);
  }

  .settings-sidebar {
    display: flex;
    justify-content: space-between;
    align-items: center;
    border-right: 0;
    border-bottom: 1px solid rgb(148 163 184 / 15%);
  }

  .settings-sidebar h1 {
    margin: 0 0.25rem;
  }

  .settings-sidebar nav {
    display: none;
  }

  .settings-sidebar .settings-picker {
    display: inline-flex;
    min-width: 9rem;
  }

  .settings-pane {
    padding: 1rem;
  }
}

.settings-field {
  max-width: 32rem;
}

.user-add-button {
  margin-left: auto;
}

.user-self-tag {
  margin-left: 0.5rem;
  padding: 0.1rem 0.4rem;
  border: 1px solid rgb(59 130 246 / 40%);
  border-radius: 0.375rem;
  font-size: 0.7rem;
  color: #38bdf8;
}

.user-add-dialog {
  width: 22rem;
}
</style>
