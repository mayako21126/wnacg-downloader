//! 扫描漫画库里「没有标签、但目录里有标签来源」的漫画，给它们补写标签。
//!
//! 与 `library_move::补写` 的区别：那个只处理「database 有标签、metadata 空」的情况；
//! 本模块处理两个库都空、但漫画目录里留有 `ehem标签.json` 或 `元数据.json` 的漫画——
//! 从文件现场生成 ehem 标签 JSON，同时写回 database.sqlite 和 metadata.sqlite。
//!
//! 流程：只读预览 -> 用户确认 -> 备份两个库 -> 事务写入。

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    db_sync::backup_database,
    errors::{CommandError, CommandResult},
    organizer,
    tag_match::{self, TAG_FILE},
    types::Comic,
};

const METADATA_FILE: &str = "元数据.json";

/// 标签来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TagSource {
    /// 目录里的 ehem标签.json（下载时生成，内容已是 ehem 格式）
    EhemFile,
    /// 目录里的 元数据.json（中文标签，需现场反查匹配）
    MetadataFile,
}

impl TagSource {
    fn label(self) -> &'static str {
        match self {
            TagSource::EhemFile => "ehem标签.json",
            TagSource::MetadataFile => "元数据.json",
        }
    }
}

/// 一条待补标签的漫画
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryTagFix {
    /// database.Mangas.id
    pub id: String,
    pub title: String,
    pub filepath: String,
    pub hash: String,
    /// 标签来源
    pub source: TagSource,
    /// 生成好的 ehem 标签 JSON（预览里展示、执行时直接写入）
    pub tags_json: String,
    /// 标签个数（命名空间下的标签总数，便于预览判断质量）
    pub tag_count: usize,
}

/// 预览结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryTagFixPreview {
    /// database 里 tags 为空的记录总数
    pub empty_total: usize,
    /// 其中目录不存在、跳过的数量
    pub missing_dir: usize,
    /// 其中两个标签来源都没有、跳过的数量
    pub no_source: usize,
    /// 可补标签的漫画
    pub fixes: Vec<LibraryTagFix>,
}

/// 执行结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryTagFixResult {
    /// database.Mangas.tags 写入条数
    pub db_updated: usize,
    /// metadata.Metadata.tags 写入条数
    pub metadata_updated: usize,
    pub backup_path: String,
    pub metadata_backup_path: String,
    pub failed: Vec<String>,
}

/// 统计 ehem 标签 JSON 里的标签个数
fn count_tags(tags_json: &str) -> usize {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(tags_json) else {
        return 0;
    };
    v.as_object()
        .map(|m| m.values().map(|arr| arr.as_array().map_or(0, Vec::len)).sum())
        .unwrap_or(0)
}

/// 从漫画目录生成 ehem 标签 JSON。
/// 优先读 ehem标签.json（非空才有效）；否则读 元数据.json 现场匹配。
fn build_tags_json(comic_dir: &Path, fallback_title: &str) -> Option<(TagSource, String)> {
    // 1. ehem标签.json：内容已是目标格式，非空即可用
    let tag_file = comic_dir.join(TAG_FILE);
    if let Ok(content) = std::fs::read_to_string(&tag_file) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&content) {
            if v.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
                // 旧标签文件可能含重复 male，写库前统一去重（male 独有标签保留）
                return Some((TagSource::EhemFile, tag_match::strip_male_from_json(&content)));
            }
        }
    }

    // 2. 元数据.json：中文标签经反查表匹配
    let meta_file = comic_dir.join(METADATA_FILE);
    let content = std::fs::read_to_string(&meta_file).ok()?;
    let comic: Comic = serde_json::from_str(&content).ok()?;
    let chinese_tags: Vec<String> = comic.tags.iter().map(|t| t.name.clone()).collect();
    let author = organizer::extract_author(fallback_title);
    let tags_json = tag_match::match_tags(&chinese_tags, author.as_deref());
    if tags_json == "{}" {
        return None;
    }
    Some((TagSource::MetadataFile, tags_json))
}

/// 只读扫描：database 里 tags 为空、且目录内有标签来源的漫画
fn scan_impl(db_path: &Path) -> anyhow::Result<LibraryTagFixPreview> {
    if !db_path.exists() {
        return Err(anyhow!("数据库文件不存在: {}", db_path.display()));
    }
    let db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("打开数据库`{}`失败", db_path.display()))?;

    let mut stmt = db.prepare(
        "SELECT id, title, filepath, hash FROM Mangas \
         WHERE tags='{}' OR tags IS NULL OR tags=''",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        ))
    })?;

    let mut fixes = Vec::new();
    let mut missing_dir = 0usize;
    let mut no_source = 0usize;
    let empty_total;
    {
        let collected: Vec<(String, String, String, String)> = rows.collect::<Result<_, _>>()?;
        empty_total = collected.len();
        for (id, title, filepath, hash) in collected {
            let dir = PathBuf::from(&filepath);
            if !dir.is_dir() {
                missing_dir += 1;
                continue;
            }
            let Some((source, tags_json)) = build_tags_json(&dir, &title) else {
                no_source += 1;
                continue;
            };
            fixes.push(LibraryTagFix {
                id,
                title,
                filepath,
                hash,
                source,
                tag_count: count_tags(&tags_json),
                tags_json,
            });
        }
    }
    fixes.sort_by(|a, b| a.title.cmp(&b.title));

    Ok(LibraryTagFixPreview {
        empty_total,
        missing_dir,
        no_source,
        fixes,
    })
}

