//! github_tag_cache.rs - GitHub tags 缓存读写（按 owner+repo 存储快照，TTL 86400s）
use crate::errors::AppResult;

pub use super::github_tag_cache_parse::{
    decode_tags, recompute_version_from_cache, recompute_version_from_tags,
};
use super::Database;
/// 默认缓存失效时间（秒）
pub const DEFAULT_CACHE_TTL_SECONDS: i64 = 86_400;

/// 缓存查询结果行
#[derive(Debug, Clone)]
pub struct GithubTagCacheRow {
    pub owner: String,
    pub repo: String,
    pub last_synced_at: i64, // Unix 时间戳（秒）
    pub tag_count: i32,
    pub data_json: String, // {"tags":[...],"releases":[...]}（按 pushedAt DESC）
    pub cached_version: Option<String>, // 增量校验用
}

/// 增量校验结果
#[derive(Debug, Clone)]
pub enum CacheCheckResult {
    /// 缓存有效，无需更新
    Hit,
    /// 版本一致，已顺延 TTL
    Extend,
    /// 版本不一致，已用缓存 tags 重新计算版本并更新
    Recalculate { new_version: String },
    /// 仓库无法访问或无版本信息，已清除缓存
    Deleted,
    /// 无缓存记录
    Miss,
}

impl Database {
    /// 获取当前生效的缓存 TTL（秒），读 settings.github_cache_ttl，默认为 86400
    pub fn get_cache_ttl_seconds(&self) -> AppResult<i64> {
        match self.conn.query_row(
            "SELECT value FROM settings WHERE key = 'github_cache_ttl'",
            [],
            |row| row.get::<_, String>(0),
        ) {
            Ok(v) => Ok(v.parse::<i64>().unwrap_or(DEFAULT_CACHE_TTL_SECONDS)),
            Err(_) => Ok(DEFAULT_CACHE_TTL_SECONDS),
        }
    }

    /// 查询单条缓存（不检查 TTL）。找不到记录返回 Ok(None)，只有真实 DB 故障才返回 Err。
    ///
    /// query_row 在无匹配行时返回 QueryReturnedNoRows，这属于「无缓存」的正常业务场景，
    /// 必须转成 Ok(None)，否则会冒泡成「数据库错误: Query returned no rows」，
    /// 导致 check_and_extend_cache 的 `None => Miss` 分支永远走不到，
    /// 每个首次检查的包都误报 WARN、把正常 Miss 伪装成数据库故障。
    pub fn get_cache(&self, owner: &str, repo: &str) -> AppResult<Option<GithubTagCacheRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT owner, repo, last_synced_at, tag_count, data_json, cached_version
             FROM github_tag_cache
             WHERE owner = ?1 AND repo = ?2",
        )?;
        match stmt.query_row([owner, repo], |row| {
            Ok(GithubTagCacheRow {
                owner: row.get(0)?,
                repo: row.get(1)?,
                last_synced_at: row.get(2)?,
                tag_count: row.get(3)?,
                data_json: row.get(4)?,
                cached_version: row.get(5).ok(),
            })
        }) {
            Ok(row) => Ok(Some(row)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// 批量查询所有缓存（用于统计/管理界面展示）
    pub fn list_all_caches(&self) -> AppResult<Vec<GithubTagCacheRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT owner, repo, last_synced_at, tag_count, data_json, cached_version
             FROM github_tag_cache
             ORDER BY last_synced_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(GithubTagCacheRow {
                owner: row.get(0)?,
                repo: row.get(1)?,
                last_synced_at: row.get(2)?,
                tag_count: row.get(3)?,
                data_json: row.get(4)?,
                cached_version: row.get(5).ok(),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// 写入或更新缓存（UPSERT）
    pub fn upsert_cache(
        &self,
        owner: &str,
        repo: &str,
        tag_count: i32,
        data_json: &str,
        cached_version: Option<&str>,
    ) -> AppResult<()> {
        self.conn.execute(
            "INSERT INTO github_tag_cache (owner, repo, last_synced_at, tag_count, data_json, cached_version)
             VALUES (?1, ?2, unixepoch(), ?3, ?4, ?5)
             ON CONFLICT(owner, repo) DO UPDATE SET
                 last_synced_at   = excluded.last_synced_at,
                 tag_count        = excluded.tag_count,
                 data_json        = excluded.data_json,
                 cached_version   = excluded.cached_version",
            rusqlite::params![owner, repo, tag_count, data_json, cached_version],
        )?;
        Ok(())
    }

    /// 删除单条缓存
    pub fn delete_cache(&self, owner: &str, repo: &str) -> AppResult<()> {
        self.conn.execute(
            "DELETE FROM github_tag_cache WHERE owner = ?1 AND repo = ?2",
            rusqlite::params![owner, repo],
        )?;
        Ok(())
    }

    /// 清除所有过期缓存（last_synced_at < now - ttl_seconds）
    pub fn clear_expired_caches(&self) -> AppResult<i64> {
        let ttl = self.get_cache_ttl_seconds()?;
        let now = chrono::Utc::now().timestamp();
        let cutoff = now - ttl;
        let rows = self.conn.execute(
            "DELETE FROM github_tag_cache WHERE last_synced_at < ?1",
            rusqlite::params![cutoff],
        )?;
        Ok(rows as i64)
    }

    /// 清除全部缓存
    pub fn clear_all_caches(&self) -> AppResult<i64> {
        let rows = self.conn.execute("DELETE FROM github_tag_cache", [])?;
        Ok(rows as i64)
    }

    /// 统计缓存条目总数
    pub fn cache_count(&self) -> AppResult<i64> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM github_tag_cache", [], |row| {
                    row.get(0)
                })?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    //! get_cache 回归测试：缓存表无记录时必须返回 Ok(None)，不得冒泡成数据库错误。

    use std::path::Path;

    use super::Database;

    fn setup_db() -> Database {
        let db = Database::new(Path::new(":memory:")).expect("创建内存数据库失败");
        db.initialize().expect("数据库初始化失败");
        db
    }

    /// 无缓存记录 → Ok(None)（正常 Miss），而非 Err(QueryReturnedNoRows)
    #[test]
    fn test_get_cache_returns_none_when_no_row() {
        let db = setup_db();
        let got = db.get_cache("no-such-owner", "no-such-repo");
        assert!(got.is_ok(), "无缓存记录不得返回数据库错误: {:?}", got.err());
        assert!(got.unwrap().is_none(), "无记录应返回 Ok(None)");
    }

    /// 写入后再查询 → Ok(Some)，且 cached_version 为 NULL 时字段安全降级为 None
    #[test]
    fn test_get_cache_returns_row_after_upsert() {
        let db = setup_db();
        db.upsert_cache(
            "some-owner",
            "some-repo",
            3,
            r#"{"tags":["v1","v2","v3"]}"#,
            None,
        )
        .expect("写入缓存失败");
        let row = db
            .get_cache("some-owner", "some-repo")
            .unwrap()
            .expect("应查到刚写入的缓存");
        assert_eq!(row.tag_count, 3);
        assert_eq!(row.cached_version, None);
    }
}
