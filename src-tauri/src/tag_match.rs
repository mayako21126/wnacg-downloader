//! wnacg 中文标签 -> exhentai-manga-manager (ehem) 标签格式 的匹配模块。
//!
//! ehem 的 `Mangas.tags` 是 `{"namespace":["小写英文标签"]}`。
//! wnacg 详情里的标签是中文（如「巨乳」「熟女」），需要反查成 ehem 的 namespace+英文标签。
//! 反查表来自 EhTagTranslation/Database 的 db.text.json，编译期嵌入。
//!
//! 规则（按用户约定）：
//! 1. 每个中文标签全量查表，命中的 (namespace, 英文标签) 全部写入；
//! 2. 作者名单独处理：查表命中 artist/group 就写入；没命中就把作者名小写写入 artist；
//! 3. 反查表没命中的中文标签，小写后归入 other；
//! 4. male 去重：同一英文标签若已作为 female 等写入，就不再重复写进 male；
//!    male 独有的标签（如 shotacon / dilf）仍然保留；
//! 5. 输出按 namespace / 标签排序去重，保证稳定。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

/// 反查表：中文名 -> [[namespace, 英文标签], ...]（已按优先级排序，编译时读入内存）
type TagMap = std::collections::HashMap<String, Vec<[String; 2]>>;

static TAG_MAP: OnceLock<TagMap> = OnceLock::new();

fn tag_map() -> &'static TagMap {
    TAG_MAP.get_or_init(|| {
        serde_json::from_str(include_str!("../resources/tag_map.json"))
            .expect("解析内置标签反查表 tag_map.json 失败")
    })
}

/// ehem 标签文件名（写在漫画根目录，下载时生成，移动入库时优先读取）
pub const TAG_FILE: &str = "ehem标签.json";

/// 从漫画标题里提取作者名（第一个非噪音的 `[...]` 内容，去掉括号别名取主名）
pub fn extract_author(title: &str) -> Option<String> {
    const NOISE: [&str; 11] = [
        "dl版", "dlsite", "汉化", "漢化", "无修正", "無修正", "修正", "翻译", "翻譯",
        "制作组", "製作組",
    ];
    let bytes = title.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(end) = title[i + 1..].find(']') {
                let inner = title[i + 1..i + 1 + end].trim();
                let low = inner.to_lowercase();
                // 过滤噪音词，以及 C101 / COMIC1 这类漫展标号
                let is_event = is_comic_marker(&low);
                if !inner.is_empty()
                    && !NOISE.iter().any(|n| low.contains(n))
                    && !crate::organizer::is_ai_noise(&low)
                    && !is_event
                {
                    return Some(split_main_name(inner));
                }
                i += 1 + end + 1;
                continue;
            }
        }
        i += 1;
    }
    None
}

/// 判断是否是 C101 / COMIC1 / COMICC 这类漫展标号
fn is_comic_marker(low: &str) -> bool {
    let s = low.trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace());
    let s = s.strip_prefix("comic").unwrap_or(s);
    let s = s.strip_prefix('c').unwrap_or(s);
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// `みっつまん (こみちぽた)` -> `みっつまん`（去掉尾部括号别名）
fn split_main_name(s: &str) -> String {
    if let Some(pos) = s.find(['(', '（']) {
        s[..pos].trim().to_string()
    } else {
        s.trim().to_string()
    }
}

