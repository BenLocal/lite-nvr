import type { Page } from '@playwright/test'

export interface ApiResponse<T> {
  code: number
  message: string
  data: T
}

export async function seedAuth(page: Page, token = 'e2e-token'): Promise<void> {
  await page.route('**/api/system/timezone', route =>
    route.fulfill({ json: okJson({ timezone: 'Asia/Shanghai' }) }),
  )
  await page.addInitScript((t) => {
    localStorage.setItem('nvr-auth-token', t)
  }, token)
}

export function okJson<T>(data: T): ApiResponse<T> {
  return { code: 0, message: 'success', data }
}

export function errJson(message: string, code = 1): ApiResponse<null> {
  return { code, message, data: null }
}

export function trackPageErrors(page: Page): string[] {
  const errors: string[] = []
  page.on('pageerror', (error) => {
    errors.push(error.message)
  })
  return errors
}
