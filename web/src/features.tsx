import { type FormEvent, useState } from "react";
import { Link } from "react-router-dom";
import { isNative, type Obj, session, useGet, useSend } from "./api";
import { Badge, bytes, Code, Dialog, Err, Field, Head, Load, Panel, Table, when } from "./ui";

export const METRIC: Record<string, [string, string]> = { cpu: ["CPU", "%"], memory: ["RAM", "%"], disk: ["Đĩa", "%"], lag: ["Độ trễ sao chép", " giây"], connections: ["Số kết nối", ""], down: ["Node không phản hồi", ""], backup: ["Sao lưu thất bại", ""] };
const limit = (r: Obj) => ["down", "backup"].includes(r.metric) ? METRIC[r.metric][0] : `${METRIC[r.metric][0]} trên ${r.threshold}${METRIC[r.metric][1]}`;
const SUGGEST = [["cpu", 90, 10], ["memory", 95, 10], ["disk", 80, 5], ["lag", 60, 5], ["down", 0, 2], ["backup", 0, 1]] as const;

export function Alerts({ pid, can }: { pid: string; can: boolean }) {
  const q = useGet(`/projects/${pid}/alerts`, 15000);
  const inst = useGet<Obj[]>(`/projects/${pid}/instances`);
  const cat = useGet("/catalog"), members = useGet<Obj[]>(cat.data?.email ? `/projects/${pid}/members` : null);
  const [dlg, setDlg] = useState<null | "channel" | "rule" | { path: string; title: string }>(null);
  const [kind, setKind] = useState("webhook"), [metric, setMetric] = useState("cpu"), [secret, setSecret] = useState("");
  const s = useSend((r) => { setDlg(null); if (r?.secret) setSecret(r.secret); });
  const test = useSend();
  const suggest = async () => { for (const [m, t, f] of SUGGEST) await s.mutateAsync(["POST", `/projects/${pid}/alerts/rules`, { metric: m, threshold: t, for_minutes: f }]).catch(() => {}); };
  const d = q.data;
  return <><Head title="Cảnh báo" /><Load q={q}>{d && <>
    {d.rules.length > 0 && !d.channels.length && <p className="note">Chưa có kênh nhận nên cảnh báo chỉ hiện ở trang này.</p>}
    <Panel title="Gần đây"><Table empty="Chưa có cảnh báo nào" cols={["Instance", "Lý do", "Bắt đầu", "Kết thúc", "Trạng thái"]} rows={d.alerts.map((a: Obj) => [<Link to={`/i/${a.instance_id}`}><b>{a.instance_name}</b></Link>, limit(a), when(a.opened_at), when(a.closed_at),
      a.closed_at ? <span className="badge ok"><i aria-hidden />Đã hết</span> : <span className="badge bad"><i aria-hidden />Đang diễn ra</span>])} /></Panel>
    <Panel title="Quy tắc" action={can && <div className="row">{!d.rules.length && <button disabled={s.isPending} onClick={suggest}>Thêm bộ quy tắc gợi ý</button>}<button onClick={() => setDlg("rule")}>Thêm quy tắc</button></div>}>
      <Table empty="Chưa có quy tắc nào. Bộ gợi ý gồm CPU, RAM, đĩa, độ trễ sao chép, node hỏng và sao lưu lỗi." cols={["Điều kiện", "Áp dụng cho", "Kéo dài", ""]} rows={d.rules.map((r: Obj) => [<b>{limit(r)}</b>, r.instance_name ?? "Mọi instance", ["cpu", "memory", "down"].includes(r.metric) ? `${r.for_minutes} phút` : "Ngay lập tức",
        can && <button className="link del" onClick={() => setDlg({ path: `/projects/${pid}/alerts/rules/${r.id}`, title: `Xoá quy tắc "${limit(r)}"?` })}>Xoá</button>])} /></Panel>
    <Panel title="Kênh nhận" action={can && <button onClick={() => setDlg("channel")}>Thêm kênh</button>}><Err e={test.error} />{test.isSuccess && <p className="ok">Đã gửi tin thử.</p>}
      <Table empty="Chưa có kênh nào" cols={["Tên", "Loại", "Trạng thái", ""]} rows={d.channels.map((c: Obj) => [<b>{c.name}</b>, ({ webhook: "Webhook", telegram: "Telegram", email: "Email" } as Obj)[c.kind], c.last_error ? <span className="bad">{c.last_error}</span> : <Badge s="active" />,
        can && <span className="row"><button className="link" disabled={test.isPending} onClick={() => test.mutate(["POST", `/projects/${pid}/alerts/channels/${c.id}/test`, {}])}>Gửi thử</button><button className="link del" onClick={() => setDlg({ path: `/projects/${pid}/alerts/channels/${c.id}`, title: `Xoá kênh ${c.name}?` })}>Xoá</button></span>])} /></Panel></>}</Load>
    {dlg === "channel" && <Dialog title="Thêm kênh nhận" submit="Thêm" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={(f) => s.mutate(["POST", `/projects/${pid}/alerts/channels`, kind === "webhook" ? { kind, name: f.get("name"), url: f.get("url") } : kind === "email" ? { kind, name: f.get("name"), email: f.get("email") } : { kind, name: f.get("name"), token: f.get("token"), chat_id: f.get("chat") }])}>
      <Field label="Loại"><select value={kind} onChange={(e) => setKind(e.target.value)}><option value="webhook">Webhook</option><option value="telegram">Telegram</option>{cat.data?.email && <option value="email">Email</option>}</select></Field><Field label="Tên"><input name="name" required maxLength={64} /></Field>
      {kind === "webhook" ? <Field label="URL" hint="Phải là https. Mỗi tin là một POST JSON có trường text."><input name="url" type="url" required placeholder="https://" /></Field>
        : kind === "email" ? <Field label="Người nhận" hint="Chỉ gửi được cho thành viên trong project."><select name="email">{members.data?.filter((m) => !m.pending).map((m) => <option key={m.email}>{m.email}</option>)}</select></Field>
        : <><Field label="Token của bot" hint="Lấy từ @BotFather."><input name="token" required autoComplete="off" /></Field><Field label="Chat ID"><input name="chat" required /></Field></>}</Dialog>}
    {dlg === "rule" && <Dialog title="Thêm quy tắc" submit="Thêm" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={(f) => s.mutate(["POST", `/projects/${pid}/alerts/rules`, { metric, instance_id: f.get("i") || null, threshold: Number(f.get("t") ?? 0), for_minutes: Number(f.get("m") ?? 5) }])}>
      <Field label="Chỉ số"><select value={metric} onChange={(e) => setMetric(e.target.value)}>{Object.entries(METRIC).map(([k, [l]]) => <option key={k} value={k}>{l}</option>)}</select></Field>
      {!["down", "backup"].includes(metric) && <Field label={`Báo khi vượt${METRIC[metric][1] ? ` (${METRIC[metric][1].trim()})` : ""}`}><input key={metric} name="t" type="number" min={0} step="any" required defaultValue={{ cpu: 90, memory: 95, disk: 80, lag: 60 }[metric]} /></Field>}
      {["cpu", "memory", "down"].includes(metric) && <Field label="Kéo dài liên tục, phút"><input name="m" type="number" min={1} max={60} defaultValue={5} required /></Field>}
      <Field label="Áp dụng cho"><select name="i"><option value="">Mọi instance</option>{inst.data?.map((i) => <option key={i.id} value={i.id}>{i.name}</option>)}</select></Field></Dialog>}
    {dlg && typeof dlg === "object" && <Dialog danger title={dlg.title} submit="Xoá" busy={s.isPending} error={s.error} onClose={() => setDlg(null)} onSubmit={() => s.mutate(["DELETE", dlg.path])} />}
    {secret && <Dialog title="Khoá ký của webhook" onClose={() => setSecret("")}><p>Khoá chỉ hiện một lần này. Mỗi tin có header <code>X-VDB-Signature</code> bằng <code>sha256=</code> cộng HMAC-SHA256 của phần thân.</p><Code>{secret}</Code></Dialog>}</>;
}

