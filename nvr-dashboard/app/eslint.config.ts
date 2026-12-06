import { globalIgnores } from 'eslint/config'
import { defineConfigWithVueTs, vueTsConfigs } from '@vue/eslint-config-typescript'
import pluginVue from 'eslint-plugin-vue'
import skipFormatting from 'eslint-config-prettier/flat'

// To allow more languages other than `ts` in `.vue` files, uncomment the following lines:
// import { configureVueProject } from '@vue/eslint-config-typescript'
// configureVueProject({ scriptLangs: ['ts', 'tsx'] })
// More info at https://github.com/vuejs/eslint-config-typescript/#advanced-setup

export default defineConfigWithVueTs(
  {
    name: 'app/files-to-lint',
    files: ['**/*.{vue,ts,mts,tsx}'],
  },

  globalIgnores(['**/dist/**', '**/dist-ssr/**', '**/coverage/**', 'public/**']),

  ...pluginVue.configs['flat/essential'],
  vueTsConfigs.recommended,

  {
    name: 'app/repo-invariants',
    files: ['**/*.{vue,ts,mts,tsx}'],
    rules: {
      eqeqeq: ['error', 'smart'],
      'no-var': 'error',
      'prefer-const': 'error',
      'no-empty': 'error',
      '@typescript-eslint/no-explicit-any': 'error',
      '@typescript-eslint/ban-ts-comment': [
        'error',
        {
          'ts-ignore': true,
          'ts-nocheck': true,
          'ts-expect-error': 'allow-with-description',
        },
      ],
      'no-restricted-globals': [
        'error',
        { name: 'alert', message: 'Use PrimeVue Toast instead of alert()' },
        { name: 'confirm', message: 'Use PrimeVue ConfirmDialog instead of confirm()' },
        { name: 'prompt', message: 'Use PrimeVue Dialog instead of prompt()' },
      ],
      'no-restricted-properties': [
        'error',
        { object: 'window', property: 'alert', message: 'Use PrimeVue Toast instead of window.alert' },
        {
          object: 'window',
          property: 'confirm',
          message: 'Use PrimeVue ConfirmDialog instead of window.confirm',
        },
        { object: 'window', property: 'prompt', message: 'Use PrimeVue Dialog instead of window.prompt' },
      ],
    },
  },

  {
    name: 'app/api-boundary',
    files: ['src/**/*.{ts,vue}'],
    ignores: ['src/api/**', '**/*.test.ts'],
    rules: {
      'no-restricted-globals': [
        'error',
        { name: 'fetch', message: 'Place HTTP requests under src/api/ modules.' },
        { name: 'alert', message: 'Use PrimeVue Toast instead of alert()' },
        { name: 'confirm', message: 'Use PrimeVue ConfirmDialog instead of confirm()' },
        { name: 'prompt', message: 'Use PrimeVue Dialog instead of prompt()' },
      ],
      'no-restricted-properties': [
        'error',
        { object: 'window', property: 'fetch', message: 'Place HTTP requests under src/api/ modules.' },
        { object: 'globalThis', property: 'fetch', message: 'Place HTTP requests under src/api/ modules.' },
        { object: 'window', property: 'alert', message: 'Use PrimeVue Toast instead of window.alert' },
        {
          object: 'window',
          property: 'confirm',
          message: 'Use PrimeVue ConfirmDialog instead of window.confirm',
        },
        { object: 'window', property: 'prompt', message: 'Use PrimeVue Dialog instead of window.prompt' },
      ],
    },
  },

  skipFormatting,
)
