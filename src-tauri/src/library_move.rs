//! 移动漫画到漫画库并写入 exhentai-manga-manager 数据库。
//!
//! 流程：
//! 1. 扫描下载目录里整理好的 `[作者]/漫画` 结构，生成移动计划；
//! 2. 对比目标漫画库（ehem 的 library），标记冲突（同名漫画已存在）；
//! 3. 执行：把作者文件夹整体（或单部漫画）移动到漫画库；
//! 4. 移动成功后，为每部漫画生成完整 Mangas 记录（封面 webp / sha1 hash /
//!    nanoid 风格 id / 标签从 元数据.json 提取），写入 database.sqlite；
//! 5. 冲突可选跳过或覆盖（覆盖会替换同名目录及其数据库记录），写库前自动备份数据库。

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Context};
use image::{imageops::FilterType, DynamicImage, GenericImageView};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use specta::Type;
use tauri::AppHandle;
use uuid::Uuid;

use crate::{
    db_sync::backup_database,
    errors::{CommandError, CommandResult},
    extensions::{AppHandleExt, PathIsImg},
    organizer::{is_pure_author_dir, AuthorMap},
    tag_match,
    types::Comic,
};

const METADATA_FILE: &str = "元数据.json";

/// 冲突处理策略（不产生重复作品，不加 `(1)` 后缀）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ConflictPolicy {
    /// 跳过：目标已存在的漫画不移动
    Skip,
    /// 覆盖：删除目标已存在的漫画，用源漫画替换
    Overwrite,
}

/// 一部漫画的移动计划
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ComicMovePlan {
    /// 作者规范名（目标 `[作者]` 文件夹名，不含方括号）
    pub author: String,
    /// 漫画文件夹名
    pub name: String,
    /// 源完整路径（下载目录/[作者]/漫画名）
    pub src_path: String,
    /// 目标完整路径（漫画库/[作者]/漫画名）
    pub dst_path: String,
    /// 目标漫画是否已存在（冲突）
    pub conflict: bool,
    /// 元数据.json 是否存在（决定是否写 sql / 标签）
    pub has_metadata: bool,
    /// 漫画标题（来自元数据）
    pub title: String,
    /// 标签名列表（来自元数据）
    pub tags: Vec<String>,
    /// 图片数量
    pub image_count: usize,
}

/// 移动预览（只读）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryMovePreview {
    pub download_dir: String,
    pub library_dir: String,
    pub cover_dir: String,
    /// 所有漫画移动计划
    pub plans: Vec<ComicMovePlan>,
    /// 冲突数量
    pub conflict_count: usize,
    /// 作者文件夹数量
    pub author_count: usize,
}

/// 执行时每一部的决策（前端可针对冲突逐项指定）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ComicMoveDecision {
    /// 对应计划的 src_path（作为唯一标识）
    pub src_path: String,
    /// 是否执行移动（前端可取消勾选）
    pub selected: bool,
    /// 冲突时采用的策略
    pub policy: ConflictPolicy,
}

/// 执行结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryMoveResult {
    /// 成功移动的漫画数
    pub moved: usize,
    /// 跳过的漫画数
    pub skipped: usize,
    /// 写入数据库的记录数
    pub db_inserted: usize,
    /// 数据库已有相同 filepath，跳过插入的记录数
    pub db_existed: usize,
    /// 已同步标签到 ehem 元数据库（metadata.sqlite）的记录数
    pub metadata_updated: usize,
    /// 数据库备份路径
    pub backup_path: String,
    /// 元数据库 metadata.sqlite 的备份路径（同步标签时）
    pub metadata_backup_path: String,
    /// 失败信息
    pub failed: Vec<String>,
}

/// 读取漫画目录里的元数据，返回 (title, tags 名称列表)
fn read_metadata(comic_dir: &Path) -> anyhow::Result<(String, Vec<String>)> {
    let path = comic_dir.join(METADATA_FILE);
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("读取元数据`{}`失败", path.display()))?;
    let comic: Comic = serde_json::from_str(&content)
        .with_context(|| format!("解析元数据`{}`失败", path.display()))?;
    let title = comic.title.clone();
    let tags = comic.tags.into_iter().map(|t| t.name).collect();
    Ok((title, tags))
}

