//! 漫画整理：在下载目录内按作者归类到 `[作者]` 子目录。
//!
//! 作者名归一依赖一张映射表（alias -> canonical）：
//! - 内置一份从参考库扫描生成的默认表 `resources/author_map.json`；
//! - 用户在界面上的选择会写回 app_data_dir 下的 `author_map.json`；
//! - 可以重新扫描参考库更新映射表，多个长别名并存时记录为歧义供用户裁决。

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};

use crate::{
    errors::{CommandError, CommandResult},
    extensions::AppHandleExt,
};

const MAP_FILE: &str = "author_map.json";
const DEFAULT_MAP: &str = include_str!("../resources/author_map.json");
/// cos 作品的分类目录名（参考用户库 `新建文件夹/cos`）
const COS_DIR: &str = "cos";

/// 一条别名 -> 规范名的映射
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuthorMapping {
    pub alias: String,
    pub canonical: String,
}

/// 下拉选项
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuthorOption {
    pub label: String,
    pub value: String,
}

/// 一个作者主名对应多个别名时，让用户选择规范名
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuthorAmbiguity {
    /// 作者主名（去掉括号别名后）
    pub base: String,
    /// 别名列表（不含主名）
    pub aliases: Vec<String>,
    /// 可选方案：只用主名 / 合并成一个 / 只选某个别名
    pub options: Vec<AuthorOption>,
    /// 当前生效的规范名（默认=合并成一个）
    pub resolved: String,
}

/// 作者映射表
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AuthorMap {
    /// 生成映射表时扫描的参考库目录
    pub source_dir: String,
    pub mappings: Vec<AuthorMapping>,
    pub ambiguities: Vec<AuthorAmbiguity>,
}

impl Default for AuthorMap {
    fn default() -> Self {
        Self {
            source_dir: String::new(),
            mappings: Vec::new(),
            ambiguities: Vec::new(),
        }
    }
}

impl AuthorMap {
    fn map_path(app: &AppHandle) -> anyhow::Result<PathBuf> {
        Ok(app.path().app_data_dir()?.join(MAP_FILE))
    }

    /// 从 app_data 读取映射表；不存在则写入内置默认表并返回
    pub fn load(app: &AppHandle) -> anyhow::Result<Self> {
        let path = Self::map_path(app)?;
        if path.exists() {
            let content = std::fs::read_to_string(&path)
                .context(format!("读取映射表`{}`失败", path.display()))?;
            // 旧版映射表结构不同（candidates / resolved:null），解析失败时重建为内置默认表
            if let Ok(map) = serde_json::from_str::<Self>(&content) {
                return Ok(map);
            }
        }
        let map = serde_json::from_str::<Self>(DEFAULT_MAP).context("解析内置默认映射表失败")?;
        map.save(app)?;
        Ok(map)
    }

    pub fn save(&self, app: &AppHandle) -> anyhow::Result<()> {
        let path = Self::map_path(app)?;
        let content = serde_json::to_string_pretty(self).context("序列化映射表失败")?;
        std::fs::write(&path, content).context(format!("写入映射表`{}`失败", path.display()))?;
        Ok(())
    }

    /// 把 alias 归一为 canonical；未命中则原样返回
    pub fn canonicalize(&self, alias: &str) -> String {
        self.mappings
            .iter()
            .find(|m| m.alias == alias)
            .map_or_else(|| alias.to_string(), |m| m.canonical.clone())
    }
}

/// 整理计划里的一条移动项
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeItem {
    /// 源条目的完整路径
    pub source: String,
    /// 源条目的名字
    pub name: String,
    /// 提取到的作者名（原始）
    pub author: String,
    /// 归一后的作者名
    pub canonical_author: String,
    /// 目标作者目录名（带方括号）
    pub target_dir: String,
    /// 疑似 cos 作品（标题形如 `作者 - 作品名`），需要用户确认归类
    pub likely_cos: bool,
}

/// 整理预览结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePreview {
    pub items: Vec<OrganizeItem>,
    /// 需要用户裁决的歧义
    pub ambiguities: Vec<AuthorAmbiguity>,
    /// 无法识别作者的条目
    pub skipped: Vec<String>,
}

