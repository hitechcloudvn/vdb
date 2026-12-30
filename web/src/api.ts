import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

export type Obj = Record<string, any>;
export const isAdmin = __APP__ === "admin";
export const isNative = __APP__ === "native";

const TOKEN = "vdb.token", SERVER = "vdb.server";
export const session = {
  get token() { return localStorage.getItem(TOKEN); },
  set token(v: string | null) { v ? localStorage.setItem(TOKEN, v) : localStorage.removeItem(TOKEN); },
  /** Ứng dụng cho phép trỏ tới máy chủ khác, ví dụ môi trường thử nghiệm. */
  get server() { return isNative ? localStorage.getItem(SERVER) || __API__ : ""; },
  set server(v: string) { localStorage.setItem(SERVER, v.replace(/\/+$/, "")); },
};

export class ApiError extends Error {
  constructor(public status: number, message: string) { super(message); }
}

export async function api<T = any>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (!isNative) headers["X-VDB-Realm"] = isAdmin ? "staff" : "client";
  else if (session.token) headers.Authorization = `Bearer ${session.token}`;
  let r: Response;
  try {
    r = await fetch(`${session.server}/api/v1${path}`, { signal: AbortSignal.timeout(path === "/me" || path.startsWith("/auth/") ? 10_000 : 120_000), method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  } catch {
    throw new ApiError(0, "Không kết nối được máy chủ, kiểm tra mạng rồi thử lại");
  }
  const data = await r.json().catch(() => null);
  if (!r.ok) {
    if (r.status === 401) session.token = null;
    throw new ApiError(r.status, data?.message ?? `Máy chủ trả lỗi ${r.status}`);
  }
  return data as T;
}

export function useGet<T = any>(path: string | null, refresh?: number | ((d: T | undefined) => number | false)) {
  return useQuery<T, ApiError>({
    queryKey: [path], enabled: path !== null, queryFn: () => api<T>("GET", path!),
    refetchInterval: typeof refresh === "function" ? (q) => refresh(q.state.data) : refresh,
  });
}

/** Gửi thay đổi rồi làm mới mọi dữ liệu đang hiển thị. */
export function useSend<T = any>(onDone?: (r: T) => void) {
  const qc = useQueryClient();
  return useMutation<T, ApiError, [method: string, path: string, body?: unknown]>({
    mutationFn: (a) => api<T>(...a),
    onSuccess: async (r) => { await qc.invalidateQueries(); onDone?.(r); },
  });
}
