import { type ReactNode, useState } from "react";
import { Link, Navigate, Route, Routes } from "react-router-dom";
import { type Obj, useGet, useSend } from "./api";
import { InstancePage } from "./instance";
import { logout } from "./login";
import { ACTION, detail } from "./portal";
import { Badge, day, Dialog, ENGINE, EngineMark, Field, Head, Health, Load, OPS, Panel, ram, Shell, Table, vnd, when } from "./ui";

export default function Admin({ me }: { me: Obj }) {
  const can = me.user.staff_role === "admin";
  return <Shell nav={[["/", "Tổng quan"], ["/instance", "Instance"], ["/thao-tac", "Thao tác"], ["/may-chu", "Máy chủ"], ["/vung", "Vùng"], ["/goi", "Gói và giá"], ["/phien-ban", "Phiên bản"], ["/project", "Project"], ["/tai-khoan", "Tài khoản"], ["/hoa-don", "Hoá đơn"], ["/giam-gia", "Mã giảm giá"], ["/thong-bao", "Thông báo"], ["/nhat-ky", "Nhật ký"]]}
    side={<><span>{me.user.email}</span><button className="link" onClick={logout}>Đăng xuất</button></>}><Routes>
    <Route path="/" element={<Overview />} /><Route path="/instance" element={<Instances />} /><Route path="/i/:id" element={<InstancePage />} /><Route path="/thao-tac" element={<Ops />} />
    <Route path="/may-chu" element={<Nodes can={can} />} /><Route path="/vung" element={<Regions can={can} />} /><Route path="/goi" element={<Plans can={can} />} /><Route path="/phien-ban" element={<Versions can={can} />} />
    <Route path="/project" element={<Projects can={can} />} /><Route path="/tai-khoan" element={<Users can={can} />} /><Route path="/hoa-don" element={<Invoices can={can} />} /><Route path="/giam-gia" element={<Coupons can={can} />} /><Route path="/thong-bao" element={<News can={can} />} /><Route path="/nhat-ky" element={<Audit />} />
    <Route path="*" element={<Navigate to="/" replace />} /></Routes></Shell>;
}

/** Danh sách có ô tìm: lọc trên mọi trường của bản ghi. */
function Page({ title, path, cols, row, action, refresh, search, note }: { title: string; path: string; cols: string[]; row: (r: Obj) => ReactNode[]; action?: ReactNode; refresh?: number; search?: boolean; note?: string }) {
  const q = useGet<Obj[]>(path, refresh);
  const [t, setT] = useState("");
  const rows = (q.data ?? []).filter((r) => !t || JSON.stringify(r).toLowerCase().includes(t.toLowerCase()));
  return <><Head title={title}>{search && <input type="search" aria-label="Tìm" placeholder="Tìm" value={t} onChange={(e) => setT(e.target.value)} style={{ width: 220 }} />}{action}</Head>
    {note && <p className="note">{note}</p>}<Panel><Load q={q}><Table cols={cols} rows={rows.map(row)} empty={t ? "Không có kết quả" : undefined} /></Load></Panel></>;
}
const num = (f: FormData, k: string) => Number(f.get(k));
const N = ({ name, label, v, min = 0 }: { name: string; label: string; v?: number; min?: number }) => <Field label={label}><input name={name} type="number" min={min} defaultValue={v} required /></Field>;
const T = ({ name, label, v, hint, req = true, ro }: { name: string; label: string; v?: string; hint?: string; req?: boolean; ro?: boolean }) => <Field label={label} hint={hint}><input name={name} defaultValue={v ?? ""} required={req} readOnly={ro} autoComplete="off" /></Field>;
const C = ({ name, label, v }: { name: string; label: string; v?: boolean }) => <label className="check"><input type="checkbox" name={name} defaultChecked={v} />{label}</label>;
const Name = ({ i }: { i: Obj }) => <Link className="who" to={`/i/${i.instance_id ?? i.id}`}><EngineMark e={i.engine} /><b>{i.instance_name ?? i.name}</b></Link>;

