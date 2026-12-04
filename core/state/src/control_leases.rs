//! Operator leases: only a newer epoch or a different status may replace one.
use sqlx::SqlitePool;

pub struct Lease<'a> {
    pub lease_id: &'a str,
    pub task: &'a str,
    pub owner: Option<&'a str>,
    pub device: &'a str,
    pub epoch: i32,
    pub status: &'a str,
    pub reason: Option<&'a str>,
}

pub async fn upsert(pool: &SqlitePool, lease: &Lease<'_>) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO computer_use_control_leases(lease_id,task_id,owner_session_id,device,epoch,status,reason,updated_at)
         VALUES(?,?,?,?,?,?,?,datetime('now'))
         ON CONFLICT(lease_id) DO UPDATE SET
           task_id=excluded.task_id,
           owner_session_id=excluded.owner_session_id,
           device=excluded.device,
           epoch=excluded.epoch,
           status=excluded.status,
           reason=excluded.reason,
           updated_at=datetime('now')
         WHERE computer_use_control_leases.epoch < excluded.epoch
            OR computer_use_control_leases.status <> excluded.status
            OR computer_use_control_leases.reason IS NOT excluded.reason")
        .bind(lease.lease_id).bind(lease.task).bind(lease.owner).bind(lease.device)
        .bind(lease.epoch).bind(lease.status).bind(lease.reason)
        .execute(pool).await?;
    Ok(())
}

pub async fn revoke_task(pool: &SqlitePool, task: &str, reason: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE computer_use_control_leases SET epoch=epoch+1,status='revoked',reason=?,updated_at=datetime('now')
         WHERE task_id=? AND status<>'revoked'")
        .bind(reason).bind(task).execute(pool).await?;
    Ok(())
}
