// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import js from '@eslint/js'
import globals from 'globals'
import reactHooks from 'eslint-plugin-react-hooks'
import reactRefresh from 'eslint-plugin-react-refresh'
import tseslint from 'typescript-eslint'
import { defineConfig, globalIgnores } from 'eslint/config'

const TAURI_IMPORTS = {
  group: ['@tauri-apps/*'],
  message: 'Take system calls from @/lib/platform and core calls from @/lib/tauri.',
}
const DEMO_IMPORT = {
  group: ['@/lib/demo', '**/lib/demo', './demo'],
  message: 'Ask CAN in @/lib/platform what this build can do.',
}

export default defineConfig([
  globalIgnores(['dist', 'dist-mock', 'src-tauri/target']),
  {
    files: ['**/*.{ts,tsx}'],
    extends: [
      js.configs.recommended,
      tseslint.configs.recommended,
      reactHooks.configs.flat.recommended,
      reactRefresh.configs.vite,
    ],
    languageOptions: {
      ecmaVersion: 'latest',
      globals: globals.browser,
    },
  },
  // Pages reach the system through lib/platform and the core through
  // lib/tauri, and ask lib/platform what the build can do, so the demo and a
  // phone can answer in their own way. Only the demo's router reads the demo
  // flag itself. A later block replaces the rule of an earlier one.
  {
    files: ['src/**/*.{ts,tsx}'],
    ignores: ['src/lib/platform.ts', 'src/dev/**', 'src/**/*.test.{ts,tsx}'],
    rules: { 'no-restricted-imports': ['error', { patterns: [TAURI_IMPORTS, DEMO_IMPORT] }] },
  },
  {
    files: ['src/main.tsx', 'src/components/layout/TopBar.tsx'],
    rules: { 'no-restricted-imports': ['error', { patterns: [TAURI_IMPORTS] }] },
  },
  {
    files: ['src/lib/tauri.ts'],
    rules: { 'no-restricted-imports': ['error', { patterns: [DEMO_IMPORT] }] },
  },
])
