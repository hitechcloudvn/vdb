import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { NavLink } from "react-router-dom";
import type { ApiError, Obj } from "./api";

export const vnd = (n: number) => n.toLocaleString("vi-VN") + " đ";
export const when = (s?: string | null) => s ? new Date(s).toLocaleString("vi-VN", { dateStyle: "short", timeStyle: "short" }) : "–";
export const second = (s: string) => new Date(s).toLocaleString("vi-VN", { dateStyle: "short", timeStyle: "medium" });
export const day = (s?: string | null) => s ? new Date(s).toLocaleDateString("vi-VN") : "–";
export const ram = (mb: number) => mb >= 1024 ? `${(mb / 1024).toLocaleString("vi-VN", { maximumFractionDigits: 1 })} GB` : `${mb} MB`;
export const bytes = (n: number) => {
  for (const u of ["B", "KB", "MB", "GB"]) { if (n < 1024) return `${n.toLocaleString("vi-VN", { maximumFractionDigits: n >= 100 || u === "B" ? 0 : 1 })} ${u}`; n /= 1024; }
  return `${n.toLocaleString("vi-VN", { maximumFractionDigits: 1 })} TB`;
};

const STATE: Record<string, [string, string]> = {
  running: ["Đang chạy", "ok"], provisioning: ["Đang tạo", "busy"], updating: ["Đang cập nhật", "busy"], deleting: ["Đang xoá", "busy"],
  stopped: ["Đã dừng", "idle"], suspended: ["Tạm ngưng", "warn"], awaiting_payment: ["Chờ thanh toán", "warn"], error: ["Lỗi", "bad"],
  queued: ["Đang chờ", "busy"], succeeded: ["Hoàn tất", "ok"], completed: ["Hoàn tất", "ok"], failed: ["Thất bại", "bad"],
  unpaid: ["Chưa thanh toán", "warn"], paid: ["Đã thanh toán", "ok"], void: ["Đã huỷ", "idle"], degraded: ["Suy giảm", "warn"],
  active: ["Hoạt động", "ok"], draining: ["Ngừng nhận mới", "warn"], ready: ["Sẵn sàng", "ok"], pending: ["Đang đồng bộ", "busy"],
};
export function Badge({ s, op }: { s: string; op?: boolean }) {
  const [text, tone] = op && s === "running" ? ["Đang chạy", "busy"] : STATE[s] ?? [s, "idle"];
  return <span className={`badge ${tone}`}><i aria-hidden />{text}</span>;
}
/** Trạng thái instance có xét sức khoẻ từng node. */
export const Health = ({ i }: { i: Obj }) => <Badge s={i.state === "running" && i.healthy_members < i.node_count ? "degraded" : i.state} />;

export const ENGINE: Record<string, string> = { vcas: "vCAS", mariadb: "MariaDB", postgresql: "PostgreSQL", mysql: "MySQL", opensearch: "OpenSearch", kafka: "Kafka", redis: "Redis", valkey: "Valkey" };
export const EngineMark = ({ e }: { e: string }) => <span className="mark" data-e={e} aria-hidden>{({ vcas: "vC", mariadb: "Ma", postgresql: "Pg", mysql: "My", opensearch: "Os", kafka: "Kf", redis: "Re", valkey: "Vk" } as Obj)[e]}</span>;
export const ACCESS: Record<string, string> = { admin: "Toàn quyền", readwrite: "Đọc và ghi", readonly: "Chỉ đọc", writeonly: "Chỉ ghi" };
export const OPS: Record<string, string> = { provision: "Khởi tạo", apply: "Áp dụng cấu hình", scale: "Đổi số node", restart: "Khởi động lại", start: "Khởi động", stop: "Dừng", failover: "Chuyển đổi node chính", rebuild: "Dựng lại replica", backup: "Sao lưu", import: "Chuyển dữ liệu", delete: "Xoá" };