/// 整理执行结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeResult {
    pub moved: usize,
    pub skipped: usize,
    pub failed: Vec<String>,
}

/// 「合并已有目录」计划中的一个源目录
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergeSourceDir {
    /// 源目录名（形如 `[作者]`）
    pub name: String,
    /// 该目录内的条目数
    pub item_count: usize,
}

/// 「合并已有目录」计划中的一组：多个作者目录归一到同一规范名
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergeGroup {
    /// 规范作者名（不带方括号）
    pub canonical: String,
    /// 目标目录名（带方括号）
    pub target_dir: String,
    /// 会被合并进来的源目录
    pub sources: Vec<MergeSourceDir>,
    /// 目标目录是否已存在
    pub target_exists: bool,
}

/// 「合并已有目录」预览（纯只读，不改动任何文件）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryMergePreview {
    pub dir: String,
    /// 扫描到的 `[作者]` 目录总数
    pub author_dir_count: usize,
    /// 需要合并的组（同一规范名下 >=2 个不同目录）
    pub groups: Vec<MergeGroup>,
    /// 无需变动的目录数
    pub unchanged: usize,
}

/// 「合并已有目录」执行结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergeExecuteResult {
    /// 合并掉的源目录数
    pub merged_dirs: usize,
    /// 移动的条目数
    pub moved_items: usize,
    /// 因重名而被覆盖的条目数（不产生 `(1)` 副本）
    pub overwritten_items: usize,
    pub failed: Vec<String>,
}

/// 噪音标签：命中这些关键词的 `[...]` 块会被删除
const NOISE_KEYWORDS: [&str; 9] = [
    "汉化",
    "漢化",
    "翻訳",
    "翻译",
    "翻譯",
    "無修正",
    "无修正",
    "制作组",
    "製作組",
];

/// 清理文件名中的噪音标签（汉化组、AI翻译、无修正、Cxx 前缀等）
pub fn clean_noise(input: &str) -> String {
    let mut result = input.to_string();

    // 删除命中噪音关键词的方括号块，如 `[184汉化]` `[AI翻译]` `[風的工房]`
    loop {
        let mut removed = false;
        let chars: Vec<char> = result.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '[' {
                if let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == ']') {
                    let end = i + 1 + end_rel;
                    let inner: String = chars[i + 1..end].iter().collect();
                    let lower = inner.to_lowercase();
                    let is_cxx = is_comic_marker(inner.trim());
                    let is_noise = NOISE_KEYWORDS.iter().any(|k| lower.contains(k))
                        || is_ai_noise(&lower);
                    if is_cxx || is_noise {
                        let block: String = chars[i..=end].iter().collect();
                        result = result.replacen(&block, "", 1);
                        removed = true;
                        break;
                    }
                    i = end + 1;
                    continue;
                }
            }
            i += 1;
        }
        if !removed {
            break;
        }
    }

    // 删除开头的 Cxx 标记，如 `C101 ` `(C101)` `[C101]`
    result = trim_comic_marker(&result);

    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 识别 AI 处理类噪音块（`[AI翻译]` `[AI生成]` `[AI修复]` 等）。
/// 只认「以 ai 开头 + 处理类词尾」或纯 `[AI]`，避免把碰巧含 `ai` 的作者名
/// （AKAIMELON / Drain / Mai / Aika 等）误删。入参为已转小写的文本。
pub(crate) fn is_ai_noise(lower: &str) -> bool {
    let s = lower.trim();
    let Some(rest) = s
        .strip_prefix("ai")
        .map(|r| r.trim_start_matches([' ', ':', '：', '-', '_']))
    else {
        return false;
    };
    const AI_TAIL: [&str; 10] = [
        "翻译", "翻譯", "翻訳", "汉化", "漢化", "生成", "修正", "修復", "修复", "字幕",
    ];
    rest.is_empty() || AI_TAIL.iter().any(|k| rest.contains(k))
}