const secs = (n: number) => n < 60 ? `${n} giây` : n < 3600 ? `${Math.floor(n / 60)} phút` : `${Math.floor(n / 3600)} giờ`;
const Q = ({ children }: { children: string }) => <code className="q" title={children}>{children}</code>;
export function Insights({ d, id }: { d: Obj; id: string }) {
  const kafka = d.engine.topics;
  const q = useGet(d.instance.state === "running" ? `/instances/${id}/insights` : null, kafka ? 30000 : 10000);
  const [kill, setKill] = useState<Obj | null>(null);
  const s = useSend(() => setKill(null));
  const x = q.data;
  const ms = (n: number) => `${n.toLocaleString("vi-VN", { maximumFractionDigits: n < 10 ? 2 : 0 })} ms`;
  if (d.instance.state !== "running") return null;
  return <Load q={q}>{x && <>
    {x.groups && <Panel title="Consumer group"><Table empty="Chưa có consumer group nào" cols={["Group", "Topic", "Partition có consumer", "Bản ghi còn chậm"]} rows={x.groups.map((g: Obj) => [<b>{g.group}</b>, g.topic, `${g.active}/${g.partitions}`, g.lag.toLocaleString("vi-VN")])} /></Panel>}
    {x.indices && <Panel title="Index"><Table empty="Chưa có index nào" cols={["Tên", "Tình trạng", "Shard", "Tài liệu", "Dung lượng"]} rows={x.indices.map((i: Obj) => [<b>{i.index}</b>, <span className={{ green: "ok", yellow: "warn", red: "bad" }[i.health as string]}>{{ green: "Tốt", yellow: "Thiếu bản sao", red: "Mất shard" }[i.health as string]}</span>, `${i.pri} chính, ${i.rep} bản sao`, Number(i["docs.count"] ?? 0).toLocaleString("vi-VN"), bytes(Number(i["store.size"] ?? 0))])} /></Panel>}
    {x.sessions && <Panel title="Phiên đang mở"><Table empty="Không có phiên nào" cols={["User", "Trạng thái", "Thời gian", "Câu lệnh", ""]} rows={x.sessions.map((p: Obj) => [<span><b>{p.user}</b>{p.database && <small> {p.database}</small>}</span>, p.waiting ? <span className="warn">Chờ khoá</span> : p.state || "–", secs(p.seconds), p.query ? <Q>{p.query}</Q> : "–", <button className="link del" onClick={() => setKill(p)}>Ngắt</button>])} /></Panel>}
    {x.queries && <Panel title={d.engine.databases ? "Truy vấn tốn thời gian nhất" : "Lệnh chậm gần đây"}><Table empty={d.instance.engine === "mariadb" ? "Bật performance_schema trong tab Cấu hình để thu thập." : "Chưa có dữ liệu"} cols={["Câu lệnh", "Số lần", "Trung bình", "Tổng"]} rows={x.queries.map((p: Obj) => [<Q>{p.query ?? ""}</Q>, p.calls.toLocaleString("vi-VN"), ms(p.mean_ms), ms(p.total_ms)])} /></Panel>}
    {kill && <Dialog danger title={`Ngắt phiên của ${kill.user}?`} submit="Ngắt" busy={s.isPending} error={s.error} onClose={() => setKill(null)} onSubmit={() => s.mutate(["DELETE", `/instances/${id}/sessions/${kill.id}`])}><p>Kết nối bị đóng ngay, giao dịch dở dang được huỷ.</p></Dialog>}</>}</Load>;
}