export function Err({ e }: { e?: Error | null }) { return e ? <p className="alert bad" role="alert">{e.message}</p> : null; }
export function Load({ q, children }: { q: { isPending: boolean; error: ApiError | null; data?: any }; children: ReactNode }) {
  if (q.data !== undefined) return <>{children}</>;
  return q.error ? <Err e={q.error} /> : <p className="muted pad">Đang tải…</p>;
}
export const Empty = ({ title, children }: { title: string; children?: ReactNode }) => <div className="empty"><h3>{title}</h3>{children}</div>;
export const Head = ({ title, children }: { title: ReactNode; children?: ReactNode }) => <header className="head"><h1>{title}</h1><div className="row">{children}</div></header>;
export const Panel = ({ title, action, children }: { title?: ReactNode; action?: ReactNode; children: ReactNode }) =>
  <section className="panel">{(title || action) && <div className="panel-head"><h2>{title}</h2>{action}</div>}{children}</section>;

export function Table({ cols, rows, empty }: { cols: string[]; rows: ReactNode[][]; empty?: string }) {
  if (!rows.length) return <p className="muted pad">{empty ?? "Chưa có dữ liệu"}</p>;
  return <div className="scroll"><table><thead><tr>{cols.map((c) => <th key={c}>{c}</th>)}</tr></thead>
    <tbody>{rows.map((r, i) => <tr key={i}>{r.map((c, j) => <td key={j} data-l={cols[j]}>{c}</td>)}</tr>)}</tbody></table></div>;
}

export const Tags = ({ v }: { v: string[] }) => v.length ? <span className="tags">{v.map((t) => <span key={t}>{t}</span>)}</span> : null;

export function Copy({ text }: { text: string }) {
  const [done, set] = useState(false);
  return <button type="button" className="link" onClick={() => navigator.clipboard.writeText(text).then(() => { set(true); setTimeout(() => set(false), 1500); })}>{done ? "Đã chép" : "Chép"}</button>;
}
export const Code = ({ children }: { children: string }) => <div className="code"><pre>{children}</pre><Copy text={children} /></div>;

/** Hộp thoại có biểu mẫu. `confirm` buộc gõ lại một chuỗi trước khi thực hiện việc không hoàn tác được. */
export function Dialog({ title, submit = "Lưu", danger, busy, error, confirm, onSubmit, onClose, children }: {
  title: string; submit?: string; danger?: boolean; busy?: boolean; error?: Error | null; confirm?: string;
  onSubmit?: (f: FormData) => void; onClose: () => void; children?: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const [typed, setTyped] = useState("");
  useEffect(() => { ref.current?.showModal(); }, []);
  const go = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); onSubmit?.(new FormData(e.currentTarget)); };
  return <dialog ref={ref} onClose={onClose} aria-label={title}><form onSubmit={go}>
    <h2>{title}</h2>
    <div className="stack">{children}
      {confirm && <Field label={<>Gõ <b>{confirm}</b> để xác nhận</>}><input value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" /></Field>}
      <Err e={error} /></div>
    <footer><button type="button" onClick={onClose}>{onSubmit ? "Huỷ" : "Đóng"}</button>
      {onSubmit && <button className={danger ? "danger" : "primary"} disabled={busy || (!!confirm && typed !== confirm)}>{busy ? "Đang gửi…" : submit}</button>}</footer>
  </form></dialog>;
}
export const Field = ({ label, hint, children }: { label: ReactNode; hint?: ReactNode; children: ReactNode }) =>
  <label className="field"><span>{label}</span>{children}{hint && <small>{hint}</small>}</label>;

export function Shell({ nav, side, children }: { nav: [string, string][]; side: ReactNode; children: ReactNode }) {
  return <div className="shell"><aside><div className="brand"><img src={`${import.meta.env.BASE_URL}icon.svg`} alt="" width={34} height={34} /><div><b>HiTechCloud</b><span>vDB{__APP__ === "admin" ? " · Quản trị" : ""}</span></div></div>
    <nav>{nav.map(([to, label]) => <NavLink key={to} to={to} end={to === "/"}>{label}</NavLink>)}</nav><div className="side">{side}</div></aside>
    <main>{children}</main></div>;
}
