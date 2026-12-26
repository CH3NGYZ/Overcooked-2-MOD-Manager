import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

// https://vite.dev/config/
export default defineConfig({
  plugins: [vue()],
  build: {
    // Mermaid 的 ELK 单文件压缩后约 1.46 MB，保持按需加载并据此设置上限。
    chunkSizeWarningLimit: 1600,
    rolldownOptions: {
      output: {
        // 分包后保持模块初始化顺序，语言表之间也有共享引用。
        strictExecutionOrder: true,
        codeSplitting: {
          groups: [
            { name: 'locales', test: /[\\/]src[\\/]locale[\\/]/, maxSize: 300_000 },
            { name: 'markdown', test: /[\\/]node_modules[\\/](?:markdown-it|highlight\.js)[\\/]/, maxSize: 300_000 },
          ],
        },
      },
    },
  },
  // 依赖扫描只看真实入口，避免把 target 下的验证用 html 当作页面。
  optimizeDeps: {
    entries: ['index.html', 'src/**/*.ts', 'src/**/*.vue'],
  },
  // 调试时可用 VITE_CACHE_DIR 隔离依赖缓存，避免重建时清理旧缓存目录。
  cacheDir: process.env.VITE_CACHE_DIR || 'node_modules/.vite',
  // 不要监视构建产物和工具目录。target 有十多万物件、上百 GB，
  // 它的变更事件会把 dev server 主线程拖住（实测首次编译单个 SFC 从 40ms 变成 11s）。
  server: {
    watch: {
      ignored: ['**/target/**', '**/src-tauri/**', '**/src-gpui/**', '**/dist/**', '**/.dsh-ops/**', '**/.tmp/**'],
    },
  },
})