const Cell = ({ v }: { v: unknown }) => v === null ? <i className="muted">null</i> : <>{typeof v === "object" ? JSON.stringify(v) : String(v)}</>;
export function Console({ d, id }: { d: Obj; id: string }) {
  const sql = d.engine.databases;
  const [text, setText] = useState(sql ? "SELECT version();" : "INFO server");
  const [db, setDb] = useState(d.databases[0] ?? ""), [user, setUser] = useState(d.users.find((u: Obj) => u.is_primary)?.name);
  const s = useSend<Obj>();
  const go = (e?: FormEvent) => { e?.preventDefault(); if (!s.isPending) s.mutate(["POST", `/instances/${id}/query`, { query: text, user, ...(sql ? { database: db } : {}) }]); };
  if (d.instance.state !== "running") return null;
  const r = s.data;
  return <><Panel><form className="stack" onSubmit={go}><div className="row">
    {sql && <label className="row">Database <select style={{ width: "auto" }} value={db} onChange={(e) => setDb(e.target.value)}>{d.databases.map((x: string) => <option key={x}>{x}</option>)}</select></label>}
    <label className="row">User <select style={{ width: "auto" }} value={user} onChange={(e) => setUser(e.target.value)}>{d.users.map((u: Obj) => <option key={u.name}>{u.name}</option>)}</select></label></div>
    <textarea className="mono" aria-label="Câu lệnh" rows={sql ? 8 : 2} value={text} onChange={(e) => setText(e.target.value)} spellCheck={false} onKeyDown={(e) => { if ((e.ctrlKey || e.metaKey) && e.key === "Enter") go(); }} />
    <div className="row"><button className="primary" disabled={s.isPending || !text.trim()}>{s.isPending ? "Đang chạy…" : "Chạy"}</button><small>Chạy trên node chính, tối đa 30 giây và 500 dòng. Thay đổi có hiệu lực ngay.</small></div><Err e={s.error} /></form></Panel>
    {r && !s.error && <Panel title="Kết quả" action={<small>{r.ms} ms</small>}>{r.results ? r.results.map((x: Obj, i: number) => x.columns.length
      ? <div key={i} className="scroll grid-result"><table><thead><tr>{x.columns.map((c: string, j: number) => <th key={j}>{c}</th>)}</tr></thead><tbody>{x.rows.map((row: unknown[], k: number) => <tr key={k}>{row.map((v, j) => <td key={j}><Cell v={v} /></td>)}</tr>)}</tbody></table><small>{x.rows.length} dòng{x.truncated && ", còn nữa nhưng không hiển thị"}</small></div>
      : <p key={i}>Xong, {x.affected} dòng thay đổi.</p>) : <Code>{typeof r.value === "string" ? r.value : JSON.stringify(r.value, null, 2)}</Code>}</Panel>}</>;
}