/// 统计目录内图片数量
fn count_images(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().is_file() && e.path().is_img())
                .count()
        })
        .unwrap_or(0)
}

/// 生成 ehem 风格的 nanoid：21 位 URL 安全字符串（uuid 去横杠取前 21 位）
fn nanoid() -> String {
    Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(21)
        .collect()
}

/// 生成文件 sha1（hex），与 ehem 的 `createHash('sha1').update(buffer)` 一致
fn sha1_file(path: &Path) -> anyhow::Result<String> {
    let data = std::fs::read(path)
        .with_context(|| format!("读取文件`{}`计算 sha1 失败", path.display()))?;
    let mut hasher = Sha1::new();
    hasher.update(&data);
    Ok(format!("{:x}", hasher.finalize()))
}

/// 生成目录 sha1（folder 类型 hash）：取第 8 张图（>8 张）或第 1 张图
fn folder_target_image(dir: &Path) -> Option<PathBuf> {
    let mut imgs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.is_img())
        .collect();
    imgs.sort();
    if imgs.len() > 8 {
        imgs.get(7).cloned()
    } else {
        imgs.first().cloned()
    }
}

/// 生成 ehem 风格封面 webp：500x707，contain，背景 #303133
fn generate_cover(comic_dir: &Path, cover_dir: &Path) -> anyhow::Result<(PathBuf, String)> {
    let mut imgs: Vec<PathBuf> = std::fs::read_dir(comic_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.is_img())
        .collect();
    imgs.sort();
    let first = imgs
        .first()
        .cloned()
        .ok_or_else(|| anyhow!("漫画目录`{}`没有图片，无法生成封面", comic_dir.display()))?;

    // coverHash 来自第一张图
    let cover_hash = sha1_file(&first)?;

    let img = image::open(&first)
        .with_context(|| format!("打开封面源图`{}`失败", first.display()))?;
    let (w, h) = img.dimensions();
    let scale = (500.0 / w as f32).min(707.0 / h as f32);
    let nw = (w as f32 * scale).round().max(1.0) as u32;
    let nh = (h as f32 * scale).round().max(1.0) as u32;
    let resized: DynamicImage = img.resize_exact(nw, nh, FilterType::Lanczos3);

    let mut canvas = image::RgbImage::from_pixel(500, 707, image::Rgb([48, 49, 51]));
    let (x, y) = ((500 - nw) / 2, (707 - nh) / 2);
    image::imageops::overlay(&mut canvas, &resized.to_rgb8(), x as i64, y as i64);

    std::fs::create_dir_all(cover_dir)
        .with_context(|| format!("创建封面目录`{}`失败", cover_dir.display()))?;
    let cover_path = cover_dir.join(format!("{}.webp", nanoid()));
    DynamicImage::ImageRgb8(canvas)
        .save_with_format(&cover_path, image::ImageFormat::WebP)
        .with_context(|| format!("保存封面`{}`失败", cover_path.display()))?;

    Ok((cover_path, cover_hash))
}

/// RFC3339（毫秒）时间字符串，与 JS Date.toJSON() 对齐
fn now_rfc3339() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let millis = d.subsec_millis();
    // 用标准库实现 UTC 日期：days -> civil date
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let (y, m, day) = civil_from_days(days);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y, m, day, hh, mm, ss, millis
    )
}

/// 毫秒时间戳
fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 目录总大小（含子目录）
fn dir_size(dir: &Path) -> u64 {
    fn walk(p: &Path) -> u64 {
        let mut total = 0u64;
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.filter_map(Result::ok) {
                let path = e.path();
                if path.is_dir() {
                    total += walk(&path);
                } else if let Ok(meta) = e.metadata() {
                    total += meta.len();
                }
            }
        }
        total
    }
    walk(dir)
}

/// Howard Hinnant 的 civil_from_days：days since 1970-01-01 -> (year, month, day)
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