function Overview() {
  const q = useGet("/admin/overview", 10000);
  const d = q.data;
  const max = Math.max(1, ...Object.values<number>(d?.by_engine ?? {}));
  return <><Head title="Tổng quan" /><Load q={q}>{d && <>
    <div className="stats">
      <div><b>{d.by_state.running ?? 0}</b><span>instance đang chạy</span></div><div><b>{vnd(d.mrr_vnd)}</b><span>doanh thu mỗi tháng, chưa VAT</span></div><div><b>{vnd(d.unpaid_vnd)}</b><span>hoá đơn chưa thu</span></div><div><b>{d.projects}</b><span>project</span></div></div>
    <div className="grid2"><Panel title="Cần xử lý"><dl>
      <dt>Instance suy giảm</dt><dd className={d.unhealthy ? "warn" : ""}><Link to="/instance">{d.unhealthy}</Link></dd><dt>Instance lỗi</dt><dd className={d.by_state.error ? "bad" : ""}><Link to="/instance">{d.by_state.error ?? 0}</Link></dd>
      <dt>Thao tác hỏng 24 giờ</dt><dd><Link to="/thao-tac">{d.failed_operations}</Link></dd><dt>Chờ thanh toán</dt><dd><Link to="/hoa-don">{d.by_state.awaiting_payment ?? 0}</Link></dd><dt>Tạm ngưng</dt><dd>{d.by_state.suspended ?? 0}</dd></dl></Panel>
      <Panel title="Instance theo engine"><div className="stack">{Object.entries(ENGINE).map(([k, n]) => <div key={k} style={{ display: "grid", gridTemplateColumns: "95px 1fr 32px", gap: 12, alignItems: "center" }}><span>{n}</span><div className="bar"><i style={{ width: `${(d.by_engine[k] ?? 0) / max * 100}%` }} /></div><span className="num">{d.by_engine[k] ?? 0}</span></div>)}</div></Panel></div></>}</Load></>;
}
const Instances = () => <Page title="Instance" path="/admin/instances" refresh={10000} search cols={["Tên", "Project", "Trạng thái", "Node", "Gói", "Vùng", "Kết nối", "Giá tháng", "Kỳ tới"]}
  row={(i) => [<Name i={i} />, i.project_name, <Health i={i} />, `${i.healthy_members}/${i.node_count}`, i.plan_id, i.region_id, i.connections, vnd(i.price_vnd), day(i.period_end)]} />;
const Ops = () => <Page title="Thao tác" path="/admin/operations" refresh={5000} search cols={["Instance", "Thao tác", "Bước", "Lần thử", "Bắt đầu", "Người thực hiện", "Trạng thái"]}
  row={(o) => [<Name i={o} />, OPS[o.kind] ?? o.kind, <span>{o.step}{o.error && <small className="bad" style={{ display: "block", overflowWrap: "anywhere" }}>{o.error.slice(0, 400)}</small>}</span>, o.attempts, when(o.created_at), o.actor === "system" ? "Hệ thống" : o.actor, <Badge s={o.status === "running" ? "updating" : o.status} />]} />;