/// 是否形如 `[作者]` 的**纯作者目录**：首尾方括号，且内部没有第二个方括号。
/// `[Foo]`、`[Foo (Bar)]` 算；`[Foo] 标题 [组] [DL版]` 不算（它是待整理的漫画目录）。
/// 下载目录里的漫画名首尾常常都是 `]`（如 `[作者] 标题 [汉化组] [DL版]`），
/// 早期仅凭首尾方括号判断会把它们误当成已整理好的作者目录跳过。
pub(crate) fn is_pure_author_dir(name: &str) -> bool {
    if !(name.starts_with('[') && name.ends_with(']') && name.len() > 2) {
        return false;
    }
    !name[1..name.len() - 1].contains(']')
}

/// 判断是否形如 C101 / c101 / C99（漫展标号）
fn is_comic_marker(s: &str) -> bool {
    let s = s.trim();
    let s = s.strip_prefix('C').or_else(|| s.strip_prefix('c')).unwrap_or(s);
    !s.is_empty() && s.len() <= 4 && s.chars().all(|c| c.is_ascii_digit())
}

fn trim_comic_marker(s: &str) -> String {
    let mut result = s.trim().to_string();
    loop {
        let trimmed = result.trim_start();
        let rest = trimmed
            .strip_prefix('(')
            .and_then(|r| r.find(')').map(|idx| (idx, r)))
            .and_then(|(idx, r)| {
                let inner = &r[..idx];
                if is_comic_marker(inner) {
                    Some(r[idx + 1..].trim_start().to_string())
                } else {
                    None
                }
            });
        if let Some(rest) = rest {
            result = rest;
            continue;
        }
        let words: Vec<&str> = trimmed.splitn(2, char::is_whitespace).collect();
        if let Some(first) = words.first() {
            if is_comic_marker(first) {
                result = words.get(1).copied().unwrap_or("").to_string();
                continue;
            }
        }
        break;
    }
    result
}

/// 从文件名提取作者名（第一个方括号里的内容）
pub fn extract_author(name: &str) -> Option<String> {
    let start = name.find('[')?;
    let rest = &name[start + 1..];
    let end = rest.find(']')?;
    let author = rest[..end].trim();
    if author.is_empty() {
        None
    } else {
        Some(author.to_string())
    }
}

/// 疑似 cos 作品的标题分隔标记：`作者 - 作品名`。
/// 参考 `G:\xj\manga\新建文件夹\cos` 里的命名（如
/// `Nekokoyoshi (xxxx) - Salted Fish Girl`、`Byoru - Albedo Lingerie`）。
fn cos_title_separator(name: &str) -> Option<(usize, usize)> {
    for sep in [" - ", " – ", " — "] {
        if let Some(pos) = name.find(sep) {
            return Some((pos, sep.len()));
        }
    }
    None
}

/// 标题里明显的 cos 关键词，用于补充 `作者 - 作品名` 之外的识别
/// （如参考库里的 `笠笠ami 笠生_妃咲cosplay`）
fn has_cos_keyword(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["cosplay", "coser", "コスプレ", "角色扮演"]
        .iter()
        .any(|k| lower.contains(k))
}

/// 去掉开头的 `(xxxx)` / `[xxxx]` 展会标记，取作者名
fn strip_leading_marker(s: &str) -> String {
    let s = s.trim();
    for (open, close) in [('(', ')'), ('[', ']'), ('（', '）')] {
        if s.starts_with(open) {
            if let Some(end) = s.find(close) {
                let rest = s[end + close.len_utf8()..].trim();
                if !rest.is_empty() {
                    return rest.to_string();
                }
            }
        }
    }
    s.to_string()
}

/// 从 `作者 - 作品名` 的标题里猜作者名（分隔符左侧）
fn cos_author_from_title(name: &str) -> String {
    if let Some((pos, _)) = cos_title_separator(name) {
        let left = strip_leading_marker(&name[..pos]);
        if !left.is_empty() {
            return left;
        }
    }
    name.trim().to_string()
}

