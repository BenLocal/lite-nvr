import { request } from './request'

export type PluginInput = 'video' | 'audio'
export interface PluginEvent {
  name: string
  value: unknown
}
interface Binding {
  name: string
  device: string
  input: PluginInput
  settings: unknown
  permissions: { rknn: boolean, rkllm: boolean }
}
export interface Plugin extends Binding {
  id: string
  digest: string
  enabled: boolean
  status: {
    state: string
    count: number
    inference: string | null
    dropped: number
    events: PluginEvent[]
    error: string | null
  } | null
}

export function plugins() {
  return request<Plugin[]>('/plugins/list')
}

export function bundledPlugins() {
  return request<string[]>('/plugins/bundled')
}

export async function install(binding: Binding, file: File | string) {
  if (typeof file === 'string') {
    return request<PluginEvent[]>('/plugins/install', { method: 'POST', body: { ...binding, bundled: file } })
  }
  const reader = new FileReader()
  const wasm = await new Promise<string>((resolve, reject) => {
    reader.onload = () => resolve(String(reader.result).split(',')[1] ?? '')
    reader.onerror = () => reject(new Error('读取文件失败'))
    reader.readAsDataURL(file)
  })
  return request<PluginEvent[]>('/plugins/install', { method: 'POST', body: { ...binding, wasm } })
}

export function setEnabled(id: string, enabled: boolean) {
  return request<null>('/plugins/' + id + '/enable', { method: 'POST', body: { enabled } })
}

export function remove(id: string) {
  return request<null>('/plugins/' + id + '/remove', { method: 'POST' })
}
