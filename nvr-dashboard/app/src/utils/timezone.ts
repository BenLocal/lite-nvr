import { Temporal } from '@js-temporal/polyfill'
import { computed, ref } from 'vue'

export const timeZone = ref('Asia/Shanghai')

function dateFormatter(zone: string) {
  return new Intl.DateTimeFormat('zh-CN', {
    timeZone: zone, hourCycle: 'h23', year: 'numeric', month: 'numeric', day: 'numeric',
    hour: '2-digit', minute: '2-digit', second: '2-digit',
  })
}

const dateTime = computed(() => dateFormatter(timeZone.value))
const clock = computed(() => new Intl.DateTimeFormat('zh-CN', {
  timeZone: timeZone.value, hourCycle: 'h23', hour: '2-digit', minute: '2-digit', second: '2-digit',
}))

export function formatDateTime(value: string | number, zone = timeZone.value) {
  const date = new Date(value)
  const formatter = zone === timeZone.value ? dateTime.value : dateFormatter(zone)
  return Number.isNaN(date.getTime()) ? '-' : formatter.format(date)
}

export function formatClock(ms: number) {
  return clock.value.format(ms)
}

export function parseWallTime(value: string, zone = timeZone.value) {
  if (!value) return NaN
  try {
    const local = Temporal.PlainDateTime.from(value)
    return local.toZonedDateTime(zone, { disambiguation: 'reject' }).epochMilliseconds / 1000
  } catch {
    return NaN
  }
}

export function localDay(ms: number, zone = timeZone.value) {
  const date = Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(zone).toPlainDate()
  const startMs = date.toZonedDateTime(zone).epochMilliseconds
  const endMs = date.add({ days: 1 }).toZonedDateTime(zone).epochMilliseconds
  return { startMs, endMs }
}