const ROLE: Record<string, string> = { viewer: "Chỉ xem", operator: "Vận hành", "": "Công khai" };
export function ApiDocs({ pid }: { pid: string }) {
  const q = useGet("/openapi.json");
  const base = `${isNative ? session.server : location.origin}/api/v1`;
  const ops: Obj[] = Object.entries<Obj>(q.data?.paths ?? {}).flatMap(([path, m]) => Object.entries<Obj>(m).map(([method, o]) => ({ ...o, path, method })));
  return <><Head title="REST API"><a className="button" href={`${base}/openapi.json`} target="_blank" rel="noreferrer">Đặc tả OpenAPI</a></Head>
    <Panel title="Bắt đầu"><div className="stack"><p>Tạo token ở <Link to="/truy-cap">Thành viên và token</Link>, rồi gửi trong header Authorization. Project hiện tại có ID <code>{pid}</code>.</p>
      <Code>{`curl -H "Authorization: Bearer $VDB_TOKEN" \\\n  ${base}/projects/${pid}/instances`}</Code>
      <p>Tạo và thay đổi instance chạy nền: đọc lại instance tới khi <code>operation.status</code> là <code>succeeded</code> hoặc <code>failed</code>. Giới hạn 1200 yêu cầu mỗi phút.</p></div></Panel>
    <Panel title="Prometheus"><Code>{`scrape_configs:\n  - job_name: hitechcloud-vdb\n    scheme: ${base.split(":")[0]}\n    metrics_path: /api/v1/projects/${pid}/metrics\n    authorization: { credentials: TOKEN_CHI_XEM }\n    static_configs: [{ targets: ["${base.split("/")[2]}"] }]`}</Code></Panel>
    <Load q={q}>{q.data ? [...new Set(ops.map((o) => o.tags[0]))].map((t) => <Panel key={t} title={t}>{ops.filter((o) => o.tags[0] === t).map((o) => {
      const sch = o.requestBody?.content["application/json"].schema;
      return <details key={o.method + o.path} className="op"><summary><code><b>{o.method.toUpperCase()}</b> {o.path}</code><span>{o.summary}</span></summary><div className="stack"><small>Quyền: {ROLE[o["x-role"] ?? ""]}</small>
        {sch?.properties && <Table cols={["Trường", "Kiểu", ""]} rows={Object.entries<Obj>(sch.properties).map(([n, p]) => [<code>{n}</code>, p.type === "array" ? "danh sách chuỗi" : p.format ?? p.type, sch.required.includes(n) ? "Bắt buộc" : ""])} />}</div></details>; })}</Panel>) : null}</Load></>;
}