/// 把 wnacg 的中文标签 + 作者名匹配成 ehem 标签 JSON 字符串。
///
/// - `chinese_tags`：wnacg 详情标签名（中文）
/// - `author`：作者名（可选），用于写入 artist/group
pub fn match_tags(chinese_tags: &[String], author: Option<&str>) -> String {
    let map = tag_map();
    let mut result: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unmapped: Vec<String> = Vec::new();

    // 1. 中文标签全量查表
    for tag in chinese_tags {
        let t = tag.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(hits) = map.get(t) {
            for [ns, eng] in hits {
                result.entry(ns.clone()).or_default().insert(eng.clone());
            }
        } else {
            let low = t.to_lowercase();
            if !low.is_empty() {
                unmapped.push(low);
            }
        }
    }

    // 2. 作者名 -> artist/group
    if let Some(a) = author {
        let main = split_main_name(a);
        if !main.is_empty() {
            if let Some(hits) = map.get(&main) {
                for [ns, eng] in hits {
                    if ns == "artist" || ns == "group" {
                        result.entry(ns.clone()).or_default().insert(eng.clone());
                    }
                }
            } else {
                // 反查表没有作者名：作者名小写直接写入 artist
                result
                    .entry("artist".to_string())
                    .or_default()
                    .insert(main.to_lowercase());
            }
        }
    }

    // 3. 未命中的中文标签小写归 other
    if !unmapped.is_empty() {
        result
            .entry("other".to_string())
            .or_default()
            .extend(unmapped);
    }

    // 4. male 去重：删掉 male 里"已作为 female 等写入"的重复标签，male 独有的保留
    dedup_male(&mut result);

    serde_json::to_string(&result).unwrap_or_else(|_| "{}".to_string())
}

/// male 去重：删除 male 里那些已经出现在其它 namespace（female/reclass/parody/...）
/// 的英文标签——它们多是反查表把同一中文词同时映射到 female+male 造成的重复。
/// 只属于 male 的标签（如 shotacon / dilf）保留不动；male 若被删空则整个去掉。
fn dedup_male(result: &mut BTreeMap<String, BTreeSet<String>>) {
    if !result.contains_key("male") {
        return;
    }
    // 其他 namespace 已有的英文标签
    let elsewhere: BTreeSet<String> = result
        .iter()
        .filter(|(ns, _)| ns.as_str() != "male")
        .flat_map(|(_, set)| set.iter().cloned())
        .collect();
    if elsewhere.is_empty() {
        return;
    }
    let dups: Vec<String> = match result.get("male") {
        Some(male) => male.iter().filter(|e| elsewhere.contains(*e)).cloned().collect(),
        None => return,
    };
    if let Some(male) = result.get_mut("male") {
        for e in dups {
            male.remove(&e);
        }
    }
    // male 被删空则删掉键，避免写出 "male":[]
    if result.get("male").map(|m| m.is_empty()).unwrap_or(false) {
        result.remove("male");
    }
}

/// 清洗一段已有的 ehem 标签 JSON：去掉 male 里与其它 namespace 重复的标签。
/// 用于下载时已生成、可能含重复 male 的 `ehem标签.json`，保证入库/补写也不写重复项。
pub fn strip_male_from_json(json: &str) -> String {
    let Ok(mut map) = serde_json::from_str::<BTreeMap<String, BTreeSet<String>>>(json) else {
        return json.to_string();
    };
    dedup_male(&mut map);
    serde_json::to_string(&map).unwrap_or_else(|_| json.to_string())
}

/// 读取漫画根目录里已生成的标签文件；没有则回退到现场匹配。
/// 返回 ehem 标签 JSON 字符串。
pub fn load_or_match(comic_dir: &std::path::Path, chinese_tags: &[String], author: Option<&str>) -> String {
    let path = comic_dir.join(TAG_FILE);
    if let Ok(content) = std::fs::read_to_string(&path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&content) {
            // 只有"非空 object"才算有效标签。空 `{}` 说明下载时没匹配出标签
            // （元数据未就绪 / 老版本生成），此时必须回退现场匹配，否则数据库 tags 会是空的。
            let non_empty = v.as_object().map(|m| !m.is_empty()).unwrap_or(false);
            if non_empty {
                // 旧版本生成的标签文件可能含重复 male，写库前统一去重
                return strip_male_from_json(&content);
            }
        }
    }
    match_tags(chinese_tags, author)
}
