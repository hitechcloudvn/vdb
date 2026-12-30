import { type FormEvent, useMemo, useState } from "react";
import { Link, Navigate, Route, Routes, useNavigate, useSearchParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { api, isNative, type Obj, useGet, useSend } from "./api";
import { Alerts, ApiDocs } from "./features";
import { BackupTable, CidrInput, InstancePage, lines, labels, ParamFields } from "./instance";
import { logout } from "./login";
import { Badge, day, Dialog, Empty, ENGINE, EngineMark, Err, Field, Head, Health, Load, Panel, ram, second, Shell, Table, Tags, vnd, when } from "./ui";

const ROLE: Record<string, string> = { owner: "Chủ sở hữu", operator: "Vận hành", viewer: "Chỉ xem" };

export default function Portal({ me }: { me: Obj }) {
  const [pid, setPid] = useState(() => localStorage.getItem("vdb.project"));
  const [add, setAdd] = useState(false);
  const p = me.projects.find((x: Obj) => x.id === pid) ?? me.projects[0];
  const pick = (id: string) => { localStorage.setItem("vdb.project", id); setPid(id); };
  const s = useSend<{ id: string }>((r) => { setAdd(false); pick(r.id); });
  const can = p?.role !== "viewer";
  return <Shell nav={[["/", "Instance"], ["/sao-luu", "Sao lưu"], ["/canh-bao", "Cảnh báo"], ["/hoa-don", "Hoá đơn"], ["/chi-phi", "Chi phí"], ["/truy-cap", "Thành viên và token"], ["/nhat-ky", "Nhật ký"], ["/api", "REST API"]]}
    side={<><select aria-label="Project" value={p?.id} onChange={(e) => e.target.value === "+" ? setAdd(true) : pick(e.target.value)}>{me.projects.map((x: Obj) => <option key={x.id} value={x.id}>{x.name}</option>)}<option value="+">Tạo project mới…</option></select>
      <span>{me.user.email}</span><button className="link" onClick={logout}>Đăng xuất</button></>}>
    <News />
    {add && <Dialog title="Tạo project" submit="Tạo project" busy={s.isPending} error={s.error} onClose={() => setAdd(false)} onSubmit={(f) => s.mutate(["POST", "/projects", { name: f.get("name") }])}>
      <Field label="Tên project" hint="Mỗi project có instance, thành viên và hoá đơn riêng."><input name="name" required maxLength={64} /></Field></Dialog>}
    {p ? <Routes key={p.id}>
      <Route path="/" element={<List pid={p.id} can={can} />} /><Route path="/tao" element={<Create pid={p.id} />} /><Route path="/i/:id" element={<InstancePage />} />
      <Route path="/sao-luu" element={<><Head title="Sao lưu" /><Panel><BackupTable pid={p.id} can={can} /></Panel></>} />
      <Route path="/hoa-don" element={<Invoices pid={p.id} />} /><Route path="/chi-phi" element={<Costs pid={p.id} />} /><Route path="/truy-cap" element={<Access p={p} me={me} />} /><Route path="/canh-bao" element={<Alerts pid={p.id} can={can} />} /><Route path="/api" element={<ApiDocs pid={p.id} />} /><Route path="/nhat-ky" element={<Audit pid={p.id} />} />
      <Route path="*" element={<Navigate to="/" replace />} /></Routes> : <Empty title="Bạn chưa thuộc project nào"><button className="primary" onClick={() => setAdd(true)}>Tạo project</button></Empty>}
  </Shell>;
}

/** Thông báo đang hiệu lực; người dùng tắt được trên thiết bị của mình. */
function News() {
  const q = useGet<Obj[]>("/announcements", 300_000);
  const [hid, setHid] = useState<string[]>(() => JSON.parse(localStorage.getItem("vdb.news") ?? "[]"));
  const hide = (id: string) => { const v = [...hid, id].slice(-50); localStorage.setItem("vdb.news", JSON.stringify(v)); setHid(v); };
  return <>{q.data?.filter((n) => !hid.includes(n.id)).map((n) => <div key={n.id} className="note" role="status"><span><b className={n.level === "warning" ? "warn" : ""}>{n.title}</b>{n.body && <span style={{ display: "block", whiteSpace: "pre-line" }}>{n.body}</span>}</span><button className="link" onClick={() => hide(n.id)}>Ẩn</button></div>)}</>;
}

function List({ pid, can }: { pid: string; can: boolean }) {
  const q = useGet<Obj[]>(`/projects/${pid}/instances`, (d) => d?.some((i) => i.step !== null) ? 3000 : 15000);
  const [tag, setTag] = useState("");
  const tags = [...new Set((q.data ?? []).flatMap((i) => i.tags as string[]))].sort();
  const shown = (q.data ?? []).filter((i) => !tags.includes(tag) || i.tags.includes(tag));
  return <><Head title="Instance">{tags.length > 0 && <select aria-label="Lọc theo nhãn" style={{ width: 200 }} value={tags.includes(tag) ? tag : ""} onChange={(e) => setTag(e.target.value)}><option value="">Mọi nhãn</option>{tags.map((t) => <option key={t}>{t}</option>)}</select>}{can && !!q.data?.length && <Link className="button primary" to="/tao">Tạo instance</Link>}</Head>
    <Load q={q}>{q.data?.length ? <Panel><Table cols={["Tên", "Trạng thái", "Node", "Gói", "Vùng", "Kỳ tới"]} rows={shown.map((i) => [
      <Link className="who" to={`/i/${i.id}`}><EngineMark e={i.engine} /><span><b>{i.name}</b><small>{ENGINE[i.engine]} {i.version}</small><Tags v={i.tags} /></span></Link>,
      <span><Health i={i} />{i.step && <small style={{ display: "block" }}>{i.step}</small>}</span>, i.state === "running" ? `${i.healthy_members}/${i.node_count}` : i.node_count, i.plan_id.replace(`${i.engine}-`, ""), i.region_id, day(i.period_end)])} /></Panel>
      : <Empty title="Chưa có instance nào"><p className="muted">{can ? "Chọn engine và gói, instance sẵn sàng sau vài phút." : "Người có quyền vận hành có thể tạo instance."}</p>{can && <Link className="button primary" to="/tao">Tạo instance</Link>}</Empty>}</Load></>;
}

function Create({ pid }: { pid: string }) {
  const nav = useNavigate();
  const [sp] = useSearchParams();
  const cat = useGet("/catalog");
  const backups = useGet<Obj[]>(`/projects/${pid}/backups`, (d) => d?.some((b) => b.id === sp.get("backup") && b.state === "running") ? 2000 : false);
  const [coupon, setCoupon] = useState("");
  // Dựng lại từ một thời điểm của PostgreSQL khác: ?instance=…&at=…
  const src = useGet(sp.has("at") ? `/instances/${sp.get("instance")}` : null);
  const point = src.data && { engine: src.data.instance.engine, version: src.data.instance.version, instance_name: src.data.instance.name, created_at: sp.get("at"), state: "completed" } as Obj;
  const from = point ?? backups.data?.find((b) => b.id === sp.get("backup"));
  const [f, setF] = useState<Obj>({ engine: "postgresql", node_count: 1, cycle_months: 1, name: "", cidrs: "", params: {}, backup_enabled: true });
  const set = (v: Obj) => setF((o) => ({ ...o, ...v }));
  const s = useSend<{ id: string }>((r) => nav(`/i/${r.id}`));
  const engine = from?.engine ?? f.engine;
  const e = cat.data?.engines.find((x: Obj) => x.id === engine);
  const plans = useMemo(() => (cat.data?.plans ?? []).filter((p: Obj) => p.engine === engine), [cat.data, engine]);
  const n = e?.node_counts.includes(f.node_count) ? f.node_count : 1;
  const plan = plans.find((p: Obj) => p.id === f.plan_id) ?? plans.find((p: Obj) => p.recommended) ?? plans[0];
  const quote = useQuery<Obj, Error>({ queryKey: ["quote", pid, plan?.id, n, f.cycle_months, f.coupon], enabled: !!plan, retry: false, placeholderData: (o) => o, queryFn: () => api("POST", `/projects/${pid}/quote`, { plan_id: plan.id, node_count: n, cycle_months: f.cycle_months, coupon: f.coupon || null }) });
  if (!cat.data || (sp.has("backup") && !backups.data)) return <Load q={cat}><p className="muted">Đang tải…</p></Load>;
  if (sp.has("at") && !point) return <><Head title="Khôi phục về thời điểm" /><Load q={src}>{null}</Load></>;
  if (sp.has("backup") && !from) return <Head title="Bản sao lưu không còn tồn tại" />;
  if (from && !["running", "completed"].includes(from.state)) return <Head title="Bản sao lưu này không dùng được" />;
  const waiting = from?.state === "running";
  const regions = cat.data.regions.filter((r: Obj) => r.enabled);
  const region = regions.find((r: Obj) => r.id === f.region_id) ?? regions[0];
  const version = f.version ?? from?.version ?? e.versions.find((v: Obj) => v.is_default)?.version;
  const t = quote.data;
  const go = (ev: FormEvent) => { ev.preventDefault(); s.mutate(["POST", `/projects/${pid}/instances`, { name: f.name, engine, version, plan_id: plan.id, region_id: region.id, node_count: n, cycle_months: f.cycle_months, allowed_cidrs: lines(f.cidrs), params: f.params, backup_enabled: f.backup_enabled, restore_backup_id: from?.id ?? null, restore_point: point ? { instance_id: sp.get("instance"), at: sp.get("at") } : null, tags: labels(f.tags ?? ""), coupon: f.coupon || null }]); };
  const radio = (name: string, value: string, checked: boolean, on: () => void, body: React.ReactNode, disabled = false) => <label key={value}><input type="radio" name={name} checked={checked} disabled={disabled} onChange={on} />{body}</label>;
  return <><Head title={from ? `Khôi phục ${from.instance_name}` : "Tạo instance"} />
    {from && <p className="note">Tạo instance {ENGINE[engine]} mới với dữ liệu lúc {second(from.created_at)}. Instance cũ không thay đổi.{point && " User của instance cũ được giữ cùng mật khẩu, riêng vdbadmin có mật khẩu mới."}</p>}
    <form className="order" onSubmit={go}><div>
      {!from && <Panel title="Engine"><div className="pick">{cat.data.engines.map((x: Obj) => radio("engine", x.id, x.id === engine, () => set({ engine: x.id, plan_id: undefined, version: undefined, params: {} }),
        <><span className="who"><EngineMark e={x.id} />{ENGINE[x.id]}</span><small>{x.description}</small></>, !x.versions.length))}</div></Panel>}
      <Panel title="Gói"><div className="pick">{plans.map((p: Obj) => radio("plan", p.id, p.id === plan?.id, () => set({ plan_id: p.id }),
        <><b>{p.name}</b><span>{p.vcpu} vCPU · {ram(p.ram_mb)} RAM</span>{p.storage_gb > 0 && <span>{p.storage_gb} GB đĩa</span>}<span className="price">{vnd(p.price_vnd)}</span><small>mỗi node, mỗi tháng</small></>))}</div></Panel>
      <Panel title="Cấu hình"><div className="grid2">
        <Field label="Tên instance"><input required maxLength={64} value={f.name} onChange={(x) => set({ name: x.target.value })} placeholder="don-hang-production" /></Field>
        <Field label="Phiên bản" hint={e.versions.find((v: Obj) => v.version === version)?.note}><select value={version} disabled={!!point} onChange={(x) => set({ version: x.target.value })}>{e.versions.map((v: Obj) => <option key={v.version}>{v.version}</option>)}</select></Field>
        <Field label="Vùng">{regions.length ? <select value={region?.id} onChange={(x) => set({ region_id: x.target.value })}>{regions.map((r: Obj) => <option key={r.id} value={r.id}>{r.name} ({r.id})</option>)}</select> : <span className="warn">Chưa có vùng nào mở.</span>}</Field>
        {e.node_counts.length > 1 && <Field label="Số node" hint={n === 1 ? "Một node không có dự phòng khi máy chủ hỏng." : e.replication ? `Một node chính và ${n - 1} replica chỉ đọc, tự chuyển khi node chính hỏng.` : "Dữ liệu được nhân bản giữa các node."}>
          <select value={n} onChange={(x) => set({ node_count: +x.target.value })}>{e.node_counts.map((c: number) => <option key={c}>{c}</option>)}</select></Field>}
        <Field label="Nhãn" hint="Cách nhau bằng dấu phẩy, dùng để lọc và tách chi phí."><input value={f.tags ?? ""} onChange={(x) => set({ tags: x.target.value })} placeholder="env:prod, nhom:ban-hang" /></Field></div>
        {e.backups && <label className="check" style={{ marginTop: 12 }}><input type="checkbox" checked={f.backup_enabled} onChange={(x) => set({ backup_enabled: x.target.checked })} />Sao lưu tự động hằng ngày</label>}</Panel>
      <Panel title="Truy cập"><CidrInput value={f.cidrs} onChange={(v) => set({ cidrs: v })} /></Panel>
      <Panel><details><summary>Tham số nâng cao</summary><div style={{ marginTop: 14 }}><ParamFields list={e.params} value={f.params} onChange={(v) => set({ params: v })} /></div></details></Panel>
    </div><section className="panel stack"><h2>Tóm tắt</h2>
      <dl><dt>Engine</dt><dd>{ENGINE[engine]} {version}</dd><dt>Gói</dt><dd>{plan?.name} × {n} node</dd><dt>Vùng</dt><dd>{region?.name ?? "–"}</dd></dl>
      <Field label="Chu kỳ thanh toán"><select value={f.cycle_months} onChange={(x) => set({ cycle_months: +x.target.value })}>{cat.data.cycles.map((c: number) => <option key={c} value={c}>{c} tháng</option>)}</select></Field>
      <div className="row" style={{ flexWrap: "nowrap", alignItems: "end" }}><Field label="Mã giảm giá"><input value={coupon} onChange={(x) => setCoupon(x.target.value)} onKeyDown={(x) => { if (x.key === "Enter") { x.preventDefault(); set({ coupon: coupon.trim() }); } }} autoComplete="off" /></Field><button type="button" onClick={() => set({ coupon: coupon.trim() })}>Áp dụng</button></div>
      <Err e={quote.error} />{t && !quote.error && <><dl><dt>Tạm tính</dt><dd>{vnd(t.list_vnd)}</dd>{t.discount_vnd > 0 && <><dt>Giảm {t.discount_percent}%</dt><dd className="ok">−{vnd(t.discount_vnd)}</dd></>}<dt>VAT {cat.data.vat_percent}%</dt><dd>{vnd(t.vat_vnd)}</dd></dl><div><small>Tổng cho {f.cycle_months} tháng</small><div className="total">{vnd(t.total_vnd)}</div></div></>}
      <Err e={s.error} /><button className="primary" disabled={s.isPending || !region || !plan || waiting || !!quote.error}>{waiting ? "Đang sao lưu bản gốc…" : s.isPending ? "Đang tạo…" : "Tạo instance"}</button></section></form></>;
}

/** Ứng dụng không tải được file trực tiếp nên chỉ hiện trên web. */
const Csv = ({ href }: { href: string }) => isNative ? null : <a className="button" href={`/api/v1${href}`} download>Tải CSV</a>;

const Share = ({ rows }: { rows: [string, number][] }) => {
  const max = Math.max(1, ...rows.map((r) => r[1]));
  return <div className="stack">{rows.map(([k, v]) => <div key={k} className="share"><span>{k}</span><div className="bar"><i style={{ width: `${v / max * 100}%` }} /></div><span className="num">{vnd(v)}</span></div>)}</div>;
};
function Costs({ pid }: { pid: string }) {
  const q = useGet(`/projects/${pid}/costs`);
  const d = q.data;
  const pairs = (o: Obj) => (Object.entries(o) as [string, number][]).sort((a, b) => b[1] - a[1]);
  const paid: Obj[] = d?.paid_by_month ?? [], max = Math.max(1, ...paid.map((m) => m.total_vnd));
  const month = (m: string) => `${+m.slice(5)}/${m.slice(0, 4)}`;
  return <><Head title="Chi phí" /><Load q={q}>{d && <>
    <div className="stats"><div><b>{vnd(d.monthly_vnd)}</b><span>mỗi tháng, chưa VAT {d.vat_percent}%</span></div><div><b>{vnd(d.unpaid_vnd)}</b><span>chưa thanh toán, gồm VAT</span></div><div><b>{vnd(paid.at(-1)?.total_vnd ?? 0)}</b><span>đã trả tháng này, gồm VAT</span></div></div>
    {d.by_instance.length > 0 && <div className="grid2"><Panel title="Theo engine"><Share rows={pairs(d.by_engine).map(([k, v]) => [ENGINE[k], v])} /></Panel>
      <Panel title="Theo nhãn">{pairs(d.by_tag).length ? <><Share rows={pairs(d.by_tag)} /><p style={{ marginTop: 12 }}><small>Instance có nhiều nhãn được tính ở từng nhãn.</small></p></> : <p className="muted">Gắn nhãn cho instance ở phần Cài đặt để tách chi phí theo nhóm hoặc môi trường.</p>}</Panel></div>}
    <Panel title="Đã trả 12 tháng qua, triệu đồng">{paid.some((m) => m.total_vnd) ? <div className="months" role="img" aria-label={paid.map((m) => `${month(m.month)}: ${vnd(m.total_vnd)}`).join("; ")}>{paid.map((m) => <div key={m.month} title={`${month(m.month)}: ${vnd(m.total_vnd)}`}><span style={{ height: `${m.total_vnd / max * 100}%` }}>{m.total_vnd > 0 && <small>{(m.total_vnd / 1e6).toLocaleString("vi-VN", { maximumFractionDigits: 1 })}</small>}<i /></span><small>{+m.month.slice(5)}</small></div>)}</div> : <p className="muted">Chưa có hoá đơn nào được thanh toán.</p>}</Panel>
    <Panel title="Theo instance"><Table empty="Chưa có instance nào" cols={["Tên", "Gói", "Node", "Nhãn", "Mỗi tháng", "Kỳ tới"]} rows={d.by_instance.map((i: Obj) => [<Link className="who" to={`/i/${i.id}`}><EngineMark e={i.engine} /><b>{i.name}</b></Link>, i.plan_id, i.node_count, i.tags.length ? <Tags v={i.tags} /> : "–", vnd(i.price_vnd), day(i.period_end)])} /></Panel></>}</Load></>;
}

function Invoices({ pid }: { pid: string }) {
  const q = useGet<Obj[]>(`/projects/${pid}/invoices`);
  const due = (q.data ?? []).filter((v) => v.status === "unpaid").reduce((a, v) => a + v.total_vnd, 0);
  return <><Head title="Hoá đơn"><Csv href={`/projects/${pid}/invoices.csv`} /></Head>{due > 0 && <div className="note"><span>Còn <b>{vnd(due)}</b> chưa thanh toán. Khi chuyển khoản, ghi số hoá đơn trong nội dung.</span></div>}
    <Panel><Load q={q}><Table empty="Chưa có hoá đơn nào" cols={["Số", "Nội dung", "Kỳ", "Hạn trả", "Tổng gồm VAT", "Trạng thái"]} rows={(q.data ?? []).map((v) => [<b>VDB-{v.number}</b>, v.description, `${day(v.period_start)} – ${day(v.period_end)}`, day(v.due_at), vnd(v.total_vnd), <Badge s={v.status} />])} /></Load></Panel></>;
}

function Access({ p, me }: { p: Obj; me: Obj }) {
  const owner = p.role === "owner", op = p.role !== "viewer";
  const cat = useGet("/catalog");
  const members = useGet<Obj[]>(`/projects/${p.id}/members`);
  const tokens = useGet<Obj[]>(op ? `/projects/${p.id}/tokens` : null);
  const [dlg, setDlg] = useState<null | "invite" | "token" | "rename" | { path: string; title: string; text: string }>(null);
  const [made, setMade] = useState<string | null>(null);
  const s = useSend((r) => { setDlg(null); if (r?.token) setMade(r.token); });
  const roles = <Field label="Quyền"><select name="role" defaultValue="operator"><option value="viewer">Chỉ xem</option><option value="operator">Vận hành: tạo, sửa, xoá instance</option><option value="owner">Chủ sở hữu: thêm quản lý thành viên</option></select></Field>;
  return <><Head title={p.name}>{owner && <button onClick={() => setDlg("rename")}>Đổi tên project</button>}</Head>
    <Panel title="Thành viên" action={owner && <button onClick={() => setDlg("invite")}>Mời thành viên</button>}><Load q={members}><Table cols={["Email", "Quyền", "Trạng thái", ""]} rows={(members.data ?? []).map((m) => [<b>{m.email}</b>, ROLE[m.role], m.pending ? "Chờ đăng nhập lần đầu" : "Đang tham gia",
      owner && m.email !== me.user.email && <button className="link del" onClick={() => setDlg({ path: `/projects/${p.id}/members/${encodeURIComponent(m.email)}`, title: `Gỡ ${m.email}?`, text: "Người này mất quyền vào project và các API token của họ bị thu hồi." })}>Gỡ</button>])} /></Load></Panel>
    {op && <Panel title="API token" action={<button onClick={() => setDlg("token")}>Tạo token</button>}><p className="muted" style={{ marginBottom: 8 }}>Dùng cho công cụ dòng lệnh <code>vdb</code> và tự động hoá.</p><Load q={tokens}><Table empty="Chưa có token nào" cols={["Tên", "Quyền", "Tiền tố", "Người tạo", "Hết hạn", "Dùng gần nhất", ""]} rows={(tokens.data ?? []).map((t) => [<b>{t.name}</b>, ROLE[t.role], <code>{t.prefix}…</code>, t.owner, t.expires_at ? day(t.expires_at) : "Không", when(t.last_used_at),
      <button className="link del" onClick={() => setDlg({ path: `/projects/${p.id}/tokens/${t.id}`, title: `Thu hồi token ${t.name}?`, text: "Mọi công cụ dùng token này ngừng hoạt động ngay." })}>Thu hồi</button>])} /></Load></Panel>}
    {dlg === "rename" && <Dialog title="Đổi tên project" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={(f) => s.mutate(["PUT", `/projects/${p.id}`, { name: f.get("name") }])}><Field label="Tên"><input name="name" required maxLength={64} defaultValue={p.name} /></Field></Dialog>}
    {dlg === "invite" && <Dialog title="Mời thành viên" submit="Mời" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={(f) => s.mutate(["POST", `/projects/${p.id}/members`, { email: f.get("email"), role: f.get("role") }])}><Field label="Email" hint={cat.data?.email ? "Thư mời được gửi tới địa chỉ này. Người nhận đăng nhập bằng đúng email để vào project." : "Hệ thống chưa gửi email mời. Hãy báo người này đăng nhập bằng đúng email để vào project."}><input name="email" type="email" required /></Field>{roles}</Dialog>}
    {dlg === "token" && <Dialog title="Tạo API token" submit="Tạo token" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={(f) => s.mutate(["POST", `/projects/${p.id}/tokens`, { name: f.get("name"), role: f.get("role"), days: f.get("days") ? Number(f.get("days")) : null }])}><Field label="Tên"><input name="name" required maxLength={64} placeholder="ci-deploy" /></Field>{roles}<Field label="Thời hạn"><select name="days" defaultValue="90"><option value="30">30 ngày</option><option value="90">90 ngày</option><option value="365">1 năm</option><option value="">Không hết hạn</option></select></Field></Dialog>}
    {dlg && typeof dlg === "object" && <Dialog danger title={dlg.title} submit="Xác nhận" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={() => s.mutate(["DELETE", dlg.path])}><p>{dlg.text}</p></Dialog>}
    {made && <Dialog title="Chép token ngay" onClose={() => setMade(null)}><p>Token chỉ hiện một lần này.</p><div className="code"><pre style={{ whiteSpace: "pre-wrap", wordBreak: "break-all" }}>{made}</pre></div><button type="button" onClick={() => navigator.clipboard.writeText(made)}>Chép token</button></Dialog>}</>;
}

export const ACTION: Record<string, string> = {
  "instance.create": "Tạo instance", "instance.update": "Sửa cài đặt", "instance.delete": "Xoá instance", "instance.restart": "Khởi động lại", "instance.stop": "Dừng", "instance.start": "Khởi động", "instance.apply": "Đổi tham số", "instance.plan": "Đổi gói", "instance.scale": "Đổi số node", "instance.failover": "Chuyển node chính", "instance.provision": "Thử lại khởi tạo", "instance.suspend": "Tạm ngưng", "instance.resume": "Mở lại",
  "database.create": "Tạo database", "database.drop": "Xoá database", "user.create": "Tạo user", "user.drop": "Xoá user", "user.reveal": "Xem mật khẩu", "user.reset_password": "Đổi mật khẩu", "topic.create": "Tạo topic", "topic.delete": "Xoá topic", "backup.create": "Sao lưu", "backup.delete": "Xoá bản sao lưu",
  "project.create": "Tạo project", "project.rename": "Đổi tên project", "project.update": "Sửa hạn mức", "member.invite": "Mời thành viên", "member.remove": "Gỡ thành viên", "token.create": "Tạo token", "token.delete": "Thu hồi token", "invoice.pay": "Ghi nhận thanh toán",
  "alert_channel.create": "Thêm kênh cảnh báo", "alert_channel.delete": "Xoá kênh cảnh báo", "alert_rule.create": "Thêm quy tắc cảnh báo", "alert_rule.delete": "Xoá quy tắc cảnh báo", "instance.import": "Chuyển dữ liệu", "session.kill": "Ngắt phiên", "console.query": "Chạy lệnh trên web", "backup.download": "Tải bản sao lưu", "coupon.save": "Lưu mã giảm giá", "announcement.create": "Đăng thông báo", "announcement.delete": "Gỡ thông báo",
  "node.create": "Thêm máy chủ", "node.update": "Sửa máy chủ", "node.delete": "Gỡ máy chủ", "region.update": "Sửa vùng", "plan.save": "Lưu gói", "version.save": "Lưu phiên bản", "account.disable": "Khoá tài khoản", "account.enable": "Mở khoá tài khoản",
};
export const detail = (d: Obj) => Object.entries(d).filter(([, v]) => v !== null && v !== "" && typeof v !== "object").map(([k, v]) => `${k}: ${v}`).join(", ");
function Audit({ pid }: { pid: string }) {
  const q = useGet<Obj[]>(`/projects/${pid}/audit`);
  return <><Head title="Nhật ký"><Csv href={`/projects/${pid}/audit.csv`} /></Head><Panel><Load q={q}><Table cols={["Thời điểm", "Thao tác", "Người thực hiện", "Chi tiết"]} rows={(q.data ?? []).map((l) => [when(l.at), <b>{ACTION[l.action] ?? l.action}</b>, l.actor === "system" ? "Hệ thống" : l.actor, <small>{detail(l.detail)}</small>])} /></Load></Panel></>;
}
