import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

// 产物落在 dist/，位置沿用 P0 壳的约定（tauri 壳按这个目录取前端）。
// 端口不在这里写死：dev 用 `npm run dev` 时由 Vite 自己选，避免与宿主端口抢。
export default defineConfig({
  plugins: [vue()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
  },
});