/// 解析一个作者名：主名 + 可选别名
fn split_author(author: &str) -> (String, Option<String>) {
    // 支持全角/半角括号
    if let Some((left, right)) = author
        .find('(')
        .map(|l| (l, '('))
        .or_else(|| author.find('（').map(|l| (l, '（')))
    {
        let close = if right == '(' { ')' } else { '）' };
        if let Some(end_rel) = author[left + 1..].find(close) {
            let end = left + 1 + end_rel;
            let base = author[..left].trim().to_string();
            let alias = author[left + 1..end].trim().to_string();
            // 括号内容与主名相同视为冗余
            if alias.replace(' ', "") == base.replace(' ', "") {
                return (base, None);
            }
            return (base, Some(alias));
        }
    }
    (author.trim().to_string(), None)
}

/// 扫描参考库目录，重建映射表。
/// 规则：以长的（带括号别名的）为主；仅一个别名时直接归一；
/// 多个别名并存时允许用户选择：只用主名 / 合并成一个 / 只选某个别名，默认合并成一个。
pub fn scan_library(dir: &Path, previous: &AuthorMap) -> anyhow::Result<AuthorMap> {
    if !dir.exists() {
        return Err(anyhow!("参考库目录不存在: {}", dir.display()));
    }

    // 按主名分组，收集该主名下的所有别名（不含主名）
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in std::fs::read_dir(dir).context(format!("读取参考库`{}`失败", dir.display()))? {
        let entry = entry?;
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        // 只处理形如 `[作者]` 的纯作者目录
        let (inner, ok) = if name.starts_with('[') && name.ends_with(']') {
            (name[1..name.len() - 1].to_string(), true)
        } else {
            (name.clone(), false)
        };
        if !ok {
            continue;
        }
        let (base, alias) = split_author(&inner);
        if base.is_empty() {
            continue;
        }
        let aliases = groups.entry(base).or_default();
        if let Some(a) = alias {
            if !aliases.contains(&a) {
                aliases.push(a);
            }
        }
    }

    // 保留上一次用户已选中的规范名（按 base）
    let mut prev_resolved: BTreeMap<String, String> = BTreeMap::new();
    for amb in &previous.ambiguities {
        prev_resolved.insert(amb.base.clone(), amb.resolved.clone());
    }

    let mut mappings: BTreeMap<String, String> = BTreeMap::new();
    let mut ambiguities = Vec::new();

    for (base, mut aliases) in groups {
        aliases.sort();
        aliases.dedup();

        // 该主名下的所有写法：主名本身 + 每个「主名 (别名)」
        let all = {
            let mut v = vec![base.clone()];
            v.extend(aliases.iter().map(|a| format!("{} ({})", base, a)));
            v
        };

        let canonical = if aliases.len() >= 2 {
            let merged = format!("{} ({})", base, aliases.join("、"));
            let mut options = vec![
                AuthorOption {
                    label: "只用主名".to_string(),
                    value: base.clone(),
                },
                AuthorOption {
                    label: "合并成一个".to_string(),
                    value: merged.clone(),
                },
            ];
            for a in &aliases {
                let full = format!("{} ({})", base, a);
                options.push(AuthorOption {
                    label: format!("选：{}", full),
                    value: full,
                });
            }
            // 沿用用户上次的选择，否则默认「合并成一个」
            let resolved = prev_resolved
                .get(&base)
                .cloned()
                .unwrap_or_else(|| merged.clone());
            ambiguities.push(AuthorAmbiguity {
                base: base.clone(),
                aliases: aliases.clone(),
                options,
                resolved: resolved.clone(),
            });
            resolved
        } else {
            aliases.first().map(|a| format!("{} ({})", base, a)).unwrap_or_else(|| base.clone())
        };

        for alias in &all {
            mappings.insert(alias.clone(), canonical.clone());
        }
    }

    Ok(AuthorMap {
        source_dir: dir.to_string_lossy().to_string(),
        mappings: mappings.into_iter().map(|(alias, canonical)| AuthorMapping { alias, canonical }).collect(),
        ambiguities,
    })
}

