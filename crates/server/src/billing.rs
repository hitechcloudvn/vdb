//! Hoá đơn theo chu kỳ trả trước. Tiền là số nguyên VND, chưa gồm VAT ở `subtotal`.
use crate::{App, error::*, models::*, ops};
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Months, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;
use vdb_core::state;

pub const CYCLES: [i32; 9] = [1, 3, 6, 9, 12, 24, 36, 48, 60];

fn vat(subtotal: i64, percent: i64) -> i64 {
    (subtotal * percent + 50) / 100
}

/// Phần chênh lệch cho thời gian còn lại của kỳ đã trả tiền; hạ gói không hoàn tiền.
fn prorate(old: i64, new: i64, now: DateTime<Utc>, period_end: DateTime<Utc>) -> i64 {
    let left = (period_end - now).num_seconds().max(0);
    // Giá theo tháng, quy ước 30 ngày.
    ((new - old).max(0) as i128 * i128::from(left) / (30 * 86400)) as i64
}

pub struct Total { pub subtotal: i64, pub discount: i64, pub vat: i64 }
pub fn total(list: i64, percent: i64, vat_percent: i64) -> Total {
    let discount = list * percent / 100;
    Total { subtotal: list - discount, discount, vat: vat(list - discount, vat_percent) }
}

/// Phần trăm giảm nếu mã còn dùng được cho project và engine này.
pub async fn check_coupon(tx: &mut PgConnection, code: &str, project: Uuid, engine: &str) -> ApiResult<i64> {
    let p: Option<i32> = sqlx::query_scalar(
        "SELECT percent FROM coupons c WHERE code = upper($1) AND enabled AND (expires_at IS NULL OR expires_at > now()) AND (max_uses IS NULL OR used < max_uses)
         AND (engine IS NULL OR engine = $3) AND NOT EXISTS (SELECT 1 FROM coupon_uses u WHERE u.code = c.code AND u.project_id = $2) FOR UPDATE").bind(code).bind(project).bind(engine).fetch_optional(tx).await?;
    p.map(i64::from).ok_or_else(|| bad("Mã giảm giá không dùng được"))
}
pub async fn use_coupon(tx: &mut PgConnection, code: &str, i: &Instance) -> ApiResult<i64> {
    let p = check_coupon(tx, code, i.project_id, i.engine.as_str()).await?;
    sqlx::query("UPDATE coupons SET used = used + 1 WHERE code = upper($1)").bind(code).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO coupon_uses (code, project_id, instance_id) VALUES (upper($1),$2,$3)").bind(code).bind(i.project_id).bind(i.id).execute(tx).await?;
    Ok(p)
}

#[allow(clippy::too_many_arguments)]
async fn insert(tx: &mut PgConnection, app: &App, i: &Instance, kind: &str, desc: String, list: i64, percent: i64, start: DateTime<Utc>, end: DateTime<Utc>, due: DateTime<Utc>) -> sqlx::Result<()> {
    let t = total(list, percent, app.cfg.vat_percent);
    sqlx::query("INSERT INTO invoices (id, project_id, instance_id, kind, description, subtotal_vnd, vat_vnd, total_vnd, period_start, period_end, due_at, discount_vnd)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT DO NOTHING")
        .bind(Uuid::now_v7()).bind(i.project_id).bind(i.id).bind(kind).bind(desc).bind(t.subtotal).bind(t.vat).bind(t.subtotal + t.vat)
        .bind(start).bind(end).bind(due).bind(t.discount).execute(tx).await?;
    Ok(())
}

pub async fn invoice_new(tx: &mut PgConnection, app: &App, i: &Instance, percent: i64) -> sqlx::Result<()> {
    let now = Utc::now();
    let end = now + Months::new(i.cycle_months as u32);
    let desc = format!("{} – {}, gói {}, {} node, {} tháng", i.engine.info().name, i.name, i.plan_id, i.node_count, i.cycle_months);
    insert(tx, app, i, "new", desc, i.price_vnd * i64::from(i.cycle_months), percent, now, end, now + Duration::days(7)).await
}

/// Ghi giá mới và lập hoá đơn chênh lệch nếu tăng.
pub async fn change_price(tx: &mut PgConnection, app: &App, i: &Instance, new_price: i64, what: &str) -> sqlx::Result<()> {
    let now = Utc::now();
    sqlx::query("UPDATE instances SET price_vnd = $2 WHERE id = $1").bind(i.id).bind(new_price).execute(&mut *tx).await?;
    if let Some(end) = i.period_end {
        let due = prorate(i.price_vnd, new_price, now, end);
        if due > 0 {
            insert(tx, app, i, "change", format!("{} – {what}, phần còn lại của kỳ", i.name), due, 0, now, end, now + Duration::days(7)).await?;
        }
    }
    Ok(())
}

pub async fn void_unpaid(tx: &mut PgConnection, instance: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE invoices SET status = 'void' WHERE instance_id = $1 AND status = 'unpaid'").bind(instance).execute(tx).await?;
    Ok(())
}

/// Ghi nhận thanh toán. Gọi lại với hoá đơn đã trả là vô hại. `None` nếu không có hoá đơn.
pub async fn mark_paid(app: &App, id: Uuid, reference: &str, actor: &str) -> Result<Option<Invoice>> {
    let mut tx = app.db.begin().await?;
    let Some(inv) = sqlx::query_as::<_, Invoice>("SELECT * FROM invoices WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *tx).await? else { return Ok(None) };
    if inv.status != "unpaid" {
        return Ok(Some(inv));
    }
    let inv: Invoice = sqlx::query_as("UPDATE invoices SET status = 'paid', paid_at = now(), payment_ref = $2 WHERE id = $1 RETURNING *").bind(id).bind(reference).fetch_one(&mut *tx).await?;
    let inst: Instance = sqlx::query_as("SELECT * FROM instances WHERE id = $1 FOR UPDATE").bind(inv.instance_id).fetch_one(&mut *tx).await?;
    match inv.kind.as_str() {
        "new" if inst.state == state::AWAITING_PAYMENT => {
            // Kỳ tính từ lúc trả tiền chứ không phải lúc đặt.
            let end = Utc::now() + Months::new(inst.cycle_months as u32);
            sqlx::query("UPDATE invoices SET period_start = now(), period_end = $2 WHERE id = $1").bind(id).bind(end).execute(&mut *tx).await?;
            sqlx::query("UPDATE instances SET period_end = $2, state = $3 WHERE id = $1").bind(inst.id).bind(end).bind(state::PROVISIONING).execute(&mut *tx).await?;
            ops::enqueue(&mut *tx, inst.id, "provision", json!({}), actor).await?;
        }
        "renewal" => {
            sqlx::query("UPDATE instances SET period_end = GREATEST(period_end, $2) WHERE id = $1").bind(inst.id).bind(inv.period_end).execute(&mut *tx).await?;
        }
        _ => {}
    }
    if inst.state == state::SUSPENDED {
        let still_due: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM invoices WHERE instance_id = $1 AND status = 'unpaid' AND due_at < now())").bind(inst.id).fetch_one(&mut *tx).await?;
        let open: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM operations WHERE instance_id = $1 AND status IN ('queued','running'))").bind(inst.id).fetch_one(&mut *tx).await?;
        if !still_due && !open {
            ops::set_state(&mut *tx, inst.id, state::UPDATING, None).await?;
            ops::enqueue(&mut *tx, inst.id, "start", json!({}), actor).await?;
        }
    }
    tx.commit().await?;
    Ok(Some(inv))
}

