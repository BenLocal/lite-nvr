import { describe, expect, it } from 'vitest'
import { formatDateTime, localDay, parseWallTime } from './timezone'

describe('system time zone', () => {
  it('maps different wall times to the same UTC instant', () => {
    const utc = Date.parse('2026-12-16T16:00:00Z')
    expect(parseWallTime('2026-12-17T00:00', 'Asia/Shanghai')).toBe(utc / 1000)
    expect(parseWallTime('2026-12-16T16:00', 'Etc/UTC')).toBe(utc / 1000)
    expect(parseWallTime('2026-12-16T21:45', 'Asia/Kathmandu')).toBe(utc / 1000)
    expect(formatDateTime(utc, 'Asia/Shanghai')).toContain('00:00:00')
    expect(formatDateTime(utc, 'UTC')).toContain('16:00:00')
    expect(localDay(utc, 'Asia/Shanghai').startMs).toBe(utc)
  })

  it('handles clock changes without silently choosing an ambiguous instant', () => {
    const zone = 'America/New_York'
    for (const [date, hours] of [['2026-03-08', 23], ['2026-11-01', 25]] as const) {
      const day = localDay(Date.parse(date + 'T12:00Z'), zone)
      expect(day.endMs - day.startMs).toBe(hours * 3600000)
    }
    expect(parseWallTime('2026-03-08T02:30', zone)).toBeNaN()
    expect(parseWallTime('2026-11-01T01:30', zone)).toBeNaN()
  })
})