// ---------------- 预览 ----------------

/// 扫描下载目录，生成移动预览（只读，不改动任何文件）
pub fn preview_impl(app: &AppHandle) -> anyhow::Result<LibraryMovePreview> {
    let config = app.get_config();
    let cfg = config.read();
    let download_dir = cfg.download_dir.clone();
    let library_dir = cfg.organize_library_dir.clone();
    let cover_dir = cfg.organize_cover_dir.clone();
    drop(cfg);

    if library_dir.as_os_str().is_empty() {
        return Err(anyhow!("请先在设置里选择漫画库目录（exhentai 的 library）"));
    }
    if !download_dir.exists() {
        return Err(anyhow!("下载目录不存在: {}", download_dir.display()));
    }

    let map = AuthorMap::load(app)?;
    let mut plans = Vec::new();
    let mut author_count = 0usize;

    let entries = std::fs::read_dir(&download_dir)
        .with_context(|| format!("读取下载目录`{}`失败", download_dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        // 支持两类来源目录：`[作者]` 与 `cos`（cos 分类目录）
        let is_cos = name.eq_ignore_ascii_case("cos");
        let author = if is_cos {
            "cos".to_string()
        } else if is_pure_author_dir(&name) {
            map.canonicalize(&name[1..name.len() - 1])
        } else {
            continue;
        };
        author_count += 1;

        let comics = std::fs::read_dir(&path)
            .with_context(|| format!("读取来源目录`{}`失败", path.display()))?;
        for comic_entry in comics {
            let comic_entry = comic_entry?;
            let comic_path = comic_entry.path();
            if !comic_path.is_dir() || !comic_path.join(METADATA_FILE).exists() {
                continue;
            }
            let comic_name = comic_entry.file_name().to_string_lossy().to_string();
            // cos 目录整体搬到漫画库根下的 cos/；普通漫画进 [作者]/
            let dst = if is_cos {
                library_dir.join("cos").join(&comic_name)
            } else {
                library_dir.join(format!("[{}]", author)).join(&comic_name)
            };

            let (title, tags) = read_metadata(&comic_path).unwrap_or((comic_name.clone(), vec![]));
            let has_metadata = comic_path.join(METADATA_FILE).exists();

            plans.push(ComicMovePlan {
                author: author.clone(),
                name: comic_name,
                src_path: comic_path.to_string_lossy().to_string(),
                dst_path: dst.to_string_lossy().to_string(),
                conflict: dst.exists(),
                has_metadata,
                title,
                tags,
                image_count: count_images(&comic_path),
            });
        }
    }

    plans.sort_by(|a, b| a.author.cmp(&b.author).then(a.name.cmp(&b.name)));
    let conflict_count = plans.iter().filter(|p| p.conflict).count();

    Ok(LibraryMovePreview {
        download_dir: download_dir.to_string_lossy().to_string(),
        library_dir: library_dir.to_string_lossy().to_string(),
        cover_dir: cover_dir.to_string_lossy().to_string(),
        plans,
        conflict_count,
        author_count,
    })
}

// ---------------- 执行 ----------------

/// 检查数据库里是否已有相同 filepath
fn db_path_exists(conn: &Connection, filepath: &str) -> anyhow::Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM Mangas WHERE filepath = ?1",
        params![filepath],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

/// 删除数据库中指向同一 filepath 的旧记录（覆盖时用新记录替换）
fn db_delete_by_path(conn: &Connection, filepath: &str) -> anyhow::Result<usize> {
    Ok(conn.execute("DELETE FROM Mangas WHERE filepath = ?1", params![filepath])?)
}

/// 插入一条完整 Mangas 记录
#[allow(clippy::too_many_arguments)]
fn insert_manga(
    conn: &Connection,
    id: &str,
    title: &str,
    cover_path: &str,
    hash: &str,
    filepath: &str,
    page_count: i64,
    bundle_size: i64,
    mtime: &str,
    cover_hash: &str,
    tags_json: &str,
    date: i64,
    timestamp: &str,
) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO Mangas \
         (id, title, coverPath, hash, filepath, type, pageCount, bundleSize, mtime, coverHash, \
          status, date, rating, tags, filecount, filesize, mark, hiddenBook, exist, \
          createdAt, updatedAt, readCount) \
         VALUES (?1, ?2, ?3, ?4, ?5, 'folder', ?6, ?7, ?8, ?9, \
                 'tagged', ?10, 0, ?11, ?6, ?7, 0, 0, 1, ?12, ?12, 0)",
        params![
            id,
            title,
            cover_path,
            hash,
            filepath,
            page_count,
            bundle_size,
            mtime,
            cover_hash,
            date,
            tags_json,
            timestamp,
        ],
    )
    .with_context(|| format!("插入漫画记录失败: {}", filepath))?;
    Ok(())
}

