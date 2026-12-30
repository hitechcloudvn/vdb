import { type ReactNode, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { isAdmin, isNative, type Obj, session, useGet, useSend } from "./api";
import { Advice, Console, Import, Insights } from "./features";
import { openExternal } from "./native";
import { LineChart } from "./chart";
import { ACCESS, Badge, bytes, Code, Copy, day, Dialog, ENGINE, EngineMark, Err, Field, Head, Health, Load, OPS, Panel, ram, second, Table, Tags, vnd, when } from "./ui";

const KIND: Record<string, string> = { rw: "Đọc và ghi", ro: "Chỉ đọc", any: "Mọi node", node: "Broker" };
type P = { d: Obj; id: string };

export function InstancePage() {
  const { id = "" } = useParams();
  const [sp, setSp] = useSearchParams();
  const q = useGet(`/instances/${id}`, (d) => ["provisioning", "updating", "deleting"].includes(d?.instance.state) || ["queued", "running"].includes(d?.operation?.status) ? 2000 : 10000);
  if (q.error?.status === 404) return <><Head title="Instance không còn tồn tại" /><Link to="/">Về danh sách</Link></>;
  const d = q.data;
  if (!d) return <Load q={q}>{null}</Load>;
  const { instance: i, engine: e, operation: op } = d;
  const running = i.state === "running";
  const tabs: [string, string, ReactNode][] = [
    ["", "Kết nối", <Connect d={d} id={id} />],
    ["so-lieu", "Số liệu", <Metrics id={id} />],
    ["goi-y", "Gợi ý", <Advice id={id} />],
    ...(e.users ? [["user", e.databases ? "User và database" : "User", <Users d={d} id={id} />] as [string, string, ReactNode]] : []),
    ...(e.topics ? [["topic", "Topic", <Topics d={d} id={id} />] as [string, string, ReactNode]] : []),
    ...(["postgres", "mysql", "keyvalue"].includes(e.family) && d.can_write && !isAdmin ? [["bang-lenh", "Bảng lệnh", <Console d={d} id={id} />] as [string, string, ReactNode]] : []),
    ...(e.family !== "memcached" && d.can_write && !isAdmin ? [["theo-doi", e.topics ? "Consumer" : e.family === "search" ? "Index" : "Phiên và truy vấn", <Insights d={d} id={id} />] as [string, string, ReactNode]] : []),
    ...(e.databases && d.can_write && !isAdmin ? [["chuyen-du-lieu", "Chuyển dữ liệu", <Import d={d} id={id} />] as [string, string, ReactNode]] : []),
    ...(e.backups ? [["sao-luu", "Sao lưu", <Backups d={d} id={id} />] as [string, string, ReactNode]] : []),
    ["cau-hinh", "Cấu hình", <Params key={JSON.stringify(i.params)} d={d} id={id} />],
    ["node", "Node và gói", <Nodes d={d} id={id} />],
    ["nhat-ky", "Hoạt động", <Activity d={d} id={id} />],
    ["cai-dat", "Cài đặt", <Settings d={d} id={id} />],
  ];
  const tab = tabs.find((t) => t[0] === (sp.get("tab") ?? "")) ?? tabs[0];
  const healthy = d.members.filter((m: Obj) => m.healthy).length;
  return <>
    <Head title={<span className="who"><EngineMark e={i.engine} />{i.name}</span>}>
      <Health i={{ ...i, healthy_members: healthy }} />{d.can_write && <Power i={i} id={id} />}</Head>
    {["queued", "running"].includes(op?.status) && <div className="note" role="status"><span><b>{OPS[op.kind] ?? op.kind}</b>: {op.step || "đang chờ tới lượt"}</span><Badge s={op.status === "queued" ? "queued" : "updating"} /></div>}
    {i.state === "awaiting_payment" && <div className="note"><span>Instance được tạo ngay khi hoá đơn đầu tiên được thanh toán.</span>{!isAdmin && <Link className="button" to="/hoa-don">Xem hoá đơn</Link>}</div>}
    {i.state === "suspended" && <div className="note"><span>{i.state_reason || "Tạm ngưng do quá hạn thanh toán"}. Dữ liệu vẫn được giữ.</span>{!isAdmin && <Link className="button" to="/hoa-don">Xem hoá đơn</Link>}</div>}
    {i.state === "error" && <div className="note"><span className="bad">{i.state_reason || op?.error || "Thao tác gặp lỗi"}</span>{d.can_write && <Act id={id} action="retry" label="Thử lại" />}</div>}
    {i.tags.length > 0 && <div style={{ marginBottom: 14 }}><Tags v={i.tags} /></div>}
    <div className="tabs" role="tablist">{tabs.map(([k, l]) => <button key={k} role="tab" aria-selected={k === tab[0]} onClick={() => setSp(k ? { tab: k } : {}, { replace: true })}>{l}</button>)}</div>
    {!running && ["user", "topic", "sao-luu", "cau-hinh", "bang-lenh", "theo-doi", "chuyen-du-lieu"].includes(tab[0]) && <p className="note">Các thay đổi mở lại khi instance đang chạy.</p>}
    {tab[2]}
  </>;
}

function Act({ id, action, label, body }: { id: string; action: string; label: string; body?: Obj }) {
  const s = useSend();
  return <><button disabled={s.isPending} onClick={() => s.mutate(["POST", `/instances/${id}/actions/${action}`, body ?? {}])}>{label}</button><Err e={s.error} /></>;
}
function Power({ i, id }: { i: Obj; id: string }) {
  const [ask, setAsk] = useState<null | "restart" | "stop">(null);
  const s = useSend(() => setAsk(null));
  if (i.state === "stopped") return <Act id={id} action="start" label="Khởi động" />;
  if (i.state !== "running") return null;
  return <><button onClick={() => setAsk("restart")}>Khởi động lại</button><button onClick={() => setAsk("stop")}>Dừng</button>
    {ask && <Dialog title={ask === "stop" ? `Dừng ${i.name}?` : `Khởi động lại ${i.name}?`} submit={ask === "stop" ? "Dừng" : "Khởi động lại"} busy={s.isPending} error={s.error} onClose={() => setAsk(null)}
      onSubmit={() => s.mutate(["POST", `/instances/${id}/actions/${ask}`, {}])}>
      <p>{ask === "stop" ? "Mọi kết nối bị ngắt cho tới khi bạn khởi động lại. Dữ liệu trên ổ đĩa được giữ và phí thuê vẫn tính." : i.node_count > 1 ? "Từng node khởi động lại lần lượt, kết nối bị ngắt ngắn khi tới node đang dùng." : "Kết nối bị ngắt trong lúc node khởi động lại."}{i.engine === "vcas" && " Dữ liệu trong cache sẽ mất."}</p></Dialog>}</>;
}

function samples(e: string, host: string, port: number, u: string, db: string): [string, string][] {
  const ca = "hitechcloud-vdb-ca.pem";
  if (e === "postgresql") return [["psql", `psql "host=${host} port=${port} user=${u} dbname=${db} sslmode=verify-full sslrootcert=${ca}"`], ["URI", `postgresql://${u}:MAT_KHAU@${host}:${port}/${db}?sslmode=verify-full&sslrootcert=${ca}`]];
  if (e === "mysql" || e === "mariadb") return [[e, e === "mysql" ? `mysql -h ${host} -P ${port} -u ${u} -p --ssl-mode=VERIFY_IDENTITY --ssl-ca=${ca} ${db}` : `mariadb -h ${host} -P ${port} -u ${u} -p --ssl-verify-server-cert --ssl-ca=${ca} ${db}`], ["URI", `mysql://${u}:MAT_KHAU@${host}:${port}/${db}`]];
  if (e === "redis" || e === "valkey") return [[`${e}-cli`, `${e}-cli -h ${host} -p ${port} --tls --cacert ${ca} --user ${u} --askpass`], ["URI", `rediss://${u}:MAT_KHAU@${host}:${port}/0`]];
  if (e === "opensearch") return [["curl", `curl --cacert ${ca} -u ${u} https://${host}:${port}/_cluster/health`]];
  if (e === "kafka") return [["client.properties", `security.protocol=SASL_SSL\nsasl.mechanism=SCRAM-SHA-512\nssl.truststore.type=PEM\nssl.truststore.location=${ca}\nsasl.jaas.config=org.apache.kafka.common.security.scram.ScramLoginModule required username="${u}" password="MAT_KHAU";`]];
  return [["Python (pymemcache)", `import ssl\nfrom pymemcache.client.base import Client\n\nctx = ssl.create_default_context(cafile="${ca}")\nc = Client(("${host}", ${port}), tls_context=ctx)\n# Đăng nhập bằng lệnh set với nội dung "user mật-khẩu"\nc.set("auth", "${u} MAT_KHAU", noreply=False)`]];
}

function Connect({ d, id }: P) {
  const { instance: i, endpoints: eps, host } = d;
  const u = d.users.find((x: Obj) => x.is_primary);
  const main = eps.find((x: Obj) => x.kind !== "ro");
  const [cidr, setCidr] = useState(false);
  return <><div className="grid2">
    <Panel title="Địa chỉ">{main ? <Table cols={["Loại", "Địa chỉ", "Kết nối", ""]} rows={eps.map((x: Obj) => [KIND[x.kind] + (x.kind === "node" ? ` ${x.ordinal}` : ""), <code>{host}:{x.public_port}</code>, x.active_connections, <Copy text={`${host}:${x.public_port}`} />])} />
      : <p className="muted">Địa chỉ xuất hiện khi khởi tạo xong.</p>}
      {i.engine === "kafka" && main && <p>Bootstrap servers <Copy text={eps.map((x: Obj) => `${host}:${x.public_port}`).join(",")} /></p>}</Panel>
    <Panel title="Đăng nhập"><dl><dt>User</dt><dd>{u?.name} {u && <Copy text={u.name} />}</dd><dt>Mật khẩu</dt><dd>{u && <Password id={id} name={u.name} can={d.can_write} />}</dd>
      {d.databases[0] && <><dt>Database</dt><dd>{d.databases.join(", ")}</dd></>}
      <dt>Mã hoá</dt><dd>Bắt buộc TLS. {isNative ? <button className="link" onClick={() => openExternal(`${session.server}/api/v1/ca.pem`)}>Tải chứng thư CA</button> : <a href="/api/v1/ca.pem" download>Tải chứng thư CA</a>}</dd></dl></Panel></div>
    <Panel title="IP được phép kết nối" action={d.can_write && <button onClick={() => setCidr(true)}>Sửa</button>}>
      {i.allowed_cidrs.length ? <p className="row">{i.allowed_cidrs.map((c: string) => <code key={c}>{c}</code>)}</p> : <p className="warn">Chưa cho phép IP nào nên mọi kết nối đều bị chặn.</p>}</Panel>
    {main && <Panel title="Lệnh kết nối"><div className="stack">{samples(i.engine, host, main.public_port, u?.name ?? "", d.databases[0] ?? "").map(([n, s]) => <div key={n} className="stack" style={{ gap: 5 }}><small>{n}</small><Code>{s}</Code></div>)}</div></Panel>}
    {cidr && <Allow i={i} id={id} onClose={() => setCidr(false)} />}</>;
}
function Password({ id, name, can }: { id: string; name: string; can: boolean }) {
  const [pw, setPw] = useState<string | null>(null);
  const s = useSend<{ password: string }>((r) => setPw(r.password));
  const [reset, setReset] = useState(false);
  if (!can || isAdmin) return <span className="muted">Chỉ người có quyền thao tác của khách xem được</span>;
  return <span className="row">{pw ? <><code>{pw}</code><Copy text={pw} /><button className="link" onClick={() => setPw(null)}>Ẩn</button></>
    : <button className="link" disabled={s.isPending} onClick={() => s.mutate(["GET", `/instances/${id}/users/${name}/password`])}>Hiện</button>}
    <button className="link" onClick={() => setReset(true)}>Đổi mật khẩu</button>{!reset && <Err e={s.error} />}
    {reset && <Dialog title={`Đổi mật khẩu của ${name}?`} submit="Đổi mật khẩu" busy={s.isPending} error={s.error} onClose={() => setReset(false)}
      onSubmit={() => s.mutate(["POST", `/instances/${id}/users/${name}/password`, {}], { onSuccess: () => setReset(false) })}><p>Hệ thống sinh mật khẩu mới. Ứng dụng dùng mật khẩu cũ sẽ không kết nối lại được. Với vCAS, node khởi động lại và cache bị xoá.</p></Dialog>}</span>;
}
export const labels = (s: string) => s.split(",").map((t) => t.trim()).filter(Boolean);
export function CidrInput({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const ip = useGet("/ip");
  return <Field label="IP được phép" hint="Mỗi dòng một IP hoặc dải CIDR. Để trống sẽ chặn mọi kết nối."><textarea rows={4} value={value} onChange={(e) => onChange(e.target.value)} placeholder="203.0.113.10" spellCheck={false} />
    {ip.data && !isAdmin && !value.includes(ip.data.ip) && <button type="button" className="link" style={{ justifySelf: "start" }} onClick={() => onChange([value.trim(), ip.data.ip].filter(Boolean).join("\n"))}>Thêm IP của tôi ({ip.data.ip})</button>}</Field>;
}
export const lines = (s: string) => s.split(/[\s,]+/).filter(Boolean);
function Allow({ i, id, onClose }: { i: Obj; id: string; onClose: () => void }) {
  const [v, setV] = useState(i.allowed_cidrs.join("\n"));
  const s = useSend(onClose);
  return <Dialog title="IP được phép kết nối" busy={s.isPending} error={s.error} onClose={onClose} onSubmit={() => s.mutate(["PATCH", `/instances/${id}`, { allowed_cidrs: lines(v) }])}>
    <CidrInput value={v} onChange={setV} />{lines(v).some((c) => c.endsWith("/0")) && <p className="warn">Dải /0 mở cổng cho toàn bộ Internet.</p>}</Dialog>;
}

function Metrics({ id }: { id: string }) {
  const [h, setH] = useState(1);
  const q = useGet<Obj[]>(`/instances/${id}/metrics?hours=${h}`, 30000);
  const series = (f: (p: Obj, m: Obj) => number | null) => (q.data ?? []).map((m) => ({ name: `Node ${m.ordinal}`, slot: m.ordinal % 6 + 1, points: m.points.map((p: Obj) => ({ at: Date.parse(p.at), v: f(p, m) })) }));
  return <><div className="row" style={{ marginBottom: 14 }}><label className="row">Khoảng thời gian <select style={{ width: "auto" }} value={h} onChange={(e) => setH(+e.target.value)}>
    {[[1, "1 giờ"], [6, "6 giờ"], [24, "24 giờ"], [168, "7 ngày"]].map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label></div>
    <Load q={q}><div className="grid2">
      <LineChart title="CPU" series={series((p) => p.cpu)} format={(n) => `${n.toLocaleString("vi-VN", { maximumFractionDigits: n < 10 ? 1 : 0 })}%`} floor={5} />
      <LineChart title="RAM đang dùng" series={series((p, m) => p.mem / 1048576 / m.ram_mb * 100)} format={(n) => `${n.toFixed(0)}%`} max={100} />
      <LineChart title="Dung lượng dữ liệu" series={series((p) => p.disk)} format={bytes} />
      <LineChart title="Mạng nhận vào" series={series((p) => p.rx)} format={(n) => `${bytes(n)}/s`} />
      <LineChart title="Mạng gửi ra" series={series((p) => p.tx)} format={(n) => `${bytes(n)}/s`} /></div></Load></>;
}

function Users({ d, id }: P) {
  const [open, setOpen] = useState<null | "user" | "db">(null);
  const [drop, setDrop] = useState<null | { path: string; name: string; what: string }>(null);
  const [made, setMade] = useState<Obj | null>(null);
  const s = useSend((r) => { setOpen(null); setDrop(null); if (r.password) setMade(r); });
  const can = d.can_write && d.instance.state === "running";
  const e = d.engine;
  return <>
    <Panel title="User" action={can && <button onClick={() => setOpen("user")}>Tạo user</button>}>
      <Table cols={["Tên", "Quyền", ...(e.databases ? ["Database"] : []), "Mật khẩu", ""]} rows={d.users.map((u: Obj) => [<b>{u.name}</b>, ACCESS[u.access], ...(e.databases ? [u.databases.join(", ")] : []),
        <Password id={id} name={u.name} can={can} />, can && !u.is_primary && <button className="link del" onClick={() => setDrop({ path: `users/${u.name}`, name: u.name, what: "user" })}>Xoá</button>])} /></Panel>
    {e.databases && <Panel title="Database" action={can && <button onClick={() => setOpen("db")}>Tạo database</button>}>
      <Table cols={["Tên", ""]} rows={d.databases.map((n: string) => [<b>{n}</b>, can && <button className="link del" onClick={() => setDrop({ path: `databases/${n}`, name: n, what: "database" })}>Xoá</button>])} /></Panel>}
    {open === "user" && <Dialog title="Tạo user" submit="Tạo user" busy={s.isPending} error={s.error} onClose={() => setOpen(null)}
      onSubmit={(f) => s.mutate(["POST", `/instances/${id}/users`, { name: f.get("name"), access: f.get("access"), databases: f.getAll("db") }])}>
      <Field label="Tên" hint="Chữ thường, số và dấu gạch dưới."><input name="name" required maxLength={32} autoComplete="off" /></Field>
      <Field label="Quyền"><select name="access">{e.access.map((a: string) => <option key={a} value={a}>{ACCESS[a]}</option>)}</select></Field>
      {e.databases && <div className="field"><span>Database</span>{d.databases.map((n: string) => <label key={n} className="check"><input type="checkbox" name="db" value={n} defaultChecked={d.databases.length === 1} />{n}</label>)}</div>}</Dialog>}
    {open === "db" && <Dialog title="Tạo database" submit="Tạo database" busy={s.isPending} error={s.error} onClose={() => setOpen(null)} onSubmit={(f) => s.mutate(["POST", `/instances/${id}/databases`, { name: f.get("name") }])}>
      <Field label="Tên" hint="Chữ thường, số và dấu gạch dưới."><input name="name" required maxLength={32} autoComplete="off" /></Field></Dialog>}
    {drop && <Dialog danger title={`Xoá ${drop.what} ${drop.name}?`} submit="Xoá" confirm={drop.what === "database" ? drop.name : undefined} busy={s.isPending} error={s.error} onClose={() => setDrop(null)} onSubmit={() => s.mutate(["DELETE", `/instances/${id}/${drop.path}`])}>
      <p>{drop.what === "database" ? "Toàn bộ dữ liệu trong database này bị xoá và không lấy lại được, trừ khi có bản sao lưu." : "Ứng dụng đang dùng user này sẽ mất quyền truy cập."}</p></Dialog>}
    {made && <Dialog title={`Đã tạo ${made.name}`} onClose={() => setMade(null)}><Field label="Mật khẩu"><Code>{made.password}</Code></Field></Dialog>}</>;
}

const retention = (c: string) => { const ms = /(?:^|,)retention\.ms=(\d+)/.exec(c)?.[1]; return ms ? `${(+ms / 3600000).toLocaleString("vi-VN")} giờ` : "Mặc định"; };
function Topics({ d, id }: P) {
  const can = d.can_write && d.instance.state === "running";
  const q = useGet<Obj[]>(d.instance.state === "running" ? `/instances/${id}/topics` : null);
  const [open, setOpen] = useState(false);
  const [drop, setDrop] = useState<string | null>(null);
  const s = useSend(() => { setOpen(false); setDrop(null); });
  return <Panel title="Topic" action={can && <button onClick={() => setOpen(true)}>Tạo topic</button>}>
    <Load q={q}><Table cols={["Tên", "Partition", "Bản sao", "Thời gian giữ", ""]} empty="Chưa có topic nào" rows={(q.data ?? []).map((t) => [<b>{t.name}</b>, t.partitions, t.replication, retention(t.configs), can && <button className="link del" onClick={() => setDrop(t.name)}>Xoá</button>])} /></Load>
    {open && <Dialog title="Tạo topic" submit="Tạo topic" busy={s.isPending} error={s.error} onClose={() => setOpen(false)} onSubmit={(f) => s.mutate(["POST", `/instances/${id}/topics`, { name: f.get("name"), partitions: Number(f.get("p")), retention_hours: Number(f.get("r")) }])}>
      <Field label="Tên"><input name="name" required maxLength={200} autoComplete="off" /></Field>
      <Field label="Số partition" hint="Từ 1 đến 2048. Số partition không giảm được về sau."><input name="p" type="number" min={1} max={2048} defaultValue={3} required /></Field>
      <Field label="Thời gian giữ, giờ" hint="Tối đa 2160 giờ (90 ngày)."><input name="r" type="number" min={1} max={2160} defaultValue={168} required /></Field></Dialog>}
    {drop && <Dialog danger title={`Xoá topic ${drop}?`} submit="Xoá topic" confirm={drop} busy={s.isPending} error={s.error} onClose={() => setDrop(null)} onSubmit={() => s.mutate(["DELETE", `/instances/${id}/topics/${encodeURIComponent(drop)}`])}><p>Mọi bản ghi trong topic bị xoá và không lấy lại được.</p></Dialog>}</Panel>;
}

const BSTATE = (b: Obj) => b.state === "running" ? <Badge s="updating" /> : <Badge s={b.state} />;
export function BackupTable({ pid, instance, can }: { pid: string; instance?: string; can: boolean }) {
  const q = useGet<Obj[]>(`/projects/${pid}/backups`, (d) => d?.some((b) => b.state === "running") ? 3000 : 30000);
  const [drop, setDrop] = useState<Obj | null>(null);
  const s = useSend(() => setDrop(null));
  const rows = (q.data ?? []).filter((b) => !instance || b.instance_id === instance);
  return <Load q={q}><Table empty="Chưa có bản sao lưu nào" cols={["Tạo lúc", ...(instance ? [] : ["Instance"]), "Kiểu", "Dung lượng", "Giữ tới", "Trạng thái", ""]} rows={rows.map((b) => [when(b.created_at),
    ...(instance ? [] : [<span className="who"><EngineMark e={b.engine} /><span>{b.instance_name}{b.instance_deleted && <small>Đã xoá</small>}</span></span>]), b.kind === "manual" ? "Thủ công" : "Tự động", b.state === "completed" ? bytes(b.size_bytes) : "–", day(b.expires_at), BSTATE(b),
    can && b.state !== "running" && <span className="row">{b.state === "completed" && !isAdmin && <Link to={`/tao?backup=${b.id}`}>Khôi phục</Link>}{b.state === "completed" && !isAdmin && !isNative && b.objects.map((o: string) => <a key={o} href={`/api/v1/backups/${b.id}/files/${o}`} download title={o}>{b.objects.length > 1 ? o : "Tải về"}</a>)}<button className="link del" onClick={() => setDrop(b)}>Xoá</button></span>])} />
    {drop && <Dialog danger title="Xoá bản sao lưu?" submit="Xoá" busy={s.isPending} error={s.error} onClose={() => setDrop(null)} onSubmit={() => s.mutate(["DELETE", `/backups/${drop.id}`])}><p>Bản sao lưu của {drop.instance_name} lúc {when(drop.created_at)} sẽ mất vĩnh viễn.</p></Dialog>}</Load>;
}
/** Giờ dạng của ô datetime-local, theo múi giờ của trình duyệt. */
const local = (t: number) => new Date(t - new Date(t).getTimezoneOffset() * 60000).toISOString().slice(0, 19);
function Pitr({ d, id }: P) {
  const { instance: i, pitr: w } = d;
  const nav = useNavigate();
  const [ask, setAsk] = useState(false);
  const s = useSend(() => setAsk(false));
  const min = w && Math.ceil(Date.parse(w.from) / 1000) * 1000, max = w && Math.floor(Date.parse(w.until) / 1000) * 1000;
  return <Panel title="Khôi phục về thời điểm bất kỳ" action={d.can_write && i.state === "running" && <button onClick={() => setAsk(true)}>{i.pitr_enabled ? "Tắt" : "Bật"}</button>}>
    {!i.pitr_enabled ? <p>Ghi lại mọi thay đổi để dựng được một instance mới với dữ liệu tại đúng giây bạn chọn, ví dụ ngay trước khi xoá nhầm bảng.</p>
      : !w ? <p className="muted">Đang chụp bản nền đầu tiên, dùng được sau vài phút.</p>
      : <><p>Khôi phục được từ <b>{second(w.from)}</b> đến <b>{second(w.until)}</b>. Kho đang dùng {bytes(w.size_bytes)}.</p>
        {d.can_write && !isAdmin && max > min && <form className="row" style={{ marginTop: 14, alignItems: "end" }} onSubmit={(e) => { e.preventDefault(); nav(`/tao?instance=${id}&at=${new Date(String(new FormData(e.currentTarget).get("at"))).toISOString()}`); }}>
          <div style={{ width: 260 }}><Field label="Thời điểm"><input name="at" type="datetime-local" step={1} required min={local(min)} max={local(max)} defaultValue={local(max)} /></Field></div><button>Khôi phục ra instance mới</button></form>}</>}
    {i.pitr_enabled && i.pitr_error && <p className="warn" style={{ marginTop: 10 }}>Lần ghi gần nhất gặp lỗi: {i.pitr_error}</p>}
    {ask && <Dialog danger={i.pitr_enabled} title={i.pitr_enabled ? "Tắt khôi phục về thời điểm?" : "Bật khôi phục về thời điểm?"} submit={i.pitr_enabled ? "Tắt" : "Bật"} busy={s.isPending} error={s.error} onClose={() => setAsk(false)} onSubmit={() => s.mutate(["PUT", `/instances/${id}/pitr`, { enabled: !i.pitr_enabled }])}>
      <p>{i.pitr_enabled ? "Toàn bộ nhật ký đã lưu bị xoá. Các bản sao lưu hằng ngày không bị ảnh hưởng." : `Dữ liệu trong ${i.backup_retention_days} ngày gần nhất được giữ, theo số ngày giữ của lịch sao lưu.`} PostgreSQL khởi động lại nên kết nối bị ngắt ngắn.</p></Dialog>}</Panel>;
}
function Backups({ d, id }: P) {
  const { instance: i } = d;
  const [edit, setEdit] = useState(false);
  const s = useSend(() => setEdit(false));
  const now = useSend(), nav = useNavigate();
  // Máy chủ lưu theo giờ UTC, giao diện hiện giờ Việt Nam.
  const vn = (i.backup_hour + 7) % 24;
  return <><Panel title="Lịch sao lưu" action={d.can_write && <button onClick={() => setEdit(true)}>Sửa lịch</button>}>
    <p>{i.backup_enabled ? `Sao lưu hằng ngày lúc ${vn} giờ (giờ Việt Nam), giữ ${i.backup_retention_days} ngày.` : "Sao lưu tự động đang tắt."}</p></Panel>
    {i.engine === "postgresql" && <Pitr d={d} id={id} />}
    <Panel title="Bản sao lưu" action={d.can_write && i.state === "running" && <div className="row">{!isAdmin && <button disabled={now.isPending} onClick={() => now.mutate(["POST", `/instances/${id}/backups`, {}], { onSuccess: (r) => nav(`/tao?backup=${r.id}`) })}>Nhân bản instance</button>}<button disabled={now.isPending} onClick={() => now.mutate(["POST", `/instances/${id}/backups`, {}])}>Sao lưu ngay</button></div>}>
      <Err e={now.error} /><BackupTable pid={i.project_id} instance={id} can={d.can_write} /></Panel>
    {edit && <Dialog title="Lịch sao lưu" busy={s.isPending} error={s.error} onClose={() => setEdit(false)} onSubmit={(f) => s.mutate(["PATCH", `/instances/${id}`, { backup_enabled: f.has("on"), backup_hour: (Number(f.get("h")) + 17) % 24, backup_retention_days: Number(f.get("r")) }])}>
      <label className="check"><input type="checkbox" name="on" defaultChecked={i.backup_enabled} />Sao lưu tự động hằng ngày</label>
      <Field label="Giờ chạy (giờ Việt Nam)"><select name="h" defaultValue={vn}>{Array.from({ length: 24 }, (_, h) => <option key={h} value={h}>{h}:00</option>)}</select></Field>
      <Field label="Số ngày giữ"><input name="r" type="number" min={1} max={90} defaultValue={i.backup_retention_days} required /></Field></Dialog>}</>;
}

export function ParamFields({ list, value, onChange, disabled }: { list: Obj[]; value: Obj; onChange: (v: Obj) => void; disabled?: boolean }) {
  const set = (k: string, v: string) => { const n = { ...value }; if (v === "") delete n[k]; else n[k] = v; onChange(n); };
  return <div className="grid2">{list.map((p) => <Field key={p.name} label={<code>{p.name}</code>} hint={p.description + (p.type === "int" ? ` (${p.min.toLocaleString("vi-VN")} đến ${p.max.toLocaleString("vi-VN")})` : "")}>
    {p.type === "int" ? <input type="number" min={p.min} max={p.max} step={1} disabled={disabled} value={value[p.name] ?? ""} placeholder={p.default || "Tự tính theo gói"} onChange={(e) => set(p.name, e.target.value)} />
      : <select disabled={disabled} value={value[p.name] ?? ""} onChange={(e) => set(p.name, e.target.value)}><option value="">Mặc định ({p.default})</option>{p.values.map((v: string) => <option key={v}>{v}</option>)}</select>}</Field>)}</div>;
}
function Params({ d, id }: P) {
  const cat = useGet("/catalog");
  const [v, setV] = useState<Obj>(d.instance.params);
  const s = useSend();
  const can = d.can_write && d.instance.state === "running";
  const changed = JSON.stringify(Object.entries(v).sort()) !== JSON.stringify(Object.entries(d.instance.params).sort());
  return <Panel title="Tham số"><Load q={cat}><form className="stack" onSubmit={(e) => { e.preventDefault(); s.mutate(["PUT", `/instances/${id}/params`, v]); }}>
    <ParamFields list={cat.data?.engines.find((x: Obj) => x.id === d.instance.engine).params ?? []} value={v} onChange={setV} disabled={!can} /><Err e={s.error} />
    {can && <div className="row"><button className="primary" disabled={!changed || s.isPending}>Lưu và áp dụng</button><small>Từng node khởi động lại để nhận tham số mới.</small></div>}</form></Load></Panel>;
}

function Nodes({ d, id }: P) {
  const { instance: i, plan, engine: e } = d;
  const cat = useGet("/catalog");
  const [dlg, setDlg] = useState<null | "plan" | "scale" | "version" | Obj>(null);
  const [plan2, setPlan2] = useState(""), [n, setN] = useState(i.node_count);
  const s = useSend(() => setDlg(null));
  const can = d.can_write && i.state === "running";
  const plans = (cat.data?.plans ?? []).filter((p: Obj) => p.engine === i.engine && p.id !== i.plan_id);
  const num = (v: string) => v.split(".").reduce((a, x) => a * 1000 + Number(x), 0) * 1000 ** (3 - v.split(".").length);
  const newer = (cat.data?.engines.find((x: Obj) => x.id === i.engine)?.versions ?? []).filter((v: Obj) => num(v.version) > num(i.version));
  const unit = i.price_vnd / i.node_count;
  const chosen = plans.find((p: Obj) => p.id === plan2);
  const change = (next: number) => <p>Giá mới <b>{vnd(next)}/tháng</b> chưa VAT, hiện tại {vnd(i.price_vnd)}. {next > i.price_vnd ? "Phần chênh tới cuối kỳ được lập hoá đơn ngay." : "Mức mới áp dụng từ kỳ sau."}</p>;
  const ROLE: Record<string, string> = { primary: "Chính", replica: "Replica", node: "Thành viên" };
  return <><Panel title="Gói" action={can && <div className="row">{newer.length > 0 && <button onClick={() => setDlg("version")}>Nâng phiên bản</button>}<button onClick={() => { setPlan2(plans[0]?.id ?? ""); setDlg("plan"); }}>Đổi gói</button></div>}>
    <dl><dt>Gói</dt><dd>{plan?.name} · {plan?.vcpu} vCPU · {ram(plan?.ram_mb ?? 0)} RAM{plan?.storage_gb > 0 && ` · ${plan.storage_gb} GB đĩa`} mỗi node</dd><dt>Giá</dt><dd>{vnd(i.price_vnd)}/tháng chưa VAT, thanh toán {i.cycle_months} tháng một lần</dd><dt>Kỳ hiện tại</dt><dd>{i.period_end ? `Tới ${day(i.period_end)}` : "Chưa bắt đầu"}</dd><dt>Phiên bản</dt><dd>{ENGINE[i.engine]} {i.version}</dd><dt>Vùng</dt><dd>{i.region_id}</dd></dl></Panel>
    <Panel title="Node" action={can && e.replication && <button onClick={() => { setN(i.node_count); setDlg("scale"); }}>Đổi số node</button>}>
      <Table cols={["Node", "Vai trò", ...(isAdmin ? ["Máy chủ"] : []), "Sức khoẻ", "Độ trễ sao chép", ""]} rows={d.members.map((m: Obj) => [`Node ${m.ordinal}`, ROLE[m.role] ?? m.role, ...(isAdmin ? [`${m.node_name} (${m.node_address})`] : []),
        m.state !== "ready" ? <Badge s="pending" /> : m.healthy ? <Badge s="ready" /> : <span className="badge bad"><i aria-hidden />Không phản hồi</span>, m.role === "replica" && m.lag_seconds !== null ? `${m.lag_seconds.toFixed(1)} giây` : "–",
        can && m.role === "replica" && m.healthy && <button className="link" onClick={() => setDlg(m)}>Đặt làm node chính</button>])} /></Panel>
    {dlg === "plan" && <Dialog title="Đổi gói" submit="Đổi gói" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={() => s.mutate(["PUT", `/instances/${id}/plan`, { plan_id: plan2 }])}>
      <Field label="Gói mới"><select value={plan2} onChange={(x) => setPlan2(x.target.value)}>{plans.map((p: Obj) => <option key={p.id} value={p.id}>{p.name}: {p.vcpu} vCPU, {ram(p.ram_mb)}, {vnd(p.price_vnd)}</option>)}</select></Field>
      {chosen && change(chosen.price_vnd * i.node_count)}<p>Từng node khởi động lại với tài nguyên mới.</p></Dialog>}
    {dlg === "version" && (e.upgrade_in_place
      ? <Dialog title="Nâng phiên bản" submit="Nâng" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={(f) => s.mutate(["PUT", `/instances/${id}/version`, { version: f.get("v") }])}>
        <Field label="Phiên bản mới"><select name="v">{newer.map((v: Obj) => <option key={v.version}>{v.version}</option>)}</select></Field><p>Từng node khởi động lại với phiên bản mới. Không hạ lại được phiên bản cũ{e.backups && ", nên hãy sao lưu trước"}.</p></Dialog>
      : <Dialog title="Nâng phiên bản" onClose={() => setDlg(null)}><p>{ENGINE[i.engine]} được nâng bằng một instance mới để bản cũ vẫn chạy trong lúc bạn kiểm tra: vào tab <b>Sao lưu</b>, bấm <b>Nhân bản instance</b>, rồi chọn phiên bản mới.</p></Dialog>)}
    {dlg === "scale" && <Dialog title="Đổi số node" submit="Đổi số node" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={() => s.mutate(["PUT", `/instances/${id}/nodes`, { node_count: n }])}>
      <Field label="Số node" hint="Gồm một node chính, còn lại là replica chỉ đọc."><select value={n} onChange={(x) => setN(+x.target.value)}>{e.node_counts.map((c: number) => <option key={c}>{c}</option>)}</select></Field>{n !== i.node_count && change(unit * n)}
      {n === 1 && <p className="warn">Một node thì không có replica để tự chuyển khi gặp sự cố.</p>}</Dialog>}
    {dlg && typeof dlg === "object" && <Dialog title={`Chuyển node chính sang node ${dlg.ordinal}?`} submit="Chuyển" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={() => s.mutate(["POST", `/instances/${id}/actions/failover`, { target: dlg.id }])}><p>Kết nối ghi bị ngắt ngắn rồi trỏ sang node mới. Địa chỉ kết nối giữ nguyên.</p></Dialog>}</>;
}

function Activity({ d, id }: P) {
  const q = useGet<Obj[]>(`/instances/${id}/operations`, 5000);
  const [node, setNode] = useState<number | null>(null);
  const log = useGet(node === null ? null : `/instances/${id}/logs?node=${node}`);
  return <><Panel title="Thao tác"><Load q={q}><Table cols={["Thao tác", "Bắt đầu", "Kết thúc", "Người thực hiện", "Trạng thái"]} rows={(q.data ?? []).map((o) => [<span><b>{OPS[o.kind] ?? o.kind}</b>{o.error && <small className="bad" style={{ display: "block" }}>{o.error}</small>}</span>, when(o.created_at), when(o.finished_at), o.actor === "system" ? "Hệ thống" : o.actor, o.status === "running" ? <span className="badge busy"><i aria-hidden />Đang làm</span> : <Badge s={o.status} />])} /></Load></Panel>
    {d.can_write && d.members.length > 0 && <Panel title="Log của engine" action={<div className="row">{d.members.map((m: Obj) => <button key={m.id} aria-pressed={node === m.ordinal} onClick={() => { setNode(m.ordinal); if (node === m.ordinal) void log.refetch(); }}>Node {m.ordinal}</button>)}</div>}>
      {node === null ? <p className="muted">Chọn node để xem 300 dòng log gần nhất.</p> : <Load q={log}><Code>{log.data?.text || "Không có log"}</Code></Load>}</Panel>}</>;
}

function Settings({ d, id }: P) {
  const { instance: i } = d;
  const nav = useNavigate();
  const s = useSend(), del = useSend(() => nav("/"));
  const [ask, setAsk] = useState(false);
  if (!d.can_write) return <p className="muted">Bạn chỉ có quyền xem instance này.</p>;
  return <><Panel title="Thông tin chung"><form className="stack" style={{ maxWidth: 420 }} onSubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget); s.mutate(["PATCH", `/instances/${id}`, { name: f.get("name"), cycle_months: Number(f.get("c")), deletion_protection: f.has("p"), tags: labels(String(f.get("t"))) }]); }}>
    <Field label="Tên"><input name="name" defaultValue={i.name} required maxLength={64} /></Field>
    <Field label="Nhãn" hint="Cách nhau bằng dấu phẩy, tối đa 10."><input name="t" defaultValue={i.tags.join(", ")} placeholder="env:prod, nhom:ban-hang" /></Field>
    <Field label="Chu kỳ thanh toán" hint="Áp dụng từ lần gia hạn kế tiếp."><select name="c" defaultValue={i.cycle_months}>{[1, 3, 6, 9, 12, 24, 36, 48, 60].map((c) => <option key={c} value={c}>{c} tháng</option>)}</select></Field>
    <label className="check"><input type="checkbox" name="p" defaultChecked={i.deletion_protection} />Chống xoá</label><Err e={s.error} />
    <div className="row"><button className="primary" disabled={s.isPending}>Lưu</button>{s.isSuccess && <span className="ok">Đã lưu</span>}</div></form></Panel>
    <Panel title="Xoá instance" action={<button className="danger" disabled={i.deletion_protection} onClick={() => setAsk(true)}>Xoá instance</button>}><p>{i.deletion_protection ? "Đang bật chống xoá. Tắt ở trên rồi lưu trước khi xoá." : "Xoá mọi node và dữ liệu. Các bản sao lưu được giữ tới khi hết hạn."}</p></Panel>
    {ask && <Dialog danger title={`Xoá ${i.name}?`} submit="Xoá instance" confirm={i.name} busy={del.isPending} error={del.error} onClose={() => setAsk(false)} onSubmit={() => del.mutate(["DELETE", `/instances/${id}`])}><p>Dữ liệu trên mọi node bị xoá và không lấy lại được, trừ khi có bản sao lưu.</p></Dialog>}</>;
}
