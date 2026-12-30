//! `vdb`: quản lý HiTechCloud vDB từ dòng lệnh bằng API token của project.
mod apply;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::{IsTerminal, Read}, path::PathBuf, process::Command, thread::sleep, time::{Duration, Instant}};

const DEFAULT_SERVER: &str = "https://vdb.hitechcloud.vn";

#[derive(Parser)]
#[command(name = "vdb", version, about = "Quản lý HiTechCloud vDB")]
struct Cli {
    /// Địa chỉ máy chủ, thay cho giá trị lưu khi đăng nhập
    #[arg(long, global = true, env = "VDB_SERVER")]
    server: Option<String>,
    /// In JSON thay vì bảng
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Lưu API token, đọc từ VDB_TOKEN hoặc stdin
    Login,
    /// Xoá token đã lưu
    Logout,
    /// Các engine, phiên bản và gói đang bán
    Plans { engine: Option<String> },
    /// Danh sách instance
    #[command(alias = "ls")]
    List,
    /// Chi tiết một instance
    Get { instance: String },
    /// Tạo instance và đợi sẵn sàng
    Create {
        name: String,
        #[arg(long)]
        engine: String,
        #[arg(long)]
        plan: String,
        #[arg(long)]
        region: String,
        #[arg(long)]
        version: Option<String>,
        #[arg(long, default_value_t = 1)]
        nodes: i32,
        /// Chu kỳ thanh toán, tháng
        #[arg(long, default_value_t = 1)]
        cycle: i32,
        /// IP hoặc CIDR được phép kết nối, lặp lại được
        #[arg(long)]
        allow: Vec<String>,
        /// Tham số dạng tên=giá-trị, lặp lại được
        #[arg(long = "param", value_parser = pair)]
        params: Vec<(String, String)>,
        /// Khôi phục từ bản sao lưu
        #[arg(long)]
        from_backup: Option<String>,
        /// Dựng từ dữ liệu của một instance PostgreSQL khác đã bật PITR, kèm --at
        #[arg(long, requires = "at", conflicts_with = "from_backup")]
        from_instance: Option<String>,
        /// Thời điểm cần khôi phục, ví dụ 2027-01-31T08:30:00+07:00
        #[arg(long, requires = "from_instance")]
        at: Option<String>,
        /// Nhãn, lặp lại được
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Mã giảm giá
        #[arg(long)]
        coupon: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    /// Tạo hoặc sửa các instance cho khớp file YAML; không bao giờ xoá
    Apply {
        /// File khai báo, hoặc - để đọc từ stdin
        #[arg(short, long)]
        file: PathBuf,
        /// Chỉ in các thay đổi sẽ làm
        #[arg(long)]
        dry_run: bool,
    },
    /// Bật hoặc tắt khôi phục về thời điểm bất kỳ (PostgreSQL)
    Pitr {
        instance: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Xoá instance và toàn bộ dữ liệu
    Delete {
        instance: String,
        /// Gõ lại tên instance để xác nhận
        #[arg(long)]
        confirm: String,
    },
    Restart { instance: String },
    Stop { instance: String },
    Start { instance: String },
    /// Chuyển primary sang replica
    Failover { instance: String },
    /// Đổi gói và/hoặc số node
    Scale {
        instance: String,
        #[arg(long)]
        plan: Option<String>,
        #[arg(long)]
        nodes: Option<i32>,
    },
    /// Đặt lại danh sách IP được phép (không ghi IP nào là chặn tất cả)
    Allow { instance: String, cidrs: Vec<String> },
    /// Đổi tham số; giá trị rỗng để về mặc định
    Set {
        instance: String,
        #[arg(value_parser = pair, required = true)]
        params: Vec<(String, String)>,
    },
    /// Mở client (psql, mysql, redis-cli…) có xác minh TLS
    Connect {
        instance: String,
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        db: Option<String>,
        /// Kết nối vào replica chỉ đọc
        #[arg(long)]
        read_only: bool,
        /// Tham số chuyển thẳng cho client, sau dấu --
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Lưu chứng thư CA
    Ca {
        #[arg(default_value = "hitechcloud-vdb-ca.pem")]
        file: PathBuf,
    },
    /// In mật khẩu của user
    Password { instance: String, user: Option<String> },
    #[command(subcommand)]
    User(UserCmd),
    #[command(subcommand)]
    Db(DbCmd),
    #[command(subcommand)]
    Topic(TopicCmd),
    #[command(subcommand)]
    Backup(BackupCmd),
    /// Chạy SQL hoặc một lệnh Redis qua API, không cần client; đọc từ stdin khi bỏ trống câu lệnh
    Query {
        instance: String,
        query: Option<String>,
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        db: Option<String>,
    },
    /// Phiên đang mở, truy vấn chậm, consumer group hoặc index
    Insights { instance: String },
    /// Gợi ý tối ưu
    Advice { instance: String },
    /// Nâng phiên bản engine tại chỗ
    Upgrade { instance: String, version: String },
    /// Chép một database từ máy chủ ngoài; mật khẩu nguồn đọc từ VDB_SOURCE_PASSWORD
    Import {
        instance: String,
        #[arg(long)]
        host: String,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        user: String,
        #[arg(long)]
        db: String,
        /// Database đích
        #[arg(long, default_value = "defaultdb")]
        target: String,
        /// Nguồn không có TLS
        #[arg(long)]
        no_tls: bool,
    },
    /// Ngắt một phiên
    Kill { instance: String, session: u64 },
    /// Log của engine
    Logs {
        instance: String,
        #[arg(long, default_value_t = 0)]
        node: i32,
    },
}
/// Quản lý user trong instance
#[derive(Subcommand)]
enum UserCmd {
    Create {
        instance: String,
        name: String,
        /// admin, readwrite, readonly, writeonly (Kafka)
        #[arg(long, default_value = "readwrite")]
        access: String,
        #[arg(long)]
        db: Vec<String>,
    },
    ResetPassword { instance: String, name: String },
    Delete { instance: String, name: String },
}
/// Quản lý database
#[derive(Subcommand)]
enum DbCmd {
    Create { instance: String, name: String },
    Delete {
        instance: String,
        name: String,
        #[arg(long)]
        confirm: String,
    },
}
/// Quản lý topic Kafka
#[derive(Subcommand)]
enum TopicCmd {
    List { instance: String },
    Create {
        instance: String,
        name: String,
        #[arg(long, default_value_t = 3)]
        partitions: i32,
        #[arg(long, default_value_t = 168)]
        retention_hours: i64,
    },
    Delete {
        instance: String,
        name: String,
        #[arg(long)]
        confirm: String,
    },
}
/// Sao lưu
#[derive(Subcommand)]
enum BackupCmd {
    List,
    Create { instance: String },
    Delete { id: String },
    /// Tải các file của bản sao lưu
    Download {
        id: String,
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
}

fn pair(s: &str) -> Result<(String, String), String> {
    s.split_once('=').map(|(k, v)| (k.into(), v.into())).ok_or_else(|| "cần dạng tên=giá-trị".into())
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn config_path() -> Result<PathBuf> {
    Ok(dirs::config_dir().context("không xác định được thư mục cấu hình")?.join("hitechcloud-vdb/config.json"))
}
fn save_config(v: &Value) -> Result<()> {
    let p = config_path()?;
    fs::create_dir_all(p.parent().context("đường dẫn cấu hình")?)?;
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(p)?, v.to_string().as_bytes())?;
    Ok(())
}

struct Api { http: Client, server: String, token: String, project: String }
impl Api {
    fn new(server: String, token: String) -> Result<Self> {
        let http = Client::builder().timeout(Duration::from_secs(120)).build()?;
        let mut a = Api { http, server: server.trim_end_matches('/').into(), token, project: String::new() };
        let me = a.get("/me")?;
        a.project = s(me["projects"].get(0).context("token không thuộc project nào")?, "id").into();
        Ok(a)
    }
    fn call(&self, m: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut r = self.http.request(m, format!("{}/api/v1{path}", self.server)).bearer_auth(&self.token);
        if let Some(b) = body { r = r.json(&b); }
        let r = r.send().context("không kết nối được máy chủ")?;
        let status = r.status();
        let v: Value = r.json().unwrap_or(Value::Null);
        if !status.is_success() {
            let m = s(&v, "message");
            bail!("{}", if m.is_empty() { format!("máy chủ trả mã {status}") } else { m.into() });
        }
        Ok(v)
    }
    fn get(&self, p: &str) -> Result<Value> { self.call(Method::GET, p, None) }
    fn post(&self, p: &str, b: Value) -> Result<Value> { self.call(Method::POST, p, Some(b)) }
    fn delete(&self, p: &str) -> Result<Value> { self.call(Method::DELETE, p, None) }

    /// Nhận tên hoặc ID.
    fn find(&self, key: &str) -> Result<String> {
        let list = self.get(&format!("/projects/{}/instances", self.project))?;
        list.as_array().into_iter().flatten().find(|i| s(i, "id") == key || s(i, "name") == key).map(|i| s(i, "id").to_string())
            .with_context(|| format!("không có instance {key}"))
    }
    fn wait(&self, id: &str) -> Result<Value> {
        let start = Instant::now();
        let mut last = String::new();
        loop {
            let d = self.get(&format!("/instances/{id}"))?;
            let busy = matches!(s(&d["operation"], "status"), "queued" | "running");
            match s(&d["instance"], "state") {
                "awaiting_payment" => {
                    eprintln!("Instance được tạo sau khi hoá đơn đầu tiên được thanh toán.");
                    return Ok(d);
                }
                "error" => bail!("thao tác thất bại: {}", s(&d["operation"], "error")),
                _ if !busy => return Ok(d),
                _ => {}
            }
            let step = s(&d["operation"], "step");
            if step != last && !step.is_empty() {
                eprintln!("{step}…");
                last = step.into();
            }
            if start.elapsed() > Duration::from_secs(1800) { bail!("quá 30 phút, xem lại bằng `vdb get`"); }
            sleep(Duration::from_secs(2));
        }
    }
    fn act(&self, key: &str, action: &str) -> Result<()> {
        let id = self.find(key)?;
        self.post(&format!("/instances/{id}/actions/{action}"), json!({}))?;
        self.wait(&id)?;
        done()
    }
}

fn done() -> Result<()> {
    eprintln!("Xong.");
    Ok(())
}
fn confirm(name: &str, typed: &str) -> Result<()> {
    if name == typed { Ok(()) } else { bail!("--confirm phải đúng bằng \"{name}\"") }
}
fn table(head: &[&str], rows: Vec<Vec<String>>) {
    let w: Vec<usize> = head.iter().enumerate().map(|(i, h)| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0).max(h.chars().count())).collect();
    let line = |r: Vec<&str>| r.iter().zip(&w).map(|(c, w)| format!("{c:<w$}")).collect::<Vec<_>>().join("  ").trim_end().to_string();
    println!("{}", line(head.to_vec()));
    for r in &rows { println!("{}", line(r.iter().map(String::as_str).collect())); }
}
fn t(v: &Value) -> String {
    match v { Value::String(s) => s.clone(), Value::Null => "–".into(), v => v.to_string() }
}

/// Lệnh client và biến môi trường mang mật khẩu, để mật khẩu không lộ trong danh sách tiến trình.
fn client(engine: &str, host: &str, port: &str, user: &str, pw: &str, db: &str, ca: &str) -> Result<Command> {
    let mut c;
    match engine {
        "postgresql" => {
            c = Command::new("psql");
            c.arg(format!("host={host} port={port} user={user} dbname={db} sslmode=verify-full sslrootcert='{}'", ca.replace('\\', "\\\\").replace('\'', "\\'"))).env("PGPASSWORD", pw);
        }
        "mysql" => {
            c = Command::new("mysql");
            c.args(["-h", host, "-P", port, "-u", user, "--protocol=TCP", "--ssl-mode=VERIFY_IDENTITY", &format!("--ssl-ca={ca}"), db]).env("MYSQL_PWD", pw);
        }
        "mariadb" => {
            c = Command::new("mariadb");
            c.args(["-h", host, "-P", port, "-u", user, "--protocol=TCP", "--ssl-verify-server-cert", &format!("--ssl-ca={ca}"), db]).env("MYSQL_PWD", pw);
        }
        "redis" | "valkey" => {
            c = Command::new(format!("{engine}-cli"));
            c.args(["-h", host, "-p", port, "--tls", "--cacert", ca, "--user", user]).env("REDISCLI_AUTH", pw).env("VALKEYCLI_AUTH", pw);
        }
        e => bail!("{e} không có client dòng lệnh tương tác; xem địa chỉ bằng `vdb get`"),
    }
    Ok(c)
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("Lỗi: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let saved: Value = fs::read_to_string(config_path()?).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let server = cli.server.clone().or_else(|| saved["server"].as_str().map(Into::into)).unwrap_or_else(|| DEFAULT_SERVER.into());
    let env_token = std::env::var("VDB_TOKEN").ok().filter(|t| !t.is_empty());
    match cli.cmd {
        Cmd::Login => {
            let token = match env_token {
                Some(t) => t,
                None => {
                    if std::io::stdin().is_terminal() { eprintln!("Dán API token rồi nhấn Enter, Ctrl+D:"); }
                    let mut b = String::new();
                    std::io::stdin().read_to_string(&mut b)?;
                    b.trim().into()
                }
            };
            Api::new(server.clone(), token.clone())?;
            save_config(&json!({"server": server, "token": token}))?;
            return done();
        }
        Cmd::Logout => {
            let p = config_path()?;
            if p.exists() { fs::remove_file(p)?; }
            return done();
        }
        _ => {}
    }
    let token = env_token.or_else(|| saved["token"].as_str().map(Into::into)).context("chưa đăng nhập; tạo API token ở trang quản lý rồi chạy `vdb login`")?;
    let a = Api::new(server, token)?;
    let show = |v: &Value, f: &dyn Fn(&Value)| -> Result<()> {
        if cli.json { println!("{}", serde_json::to_string_pretty(v)?) } else { f(v) }
        Ok(())
    };
    let rows = |v: &Value, f: &dyn Fn(&Value) -> Vec<String>| v.as_array().into_iter().flatten().map(f).collect::<Vec<_>>();
    match cli.cmd {
        Cmd::Login | Cmd::Logout => unreachable!(),
        Cmd::Plans { engine } => {
            let c = a.get("/catalog")?;
            show(&c, &|c| {
                for e in c["engines"].as_array().into_iter().flatten().filter(|e| engine.as_deref().is_none_or(|x| x == s(e, "id"))) {
                    println!("{} ({}), phiên bản {}", s(e, "name"), s(e, "id"), rows(&e["versions"], &|v| vec![t(&v["version"])]).concat().join(", "));
                    let plans: Vec<_> = c["plans"].as_array().into_iter().flatten().filter(|p| p["engine"] == e["id"])
                        .map(|p| vec![t(&p["id"]), format!("{} vCPU", p["vcpu"]), format!("{} MB", p["ram_mb"]), format!("{} GB", p["storage_gb"]), format!("{} đ/tháng", p["price_vnd"])]).collect();
                    table(&["GÓI", "CPU", "RAM", "ĐĨA", "GIÁ MỖI NODE"], plans);
                    println!();
                }
                println!("Vùng: {}", c["regions"].as_array().into_iter().flatten().filter(|r| r["enabled"] == true).map(|r| s(r, "id")).collect::<Vec<_>>().join(", "));
            })
        }
        Cmd::List => {
            let v = a.get(&format!("/projects/{}/instances", a.project))?;
            show(&v, &|v| table(&["TÊN", "ENGINE", "TRẠNG THÁI", "NODE", "GÓI", "VÙNG"], rows(v, &|i| vec![t(&i["name"]), format!("{} {}", s(i, "engine"), s(i, "version")), t(&i["state"]), format!("{}/{}", i["healthy_members"], i["node_count"]), t(&i["plan_id"]), t(&i["region_id"])])))
        }
        Cmd::Get { instance } => {
            let v = a.get(&format!("/instances/{}", a.find(&instance)?))?;
            show(&v, &|v| {
                let i = &v["instance"];
                println!("{}  {} {}  {}", s(i, "name"), s(i, "engine"), s(i, "version"), s(i, "state"));
                println!("ID: {}\nGói: {}, {} node, {} đ/tháng", s(i, "id"), s(i, "plan_id"), i["node_count"], i["price_vnd"]);
                println!("IP được phép: {}", rows(&i["allowed_cidrs"], &|c| vec![t(c)]).concat().join(", "));
                if v["pitr"].is_object() { println!("Khôi phục được từ {} đến {}", s(&v["pitr"], "from"), s(&v["pitr"], "until")); }
                for e in v["endpoints"].as_array().into_iter().flatten() { println!("{:<5} {}:{}", s(e, "kind"), s(v, "host"), e["public_port"]); }
                println!();
                table(&["USER", "QUYỀN", "DATABASE"], rows(&v["users"], &|u| vec![t(&u["name"]), t(&u["access"]), rows(&u["databases"], &|d| vec![t(d)]).concat().join(", ")]));
            })
        }
        Cmd::Create { name, engine, plan, region, version, nodes, cycle, allow, params, from_backup, from_instance, at, tags, coupon, no_wait } => {
            let point = from_instance.map(|i| Ok::<_, anyhow::Error>(json!({"instance_id": a.find(&i)?, "at": at}))).transpose()?;
            let r = a.post(&format!("/projects/{}/instances", a.project), json!({"name": name, "engine": engine, "plan_id": plan, "region_id": region, "version": version, "node_count": nodes,
                "cycle_months": cycle, "allowed_cidrs": allow, "params": params.into_iter().collect::<BTreeMap<_, _>>(), "restore_backup_id": from_backup, "restore_point": point, "tags": tags, "coupon": coupon}))?;
            if !no_wait { a.wait(s(&r, "id"))?; }
            show(&r, &|r| println!("{}", s(r, "id")))
        }
        Cmd::Apply { file, dry_run } => {
            let mut text = String::new();
            if file.as_os_str() == "-" { std::io::stdin().read_to_string(&mut text)?; } else { text = fs::read_to_string(&file).with_context(|| format!("không đọc được {}", file.display()))?; }
            apply::apply(&a, &text, dry_run)
        }
        Cmd::Pitr { instance, state } => {
            let id = a.find(&instance)?;
            a.call(Method::PUT, &format!("/instances/{id}/pitr"), Some(json!({"enabled": state == "on"})))?;
            a.wait(&id)?;
            done()
        }
        Cmd::Delete { instance, confirm: c } => {
            let id = a.find(&instance)?;
            confirm(&instance, &c)?;
            a.delete(&format!("/instances/{id}"))?;
            done()
        }
        Cmd::Restart { instance } => a.act(&instance, "restart"),
        Cmd::Stop { instance } => a.act(&instance, "stop"),
        Cmd::Start { instance } => a.act(&instance, "start"),
        Cmd::Failover { instance } => a.act(&instance, "failover"),
        Cmd::Scale { instance, plan, nodes } => {
            if plan.is_none() && nodes.is_none() { bail!("cần --plan hoặc --nodes"); }
            let id = a.find(&instance)?;
            if let Some(p) = plan {
                a.call(Method::PUT, &format!("/instances/{id}/plan"), Some(json!({"plan_id": p})))?;
                a.wait(&id)?;
            }
            if let Some(n) = nodes {
                a.call(Method::PUT, &format!("/instances/{id}/nodes"), Some(json!({"node_count": n})))?;
                a.wait(&id)?;
            }
            done()
        }
        Cmd::Allow { instance, cidrs } => {
            a.call(Method::PATCH, &format!("/instances/{}", a.find(&instance)?), Some(json!({"allowed_cidrs": cidrs})))?;
            done()
        }
        Cmd::Set { instance, params } => {
            let id = a.find(&instance)?;
            let mut p = a.get(&format!("/instances/{id}"))?["instance"]["params"].take();
            let map = p.as_object_mut().context("máy chủ trả dữ liệu lạ")?;
            for (k, v) in params {
                if v.is_empty() { map.remove(&k); } else { map.insert(k, v.into()); }
            }
            a.call(Method::PUT, &format!("/instances/{id}/params"), Some(p))?;
            a.wait(&id)?;
            done()
        }
        Cmd::Connect { instance, user, db, read_only, args } => {
            let id = a.find(&instance)?;
            let d = a.get(&format!("/instances/{id}"))?;
            let want = if read_only { "ro" } else { "rw" };
            let e = d["endpoints"].as_array().into_iter().flatten().find(|e| s(e, "kind") == want).context("instance chưa có địa chỉ loại này")?;
            let user = user.or_else(|| d["users"].as_array()?.iter().find(|u| u["is_primary"] == true)?["name"].as_str().map(Into::into)).context("không có user")?;
            let db = db.unwrap_or_else(|| t(&d["databases"][0]));
            let pw = a.get(&format!("/instances/{id}/users/{user}/password"))?;
            let ca = config_path()?.with_file_name("ca.pem");
            fs::create_dir_all(ca.parent().context("đường dẫn")?)?;
            fs::write(&ca, a.http.get(format!("{}/api/v1/ca.pem", a.server)).send()?.error_for_status()?.bytes()?)?;
            let engine = s(&d["instance"], "engine");
            let mut c = client(engine, s(&d, "host"), &e["public_port"].to_string(), &user, s(&pw, "password"), &db, &ca.to_string_lossy())?;
            c.args(args);
            let st = c.status().with_context(|| format!("không chạy được {}, hãy cài client này", c.get_program().to_string_lossy()))?;
            std::process::exit(st.code().unwrap_or(1));
        }
        Cmd::Ca { file } => {
            fs::write(&file, a.http.get(format!("{}/api/v1/ca.pem", a.server)).send()?.error_for_status()?.bytes()?)?;
            println!("{}", file.display());
            Ok(())
        }
        Cmd::Password { instance, user } => {
            let id = a.find(&instance)?;
            let user = match user { Some(u) => u, None => {
                let d = a.get(&format!("/instances/{id}"))?;
                d["users"].as_array().into_iter().flatten().find(|u| u["is_primary"] == true).map(|u| t(&u["name"])).context("không có user")?
            } };
            println!("{}", s(&a.get(&format!("/instances/{id}/users/{user}/password"))?, "password"));
            Ok(())
        }
        Cmd::User(c) => match c {
            UserCmd::Create { instance, name, access, db } => {
                let r = a.post(&format!("/instances/{}/users", a.find(&instance)?), json!({"name": name, "access": access, "databases": db}))?;
                show(&r, &|r| println!("{}", s(r, "password")))
            }
            UserCmd::ResetPassword { instance, name } => {
                let r = a.post(&format!("/instances/{}/users/{name}/password", a.find(&instance)?), json!({}))?;
                show(&r, &|r| println!("{}", s(r, "password")))
            }
            UserCmd::Delete { instance, name } => { a.delete(&format!("/instances/{}/users/{name}", a.find(&instance)?))?; done() }
        },
        Cmd::Db(c) => match c {
            DbCmd::Create { instance, name } => { a.post(&format!("/instances/{}/databases", a.find(&instance)?), json!({"name": name}))?; done() }
            DbCmd::Delete { instance, name, confirm: c } => {
                confirm(&name, &c)?;
                a.delete(&format!("/instances/{}/databases/{name}", a.find(&instance)?))?;
                done()
            }
        },
        Cmd::Topic(c) => match c {
            TopicCmd::List { instance } => {
                let v = a.get(&format!("/instances/{}/topics", a.find(&instance)?))?;
                show(&v, &|v| table(&["TOPIC", "PARTITION", "BẢN SAO"], rows(v, &|x| vec![t(&x["name"]), t(&x["partitions"]), t(&x["replication"])])))
            }
            TopicCmd::Create { instance, name, partitions, retention_hours } => {
                a.post(&format!("/instances/{}/topics", a.find(&instance)?), json!({"name": name, "partitions": partitions, "retention_hours": retention_hours}))?;
                done()
            }
            TopicCmd::Delete { instance, name, confirm: c } => {
                confirm(&name, &c)?;
                a.delete(&format!("/instances/{}/topics/{name}", a.find(&instance)?))?;
                done()
            }
        },
        Cmd::Backup(c) => match c {
            BackupCmd::List => {
                let v = a.get(&format!("/projects/{}/backups", a.project))?;
                show(&v, &|v| table(&["ID", "INSTANCE", "ENGINE", "TRẠNG THÁI", "BYTE", "TẠO LÚC"], rows(v, &|b| vec![t(&b["id"]), t(&b["instance_name"]), t(&b["engine"]), t(&b["state"]), t(&b["size_bytes"]), t(&b["created_at"])])))
            }
            BackupCmd::Create { instance } => {
                let id = a.find(&instance)?;
                let b = a.post(&format!("/instances/{id}/backups"), json!({}))?;
                a.wait(&id)?;
                println!("{}", s(&b, "id"));
                Ok(())
            }
            BackupCmd::Download { id, dir } => {
                let list = a.get(&format!("/projects/{}/backups", a.project))?;
                let b = list.as_array().into_iter().flatten().find(|b| s(b, "id") == id).context("không có bản sao lưu này")?;
                fs::create_dir_all(&dir)?;
                for f in b["objects"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    // Tên file do máy chủ gửi nên chỉ lấy phần tên, không theo đường dẫn.
                    let out = dir.join(PathBuf::from(f).file_name().context("tên file")?);
                    let mut r = Client::builder().timeout(None).build()?.get(format!("{}/api/v1/backups/{id}/files/{f}", a.server)).bearer_auth(&a.token).send()?.error_for_status()?;
                    let mut o = fs::File::create_new(&out).with_context(|| format!("không tạo được {}", out.display()))?;
                    std::io::copy(&mut r, &mut o)?;
                    println!("{}", out.display());
                }
                Ok(())
            }
            BackupCmd::Delete { id } => { a.delete(&format!("/backups/{id}"))?; done() }
        },
        Cmd::Query { instance, query, user, db } => {
            let query = match query { Some(q) => q, None => { let mut b = String::new(); std::io::stdin().read_to_string(&mut b)?; b } };
            let v = a.post(&format!("/instances/{}/query", a.find(&instance)?), json!({"query": query, "user": user, "database": db}))?;
            show(&v, &|v| match v["results"].as_array() {
                Some(sets) => for r in sets {
                    let cols: Vec<&str> = r["columns"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    if cols.is_empty() { println!("{} dòng thay đổi", r["affected"]); continue; }
                    table(&cols, rows(&r["rows"], &|x| x.as_array().into_iter().flatten().map(t).collect()));
                    if r["truncated"] == true { eprintln!("(còn nữa, chỉ hiện các dòng đầu)"); }
                },
                None => match &v["value"] { Value::String(x) => println!("{x}"), x => println!("{x:#}") },
            })
        }
        Cmd::Insights { instance } => {
            let v = a.get(&format!("/instances/{}/insights", a.find(&instance)?))?;
            show(&v, &|v| {
                if v["sessions"].is_array() {
                    table(&["PHIÊN", "USER", "DATABASE", "TRẠNG THÁI", "GIÂY", "CÂU LỆNH"], rows(&v["sessions"], &|x| ["id", "user", "database", "state", "seconds", "query"].iter().map(|k| t(&x[*k])).collect()));
                    println!();
                    table(&["LẦN", "TB (MS)", "TỔNG (MS)", "CÂU LỆNH"], rows(&v["queries"], &|x| ["calls", "mean_ms", "total_ms", "query"].iter().map(|k| t(&x[*k])).collect()));
                }
                if v["groups"].is_array() { table(&["GROUP", "TOPIC", "PARTITION", "CÒN CHẬM"], rows(&v["groups"], &|x| ["group", "topic", "partitions", "lag"].iter().map(|k| t(&x[*k])).collect())); }
                if v["indices"].is_array() { table(&["INDEX", "TÌNH TRẠNG", "TÀI LIỆU", "BYTE"], rows(&v["indices"], &|x| ["index", "health", "docs.count", "store.size"].iter().map(|k| t(&x[*k])).collect())); }
            })
        }
        Cmd::Advice { instance } => {
            let v = a.get(&format!("/instances/{}/advice", a.find(&instance)?))?;
            show(&v, &|v| for x in v.as_array().into_iter().flatten() {
                println!("{} {}\n    {}", if s(x, "level") == "canh_bao" { "[nên xử lý]" } else { "[gợi ý]" }, s(x, "title"), s(x, "detail"));
            })
        }
        Cmd::Upgrade { instance, version } => {
            let id = a.find(&instance)?;
            a.call(Method::PUT, &format!("/instances/{id}/version"), Some(json!({"version": version})))?;
            a.wait(&id)?;
            done()
        }
        Cmd::Import { instance, host, port, user, db, target, no_tls } => {
            let id = a.find(&instance)?;
            let password = std::env::var("VDB_SOURCE_PASSWORD").context("đặt VDB_SOURCE_PASSWORD là mật khẩu của nguồn")?;
            a.post(&format!("/instances/{id}/import"), json!({"host": host, "port": port, "user": user, "password": password, "database": db, "target": target, "tls": !no_tls}))?;
            let d = a.wait(&id)?;
            if s(&d["operation"], "status") == "failed" { bail!("{}", s(&d["operation"], "error")); }
            done()
        }
        Cmd::Kill { instance, session } => { a.delete(&format!("/instances/{}/sessions/{session}", a.find(&instance)?))?; done() }
        Cmd::Logs { instance, node } => {
            println!("{}", s(&a.get(&format!("/instances/{}/logs?node={node}", a.find(&instance)?))?, "text"));
            Ok(())
        }
    }
}