/// ehem 的界面标签其实读的是 `metadata.sqlite` 的 `Metadata` 表（靠 hash 关联），
/// 而不是 `database.sqlite` 的 `Mangas.tags`。这里按 hash 把标签同步过去：
/// 有同 hash 记录就更新 tags 并置 status=tagged；没有则插入一条。调用方需先备份。
fn upsert_metadata_tag(
    conn: &Connection,
    hash: &str,
    title: &str,
    tags_json: &str,
    filecount: i64,
    filesize: i64,
) -> anyhow::Result<()> {
    let now = now_rfc3339();
    let exists: bool = conn.query_row(
        "SELECT COUNT(*) FROM Metadata WHERE hash = ?1",
        params![hash],
        |r| r.get::<_, i64>(0),
    )? > 0;
    if exists {
        // 只更新标签相关字段，不动 rating/mark/readCount 等用户数据；status 置为 tagged 让界面显示标签
        conn.execute(
            "UPDATE Metadata SET tags = ?1, status = 'tagged', filecount = ?2, filesize = ?3, updatedAt = ?4 WHERE hash = ?5",
            params![tags_json, filecount, filesize, now, hash],
        )?;
    } else {
        conn.execute(
            "INSERT INTO Metadata \
             (hash, title, status, tags, filecount, filesize, mark, createdAt, updatedAt) \
             VALUES (?1, ?2, 'tagged', ?3, ?4, ?5, 0, ?6, ?6)",
            params![hash, title, tags_json, filecount, filesize, now],
        )?;
    }
    Ok(())
}

/// 打开（必要时创建空表结构的）metadata.sqlite。正常路径下 ehem 已建好表，这里只做校验。
fn open_metadata(conn: &Connection) -> anyhow::Result<()> {
    let exists: bool = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='Metadata'",
        [],
        |r| r.get::<_, i64>(0),
    )? > 0;
    if !exists {
        return Err(anyhow!("metadata.sqlite 里没有 Metadata 表，请确认路径是 ehem 的元数据库"));
    }
    Ok(())
}

/// 移动单个漫画目录到目标，返回最终落点路径
fn move_one(src: &Path, dst: &Path, policy: ConflictPolicy) -> anyhow::Result<PathBuf> {
    if !dst.exists() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建目标父目录`{}`失败", parent.display()))?;
        }
        std::fs::rename(src, dst)
            .with_context(|| format!("移动`{}`到`{}`失败", src.display(), dst.display()))?;
        return Ok(dst.to_path_buf());
    }

    match policy {
        ConflictPolicy::Skip => Err(anyhow!("目标已存在，按策略跳过")),
        ConflictPolicy::Overwrite => {
            // 删除目标已存在的漫画（目录或文件），用源替换，不产生重复作品
            if dst.is_dir() {
                std::fs::remove_dir_all(dst)
                    .with_context(|| format!("删除已存在目标`{}`失败", dst.display()))?;
            } else {
                std::fs::remove_file(dst)
                    .with_context(|| format!("删除已存在目标`{}`失败", dst.display()))?;
            }
            std::fs::rename(src, dst)
                .with_context(|| format!("移动`{}`到`{}`失败", src.display(), dst.display()))?;
            Ok(dst.to_path_buf())
        }
    }
}