/// 只读预览命令
#[tauri::command(async)]
#[specta::specta]
pub fn preview_library_tags(db_path: String) -> CommandResult<LibraryTagFixPreview> {
    scan_impl(Path::new(&db_path)).map_err(|e| CommandError::from("扫描库内标签失败", e))
}

/// 执行命令：备份两个库后，按 id 更新 database、按 hash 更新 metadata
fn apply_impl(
    db_path: &Path,
    metadata_db_path: &Path,
    fixes: &[LibraryTagFix],
) -> anyhow::Result<LibraryTagFixResult> {
    if !db_path.exists() {
        return Err(anyhow!("数据库文件不存在: {}", db_path.display()));
    }
    if fixes.is_empty() {
        return Err(anyhow!("没有需要写入的标签"));
    }

    // 备份 database
    let backup = backup_database(db_path)?;

    let mut db_updated = 0usize;
    let mut failed = Vec::new();
    {
        let mut conn = Connection::open(db_path)
            .with_context(|| format!("打开数据库`{}`失败", db_path.display()))?;
        let tx = conn.transaction()?;
        for f in fixes {
            match tx.execute(
                "UPDATE Mangas SET tags = ?1, status = 'tagged', updatedAt = ?2 WHERE id = ?3",
                params![f.tags_json, now_rfc3339(), f.id],
            ) {
                Ok(n) if n > 0 => db_updated += 1,
                Ok(_) => failed.push(format!("`{}`在 database 里没有匹配的 id", f.title)),
                Err(e) => failed.push(format!("`{}`写 database 失败: {}", f.title, e)),
            }
        }
        tx.commit().context("提交 database 事务失败")?;
    }

    // metadata：可选，备份后按 hash 更新
    let mut metadata_updated = 0usize;
    let mut metadata_backup_path = String::new();
    if metadata_db_path.as_os_str().is_empty() {
        failed.push("未填 metadata.sqlite 路径，跳过元数据库同步".to_string());
    } else if !metadata_db_path.exists() {
        failed.push(format!("元数据库不存在，跳过: {}", metadata_db_path.display()));
    } else {
        match backup_database(metadata_db_path) {
            Ok(p) => metadata_backup_path = p.to_string_lossy().to_string(),
            Err(e) => failed.push(format!("备份元数据库失败: {}", e)),
        }
        if !metadata_backup_path.is_empty() {
            match Connection::open(metadata_db_path) {
                Ok(md_conn) => {
                    // 校验 Metadata 表存在
                    let has_table: i64 = md_conn
                        .query_row(
                            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='Metadata'",
                            [],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    if has_table == 0 {
                        failed.push("元数据库里没有 Metadata 表，请确认路径是 ehem 的元数据库".to_string());
                    } else {
                        let tx2 = md_conn.unchecked_transaction()?;
                        for f in fixes {
                            if f.hash.is_empty() {
                                continue;
                            }
                            match upsert_metadata_in(
                                &tx2,
                                &f.hash,
                                &f.title,
                                &f.tags_json,
                            ) {
                                Ok(()) => metadata_updated += 1,
                                Err(e) => failed.push(format!("`{}`写 metadata 失败: {}", f.title, e)),
                            }
                        }
                        tx2.commit().context("提交元数据库事务失败")?;
                    }
                }
                Err(e) => failed.push(format!("打开元数据库失败: {}", e)),
            }
        }
    }

    Ok(LibraryTagFixResult {
        db_updated,
        metadata_updated,
        backup_path: backup.to_string_lossy().to_string(),
        metadata_backup_path,
        failed,
    })
}

/// 按 hash 更新/插入 Metadata 标签（本模块自带，复用 library_move 的逻辑但避免耦合其私有函数）
fn upsert_metadata_in(
    conn: &Connection,
    hash: &str,
    title: &str,
    tags_json: &str,
) -> anyhow::Result<()> {
    let now = now_rfc3339();
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM Metadata WHERE hash = ?1",
        params![hash],
        |r| r.get(0),
    )?;
    if exists > 0 {
        conn.execute(
            "UPDATE Metadata SET tags = ?1, status = 'tagged', updatedAt = ?2 WHERE hash = ?3",
            params![tags_json, now, hash],
        )?;
    } else {
        conn.execute(
            "INSERT INTO Metadata (hash, title, status, tags, mark, createdAt, updatedAt) \
             VALUES (?1, ?2, 'tagged', ?3, 0, ?4, ?4)",
            params![hash, title, tags_json, now],
        )?;
    }
    Ok(())
}

/// RFC3339（毫秒）时间字符串，与 ehem / 本项目其它写入保持一致
fn now_rfc3339() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // 直接复用 library_move 的时间算法：这里用 UTC，通过 civil_from_days 简化为手写格式
    let secs = d.as_secs() as i64;
    let millis = d.subsec_millis();
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let (y, m, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        day,
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60,
        millis
    )
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 执行命令（Tauri）
#[tauri::command(async)]
#[specta::specta]
pub fn apply_library_tags(
    db_path: String,
    metadata_db_path: String,
    fixes: Vec<LibraryTagFix>,
) -> CommandResult<LibraryTagFixResult> {
    apply_impl(
        Path::new(&db_path),
        Path::new(&metadata_db_path),
        &fixes,
    )
    .map_err(|e| CommandError::from("写入库内标签失败", e))
}
