import { getTimeZone } from '../api/settings'
import { timeZone } from '../utils/timezone'
import { createRouter, createWebHistory } from 'vue-router'
import { useAuth } from '../composables/useAuth'

const router = createRouter({
  history: createWebHistory(import.meta.env.BASE_URL),
  routes: [
    {
      path: '/login',
      name: 'login',
      component: () => import('../views/LoginView.vue'),
      meta: { guest: true },
    },
    {
      path: '/',
      component: () => import('../layouts/AppLayout.vue'),
      meta: { requiresAuth: true },
      children: [
        {
          path: '',
          name: 'home',
          component: () => import('../views/DashboardView.vue'),
        },
        {
          path: 'device',
          alias: 'devices',
          name: 'device',
          component: () => import('../views/DeviceListView.vue'),
        },
        {
          path: 'device/new',
          name: 'device-create',
          component: () => import('../views/DeviceFormView.vue'),
        },
        {
          path: 'device/:id/edit',
          name: 'device-edit',
          component: () => import('../views/DeviceFormView.vue'),
        },
        {
          path: 'switcher',
          name: 'switcher',
          component: () => import('../views/SwitcherView.vue'),
        },
        {
          path: 'mixer',
          name: 'mixer',
          component: () => import('../views/AudioMixerView.vue'),
        },
        {
          path: 'playback',
          name: 'playback',
          component: () => import('../views/PlaybackView.vue'),
        },
        {
          path: 'chat',
          name: 'chat',
          component: () => import('../views/ChatView.vue'),
        },
        {
          path: 'settings',
          name: 'settings',
          component: () => import('../views/SettingsView.vue'),
        },
      ],
    },
  ],
})

router.beforeEach(async (to) => {
  const { isLoggedIn } = useAuth()
  const requiresAuth = to.matched.some((r) => r.meta.requiresAuth)
  const guestOnly = to.matched.some((r) => r.meta.guest)

  if (requiresAuth && !isLoggedIn.value) {
    return { name: 'login', query: { redirect: to.fullPath } }
  }
  if (guestOnly && isLoggedIn.value) {
    return { name: 'home' }
  }
  if (requiresAuth) {
    try {
      const settings = await getTimeZone()
      if (settings?.timezone) timeZone.value = settings.timezone
    } catch {
      // Keep the last known zone when the server is temporarily unavailable.
    }
  }
  return true
})

export default router