/// 执行移动 + 写库
pub fn execute_impl(
    app: &AppHandle,
    decisions: &[ComicMoveDecision],
    db_path: &Path,
    cover_dir: &Path,
    metadata_db_path: Option<&Path>,
) -> anyhow::Result<LibraryMoveResult> {
    if !db_path.exists() {
        return Err(anyhow!("数据库文件不存在: {}", db_path.display()));
    }
    let preview = preview_impl(app)?;
    let plan_map: BTreeMap<&str, &ComicMovePlan> = preview
        .plans
        .iter()
        .map(|p| (p.src_path.as_str(), p))
        .collect();

    // 先备份两个数据库
    let backup = backup_database(db_path)?;
    let mut conn = Connection::open(db_path)
        .with_context(|| format!("打开数据库`{}`失败", db_path.display()))?;

    let mut moved = 0usize;
    let mut skipped = 0usize;
    let mut db_inserted = 0usize;
    let mut db_existed = 0usize;
    let mut failed = Vec::new();
    // 写库成功后收集标签，稍后统一同步到 metadata.sqlite
    let mut metas: Vec<(String, String, String, i64, i64)> = Vec::new(); // (hash, title, tags_json, filecount, filesize)

    let tx = conn.transaction()?;
    for decision in decisions {
        if !decision.selected {
            skipped += 1;
            continue;
        }
        let Some(plan) = plan_map.get(decision.src_path.as_str()) else {
            failed.push(format!("找不到计划: {}", decision.src_path));
            continue;
        };
        let src = Path::new(&plan.src_path);
        if !src.exists() {
            failed.push(format!("源目录已不存在: {}", plan.src_path));
            continue;
        }

        let was_overwrite = plan.conflict && decision.policy == ConflictPolicy::Overwrite;
        let final_path = match move_one(src, Path::new(&plan.dst_path), decision.policy) {
            Ok(p) => p,
            Err(e) => {
                if decision.policy == ConflictPolicy::Skip && plan.conflict {
                    skipped += 1;
                } else {
                    failed.push(format!("{}: {}", plan.name, e));
                }
                continue;
            }
        };
        moved += 1;

        // 写库：需要元数据和图片
        if !plan.has_metadata {
            failed.push(format!("`{}`没有元数据.json，跳过写库", plan.name));
            continue;
        }
        let final_path_str = final_path.to_string_lossy().to_string();
        if !was_overwrite && db_path_exists(&tx, &final_path_str)? {
            db_existed += 1;
            continue;
        }

        // 删旧记录放到 write_one_record 内部、所有可能失败的数据准备完成之后，
        // 避免「旧记录已删、新记录没写」导致这部漫画从库里消失。
        match write_one_record(&tx, &final_path, plan, cover_dir, was_overwrite) {
            Ok((hash, tags_json, page_count, bundle_size)) => {
                db_inserted += 1;
                metas.push((
                    hash,
                    plan.title.clone(),
                    tags_json,
                    page_count,
                    bundle_size,
                ));
            }
            Err(e) => failed.push(format!("`{}`写库失败: {}", plan.name, e)),
        }
    }
    tx.commit().context("提交数据库事务失败")?;
    drop(conn);

    // 同步 ehem 界面实际读取的 metadata.sqlite（失败只记录，不影响主流程）
    let mut metadata_updated = 0usize;
    let mut metadata_backup_path = String::new();
    if let Some(md_path) = metadata_db_path.filter(|p| !p.as_os_str().is_empty()) {
        if md_path.exists() {
            // 先备份元数据库，成功后再打开写入
            match backup_database(md_path) {
                Ok(md_backup) => metadata_backup_path = md_backup.to_string_lossy().to_string(),
                Err(e) => failed.push(format!("备份元数据库失败: {}", e)),
            }
            if !metadata_backup_path.is_empty() {
                match Connection::open(md_path) {
                    Ok(md_conn) => match open_metadata(&md_conn) {
                        Ok(()) => {
                            let tx2 = md_conn.unchecked_transaction()?;
                            for (hash, title, tags_json, filecount, filesize) in &metas {
                                match upsert_metadata_tag(
                                    &tx2, hash, title, tags_json, *filecount, *filesize,
                                ) {
                                    Ok(()) => metadata_updated += 1,
                                    Err(e) => failed.push(format!("同步元数据库`{}`失败: {}", title, e)),
                                }
                            }
                            tx2.commit().context("提交元数据库事务失败")?;
                        }
                        Err(e) => failed.push(format!("元数据库校验失败: {}", e)),
                    },
                    Err(e) => failed.push(format!("打开元数据库`{}`失败: {}", md_path.display(), e)),
                }
            }
        } else {
            failed.push(format!("元数据库不存在，跳过标签同步: {}", md_path.display()));
        }
    }

    Ok(LibraryMoveResult {
        moved,
        skipped,
        db_inserted,
        db_existed,
        metadata_updated,
        backup_path: backup.to_string_lossy().to_string(),
        metadata_backup_path,
        failed,
    })
}