/// Chạy định kỳ: gia hạn, tạm ngưng quá hạn, huỷ đơn bỏ dở.
pub async fn tick(app: &App) -> Result<()> {
    let due: Vec<Instance> = sqlx::query_as(
        "SELECT i.* FROM instances i WHERE deleted_at IS NULL AND state NOT IN ('awaiting_payment','deleting') AND period_end < now() + interval '7 days'
         AND NOT EXISTS (SELECT 1 FROM invoices v WHERE v.instance_id = i.id AND v.kind = 'renewal' AND v.period_start = i.period_end AND v.status <> 'void')")
        .fetch_all(&app.db).await?;
    for i in due {
        let start = i.period_end.context("period_end")?;
        let end = start + Months::new(i.cycle_months as u32);
        let mut tx = app.db.begin().await?;
        insert(&mut tx, app, &i, "renewal", format!("Gia hạn {} – {}, gói {}, {} node, {} tháng", i.engine.info().name, i.name, i.plan_id, i.node_count, i.cycle_months),
            i.price_vnd * i64::from(i.cycle_months), 0, start, end, start).await?;
        // Trả sau: kỳ mới bắt đầu ngay, công nợ theo hoá đơn.
        if !app.cfg.require_payment && start <= Utc::now() {
            sqlx::query("UPDATE instances SET period_end = $2 WHERE id = $1").bind(i.id).bind(end).execute(&mut *tx).await?;
        }
        tx.commit().await?;
    }
    if !app.cfg.require_payment {
        sqlx::query("UPDATE instances i SET period_end = v.period_end FROM invoices v WHERE v.instance_id = i.id AND v.kind = 'renewal' AND v.status <> 'void'
                     AND v.period_start = i.period_end AND i.period_end <= now() AND i.deleted_at IS NULL").execute(&app.db).await?;
        return Ok(());
    }
    let overdue: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT i.id FROM instances i JOIN invoices v ON v.instance_id = i.id
         WHERE i.state IN ('running','stopped') AND v.status = 'unpaid' AND v.due_at + make_interval(days => $1) < now()
         AND NOT EXISTS (SELECT 1 FROM operations o WHERE o.instance_id = i.id AND o.status IN ('queued','running'))")
        .bind(app.cfg.grace_days as i32).fetch_all(&app.db).await?;
    for id in overdue {
        let mut tx = app.db.begin().await?;
        ops::set_state(&mut *tx, id, state::UPDATING, None).await?;
        ops::enqueue(&mut *tx, id, "stop", json!({"state": state::SUSPENDED, "reason": "Hoá đơn quá hạn thanh toán"}), "billing").await?;
        tx.commit().await?;
    }
    let abandoned: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE instances SET state = 'deleted', deleted_at = now(), sys_secret = '' WHERE state = 'awaiting_payment' AND created_at < now() - interval '7 days' RETURNING id").fetch_all(&app.db).await?;
    for id in abandoned {
        void_unpaid(&mut *app.db.acquire().await?, id).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn money() {
        assert_eq!(vat(420_000, 10), 42_000);
        assert_eq!(vat(716_945, 8), 57_356);
        let t = total(1_000_001, 15, 10);
        assert_eq!((t.discount, t.subtotal, t.vat), (150_000, 850_001, 85_000));
        let now = Utc::now();
        assert_eq!(prorate(420_000, 2_720_000, now, now + Duration::days(15)), 1_150_000);
        assert_eq!(prorate(2_720_000, 420_000, now, now + Duration::days(15)), 0);
        assert_eq!(prorate(1, 100, now, now - Duration::days(1)), 0);
    }
}
