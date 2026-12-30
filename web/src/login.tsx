import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { api, isAdmin, isNative, type Obj, session, useGet } from "./api";
import { listenLogin, startLogin } from "./native";
import { ENGINE, EngineMark, Err, Field } from "./ui";

export async function logout() {
  await api("POST", "/auth/logout", {}).catch(() => {});
  session.token = null;
  location.reload();
}

/** Chỉ hiện nội dung khi đã đăng nhập. */
export function Gate({ children }: { children: (me: Obj) => ReactNode }) {
  const qc = useQueryClient();
  // Ứng dụng chưa có token thì vào thẳng trang đăng nhập, không chờ máy chủ.
  const [signedIn, setSignedIn] = useState(!isNative || !!session.token);
  const me = useGet(signedIn ? "/me" : null);
  const [error, setError] = useState("");
  useEffect(() => { if (isNative) listenLogin(() => { setSignedIn(true); void qc.resetQueries(); }, setError); }, [qc]);
  if (me.data && !(me.error?.status === 401)) return <>{children(me.data)}</>;
  if (signedIn && me.isPending) return isNative ? <p className="muted pad" role="status">Đang kết nối {session.server}…</p> : null;
  return <Login onDone={() => setSignedIn(true)} error={error || (me.error && ![401, 403].includes(me.error.status) ? me.error.message : "")} />;
}

function Login({ error, onDone }: { error: string; onDone: () => void }) {
  const qc = useQueryClient();
  const m = useGet("/auth/methods");
  const [email, setEmail] = useState("");
  const [err, setErr] = useState<Error | null>(null);
  const [server, setServer] = useState(session.server);
  const realm = isAdmin ? "staff" : "client";
  const failed = new URLSearchParams(location.search).get("login_error");
  const dev = async () => {
    try {
      const r = await api("POST", "/auth/dev", { email, realm, app: isNative });
      if (isNative) session.token = r.token;
      onDone();
      await qc.resetQueries();
    } catch (e) { setErr(e as Error); }
  };
  return <div className="login">
    <div className="lead"><h1>{isAdmin ? "Quản trị HiTechCloud vDB" : "Cơ sở dữ liệu trên hạ tầng HiTechCloud"}</h1>
      <p>{isAdmin ? "Dành cho nhân viên vận hành và kinh doanh." : "Tạo instance, kết nối qua TLS, sao lưu hằng ngày và tự chuyển sang replica khi node chính hỏng."}</p>
      {!isAdmin && <ul>{Object.entries(ENGINE).map(([k, v]) => <li key={k}><EngineMark e={k} />{v}</li>)}</ul>}</div>
    <div><img className="logo" src={`${import.meta.env.BASE_URL}logo.svg`} alt="HiTechCloud" />
      <h2>Đăng nhập</h2>
      <Err e={error || failed ? new Error(error || failed!) : err ?? m.error} />
      {isNative && m.isPending && <p className="muted" role="status">Đang kết nối {session.server}…</p>}
      <div className="go">
        {m.data?.oidc && (isNative
          ? <button className="primary" onClick={() => startLogin().catch(setErr)}>Đăng nhập bằng HiTechCloud ID</button>
          : <a className="button primary" href={`/api/v1/auth/login?realm=${realm}`}>Đăng nhập bằng HiTechCloud ID</a>)}
        {m.data && !m.data.oidc && !m.data.dev && <p className="muted">Máy chủ chưa cấu hình HiTechCloud ID.</p>}
      </div>
      {m.data?.dev && <form onSubmit={(e) => { e.preventDefault(); void dev(); }}>
        <Field label="Email" hint="Đăng nhập thử, chỉ có ở môi trường phát triển."><input type="email" required value={email} onChange={(e) => setEmail(e.target.value)} /></Field>
        <button className={m.data.oidc ? "" : "primary"}>Đăng nhập thử</button></form>}
      {isNative && <details><summary>Đổi máy chủ</summary><form onSubmit={(e) => { e.preventDefault(); session.server = server; location.reload(); }}>
        <Field label="Địa chỉ máy chủ vDB"><input type="url" required value={server} onChange={(e) => setServer(e.target.value)} /></Field><button>Lưu</button></form></details>}
    </div></div>;
}
