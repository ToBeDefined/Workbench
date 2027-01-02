use crate::db::Db;
use crate::outbox::now_ms;
use crate::util::map_repo_anyhow;
use rusqlite::params;
use std::sync::Arc;
use workstation_application::{AuthRepository, BoxFuture};
use workstation_protocol::VerifiedAuthToken;

pub struct SqliteAuthRepo {
    pub db: Db,
}

impl SqliteAuthRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl AuthRepository for SqliteAuthRepo {
    fn insert_token(
        &self,
        token_hash: &str,
        principal_id: &str,
        scopes: Vec<String>,
        kind: &str,
        expires_at: Option<i64>,
        jwk_thumbprint: Option<String>,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let hash = token_hash.to_string();
        let pid = principal_id.to_string();
        let kd = kind.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO auth_tokens(token_hash,principal_id,scopes_json,kind,created_at,expires_at,revoked,jwk_thumbprint) VALUES (?,?,?,?,?,?,0,?)",
                    params![
                        hash,
                        pid,
                        serde_json::to_string(&scopes)?,
                        kd,
                        now_ms(),
                        expires_at,
                        jwk_thumbprint
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn verify_token(&self, token_hash: &str) -> BoxFuture<'_, Option<VerifiedAuthToken>> {
        let db = self.db.clone();
        let h = token_hash.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Option<VerifiedAuthToken>> {
                let res = conn
                    .query_row(
                        "SELECT scopes_json, principal_id, expires_at, revoked, jwk_thumbprint FROM auth_tokens WHERE token_hash=?1",
                        params![h],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<i64>>(2)?,
                                r.get::<_, i64>(3)?,
                                r.get::<_, Option<String>>(4)?,
                            ))
                        },
                    )
                    .ok();
                if let Some((sj, pid, exp, rev, thumb)) = res {
                    if rev != 0 {
                        return Ok(None);
                    }
                    if let Some(e) = exp
                        && e < now_ms()
                    {
                        return Ok(None);
                    }
                    let scopes: Vec<String> = serde_json::from_str(&sj).unwrap_or_default();
                    return Ok(Some(VerifiedAuthToken {
                        scopes,
                        principal_id: pid,
                        jwk_thumbprint: thumb,
                    }));
                }
                Ok(None)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn record_dpop_jti(&self, jti: &str) -> BoxFuture<'_, bool> {
        let db = self.db.clone();
        let jti_c = jti.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<bool> {
                let n = conn.execute(
                    "INSERT OR IGNORE INTO dpop_jti(jti, seen_at) VALUES (?, ?)",
                    params![jti_c, now_ms()],
                )?;
                Ok(n == 1)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn record_totp_counter(&self, scope_key: &str, counter: i64) -> BoxFuture<'_, bool> {
        let db = self.db.clone();
        let key = scope_key.to_string();
        Box::pin(async move {
            let updated_at = now_ms();
            db.run(move |conn| -> anyhow::Result<bool> {
                let n = conn.execute(
                    "INSERT INTO totp_last_counter(scope_key, last_counter, updated_at) \
                     VALUES (?1, ?2, ?3) \
                     ON CONFLICT(scope_key) DO UPDATE SET \
                         last_counter = excluded.last_counter, \
                         updated_at = excluded.updated_at \
                     WHERE excluded.last_counter > totp_last_counter.last_counter",
                    params![key, counter, updated_at],
                )?;
                Ok(n == 1)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn auth_repo_token_dpop_and_totp_fail_closed_on_missing_table() {
        let db = Db::open_in_memory().await.unwrap();
        let repo = SqliteAuthRepo::new(db.clone());

        repo.insert_token("h1", "p1", vec!["read".into()], "bearer", None, None)
            .await
            .unwrap();
        let verified = repo.verify_token("h1").await.unwrap().unwrap();
        assert_eq!(verified.principal_id, "p1");
        assert_eq!(verified.scopes, vec!["read".to_string()]);

        assert!(repo.record_dpop_jti("jti-12345678").await.unwrap());
        assert!(!repo.record_dpop_jti("jti-12345678").await.unwrap());

        assert!(repo.record_totp_counter("k1", 1000).await.unwrap());
        assert!(!repo.record_totp_counter("k1", 1000).await.unwrap());
        assert!(!repo.record_totp_counter("k1", 999).await.unwrap());
        assert!(repo.record_totp_counter("k1", 1001).await.unwrap());

        db.run(|conn| {
            conn.execute("DROP TABLE totp_last_counter", [])?;
            Ok(())
        })
        .await
        .unwrap();
        assert!(repo.record_totp_counter("k1", 1002).await.is_err());
    }
}
