import { useEffect, useRef, useState } from "react";

export interface Series { name: string; slot: number; points: { at: number; v: number | null }[] }

/** Biểu đồ đường một trục, có con trỏ dóng và bảng số liệu. Màu gắn cố định với node. */
export function LineChart({ title, series, format, max, floor = 0 }: { title: string; series: Series[]; format: (n: number) => string; max?: number; floor?: number }) {
  const box = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(480);
  const [hover, setHover] = useState<number | null>(null);
  useEffect(() => {
    const ro = new ResizeObserver(([e]) => setW(Math.max(240, e.contentRect.width)));
    if (box.current) ro.observe(box.current);
    return () => ro.disconnect();
  }, []);
  const live = series.map((s) => ({ ...s, points: s.points.filter((p): p is { at: number; v: number } => p.v !== null) })).filter((s) => s.points.length);
  const times = [...new Set(live.flatMap((s) => s.points.map((p) => p.at)))].sort((a, b) => a - b);
  const H = 170, L = 8, R = 8, T = 22, B = 22;
  const peak = Math.max(...live.flatMap((s) => s.points.map((p) => p.v)), 0);
  const top = max ?? (Math.max(peak * 1.15, floor) || 1);
  const [t0, t1] = [times[0] ?? 0, times[times.length - 1] ?? 1];
  const x = (t: number) => L + ((t - t0) / (t1 - t0 || 1)) * (w - L - R);
  const y = (v: number) => H - B - (Math.min(v, top) / top) * (H - T - B);
  const hm = (t: number) => new Date(t).toLocaleTimeString("vi-VN", { hour: "2-digit", minute: "2-digit" });
  const at = hover === null ? null : times[hover];
  const value = (s: (typeof live)[number], t: number) => s.points.find((p) => p.at === t)?.v;
  const move = (cx: number) => {
    const t = t0 + ((cx - box.current!.getBoundingClientRect().left - L) / (w - L - R)) * (t1 - t0);
    setHover(times.reduce((best, v, i) => Math.abs(v - t) < Math.abs(times[best] - t) ? i : best, 0));
  };
  return <figure className="chart">
    <figcaption><b>{title}</b>{live.length > 1 && <span className="legend">{live.map((s) => <span key={s.name}><i style={{ background: `var(--s${s.slot})` }} />{s.name}</span>)}</span>}</figcaption>
    <div ref={box} className="plot">{times.length < 2 ? <p className="muted pad">Chưa đủ số liệu, mỗi phút có một điểm</p> : <>
      <svg width={w} height={H} role="img" tabIndex={0} aria-label={`${title}: hiện tại ${live.map((s) => `${s.name} ${format(s.points.at(-1)!.v)}`).join(", ")}`}
        onPointerMove={(e) => move(e.clientX)} onPointerLeave={() => setHover(null)} onBlur={() => setHover(null)}
        onKeyDown={(e) => { const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key]; if (d) { e.preventDefault(); setHover((h) => Math.min(times.length - 1, Math.max(0, (h ?? times.length - 1) + d))); } }}>
        {[0, 0.5, 1].map((f) => <g key={f}><line x1={L} x2={w - R} y1={y(top * f)} y2={y(top * f)} className="grid" />{f > 0 && <text x={L} y={y(top * f) - 5}>{format(top * f)}</text>}</g>)}
        <text x={L} y={H - 5}>{hm(t0)}</text><text x={w - R} y={H - 5} textAnchor="end">{hm(t1)}</text>
        {at !== null && <line x1={x(at)} x2={x(at)} y1={T} y2={H - B} className="cross" />}
        {live.map((s) => <path key={s.name} d={s.points.map((p, i) => `${i ? "L" : "M"}${x(p.at).toFixed(1)} ${y(p.v).toFixed(1)}`).join("")} fill="none" stroke={`var(--s${s.slot})`} strokeWidth={2} strokeLinejoin="round" />)}
        {at !== null && live.map((s) => { const v = value(s, at); return v === undefined ? null : <circle key={s.name} cx={x(at)} cy={y(v)} r={4} fill={`var(--s${s.slot})`} stroke="var(--surface)" strokeWidth={2} />; })}
      </svg>
      {at !== null && <div className="tip" style={x(at) > w / 2 ? { right: w - x(at) + 10 } : { left: x(at) + 10 }}><span>{hm(at)}</span>
        {live.map((s) => { const v = value(s, at); return v === undefined ? null : <div key={s.name}><i style={{ background: `var(--s${s.slot})` }} /><b>{format(v)}</b> {s.name}</div>; })}</div>}
    </>}</div>
    {times.length >= 2 && <details><summary>Xem bảng số liệu</summary><div className="scroll tall"><table><thead><tr><th>Thời điểm</th>{live.map((s) => <th key={s.name}>{s.name}</th>)}</tr></thead>
      <tbody>{[...times].reverse().map((t) => <tr key={t}><td>{hm(t)}</td>{live.map((s) => { const v = value(s, t); return <td key={s.name}>{v === undefined ? "–" : format(v)}</td>; })}</tr>)}</tbody></table></div></details>}
  </figure>;
}
