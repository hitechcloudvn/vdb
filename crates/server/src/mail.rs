//! Gửi email qua SMTP. Thư nằm trong hàng đợi ở DB nên không mất khi máy chủ thư tạm hỏng.
use crate::{App, Shared, config::Config};
use anyhow::{Context, Result};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::{Mailbox, header::ContentType}};
use sqlx::PgExecutor;
use std::time::Duration;
use uuid::Uuid;

pub struct Smtp { transport: AsyncSmtpTransport<Tokio1Executor>, from: Mailbox }

pub fn connect(cfg: &Config) -> Result<Option<Smtp>> {
    let Some(url) = &cfg.smtp_url else { return Ok(None) };
    let from = cfg.mail_from.parse().context("VDB_MAIL_FROM phải là địa chỉ email")?;
    // Không in URL trong lỗi vì có mật khẩu.
    let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(url).map_err(|_| anyhow::anyhow!("VDB_SMTP_URL không hợp lệ"))?.timeout(Some(Duration::from_secs(20))).build();
    Ok(Some(Smtp { transport, from }))
}

/// Xếp thư vào hàng đợi; bỏ qua khi chưa cấu hình SMTP.
pub async fn queue(app: &App, db: impl PgExecutor<'_>, to: &str, subject: &str, body: &str) -> sqlx::Result<()> {
    if app.smtp.is_none() { return Ok(()); }
    sqlx::query("INSERT INTO mails (recipient, subject, body) VALUES ($1,$2,$3)").bind(to).bind(subject).bind(body).execute(db).await?;
    Ok(())
}

pub async fn run(app: Shared) -> Result<()> {
    let Some(smtp) = &app.smtp else { return std::future::pending().await };
    type Row = (i64, String, String, String, i32);
    loop {
        // Đặt giờ thử lại ngay lúc nhận để tiến trình khác không gửi trùng: 1, 2, 4… phút.
        let due: sqlx::Result<Vec<Row>> = sqlx::query_as(
            "UPDATE mails SET attempts = attempts + 1, next_at = now() + make_interval(mins => 1 << attempts)
             WHERE id IN (SELECT id FROM mails WHERE next_at <= now() ORDER BY id LIMIT 20 FOR UPDATE SKIP LOCKED) RETURNING id, recipient, subject, body, attempts").fetch_all(&app.db).await;
        for (id, to, subject, body, attempts) in due.unwrap_or_else(|e| { tracing::error!("đọc hàng đợi thư: {e}"); vec![] }) {
            let r = send(smtp, &to, &subject, body).await;
            if let Err(e) = &r { tracing::warn!(mail = id, attempts, "gửi thư: {e:#}"); }
            if (r.is_ok() || attempts >= 8) && let Err(e) = sqlx::query("DELETE FROM mails WHERE id = $1").bind(id).execute(&app.db).await {
                tracing::error!(mail = id, "xoá thư đã gửi: {e}");
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn send(s: &Smtp, to: &str, subject: &str, body: String) -> Result<()> {
    let m = Message::builder().from(s.from.clone()).to(to.parse().context("địa chỉ nhận")?).subject(subject).header(ContentType::TEXT_PLAIN).body(body)?;
    s.transport.send(m).await?;
    Ok(())
}

fn money(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) { out.push('.'); }
        out.push(c);
    }
    out + " đ"
}

/// Báo hoá đơn mới và nhắc một ngày trước hạn cho chủ sở hữu project.
pub async fn invoices(app: &App) -> Result<()> {
    if app.smtp.is_none() { return Ok(()); }
    for (column, due, title) in [
        ("mailed_at", "created_at > now() - interval '1 day'", "Hoá đơn"),
        ("reminded_at", "due_at BETWEEN now() - interval '3 days' AND now() + interval '1 day' AND created_at < now() - interval '1 day'", "Nhắc thanh toán hoá đơn"),
    ] {
        let mut tx = app.db.begin().await?;
        let rows: Vec<(i64, Uuid, String, i64, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "UPDATE invoices SET {column} = now() WHERE status = 'unpaid' AND {column} IS NULL AND {due} RETURNING number, project_id, description, total_vnd, due_at"))).fetch_all(&mut *tx).await?;
        for (number, project, desc, total, due) in rows {
            let owners: Vec<String> = sqlx::query_scalar("SELECT u.email FROM project_members m JOIN users u ON u.id = m.user_id WHERE m.project_id = $1 AND m.role = 'owner' AND NOT u.disabled").bind(project).fetch_all(&mut *tx).await?;
            let due = due.with_timezone(&chrono::FixedOffset::east_opt(7 * 3600).context("múi giờ")?).format("%d/%m/%Y");
            for to in owners {
                queue(app, &mut *tx, &to, &format!("{title} VDB-{number}"), &format!(
                    "Hoá đơn VDB-{number}\n\nNội dung: {desc}\nTổng gồm VAT: {}\nHạn trả: {due}\n\nXem hoá đơn: {}/hoa-don\n\nHiTechCloud vDB", money(total), app.cfg.public_url)).await?;
            }
        }
        tx.commit().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn money() {
        assert_eq!(super::money(716_940), "716.940 đ");
        assert_eq!(super::money(1_000_000), "1.000.000 đ");
        assert_eq!(super::money(5), "5 đ");
    }
}
