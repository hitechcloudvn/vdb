#!/usr/bin/env python3
"""Kiểm thử đầu cuối trên Docker thật: mỗi engine được tạo qua API, truy cập qua gateway bằng client
chính thức với TLS xác minh chứng thư, rồi xoá. Cần server chạy với deploy/dev.env.

    python3 tests/e2e.py                 # tất cả
    python3 tests/e2e.py postgresql kafka
"""
import hashlib, hmac, http.cookiejar, http.server, json, os, subprocess, sys, tempfile, threading, time, traceback, urllib.error, urllib.request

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
    c("vdbadmin", pw, f"./kafka-console-consumer.sh --bootstrap-server {boot} --topic don.hang --group ke-toan --from-beginning --max-messages 1 --timeout-ms 30000 --consumer.config /tmp/c")
    c("vdbadmin", pw, f"echo tiep | ./kafka-console-producer.sh --bootstrap-server {boot} --topic don.hang --producer.config /tmp/c")
    g = next(g for g in api("GET", f"/instances/{i.id}/insights")["groups"] if g["group"] == "ke-toan")
    assert g["topic"] == "don.hang" and g["lag"] == 1, g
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


def console(i, q, expect=200, **kw):
    return i.api("POST", f"/instances/{i.id}/query", {"query": q, **kw}, expect=expect)