/// 生成整理预览（只读，不改动任何文件）
pub fn preview(app: &AppHandle) -> anyhow::Result<(OrganizePreview, AuthorMap)> {
    let map = AuthorMap::load(app)?;
    let download_dir = app.get_config().read().download_dir.clone();
    let mut items = Vec::new();
    let mut skipped = Vec::new();

    let entries = std::fs::read_dir(&download_dir)
        .context(format!("读取下载目录`{}`失败", download_dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let is_dir = path.is_dir();
        let is_zip = path.extension().and_then(|e| e.to_str()) == Some("zip");
        if !is_dir && !is_zip {
            continue;
        }

        let raw_name = entry.file_name().to_string_lossy().to_string();
        // 跳过已经是纯 `[作者]` 形式的目标目录（内部无第二个方括号）。
        // 像 `[作者] 标题 [汉化组] [DL版]` 这种漫画目录首尾虽都是方括号，但不是作者目录，
        // 不能跳过，否则下载目录里绝大多数漫画都扫不到。
        if is_dir && is_pure_author_dir(&raw_name) {
            continue;
        }
        // 跳过 `cos` 分类目录本身（它是整理的目标，不是待整理的漫画）
        if is_dir && raw_name.eq_ignore_ascii_case(COS_DIR) {
            continue;
        }

        let base_name = if is_zip {
            path.file_stem().unwrap_or_default().to_string_lossy().to_string()
        } else {
            raw_name.clone()
        };
        let cleaned = clean_noise(&base_name);
        // 疑似 cos：无 [作者] 方括号，且标题形如 `作者 - 作品名` 或含 cos 关键词，需用户确认才归类
        let likely_cos = extract_author(&cleaned).is_none()
            && (cos_title_separator(&cleaned).is_some() || has_cos_keyword(&cleaned));
        if likely_cos {
            let author = cos_author_from_title(&cleaned);
            items.push(OrganizeItem {
                source: path.to_string_lossy().to_string(),
                name: raw_name,
                canonical_author: author.clone(),
                // 默认目标仍是 [作者]，由用户在预览里确认后改成 cos 目录
                target_dir: format!("[{}]", author),
                author,
                likely_cos: true,
            });
            continue;
        }
        let Some(author) = extract_author(&cleaned) else {
            skipped.push(raw_name);
            continue;
        };
        let canonical = map.canonicalize(&author);
        items.push(OrganizeItem {
            source: path.to_string_lossy().to_string(),
            name: raw_name,
            canonical_author: canonical.clone(),
            target_dir: format!("[{}]", canonical),
            author,
            likely_cos: false,
        });
    }

    Ok((
        OrganizePreview {
            items,
            ambiguities: map.ambiguities.clone(),
            skipped,
        },
        map,
    ))
}

/// 预览「合并已有目录」：扫描指定目录下的 [作者] 子目录，按映射表归一，
/// 把归到同一规范名的多个目录列为合并组。纯只读，绝不改动文件。
pub fn preview_merge_library_impl(app: &AppHandle, dir_path: &Path) -> anyhow::Result<LibraryMergePreview> {
    let map = AuthorMap::load(app)?;
    if !dir_path.exists() {
        return Err(anyhow!("目录不存在: {}", dir_path.display()));
    }

    // canonical -> 该规范名下出现的源目录名（去重）
    let mut by_canonical: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut author_dir_count = 0usize;

    for entry in std::fs::read_dir(dir_path).context(format!("读取目录`{}`失败", dir_path.display()))? {
        let entry = entry?;
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        // 只处理形如 `[作者]` 的目录
        if !(name.starts_with('[') && name.ends_with(']')) {
            continue;
        }
        author_dir_count += 1;
        let inner = name[1..name.len() - 1].to_string();
        let canonical = map.canonicalize(&inner);
        let list = by_canonical.entry(canonical).or_default();
        if !list.contains(&name) {
            list.push(name);
        }
    }

    let mut groups = Vec::new();
    let mut unchanged = 0usize;
    for (canonical, mut sources) in by_canonical {
        sources.sort();
        let target = format!("[{}]", canonical);
        // 只有「出现 >=2 个不同目录」或「单个目录但名字不等于目标」才算需要变动
        let need_change = sources.len() >= 2 || sources.first().map(|s| *s != target).unwrap_or(false);
        if !need_change {
            unchanged += 1;
            continue;
        }
        let target_exists = dir_path.join(&target).is_dir();
        let sources = sources
            .into_iter()
            .map(|name| {
                let item_count = std::fs::read_dir(dir_path.join(&name))
                    .map(|it| it.filter_map(|e| e.ok()).count())
                    .unwrap_or(0);
                MergeSourceDir { name, item_count }
            })
            .collect();
        groups.push(MergeGroup {
            canonical,
            target_dir: target,
            sources,
            target_exists,
        });
    }
    groups.sort_by(|a, b| a.canonical.cmp(&b.canonical));

    Ok(LibraryMergePreview {
        dir: dir_path.to_string_lossy().to_string(),
        author_dir_count,
        groups,
        unchanged,
    })
}

/// 执行「合并已有目录」：把各源目录里的条目移入目标目录，再删除空源目录。
/// dir_path 为这些目录的父目录；只处理传入的 groups（可只选一组做验证）。
pub fn execute_merge(dir_path: &Path, groups: &[MergeGroup]) -> anyhow::Result<MergeExecuteResult> {
    let mut merged_dirs = 0usize;
    let mut moved_items = 0usize;
    let mut overwritten_items = 0usize;
    let mut failed = Vec::new();

    for group in groups {
        let target = dir_path.join(&group.target_dir);
        if let Err(err) = std::fs::create_dir_all(&target) {
            failed.push(format!("{}: 创建目标目录失败 - {err}", group.target_dir));
            continue;
        }
        for src in &group.sources {
            let src_path = dir_path.join(&src.name);
            if src_path == target || !src_path.is_dir() {
                continue; // 目标本身或不存在，跳过
            }
            let entries = match std::fs::read_dir(&src_path) {
                Ok(e) => e,
                Err(err) => {
                    failed.push(format!("{}: 读取失败 - {err}", src.name));
                    continue;
                }
            };
            let mut src_ok = true;
            for entry in entries.flatten() {
                let from = entry.path();
                let base = entry.file_name().to_string_lossy().to_string();
                let dest = target.join(&base);
                // 同名直接覆盖，不产生 `(1)` 副本
                let need_overwrite = dest.exists() && dest != from;
                if need_overwrite && !remove_path(&dest) {
                    failed.push(format!("{}/{}: 目标已存在且无法覆盖（删除失败）", src.name, base));
                    src_ok = false;
                    continue;
                }
                if need_overwrite {
                    overwritten_items += 1;
                }
                if let Err(err) = std::fs::rename(&from, &dest) {
                    failed.push(format!("{}/{}: 移动失败 - {err}", src.name, base));
                    src_ok = false;
                } else {
                    moved_items += 1;
                }
            }
            // 源目录已空则删除；非空（有移动失败）则保留，避免丢文件
            if src_ok {
                match std::fs::remove_dir(&src_path) {
                    Ok(_) => merged_dirs += 1,
                    Err(err) => failed.push(format!("{}: 删除空源目录失败 - {err}", src.name)),
                }
            }
        }
    }

    Ok(MergeExecuteResult {
        merged_dirs,
        moved_items,
        overwritten_items,
        failed,
    })
}

/// 执行整理（按预览计划移动）。同名目标直接覆盖，不产生 `(1)` 副本。
pub fn execute(app: &AppHandle, items: &[OrganizeItem]) -> anyhow::Result<OrganizeResult> {
    let download_dir = app.get_config().read().download_dir.clone();
    let mut moved = 0;
    let mut failed = Vec::new();

    for item in items {
        let source = PathBuf::from(&item.source);
        if !source.exists() {
            failed.push(format!("{}: 源不存在", item.name));
            continue;
        }
        let target_dir = download_dir.join(&item.target_dir);
        if let Err(err) = std::fs::create_dir_all(&target_dir) {
            failed.push(format!("{}: 创建目录失败 - {err}", item.name));
            continue;
        }
        let base_name = item
            .source
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&item.name);
        let target = target_dir.join(base_name);
        // 覆盖同名目标：先删除旧的目标（文件/目录），避免重复作品与 `(1)` 后缀
        if target.exists() && !remove_path(&target) {
            failed.push(format!("{}: 目标已存在且无法删除，跳过覆盖", item.name));
            continue;
        }
        if let Err(err) = std::fs::rename(&source, &target) {
            failed.push(format!("{}: 移动失败 - {err}", item.name));
        } else {
            moved += 1;
        }
    }

    Ok(OrganizeResult {
        moved,
        skipped: items.len() - moved - failed.len(),
        failed,
    })
}

