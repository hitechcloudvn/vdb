#!/usr/bin/env python3
"""Kiểm thử đầu cuối trên Docker thật: mỗi engine được tạo qua API, truy cập qua gateway bằng client
chính thức với TLS xác minh chứng thư, rồi xoá. Cần server chạy với deploy/dev.env.

    python3 tests/e2e.py                 # tất cả
    python3 tests/e2e.py postgresql kafka
"""
import http.cookiejar, json, os, subprocess, sys, tempfile, threading, time, traceback, urllib.error, urllib.request

BASE = os.environ.get("VDB_URL", "http://localhost:8080")
NODE_IP = os.environ.get("VDB_NODE_IP", "172.17.0.1")
TMP = tempfile.mkdtemp(prefix="vdb-e2e-")


class Api:
    def __init__(self, realm, email):
        self.realm = realm
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self("POST", "/auth/dev", {"email": email, "realm": realm})

    def __call__(self, method, path, body=None, expect=200):
        req = urllib.request.Request(BASE + "/api/v1" + path, method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Content-Type": "application/json", "X-VDB-Realm": self.realm})
        try:
            with self.op.open(req, timeout=120) as r:
                code, text = r.status, r.read()
        except urllib.error.HTTPError as e:
            code, text = e.code, e.read()
        assert code == expect, f"{method} {path}: {code} (mong {expect}) {text.decode()[:300]}"
        return json.loads(text) if text else None


def client(image, script, ok=True, **env):
    """Chạy script trong container client, nhìn thấy gateway như một máy khách."""
    cmd = ["docker", "run", "--rm", "--network", "host", "-v", f"{TMP}:/ca:ro", "--entrypoint", "sh"]
    for k, v in env.items():
        cmd += ["-e", f"{k}={v}"]
    r = subprocess.run(cmd + [image, "-c", script], capture_output=True, text=True, timeout=120)
    if ok is not None:
        assert (r.returncode == 0) == ok, f"mã {r.returncode}\n$ {script}\n{r.stdout[-1500:]}\n{r.stderr[-1500:]}"
    return (r.stdout + r.stderr).strip()


class Inst:
    def __init__(self, api, pid, engine, **kw):
        self.api, self.engine = api, engine
        body = {"name": f"e2e-{engine}-{time.time_ns() % 10**9}", "engine": engine, "region_id": "HCM-01",
                "plan_id": f"{engine}-{'basic' if engine == 'vcas' else 'starter'}", "allowed_cidrs": ["127.0.0.1"], **kw}
        self.id = api("POST", f"/projects/{pid}/instances", body)["id"]
        self.wait()

    def info(self):
        return self.api("GET", f"/instances/{self.id}")

    def wait(self, state="running", timeout=420):
        end = time.time() + timeout
        while time.time() < end:
            d = self.info()
            if d["instance"]["state"] == state and (d["operation"] or {}).get("status") not in ("queued", "running"):
                time.sleep(3)  # gateway cập nhật tuyến mỗi 2 giây
                return self.info()
            # Lần chạy sạch không được dựa vào cơ chế thử lại.
            assert not (d["operation"] or {}).get("error"), d["operation"]
            time.sleep(1)
        raise AssertionError(f"quá thời gian chờ {state}: {self.info()['instance']} {self.info()['operation']}")

    def port(self, kind="rw"):
        return next(e["public_port"] for e in self.info()["endpoints"] if e["kind"] == kind)

    def pw(self, user):
        return self.api("GET", f"/instances/{self.id}/users/{user}/password")["password"]

    def act(self, name, body=None):
        self.api("POST", f"/instances/{self.id}/actions/{name}", body or {})
        return self.wait()

    def backup(self):
        bid = self.api("POST", f"/instances/{self.id}/backups")["id"]
        self.wait()
        pid = self.info()["instance"]["project_id"]
        b = next(b for b in self.api("GET", f"/projects/{pid}/backups") if b["id"] == bid)
        assert b["state"] == "completed" and b["size_bytes"] > 0, b
        return bid

    def delete(self):
        members = [m["id"] for m in self.info()["members"]]
        self.api("DELETE", f"/instances/{self.id}")
        for _ in range(90):
            try:
                self.info()
            except AssertionError:
                break
            time.sleep(1)
        left = subprocess.run(["docker", "ps", "-aq"] + [f"--filter=name=vdb-{m}" for m in members], capture_output=True, text=True).stdout
        vols = subprocess.run(["docker", "volume", "ls", "-q"], capture_output=True, text=True).stdout
        assert not left.strip() and not any(m in vols for m in members), "còn sót container hoặc volume"


def sql_suite(api, pid, engine, q):
    """q(inst, user, pw, db, sql, kind='rw', ok=True) chạy SQL và trả về đầu ra."""
    i = Inst(api, pid, engine, node_count=2)
    pw = i.pw("vdbadmin")
    q(i, "vdbadmin", pw, "defaultdb", "CREATE TABLE t (id int primary key, v varchar(50)); INSERT INTO t VALUES (1, 'Tiếng Việt');")
    api("POST", f"/instances/{i.id}/databases", {"name": "shop_1"})
    q(i, "vdbadmin", pw, "shop_1", "CREATE TABLE o (id int); INSERT INTO o VALUES (7);")
    ro = api("POST", f"/instances/{i.id}/users", {"name": "bao_cao", "access": "readonly", "databases": ["defaultdb"]})["password"]
    assert "Tiếng Việt" in q(i, "bao_cao", ro, "defaultdb", "SELECT v FROM t")
    q(i, "bao_cao", ro, "defaultdb", "INSERT INTO t VALUES (9, 'x')", ok=False)
    q(i, "bao_cao", ro, "shop_1", "SELECT * FROM o", ok=False)
    q(i, "vdbadmin", "sai-mat-khau", "defaultdb", "SELECT 1", ok=False)
    api("POST", f"/instances/{i.id}/users", {"name": "x\"; DROP", "access": "admin", "databases": ["defaultdb"]}, expect=400)
    time.sleep(2)
    assert "Tiếng Việt" in q(i, "vdbadmin", pw, "defaultdb", "SELECT v FROM t", kind="ro")
    q(i, "vdbadmin", pw, "defaultdb", "INSERT INTO t VALUES (5, 'ro')", kind="ro", ok=False)
    bid = i.backup()

    before = next(m["id"] for m in i.info()["members"] if m["role"] == "primary")
    d = i.act("failover")
    after = next(m["id"] for m in d["members"] if m["role"] == "primary")
    assert before != after and all(m["state"] == "ready" for m in d["members"]), d["members"]
    q(i, "vdbadmin", pw, "defaultdb", "INSERT INTO t VALUES (2, 'sau failover')")
    time.sleep(2)
    assert "sau failover" in q(i, "vdbadmin", pw, "defaultdb", "SELECT v FROM t", kind="ro")

    api("PUT", f"/instances/{i.id}/params", {"max_connections": "77"})
    i.wait()
    assert "77" in q(i, "vdbadmin", pw, "defaultdb", "SELECT current_setting('max_connections')" if engine == "postgresql" else "SELECT @@max_connections")
    api("PUT", f"/instances/{i.id}/params", {"shared_preload_libraries": "x"}, expect=400)
    new = api("POST", f"/instances/{i.id}/users/vdbadmin/password")["password"]
    q(i, "vdbadmin", pw, "defaultdb", "SELECT 1", ok=False)
    assert "sau failover" in q(i, "vdbadmin", new, "defaultdb", "SELECT v FROM t")
    api("DELETE", f"/instances/{i.id}/users/bao_cao")
    q(i, "bao_cao", ro, "defaultdb", "SELECT 1", ok=False)

    r = Inst(api, pid, engine, restore_backup_id=bid)
    rpw = r.pw("vdbadmin")
    out = q(r, "vdbadmin", rpw, "defaultdb", "SELECT v FROM t")
    assert "Tiếng Việt" in out and "sau failover" not in out, out
    assert "7" in q(r, "vdbadmin", rpw, "shop_1", "SELECT * FROM o")
    q(r, "vdbadmin", rpw, "defaultdb", "ALTER TABLE t ADD c int; INSERT INTO t VALUES (3, 'moi', 1);")
    r.delete()

    api("PATCH", f"/instances/{i.id}", {"allowed_cidrs": ["10.9.9.0/24"]})
    time.sleep(3)
    q(i, "vdbadmin", new, "defaultdb", "SELECT 1", ok=False)
    api("DELETE", f"/instances/{i.id}/databases/shop_1")
    i.delete()


def t_postgresql(api, pid):
    def q(i, u, pw, db, sql, kind="rw", ok=True):
        return client("postgres:17-alpine", f'psql -X -v ON_ERROR_STOP=1 "host=localhost port={i.port(kind)} user={u} dbname={db} sslmode=verify-full sslrootcert=/ca/ca.pem connect_timeout=8" -Atc "$SQL"', ok, PGPASSWORD=pw, SQL=sql)
    sql_suite(api, pid, "postgresql", q)
    i = Inst(api, pid, "postgresql")
    pw = i.pw("vdbadmin")
    q(i, "vdbadmin", pw, "defaultdb", "CREATE EXTENSION vector; CREATE TABLE e (v vector(3)); INSERT INTO e VALUES ('[1,2,3]');")
    q(i, "vdbadmin", pw, "defaultdb", "COPY (SELECT 1) TO PROGRAM 'id'", ok=False)
    q(i, "vdbadmin", pw, "defaultdb", "SELECT pg_read_file('/vdb/sys')", ok=False)
    out = client("postgres:17-alpine", f'psql "host=localhost port={i.port()} user=vdbadmin dbname=defaultdb sslmode=disable" -c "SELECT 1"', False, PGPASSWORD=pw)
    assert "no encryption" in out, out
    api("POST", f"/instances/{i.id}/actions/stop", {})
    i.wait("stopped")
    api("POST", f"/instances/{i.id}/actions/start", {})
    i.wait()
    assert "[1,2,3]" in q(i, "vdbadmin", pw, "defaultdb", "SELECT v FROM e")
    i.delete()


def mysql_like(engine, image, cli, ssl):
    def q(i, u, pw, db, sql, kind="rw", ok=True):
        return client(image, f'{cli} -h localhost --protocol=tcp -P {i.port(kind)} -u {u} {ssl} --default-character-set=utf8mb4 --connect-timeout=8 {db} -N -e "$SQL"', ok, MYSQL_PWD=pw, SQL=sql)
    return q


def t_mysql(api, pid):
    sql_suite(api, pid, "mysql", mysql_like("mysql", "mysql:8.4", "mysql", "--ssl-mode=VERIFY_IDENTITY --ssl-ca=/ca/ca.pem"))


def t_mariadb(api, pid):
    sql_suite(api, pid, "mariadb", mysql_like("mariadb", "mariadb:11.4", "mariadb", "--ssl-verify-server-cert --ssl-ca=/ca/ca.pem"))


def kv(api, pid, engine, image, cli):
    def c(i, cmd, pw, user="default", kind="rw"):
        return client(image, f"{cli} --no-auth-warning --tls --cacert /ca/ca.pem --sni localhost -h localhost -p {i.port(kind)} --user {user} --pass {pw} {cmd}", None)
    i = Inst(api, pid, engine, node_count=2)
    pw = i.pw("default")
    assert c(i, "SET k xin-chao", pw) == "OK"
    for bad in ["CONFIG GET dir", "REPLICAOF NO ONE", "ACL LIST", "SHUTDOWN", "MODULE LIST", "BGSAVE"]:
        assert "NOPERM" in c(i, bad, pw), bad
    assert "WRONGPASS" in c(i, "PING", "sai")
    time.sleep(1)
    assert c(i, "GET k", pw, kind="ro") == "xin-chao"
    assert "READONLY" in c(i, "SET k x", pw, kind="ro")
    ro = api("POST", f"/instances/{i.id}/users", {"name": "doc", "access": "readonly"})["password"]
    assert c(i, "GET k", ro, "doc") == "xin-chao" and "NOPERM" in c(i, "SET k 1", ro, "doc")
    bid = i.backup()
    d = i.act("failover")
    assert all(m["state"] == "ready" for m in d["members"])
    assert c(i, "GET k", pw) == "xin-chao" and c(i, "SET k2 v2", pw) == "OK"
    api("PUT", f"/instances/{i.id}/params", {"maxmemory-policy": "allkeys-lru"})
    i.wait()
    assert "allkeys-lru" in c(i, "INFO memory", pw) and c(i, "GET k2", pw) == "v2"
    r = Inst(api, pid, engine, restore_backup_id=bid)
    rpw = r.pw("default")
    assert c(r, "GET k", rpw) == "xin-chao" and c(r, "GET k2", rpw) == ""
    c(r, "SET k3 v3", rpw)
    r.act("restart")
    assert c(r, "GET k3", rpw) == "v3" and c(r, "GET k", rpw) == "xin-chao"
    r.delete(); i.delete()


def t_redis(api, pid): kv(api, pid, "redis", "redis:7.2-alpine", "redis-cli")
def t_valkey(api, pid): kv(api, pid, "valkey", "valkey/valkey:8.1-alpine", "valkey-cli")


def t_vcas(api, pid):
    import socket, ssl
    def talk(port, pw):
        ctx = ssl.create_default_context(cafile=f"{TMP}/ca.pem")
        with ctx.wrap_socket(socket.create_connection(("localhost", port), 8), server_hostname="localhost") as s:
            f = s.makefile("rwb", buffering=0)
            auth = f"vdbadmin {pw}".encode()
            f.write(b"set auth 0 0 %d\r\n%s\r\n" % (len(auth), auth))
            if f.readline() != b"STORED\r\n":
                return "từ chối"
            f.write(b"set k 0 60 5\r\nxinxx\r\nget k\r\n")
            return b"".join(f.readline() for _ in range(3)).decode()
    i = Inst(api, pid, "vcas")
    pw = i.pw("vdbadmin")
    assert "xinxx" in talk(i.port(), pw)
    assert talk(i.port(), "sai") == "từ chối"
    new = api("POST", f"/instances/{i.id}/users/vdbadmin/password")["password"]
    i.wait()
    assert talk(i.port(), pw) == "từ chối" and "xinxx" in talk(i.port(), new)
    api("POST", f"/instances/{i.id}/backups", expect=400)
    i.delete()


def t_kafka(api, pid):
    i = Inst(api, pid, "kafka", node_count=3)
    boot = ",".join(f"localhost:{e['public_port']}" for e in i.info()["endpoints"])
    api("POST", f"/instances/{i.id}/topics", {"name": "don.hang", "partitions": 6, "retention_hours": 24})
    api("POST", f"/instances/{i.id}/topics", {"name": "donxhang", "partitions": 1, "retention_hours": 1})
    api("POST", f"/instances/{i.id}/topics", {"name": "don.hang", "partitions": 1, "retention_hours": 1}, expect=409)
    t = {t["name"]: t for t in api("GET", f"/instances/{i.id}/topics")}
    assert t["don.hang"]["partitions"] == 6 and t["don.hang"]["replication"] == 3, t
    ro = api("POST", f"/instances/{i.id}/users", {"name": "doc", "access": "readonly"})["password"]
    def c(user, pw, script, ok=True):
        cfg = ("security.protocol=SASL_SSL\\nsasl.mechanism=SCRAM-SHA-512\\nssl.truststore.type=PEM\\nssl.truststore.location=/ca/ca.pem\\n"
               f"sasl.jaas.config=org.apache.kafka.common.security.scram.ScramLoginModule required username=\\\"{user}\\\" password=\\\"{pw}\\\";\\n")
        return client("apache/kafka:4.1.1", f'printf "{cfg}" > /tmp/c; export KAFKA_HEAP_OPTS=-Xmx256m; cd /opt/kafka/bin; {script}', ok)
    pw = i.pw("vdbadmin")
    c("vdbadmin", pw, f"echo xin-chao | ./kafka-console-producer.sh --bootstrap-server {boot} --topic don.hang --producer.config /tmp/c")
    read = f"./kafka-console-consumer.sh --bootstrap-server {boot} --topic don.hang --from-beginning --max-messages 1 --timeout-ms 30000 --consumer.config /tmp/c"
    assert "xin-chao" in c("doc", ro, read)
    out = c("doc", ro, f"echo x | ./kafka-console-producer.sh --bootstrap-server {boot} --topic don.hang --producer.config /tmp/c 2>&1", None)
    assert "authoriz" in out.lower(), out
    api("DELETE", f"/instances/{i.id}/topics/don.hang")
    left = [t["name"] for t in api("GET", f"/instances/{i.id}/topics")]
    assert "donxhang" in left and "don.hang" not in left, left
    api("DELETE", f"/instances/{i.id}/users/doc")
    i.act("restart")
    c("vdbadmin", pw, f"./kafka-topics.sh --bootstrap-server {boot} --command-config /tmp/c --list")
    i.delete()


def t_opensearch(api, pid):
    i = Inst(api, pid, "opensearch", node_count=3)
    pw = i.pw("vdbadmin")
    def c(user, pw, args):
        return client("opensearchproject/opensearch:2.19.1", f"curl -sS --cacert /ca/ca.pem -u {user}:{pw} -H 'Content-Type: application/json' {args}", None)
    u = f"https://localhost:{i.port('any')}"
    assert '"number_of_nodes":3' in c("vdbadmin", pw, f"{u}/_cluster/health")
    assert '"created"' in c("vdbadmin", pw, f"-X PUT '{u}/bai-viet/_doc/1?refresh=true' -d '{{\"tieu_de\":\"Cơ sở dữ liệu\"}}'")
    ro = api("POST", f"/instances/{i.id}/users", {"name": "doc", "access": "readonly"})["password"]
    assert "Cơ sở" in c("doc", ro, f"-G '{u}/bai-viet/_search' --data-urlencode 'q=tieu_de:liệu'")
    assert "security_exception" in c("doc", ro, f"-X PUT {u}/bai-viet/_doc/2 -d '{{}}'")
    assert "Unauthorized" in c("vdbadmin", "sai", u)
    for path in ["_plugins/_security/api/internalusers", ".opendistro_security/_search"]:
        out = c("vdbadmin", pw, f"{u}/{path}")
        assert "FORBIDDEN" in out or "security_exception" in out or '"value":0' in out, out
    i.act("restart")
    assert "Cơ sở" in c("vdbadmin", pw, f"{u}/bai-viet/_doc/1")
    i.delete()


def t_suco(api, pid):
    """Node chính mất hẳn: tự chuyển sang replica, giữ dữ liệu, rồi dựng lại replica mới."""
    def one(engine, write, read):
        i = Inst(api, pid, engine, node_count=2)
        pw = i.pw(i.info()["users"][0]["name"])
        port = i.port()
        write(port, pw, "truoc")
        time.sleep(3)
        dead = next(m["id"] for m in i.info()["members"] if m["role"] == "primary")
        subprocess.run(["docker", "rm", "-f", f"vdb-{dead}"], capture_output=True, check=True)
        t = time.time()
        while next(m["id"] for m in i.info()["members"] if m["role"] == "primary") == dead:
            assert time.time() - t < 180, "không tự chuyển"
            time.sleep(1)
        i.wait()
        print(f"      {engine}: ghi lại được sau {time.time() - t:.0f}s", flush=True)
        assert "truoc" in read(port, pw) and i.port() == port
        write(port, pw, "sau")
        while not all(m["healthy"] and m["state"] == "ready" for m in i.info()["members"]):
            assert time.time() - t < 400, i.info()["members"]
            time.sleep(2)
        time.sleep(3)
        assert "sau" in read(i.port("ro"), pw)
        i.delete()
    def pg(port, pw, sql):
        return client("postgres:17-alpine", f'psql -X -v ON_ERROR_STOP=1 "host=localhost port={port} user=vdbadmin dbname=defaultdb sslmode=verify-full sslrootcert=/ca/ca.pem" -Atc "$SQL"', PGPASSWORD=pw, SQL=sql)
    def my(port, pw, sql):
        return client("mysql:8.4", f'mysql -h localhost --protocol=TCP -P {port} -u vdbadmin --ssl-mode=VERIFY_IDENTITY --ssl-ca=/ca/ca.pem defaultdb -Ne "$SQL"', MYSQL_PWD=pw, SQL=sql)
    def kv(port, pw, cmd):
        return client("valkey/valkey:8.1-alpine", f"valkey-cli -h localhost -p {port} --tls --cacert /ca/ca.pem {cmd}", REDISCLI_AUTH=pw)
    make = "CREATE TABLE IF NOT EXISTS s (v varchar(9)); INSERT INTO s VALUES ('%s')"
    one("postgresql", lambda p, w, v: pg(p, w, make % v), lambda p, w: pg(p, w, "SELECT v FROM s"))
    one("mysql", lambda p, w, v: my(p, w, make % v), lambda p, w: my(p, w, "SELECT v FROM s"))
    one("valkey", lambda p, w, v: kv(p, w, f"RPUSH s {v}"), lambda p, w: kv(p, w, "LRANGE s 0 -1"))


def t_thanhtoan(api, pid):
    """Trả trước, tạm ngưng khi quá hạn, mở lại khi trả. Cần VDB_REQUIRE_PAYMENT=true và DATABASE_URL."""
    admin = Api("staff", "admin@example.com")
    sql = lambda q: client("postgres:17-alpine", 'psql -X -v ON_ERROR_STOP=1 "$U" -Atc "$SQL"', U=os.environ["DATABASE_URL"], SQL=q)
    id = api("POST", f"/projects/{pid}/instances", {"name": "e2e-tra-truoc", "engine": "valkey", "region_id": "HCM-01", "plan_id": "valkey-starter", "allowed_cidrs": ["127.0.0.1"]})
    assert id["state"] == "awaiting_payment", "máy chủ không bật VDB_REQUIRE_PAYMENT"
    i = Inst.__new__(Inst)
    i.api, i.engine, i.id = api, "valkey", id["id"]
    inv = lambda k: next(v for v in api("GET", f"/projects/{pid}/invoices") if v["instance_id"] == i.id and v["kind"] == k)
    first = inv("new")
    assert first["total_vnd"] == first["subtotal_vnd"] * 11 // 10 and not i.info()["members"]
    api("POST", f"/admin/invoices/{first['id']}/pay", {"reference": "GD1"}, expect=403)
    admin("POST", f"/admin/invoices/{first['id']}/pay", {"reference": "GD1"})
    i.wait()
    port, pw = i.port(), i.pw("default")
    kv = lambda c, ok=True: client("valkey/valkey:8.1-alpine", f"valkey-cli -h localhost -p {port} --tls --cacert /ca/ca.pem {c}", ok, REDISCLI_AUTH=pw)
    kv("SET a con-day")
    sql(f"UPDATE instances SET period_end = now() - interval '10 days' WHERE id = '{i.id}'")
    end = time.time() + 150
    while i.info()["instance"]["state"] != "suspended":
        assert time.time() < end, "không tạm ngưng"
        time.sleep(2)
    time.sleep(3)
    kv("GET a", ok=False)
    api("POST", f"/instances/{i.id}/actions/start", {}, expect=409)
    admin("POST", f"/admin/invoices/{inv('renewal')['id']}/pay", {"reference": "GD2"})
    i.wait()
    assert "con-day" in kv("GET a")
    api("PUT", f"/instances/{i.id}/plan", {"plan_id": "valkey-standard"})
    i.wait()
    assert inv("change")["subtotal_vnd"] > 0 and "con-day" in kv("GET a")
    i.delete()


def setup():
    admin = Api("staff", "admin@example.com")
    admin("PUT", "/admin/regions/HCM-01", {"public_host": "localhost", "enabled": True})
    if not admin("GET", "/admin/nodes"):
        admin("POST", "/admin/nodes", {"name": "dev-1", "region_id": "HCM-01", "endpoint": "unix:///var/run/docker.sock",
              "address": NODE_IP, "vcpu": 256, "ram_mb": 1048576, "disk_gb": 100000})
    with open(f"{TMP}/ca.pem", "wb") as f:
        f.write(urllib.request.urlopen(BASE + "/api/v1/ca.pem").read())
    os.chmod(TMP, 0o755)
    api = Api("client", "khach@example.com")
    pid = api("GET", "/me")["projects"][0]["id"]
    admin("PUT", f"/admin/projects/{pid}", {"quota_instances": 100})
    # Cô lập giữa các khách.
    other = Api("client", "nguoila@example.com")
    other("GET", f"/projects/{pid}/instances", expect=404)
    other("GET", "/admin/overview", expect=403)
    return api, pid


def main():
    names = sys.argv[1:] or [k[2:] for k in globals() if k.startswith("t_") and k != "t_thanhtoan"]
    api, pid = setup()
    failed = []
    def run(n):
        t = time.time()
        try:
            globals()["t_" + n](api, pid)
            print(f"ĐẠT   {n} ({time.time() - t:.0f}s)", flush=True)
        except Exception:
            failed.append(n)
            print(f"HỎNG  {n} ({time.time() - t:.0f}s)\n{traceback.format_exc()}", flush=True)
    ts = [threading.Thread(target=run, args=(n,)) for n in names]
    [t.start() for t in ts]
    [t.join() for t in ts]
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