function Use({ used, total, f = String }: { used: number; total: number; f?: (n: number) => string }) {
  return <span style={{ display: "grid", gap: 4 }}><span>{f(used)} / {f(total)}</span><span className="bar"><i style={{ width: `${Math.min(100, used / total * 100)}%` }} /></span></span>;
}
function Nodes({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null), [drop, setDrop] = useState<Obj | null>(null);
  const regions = useGet<Obj[]>("/admin/regions");
  const s = useSend(() => { setE(null); setDrop(null); });
  return <><Page title="Máy chủ" path="/admin/nodes" refresh={10000} action={can && <button className="primary" onClick={() => setE({})}>Thêm máy chủ</button>} cols={["Tên", "Vùng", "Địa chỉ", "vCPU đã cấp", "RAM đã cấp", "Đĩa đã cấp", "Container", "Trạng thái", ""]}
    row={(n) => [<b>{n.name}</b>, n.region_id, <code>{n.address}</code>, <Use used={n.used_vcpu} total={n.vcpu} />, <Use used={n.used_ram_mb} total={n.ram_mb} f={ram} />, <Use used={n.used_disk_gb} total={n.disk_gb} f={(x) => `${x} GB`} />, n.members,
      n.healthy ? <Badge s={n.state} /> : <span><span className="badge bad"><i aria-hidden />Mất kết nối</span><small style={{ display: "block" }}>{n.last_error}</small></span>,
      can && <span className="row"><button className="link" onClick={() => setE(n)}>Sửa</button>{n.members === 0 && <button className="link del" onClick={() => setDrop(n)}>Gỡ</button>}</span>]} />
    {e && <Dialog title={e.id ? `Sửa ${e.name}` : "Thêm máy chủ"} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate([e.id ? "PUT" : "POST", `/admin/nodes${e.id ? `/${e.id}` : ""}`,
      { name: f.get("name"), region_id: f.get("region"), endpoint: f.get("endpoint"), address: f.get("address"), vcpu: num(f, "vcpu"), ram_mb: num(f, "ram") * 1024, disk_gb: num(f, "disk"), volume_quota: f.has("quota"), state: f.has("drain") ? "draining" : "active" }])}>
      <T name="name" label="Tên" v={e.name} ro={!!e.id} hint="Trùng tên thư mục chứng thư trong VDB_NODE_CERTS_DIR." />
      {e.id ? <input type="hidden" name="region" value={e.region_id} /> : <Field label="Vùng"><select name="region">{regions.data?.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</select></Field>}
      <T name="endpoint" label="Docker API" v={e.endpoint ?? "tcp://10.0.0.11:2376"} ro={!!e.id} hint="tcp:// dùng TLS hai chiều." /><T name="address" label="IP nội bộ" v={e.address} ro={!!e.id} />
      <N name="vcpu" label="vCPU" v={e.vcpu} min={1} /><N name="ram" label="RAM cấp cho khách, GB" v={e.ram_mb && Math.floor(e.ram_mb / 1024)} min={1} /><N name="disk" label="Đĩa cấp cho khách, GB" v={e.disk_gb} min={1} />
      <C name="quota" label="Docker trên XFS có pquota, giới hạn dung lượng từng volume" v={e.volume_quota} />{e.id && <C name="drain" label="Ngừng nhận instance mới" v={e.state === "draining"} />}</Dialog>}
    {drop && <Dialog danger title={`Gỡ máy chủ ${drop.name}?`} submit="Gỡ" busy={s.isPending} error={s.error} onClose={() => setDrop(null)} onSubmit={() => s.mutate(["DELETE", `/admin/nodes/${drop.id}`])}><p>Máy chủ không còn container nào của khách.</p></Dialog>}</>;
}
function Regions({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Vùng" path="/admin/regions" note="Địa chỉ công khai là tên miền trỏ về gateway của vùng. Đổi địa chỉ sẽ làm chứng thư của instance đang chạy không khớp cho tới lần khởi động lại." cols={["Mã", "Tên", "Địa chỉ công khai", "Cổng", "Trạng thái", ""]}
    row={(r) => [<b>{r.id}</b>, r.name, <code>{r.public_host}</code>, `${r.port_min}–${r.port_max}`, r.enabled ? <Badge s="active" /> : <span className="badge idle"><i aria-hidden />Chưa mở</span>, can && <button className="link" onClick={() => setE(r)}>Sửa</button>]} />
    {e && <Dialog title={`Vùng ${e.name}`} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate(["PUT", `/admin/regions/${e.id}`, { public_host: f.get("host"), enabled: f.has("on") }])}><T name="host" label="Địa chỉ công khai" v={e.public_host} /><C name="on" label="Mở bán ở vùng này" v={e.enabled} /></Dialog>}</>;
}
const Engines = ({ v }: { v?: string }) => <Field label="Engine"><select name="engine" defaultValue={v}>{Object.entries(ENGINE).map(([k, n]) => <option key={k} value={k}>{n}</option>)}</select></Field>;
const On = ({ v }: { v: boolean }) => v ? <Badge s="active" /> : <span className="badge idle"><i aria-hidden />Tắt</span>;
function Plans({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Gói và giá" path="/admin/plans" search note="Giá mới áp dụng cho instance tạo hoặc đổi gói sau này. Instance đang chạy giữ giá đã chốt." action={can && <button className="primary" onClick={() => setE({ enabled: true })}>Thêm gói</button>} cols={["Mã", "Engine", "Tên", "Cấu hình", "Đĩa", "Giá mỗi node, tháng", "Trạng thái", ""]}
    row={(p) => [<b>{p.id}</b>, ENGINE[p.engine], p.name, `${p.vcpu} vCPU, ${ram(p.ram_mb)}`, `${p.storage_gb} GB`, vnd(p.price_vnd), <On v={p.enabled} />, can && <button className="link" onClick={() => setE(p)}>Sửa</button>]} />
    {e && <Dialog title={e.id ? `Gói ${e.id}` : "Thêm gói"} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate(["PUT", `/admin/plans/${f.get("id")}`, { engine: f.get("engine"), name: f.get("name"), flavor: e.flavor ?? "", description: f.get("desc"), vcpu: num(f, "vcpu"), ram_mb: num(f, "ram"), storage_gb: num(f, "disk"), backup_gb: num(f, "backup"), price_vnd: num(f, "price"), recommended: f.has("rec"), enabled: f.has("on") }])}>
      <T name="id" label="Mã" v={e.id} ro={!!e.id} hint="a-z, 0-9 và dấu -, bắt đầu bằng tên engine." />{e.id ? <input type="hidden" name="engine" value={e.engine} /> : <Engines />}<T name="name" label="Tên" v={e.name} /><T name="desc" label="Mô tả" v={e.description} req={false} />
      <N name="vcpu" label="vCPU" v={e.vcpu} min={1} /><N name="ram" label="RAM, MB" v={e.ram_mb} min={256} /><N name="disk" label="Đĩa, GB" v={e.storage_gb} /><N name="backup" label="Dung lượng sao lưu, GB" v={e.backup_gb} /><N name="price" label="Giá mỗi node một tháng, đồng, chưa VAT" v={e.price_vnd} />
      <C name="rec" label="Gói chọn sẵn" v={e.recommended} /><C name="on" label="Đang bán" v={e.enabled} /></Dialog>}</>;
}
function Versions({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Phiên bản" path="/admin/versions" note="Đổi image của một phiên bản có hiệu lực khi instance được áp dụng cấu hình hoặc dựng lại." action={can && <button className="primary" onClick={() => setE({ enabled: true })}>Thêm phiên bản</button>} cols={["Engine", "Phiên bản", "Image", "Ghi chú", "Trạng thái", ""]}
    row={(v) => [<span className="who"><EngineMark e={v.engine} />{ENGINE[v.engine]}</span>, <b>{v.version}{v.is_default && <small> mặc định</small>}</b>, <code>{v.image}</code>, v.note, <On v={v.enabled} />, can && <button className="link" onClick={() => setE(v)}>Sửa</button>]} />
    {e && <Dialog title={e.version ? `${ENGINE[e.engine]} ${e.version}` : "Thêm phiên bản"} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate(["PUT", `/admin/versions/${f.get("engine")}/${f.get("version")}`, { image: f.get("image"), note: f.get("note"), enabled: f.has("on"), is_default: f.has("def") }])}>
      {e.version ? <input type="hidden" name="engine" value={e.engine} /> : <Engines />}<T name="version" label="Phiên bản" v={e.version} ro={!!e.version} /><T name="image" label="Docker image" v={e.image} /><T name="note" label="Ghi chú cho khách" v={e.note} req={false} /><C name="on" label="Cho phép tạo mới" v={e.enabled} /><C name="def" label="Mặc định" v={e.is_default} /></Dialog>}</>;
}
function Projects({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Project" path="/admin/projects" search cols={["Tên", "Chủ sở hữu", "Instance", "Doanh thu tháng", "Mã khách hàng", "Tạo ngày", ""]}
    row={(p) => [<b>{p.name}</b>, p.owners.join(", "), `${p.instances}/${p.quota_instances}`, vnd(p.mrr_vnd), p.billing_ref ?? "–", day(p.created_at), can && <button className="link" onClick={() => setE(p)}>Sửa</button>]} />
    {e && <Dialog title={e.name} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate(["PUT", `/admin/projects/${e.id}`, { quota_instances: num(f, "q"), billing_ref: f.get("ref") || null }])}><N name="q" label="Hạn mức instance" v={e.quota_instances} /><T name="ref" label="Mã khách hàng ở hệ thống thu tiền" v={e.billing_ref} req={false} /></Dialog>}</>;
}
function Users({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Tài khoản" path="/admin/users" search cols={["Email", "Tên", "Loại", "Đăng nhập gần nhất", "Trạng thái", ""]}
    row={(u) => [<b>{u.email}</b>, u.name, u.realm === "staff" ? `Nhân viên (${u.staff_role === "admin" ? "quản trị" : "chỉ xem"})` : "Khách", when(u.last_login_at), u.disabled ? <span className="badge bad"><i aria-hidden />Đã khoá</span> : <Badge s="active" />, can && <button className={`link ${u.disabled ? "" : "del"}`} onClick={() => setE(u)}>{u.disabled ? "Mở khoá" : "Khoá"}</button>]} />
    {e && <Dialog danger={!e.disabled} title={`${e.disabled ? "Mở khoá" : "Khoá"} ${e.email}?`} submit={e.disabled ? "Mở khoá" : "Khoá"} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={() => s.mutate(["PUT", `/admin/users/${e.id}`, { disabled: !e.disabled }])}><p>{e.disabled ? "Người này đăng nhập lại được." : "Người này bị chặn khỏi trang quản lý và API. Cơ sở dữ liệu của họ vẫn chạy."}</p></Dialog>}</>;
}
function Invoices({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Hoá đơn" path="/admin/invoices" search cols={["Số", "Project", "Nội dung", "Hạn trả", "Tổng gồm VAT", "Trạng thái", ""]}
    row={(v) => [<b>VDB-{v.number}</b>, v.project_name, v.description, day(v.due_at), vnd(v.total_vnd), <span><Badge s={v.status} />{v.payment_ref && <small style={{ display: "block" }}>{v.payment_ref}</small>}</span>, can && v.status === "unpaid" && <button className="link" onClick={() => setE(v)}>Ghi nhận thanh toán</button>]} />
    {e && <Dialog title={`Thanh toán VDB-${e.number}`} submit="Ghi nhận đã thu" busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate(["POST", `/admin/invoices/${e.id}/pay`, { reference: f.get("ref") }])}><p>Đã thu đủ <b>{vnd(e.total_vnd)}</b> của {e.project_name}. Không hoàn tác được.</p><T name="ref" label="Mã giao dịch" /></Dialog>}</>;
}
function Coupons({ can }: { can: boolean }) {
  const [e, setE] = useState<Obj | null>(null);
  const s = useSend(() => setE(null));
  return <><Page title="Mã giảm giá" path="/admin/coupons" note="Mã áp dụng cho hoá đơn đầu tiên của instance, mỗi project dùng một mã một lần." action={can && <button className="primary" onClick={() => setE({ enabled: true, percent: 10 })}>Thêm mã</button>} cols={["Mã", "Giảm", "Engine", "Đã dùng", "Hết hạn", "Trạng thái", ""]}
    row={(c) => [<b>{c.code}</b>, `${c.percent}%`, c.engine ? ENGINE[c.engine] : "Tất cả", c.max_uses ? `${c.used}/${c.max_uses}` : c.used, c.expires_at ? day(c.expires_at) : "Không", <On v={c.enabled} />, can && <button className="link" onClick={() => setE(c)}>Sửa</button>]} />
    {e && <Dialog title={e.code ?? "Thêm mã"} busy={s.isPending} error={s.error} onClose={() => setE(null)} onSubmit={(f) => s.mutate(["PUT", `/admin/coupons/${encodeURIComponent(String(f.get("code")))}`, { percent: num(f, "p"), max_uses: f.get("m") ? num(f, "m") : null, engine: f.get("engine") || null, expires_at: f.get("x") ? new Date(`${f.get("x")}T23:59:59`).toISOString() : null, enabled: f.has("on") }])}>
      <T name="code" label="Mã" v={e.code} ro={!!e.code} hint="Chữ, số và dấu -, từ 3 đến 32 ký tự." /><N name="p" label="Phần trăm giảm" v={e.percent} min={1} /><Field label="Số lần dùng tối đa" hint="Để trống là không giới hạn."><input name="m" type="number" min={1} defaultValue={e.max_uses ?? ""} /></Field>
      <Field label="Engine"><select name="engine" defaultValue={e.engine ?? ""}><option value="">Tất cả</option>{Object.entries(ENGINE).map(([k, n]) => <option key={k} value={k}>{n}</option>)}</select></Field>
      <Field label="Ngày hết hạn"><input name="x" type="date" defaultValue={e.expires_at?.slice(0, 10) ?? ""} /></Field><C name="on" label="Đang dùng được" v={e.enabled} /></Dialog>}</>;
}
function News({ can }: { can: boolean }) {
  const [add, setAdd] = useState(false), [drop, setDrop] = useState<Obj | null>(null);
  const s = useSend(() => { setAdd(false); setDrop(null); });
  const live = (n: Obj) => Date.now() > Date.parse(n.ends_at) ? <span className="badge idle"><i aria-hidden />Đã hết hạn</span> : Date.now() < Date.parse(n.starts_at) ? <Badge s="queued" /> : <span className="badge ok"><i aria-hidden />Đang hiện</span>;
  return <><Page title="Thông báo" path="/admin/announcements" note="Thông báo hiện ở đầu trang của mọi khách hàng trong khoảng thời gian đã đặt." action={can && <button className="primary" onClick={() => setAdd(true)}>Thêm thông báo</button>} cols={["Tiêu đề", "Mức", "Từ", "Đến", "Trạng thái", ""]}
    row={(n) => [<span><b>{n.title}</b><small style={{ display: "block" }}>{n.body}</small></span>, n.level === "warning" ? "Cảnh báo" : "Thông tin", when(n.starts_at), when(n.ends_at), live(n), can && <button className="link del" onClick={() => setDrop(n)}>Gỡ</button>]} />
    {add && <Dialog title="Thêm thông báo" submit="Đăng" busy={s.isPending} error={s.error} onClose={() => setAdd(false)} onSubmit={(f) => s.mutate(["POST", "/admin/announcements", { level: f.get("level"), title: f.get("title"), body: f.get("body"), starts_at: f.get("from") ? new Date(String(f.get("from"))).toISOString() : null, ends_at: new Date(String(f.get("to"))).toISOString() }])}>
      <T name="title" label="Tiêu đề" hint="Tối đa 120 ký tự." /><Field label="Nội dung"><textarea name="body" rows={3} maxLength={1000} /></Field><Field label="Mức"><select name="level"><option value="info">Thông tin</option><option value="warning">Cảnh báo</option></select></Field>
      <Field label="Bắt đầu" hint="Để trống là hiện ngay."><input name="from" type="datetime-local" /></Field><Field label="Kết thúc"><input name="to" type="datetime-local" required /></Field></Dialog>}
    {drop && <Dialog danger title="Gỡ thông báo?" submit="Gỡ" busy={s.isPending} error={s.error} onClose={() => setDrop(null)} onSubmit={() => s.mutate(["DELETE", `/admin/announcements/${drop.id}`])}><p>"{drop.title}" không còn hiện với khách hàng.</p></Dialog>}</>;
}
const Audit = () => <Page title="Nhật ký" path="/admin/audit" search cols={["Thời điểm", "Thao tác", "Người thực hiện", "Project", "Chi tiết"]} row={(l) => [when(l.at), <b>{ACTION[l.action] ?? l.action}</b>, l.actor === "system" ? "Hệ thống" : l.actor, l.project_name ?? "–", <small>{detail(l.detail)}</small>]} />;