/// 删除一个路径（文件或目录），返回是否成功。不存在视为成功。
fn remove_path(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    if path.is_dir() {
        std::fs::remove_dir_all(path).is_ok()
    } else {
        std::fs::remove_file(path).is_ok()
    }
}

// ---- Tauri 命令 ----

#[tauri::command(async)]
#[specta::specta]
pub fn get_author_map(app: AppHandle) -> CommandResult<AuthorMap> {
    AuthorMap::load(&app).map_err(|err| CommandError::from("读取作者映射表失败", err))
}

#[tauri::command(async)]
#[specta::specta]
pub fn scan_author_map(app: AppHandle, source_dir: String) -> CommandResult<AuthorMap> {
    let previous = AuthorMap::load(&app)
        .map_err(|err| CommandError::from("读取作者映射表失败", err))?;
    let dir = PathBuf::from(&source_dir);
    let map = scan_library(&dir, &previous)
        .map_err(|err| CommandError::from("扫描参考库失败", err))?;
    map.save(&app)
        .map_err(|err| CommandError::from("保存作者映射表失败", err))?;
    Ok(map)
}

#[tauri::command(async)]
#[specta::specta]
pub fn resolve_author_ambiguity(
    app: AppHandle,
    base: String,
    canonical: String,
) -> CommandResult<AuthorMap> {
    let mut map = AuthorMap::load(&app)
        .map_err(|err| CommandError::from("读取作者映射表失败", err))?;
    let mut aliases = Vec::new();
    for amb in &mut map.ambiguities {
        if amb.base == base {
            aliases = amb.aliases.clone();
            amb.resolved = canonical.clone();
        }
    }
    let all = {
        let mut v = vec![base.clone()];
        v.extend(aliases.iter().map(|a| format!("{} ({})", base, a)));
        v
    };
    for alias in all {
        if let Some(existing) = map.mappings.iter_mut().find(|m| m.alias == alias) {
            existing.canonical = canonical.clone();
        } else {
            map.mappings.push(AuthorMapping {
                alias,
                canonical: canonical.clone(),
            });
        }
    }
    map.save(&app)
        .map_err(|err| CommandError::from("保存作者映射表失败", err))?;
    Ok(map)
}

#[tauri::command(async)]
#[specta::specta]
pub fn preview_organize(app: AppHandle) -> CommandResult<OrganizePreview> {
    preview(&app).map(|(p, _)| p).map_err(|err| CommandError::from("生成整理预览失败", err))
}

/// 预览合并已有目录（只读，不改动文件）
#[tauri::command(async)]
#[specta::specta]
pub fn preview_merge_library(app: AppHandle, dir: String) -> CommandResult<LibraryMergePreview> {
    preview_merge_library_impl(&app, Path::new(&dir))
        .map_err(|err| CommandError::from("生成合并预览失败", err))
}

/// 执行合并已有目录（真实移动文件）
#[tauri::command(async)]
#[specta::specta]
pub fn execute_merge_library(dir: String, groups: Vec<MergeGroup>) -> CommandResult<MergeExecuteResult> {
    execute_merge(Path::new(&dir), &groups)
        .map_err(|err| CommandError::from("执行合并目录失败", err))
}

#[tauri::command(async)]
#[specta::specta]
pub fn execute_organize(app: AppHandle, items: Vec<OrganizeItem>) -> CommandResult<OrganizeResult> {
    execute(&app, &items).map_err(|err| CommandError::from("执行整理失败", err))
}