export function Advice({ id }: { id: string }) {
  const q = useGet<Obj[]>(`/instances/${id}/advice`);
  return <Panel><Load q={q}>{q.data && <Table empty="Không có gì cần chỉnh" cols={["Mức", "Phát hiện", "Cách làm"]} rows={q.data.map((x) => [x.level === "canh_bao" ? <span className="badge bad"><i aria-hidden />Nên xử lý</span> : <span className="badge"><i aria-hidden />Gợi ý</span>, <b>{x.title}</b>, x.detail])} />}</Load></Panel>;
}

export function Import({ d, id }: { d: Obj; id: string }) {
  const s = useSend();
  const ops = useGet<Obj[]>(`/instances/${id}/operations`, 5000);
  const busy = ["queued", "running"].includes(d.operation?.status);
  if (d.instance.state !== "running") return null;
  const jobs = (ops.data ?? []).filter((o) => o.kind === "import");
  return <><Panel title="Chép từ máy chủ khác"><form className="stack" onSubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget); s.mutate(["POST", `/instances/${id}/import`, { host: f.get("host"), port: Number(f.get("port")), user: f.get("user"), password: f.get("password"), database: f.get("db"), target: f.get("target"), tls: f.has("tls") }]); }}>
    <p>Chép cấu trúc và dữ liệu của một database {d.engine.family === "postgres" ? "PostgreSQL" : "MySQL hoặc MariaDB"}. Máy chủ nguồn phải kết nối được từ Internet. Bảng trùng tên ở đích bị thay. Dữ liệu ghi vào nguồn sau khi bắt đầu không được chép.</p>
    <div className="cols"><Field label="Địa chỉ nguồn"><input name="host" required placeholder="db.example.com" autoComplete="off" /></Field><Field label="Cổng"><input name="port" type="number" min={1} max={65535} required defaultValue={d.engine.port} /></Field>
      <Field label="User"><input name="user" required autoComplete="off" /></Field><Field label="Mật khẩu"><input name="password" type="password" autoComplete="new-password" /></Field>
      <Field label="Database nguồn"><input name="db" required autoComplete="off" /></Field><Field label="Database đích"><select name="target">{d.databases.map((x: string) => <option key={x}>{x}</option>)}</select></Field></div>
    <label className="row"><input type="checkbox" name="tls" defaultChecked /> Kết nối tới nguồn bằng TLS</label>
    <div className="row"><button className="primary" disabled={s.isPending || busy}>Bắt đầu chép</button></div><Err e={s.error} /></form></Panel>
    {jobs.length > 0 && <Panel title="Các lần chép"><Table cols={["Bắt đầu", "Kết thúc", "Trạng thái", "Chi tiết"]} rows={jobs.map((o) => [when(o.created_at), when(o.finished_at), <Badge s={o.status === "running" ? "updating" : o.status} />, o.error ? <span className="bad">{o.error}</span> : o.step])} /></Panel>}</>;
}
