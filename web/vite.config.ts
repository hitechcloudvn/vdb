import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// vite build --mode …: portal (khách, web) | admin (nhân viên) | native (khách, đóng gói trong ứng dụng)
export default defineConfig(({ mode }) => {
  const app = ["admin", "native"].includes(mode) ? mode : "portal";
  const api = process.env.VDB_API ?? (app === "native" ? "https://vdb.hitechcloud.vn" : "http://localhost:8080");
  return {
  plugins: [react()],
  base: app === "admin" ? "/admin/" : app === "native" ? "./" : "/",
  define: { __APP__: JSON.stringify(app), __API__: JSON.stringify(app === "native" ? api : "") },
  build: { outDir: `dist/${app}`, assetsInlineLimit: 0 },
  server: { port: 5173, proxy: { "/api": api } },
  };
});
