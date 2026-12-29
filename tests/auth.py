#!/usr/bin/env python3
"""Kiểm thử đăng nhập với một nhà cung cấp OIDC giả: SSO khách và nhân viên, phân quyền, PKCE của ứng dụng, CORS.
Tự chạy máy chủ API riêng ở cổng 8081. DATABASE_URL phải trỏ tới một cơ sở dữ liệu trống.

    DATABASE_URL=postgres://… python3 tests/auth.py
"""
import base64, hashlib, http.cookiejar, http.server, json, os, secrets, subprocess, threading, time
import urllib.error, urllib.parse, urllib.request

ISS="http://127.0.0.1:9100"; codes={}; who={"email":"oidc@example.com","email_verified":True,"sub":"u1","name":"Thử","roles":[]}
class H(http.server.BaseHTTPRequestHandler):
    def log_message(s,*a): pass
    def out(s,o,c=200):
        b=json.dumps(o).encode(); s.send_response(c); s.send_header("Content-Type","application/json"); s.send_header("Content-Length",str(len(b))); s.end_headers(); s.wfile.write(b)
    def do_GET(s):
        u=urllib.parse.urlparse(s.path); q=dict(urllib.parse.parse_qsl(u.query))
        if u.path=="/.well-known/openid-configuration": return s.out({"issuer":ISS,"authorization_endpoint":ISS+"/a","token_endpoint":ISS+"/t","userinfo_endpoint":ISS+"/u"})
        if u.path=="/a":
            c=secrets.token_hex(8); codes[c]=q; s.send_response(302); s.send_header("Location",q["redirect_uri"]+"?"+urllib.parse.urlencode({"code":c,"state":q["state"]})); s.send_header("Content-Length","0"); s.end_headers(); return
        if u.path=="/u": return s.out(who if s.headers.get("Authorization")=="Bearer at" else {}, 200)
        if u.path=="/set": who.update(json.loads(q["j"])); return s.out(who)
        s.out({},404)
    def do_POST(s):
        raw=s.rfile.read(int(s.headers["Content-Length"])).decode(); b=dict(urllib.parse.parse_qsl(raw)); q=codes.pop(b.get("code"),None)
        auth=s.headers.get("Authorization",""); cid,sec=(base64.b64decode(auth[6:]).decode().split(":") if auth.startswith("Basic ") else (b.get("client_id"),b.get("client_secret")))
        ok=q and q["client_id"]==cid and sec==cid+"-secret" and q["redirect_uri"]==b.get("redirect_uri") and q["code_challenge"]==base64.urlsafe_b64encode(hashlib.sha256(b["code_verifier"].encode()).digest()).decode().rstrip("=")
        s.out({"access_token":"at","token_type":"Bearer"} if ok else {"error":"invalid_grant"}, 200 if ok else 400)


threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1",9100),H).serve_forever,daemon=True).start()
env={**os.environ,"NO_PROXY":"127.0.0.1,localhost","VDB_ROLES":"api","VDB_LISTEN":"127.0.0.1:8081","VDB_PUBLIC_URL":"http://localhost:8080","VDB_DEV_LOGIN":"false",
     "VDB_MASTER_KEY":secrets.token_hex(32),"VDB_BACKUP_URL":"file:///tmp","VDB_OIDC_ISSUER":ISS,"VDB_OIDC_CLIENT_ID":"c","VDB_OIDC_CLIENT_SECRET":"c-secret",
     "VDB_OIDC_STAFF_CLIENT_ID":"s","VDB_OIDC_STAFF_CLIENT_SECRET":"s-secret"}
srv=subprocess.Popen([os.environ.get("VDB_BIN","target/debug/vdb-server")],env=env)
import atexit; atexit.register(srv.kill)
urllib.request.install_opener(urllib.request.build_opener(urllib.request.ProxyHandler({})))
for _ in range(60):
    try: urllib.request.urlopen("http://127.0.0.1:8081/healthz"); break
    except OSError: time.sleep(.5)
B="http://localhost:8081"
class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(s,*a): return None
def req(op,u,m="GET",b=None,h={}):
    r=urllib.request.Request(u if u.startswith("http") else B+u,method=m,data=None if b is None else json.dumps(b).encode(),headers={"Content-Type":"application/json",**h})
    try: x=op.open(r)
    except urllib.error.HTTPError as e: x=e
    return x.status if hasattr(x,'status') else x.code, x.headers, x.read().decode()