/// 为一部漫画生成并写入完整记录。
/// `overwrite` 为 true 时，先备齐全部数据，再删旧记录并插入新记录——保证失败不会让旧记录丢失。
fn write_one_record(
    conn: &Connection,
    comic_dir: &Path,
    plan: &ComicMovePlan,
    cover_dir: &Path,
    overwrite: bool,
) -> anyhow::Result<(String, String, i64, i64)> {
    // 返回 (hash, tags_json, page_count, bundle_size)，供同步 metadata.sqlite 用
    let (title, tags) = read_metadata(comic_dir).unwrap_or_else(|_| {
        (
            plan.title.clone(),
            plan.tags.iter().map(|s| s.to_lowercase()).collect(),
        )
    });
    // —— 以下都是可能失败的数据准备步骤，必须在删旧记录之前全部完成 ——
    let (cover_path, cover_hash) = generate_cover(comic_dir, cover_dir)?;
    let target_img = folder_target_image(comic_dir)
        .ok_or_else(|| anyhow!("没有图片，无法计算 hash"))?;
    let hash = sha1_file(&target_img)?;

    let page_count = count_images(comic_dir) as i64;
    let bundle_size = dir_size(comic_dir) as i64;
    let mtime = std::fs::metadata(comic_dir)
        .and_then(|m| m.modified())
        .map(|t| {
            let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
            let secs = d.as_secs() as i64;
            let (y, mo, day) = civil_from_days(secs.div_euclid(86400));
            let sod = secs.rem_euclid(86400);
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
                y,
                mo,
                day,
                sod / 3600,
                (sod % 3600) / 60,
                sod % 60,
                d.subsec_millis()
            )
        })
        .unwrap_or_else(|_| now_rfc3339());

    // 优先读下载时生成的 ehem 标签文件；没有则现场匹配（兼容旧漫画）
    let tags_json = tag_match::load_or_match(comic_dir, &tags, Some(&plan.author));

    // 所有数据已备齐：覆盖场景下此刻才删旧记录，紧接着插入新记录。
    // 两者在同一事务里，任何更早的失败都不会走到这里，旧记录得以保留。
    if overwrite {
        db_delete_by_path(conn, &comic_dir.to_string_lossy())?;
    }

    insert_manga(
        conn,
        &nanoid(),
        &title,
        &cover_path.to_string_lossy(),
        &hash,
        &comic_dir.to_string_lossy(),
        page_count,
        bundle_size,
        &mtime,
        &cover_hash,
        &tags_json,
        now_millis(),
        &now_rfc3339(),
    )?;
    Ok((hash, tags_json, page_count, bundle_size))
}

// ---------------- Tauri 命令 ----------------

#[tauri::command(async)]
#[specta::specta]
pub fn preview_library_move(app: AppHandle) -> CommandResult<LibraryMovePreview> {
    preview_impl(&app).map_err(|e| CommandError::from("生成移动预览失败", e))
}