def sessions(i, image, start, stop_word, **env):
    """Mở một phiên treo từ ngoài, tìm thấy nó trong danh sách rồi ngắt."""
    name = f"vdb-e2e-{time.time_ns()}"
    e = [x for k, v in env.items() for x in ("-e", f"{k}={v}")]
    p = subprocess.Popen(["docker", "run", "--rm", "--name", name, "--network", "host", "-v", f"{TMP}:/ca:ro", "--entrypoint", "sh", *e, image, "-c", start], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        for _ in range(20):
            time.sleep(1)
            s = [s for s in i.api("GET", f"/instances/{i.id}/insights")["sessions"] if stop_word in (s["query"] or "").lower()]
            if s: break
        assert s, "không thấy phiên"
        i.api("DELETE", f"/instances/{i.id}/sessions/{s[0]['id']}")
        p.wait(20)
        assert not [x for x in i.api("GET", f"/instances/{i.id}/insights")["sessions"] if x["id"] == s[0]["id"]]
        i.api("DELETE", f"/instances/{i.id}/sessions/{s[0]['id']}", expect=404)
    finally:
        subprocess.run(["docker", "rm", "-f", name], capture_output=True)


def t_banglenh(api, pid):
    """Bảng lệnh, phiên, truy vấn chậm, tải bản sao lưu."""
    staff = Api("staff", "admin@example.com")
    pg = Inst(api, pid, "postgresql")
    r = console(pg, "CREATE TABLE b (id int, ten text, x jsonb); INSERT INTO b VALUES (1, 'Đà Nẵng', '{\"a\":1}'), (2, NULL, NULL); SELECT * FROM b ORDER BY id")["results"]
    assert [x["affected"] for x in r[:2]] == [0, 2] and r[2]["columns"] == ["id", "ten", "x"] and r[2]["rows"] == [["1", "Đà Nẵng", '{"a": 1}'], ["2", None, None]], r
    big = console(pg, "SELECT generate_series(1, 5000)")["results"][0]
    assert len(big["rows"]) == 500 and big["truncated"]
    console(pg, "SELEC 1", expect=400)
    console(pg, "COPY b TO PROGRAM 'id'", expect=400)
    console(pg, "SELECT 1", expect=404, user="postgres")
    console(pg, "SELECT 1", expect=404, database="postgres")
    api("POST", f"/instances/{pg.id}/users", {"name": "xem", "access": "readonly", "databases": ["defaultdb"]})
    console(pg, "DELETE FROM b", expect=400, user="xem")
    t = time.time()
    console(pg, "SELECT pg_sleep(60)", expect=400)
    assert time.time() - t < 40
    staff("POST", f"/instances/{pg.id}/query", {"query": "SELECT 1"}, expect=403)
    staff("GET", f"/instances/{pg.id}/insights", expect=403)
    sessions(pg, "postgres:17-alpine", f'psql "host=localhost port={pg.port()} user=vdbadmin dbname=defaultdb sslmode=verify-full sslrootcert=/ca/ca.pem" -c "SELECT pg_sleep(300)"', "pg_sleep(300)", PGPASSWORD=pg.pw("vdbadmin"))
    assert any("generate_series" in q["query"] for q in api("GET", f"/instances/{pg.id}/insights")["queries"])
    b = api("POST", f"/instances/{pg.id}/backups", {})["id"]
    pg.wait()
    f = next(x for x in api("GET", f"/projects/{pid}/backups") if x["id"] == b)["objects"]
    url = f"{BASE}/api/v1/backups/{b}/files/"
    got = [api.op.open(urllib.request.Request(url + o, headers={"X-VDB-Realm": "client"})).read() for o in f]
    assert any(g.startswith(b"PGDMP") for g in got), f
    api("GET", f"/backups/{b}/files/khong-co", expect=404)
    staff("GET", f"/backups/{b}/files/{f[0]}", expect=403)
    pg.delete()

    my = Inst(api, pid, "mysql")
    r = console(my, "CREATE TABLE b (id int, ten varchar(20), h varbinary(4), d datetime); INSERT INTO b VALUES (1, 'Huế', x'00ff', '2026-01-02 03:04:05'), (2, NULL, NULL, NULL); SELECT * FROM b ORDER BY id")["results"]
    assert r[-1]["rows"] == [["1", "Huế", "0x00ff", "2026-01-02 03:04:05"], ["2", None, None, None]], r
    console(my, "SELECT LOAD_FILE('/vdb/client.cnf')")
    assert console(my, "SELECT LOAD_FILE('/vdb/client.cnf')")["results"][0]["rows"] == [[None]]
    sessions(my, "mysql:8.4", f'mysql -h localhost --protocol=TCP -P {my.port()} -u vdbadmin --ssl-mode=VERIFY_IDENTITY --ssl-ca=/ca/ca.pem -e "SELECT SLEEP(300)"', "sleep(300)", MYSQL_PWD=my.pw("vdbadmin"))
    assert api("GET", f"/instances/{my.id}/insights")["queries"]
    my.delete()

    rd = Inst(api, pid, "redis")
    assert console(rd, "SET k 'xin chào'")["value"] == "OK" and console(rd, "GET k")["value"] == "xin chào"
    assert console(rd, "GET khong")["value"] is None
    console(rd, "CONFIG GET *", expect=400)
    console(rd, "SET k 'x", expect=400)
    sessions(rd, "redis:7.2-alpine", f"redis-cli -h localhost -p {rd.port()} --tls --cacert /ca/ca.pem BLPOP cho 300", "blpop", REDISCLI_AUTH=rd.pw("default"))
    rd.delete()


def source(image, port, env, ready):
    """Máy chủ nguồn đứng ngoài hệ thống."""
    n = f"vdb-e2e-src-{port}"
    subprocess.run(["docker", "rm", "-f", n], capture_output=True)
    subprocess.run(["docker", "run", "-d", "--name", n, "-p", f"{NODE_IP}:{port}:{ready[0]}", *[x for k, v in env.items() for x in ("-e", f"{k}={v}")], image], check=True, capture_output=True)
    ex = lambda c, i=None: subprocess.run(["docker", "exec", "-i", n, *c], input=i, capture_output=True, text=True)
    for _ in range(90):
        if ex(ready[1]).returncode == 0: return n, ex
        time.sleep(1)
    raise AssertionError(f"{n} không lên")


def t_chuyen(api, pid):
    """Chuyển dữ liệu từ máy chủ ngoài, nâng phiên bản, gợi ý tối ưu."""
    def imp(i, port, ok=True, **kw):
        api("POST", f"/instances/{i.id}/import", {"host": NODE_IP, "port": port, "database": "cu", "target": "defaultdb", "tls": False, **kw})
        end = time.time() + 90
        while (op := api("GET", f"/instances/{i.id}/operations")[0])["status"] in ("queued", "running"):
            assert time.time() < end; time.sleep(1)
        assert op["kind"] == "import" and (op["status"] == "succeeded") == ok, op
        assert i.info()["instance"]["state"] == "running"
    def pg():
        n, ex = source("postgres:16-alpine", 45432, {"POSTGRES_PASSWORD": "bi-mat 'x", "POSTGRES_DB": "cu"}, (5432, ["psql", "-h", "127.0.0.1", "-U", "postgres", "-d", "cu", "-c", "select 1"]))
        try:
            r = ex(["psql", "-U", "postgres", "-d", "cu", "-v", "ON_ERROR_STOP=1"], "CREATE ROLE la; CREATE TABLE kh (id serial primary key, ten text); ALTER TABLE kh OWNER TO la; INSERT INTO kh(ten) SELECT 'Khách ' || g FROM generate_series(1, 20000) g; CREATE VIEW v AS SELECT count(*) n FROM kh; CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 7'; CREATE EXTENSION pgcrypto;")
            assert r.returncode == 0, r.stderr
            i = Inst(api, pid, "postgresql", version="16")
            imp(i, 45432, ok=False, user="postgres", password="sai")
            for _ in range(2):  # chạy lại vẫn ra đúng
                imp(i, 45432, user="postgres", password="bi-mat 'x")
            assert console(i, "SELECT n, f() FROM v")["results"][0]["rows"] == [["20000", "7"]]
            console(i, "INSERT INTO kh(ten) VALUES ('mới')")
            titles = [a["title"] for a in api("GET", f"/instances/{i.id}/advice")]
            assert "Chỉ có một node" in titles, titles
            api("PUT", f"/instances/{i.id}/version", {"version": "17"}, expect=400)
            b = api("POST", f"/instances/{i.id}/backups", {})["id"]
            i.wait()
            j = Inst(api, pid, "postgresql", version="17", restore_backup_id=b)
            r = console(j, "SELECT n, current_setting('server_version_num')::int / 10000 FROM v")["results"][0]["rows"]
            assert r == [["20001", "17"]], r
            j.delete(); i.delete()
        finally:
            subprocess.run(["docker", "rm", "-f", n], capture_output=True)
    def my(engine, port, image):
        cli = ["mysql" if engine == "mysql" else "mariadb", "-h127.0.0.1", "-uroot", "-pmat khau", "cu"]
        n, ex = source(image, port, {"MYSQL_ROOT_PASSWORD": "mat khau", "MYSQL_DATABASE": "cu"}, (3306, [*cli, "-e", "select 1"]))
        try:
            r = ex([*cli, "--default-character-set=utf8mb4"], "CREATE TABLE kh (id int primary key auto_increment, ten varchar(50)) CHARSET utf8mb4; INSERT INTO kh(ten) VALUES ('Đỗ DEFINER=`a`@`b` x'), ('b'); CREATE USER la@'%'; CREATE DEFINER=la@'%' VIEW v AS SELECT count(*) n FROM kh; CREATE DEFINER=la@'%' TRIGGER t BEFORE INSERT ON kh FOR EACH ROW SET NEW.ten = UPPER(NEW.ten); CREATE DEFINER=la@'%' PROCEDURE p() SELECT 7;")
            assert r.returncode == 0, r.stderr
            i = Inst(api, pid, engine)
            for _ in range(2):
                imp(i, port, user="root", password="mat khau")
            assert console(i, "SELECT ten FROM kh ORDER BY id LIMIT 1")["results"][0]["rows"] == [["Đỗ DEFINER=`a`@`b` x"]]
            console(i, "INSERT INTO kh(ten) VALUES ('hoa')")
            assert console(i, "SELECT ten FROM kh WHERE id = 3")["results"][0]["rows"] == [["HOA"]]
            i.delete()
        finally:
            subprocess.run(["docker", "rm", "-f", n], capture_output=True)
    def up():
        i = Inst(api, pid, "valkey", version="8.1", node_count=2)
        console(i, "SET a 1")
        api("PUT", f"/instances/{i.id}/version", {"version": "9.0"})
        i.wait()
        assert console(i, "GET a")["value"] == "1" and "valkey_version:9." in console(i, "INFO server")["value"]
        api("PUT", f"/instances/{i.id}/version", {"version": "8.1"}, expect=400)
        i.delete()
    from concurrent.futures import ThreadPoolExecutor
    with ThreadPoolExecutor() as ex:
        for f in [ex.submit(pg), ex.submit(my, "mysql", 45433, "mysql:8.4"), ex.submit(my, "mariadb", 45434, "mariadb:11.4"), ex.submit(up)]: f.result()


def t_canhbao(api, pid):
    """Cảnh báo qua webhook, Prometheus, mã giảm giá, OpenAPI. Cần VDB_ALLOW_PRIVATE_TARGETS=true."""
    got = []
    class H(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            got.append((self.headers["X-VDB-Signature"], self.rfile.read(int(self.headers["Content-Length"]))))
            self.send_response(204); self.end_headers()
        def log_message(self, *a): pass
    srv = http.server.HTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    al = f"/projects/{pid}/alerts"
    ch = api("POST", al + "/channels", {"kind": "webhook", "name": "thu", "url": f"http://127.0.0.1:{srv.server_port}/x"})
    api("POST", al + "/channels", {"kind": "telegram", "name": "sai", "token": "a/../b:1", "chat_id": "1"}, expect=400)
    api("POST", f"{al}/channels/{ch['id']}/test", {})
    sig, raw = got.pop()
    assert sig == "sha256=" + hmac.new(ch["secret"].encode(), raw, hashlib.sha256).hexdigest()
    assert ch["secret"] not in json.dumps(api("GET", al))

    admin = Api("staff", "admin@example.com")
    code = f"THU{time.time_ns() % 10**8}"
    admin("PUT", f"/admin/coupons/{code}", {"percent": 20, "max_uses": 1, "engine": "valkey", "enabled": True})
    api("PUT", f"/admin/coupons/{code}", {"percent": 99, "enabled": True}, expect=403)
    quote = {"plan_id": "valkey-starter", "node_count": 1, "cycle_months": 3}
    q0, q = api("POST", f"/projects/{pid}/quote", quote), api("POST", f"/projects/{pid}/quote", {**quote, "coupon": code.lower()})
    assert q["discount_vnd"] == q0["subtotal_vnd"] // 5 and q["subtotal_vnd"] == q0["subtotal_vnd"] - q["discount_vnd"], (q0, q)
    api("POST", f"/projects/{pid}/quote", {**quote, "plan_id": "redis-starter", "coupon": code}, expect=400)
    i = Inst(api, pid, "valkey", cycle_months=3, coupon=code)
    inv = next(v for v in api("GET", f"/projects/{pid}/invoices") if v["instance_id"] == i.id)
    assert (inv["total_vnd"], inv["discount_vnd"]) == (q["total_vnd"], q["discount_vnd"]), inv
    api("POST", f"/projects/{pid}/quote", {**quote, "coupon": code}, expect=400)

    rule = api("POST", al + "/rules", {"metric": "memory", "threshold": 0, "for_minutes": 1, "instance_id": i.id})["id"]
    api("POST", al + "/rules", {"metric": "bay-ba"}, expect=400)
    end = time.time() + 260
    # Project có thể có quy tắc khác đang báo cho instance khác.
    while not (mine := [m for m in (json.loads(g[1]) for g in got) if m["instance_id"] == i.id]):
        assert time.time() < end, api("GET", al)
        time.sleep(2)
    assert mine[0]["event"] == "alert.opened" and "RAM" in mine[0]["text"], mine
    text = api.op.open(urllib.request.Request(f"{BASE}/api/v1/projects/{pid}/metrics", headers={"X-VDB-Realm": "client"})).read().decode()
    assert f'vdb_up{{instance_name="{i.info()["instance"]["name"]}",engine="valkey",node="0",role="primary"}} 1' in text, text
    assert "vdb_memory_bytes{" in text
    api("DELETE", f"{al}/rules/{rule}")
    api("DELETE", f"{al}/channels/{ch['id']}")
    i.delete()

    # Mọi đường dẫn trong đặc tả phải có thật: router trả 404 không có JSON hoặc 405 khi sai.
    spec, nil = api("GET", "/openapi.json"), "00000000-0000-0000-0000-000000000000"
    for path, ms in spec["paths"].items():
        url = path.replace("{pid}", nil).replace("{id}", nil).replace("{sid}", "1").replace("{action}", "restart").replace("{name}", "x").replace("{file}", "x")
        for m in ms:
            req = urllib.request.Request(BASE + "/api/v1" + url, method=m.upper(), data=b"{}" if m in ("post", "put", "patch") else None, headers={"Content-Type": "application/json", "X-VDB-Realm": "client"})
            try:
                with api.op.open(req) as r: assert r.status == 200
            except urllib.error.HTTPError as e:
                body = e.read()
                assert e.code != 405 and b'"error"' in body or e.code == 422, f"{m} {path}: {e.code} {body[:100]}"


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


def mailbox(port, got):
    """Máy chủ SMTP tối giản, giữ lại người nhận và nội dung thư."""
    import socketserver
    class H(socketserver.StreamRequestHandler):
        def handle(self):
            say = lambda t: self.wfile.write(t.encode() + b"\r\n")
            to = []
            say("220 thu")
            while line := self.rfile.readline().decode().strip():
                c = line.upper()
                if c.startswith("DATA"):
                    say("354 ok")
                    raw = b""
                    while (x := self.rfile.readline()) != b".\r\n": raw += x
                    got.append((to, raw))
                    to = []
                elif c.startswith("RCPT"): to.append(line[line.index("<") + 1:-1])
                elif c.startswith("QUIT"): say("221 bye"); return
                say("250 ok")
    socketserver.ThreadingTCPServer.allow_reuse_address = True
    s = socketserver.ThreadingTCPServer(("127.0.0.1", port), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s


def t_quanly(api, pid):
    """Email, nhãn, chi phí, CSV, thông báo, `vdb apply`. Cần VDB_SMTP_URL trỏ tới 127.0.0.1:2525."""
    import email, email.policy
    got = []
    srv = mailbox(2525, got)
    def mail(to, word, timeout=100):
        end = time.time() + timeout
        while time.time() < end:
            for rcpt, raw in list(got):
                m = email.message_from_bytes(raw, policy=email.policy.default)
                if to in rcpt and word in m["subject"]: return m["subject"], m.get_content()
            time.sleep(1)
        raise AssertionError(f"không thấy thư {word} tới {to}: {[(r, email.message_from_bytes(x, policy=email.policy.default)['subject']) for r, x in got]}")
    new = f"moi{time.time_ns()}@example.com"
    api("POST", f"/projects/{pid}/members", {"email": new, "role": "viewer"})
    subject, body = mail(new, "Lời mời", 30)
    assert "khach@example.com" in body and BASE in body, body
    api("POST", f"/projects/{pid}/members", {"email": new, "role": "operator"})
    api("DELETE", f"/projects/{pid}/members/{new}")
    al = f"/projects/{pid}/alerts/channels"
    api("POST", al, {"kind": "email", "name": "la", "email": "nguoila@example.com"}, expect=400)
    ch = api("POST", al, {"kind": "email", "name": "thu", "email": "Khach@example.com"})["id"]
    api("POST", f"{al}/{ch}/test", {})
    mail("khach@example.com", "[vDB]", 30)
    api("DELETE", f"{al}/{ch}")

    admin = Api("staff", "admin@example.com")
    now = lambda d: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + d))
    title = f"Bảo trì {time.time_ns()}"
    api("POST", "/admin/announcements", {"level": "info", "title": title, "ends_at": now(3600)}, expect=403)
    admin("POST", "/admin/announcements", {"level": "info", "title": title, "ends_at": now(-60)}, expect=400)
    a = admin("POST", "/admin/announcements", {"level": "warning", "title": title, "ends_at": now(3600)})["id"]
    b = admin("POST", "/admin/announcements", {"level": "info", "title": title + " sau", "starts_at": now(3600), "ends_at": now(7200)})["id"]
    shown = [x["title"] for x in api("GET", "/announcements")]
    assert title in shown and title + " sau" not in shown, shown
    for x in (a, b): admin("DELETE", f"/admin/announcements/{x}")

    # Khai báo bằng file: tạo, chạy lại không đổi gì, sửa một phần.
    token = api("POST", f"/projects/{pid}/tokens", {"name": "e2e", "role": "operator", "days": 1})
    name, f = f"e2e-apply-{time.time_ns() % 10**9}", f"{TMP}/vdb.yaml"
    env = {**os.environ, "VDB_SERVER": BASE, "VDB_TOKEN": token["token"]}
    def apply(doc, *args, ok=True):
        with open(f, "w") as o: json.dump({"instances": [{"name": name, "engine": "valkey", "plan": "valkey-starter", "region": "HCM-01", **doc}]}, o)
        r = subprocess.run(["target/debug/vdb", "apply", "-f", f, *args], env=env, capture_output=True, text=True, timeout=300)
        assert (r.returncode == 0) == ok, r.stdout + r.stderr
        return r.stdout + r.stderr
    want = {"tags": ["Env:Prod", "nhom:ban-hang"], "allow": ["127.0.0.1"], "params": {"maxmemory-policy": "allkeys-lru"}}
    assert "tạo" in apply(want, "--dry-run") and name not in [i["name"] for i in api("GET", f"/projects/{pid}/instances")]
    apply(want)
    assert "Không có gì thay đổi" in apply(want)
    i = next(i for i in api("GET", f"/projects/{pid}/instances") if i["name"] == name)
    assert i["tags"] == ["env:prod", "nhom:ban-hang"] and i["params"]["maxmemory-policy"] == "allkeys-lru", i
    out = apply({**want, "nodes": 2, "tags": ["env:thu"], "backup": {"keep_days": 3}})
    assert "node" in out and "nhãn" in out, out
    d = api("GET", f"/instances/{i['id']}")
    assert d["instance"]["node_count"] == 2 and d["instance"]["tags"] == ["env:thu"] and d["instance"]["backup_retention_days"] == 3, d["instance"]
    apply({**want, "engine": "redis", "plan": "redis-starter"}, ok=False)
    apply({**want, "sai": 1}, ok=False)

    c = api("GET", f"/projects/{pid}/costs")
    row = next(x for x in c["by_instance"] if x["name"] == name)
    assert c["by_tag"]["env:thu"] >= row["price_vnd"] > 0 and len(c["paid_by_month"]) == 12, c
    inv = next(v for v in api("GET", f"/projects/{pid}/invoices") if v["instance_id"] == i["id"])
    _, body = mail("khach@example.com", f"VDB-{inv['number']}")
    assert "716.940 đ" in body or " đ" in body, body
    api("PATCH", f"/instances/{i['id']}", {"name": "=1+1"})
    raw = lambda p: api.op.open(urllib.request.Request(f"{BASE}/api/v1/projects/{pid}/{p}", headers={"X-VDB-Realm": "client"})).read().decode("utf-8-sig")
    assert f"VDB-{inv['number']}," in raw("invoices.csv") and ",'=1+1," in raw("audit.csv")
    api("DELETE", f"/projects/{pid}/tokens/{token['id']}")
    api("DELETE", f"/instances/{i['id']}")
    srv.shutdown()


def t_pitr(api, pid):
    """Khôi phục PostgreSQL về thời điểm, kể cả sau khi đổi node chính."""
    i = Inst(api, pid, "postgresql", node_count=2, allowed_cidrs=["127.0.0.1"])
    v = Inst(api, pid, "valkey")
    api("PUT", f"/instances/{v.id}/pitr", {"enabled": True}, expect=400)
    v.delete()
    console(i, "CREATE TABLE t (id int primary key, luc timestamptz DEFAULT clock_timestamp())")
    api("POST", f"/instances/{i.id}/users", {"name": "bao_cao", "access": "readonly", "databases": ["defaultdb"]})
    api("PUT", f"/instances/{i.id}/pitr", {"enabled": True})
    i.wait()
    one = lambda x, sql: console(x, sql)["results"][0]["rows"]
    window = lambda: i.info()["pitr"]
    import datetime
    ts = lambda s: datetime.datetime.fromisoformat(s.replace("Z", "+00:00"))
    def until(what, ok, timeout=300):
        end = time.time() + timeout
        while not ok():
            assert time.time() < end, f"chờ {what}: {window()} {i.info()['instance'].get('pitr_error')}"
            time.sleep(2)
    until("bản nền", window)
    i.wait()
    # Đủ dữ liệu để WAL trải qua nhiều file.
    console(i, "INSERT INTO t(id) SELECT generate_series(1, 200000)")
    time.sleep(2)
    first = ts(one(i, "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")[0][0])
    time.sleep(2)
    console(i, "DELETE FROM t")
    i.act("failover")
    api("DELETE", f"/instances/{i.id}/users/bao_cao")
    api("POST", f"/instances/{i.id}/databases", {"name": "moi"})
    console(i, "INSERT INTO t(id) VALUES (7)")
    time.sleep(2)
    second = ts(one(i, "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")[0][0])
    time.sleep(2)
    console(i, "DROP TABLE t")
    until("WAL tới mốc", lambda: ts(window()["until"]) > second)
    point = lambda at, **kw: {"restore_point": {"instance_id": i.id, "at": at.isoformat()}, **kw}
    base = {"name": "x", "engine": "postgresql", "region_id": "HCM-01", "plan_id": "postgresql-starter"}
    api("POST", f"/projects/{pid}/instances", {**base, **point(second + datetime.timedelta(days=1))}, expect=400)
    api("POST", f"/projects/{pid}/instances", {**base, **point(ts("2020-01-01T00:00:00Z"))}, expect=400)
    other = Api("client", "nguoila@example.com")
    api_pid = other("GET", "/me")["projects"][0]["id"]
    other("POST", f"/projects/{api_pid}/instances", {**base, **point(second)}, expect=404)
    a = Inst(api, pid, "postgresql", **point(first, node_count=2))
    assert one(a, "SELECT count(*), pg_is_in_recovery() FROM t") == [["200000", "f"]]
    d = a.info()
    assert d["databases"] == ["defaultdb"] and [u["name"] for u in d["users"]] == ["vdbadmin"], d
    assert a.pw("vdbadmin") != i.pw("vdbadmin")
    run = lambda x, sql, ok=True: client("postgres:17-alpine", f'psql -X -v ON_ERROR_STOP=1 "host=localhost port={x.port()} user=vdbadmin dbname=defaultdb sslmode=verify-full sslrootcert=/ca/ca.pem connect_timeout=8" -Atc "$SQL"', ok, PGPASSWORD=x.pw("vdbadmin"), SQL=sql)
    run(a, "ALTER TABLE t ADD c int; INSERT INTO t VALUES (-1); CREATE TABLE t2 (x int)")
    # User đã xoá ở nguồn vẫn có trong dữ liệu cũ nhưng không đăng nhập được.
    assert run(a, "SELECT rolcanlogin FROM pg_roles WHERE rolname = 'bao_cao'") == "f"
    b = Inst(api, pid, "postgresql", **point(second))
    assert one(b, "SELECT id FROM t") == [["7"]] and b.info()["databases"] == ["defaultdb", "moi"]
    a.delete(); b.delete()
    api("PUT", f"/instances/{i.id}/pitr", {"enabled": False})
    i.wait()
    until("dọn kho", lambda: not window())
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
