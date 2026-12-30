// Cầu nối với vỏ ứng dụng: Tauri (Windows, macOS, Linux, Android, iOS) hoặc ArkTS (HarmonyOS).
import { api, session } from "./api";

interface Shell { openUrl(url: string): Promise<unknown>; onDeepLink(cb: (url: string) => void): void }
declare global {
  interface Window {
    __TAURI__?: { core: { invoke(cmd: string, args?: object): Promise<any> }; event: { listen(e: string, cb: (e: { payload: any }) => void): Promise<unknown> } };
    vdbHarmony?: { openUrl(url: string): void; takeDeepLink(): string };
    vdbDeepLink?: (url: string) => void;
  }
}

function shell(): Shell | null {
  const t = window.__TAURI__;
  if (t) return {
    openUrl: (url) => t.core.invoke("open_url", { url }),
    onDeepLink: (cb) => {
      void t.event.listen("deep-link", (e) => cb(e.payload));
      // Ứng dụng có thể được chính đường dẫn này khởi động.
      void t.core.invoke("take_deep_link").then((u: string | null) => u && cb(u));
    },
  };
  const h = window.vdbHarmony;
  if (h) return {
    openUrl: async (url) => h.openUrl(url),
    onDeepLink: (cb) => { window.vdbDeepLink = cb; const u = h.takeDeepLink(); if (u) cb(u); },
  };
  return null;
}

const VERIFIER = "vdb.verifier";
const b64 = (b: Uint8Array) => btoa(String.fromCharCode(...b)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=/g, "");

/** Mở trình duyệt hệ thống để đăng nhập HiTechCloud ID; kết quả quay về qua deep link. */
export async function startLogin() {
  const verifier = b64(crypto.getRandomValues(new Uint8Array(32)));
  localStorage.setItem(VERIFIER, verifier);
  const challenge = b64(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
  await shell()?.openUrl(`${session.server}/api/v1/auth/login?realm=client&app_challenge=${challenge}`);
}

export function listenLogin(done: () => void, failed: (m: string) => void) {
  shell()?.onDeepLink(async (url) => {
    const code = url.startsWith("vn.hitechcloud.vdb://auth") ? new URL(url).searchParams.get("code") : null;
    const verifier = localStorage.getItem(VERIFIER);
    if (!code || !verifier) return;
    localStorage.removeItem(VERIFIER);
    try {
      session.token = (await api("POST", "/auth/app/token", { code, verifier })).token;
      done();
    } catch (e) { failed((e as Error).message); }
  });
}

/** Trong ứng dụng, liên kết ra ngoài phải mở bằng trình duyệt hệ thống. */
export const openExternal = (url: string) => void shell()?.openUrl(url);