#[tauri::command(async)]
#[specta::specta]
pub fn execute_library_move(
    app: AppHandle,
    decisions: Vec<ComicMoveDecision>,
    db_path: String,
    cover_dir: String,
    metadata_db_path: String,
) -> CommandResult<LibraryMoveResult> {
    let md_path = if metadata_db_path.trim().is_empty() {
        None
    } else {
        Some(Path::new(&metadata_db_path))
    };
    execute_impl(
        &app,
        &decisions,
        Path::new(&db_path),
        Path::new(&cover_dir),
        md_path,
    )
    .map_err(|e| CommandError::from("执行移动并写入数据库失败", e))
}

// ---------------- 补写 metadata 标签（针对已入库的旧记录）----------------

/// 一条待补写的标签
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MetadataTagFix {
    pub hash: String,
    pub title: String,
    pub tags_json: String,
}

/// 扫描 database.sqlite 里有标签、但 metadata.sqlite 里 tags 仍为空的记录（只读）
fn scan_metadata_tag_fixes(db_path: &Path, md_path: &Path) -> anyhow::Result<Vec<MetadataTagFix>> {
    let db = Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("打开数据库`{}`失败", db_path.display()))?;
    let md = Connection::open_with_flags(md_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("打开元数据库`{}`失败", md_path.display()))?;

    // metadata 里当前 tags 为空的 hash 集合
    let mut empty_hashes: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut stmt = md.prepare("SELECT hash FROM Metadata WHERE tags = '{}' OR tags IS NULL OR tags = ''")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    for r in rows {
        if let Ok(h) = r {
            empty_hashes.insert(h);
        }
    }

    let mut fixes = Vec::new();
    let mut stmt = db.prepare("SELECT hash, title, tags FROM Mangas WHERE tags IS NOT NULL AND tags != '{}' AND hash IS NOT NULL")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for r in rows {
        let (hash, title, tags_json) = r?;
        if empty_hashes.contains(&hash) {
            fixes.push(MetadataTagFix {
                hash,
                title,
                tags_json,
            });
        }
    }
    fixes.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(fixes)
}

/// 预览补写（只读）
#[tauri::command(async)]
#[specta::specta]
pub fn preview_metadata_tag_fix(
    db_path: String,
    metadata_db_path: String,
) -> CommandResult<Vec<MetadataTagFix>> {
    scan_metadata_tag_fixes(Path::new(&db_path), Path::new(&metadata_db_path))
        .map_err(|e| CommandError::from("预览标签补全失败", e))
}

/// 执行补写：备份 metadata.sqlite 后按 hash 更新 tags + status
#[tauri::command(async)]
#[specta::specta]
pub fn apply_metadata_tag_fix(
    metadata_db_path: String,
    fixes: Vec<MetadataTagFix>,
) -> CommandResult<MetadataTagFixResult> {
    let md_path = Path::new(&metadata_db_path);
    let backup = backup_database(md_path)
        .map_err(|e| CommandError::from("备份元数据库失败", e))?;
    let md = Connection::open(md_path)
        .map_err(|e| CommandError::from("打开元数据库失败", e))?;
    let tx = md.unchecked_transaction()
        .map_err(|e| CommandError::from("开启元数据库事务失败", e))?;
    let mut updated = 0usize;
    let mut failed = Vec::new();
    for f in &fixes {
        match tx.execute(
            "UPDATE Metadata SET tags = ?1, status = 'tagged', updatedAt = ?2 WHERE hash = ?3",
            params![f.tags_json, now_rfc3339(), f.hash],
        ) {
            Ok(n) if n > 0 => updated += 1,
            Ok(_) => failed.push(format!("`{}`没有匹配的 hash", f.title)),
            Err(e) => failed.push(format!("`{}`更新失败: {}", f.title, e)),
        }
    }
    tx.commit().map_err(|e| CommandError::from("提交元数据库事务失败", e))?;
    Ok(MetadataTagFixResult {
        updated,
        backup_path: backup.to_string_lossy().to_string(),
        failed,
    })
}

/// 补写结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MetadataTagFixResult {
    pub updated: usize,
    pub backup_path: String,
    pub failed: Vec<String>,
}
