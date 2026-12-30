//! Bảng lệnh trên web. Kết nối thẳng tới primary bằng chính user của khách nên quyền do engine quyết định.
//! Dùng driver thay vì psql/redis-cli: các công cụ đó có lệnh thoát ra shell.
use crate::{engines::Cluster, error::*};
use anyhow::{Context, anyhow};
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use sqlx::{Column, Connection, Either, Executor, Row, TypeInfo, ValueRef};
use std::time::Duration;
use vdb_core::Family;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ROWS: usize = 500;
const MAX_CELL: usize = 4096;
const MAX_TOTAL: usize = 2 << 20;

fn cut(s: String) -> String {
    if s.len() <= MAX_CELL { return s; }
    let end = (0..=MAX_CELL).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
    format!("{}…", &s[..end])
}

/// Gom kết quả từng câu lệnh; dòng vượt giới hạn vẫn được đọc hết nhưng không giữ lại, để các câu lệnh sau vẫn chạy.
#[derive(Default)]
struct Sets { done: Vec<Value>, columns: Vec<String>, rows: Vec<Value>, seen: usize, bytes: usize }
impl Sets {
    fn row(&mut self, columns: impl FnOnce() -> Vec<String>, cells: impl FnOnce() -> Vec<Value>) {
        if self.seen == 0 { self.columns = columns(); }
        self.seen += 1;
        if self.rows.len() < MAX_ROWS && self.bytes < MAX_TOTAL {
            let c = cells();
            self.bytes += c.iter().map(|v| v.as_str().map_or(4, str::len)).sum::<usize>();
            self.rows.push(Value::Array(c));
        }
    }
    fn end(&mut self, affected: u64) {
        let (seen, kept) = (std::mem::take(&mut self.seen), self.rows.len());
        self.done.push(json!({"columns": std::mem::take(&mut self.columns), "rows": std::mem::take(&mut self.rows), "affected": affected, "truncated": seen > kept}));
    }
}

/// Lỗi SQL là phản hồi bình thường cho khách, lỗi kết nối là lỗi hệ thống.
fn sql_error(e: sqlx::Error) -> ApiError {
    match e {
        sqlx::Error::Database(d) => bad(d.message().to_string()),
        e => ApiError::Internal(anyhow::Error::from(e).context("bảng lệnh")),
    }
}

macro_rules! run_sql {
    ($opts:expr, $conn:ty, $sql:expr, $cell:expr) => {{
        let mut c = <$conn>::connect_with(&$opts).await.map_err(sql_error)?;
        let mut out = Sets::default();
        {
            let mut s = c.fetch_many(sqlx::raw_sql(sqlx::AssertSqlSafe($sql)));
            while let Some(x) = s.try_next().await.map_err(sql_error)? {
                match x {
                    Either::Left(r) => out.end(r.rows_affected()),
                    Either::Right(r) => out.row(|| r.columns().iter().map(|c| c.name().to_string()).collect(), || (0..r.len()).map(|i| $cell(&r, i)).collect()),
                }
            }
        }
        let _ = c.close().await;
        Ok(json!({"results": out.done}))
    }};
}

pub async fn run(c: &Cluster, user: &str, db: &str, text: &str) -> ApiResult<Value> {
    let pw = &c.users.iter().find(|(u, _)| u.name == user).ok_or(ApiError::NotFound("user"))?.1;
    let p = c.primary()?;
    let (host, port) = (c.host(p)?.address.clone(), c.port(p, "client")?);
    let ca = c.ca.cert_pem.clone().into_bytes();
    let work = async {
        match c.engine().family() {
            Family::Postgres => {
                let o = sqlx::postgres::PgConnectOptions::new_without_pgpass().host(&host).port(port).username(user).password(pw).database(db)
                    .ssl_mode(sqlx::postgres::PgSslMode::VerifyCa).ssl_root_cert_from_pem(ca).application_name("vdb-console").options([("statement_timeout", "30000")]);
                run_sql!(o, sqlx::PgConnection, text.to_string(), |r: &sqlx::postgres::PgRow, i: usize| match r.try_get_raw(i) {
                    Ok(v) if !v.is_null() => v.as_str().map_or(Value::Null, |s| cut(s.into()).into()),
                    _ => Value::Null,
                })
            }
            Family::Mysql => {
                let o = sqlx::mysql::MySqlConnectOptions::new().host(&host).port(port).username(user).password(pw).database(db)
                    .ssl_mode(sqlx::mysql::MySqlSslMode::VerifyCa).ssl_ca_from_pem(ca);
                run_sql!(o, sqlx::MySqlConnection, text.to_string(), |r: &sqlx::mysql::MySqlRow, i: usize| match r.try_get_raw(i) {
                    Ok(v) if !v.is_null() => {
                        let blob = v.type_info().name().contains("BLOB") || v.type_info().name().contains("BINARY");
                        match r.try_get_unchecked::<Vec<u8>, _>(i) {
                            Ok(b) if blob => cut(format!("0x{}", hex::encode(&b[..b.len().min(MAX_CELL / 2)]))).into(),
                            Ok(b) => cut(String::from_utf8_lossy(&b).into_owned()).into(),
                            Err(_) => Value::Null,
                        }
                    }
                    _ => Value::Null,
                })
            }
            Family::Keyvalue => {
                let args = shell_words::split(text).map_err(|_| bad("Dấu nháy chưa đóng"))?;
                let (name, rest) = args.split_first().ok_or_else(|| bad("Nhập một lệnh"))?;
                let info = redis::ConnectionAddr::TcpTls { host, port, insecure: false, tls_params: None };
                let info = redis::IntoConnectionInfo::into_connection_info(info).map_err(|e| anyhow!(e))?
                    .set_redis_settings(redis::RedisConnectionInfo::default().set_username(user).set_password(pw));
                let client = redis::Client::build_with_tls(info, redis::TlsCertificates { client_tls: None, root_cert: Some(ca) }).context("TLS").map_err(ApiError::Internal)?;
                let mut con = client.get_multiplexed_async_connection().await.context("kết nối").map_err(ApiError::Internal)?;
                let v: redis::Value = redis::cmd(name).arg(rest).query_async(&mut con).await.map_err(|e| bad(e.to_string()))?;
                Ok(json!({"value": reply(v, &mut 0)}))
            }
            _ => Err(bad("Engine này chưa có bảng lệnh")),
        }
    };
    tokio::time::timeout(TIMEOUT, work).await.map_err(|_| bad("Lệnh chạy quá 30 giây nên đã bị ngắt"))?
}

fn reply(v: redis::Value, n: &mut usize) -> Value {
    use redis::Value as V;
    *n += 1;
    if *n > MAX_ROWS * 2 { return json!("…"); }
    match v {
        V::Nil => Value::Null,
        V::Int(i) => i.into(),
        V::BulkString(b) => cut(String::from_utf8_lossy(&b).into_owned()).into(),
        V::SimpleString(s) => s.into(),
        V::VerbatimString { text, .. } => cut(text).into(),
        V::Okay => "OK".into(),
        V::Double(d) => d.into(),
        V::Boolean(b) => b.into(),
        V::Array(a) | V::Set(a) => { let left = (MAX_ROWS * 2).saturating_sub(*n) + 1; a.into_iter().take(left).map(|x| reply(x, n)).collect() }
        V::Map(m) => m.into_iter().take(MAX_ROWS).map(|(k, v)| json!([reply(k, n), reply(v, n)])).collect(),
        other => format!("{other:?}").into(),
    }
}
