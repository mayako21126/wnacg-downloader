//! exhentai-manga-manager 数据库同步：整理合并作者目录后，
//! 按作者映射表把 Mangas.filepath 里的旧作者目录名更新为规范名。
//! 全程先备份数据库，再用事务更新，保证可回滚。

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Context};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

use crate::{
    errors::{CommandError, CommandResult},
    organizer::AuthorMap,
};

/// 一条待同步的 filepath 变更
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DbSyncChange {
    pub id: String,
    pub old_path: String,
    pub new_path: String,
}

/// 数据库同步预览（只读，不改动数据库）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DbSyncPreview {
    pub db_path: String,
    /// 数据库总记录数
    pub total: usize,
    /// 已是规范名，无需变动
    pub unchanged: usize,
    /// 未识别作者目录（杂志/tmp 等），保持不动
    pub unmatched: usize,
    /// 需更新的记录
    pub changes: Vec<DbSyncChange>,
}

/// 数据库同步执行结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DbSyncResult {
    pub updated: usize,
    /// 备份文件路径
    pub backup_path: String,
}

/// 生成带时间戳的备份路径：`xxx.sqlite.backup_YYYYMMDD_HHMMSS`
fn backup_path(db: &Path) -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // 用秒数当后缀即可保证不重复（同一秒重复时调用方会加序号）
    let name = db.file_name().unwrap_or_default().to_string_lossy();
    let mut p = db.with_file_name(format!("{}.backup_{}", name, secs));
    let mut n = 1;
    while p.exists() {
        p = db.with_file_name(format!("{}.backup_{}_{}", name, secs, n));
        n += 1;
    }
    p
}

/// 备份数据库文件
pub fn backup_database(db: &Path) -> anyhow::Result<PathBuf> {
    if !db.exists() {
        return Err(anyhow!("数据库文件不存在: {}", db.display()));
    }
    let dest = backup_path(db);
    std::fs::copy(db, &dest)
        .with_context(|| format!("备份数据库到`{}`失败", dest.display()))?;
    Ok(dest)
}

/// 从 filepath 里找到第一个命中映射表的 `[作者]` 段，返回 (段原文, 规范名)
fn find_author_segment<'a>(filepath: &'a str, map: &AuthorMap) -> Option<(&'a str, String)> {
    for seg in filepath.split(['\\', '/']) {
        if seg.starts_with('[') && seg.ends_with(']') && seg.len() > 2 {
            let inner = &seg[1..seg.len() - 1];
            let canonical = map.canonicalize(inner);
            if canonical != inner {
                return Some((seg, canonical));
            }
            // 命中映射表且与规范名相同 -> 已规范，停止（不误伤后面的汉化组方括号）
            if map.mappings.iter().any(|m| m.alias == inner) {
                return None;
            }
        }
    }
    None
}

/// 只读预览：扫描数据库，按映射表计算需要同步的 filepath
pub fn preview(db: &Path, map: &AuthorMap) -> anyhow::Result<DbSyncPreview> {
    if !db.exists() {
        return Err(anyhow!("数据库文件不存在: {}", db.display()));
    }
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("打开数据库`{}`失败（可能被 exhentai 占用或不是有效 sqlite）", db.display()))?;

    let total: usize = conn.query_row("SELECT COUNT(*) FROM Mangas", [], |r| r.get(0))?;
    let mut stmt = conn
        .prepare("SELECT id, filepath FROM Mangas")
        .context("查询 Mangas 表失败")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .context("读取 filepath 失败")?;

    let mut changes = Vec::new();
    let mut unchanged = 0usize;
    let mut unmatched = 0usize;
    for row in rows {
        let (id, filepath) = row?;
        let Some(fp) = filepath else {
            unmatched += 1;
            continue;
        };
        match find_author_segment(&fp, map) {
            Some((seg, canonical)) => {
                let new_seg = format!("[{}]", canonical);
                let new_path = fp.replacen(seg, &new_seg, 1);
                changes.push(DbSyncChange {
                    id,
                    old_path: fp,
                    new_path,
                });
            }
            None => {
                // 区分「已规范」与「非作者目录」：看是否有任意一个方括号段命中映射表
                let has_author = fp.split(['\\', '/']).any(|seg| {
                    seg.starts_with('[') && seg.ends_with(']') && seg.len() > 2
                        && map.mappings.iter().any(|m| m.alias == &seg[1..seg.len() - 1])
                });
                if has_author {
                    unchanged += 1;
                } else {
                    unmatched += 1;
                }
            }
        }
    }

    Ok(DbSyncPreview {
        db_path: db.to_string_lossy().to_string(),
        total,
        unchanged,
        unmatched,
        changes,
    })
}

/// 执行同步：先备份，再事务更新 filepath
pub fn apply(db: &Path, changes: &[DbSyncChange]) -> anyhow::Result<DbSyncResult> {
    let backup = backup_database(db)?;
    let mut conn = Connection::open(db).with_context(|| format!("打开数据库`{}`失败", db.display()))?;
    let tx = conn.transaction().context("开启事务失败")?;
    {
        let mut stmt = tx.prepare("UPDATE Mangas SET filepath = ?1 WHERE id = ?2")?;
        for c in changes {
            stmt.execute(params![c.new_path, c.id])
                .with_context(|| format!("更新记录`{}`失败", c.id))?;
        }
    }
    tx.commit().context("提交事务失败")?;
    Ok(DbSyncResult {
        updated: changes.len(),
        backup_path: backup.to_string_lossy().to_string(),
    })
}

// ---- Tauri 命令 ----

#[tauri::command(async)]
#[specta::specta]
pub fn preview_db_sync(app: AppHandle, db_path: String) -> CommandResult<DbSyncPreview> {
    let map = AuthorMap::load(&app)
        .map_err(|e| CommandError::from("读取作者映射表失败", e))?;
    preview(Path::new(&db_path), &map)
        .map_err(|e| CommandError::from("预览数据库同步失败", e))
}

#[tauri::command(async)]
#[specta::specta]
pub fn apply_db_sync(db_path: String, changes: Vec<DbSyncChange>) -> CommandResult<DbSyncResult> {
    apply(Path::new(&db_path), &changes)
        .map_err(|e| CommandError::from("同步数据库失败", e))
}

#[tauri::command(async)]
#[specta::specta]
pub fn backup_db(db_path: String) -> CommandResult<String> {
    backup_database(Path::new(&db_path))
        .map(|p| p.to_string_lossy().to_string())
        .map_err(|e| CommandError::from("备份数据库失败", e))
}