def op(): return urllib.request.build_opener(urllib.request.ProxyHandler({}), NR, urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
def login(realm,extra="",o=None):
    o=o or op(); c,h,_=req(o,f"/api/v1/auth/login?realm={realm}{extra}"); assert c in(302,303,307),(c,_)
    c,h,_=req(o,h["Location"]); cb=h["Location"].replace("http://localhost:8080",B); c,h,t=req(o,cb); return o,h.get("Location"),cb,t
setwho=lambda **k: req(op(),"http://127.0.0.1:9100/set?j="+urllib.parse.quote(json.dumps(k)))
o,l,cb,_=login("client"); assert l=="/",(l,_); c,h,t=req(o,"/api/v1/me",h={"X-VDB-Realm":"client"}); assert c==200 and "oidc@example.com" in t; print("khách đăng nhập OIDC: đạt")
o,l,_,_=login("staff"); assert "login_error" in l and l.startswith("/admin/"),l; print("nhân viên thiếu quyền bị chặn: đạt")
setwho(roles=["vdb-viewer"]); o,l,_,_=login("staff"); assert l=="/admin/",l
H={"X-VDB-Realm":"staff"}; assert req(o,"/api/v1/admin/overview",h=H)[0]==200; c,_,t=req(o,"/api/v1/admin/regions/HCM-02","PUT",{"public_host":"a.vn","enabled":False},H); assert c==403,(c,t); print("nhân viên chỉ xem không ghi được: đạt")
# CSRF: ghi bằng cookie mà thiếu header riêng thì bị chặn
o,l,_,_=login("client"); c,_,t=req(o,"/api/v1/projects","POST",{"name":"x"}); assert c in(401,403),(c,t); print("ghi thiếu header realm bị chặn: đạt")
# state lạ
o=op(); c,h,_=req(o,"/api/v1/auth/login?realm=client"); c,h,t=req(o,"/api/v1/auth/callback?code=x&state=sai"); assert "login_error" in h["Location"]; print("state sai bị chặn: đạt")
v="v"*43; ch=base64.urlsafe_b64encode(hashlib.sha256(v.encode()).digest()).decode().rstrip("=")
_,l,_,t=login("client","&app_challenge="+ch); assert l.startswith("vn.hitechcloud.vdb://auth?code="),l; code=l.split("code=")[1]
n=op(); assert req(n,"/api/v1/auth/app/token","POST",{"code":code,"verifier":"w"*43})[0]>=400
c,_,t=req(n,"/api/v1/auth/app/token","POST",{"code":code,"verifier":v}); assert c>=400; print("verifier sai làm mã mất hiệu lực: đạt")
_,l,_,_=login("client","&app_challenge="+ch); code=l.split("code=")[1]
c,_,t=req(n,"/api/v1/auth/app/token","POST",{"code":code,"verifier":v}); assert c==200,(c,t); tok=json.loads(t)["token"]
assert req(n,"/api/v1/auth/app/token","POST",{"code":code,"verifier":v})[0]>=400
A={"Authorization":"Bearer "+tok}; assert req(n,"/api/v1/me",h=A)[0]==200; assert req(n,"/api/v1/projects","POST",{"name":"tu app"},A)[0]==200
assert req(n,"/api/v1/admin/overview",h=A)[0]==403; assert req(n,"/api/v1/auth/logout","POST",{},A)[0]==200; assert req(n,"/api/v1/me",h=A)[0]==401; print("đăng nhập từ ứng dụng, mã dùng một lần, đăng xuất: đạt")
for org,want in [("tauri://localhost",True),("https://vdb-app.localhost",True),("https://evil.example",False)]:
    c,h,_=req(op(),"/api/v1/me","OPTIONS",None,{"Origin":org,"Access-Control-Request-Method":"GET","Access-Control-Request-Headers":"authorization"}); assert (h.get("Access-Control-Allow-Origin")==org)==want,(org,dict(h)); assert not h.get("Access-Control-Allow-Credentials")
print("CORS: đạt"); assert "127.0.0.1" in req(op(),"/api/v1/ip")[2]
